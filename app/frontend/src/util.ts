// Formatting helpers shared by the pages.

export const fmtInt = (v: number | null | undefined) =>
  v == null || !isFinite(v) ? '–' : Math.round(v).toLocaleString()

export const fmt = (v: number | null | undefined, dp = 0) =>
  v == null || !isFinite(v) ? '–' : Number(v).toFixed(dp)

export const signed = (v: number | null | undefined, dp = 1) =>
  v == null || !isFinite(v) ? '–' : `${v > 0 ? '+' : ''}${v.toFixed(dp)}`

export function fmtHours(h: number | null | undefined): string {
  if (h == null || !isFinite(h)) return '–'
  const total = Math.round(h * 60)
  const hh = Math.floor(total / 60)
  const mm = total % 60
  return hh ? `${hh}h ${String(mm).padStart(2, '0')}m` : `${mm}m`
}

export function fmtDate(iso: string | null | undefined, withYear = false): string {
  if (!iso) return '–'
  const d = new Date(`${iso}T12:00:00`)
  return d.toLocaleDateString(undefined, withYear ? { month: 'short', day: 'numeric', year: 'numeric' }
    : { month: 'short', day: 'numeric' })
}

/** Pack weight from a filename like "Mt_Si_40_lbs_Pack.gpx" (mirrors the backend). */
export function packFromName(name: string): number {
  const stem = name.replace(/\.[^.]+$/, '')
  const m = stem.match(/(\d+)\s*_?\s*lbs?(?![a-z])/i)
  return m ? Math.min(150, parseInt(m[1], 10)) : 0
}

export const niceLabel = (s: string) => s.replace(/_/g, ' ')

const clockFmt = (tz: string) =>
  new Intl.DateTimeFormat('en-GB', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZone: tz })
const dayFmt = (tz: string) =>
  new Intl.DateTimeFormat('en-CA', { year: 'numeric', month: '2-digit', day: '2-digit', timeZone: tz })

export interface TimeOut {
  start: string
  end: string | null
  /** Calendar days the end is after the start (overnight outings). */
  days: number
  hours: number | null
}

/**
 * Start and end clock times and total time out, in the user's time zone (the same zone the
 * analyzer used for start_local). Older results without epochs fall back to start_local + total.
 */
export function timeOut(
  m: { start_local?: string | null; start_epoch?: number | null; end_epoch?: number | null; total_elapsed_hr?: number | null },
  tz: string | undefined,
): TimeOut | null {
  if (m.start_epoch != null && m.end_epoch != null && tz) {
    try {
      const s = new Date(m.start_epoch * 1000), e = new Date(m.end_epoch * 1000)
      const days = Math.round((Date.parse(dayFmt(tz).format(e)) - Date.parse(dayFmt(tz).format(s))) / 864e5)
      return { start: clockFmt(tz).format(s), end: clockFmt(tz).format(e), days, hours: (m.end_epoch - m.start_epoch) / 3600 }
    } catch {
      // unknown time zone: fall through
    }
  }
  if (!m.start_local) return null
  const [h, mm] = m.start_local.split(':').map(Number)
  if (m.total_elapsed_hr == null || !isFinite(h) || !isFinite(mm)) return { start: m.start_local, end: null, days: 0, hours: m.total_elapsed_hr ?? null }
  const endMin = h * 60 + mm + Math.round(m.total_elapsed_hr * 60)
  const em = ((endMin % 1440) + 1440) % 1440
  return {
    start: m.start_local, days: Math.floor(endMin / 1440), hours: m.total_elapsed_hr,
    end: `${String(Math.floor(em / 60)).padStart(2, '0')}:${String(em % 60).padStart(2, '0')}`,
  }
}

/** "08:12–17:25" (with "+1 day" for overnight outings). */
export const fmtSpan = (t: TimeOut | null) =>
  !t ? '–' : t.end ? `${t.start}–${t.end}${t.days > 0 ? ` +${t.days} day${t.days === 1 ? '' : 's'}` : ''}` : `from ${t.start}`

export const FLAG_LABEL: Record<string, string> = {
  'partial-start': 'partial start',
  'pause-filled': 'pause filled in',
  'paused-climbing': 'paused climbing',
  'elevation-dropout': 'ele dropout',
  'vehicle-trimmed': 'drive trimmed',
  'no-hr': 'no HR',
  altitude: 'altitude',
  'low-light-ascent': '☾ headlamp ascent',
  'low-light-descent': '☾ headlamp descent',
}

export const flagClass = (f: string) => (f.startsWith('low-light') ? 'light' : f === 'altitude' ? 'alt' : 'flag')
