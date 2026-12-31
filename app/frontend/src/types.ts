// API types (see app/backend/climb_api/service.py).

export type ClimbStatus = 'UPLOADING' | 'PROCESSING' | 'READY' | 'FAILED'

export interface Settings {
  body_weight_lb: number
  rest_hr: number
  tz: string
}

/** What sign-up asks for (weight is the body-weight setting, so it isn't part of the profile). */
export interface ProfileInput {
  first_name: string
  last_name: string
  birth_year: number
  birth_month: number
  /** Anyone with the link can see the climbs, and the profile is listed on People. */
  public: boolean
}

/** Your own profile. `handle` is its address, /u/<handle>, set at sign-up and never changed. */
export interface Profile extends ProfileInput {
  handle: string
  name: string
  age: number
  created_at?: string
}

/** Someone else's profile, as visitors see it. */
export interface PublicProfile {
  handle: string
  name: string
}

export interface Person extends PublicProfile {
  climbs: number
  last_climb: string | null
}

export interface Me {
  user: { id: string }
  settings: Settings
  settings_saved: boolean
  /** Null until sign-up's last step; the site asks for it before anything else. */
  profile: Profile | null
  analyzer_version?: string
  /** In the Cognito "sysop" group: sees the Sysop page. */
  sysop?: boolean
  limits: { max_upload_mb: number; max_climbs: number }
}

/** Names of the deployment's resources, for links into the AWS console (sysops only). */
export interface SystemInfo {
  environment?: string
  site?: string
  region?: string
  account?: string
  stacks?: string[]
  user_pool_id?: string
  table?: string
  data_bucket?: string
  site_bucket?: string
  processor_function?: string
  reanalyze_function?: string
  api_function?: string
  processor_log_group?: string
  reanalyze_log_group?: string
  api_log_group?: string
  access_log_group?: string
  alarm_prefix?: string
  dlq_url?: string
  ses_identity?: string
  data_dir?: string
}

/**
 * Analyzed and failed climbs in every account, each in one state: current (on the current analyzer build,
 * nothing under way), queued, failed, stalled, or waiting (outdated and not queued). `outdated` counts the
 * climbs not on the current build, whatever their state.
 */
export interface ReanalysisCounts {
  build: string
  current: number
  outdated: number
  queued: number
  /** Re-analysis failed; these keep their results. */
  failed: number
  /** Queued long ago and never finished (look in the dead-letter queue). */
  stalled: number
  waiting: number
  /** Uploads being analyzed and single re-analyses (PROCESSING). */
  processing: number
  last_queued_at: string | null
}

export interface SysopOverview {
  analyzer_version: string
  /** The version plus a hash of the analyzer's code: any code change makes a new build. */
  analyzer_build: string
  users: { accounts: number | null; with_climbs: number; max_accounts?: number | null }
  climbs: {
    total: number
    by_status: Record<string, number>
    by_version: Record<string, number>
    by_build: Record<string, number>
    outdated: number
    terrain_done: number
    terrain_marked: number
  }
  reanalysis: ReanalysisCounts
  processing: { dlq_messages: number | null }
  system: SystemInfo
}

export interface SysopUser {
  id: string
  email: string | null
  status: string | null
  enabled: boolean
  created: string | null
  climbs: number
  ready: number
  failed: number
  terrain_done: number
  last_upload: string | null
  sysop: boolean
  /** Profile address, or null before the account has finished sign-up. */
  handle: string | null
  public: boolean
}

export interface ClimbMetrics {
  kind: 'ascent' | 'descent-only' | 'no-climb'
  date: string
  start_local: string
  /** UTC epoch seconds of the recording's first and last analyzed points (v5 and later). */
  start_epoch?: number | null
  end_epoch?: number | null
  total_elapsed_hr?: number | null
  max_ele: number | null
  moving_gain: number | null
  /** Everything climbed on the way up (stops and filled pauses included). Missing for climbs analyzed before v5. */
  ascent_gain?: number | null
  distance_mi?: number | null
  total_gain?: number | null
  total_loss?: number | null
  moving_hr: number | null
  moving_vam: number | null
  load_vam: number | null
  mean_moving_hr: number | null
  net_economy: number | null
  load_net_economy: number | null
  num_stops_ascent: number
  flags: string[]
}

