"""
climb_core.report: turns per-climb analyzer results into the long-term report.

Used by the web API (GET /api/report) and by src/run_report.py.

- apply_settings() recomputes the metrics that depend on a user's settings
  (body weight, resting HR) and the climb's pack weight, so changing a setting
  never requires re-processing GPX files.
- Repeated routes are grouped so the report compares like with like: the same
  high point, and the shorter climb's path running on the other's trail
  (route_match), so a climb from a nearby trailhead joins its route. Climbs
  without a compact track fall back to the same trailhead, similar distance
  and similar gain.
- Repeated descents are grouped the same way, including descent-only
  recordings.
- A route's climbs are compared on the elevations they all cover (its
  section): first -> last change in load-adjusted net economy on that stretch,
  and descents by their rate on theirs.
- Headlamp (low-light) outings are kept but left out of first -> last changes.
- The conditioning block puts the season on fixed reference levels, in
  all-out Paradise -> Camp Muir minutes (conditioning.py).
- The season is a sliding window: the climbs from the WINDOW_DAYS days up to
  the latest one (season_window). Older climbs stay in the account but count
  nowhere in the report, including the conditioning block's all-out heart
  rate, route factor and slow-outlier median.
"""

import copy
import math
import re
from datetime import datetime, timedelta

import numpy as np

from . import analyzer, conditioning

WINDOW_DAYS = 365          # the season: climbs from this many days up to the latest one

# Same route = trailheads and high points close together, similar length and gain.
# The summit tolerance (~600 m) keeps a turnaround just short of the top on the
# same trail (e.g. Teneriffe 2) with the full outings of that route.
ROUTE_START_FT = 1600      # ~500 m
ROUTE_SUMMIT_FT = 2000     # ~600 m
ROUTE_DIST_TOL = 0.20
ROUTE_GAIN_TOL = 0.15
DESCENT_MIN_FT = 300
DESCENT_PARTIAL = 0.6      # descent loss below 60% of the ascent's net gain = partly recorded
DETAIL_ONLY_KEYS = analyzer.DETAIL_ONLY_KEYS
# Matching on shared trail (climbs with a compact track, analyzer v5.2 on): the shorter climb's path has to
# run on the other's. Different trailheads for the same trail (Mailbox's upper and lower lots, about
# 1,800 ft apart) then still make one route, and different trails to the same top don't.
TRAIL_MATCH_FT = 200       # a point is on the other climb's trail when it's this close to one of its points
TRAIL_SHARE = 0.85         # share of the shorter climb's track that has to be on the other's trail
SECTION_MIN_FT = 300       # shared elevation range needed to compare a route's climbs on it
DIST_SUFFIX = re.compile(r"\s\(\d+(\.\d+)? mi\)$")
NAME_NOISE = re.compile(r"_?(\d+_?lbs?|pack|ascent|descent|max_effort|nepal_boots|\d+)$", re.IGNORECASE)


# ----------------------------------------------------------------------------
# settings
# ----------------------------------------------------------------------------

def apply_settings(result, body_weight, rest_hr, pack_weight=None):
    """
    Copy of `result` with the settings-dependent metrics recomputed for this
    body weight, resting HR and pack weight. Results that already match are
    returned unchanged (no rounding drift).
    """
    r = copy.deepcopy(result)
    pack = (r.get("pack_weight") or 0) if pack_weight is None else pack_weight
    if (r.get("body_weight") == body_weight and r.get("rest_hr") == rest_hr
            and (r.get("pack_weight") or 0) == pack):
        return r
    lf = (body_weight + pack) / body_weight if body_weight > 0 else 1.0
    vam, hr = r.get("moving_vam"), r.get("mean_moving_hr")
    net = vam / (hr - rest_hr) if vam and hr and hr - rest_hr >= 10 else None
    r.update({
        "pack_weight": pack,
        "body_weight": body_weight,
        "rest_hr": rest_hr,
        "load_factor": round(lf, 3),
        "net_economy": round(net, 2) if net else None,
        "load_vam": int(round(vam * lf)) if vam else None,
        "load_net_economy": round(net * lf, 2) if net else None,
    })
    return r


