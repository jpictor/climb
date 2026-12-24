"""
Your GPX tracks against published route figures (research/references/routes.json).

Per climb: the distance the app measures (GPS wander removed) and the plain GPS
total a map app would show, gain, high point and starting elevation, against
the route's published figures for the part you recorded. A one-way recording is
compared with one way of the route (summit_mi, or half the round trip); a
descent-only one compares its loss with the published gain. Climbs that stop
short of the top, start or end away from the trailhead, end far from where
they started, or come out far from the published distance (the wrong route?)
are flagged and left out of the summary; so is the gain of a track that is
missing elevation somewhere.

--legs splits each track at the route's landmarks: at the nearest point when a
source gives a coordinate (within 300 ft), otherwise where the track first
reaches the landmark's elevation on the way up, or first gets back down to it
after the top. Each leg runs from the previous point with a published distance.
"""

import logging
import os
import statistics as st
import textwrap
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
from climb_core import analyzer as A

from .. import config, dataset, references

ONE_WAY_MI = 0.5          # a track ending farther than this from its start is one-way
SIDE_SHARE = 0.25         # ...and covers just one side when the other is less than this share of it
TOP_TOL_FT = 100.0        # high point this far below the published top: short of the top
TURNED_BACK_FT = 300.0    # ...this far: turned back
TH_TOL_FT = 300.0         # starting or ending this far above or below the trailhead's elevation
TH_TOL_MI = 0.25          # ...or this far from its coordinate
COORD_TOL_FT = 300.0      # a landmark coordinate is passed when the track comes this close
GAP_MI = 0.1              # this much track without elevation leaves the gain short
GAIN_SLACK_FT = 75.0      # published gain this far below top minus trailhead is worth a note
WIDTH = 116
LABEL = 50                # width of the point column in --legs


# ----------------------------------------------------------------------------
# one track (runs in worker processes)
# ----------------------------------------------------------------------------