/** Legacy base terrain includes snow so old stored labels continue to round-trip. New edits use a surface segment. */
export type TerrainKind = 'road' | 'offtrail' | 'talus' | 'scramble' | 'snow'
export type BaseTerrainKind = Exclude<TerrainKind, 'snow'>
export type SurfaceKind = 'snow'
export type TravelModeKind = 'snowshoes'
export type LabelLayer = 'terrain' | 'surface' | 'travel_mode'
export type LabelKind = TerrainKind | TravelModeKind
export type Effort = 'easy' | 'steady' | 'hard' | 'max'
export type Footwear = 'trail-runners' | 'hiking-boots' | 'mountaineering-boots' | 'other'
export type LabelProvenance = 'marked' | 'partly-marked' | 'partly marked' | 'inferred' | 'unknown'
export type LabelConfidence = 'high' | 'partial' | 'low' | 'unknown'

/** One timestamp range, in UTC epoch seconds (stable across re-analysis). */
export interface Segment<K extends string> {
  t0: number
  t1: number
  kind: K
}
export type TerrainSegment = Segment<TerrainKind>
export type SurfaceSegment = Segment<SurfaceKind>
export type TravelModeSegment = Segment<TravelModeKind>

export interface LabelLayerValue<S> {
  reviewed: boolean
  /** Public responses intentionally omit exact surface and travel-mode segments. */
  segments?: S[]
}

export interface DerivedLayer {
  reviewed: boolean
  provenance: LabelProvenance
  confidence: LabelConfidence
  minutes: Record<string, number>
  shares: Record<string, number>
  filled_overlap_minutes: Record<string, number>
}

export interface DerivedLabels {
  version: 1
  basis: 'ascent-moving-time'
  ascent_moving_minutes: number
  filled_moving_minutes: number
  terrain: DerivedLayer
  surface: DerivedLayer
  travel_mode: DerivedLayer
}

/** What the climber says plus server-owned aggregates used by public views and reports. */
export interface Labels {
  terrain: TerrainSegment[]
  /** True when everything not marked in the base layer is trail. */
  reviewed: boolean
  surface?: LabelLayerValue<SurfaceSegment>
  travel_mode?: LabelLayerValue<TravelModeSegment>
  effort: Effort | null
  footwear: Footwear | null
  notes: string | null
  derived?: DerivedLabels
  updated_at?: string
}

/** Client-owned label fields. Derived aggregates and updated_at can never be sent by putLabels. */
export interface LabelsInput {
  terrain: TerrainSegment[]
  reviewed: boolean
  surface?: { reviewed: boolean; segments: SurfaceSegment[] }
  travel_mode?: { reviewed: boolean; segments: TravelModeSegment[] }
  effort: Effort | null
  footwear: Footwear | null
  notes: string | null
}

export interface Climb {
  id: string
  status: ClimbStatus
  filename: string
  label: string
  pack_weight: number
  uploaded_at: string
  processed_at: string | null
  error: string | null
  date: string | null
  /** Analyzer version that produced the current results (null before the first analysis). */
  analyzer_version?: string | null
  /** The exact analyzer build (version plus code hash) behind the results. */
  analyzer_build?: string | null
  /** From another analyzer build than the current one. */
  outdated?: boolean
  /** A background re-analysis with the current build: queued, or failed (the climb keeps its results). */
  reanalysis?: { state: 'queued' | 'failed' | 'stalled'; error: string | null; at: string | null } | null
  labels?: Labels | null
  /** Owner only: the conditions estimate's state (null until one is requested). */
  weather?: WeatherCompact | null
  metrics: ClimbMetrics | null
}

