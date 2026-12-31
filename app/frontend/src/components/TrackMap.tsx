import { useEffect, useRef } from 'react'
import * as L from 'leaflet'
import 'leaflet/dist/leaflet.css'
import type { ProfilePoint, SurfaceKind, TerrainKind, TravelModeKind } from '../types'
import { TERRAIN, type LayerReview } from '../terrain'

const BASE_LAYERS: { name: string; url: string; options: L.TileLayerOptions }[] = [
  { name: 'Topo (OpenTopoMap)', url: 'https://{s}.tile.opentopomap.org/{z}/{x}/{y}.png', options: {
    subdomains: 'abc', maxNativeZoom: 17, maxZoom: 18,
    attribution: 'Map data &copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors, SRTM · style &copy; <a href="https://opentopomap.org">OpenTopoMap</a> (CC-BY-SA)',
  } },
  { name: 'Topo (USGS)', url: 'https://basemap.nationalmap.gov/arcgis/rest/services/USGSTopo/MapServer/tile/{z}/{y}/{x}',
    options: { maxNativeZoom: 16, maxZoom: 18, attribution: '<a href="https://www.usgs.gov/programs/national-geospatial-program/national-map">USGS The National Map</a>' } },
  { name: 'Imagery (USGS)', url: 'https://basemap.nationalmap.gov/arcgis/rest/services/USGSImageryTopo/MapServer/tile/{z}/{y}/{x}',
    options: { maxNativeZoom: 16, maxZoom: 18, attribution: '<a href="https://www.usgs.gov/programs/national-geospatial-program/national-map">USGS The National Map</a>: orthoimagery' } },
]
const LAYER_KEY = 'climb-map-layer'
const PICK_PX = 22
const VISIT_GAP = 5

export interface TrackMapProps {
  points: ProfilePoint[]
  kinds: (TerrainKind | null)[]
  /** Exact independent overlays. Visitor views may use already-public legacy snow, never exact new-layer ranges. */
  surfaceKinds?: (SurfaceKind | null)[]
  travelKinds?: (TravelModeKind | null)[]
  reviewed: LayerReview
  highlight: [number, number] | null
  cursor: number | null
  pending: number | null
  onHover: (passes: number[] | null) => void
  onPick: (passes: number[]) => void
  choose: (passes: number[]) => number
  describe: (i: number) => string
  readOnly?: boolean
  /** Owner only: one conditions-estimate category per interval (null: none), drawn under the confirmed labels. */
  weather?: { values: (string | null)[]; style: (value: string) => L.PolylineOptions; label: string }
}

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c] as string))
interface Layers {
  casing: L.LayerGroup
  weather: L.LayerGroup
  surface: L.LayerGroup
  runs: L.LayerGroup
  mode: L.LayerGroup
  highlight: L.LayerGroup
  marks: L.LayerGroup
  cursor: L.CircleMarker
  pending: L.CircleMarker
}
const ll = (p: ProfilePoint): L.LatLngTuple => [p.lat, p.lon]
const isEstimate = (p: ProfilePoint) => p.state === 'fill' || p.state === 'pause'

