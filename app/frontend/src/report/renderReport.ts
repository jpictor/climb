/* eslint-disable @typescript-eslint/no-explicit-any */
// Season report renderer, ported from the static report (report/index.html).
// Renders into `root` and returns a cleanup function. All user-provided text
// (climb labels, route names) goes through esc() before it reaches innerHTML.

export interface ReportOptions {
  climbHref: (id: string) => string
  onOpenClimb: (id: string) => void
}

const ROUTE_COLORS = ['#5ee2a0', '#9b7bff', '#ffd166', '#ff6b9a', '#5bd1ff', '#ff9d5b']
const QUALITY_FLAGS = ['partial-start', 'pause-filled', 'paused-climbing', 'elevation-dropout']
const FLAG_LABEL: Record<string, string> = {
  'partial-start': 'partial start', 'pause-filled': 'pause filled in', 'paused-climbing': 'paused climbing',
  'elevation-dropout': 'ele dropout',
  'vehicle-trimmed': 'drive trimmed', 'no-hr': 'no HR', altitude: 'altitude',
  'low-light-ascent': '☾ headlamp ascent', 'low-light-descent': '☾ headlamp descent',
}
const LIGHT_COLOR = '#a9c8ff'
const METRIC: Record<string, { label: string; unit: string; dp: number }> = {
  load_net_economy: { label: 'Load-adj net economy', unit: 'ft/h per bpm', dp: 1 },
  net_economy: { label: 'Net economy', unit: 'ft/h per bpm', dp: 1 },
  moving_vam: { label: 'Moving VAM', unit: 'ft/h', dp: 0 },
  load_vam: { label: 'Load-adj VAM', unit: 'ft/h', dp: 0 },
  mean_moving_hr: { label: 'Moving HR', unit: 'bpm', dp: 0 },
}

const nice = (s: any) => String(s).replace(/_/g, ' ')
const ts = (s: string) => new Date(s + 'T12:00:00').getTime()
const fmtDate = (s: string) => new Date(s + 'T12:00:00').toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
const fmt = (v: any, dp = 0) => (v == null || !isFinite(v) ? '–' : Number(v).toFixed(dp))
const fmtInt = (v: any) => (v == null || !isFinite(v) ? '–' : Math.round(v).toLocaleString())
const fmtMinutes = (m: any) => {
  if (m == null || !isFinite(m)) return '–'
  const r = Math.round(m)
  return `${Math.floor(r / 60)}:${String(r % 60).padStart(2, '0')}`
}
const hasFlag = (a: any, f: string) => (a.flags || []).includes(f)
const qualityFlagged = (a: any) => QUALITY_FLAGS.some((f) => hasFlag(a, f))
const driftOf = (a: any) => (a.drift && a.drift.matched ? a.drift.matched.bpm_per_h : null)
/** Everything climbed on the way up; climbs analyzed before v5 only have the moving part. */
const gainUp = (a: any) => a.ascent_gain ?? a.moving_gain
const lowLight = (a: any, phase: string) => (a.flags || []).includes('low-light-' + phase)
const esc = (s: any) =>
  String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c] as string)
const median = (xs: number[]) => {
  const s = [...xs].sort((a, b) => a - b)
  const n = s.length
  return n ? (n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2) : null
}
const lightTxt = (a: any, phase: string) => {
  const b = a.light && a.light[phase]
  if (!b) return ''
  return b.sun_down_pct
    ? `sun down ${b.sun_down_pct}% (${Math.round(b.twilight_min)} min twilight, ${Math.round(b.dark_min)} min dark)`
    : 'all in daylight'
}
function scale(d0: number, d1: number, r0: number, r1: number) {
  const k = (r1 - r0) / (d1 - d0 || 1)
  return (v: number) => r0 + (v - d0) * k
}
function gridY(W: number, ml: number, mr: number, Y: (v: number) => number, lo: number, hi: number, n: number,
  f: (v: number) => string) {
  let g = ''
  for (let i = 0; i <= n; i++) {
    const v = lo + ((hi - lo) * i) / n
    const y = Y(v)
    g += `<line x1="${ml}" y1="${y}" x2="${W - mr}" y2="${y}" stroke="#1a2634"/>` +
      `<text x="${ml - 8}" y="${y + 4}" text-anchor="end" fill="#8aa0b4" font-size="11">${f(v)}</text>`
  }
  return g
}
/** Month labels along the bottom, with a gridline at each month unless `lines` is false. */
function monthTicks(t0: number, t1: number, X: (v: number) => number, yTop: number, yBot: number, lines = true) {
  let g = ''
  const d = new Date(t0)
  d.setDate(1)
  d.setMonth(d.getMonth() + 1)
  while (d.getTime() <= t1) {
    const x = X(d.getTime())
    g += (lines ? `<line x1="${x}" y1="${yTop}" x2="${x}" y2="${yBot}" stroke="#1a2634" opacity=".7"/>` : '') +
      `<text x="${x}" y="${yBot + 18}" text-anchor="middle" fill="#8aa0b4" font-size="11">` +
      `${d.toLocaleDateString(undefined, { month: 'short' })}</text>`
    d.setMonth(d.getMonth() + 1)
  }
  return g
}

const SKELETON = `
  <div class="sub" data-r="rangeline">—</div>
  <svg class="ridge" viewBox="0 0 1000 46" preserveAspectRatio="none" aria-hidden="true">
    <defs><linearGradient id="report-ridge" x1="0" x2="1">
      <stop offset="0" stop-color="#5bd1ff"/><stop offset="1" stop-color="#9b7bff"/>
    </linearGradient></defs>
    <polyline data-r="ridge" fill="none" stroke="url(#report-ridge)" stroke-width="2"/>
  </svg>
  <div class="cards" data-r="cards"></div>

  <nav class="section-index" aria-label="Season report sections">
    <span>Jump to</span>
    <a data-r="index-cond" href="#conditioning">Conditioning</a>
    <a href="#routes">Routes</a><a href="#descents">Descents</a><a href="#trends">Season</a>
    <a href="#pack-adjustment">Pack</a><a href="#elevation-bands">Elevation</a>
    <a href="#cardiac-drift">Drift</a><a href="#data-notes">Data notes</a><a href="#outings">Every outing</a>
  </nav>

  <section class="panel report-summary" id="report-summary" aria-labelledby="report-summary-heading">
    <h2 id="report-summary-heading">At a glance: what changed</h2>
    <ul data-r="summary"></ul>
  </section>

  <section class="panel cond" id="conditioning" data-r="cond">
    <h2>Conditioning against reference levels</h2>
    <p class="note" data-r="condlead"></p>
    <div class="cards" data-r="condcards"></div>
    <p class="chart-summary" data-r="condsummary"></p>
    <p class="chart-scroll-hint">Scroll the chart horizontally to inspect every outing.</p>
    <div class="chart-viewport chart-wide" role="region" aria-label="Conditioning chart, horizontally scrollable">
      <svg data-r="condchart" viewBox="0 0 1000 430" role="img"
        aria-label="Estimated all-out Paradise to Camp Muir time for each climb, against reference levels"></svg>
    </div>
    <div class="legend" data-r="condlegend"></div>
    <h3>Benchmarks</h3>
    <p class="note">Climbs of a route with a published standard, scored against it as they are.</p>
    <div class="compact-list benchmark-compact" data-r="benchcompact"></div>
    <button type="button" class="full-table-toggle" data-r="benchtoggle" aria-expanded="false" aria-controls="report-benchmark-table">All columns</button>
    <div class="tablewrap report-tablewrap" id="report-benchmark-table"><table class="bench" data-r="bench"></table></div>
    <h3 data-r="condlefthead">Shown differently</h3>
    <ul class="notes" data-r="condleft"></ul>
    <p class="note" data-r="condhow"></p>
    <p class="note sources" data-r="condsrc"></p>
  </section>

  <section class="panel" id="routes">
    <h2>Same route, different day</h2>
    <p class="note">Repeat climbs of the same route are the fairest fitness comparison: same trail, same gain,
      same terrain. Climbs count as the same route when they run on the same trail to the same top, even from
      different trailheads, and then they're compared on the stretch of elevation they all cover. Each panel shows
      load-adjusted net economy (vertical feet per hour per heartbeat above resting, scaled for pack weight). All
      panels share a ±15% scale around the route's average, so slopes are comparable.</p>
    <p class="chart-summary" data-r="routesummary"></p>
    <div class="multiples" data-r="multiples"></div>
  </section>

  <section class="panel" id="descents">
    <h2>Same descent, different day</h2>
    <p class="note">Repeat descents of the same trail, including descent-only recordings, compared on the stretch of
      elevation they all cover. Each panel shows moving
      descent rate (vertical feet per hour going down). Descent speed depends more on footing, knees and pack weight
      than on aerobic fitness, so read these as what the load costs you on the way down. Descents done mostly after
      sunset (☾, hollow) are shown but left out of the change. Panels share a ±20% scale around the trail's average.</p>
    <p class="chart-summary" data-r="descsummary"></p>
    <div class="multiples" data-r="descents"></div>
  </section>

  <section class="panel" id="trends">
    <h2>Every climb over the season</h2>
    <p class="note">Each dot is one ascent. Lines join repeats of the same route, which are the comparisons that mean
      something. Dots that aren't joined differ in route, terrain and altitude as well as fitness, so read them as
      context, not as a trend.</p>
    <div class="tabrow" data-r="tabs" role="tablist" aria-label="Metric">
      <button type="button" class="tab active" data-m="load_net_economy">Load-adj net economy</button>
      <button type="button" class="tab" data-m="net_economy">Net economy</button>
      <button type="button" class="tab" data-m="moving_vam">Moving VAM</button>
      <button type="button" class="tab" data-m="load_vam">Load-adj VAM</button>
      <button type="button" class="tab" data-m="mean_moving_hr">Moving HR</button>
    </div>
    <div class="legend" data-r="legend"></div>
    <p class="chart-summary" data-r="trendsummary" aria-live="polite"></p>
    <p class="chart-scroll-hint">Scroll the chart horizontally to inspect every outing.</p>
    <div class="chart-viewport chart-wide" role="region" aria-label="Season trend chart, horizontally scrollable">
      <svg data-r="trend" viewBox="0 0 1000 380" role="img" aria-label="Season scatter of the selected metric"></svg>
    </div>
  </section>

  <div class="grid2">
    <section class="panel" id="pack-adjustment">
      <h2>Does the pack adjustment hold?</h2>
      <p class="note">Load adjustment multiplies by (body + pack) ÷ body, i.e. it assumes your vertical work scales with
        total mass. Thin lines run from the raw value up to the adjusted value. If the model fits, loaded climbs land
        level with your unloaded ones (dashed line = unloaded median).</p>
      <p class="chart-summary" data-r="loadsummary"></p>
      <p class="chart-scroll-hint">Scroll the chart horizontally to inspect every outing.</p>
      <div class="chart-viewport chart-medium" role="region" aria-label="Pack adjustment chart, horizontally scrollable">
        <svg data-r="load" viewBox="0 0 480 330" role="img" aria-label="Load adjustment check"></svg>
      </div>
    </section>
    <section class="panel" id="elevation-bands">
      <h2>Speed by elevation band, within each climb</h2>
      <p class="note">Each dot is one climb's VAM in that band as a percentage of its own average, which removes
        route-to-route differences. Only climbs that cross at least two bands are shown. What remains mixes altitude,
        terrain and how late in the climb the band comes. Bar = median.</p>
      <p class="chart-summary" data-r="bandssummary"></p>
      <p class="chart-scroll-hint">Scroll the chart horizontally to inspect every outing.</p>
      <div class="chart-viewport chart-medium" role="region" aria-label="Elevation band chart, horizontally scrollable">
        <svg data-r="bands" viewBox="0 0 480 330" role="img" aria-label="Relative VAM by elevation band"></svg>
      </div>
    </section>
  </div>

  <section class="panel" id="cardiac-drift">
    <h2>Cardiac drift at matched vertical speed</h2>
    <p class="note">How much your heart rate rose per hour of climbing <em>at the same vertical speed</em>, after a
      10-minute warm-up (per-bin regression of HR on VAM and time). Positive means your heart worked harder for the
      same output as the climb went on. Whiskers show ±1 standard error, and dot size shows moving time.
      Altitude gained along the climb is folded in, so expect some rise on big-mountain days.</p>
    <p class="chart-summary" data-r="driftsummary"></p>
    <p class="chart-scroll-hint">Scroll the chart horizontally to inspect every outing.</p>
    <div class="chart-viewport chart-wide" role="region" aria-label="Cardiac drift chart, horizontally scrollable">
      <svg data-r="drift" viewBox="0 0 1000 340" role="img" aria-label="Matched-VAM drift per climb"></svg>
    </div>
  </section>

  <section class="panel" id="data-notes">
    <h2>Data notes</h2>
    <p class="note">Things the analyzer handled and you should know about when reading individual climbs.</p>
    <ul class="notes" data-r="notes"></ul>
  </section>

  <section class="panel" id="outings">
    <h2>Every outing</h2>
    <p class="note">Use the column buttons to sort. Open a climb from its name.</p>
    <div class="compact-list outing-compact" data-r="outingcompact"></div>
    <button type="button" class="full-table-toggle" data-r="outingtoggle" aria-expanded="false" aria-controls="report-outing-table">All columns</button>
    <div class="tablewrap report-tablewrap" id="report-outing-table">
    <table data-r="tbl">
      <thead><tr>
        <th data-c="date"><button type="button" aria-label="Sort by date">Date</button></th>
        <th data-c="label"><button type="button" aria-label="Sort by climb">Climb</button></th>
        <th data-c="pack_weight"><button type="button" aria-label="Sort by pack">Pack</button></th>
        <th data-c="max_ele"><button type="button" aria-label="Sort by maximum elevation">Max ft</button></th>
        <th data-c="gain_up"><button type="button" aria-label="Sort by ascent gain">Gain ft</button></th>
        <th data-c="distance_mi"><button type="button" aria-label="Sort by distance">Miles</button></th>
        <th data-c="moving_hr"><button type="button" aria-label="Sort by moving time">Moving h</button></th>
        <th data-c="moving_vam"><button type="button" aria-label="Sort by VAM">VAM</button></th>
        <th data-c="load_vam"><button type="button" aria-label="Sort by load-adjusted VAM">Load VAM</button></th>
        <th data-c="mean_moving_hr"><button type="button" aria-label="Sort by moving heart rate">HR</button></th>
        <th data-c="net_economy"><button type="button" aria-label="Sort by net economy">Net econ</button></th>
        <th data-c="load_net_economy"><button type="button" aria-label="Sort by load-adjusted net economy">Load-adj</button></th>
        <th data-c="drift_bpm"><button type="button" aria-label="Sort by cardiac drift">Drift bpm/h</button></th>
        <th data-c="descent_rate"><button type="button" aria-label="Sort by descent rate">Down ft/h</button></th>
        <th data-c="num_stops_ascent"><button type="button" aria-label="Sort by stops">Stops</button></th>
        <th data-c="flags"><button type="button" aria-label="Sort by notes">Notes</button></th>
      </tr></thead>
      <tbody></tbody>
    </table>
    </div>
  </section>

  <div class="foot" data-r="foot">—</div>
  <div class="tip" data-r="tip" role="tooltip"></div>
`

