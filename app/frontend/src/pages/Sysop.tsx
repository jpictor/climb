// System operator page: research tools, system status, accounts, and links to admin tools.
// Visible to members of the Cognito "sysop" group; the API answers 403 to everyone else.

import { useCallback, useEffect, useState } from 'react'
import { Link } from 'react-router-dom'
import { api, ApiError } from '../api'
import { useMe } from '../me'
import type { Climb, ReanalysisCounts, SysopOverview, SysopUser, SystemInfo } from '../types'
import { fmtDate } from '../util'

function CopyLine({ cmd, note }: { cmd: string; note?: string }) {
  const [copied, setCopied] = useState(false)
  const copy = () => {
    void navigator.clipboard?.writeText(cmd).then(() => {
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1500)
    })
  }
  return (
    <li className="cmd">
      <code>{cmd}</code>
      <button type="button" className="link" onClick={copy} aria-label={`Copy: ${cmd}`}>{copied ? 'Copied' : 'Copy'}</button>
      {note && <span className="muted small">{note}</span>}
    </li>
  )
}

function Ext({ href, children }: { href: string; children: string }) {
  return <a href={href} target="_blank" rel="noopener noreferrer">{children}<span className="visually-hidden"> (opens in a new tab)</span> ↗</a>
}

/** Deep links into the AWS console for this deployment's resources (they need your AWS sign-in). */
function consoleLinks(s: SystemInfo): { group: string; links: { label: string; href: string }[] }[] {
  const r = s.region || 'us-east-1'
  const con = `https://${r}.console.aws.amazon.com`
  const logs = (g: string) => `${con}/cloudwatch/home?region=${r}#logsV2:log-groups/log-group/${encodeURIComponent(g).replace(/%/g, '$25')}`
  const out: { group: string; links: { label: string; href: string }[] }[] = []
  const add = (group: string, label: string, href: string | null) => {
    if (!href) return
    let g = out.find((x) => x.group === group)
    if (!g) out.push((g = { group, links: [] }))
    g.links.push({ label, href })
  }
  add('Infrastructure', `CloudFormation stacks (${s.environment})`,
    `${con}/cloudformation/home?region=${r}#/stacks?filteringText=${encodeURIComponent(`Stack-${s.environment}`)}&filteringStatus=active`)
  add('Infrastructure', 'API Gateway', `${con}/apigateway/main/apis?region=${r}`)
  add('Infrastructure', `Alarms (${s.alarm_prefix}*)`, s.alarm_prefix ? `${con}/cloudwatch/home?region=${r}#alarmsV2:` : null)
  add('Infrastructure', 'Costs and billing', 'https://us-east-1.console.aws.amazon.com/costmanagement/home#/home')
  if (s.user_pool_id) {
    const pool = `${con}/cognito/v2/idp/user-pools/${s.user_pool_id}`
    add('Sign-in (Cognito)', 'Users', `${pool}/users?region=${r}`)
    add('Sign-in (Cognito)', 'Groups (sysop)', `${pool}/groups?region=${r}`)
    add('Sign-in (Cognito)', 'App clients', `${pool}/applications/app-clients?region=${r}`)
  }
  add('Data', `DynamoDB table ${s.table}`, s.table ? `${con}/dynamodbv2/home?region=${r}#item-explorer?table=${encodeURIComponent(s.table)}` : null)
  add('Data', `S3 bucket ${s.data_bucket}`, s.data_bucket ? `https://s3.console.aws.amazon.com/s3/buckets/${s.data_bucket}?region=${r}` : null)
  add('Processing', 'Processor function', s.processor_function ? `${con}/lambda/home?region=${r}#/functions/${encodeURIComponent(s.processor_function)}` : null)
  add('Processing', 'Processor logs', s.processor_log_group ? logs(s.processor_log_group) : null)
  add('Processing', 'Re-analysis function', s.reanalyze_function ? `${con}/lambda/home?region=${r}#/functions/${encodeURIComponent(s.reanalyze_function)}` : null)
  add('Processing', 'Re-analysis logs', s.reanalyze_log_group ? logs(s.reanalyze_log_group) : null)
  add('Processing', 'API function', s.api_function ? `${con}/lambda/home?region=${r}#/functions/${encodeURIComponent(s.api_function)}` : null)
  add('Processing', 'API logs (browser error reports are the "client-error" lines)', s.api_log_group ? logs(s.api_log_group) : null)
  add('Processing', 'API access log', s.access_log_group ? logs(s.access_log_group) : null)
  add('Processing', 'Dead-letter queue', s.dlq_url ? `${con}/sqs/v3/home?region=${r}#/queues/${encodeURIComponent(s.dlq_url)}` : null)
  add('Website', `S3 bucket ${s.site_bucket}`, s.site_bucket ? `https://s3.console.aws.amazon.com/s3/buckets/${s.site_bucket}?region=${r}` : null)
  add('Website', 'CloudFront distributions', 'https://us-east-1.console.aws.amazon.com/cloudfront/v4/home#/distributions')
  add('Email', `SES identity ${s.ses_identity}`, s.ses_identity ? `${con}/ses/home?region=${r}#/identities/${encodeURIComponent(s.ses_identity)}` : null)
  return out
}

