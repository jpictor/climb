// Thin API client. Requests carry the signed-in user's access token, except the public-profile
// reads (/api/public/*), which anyone can make.

import { reportFailedRequest } from './errorReport'
import type {
  Climb, ClimbDetail, LabelsInput, Me, OwnerWeatherSnapshot, Person, Profile, ProfileInput, PublicClimb,
  PublicProfilePage, Settings, SysopOverview, SysopUser, Upload, WeatherCompact,
} from './types'

type TokenProvider = () => Promise<string | null>
let tokenProvider: TokenProvider = async () => null
let onUnauthorized: () => void = () => undefined

export function setTokenProvider(fn: TokenProvider) {
  tokenProvider = fn
}

/** Called when the API rejects the session (expired or revoked), so the app can show sign-in. */
export function setUnauthorizedHandler(fn: () => void) {
  onUnauthorized = fn
}

export class ApiError extends Error {
  status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

async function call<T>(method: string, path: string, body?: unknown, signedIn = true): Promise<T> {
  const headers: Record<string, string> = {}
  if (signedIn) {
    const token = await tokenProvider()
    if (!token) throw new ApiError(401, 'not signed in')
    if (token !== 'dev') headers.Authorization = `Bearer ${token}`
  }
  if (body !== undefined) headers['Content-Type'] = 'application/json'
  let res: Response
  try {
    res = await fetch(path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) })
  } catch {
    reportFailedRequest(method, path, 0)
    throw new ApiError(0, "Couldn't reach Climb. Check your connection and try again.")
  }
  if (res.status >= 500) reportFailedRequest(method, path, res.status)
  if (res.status === 204) return undefined as T
  let data: unknown = null
  try {
    data = await res.json()
  } catch {
    data = null
  }
  if (!res.ok) {
    if (res.status === 401 && signedIn) onUnauthorized()
    const msg = (data as { error?: string } | null)?.error || `request failed (HTTP ${res.status})`
    throw new ApiError(res.status, msg)
  }
  return data as T
}

const enc = encodeURIComponent

/** Public profiles: no sign-in needed. Private and unknown profiles answer 404. */
export const publicApi = {
  people: () => call<{ people: Person[] }>('GET', '/api/public/people', undefined, false),
  profile: (handle: string) => call<PublicProfilePage>('GET', `/api/public/u/${enc(handle)}`, undefined, false),
  climb: (handle: string, id: string) =>
    call<{ profile: PublicProfilePage['profile']; climb: PublicClimb; detail: ClimbDetail | null; tz: string; analyzer_version?: string }>(
      'GET', `/api/public/u/${enc(handle)}/climbs/${enc(id)}`, undefined, false),
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  report: (handle: string) => call<any>('GET', `/api/public/u/${enc(handle)}/report`, undefined, false),
}

