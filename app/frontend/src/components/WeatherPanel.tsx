import { useEffect, useState } from 'react'
import { api } from '../api'
import type { Climb, ClimbDetail, OwnerWeatherSnapshot, WeatherAvailability, WeatherCompact, WeatherState } from '../types'
import {
  CONFIDENCE_LABEL, SOURCE_LABEL, WEATHER_HAS_SNAPSHOT, WEATHER_IN_PROGRESS, WEATHER_LAYERS, WEATHER_LAYER_LABEL,
  WEATHER_LAYER_STORAGE, type WeatherLayerKey, type WeatherView, clockAtEpoch, legend, weatherRows,
} from '../weather'

const POLL_MS = 8000

const STATE_TEXT: Record<WeatherState, string> = {
  NOT_REQUESTED: 'No conditions estimate for this climb yet.',
  QUEUED: 'The estimate is queued. This section updates on its own.',
  WAITING_CACHE: 'Waiting for the weather sources to be fetched. This section updates on its own.',
  PROCESSING: 'The estimate is being made. This section updates on its own.',
  READY: 'Estimate ready.',
  PARTIAL: 'Partial estimate: a source was missing for part of the climb, so some layers have gaps.',
  STALE: "The estimate couldn't be updated, so this is the previous one.",
  FAILED: "The estimate couldn't be made.",
  NOT_APPLICABLE: 'No conditions estimate: this climb has no timed positions to match with weather data.',
  OUTSIDE_COVERAGE: 'No conditions estimate: this climb is outside the weather coverage (Washington, Oregon and Idaho).',
}
const STALLED_TEXT = 'The estimate has been pending for hours and looks stuck. Refresh it to ask again.'
const AVAILABILITY: Record<WeatherAvailability, string> = { available: 'available', partial: 'partly', unknown: 'unknown' }

interface Props {
  climb: Climb
  detail: ClimbDetail
  view: WeatherView
  onView: (v: WeatherView) => void
  /** Reads the estimate (state and snapshot) and stores it on the page. */
  onLoad: () => Promise<OwnerWeatherSnapshot | null>
  onWeather: (w: WeatherCompact | null) => void
}