function Labeling({ climbs, handle }: { climbs: Climb[]; handle: string }) {
  const [all, setAll] = useState(false)
  const ready = climbs.filter((c) => c.status === 'READY').sort((a, b) => (a.date || '').localeCompare(b.date || ''))
  const done = ready.filter((c) => c.labels?.reviewed)
  const started = ready.filter((c) => !c.labels?.reviewed && (c.labels?.terrain.length || 0) > 0)
  const todo = ready.filter((c) => !c.labels?.reviewed)
  const shown = all ? todo : todo.slice(0, 10)
  const pct = (n: number) => `${ready.length ? (n / ready.length) * 100 : 0}%`
  return (
    <>
      <h3>Terrain labeling</h3>
      <p className="muted small">Your marks are the ground truth for the terrain detector and the trail-only fitness trend.
        {` ${done.length} of ${ready.length} climbs done, ${started.length} in progress.`}</p>
      <div className="timebar" role="img" aria-label={`${done.length} done, ${started.length} in progress, ${todo.length - started.length} not started`}>
        <span style={{ width: pct(done.length), background: 'var(--good)' }} />
        <span style={{ width: pct(started.length), background: 'var(--amber)' }} />
      </div>
      {todo.length > 0 ? (
        <ul className="plain todo">
          {shown.map((c) => (
            <li key={c.id}>
              <Link to={`/u/${handle}/climbs/${c.id}#terrain`}>{c.label}</Link>
              <span className="muted small"> · {fmtDate(c.date)}
                {c.labels?.terrain.length ? ` · ${c.labels.terrain.length} mark${c.labels.terrain.length === 1 ? '' : 's'}, not done` : ' · not started'}</span>
            </li>
          ))}
          {todo.length > shown.length && (
            <li><button type="button" className="link" onClick={() => setAll(true)}>Show all {todo.length}</button></li>
          )}
        </ul>
      ) : <p className="ok">Every climb is marked.</p>}
    </>
  )
}

