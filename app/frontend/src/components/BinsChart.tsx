import { useId } from 'react'
import type { Bin } from '../types'
import { niceTicks, scale } from './charts'

const W = 1000, H = 260, ML = 58, MR = 54, MT = 16, MB = 44

/** Vertical speed for each ~250 ft of climbing (bars) with average heart rate (line). */
export function BinsChart({ bins }: { bins: Bin[] }) {
  const summaryId = useId()
  const rows = bins.filter((b) => b.rate != null)
  if (!rows.length) return <p className="muted">No climbing segments to show.</p>
  const rates = rows.map((b) => b.rate as number)
  const hrs = rows.map((b) => b.avg_hr).filter((v): v is number => v != null)
  const rHi = Math.max(...rates) * 1.12
  const hLo = hrs.length ? Math.min(...hrs) - 5 : 0, hHi = hrs.length ? Math.max(...hrs) + 5 : 1
  const slot = (W - ML - MR) / rows.length
  const X = (i: number) => ML + slot * (i + 0.5)
  const Y = scale(0, rHi, H - MB, MT)
  const Yh = scale(hLo, hHi, H - MB, MT)
  const every = Math.ceil(rows.length / 14)
  // Heart-rate line in runs, broken where a bin has no HR (e.g. mostly a filled-in pause).
  const hrRuns: string[][] = [[]]
  rows.forEach((b, i) => {
    if (b.avg_hr == null) { if (hrRuns[hrRuns.length - 1].length) hrRuns.push([]); return }
    hrRuns[hrRuns.length - 1].push(`${X(i).toFixed(1)},${Yh(b.avg_hr).toFixed(1)}`)
  })
  const isFilled = (b: Bin) => (b.filled_min || 0) > 0.25 * b.time_min
  const fastest = rows.reduce((best, b) => (b.rate as number) > (best.rate as number) ? b : best)
  const slowest = rows.reduce((best, b) => (b.rate as number) < (best.rate as number) ? b : best)
  const band = (b: Bin) => `${b.start_ele.toLocaleString()}–${b.end_ele.toLocaleString()} ft at ${(b.rate as number).toLocaleString()} ft/h`
  const summary = `${rows.length} climbing segment${rows.length === 1 ? '' : 's'}. Fastest: ${band(fastest)}. Slowest: ${band(slowest)}.`
  return (
    <>
      <p id={summaryId} className="chart-summary">{summary}</p>
      <p className="chart-scroll-hint">Chart: scroll horizontally to view every elevation band.</p>
      <div className="chart-viewport" role="region" aria-label="Scrollable pace-by-elevation chart"
        aria-describedby={summaryId} tabIndex={0}>
        <svg className="chart" viewBox={`0 0 ${W} ${H}`} role="img"
          aria-label="Vertical speed and heart rate for each 250 feet of climbing" aria-describedby={summaryId}>
      {niceTicks(0, rHi, 4).map((v) => (
        <g key={v}>
          <line x1={ML} x2={W - MR} y1={Y(v)} y2={Y(v)} stroke="#1a2634" />
          <text x={ML - 8} y={Y(v) + 4} textAnchor="end" fill="#8aa0b4" fontSize="11">{v.toLocaleString()}</text>
        </g>
      ))}
      {hrs.length > 0 && niceTicks(hLo, hHi, 3).map((v) => (
        <text key={`h${v}`} x={W - MR + 8} y={Yh(v) + 4} fill="#ff8fab" fontSize="11">{v}</text>
      ))}
      {rows.map((b, i) => (
        <g key={i}>
          <rect x={X(i) - slot * 0.36} y={Y(b.rate as number)} width={slot * 0.72} height={H - MB - Y(b.rate as number)}
            rx="3" fill={isFilled(b) ? '#9b7bff' : '#5bd1ff'} opacity=".75">
            <title>{`${b.start_ele.toLocaleString()}–${b.end_ele.toLocaleString()} ft: ${(b.rate as number).toLocaleString()} ft/h` +
              `${b.avg_hr != null ? `, HR ${Math.round(b.avg_hr)}` : ''}, ${b.time_min.toFixed(1)} min moving` +
              `${isFilled(b) ? ' (mostly a filled-in pause)' : ''}`}</title>
          </rect>
          {i % every === 0 && (
            <text x={X(i)} y={H - MB + 16} textAnchor="middle" fill="#8aa0b4" fontSize="11">{b.start_ele.toLocaleString()}</text>
          )}
        </g>
      ))}
      {hrRuns.filter((r) => r.length).map((r, i) => (
        <polyline key={`hr${i}`} points={r.join(' ')} fill="none" stroke="#ff8fab" strokeWidth="2" />
      ))}
      <text x={ML} y={H - 6} fill="#8aa0b4" fontSize="11">ft/h, by starting elevation (ft)</text>
        {hrs.length > 0 && <text x={W - MR} y={H - 6} textAnchor="end" fill="#ff8fab" fontSize="11">avg HR (bpm)</text>}
        </svg>
      </div>
    </>
  )
}