export const api = {
  me: () => call<Me>('GET', '/api/me'),
  putSettings: (s: Partial<Settings>) => call<{ settings: Settings; reprocessing: number }>('PUT', '/api/me/settings', s),
  /** Sign-up's last step: assigns the profile's address. Weight becomes the body-weight setting. */
  createProfile: (p: ProfileInput & { weight_lb: number; tz?: string }) =>
    call<{ profile: Profile; settings: Settings; reprocessing: number }>('POST', '/api/me/profile', p),
  updateProfile: (p: Partial<ProfileInput>) => call<{ profile: Profile }>('PUT', '/api/me/profile', p),
  deleteAllData: () => call<{ deleted_climbs: number; deleted_profile: boolean }>('DELETE', '/api/me/data'),
  listClimbs: () => call<{ climbs: Climb[]; settings: Settings; analyzer_version?: string }>('GET', '/api/climbs'),
  getClimb: (id: string) =>
    call<{ climb: Climb; detail: ClimbDetail | null; settings: Settings; analyzer_version?: string }>(
      'GET', `/api/climbs/${encodeURIComponent(id)}`),
  patchClimb: (id: string, changes: { label?: string; pack_weight_lb?: number }) =>
    call<{ climb: Climb }>('PATCH', `/api/climbs/${encodeURIComponent(id)}`, changes),
  deleteClimb: (id: string) => call<void>('DELETE', `/api/climbs/${encodeURIComponent(id)}`),
  reprocess: (id: string) => call<{ queued: number }>('POST', `/api/climbs/${encodeURIComponent(id)}/reprocess`),
  /**
   * Re-analyze every finished climb, or only outdated ones (the default). In the background: the climbs keep
   * their results until the new ones replace them.
   */
  reprocessAll: (onlyOutdated = true) =>
    call<{ queued: number; analyzer_version: string; analyzer_build: string }>('POST', '/api/reprocess', { only_outdated: onlyOutdated }),
  /** The conditions estimate: its state and the owner snapshot (null until one exists). */
  getWeather: (id: string) =>
    call<{ weather: WeatherCompact | null; snapshot: OwnerWeatherSnapshot | null }>('GET', `/api/climbs/${encodeURIComponent(id)}/weather`),
  /** Ask for the estimate again (409 outside the coverage, 503 where there are no weather functions). */
  refreshWeather: (id: string) =>
    call<{ weather: WeatherCompact }>('POST', `/api/climbs/${encodeURIComponent(id)}/weather`, {}),
  putLabels: (id: string, labels: LabelsInput) =>
    call<{ climb: Climb }>('PUT', `/api/climbs/${encodeURIComponent(id)}/labels`, labels),
  /** A short-lived link to the original GPX file. */
  gpxLink: (id: string) =>
    call<{ url: string; expires_in: number; filename: string }>('GET', `/api/climbs/${encodeURIComponent(id)}/gpx`),
  // Sysop only (the API answers 403 to everyone else).
  sysopOverview: () => call<SysopOverview>('GET', '/api/sysop/overview'),
  sysopUsers: () => call<{ users: SysopUser[]; directory: boolean }>('GET', '/api/sysop/users'),
  /** Starts a re-analysis across every account (in the background in AWS, so queued is null there). */
  sysopReprocess: (onlyOutdated = true) =>
    call<{ started: boolean; queued: number | null; only_outdated: boolean; build: string; analyzer_version: string }>(
      'POST', '/api/sysop/reprocess', { only_outdated: onlyOutdated }),
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  report: () => call<any>('GET', '/api/report'),
  /** The master analysis behind the report: plain text for auditing the method and the data (owner only). */
  masterAnalysis: () => call<{ text: string; filename: string }>('GET', '/api/report/master'),
  createUpload: (filename: string, pack_weight_lb: number, label?: string) =>
    call<{ climb: Climb; upload: Upload }>('POST', '/api/uploads', { filename, pack_weight_lb, label }),
}

/** Upload one GPX file: get a presigned POST, then send the file straight to storage. */
export async function uploadGpx(file: File, packWeight: number, label?: string): Promise<Climb> {
  const { climb, upload } = await api.createUpload(file.name, packWeight, label)
  if (file.size > upload.max_bytes) {
    await api.deleteClimb(climb.id).catch(() => undefined)
    throw new ApiError(413, `${file.name} is larger than ${Math.round(upload.max_bytes / 1048576)} MB`)
  }
  const form = new FormData()
  for (const [k, v] of Object.entries(upload.fields)) form.append(k, v)
  form.append('file', new Blob([file], { type: 'application/gpx+xml' }), file.name)
  const token = await tokenProvider()
  const headers: Record<string, string> = {}
  // Only the local dev upload endpoint is ours; never send tokens to the storage URL.
  if (upload.url.startsWith('/') && token && token !== 'dev') headers.Authorization = `Bearer ${token}`
  const res = await fetch(upload.url, { method: 'POST', body: form, headers })
  if (!res.ok) {
    await api.deleteClimb(climb.id).catch(() => undefined)
    throw new ApiError(res.status, `upload of ${file.name} failed (HTTP ${res.status})`)
  }
  return climb
}
