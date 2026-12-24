// Layered route labels and the pure editing operations behind the climb editor.
// Segments use UTC epoch seconds; profile points use minutes from start_epoch.

import type {
  BaseTerrainKind, Effort, Footwear, LabelKind, LabelLayer, Labels, LabelsInput, ProfilePoint, Segment,
  SurfaceKind, SurfaceSegment, TerrainKind, TravelModeKind, TravelModeSegment,
} from './types'

export const EFFORT_LABEL: Record<Effort, string> = { easy: 'Easy', steady: 'Steady', hard: 'Hard', max: 'Max effort' }
export const FOOTWEAR_LABEL: Record<Footwear, string> = {
  'trail-runners': 'Trail runners', 'hiking-boots': 'Hiking boots', 'mountaineering-boots': 'Mountaineering boots', other: 'Other',
}

export type BaseTool = BaseTerrainKind | 'trail'
export type SurfaceTool = SurfaceKind | 'no-snow'
export type TravelModeTool = TravelModeKind | 'on-foot'
export type LayerTool = BaseTool | SurfaceTool | TravelModeTool

export const LAYER_LABEL: Record<LabelLayer, string> = {
  terrain: 'Base terrain', surface: 'Snow cover', travel_mode: 'Travel mode',
}

export const TERRAIN: Record<TerrainKind | 'trail', { label: string; color: string; hint: string }> = {
  scramble: { label: 'Scramble', color: '#ff9d5b', hint: 'Hands on rock (class 3 and up)' },
  talus: { label: 'Talus', color: '#ffd166', hint: 'Boulder fields, talus and scree' },
  offtrail: { label: 'Off-trail', color: '#5ee2a0', hint: 'Bushwhack, boot path or route-finding' },
  snow: { label: 'Snow', color: '#d9f2ff', hint: 'Legacy snow mark' },
  road: { label: 'Road', color: '#b3bfcc', hint: 'Forest road or pavement' },
  trail: { label: 'Trail', color: '#5bd1ff', hint: 'Trail (clears base-terrain marks)' },
}

export const TOOL_INFO: Record<LayerTool, { label: string; color: string; hint: string; clear?: boolean }> = {
  scramble: TERRAIN.scramble,
  talus: TERRAIN.talus,
  offtrail: TERRAIN.offtrail,
  road: TERRAIN.road,
  trail: { ...TERRAIN.trail, clear: true },
  snow: { label: 'Snow', color: '#d9f2ff', hint: 'Snow or glacier surface' },
  'no-snow': { label: 'No snow', color: '#8aa0b4', hint: 'Clears snow marks', clear: true },
  snowshoes: { label: 'Snowshoes', color: '#c3b2ff', hint: 'Snowshoes worn over shoes or boots' },
  'on-foot': { label: 'On foot', color: '#8aa0b4', hint: 'Clears snowshoe marks', clear: true },
}

export const LAYER_TOOLS: Record<LabelLayer, LayerTool[]> = {
  terrain: ['scramble', 'talus', 'offtrail', 'road', 'trail'],
  surface: ['snow', 'no-snow'],
  travel_mode: ['snowshoes', 'on-foot'],
}
export const TOOLS: BaseTool[] = LAYER_TOOLS.terrain as BaseTool[]
export const MIN_SEGMENT_S = 1

export interface LayeredSegments {
  terrain: Segment<BaseTerrainKind>[]
  surface: SurfaceSegment[]
  travel_mode: TravelModeSegment[]
}

export interface LayerReview {
  terrain: boolean
  surface: boolean
  travel_mode: boolean
}

export const pointEpoch = (start: number, p: ProfilePoint) => start + p.t * 60

/** Sorted segments without slivers; overlapping or touching segments of the same kind are merged. */
export function normalize<K extends string>(segs: Segment<K>[]): Segment<K>[] {
  const sorted = segs
    .filter((s) => s.t1 - s.t0 >= MIN_SEGMENT_S)
    .map((s) => ({ ...s }))
    .sort((a, b) => a.t0 - b.t0)
  const out: Segment<K>[] = []
  for (const s of sorted) {
    const last = out[out.length - 1]
    if (last && last.kind === s.kind && s.t0 <= last.t1) last.t1 = Math.max(last.t1, s.t1)
    else out.push(s)
  }
  return out
}