summary_of = analyzer.summary_of   # what's stored per climb lives with the analyzer (see fingerprint.py)


# ----------------------------------------------------------------------------
# grouping
# ----------------------------------------------------------------------------

def _track(a, phase):
    """A climb's compact track for "ascent" or "descent" (analyzer.compact_track), or None if it has none."""
    tr = (a.get("track") or {}).get(phase) or []
    return tr if len(tr) >= 5 else None


def _local_ft(points, lat0, lon0):
    """Track points as east/north feet around (lat0, lon0)."""
    p = np.asarray([q[:2] for q in points], dtype=float)
    k = math.radians(1.0) * analyzer.EARTH_RADIUS_FT
    return np.c_[(p[:, 1] - lon0) * k * math.cos(math.radians(lat0)), (p[:, 0] - lat0) * k]


def trail_match(short, long):
    """
    How the track `short` runs on the track `long`: the share of short's points within TRAIL_MATCH_FT of a
    point of long, and for short's first and last points the nearest point on long and how far away it is.
    """
    lat0, lon0 = short[0][0], short[0][1]
    s, l_ = _local_ft(short, lat0, lon0), _local_ft(long, lat0, lon0)
    d = np.sqrt(((s[:, None, :] - l_[None, :, :]) ** 2).sum(axis=2))
    first, last = int(d[0].argmin()), int(d[-1].argmin())
    return {"share": float((d.min(axis=1) <= TRAIL_MATCH_FT).mean()),
            "first": first, "first_ft": float(d[0, first]), "last": last, "last_ft": float(d[-1, last])}


def route_match(a, b):
    """
    Whether two ascents are the same route, with the measures behind it. Both need the same high point
    (within ROUTE_SUMMIT_FT). With compact tracks, the shorter climb's path has to run on the other's trail
    (TRAIL_SHARE of its points within TRAIL_MATCH_FT), start on it, and gain about the same as the other did
    from that point up (ROUTE_GAIN_TOL). Without tracks: trailheads within ROUTE_START_FT, ascent distance
    within ROUTE_DIST_TOL and net gain within ROUTE_GAIN_TOL. None when either isn't an ascent with a
    distance and a gain.
    """
    if a["kind"] != "ascent" or b["kind"] != "ascent":
        return None
    da, db = a["ascent_dist_mi"] or 0, b["ascent_dist_mi"] or 0
    ga, gb = a["net_gain"] or 0, b["net_gain"] or 0
    if min(da, db) <= 0 or min(ga, gb) <= 0:
        return None
    m = {"start_ft": analyzer.haversine_ft(*a["start_latlon"], *b["start_latlon"]),
         "top_ft": analyzer.haversine_ft(*a["summit_latlon"], *b["summit_latlon"]),
         "dist_diff": abs(da - db) / max(da, db), "gain_diff": abs(ga - gb) / max(ga, gb)}
    ta, tb = _track(a, "ascent"), _track(b, "ascent")
    if ta and tb:
        (s_rec, s_tr), (l_rec, l_tr) = sorted(((a, ta), (b, tb)), key=lambda x: x[0]["ascent_dist_mi"])
        tm = trail_match(s_tr, l_tr)
        shared = l_rec["summit_ele"] - l_tr[tm["first"]][2]   # what the longer climb gained from where the shorter began
        own = s_rec["net_gain"]
        m.update({"by": "trail", "trail_share": tm["share"], "start_on_trail_ft": tm["first_ft"],
                  "shared_gain_diff": abs(shared - own) / max(abs(shared), abs(own), 1.0)})
        m["passes"] = {"top": m["top_ft"] <= ROUTE_SUMMIT_FT, "trail": tm["share"] >= TRAIL_SHARE,
                       "start": tm["first_ft"] <= TRAIL_MATCH_FT, "gain": m["shared_gain_diff"] <= ROUTE_GAIN_TOL}
    else:
        m["by"] = "trailhead"
        m["passes"] = {"start": m["start_ft"] <= ROUTE_START_FT, "top": m["top_ft"] <= ROUTE_SUMMIT_FT,
                       "dist": m["dist_diff"] <= ROUTE_DIST_TOL, "gain": m["gain_diff"] <= ROUTE_GAIN_TOL}
    m["same"] = all(m["passes"].values())
    return m