def measure(job):
    """Track numbers for one GPX file, the comparison with its route(s), and where it passes their landmarks."""
    path, match = job
    logging.disable(logging.WARNING)
    try:
        rows = A.load_gpx(str(path))
    except (A.GpxError, OSError) as e:
        return {"error": str(e)}
    if len(rows) < 50:
        return {"error": f"only {len(rows)} usable track points"}
    trk = A.Track.from_rows(rows)
    a, b, _ = A.trim_vehicle(trk)
    trk = trk.subset(a, b + 1)
    trk, _gaps, winding = A.fill_gaps(trk)
    ele, seg, *_ = A.prepare_elevation(trk)
    fin = np.where(np.isfinite(ele))[0]
    if not fin.size:
        return {"error": "no usable elevation"}
    _stops, iv_stop = A.detect_stops(trk, ele)
    dist_i, raw_i = A.path_steps(trk, iv_stop, winding)
    gain_i, loss_i = A.interval_gain_loss(ele, seg)
    in_seg = (seg[:-1] >= 0) & (seg[:-1] == seg[1:])
    d = np.concatenate([[0.0], np.cumsum(dist_i)]) / 5280.0        # the app's distance, as in its results
    g = np.concatenate([[0.0], np.cumsum(raw_i)]) / 5280.0         # point to point, the way a map app adds it up
    up_ft = np.concatenate([[0.0], np.cumsum(np.where(in_seg, gain_i, 0.0))])
    down_ft = np.concatenate([[0.0], np.cumsum(np.where(in_seg, loss_i, 0.0))])
    n, top = len(trk), int(np.nanargmax(ele))
    first, last = int(fin[0]), int(fin[-1])
    lat, lon = trk.lat, trk.lon

    def clock(i):
        return A.local_time(trk.time[i]).strftime("%H:%M")

    chord = float(A.haversine_ft(lat[0], lon[0], lat[-1], lon[-1])) / 5280.0
    up_mi, down_mi = float(d[top]), float(d[-1] - d[top])
    if chord <= ONE_WAY_MI:
        way = "both"
    elif down_mi < SIDE_SHARE * up_mi:
        way = "up"
    elif up_mi < SIDE_SHARE * down_mi:
        way = "down"
    else:
        way = "both"            # a traverse, or a recording that stopped short of the car
    t = {
        "date": A.local_time(trk.time[0]).strftime("%Y-%m-%d"),
        "mi": float(d[-1]), "gps": float(g[-1]), "gain": float(up_ft[-1]),
        "up": {"mi": up_mi, "gps": float(g[top]), "gain": float(up_ft[top])},
        "down": {"mi": down_mi, "gps": float(g[-1] - g[top]), "loss": float(down_ft[-1] - down_ft[top])},
        "top_ft": float(ele[top]), "start_ft": float(ele[first]), "end_ft": float(ele[last]),
        "start_ll": (float(lat[0]), float(lon[0])), "end_ll": (float(lat[-1]), float(lon[-1])),
        "chord": chord, "way": way,
        # track with no usable elevation (dropouts, masked spikes): at the ends, and in all
        "start_gap_mi": float(d[first]), "end_gap_mi": float(d[-1] - d[last]),
        "noele_mi": float(dist_i[~in_seg].sum()) / 5280.0,
    }
    out = {"track": t, "cmp": None, "passes": [], "unplaced": []}
    if match.up is None:
        return out
    c = compare(t, match)
    out["cmp"] = c
    up, down = c["up"], c["down"]

    def locate(p, lo, hi, going):
        """Index where the track passes p between lo and hi, or (None, why not)."""
        miss = None
        if p.has_coord:
            dist = A.haversine_ft(lat[lo:hi + 1], lon[lo:hi + 1], p.lat, p.lon)
            k = int(np.argmin(dist))
            if dist[k] <= COORD_TOL_FT:
                return lo + k, f"{dist[k]:,.0f} ft from its coordinate"
            miss = f"closest {dist[k]:,.0f} ft from its coordinate"
        if p.ele_ft is None:
            return None, miss or "no coordinate or elevation"
        if ele[top] < p.ele_ft:
            return None, "not reached"
        span = ele[lo:hi + 1]
        if going == "up":
            if first == 0 and ele[0] >= p.ele_ft:
                return None, "below where the recording starts"
            hit = np.where(span >= p.ele_ft)[0]
        else:
            hit = np.where(span <= p.ele_ft)[0]
            if not hit.size:
                return None, ("passed where the track has no elevation" if last < n - 1
                              else "below where the recording ends")
        i = lo + int(hit[0])
        if i > lo and not np.isfinite(ele[i - 1]):
            return None, "passed where the track has no elevation"
        return i, (f"by elevation; {miss}" if miss else None)

    passes = []

    def add(i, order, label, ref, note=None, top_row=False):
        passes.append({"i": int(i), "order": order, "label": label, "note": note, "ref": ref, "top": top_row,
                       "ft": float(ele[i]) if np.isfinite(ele[i]) else None,
                       "mi": float(d[i]), "gps": float(g[i]), "clock": clock(i)})

    def th_note(off, gap, which):
        notes = ([] if off is None else [f"{off:.2f} mi from the trailhead"]) + \
                ([f"no elevation for the {which} {gap:.2f} mi"] if gap >= GAP_MI else [])
        return "; ".join(notes) or None

    if up:
        add(0, 0, "start", 0.0 if c["start_ok"] else None, th_note(c["start_off"], t["start_gap_mi"], "first"))
        for p in up.landmarks:
            i, how = locate(p, 0, top, "up")
            if i is None:
                out["unplaced"].append(f"↑ {p.name}: {how}")
            else:
                add(i, 1, f"↑ {p.name}" + (f", {p.ele_ft:,.0f} ft" if p.ele_ft is not None else ""), p.mi, how)
        add(top, 2, "top" if c["reached"] else "high point", up.one_way_mi if c["reached"] else None,
            None if c["reached"] else f"{-c['top_d']:,.0f} ft below the top", top_row=True)
        offset = up.one_way_mi
    else:
        add(0, 0, "start, at the top", 0.0)
        offset = 0.0
    if down:
        for p in down.landmarks:
            i, how = locate(p, top, n - 1, "down")
            if i is None:
                out["unplaced"].append(f"↓ {p.name}: {how}")
            else:
                ref = offset + down.one_way_mi - p.mi if p.mi is not None else None
                add(i, 3, f"↓ {p.name}" + (f", {p.ele_ft:,.0f} ft" if p.ele_ft is not None else ""), ref, how)
        add(n - 1, 4, "end", offset + down.one_way_mi if c["end_ok"] else None,
            th_note(c["end_off"], t["end_gap_mi"], "last"))
    elif down_mi >= 0.05:
        add(n - 1, 4, "end", None, "after the top; not compared")
    passes.sort(key=lambda r: (r["i"], r["order"]))
    prev = None
    for r in passes:
        if r["ref"] is not None:
            if prev is not None:
                r["leg"], r["leg_gps"], r["leg_ref"] = r["mi"] - prev["mi"], r["gps"] - prev["gps"], r["ref"] - prev["ref"]
            prev = r
        elif r["top"]:
            prev = None             # turned back: nothing published spans the turnaround
    out["passes"] = passes
    return out