/** Paint [a,b] with one kind. A null kind clears marks in the range. */
export function paint<K extends string>(segs: Segment<K>[], a: number, b: number, kind: K | null): Segment<K>[] {
  if (b < a) [a, b] = [b, a]
  const out: Segment<K>[] = []
  for (const s of segs) {
    if (s.t1 <= a || s.t0 >= b) out.push(s)
    else {
      if (s.t0 < a) out.push({ ...s, t1: a })
      if (s.t1 > b) out.push({ ...s, t0: b })
    }
  }
  if (kind != null) out.push({ t0: a, t1: b, kind })
  return normalize(out)
}

/** Segments limited to the analyzed recording. */
export function clip<K extends string>(segs: Segment<K>[], start: number, end: number): Segment<K>[] {
  return normalize(segs.map((s) => ({ ...s, t0: Math.max(s.t0, start), t1: Math.min(s.t1, end) })))
}

/** Rounded to 0.1 s, the precision the API stores. */
export const rounded = <K extends string>(segs: Segment<K>[]) =>
  segs.map((s) => ({ kind: s.kind, t0: Math.round(s.t0 * 10) / 10, t1: Math.round(s.t1 * 10) / 10 }))

/** One interval kind per adjacent profile-point pair. Null means the layer's unmarked default/unknown. */
export function intervalKinds<K extends string>(points: ProfilePoint[], segs: Segment<K>[], start: number): (K | null)[] {
  const sorted = normalize(segs)
  const out: (K | null)[] = []
  let j = 0
  for (let i = 0; i < points.length - 1; i++) {
    const mid = start + (points[i].t + points[i + 1].t) * 30
    while (j < sorted.length && sorted[j].t1 <= mid) j++
    out.push(j < sorted.length && sorted[j].t0 <= mid ? sorted[j].kind : null)
  }
  return out
}

/** Ascent move/fill minutes by marked kind, with null representing the unmarked layer default. */
export function ascentShares<K extends string>(points: ProfilePoint[], kinds: (K | null)[]): { kind: K | null; min: number }[] {
  const acc = new Map<K | null, number>()
  for (let i = 0; i < points.length - 1; i++) {
    const p = points[i]
    if (p.phase !== 'ascent' || (p.state !== 'move' && p.state !== 'fill')) continue
    const k = kinds[i] ?? null
    acc.set(k, (acc.get(k) || 0) + (points[i + 1].t - p.t))
  }
  return [...acc].map(([kind, min]) => ({ kind, min }))
}

/** Pure, lossless coverage migration from legacy base snow to the independent surface layer. */
export function migrateLegacySnow(labels: Labels | null | undefined): LabelsInput {
  const oldTerrain = labels?.terrain || []
  const terrain = normalize(oldTerrain.filter((s): s is Segment<BaseTerrainKind> => s.kind !== 'snow'))
  const legacySnow: SurfaceSegment[] = oldTerrain
    .filter((s) => s.kind === 'snow')
    .map((s) => ({ t0: s.t0, t1: s.t1, kind: 'snow' }))
  const surface = normalize<SurfaceKind>([...(labels?.surface?.segments || []), ...legacySnow])
  return {
    terrain,
    reviewed: !!labels?.reviewed,
    surface: {
      reviewed: labels?.surface ? !!labels.surface.reviewed : !!labels?.reviewed,
      segments: surface,
    },
    travel_mode: {
      reviewed: !!labels?.travel_mode?.reviewed,
      segments: normalize<TravelModeKind>(labels?.travel_mode?.segments || []),
    },
    effort: labels?.effort ?? null,
    footwear: labels?.footwear ?? null,
    notes: labels?.notes ?? null,
  }
}

