import { useEffect, useState, type FormEvent } from 'react'
import { Navigate, useNavigate } from 'react-router-dom'
import { api } from '../api'
import { useAuth } from '../auth'
import { AuthCard } from '../components/AuthParts'
import { ProfileFields } from '../components/ProfileFields'
import { useMe } from '../me'
import { EMPTY_DRAFT, browserTz, clearPending, draftProblem, loadPending, profileInput, type ProfileDraft } from '../profile'

/**
 * Signed in without a profile: an account from before profiles existed, a social sign-up, or a
 * sign-up whose code was entered on a later visit. Picks up the sign-up answers when they're saved.
 */
export function FinishProfilePage() {
  const { user } = useAuth()
  const { me, loading, reload } = useMe()
  const navigate = useNavigate()
  const [draft, setDraft] = useState<ProfileDraft | null>(null)
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  useEffect(() => {
    if (!me || draft) return
    setDraft(loadPending(user?.email) ?? {
      ...EMPTY_DRAFT, first_name: user?.firstName || '', last_name: user?.lastName || '',
      weight_lb: me.settings_saved ? me.settings.body_weight_lb : '',
    })
  }, [me, user, draft])

  if (me?.profile) return <Navigate to={`/u/${me.profile.handle}`} replace />
  if (loading || !me || !draft) return <main className="wrap muted">Loading…</main>

  const save = async (e: FormEvent) => {
    e.preventDefault()
    const problem = draftProblem(draft)
    if (problem) {
      setErr(problem)
      return
    }
    setBusy(true)
    setErr(null)
    try {
      const r = await api.createProfile({ ...profileInput(draft), weight_lb: Number(draft.weight_lb), tz: browserTz() })
      clearPending()
      await reload()
      navigate(`/u/${r.profile.handle}`, { replace: true })
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusy(false)
    }
  }

  return (
    <AuthCard title="Finish your profile"
      lead="One more step. Your climbs get their own address, and your age and weight go into your numbers.">
      <form onSubmit={(e) => void save(e)} noValidate>
        <ProfileFields draft={draft} onChange={(p) => setDraft({ ...draft, ...p })} address={null} idPrefix="fp" />
        {err && <div className="error" role="alert">{err}</div>}
        <button type="submit" className="primary" disabled={busy}>{busy ? 'Saving…' : 'Save and continue'}</button>
      </form>
    </AuthCard>
  )
}
