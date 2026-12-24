"""
10-minute windows of moving time on the way up: the unit the experiments use.

Per window: VAM (ft/h), horizontal speed (mph, GPS wander removed), grade
(net rise / horizontal distance), winding (path / straight line), time-weighted
heart rate, elevation, moving hours already climbed, and whether it is mostly a
filled-in recording pause. Computed from the original GPX with climb_core (the
app's pipeline) and cached per climb; your terrain labels are attached fresh on
every load because they change.
"""

import hashlib
import json
import logging
import math
import os
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
from climb_core import analyzer as A

FEATURES_VERSION = 1
WINDOW_S = 600.0
MIN_SHARE = 0.8          # a window's terrain counts when it covers at least this share of it
_CODE_KEY = None


def _code_key():
    """Changes when the feature code or the analyzer changes, so cached windows are rebuilt."""
    global _CODE_KEY
    if _CODE_KEY is None:
        h = hashlib.sha1()
        for f in (Path(A.__file__), Path(__file__)):
            h.update(f.read_bytes())
        _CODE_KEY = f"{FEATURES_VERSION}-{h.hexdigest()[:12]}"
    return _CODE_KEY


def _f(x):
    return None if x is None or not math.isfinite(x) else float(x)


def compute_windows(gpx_path, win_s=WINDOW_S):
    logging.disable(logging.WARNING)
    trk = A.Track.from_rows(A.load_gpx(str(gpx_path)))
    a, b, _ = A.trim_vehicle(trk)
    trk = trk.subset(a, b + 1)
    trk, _gaps, winding = A.fill_gaps(trk)
    t = trk.t
    dt = np.diff(t)
    ele, seg, *_ = A.prepare_elevation(trk)
    in_seg = (seg[:-1] >= 0) & (seg[:-1] == seg[1:])
    stops, iv_stop = A.detect_stops(trk, ele)
    dist_i, _ = A.path_steps(trk, iv_stop, winding)
    gain_i, loss_i = A.interval_gain_loss(ele, seg)
    summit, _ = A.find_summit(t, ele)
    pause = dt > A.PAUSE_S
    summit_c = A.clip_before_summit_stop(t, ele, summit, stops + [(int(k), int(k) + 1) for k in np.where(pause)[0]])
    first = min(int(np.argmax(np.isfinite(ele))), summit_c)
    cs = A.find_climb_start(t, ele, first, summit_c)
    filled = (trk.fill_id[:-1] >= 0) | (trk.fill_id[1:] >= 0)
    x, y = A.enu_ft(trk.lat, trk.lon)
    xs, ys = A.smooth_positions(t, x, y, A.pause_counts(t))
    hr = trk.hr
    moving = in_seg & ~iv_stop
    out, k0, acc, before = [], None, 0.0, 0.0
    for k in range(cs, summit_c):
        if not moving[k]:
            continue
        if k0 is None:
            k0 = k
        acc += dt[k]
        if acc < win_s:
            continue
        sel = np.zeros(len(dt), dtype=bool)
        sel[k0:k + 1] = True
        sel &= moving
        secs = float(dt[sel].sum())
        g, lo, h = float(gain_i[sel].sum()), float(loss_i[sel].sum()), float(dist_i[sel].sum())
        chord = math.hypot(xs[k + 1] - xs[k0], ys[k + 1] - ys[k0])
        h0, h1 = hr[:-1][sel], hr[1:][sel]
        ok = np.isfinite(h0) & np.isfinite(h1)
        out.append({
            "t0": float(t[k0]), "t1": float(t[k + 1]),
            "e0": _f(ele[k0]), "e1": _f(ele[k + 1]),
            "vam": g / secs * 3600.0,
            "mph": h / secs * A.FTPS_TO_MPH,
            "grade": (g - lo) / h if h > 50 else None,
            "winding": h / chord if chord > 30 else None,
            "hr": float(np.average(0.5 * (h0[ok] + h1[ok]), weights=dt[sel][ok])) if ok.any() else None,
            "moving_min": secs / 60.0,
            "elapsed_min": float(t[k + 1] - t[k0]) / 60.0,
            "filled": bool(filled[sel].mean() > 0.5),
            "hours_in": before / 3600.0,
        })
        before += secs
        k0, acc = None, 0.0
    return out


def _cached(climb):
    cache = climb.gpx_path.parent / "windows.json"
    try:
        j = json.loads(cache.read_text())
        if j.get("key") == _code_key():
            return j["windows"]
    except (FileNotFoundError, ValueError, KeyError):
        pass
    return None


def _start_hour(climb):
    try:
        hh, mm = climb.detail["start_local"].split(":")
        return int(hh) + int(mm) / 60.0
    except (KeyError, ValueError):
        return None


def windows(climbs, workers=None):
    """Windows for the ascents among `climbs`, with climb context and terrain labels attached."""
    climbs = [c for c in climbs if c.kind == "ascent"]
    todo = [c for c in climbs if _cached(c) is None]
    if todo:
        n = workers or min(8, os.cpu_count() or 2)
        print(f"computing windows for {len(todo)} climbs (cached afterwards)…", flush=True)
        with ProcessPoolExecutor(max_workers=n) as pool:
            for c, ws in zip(todo, pool.map(compute_windows, [c.gpx_path for c in todo])):
                (c.gpx_path.parent / "windows.json").write_text(json.dumps({"key": _code_key(), "windows": ws}))
    out = []
    for c in climbs:
        for w in _cached(c) or []:
            shares = c.terrain_over(w["t0"], w["t1"])
            terrain, share = max(shares.items(), key=lambda kv: kv[1]) if shares else (None, 0.0)
            out.append({
                **w,
                "climb": c.id, "name": c.name, "date": c.date, "pack": c.pack, "body": c.body,
                "load": (c.body + c.pack) / c.body,
                "mid": 0.5 * ((w["e0"] or 0) + (w["e1"] or 0)),
                "start_h": _start_hour(c),
                "reviewed": c.reviewed,
                "terrain": terrain if share >= MIN_SHARE else ("mixed" if terrain is not None else None),
                "terrain_share": share,
                "effort": c.labels.get("effort"), "footwear": c.labels.get("footwear"),
            })
    return out
