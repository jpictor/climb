// Sign-in state.
//
// Email accounts sign in on the site's own pages (pages/SignIn.tsx, SignUp.tsx, Forgot.tsx), which
// call Cognito directly (cognito.ts). The tokens are kept in localStorage, and the access token is
// refreshed shortly before it expires. Social providers, when configured, still go through the
// Cognito Hosted UI (authorization code + PKCE, oidc-client-ts); their tokens are kept the same way
// afterwards. Local dev mode (config.json "mode": "dev") signs in as the local dev user.
//
// createAuthClient() runs before the first render, so the API's token provider exists before any
// page makes a request.

import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import { UserManager, WebStorageStateStore } from 'oidc-client-ts'
import type { AppConfig, CognitoConfig, Provider } from './config'
import { setTokenProvider, setUnauthorizedHandler } from './api'
import * as cognito from './cognito'

const DEV_KEY = 'climb-dev-signed-in'
const SESSION_KEY = 'climb.session'
const REFRESH_EARLY_MS = 60_000

interface Session {
  clientId: string
  idToken: string
  accessToken: string
  refreshToken: string
  /** When the access token expires (ms since the epoch). */
  expiresAt: number
  /** "hosted": a social sign-in, which also needs the Hosted UI's sign-out. */
  via: 'password' | 'hosted'
}

export interface SignedInUser {
  email: string | null
  firstName: string | null
  lastName: string | null
}

export type SignInStep = { done: true } | { done: false; challenge: cognito.Challenge }

export interface AuthClient {
  config: AppConfig
  /** Hosted UI sign-in, only for social providers. */
  mgr: UserManager | null
}

export interface AuthState {
  ready: boolean
  signedIn: boolean
  user: SignedInUser | null
  config: AppConfig
  /** Email and password. Resolves once signed in, or with a challenge (TOTP code, new password) to answer. */
  signInWithPassword: (email: string, password: string) => Promise<SignInStep>
  answerChallenge: (challenge: cognito.Challenge, answer: string) => Promise<SignInStep>
  signInWithProvider: (provider: Provider, returnTo?: string) => Promise<void>
  /** Finishes a social sign-in on /auth/callback; resolves with where to go next. */
  completeProviderSignIn: () => Promise<string>
  signOut: () => Promise<void>
}

// ---------------------------------------------------------------- the stored session

const listeners = new Set<() => void>()
const emit = () => listeners.forEach((fn) => fn())

function readSession(clientId: string): Session | null {
  try {
    const s = JSON.parse(localStorage.getItem(SESSION_KEY) || 'null') as Session | null
    return s && s.clientId === clientId && s.refreshToken && s.accessToken ? s : null
  } catch {
    return null
  }
}

function writeSession(s: Session | null) {
  if (s) localStorage.setItem(SESSION_KEY, JSON.stringify(s))
  else localStorage.removeItem(SESSION_KEY)
  emit()
}

function newSession(cfg: CognitoConfig, t: cognito.Tokens, via: Session['via']): Session {
  if (!t.refreshToken) throw new Error('sign-in returned no refresh token')
  return {
    clientId: cfg.clientId, idToken: t.idToken, accessToken: t.accessToken, refreshToken: t.refreshToken,
    expiresAt: Date.now() + t.expiresIn * 1000, via,
  }
}

function claims(jwt: string): Record<string, unknown> {
  try {
    const b64 = jwt.split('.')[1].replace(/-/g, '+').replace(/_/g, '/')
    const bin = atob(b64 + '==='.slice((b64.length + 3) % 4))
    return JSON.parse(new TextDecoder().decode(Uint8Array.from(bin, (c) => c.charCodeAt(0))))
  } catch {
    return {}
  }
}

function userOf(s: Session | null): SignedInUser | null {
  if (!s) return null
  const c = claims(s.idToken)
  const str = (k: string) => (typeof c[k] === 'string' && c[k] ? (c[k] as string) : null)
  return { email: str('email'), firstName: str('given_name'), lastName: str('family_name') }
}

let refreshing: Promise<Session | null> | null = null

async function refreshSession(cfg: CognitoConfig, s: Session): Promise<Session | null> {
  try {
    const t = await cognito.refreshTokens(cfg, s.refreshToken)
    const next = { ...s, idToken: t.idToken, accessToken: t.accessToken, expiresAt: Date.now() + t.expiresIn * 1000 }
    writeSession(next)
    return next
  } catch (e) {
    // Revoked or expired: sign out. A network error keeps the session for the next try.
    if (e instanceof cognito.CognitoError && e.code === 'NotAuthorizedException') writeSession(null)
    return null
  }
}

async function accessToken(cfg: CognitoConfig): Promise<string | null> {
  const s = readSession(cfg.clientId)
  if (!s) return null
  if (Date.now() < s.expiresAt - REFRESH_EARLY_MS) return s.accessToken
  if (!refreshing) refreshing = refreshSession(cfg, s).finally(() => { refreshing = null })
  return (await refreshing)?.accessToken ?? null
}

// ---------------------------------------------------------------- client and provider