/** Where re-analysis stands across every account: climbs on the current analyzer build, and the outdated rest. */
function Reanalysis({ ra, version, running }: { ra: ReanalysisCounts; version: string; running: boolean }) {
  // Every analyzed or failed climb is in exactly one of these, so the bar adds up.
  const total = ra.current + ra.queued + ra.failed + ra.stalled + ra.waiting
  const pct = (n: number) => `${total ? (n / total) * 100 : 0}%`
  const build = ra.build.split('+')[1] || ra.build
  const parts = [
    ra.queued ? `${ra.queued} queued` : '',
    ra.failed ? `${ra.failed} couldn't be re-analyzed and keep${ra.failed === 1 ? 's its' : ' their'} results (the processor log says why)` : '',
    ra.stalled ? `${ra.stalled} stalled (queued over 15 minutes ago and not done; see the dead-letter queue)` : '',
    ra.waiting ? `${ra.waiting} outdated and not queued` : '',
  ].filter(Boolean)
  return (
    <>
      <div className="timebar" role="img" aria-label={`${total - ra.outdated} of ${total} climbs on the current build, ${ra.queued} queued`}>
        <span style={{ width: pct(ra.current), background: 'var(--good)' }} />
        <span style={{ width: pct(ra.queued), background: 'var(--amber)' }} />
      </div>
      <p className="small" aria-live="polite">
        {`${ra.outdated === 0 ? `Every analyzed climb (${total}) is` : `${total - ra.outdated} of ${total} climbs are`} on the current build, ${version} (${build}).`}
        {parts.length > 0 && ` Re-analysis: ${parts.join('; ')}.`}
        {ra.processing > 0 && ` ${ra.processing} upload${ra.processing === 1 ? '' : 's'} or single re-analys${ra.processing === 1 ? 'is' : 'es'} in progress.`}
        {ra.last_queued_at && ` Last queued ${new Date(ra.last_queued_at).toLocaleString()}.`}
        {running && ' Updating as it goes…'}
      </p>
    </>
  )
}

