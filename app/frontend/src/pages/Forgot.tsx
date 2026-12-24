import { useState, type FormEvent } from 'react'
import { Link, Navigate, useNavigate, useSearchParams } from 'react-router-dom'
import { useAuth } from '../auth'
import { AuthCard, PasswordField } from '../components/AuthParts'
import * as cognito from '../cognito'

/** Reset a forgotten password with a code Cognito emails, then sign in with the new one. */
export function ForgotPage() {
  const { config, signedIn, signInWithPassword } = useAuth()
  const navigate = useNavigate()
  const [params] = useSearchParams()
  const [email, setEmail] = useState(params.get('email') || '')
  const [sent, setSent] = useState(false)
  const [code, setCode] = useState('')
  const [password, setPassword] = useState('')
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  if (signedIn) return <Navigate to="/" replace />
  if (config.mode !== 'cognito') {
    return (
      <AuthCard title="Reset your password">
        <p className="muted">Local development has no passwords: <Link to="/signin">sign in</Link> with anything.</p>
      </AuthCard>
    )
  }

  const send = async (e?: FormEvent) => {
    e?.preventDefault()
    setErr(null)
    setBusy(true)
    try {
      await cognito.forgotPassword(config, email.trim())
      setSent(true)
    } catch (ex) {
      setErr(cognito.authMessage(ex))
    } finally {
      setBusy(false)
    }
  }

  const reset = async (e: FormEvent) => {
    e.preventDefault()
    setErr(null)
    if (password.length < cognito.MIN_PASSWORD) {
      setErr(`Use a password of at least ${cognito.MIN_PASSWORD} characters.`)
      return
    }
    setBusy(true)
    try {
      await cognito.confirmForgotPassword(config, email.trim(), code.trim(), password)
      const step = await signInWithPassword(email, password)
      navigate(step.done ? '/' : `/signin?email=${encodeURIComponent(email.trim())}`, { replace: true })
    } catch (ex) {
      setErr(cognito.authMessage(ex))
    } finally {
      setBusy(false)
    }
  }

  if (!sent) {
    return (
      <AuthCard title="Reset your password" lead="Enter your account's email and we'll send you a code to set a new password."
        footer={<>Remembered it? <Link to="/signin">Sign in</Link></>}>
        <form onSubmit={(e) => void send(e)}>
          <div className="field">
            <label htmlFor="fp-email">Email</label>
            <input id="fp-email" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
          </div>
          {err && <div className="error" role="alert">{err}</div>}
          <button type="submit" className="primary" disabled={busy}>{busy ? 'Sending…' : 'Send the code'}</button>
        </form>
      </AuthCard>
    )
  }

  return (
    <AuthCard title="Choose a new password"
      lead={<>If there's an account for <b>{email}</b>, we've emailed it a 6-digit code.</>}
      footer={<>Didn't get it? <button type="button" className="link" onClick={() => void send()}>Send another</button></>}>
      <form onSubmit={(e) => void reset(e)}>
        <div className="field code">
          <label htmlFor="fp-code">Code</label>
          <input id="fp-code" type="text" inputMode="numeric" autoComplete="one-time-code" pattern="[0-9]{6}" maxLength={6}
            required value={code} onChange={(e) => setCode(e.target.value.replace(/\D/g, ''))} />
        </div>
        <PasswordField label="New password" value={password} onChange={setPassword} autoComplete="new-password" hint />
        {err && <div className="error" role="alert">{err}</div>}
        <button type="submit" className="primary" disabled={busy || code.length !== 6}>{busy ? 'Saving…' : 'Save and sign in'}</button>
      </form>
    </AuthCard>
  )
}
