import { useId, useMemo, useRef, useState, type MouseEvent, type ReactElement } from 'react'
import type { ProfilePoint } from '../types'
import { niceTicks, runs, scale } from './charts'

const W = 1000, H = 320, ML = 58, MR = 54, MT = 30, MB = 36
const SUN_DOWN = -0.833, CIVIL_DARK = -6
const STATE_FILL: Record<string, string> = {
  stop: 'rgba(255,209,102,.13)', pause: 'rgba(138,160,180,.22)', noele: 'rgba(255,107,122,.12)',
  fill: 'url(#fill-hatch)',
}
const STATE_TEXT: Record<string, string> = {
  move: 'moving', stop: 'stopped', pause: 'recording paused', fill: 'watch paused, filled in', noele: 'no elevation',
}

function hm(min: number) {
  const total = Math.round(min)
  const h = Math.floor(total / 60), m = total % 60
  return h ? `${h}h ${String(m).padStart(2, '0')}m` : `${m}m`
}

/** Elevation and heart rate over time, with stops, pauses and daylight marked. */
export function ProfileChart({ points }: { points: ProfilePoint[] }) {
  const svgRef = useRef<SVGSVGElement>(null)
  const [hover, setHover] = useState<number | null>(null)
  const summaryId = useId()
  const summary = useMemo(() => {
    if (!points.length) return ''
    const last = points[points.length - 1]
    const eles = points.map((p) => p.e).filter((v): v is number => v != null)
    const hrs = points.map((p) => p.hr).filter((v): v is number => v != null)
    const elevation = eles.length
      ? `elevation ${Math.min(...eles).toLocaleString()}–${Math.max(...eles).toLocaleString()} ft`
      : 'no recorded elevation'
    const heartRate = hrs.length
      ? `recorded heart rate ${Math.min(...hrs).toLocaleString()}–${Math.max(...hrs).toLocaleString()} bpm`
      : 'no recorded heart rate'
    return `Profile: ${hm(last.t)} over ${last.d.toFixed(2)} mi; ${elevation}; ${heartRate}.`
  }, [points])

  const g = useMemo(() => {
    const tMax = points.length ? points[points.length - 1].t : 1
    const eles = points.map((p) => p.e).filter((v): v is number => v != null)
    const hrs = points.map((p) => p.hr).filter((v): v is number => v != null)
    const eLo = Math.min(...eles), eHi = Math.max(...eles)
    const ePad = (eHi - eLo) * 0.06 || 50
    const hLo = hrs.length ? Math.min(...hrs) : 60, hHi = hrs.length ? Math.max(...hrs) : 180
    const X = scale(0, tMax, ML, W - MR)
    const Y = scale(eLo - ePad, eHi + ePad, H - MB, MT)
    const Yh = scale(hLo - 5, hHi + 5, H - MB, MT)
    return { tMax, X, Y, Yh, eTicks: niceTicks(eLo - ePad, eHi + ePad, 5), hTicks: hrs.length ? niceTicks(hLo - 5, hHi + 5, 4) : [],
      hasHr: hrs.length > 0, eBase: eLo - ePad }
  }, [points])

  if (points.length < 2) return <p className="muted">Not enough track data to draw a profile.</p>
  const { X, Y, Yh } = g

  // background bands for stops / pauses / no elevation, and the daylight strip
  const bands: ReactElement[] = []
  const light: ReactElement[] = []
  for (let i = 0; i < points.length - 1; i++) {
    const p = points[i], q = points[i + 1]
    const x0 = X(p.t), w = Math.max(0.6, X(q.t) - x0)
    const fill = STATE_FILL[p.state]
    if (fill) bands.push(<rect key={`b${i}`} x={x0} y={MT} width={w} height={H - MT - MB} fill={fill} />)
    const col = p.sun >= SUN_DOWN ? '#ffd166' : p.sun >= CIVIL_DARK ? '#9b7bff' : '#22355a'
    light.push(<rect key={`l${i}`} x={x0} y={8} width={w} height={8} fill={col} opacity={p.sun >= SUN_DOWN ? 0.7 : 0.9} />)
  }

  const eleRuns = runs(points, (p) => p.e != null)
  const area = eleRuns.map((r) =>
    `M${X(r[0].t)},${Y(g.eBase)} ` + r.map((p) => `L${X(p.t).toFixed(1)},${Y(p.e as number).toFixed(1)}`).join(' ') +
    ` L${X(r[r.length - 1].t)},${Y(g.eBase)} Z`).join(' ')
  // Elevation line: solid where recorded, dashed across filled-in pauses (an estimate).
  const lineRuns: { fill: boolean; d: string; end: number }[] = []
  const pt = (p: ProfilePoint) => `${X(p.t).toFixed(1)},${Y(p.e as number).toFixed(1)}`
  for (let i = 0; i < points.length - 1; i++) {
    const p = points[i], q = points[i + 1]
    if (p.e == null || q.e == null) continue
    const filled = p.state === 'fill'
    const last = lineRuns[lineRuns.length - 1]
    if (last && last.fill === filled && last.end === i) {
      last.d += ` L${pt(q)}`
      last.end = i + 1
    } else {
      lineRuns.push({ fill: filled, d: `M${pt(p)} L${pt(q)}`, end: i + 1 })
    }
  }
  const eleLine = lineRuns.filter((r) => !r.fill).map((r) => r.d).join(' ')
  const eleFillLine = lineRuns.filter((r) => r.fill).map((r) => r.d).join(' ')
  const hrLine = runs(points, (p) => p.hr != null)
    .map((r) => r.map((p, i) => `${i ? 'L' : 'M'}${X(p.t).toFixed(1)},${Yh(p.hr as number).toFixed(1)}`).join(' ')).join(' ')

  const marks: { t: number; label: string }[] = []
  const firstOf = (ph: string) => points.find((p) => p.phase === ph)
  const climbStart = firstOf('ascent'), summit = firstOf('summit') || firstOf('descent'), down = firstOf('descent')
  if (climbStart && climbStart.t > 0) marks.push({ t: climbStart.t, label: 'climb starts' })
  if (summit) marks.push({ t: summit.t, label: 'top' })
  if (down && summit && down.t - summit.t > g.tMax * 0.03) marks.push({ t: down.t, label: 'heading down' })

  const step = g.tMax > 600 ? 120 : g.tMax > 240 ? 60 : 30
  const xTicks: number[] = []
  for (let t = 0; t <= g.tMax; t += step) xTicks.push(t)

  const onMove = (e: MouseEvent<SVGRectElement>) => {
    const svg = svgRef.current
    if (!svg) return
    const box = svg.getBoundingClientRect()
    const x = ((e.clientX - box.left) / box.width) * W
    const t = ((x - ML) / (W - ML - MR)) * g.tMax
    let lo = 0, hi = points.length - 1
    while (hi - lo > 1) { const mid = (lo + hi) >> 1; if (points[mid].t < t) lo = mid; else hi = mid }
    setHover(Math.abs(points[lo].t - t) <= Math.abs(points[hi].t - t) ? lo : hi)
  }
  const hp = hover != null ? points[hover] : null
  const tipX = hp ? Math.min(X(hp.t) + 10, W - MR - 190) : 0

  return (
    <>
      <p id={summaryId} className="chart-summary">{summary}</p>
      <p className="chart-scroll-hint">Chart: scroll horizontally to view the full outing.</p>
      <div className="chart-viewport" role="region" aria-label="Scrollable elevation and heart-rate chart"
        aria-describedby={summaryId} tabIndex={0}>
        <svg ref={svgRef} className="chart" viewBox={`0 0 ${W} ${H}`} role="img"
          aria-label="Elevation and heart rate over time, with stops, pauses, filled-in pauses and daylight"
          aria-describedby={summaryId}>
      <defs>
        <linearGradient id="ele-fill" x1="0" x2="0" y1="0" y2="1">
          <stop offset="0" stopColor="#5bd1ff" stopOpacity=".35" />
          <stop offset="1" stopColor="#5bd1ff" stopOpacity=".02" />
        </linearGradient>
        <pattern id="fill-hatch" width="8" height="8" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
          <rect width="8" height="8" fill="rgba(155,123,255,.08)" />
          <line x1="0" y1="0" x2="0" y2="8" stroke="rgba(155,123,255,.35)" strokeWidth="2" />
        </pattern>
      </defs>
      {light}
      <text x={ML - 8} y={15} textAnchor="end" fill="#8aa0b4" fontSize="11">light</text>
      {bands}
      {g.eTicks.map((v) => (
        <g key={`e${v}`}>
          <line x1={ML} x2={W - MR} y1={Y(v)} y2={Y(v)} stroke="#1a2634" />
          <text x={ML - 8} y={Y(v) + 4} textAnchor="end" fill="#8aa0b4" fontSize="11">{v.toLocaleString()}</text>
        </g>
      ))}
      {g.hTicks.map((v) => (
        <text key={`h${v}`} x={W - MR + 8} y={Yh(v) + 4} fill="#ff8fab" fontSize="11">{v}</text>
      ))}
      {xTicks.map((t) => (
        <text key={`x${t}`} x={X(t)} y={H - MB + 18} textAnchor="middle" fill="#8aa0b4" fontSize="11">{t ? `${t / 60}h` : '0'}</text>
      ))}
      <path d={area} fill="url(#ele-fill)" />
      <path d={eleLine} fill="none" stroke="#5bd1ff" strokeWidth="2" />
      {eleFillLine && <path d={eleFillLine} fill="none" stroke="#5bd1ff" strokeWidth="2" strokeDasharray="6 5" opacity=".8" />}
      {g.hasHr && <path d={hrLine} fill="none" stroke="#ff8fab" strokeWidth="1.2" opacity=".75" />}
      {marks.map((m) => (
        <g key={m.label}>
          <line x1={X(m.t)} x2={X(m.t)} y1={MT} y2={H - MB} stroke="#e8eef5" strokeDasharray="4 4" opacity=".45" />
          <text x={X(m.t) + 4} y={MT + 12} fill="#e8eef5" fontSize="11" opacity=".8">{m.label}</text>
        </g>
      ))}
      <text x={ML} y={H - 4} fill="#8aa0b4" fontSize="11">elevation (ft)</text>
      {g.hasHr && <text x={W - MR} y={H - 4} textAnchor="end" fill="#ff8fab" fontSize="11">heart rate (bpm)</text>}
      {hp && (
        <g pointerEvents="none">
          <line x1={X(hp.t)} x2={X(hp.t)} y1={MT} y2={H - MB} stroke="#e8eef5" opacity=".5" />
          {hp.e != null && <circle cx={X(hp.t)} cy={Y(hp.e)} r="4" fill="#5bd1ff" />}
          <rect x={tipX} y={MT + 6} width="180" height="72" rx="8" fill="#0c141d" stroke="#223044" />
          <text x={tipX + 10} y={MT + 24} fill="#e8eef5" fontSize="12" fontWeight="600">{hm(hp.t)} · {hp.d.toFixed(2)} mi</text>
          <text x={tipX + 10} y={MT + 42} fill="#5bd1ff" fontSize="12">{hp.e != null ? `${hp.e.toLocaleString()} ft` : 'no elevation'}</text>
          <text x={tipX + 10} y={MT + 60} fill="#ff8fab" fontSize="12">{hp.hr != null ? `${hp.hr} bpm` : 'no HR'} · {STATE_TEXT[hp.state]}</text>
        </g>
      )}
        <rect x={ML} y={MT} width={W - ML - MR} height={H - MT - MB} fill="transparent"
          onMouseMove={onMove} onMouseLeave={() => setHover(null)} />
        </svg>
      </div>
    </>
  )
}