export function SysopPage() {
  const { me } = useMe()
  const myHandle = me?.profile?.handle
  const [overview, setOverview] = useState<SysopOverview | null>(null)
  const [users, setUsers] = useState<SysopUser[] | null>(null)
  const [climbs, setClimbs] = useState<Climb[] | null>(null)
  const [err, setErr] = useState<string | null>(null)
  const [forbidden, setForbidden] = useState(false)
  const [msg, setMsg] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const load = useCallback(() => {
    Promise.all([api.sysopOverview(), api.sysopUsers(), api.listClimbs()])
      .then(([o, u, c]) => { setOverview(o); setUsers(u.users); setClimbs(c.climbs); setErr(null) })
      .catch((e) => {
        if (e instanceof ApiError && e.status === 403) setForbidden(true)
        else setErr(e instanceof Error ? e.message : String(e))
      })
  }, [])
  useEffect(load, [load])

  // While a re-analysis runs, follow it: the counts come from every account's climbs.
  const ra = overview?.reanalysis
  const running = !!ra && (ra.queued > 0 || ra.processing > 0)
  const refresh = useCallback(() => {
    api.sysopOverview().then(setOverview).catch(() => undefined)
  }, [])
  useEffect(() => {
    if (!running) return
    const t = window.setInterval(refresh, 4000)
    return () => window.clearInterval(t)
  }, [running, refresh])

  const reanalyze = async (onlyOutdated: boolean) => {
    if (!ra) return
    const n = onlyOutdated ? ra.outdated : ra.current + ra.queued + ra.failed + ra.stalled + ra.waiting
    if (!window.confirm(`Re-analyze ${n} climb${n === 1 ? '' : 's'} across all accounts with ${overview?.analyzer_version}?`
      + ' They keep their current results until the new ones replace them.')) return
    setBusy(true)
    try {
      const r = await api.sysopReprocess(onlyOutdated)
      setMsg(r.queued == null ? 'Re-analysis started. The counts below update as it goes.'
        : `Re-analysis queued for ${r.queued} climb${r.queued === 1 ? '' : 's'}.`)
      window.setTimeout(refresh, 3000)   // the re-analysis function marks the climbs within a few seconds
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  if (forbidden) {
    return <main className="wrap"><h1>Sysop</h1><p className="muted">This page is for system operators.</p></main>
  }
  const s = overview?.system || {}
  const env = s.environment || 'dev'
  const cli = env === 'dev' ? 'research/climb-lab' : `research/climb-lab --env ${env}`
  const deployEnv = env === 'local' ? 'dev' : env   // operator scripts work on deployed environments only
  const st = overview?.climbs.by_status || {}
  const cap = overview?.users.max_accounts   // sign-up cap (maxUsers in environments.json), if any

  return (
    <main className="wrap sysop">
      <div className="pagehead">
        <div>
          <div className="eyebrow">System operator</div>
          <h1>Sysop <span className="pill alt">{env}</span></h1>
        </div>
      </div>
      {err && <div className="error" role="alert">{err}</div>}
      {msg && <div className="ok" role="status">{msg}</div>}
      {!overview && !err && <p className="muted">Loading…</p>}

      {overview && (
        <>
          <section className="panel" aria-labelledby="research-h">
            <h2 id="research-h">Research</h2>
            {climbs && myHandle && <Labeling climbs={climbs} handle={myHandle} />}
            <h3>Research workbench</h3>
            <p className="muted small">Run from the repository root. It signs in as you (browser) and works on your data in
              this environment; copies go to <code>research/data/{env}/</code>.</p>
            <ul className="plain cmds">
              <CopyLine cmd={`${cli} login`} note="sign in once (30-day session)" />
              <CopyLine cmd={`${cli} pull`} note="copy results, labels and GPX files" />
              <CopyLine cmd={`${cli} terrain`} note="terrain detector vs. your labels" />
              <CopyLine cmd={`${cli} fitness`} note="trail-only fitness trend" />
              <CopyLine cmd={`${cli} crosscheck --legs`} note="your tracks vs. published route figures" />
              <CopyLine cmd={`${cli} windows --out windows.csv`} note="the 10-minute table, for notebooks" />
              <CopyLine cmd={`${cli} status`} note="analysis and labels per climb" />
            </ul>
            <h3>In the app</h3>
            <ul className="plain">
              <li><Link to={myHandle ? `/u/${myHandle}/report` : '/'}>Season report</Link> <span className="muted small">· repeated routes, descents, drift</span></li>
              <li><Link to={myHandle ? `/u/${myHandle}` : '/'}>Climbs</Link> <span className="muted small">· upload, terrain status, re-analysis</span></li>
              <li><Link to="/people">People</Link> <span className="muted small">· public profiles on this site</span></li>
            </ul>
          </section>

          <section className="panel" aria-labelledby="system-h">
            <h2 id="system-h">System</h2>
            <div className="cards">
              <div className="card"><div className="k">Analyzer</div><div className="v">{overview.analyzer_version}</div>
                <div className="d">build {overview.analyzer_build.split('+')[1] || overview.analyzer_build} · analyzed: {Object.entries(overview.climbs.by_version).map(([v, n]) => `${v}: ${n}`).join(' · ') || 'no climbs yet'}</div></div>
              <div className="card"><div className="k">Accounts</div>
                <div className="v">{overview.users.accounts ?? '–'}{cap ? <span className="muted small"> of {cap}</span> : null}</div>
                <div className="d">{overview.users.with_climbs} with climbs
                  {cap ? ((overview.users.accounts ?? 0) >= cap ? ' · sign-up closed' : ' · sign-up open') : ''}</div></div>
              <div className="card"><div className="k">Climbs</div><div className="v">{overview.climbs.total}</div>
                <div className="d">{st.READY || 0} ready · {(st.PROCESSING || 0) + (st.UPLOADING || 0)} in progress · {st.FAILED || 0} failed</div></div>
              <div className="card"><div className="k">Terrain marked</div><div className="v">{overview.climbs.terrain_done}</div>
                <div className="d">done · {overview.climbs.terrain_marked} with marks</div></div>
              <div className="card"><div className="k">Dead-letter queue</div><div className="v">{overview.processing.dlq_messages ?? '–'}</div>
                <div className="d">processing jobs that failed three times</div></div>
            </div>
            <h3>Re-analysis</h3>
            <p className="muted small">Each deploy that changes the analyzer's code re-analyzes every outdated climb, in every
              account, by itself. Climbs keep their results until the new ones replace them, and a climb the new analyzer
              can't handle keeps its earlier results. Use the buttons for anything a deploy missed, or to redo every climb.</p>
            {ra && <Reanalysis ra={ra} version={overview.analyzer_version} running={running} />}
            <div className="row" style={{ marginTop: 10, alignItems: 'center' }}>
              <button type="button" onClick={() => void reanalyze(true)} disabled={busy || !ra?.outdated}>
                Re-analyze outdated climbs (all accounts)
              </button>
              <button type="button" onClick={() => void reanalyze(false)} disabled={busy || !overview.climbs.total}>
                Re-analyze every climb
              </button>
            </div>
          </section>

          <section className="panel" aria-labelledby="users-h">
            <h2 id="users-h">Accounts</h2>
            {users && (
              <div className="tablewrap">
                <table className="data">
                  <thead><tr><th className="l">Email</th><th className="l">Profile</th><th className="l">Status</th><th className="l">Created</th><th>Climbs</th>
                    <th>Failed</th><th>Terrain done</th><th className="l">Last upload</th></tr></thead>
                  <tbody>
                    {users.map((u) => (
                      <tr key={u.id}>
                        <td className="l">{u.email || <span className="muted">{u.id}</span>} {u.sysop && <span className="pill alt">sysop</span>}</td>
                        <td className="l">{u.handle
                          ? (u.public || u.handle === myHandle ? <Link to={`/u/${u.handle}`}>{u.handle}</Link> : <span>{u.handle} <span className="muted small">(private)</span></span>)
                          : <span className="muted small">not set up</span>}</td>
                        <td className="l">{u.status || '–'}{u.enabled ? '' : ' (disabled)'}</td>
                        <td className="l">{u.created ? fmtDate(u.created.slice(0, 10), true) : '–'}</td>
                        <td>{u.climbs}</td>
                        <td>{u.failed || '–'}</td>
                        <td>{u.terrain_done || '–'}</td>
                        <td className="l">{u.last_upload ? fmtDate(u.last_upload.slice(0, 10), true) : '–'}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>

          <section className="panel" aria-labelledby="admin-h">
            <h2 id="admin-h">Admin tools</h2>
            {env !== 'local' && (
              <>
                <p className="muted small">AWS console for this environment (account {s.account}, {s.region}). The links need your AWS
                  sign-in; they don't grant access on their own.</p>
                <div className="linkgroups">
                  {consoleLinks(s).map((g) => (
                    <div key={g.group}>
                      <h3>{g.group}</h3>
                      <ul className="plain">{g.links.map((l) => <li key={l.href}><Ext href={l.href}>{l.label}</Ext></li>)}</ul>
                    </div>
                  ))}
                </div>
              </>
            )}
            <h3>Operator scripts</h3>
            <p className="muted small">Run from the repository root. Deploys use the least-privilege climb-deployer profile; the
              import and sign-in key scripts need an admin profile.</p>
            <ul className="plain cmds">
              <CopyLine cmd={`app/scripts/release.sh ${deployEnv} --profile climb-deployer`}
                note="deploy, publish, wait for the re-analysis, check the site" />
              <CopyLine cmd={`app/scripts/deploy.sh ${deployEnv} --profile climb-deployer`} note="infrastructure and API" />
              <CopyLine cmd={`app/scripts/publish_web.sh ${deployEnv} --profile climb-deployer`} note="website" />
              <CopyLine cmd={`app/.venv/bin/python app/scripts/reanalysis_status.py ${deployEnv} --profile climb-deployer`}
                note="re-analysis progress (counts only)" />
              <CopyLine cmd={`app/.venv/bin/python app/scripts/import_gpx.py ${deployEnv} --profile default --email EMAIL FILES...`}
                note="load GPX files into an account" />
              <CopyLine cmd={`app/.venv/bin/python app/scripts/set_sign_in_keys.py ${deployEnv} --profile default google`}
                note="social sign-in keys" />
              <CopyLine cmd={`${cli} reprocess`} note="re-analyze your own outdated climbs" />
            </ul>
          </section>
        </>
      )}
    </main>
  )
}