def compare(t, m):
    """Published figures for the part recorded, the differences, and what makes a climb not comparable."""
    way = t["way"]
    up = m.up if way in ("both", "up") else None
    down = m.down if way in ("both", "down") else None
    if up and down:
        same = up.id == down.id
        ref_mi = up.distance_mi if same else up.one_way_mi + down.one_way_mi
        mi, gps = t["mi"], t["gps"]
        label = "round trip" if same else f"↑{up.short} ↓{down.short}"
    elif up:
        ref_mi, mi, gps, label = up.one_way_mi, t["up"]["mi"], t["up"]["gps"], "up only"
    else:
        ref_mi, mi, gps, label = down.one_way_mi, t["down"]["mi"], t["down"]["gps"], "down only"
    if up:
        climb, ref_climb, kind = (t["gain"] if down else t["up"]["gain"]), up.gain_ft, "gain"
    else:
        climb, ref_climb, kind = t["down"]["loss"], down.gain_ft, "loss"
    ref_top = max(r.high_point_ft for r in (up, down) if r)
    top_d = t["top_ft"] - ref_top
    flags = []

    def at_trailhead(route, ft, ll, verb):
        th = route.trailhead
        dz = ft - th.ele_ft if th.ele_ft is not None and ft is not None else None
        off = (float(A.haversine_ft(ll[0], ll[1], th.lat, th.lon)) / 5280.0) if th.has_coord else None
        ok = True
        if dz is not None and abs(dz) > TH_TOL_FT:
            ok = False
            flags.append(f"{verb} {abs(dz):,.0f} ft {'above' if dz > 0 else 'below'} the trailhead")
        if off is not None and off > TH_TOL_MI:
            ok = False
            flags.append(f"{verb} {off:.2f} mi from the trailhead")
        return dz, off, ok

    # Where the track has no elevation at an end, its first (last) elevation isn't the trailhead's.
    gap0, gap1 = t["start_gap_mi"] >= GAP_MI, t["end_gap_mi"] >= GAP_MI
    start_dz = start_off = end_dz = end_off = None
    start_ok = end_ok = True
    if up:
        start_dz, start_off, start_ok = at_trailhead(up, None if gap0 else t["start_ft"], t["start_ll"], "starts")
    if down:
        end_dz, end_off, end_ok = at_trailhead(down, None if gap1 else t["end_ft"], t["end_ll"], "ends")
    complete = start_ok and end_ok
    gaps = ([f"the first {t['start_gap_mi']:.2f} mi"] if gap0 else []) + ([f"the last {t['end_gap_mi']:.2f} mi"] if gap1 else [])
    middle = t["noele_mi"] - (t["start_gap_mi"] if gap0 else 0.0) - (t["end_gap_mi"] if gap1 else 0.0)
    if middle >= GAP_MI:
        gaps.append(f"{middle:.2f} mi " + ("in between" if gaps else "of it"))
    gain_ok = not gaps
    if gaps:
        flags.append(f"no elevation for {' and '.join(gaps)}, so the gain is short")
    reached = top_d >= -TOP_TOL_FT
    if top_d < -TURNED_BACK_FT:
        flags.insert(0, f"turned back {-top_d:,.0f} ft below the top")
    elif not reached:
        flags.insert(0, f"high point {-top_d:,.0f} ft below the published top")
    complete = complete and reached
    ratio = mi / ref_mi if ref_mi else None
    if complete and ratio is not None and not 0.65 <= ratio <= 1.5:
        flags.append("far from the published distance: is this the route?"
                     + (" (matched by its file name)" if m.how == "name" else ""))
        complete = False
    if way == "both" and t["chord"] > ONE_WAY_MI:
        flags.append(f"ends {t['chord']:.1f} mi from the start")
        complete = False
    elif way == "up":
        extra = t["down"]["mi"]
        flags.append("ascent only" + (f"; the {extra:.2f} mi after the top left out" if extra >= 0.05 else ""))
    elif way == "down":
        extra = t["up"]["mi"]
        flags.append("descent only" + (f"; the {extra:.2f} mi before the top left out" if extra >= 0.05 else ""))
    return {
        "up": up, "down": down, "label": label, "ref_mi": ref_mi, "mi": mi, "gps": gps,
        "climb": climb, "ref_climb": ref_climb, "kind": kind, "ref_top": ref_top, "top_d": top_d,
        "th_dz": start_dz if up else end_dz, "start_off": start_off, "end_off": end_off,
        "start_ok": start_ok, "end_ok": end_ok, "reached": reached, "complete": complete, "gain_ok": gain_ok,
        "flags": flags,
        "ratio": ratio, "gps_ratio": gps / ref_mi if ref_mi else None,
        "climb_ratio": climb / ref_climb if ref_climb else None,
    }


