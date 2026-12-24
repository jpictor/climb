import { useEffect, useRef, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { useAuth } from '../auth'

/** Where the Cognito Hosted UI sends a social sign-in back to. */
export function AuthCallback() {
  const { completeProviderSignIn } = useAuth()
  const navigate = useNavigate()
  const [err, setErr] = useState<string | null>(null)
  const started = useRef(false)

  useEffect(() => {
    if (started.current) return // StrictMode runs effects twice; the code can only be exchanged once
    started.current = true
    const params = new URLSearchParams(window.location.search)
    if (params.get('error')) {
      setErr((params.get('error_description') || params.get('error') || '').replace(/^\w+ failed with error\s*/i, ''))
      return
    }
    completeProviderSignIn()
      .then((to) => navigate(to, { replace: true }))
      .catch((e) => setErr(String(e?.message || e)))
  }, [completeProviderSignIn, navigate])

  return (
    <main className="wrap">
      {err ? (
        <div className="error" role="alert">
          Sign-in didn't complete: {err} <Link to="/signin">Try again</Link>
        </div>
      ) : (
        <p className="muted">Signing you in…</p>
      )}
    </main>
  )
}
