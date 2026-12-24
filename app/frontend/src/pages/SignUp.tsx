import { useRef, useState, type FormEvent, type ReactNode } from 'react'
import { Link, Navigate, useNavigate, useSearchParams } from 'react-router-dom'
import { api } from '../api'
import { useAuth } from '../auth'
import { AuthCard, PasswordField, ProviderButtons } from '../components/AuthParts'
import { ProfileFields } from '../components/ProfileFields'
import * as cognito from '../cognito'
import { useMe } from '../me'
import {
  EMPTY_DRAFT, browserTz, clearPending, draftProblem, loadPending, profileInput, savePending, type ProfileDraft,
} from '../profile'

type Step = 'account' | 'verify' | 'finishing'
const enc = encodeURIComponent

/**
 * Create an account in three steps: the details (name, email, password, birth month and year, weight,
 * visibility), the code Cognito emails, then the profile, which picks the profile's address. The
 * details wait in localStorage until the profile exists, so the code can be entered later.
 */
export function SignUpPage() {
  const { config, signedIn, signInWithPassword } = useAuth()
  const { reload } = useMe()
  const navigate = useNavigate()
  const [params, setParams] = useSearchParams()
  const verifyEmail = params.get('verify')
  const startedSignedIn = useRef(signedIn)
  const [step, setStep] = useState<Step>(verifyEmail ? 'verify' : 'account')
  const [email, setEmail] = useState(verifyEmail || '')
  const [password, setPassword] = useState('')
  const [draft, setDraft] = useState<ProfileDraft>(() => loadPending(verifyEmail) ?? EMPTY_DRAFT)
  const [code, setCode] = useState('')
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<ReactNode>(null)
  const [msg, setMsg] = useState<string | null>(null)

  if (startedSignedIn.current) return <Navigate to="/" replace />

  /** Signed in by now: create the profile, then open it. */
  const finishProfile = async () => {
    setStep('finishing')
    try {
      const r = await api.createProfile({ ...profileInput(draft), weight_lb: Number(draft.weight_lb), tz: browserTz() })
      clearPending()
      await reload()
      navigate(`/u/${r.profile.handle}`, { replace: true })
    } catch {
      // The answers are still saved: the "Finish your profile" page picks them up.
      await reload()
      navigate('/welcome', { replace: true })
    }
  }

  const createAccount = async (e: FormEvent) => {
    e.preventDefault()
    setErr(null)
    const problem = draftProblem(draft) || (!email.trim() ? 'Enter your email.' : null)
      || (password.length < cognito.MIN_PASSWORD ? `Use a password of at least ${cognito.MIN_PASSWORD} characters.` : null)
    if (problem) {
      setErr(problem)
      return
    }
    setBusy(true)
    try {
      if (config.mode === 'dev') {
        await signInWithPassword(email, password)
        await finishProfile()
        return
      }
      const r = await cognito.signUp(config, {
        email: email.trim(), password, firstName: draft.first_name.trim(), lastName: draft.last_name.trim(),
      })
      savePending(email, draft)
      if (r.UserConfirmed) {
        await signInWithPassword(email, password)
        await finishProfile()
        return
      }
      setStep('verify')
      setParams({ verify: email.trim() }, { replace: true })
    } catch (ex) {
      if (ex instanceof cognito.CognitoError && ex.code === 'UsernameExistsException') {
        setErr(<>There's already an account with this email. <Link to={`/signin?email=${enc(email.trim())}`}>Sign in</Link>
          {' '}or <Link to={`/forgot?email=${enc(email.trim())}`}>reset your password</Link>.</>)
      } else {
        setErr(cognito.authMessage(ex))
      }
    } finally {
      setBusy(false)
    }
  }

  const verify = async (e: FormEvent) => {
    e.preventDefault()
    if (config.mode !== 'cognito') return
    setErr(null)
    setMsg(null)
    setBusy(true)
    try {
      try {
        await cognito.confirmSignUp(config, email, code.trim())
      } catch (ex) {
        // Confirmed already (another tab, or a second try): carry on.
        if (!(ex instanceof cognito.CognitoError && ex.code === 'NotAuthorizedException' && /confirmed/i.test(ex.message))) throw ex
      }
      if (!password) {
        // A later visit: the password isn't known here, so sign in, then "Finish your profile" asks the rest.
        navigate(`/signin?email=${enc(email)}`, {
          replace: true, state: { notice: 'Your email is confirmed. Sign in to finish setting up your profile.' },
        })
        return
      }
      const signIn = await signInWithPassword(email, password)
      if (!signIn.done) {
        navigate(`/signin?email=${enc(email)}`, { replace: true })
        return
      }
      await finishProfile()
    } catch (ex) {
      setErr(cognito.authMessage(ex))
      setStep('verify')
    } finally {
      setBusy(false)
    }
  }

  const resend = async () => {
    if (config.mode !== 'cognito') return
    setErr(null)
    try {
      await cognito.resendCode(config, email)
      setMsg(`We sent a new code to ${email}.`)
    } catch (ex) {
      setErr(cognito.authMessage(ex))
    }
  }

  if (step === 'finishing') {
    return (
      <AuthCard title="Setting up your profile" steps={[3, 3]}>
        <p className="muted" role="status">One moment…</p>
      </AuthCard>
    )
  }

  if (step === 'verify') {
    return (
      <AuthCard title="Check your email" steps={[2, 3]}
        lead={<>We sent a 6-digit code to <b>{email}</b>. Enter it here to finish creating your account.</>}
        footer={<>Wrong address? <button type="button" className="link" onClick={() => {
          setStep('account'); setCode(''); setErr(null); setMsg(null); setParams({}, { replace: true })
        }}>Start over</button></>}>
        <form onSubmit={(e) => void verify(e)}>
          <div className="field code">
            <label htmlFor="code">Code</label>
            <input id="code" type="text" inputMode="numeric" autoComplete="one-time-code" pattern="[0-9]{6}" maxLength={6}
              required value={code} onChange={(e) => setCode(e.target.value.replace(/\D/g, ''))} />
          </div>
          {msg && <div className="ok" role="status">{msg}</div>}
          {err && <div className="error" role="alert">{err}</div>}
          <button type="submit" className="primary" disabled={busy || code.length !== 6}>{busy ? 'Checking…' : 'Verify and continue'}</button>
        </form>
        <p className="alt">No email? Check your spam folder, or <button type="button" className="link" onClick={() => void resend()}>send a new code</button>.</p>
      </AuthCard>
    )
  }

  return (
    <AuthCard title="Create your account" steps={[1, 3]}
      lead="Climb shows your climbing speed, heart rate and pack load from your GPX tracks. Your profile is private unless you make it public."
      footer={<>Already have an account? <Link to="/signin">Sign in</Link></>}>
      {config.mode === 'dev' && <p className="ok small">Local development: no email is sent; this signs you in as the local dev user.</p>}
      <ProviderButtons returnTo="/" verb="Sign up" />
      <form onSubmit={(e) => void createAccount(e)} noValidate>
        <ProfileFields draft={draft} onChange={(p) => setDraft({ ...draft, ...p })} address={null} idPrefix="su"
          afterNames={(
            <>
              <div className="field">
                <label htmlFor="su-email">Email</label>
                <input id="su-email" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
              </div>
              <PasswordField label="Password" value={password} onChange={setPassword} autoComplete="new-password" hint />
            </>
          )} />
        {err && <div className="error" role="alert">{err}</div>}
        <button type="submit" className="primary" disabled={busy}>{busy ? 'Creating your account…' : 'Create account'}</button>
      </form>
    </AuthCard>
  )
}
