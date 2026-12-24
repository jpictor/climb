import { useEffect, useState } from 'react'
import { Link, useParams } from 'react-router-dom'
import { ApiError, publicApi } from '../api'
import { useAuth } from '../auth'
import { NotShared, ProfileHead } from '../components/ProfileHead'
import { useMe } from '../me'
import type { PublicProfilePage } from '../types'
import { ClimbTable, OwnClimbs } from './Climbs'

/** /u/:handle: your own climbs (upload, edit), or someone's public profile. */
export function ProfilePage() {
  const { handle = '' } = useParams()
  const { signedIn } = useAuth()
  const { me, loading } = useMe()
  if (signedIn && (loading || !me)) return <main className="wrap muted">Loading…</main>
  if (me?.profile && me.profile.handle === handle) return <OwnClimbs profile={me.profile} />
  return <PublicClimbs handle={handle} />
}

function PublicClimbs({ handle }: { handle: string }) {
  const [page, setPage] = useState<PublicProfilePage | null>(null)
  const [missing, setMissing] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  useEffect(() => {
    setPage(null); setMissing(false); setErr(null)
    publicApi.profile(handle)
      .then(setPage)
      .catch((e) => (e instanceof ApiError && e.status === 404 ? setMissing(true) : setErr(String(e.message || e))))
  }, [handle])

  if (missing) return <NotShared />
  if (err) return <main className="wrap"><div className="error" role="alert">{err}</div></main>
  if (!page) return <main className="wrap muted">Loading…</main>
  return (
    <main className="wrap">
      <ProfileHead name={page.profile.name} handle={handle}>
        <Link className="btn" to={`/u/${handle}/report`}>Season report</Link>
      </ProfileHead>
      <section className="panel" aria-labelledby="list-h">
        <h2 id="list-h">Climbs <span className="muted small">({page.climbs.length})</span></h2>
        <ClimbTable climbs={page.climbs} tz={page.tz} handle={handle} owner={false} empty="No analyzed climbs yet." />
      </section>
    </main>
  )
}
