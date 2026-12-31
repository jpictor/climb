import { Suspense, lazy, useCallback, useEffect, useState } from 'react'
import { Link, useNavigate, useParams } from 'react-router-dom'
import { ApiError, api, publicApi } from '../api'
import { useAuth } from '../auth'
import { BinsChart } from '../components/BinsChart'
import { NotShared } from '../components/ProfileHead'
import { ProfileChart } from '../components/ProfileChart'
import { useMe } from '../me'

// The map (Leaflet) loads only when a climb page is opened.
const TerrainEditor = lazy(() => import('../components/TerrainEditor').then((m) => ({ default: m.TerrainEditor })))
const TerrainView = lazy(() => import('../components/TerrainView').then((m) => ({ default: m.TerrainView })))
const WeatherPanel = lazy(() => import('../components/WeatherPanel').then((m) => ({ default: m.WeatherPanel })))
import type { Climb, ClimbDetail, LightPhase, WeatherCompact } from '../types'
import type { WeatherView } from '../weather'
import { FLAG_LABEL, flagClass, fmt, fmtDate, fmtHours, fmtInt, fmtSpan, signed, timeOut } from '../util'

function Card({ k, v, d }: { k: string; v: string; d?: string }) {
  return (
    <div className="card">
      <div className="k">{k}</div>
      <div className="v">{v}</div>
      {d && <div className="d">{d}</div>}
    </div>
  )
}

function TimeBar({ d }: { d: ClimbDetail }) {
  const filled = d.filled_moving_hr || 0
  const parts = [
    { k: 'moving', v: Math.max(0, (d.moving_hr || 0) - filled), c: '#5bd1ff' },
    { k: 'moving, watch paused (filled in)', v: filled, c: '#9b7bff' },
    { k: 'stopped', v: d.stopped_hr || 0, c: '#ffd166' },
    { k: 'recording paused', v: d.paused_hr || 0, c: '#5b7286' },
    { k: 'no elevation', v: d.no_elevation_hr || 0, c: '#ff6b7a' },
  ].filter((p) => p.v > 0.005)
  const total = parts.reduce((s, p) => s + p.v, 0) || 1
  return (
    <>
      <div className="timebar" role="img" aria-label="How the ascent time was spent">
        {parts.map((p) => <span key={p.k} style={{ width: `${(p.v / total) * 100}%`, background: p.c }} />)}
      </div>
      <div className="legendrow">
        {parts.map((p) => <span key={p.k}><i style={{ background: p.c }} />{p.k} {fmtHours(p.v)}</span>)}
      </div>
    </>
  )
}

function lightText(b: LightPhase | null) {
  if (!b) return '–'
  if (!b.sun_down_pct) return 'all in daylight'
  return `sun down ${b.sun_down_pct}% (${Math.round(b.twilight_min)} min twilight, ${Math.round(b.dark_min)} min dark)`
}

function LabelBadges({ climb }: { climb: Climb }) {
  const labels = climb.labels, derived = labels?.derived
  if (!labels || !derived) return null
  const technical = ['scramble', 'talus', 'offtrail'].reduce((sum, k) => sum + (derived.terrain.shares[k] || 0), 0)
  const snow = derived.surface.shares.snow || 0
  const snowshoes = derived.travel_mode.shares.snowshoes || 0
  const surfaceFill = derived.surface.filled_overlap_minutes.snow || 0
  const modeFill = derived.travel_mode.filled_overlap_minutes.snowshoes || 0
  const facts = [
    technical > 0 && `technical base ${Math.round(technical * 100)}%`,
    (snow > 0 || derived.surface.reviewed) && `snow ${Math.round(snow * 100)}% of ascent moving time`,
    (snowshoes > 0 || derived.travel_mode.reviewed) && `snowshoes ${Math.round(snowshoes * 100)}%`,
    `surface ${derived.surface.provenance.replace('-', ' ')}`,
    `equipment ${derived.travel_mode.provenance.replace('-', ' ')}`,
    surfaceFill > .5 && `${Math.round(surfaceFill)} min snow filled across watch pauses`,
    modeFill > .5 && `${Math.round(modeFill)} min snowshoe travel filled across watch pauses`,
  ].filter((v): v is string => !!v)
  return <>{facts.map((fact) => <span key={fact} className="pill label-fact">{fact}</span>)}</>
}