# ----------------------------------------------------------------------------
# report
# ----------------------------------------------------------------------------

def _items(env, files):
    """(shown name, names to match in order, GPX path) for the files given, or for your pulled climbs."""
    if files:
        out = []
        for f in files:
            p = Path(f)
            if not p.is_file():
                raise SystemExit(f"no such file: {f}")
            out.append((references.key(p.name), [p.name], p))
        return out
    if not (config.data_dir(env) / "climbs.json").exists():
        raise SystemExit(f"no local copy of {env} yet: run research/climb-lab --env {env} pull, "
                         "or pass GPX files: research/climb-lab crosscheck test-data/*.gpx")
    return [(c.name, [n for n in (c.climb.get("filename"), c.name) if n], c.gpx_path) for c in dataset.load(env)]


def _match(refs, names):
    m = None
    for name in names:
        m = refs.match(name)
        if m.up is not None:
            return m
    return m


def _measure_all(jobs):
    n = min(8, os.cpu_count() or 2, len(jobs))
    if n <= 1:
        return [measure(j) for j in jobs]
    with ProcessPoolExecutor(max_workers=n) as pool:
        return list(pool.map(measure, jobs))


def _num(x, fmt, dash="–"):
    return dash if x is None else format(x, fmt)


def _figures(s):
    bits = []
    if s.get("distance_mi") is not None:
        bits.append(f"{s['distance_mi']:g} mi")
    if s.get("gain_ft") is not None:
        bits.append(f"{s['gain_ft']:,} ft")
    if s.get("high_point_ft") is not None:
        bits.append(f"top {s['high_point_ft']:,} ft")
    return ", ".join(bits)