def same_route(a, b):
    m = route_match(a, b)
    return bool(m and m["same"])


def track_section(track, lo, hi, up=True):
    """
    Moving minutes and mean moving HR on a track between the first crossings of elevations lo and hi (hi then
    lo going down), with crossing times interpolated between points. None when it doesn't cross both.
    """
    e = [p[2] for p in track]
    mins = [p[3] for p in track]

    def cross(level, k0):
        for k in range(k0, len(e)):
            if (e[k] >= level) if up else (e[k] <= level):
                if k == k0 or e[k] == e[k - 1]:
                    return k, mins[k]
                f = (level - e[k - 1]) / (e[k] - e[k - 1])
                return k, mins[k - 1] + f * (mins[k] - mins[k - 1])
        return None, None

    k1, t1 = cross(lo if up else hi, 0)
    if k1 is None:
        return None
    k2, t2 = cross(hi if up else lo, k1)
    if k2 is None or t2 <= t1:
        return None
    hs = hw = 0.0
    for k in range(max(1, k1), k2 + 1):
        w = min(mins[k], t2) - max(mins[k - 1], t1)       # each point's HR covers the time since the previous one
        if w > 0 and track[k][4] is not None:
            hs += track[k][4] * w
            hw += w
    return {"moving_min": t2 - t1, "hr": hs / hw if hw > 0 else None}


def route_section(members):
    """
    The elevations all of a route's climbs cover (the highest start to the lowest top, 10 ft in from each)
    and each climb's numbers on that stretch: route_section on each member. None (and the whole-climb
    numbers are compared) when a climb has no track or the stretch is under SECTION_MIN_FT.
    """
    tracks = [_track(m, "ascent") for m in members]
    if not all(tracks):
        return None
    lo = max(m["start_ele"] for m in members) + 10
    hi = min(m["summit_ele"] for m in members) - 10
    if hi - lo < SECTION_MIN_FT:
        return None
    for m, tr in zip(members, tracks):
        s = track_section(tr, lo, hi)
        if not s or s["moving_min"] <= 0:
            m["route_section"] = None
            continue
        vam = (hi - lo) / s["moving_min"] * 60.0
        hr, rest = s["hr"], m.get("rest_hr") or analyzer.DEFAULT_REST_HR
        lne = vam * (m.get("load_factor") or 1.0) / (hr - rest) if hr and hr - rest >= 10 else None
        m["route_section"] = {"from_ft": lo, "to_ft": hi, "moving_min": round(s["moving_min"], 1), "vam": round(vam),
                              "hr": round(hr, 1) if hr else None, "load_net_economy": round(lne, 2) if lne else None}
    return {"from_ft": lo, "to_ft": hi}


def clean_name(label):
    name = label
    while True:
        stripped = NAME_NOISE.sub("", name)
        if stripped == name or not stripped:
            break
        name = stripped
    return name.replace("_", " ").strip()


def route_name(labels):
    """Longest common word prefix of the members, falling back to the cleaned first label."""
    words = [clean_name(lbl).split() for lbl in labels]
    common = []
    for parts in zip(*words):
        if len(set(p.lower() for p in parts)) != 1:
            break
        common.append(parts[0])
    return " ".join(common) if common else clean_name(labels[0])


def mark_partial_descent(r):
    """A descent that lost far less than the ascent gained was only partly recorded."""
    d = r["descent"]
    d["partial"] = bool(r["kind"] == "ascent" and d.get("rate") and r.get("net_gain")
                        and d["loss"] < DESCENT_PARTIAL * r["net_gain"])


def has_descent(r):
    d = r.get("descent") or {}
    return (bool(d.get("rate")) and not d.get("partial")
            and (d.get("loss") or 0) >= DESCENT_MIN_FT and bool(d.get("dist_mi")))


