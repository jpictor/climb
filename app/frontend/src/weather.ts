// The conditions estimate on the owner's climb page: categories, styles and legend text per weather layer, and
// the pure steps behind "Accept suggested snow ranges". Snapshot times are UTC epoch seconds.

import type {
  NumericRange, OwnerWeatherSnapshot, ProfilePoint, SnowGround, SurfaceSegment, WeatherConfidence, WeatherLayerSegment,
  WeatherSource, WeatherState, WeatherSuggestion,
} from './types'
import { ascentShares, clockAt, intervalKinds, normalize, paint } from './terrain'

export type WeatherLayerKey = 'snow' | 'precipitation' | 'temperature' | 'wind_chill'
export const WEATHER_LAYERS: WeatherLayerKey[] = ['snow', 'precipitation', 'temperature', 'wind_chill']
export const WEATHER_LAYER_LABEL: Record<WeatherLayerKey, string> = {
  snow: 'Snow cover estimate', precipitation: 'Precipitation', temperature: 'Temperature', wind_chill: 'Wind chill',
}
/** localStorage key of the selected weather layer. */
export const WEATHER_LAYER_STORAGE = 'climb-weather-layer'

/** The owner page's shared estimate view: the loaded snapshot, the chosen layer and whether it's drawn. */
export interface WeatherView {
  snapshot: OwnerWeatherSnapshot | null
  layer: WeatherLayerKey
  show: boolean
}

export const SOURCE_LABEL: Record<WeatherSource, string> = {
  hrrr: 'NOAA HRRR', snodas: 'NOAA/NOHRSC SNODAS', awdb: 'USDA NRCS SNOTEL',
}
export const CONFIDENCE_LABEL: Record<WeatherConfidence, string> = {
  high: 'high confidence', medium: 'medium confidence', low: 'low confidence', unknown: 'confidence unknown',
}
/** States in which the estimate is still being made (the panel polls). */
export const WEATHER_IN_PROGRESS: WeatherState[] = ['QUEUED', 'WAITING_CACHE', 'PROCESSING']
/** States with a snapshot to show. */
export const WEATHER_HAS_SNAPSHOT: WeatherState[] = ['READY', 'PARTIAL', 'STALE']

export interface WeatherStyle { label: string; color: string; dash?: string }

// Temperature and wind chill: 5 °C bands on ColorBrewer's RdYlBu (cold blue to warm red), chosen as safe for
// color-vision deficiencies; the words in the legend and segment list carry the value too.
const TEMP_EDGES_C = [-15, -10, -5, 0, 5, 10, 20]
const TEMP_COLORS = ['#4575b4', '#74add1', '#abd9e9', '#e0f3f8', '#fee090', '#fdae61', '#f46d43', '#d73027']
const toF = (c: number) => Math.round(c * 9 / 5 + 32)
const minus = (n: number) => String(n).replace('-', '−')
const fmtC = (c: number) => minus(Math.round(c * 10) / 10)

function bandOf(c: number): number {
  let i = 0
  while (i < TEMP_EDGES_C.length && c >= TEMP_EDGES_C[i]) i++
  return i
}
function bandLabel(i: number): string {
  const lo = TEMP_EDGES_C[i - 1], hi = TEMP_EDGES_C[i]
  if (lo === undefined) return `Below ${minus(toF(hi))} °F (${minus(hi)} °C)`
  if (hi === undefined) return `${minus(toF(lo))} °F (${minus(lo)} °C) and above`
  return `${minus(toF(lo))} to ${minus(toF(hi))} °F (${minus(lo)} to ${minus(hi)} °C)`
}

const UNKNOWN: WeatherStyle = { label: 'Unknown', color: '#9a9a9a', dash: '1 9' }
const SNOW_STYLE: Record<SnowGround, WeatherStyle> = {
  likely: { label: 'Snow likely', color: '#eaf6ff', dash: '14 4' },
  possible: { label: 'Snow possible', color: '#8ec9ee', dash: '4 12' },
  unlikely: { label: 'Snow unlikely', color: '#5f7387', dash: '2 14' },
  unknown: UNKNOWN,
}
const PRECIP_STYLE: Record<string, WeatherStyle> = {
  none: { label: 'No precipitation', color: '#6b7d8f', dash: '2 12' },
  rain: { label: 'Rain', color: '#1b9e77' },
  snow: { label: 'Snow falling', color: '#7fb8ff', dash: '10 4 2 4' },
  mixed: { label: 'Rain and snow', color: '#b07fff', dash: '6 4' },
  unknown: UNKNOWN,
}

/** Style of one category value of a layer (null: no estimate there). */
export function styleOf(layer: WeatherLayerKey, value: string): WeatherStyle {
  if (layer === 'snow') return SNOW_STYLE[value as SnowGround] || UNKNOWN
  if (layer === 'precipitation') return PRECIP_STYLE[value] || UNKNOWN
  const i = Number(value.slice(1))
  if (value[0] !== 't' || !Number.isInteger(i)) return UNKNOWN
  // Wind chill keeps the temperature colors with its own dash spacing, so the two read apart.
  return { label: bandLabel(i), color: TEMP_COLORS[i], dash: layer === 'wind_chill' ? '3 7' : undefined }
}

/** Legend entries, in reading order. */
export function legend(layer: WeatherLayerKey): ({ key: string } & WeatherStyle)[] {
  const keys = layer === 'snow' ? Object.keys(SNOW_STYLE) : layer === 'precipitation' ? Object.keys(PRECIP_STYLE)
    : [...TEMP_COLORS.map((_, i) => `t${i}`), 'unknown']
  return keys.map((key) => ({ key, ...styleOf(layer, key) }))
}

