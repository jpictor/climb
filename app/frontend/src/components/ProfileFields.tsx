// Name, birth month and year, weight and visibility: sign-up, "Finish your profile" and Settings.

import type { ReactNode } from 'react'
import { MAX_WEIGHT_LB, MIN_WEIGHT_LB, MONTHS, birthYears, handleBase, type ProfileDraft } from '../profile'

export function ProfileFields({ draft, onChange, weight = true, address, idPrefix = 'pf', afterNames }: {
  draft: ProfileDraft
  onChange: (patch: Partial<ProfileDraft>) => void
  /** Ask for weight (sign-up). Settings edits it with the other numbers instead. */
  weight?: boolean
  /** The profile's address: the fixed one, or null to preview the one sign-up will pick. */
  address?: string | null
  idPrefix?: string
  /** Fields that go between the name and the rest (sign-up's email and password). */
  afterNames?: ReactNode
}) {
  const years = birthYears()
  const id = (k: string) => `${idPrefix}-${k}`
  const host = window.location.host
  return (
    <>
      <div className="two">
        <div className="field">
          <label htmlFor={id('first')}>First name</label>
          <input id={id('first')} type="text" autoComplete="given-name" maxLength={40} required value={draft.first_name}
            onChange={(e) => onChange({ first_name: e.target.value })} />
        </div>
        <div className="field">
          <label htmlFor={id('last')}>Last name</label>
          <input id={id('last')} type="text" autoComplete="family-name" maxLength={40} required value={draft.last_name}
            onChange={(e) => onChange({ last_name: e.target.value })} />
        </div>
      </div>
      {address !== undefined && (
        <div className="address">
          <span>Your profile's address</span>
          <code>{host}/u/{address ?? (draft.first_name.trim() || draft.last_name.trim()
            ? `${handleBase(draft.first_name, draft.last_name)}-1234` : 'first-last-1234')}</code>
          {address == null && <span className="hint">The number is picked when you finish, and the address stays the same after that.</span>}
        </div>
      )}
      {afterNames}
      <fieldset className="field">
        <legend>Born</legend>
        <div className="two">
          <select aria-label="Birth month" autoComplete="bday-month" required value={draft.birth_month}
            onChange={(e) => onChange({ birth_month: e.target.value ? Number(e.target.value) : '' })}>
            <option value="">Month</option>
            {MONTHS.map((m, i) => <option key={m} value={i + 1}>{m}</option>)}
          </select>
          <select aria-label="Birth year" autoComplete="bday-year" required value={draft.birth_year}
            onChange={(e) => onChange({ birth_year: e.target.value ? Number(e.target.value) : '' })}>
            <option value="">Year</option>
            {years.map((y) => <option key={y} value={y}>{y}</option>)}
          </select>
        </div>
        <span className="hint">For your age. It isn't shown on your profile.</span>
      </fieldset>
      {weight && (
        <div className="field">
          <label htmlFor={id('weight')}>Weight (lb)</label>
          <input id={id('weight')} type="number" inputMode="decimal" min={MIN_WEIGHT_LB} max={MAX_WEIGHT_LB} step={1}
            required value={draft.weight_lb} aria-describedby={id('weight-hint')}
            onChange={(e) => onChange({ weight_lb: e.target.value === '' ? '' : Number(e.target.value) })} />
          <span id={id('weight-hint')} className="hint">Scales pack-load numbers. It isn't shown on your profile, and
            you can change it in Settings.</span>
        </div>
      )}
      <label className="check public">
        <input type="checkbox" checked={draft.public} onChange={(e) => onChange({ public: e.target.checked })} />
        <span>
          <b>Make my profile public</b>
          <span className="hint">Anyone with the link can see your climbs, maps and stats, and you're listed on
            People. Your age, weight, resting heart rate, notes and GPX files stay private, though some stats (like
            load-adjusted VAM) are worked out from your weight. You can change this any time.</span>
        </span>
      </label>
    </>
  )
}
