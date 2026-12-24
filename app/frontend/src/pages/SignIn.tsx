import { useState, type FormEvent } from 'react'
import { Link, Navigate, useLocation, useNavigate, useSearchParams } from 'react-router-dom'
import { useAuth } from '../auth'
import { AuthCard, PasswordField, ProviderButtons, safeReturn } from '../components/AuthParts'
import { CognitoError, authMessage, type Challenge } from '../cognito'

export function SignInPage() {
  const { config, signedIn, signInWithPassword, answerChallenge } = useAuth()
  const navigate = useNavigate()
  const loc = useLocation()
  const [params] = useSearchParams()
  const state = (loc.state || {}) as { returnTo?: string; notice?: string }
  const returnTo = safeReturn(state.returnTo)
  const [email, setEmail] = useState(params.get('email') || '')
  const [password, setPassword] = useState('')
  const [challenge, setChallenge] = useState<Challenge | null>(null)
  const [answer, setAnswer] = useState('')
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  if (signedIn) return <Navigate to={returnTo} replace />

  const submit = async (e: FormEvent) => {
    e.preventDefault()
    setBusy(true)
    setErr(null)
    try {
      const step = challenge ? await answerChallenge(challenge, answer.trim()) : await signInWithPassword(email, password)
      if (step.done) {
        navigate(returnTo, { replace: true })
      } else {
        setChallenge(step.challenge)
        setAnswer('')
      }
    } catch (ex) {
      const code = ex instanceof CognitoError ? ex.code : ''
      if (code === 'UserNotConfirmedException') {
        navigate(`/signup?verify=${encodeURIComponent(email.trim())}`)
      } else if (code === 'PasswordResetRequiredException') {
        navigate(`/forgot?email=${encodeURIComponent(email.trim())}`)
      } else {
        setErr(authMessage(ex))
        if (challenge && /session|took too long/i.test(authMessage(ex))) setChallenge(null)
      }
    } finally {
      setBusy(false)
    }
  }

  if (challenge) {
    const mfa = challenge.name === 'SOFTWARE_TOKEN_MFA'
    const known = mfa || challenge.name === 'NEW_PASSWORD_REQUIRED'
    return (
      <AuthCard title={mfa ? 'Enter your sign-in code' : 'Choose a new password'}
        lead={mfa ? 'Open your authenticator app and enter the 6-digit code for Climb.'
          : 'Your account was set up with a temporary password. Choose your own to continue.'}>
        <form onSubmit={(e) => void submit(e)} noValidate={!known}>
          {!known && <div className="error" role="alert">This sign-in needs a step the site doesn't support ({challenge.name}).</div>}
          {mfa ? (
            <div className="field code">
              <label htmlFor="mfa">Code</label>
              <input id="mfa" type="text" inputMode="numeric" autoComplete="one-time-code" pattern="[0-9]{6}" maxLength={6}
                required value={answer} onChange={(e) => setAnswer(e.target.value.replace(/\D/g, ''))} />
            </div>
          ) : (
            <PasswordField label="New password" value={answer} onChange={setAnswer} autoComplete="new-password" hint />
          )}
          {err && <div className="error" role="alert">{err}</div>}
          <button type="submit" className="primary" disabled={busy || !known}>{busy ? 'Checking…' : 'Continue'}</button>
        </form>
        <p className="alt"><button type="button" className="link" onClick={() => { setChallenge(null); setErr(null) }}>Start over</button></p>
      </AuthCard>
    )
  }

  return (
    <AuthCard title="Sign in" lead="Welcome back."
      footer={<>New to Climb? <Link to="/signup">Create an account</Link></>}>
      {state.notice && <div className="ok" role="status">{state.notice}</div>}
      {config.mode === 'dev' && <p className="ok small">Local development: any email and password sign you in as the local dev user.</p>}
      <ProviderButtons returnTo={returnTo} verb="Continue" />
      <form onSubmit={(e) => void submit(e)}>
        <div className="field">
          <label htmlFor="email">Email</label>
          <input id="email" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
        </div>
        <PasswordField label="Password" value={password} onChange={setPassword} autoComplete="current-password" />
        <p className="forgot"><Link to={`/forgot${email ? `?email=${encodeURIComponent(email.trim())}` : ''}`}>Forgot your password?</Link></p>
        {err && <div className="error" role="alert">{err}</div>}
        <button type="submit" className="primary" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</button>
      </form>
    </AuthCard>
  )
}