def descent_match(a, b):
    """
    Whether two descents are the same way down, with the measures behind it. Both need the same high point
    (within ROUTE_SUMMIT_FT). With compact tracks, the shorter descent's path has to run on the other's trail
    (TRAIL_SHARE of its points within TRAIL_MATCH_FT), end on it, and lose about what the other lost down to
    that point (ROUTE_GAIN_TOL). Without tracks: finishes within ROUTE_START_FT, descent distance within
    ROUTE_DIST_TOL and loss within ROUTE_GAIN_TOL. None unless both have a descent (has_descent).
    """
    if not (has_descent(a) and has_descent(b)):
        return None
    da, db = a["descent"], b["descent"]
    m = {"top_ft": analyzer.haversine_ft(*a["summit_latlon"], *b["summit_latlon"]),
         "end_ft": analyzer.haversine_ft(*da["end_latlon"], *db["end_latlon"]),
         "dist_diff": abs(da["dist_mi"] - db["dist_mi"]) / max(da["dist_mi"], db["dist_mi"]),
         "loss_diff": abs(da["loss"] - db["loss"]) / max(da["loss"], db["loss"])}
    ta, tb = _track(a, "descent"), _track(b, "descent")
    if ta and tb:
        (s_rec, s_tr), (l_rec, l_tr) = sorted(((a, ta), (b, tb)), key=lambda x: x[0]["descent"]["dist_mi"])
        tm = trail_match(s_tr, l_tr)
        shared = l_tr[0][2] - l_tr[tm["last"]][2]   # what the longer descent lost down to where the shorter ended
        own = s_tr[0][2] - s_tr[-1][2]
        m.update({"by": "trail", "trail_share": tm["share"], "end_on_trail_ft": tm["last_ft"],
                  "shared_loss_diff": abs(shared - own) / max(abs(shared), abs(own), 1.0)})
        m["passes"] = {"top": m["top_ft"] <= ROUTE_SUMMIT_FT, "trail": tm["share"] >= TRAIL_SHARE,
                       "end": tm["last_ft"] <= TRAIL_MATCH_FT, "loss": m["shared_loss_diff"] <= ROUTE_GAIN_TOL}
    else:
        m["by"] = "trailhead"
        m["passes"] = {"top": m["top_ft"] <= ROUTE_SUMMIT_FT, "end": m["end_ft"] <= ROUTE_START_FT,
                       "dist": m["dist_diff"] <= ROUTE_DIST_TOL, "loss": m["loss_diff"] <= ROUTE_GAIN_TOL}
    m["same"] = all(m["passes"].values())
    return m


def same_descent(a, b):
    m = descent_match(a, b)
    return bool(m and m["same"])


def descent_section(members):
    """
    The elevations all of a group's descents cover (the lowest start to the highest finish, 10 ft in from
    each) and each descent's rate on that stretch: descent_section on each member. None when a descent has
    no track or the stretch is under SECTION_MIN_FT.
    """
    tracks = [_track(m, "descent") for m in members]
    if not all(tracks):
        return None
    hi = min(tr[0][2] for tr in tracks) - 10
    lo = max(tr[-1][2] for tr in tracks) + 10
    if hi - lo < SECTION_MIN_FT:
        return None
    for m, tr in zip(members, tracks):
        s = track_section(tr, lo, hi, up=False)
        m["descent_section"] = ({"from_ft": hi, "to_ft": lo, "moving_min": round(s["moving_min"], 1),
                                 "rate": round((hi - lo) / s["moving_min"] * 60.0),
                                 "hr": round(s["hr"], 1) if s["hr"] else None}
                                if s and s["moving_min"] > 0 else None)
    return {"from_ft": hi, "to_ft": lo}


