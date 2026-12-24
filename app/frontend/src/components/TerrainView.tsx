import { useId, useMemo, useState } from 'react'
import type { Climb, ClimbDetail, DerivedLayer, PublicClimb, SurfaceSegment } from '../types'
import { EFFORT_LABEL, FOOTWEAR_LABEL, TERRAIN, WAY_LABEL, type LayerReview, type Way, ascentShares, choosePass, clip, clockAt, intervalKinds, pointEpoch, wayOf } from '../terrain'
import { fmtHours, fmtInt } from '../util'
import { TerrainProfile } from './TerrainProfile'
import { TrackMap } from './TrackMap'

const noop = () => undefined
const pct = (v: number | undefined) => `${Math.round((v || 0) * 100)}%`
const provenance = (layer: DerivedLayer | undefined) => layer ? `${layer.provenance.replace('-', ' ')}, ${layer.confidence} confidence` : 'unknown'

/** Public climb view: exact compatible base terrain, aggregate-only new surface and travel-mode facts. */
export function TerrainView({ climb, detail }: { climb: Climb | PublicClimb; detail: ClimbDetail }) {
  const points = detail.profile, start = detail.start_epoch as number
  const end = detail.end_epoch ?? pointEpoch(start, points[points.length - 1]), labels = climb.labels
  const allSegs = useMemo(() => clip(labels?.terrain || [], start, end), [labels, start, end])
  const segs = useMemo(() => allSegs.filter((s) => s.kind !== 'snow'), [allSegs])
  const legacySnow = useMemo<SurfaceSegment[]>(() => allSegs
    .filter((s) => s.kind === 'snow')
    .map((s) => ({ t0: s.t0, t1: s.t1, kind: 'snow' })), [allSegs])
  const derived = labels?.derived
  const showLegacySurface = legacySnow.length > 0 || (!!labels && !labels.surface && !derived?.surface)
  const reviewed = useMemo<LayerReview>(() => ({
    terrain: !!labels?.reviewed,
    surface: labels?.surface ? !!labels.surface.reviewed : showLegacySurface ? !!labels?.reviewed : false,
    travel_mode: !!labels?.travel_mode?.reviewed,
  }), [labels, showLegacySurface])
  const kinds = useMemo(() => intervalKinds(points, segs, start), [points, segs, start])
  const legacySurfaceKinds = useMemo(() => intervalKinds(points, legacySnow, start), [points, legacySnow, start])
  const shares = useMemo(() => ascentShares(points, kinds), [points, kinds])
  const legacySurface = useMemo<DerivedLayer | undefined>(() => {
    if (!showLegacySurface) return undefined
    const layerShares = ascentShares(points, legacySurfaceKinds)
    const total = layerShares.reduce((sum, share) => sum + share.min, 0)
    const snowMinutes = layerShares.find((share) => share.kind === 'snow')?.min || 0
    let filledSnow = 0
    for (let i = 0; i < points.length - 1; i++) {
      const point = points[i]
      if (point.phase === 'ascent' && point.state === 'fill' && legacySurfaceKinds[i] === 'snow')
        filledSnow += points[i + 1].t - point.t
    }
    const hasMarks = legacySnow.length > 0
    return {
      reviewed: reviewed.surface,
      provenance: reviewed.surface ? 'marked' : hasMarks ? 'partly-marked' : 'unknown',
      confidence: reviewed.surface ? 'high' : hasMarks ? 'partial' : 'unknown',
      minutes: { snow: snowMinutes },
      shares: { snow: total ? snowMinutes / total : 0 },
      filled_overlap_minutes: { snow: filledSnow },
    }
  }, [legacySnow.length, legacySurfaceKinds, points, reviewed.surface, showLegacySurface])
  const profileSummaryId = useId()
  const canWay = useMemo(() => points.some((p) => p.phase === 'descent') && points.some((p) => p.phase === 'ascent'), [points])
  const [hover, setHover] = useState<number[] | null>(null), [way, setWay] = useState<Way>('up')
  const choose = (passes: number[]) => choosePass(points, passes, way, null)
  const cursor = hover ? choose(hover) : null
  const ghosts = hover && hover.length > 1 ? hover.filter((i) => i !== cursor) : []
  const describe = (i: number) => {
    const p = points[i], n = Math.min(i, kinds.length - 1)
    const kind = kinds[n]
    const base = kind ? TERRAIN[kind].label : reviewed.terrain ? 'Trail' : 'Base terrain unknown'
    const snow = showLegacySurface
      ? legacySurfaceKinds[n] === 'snow' ? 'Snow cover' : reviewed.surface ? 'No snow' : 'Snow cover unknown'
      : null
    return [WAY_LABEL[wayOf(p)], clockAt(detail.start_local, p), p.e != null ? `${fmtInt(p.e)} ft` : 'no elevation',
      ...(p.hr != null ? [`${p.hr} bpm`] : []), `${p.d.toFixed(1)} mi`, base, ...(snow ? [snow] : [])].join(' · ')
  }
  const total = shares.reduce((sum, x) => sum + x.min, 0) || 1
  const marked = reviewed.terrain ? 'Base terrain reviewed; everything unmarked is trail.'
    : segs.length ? 'Some base terrain is marked; the unmarked remainder is unknown.' : 'Base terrain is unknown.'
  const about = [labels?.effort && `Perceived effort: ${EFFORT_LABEL[labels.effort]}`,
    labels?.footwear && `Shoes/boots: ${FOOTWEAR_LABEL[labels.footwear]}`].filter(Boolean).join(' · ')
  const shareSummary = shares.length ? shares.map((s) => {
    const label = s.kind ? TERRAIN[s.kind].label : reviewed.terrain ? 'Trail' : 'Unknown'
    return `${label} ${Math.round(s.min / total * 100)}% (${fmtHours(s.min / 60)})`
  }).join(', ') : 'unknown'
  const surface = derived?.surface || legacySurface, mode = derived?.travel_mode
  const snow = surface?.shares.snow, snowshoe = mode?.shares.snowshoes
  const aggregateText = (name: string, value: number | undefined, layer: DerivedLayer | undefined, reviewedDefault: string) => {
    if (!layer) return `${name} unknown.`
    const known = Object.values(layer.shares).reduce((sum, share) => sum + share, 0)
    const remainder = Math.max(0, 1 - known)
    const remainderText = layer.reviewed ? `unmarked remainder is ${reviewedDefault}` : `unknown remainder ${pct(remainder)}`
    return `${name} ${pct(value)} of ascent moving time; ${remainderText}; ${provenance(layer)}.`
  }
  const surfaceText = aggregateText('Snow', snow, surface, 'no snow')
  const modeText = aggregateText('Snowshoes', snowshoe, mode, 'on foot')
  const surfaceFill = surface?.filled_overlap_minutes.snow || 0
  const modeFill = mode?.filled_overlap_minutes.snowshoes || 0

  return (
    <section id="terrain" className="panel terrain" aria-labelledby="terrain-h">
      <div className="terrain-head"><h2 id="terrain-h">Route, snow, and equipment</h2>
        {canWay && <span className="waytoggle" role="group" aria-label="Where the route passes twice, the map follows">
          <button type="button" aria-pressed={way === 'up'} onClick={() => setWay('up')}>Way up</button>
          <button type="button" aria-pressed={way === 'down'} onClick={() => setWay('down')}>Way down</button></span>}
      </div>
      <p className="muted small">{marked}{about && ` ${about}.`} Measured usable heart rate, when present, remains primary for engine and hard-day semantics.</p>
      <div className="layer-summaries public-layer-summaries">
        <div><b>Base terrain</b><span>{shareSummary}</span></div>
        <div><b>Snow cover</b><span>{surfaceText}</span></div>
        <div><b>Travel mode</b><span>{modeText}</span></div>
      </div>
      {surfaceFill > .5 && <p className="muted small">Marked snow includes {Math.round(surfaceFill)} aggregate minute{Math.round(surfaceFill) === 1 ? '' : 's'} filled across watch pauses.</p>}
      {modeFill > .5 && <p className="muted small">Marked snowshoe travel includes {Math.round(modeFill)} aggregate minute{Math.round(modeFill) === 1 ? '' : 's'} filled across watch pauses.</p>}
      <p className="muted small privacy-note">The map shows exact base-terrain marks and compatible legacy snow marks. New snow-cover and travel-mode timing is shared only as ascent aggregates.</p>
      <TrackMap points={points} kinds={kinds} surfaceKinds={showLegacySurface ? legacySurfaceKinds : undefined}
        reviewed={reviewed} highlight={null} cursor={cursor} pending={null} readOnly
        onHover={setHover} onPick={noop} choose={choose} describe={describe} />
      <p id={profileSummaryId} className="chart-summary">{marked} Base moving time: {shareSummary}. {surfaceText} {modeText}</p>
      <TerrainProfile points={points} kinds={kinds} surfaceKinds={showLegacySurface ? legacySurfaceKinds : undefined}
        reviewed={reviewed} startLocal={detail.start_local} cursor={cursor} ghosts={ghosts}
        pending={null} highlight={null} readOnly onHover={(i) => setHover(i == null ? null : [i])}
        onPick={noop} onRange={noop} onCancel={noop} descriptionId={profileSummaryId} />
      <details className="segment-disclosure"><summary>Layer details</summary>
        <dl className="layer-facts"><dt>Base terrain</dt><dd>{marked} {shareSummary}.</dd>
          <dt>Snow cover</dt><dd>{surfaceText}</dd><dt>Travel mode</dt><dd>{modeText}</dd></dl>
      </details>
    </section>
  )
}
