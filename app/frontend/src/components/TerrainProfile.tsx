import { useId, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactElement } from 'react'
import type { ProfilePoint, SurfaceKind, TerrainKind, TravelModeKind } from '../types'
import { TERRAIN, WAY_LABEL, clockAt, wayOf, type LayerReview } from '../terrain'
import { niceTicks, runs, scale } from './charts'

const W = 1000, H = 250, ML = 58, MR = 18, MT = 26, MB = 28
const STRIP = 7
const DRAG_PX = 4

export interface TerrainProfileProps {
  points: ProfilePoint[]
  kinds: (TerrainKind | null)[]
  /** Exact independent overlays. Visitor views may use already-public legacy snow, never exact new-layer ranges. */
  surfaceKinds?: (SurfaceKind | null)[]
  travelKinds?: (TravelModeKind | null)[]
  reviewed: LayerReview
  startLocal: string
  cursor: number | null
  ghosts?: number[]
  pending: number | null
  highlight: [number, number] | null
  onHover: (i: number | null) => void
  onPick: (i: number) => void
  onRange: (a: number, b: number) => void
  onCancel: () => void
  descriptionId?: string
  readOnly?: boolean
  /** Owner only: a conditions-estimate strip under the label strips (one category per interval, null: none). */
  weatherValues?: (string | null)[]
  weatherFill?: (value: string) => string
  weatherText?: (value: string | null) => string
}

