import { useEffect, useRef, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { ApiError, api, publicApi } from '../api'
import { useAuth } from '../auth'
import { NotShared, ProfileHead } from '../components/ProfileHead'
import { useMe } from '../me'
import { renderReport } from '../report/renderReport'

/** The master analysis as a .txt download: every step, constant and intermediate value behind the report. */
function MasterAnalysis() {
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const download = async () => {
    setBusy(true)
    setErr(null)
    try {
      const { text, filename } = await api.masterAnalysis()
      const url = URL.createObjectURL(new Blob([text], { type: 'text/plain;charset=utf-8' }))
      const link = document.createElement('a')
      link.href = url
      link.download = filename
      document.body.appendChild(link)
      link.click()
      link.remove()
      window.setTimeout(() => URL.revokeObjectURL(url), 1000)
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <section className="master-analysis" aria-labelledby="master-h">
      <h2 id="master-h">Master analysis</h2>
      <p className="muted small">
        Every step, constant and intermediate value behind this report, with each climb's decision log and checks of
        the arithmetic, as plain text for auditing the method and the data (a person or an AI can read it). It includes
        your weight, resting heart rate and file names, so share it with care.
      </p>
      <button type="button" onClick={() => void download()} disabled={busy}>
        {busy ? 'Building it…' : 'Download the master analysis (.txt)'}
      </button>
      {err && <div className="error" role="alert">{err}</div>}
    </section>
  )
}

/** /u/:handle/report: your season report, or the one on a public profile. */
export function ReportPage() {
  const { handle = '' } = useParams()
  const navigate = useNavigate()
  const { signedIn } = useAuth()
  const { me, loading } = useMe()
  const host = useRef<HTMLDivElement>(null)
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const [data, setData] = useState<any>(null)
  const [missing, setMissing] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const waiting = signedIn && (loading || !me)
  const owner = !!me?.profile && me.profile.handle === handle

  useEffect(() => {
    if (waiting) return
    setData(null); setMissing(false); setErr(null)
    ;(owner ? api.report() : publicApi.report(handle))
      .then(setData)
      .catch((e) => (e instanceof ApiError && e.status === 404 ? setMissing(true) : setErr(String(e.message || e))))
  }, [waiting, owner, handle])

  useEffect(() => {
    if (!data || !host.current) return
    const climbHref = (id: string) => `/u/${encodeURIComponent(handle)}/climbs/${encodeURIComponent(id)}`
    return renderReport(host.current, data, { climbHref, onOpenClimb: (id) => navigate(climbHref(id)) })
  }, [data, navigate, handle])

  if (missing) return <NotShared />
  const name = owner ? me!.profile!.name : data?.profile?.name
  return (
    <main className="wrap">
      {name ? (
        <ProfileHead name={name} handle={handle} owner={owner} isPublic={owner ? me!.profile!.public : true}
          eyebrow="Alpine conditioning · from GPX tracks" title={owner ? 'Season report' : `${name}'s season report`} />
      ) : (
        <div className="pagehead"><div><div className="eyebrow">Alpine conditioning · from GPX tracks</div><h1>Season report</h1></div></div>
      )}
      {err && <div className="error" role="alert">{err}</div>}
      {!data && !err && <p className="muted">Building the report…</p>}
      <div ref={host} />
      {owner && data && <MasterAnalysis />}
    </main>
  )
}