type AnySegment = WeatherLayerSegment<unknown>
function segmentsOf(snapshot: OwnerWeatherSnapshot, layer: WeatherLayerKey): AnySegment[] {
  const l = snapshot.layers
  const segs = layer === 'snow' ? l.snow_ground : layer === 'precipitation' ? l.precipitation
    : layer === 'temperature' ? l.temperature_c : l.wind_chill_c
  return [...(segs as AnySegment[])].sort((a, b) => a.start_epoch_s - b.start_epoch_s)
}

function categoryOf(layer: WeatherLayerKey, seg: AnySegment): string {
  if (layer === 'snow') return String(seg.value)
  if (layer === 'precipitation') return (seg.value as { kind: string }).kind
  const r = seg.value as NumericRange | null
  return r ? `t${bandOf((r.minimum + r.maximum) / 2)}` : 'unknown'
}

/** One category per adjacent profile-point pair (by the interval's midpoint, like the label layers); null = no estimate. */
export function weatherValues(points: ProfilePoint[], start: number, snapshot: OwnerWeatherSnapshot, layer: WeatherLayerKey): (string | null)[] {
  const segs = segmentsOf(snapshot, layer)
  const out: (string | null)[] = []
  let j = 0
  for (let i = 0; i < points.length - 1; i++) {
    const mid = start + (points[i].t + points[i + 1].t) * 30
    while (j < segs.length && segs[j].end_epoch_s <= mid) j++
    out.push(j < segs.length && segs[j].start_epoch_s <= mid ? categoryOf(layer, segs[j]) : null)
  }
  return out
}

/** Words for one segment's value. */
export function valueText(layer: WeatherLayerKey, seg: AnySegment): string {
  if (layer === 'snow') return styleOf(layer, String(seg.value)).label
  if (layer === 'precipitation') {
    const v = seg.value as { amount_mm: number | null; kind: string }
    const label = styleOf(layer, v.kind).label
    return v.amount_mm != null && v.kind !== 'none' ? `${label}, ${v.amount_mm} mm` : label
  }
  const r = seg.value as NumericRange | null
  if (!r) return 'Unknown'
  const f = toF(r.minimum) === toF(r.maximum) ? `${minus(toF(r.minimum))} °F` : `${minus(toF(r.minimum))} to ${minus(toF(r.maximum))} °F`
  const c = r.minimum === r.maximum ? `${fmtC(r.minimum)} °C` : `${fmtC(r.minimum)} to ${fmtC(r.maximum)} °C`
  return `${f} (${c})`
}

export const clockAtEpoch = (startLocal: string, start: number, epoch: number) =>
  clockAt(startLocal, { t: (epoch - start) / 60 } as ProfilePoint)

export interface WeatherRow { start: number; end: number; text: string; confidence: WeatherConfidence; sources: WeatherSource[] }

/** The selected layer's segments in time order, for the accessible list. */
export function weatherRows(snapshot: OwnerWeatherSnapshot, layer: WeatherLayerKey): WeatherRow[] {
  return segmentsOf(snapshot, layer).map((s) => ({
    start: s.start_epoch_s, end: s.end_epoch_s, text: valueText(layer, s), confidence: s.confidence, sources: s.provenance.sources,
  }))
}

/** The suggested snow ranges the owner may accept: medium or high confidence only, clipped to the recording. */
export function suggestionsToSurface(suggestions: WeatherSuggestion[], start: number, end: number): SurfaceSegment[] {
  return normalize(suggestions
    .filter((s) => s.kind === 'surface_snow' && (s.confidence === 'medium' || s.confidence === 'high'))
    .map((s) => ({ t0: Math.max(s.start_epoch_s, start), t1: Math.min(s.end_epoch_s, end), kind: 'snow' as const })))
}

/** The parts of `a` that `b` doesn't cover. */
function subtract(a: SurfaceSegment[], b: SurfaceSegment[]): SurfaceSegment[] {
  let out = normalize(a)
  for (const s of b) out = paint(out, s.t0, s.t1, null)
  return out
}

const snowShare = (points: ProfilePoint[], segs: SurfaceSegment[], start: number) => {
  const shares = ascentShares(points, intervalKinds(points, segs, start))
  const total = shares.reduce((sum, x) => sum + x.min, 0)
  return total ? (shares.find((x) => x.kind === 'snow')?.min || 0) / total : 0
}

export interface SurfaceDiff {
  /** Suggested time not marked yet: what accepting adds. */
  added: SurfaceSegment[]
  /** Suggested time already marked as snow. */
  overlap: SurfaceSegment[]
  /** The owner's existing snow ranges, all kept. */
  unchanged: SurfaceSegment[]
  /** The snow layer after accepting: existing plus suggested. */
  merged: SurfaceSegment[]
  /** Snow share of ascent moving time before and after. */
  shareBefore: number
  shareAfter: number
}

export function diffSurface(points: ProfilePoint[], start: number, current: SurfaceSegment[], proposed: SurfaceSegment[]): SurfaceDiff {
  const added = subtract(proposed, current)
  const merged = normalize([...current, ...proposed])
  return {
    added, overlap: subtract(proposed, added), unchanged: normalize(current), merged,
    shareBefore: snowShare(points, current, start), shareAfter: snowShare(points, merged, start),
  }
}