/** Base terrain is color; snow is a wide dash halo; snowshoes are a dotted overlay. */
export function TrackMap(props: TrackMapProps) {
  const { points, kinds, surfaceKinds, travelKinds, reviewed, highlight, cursor, pending, weather } = props
  const host = useRef<HTMLDivElement>(null)
  const mapRef = useRef<L.Map | null>(null)
  const layers = useRef<Layers | null>(null)
  const latest = useRef(props)
  latest.current = props

  useEffect(() => {
    const el = host.current
    if (!el) return
    const map = L.map(el, { zoomSnap: .5, scrollWheelZoom: false }).setView([47.5, -121.7], 9)
    mapRef.current = map
    const bases: Record<string, L.TileLayer> = {}
    for (const b of BASE_LAYERS) bases[b.name] = L.tileLayer(b.url, b.options)
    let chosen = BASE_LAYERS[0].name
    try { const saved = window.localStorage.getItem(LAYER_KEY); if (saved && bases[saved]) chosen = saved } catch { /* unavailable */ }
    bases[chosen].addTo(map)
    L.control.layers(bases, undefined, { position: 'topright' }).addTo(map)
    L.control.scale({ imperial: true, metric: false, position: 'topleft' }).addTo(map)
    map.on('baselayerchange', (e: L.LayersControlEvent) => { try { window.localStorage.setItem(LAYER_KEY, e.name) } catch { /* ignore */ } })

    const pane = (name: string, z: number) => { map.createPane(name).style.zIndex = String(z); return name }
    // The estimate sits between the casing and the halo, so confirmed snow (425) and the runs (430) stay on top.
    const casingPane = pane('climb-casing', 410), weatherPane = pane('climb-weather', 415), haloPane = pane('climb-halo', 420)
    const surfacePane = pane('climb-surface', 425), runsPane = pane('climb-runs', 430)
    const modePane = pane('climb-mode', 435), marksPane = pane('climb-marks', 640)
    layers.current = {
      casing: L.layerGroup([], { pane: casingPane }).addTo(map),
      weather: L.layerGroup([], { pane: weatherPane }).addTo(map),
      highlight: L.layerGroup([], { pane: haloPane }).addTo(map),
      surface: L.layerGroup([], { pane: surfacePane }).addTo(map),
      runs: L.layerGroup([], { pane: runsPane }).addTo(map),
      mode: L.layerGroup([], { pane: modePane }).addTo(map),
      marks: L.layerGroup([], { pane: marksPane }).addTo(map),
      cursor: L.circleMarker([0, 0], { pane: marksPane, radius: 7, color: '#0b1016', weight: 2, fillColor: '#fff', fillOpacity: 1, interactive: false }),
      pending: L.circleMarker([0, 0], { pane: marksPane, radius: 8, color: '#0b1016', weight: 2, fillColor: '#ff9d5b', fillOpacity: 1, interactive: false }),
    }
    map.on('click focus', () => map.scrollWheelZoom.enable())
    map.on('mouseout blur', () => map.scrollWheelZoom.disable())

    const passesAt = (at: L.Point): number[] | null => {
      const pts = latest.current.points, near: { i: number; d: number }[] = []
      for (let i = 0; i < pts.length; i++) { const d = map.latLngToContainerPoint(ll(pts[i])).distanceTo(at); if (d <= PICK_PX) near.push({ i, d }) }
      if (!near.length) return null
      const passes: { i: number; d: number }[][] = []
      for (const c of near) { const last = passes[passes.length - 1]; if (last && c.i - last[last.length - 1].i <= VISIT_GAP) last.push(c); else passes.push([c]) }
      return passes.map((p) => p.reduce((a, b) => b.d < a.d ? b : a).i)
    }
    const tip = L.tooltip({ direction: 'top', offset: [0, -12], opacity: 1, className: 'track-tip' })
    const showTip = (passes: number[] | null) => {
      if (!passes) { map.closeTooltip(tip); return }
      const { points: pts, choose, describe } = latest.current, target = choose(passes)
      tip.setLatLng(ll(pts[target])).setContent(passes.map((i) => `<div class="${i === target ? 'pass target' : 'pass'}">${esc(describe(i))}</div>`).join(''))
      map.openTooltip(tip)
    }
    let frame = 0
    map.on('mousemove', (e: L.LeafletMouseEvent) => { const at = e.containerPoint; cancelAnimationFrame(frame); frame = requestAnimationFrame(() => {
      const passes = passesAt(at); el.classList.toggle('near-track', passes != null && !latest.current.readOnly); showTip(passes); latest.current.onHover(passes)
    }) })
    map.on('mouseout', () => { cancelAnimationFrame(frame); el.classList.remove('near-track'); showTip(null); latest.current.onHover(null) })
    map.on('click', (e: L.LeafletMouseEvent) => { if (!latest.current.readOnly) { const passes = passesAt(e.containerPoint); if (passes) latest.current.onPick(passes) } })
    const ro = new ResizeObserver(() => map.invalidateSize()); ro.observe(el)
    return () => { cancelAnimationFrame(frame); ro.disconnect(); map.remove(); mapRef.current = null; layers.current = null }
  }, [])

  useEffect(() => {
    const map = mapRef.current, g = layers.current
    if (!map || !g || points.length < 2) return
    g.casing.clearLayers(); g.marks.clearLayers()
    const line = L.polyline(points.map(ll), { pane: 'climb-casing', color: '#0b1016', weight: 9, opacity: .8, interactive: false })
    g.casing.addLayer(line)
    const top = points.findIndex((p) => p.phase === 'summit' || p.phase === 'descent')
    const startPt = points.find((p) => p.phase === 'ascent') || points[0]
    g.marks.addLayer(L.circleMarker(ll(startPt), { pane: 'climb-marks', radius: 6, color: '#0b1016', weight: 2, fillColor: '#5ee2a0', fillOpacity: 1 }).bindTooltip('climb starts'))
    if (top > 0) g.marks.addLayer(L.circleMarker(ll(points[top]), { pane: 'climb-marks', radius: 6, color: '#0b1016', weight: 2, fillColor: '#ff6b7a', fillOpacity: 1 }).bindTooltip('top'))
    map.fitBounds(line.getBounds(), { padding: [24, 24], maxZoom: 16 })
  }, [points])

  useEffect(() => {
    const g = layers.current
    if (!g || points.length < 2) return
    g.runs.clearLayers(); g.surface.clearLayers(); g.mode.clearLayers()
    let i = 0
    while (i < points.length - 1) {
      const k = kinds[i] ?? null, est = isEstimate(points[i]); let j = i
      while (j + 1 < points.length - 1 && (kinds[j + 1] ?? null) === k && isEstimate(points[j + 1]) === est) j++
      const color = k ? TERRAIN[k].color : reviewed.terrain ? TERRAIN.trail.color : '#8aa0b4'
      g.runs.addLayer(L.polyline(points.slice(i, j + 2).map(ll), { pane: 'climb-runs', color,
        weight: 4, opacity: .95, dashArray: est ? '6 7' : !k && !reviewed.terrain ? '3 6' : undefined, interactive: false }))
      i = j + 1
    }
    const overlayRuns = <K extends string>(values: (K | null)[] | undefined, kind: K, group: L.LayerGroup, options: L.PolylineOptions) => {
      if (!values) return
      for (let a = 0; a < points.length - 1;) {
        if (values[a] !== kind) { a++; continue }
        let b = a
        while (b + 1 < points.length - 1 && values[b + 1] === kind) b++
        group.addLayer(L.polyline(points.slice(a, b + 2).map(ll), { ...options, interactive: false }))
        a = b + 1
      }
    }
    overlayRuns(surfaceKinds, 'snow', g.surface, { pane: 'climb-surface', color: '#d9f2ff', weight: 10, opacity: .72, dashArray: '10 8', lineCap: 'butt' })
    overlayRuns(travelKinds, 'snowshoes', g.mode, { pane: 'climb-mode', color: '#c3b2ff', weight: 6, opacity: .95, dashArray: '1 10', lineCap: 'round' })
  }, [points, kinds, surfaceKinds, travelKinds, reviewed])

  useEffect(() => {
    const g = layers.current
    if (!g) return
    g.weather.clearLayers()
    if (!weather || points.length < 2) return
    const values = weather.values
    for (let a = 0; a < points.length - 1;) {
      const v = values[a] ?? null
      let b = a
      while (b + 1 < points.length - 1 && (values[b + 1] ?? null) === v) b++
      if (v != null) g.weather.addLayer(L.polyline(points.slice(a, b + 2).map(ll), { lineCap: 'butt', ...weather.style(v), pane: 'climb-weather', interactive: false }))
      a = b + 1
    }
  }, [points, weather])

  useEffect(() => {
    const g = layers.current
    if (!g) return
    g.highlight.clearLayers()
    if (!highlight) return
    const [a, b] = highlight[0] <= highlight[1] ? highlight : [highlight[1], highlight[0]]
    if (b > a) g.highlight.addLayer(L.polyline(points.slice(a, b + 1).map(ll), { pane: 'climb-halo', color: '#fff', weight: 14, opacity: .6, interactive: false }))
  }, [points, highlight])
  useEffect(() => { const map = mapRef.current, g = layers.current; if (!map || !g) return; if (cursor != null && points[cursor]) g.cursor.setLatLng(ll(points[cursor])).addTo(map); else g.cursor.remove() }, [points, cursor])
  useEffect(() => { const map = mapRef.current, g = layers.current; if (!map || !g) return; if (pending != null && points[pending]) g.pending.setLatLng(ll(points[pending])).addTo(map); else g.pending.remove() }, [points, pending])

  const exact = surfaceKinds || travelKinds ? ' Base terrain uses color, snow uses broad dashes, and snowshoes use dots.' : ''
  const unknown = [!reviewed.terrain && 'base terrain', surfaceKinds && !reviewed.surface && 'snow cover',
    travelKinds && !reviewed.travel_mode && 'travel mode'].filter(Boolean)
  const reviewText = unknown.length ? ` Unmarked ${unknown.join(', ')} remains unknown.` : ' Reviewed unmarked ranges use their layer defaults.'
  const estimate = weather ? ` A wide translucent band under the track shows the ${weather.label.toLowerCase()} (an estimate, not a label).` : ''
  return <div ref={host} className="trackmap" role="region" aria-label={`Map of the track.${exact}${reviewText}${estimate} ${props.readOnly ? 'Move over the track for details.' : 'Click the track to set where a mark starts and ends.'}`} />
}