def cluster(results, keep, same):
    """Single-linkage groups of the results that pass keep(), linked by same()."""
    idx = [i for i, r in enumerate(results) if keep(r)]
    parent = {i: i for i in idx}

    def find(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    for a_pos, i in enumerate(idx):
        for j in idx[a_pos + 1:]:
            if same(results[i], results[j]):
                parent[find(i)] = find(j)
    groups = {}
    for i in idx:
        groups.setdefault(find(i), []).append(results[i])
    out = sorted(groups.values(), key=lambda m: min(r["date"] for r in m))
    for members in out:
        members.sort(key=lambda r: (r["date"], r["start_local"]))
    return out


def disambiguate(groups, dist_of):
    """Groups that ended up with the same name get their length appended."""
    by_name = {}
    for g in groups:
        by_name.setdefault(g["name"], []).append(g)
    for same in by_name.values():
        if len(same) > 1:
            for g in same:
                g["name"] = f"{g['name']} ({dist_of(g):.1f} mi)"


def group_routes(results):
    """Single-linkage grouping of ascents into repeated routes (sets route_id/route_name)."""
    routes = []
    for members in cluster(results, lambda r: r["kind"] == "ascent", same_route):
        rid = f"r{len(routes) + 1}"
        name = route_name([m["label"] for m in members]) if len(members) > 1 else clean_name(members[0]["label"])
        for m in members:
            m["route_id"], m["route_name"] = rid, name
        # Climbs from different trailheads cover different stretches: compare them on the one they share.
        section = route_section(members) if len(members) > 1 else None

        def lne(m):
            return (m.get("route_section") or {}).get("load_net_economy") if section else m.get("load_net_economy")

        with_hr = [m for m in members if lne(m) and "low-light-ascent" not in m["flags"]]
        change = None
        if len(with_hr) >= 2:
            first, last = with_hr[0], with_hr[-1]
            change = {
                "from": first["label"], "to": last["label"],
                "from_date": first["date"], "to_date": last["date"],
                "pct": round(100.0 * (lne(last) / lne(first) - 1.0), 1),
                "on": "section" if section else "climb",
            }
        dists = sorted(m["ascent_dist_mi"] for m in members if m["ascent_dist_mi"])
        routes.append({
            "id": rid,
            "name": name,
            "ascent_dist_mi": dists[len(dists) // 2] if dists else None,
            "outings": [m["label"] for m in members],
            "outing_ids": [m.get("id") or m["label"] for m in members],
            "n": len(members),
            "section": section,
            "load_net_economy_change": change,
        })

    # Different routes up the same peak get the same name; tell them apart by length.
    disambiguate(routes, lambda g: g["ascent_dist_mi"])
    names = {rt["id"]: rt["name"] for rt in routes}
    for r in results:
        if r.get("route_id"):
            r["route_name"] = names[r["route_id"]]
    return routes


def group_descents(results):
    """
    Repeated descents, including descent-only recordings, named after an ascent route: the one most of the
    group's own round trips went up, else the one most ascents to the same top from where the descents end are on.
    """
    ascents = [r for r in results if r["kind"] == "ascent" and r.get("route_name")]
    out = []
    for members in cluster(results, has_descent, same_descent):
        head = members[0]
        # The group's own round trips come first: two trails from one trailhead to one top (Mailbox's old and
        # new trails) would otherwise both match every descent there and split the vote.
        match = [m for m in members if m["kind"] == "ascent" and m.get("route_name")]
        if not match:
            match = [r for r in ascents
                     if analyzer.haversine_ft(*r["summit_latlon"], *head["summit_latlon"]) <= ROUTE_SUMMIT_FT
                     and analyzer.haversine_ft(*r["start_latlon"], *head["descent"]["end_latlon"]) <= ROUTE_START_FT]
        ascent_route = None
        if match:
            counts = {}
            for r in match:
                counts[r["route_id"]] = counts.get(r["route_id"], 0) + 1
            ascent_route = max(counts, key=counts.get)
            name = next(r["route_name"] for r in match if r["route_id"] == ascent_route)
            name = DIST_SUFFIX.sub("", name)  # re-disambiguated below by descent length
        else:
            name = clean_name(head["label"])
        dists = sorted(m["descent"]["dist_mi"] for m in members)
        section = descent_section(members) if len(members) > 1 else None

        def rate(m):
            return (m.get("descent_section") or {}).get("rate") if section else m["descent"]["rate"]

        daylight = [m for m in members if "low-light-descent" not in m["flags"] and rate(m)]
        change = None
        if len(daylight) >= 2:
            first, last = daylight[0], daylight[-1]
            change = {
                "from": first["label"], "to": last["label"],
                "from_date": first["date"], "to_date": last["date"],
                "pct": round(100.0 * (rate(last) / rate(first) - 1.0), 1),
                "on": "section" if section else "descent",
            }
        out.append({
            "id": f"d{len(out) + 1}",
            "name": name,
            "ascent_route_id": ascent_route,
            "section": section,
            "dist_mi": dists[len(dists) // 2],
            "outings": [m["label"] for m in members],
            "outing_ids": [m.get("id") or m["label"] for m in members],
            "low_light": [m["label"] for m in members if m not in daylight],
            "low_light_ids": [m.get("id") or m["label"] for m in members if m not in daylight],
            "n": len(members),
            "rate_change": change,
        })
        for m in members:
            m["descent_route_id"] = out[-1]["id"]
    disambiguate(out, lambda g: g["dist_mi"])
    names = {g["id"]: g["name"] for g in out}
    for r in results:
        if r.get("descent_route_id"):
            r["descent_route_name"] = names[r["descent_route_id"]]
    return out


# ----------------------------------------------------------------------------
# report
# ----------------------------------------------------------------------------

def season_window(acts, days=WINDOW_DAYS):
    """
    The season: the activities dated within `days` days up to the latest one. The window moves with each
    new climb rather than with the calendar, so a break from climbing doesn't empty the report. `acts` are
    sorted oldest first. Returns (kept, window), window = {"days", "from", "to", "older"}: the first and
    last day it covers and how many older activities it leaves out; None without activities.
    """
    if not acts:
        return acts, None
    last = max(datetime.strptime(a["date"], "%Y-%m-%d") for a in acts)
    first = (last - timedelta(days=days - 1)).strftime("%Y-%m-%d")
    kept = [a for a in acts if a["date"] >= first]
    return kept, {"days": days, "from": first, "to": last.strftime("%Y-%m-%d"), "older": len(acts) - len(kept)}


def build_report(results, body_weight=analyzer.DEFAULT_BODY_LB, rest_hr=analyzer.DEFAULT_REST_HR,
                 bin_ft=analyzer.DEFAULT_BIN_FT, generated_from=None, trace=None):
    """
    The long-term report payload consumed by the report page: the season's
    activities (season_window; sorted, with route ids), repeated routes,
    repeated descents, the conditioning block, and the window itself.
    `results` are analyzer results; they are not modified. When `trace` is a
    dict, trace["conditioning"] gets the conditioning block's decisions
    (conditioning.build).
    """
    acts = []
    for r in results:
        a = summary_of(apply_settings(r, body_weight, rest_hr))
        mark_partial_descent(a)
        acts.append(a)
    acts.sort(key=lambda x: (x["date"], x["start_local"]))
    for prev, cur in zip(acts, acts[1:]):
        gap = (datetime.strptime(cur["date"], "%Y-%m-%d")
               - datetime.strptime(prev["date"], "%Y-%m-%d")).days
        cur["consecutive_day"] = gap == 1
    acts, window = season_window(acts)
    routes = group_routes(acts)
    descent_routes = group_descents(acts)
    conditioning_block = conditioning.build(acts, body_weight, rest_hr,
                                            trace=trace.setdefault("conditioning", {}) if trace is not None else None)
    for a in acts:
        a.pop("track", None)   # used for grouping above; the report page doesn't need the paths
    payload = {
        "analyzer": f"the Climb analyzer {analyzer.VERSION}",
        "body_weight": body_weight,
        "rest_hr": rest_hr,
        "bin_ft": bin_ft,
        "bands": [b[2] for b in analyzer.BANDS],
        "window": window,
        "routes": routes,
        "descent_routes": descent_routes,
        "conditioning": conditioning_block,
        "activities": acts,
    }
    if generated_from is not None:
        payload["generated_from"] = generated_from
    return payload
