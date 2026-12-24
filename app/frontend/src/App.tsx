import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { Link, NavLink, Navigate, Route, Routes, useLocation, useNavigate } from 'react-router-dom'
import { useAuth } from './auth'
import { ErrorBoundary } from './components/ErrorBoundary'
import { useMe } from './me'
import { SysopPage } from './pages/Sysop'
import { Landing } from './pages/Landing'
import { AuthCallback } from './pages/AuthCallback'
import { ProfilePage } from './pages/Profile'
import { ClimbPage } from './pages/ClimbDetail'
import { ReportPage } from './pages/Report'
import { SettingsPage } from './pages/Settings'
import { Privacy } from './pages/Privacy'
import { PeoplePage } from './pages/People'
import { SignInPage } from './pages/SignIn'
import { SignUpPage } from './pages/SignUp'
import { ForgotPage } from './pages/Forgot'
import { FinishProfilePage } from './pages/FinishProfile'

function Logo() {
  return (
    <svg viewBox="0 0 64 64" aria-hidden="true">
      <defs>
        <linearGradient id="logo-g" x1="0" x2="1">
          <stop offset="0" stopColor="#5bd1ff" />
          <stop offset="1" stopColor="#9b7bff" />
        </linearGradient>
      </defs>
      <path d="M8 50 L24 22 L32 34 L40 16 L56 50 Z" fill="none" stroke="url(#logo-g)" strokeWidth="5" strokeLinejoin="round" />
    </svg>
  )
}

function TopBar() {
  const { signedIn, user, signOut } = useAuth()
  const { me } = useMe()
  const navigate = useNavigate()
  const handle = me?.profile?.handle
  const navRef = useRef<HTMLElement>(null)
  const [navEdges, setNavEdges] = useState({ left: false, right: false })
  const updateNavEdges = useCallback(() => {
    const nav = navRef.current
    if (!nav) return
    const max = nav.scrollWidth - nav.clientWidth
    setNavEdges({ left: nav.scrollLeft > 2, right: max - nav.scrollLeft > 2 })
  }, [])
  useEffect(() => {
    const nav = navRef.current
    if (!nav) return
    updateNavEdges()
    const observer = new ResizeObserver(updateNavEdges)
    observer.observe(nav)
    for (const child of nav.children) observer.observe(child)
    window.addEventListener('resize', updateNavEdges)
    return () => {
      observer.disconnect()
      window.removeEventListener('resize', updateNavEdges)
    }
  }, [handle, me?.sysop, signedIn, updateNavEdges])
  const name = me?.profile?.name || [user?.firstName, user?.lastName].filter(Boolean).join(' ') || user?.email
  return (
    <header className="topbar">
      <Link to="/" className="brand" aria-label="Climb home">
        <Logo />
        <span>Climb</span>
      </Link>
      <div className={`navscroll${navEdges.left ? ' has-left' : ''}${navEdges.right ? ' has-right' : ''}`}>
        <nav ref={navRef} className="nav" aria-label="Main" onScroll={updateNavEdges}>
          {handle && (
            <>
              <NavLink to={`/u/${handle}`} end>My climbs</NavLink>
              <NavLink to={`/u/${handle}/report`}>Season report</NavLink>
            </>
          )}
          <NavLink to="/people">People</NavLink>
          {signedIn && handle && <NavLink to="/settings">Settings</NavLink>}
          {me?.sysop && <NavLink to="/sysop">Sysop</NavLink>}
        </nav>
      </div>
      <div className="spacer" />
      {signedIn ? (
        <>
          {name && <span className="who">{name}</span>}
          <button type="button" onClick={() => { void signOut().then(() => navigate('/', { replace: true })) }}>Sign out</button>
        </>
      ) : (
        <>
          <Link to="/signin" className="btn">Sign in</Link>
          <Link to="/signup" className="btn primary">Create account</Link>
        </>
      )}
    </header>
  )
}

function RequireAuth({ children }: { children: ReactNode }) {
  const { signedIn, ready } = useAuth()
  const loc = useLocation()
  if (!ready) return <div className="wrap muted">Loading…</div>
  if (!signedIn) return <Navigate to="/signin" replace state={{ returnTo: loc.pathname + loc.hash }} />
  return <>{children}</>
}

