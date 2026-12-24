"""
climb-lab: research CLI for the Climb app. Run it as research/climb-lab.

  login / logout / whoami     sign in to the app as you (browser, PKCE); tokens in ~/.config/climb-lab
  status                      your climbs in the app: analysis, analyzer version, terrain labels
  upload FILE...              upload GPX files (pack weight from names like *_40_lbs_Pack.gpx)
  reprocess [--all]           re-analyze climbs from earlier analyzer builds (or every climb)
  pull                        copy climbs, results, labels and GPX files to research/data/<env>/
  windows [--out FILE.csv]    the 10-minute window table the experiments use
  terrain [--threshold X]     movement-based technical-terrain detector vs. your labels
  fitness [--detector]        heart rate for the same climbing work on trail, over the season
  crosscheck [FILE...] [--legs]  your tracks vs. published route figures (research/references/routes.json)

--env picks the app: dev (default), prod, or local (app/backend/local_server.py).
"""

import argparse
import csv
import sys

from . import auth, config, dataset, features, sync
from .client import ApiError, Client


def cmd_login(a):
    data = auth.login(a.env, open_browser=not a.no_browser)
    print(f"Signed in to {a.env} as {data.get('email') or data.get('sub')}.")


def cmd_logout(a):
    print("Signed out." if auth.logout(a.env) else f"Not signed in to {a.env}.")


def cmd_whoami(a):
    if a.env == "local":
        print("local: no sign-in (local dev user)")
        return
    w = auth.whoami(a.env)
    if not w:
        print(f"Not signed in to {a.env}.")
        return
    me = Client(a.env).me()
    print(f"{a.env}: {w['email'] or '(no email)'}  user {me['user']['id']}  analyzer {me.get('analyzer_version')}")


def cmd_status(a):
    r = Client(a.env).list_climbs()
    current = r.get("analyzer_version")
    climbs = sorted(r["climbs"], key=lambda c: (c.get("date") or "", c.get("uploaded_at") or ""))
    print(f"{'date':10s}  {'climb':44s} {'pack':>4s}  {'status':10s} {'analyzer':8s}  terrain")
    def outdated(c):
        """From another analyzer build (the API says so since v5.2; before, compare the version)."""
        return c.get("outdated") if "outdated" in c else c["status"] == "READY" and c.get("analyzer_version") != current

    for c in climbs:
        lab = c.get("labels") or {}
        n = len(lab.get("terrain") or [])
        terrain = ("done, " if lab.get("reviewed") else "") + (f"{n} marks" if n else ("all trail" if lab.get("reviewed") else "–"))
        ver = c.get("analyzer_version") or "–"
        print(f"{c.get('date') or '–':10s}  {c['label'][:44]:44s} {c['pack_weight']:4.0f}  {c['status']:10s} "
              f"{ver + ('*' if outdated(c) else ''):8s}  {terrain}")
    old = sum(1 for c in climbs if outdated(c))
    print(f"\n{len(climbs)} climbs; analyzer {r.get('analyzer_build') or current}"
          + (f"; {old} from an earlier build (*): deploys re-analyze them, or run reprocess" if old else ""))


def cmd_upload(a):
    sync.upload(a.env, a.files, force=a.force, wait=not a.no_wait)


def cmd_reprocess(a):
    r = Client(a.env).reprocess_all(only_outdated=not a.all)
    print(f"Queued {r['queued']} climbs for analyzer {r['analyzer_version']}.")


def cmd_pull(a):
    sync.pull(a.env)


def cmd_windows(a):
    W = features.windows(dataset.load(a.env))
    cols = ["date", "name", "climb", "t0", "t1", "e0", "e1", "mid", "vam", "mph", "grade", "winding", "hr",
            "moving_min", "elapsed_min", "hours_in", "filled", "pack", "body", "load", "start_h", "terrain",
            "terrain_share", "reviewed", "effort", "footwear"]
    out = open(a.out, "w", newline="") if a.out else sys.stdout
    try:
        wr = csv.DictWriter(out, fieldnames=cols, extrasaction="ignore")
        wr.writeheader()
        for w in W:
            wr.writerow({k: (round(v, 4) if isinstance(v, float) else v) for k, v in w.items()})
    finally:
        if a.out:
            out.close()
            print(f"{len(W)} windows -> {a.out}")


def cmd_terrain(a):
    from .experiments import terrain
    terrain.run(a.env, threshold=a.threshold)


def cmd_fitness(a):
    from .experiments import fitness
    fitness.run(a.env, use_detector=a.detector, threshold=a.threshold)


def cmd_crosscheck(a):
    from .experiments import crosscheck
    crosscheck.run(a.env, files=a.files, legs=a.legs)


def main(argv=None):
    intro, _, rest = __doc__.strip().partition("\n\n")
    p = argparse.ArgumentParser(prog="climb-lab", description=intro, epilog=rest,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--env", default=config.DEFAULT_ENV, choices=sorted(config.ENVIRONMENTS),
                   help="which app to use (default: %(default)s, or $CLIMB_LAB_ENV)")
    sub = p.add_subparsers(dest="cmd", required=True, metavar="command")
    s = sub.add_parser("login", help="sign in through the browser")
    s.add_argument("--no-browser", action="store_true", help="print the sign-in link instead of opening it")
    s.set_defaults(fn=cmd_login)
    sub.add_parser("logout", help="revoke and forget the session").set_defaults(fn=cmd_logout)
    sub.add_parser("whoami", help="who you're signed in as").set_defaults(fn=cmd_whoami)
    sub.add_parser("status", help="your climbs in the app").set_defaults(fn=cmd_status)
    s = sub.add_parser("upload", help="upload GPX files")
    s.add_argument("files", nargs="+")
    s.add_argument("--force", action="store_true", help="upload even if a climb with that file name exists")
    s.add_argument("--no-wait", action="store_true", help="don't wait for the analysis")
    s.set_defaults(fn=cmd_upload)
    s = sub.add_parser("reprocess", help="re-analyze climbs")
    s.add_argument("--all", action="store_true", help="every climb, not just older analyzer versions")
    s.set_defaults(fn=cmd_reprocess)
    sub.add_parser("pull", help="copy your data to research/data/<env>").set_defaults(fn=cmd_pull)
    s = sub.add_parser("windows", help="export the 10-minute window table as CSV")
    s.add_argument("--out", help="CSV file (default: stdout)")
    s.set_defaults(fn=cmd_windows)
    for name, fn, helptext in (("terrain", cmd_terrain, "terrain detector vs. your labels"),
                               ("fitness", cmd_fitness, "trail-only fitness trend")):
        s = sub.add_parser(name, help=helptext)
        s.add_argument("--threshold", type=float, default=0.75, help="detector: fraction of trail speed (default 0.75)")
        if name == "fitness":
            s.add_argument("--detector", action="store_true", help="use the detector for climbs you haven't finished marking")
        s.set_defaults(fn=fn)
    s = sub.add_parser("crosscheck", help="your tracks vs. published route figures")
    s.add_argument("files", nargs="*", metavar="FILE", help="GPX files (default: your climbs from pull)")
    s.add_argument("--legs", action="store_true", help="also split each track at the route's landmarks")
    s.set_defaults(fn=cmd_crosscheck)
    a = p.parse_args(argv)
    try:
        a.fn(a)
    except (auth.AuthError, ApiError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