def _wrap(tag, text, indent=4):
    pad = " " * indent
    return textwrap.fill(text, WIDTH, initial_indent=f"{pad}{tag:6s}", subsequent_indent=pad + " " * 6)


def route_header(r):
    th = r.trailhead
    figs = [f"{r.distance_mi:g} mi round trip", f"{r.gain_ft:,.0f} ft gain", f"top {r.high_point_ft:,.0f} ft"]
    if r.summit_mi is not None:
        figs.append(f"{r.summit_mi:g} mi to the top")
    figs.append(f"trailhead {th.ele_ft:,.0f} ft" if th.ele_ft is not None else f"trailhead: {th.name}")
    lines = [r.name, _wrap("ref", ", ".join(figs) + f" ({r.basis or r.sources[0]['publisher'] + ' ' + r.sources[0]['kind']})")]
    also = [f"{s['publisher']} {s['kind']} {_figures(s)}" for s in r.sources[1:] if _figures(s)]
    if also:
        lines.append(_wrap("also", "; ".join(also)))
    for note in r.notes:
        lines.append(_wrap("note", note))
    if th.ele_ft is not None and r.high_point_ft - th.ele_ft - r.gain_ft > GAIN_SLACK_FT:
        lines.append(_wrap("check", f"The published gain ({r.gain_ft:,.0f} ft) is less than top minus trailhead "
                                    f"({r.high_point_ft - th.ele_ft:,.0f} ft)."))
    return lines


COLS = (f"{'date':10s}  {'GPX':30s}  {'way':21s}  {'app':>5s}  {'GPS':>5s}  {'ref':>5s}  {'ratio':>5s}  "
        f"{'gain':>6s}  {'ref':>6s}  {'ratio':>5s}  {'top Δ':>6s}  {'TH Δ':>6s}")


def climb_row(name, res):
    t, c = res["track"], res["cmp"]
    nm = name if len(name) <= 30 else name[:29] + "…"
    if c is None:
        way = {"both": "round trip", "up": "up only", "down": "down only"}[t["way"]]
        return (f"{t['date']:10s}  {nm:30s}  {way:21s}  {t['mi']:5.2f}  {t['gps']:5.2f}  {'':5s}  {'':5s}  "
                f"{t['gain']:6,.0f}  {'':6s}  {'':5s}  {'':6s}  {'':6s}  top {t['top_ft']:,.0f} ft")
    turned = c["top_d"] < -TURNED_BACK_FT
    climb = f"{c['climb']:,.0f}" if c["kind"] == "gain" else f"↓{c['climb']:,.0f}"
    return (f"{t['date']:10s}  {nm:30s}  {c['label'][:21]:21s}  {c['mi']:5.2f}  {c['gps']:5.2f}  {c['ref_mi']:5.2f}  "
            f"{'–' if turned else _num(c['ratio'], '.2f'):>5s}  {climb:>6s}  {c['ref_climb']:6,.0f}  "
            f"{'–' if turned else _num(c['climb_ratio'], '.2f'):>5s}  {c['top_d']:+6,.0f}  {_num(c['th_dz'], '+6,.0f'):>6s}")


def legs_table(name, res):
    t, c = res["track"], res["cmp"]
    title = f"{name} · {t['date']} · {(c['up'] or c['down']).name} · {c['label']}"
    lines = [title, f"    {'point':{LABEL}s}  {'ft':>6s}  {'at mi':>5s}  {'time':5s}  {'leg':>5s}  {'GPS':>5s}  {'ref':>5s}"]
    for r in res["passes"]:
        label = r["label"] + (f" ({r['note']})" if r["note"] else "")
        label = label if len(label) <= LABEL else label[:LABEL - 1] + "…"
        legs = (f"  {r['leg']:5.2f}  {r['leg_gps']:5.2f}  {r['leg_ref']:5.2f}" if "leg" in r else "")
        lines.append(f"    {label:{LABEL}s}  {_num(r['ft'], '6,.0f'):>6s}  {r['mi']:5.2f}  {r['clock']:5s}{legs}")
    for u in res["unplaced"]:
        lines.append(f"    not placed: {u}")
    return lines


