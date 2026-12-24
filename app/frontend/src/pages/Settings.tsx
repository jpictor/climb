import { useEffect, useMemo, useState } from 'react'
import { Link, useLocation } from 'react-router-dom'
import { api } from '../api'
import { useAuth } from '../auth'
import { ProfileFields } from '../components/ProfileFields'
import { useMe } from '../me'
import { draftProblem, profileInput, type ProfileDraft } from '../profile'
import type { Settings } from '../types'

function timeZones(current: string): string[] {
  const intl = Intl as unknown as { supportedValuesOf?: (k: string) => string[] }
  const all = intl.supportedValuesOf ? intl.supportedValuesOf('timeZone') : []
  return all.includes(current) ? all : [current, ...all]
}

export function SettingsPage() {
  const { signOut } = useAuth()
  const { me, reload } = useMe()
  const loc = useLocation()
  const [s, setS] = useState<Settings | null>(null)
  const [draft, setDraft] = useState<ProfileDraft | null>(null)
  const [msg, setMsg] = useState<string | null>(null)
  const [err, setErr] = useState<string | null>(null)
  const [saving, setSaving] = useState<'profile' | 'settings' | null>(null)
  const [confirm, setConfirm] = useState('')
  const [deleting, setDeleting] = useState(false)

  useEffect(() => {
    if (!me) return
    setS((cur) => cur ?? me.settings)
    const p = me.profile
    if (p) {
      setDraft((cur) => cur ?? {
        first_name: p.first_name, last_name: p.last_name, birth_year: p.birth_year, birth_month: p.birth_month,
        weight_lb: '', public: p.public,
      })
    }
  }, [me])
  useEffect(() => {
    if (loc.hash === '#profile') document.getElementById('profile')?.scrollIntoView({ block: 'start' })
  }, [loc.hash, draft])
  const zones = useMemo(() => (s ? timeZones(s.tz) : []), [s])

  const saveProfile = async () => {
    if (!draft) return
    const problem = draftProblem(draft, false)
    if (problem) {
      setErr(problem)
      return
    }
    setSaving('profile'); setMsg(null); setErr(null)
    try {
      await api.updateProfile(profileInput(draft))
      await reload()
      setMsg(draft.public ? 'Saved. Your profile is public.' : 'Saved. Your profile is private.')
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(null)
    }
  }

  const saveSettings = async () => {
    if (!s) return
    setSaving('settings'); setMsg(null); setErr(null)
    try {
      const r = await api.putSettings(s)
      setS(r.settings)
      await reload()
      setMsg(r.reprocessing ? `Saved. Re-analyzing ${r.reprocessing} climbs for the new time zone.` : 'Saved.')
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setSaving(null)
    }
  }

  const deleteAll = async () => {
    setDeleting(true); setErr(null)
    try {
      const r = await api.deleteAllData()
      setMsg(`Deleted ${r.deleted_climbs} climbs, your profile and your settings.`)
      setConfirm('')
      window.setTimeout(() => void signOut(), 1500)
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e))
    } finally {
      setDeleting(false)
    }
  }

  const p = me?.profile
  return (
    <main className="wrap">
      <div className="pagehead"><div><div className="eyebrow">Account</div><h1>Settings</h1></div></div>
      {err && <div className="error" role="alert">{err}</div>}
      {msg && <div className="ok" role="status">{msg}</div>}
      {p && draft && (
        <section className="panel auth-like" id="profile" aria-labelledby="profile-h">
          <h2 id="profile-h">Profile</h2>
          <p className="muted small">Age {p.age}. Your address was set when you signed up and doesn't change:{' '}
            <Link to={`/u/${p.handle}`}>/u/{p.handle}</Link>.</p>
          <form className="stack" onSubmit={(e) => { e.preventDefault(); void saveProfile() }}>
            <ProfileFields draft={draft} onChange={(patch) => setDraft({ ...draft, ...patch })} weight={false} idPrefix="st" />
            <div><button type="submit" className="primary" disabled={saving === 'profile'}>{saving === 'profile' ? 'Saving…' : 'Save profile'}</button></div>
          </form>
        </section>
      )}
      {s && (
        <section className="panel">
          <h2>Numbers</h2>
          <p className="muted small">Body weight scales load-adjusted numbers, resting heart rate sets net economy,
            and the time zone sets local times and dates. Weight and resting HR apply to every climb instantly.
            None of them is shown on your profile.</p>
          <form className="row" onSubmit={(e) => { e.preventDefault(); void saveSettings() }}>
            <label className="field">Body weight (lb)
              <input type="number" min={60} max={450} step={1} value={s.body_weight_lb}
                onChange={(e) => setS({ ...s, body_weight_lb: Number(e.target.value) })} required />
            </label>
            <label className="field">Resting heart rate (bpm)
              <input type="number" min={30} max={110} step={1} value={s.rest_hr}
                onChange={(e) => setS({ ...s, rest_hr: Number(e.target.value) })} required />
            </label>
            <label className="field">Time zone
              <select value={s.tz} onChange={(e) => setS({ ...s, tz: e.target.value })}>
                {zones.map((z) => <option key={z} value={z}>{z.replace(/_/g, ' ')}</option>)}
              </select>
            </label>
            <button type="submit" className="primary" disabled={saving === 'settings'}>{saving === 'settings' ? 'Saving…' : 'Save'}</button>
          </form>
        </section>
      )}
      <section className="panel">
        <h2>Delete my data</h2>
        <p className="muted small">Removes every GPX file, every analysis result, your profile and your settings. This
          can't be undone. Type <b>DELETE</b> to confirm.</p>
        <div className="row">
          <label className="field">Confirmation
            <input type="text" value={confirm} onChange={(e) => setConfirm(e.target.value)} aria-label="Type DELETE to confirm" />
          </label>
          <button type="button" className="danger" disabled={confirm !== 'DELETE' || deleting} onClick={() => void deleteAll()}>
            {deleting ? 'Deleting…' : 'Delete everything'}
          </button>
        </div>
      </section>
    </main>
  )
}
