// Plain-language privacy notice and data deletion instructions.
// DRAFT: review before launch. Facebook and Google require a privacy policy URL,
// and Facebook also requires data deletion instructions, for sign-in to go live.

export function Privacy() {
  return (
    <main className="wrap prose">
      <div className="pagehead"><div><div className="eyebrow">Pictor Labs</div><h1>Privacy and data deletion</h1></div></div>

      <h2>What Climb stores</h2>
      <ul>
        <li><b>Your account.</b> Your email address and password are kept by Amazon Cognito, Climb's sign-in service. Your
          password goes straight from your browser to Cognito; Climb's own servers never receive it. When you sign in with
          Google, Facebook, Apple or Amazon, we receive a unique account ID and, if the provider shares it, your name and
          email address.</li>
        <li><b>Your profile:</b> your first and last name, the month and year you were born (for your age), your profile's
          address (for example /u/jay-painter-1234), and whether your profile is public.</li>
        <li><b>Your GPX files.</b> These contain where you went, when, and any heart-rate data your device recorded.</li>
        <li><b>Results computed from them</b>, and the settings you enter (weight, resting heart rate, time zone).</li>
        <li><b>What you add to a climb:</b> base terrain, snow cover and snowshoe travel ranges you mark on the map,
          optional perceived effort, shoes or boots, and notes. Climb also stores ascent-moving aggregate shares and
          provenance calculated from those ranges. They're stored with the climb and deleted with it.</li>
        <li><b>Error reports and request logs.</b> When something breaks in your browser, Climb sends us the error message,
          the page it happened on (without names or IDs), the app's version and your browser's name and version. Our
          servers also log each request: the address asked for, the response and how long it took, without your IP
          address. Both are kept for 30 days and used only to find and fix problems.</li>
      </ul>

      <h2>Who can see it</h2>
      <p>Your profile is private when you sign up: only you can see your climbs and reports.</p>
      <p>If you make it public (at sign-up or in Settings), anyone with its address can see your name, your climbs with
        their maps, charts and stats, the exact base terrain you marked, aggregate snow-cover and snowshoe shares with
        their review/provenance status, optional perceived effort, shoes or boots, and your season report. Your profile
        is also listed on the People page. Exact snow-cover and snowshoe timestamp ranges are not shared or reconstructed
        on public pages. A map shows where each track starts and ends. Your age and birth date, your weight,
        resting heart rate and time-zone setting, your notes, your email address and your GPX files are never shown. Some
        stats, such as load-adjusted VAM, net economy and the Camp Muir estimates, are worked out from your weight and
        resting heart rate. You can
        make your profile private again at any time, and it stops being visible straight away.</p>

      <h2>Maps</h2>
      <p>Map tiles come from the U.S. Geological Survey (The National Map) and OpenTopoMap. To show a map, your browser
        asks those services for the tiles of the area on screen, so they see which map areas are viewed and your IP
        address. They don't receive your account, your GPX files or your track.</p>

      <h2>How it's used</h2>
      <p>Only to show you your climbs and reports, and to show what you've chosen to share. We don't sell or share your
        data. It's stored encrypted in Amazon Web Services in the United States.</p>

      <h2 id="deletion">Deleting your data</h2>
      <p>Sign in, open <b>Settings</b> and use <b>Delete my data</b>. That removes every GPX file, every result, your
        profile and your settings straight away. You can also delete single climbs from their page. If you can't sign in
        anymore, contact us and we'll delete your data for you.</p>

      <h2>Contact</h2>
      <p>Questions or deletion requests: privacy@pictorlabs.com</p>
    </main>
  )
}
