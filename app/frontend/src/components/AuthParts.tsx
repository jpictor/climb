// Building blocks of the sign-in and sign-up pages.

import { useState, type ReactNode } from 'react'
import { Link } from 'react-router-dom'
import { useAuth } from '../auth'
import { MIN_PASSWORD } from '../cognito'
import { PROVIDER_LABEL } from '../config'

export function AuthCard({ title, lead, steps, children, footer }: {
  title: string
  lead?: ReactNode
  /** Progress through a multi-step flow: [current step (1-based), number of steps]. */
  steps?: [number, number]
  children: ReactNode
  footer?: ReactNode
}) {
  return (
    <main className="auth">
      <section className="panel" aria-labelledby="auth-h">
        {steps && (
          <div className="steps" aria-label={`Step ${steps[0]} of ${steps[1]}`}>
            {Array.from({ length: steps[1] }, (_, i) => <span key={i} className={i < steps[0] ? 'on' : ''} />)}
          </div>
        )}
        <h1 id="auth-h">{title}</h1>
        {lead && <p className="lead">{lead}</p>}
        {children}
      </section>
      {footer && <div className="auth-foot">{footer}</div>}
      <p className="auth-legal">
        Climb keeps your account and tracks as described in the <Link to="/privacy">privacy notice</Link>.
      </p>
    </main>
  )
}

export function PasswordField({ label, value, onChange, autoComplete, hint }: {
  label: string
  value: string
  onChange: (v: string) => void
  autoComplete: 'current-password' | 'new-password'
  hint?: boolean
}) {
  const [show, setShow] = useState(false)
  const id = `pw-${autoComplete}`
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <div className="pw">
        <input id={id} type={show ? 'text' : 'password'} value={value} autoComplete={autoComplete} required
          minLength={autoComplete === 'new-password' ? MIN_PASSWORD : undefined}
          aria-describedby={hint ? `${id}-hint` : undefined} onChange={(e) => onChange(e.target.value)} />
        <button type="button" className="link" aria-pressed={show} onClick={() => setShow(!show)}>
          {show ? 'Hide' : 'Show'}
        </button>
      </div>
      {hint && (
        <span id={`${id}-hint`} className={`hint${value.length >= MIN_PASSWORD ? ' met' : ''}`}>
          At least {MIN_PASSWORD} characters{value.length >= MIN_PASSWORD ? ' ✓' : ''}
        </span>
      )}
    </div>
  )
}

/** "Continue with Google" and friends, when the site has social sign-in set up. */
export function ProviderButtons({ returnTo, verb }: { returnTo: string; verb: string }) {
  const { config, signInWithProvider } = useAuth()
  const [err, setErr] = useState<string | null>(null)
  const providers = config.mode === 'cognito' ? config.providers : []
  if (!providers.length) return null
  return (
    <>
      <div className="providers">
        {providers.map((p) => (
          <button key={p} type="button" onClick={() => signInWithProvider(p, returnTo).catch((e) => setErr(String(e.message || e)))}>
            {verb} with {PROVIDER_LABEL[p]}
          </button>
        ))}
      </div>
      {err && <div className="error" role="alert">{err}</div>}
      <div className="or" aria-hidden="true"><span>or with your email</span></div>
    </>
  )
}

/** Only same-site paths are followed after signing in. */
export function safeReturn(to: unknown): string {
  return typeof to === 'string' && to.startsWith('/') && !to.startsWith('//') ? to : '/'
}