/** Elevation over time with a base strip and independent snow/snowshoe strips for owners. */
export function TerrainProfile(props: TerrainProfileProps) {
  const { points, kinds, surfaceKinds, travelKinds, reviewed, startLocal, cursor, pending, highlight, ghosts = [],
    weatherValues, weatherFill } = props
  const svgRef = useRef<SVGSVGElement>(null)
  const drag = useRef<{ x0: number; i0: number; moved: boolean } | null>(null)
  const [dragRange, setDragRange] = useState<[number, number] | null>(null)
  const patternId = useId().replace(/:/g, '')
  const stripCount = 1 + (surfaceKinds ? 1 : 0) + (travelKinds ? 1 : 0) + (weatherValues ? 1 : 0)
  const stripHeight = stripCount * STRIP

  const g = useMemo(() => {
    const tMax = points.length ? points[points.length - 1].t || 1 : 1
    const eles = points.map((p) => p.e).filter((v): v is number => v != null)
    const lo = eles.length ? Math.min(...eles) : 0, hi = eles.length ? Math.max(...eles) : 1
    const pad = (hi - lo) * 0.08 || 50
    const X = scale(0, tMax, ML, W - MR)
    const Y = scale(lo - pad, hi + pad, H - MB - stripHeight - 2, MT)
    const base = lo - pad
    const area = runs(points, (p) => p.e != null).map((r) =>
      `M${X(r[0].t).toFixed(1)},${Y(base).toFixed(1)} ` + r.map((p) => `L${X(p.t).toFixed(1)},${Y(p.e as number).toFixed(1)}`).join(' ')
      + ` L${X(r[r.length - 1].t).toFixed(1)},${Y(base).toFixed(1)} Z`).join(' ')
    const line = runs(points, (p) => p.e != null).map((r) =>
      r.map((p, i) => `${i ? 'L' : 'M'}${X(p.t).toFixed(1)},${Y(p.e as number).toFixed(1)}`).join(' ')).join(' ')
    const step = tMax > 600 ? 120 : tMax > 240 ? 60 : 30
    const xTicks: number[] = []
    for (let t = 0; t <= tMax; t += step) xTicks.push(t)
    return { tMax, X, Y, area, line, xTicks, eTicks: niceTicks(lo - pad, hi + pad, 4) }
  }, [points, stripHeight])
  const { X, Y } = g

  const runRects = <K extends string>(values: (K | null)[], y: number, fill: (k: K | null) => string, opacity = 1) => {
    const out: ReactElement[] = []
    for (let i = 0; i < values.length;) {
      let j = i
      while (j + 1 < values.length && values[j + 1] === values[i]) j++
      const x0 = X(points[i].t), x1 = X(points[j + 1].t)
      out.push(<rect key={`${y}-${i}`} x={x0} y={y} width={Math.max(.8, x1 - x0)} height={STRIP}
        fill={fill(values[i])} opacity={opacity} />)
      i = j + 1
    }
    return out
  }

  const bands = useMemo(() => {
    const out: ReactElement[] = []
    for (let i = 0; i < kinds.length;) {
      let j = i
      while (j + 1 < kinds.length && kinds[j + 1] === kinds[i]) j++
      const k = kinds[i], x0 = X(points[i].t), x1 = X(points[j + 1].t)
      if (k) out.push(<rect key={`b${i}`} x={x0} y={MT} width={Math.max(.8, x1 - x0)}
        height={H - MB - MT - stripHeight} fill={TERRAIN[k].color} opacity={.14} />)
      i = j + 1
    }
    const stripTop = H - MB - stripHeight
    const unknown = `url(#unknown-${patternId})`
    out.push(...runRects(kinds, stripTop, (k) => k ? TERRAIN[k].color : reviewed.terrain ? TERRAIN.trail.color : unknown, .85))
    let y = stripTop + STRIP
    if (surfaceKinds) {
      out.push(...runRects(surfaceKinds, y, (k) => k === 'snow' ? `url(#snow-${patternId})` : reviewed.surface ? '#263442' : unknown, 1))
      y += STRIP
    }
    if (travelKinds) {
      out.push(...runRects(travelKinds, y, (k) => k === 'snowshoes' ? `url(#shoe-${patternId})` : reviewed.travel_mode ? '#263442' : unknown, 1))
      y += STRIP
    }
    if (weatherValues && weatherFill) {
      // The estimate strip: category colors under a hatch that marks it as an estimate, labeled in the margin.
      out.push(...runRects(weatherValues, y, (v) => v == null ? '#0c1520' : weatherFill(v), .9))
      out.push(<rect key="estimate-hatch" x={ML} y={y} width={W - ML - MR} height={STRIP} fill={`url(#estimate-${patternId})`} />)
      out.push(<text key="estimate-label" x={ML - 6} y={y + STRIP - 1} textAnchor="end" fill="#8aa0b4" fontSize="9">Estimate</text>)
    }
    return out
    // runRects is intentionally local: X and the exact layer arrays define the drawing.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [points, kinds, surfaceKinds, travelKinds, reviewed, X, stripHeight, patternId, weatherValues, weatherFill])

  if (points.length < 2) return null

  const indexAtX = (clientX: number) => {
    const svg = svgRef.current
    if (!svg) return 0
    const box = svg.getBoundingClientRect()
    const x = ((clientX - box.left) / box.width) * W
    const t = ((x - ML) / (W - ML - MR)) * g.tMax
    let lo = 0, hi = points.length - 1
    while (hi - lo > 1) { const mid = (lo + hi) >> 1; if (points[mid].t < t) lo = mid; else hi = mid }
    return Math.abs(points[lo].t - t) <= Math.abs(points[hi].t - t) ? lo : hi
  }

  const onPointerDown = (e: PointerEvent<SVGRectElement>) => {
    if (e.button !== 0 || props.readOnly) return
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = { x0: e.clientX, i0: indexAtX(e.clientX), moved: false }
  }
  const onPointerMove = (e: PointerEvent<SVGRectElement>) => {
    const i = indexAtX(e.clientX)
    props.onHover(i)
    const d = drag.current
    if (!d) return
    if (!d.moved && Math.abs(e.clientX - d.x0) > DRAG_PX) d.moved = true
    if (d.moved) setDragRange([d.i0, i])
  }
  const onPointerUp = (e: PointerEvent<SVGRectElement>) => {
    const d = drag.current
    drag.current = null
    setDragRange(null)
    if (!d) return
    const i = indexAtX(e.clientX)
    if (d.moved && i !== d.i0) props.onRange(d.i0, i)
    else props.onPick(d.i0)
  }

  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const n = points.length, at = cursor ?? (pending ?? 0), by = e.shiftKey ? 20 : 1
    let next: number | null = null
    if (e.key === 'ArrowRight') next = Math.min(n - 1, at + by)
    else if (e.key === 'ArrowLeft') next = Math.max(0, at - by)
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = n - 1
    else if ((e.key === 'Enter' || e.key === ' ') && !props.readOnly) { e.preventDefault(); props.onPick(at); return }
    else if (e.key === 'Escape') { props.onCancel(); return }
    if (next != null) { e.preventDefault(); props.onHover(next) }
  }

  const hp = cursor != null ? points[cursor] : null
  const n = cursor == null ? 0 : Math.min(cursor, kinds.length - 1)
  const base = hp ? (kinds[n] ? TERRAIN[kinds[n] as TerrainKind].label : reviewed.terrain ? 'Trail' : 'Base terrain unknown') : ''
  const layers = hp ? [base,
    ...(surfaceKinds ? [surfaceKinds[n] === 'snow' ? 'Snow cover' : reviewed.surface ? 'No snow' : 'Snow cover unknown'] : []),
    ...(travelKinds ? [travelKinds[n] === 'snowshoes' ? 'Snowshoes' : reviewed.travel_mode ? 'On foot' : 'Travel mode unknown'] : []),
    ...(weatherValues && props.weatherText ? [`Estimate: ${props.weatherText(weatherValues[n] ?? null)}`] : []),
  ] : []
  const tip = hp ? [WAY_LABEL[wayOf(hp)], clockAt(startLocal, hp), hp.e != null ? `${hp.e.toLocaleString()} ft` : 'no elevation',
    ...(hp.hr != null ? [`${hp.hr} bpm`] : []), `${hp.d.toFixed(1)} mi`, ...layers].join(' · ') : ''
  const tipW = Math.min(620, 20 + tip.length * 6.1)
  const tipX = hp ? Math.max(ML + 4, Math.min(X(hp.t) - tipW / 2, W - MR - tipW)) : 0
  const sel = dragRange ?? highlight
  const valueText = hp ? `${tip}, ${hp.d.toFixed(2)} miles in` : 'No point selected'

  return (
    <>
      <p className="chart-scroll-hint">Route layers chart: scroll horizontally to view the full outing.</p>
      <div className="terrain-profile chart-viewport" role="slider" tabIndex={0}
        aria-label={props.readOnly ? 'Climb profile. Arrow keys move along the climb.'
          : 'Climb profile. Arrow keys move along the climb; Enter sets where a mark starts, then where it ends; Escape cancels.'}
        aria-describedby={props.descriptionId} aria-valuemin={0} aria-valuemax={points.length - 1}
        aria-valuenow={cursor ?? 0} aria-valuetext={valueText} onKeyDown={onKey} onBlur={() => props.onHover(null)}>
        <svg ref={svgRef} className="chart" viewBox={`0 0 ${W} ${H}`} aria-hidden="true">
          <defs>
            <linearGradient id={`tp-fill-${patternId}`} x1="0" x2="0" y1="0" y2="1">
              <stop offset="0" stopColor="#5bd1ff" stopOpacity=".28" /><stop offset="1" stopColor="#5bd1ff" stopOpacity=".02" />
            </linearGradient>
            <pattern id={`snow-${patternId}`} width="8" height="8" patternUnits="userSpaceOnUse">
              <rect width="8" height="8" fill="#31506a" /><path d="M-2 8L8-2M2 10L10 2" stroke="#d9f2ff" strokeWidth="2" />
            </pattern>
            <pattern id={`shoe-${patternId}`} width="8" height="8" patternUnits="userSpaceOnUse">
              <rect width="8" height="8" fill="#392f60" /><circle cx="2" cy="4" r="1.5" fill="#e5ddff" /><circle cx="7" cy="4" r="1.5" fill="#e5ddff" />
            </pattern>
            <pattern id={`estimate-${patternId}`} width="6" height="6" patternUnits="userSpaceOnUse">
              <path d="M0 6L6 0" stroke="#0b1016" strokeWidth="1" opacity=".55" />
            </pattern>
            <pattern id={`unknown-${patternId}`} width="8" height="8" patternUnits="userSpaceOnUse">
              <rect width="8" height="8" fill="#263442" /><path d="M0 8L8 0" stroke="#8aa0b4" strokeWidth="1" />
            </pattern>
          </defs>
          {g.eTicks.map((v) => <g key={`e${v}`}><line x1={ML} x2={W - MR} y1={Y(v)} y2={Y(v)} stroke="#1a2634" />
            <text x={ML - 8} y={Y(v) + 4} textAnchor="end" fill="#8aa0b4" fontSize="11">{v.toLocaleString()}</text></g>)}
          {bands}
          <path d={g.area} fill={`url(#tp-fill-${patternId})`} /><path d={g.line} fill="none" stroke="#5bd1ff" strokeWidth="1.8" />
          {g.xTicks.map((t) => <text key={`x${t}`} x={X(t)} y={H - 8} textAnchor="middle" fill="#8aa0b4" fontSize="11">{t ? `${t / 60}h` : '0'}</text>)}
          {sel && (() => { const [a, b] = sel[0] <= sel[1] ? sel : [sel[1], sel[0]]; return <rect x={X(points[a].t)} y={MT}
            width={Math.max(1, X(points[b].t) - X(points[a].t))} height={H - MB - MT} fill="#fff" opacity={.12} stroke="#fff" strokeOpacity={.5} /> })()}
          {pending != null && points[pending] && <g><line x1={X(points[pending].t)} x2={X(points[pending].t)} y1={MT} y2={H - MB}
            stroke="#ff9d5b" strokeWidth="2" strokeDasharray="5 4" /><text x={X(points[pending].t) + 5} y={MT + 12} fill="#ff9d5b" fontSize="11" fontWeight="600">start</text></g>}
          {ghosts.filter((i) => points[i]).map((i) => { const q = points[i], x = X(q.t); return <g key={`ghost${i}`} pointerEvents="none">
            <line x1={x} x2={x} y1={MT} y2={H - MB} stroke="#e8eef5" strokeDasharray="3 4" opacity=".45" />
            {q.e != null && <circle cx={x} cy={Y(q.e)} r="3.5" fill="none" stroke="#fff" strokeWidth="1.5" />}
            <text x={x + 4} y={MT + 12} fill="#c8d4df" fontSize="11">{WAY_LABEL[wayOf(q)]} {clockAt(startLocal, q)}</text></g> })}
          {hp && <g pointerEvents="none"><line x1={X(hp.t)} x2={X(hp.t)} y1={MT} y2={H - MB} stroke="#e8eef5" opacity=".55" />
            {hp.e != null && <circle cx={X(hp.t)} cy={Y(hp.e)} r="4" fill="#fff" stroke="#0b1016" strokeWidth="1.5" />}
            <rect x={tipX} y="2" width={tipW} height="20" rx="6" fill="#0c141d" stroke="#223044" />
            <text x={tipX + 10} y="16" fill="#e8eef5" fontSize="12">{tip}</text></g>}
          <rect x={ML} y={MT} width={W - ML - MR} height={H - MT - MB} fill="transparent"
            style={{ cursor: props.readOnly ? 'default' : 'crosshair', touchAction: props.readOnly ? 'pan-x pan-y' : 'pan-y' }}
            onPointerDown={onPointerDown} onPointerMove={onPointerMove} onPointerUp={onPointerUp}
            onPointerCancel={() => { drag.current = null; setDragRange(null) }} onPointerLeave={() => { if (!drag.current) props.onHover(null) }} />
        </svg>
      </div>
    </>
  )
}