/** Index of the profile point nearest an epoch time. */
export function indexAt(points: ProfilePoint[], start: number, epoch: number): number {
  const t = (epoch - start) / 60
  let lo = 0, hi = points.length - 1
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1
    if (points[mid].t < t) lo = mid
    else hi = mid
  }
  return Math.abs(points[lo].t - t) <= Math.abs(points[hi].t - t) ? lo : hi
}

/** First point at the top (end of the ascent). */
export function topIndex(points: ProfilePoint[]): number {
  const i = points.findIndex((p) => p.phase === 'summit' || p.phase === 'descent')
  return i > 0 ? i : points.length - 1
}

export function ascentStartIndex(points: ProfilePoint[]): number {
  const i = points.findIndex((p) => p.phase === 'ascent')
  return i >= 0 ? i : 0
}

const MIRROR_M = 50
const MIRROR_FT = 130

/** Copy one active base/surface layer from the way up to matching descent intervals. */
export function mirrorToDescent<K extends LabelKind>(
  points: ProfilePoint[], segs: Segment<K>[], start: number,
): Segment<K>[] | null {
  const up: number[] = [], down: number[] = []
  points.forEach((p, i) => {
    if (p.phase === 'approach' || p.phase === 'ascent') up.push(i)
    else if (p.phase === 'descent') down.push(i)
  })
  if (up.length < 2 || down.length < 2) return null
  const kinds = intervalKinds(points, segs, start)
  const lat0 = (points[up[0]].lat * Math.PI) / 180
  const kx = 111320 * Math.cos(lat0), ky = 110540
  const raw: (K | null)[] = []
  for (const d of down.slice(0, -1)) {
    const p = points[d]
    let best = -1, bestD2 = MIRROR_M * MIRROR_M
    for (const u of up) {
      const q = points[u]
      const dx = (q.lon - p.lon) * kx, dy = (q.lat - p.lat) * ky
      const d2 = dx * dx + dy * dy
      if (d2 < bestD2 && (p.e == null || q.e == null || Math.abs(p.e - q.e) <= MIRROR_FT)) {
        bestD2 = d2
        best = u
      }
    }
    raw.push(best >= 0 && best < kinds.length ? kinds[best] : null)
  }
  const smooth = raw.map((k, i) => {
    const counts = new Map<K | null, number>()
    for (const w of raw.slice(Math.max(0, i - 2), i + 3)) counts.set(w, (counts.get(w) || 0) + 1)
    let bestK = k, bestN = counts.get(k) || 0
    for (const [w, n] of counts) if (n > bestN) { bestK = w; bestN = n }
    return bestK
  })
  const at = (i: number) => pointEpoch(start, points[i])
  let out = paint(segs, at(down[0]), at(down[down.length - 1]), null)
  for (let i = 0; i < smooth.length;) {
    let j = i
    while (j + 1 < smooth.length && smooth[j + 1] === smooth[i]) j++
    if (smooth[i]) out = paint(out, at(down[i]), at(down[j] + 1), smooth[i])
    i = j + 1
  }
  return out
}

export type Way = 'up' | 'down'
export const wayOf = (p: ProfilePoint): 'up' | 'top' | 'down' =>
  p.phase === 'descent' ? 'down' : p.phase === 'summit' ? 'top' : 'up'
export const WAY_LABEL = { up: 'Up', top: 'Top', down: 'Down' } as const

export function choosePass(points: ProfilePoint[], passes: number[], way: Way, pending: number | null): number {
  if (passes.length === 1) return passes[0]
  if (pending != null) return passes.reduce((a, b) => (Math.abs(b - pending) < Math.abs(a - pending) ? b : a))
  const going = passes.filter((i) => (wayOf(points[i]) === 'down') === (way === 'down'))
  return going.length ? going[0] : passes[0]
}

export function clockAt(startLocal: string, p: ProfilePoint): string {
  const [h, m] = startLocal.split(':').map(Number)
  if (!isFinite(h) || !isFinite(m)) return ''
  const total = Math.round(h * 60 + m + p.t) % 1440
  return `${String(Math.floor(total / 60)).padStart(2, '0')}:${String(total % 60).padStart(2, '0')}`
}
