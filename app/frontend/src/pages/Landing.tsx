import { Link } from 'react-router-dom'

export function Landing() {
  return (
    <main className="landing">
      <div>
        <h1>See how your climbing fitness changes, one GPX at a time.</h1>
        <p className="lead">
          Upload the tracks from your watch or phone. Climb works out your real climbing speed, how your heart
          handled it, what your pack cost you, and whether you're getting fitter on the routes you repeat.
        </p>
        <div className="actions">
          <Link to="/signup" className="btn primary big">Create your account</Link>
          <Link to="/signin" className="btn big">Sign in</Link>
          <Link to="/people" className="btn big">See who's sharing</Link>
        </div>
      </div>
      <div className="panel">
        <ul className="features">
          <li><b>Per-climb detail:</b> moving vertical speed, stops and pauses, elevation and heart-rate profile, cardiac drift, daylight.</li>
          <li><b>Season report:</b> same-route comparisons, pack-load checks, descents and long-term trends.</li>
          <li><b>Your own address:</b> every account gets a profile at <code>/u/first-last-1234</code>.</li>
          <li><b>Private unless you share:</b> only you see your climbs until you make your profile public. Your age,
            weight and GPX files are never shown, and you can delete everything at any time.</li>
        </ul>
      </div>
    </main>
  )
}