function Notes({ d }: { d: ClimbDetail }) {
  const items = (d.sanity_issues || []).map((s) => {
    const warn = s.startsWith('WARNING')
    return { warn, text: s.replace(/^(INFO|WARNING|ERROR):\s*/, '') }
  })
  if (!items.length) return <p className="muted small">Nothing unusual in this track.</p>
  return (
    <ul className="plain">
      {items.map((n, i) => <li key={i} style={n.warn ? { color: '#ffd166' } : undefined}>{n.text}</li>)}
    </ul>
  )
}

/** /u/:handle/climbs/:id: your own climb (editing, terrain marking), or a climb on a public profile. */
export function ClimbPage() {
  const { handle = '', id = '' } = useParams()
  const { signedIn } = useAuth()
  const { me, loading } = useMe()
  if (signedIn && (loading || !me)) return <main className="wrap muted">Loading…</main>
  const owner = !!me?.profile && me.profile.handle === handle
  return <ClimbDetailView key={`${handle}/${id}/${owner}`} handle={handle} id={id} owner={owner} />
}

function ClimbDetailView({ handle, id, owner }: { handle: string; id: string; owner: boolean }) {
  const navigate = useNavigate()
  const [climb, setClimb] = useState<Climb | null>(null)
  const [detail, setDetail] = useState<ClimbDetail | null>(null)
  const [current, setCurrent] = useState<string | null>(null)
  const [tz, setTz] = useState<string | undefined>(undefined)
  const [ownerName, setOwnerName] = useState<string | null>(null)
  const [missing, setMissing] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const [editing, setEditing] = useState(false)
  const [label, setLabel] = useState('')
  const [pack, setPack] = useState(0)
  const [saving, setSaving] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [reprocessing, setReprocessing] = useState(false)
  const [weatherView, setWeatherView] = useState<WeatherView>({ snapshot: null, layer: 'snow', show: true })

  const loadWeather = useCallback(async () => {
    const r = await api.getWeather(id)
    setWeatherView((v) => ({ ...v, snapshot: r.snapshot }))
    setClimb((c) => c && { ...c, weather: r.weather })
    return r.snapshot
  }, [id])
  const setWeather = useCallback((weather: WeatherCompact | null) => setClimb((c) => c && { ...c, weather }), [])

  const load = useCallback(() => {
    const req = owner
      ? api.getClimb(id).then((r) => ({ climb: r.climb, detail: r.detail, current: r.analyzer_version ?? null, tz: r.settings?.tz, name: null }))
      : publicApi.climb(handle, id).then((r) => ({ climb: r.climb as unknown as Climb, detail: r.detail, current: null, tz: r.tz, name: r.profile.name }))
    req
      .then((r) => {
        setClimb(r.climb); setDetail(r.detail); setCurrent(r.current); setTz(r.tz); setOwnerName(r.name); setErr(null)
      })
      .catch((e) => {
        if (e instanceof ApiError && e.status === 404) setMissing(true)
        else setErr(String(e.message || e))
      })
  }, [id, handle, owner])
  useEffect(load, [load])

  const pending = owner && climb && (climb.status === 'UPLOADING' || climb.status === 'PROCESSING')
  // Being re-analyzed in the background: the results on show stay until the new ones replace them.
  const refreshing = owner && climb?.outdated && climb.reanalysis?.state === 'queued'
  useEffect(() => {
    if (!pending && !refreshing) return
    const t = window.setInterval(load, pending ? 2000 : 4000)
    return () => window.clearInterval(t)
  }, [pending, refreshing, load])

  const startEdit = () => {
    if (!climb) return
    setLabel(climb.label)
    setPack(climb.pack_weight)
    setEditing(true)
  }
  const save = async () => {
    setSaving(true)
    try {
      await api.patchClimb(id, { label, pack_weight_lb: pack })
      setEditing(false)
      load()
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(false)
    }
  }
  const remove = async () => {
    if (!climb || deleting || !window.confirm(`Delete "${climb.label}"? The GPX file and its results are removed for good.`)) return
    setDeleting(true)
    setErr(null)
    try {
      await api.deleteClimb(id)
      navigate(`/u/${handle}`, { replace: true })
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setDeleting(false)
    }
  }
  const reprocess = async () => {
    if (reprocessing) return
    // A climb whose background re-analysis failed still has its earlier results; this would replace them.
    if (climb?.reanalysis?.state === 'failed' && !window.confirm('The latest analyzer couldn\'t analyze this track last '
      + 'time. If it fails again, this climb shows the error instead of its current results. Re-analyze anyway?')) return
    setReprocessing(true)
    setErr(null)
    try {
      await api.reprocess(id)
      load()
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setReprocessing(false)
    }
  }
  const download = async () => {
    try {
      const r = await api.gpxLink(id)
      window.location.assign(r.url)
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    }
  }

  if (missing && !owner) return <NotShared />
  if (missing) return <main className="wrap"><div className="error" role="alert">This climb was not found.</div><Link to={`/u/${handle}`}>Back to your climbs</Link></main>
  if (err && !climb) return <main className="wrap"><div className="error" role="alert">{err}</div><Link to={`/u/${handle}`}>Back to the climbs</Link></main>
  if (!climb) return <main className="wrap muted">Loading…</main>
  const d = detail
  const ascent = d?.kind === 'ascent'
  const span = d ? timeOut(d, tz) : timeOut(climb.metrics || {}, tz)
  // What the results on show come from, when they're outdated (only the code may have changed, not the version).
  const from = climb.analyzer_version && climb.analyzer_version !== current
    ? `${climb.analyzer_version}, an earlier version of the analyzer`
    : `an earlier build of the ${current ?? 'current'} analyzer`

  return (
    <main className="wrap">
      <p className="small"><Link to={`/u/${handle}`}>← {owner ? 'All your climbs' : `${ownerName ?? 'All'}'s climbs`}</Link></p>
      <div className="pagehead">
        <div style={{ flex: 1 }}>
          <div className="eyebrow">
            {fmtDate(climb.date, true)}
            {span && <span className="times"> · {fmtSpan(span)}{span.hours != null ? ` · ${fmtHours(span.hours)} total` : ''}</span>}
          </div>
          {editing ? (
            <div className="edit-inline">
              <input type="text" aria-label="Climb name" value={label} maxLength={120} onChange={(e) => setLabel(e.target.value)} />
              <label className="field">Pack (lb)
                <input type="number" min={0} max={150} value={pack} onChange={(e) => setPack(Math.max(0, Math.min(150, Number(e.target.value) || 0)))} />
              </label>
              <button type="button" className="primary" onClick={() => void save()} disabled={saving || !label.trim()}>Save</button>
              <button type="button" onClick={() => setEditing(false)}>Cancel</button>
            </div>
          ) : (
            <h1>{climb.label}</h1>
          )}
          <div className="small muted" style={{ marginTop: 6 }}>
            {owner && climb.filename && <>{climb.filename} · </>}
            {climb.pack_weight ? <span className="pill load">{climb.pack_weight} lb pack</span> : 'no pack'}{' '}
            {(d?.flags || []).map((f) => <span key={f} className={`pill ${flagClass(f)}`}>{FLAG_LABEL[f] || f}</span>)}
            <LabelBadges climb={climb} />
            {climb.analyzer_version && <> · analyzer {climb.analyzer_version}</>}
          </div>
        </div>
        {owner && !editing && (
          <div className="row">
            <button type="button" onClick={startEdit} disabled={deleting || reprocessing}>Edit name or pack</button>
            <button type="button" onClick={() => void reprocess()} disabled={!!pending || deleting || reprocessing}>
              {reprocessing ? 'Re-analyzing…' : 'Re-analyze'}
            </button>
            <button type="button" onClick={() => void download()} disabled={climb.status === 'UPLOADING' || deleting}>Download GPX</button>
            <button type="button" className="danger" onClick={() => void remove()} disabled={deleting || reprocessing}>
              {deleting ? 'Deleting…' : 'Delete'}
            </button>
          </div>
        )}
      </div>
      {err && <div className="error" role="alert">{err}</div>}
      {owner && climb.status === 'READY' && climb.outdated && (
        <div className="notice" role="status">
          {refreshing ? (
            <>This climb is being re-analyzed with the latest analyzer ({current}). Until that's done, its results
              are from {from}. The page updates on its own.</>
          ) : climb.reanalysis?.state === 'failed' ? (
            <>The latest analyzer ({current}) couldn't re-analyze this track: {climb.reanalysis.error}. Its results
              are from {from}.</>
          ) : (
            <>This climb's results are from {from}.
              <button type="button" onClick={() => void reprocess()} disabled={reprocessing || deleting}>
                {reprocessing ? 'Re-analyzing…' : `Re-analyze with ${current}`}
              </button></>
          )}
        </div>
      )}

      {pending && <div className="panel"><p className="muted">This track is {climb.status === 'UPLOADING' ? 'uploading' : 'being analyzed'}… the page updates on its own.</p></div>}
      {climb.status === 'FAILED' && (
        <div className="error" role="alert">This track couldn't be analyzed: {climb.error}</div>
      )}

      {d && (
        <>
          <div className="cards">
            {ascent ? (
              <>
                <Card k="Moving VAM" v={`${fmtInt(d.moving_vam)} ft/h`} d={`elapsed ${fmtInt(d.elapsed_vam)} ft/h`} />
                {d.pack_weight > 0 && <Card k="Load-adjusted VAM" v={`${fmtInt(d.load_vam)} ft/h`} d={`× ${d.load_factor.toFixed(3)} for the pack`} />}
                <Card k="Net economy" v={fmt(d.net_economy, 1)}
                  d={d.rest_hr != null ? `ft/h per bpm above ${d.rest_hr} resting` : 'ft/h per bpm above resting'} />
                {d.pack_weight > 0 && <Card k="Load-adj net economy" v={fmt(d.load_net_economy, 1)} d="scaled for pack weight" />}
                <Card k="Moving heart rate" v={d.mean_moving_hr != null ? `${fmt(d.mean_moving_hr)} bpm` : '–'} />
                <Card k="Climbed" v={`${fmtInt(d.ascent_gain ?? d.moving_gain)} ft`}
                  d={`${fmtInt(d.start_ele)} → ${fmtInt(d.summit_ele)} ft${d.filled_gain ? ` · ${fmtInt(d.filled_gain)} filled in` : ''}`} />
                <Card k="Total time" v={fmtHours(span?.hours ?? d.total_elapsed_hr)} d={`${fmtSpan(span)} · start to finish`} />
                <Card k="Ascent time" v={fmtHours(d.ascent_hr)}
                  d={`${fmtHours(d.moving_hr)} moving · ${d.num_stops_ascent} stop${d.num_stops_ascent === 1 ? '' : 's'}`} />
                {d.distance_mi != null && (
                  <Card k="Distance" v={`${fmt(d.distance_mi, 1)} mi`}
                    d={`${fmt(d.ascent_dist_mi, 1)} up · ${fmt(d.descent.dist_mi, 1)} down`} />
                )}
                <Card k="High point" v={`${fmtInt(d.max_ele)} ft`}
                  d={d.total_gain != null ? `all day +${fmtInt(d.total_gain)} / −${fmtInt(d.total_loss)} ft`
                    : `${fmt(d.ascent_dist_mi, 2)} mi up`} />
              </>
            ) : (
              <>
                <Card k="Descended" v={`${fmtInt(d.descent.loss)} ft`} d={`${fmt(d.descent.dist_mi, 1)} mi`} />
                <Card k="Descent rate" v={`${fmtInt(d.descent.rate)} ft/h`} d={`${fmtHours(d.descent.moving_hr)} moving`} />
                <Card k="Heart rate" v={d.descent.mean_hr != null ? `${d.descent.mean_hr} bpm` : '–'} />
                <Card k="Total time" v={fmtHours(span?.hours ?? d.total_elapsed_hr)} d={fmtSpan(span)} />
              </>
            )}
          </div>

          {owner && d.profile.length > 1 && d.start_epoch != null && (
            <Suspense fallback={null}>
              <WeatherPanel climb={climb} detail={d} view={weatherView} onView={setWeatherView} onLoad={loadWeather} onWeather={setWeather} />
            </Suspense>
          )}
          {d.profile.length > 1 && d.start_epoch != null ? (
            <Suspense fallback={<section className="panel"><h2>Route, snow, and equipment</h2><p className="muted">Loading the map…</p></section>}>
              {owner
                ? <TerrainEditor key={climb.id} climb={climb} detail={d} onSaved={setClimb} weather={weatherView} onLoadWeather={loadWeather} />
                : <TerrainView climb={climb} detail={d} />}
            </Suspense>
          ) : d.profile.length > 1 && owner ? (
            <section id="terrain" className="panel">
              <h2>Route, snow, and equipment</h2>
              <p className="muted">Re-analyze this climb to mark its route layers on the map.</p>
            </section>
          ) : null}

          {ascent && (
            <section className="panel">
              <h2>Where the ascent time went</h2>
              <TimeBar d={d} />
            </section>
          )}

          <section id="profile" className="panel">
            <h2>Profile</h2>
            <p className="muted small">Elevation (blue) and heart rate (pink) over the outing. Shading marks stops (amber),
              recording pauses (grey) and missing elevation (red). Where the watch paused while you kept going, the
              stretch is filled in from your pace around it (purple hatching, dashed line). The strip on top shows
              daylight, twilight and dark. Hover for details.</p>
            <ProfileChart points={d.profile} />
          </section>

          {ascent && d.bins.length > 0 && (
            <section className="panel">
              <h2>Pace by 250 ft of climbing</h2>
              <p className="muted small">Moving vertical speed for each 250 ft of gain, with your average heart rate.
                Stops don't count against a segment. Purple bars are mostly a filled-in pause, so they have no heart rate.</p>
              <BinsChart bins={d.bins} />
            </section>
          )}

          <div className="grid2">
            {ascent && (
              <section className="panel">
                <h2>Cardiac drift</h2>
                {d.drift ? (
                  <>
                    <dl className="kv">
                      <dt>At the same vertical speed</dt>
                      <dd>{d.drift.matched ? `${signed(d.drift.matched.bpm_per_h)} ± ${fmt(d.drift.matched.se_bpm_per_h, 1)} bpm per hour` : 'not enough segments'}</dd>
                      <dt>First half</dt><dd>{fmtInt(d.drift.early.vam)} ft/h at {fmt(d.drift.early.hr)} bpm ({d.drift.early.start}–{d.drift.early.end})</dd>
                      <dt>Second half</dt><dd>{fmtInt(d.drift.late.vam)} ft/h at {fmt(d.drift.late.hr)} bpm ({d.drift.late.start}–{d.drift.late.end})</dd>
                      <dt>Decoupling</dt><dd>{signed(d.drift.decoupling_pct)}% heart rate per unit of speed</dd>
                    </dl>
                    <p className="muted small" style={{ marginTop: 10 }}>The first line is the fair one: it compares your heart rate at
                      matched speed, after a 10-minute warm-up. Altitude gained along the climb is included.</p>
                  </>
                ) : <p className="muted">Needs heart-rate data.</p>}
              </section>
            )}
            <section className="panel">
              <h2>Light and descent</h2>
              <dl className="kv">
                <dt>Sunrise / sunset</dt><dd>{d.light.sunrise || '–'} / {d.light.sunset || '–'}</dd>
                {ascent && (<><dt>Ascent</dt><dd>{lightText(d.light.ascent)}</dd></>)}
                <dt>Descent</dt><dd>{lightText(d.light.descent)}</dd>
                <dt>Descent rate</dt><dd>{d.descent.rate ? `${fmtInt(d.descent.rate)} ft/h${d.descent.partial ? ' (only partly recorded)' : ''}` : '–'}</dd>
                <dt>Descent HR</dt><dd>{d.descent.mean_hr != null ? `${d.descent.mean_hr} bpm` : '–'}</dd>
              </dl>
            </section>
          </div>

          <div className="grid2">
            <section className="panel">
              <h2>Data notes</h2>
              <Notes d={d} />
            </section>
            <section className="panel">
              <h2>Stops and pauses</h2>
              {d.stop_log.length ? (
                <div className="tablewrap">
                  <table className="data">
                    <thead><tr><th className="l">When</th><th className="l">Type</th><th className="l">Phase</th><th>Minutes</th><th>Elevation</th></tr></thead>
                    <tbody>
                      {d.stop_log.map((s, i) => (
                        <tr key={i}>
                          <td className="l">{s.start.slice(0, 5)}–{s.end.slice(0, 5)}</td>
                          <td className="l">{s.type !== 'pause' ? 'stopped'
                            : s.filled ? `watch paused, filled in (${fmt(s.moving_min, 0)} min moving)` : 'recording paused'}</td>
                          <td className="l">{s.phase}</td>
                          <td>{fmt(s.min, 1)}</td>
                          <td>{s.ele != null ? `${fmtInt(s.ele)} ft` : '–'}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              ) : <p className="muted small">No stops longer than 2 minutes.</p>}
            </section>
          </div>
        </>
      )}
    </main>
  )
}
