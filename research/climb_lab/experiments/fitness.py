"""
Engine fitness on trail: heart rate for the same climbing work over the season.

Uses 10-minute windows on trail (by your labels) with heart rate, at least
400 ft/h, and not mostly a filled-in pause. The work is load-adjusted VAM
(VAM x (body + pack) / body) and load-adjusted horizontal speed, with
elevation and moving hours already climbed as controls.

  pooled       HR ~ work + month             all trail windows
  same route   HR ~ work + route + month     only change within a repeated route counts
  per climb    each climb's mean HR offset from a no-trend model, trended by date

Errors are clustered by climb (windows from one day aren't independent).
Negative bpm/month means a lower heart rate for the same work: fitter. Divided
by the VAM slope, it becomes ft/h gained per month at the same heart rate.
"""

from collections import Counter, defaultdict
from datetime import date

from climb_core import report

from .. import dataset, features, stats
from . import terrain as terrain_exp

MIN_VAM = 400
MIN_WINDOWS, MIN_CLIMBS = 40, 4


def _day(w):
    return date.fromisoformat(w["date"])


def run(env, use_detector=False, threshold=0.75):
    climbs = dataset.load(env)
    W = features.windows(climbs)
    if use_detector:
        # Climbs you haven't finished marking: call a window trail unless the detector flags it.
        ratio, _, _ = terrain_exp.ratios(W, from_labels=sum(1 for w in W if w["terrain"] == "trail") >= terrain_exp.MIN_TRAIL)
        for w, r in zip(W, ratio):
            if not w["reviewed"] and w["terrain"] is None and r is not None:
                w["terrain"] = "trail" if r >= threshold else "detected-technical"
    rows = [w for w in W if w["terrain"] == "trail" and w["hr"] is not None and not w["filled"] and w["vam"] >= MIN_VAM]
    n_climbs = len({w["climb"] for w in rows})
    source = "labels" + (" + detector for unmarked climbs" if use_detector else "")
    if len(rows) < MIN_WINDOWS or n_climbs < MIN_CLIMBS:
        print(f"Not enough trail with heart rate yet ({len(rows)} windows from {n_climbs} climbs, from {source}; "
              f"need {MIN_WINDOWS} from {MIN_CLIMBS}).")
        print("Mark terrain on more climbs and tick 'Done marking' (all-trail climbs too), then run pull."
              + ("" if use_detector else " Or try --detector."))
        return

    acts = [dict(c.detail, id=c.id) for c in climbs]
    report.group_routes(acts)
    route = {a["id"]: a.get("route_id") for a in acts}
    route_name = {a["id"]: a.get("route_name") for a in acts}
    d0 = min(_day(w) for w in rows)
    WORK = {
        "loadVAM/1000": lambda w: w["vam"] * w["load"] / 1000.0,
        "load*mph": lambda w: w["mph"] * w["load"],
        "ele/1000": lambda w: w["mid"] / 1000.0,
        "hours_in": lambda w: w["hours_in"],
    }
    month = {"month": lambda w: (_day(w) - d0).days / 30.44}
    hr = lambda w: w["hr"]  # noqa: E731
    by_climb = lambda w: w["climb"]  # noqa: E731

    print(f"Trail windows: {len(rows)} from {n_climbs} climbs ({source}), {d0} to {max(_day(w) for w in rows)}\n")
    pooled, sd, n, g = stats.ols(rows, hr, {**WORK, **month}, cluster=by_climb)
    vam_slope = pooled["loadVAM/1000"][0]
    print(f"HR rises {vam_slope:.1f} bpm per 1,000 ft/h of load-adjusted VAM (residual SD {sd:.1f} bpm).")
    print(f"{'model':12s} {'bpm/month':>18s} {'ft/h per month at same HR':>27s}   data")

    def show(label, coef, data):
        b, _, se = coef
        print(f"{label:12s} {b:+8.2f} ± {se:4.2f}     {-b / vam_slope * 1000:+8.0f} ± {se / abs(vam_slope) * 1000:4.0f}      {data}")

    show("pooled", pooled["month"], f"{n} windows, {g} climbs")
    counts = Counter(route[c] for c in {w["climb"] for w in rows})
    repeat = [w for w in rows if counts[route[w["climb"]]] >= 2]
    if len({route[w["climb"]] for w in repeat}) >= 1 and len({w["climb"] for w in repeat}) >= 3:
        within, _, n2, g2 = stats.ols(repeat, hr, {**WORK, **month}, cluster=by_climb,
                                      fixed_effects=lambda w: route[w["climb"]])
        show("same route", within["month"], f"{n2} windows, {g2} climbs on {len({route[w['climb']] for w in repeat})} routes")
    else:
        print("same route   (needs a route with at least two labeled climbs)")

    base, *_ = stats.ols(rows, hr, WORK)
    beta = [base["const"][0]] + [base[k][0] for k in WORK]
    resid = defaultdict(list)
    for w in rows:
        pred = beta[0] + sum(b * f(w) for b, f in zip(beta[1:], WORK.values()))
        resid[w["climb"]].append(w["hr"] - pred)
    by_id = {c.id: c for c in climbs}
    order = sorted(resid, key=lambda c: by_id[c].date)
    offs = [sum(resid[c]) / len(resid[c]) for c in order]
    slope, se = stats.line([(by_id[c].day - d0).days / 30.44 for c in order], offs)
    if slope is not None:
        show("per climb", (slope, se, se), f"{len(order)} climbs, one point each")

    print("\nPer climb: mean HR on trail vs. what the season-wide model predicts for that work")
    for c, off in zip(order, offs):
        cl = by_id[c]
        print(f"  {cl.date}  {cl.name[:40]:40s} pack {cl.pack:3.0f}  windows {len(resid[c]):3d}  {off:+5.1f} bpm"
              f"  {route_name.get(c) or ''}")
    print("\nReading it: the same-route line is the fairest (same trail, same day-to-day conditions aside).")
    print("Pooled and per-climb mix routes, so heat, start time, footwear and effort can still move them.")
