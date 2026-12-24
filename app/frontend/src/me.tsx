// The signed-in account (GET /api/me): settings, profile and sysop membership, shared by every page.

import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { api } from './api'
import { useAuth } from './auth'
import type { Me } from './types'

interface MeState {
  /** Null while signed out or still loading. */
  me: Me | null
  /** Signed in and /api/me hasn't answered yet. */
  loading: boolean
  error: string | null
  reload: () => Promise<Me | null>
  setMe: (m: Me) => void
}

const MeContext = createContext<MeState | null>(null)

export function useMe(): MeState {
  const ctx = useContext(MeContext)
  if (!ctx) throw new Error('useMe outside MeProvider')
  return ctx
}

export function MeProvider({ children }: { children: ReactNode }) {
  const { signedIn } = useAuth()
  const [me, setMe] = useState<Me | null>(null)
  const [loading, setLoading] = useState(signedIn)
  const [error, setError] = useState<string | null>(null)
  const latest = useRef(0)

  const reload = useCallback(async () => {
    const n = ++latest.current
    try {
      const m = await api.me()
      // An older request that answers late (e.g. the one sent right after sign-in, before the profile
      // existed) mustn't overwrite a newer answer.
      if (n !== latest.current) return m
      setMe(m)
      setError(null)
      // Accounts from before sign-up asked for the time zone: store the browser's once. New accounts send
      // it with their profile (doing both at once could race and lose the weight).
      if (m.profile && !m.settings_saved) {
        const tz = Intl.DateTimeFormat().resolvedOptions().timeZone
        void api.putSettings({ tz: tz || m.settings.tz }).catch(() => undefined)
      }
      return m
    } catch (e) {
      if (n === latest.current) setError(e instanceof Error ? e.message : String(e))
      return null
    } finally {
      if (n === latest.current) setLoading(false)
    }
  }, [])

  useEffect(() => {
    if (!signedIn) {
      latest.current++   // drop answers still on the way
      setMe(null)
      setLoading(false)
      return
    }
    setLoading(true)
    void reload()
  }, [signedIn, reload])

  return <MeContext.Provider value={{ me, loading, error, reload, setMe }}>{children}</MeContext.Provider>
}