function makeManager(cfg: CognitoConfig): UserManager {
  const origin = window.location.origin
  return new UserManager({
    authority: `https://cognito-idp.${cfg.region}.amazonaws.com/${cfg.userPoolId}`,
    client_id: cfg.clientId,
    redirect_uri: `${origin}/auth/callback`,
    post_logout_redirect_uri: `${origin}/`,
    response_type: 'code',
    scope: 'openid email profile',
    // Only the PKCE state lives here; the tokens move into the session after the callback.
    stateStore: new WebStorageStateStore({ store: window.sessionStorage }),
    userStore: new WebStorageStateStore({ store: window.sessionStorage }),
    automaticSilentRenew: false,
  })
}

export function createAuthClient(config: AppConfig): AuthClient {
  if (config.mode === 'dev') {
    // Local dev only: ?devsignin=1 signs in as the dev user (handy for headless screenshots).
    if (new URLSearchParams(window.location.search).get('devsignin') === '1') sessionStorage.setItem(DEV_KEY, '1')
    setTokenProvider(async () => (sessionStorage.getItem(DEV_KEY) === '1' ? 'dev' : null))
    return { config, mgr: null }
  }
  setTokenProvider(() => accessToken(config))
  // Another tab signed in or out.
  window.addEventListener('storage', (e) => { if (e.key === SESSION_KEY) emit() })
  return { config, mgr: config.providers.length ? makeManager(config) : null }
}

const AuthContext = createContext<AuthState | null>(null)

export function useAuth(): AuthState {
  const ctx = useContext(AuthContext)
  if (!ctx) throw new Error('useAuth outside AuthProvider')
  return ctx
}

const DEV_USER: SignedInUser = { email: 'dev@localhost', firstName: 'Local', lastName: 'Dev' }

export function AuthProvider({ client, children }: { client: AuthClient; children: ReactNode }) {
  const { config, mgr } = client
  const cfg = config.mode === 'cognito' ? config : null
  const [session, setSession] = useState<Session | null>(() => (cfg ? readSession(cfg.clientId) : null))
  const [devSignedIn, setDevSignedIn] = useState(() => sessionStorage.getItem(DEV_KEY) === '1')

  useEffect(() => {
    if (!cfg) {
      setUnauthorizedHandler(() => {
        sessionStorage.removeItem(DEV_KEY)
        setDevSignedIn(false)
      })
      return
    }
    const sync = () => setSession(readSession(cfg.clientId))
    listeners.add(sync)
    // The API rejected the token (revoked, or the account was deleted): show sign-in again.
    setUnauthorizedHandler(() => writeSession(null))
    return () => { listeners.delete(sync) }
  }, [cfg])

  const finish = (r: cognito.SignInResult): SignInStep => {
    if ('challenge' in r) return { done: false, challenge: r.challenge }
    writeSession(newSession(cfg!, r.tokens, 'password'))
    return { done: true }
  }

  const value: AuthState = {
    ready: true,
    config,
    signedIn: cfg ? !!session : devSignedIn,
    user: cfg ? userOf(session) : devSignedIn ? DEV_USER : null,
    async signInWithPassword(email, password) {
      if (!cfg) {
        sessionStorage.setItem(DEV_KEY, '1')
        setDevSignedIn(true)
        return { done: true }
      }
      return finish(await cognito.passwordSignIn(cfg, email.trim(), password))
    },
    async answerChallenge(challenge, answer) {
      return finish(await cognito.answerChallenge(cfg!, challenge, answer))
    },
    async signInWithProvider(provider, returnTo = '/') {
      if (!mgr) throw new Error(`${provider} sign-in isn't set up on this site`)
      await mgr.signinRedirect({ state: { returnTo }, extraQueryParams: { identity_provider: provider } })
    },
    async completeProviderSignIn() {
      if (!mgr || !cfg) return '/'
      const u = await mgr.signinRedirectCallback()
      await mgr.removeUser()
      if (!u.refresh_token || !u.id_token) throw new Error('the sign-in service returned no session')
      writeSession(newSession(cfg, {
        idToken: u.id_token, accessToken: u.access_token, refreshToken: u.refresh_token,
        expiresIn: Math.max(60, (u.expires_at ?? 0) - Math.floor(Date.now() / 1000)),
      }, 'hosted'))
      const to = (u.state as { returnTo?: string } | undefined)?.returnTo
      return typeof to === 'string' && to.startsWith('/') && !to.startsWith('//') ? to : '/'
    },
    async signOut() {
      if (!cfg) {
        sessionStorage.removeItem(DEV_KEY)
        setDevSignedIn(false)
        return
      }
      const s = readSession(cfg.clientId)
      writeSession(null)
      if (s) await cognito.revokeToken(cfg, s.refreshToken).catch(() => undefined)
      if (s?.via === 'hosted') {
        // Also end the Hosted UI's own session, so the next social sign-in asks again.
        const back = encodeURIComponent(`${window.location.origin}/`)
        window.location.assign(`${cfg.cognitoDomain}/logout?client_id=${cfg.clientId}&logout_uri=${back}`)
      }
    },
  }

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}