/** The season window (the 12 months up to the latest climb) as words, and what it leaves out. */
function windowText(w: any) {
  if (!w) return { months: 0, span: '', older: '' }
  const months = Math.round(w.days / 30.44)
  return {
    months,
    span: `the ${months} months up to the latest climb`,
    older: w.older ? `${w.older} older ${w.older === 1 ? 'track isn\'t' : 'tracks aren\'t'} included` : '',
  }
}

export function renderReport(root: HTMLElement, data: any, opts: ReportOptions): () => void {
  const DATA: any = data || { activities: [], routes: [] }
  const ALL: any[] = DATA.activities || []
  const ASC: any[] = ALL.filter((a) => a.kind === 'ascent')
  const WIN = windowText(DATA.window)
  root.classList.add('report')
  if (!ASC.length) {
    root.innerHTML = DATA.window?.older
      ? `<div class="panel empty"><h2>No ascents in the season</h2><p class="note">The report covers
        ${esc(WIN.span)}, and that has no ascents. ${esc(WIN.older)}.</p></div>`
      : `<div class="panel empty"><h2>No climbs yet</h2><p class="note">Upload a few GPX tracks and your
        season report appears here: same-route comparisons, trends, pack-load checks and cardiac drift.</p></div>`
    return () => { root.innerHTML = '' }
  }
  root.innerHTML = SKELETON
  const $ = (name: string) => root.querySelector(`[data-r="${name}"]`) as any
  const tip = $('tip') as HTMLElement
  const byId: Record<string, any> = {}
  ALL.forEach((a) => { byId[a.id || a.label] = a })

  const ROUTES: any[] = DATA.routes || []
  const REPEATED = ROUTES.filter((r) => r.n > 1)
  const routeChanges = REPEATED.map((r) => r.load_net_economy_change).filter(Boolean).map((c: any) => c.pct)
  const routeBetter = routeChanges.filter((c) => c >= 3).length
  const routeWorse = routeChanges.filter((c) => c <= -3).length
  const routeFlat = routeChanges.length - routeBetter - routeWorse
  const routeColor: Record<string, string> = {}
  REPEATED.forEach((r, i) => { routeColor[r.id] = ROUTE_COLORS[i % ROUTE_COLORS.length] })

  function showTip(html: string, x: number, y: number) {
    tip.innerHTML = html
    tip.style.opacity = '1'
    tip.style.left = Math.min(x + 14, window.innerWidth - (tip.offsetWidth || 260) - 10) + 'px'
    tip.style.top = y + 14 + 'px'
  }
  const hideTip = () => { tip.style.opacity = '0' }
  function bindTips(svg: Element, rows: any[], html: (a: any) => string) {
    svg.querySelectorAll('[data-i]').forEach((el: any) => {
      const a = rows[+el.dataset.i]
      el.addEventListener('mousemove', (e: MouseEvent) => showTip(html(a), e.clientX, e.clientY))
      el.addEventListener('mouseleave', hideTip)
      if (a && a.id && !a.b) {
        el.addEventListener('click', () => opts.onOpenClimb(a.id))
      }
    })
  }
  const climbTip = (a: any) => {
    const flags = (a.flags || []).map((f: string) => FLAG_LABEL[f] || f).join(', ')
    return `<b>${esc(nice(a.label))}</b><br>${fmtDate(a.date)} · ${a.pack_weight ? a.pack_weight + ' lb pack' : 'no pack'}` +
      `<br>VAM ${fmtInt(a.moving_vam)} ft/h · HR ${fmt(a.mean_moving_hr)}` +
      `<br>net econ ${fmt(a.net_economy, 1)} · load-adj ${fmt(a.load_net_economy, 1)}` +
      `<br>${fmtInt(a.moving_gain)} ft in ${fmt(a.moving_hr, 2)} h moving · top ${fmtInt(a.max_ele)} ft` +
      (flags ? `<br><span style="color:#ffd166">${esc(flags)}</span>` : '')
  }
  const climbLink = (a: any, label: string) => a.id
    ? `<a class="report-climb-link" data-climb-id="${esc(a.id)}" href="${esc(opts.climbHref(a.id))}">${label}</a>`
    : label
  const onClimbLink = (e: MouseEvent) => {
    const link = (e.target as HTMLElement).closest('a[data-climb-id]') as HTMLAnchorElement | null
    if (!link || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey ||
      (link.target && link.target !== '_self')) return
    e.preventDefault()
    opts.onOpenClimb(link.dataset.climbId || '')
  }
  root.addEventListener('click', onClimbLink)
  const bindTableToggle = (name: string, targetId: string) => {
    const button = $(name) as HTMLButtonElement
    const target = root.querySelector(`#${targetId}`) as HTMLElement
    const toggle = () => {
      const open = !target.classList.contains('is-open')
      target.classList.toggle('is-open', open)
      button.setAttribute('aria-expanded', String(open))
      button.textContent = open ? 'Hide all columns' : 'All columns'
    }
    button.addEventListener('click', toggle)
    return () => button.removeEventListener('click', toggle)
  }
  const unbindBenchToggle = bindTableToggle('benchtoggle', 'report-benchmark-table')
  const unbindOutingToggle = bindTableToggle('outingtoggle', 'report-outing-table')

  // ------------------------------------------------------------ range line + cards
  {
    const dates = ASC.map((a) => a.date).sort()
    const descentOnly = ALL.length - ASC.length
    const y0 = dates[0].slice(0, 4), y1 = dates[dates.length - 1].slice(0, 4)
    $('rangeline').textContent =
      `${ASC.length} ascents${descentOnly ? ` + ${descentOnly} descent-only` : ''} · ` +
      `${fmtDate(dates[0])}${y0 !== y1 ? ' ' + y0 : ''} – ${fmtDate(dates[dates.length - 1])} ${y1}` +
      (WIN.older ? ` · last ${WIN.months} months (${WIN.older})` : '') +
      // Public profiles leave out the owner's weight and resting HR.
      (DATA.body_weight != null ? ` · body ${DATA.body_weight} lb · resting HR ${DATA.rest_hr} bpm` : '')
    const ridge = ASC.map((a) => a.max_ele || 0)
    const rmax = Math.max(...ridge), rmin = Math.min(...ridge)
    $('ridge').setAttribute('points', ridge.map((v, i) =>
      `${(ridge.length > 1 ? (i / (ridge.length - 1)) * 1000 : 500).toFixed(1)},${(44 - ((v - rmin) / (rmax - rmin || 1)) * 42).toFixed(1)}`).join(' '))

    const totGain = ASC.reduce((s, a) => s + (a.ascent_gain ?? a.recorded_gain ?? 0) + (a.unrecorded_gain || 0), 0)
    const totDist = ALL.reduce((s, a) => s + (a.distance_mi || 0), 0)
    const totHrs = ALL.reduce((s, a) => s + (a.total_elapsed_hr || 0), 0)
    const maxEle = Math.max(...ASC.map((a) => a.max_ele || 0))
    const top = ASC.find((a) => a.max_ele === maxEle)
    const heaviest = Math.max(...ALL.map((a) => a.pack_weight || 0))
    const loaded = ASC.filter((a) => a.pack_weight > 0).length
    const cards = [
      { k: 'Ascents logged', v: ASC.length, d: `${loaded} with a pack` },
      { k: 'Total vertical', v: (totGain / 1000).toFixed(1) + 'k ft', d: 'ascent gain, incl. paused stretches' },
      ...(totDist > 0 ? [{ k: 'Distance', v: totDist.toFixed(0) + ' mi', d: 'GPS wander removed' }] : []),
      { k: 'Time on the mountain', v: totHrs.toFixed(0) + ' h', d: 'drives trimmed' },
      { k: 'Highest point', v: maxEle.toLocaleString() + ' ft', d: top ? nice(top.label) : '' },
      { k: 'Heaviest carry', v: heaviest + ' lb',
        d: DATA.body_weight ? `${((heaviest / DATA.body_weight) * 100).toFixed(0)}% of body weight` : 'pack weight' },
      { k: 'Repeated routes', v: REPEATED.length,
        d: REPEATED.length ? `${routeBetter} better · ${routeFlat} flat · ${routeWorse} worse (first → last, ±3%)` : 'repeat a route to compare' },
    ]
    $('cards').innerHTML = cards.map((c) =>
      `<div class="card"><div class="k">${c.k}</div><div class="v">${c.v}</div><div class="d">${esc(c.d)}</div></div>`).join('')
    const now = DATA.conditioning?.now
    const summary = [
      `<a href="#outings">${ALL.length} outing${ALL.length === 1 ? '' : 's'} and ${ASC.length} ascent${ASC.length === 1 ? '' : 's'}${WIN.span ? ` in ${esc(WIN.span)}` : ''}</a>.`,
      ...(now ? [`<a href="#conditioning">Current conditioning engine: ${fmtMinutes(now.engine)} · ${esc(now.level)} (median of ${now.n} climb${now.n === 1 ? '' : 's'} since ${fmtDate(now.since)})</a>.`] : []),
      `<a href="#routes">Repeated-route change: ${routeBetter} better · ${routeFlat} flat · ${routeWorse} worse (first to last, ±3%)</a>.`,
    ]
    $('summary').innerHTML = summary.map((item) => `<li>${item}</li>`).join('')
  }

  // ------------------------------------------------------------ conditioning against reference levels
  const benchTable = $('bench') as HTMLTableElement
  const openBench = (e: Event) => {
    const target = e.target as HTMLElement
    if (target.closest('a, button, input, select, textarea, summary')) return
    const tr = target.closest('tr[data-id]') as HTMLElement | null
    if (tr && tr.dataset.id) opts.onOpenClimb(tr.dataset.id)
  }
  {
    const C: any = DATA.conditioning
    if (!C || !C.levels) {
      $('cond').remove()
      $('index-cond').remove()
    } else {
      // A public profile's report is read by visitors.
      const visitor = !!DATA.profile
      const your = visitor ? 'their' : 'your', you = visitor ? 'they' : 'you'
      const hm = fmtMinutes
      const lv: Record<string, any> = {}
      C.levels.forEach((l: any) => { lv[l.id] = l })
      const entry = lv.entry
      const pts: any[] = [...(C.points || [])].sort((a, b) => ts(a.date) - ts(b.date))
      const A: any = C.assumptions || {}
      const stds: any = C.standards || {}
      const unit = C.unit || {}
      // Boots are converted to trail runners; a climb without a footwear label (or "other") counts as trail runners.
      const BOOTS: Record<string, string> = { 'hiking-boots': 'hiking boots', 'mountaineering-boots': 'mountaineering boots' }
      const carried = (p: any) =>
        [p.pack ? `${p.pack} lb pack` : '', BOOTS[p.footwear] ? `in ${BOOTS[p.footwear]}` : ''].filter(Boolean).join(' ')
      const without = (p: any) => (p.pack && BOOTS[p.footwear] ? 'without the pack, in trail runners'
        : p.pack ? 'without the pack' : 'in trail runners')

      $('condlead').innerHTML =
        `One yardstick for every climb: an HR-projected estimate of how long an all-out climb from ${esc(unit.from)} to ` +
        `${esc(unit.to)} on Mount Rainier (${fmtInt(unit.gain_ft)} ft) would take without a pack, in trail runners. ` +
        `A circle is the engine estimate from usable measured moving heart rate. A diamond marks what ${you} did on an ` +
        `HR-hard day; Hard or Max perceived effort is used only when heart rate is unusable. Perceived effort is otherwise ` +
        `optional context. Snowshoe circles remain raw, are not normalized for snowshoes, and stay out of the current median. ` +
        `Stars are measured Muir climbs. Higher is faster.`

      // ---- cards
      const now = C.now
      const cc: { k: string; v: string; d: string }[] = []
      cc.push(now && now.test
        ? { k: 'Muir climb, measured', v: hm(now.test.minutes),
            d: `${fmtDate(now.test.date)} · ` + (carried(now.test)
              ? `${carried(now.test)}, about ${hm(now.test.unloaded_minutes)} ${without(now.test)}` : 'no pack') }
        : { k: 'Muir climb, measured', v: '–', d: 'none yet: an all-out climb from Paradise sets the scale' })
      if (now) {
        cc.push({ k: `Engine since ${fmtDate(now.since)}`, v: hm(now.engine),
          d: `median of ${now.n} climb${now.n === 1 ? '' : 's'} · ${now.level}` })
        if (now.best_did) {
          cc.push({ k: 'Best hard day, same period', v: hm(now.best_did.did),
            d: `${fmtDate(now.best_did.date)} · ${nice(now.best_did.label)}${now.best_did.pack ? ` · ${now.best_did.pack} lb` : ''}` })
        }
      }
      cc.push({ k: 'Entry level', v: `${hm(entry.fast)}–${hm(entry.slow)}`, d: `from ${entry.short}` })
      $('condcards').innerHTML = cc.map((c) =>
        `<div class="card"><div class="k">${esc(c.k)}</div><div class="v">${c.v}</div><div class="d">${esc(c.d)}</div></div>`).join('')
      const rawCount = pts.filter((p) => p.normalization === 'shown-raw').length
      $('condsummary').textContent = now
        ? `${pts.length} outings are plotted. The current engine is ${hm(now.engine)} (${now.level}), based on ${now.n} recent climb${now.n === 1 ? '' : 's'}${rawCount ? `; ${rawCount} snowshoe ${rawCount === 1 ? 'outing is' : 'outings are'} shown raw and excluded` : ''}.`
        : `${pts.length} outings are plotted; there is not yet a current engine estimate.`

      // ---- chart
      const svg = $('condchart')
      const W = 1000, H = 430, ml = 56, mr = 236, mt = 14, mb = 40
      const x0 = ml, x1 = W - mr
      // Every climb is drawn. Climbs set apart (likely or marked terrain) are gray.
      const shown = pts
      const apart = (p: any) => p.slow || p.terrain
      if (!shown.length) {
        svg.innerHTML = `<text x="${(x0 + x1) / 2}" y="${H / 2}" text-anchor="middle" fill="#8aa0b4" font-size="14">` +
          `${esc(C.reason || 'Needs climbs with heart rate')}</text>`
      } else {
        const vals = shown.flatMap((p) => [p.engine, p.did]).filter((v) => v != null)
        const rec = lv.record.minutes, guide = lv.guide.minutes
        const y0 = Math.min(60, Math.floor((Math.min(rec, ...vals) - 10) / 30) * 30)
        const y1 = Math.ceil(Math.max(entry.slow + 20, Math.max(...vals) + 10) / 30) * 30
        const t0 = ts(shown[0].date) - 7 * 864e5, t1 = ts(shown[shown.length - 1].date) + 7 * 864e5
        const X = scale(t0, t1, x0, x1), Y = scale(y0, y1, mt, H - mb)
        // Levels are shaded zones, each with a strip on the plot's right edge; only the record is a line.
        const zone = (a: number, b: number, fill: string, strip: string) => {
          const y = Y(a), h = Math.max(0, Y(b) - Y(a))
          return `<rect x="${x0}" y="${y}" width="${x1 - x0}" height="${h}" fill="${fill}"/>` +
            `<rect x="${x1}" y="${y}" width="5" height="${h}" fill="${strip}"/>`
        }
        let g = zone(y0, guide, 'rgba(91,209,255,.07)', 'rgba(91,209,255,.5)') +
          zone(entry.fast, entry.slow, 'rgba(94,226,160,.10)', 'rgba(94,226,160,.55)') +
          zone(entry.slow, y1, 'rgba(255,107,122,.07)', 'rgba(255,107,122,.5)')
        for (let m = y0; m <= y1; m += 30) {
          if (m % 60 === 0) g += `<line x1="${x0}" y1="${Y(m)}" x2="${x1}" y2="${Y(m)}" stroke="#1d2a38"/>`
          g += `<text x="${x0 - 8}" y="${Y(m) + 4}" text-anchor="end" fill="#8aa0b4" font-size="11">${hm(m)}</text>`
        }
        g += monthTicks(t0, t1, X, mt, H - mb, false)
        g += `<text x="${x0}" y="${H - 4}" fill="#8aa0b4" font-size="11">all-out ${esc(unit.from)} → ${esc(unit.to)}, no pack, trail runners (h:mm)</text>`
        g += `<line x1="${x0}" y1="${Y(rec)}" x2="${x1}" y2="${Y(rec)}" stroke="#ffd166" stroke-width="1.2" opacity=".9"/>`

        // One label per zone in the right margin, pushed down where they'd overlap. Hover for the details.
        const span = (p: any) => (p.fast === p.slow ? hm(p.fast) : `${hm(p.fast)}–${hm(p.slow)}`)
        const tags: { y: number; name: string; color: string; subs: string[]; tip: string }[] = [
          { y: Y(rec) + 4, name: `${lv.record.name} ${hm(rec)}`, color: '#ffd166', subs: [lv.record.short], tip: lv.record.detail },
          { y: Y(guide) - 10, name: `${lv.guide.name} ≈ ${hm(guide)}`, color: '#5bd1ff', subs: ['placeholder'], tip: lv.guide.detail },
          ...(Y(entry.fast) - Y(guide) > 40
            ? [{ y: (Y(guide) + Y(entry.fast)) / 2 + 4, name: 'Strong amateur', color: '#c9d6e2', subs: [] as string[],
                 tip: 'Faster than every entry standard, slower than the guide level.' }]
            : []),
          { y: Y(entry.fast) - 4, name: `${entry.name} ${span(entry)}`, color: '#5ee2a0',
            subs: entry.parts.map((p: any) => `${p.tag} · ${span(p)}`), tip: entry.detail },
          { y: (Y(entry.slow) + Y(y1)) / 2 + 4, name: lv.beginner.name, color: '#ff9a8f', subs: [], tip: lv.beginner.detail },
        ]
        let below = -Infinity
        tags.forEach((t) => {
          t.y = Math.max(t.y, below)
          below = t.y + 14 * t.subs.length + 24
          g += `<g><title>${esc(t.tip)}</title>` +
            `<text x="${x1 + 16}" y="${t.y}" fill="${t.color}" font-size="12.5" font-weight="600">${esc(t.name)}</text>` +
            t.subs.map((s, k) => `<text x="${x1 + 16}" y="${t.y + 15 + 14 * k}" fill="#8aa0b4" font-size="11">${esc(s)}</text>`).join('') +
            '</g>'
        })

        const star = (cx: number, cy: number, i: number) => {
          let d = ''
          for (let k = 0; k < 10; k++) {
            const r = k % 2 ? 3.8 : 9, ang = Math.PI / 2 + (k * Math.PI) / 5
            d += `${k ? 'L' : 'M'}${(cx + r * Math.cos(ang)).toFixed(1)} ${(cy - r * Math.sin(ang)).toFixed(1)}`
          }
          return `<path class="dot" data-i="${i}" d="${d}Z" fill="#ffd166" stroke="#0b1016" stroke-width="1"/>`
        }
        let links = '', marks = ''
        shown.forEach((p, i) => {
          const col = apart(p) ? '#6b7f92' : p.pack ? '#ff9d5b' : '#5bd1ff'
          const raw = p.normalization === 'shown-raw'
          const x = X(ts(p.date))
          if (p.test) {
            marks += star(x, Y(p.did), i)
            if (!raw) return
          } else if (p.did != null) {
            const yd = Y(p.did)
            if (p.engine != null) {
              links += `<line x1="${x}" y1="${Y(p.engine)}" x2="${x}" y2="${yd}" stroke="${col}" stroke-width="1" opacity=".35"/>`
            }
            marks += `<path class="dot" data-i="${i}" d="M${x} ${yd - 4.5}L${x + 4.5} ${yd}L${x} ${yd + 4.5}L${x - 4.5} ${yd}Z" ` +
              `fill="#0b1016" stroke="${col}" stroke-width="1.6"/>`
          }
          if (p.engine != null) {
            marks += `<circle class="dot" data-i="${i}" cx="${x}" cy="${Y(p.engine)}" r="5" fill="${col}" stroke="#0b1016" stroke-width="1"/>`
            if (raw) marks += `<rect class="dot snowshoe-raw" data-i="${i}" x="${x - 8}" y="${Y(p.engine) - 8}" width="16" height="16" ` +
              `rx="2" fill="none" stroke="#e8eef5" stroke-width="1.5" stroke-dasharray="3 2"/>`
          }
        })
        svg.innerHTML = g + links + marks
        bindTips(svg, shown, (p) =>
          `<b>${esc(nice(p.label))}</b><br>${fmtDate(p.date)} · ${p.pack ? p.pack + ' lb pack' : 'no pack'}` +
          (BOOTS[p.footwear] ? ` · ${BOOTS[p.footwear]}` : '') + (p.hr != null ? ` · HR ${fmt(p.hr)}` : '') +
          (p.engine != null ? `<br>engine: <b>${hm(p.engine)}</b>` +
              (p.pack >= A.pack_hr_min_lb ? ` (heart rate counted ${fmt(A.pack_hr_allowance)} bpm lower for the pack)` : '')
            : `<br>${esc(p.no_engine)}, so no engine number`) +
          (p.test ? `<br>measured: <b>${hm(p.measured ?? p.did)}</b>` +
              (carried(p) ? `, about <b>${hm(p.did)}</b> ${without(p)}` : '')
            : p.did != null ? `<br>what ${you} did: <b>${hm(p.did)}</b>` : '') +
          (BOOTS[p.footwear] && !p.test ? '<br>counted as if in trail runners' : '') +
          `<br>base technical ${fmt(100 * (p.technical_share || 0), 0)}% · snow ${fmt(100 * (p.snow_share || 0), 0)}% ` +
          `(${esc(p.surface_provenance || 'unknown')}, ${esc(p.surface_confidence || 'unknown')}) · snowshoes ` +
          `${fmt(100 * (p.snowshoe_share || 0), 0)}% (${esc(p.travel_mode_provenance || 'unknown')}, ` +
          `${esc(p.travel_mode_confidence || 'unknown')})` +
          `<br>mixed surface factor ${fmt(p.surface_factor, 3)} · ${esc(p.normalization || 'normalized')}` +
          ((p.surface_filled_minutes || p.snowshoe_filled_minutes) ? `<br>filled overlap: snow ${fmt(p.surface_filled_minutes, 1)} min, snowshoes ${fmt(p.snowshoe_filled_minutes, 1)} min` : '') +
          (p.normalization === 'shown-raw' ? '<br><b>not normalized for snowshoes; excluded from the current median</b>' : '') +
          (p.hard_source === 'heart-rate' ? `<br>hard-day state: measured HR (${p.hard ? 'hard' : 'not hard'})`
            : p.hard_source === 'perceived-fallback' ? '<br>hard-day state: perceived-effort fallback because HR is unusable'
            : '') +
          (p.perceived_effort ? `<br>optional perceived effort: ${esc(p.perceived_effort)}` : '') +
          (p.terrain ? '<br><span style="color:#ffd166">technical terrain set apart</span>'
            : p.slow ? `<br><span style="color:#ffd166">far slower than ${your} usual: probably terrain</span>` : ''))
      }
      $('condlegend').innerHTML =
        `<span><span class="sw" style="background:#5bd1ff"></span>climb, no pack</span>` +
        `<span><span class="sw" style="background:#ff9d5b"></span>with a pack</span>` +
        `<span><span class="sw" style="background:transparent;border:1.6px solid #8aa0b4;border-radius:1px;transform:rotate(45deg) scale(.75)"></span>what ${you} did: HR-hard days; shown for all unusable-HR climbs, with Hard/Max as the only fallback hard state</span>` +
        `<span><span class="snowshoe-legend" aria-hidden="true"></span>snowshoe engine shown raw, not in current median</span>` +
        `<span><span style="color:#ffd166;margin-right:5px">★</span>measured Muir climb</span>` +
        (pts.some(apart) ? '<span><span class="sw" style="background:#6b7f92"></span>set apart as terrain (listed below)</span>' : '')

      // ---- benchmarks
      const bench: any[] = C.benchmarks || []
      const groups: { key: string; name: string; rows: string[]; compact: string[] }[] = []
      const groupFor = (key: string, name: string) => {
        let gr = groups.find((x) => x.key === key)
        if (!gr) { gr = { key, name, rows: [], compact: [] }; groups.push(gr) }
        return gr
      }
      const minutesOff = (m: number) => `${Math.max(1, Math.round(Math.abs(m)))} min`
      const pack40 = (stds['aai-muir'] || {}).pack_lb ?? 40
      const result = (b: any) => {
        switch (b.result) {
          case 'met': return b.standard === 'aai-muir'
            ? `<span class="up">Inside the standard</span> by ${hm(b.margin)}`
            : `<span class="up">Met</span>, ${minutesOff(b.margin)} under`
          case 'missed': return `<span class="down">${minutesOff(b.margin)} over</span>`
          case 'met-converted': return `<span class="up">Inside the standard</span>: about ${hm(b.with_standard_pack)} with ${pack40} lb`
          case 'missed-converted': return `<span class="down">Outside it</span>: about ${hm(b.with_standard_pack)} with ${pack40} lb`
          case 'light-pack': return '<span class="flat">Lighter pack than the standard asks for, so it doesn\'t count</span>'
          default: return ''
        }
      }
      const row = (b: any, time: string, res: string) =>
        `<tr${b.id ? ` data-id="${esc(b.id)}" class="clickable"` : ''}><td>${fmtDate(b.date)}</td>` +
        `<td>${climbLink(b, esc(nice(b.label)))}</td><td class="num">${time}</td><td class="num">${b.pack ? b.pack + ' lb' : '—'}</td>` +
        `<td class="num">${fmt(b.hr)}</td><td>${res}</td></tr>`
      const compactRow = (b: any, time: string, res: string) =>
        `<article class="compact-row"><div class="compact-row-head"><time>${fmtDate(b.date)}</time>` +
        `${climbLink(b, esc(nice(b.label)))}</div><div class="compact-row-data"><span>${time}</span>` +
        `<span>${b.pack ? `${b.pack} lb pack` : 'No pack'}</span><span>${res}</span></div></article>`
      bench.forEach((b) => {
        const s = stds[b.standard] || {}
        const name = b.benchmark === 'camp-muir' ? 'Paradise → Camp Muir' : 'Mount Si'
        const gr = groupFor(b.standard, `${name} <span class="flat">· ${esc(s.name)}: ${esc(s.text)}</span>`)
        const moving = b.moving_minutes != null && b.minutes - b.moving_minutes >= 2
          ? ` <span class="flat">(${hm(b.moving_minutes)} moving)</span>` : ''
        const time = hm(b.minutes) + moving, res = result(b)
        gr.rows.push(row(b, time, res))
        gr.compact.push(compactRow(b, time, res))
      })
      const H1: any = C.hour_test
      if (H1) {
        const s = stds[H1.standard] || {}
        const gr = groupFor(H1.standard, `Hour test <span class="flat">· ${esc(s.text)}</span>`)
        const hourRes = (r: any) => r.result === 'better' ? `<span class="up">Past ${fmtInt(s.better_ft_h)} ft/h</span>`
          : r.result === 'met' ? `<span class="up">Past ${fmtInt(s.pace_ft_h)} ft/h</span>`
          : `<span class="down">Under ${fmtInt(s.pace_ft_h)} ft/h</span>`
        // The measured rate (the best hour of the climb, or older climbs' moving VAM), then at RMI's 25 lb.
        const basis = (r: any) => r.basis
          ? ` <span class="flat">· ${esc(r.basis)}: ${fmtInt(r.gain_per_hour)} ft/h as climbed</span>` : ''
        const bestTime = `${fmtInt(H1.best.vam)} ft/h at 25 lb`
        const bestResult = hourRes(H1.best) + ` <span class="flat">· best of ${H1.n} climbs with a pack</span>` + basis(H1.best)
        gr.rows.push(row(H1.best, bestTime, bestResult))
        gr.compact.push(compactRow(H1.best, bestTime, bestResult))
        if (H1.latest) {
          const latestTime = `${fmtInt(H1.latest.vam)} ft/h at 25 lb`
          const latestResult = hourRes(H1.latest) + ' <span class="flat">· latest</span>' + basis(H1.latest)
          gr.rows.push(row(H1.latest, latestTime, latestResult))
          gr.compact.push(compactRow(H1.latest, latestTime, latestResult))
        }
      }
      const order = Object.keys(stds)  // Muir, the Mount Si standards, then the hour test
      groups.sort((a, b) => order.indexOf(a.key) - order.indexOf(b.key))
      benchTable.innerHTML = groups.length
        ? '<thead><tr><th>Date</th><th>Climb</th><th class="num">Time</th><th class="num">Pack</th><th class="num">HR</th><th>Against the standard</th></tr></thead>' +
          groups.map((gr) => `<tbody><tr class="grp"><th colspan="6">${gr.name}</th></tr>${gr.rows.join('')}</tbody>`).join('')
        : '<tbody><tr><td class="flat">No benchmark climbs yet: Paradise to Camp Muir, Mount Si, or any climb of 45 minutes or more with a 25+ lb pack.</td></tr></tbody>'
      $('benchcompact').innerHTML = groups.length
        ? groups.map((gr) => `<section class="compact-group"><h4>${gr.name}</h4>${gr.compact.join('')}</section>`).join('')
        : '<p class="flat">No benchmark climbs yet.</p>'
      benchTable.addEventListener('click', openBench)

      // ---- what's left out, how it's worked out, sources
      const items: string[] = []
      const named = (p: any) => `<b>${esc(nice(p.label))}</b> (${fmtDate(p.date)})`
      pts.forEach((p) => {
        if (p.terrain) {
          items.push(`${named(p)}: ${fmt(100 * (p.technical_share || 0))}% technical base terrain, so it's set apart and left out of the recent numbers.`)
        } else if (p.slow) {
          items.push(`${named(p)}: ${hm(p.engine)}, far slower than ${your} usual, so it's gray and left out of the recent ` +
            'numbers. Probably terrain' + (visitor ? '.' : ': mark it on the climb\'s page and it\'s handled properly.'))
        }
        if (p.normalization === 'shown-raw') {
          items.push(`${named(p)}: snowshoes marked for ${fmt(100 * (p.snowshoe_share || 0))}% of ascent moving time. ` +
            `The existing HR-projected engine is plotted raw, with no snowshoe coefficient, weight adjustment or HR allowance, and is left out of the current median.`)
        }
        if (p.engine == null && !p.test) {
          items.push(`${named(p)}: ${esc(p.no_engine)}, so it shows only what ${you} did (a diamond, ${hm(p.did)}).`)
        }
      })
      ;(C.left_out || []).forEach((x: any) => items.push(`${named(x)}: not on the chart, ${esc(x.reason)}.`))
      $('condleft').innerHTML = items.map((s) => `<li>${s}</li>`).join('')
      if (!items.length) $('condlefthead').remove()
      const from = (A.route_factor_from || []) as any[]
      const calibration = (A.route_calibration || []) as any[]
      const extra = A.footwear_extra_lb || {}
      const reserve = (A.guided_reserve || []).map((r: number) => Math.round((r - 1) * 100))
      const aaiBoots = BOOTS[(stds['aai-muir'] || {}).footwear]
      $('condhow').innerHTML = A.allout_hr == null ? '' :
        `<b>How it's worked out.</b> Each climb's moving VAM is made pack-free, a pack pound counting as ` +
        (A.pack_cost === 1 ? 'a body pound (the work of lifting it)' : `${fmt(A.pack_cost, 1)} body pounds`) +
        `. It's put in trail runners by the footwear label: hiking boots weigh about ${fmt(extra['hiking-boots'], 1)} lb a pair ` +
        `more and mountaineering boots ${fmt(extra['mountaineering-boots'], 1)} lb, each extra pound counting as ` +
        `${fmt(A.foot_cost)} body pounds. It's scaled up by heart-rate reserve to ${your} all-out heart rate, ` +
        `${fmt(A.allout_hr)} bpm (${esc(nice(A.allout_from.label))}, ${fmtDate(A.allout_from.date)}), with heart rate ` +
        `counted ${fmt(A.pack_hr_allowance)} bpm lower on climbs with a pack of ${fmt(A.pack_hr_min_lb)} lb or more, since a ` +
        `pack raises it without adding work. Then it's moved to Muir's altitude, losing ` +
        `${fmt(A.altitude_loss_per_1000m * 100, 1)}% of aerobic power per 1,000 m above 300 m. The route factor of ` +
        `${fmt(A.route_factor, 2)} is blended continuously over the non-snow share of ascent moving time: ` +
        `1 ÷ (snow share + (1 − snow share) ÷ route factor)` +
        (from.length ? `, calibrated from ${your} Muir climb${from.length > 1 ? 's' : ''} (${from.map((f) => fmtDate(f.date)).join(', ')}) against ` +
          `eligible bare-trail climbs from the month around ${from.length > 1 ? 'them' : 'it'}. `
          : `, using the default until ${your} own Muir climb has eligible bare-trail climbs from the month around it. `) +
        (calibration.length ? `Muir calibration labels: ${calibration.map((c) => `${fmtDate(c.test.date)} surface ${c.surface_provenance}/${c.surface_confidence}, travel mode ${c.travel_mode_provenance}/${c.travel_mode_confidence}`).join('; ')}. ` : '') +
        `Explicit snow, technical terrain, snowshoes and incomplete new-layer review are excluded from the trail side of calibration; ` +
        `legacy unlabeled history retains the previous behavior. Stops add ${Math.round((A.stop_allowance - 1) * 100)}%. ` +
        `Usable measured moving HR alone decides the hard-day state: Easy or Steady cannot suppress an HR-hard day, and Hard or Max ` +
        `cannot replace valid HR. Only unusable HR permits Hard or Max as a perceived-effort fallback. Snowshoes receive no coefficient, ` +
        `weight adjustment or HR allowance; those points stay raw and outside the current median. The hour test takes the most gain in ` +
        `any hour of the climb, stops included. Only unlabeled historical climbs use the low-confidence altitude snow inference. ` +
        `The entry zone runs from the fastest to the slowest of three standards converted the same way: Alpine Ascents' ` +
        `guided pace on Muir (a range: ${pack40} lb` +
        (aaiBoots ? ` in ${aaiBoots}` : '') + `, with an all-out pace ${reserve.join('–')}% faster than the guided one), ` +
        `and the two Mount Si benchmarks at their time and pack. Benchmarks are scored as climbed, converting only the ` +
        `pack. The guide level is a placeholder until there's a published time.`
      $('condsrc').innerHTML = 'Sources: ' + Object.values(C.sources || {}).map((s: any) => s.url
        ? `<a href="${esc(s.url)}" target="_blank" rel="noopener noreferrer">${esc(s.publisher)}, ${esc(s.title)}</a>`
        : `${esc(s.publisher)}, ${esc(s.title)}`).join(' · ')
    }
  }

  // ------------------------------------------------------------ same-route multiples
  {
    const host = $('multiples')
    $('routesummary').textContent = REPEATED.length
      ? `${REPEATED.length} repeated route${REPEATED.length === 1 ? '' : 's'}: ${routeBetter} better, ${routeFlat} flat, and ${routeWorse} worse from first to last (±3%).`
      : 'No repeated routes yet.'
    if (!REPEATED.length) {
      host.innerHTML = '<p class="note">No repeated routes yet. Climb the same route twice to compare.</p>'
    } else {
      host.innerHTML = REPEATED.map((r) => `<div class="mini"><h3 style="color:${routeColor[r.id]}">${esc(r.name)}</h3>` +
        `<div class="chg" data-r="chg-${r.id}"></div><div class="chart-viewport chart-mini" role="region" ` +
        `aria-label="${esc(r.name)} route chart, horizontally scrollable"><svg data-r="mini-${r.id}" viewBox="0 0 300 170"></svg></div></div>`).join('')
      REPEATED.forEach((r) => {
        const rows = ASC.filter((a) => a.route_id === r.id).sort((a, b) => ts(a.date) - ts(b.date))
        // Climbs of a route can start at different trailheads: when the route has a section (the elevations
        // every climb covers), each climb's number is its number on that stretch.
        const sec = r.section
        const val = (a: any) => (sec ? a.route_section?.load_net_economy : a.load_net_economy) ?? null
        const withHr = rows.filter((a) => val(a) != null)
        const ch = r.load_net_economy_change
        const chEl = $(`chg-${r.id}`)
        const where = sec ? `<br><span class="flat">on ${fmtInt(sec.from_ft)}–${fmtInt(sec.to_ft)} ft, the stretch every climb covers</span>` : ''
        if (ch) {
          const cls = ch.pct >= 3 ? 'up' : ch.pct <= -3 ? 'down' : 'flat'
          chEl.innerHTML = `<span class="${cls}">${ch.pct > 0 ? '+' : ''}${ch.pct.toFixed(1)}%</span>` +
            ` <span class="flat">${fmtDate(ch.from_date)} → ${fmtDate(ch.to_date)}</span>${where}`
        } else {
          chEl.innerHTML = `<span class="flat">not enough HR data</span>${where}`
        }
        const svg = $(`mini-${r.id}`)
        const W = 300, H = 170, ml = 34, mr = 14, mt = 26, mb = 30
        const vals = withHr.map(val)
        const mid = vals.length ? vals.reduce((s, v) => s + v, 0) / vals.length : 20
        const lo = mid * 0.85, hi = mid * 1.15
        const X = rows.length > 1 ? scale(0, rows.length - 1, ml + 18, W - mr - 18) : () => (ml + W - mr) / 2
        const Y = scale(lo, hi, H - mb, mt)
        let g = gridY(W, ml, mr, Y, lo, hi, 2, (v) => v.toFixed(0))
        const pts: number[][] = []
        rows.forEach((a, i) => {
          const x = X(i)
          g += `<text x="${x}" y="${H - mb + 15}" text-anchor="middle" fill="#8aa0b4" font-size="10.5">${fmtDate(a.date)}</text>`
          g += `<text x="${x}" y="${H - mb + 27}" text-anchor="middle" fill="${a.pack_weight ? '#ff9d5b' : '#5b7286'}" font-size="10">` +
            `${a.pack_weight ? a.pack_weight + ' lb' : 'no pack'}</text>`
          const v = val(a)
          if (v != null) {
            const y = Y(Math.min(hi, Math.max(lo, v)))
            if (!lowLight(a, 'ascent')) pts.push([x, y])
            else g += `<text x="${x}" y="${y - 23}" text-anchor="middle" fill="${LIGHT_COLOR}" font-size="10">☾ headlamp</text>`
            g += `<text x="${x}" y="${y - 10}" text-anchor="middle" fill="#e8eef5" font-size="11" font-weight="600">${v.toFixed(1)}</text>`
          } else {
            const why = a.mean_moving_hr == null || !sec || a.route_section ? 'no HR' : 'off the stretch'
            g += `<text x="${x}" y="${H - mb - 6}" text-anchor="middle" fill="#5b7286" font-size="10" font-style="italic">${why}</text>`
          }
        })
        if (pts.length > 1) g += `<polyline points="${pts.map((p) => p.join(',')).join(' ')}" fill="none" stroke="${routeColor[r.id]}" stroke-width="2" opacity=".8"/>`
        rows.forEach((a, i) => {
          const v = val(a)
          if (v == null) return
          const y = Y(Math.min(hi, Math.max(lo, v)))
          g += lowLight(a, 'ascent')
            ? `<circle class="dot" data-i="${i}" cx="${X(i)}" cy="${y}" r="5" fill="#0b1016" stroke="${routeColor[r.id]}" stroke-width="2"/>`
            : `<circle class="dot" data-i="${i}" cx="${X(i)}" cy="${y}" r="5.5" fill="${routeColor[r.id]}" stroke="#0b1016" stroke-width="1.5"/>`
        })
        svg.innerHTML = g
        const sectionTip = (a: any) => {
          const s = a.route_section
          return s ? `<br>on ${fmtInt(s.from_ft)}–${fmtInt(s.to_ft)} ft: ${fmtInt(s.vam)} ft/h · HR ${fmt(s.hr)} · ` +
            `load-adj ${fmt(s.load_net_economy, 1)}` : ''
        }
        bindTips(svg, rows, (a) => climbTip(a) + (sec ? sectionTip(a) : ''))
      })
    }
  }

  // ------------------------------------------------------------ same-descent multiples
  {
    const host = $('descents')
    const groups = (DATA.descent_routes || []).filter((g: any) => g.n > 1)
    const descentChanges = groups.map((g: any) => g.rate_change).filter(Boolean).map((c: any) => c.pct)
    const faster = descentChanges.filter((c: number) => c >= 3).length
    const slower = descentChanges.filter((c: number) => c <= -3).length
    const descentFlat = descentChanges.length - faster - slower
    $('descsummary').textContent = groups.length
      ? `${groups.length} repeated descent${groups.length === 1 ? '' : 's'}: ${faster} faster, ${descentFlat} flat, and ${slower} slower from first to last (±3%; daylight comparisons).`
      : 'No repeated descents yet.'
    if (!groups.length) {
      host.innerHTML = '<p class="note">No repeated descents yet.</p>'
    } else {
      const colorOf = (g: any) => routeColor[g.ascent_route_id] || '#8aa0b4'
      host.innerHTML = groups.map((g: any) => `<div class="mini"><h3 style="color:${colorOf(g)}">${esc(g.name)}</h3>` +
        `<div class="chg" data-r="dchg-${g.id}"></div><div class="chart-viewport chart-mini" role="region" ` +
        `aria-label="${esc(g.name)} descent chart, horizontally scrollable"><svg data-r="dmini-${g.id}" viewBox="0 0 300 170"></svg></div></div>`).join('')
      groups.forEach((g: any) => {
        const ids: string[] = g.outing_ids || g.outings || []
        // With a section (the elevations every descent covers), each descent's rate is its rate on that stretch.
        const sec = g.section
        const rate = (a: any) => (sec ? a.descent_section?.rate : a.descent?.rate) || null
        const rows = ids.map((k) => byId[k]).filter((a) => a && a.descent && a.descent.rate)
          .sort((a, b) => ts(a.date) - ts(b.date) || String(a.start_local).localeCompare(String(b.start_local)))
        if (!rows.length) return
        const col = colorOf(g)
        const ch = g.rate_change
        const skipped = (g.low_light_ids || g.low_light || []).length
        const note = skipped ? ` <span style="color:${LIGHT_COLOR}">· daylight only</span>` : ''
        const where = sec ? `<br><span class="flat">on ${fmtInt(sec.from_ft)}–${fmtInt(sec.to_ft)} ft, the stretch every descent covers</span>` : ''
        $(`dchg-${g.id}`).innerHTML = (ch
          ? `<span class="${ch.pct >= 3 ? 'up' : ch.pct <= -3 ? 'down' : 'flat'}">${ch.pct > 0 ? '+' : ''}${ch.pct.toFixed(1)}%</span>` +
            ` <span class="flat">${fmtDate(ch.from_date)} → ${fmtDate(ch.to_date)}</span>${note}`
          : '<span class="flat">not enough daylight descents to compare</span>') + where
        const svg = $(`dmini-${g.id}`)
        const W = 300, H = 170, ml = 42, mr = 14, mt = 26, mb = 30
        const rated = rows.filter((a) => rate(a) != null)
        const mid = rated.length ? rated.reduce((s, a) => s + rate(a), 0) / rated.length : 1000
        const lo = mid * 0.8, hi = mid * 1.2
        const X = rows.length > 1 ? scale(0, rows.length - 1, ml + 18, W - mr - 18) : () => (ml + W - mr) / 2
        const Y = scale(lo, hi, H - mb, mt)
        // Every descent gets its date; one without a rate on the stretch sits at the bottom, labeled.
        const pts = rows.map((a, i) => [X(i), rate(a) != null ? Y(Math.min(hi, Math.max(lo, rate(a)))) : H - mb])
        const dayPts = pts.filter((_p, i) => !lowLight(rows[i], 'descent') && rate(rows[i]) != null)
        let s = gridY(W, ml, mr, Y, lo, hi, 2, (v) => (Math.round(v / 10) * 10).toLocaleString())
        if (dayPts.length > 1) s += `<polyline points="${dayPts.map((p) => p.join(',')).join(' ')}" fill="none" stroke="${col}" stroke-width="2" opacity=".8"/>`
        rows.forEach((a, i) => {
          const [x, y] = pts[i]
          const dark = lowLight(a, 'descent')
          const v = rate(a)
          s += `<text x="${x}" y="${H - mb + 15}" text-anchor="middle" fill="#8aa0b4" font-size="10.5">${fmtDate(a.date)}</text>` +
            `<text x="${x}" y="${H - mb + 27}" text-anchor="middle" fill="${a.pack_weight ? '#ff9d5b' : '#5b7286'}" font-size="10">` +
            `${a.pack_weight ? a.pack_weight + ' lb' : 'no pack'}</text>`
          if (v == null) {
            s += `<text x="${x}" y="${H - mb - 6}" text-anchor="middle" fill="#5b7286" font-size="10" font-style="italic">off the stretch</text>`
            return
          }
          s += (dark ? `<text x="${x}" y="${y - 23}" text-anchor="middle" fill="${LIGHT_COLOR}" font-size="10">☾ headlamp</text>` : '') +
            `<text x="${x}" y="${y - 10}" text-anchor="middle" fill="#e8eef5" font-size="11" font-weight="600">${fmtInt(v)}</text>` +
            (dark
              ? `<circle class="dot" data-i="${i}" cx="${x}" cy="${y}" r="5" fill="#0b1016" stroke="${col}" stroke-width="2"/>`
              : `<circle class="dot" data-i="${i}" cx="${x}" cy="${y}" r="5.5" fill="${col}" stroke="#0b1016" stroke-width="1.5"/>`)
        })
        svg.innerHTML = s
        const sectionTip = (a: any) => {
          const d = a.descent_section
          return sec && d ? `<br>on ${fmtInt(d.from_ft)}–${fmtInt(d.to_ft)} ft: <b>${fmtInt(d.rate)} ft/h</b> · HR ${fmt(d.hr)}` : ''
        }
        bindTips(svg, rows, (a) => `<b>${esc(nice(a.label))}</b><br>${fmtDate(a.date)} · ${a.pack_weight ? a.pack_weight + ' lb pack' : 'no pack'}` +
          `<br>${fmtInt(a.descent.loss)} ft down in ${fmt(a.descent.moving_hr, 2)} h moving` +
          `<br>${sec ? 'whole descent ' : '<b>'}${fmtInt(a.descent.rate)} ft/h${sec ? '' : '</b>'} · HR ${fmt(a.descent.mean_hr)}` +
          sectionTip(a) +
          `<br><span style="color:${LIGHT_COLOR}">${lightTxt(a, 'descent')}${a.light && a.light.sunset ? ` · sunset ${a.light.sunset}` : ''}</span>` +
          (lowLight(a, 'descent') ? '<br>headlamp descent: left out of the change' : '') +
          (a.kind !== 'ascent' ? '<br>descent-only recording' : ''))
      })
    }
  }

  // ------------------------------------------------------------ season scatter
  const trendSvg = $('trend')
  let curMetric = 'load_net_economy'
  $('legend').innerHTML =
    `<span><span class="sw" style="background:#5bd1ff"></span>no pack</span>` +
    `<span><span class="sw" style="background:#ff9d5b"></span>with pack</span>` +
    `<span><span class="sw" style="background:transparent;border:2px solid #c3b2ff"></span>altitude day (avg ≥ 5,000 ft)</span>` +
    `<span><span class="sw" style="background:transparent;border:2px dashed #ffd166"></span>data-quality note</span>` +
    `<span><span style="color:${LIGHT_COLOR};margin-right:5px">☾</span>headlamp ascent</span>` +
    REPEATED.map((r) => `<span><span class="sw" style="background:${routeColor[r.id]};border-radius:2px;height:3px;width:16px"></span>${esc(r.name)}</span>`).join('')

  function drawTrend() {
    const W = 1000, H = 380, ml = 60, mr = 20, mt = 20, mb = 44
    const m = METRIC[curMetric]
    const rows = ASC.filter((a) => a[curMetric] != null).sort((a, b) => ts(a.date) - ts(b.date))
    if (!rows.length) {
      trendSvg.innerHTML = `<text x="500" y="190" text-anchor="middle" fill="#8aa0b4" font-size="14">No ${m.label.toLowerCase()} data yet (needs heart rate)</text>`
      $('trendsummary').textContent = `No ${m.label.toLowerCase()} values are available yet.`
      return
    }
    const t0 = ts(rows[0].date) - 6 * 864e5, t1 = ts(rows[rows.length - 1].date) + 6 * 864e5
    const ys = rows.map((a) => a[curMetric])
    $('trendsummary').textContent = `${m.label}: ${rows.length} climb${rows.length === 1 ? '' : 's'}, ${fmtDate(rows[0].date)} to ${fmtDate(rows[rows.length - 1].date)}; median ${fmt(median(ys), m.dp)} ${m.unit}, range ${fmt(Math.min(...ys), m.dp)}–${fmt(Math.max(...ys), m.dp)}.`
    const pad = (Math.max(...ys) - Math.min(...ys)) * 0.12 || 1
    const lo = Math.min(...ys) - pad, hi = Math.max(...ys) + pad
    const X = scale(t0, t1, ml, W - mr), Y = scale(lo, hi, H - mb, mt)
    let g = gridY(W, ml, mr, Y, lo, hi, 4, (v) => v.toFixed(m.dp)) + monthTicks(t0, t1, X, mt, H - mb)
    g += `<text x="${ml}" y="${mt - 6}" fill="#8aa0b4" font-size="11">${m.label} (${m.unit})</text>`
    REPEATED.forEach((r) => {
      const pts = rows.filter((a) => a.route_id === r.id).map((a) => `${X(ts(a.date)).toFixed(1)},${Y(a[curMetric]).toFixed(1)}`)
      if (pts.length > 1) g += `<polyline points="${pts.join(' ')}" fill="none" stroke="${routeColor[r.id]}" stroke-width="2" opacity=".55"/>`
    })
    rows.forEach((a, i) => {
      const cx = X(ts(a.date)), cy = Y(a[curMetric])
      const col = a.pack_weight > 0 ? '#ff9d5b' : '#5bd1ff'
      if (qualityFlagged(a)) g += `<circle cx="${cx}" cy="${cy}" r="10" fill="none" stroke="#ffd166" stroke-width="1.5" stroke-dasharray="3 3"/>`
      if (lowLight(a, 'ascent')) g += `<text x="${cx}" y="${cy - 14}" text-anchor="middle" fill="${LIGHT_COLOR}" font-size="13">☾</text>`
      g += hasFlag(a, 'altitude')
        ? `<circle class="dot" data-i="${i}" cx="${cx}" cy="${cy}" r="5.5" fill="#0b1016" stroke="#c3b2ff" stroke-width="2.5"/>`
        : `<circle class="dot" data-i="${i}" cx="${cx}" cy="${cy}" r="6" fill="${col}" stroke="#0b1016" stroke-width="1.5"/>`
    })
    trendSvg.innerHTML = g
    bindTips(trendSvg, rows, (a) => climbTip(a) + `<br>${m.label}: <b>${fmt(a[curMetric], m.dp)}</b>`)
  }
  const tabs = $('tabs')
  const onTab = (e: Event) => {
    const t = (e.target as HTMLElement).closest('.tab') as HTMLElement | null
    if (!t) return
    tabs.querySelectorAll('.tab').forEach((x: Element) => x.classList.remove('active'))
    t.classList.add('active')
    curMetric = t.dataset.m || curMetric
    drawTrend()
  }
  tabs.addEventListener('click', onTab)
  drawTrend()

  // ------------------------------------------------------------ load model check
  {
    const svg = $('load')
    const W = 480, H = 330, ml = 44, mr = 16, mt = 18, mb = 44
    const rows = ASC.filter((a) => a.load_net_economy != null && !hasFlag(a, 'altitude'))
    if (!rows.length) {
      svg.innerHTML = `<text x="240" y="165" text-anchor="middle" fill="#8aa0b4" font-size="13">Needs climbs with heart rate</text>`
      $('loadsummary').textContent = 'No climbs with heart rate are available for this check.'
    } else {
      const all = rows.flatMap((a) => [a.net_economy, a.load_net_economy])
      const lo = Math.min(...all) * 0.92, hi = Math.max(...all) * 1.05
      const xmax = Math.max(65, ...rows.map((a) => a.pack_weight + 5))
      const X = scale(-6, xmax, ml, W - mr), Y = scale(lo, hi, H - mb, mt)
      const offset: Record<number, number> = {}, same: Record<string, number[]> = {}
      rows.forEach((a, i) => (same[a.pack_weight] = same[a.pack_weight] || []).push(i))
      Object.values(same).forEach((ix) => {
        const gap = ix.length > 5 ? 4 : 9
        ix.forEach((i, k) => { offset[i] = (k - (ix.length - 1) / 2) * gap })
      })
      let g = gridY(W, ml, mr, Y, lo, hi, 4, (v) => v.toFixed(0))
      ;[0, 10, 20, 30, 40, 50, 60].filter((p) => p <= xmax).forEach((p) => {
        g += `<text x="${X(p)}" y="${H - mb + 16}" text-anchor="middle" fill="#8aa0b4" font-size="11">${p}</text>`
      })
      g += `<text x="${(ml + W - mr) / 2}" y="${H - 8}" text-anchor="middle" fill="#8aa0b4" font-size="11">pack weight (lb) · excludes altitude days</text>`
      const base = median(rows.filter((a) => !a.pack_weight).map((a) => a.net_economy))
      const loadedCount = rows.filter((a) => a.pack_weight > 0).length
      $('loadsummary').textContent = `${rows.length} climbs are shown, ${loadedCount} with a pack${base == null ? '; no unloaded median is available' : `; unloaded median ${fmt(base, 1)} ft/h per bpm`}.`
      if (base != null) {
        g += `<line x1="${ml}" y1="${Y(base)}" x2="${W - mr}" y2="${Y(base)}" stroke="#5bd1ff" stroke-dasharray="5 5" opacity=".7"/>` +
          `<text x="${W - mr}" y="${Y(base) - 6}" text-anchor="end" fill="#5bd1ff" font-size="11">unloaded median ${base.toFixed(1)}</text>`
      }
      rows.forEach((a, i) => {
        const x = X(a.pack_weight) + offset[i]
        const col = routeColor[a.route_id] || '#5b7286'
        if (a.pack_weight) {
          g += `<line x1="${x}" y1="${Y(a.net_economy)}" x2="${x}" y2="${Y(a.load_net_economy)}" stroke="${col}" stroke-width="1.5" opacity=".6"/>` +
            `<circle cx="${x}" cy="${Y(a.net_economy)}" r="3" fill="none" stroke="${col}" opacity=".8"/>`
        }
        g += `<circle class="dot" data-i="${i}" cx="${x}" cy="${Y(a.load_net_economy)}" r="6" fill="${col}" stroke="#0b1016" stroke-width="1.5"/>`
      })
      svg.innerHTML = g
      bindTips(svg, rows, (a) => climbTip(a) + `<br>raw ${fmt(a.net_economy, 1)} × ${fmt(a.load_factor, 3)} = <b>${fmt(a.load_net_economy, 1)}</b>`)
    }
  }

  // ------------------------------------------------------------ bands (within climb)
  {
    const svg = $('bands')
    const W = 480, H = 330, ml = 44, mr = 16, mt = 18, mb = 44
    const names: string[] = DATA.bands || ['<3k', '3-5k', '5-7k', '7k+']
    const lo = 0.4, hi = 1.6
    const X = (i: number) => ml + ((i + 0.5) / names.length) * (W - ml - mr)
    const Y = scale(lo, hi, H - mb, mt)
    let g = gridY(W, ml, mr, Y, lo, hi, 4, (v) => Math.round(v * 100) + '%')
    g += `<line x1="${ml}" y1="${Y(1)}" x2="${W - mr}" y2="${Y(1)}" stroke="#3a5a72" stroke-dasharray="4 4"/>`
    const dots: any[] = []
    const bandSummary: string[] = []
    const spanning = ASC.filter((a) => names.filter((b) => a.bands && a.bands[b] && a.bands[b].rel != null).length >= 2)
    names.forEach((b, i) => {
      const vals: number[] = []
      spanning.forEach((a) => {
        const band = a.bands[b]
        if (band && band.rel != null) { vals.push(band.rel); dots.push({ a, b, rel: band.rel, i }) }
      })
      const med = median(vals)
      if (med != null) {
        bandSummary.push(`${b.replace('-', '–')} ft ${Math.round(med * 100)}% (n=${vals.length})`)
        g += `<line x1="${X(i) - 30}" y1="${Y(med)}" x2="${X(i) + 30}" y2="${Y(med)}" stroke="#e8eef5" stroke-width="3" stroke-linecap="round"/>` +
          `<text x="${X(i) + 34}" y="${Y(med) + 4}" fill="#e8eef5" font-size="11.5" font-weight="700">${Math.round(med * 100)}%</text>`
      }
      g += `<text x="${X(i)}" y="${H - mb + 16}" text-anchor="middle" fill="#8aa0b4" font-size="11.5">${b.replace('-', '–')} ft</text>` +
        `<text x="${X(i)}" y="${H - mb + 30}" text-anchor="middle" fill="#5b7286" font-size="10.5">n=${vals.length}</text>`
    })
    dots.forEach((d, k) => {
      const jitter = (((k * 53) % 11) - 5) * 3.2
      const col = routeColor[d.a.route_id] || '#5bd1ff'
      const y = Y(Math.min(hi, Math.max(lo, d.rel)))
      g += `<circle class="dot" data-i="${k}" cx="${X(d.i) + jitter}" cy="${y}" r="4.5" fill="${col}" fill-opacity=".75" stroke="#0b1016"/>`
    })
    svg.innerHTML = g
    $('bandssummary').textContent = bandSummary.length
      ? `Median relative VAM by elevation band: ${bandSummary.join(' · ')}.`
      : 'No climbs cross enough elevation bands for a median.'
    bindTips(svg, dots, (d) => `<b>${esc(nice(d.a.label))}</b><br>${d.b} ft band: ${fmtInt(d.a.bands[d.b].vam)} ft/h` +
      `<br>${Math.round(d.rel * 100)}% of the climb's ${fmtInt(d.a.moving_vam)} ft/h`)
  }

  // ------------------------------------------------------------ drift
  {
    const svg = $('drift')
    const W = 1000, H = 340, ml = 60, mr = 20, mt = 20, mb = 44
    const rows = ASC.filter((a) => driftOf(a) != null).sort((a, b) => ts(a.date) - ts(b.date))
    if (!rows.length) {
      svg.innerHTML = `<text x="500" y="170" text-anchor="middle" fill="#8aa0b4" font-size="14">Needs climbs with heart rate and 6+ bins</text>`
      $('driftsummary').textContent = 'No climbs have enough matched heart-rate and speed bins for this check.'
    } else {
      const t0 = ts(rows[0].date) - 6 * 864e5, t1 = ts(rows[rows.length - 1].date) + 6 * 864e5
      const driftValues = rows.map((a) => driftOf(a) as number)
      $('driftsummary').textContent = `${rows.length} climb${rows.length === 1 ? '' : 's'} matched; median ${fmt(median(driftValues), 1)} bpm/h, range ${fmt(Math.min(...driftValues), 1)} to ${fmt(Math.max(...driftValues), 1)} bpm/h.`
      const ext = rows.flatMap((a) => [driftOf(a) - a.drift.matched.se_bpm_per_h, driftOf(a) + a.drift.matched.se_bpm_per_h])
      const lo = Math.floor(Math.min(-6, Math.min(...ext) - 1) / 5) * 5
      const hi = Math.ceil(Math.max(6, Math.max(...ext) + 1) / 5) * 5
      const X = scale(t0, t1, ml, W - mr), Y = scale(lo, hi, H - mb, mt)
      const hmax = Math.max(...rows.map((a) => a.moving_hr || 0))
      let g = monthTicks(t0, t1, X, mt, H - mb)
      for (let v = lo; v <= hi; v += 5) {
        g += `<line x1="${ml}" y1="${Y(v)}" x2="${W - mr}" y2="${Y(v)}" stroke="#1a2634"/>` +
          `<text x="${ml - 8}" y="${Y(v) + 4}" text-anchor="end" fill="#8aa0b4" font-size="11">${v > 0 ? '+' : ''}${v}</text>`
      }
      g += `<text x="${ml}" y="${mt - 6}" fill="#8aa0b4" font-size="11">bpm per hour at constant VAM</text>`
      g += `<line x1="${ml}" y1="${Y(0)}" x2="${W - mr}" y2="${Y(0)}" stroke="#3a5a44" stroke-width="1.5" stroke-dasharray="4 4"/>`
      rows.forEach((a, i) => {
        const m = a.drift.matched, v = m.bpm_per_h, cx = X(ts(a.date))
        const col = Math.abs(v) <= 3 ? '#5ee2a0' : Math.abs(v) <= 8 ? '#ffd166' : '#ff6b7a'
        const r = 4 + Math.sqrt((a.moving_hr || 0) / (hmax || 1)) * 9
        g += `<line x1="${cx}" y1="${Y(v - m.se_bpm_per_h)}" x2="${cx}" y2="${Y(v + m.se_bpm_per_h)}" stroke="${col}" stroke-width="1.5" opacity=".7"/>` +
          `<circle class="dot" data-i="${i}" cx="${cx}" cy="${Y(v)}" r="${r.toFixed(1)}" fill="${col}" fill-opacity=".45" stroke="${col}" stroke-width="1.5"/>`
      })
      svg.innerHTML = g
      bindTips(svg, rows, (a) => {
        const m = a.drift.matched
        return `<b>${esc(nice(a.label))}</b><br>${fmtDate(a.date)} · ${a.pack_weight ? a.pack_weight + ' lb' : 'no pack'}` +
          `<br>drift <b>${m.bpm_per_h > 0 ? '+' : ''}${fmt(m.bpm_per_h, 1)} ± ${fmt(m.se_bpm_per_h, 1)} bpm/h</b> (${m.n_bins} bins)` +
          `<br>raw HR change ${fmt(a.drift.hr_change_pct, 1)}% · decoupling ${fmt(a.drift.decoupling_pct, 1)}%`
      })
    }
  }

  // ------------------------------------------------------------ data notes
  {
    const items: string[] = []
    ALL.forEach((a) => {
      const q = a.quality || {}
      const name = `<b>${esc(nice(a.label))}</b>`
      const inDescents = (DATA.descent_routes || []).some((g: any) => g.id === a.descent_route_id && g.n > 1)
      if (a.kind !== 'ascent') items.push(`${name}: ${a.kind} track, so it isn't in the climbing charts` +
        `${inDescents ? ' but is in the descent comparisons' : ''}.`)
      if (a.descent && a.descent.partial) items.push(`${name}: descent only partly recorded ` +
        `(${fmtInt(a.descent.loss)} of ${fmtInt(a.net_gain)} ft), so it's left out of descent comparisons.`)
      if (hasFlag(a, 'partial-start')) items.push(`${name}: no elevation for the first ${fmt(q.missing_start_min, 1)} min (${fmt(q.missing_start_mi, 2)} mi). The climb is measured from ${fmtInt(a.start_ele)} ft.`)
      if (hasFlag(a, 'pause-filled')) {
        const gs = (a.gaps || []).filter((g: any) => g.status === 'moving')
        const what = gs.map((g: any) => `${Math.round(g.min)} min at ${String(g.start).slice(0, 5)}` +
          (g.ele_change != null ? `, ${g.ele_change > 0 ? '+' : ''}${fmtInt(g.ele_change)} ft` : '')).join('; ')
        items.push(`${name}: the watch paused while you kept going (${what}). Filled in from your pace on either side: ` +
          `${fmtInt(a.filled_gain)} ft and ${fmt(q.filled_distance_mi, 2)} mi, counted in gain, distance and VAM. ` +
          `Heart-rate numbers use the recorded part only.`)
      }
      if (hasFlag(a, 'paused-climbing')) items.push(`${name}: ${fmtInt(a.unrecorded_gain)} ft climbed while the recording was paused (${fmt(a.paused_hr, 2)} h). It counts toward total vertical, not VAM.`)
      if (hasFlag(a, 'elevation-dropout')) items.push(`${name}: ${q.masked_runs_after_start} elevation dropout(s) (${fmt(q.masked_min_after_start, 1)} min) masked instead of smoothed into fake climbing.`)
      if (hasFlag(a, 'vehicle-trimmed')) items.push(`${name}: ${fmt((q.vehicle_trim || {}).end_trim_min, 1)} min at the car and driving trimmed from the end.`)
      if (hasFlag(a, 'no-hr')) items.push(`${name}: no heart-rate data, so speed metrics only.`)
      ;['ascent', 'descent'].forEach((ph) => {
        if (!lowLight(a, ph)) return
        const lt = a.light || {}
        items.push(`${name}: ${ph} by headlamp. The sun was down for ${lightTxt(a, ph).replace('sun down ', '')} ` +
          `of moving time (sunrise ${lt.sunrise || '–'}, sunset ${lt.sunset || '–'}). Marked ☾ and left out of the ` +
          `${ph === 'ascent' ? 'same-route' : 'same-descent'} change.`)
      })
    })
    $('notes').innerHTML = items.length ? items.map((s) => `<li>${s}</li>`).join('') : '<li>Nothing unusual in your tracks.</li>'
  }

  // ------------------------------------------------------------ table
  const table = $('tbl') as HTMLTableElement
  const tb = table.querySelector('tbody') as HTMLElement
  const compactOutings = $('outingcompact') as HTMLElement
  let sortC = 'date', dir = 1
  const descRate = (a: any) => (a.descent && !a.descent.partial ? a.descent.rate : null)
  const val = (a: any, c: string) => (c === 'drift_bpm' ? driftOf(a)
    : c === 'descent_rate' ? descRate(a) : c === 'gain_up' ? (a.kind === 'ascent' ? gainUp(a) : null)
    : c === 'flags' ? (a.flags || []).join(',') : a[c])
  function renderTable() {
    const rows = [...ALL].sort((a, b) => {
      const x = val(a, sortC), y = val(b, sortC)
      if (x == null && y == null) return 0
      if (x == null) return 1
      if (y == null) return -1
      if (typeof x === 'string') return dir * x.localeCompare(y)
      return dir * (x - y)
    })
    tb.innerHTML = rows.map((a) => {
      const d = driftOf(a)
      const dcls = d == null ? 'flat' : Math.abs(d) <= 3 ? 'up' : Math.abs(d) <= 8 ? '' : 'down'
      const pack = a.pack_weight > 0 ? `<span class="pill load">${a.pack_weight} lb</span>` : '<span class="pill zero">—</span>'
      const flags = (a.flags || []).map((f: string) =>
        `<span class="pill ${f.startsWith('low-light') ? 'light' : f === 'altitude' ? 'alt' : 'flag'}">${FLAG_LABEL[f] || esc(f)}</span>`).join('') +
        (a.kind !== 'ascent' ? `<span class="pill zero">${esc(a.kind)}</span>` : '')
      return `<tr data-id="${esc(a.id || '')}" class="clickable">
        <td>${a.date.slice(5)}</td><td>${climbLink(a, esc(nice(a.label)))}</td><td>${pack}</td>
        <td>${fmtInt(a.max_ele)}</td><td>${a.kind === 'ascent' ? fmtInt(gainUp(a)) : '–'}</td><td>${fmt(a.distance_mi, 1)}</td>
        <td>${a.kind === 'ascent' ? fmt(a.moving_hr, 2) : '–'}</td><td>${fmtInt(a.moving_vam)}</td>
        <td>${fmtInt(a.load_vam)}</td><td>${fmt(a.mean_moving_hr)}</td><td>${fmt(a.net_economy, 1)}</td>
        <td>${fmt(a.load_net_economy, 1)}</td>
        <td class="${dcls}">${d == null ? '–' : (d > 0 ? '+' : '') + d.toFixed(1)}</td>
        <td>${fmtInt(descRate(a))}</td><td>${a.num_stops_ascent}</td><td>${flags}</td>
      </tr>`
    }).join('')
    compactOutings.innerHTML = rows.map((a) => {
      const status = a.kind === 'ascent' ? 'Ascent' : nice(a.kind)
      const detail = a.kind === 'ascent'
        ? `${fmt(a.moving_hr, 2)} h moving · ${fmtInt(gainUp(a))} ft gain`
        : `${fmt(a.total_elapsed_hr, 2)} h elapsed · ${fmtInt(descRate(a))} ft/h down`
      const primary = a.kind === 'ascent' ? `VAM ${fmtInt(a.moving_vam)} ft/h` : status
      return `<article class="compact-row"><div class="compact-row-head"><time datetime="${esc(a.date)}">${fmtDate(a.date)}</time>` +
        `${climbLink(a, esc(nice(a.label)))}</div><div class="compact-row-data"><span>${esc(status)}</span>` +
        `<span>${detail}</span><span>${primary}</span></div></article>`
    }).join('')
    table.querySelectorAll('th[data-c]').forEach((th) => {
      if ((th as HTMLElement).dataset.c === sortC) th.setAttribute('aria-sort', dir === 1 ? 'ascending' : 'descending')
      else th.removeAttribute('aria-sort')
    })
  }
  const onHead = (e: Event) => {
    const button = (e.target as HTMLElement).closest('button')
    const th = button?.closest('th') as HTMLElement | null
    if (!th) return
    const c = th.dataset.c || 'date'
    if (c === sortC) dir *= -1
    else { sortC = c; dir = c === 'date' || c === 'label' || c === 'flags' ? 1 : -1 }
    renderTable()
  }
  const openRow = (e: Event) => {
    const target = e.target as HTMLElement
    if (target.closest('a, button, input, select, textarea, summary')) return
    const tr = target.closest('tr[data-id]') as HTMLElement | null
    if (tr && tr.dataset.id) opts.onOpenClimb(tr.dataset.id)
  }
  table.querySelector('thead')!.addEventListener('click', onHead)
  tb.addEventListener('click', openRow)
  renderTable()

  // ------------------------------------------------------------ footnote
  $('foot').innerHTML =
    `Built from ${ALL.length} GPX tracks` + (WIN.span ? ` from ${esc(WIN.span)}` : '') +
    (WIN.older ? ` (${esc(WIN.older)} here, but they stay in the climb list)` : '') + '. ' +
    '<b>VAM</b> = moving gain ÷ moving time on the ascent. Gain is 10-ft hysteresis on smoothed elevation, counted only ' +
    'while moving, never across a stop or an elevation dropout. Where the watch paused while you kept going, the stretch ' +
    'is filled in from your pace on either side (gain, time and distance count; heart-rate numbers use what was recorded). ' +
    '<b>Distance</b> leaves out GPS wander: nothing while stopped, and steps under 20 ft ignored. ' +
    '<b>Net economy</b> = VAM ÷ (moving HR − resting HR). It has much less intensity bias than VAM ÷ HR, but harder ' +
    'efforts can still score a little higher. ' +
    (DATA.rest_hr != null ? `Your resting HR is set to ${DATA.rest_hr} bpm in Settings. ` : '') +
    '<b>Load-adjusted</b> values multiply by (body + pack) ÷ body' +
    (DATA.body_weight != null ? `, with body ${DATA.body_weight} lb. ` : ', using the climber\'s own weight. ') +
    'Economy isn\'t altitude-corrected, so altitude days are marked rather than adjusted. Routes are grouped by ' +
    'trailhead, high point, length and gain. <b>Descent rate</b> = moving elevation loss ÷ moving time from the top. ' +
    '<b>Light</b> comes from the sun\'s elevation at each point\'s time and position. An ascent or descent with the ' +
    'sun down for at least half its moving time counts as a headlamp outing (☾) and is left out of the first → last changes.'

  return () => {
    tabs.removeEventListener('click', onTab)
    root.removeEventListener('click', onClimbLink)
    unbindBenchToggle()
    unbindOutingToggle()
    hideTip()
    root.innerHTML = ''
  }
}