/** "/": the landing page when signed out, your own profile when signed in. */
function Home() {
  const { signedIn } = useAuth()
  const { me, loading, error } = useMe()
  if (!signedIn) return <Landing />
  if (error && !me) return <main className="wrap"><div className="error" role="alert">{error}</div></main>
  if (loading || !me) return <main className="wrap muted">Loading…</main>
  return <Navigate to={me.profile ? `/u/${me.profile.handle}` : '/welcome'} replace />
}

// Pages a signed-in account without a profile can still open; everything else asks for the profile first.
const OPEN_WITHOUT_PROFILE = ['/welcome', '/signup', '/signin', '/forgot', '/privacy', '/auth/callback']

function ProfileGate({ children }: { children: ReactNode }) {
  const { signedIn } = useAuth()
  const { me } = useMe()
  const loc = useLocation()
  if (signedIn && me && !me.profile && !OPEN_WITHOUT_PROFILE.some((p) => loc.pathname.startsWith(p))) {
    return <Navigate to="/welcome" replace />
  }
  return <>{children}</>
}

/** A page that fails to render shows a message under the top bar; going to another page starts fresh. */
function PageBoundary({ children }: { children: ReactNode }) {
  const loc = useLocation()
  return <ErrorBoundary key={loc.pathname}>{children}</ErrorBoundary>
}

/** Keep native hash navigation clear of the measured sticky header, including targets mounted after data loads. */
function HashNavigation() {
  const { pathname, search, hash, key } = useLocation()

  useLayoutEffect(() => {
    const header = document.querySelector<HTMLElement>('.topbar')
    if (!header) return
    const update = () => {
      document.documentElement.style.setProperty('--sticky-header-height', `${Math.ceil(header.getBoundingClientRect().height)}px`)
    }
    update()
    const observer = new ResizeObserver(update)
    observer.observe(header)
    return () => observer.disconnect()
  }, [])

  useEffect(() => {
    if (!hash) return
    let stopped = false
    let observer: MutationObserver | null = null
    const timers: number[] = []
    const frames: number[] = []
    const id = (() => {
      try { return decodeURIComponent(hash.slice(1)) } catch { return hash.slice(1) }
    })()
    const reveal = () => {
      if (stopped || window.location.hash !== hash) return false
      const target = document.getElementById(id)
      if (!target) return false
      document.body.classList.add('hash-target-active')
      const frame = window.requestAnimationFrame(() => {
        frames.push(window.requestAnimationFrame(() => target.scrollIntoView({ block: 'start' })))
      })
      frames.push(frame)
      return true
    }
    const settle = () => {
      reveal()
      for (const delay of [100, 500, 1500]) timers.push(window.setTimeout(reveal, delay))
    }
    if (reveal()) settle()
    else {
      observer = new MutationObserver(() => {
        if (!reveal()) return
        observer?.disconnect()
        observer = null
        settle()
      })
      observer.observe(document.body, { childList: true, subtree: true })
    }
    return () => {
      stopped = true
      document.body.classList.remove('hash-target-active')
      observer?.disconnect()
      timers.forEach(window.clearTimeout)
      frames.forEach(window.cancelAnimationFrame)
    }
  }, [pathname, search, hash, key])

  return null
}

export function App() {
  return (
    <>
      <TopBar />
      <HashNavigation />
      <PageBoundary>
        <ProfileGate>
          <Routes>
            <Route path="/" element={<Home />} />
            <Route path="/signin" element={<SignInPage />} />
            <Route path="/signup" element={<SignUpPage />} />
            <Route path="/forgot" element={<ForgotPage />} />
            <Route path="/welcome" element={<RequireAuth><FinishProfilePage /></RequireAuth>} />
            <Route path="/auth/callback" element={<AuthCallback />} />
            <Route path="/privacy" element={<Privacy />} />
            <Route path="/people" element={<PeoplePage />} />
            <Route path="/u/:handle" element={<ProfilePage />} />
            <Route path="/u/:handle/climbs/:id" element={<ClimbPage />} />
            <Route path="/u/:handle/report" element={<ReportPage />} />
            <Route path="/settings" element={<RequireAuth><SettingsPage /></RequireAuth>} />
            <Route path="/sysop" element={<RequireAuth><SysopPage /></RequireAuth>} />
            <Route path="*" element={<Navigate to="/" replace />} />
          </Routes>
        </ProfileGate>
      </PageBoundary>
      <footer className="footer">
        Climb by Pictor Labs · <Link to="/people">People</Link> · <Link to="/privacy">Privacy &amp; data deletion</Link>
      </footer>
    </>
  )
}
