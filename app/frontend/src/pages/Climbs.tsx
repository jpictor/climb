import { useCallback, useEffect, useRef, useState, type DragEvent, type ReactNode } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { api, uploadGpx } from '../api'
import type { Climb, Profile, PublicClimb } from '../types'
import { FLAG_LABEL, flagClass, fmt, fmtDate, fmtHours, fmtInt, fmtSpan, niceLabel, packFromName, timeOut } from '../util'
import { ProfileHead } from '../components/ProfileHead'

interface Pending {
  key: string
  file: File
  label: string
  pack: number
  state: 'ready' | 'uploading' | 'done' | 'error'
  message?: string
}

const STATUS_TEXT: Record<string, string> = {
  UPLOADING: 'Uploading', PROCESSING: 'Processing', READY: 'Ready', FAILED: 'Failed',
}

function UploadPanel({ onUploaded, empty }: { onUploaded: () => void; empty: boolean }) {
  const [queue, setQueue] = useState<Pending[]>([])
  const [expanded, setExpanded] = useState(empty)
  const [over, setOver] = useState(false)
  const [busy, setBusy] = useState(false)
  const inputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    if (empty) setExpanded(true)
  }, [empty])

  const add = (files: FileList | File[]) => {
    setExpanded(true)
    const items: Pending[] = []
    for (const f of Array.from(files)) {
      if (!f.name.toLowerCase().endsWith('.gpx')) continue
      items.push({
        key: `${f.name}-${f.size}-${f.lastModified}`,
        file: f,
        label: niceLabel(f.name.replace(/\.gpx$/i, '')),
        pack: packFromName(f.name),
        state: 'ready',
      })
    }
    setQueue((q) => [...q.filter((x) => x.state !== 'done'), ...items.filter((i) => !q.some((x) => x.key === i.key))])
  }

  const onDrop = (e: DragEvent) => {
    e.preventDefault()
    setOver(false)
    add(e.dataTransfer.files)
  }

  const update = (key: string, patch: Partial<Pending>) =>
    setQueue((q) => q.map((x) => (x.key === key ? { ...x, ...patch } : x)))

  const uploadAll = async () => {
    setBusy(true)
    for (const item of queue.filter((x) => x.state === 'ready' || x.state === 'error')) {
      update(item.key, { state: 'uploading', message: undefined })
      try {
        await uploadGpx(item.file, item.pack, item.label)
        update(item.key, { state: 'done' })
        onUploaded()
      } catch (e) {
        update(item.key, { state: 'error', message: e instanceof Error ? e.message : String(e) })
      }
    }
    setBusy(false)
  }

  const waiting = queue.filter((x) => x.state === 'ready' || x.state === 'error').length

  const open = empty || expanded || queue.length > 0
  return (
    <section className={`panel upload-panel${open ? ' open' : ''}`} aria-labelledby="upload-h"
      onDragEnter={(e) => {
        if (Array.from(e.dataTransfer.types).includes('Files')) {
          setExpanded(true)
          setOver(true)
        }
      }}>
      <div className="upload-head">
        <div>
          <h2 id="upload-h">Add climbs</h2>
          {!open && <p className="muted small">Upload one or more GPX tracks. You can check names and pack weights before uploading.</p>}
        </div>
        {!empty && queue.length === 0 && (
          <button type="button" className={open ? '' : 'primary'} aria-expanded={open} aria-controls="upload-body"
            onClick={() => setExpanded((value) => !value)}>
            {open ? 'Close uploader' : 'Add GPX files'}
          </button>
        )}
      </div>
      <div id="upload-body" hidden={!open}>
        <div
          className={`drop${over ? ' over' : ''}`}
          onDragOver={(e) => { e.preventDefault(); setOver(true) }}
          onDragLeave={() => setOver(false)}
          onDrop={onDrop}
        >
          <p><strong>Drop GPX files here</strong> or{' '}
            <button type="button" className="link" onClick={() => inputRef.current?.click()}>choose files</button>.
          </p>
          <p className="small">Pack weight is read from names like <code>Mt_Si_40_lbs_Pack.gpx</code>. Check it before uploading.</p>
          <input ref={inputRef} type="file" accept=".gpx,application/gpx+xml" multiple hidden
            onChange={(e) => { if (e.target.files) add(e.target.files); e.target.value = '' }} />
        </div>
      {queue.length > 0 && (
        <div className="queue tablewrap">
          <table className="data">
            <thead>
              <tr><th className="l">File</th><th className="l">Name</th><th>Pack (lb)</th><th className="l">Status</th><th /></tr>
            </thead>
            <tbody>
              {queue.map((item) => (
                <tr key={item.key}>
                  <td className="l small">{item.file.name}</td>
                  <td className="l">
                    <input type="text" aria-label={`Name for ${item.file.name}`} value={item.label} maxLength={120}
                      disabled={item.state === 'uploading' || item.state === 'done'}
                      onChange={(e) => update(item.key, { label: e.target.value })} />
                  </td>
                  <td>
                    <input type="number" aria-label={`Pack weight for ${item.file.name}`} min={0} max={150} step={1}
                      value={item.pack} disabled={item.state === 'uploading' || item.state === 'done'}
                      onChange={(e) => update(item.key, { pack: Math.max(0, Math.min(150, Number(e.target.value) || 0)) })} />
                  </td>
                  <td className="l small" aria-live="polite">
                    {item.state === 'ready' && 'Ready to upload'}
                    {item.state === 'uploading' && 'Uploading…'}
                    {item.state === 'done' && <span className="up">Uploaded</span>}
                    {item.state === 'error' && <span className="down">{item.message}</span>}
                  </td>
                  <td>
                    {item.state !== 'uploading' && item.state !== 'done' && (
                      <button type="button" className="link" onClick={() => setQueue((q) => q.filter((x) => x.key !== item.key))}>
                        Remove
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <div className="row" style={{ marginTop: 12 }}>
            <button type="button" className="primary" onClick={() => void uploadAll()} disabled={busy || waiting === 0}>
              {busy ? 'Uploading…' : `Upload ${waiting} file${waiting === 1 ? '' : 's'}`}
            </button>
          </div>
        </div>
      )}
      </div>
    </section>
  )
}

function TerrainStatus({ c }: { c: Climb }) {
  const l = c.labels
  const n = l?.terrain.length || 0
  if (l?.reviewed) return <span className="pill ok" title="Terrain marked">{n ? `✓ ${n} mark${n === 1 ? '' : 's'}` : '✓ all trail'}</span>
  if (n) return <span className="pill flag" title="Terrain marking not finished">{n} mark{n === 1 ? '' : 's'}</span>
  return <span className="muted small">–</span>
}

/**
 * The climbs table. Visitors (owner false) get analyzed climbs only, so the status and terrain-marking
 * columns are the owner's.
 */
export function ClimbTable({ climbs, tz, handle, owner, empty }: {
  climbs: (Climb | PublicClimb)[]
  tz: string | undefined
  handle: string
  owner: boolean
  empty: ReactNode
}) {
  const navigate = useNavigate()
  const [showColumns, setShowColumns] = useState(false)
  if (climbs.length === 0) return <p className="muted">{empty}</p>
  const path = (id: string) => `/u/${handle}/climbs/${id}`
  const open = (id: string) => navigate(path(id))
  return (
    <div className={`climb-list${showColumns ? ' show-columns' : ''}`}>
      <div className="climb-compact">
        {climbs.map((c) => {
          const m = c.metrics
          const span = m ? timeOut(m, tz) : null
          return (
            <article className="climb-compact-card" key={c.id}>
              <div className="climb-compact-head">
                <div>
                  <div className="small muted">{fmtDate(c.date)}</div>
                  <Link className="climb-link" to={path(c.id)}>{c.label}</Link>
                </div>
                {owner && <span className={`status ${c.status}`}>{STATUS_TEXT[c.status]}</span>}
              </div>
              <dl>
                <div><dt>Time</dt><dd>{fmtHours(span?.hours)}</dd></div>
                <div><dt>Gain</dt><dd>{m && m.kind === 'ascent' ? `${fmtInt(m.ascent_gain ?? m.moving_gain)} ft` : '–'}</dd></div>
                <div><dt>VAM</dt><dd>{m?.moving_vam != null ? `${fmtInt(m.moving_vam)} ft/h` : '–'}</dd></div>
              </dl>
              {owner && c.status !== 'READY' && c.error && <div className="down small">{c.error}</div>}
              {owner && (c as Climb).reanalysis?.state === 'queued' && <div className="muted small">Re-analyzing with current results still shown</div>}
            </article>
          )
        })}
      </div>
      <button type="button" className="climb-table-toggle" aria-expanded={showColumns} aria-controls="climb-full-table"
        onClick={() => setShowColumns((value) => !value)}>
        {showColumns ? 'Hide all columns' : 'All columns'}
      </button>
      <div id="climb-full-table" className="tablewrap climb-table-region">
        <table className="data">
          <thead>
            <tr>
              <th className="l">Date</th><th className="l">Climb</th><th className="l">Time</th><th>Total</th>
              <th>Pack</th><th>Gain ft</th><th>Miles</th><th>VAM</th>
              <th>HR</th><th>Net econ</th><th>Load-adj</th>
              {owner && <><th className="l">Terrain</th><th className="l">Status</th></>}
              <th className="l">Notes</th>
            </tr>
          </thead>
          <tbody>
            {climbs.map((c) => {
              const m = c.metrics
              const span = m ? timeOut(m, tz) : null
              return (
                <tr key={c.id} className="clickable" onClick={(e) => {
                  if ((e.target as HTMLElement).closest('a, button, input, select, textarea, [role="button"]')) return
                  open(c.id)
                }}>
                  <td className="l">{fmtDate(c.date)}</td>
                  <td className="l wrap"><Link className="climb-link" to={path(c.id)}>{c.label}</Link></td>
                  <td className="l">{fmtSpan(span)}</td>
                  <td>{fmtHours(span?.hours)}</td>
                  <td>{c.pack_weight ? <span className="pill load">{c.pack_weight} lb</span> : <span className="pill zero">—</span>}</td>
                  <td>{m && m.kind === 'ascent' ? fmtInt(m.ascent_gain ?? m.moving_gain) : '–'}</td>
                  <td>{fmt(m?.distance_mi, 1)}</td>
                  <td>{fmtInt(m?.moving_vam)}</td>
                  <td>{fmt(m?.mean_moving_hr)}</td>
                  <td>{fmt(m?.net_economy, 1)}</td>
                  <td>{fmt(m?.load_net_economy, 1)}</td>
                  {owner && (
                    <>
                      <td className="l"><TerrainStatus c={c as Climb} /></td>
                      <td className="l"><span className={`status ${c.status}`}>{STATUS_TEXT[c.status]}</span>
                        {(c as Climb).reanalysis?.state === 'queued' && <span className="muted small"> · re-analyzing</span>}</td>
                    </>
                  )}
                  <td className="l wrap">
                    {owner && c.error && <span className="down small">{c.error}</span>}
                    {m && m.kind !== 'ascent' && <span className="pill zero">{m.kind}</span>}
                    {(m?.flags || []).map((f) => <span key={f} className={`pill ${flagClass(f)}`}>{FLAG_LABEL[f] || f}</span>)}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </div>
  )
}

/** Your own profile page: upload, the full table, re-analysis. */
export function OwnClimbs({ profile }: { profile: Profile }) {
  const [climbs, setClimbs] = useState<Climb[] | null>(null)
  const [current, setCurrent] = useState<string | null>(null)
  const [tz, setTz] = useState<string | undefined>(undefined)
  const [err, setErr] = useState<string | null>(null)

  const load = useCallback(() => {
    api.listClimbs()
      .then((r) => { setClimbs(r.climbs); setCurrent(r.analyzer_version ?? null); setTz(r.settings?.tz); setErr(null) })
      .catch((e) => setErr(String(e.message || e)))
  }, [])

  // Outdated climbs (from another analyzer build), by where their re-analysis stands. Each deploy that
  // changes the analyzer re-analyzes them on its own; the button is for any it missed.
  const outdated = (climbs || []).filter((c) => c.outdated)
  const requeueing = outdated.filter((c) => c.reanalysis?.state === 'queued').length
  const kept = outdated.filter((c) => c.reanalysis?.state === 'failed').length
  const waiting = outdated.length - requeueing - kept
  const reprocessAll = async () => {
    try {
      await api.reprocessAll(true)   // the climbs then show as being re-analyzed (above)
      load()
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    }
  }

  useEffect(load, [load])

  // Poll while anything is still uploading, processing or being re-analyzed.
  const busy = (climbs || []).some((c) => c.status === 'UPLOADING' || c.status === 'PROCESSING') || requeueing > 0
  useEffect(() => {
    if (!busy) return
    const t = window.setInterval(load, 2500)
    return () => window.clearInterval(t)
  }, [busy, load])

  return (
    <main className="wrap">
      <ProfileHead name={profile.name} handle={profile.handle} owner isPublic={profile.public} />
      <UploadPanel onUploaded={load} empty={climbs?.length === 0} />
      {requeueing > 0 && (
        <div className="notice" role="status">
          Re-analyzing {requeueing} climb{requeueing === 1 ? '' : 's'} with the latest analyzer ({current}).
          {requeueing === 1 ? ' It shows its' : ' They show their'} current results until the new ones are ready.
        </div>
      )}
      {waiting > 0 && requeueing === 0 && (
        <div className="notice" role="status">
          {waiting} climb{waiting === 1 ? ' was' : 's were'} analyzed with an earlier version of the analyzer.
          <button type="button" onClick={() => void reprocessAll()}>Re-analyze {waiting === 1 ? 'it' : 'them'} with {current}</button>
        </div>
      )}
      {kept > 0 && (
        <div className="notice" role="status">
          The latest analyzer ({current}) couldn't re-analyze {kept} climb{kept === 1 ? '' : 's'}, so
          {kept === 1 ? ' it keeps its' : ' they keep their'} earlier results. Each one says why.
        </div>
      )}

      <section className="panel" aria-labelledby="list-h">
        <h2 id="list-h">All climbs {climbs ? <span className="muted small">({climbs.length})</span> : null}</h2>
        {err && <div className="error" role="alert">{err}</div>}
        {!climbs && !err && <p className="muted">Loading…</p>}
        {climbs && (
          <ClimbTable climbs={climbs} tz={tz} handle={profile.handle} owner
            empty="No climbs yet. Drop a GPX file above to get started." />
        )}
      </section>
    </main>
  )
}
