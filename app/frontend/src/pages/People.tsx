import { useEffect, useState } from 'react'
import { Link } from 'react-router-dom'
import { publicApi } from '../api'
import { useMe } from '../me'
import type { Person } from '../types'
import { fmtDate } from '../util'

/** Every public profile on this site. */
export function PeoplePage() {
  const { me } = useMe()
  const [people, setPeople] = useState<Person[] | null>(null)
  const [err, setErr] = useState<string | null>(null)

  useEffect(() => {
    publicApi.people().then((r) => setPeople(r.people)).catch((e) => setErr(String(e.message || e)))
  }, [])

  const mine = me?.profile
  return (
    <main className="wrap">
      <div className="pagehead">
        <div>
          <div className="eyebrow">Climb</div>
          <h1>People</h1>
        </div>
      </div>
      <p className="muted">Climbers who share their profile. Open one to see their climbs, maps and season report.</p>
      {mine && !mine.public && (
        <div className="notice" role="status">
          Your profile is private, so it isn't listed here. <Link className="btn" to="/settings#profile">Make it public</Link>
        </div>
      )}
      {err && <div className="error" role="alert">{err}</div>}
      {!people && !err && <p className="muted">Loading…</p>}
      {people && people.length === 0 && <p className="muted">Nobody has made their profile public yet.</p>}
      {people && people.length > 0 && (
        <div className="people">
          {people.map((p) => (
            <Link key={p.handle} className="person" to={`/u/${p.handle}`}>
              <div className="card">
                <div className="v">{p.name}{mine?.handle === p.handle ? <span className="muted small"> (you)</span> : null}</div>
                <div className="d">{p.climbs} climb{p.climbs === 1 ? '' : 's'}
                  {p.last_climb ? ` · latest ${fmtDate(p.last_climb, true)}` : ''}</div>
                <div className="d">/u/{p.handle}</div>
              </div>
            </Link>
          ))}
        </div>
      )}
    </main>
  )
}
