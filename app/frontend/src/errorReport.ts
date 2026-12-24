// Browser error reports. Errors nothing else caught, unhandled promise rejections, React render errors
// (ErrorBoundary) and API calls that fail with a 5xx or get no answer are sent to
// POST /api/public/client-errors. The API writes each one as a "client-error" line in its log, which an
// alarm counts; nothing is stored. Names, IDs, emails, tokens and query strings come out here, and
// again on the server. Each distinct error is sent once, and at most MAX_REPORTS per page load.

export type ReportKind = 'error' | 'rejection' | 'render' | 'api'

const ENDPOINT = '/api/public/client-errors'
const MAX_REPORTS = 10
const seen = new Set<string>()
let sent = 0
let installed = false

const SCRUB: [RegExp, string][] = [
  [/eyJ[\w-]+\.[\w-]+\.[\w-]+/g, '<token>'],
  [/[\w.+-]+@[\w-]+(?:\.[\w-]+)+/g, '<email>'],
  [/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi, '<uuid>'],
  [/\b[0-9a-f]{16}\b/g, '<id>'],
  [/\/u\/[^/\s?#'"]+/g, '/u/<handle>'],
  [/\/climbs\/[^/\s?#'"]+/g, '/climbs/<id>'],
  [/\?[^\s'"#)]*/g, ''],   // query strings, such as a sign-in callback's code
]

export function scrub(text: string, limit: number): string {
  let out = text
  for (const [rx, rep] of SCRUB) out = out.replace(rx, rep)
  return out.trim().slice(0, limit)
}

/** The bundle's hashed file name (index-<hash>.js), which says which build reported. */
function build(): string {
  const script = document.querySelector<HTMLScriptElement>('script[type="module"][src]')
  return script ? script.src.split('/').pop() || '' : ''
}

/** Noise that isn't Climb's: other origins' scripts, browser extensions, aborted requests, a benign warning. */
function ignored(message: string, stack: string): boolean {
  return message === 'Script error.' || /ResizeObserver loop/.test(message) || /AbortError/.test(message) ||
    /(chrome|moz|safari|safari-web)-extension:\/\//.test(stack)
}

export function reportError(kind: ReportKind, err: unknown,
  extra: { status?: number; request?: string; component?: string } = {}) {
  try {
    const e = err instanceof Error ? err : null
    const message = scrub(e ? `${e.name}: ${e.message}` : String(err), 500)
    const stack = scrub(e?.stack || '', 4000)
    if (!message || ignored(message, stack)) return
    const key = `${kind}|${message}|${stack.split('\n')[1] || ''}`
    if (sent >= MAX_REPORTS || seen.has(key)) return
    seen.add(key)
    sent += 1
    const body = JSON.stringify({
      kind, message, stack, status: extra.status,
      request: extra.request ? scrub(extra.request, 200) : undefined,
      component: extra.component ? scrub(extra.component, 1000) : undefined,
      page: scrub(window.location.pathname, 200), build: build(), browser: navigator.userAgent.slice(0, 200),
    })
    void fetch(ENDPOINT, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body, keepalive: true })
      .catch(() => undefined)
  } catch {
    // Reporting must never break the page.
  }
}

/** A request that got no answer, or a 5xx. No answer while offline or leaving the page isn't a problem. */
export function reportFailedRequest(method: string, path: string, status: number) {
  if (status === 0 && (!navigator.onLine || document.visibilityState === 'hidden')) return
  const request = `${method} ${path}`
  reportError('api', new Error(status ? `HTTP ${status} on ${request}` : `no response to ${request}`), { status, request })
}

/** Listens for errors and rejections nothing else caught. Call once, before the app renders. */
export function installErrorReporting() {
  if (installed) return
  installed = true
  window.addEventListener('error', (ev) => {
    if (ev.filename && !ev.filename.startsWith(window.location.origin)) return   // another origin's script
    reportError('error', ev.error ?? ev.message)
  })
  window.addEventListener('unhandledrejection', (ev) => reportError('rejection', ev.reason))
}