/** Conditions estimate states (service.WEATHER_STATES). NOT_REQUESTED is what a null `weather` means. */
export type WeatherState = 'NOT_REQUESTED' | 'QUEUED' | 'WAITING_CACHE' | 'PROCESSING' | 'READY' | 'PARTIAL' | 'FAILED'
  | 'STALE' | 'NOT_APPLICABLE' | 'OUTSIDE_COVERAGE'
export type WeatherAvailability = 'available' | 'partial' | 'unknown'
export type WeatherConfidence = 'unknown' | 'low' | 'medium' | 'high'
export type WeatherSource = 'hrrr' | 'snodas' | 'awdb'

export interface WeatherSummary {
  temperature: WeatherAvailability
  precipitation: WeatherAvailability
  wind: WeatherAvailability
  snow_ground: WeatherAvailability
  overall_confidence: WeatherConfidence
}

/** What the climb item says about its estimate (no storage keys). */
export interface WeatherCompact {
  state: WeatherState
  generated_at?: string | null
  summary?: WeatherSummary | null
  error?: { code: string; at: string; retryable: boolean } | null
  /** Pending but not written to for hours (service.WEATHER_STALE_S): the job was lost, so it can be asked again. */
  stalled?: boolean
}

// The owner snapshot mirrors app/rust/fixtures/contracts/weather-snapshot-v1.json (OwnerWeatherSnapshot).
export interface WeatherProvenance {
  sources: WeatherSource[]
  evidence: ('observed' | 'modeled' | 'inferred')[]
  modeled: boolean
  filled: boolean
}

export interface WeatherLayerSegment<T> {
  start_epoch_s: number
  end_epoch_s: number
  value: T
  confidence: WeatherConfidence
  reasons: string[]
  provenance: WeatherProvenance
}

export interface NumericRange { minimum: number; maximum: number }
export type PrecipitationKind = 'none' | 'rain' | 'snow' | 'mixed' | 'unknown'
export type SnowGround = 'likely' | 'possible' | 'unlikely' | 'unknown'

export interface WeatherLayers {
  temperature_c: WeatherLayerSegment<NumericRange | null>[]
  wind_kmh: WeatherLayerSegment<NumericRange | null>[]
  wind_chill_c: WeatherLayerSegment<NumericRange | null>[]
  precipitation: WeatherLayerSegment<{ amount_mm: number | null; kind: PrecipitationKind }>[]
  snow_ground: WeatherLayerSegment<SnowGround>[]
}

/** A snow range the estimate suggests; nothing is labeled until the owner accepts it. */
export interface WeatherSuggestion {
  version: 1
  kind: 'surface_snow'
  start_epoch_s: number
  end_epoch_s: number
  confidence: WeatherConfidence
  reasons: string[]
  sources: WeatherSource[]
}

export interface SourceDescription {
  source: WeatherSource
  product: string
  source_version: string
  evidence: string[]
  modeled: boolean
  native_valid_from: string
  native_valid_to: string
  spatial_resolution_m: number | null
  temporal_resolution_s: number
  source_age_s: number | null
  interpolation: string[]
  limitations: string[]
}

export interface OwnerWeatherSnapshot {
  version: 1
  generated_at: string
  layers: WeatherLayers
  suggestions: WeatherSuggestion[]
  source_summary: Partial<Record<WeatherSource, { available: boolean; modeled: boolean }>>
  sources: SourceDescription[]
}

export interface ProfilePoint {
  t: number
  d: number
  e: number | null
  hr: number | null
  sun: number
  lat: number
  lon: number
  /** fill = the watch paused here and the stretch is filled in (estimated). */
  state: 'move' | 'stop' | 'pause' | 'fill' | 'noele'
  phase: 'approach' | 'ascent' | 'summit' | 'descent'
}