/** Owner only: the conditions estimate for one climb. It never changes labels or the report. */
export function WeatherPanel({ climb, detail, view, onView, onLoad, onWeather }: Props) {
  const w = climb.weather ?? null
  const state: WeatherState = w?.state ?? 'NOT_REQUESTED'
  const start = detail.start_epoch as number
  const [loaded, setLoaded] = useState(false)
  const [loading, setLoading] = useState(false)
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const stalled = WEATHER_IN_PROGRESS.includes(state) && !!w?.stalled
  const inProgress = WEATHER_IN_PROGRESS.includes(state) && !stalled
  const hasSnapshot = WEATHER_HAS_SNAPSHOT.includes(state)

  // The layer chosen last time, on any climb.
  useEffect(() => {
    try {
      const saved = window.localStorage.getItem(WEATHER_LAYER_STORAGE)
      if (saved && saved !== view.layer && (WEATHER_LAYERS as string[]).includes(saved)) onView({ ...view, layer: saved as WeatherLayerKey })
    } catch { /* unavailable */ }
  }, [])  // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!inProgress) return
    const t = window.setInterval(() => void onLoad().catch(() => undefined), POLL_MS)
    return () => window.clearInterval(t)
  }, [inProgress, onLoad])

  const load = async () => {
    setLoading(true)
    try { await onLoad(); setLoaded(true); setErr(null) } catch (e) { setErr(e instanceof Error ? e.message : String(e)) } finally { setLoading(false) }
  }
  const refresh = async () => {
    setBusy(true); setErr(null)
    try { onWeather((await api.refreshWeather(climb.id)).weather) } catch (e) { setErr(e instanceof Error ? e.message : String(e)) } finally { setBusy(false) }
  }
  const setLayer = (layer: WeatherLayerKey) => {
    try { window.localStorage.setItem(WEATHER_LAYER_STORAGE, layer) } catch { /* unavailable */ }
    onView({ ...view, layer })
  }

  const s = w?.summary
  const made = w?.generated_at ? new Date(w.generated_at).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : null
  const snapshot = view.snapshot
  const rows = snapshot ? weatherRows(snapshot, view.layer) : []
  const used = snapshot ? (Object.keys(SOURCE_LABEL) as (keyof typeof SOURCE_LABEL)[]).filter((k) => snapshot.source_summary[k]?.available) : []

  return (
    <section id="weather" className="panel weather-panel" aria-labelledby="weather-h">
      <h2 id="weather-h">Conditions estimate</h2>
      <p role="status">{stalled ? STALLED_TEXT : STATE_TEXT[state]}{w?.error && (state === 'FAILED' || state === 'STALE') ? ` (${w.error.code})` : ''}</p>
      {s && hasSnapshot && <p className="muted small">
        {made && <>Made {made} · </>}{CONFIDENCE_LABEL[s.overall_confidence]} · temperature {AVAILABILITY[s.temperature]},
        precipitation {AVAILABILITY[s.precipitation]}, wind {AVAILABILITY[s.wind]}, snow on the ground {AVAILABILITY[s.snow_ground]}
      </p>}
      <p className="muted small">Estimate only; it does not affect labels or conditioning.</p>
      {err && <div className="error" role="alert">{err}</div>}
      {state !== 'OUTSIDE_COVERAGE' && climb.status === 'READY' && (
        <div className="row weather-actions">
          <button type="button" onClick={() => void refresh()} disabled={busy || inProgress}>
            {busy ? 'Asking…' : state === 'NOT_REQUESTED' ? 'Request an estimate' : 'Refresh estimate'}
          </button>
        </div>
      )}

      {hasSnapshot && (
        <details className="weather-details" onToggle={(e) => { if ((e.currentTarget as HTMLDetailsElement).open && !loaded && !loading) void load() }}>
          <summary>Layers, map overlay and segments</summary>
          {loading && !snapshot ? <p className="muted">Loading the estimate…</p> : !snapshot ? <p className="muted">The estimate couldn't be read.</p> : <>
            <fieldset className="weather-layers">
              <legend>Weather layer</legend>
              <div className="weather-seg">
                {WEATHER_LAYERS.map((layer) => <button key={layer} type="button" aria-pressed={view.layer === layer}
                  className={view.layer === layer ? 'on' : ''} onClick={() => setLayer(layer)}>{WEATHER_LAYER_LABEL[layer]}</button>)}
              </div>
              <label className="check weather-show">
                <input type="checkbox" checked={view.show} onChange={(e) => onView({ ...view, show: e.target.checked })} />
                Show on map and profile
              </label>
            </fieldset>
            <ul className="weather-legend" aria-label={`${WEATHER_LAYER_LABEL[view.layer]} legend`}>
              {legend(view.layer).map((x) => <li key={x.key}><i className={x.dash ? 'dashed' : ''} style={{ backgroundColor: x.color }} />{x.label}</li>)}
            </ul>
            <ol className="weather-segments" aria-label={`${WEATHER_LAYER_LABEL[view.layer]} by time`}>
              {rows.length ? rows.map((r) => <li key={`${r.start}-${r.end}`}>
                <b>{clockAtEpoch(detail.start_local, start, r.start)}–{clockAtEpoch(detail.start_local, start, r.end)}</b>
                <span>{r.text}</span>
                <small>{CONFIDENCE_LABEL[r.confidence]} · {r.sources.map((x) => SOURCE_LABEL[x]).join(', ') || 'no source'}</small>
              </li>) : <li className="muted">No estimate for this layer.</li>}
            </ol>
            <p className="muted small weather-attribution">Sources: model and analysis data from NOAA HRRR, NOAA/NOHRSC SNODAS
              (through NSIDC) and USDA NRCS SNOTEL stations{used.length ? `; this estimate used ${used.map((k) => SOURCE_LABEL[k]).join(', ')}` : ''}.
              Modeled values can be wrong on a given slope.</p>
          </>}
        </details>
      )}
    </section>
  )
}