def _summary(rows):
    ok = [c for _, _, c in rows if c and c["complete"]]
    if not ok:
        return ["No climb is comparable end to end (all stop short of the top or away from the trailhead)."]

    def span(xs):
        return f"{st.median(xs):.2f} (range {min(xs):.2f}–{max(xs):.2f})"
    one_way = sum(1 for c in ok if not (c["up"] and c["down"]))
    gains = [c["climb_ratio"] for c in ok if c["gain_ok"] and c["kind"] == "gain"]
    out = textwrap.wrap(f"{len(ok)} climbs are comparable ({one_way} of them one way): they reach the top, and "
                        "start and end where the route does. Yours / published, median and range:", WIDTH)
    out += [f"    distance, app   {span([c['ratio'] for c in ok])}",
            f"    distance, GPS   {span([c['gps_ratio'] for c in ok])}"]
    if gains:
        out.append(f"    gain            {span(gains)}" + (f"   ({len(gains)} climbs with elevation throughout)"
                                                          if len(gains) < len(ok) else ""))
    return out


def run(env, files=None, legs=False):
    refs = references.load()
    items = _items(env, files)
    matches = [_match(refs, names) for _, names, _ in items]
    results = _measure_all([(p, m) for (_, _, p), m in zip(items, matches)])

    groups, unmatched, errors = {}, [], []
    for (name, _, _), m, res in zip(items, matches, results):
        if "error" in res:
            errors.append(f"{name}: {res['error']}")
        elif res["cmp"] is None:
            unmatched.append((name, m, res))
        else:
            groups.setdefault(m.up.id, []).append((name, res))
    try:
        where = refs.path.relative_to(config.RESEARCH_DIR.parent)
    except ValueError:
        where = refs.path
    print(f"Your GPX tracks vs. published route figures ({where}, retrieved {refs.retrieved})")
    print(textwrap.fill(
        "app is the distance the app reports (GPS wander removed), GPS the plain point-to-point total, ref the "
        "published figure for what you recorded (one way: the distance to the top). ratio = app / ref. Gain and "
        "distance cover the part compared; ↓ marks a descent-only track's loss. top Δ: your high point minus the "
        "published top. TH Δ: your starting elevation (ending, for descent only) minus the trailhead's.", WIDTH))
    print("\n" + COLS)
    table = []
    for rid in sorted(groups, key=lambda r: refs.routes[r].name):
        print()
        for line in route_header(refs.routes[rid]):
            print(line)
        for name, res in sorted(groups[rid], key=lambda x: (x[1]["track"]["date"], x[0])):
            print(climb_row(name, res))
            if res["cmp"]["flags"]:
                print(textwrap.fill("; ".join(res["cmp"]["flags"]), WIDTH, initial_indent=" " * 12 + "↳ ",
                                    subsequent_indent=" " * 14))
            table.append((name, res, res["cmp"]))
    if unmatched:
        print("\nNo reference (add them under climbs in routes.json, or give their route a names pattern)")
        for name, m, res in sorted(unmatched, key=lambda x: x[2]["track"]["date"]):
            print(climb_row(name, res) + (f"  [names match {', '.join(r.id for r in m.candidates)}]"
                                          if m.how == "ambiguous" else ""))
    for e in errors:
        print(f"error: {e}")
    print()
    for line in _summary(table):
        print(line)
    if legs:
        print("\nLegs: each runs from the previous point with a published distance (ref); at mi and leg are the "
              "app's distance.")
        for name, res, _ in table:
            print()
            for line in legs_table(name, res):
                print(line)
