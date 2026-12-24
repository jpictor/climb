import { useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { api } from '../api'
import type {
  BaseTerrainKind, Climb, ClimbDetail, Effort, Footwear, LabelKind, LabelLayer, LabelsInput, Segment, SurfaceKind,
  TerrainKind, TravelModeKind,
} from '../types'
import {
  EFFORT_LABEL, FOOTWEAR_LABEL, LAYER_LABEL, LAYER_TOOLS, TOOL_INFO, WAY_LABEL, type LayerReview,
  type LayerTool, type LayeredSegments, type Way, ascentShares, ascentStartIndex, choosePass, clip, clockAt, indexAt,
  intervalKinds, migrateLegacySnow, mirrorToDescent, paint, pointEpoch, rounded, topIndex, wayOf,
} from '../terrain'
import { fmtHours, fmtInt } from '../util'
import { TerrainProfile } from './TerrainProfile'
import { TrackMap } from './TrackMap'

const SAVE_DELAY_MS = 900
const UNDO_DEPTH = 50
const LAYERS: LabelLayer[] = ['terrain', 'surface', 'travel_mode']

type SaveState = 'saved' | 'pending' | 'saving' | 'error'
interface EditState { segments: LayeredSegments; reviewed: LayerReview }
interface Props { climb: Climb; detail: ClimbDetail; onSaved: (c: Climb) => void }

const layerDefault = (layer: LabelLayer, reviewed: boolean) => reviewed
  ? ({ terrain: 'Trail', surface: 'No snow', travel_mode: 'On foot' } as const)[layer]
  : 'Unmarked/unknown'
const markedLabel = (layer: LabelLayer, kind: string | null, reviewed: boolean) => kind
  ? (kind === 'snowshoes' ? 'Snowshoes' : TOOL_INFO[kind as LayerTool]?.label || kind)
  : layerDefault(layer, reviewed)
const toolKind = (tool: LayerTool): LabelKind | null =>
  tool === 'trail' || tool === 'no-snow' || tool === 'on-foot' ? null : tool

/** Three independent timestamp layers with one ordered autosave stream. */
export function TerrainEditor({ climb, detail, onSaved }: Props) {
  const points = detail.profile
  const start = detail.start_epoch as number
  const end = detail.end_epoch ?? pointEpoch(start, points[points.length - 1])
  const migrated = useMemo(() => migrateLegacySnow(climb.labels), [climb.id])
  const [edit, setEdit] = useState<EditState>(() => ({
    segments: {
      terrain: clip(migrated.terrain as Segment<BaseTerrainKind>[], start, end),
      surface: clip(migrated.surface?.segments || [], start, end),
      travel_mode: clip(migrated.travel_mode?.segments || [], start, end),
    },
    reviewed: {
      terrain: migrated.reviewed,
      surface: !!migrated.surface?.reviewed,
      travel_mode: !!migrated.travel_mode?.reviewed,
    },
  }))
  const [effort, setEffort] = useState<Effort | null>(migrated.effort)
  const [footwear, setFootwear] = useState<Footwear | null>(migrated.footwear)
  const [notes, setNotes] = useState(migrated.notes ?? '')
  const [active, setActive] = useState<LabelLayer>('terrain')
  const [tools, setTools] = useState<Record<LabelLayer, LayerTool>>({ terrain: 'scramble', surface: 'snow', travel_mode: 'snowshoes' })
  const [pending, setPending] = useState<number | null>(null)
  const [hover, setHover] = useState<number[] | null>(null)
  const [way, setWay] = useState<Way>('up')
  const [rowHover, setRowHover] = useState<[number, number] | null>(null)
  const [history, setHistory] = useState<EditState[]>([])
  const [save, setSave] = useState<{ state: SaveState; error?: string }>({ state: 'saved' })
  const profileSummaryId = useId()

  const baseKinds = useMemo(() => intervalKinds(points, edit.segments.terrain, start) as (TerrainKind | null)[], [points, edit.segments.terrain, start])
  const surfaceKinds = useMemo(() => intervalKinds(points, edit.segments.surface, start), [points, edit.segments.surface, start])
  const travelKinds = useMemo(() => intervalKinds(points, edit.segments.travel_mode, start), [points, edit.segments.travel_mode, start])
  const shares = {
    terrain: ascentShares(points, baseKinds),
    surface: ascentShares(points, surfaceKinds),
    travel_mode: ascentShares(points, travelKinds),
  }
  const top = useMemo(() => topIndex(points), [points])
  const ascentStart = useMemo(() => ascentStartIndex(points), [points])
  const canMirror = useMemo(() => points.some((p) => p.phase === 'descent') && points.some((p) => p.phase === 'ascent'), [points])
  const at = (i: number) => pointEpoch(start, points[i])
  const choose = (passes: number[]) => choosePass(points, passes, way, pending)
  const cursor = hover ? choose(hover) : null
  const ghosts = hover && hover.length > 1 ? hover.filter((i) => i !== cursor) : []
  const describe = (i: number) => {
    const p = points[i], n = Math.min(i, baseKinds.length - 1)
    return [WAY_LABEL[wayOf(p)], clockAt(detail.start_local, p), p.e != null ? `${fmtInt(p.e)} ft` : 'no elevation',
      ...(p.hr != null ? [`${p.hr} bpm`] : []), `${p.d.toFixed(1)} mi`,
      markedLabel('terrain', baseKinds[n], edit.reviewed.terrain),
      markedLabel('surface', surfaceKinds[n], edit.reviewed.surface),
      markedLabel('travel_mode', travelKinds[n], edit.reviewed.travel_mode)].join(' · ')
  }

  const payload = useMemo<LabelsInput>(() => ({
    terrain: rounded(edit.segments.terrain), reviewed: edit.reviewed.terrain,
    surface: { reviewed: edit.reviewed.surface, segments: rounded(edit.segments.surface) },
    travel_mode: { reviewed: edit.reviewed.travel_mode, segments: rounded(edit.segments.travel_mode) },
    effort, footwear, notes: notes.trim() ? notes : null,
  }), [edit, effort, footwear, notes])
  const key = JSON.stringify(payload)
  // The pure legacy migration is the initial local state and therefore does not save by itself.
  const savedKey = useRef(key)
  const latest = useRef({ key, payload })
  latest.current = { key, payload }
  const chain = useRef<Promise<void>>(Promise.resolve())
  const alive = useRef(true)

  const flush = useCallback(() => {
    chain.current = chain.current.then(async () => {
      const { key: k, payload: body } = latest.current
      if (k === savedKey.current) return
      if (alive.current) setSave({ state: 'saving' })
      try {
        const r = await api.putLabels(climb.id, body)
        savedKey.current = k
        if (alive.current) { onSaved(r.climb); setSave({ state: latest.current.key === k ? 'saved' : 'pending' }) }
      } catch (e) {
        if (alive.current) setSave({ state: 'error', error: e instanceof Error ? e.message : String(e) })
      }
    })
    return chain.current
  }, [climb.id, onSaved])
  useEffect(() => {
    if (key === savedKey.current) return
    setSave((s) => s.state === 'saving' ? s : { state: 'pending' })
    const t = window.setTimeout(() => void flush(), SAVE_DELAY_MS)
    return () => window.clearTimeout(t)
  }, [key, flush])
  useEffect(() => {
    alive.current = true
    const warn = (e: BeforeUnloadEvent) => { if (latest.current.key !== savedKey.current) e.preventDefault() }
    window.addEventListener('beforeunload', warn)
    return () => { window.removeEventListener('beforeunload', warn); alive.current = false; void flush() }
  }, [flush])

  const commit = (next: EditState) => { setHistory((h) => [...h.slice(-(UNDO_DEPTH - 1)), edit]); setEdit(next) }
  const replaceActive = (next: Segment<LabelKind>[]) => {
    if (active === 'terrain') commit({ ...edit, segments: { ...edit.segments, terrain: next as Segment<BaseTerrainKind>[] } })
    else if (active === 'surface') commit({ ...edit, segments: { ...edit.segments, surface: next as Segment<SurfaceKind>[] } })
    else commit({ ...edit, segments: { ...edit.segments, travel_mode: next as Segment<TravelModeKind>[] } })
  }
  const activeSegments = edit.segments[active] as Segment<LabelKind>[]
  const tool = tools[active]
  const undo = () => { if (history.length) { setEdit(history[history.length - 1]); setHistory(history.slice(0, -1)); setPending(null) } }
  const markRange = (a: number, b: number) => {
    if (a !== b) replaceActive(paint(activeSegments, at(Math.min(a, b)), at(Math.max(a, b)), toolKind(tool)))
    setPending(null)
  }
  const onPick = (i: number) => { if (pending == null) setPending(i); else if (i === pending) setPending(null); else markRange(pending, i) }
  const wholeAscent = () => markRange(ascentStart, top)
  const remove = (n: number) => { replaceActive(activeSegments.filter((_, i) => i !== n)); setRowHover(null) }
  const clearAll = () => {
    if (activeSegments.length && window.confirm(`Remove every ${LAYER_LABEL[active].toLowerCase()} mark on this climb?`)) replaceActive([])
  }
  const copyDown = () => {
    if (active === 'travel_mode') return
    const next = mirrorToDescent(points, activeSegments, start)
    if (next) replaceActive(next)
  }
  const setReviewed = (checked: boolean) => commit({ ...edit, reviewed: { ...edit.reviewed, [active]: checked } })
  const setLayer = (layer: LabelLayer) => { setActive(layer); setPending(null); setRowHover(null) }
  const onKey = (e: KeyboardEvent<HTMLElement>) => {
    const tag = (e.target as HTMLElement).tagName
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'z' && !['INPUT', 'TEXTAREA', 'SELECT'].includes(tag)) { e.preventDefault(); undo() }
  }

  const preview: [number, number] | null = pending != null && cursor != null ? [pending, cursor] : rowHover
  const pp = pending != null ? points[pending] : null
  const layerSummary = (layer: LabelLayer) => {
    const values = shares[layer], total = values.reduce((sum, x) => sum + x.min, 0) || 1
    return values.map((x) => `${markedLabel(layer, x.kind, edit.reviewed[layer])} ${Math.round(x.min / total * 100)}%`).join(', ')
  }
  const allSummary = LAYERS.map((layer) => `${LAYER_LABEL[layer]}: ${layerSummary(layer) || layerDefault(layer, edit.reviewed[layer])}; ${edit.reviewed[layer] ? 'done' : 'not fully reviewed'}`).join('. ')
  const saveText = { saved: 'All changes saved', pending: 'Unsaved changes…', saving: 'Saving…', error: "Couldn't save" }[save.state]

  return (
    <section id="terrain" className="panel terrain layered-editor" aria-labelledby="terrain-h" onKeyDown={onKey}>
      <div className="terrain-head"><h2 id="terrain-h">Route, snow, and equipment</h2>
        <span className={`savestate ${save.state}`} role="status">{saveText}
          {save.state === 'error' && <> ({save.error}) <button type="button" className="link" onClick={() => void flush()}>Retry</button></>}</span></div>
      <p className="muted small">Choose one layer, then drag across the profile or pick the start and end on the map. The layers overlap: snow can cover a scramble, and snowshoes sit over your shoes or boots.</p>

      <div className="layer-tabs" role="tablist" aria-label="Layer to edit">
        {LAYERS.map((layer) => <button key={layer} type="button" role="tab" aria-selected={active === layer}
          className={active === layer ? 'on' : ''} onClick={() => setLayer(layer)}>
          <span>{LAYER_LABEL[layer]}</span><small>{edit.reviewed[layer] ? 'Done' : edit.segments[layer].length ? 'Partly marked' : 'Unknown'}</small>
        </button>)}
      </div>

      <div className="layer-summaries" aria-label="Ascent moving-time layer summaries">
        {LAYERS.map((layer) => <div key={layer}><b>{LAYER_LABEL[layer]}</b><span>{layerSummary(layer) || layerDefault(layer, edit.reviewed[layer])}</span></div>)}
      </div>

      <div className="toolbar layer-tools" role="toolbar" aria-label={`${LAYER_LABEL[active]} mark`}>
        {LAYER_TOOLS[active].map((t) => <button key={t} type="button" className={`tool${tool === t ? ' on' : ''}`} aria-pressed={tool === t}
          title={TOOL_INFO[t].hint} onClick={() => setTools({ ...tools, [active]: t })}>
          <i className={t === 'snowshoes' ? 'shoe-key' : t === 'snow' ? 'snow-key' : ''} style={{ backgroundColor: TOOL_INFO[t].color }} />{TOOL_INFO[t].label}
        </button>)}
        <span className="spacer" />
        <button type="button" onClick={wholeAscent}>Whole ascent</button>
        <button type="button" onClick={undo} disabled={!history.length} title="Undo (Ctrl/⌘ Z)">Undo</button>
        {active !== 'travel_mode' && <button type="button" onClick={copyDown} disabled={!canMirror || !activeSegments.length}
          title="Copy this active layer from the way up onto matching parts of the descent.">Copy to the way down</button>}
        <button type="button" onClick={clearAll} disabled={!activeSegments.length}>Clear layer</button>
      </div>

      <div className="pendingbar" aria-live="polite">
        {pp ? <><span>{TOOL_INFO[tool].label} starts at <b>{clockAt(detail.start_local, pp)}</b> · {fmtInt(pp.e)} ft. Pick where it ends.</span>
          {pending! < top && <button type="button" onClick={() => markRange(pending!, top)}>Mark ascent to top</button>}
          <button type="button" className="link" onClick={() => setPending(null)}>Cancel</button></>
          : <span className="muted">Editing <b>{LAYER_LABEL[active]}</b>: <b>{TOOL_INFO[tool].label}</b>
            {TOOL_INFO[tool].clear ? ' (clears marks in the selected range)' : ` · ${TOOL_INFO[tool].hint}`}</span>}
        {canMirror && <span className="waytoggle" role="group" aria-label="Where the route passes twice, the map picks">
          <span className="muted small">Map picks</span><button type="button" aria-pressed={way === 'up'} onClick={() => setWay('up')}>Way up</button>
          <button type="button" aria-pressed={way === 'down'} onClick={() => setWay('down')}>Way down</button></span>}
      </div>

      <TrackMap points={points} kinds={baseKinds} surfaceKinds={surfaceKinds} travelKinds={travelKinds} reviewed={edit.reviewed} highlight={preview}
        cursor={cursor} pending={pending} onHover={setHover} onPick={(passes) => onPick(choose(passes))} choose={choose} describe={describe} />
      <p id={profileSummaryId} className="chart-summary">{allSummary}.</p>
      <TerrainProfile points={points} kinds={baseKinds} surfaceKinds={surfaceKinds} travelKinds={travelKinds} reviewed={edit.reviewed}
        startLocal={detail.start_local} cursor={cursor} ghosts={ghosts} pending={pending} highlight={preview}
        onHover={(i) => setHover(i == null ? null : [i])} onPick={onPick} onRange={markRange}
        onCancel={() => setPending(null)} descriptionId={profileSummaryId} />

      <div className="layer-review">
        <label className="check"><input type="checkbox" checked={edit.reviewed[active]} onChange={(e) => setReviewed(e.target.checked)} />
          Done marking {LAYER_LABEL[active].toLowerCase()}: everything unmarked is {active === 'terrain' ? 'trail' : active === 'surface' ? 'not snow-covered' : 'on foot'}
        </label>
      </div>

      <details className="segment-disclosure" open={activeSegments.length > 0}>
        <summary>{LAYER_LABEL[active]} ranges ({activeSegments.length})</summary>
        {activeSegments.length ? <div className="segment-list">{activeSegments.map((s, n) => {
          const a = indexAt(points, start, s.t0), b = indexAt(points, start, s.t1), pa = points[a], pb = points[b]
          return <div className="segment-card" key={`${s.t0}-${s.kind}`} onMouseEnter={() => setRowHover([a, b])} onMouseLeave={() => setRowHover(null)}>
            <div><b>{markedLabel(active, s.kind, true)}</b><span>{clockAt(detail.start_local, pa)}–{clockAt(detail.start_local, pb)} · {fmtInt(pa.e)} → {fmtInt(pb.e)} ft</span>
              <small>{fmtHours((pb.t - pa.t) / 60)} · {Math.max(0, pb.d - pa.d).toFixed(2)} mi</small></div>
            <button type="button" className="link" onClick={() => remove(n)}>Remove</button>
          </div>
        })}</div> : <p className="muted small">No exact ranges marked in this layer.</p>}
      </details>

      <div className="row research" style={{ marginTop: 16 }}>
        <label className="field">Perceived effort (optional context)
          <select value={effort ?? ''} onChange={(e) => setEffort((e.target.value || null) as Effort | null)}>
            <option value="">Not set</option>{(Object.keys(EFFORT_LABEL) as Effort[]).map((k) => <option key={k} value={k}>{EFFORT_LABEL[k]}</option>)}
          </select><small>Measured usable heart rate remains primary for the engine and hard-day state.</small>
        </label>
        <label className="field">Shoes/boots worn
          <select value={footwear ?? ''} onChange={(e) => setFootwear((e.target.value || null) as Footwear | null)}>
            <option value="">Not set</option>{(Object.keys(FOOTWEAR_LABEL) as Footwear[]).map((k) => <option key={k} value={k}>{FOOTWEAR_LABEL[k]}</option>)}
          </select><small>Mark snowshoes separately under Travel mode.</small>
        </label>
      </div>
      <label className="field notes" style={{ marginTop: 12 }}>Notes (conditions, route, how it felt)
        <textarea rows={3} maxLength={2000} value={notes} onChange={(e) => setNotes(e.target.value)} />
      </label>
    </section>
  )
}
