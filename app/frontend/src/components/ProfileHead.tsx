// The top of a profile's pages: name, address, and sharing.

import { useState, type ReactNode } from 'react'
import { Link } from 'react-router-dom'

export function ProfileHead({ name, handle, owner = false, isPublic = true, eyebrow, title, children }: {
  name: string
  handle: string
  /** Your own profile: shows whether it's public, and where to change that. */
  owner?: boolean
  isPublic?: boolean
  eyebrow?: string
  /** Page title (default: the person's name). */
  title?: string
  children?: ReactNode
}) {
  const [copied, setCopied] = useState(false)
  const url = `${window.location.origin}/u/${handle}`
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 2000)
    } catch {
      window.prompt('Copy the link:', url)
    }
  }
  return (
    <div className="profilehead">
      <div className="who-block">
        <div className="eyebrow">{eyebrow ?? (owner ? 'Your climbs' : 'Climbs')}</div>
        <h1>{title ?? name}</h1>
        <p className="address">
          <Link to={`/u/${handle}`}><code>{window.location.host}/u/{handle}</code></Link>{' '}
          {owner && (isPublic
            ? <span className="pill ok">public</span>
            : <span className="pill zero">private: only you can see it</span>)}
        </p>
      </div>
      <div className="row">
        {children}
        {isPublic && <button type="button" onClick={() => void copy()}>{copied ? 'Link copied' : 'Copy link'}</button>}
        {owner && <Link className="btn" to="/settings#profile">{isPublic ? 'Sharing' : 'Make it public'}</Link>}
      </div>
    </div>
  )
}

/** What a visitor sees for a private or unknown profile (the API answers both with the same 404). */
export function NotShared() {
  return (
    <main className="wrap">
      <section className="panel">
        <h1>Not available</h1>
        <p className="muted" style={{ marginTop: 8 }}>This profile is private or doesn't exist. Profiles that are shared
          are listed on <Link to="/people">People</Link>.</p>
      </section>
    </main>
  )
}