export interface Bin {
  start_ele: number
  end_ele: number
  mid_ele: number
  gain: number
  time_min: number
  rate: number | null
  avg_hr: number | null
  /** Minutes of the bin's moving time that are a filled-in pause (v5). */
  filled_min?: number | null
  start: string
  end: string
}

export interface LightPhase {
  day_min: number
  twilight_min: number
  dark_min: number
  sun_down_pct: number
}

export interface DriftHalf {
  gain: number | null
  moving_min: number | null
  vam: number | null
  hr: number | null
  eff: number | null
  start: string
  end: string
}

export interface StopEntry {
  type: 'stop' | 'pause'
  phase: string
  start: string
  end: string
  min: number
  ele: number | null
  /** Pauses only: filled in from the local pace, split into moving and stopped minutes. */
  filled?: boolean
  moving_min?: number
  stopped_min?: number
}

/** One recording pause and how it was filled in. */
export interface Gap {
  start: string
  end: string
  min: number
  phase: string
  status: 'moving' | 'stopped' | 'unfilled'
  reason: string | null
  moving_min: number
  stopped_min: number
  ele_change: number | null
  straight_ft: number | null
  path_ft: number | null
}

/** Full analyzer result for one climb (only the fields the UI reads are typed). */
export interface ClimbDetail {
  id: string
  label: string
  kind: ClimbMetrics['kind']
  date: string
  start_local: string
  /** UTC epoch seconds of the first and last analyzed point; profile times are minutes from start_epoch. */
  start_epoch?: number
  end_epoch?: number
  pack_weight: number
  /** Owner only: public profiles leave out the settings the numbers were computed with. */
  body_weight?: number
  rest_hr?: number
  max_ele: number | null
  start_ele: number | null
  summit_ele: number | null
  total_elapsed_hr: number | null
  ascent_hr: number | null
  moving_hr: number | null
  stopped_hr: number | null
  paused_hr: number | null
  no_elevation_hr: number | null
  // The v5 fields below are missing on climbs analyzed by older versions.
  filled_moving_hr?: number | null
  filled_stopped_hr?: number | null
  ascent_gain?: number | null
  filled_gain?: number | null
  distance_mi?: number | null
  total_gain?: number | null
  total_loss?: number | null
  total_moving_hr?: number | null
  gaps?: Gap[]
  moving_gain: number | null
  recorded_gain: number | null
  unrecorded_gain: number | null
  net_gain: number | null
  moving_vam: number | null
  elapsed_vam: number | null
  load_vam: number | null
  load_factor: number
  mean_moving_hr: number | null
  economy: number | null
  net_economy: number | null
  load_net_economy: number | null
  mean_moving_ele: number | null
  ascent_dist_mi: number | null
  bands: Record<string, { gain: number | null; moving_min: number | null; vam: number | null; rel: number | null }>
  drift: {
    early: DriftHalf
    late: DriftHalf
    hr_change_pct: number | null
    decoupling_pct: number | null
    matched: { bpm_per_h: number | null; se_bpm_per_h: number | null; pct_per_h: number | null; n_bins: number } | null
  } | null
  descent: { loss: number | null; moving_hr: number | null; rate: number | null; mean_hr: number | null; dist_mi: number | null; partial?: boolean }
  light: { sunrise: string | null; sunset: string | null; ascent: LightPhase | null; descent: LightPhase | null }
  num_stops_ascent: number
  stop_log: StopEntry[]
  bins: Bin[]
  flags: string[]
  sanity_issues: string[]
  profile: ProfilePoint[]
}

export interface Upload {
  method: 'POST'
  url: string
  fields: Record<string, string>
  max_bytes: number
}

/** A climb on someone else's public profile: analyzed climbs only, no file name, no notes. */
export type PublicClimb = Omit<Climb, 'filename'> & { filename: null }

export interface PublicProfilePage {
  profile: PublicProfile
  climbs: PublicClimb[]
  /** The owner's time zone, for clock times. */
  tz: string
  analyzer_version?: string
}
