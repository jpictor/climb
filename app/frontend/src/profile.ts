// Profile helpers shared by sign-up, "Finish your profile" and Settings.

import type { ProfileInput } from './types'

/** Matches MIN_AGE in app/backend/climb_api/service.py. */
export const MIN_AGE = 13
export const MIN_WEIGHT_LB = 60
export const MAX_WEIGHT_LB = 450

export const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September',
  'October', 'November', 'December']

/** Birth years a person old enough to sign up could have, newest first. */
export function birthYears(now = new Date()): number[] {
  const out: number[] = []
  for (let y = now.getFullYear() - MIN_AGE; y >= 1920; y--) out.push(y)
  return out
}

/** Whole years from a birth month (1-12) and year; mirrors age_of() in service.py. */
export function ageOf(year: number, month: number, now = new Date()): number {
  return now.getFullYear() - year - (now.getMonth() + 1 < month ? 1 : 0)
}

/** 'José' -> 'jose', like _slug() in service.py: ASCII letters and digits, other runs become one hyphen. */
function slug(text: string): string {
  return text.normalize('NFKD').replace(/[^\x00-\x7f]/g, '').toLowerCase()
    .replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 20).replace(/-+$/, '')
}

/** The address a profile will get, minus the number picked when it's created: 'jay-painter'. */
export function handleBase(first: string, last: string): string {
  return [slug(first), slug(last)].filter(Boolean).join('-') || 'climber'
}

/** Sign-up's answers while they're being typed (selects and number inputs start empty). */
export interface ProfileDraft {
  first_name: string
  last_name: string
  birth_year: number | ''
  birth_month: number | ''
  weight_lb: number | ''
  public: boolean
}

export const EMPTY_DRAFT: ProfileDraft = {
  first_name: '', last_name: '', birth_year: '', birth_month: '', weight_lb: '', public: false,
}

/** What's missing or out of range, in the order the fields appear; null when the draft is complete. */
export function draftProblem(d: ProfileDraft, needWeight = true): string | null {
  if (!d.first_name.trim() || !d.last_name.trim()) return 'Enter your first and last name.'
  if (d.birth_month === '' || d.birth_year === '') return 'Choose the month and year you were born.'
  if (ageOf(d.birth_year, d.birth_month) < MIN_AGE) return `Climb is for people ${MIN_AGE} and older.`
  if (needWeight && (d.weight_lb === '' || d.weight_lb < MIN_WEIGHT_LB || d.weight_lb > MAX_WEIGHT_LB)) {
    return `Enter your weight in pounds (${MIN_WEIGHT_LB}–${MAX_WEIGHT_LB}).`
  }
  return null
}

export function profileInput(d: ProfileDraft): ProfileInput {
  return {
    first_name: d.first_name.trim(), last_name: d.last_name.trim(),
    birth_year: Number(d.birth_year), birth_month: Number(d.birth_month), public: d.public,
  }
}

// Sign-up's answers are kept here from the moment the account is created until its profile exists:
// the email code can be entered later, on another visit, after signing in.
const PENDING_KEY = 'climb.pendingProfile'
const PENDING_DAYS = 7

interface Pending extends ProfileDraft {
  email: string
  saved_at: number
}

export function savePending(email: string, d: ProfileDraft) {
  const p: Pending = { ...d, email: email.trim().toLowerCase(), saved_at: Date.now() }
  localStorage.setItem(PENDING_KEY, JSON.stringify(p))
}

/** The pending answers for this email (any email if none given), or null. */
export function loadPending(email?: string | null): ProfileDraft | null {
  try {
    const p = JSON.parse(localStorage.getItem(PENDING_KEY) || 'null') as Pending | null
    if (!p || Date.now() - p.saved_at > PENDING_DAYS * 864e5) return null
    if (email && p.email !== email.trim().toLowerCase()) return null
    const { first_name, last_name, birth_year, birth_month, weight_lb } = p
    return { first_name, last_name, birth_year, birth_month, weight_lb, public: !!p.public }
  } catch {
    return null
  }
}

export const clearPending = () => localStorage.removeItem(PENDING_KEY)

/** The browser's time zone, sent with a new profile so local times are right from the first upload. */
export const browserTz = () => Intl.DateTimeFormat().resolvedOptions().timeZone || undefined
