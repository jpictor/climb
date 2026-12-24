// Amazon Cognito's user pool API, called straight from the browser (no SDK, no AWS credentials).
// Only calls an app client can make on its own: sign-up and its email code, password sign-in and
// its challenges, token refresh and revocation, and password reset. Passwords go from the browser
// to Cognito over TLS; Climb's API never sees them. The web client allows USER_PASSWORD_AUTH and
// refresh (app/infra/climb_infra/auth_stack.py).
// https://docs.aws.amazon.com/cognito-user-identity-pools/latest/APIReference/Welcome.html

import type { CognitoConfig } from './config'

/** The user pool's password policy: length only (auth_stack.py sets min_length=10). */
export const MIN_PASSWORD = 10

export class CognitoError extends Error {
  code: string
  constructor(code: string, message: string) {
    super(message)
    this.code = code
  }
}

export interface Tokens {
  idToken: string
  accessToken: string
  /** Only from sign-in, not from a refresh. */
  refreshToken?: string
  /** Seconds the access and ID tokens are valid for. */
  expiresIn: number
}

/** A sign-in step still to answer: a TOTP code, or a new password for an account an operator created. */
export interface Challenge {
  name: string
  session: string
  username: string
}

export type SignInResult = { tokens: Tokens } | { challenge: Challenge }

interface AuthResponse {
  AuthenticationResult?: { AccessToken: string; IdToken: string; RefreshToken?: string; ExpiresIn: number }
  ChallengeName?: string
  Session?: string
  ChallengeParameters?: Record<string, string>
}

async function idp<T>(cfg: CognitoConfig, action: string, body: Record<string, unknown>): Promise<T> {
  let res: Response
  try {
    res = await fetch(`https://cognito-idp.${cfg.region}.amazonaws.com/`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/x-amz-json-1.1',
        'X-Amz-Target': `AWSCognitoIdentityProviderService.${action}`,
      },
      body: JSON.stringify({ ClientId: cfg.clientId, ...body }),
    })
  } catch {
    throw new CognitoError('NetworkError', "Couldn't reach the sign-in service. Check your connection and try again.")
  }
  const data = (await res.json().catch(() => ({}))) as Record<string, unknown>
  if (!res.ok) {
    const type = String(data.__type || data.code || 'Error')
    throw new CognitoError(type.split('#').pop() || type, String(data.message || data.Message || `HTTP ${res.status}`))
  }
  return data as T
}

function toResult(r: AuthResponse, username: string): SignInResult {
  const a = r.AuthenticationResult
  if (a) return { tokens: { idToken: a.IdToken, accessToken: a.AccessToken, refreshToken: a.RefreshToken, expiresIn: a.ExpiresIn } }
  const p = r.ChallengeParameters || {}
  return { challenge: { name: r.ChallengeName || 'UNKNOWN', session: r.Session || '', username: p.USER_ID_FOR_SRP || p.USERNAME || username } }
}

export function signUp(cfg: CognitoConfig, a: { email: string; password: string; firstName: string; lastName: string }) {
  return idp<{ UserConfirmed: boolean; UserSub: string }>(cfg, 'SignUp', {
    Username: a.email,
    Password: a.password,
    UserAttributes: [
      { Name: 'email', Value: a.email },
      { Name: 'given_name', Value: a.firstName },
      { Name: 'family_name', Value: a.lastName },
    ],
  })
}

export const confirmSignUp = (cfg: CognitoConfig, email: string, code: string) =>
  idp<unknown>(cfg, 'ConfirmSignUp', { Username: email, ConfirmationCode: code })

export const resendCode = (cfg: CognitoConfig, email: string) =>
  idp<unknown>(cfg, 'ResendConfirmationCode', { Username: email })

export async function passwordSignIn(cfg: CognitoConfig, email: string, password: string): Promise<SignInResult> {
  const r = await idp<AuthResponse>(cfg, 'InitiateAuth', {
    AuthFlow: 'USER_PASSWORD_AUTH', AuthParameters: { USERNAME: email, PASSWORD: password },
  })
  return toResult(r, email)
}

/** Answer SOFTWARE_TOKEN_MFA with a 6-digit code, or NEW_PASSWORD_REQUIRED with a new password. */
export async function answerChallenge(cfg: CognitoConfig, c: Challenge, answer: string): Promise<SignInResult> {
  const responses = c.name === 'SOFTWARE_TOKEN_MFA'
    ? { USERNAME: c.username, SOFTWARE_TOKEN_MFA_CODE: answer }
    : { USERNAME: c.username, NEW_PASSWORD: answer }
  const r = await idp<AuthResponse>(cfg, 'RespondToAuthChallenge', {
    ChallengeName: c.name, Session: c.session, ChallengeResponses: responses,
  })
  return toResult(r, c.username)
}

export async function refreshTokens(cfg: CognitoConfig, refreshToken: string): Promise<Tokens> {
  const r = await idp<AuthResponse>(cfg, 'InitiateAuth', {
    AuthFlow: 'REFRESH_TOKEN_AUTH', AuthParameters: { REFRESH_TOKEN: refreshToken },
  })
  const res = toResult(r, '')
  if (!('tokens' in res)) throw new CognitoError('NotAuthorizedException', 'The session has ended.')
  return res.tokens
}

export const forgotPassword = (cfg: CognitoConfig, email: string) =>
  idp<unknown>(cfg, 'ForgotPassword', { Username: email })

export const confirmForgotPassword = (cfg: CognitoConfig, email: string, code: string, password: string) =>
  idp<unknown>(cfg, 'ConfirmForgotPassword', { Username: email, ConfirmationCode: code, Password: password })

/** Ends the session everywhere it's used (the client has token revocation on). */
export const revokeToken = (cfg: CognitoConfig, refreshToken: string) =>
  idp<unknown>(cfg, 'RevokeToken', { Token: refreshToken })

const TOO_MANY = 'Too many attempts. Wait a few minutes and try again.'

/** What to tell the person, in the site's words. */
export function authMessage(e: unknown): string {
  if (!(e instanceof CognitoError)) return e instanceof Error ? e.message : String(e)
  switch (e.code) {
    case 'UsernameExistsException':
      return 'There is already an account with this email. Sign in instead, or reset your password.'
    case 'InvalidPasswordException':
      return `Use a password of at least ${MIN_PASSWORD} characters.`
    case 'CodeMismatchException':
      return "That code isn't right. Check the email and try again."
    case 'ExpiredCodeException':
      return 'That code has expired. Send yourself a new one.'
    case 'NotAuthorizedException':
      if (/attempts exceeded/i.test(e.message)) return TOO_MANY
      if (/disabled/i.test(e.message)) return 'This account is turned off. Contact us if you think that is a mistake.'
      if (/session/i.test(e.message)) return 'That took too long. Start again.'
      return 'Incorrect email or password.'
    case 'UserNotFoundException':
      return 'Incorrect email or password.'
    case 'LimitExceededException':
    case 'TooManyRequestsException':
    case 'TooManyFailedAttemptsException':
      return TOO_MANY
    case 'CodeDeliveryFailureException':
      return "We couldn't send the email. Check the address and try again."
    case 'UserLambdaValidationException':
      // The sign-up cap (app/backend/climb_auth/pre_sign_up.py): Cognito prefixes "PreSignUp failed with error".
      return e.message.replace(/^\w+ failed with error\s*/i, '').replace(/\.?\s*$/, '.')
    default:
      return e.message
  }
}
