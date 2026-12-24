#!/usr/bin/env python3
"""
Alpine Climbing Fitness Analyzer v3

Fixes vs v2
- vertical_bins no longer aborts the whole climb if the first bin hits an
  approach-road downhill (this is why Sperry Peak returned MovingVAM = 0).
- Leading bogus elevations (0 ft GPS/baro dropouts, e.g. Mt. Angeles) are
  stripped before analysis.
- Initial downhill to the true climb start is skipped so bins begin at the
  low point, not the parking-lot elevation.
- Moving VAM always has a fallback from raw positive gain if bins are sparse.
- Rest periods are printed.
- Time- and rest-aware cardiac drift / aerobic decoupling.

Metrics
- Moving VAM excludes detected rests
- Efficiency = moving VAM / mean moving HR
- Load-normalized VAM (linear / quadratic / power)
- Cardiac drift: late vs early half of moving ascent (split on vertical gain)
- Decoupling: percent change in HR cost per unit VAM
"""

import argparse
import logging
import warnings
from datetime import datetime
from math import atan2, cos, radians, sin, sqrt
from pathlib import Path
from zoneinfo import ZoneInfo

import numpy as np
from lxml import etree
from scipy.signal import savgol_filter

warnings.filterwarnings("ignore")

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s - %(levelname)s - %(message)s",
    handlers=[logging.StreamHandler()],
)
logger = logging.getLogger(__name__)

LOCAL_TZ = ZoneInfo("America/Los_Angeles")


def haversine_ft(lat1, lon1, lat2, lon2):
    R = 20902231.0
    dlat = radians(lat2 - lat1)
    dlon = radians(lon2 - lon1)
    a = sin(dlat / 2) ** 2 + cos(radians(lat1)) * cos(radians(lat2)) * sin(dlon / 2) ** 2
    return 2 * R * atan2(sqrt(a), sqrt(max(0.0, 1 - a)))


def load_gpx(filepath):
    tree = etree.parse(filepath)
    root = tree.getroot()
    ns = {
        "gpx": "http://www.topografix.com/GPX/1/1",
        "gpxtpx": "http://www.garmin.com/xmlschemas/TrackPointExtension/v1",
    }
    points = []
    for trkpt in root.findall(".//gpx:trkpt", ns):
        lat = float(trkpt.get("lat"))
        lon = float(trkpt.get("lon"))
        ele_elem = trkpt.find("gpx:ele", ns)
        time_elem = trkpt.find("gpx:time", ns)
        hr_elem = trkpt.find(".//gpxtpx:hr", ns)
        if ele_elem is None or time_elem is None:
            continue
        ele = float(ele_elem.text) * 3.28084
        t = datetime.fromisoformat(time_elem.text.replace("Z", "+00:00"))
        hr = int(hr_elem.text) if hr_elem is not None else None
        points.append({"lat": lat, "lon": lon, "ele": ele, "time": t, "hr": hr})
    return points


def strip_bad_start_elevation(points, min_good_ft=400, min_consecutive=8):
    """Drop leading 0-ft / dropout GPS points (Mt. Angeles style)."""
    n = len(points)
    for i in range(n - min_consecutive):
        if all(points[j]["ele"] >= min_good_ft for j in range(i, i + min_consecutive)):
            if i:
                logger.info("Stripped %d leading low-elevation points", i)
            return points[i:]
    return points


def trim_start(points, min_ele=150, min_consecutive=6):
    n = len(points)
    for i in range(n - min_consecutive):
        if all(points[j]["ele"] > min_ele for j in range(i, i + min_consecutive)):
            return i
    return 0


def trim_end_car(points, speed_thresh_mph=12.0, window_sec=30):
    n = len(points)
    if n < 60:
        return n - 1
    i = n - 1
    while i > 40:
        j = i
        while j > 0 and (points[i]["time"] - points[j]["time"]).total_seconds() < window_sec:
            j -= 1
        if i - j < 8:
            i -= 1
            continue
        dist = 0.0
        for k in range(j, i):
            dist += haversine_ft(
                points[k]["lat"], points[k]["lon"],
                points[k + 1]["lat"], points[k + 1]["lon"],
            )
        dt = (points[i]["time"] - points[j]["time"]).total_seconds()
        if dt > 8:
            speed = (dist / dt) * 0.681818
            if speed > speed_thresh_mph:
                i = j
                continue
            return i
        i -= 1
    return n - 1


def smooth_elevation(eles, window=15):
    try:
        w = min(window, len(eles) if len(eles) % 2 == 1 else len(eles) - 1)
        if w < 5:
            w = 5
        return savgol_filter(eles, w, 2)
    except Exception:
        return eles.copy()


def detect_rests(
    points,
    time_gap_threshold=90,
    min_rest_duration=120,
    max_horiz_ft=25,
    max_elev_ft=12,
    merge_gap_sec=180,
):
    rests = []
    n = len(points)
    if n < 10:
        return rests

    i = 0
    while i < n:
        if i > 0:
            dt = (points[i]["time"] - points[i - 1]["time"]).total_seconds()
            if dt > time_gap_threshold:
                rests.append((i - 1, i))
                i += 1
                continue

        if i < n - 8:
            start_lat = points[i]["lat"]
            start_lon = points[i]["lon"]
            start_ele = points[i]["ele"]
            start_time = points[i]["time"]
            j = i + 1
            while j < n:
                horiz = haversine_ft(start_lat, start_lon, points[j]["lat"], points[j]["lon"])
                d_ele = abs(points[j]["ele"] - start_ele)
                dt = (points[j]["time"] - start_time).total_seconds()
                if horiz > max_horiz_ft or d_ele > max_elev_ft or dt > 1200:
                    break
                j += 1
            if j > i + 4:
                dt_total = (points[j - 1]["time"] - start_time).total_seconds()
                if dt_total >= min_rest_duration:
                    rests.append((i, j - 1))
                    i = j
                    continue
        i += 1

    if not rests:
        return rests

    merged = []
    cur_start, cur_end = rests[0]
    for start, end in rests[1:]:
        gap = (points[start]["time"] - points[cur_end]["time"]).total_seconds()
        if gap <= merge_gap_sec:
            cur_end = max(cur_end, end)
        else:
            merged.append((cur_start, cur_end))
            cur_start, cur_end = start, end
    merged.append((cur_start, cur_end))
    return merged


def find_climb_start(points, min_drop_ft=40, look_ahead=2500):
    """Skip an opening downhill (Sperry / Barlow Pass road) before binning."""
    if len(points) < 30:
        return 0
    start = points[0]["ele_s"]
    min_i = 0
    min_e = start
    limit = min(len(points) - 1, look_ahead)
    for i in range(limit):
        e = points[i]["ele_s"]
        if e < min_e:
            min_e = e
            min_i = i
        # stop hunting if we have already climbed well above the start
        if e > start + 150 and min_i > 0:
            break
    if start - min_e >= min_drop_ft:
        logger.info(
            "Climb start shifted %d points (%.0f -> %.0f ft) to skip approach downhill",
            min_i, start, min_e,
        )
        return min_i
    return 0


def find_summit_partition(points, near_peak_ft=100):
    if len(points) < 30:
        peak = int(np.argmax([p["ele_s"] for p in points]))
        return peak, peak

    eles = np.array([p["ele_s"] for p in points])
    max_ele = float(eles.max())
    target = max_ele - near_peak_ft

    approach_idx = None
    for i, e in enumerate(eles):
        if e >= target:
            approach_idx = i
            break
    if approach_idx is None:
        approach_idx = int(np.argmax(eles))

    remaining = eles[approach_idx:]
    local_max_offset = int(np.argmax(remaining))
    summit_arrival_idx = approach_idx + local_max_offset

    descent_start = summit_arrival_idx
    window = 25
    for i in range(summit_arrival_idx + 5, len(eles) - window):
        future_mean = np.mean(eles[i:i + window])
        if future_mean < (max_ele - 120) and eles[i] < (max_ele - 80):
            descent_start = i
            break
    else:
        descent_start = min(summit_arrival_idx + 10, len(eles) - 1)
    return summit_arrival_idx, descent_start


def positive_gain(seg, key="ele_s"):
    g = 0.0
    if not seg:
        return 0.0
    prev = seg[0][key]
    for p in seg[1:]:
        d = p[key] - prev
        if d > 0:
            g += d
        prev = p[key]
    return g


def mark_rests(points, rests):
    for p in points:
        p["is_rest"] = False
    for a, b in rests:
        lo = max(0, min(a, len(points) - 1))
        hi = max(0, min(b, len(points) - 1))
        if hi >= lo:
            for k in range(lo, hi + 1):
                points[k]["is_rest"] = True


def moving_seconds(seg, i, j):
    """Elapsed seconds between i and j minus rest stretches."""
    if j <= i:
        return 0.0
    total = 0.0
    prev_t = seg[i]["time"]
    prev_rest = bool(seg[i].get("is_rest"))
    for k in range(i + 1, j + 1):
        t = seg[k]["time"]
        rest = bool(seg[k].get("is_rest"))
        if not prev_rest and not rest:
            total += (t - prev_t).total_seconds()
        prev_t = t
        prev_rest = rest
    return max(total, 0.0)


def clip_ascent_before_summit_rest(points, summit_idx, rests, near_peak_ft=80, min_rest_s=90):
    """If the high point is a sit, end ascent when that rest starts."""
    if not rests:
        return summit_idx
    max_ele = points[summit_idx]["ele_s"]
    for a, b in rests:
        if b <= a or a > summit_idx:
            continue
        mid_ele = 0.5 * (points[max(0, a)]["ele_s"] + points[min(len(points) - 1, b)]["ele_s"])
        dur = (points[min(b, len(points) - 1)]["time"] - points[max(0, a)]["time"]).total_seconds()
        if dur >= min_rest_s and mid_ele >= max_ele - near_peak_ft:
            logger.info("Truncating ascent at summit rest starting idx %d (was %d)", a, summit_idx)
            return max(0, a)
    return summit_idx


def vertical_bins(seg, direction="up", bin_ft=100):
    """
    Build consecutive elevation bins using moving time only.

    Rest points are skipped. A bin ends on the last moving point that reaches
    the elevation target, and dt excludes detected rests. A downhill dip no
    longer aborts later bins.
    """
    if len(seg) < 10:
        return []
    bins = []
    i = 0
    n = len(seg)
    guard = 0
    while i < n - 5 and guard < n + 5:
        guard += 1
        while i < n - 5 and seg[i].get("is_rest"):
            i += 1
        if i >= n - 5:
            break
        start_ele = seg[i]["ele_s"]
        target = start_ele + bin_ft if direction == "up" else start_ele - bin_ft
        j = i + 1
        reached = False
        reverse_at = None
        while j < n:
            resting = bool(seg[j].get("is_rest"))
            if direction == "up" and seg[j]["ele_s"] >= target and not resting:
                reached = True
                break
            if direction == "down" and seg[j]["ele_s"] <= target and not resting:
                reached = True
                break
            if direction == "up" and not resting and seg[j]["ele_s"] < start_ele - 60:
                reverse_at = j
                break
            if direction == "down" and not resting and seg[j]["ele_s"] > start_ele + 60:
                reverse_at = j
                break
            j += 1

        if not reached:
            if reverse_at is not None:
                i = max(i + 1, reverse_at)
                continue
            break

        end = j
        gain = abs(seg[end]["ele_s"] - seg[i]["ele_s"])
        dt = moving_seconds(seg, i, end)
        if dt < 15 or gain < max(40.0, 0.5 * bin_ft):
            i = end
            continue
        hrs = [
            p["hr"] for p in seg[i:end + 1]
            if p["hr"] is not None and not p.get("is_rest")
        ]
        if not hrs:
            hrs = [p["hr"] for p in seg[i:end + 1] if p["hr"] is not None]
        rate = (gain / dt) * 3600.0
        bins.append({
            "start_ele": seg[i]["ele_s"],
            "end_ele": seg[j]["ele_s"],
            "mid_ele": (seg[i]["ele_s"] + seg[j]["ele_s"]) / 2,
            "gain": gain,
            "time_min": dt / 60.0,
            "rate": rate,
            "avg_hr": float(np.mean(hrs)) if hrs else None,
            "hr_std": float(np.std(hrs)) if hrs and len(hrs) > 1 else None,
            "start_idx": i,
            "end_idx": end,
        })
        i = end

    # Remainder: last incomplete bin of moving gain up to the clip point
    last_moving = n - 1
    while last_moving > 0 and seg[last_moving].get("is_rest"):
        last_moving -= 1
    if bins and last_moving > i:
        start_ele = seg[i]["ele_s"]
        end_ele = seg[last_moving]["ele_s"]
        gain = abs(end_ele - start_ele)
        dt = moving_seconds(seg, i, last_moving)
        if dt >= 15 and gain >= 80:
            hrs = [
                p["hr"] for p in seg[i:last_moving + 1]
                if p["hr"] is not None and not p.get("is_rest")
            ]
            bins.append({
                "start_ele": start_ele,
                "end_ele": end_ele,
                "mid_ele": (start_ele + end_ele) / 2,
                "gain": gain,
                "time_min": dt / 60.0,
                "rate": (gain / dt) * 3600.0,
                "avg_hr": float(np.mean(hrs)) if hrs else None,
                "hr_std": float(np.std(hrs)) if hrs and len(hrs) > 1 else None,
                "start_idx": i,
                "end_idx": last_moving,
            })
    return bins


def rest_time_in_window(points, rests, i0, i1):
    total = 0.0
    for a, b in rests:
        if b <= a:
            continue
        lo = max(a, i0)
        hi = min(b, i1)
        if hi > lo:
            total += (points[hi]["time"] - points[lo]["time"]).total_seconds()
    return total


def cardiac_drift(points, rests, i0, i1):
    """
    Split the moving ascent by cumulative vertical gain (50/50).
    Rests are excluded from both time and HR averages.
    """
    rest_mask = np.zeros(len(points), dtype=bool)
    for a, b in rests:
        lo = max(0, a)
        hi = min(len(points) - 1, b)
        if hi >= lo:
            rest_mask[lo:hi + 1] = True

    moving = [i for i in range(i0, i1 + 1) if not rest_mask[i]]
    if len(moving) < 40:
        moving = list(range(i0, i1 + 1))
    if len(moving) < 20:
        return None

    gains = []
    prev = points[moving[0]]["ele_s"]
    acc = 0.0
    for i in moving:
        e = points[i]["ele_s"]
        if e > prev:
            acc += e - prev
        prev = e
        gains.append(acc)
    total_gain = gains[-1]
    if total_gain < 200:
        return None

    mid_gain = total_gain * 0.5
    split_k = next((k for k, g in enumerate(gains) if g >= mid_gain), len(moving) // 2)
    split_k = min(max(split_k, 10), len(moving) - 10)

    def half(idxs):
        g = 0.0
        prev_e = points[idxs[0]]["ele_s"]
        for i in idxs[1:]:
            de = points[i]["ele_s"] - prev_e
            if de > 0:
                g += de
            prev_e = points[i]["ele_s"]
        elapsed = (points[idxs[-1]]["time"] - points[idxs[0]]["time"]).total_seconds()
        rest_s = rest_time_in_window(points, rests, idxs[0], idxs[-1])
        moving_s = max(elapsed - rest_s, 30.0)
        vam = g / (moving_s / 3600.0)
        hrs = [points[i]["hr"] for i in idxs if points[i]["hr"] and not rest_mask[i]]
        if not hrs:
            hrs = [points[i]["hr"] for i in idxs if points[i]["hr"]]
        hr = float(np.mean(hrs)) if hrs else None
        return {
            "gain": g,
            "moving_h": moving_s / 3600.0,
            "vam": vam,
            "hr": hr,
            "eff": (vam / hr) if hr else None,
            "start": points[idxs[0]]["time"],
            "end": points[idxs[-1]]["time"],
        }

    early = half(moving[:split_k + 1])
    late = half(moving[split_k:])
    decoupling = None
    hr_drift = None
    if early["hr"] and late["hr"] and early["vam"] > 0 and late["vam"] > 0:
        early_cost = early["hr"] / early["vam"]
        late_cost = late["hr"] / late["vam"]
        decoupling = (late_cost / early_cost - 1.0) * 100.0
        hr_drift = (late["hr"] / early["hr"] - 1.0) * 100.0

    return {
        "early": early,
        "late": late,
        "hr_drift_pct": hr_drift,
        "decoupling_pct": decoupling,
        "note": (
            "Split on 50% of moving ascent gain. Rest time excluded from VAM "
            "and from mean HR. Decoupling is % change in HR per unit VAM; "
            "on technical group climbs late VAM often drops from terrain/pace, "
            "so HR drift is the cleaner cardiac number."
        ),
    }


def run_sanity_checks(result):
    checks = []
    if result.get("moving_vam", 0) <= 0:
        checks.append("ERROR: MovingVAM is zero or negative")
    elif result["moving_vam"] > 4000:
        checks.append("WARNING: MovingVAM very high (>4000 ft/hr)")
    elif result["moving_vam"] < 300:
        checks.append("WARNING: MovingVAM very low (<300 ft/hr)")

    if result.get("pack_weight_ascent", 0) > 0:
        if result.get("load_normalized_vam", 0) <= result.get("moving_vam", 0):
            checks.append("WARNING: LoadNormVAM not higher than MovingVAM despite carrying pack")

    moving_hr = result.get("moving_hr", 0)
    rest_hr = result.get("rest_hr", 0)
    if moving_hr > 0 and (rest_hr / (moving_hr + rest_hr)) > 0.4:
        checks.append("WARNING: Rest time > 40% of total time")

    if result.get("max_ele", 0) > 5000 and result.get("high_vam") is None:
        checks.append("WARNING: High elevation climb but no high_vam calculated")

    if result.get("num_rests", 0) > 15:
        checks.append("WARNING: Very high number of rests detected (>15)")

    if result.get("total_elapsed_hr", 0) < 0.5:
        checks.append("WARNING: Very short activity (<0.5 hours)")

    for check in checks:
        if check.startswith("ERROR"):
            logger.error(check)
        else:
            logger.warning(check)
    if not checks:
        logger.info("All sanity checks passed")
    return checks


def local_time(t):
    try:
        return t.astimezone(LOCAL_TZ)
    except Exception:
        return t


def analyze(filepath, label=None, pack_weight_ascent=0, pack_weight_descent=0,
            body_weight=165, bin_ft=250):
    points = load_gpx(filepath)
    if len(points) < 50:
        return None

    points = strip_bad_start_elevation(points)
    s = trim_start(points)
    e = trim_end_car(points)
    points = points[s:e + 1]
    if len(points) < 40:
        logger.warning("Too few points after trimming: %d", len(points))
        return None

    eles = np.array([p["ele"] for p in points])
    smooth = smooth_elevation(eles)
    for i, p in enumerate(points):
        p["ele_s"] = float(smooth[i])

    rests = detect_rests(points)
    mark_rests(points, rests)
    summit_arrival_idx, descent_start_idx = find_summit_partition(points, near_peak_ft=100)
    summit_arrival_idx = clip_ascent_before_summit_rest(points, summit_arrival_idx, rests)
    climb_start = find_climb_start(points[:summit_arrival_idx + 1])

    ascent = points[climb_start:summit_arrival_idx + 1]
    descent = points[descent_start_idx:]
    peak_idx = summit_arrival_idx

    rest_time = rest_time_in_window(points, rests, climb_start, peak_idx) / 3600.0
    ascent_rests = sum(
        1 for a, b in rests if b > a and a < peak_idx and a >= climb_start
    )

    total_time = (points[-1]["time"] - points[0]["time"]).total_seconds() / 3600.0
    ascent_total_time = (points[peak_idx]["time"] - points[climb_start]["time"]).total_seconds() / 3600.0
    moving_time = max(ascent_total_time - rest_time, 0.01)

    logger.info(
        "Summit arrival idx %d, descent start %d, climb start %d",
        summit_arrival_idx, descent_start_idx, climb_start,
    )
    logger.info(
        "Ascent %.2fh, rests %d, rest %.2fh, moving %.2fh",
        ascent_total_time, ascent_rests, rest_time, moving_time,
    )

    up_bins = vertical_bins(ascent, "up", bin_ft)
    down_bins = vertical_bins(descent, "down", bin_ft)

    def stats(bins):
        if not bins:
            return {}
        rates = [b["rate"] for b in bins]
        hrs = [b["avg_hr"] for b in bins if b["avg_hr"] is not None]
        efficiencies = [
            b["rate"] / b["avg_hr"]
            for b in bins
            if b.get("avg_hr") and b["avg_hr"] > 0
        ]
        return {
            "n": len(bins),
            "mean_rate": int(np.mean(rates)),
            "median_rate": int(np.median(rates)),
            "mean_hr": int(np.mean(hrs)) if hrs else None,
            "total_gain": int(sum(b["gain"] for b in bins)),
            "mean_efficiency": round(float(np.mean(efficiencies)), 2) if efficiencies else None,
        }

    up = stats(up_bins)
    down = stats(down_bins)

    raw_gain = positive_gain(ascent)
    bin_gain = up.get("total_gain", 0) or 0
    total_ascent_gain = bin_gain if bin_gain >= 0.6 * raw_gain else raw_gain
    moving_vam = int(total_ascent_gain / moving_time) if moving_time > 0 else 0

    load_factor_linear = (body_weight + pack_weight_ascent) / body_weight
    load_norm_linear = int(moving_vam * load_factor_linear)

    ratio = pack_weight_ascent / body_weight if body_weight > 0 else 0
    load_factor_quad = 1 + ratio * (1 + 1.0 * ratio)
    load_norm_quad = int(moving_vam * load_factor_quad)

    if pack_weight_ascent > 0:
        load_factor_power = 1 + (pack_weight_ascent / body_weight) ** 1.36
    else:
        load_factor_power = 1.0
    load_norm_power = int(moving_vam * load_factor_power)
    load_normalized_vam = load_norm_linear

    low = [b for b in up_bins if b["mid_ele"] < 3000]
    mid = [b for b in up_bins if 3000 <= b["mid_ele"] <= 4000]
    high = [b for b in up_bins if b["mid_ele"] > 4000]

    def band_vam(b):
        return int(np.mean([x["rate"] for x in b])) if b else None

    down_quality = None
    if down.get("mean_rate") and down.get("mean_hr"):
        down_quality = round(down["mean_rate"] * (down["mean_hr"] / 100), 1)

    drift = cardiac_drift(points, rests, climb_start, peak_idx)

    hrs_moving = []
    rest_mask = np.zeros(len(points), dtype=bool)
    for a, b in rests:
        rest_mask[max(0, a):min(len(points) - 1, b) + 1] = True
    for i in range(climb_start, peak_idx + 1):
        if points[i]["hr"] and not rest_mask[i]:
            hrs_moving.append(points[i]["hr"])
    mean_moving_hr = int(np.mean(hrs_moving)) if hrs_moving else up.get("mean_hr")
    economy = round(moving_vam / mean_moving_hr, 2) if mean_moving_hr else None
    load_economy = round(load_norm_linear / mean_moving_hr, 2) if mean_moving_hr else None

    rest_log = []
    for a, b in rests:
        if b <= a:
            continue
        dur_min = (points[b]["time"] - points[a]["time"]).total_seconds() / 60.0
        mid_ele = 0.5 * (points[a]["ele_s"] + points[b]["ele_s"])
        if b <= peak_idx:
            phase = "ascent"
        elif a >= descent_start_idx:
            phase = "descent"
        else:
            phase = "summit"
        rest_log.append({
            "phase": phase,
            "start": local_time(points[a]["time"]).strftime("%H:%M:%S"),
            "end": local_time(points[b]["time"]).strftime("%H:%M:%S"),
            "min": round(dur_min, 1),
            "ele": int(mid_ele),
        })

    result = {
        "file": str(filepath),
        "label": label or Path(filepath).stem,
        "pack_weight_ascent": pack_weight_ascent,
        "pack_weight_descent": pack_weight_descent,
        "body_weight": body_weight,
        "bin_ft": bin_ft,
        "date": local_time(points[0]["time"]).strftime("%Y-%m-%d"),
        "max_ele": int(max(p["ele_s"] for p in points)),
        "total_elapsed_hr": round(total_time, 2),
        "rest_hr": round(rest_time, 2),
        "moving_hr": round(moving_time, 2),
        "ascent_hr": round(ascent_total_time, 2),
        "moving_vam": moving_vam,
        "elapsed_vam": int(total_ascent_gain / ascent_total_time) if ascent_total_time else 0,
        "raw_gain": int(raw_gain),
        "bin_gain": int(bin_gain),
        "load_normalized_vam": load_normalized_vam,
        "load_norm_linear": load_norm_linear,
        "load_norm_quad": load_norm_quad,
        "load_norm_power": load_norm_power,
        "mean_moving_hr": mean_moving_hr,
        "economy": economy,
        "load_economy": load_economy,
        "ascent": up,
        "descent": down,
        "descent_quality_proxy": down_quality,
        "low_vam": band_vam(low),
        "mid_vam": band_vam(mid),
        "high_vam": band_vam(high),
        "num_rests": len(rests),
        "up_bins": up_bins,
        "down_bins": down_bins,
        "rest_log": rest_log,
        "drift": drift,
    }
    result["sanity_issues"] = run_sanity_checks(result)
    return result


def analyze_multiple(filepaths, pack_weight_ascent=0, body_weight=165, bin_ft=250):
    results = []
    for fp in filepaths:
        r = analyze(
            fp,
            pack_weight_ascent=pack_weight_ascent,
            body_weight=body_weight,
            bin_ft=bin_ft,
        )
        if r:
            results.append(r)
    results.sort(key=lambda x: x["date"])
    for i in range(1, len(results)):
        prev_date = datetime.strptime(results[i - 1]["date"], "%Y-%m-%d")
        curr_date = datetime.strptime(results[i]["date"], "%Y-%m-%d")
        if (curr_date - prev_date).days == 1:
            results[i]["consecutive_day"] = True
            results[i]["fatigue_note"] = "Possible residual fatigue from previous day"
        else:
            results[i]["consecutive_day"] = False
    return results


def print_summary(results, show_rests=True, show_bins=False):
    hdr = (
        f"{'Date':<11} {'Climb':<22} {'Pk':>3} {'MovVAM':>7} {'Lin':>5} "
        f"{'HR':>4} {'Eff':>5} {'LdEff':>5} {'Drift%':>7} {'Decoup%':>8} {'Rests':>5}"
    )
    print(hdr)
    print("-" * len(hdr))
    for r in results:
        drift = r.get("drift") or {}
        hr_d = drift.get("hr_drift_pct")
        dec = drift.get("decoupling_pct")
        print(
            f"{r['date']:<11} {r['label'][:22]:<22} {r.get('pack_weight_ascent', 0):>3} "
            f"{r['moving_vam']:>7} {r.get('load_norm_linear', r.get('load_normalized_vam', 0)):>5} "
            f"{str(r.get('mean_moving_hr') or '-'):>4} "
            f"{r.get('economy') or 0:>5.2f} {r.get('load_economy') or 0:>5.2f} "
            f"{(f'{hr_d:.1f}' if hr_d is not None else '-'):>7} "
            f"{(f'{dec:.1f}' if dec is not None else '-'):>8} "
            f"{r['num_rests']:>5}"
        )

    for r in results:
        print()
        print(f"=== {r['label']}  {r['date']}  pack={r.get('pack_weight_ascent', 0)} lb ===")
        print(
            f"  max {r['max_ele']} ft   elapsed {r['total_elapsed_hr']:.2f} h   "
            f"ascent {r.get('ascent_hr', 0):.2f} h   moving {r['moving_hr']:.2f} h   "
            f"rest {r['rest_hr']:.2f} h"
        )
        print(
            f"  gain raw {r.get('raw_gain', 0)} / bins {r.get('bin_gain', 0)}   "
            f"elapsed VAM {r.get('elapsed_vam', 0)}   moving VAM {r['moving_vam']}"
        )
        print(
            f"  load-norm lin/quad/pow {r.get('load_norm_linear')} / "
            f"{r.get('load_norm_quad')} / {r.get('load_norm_power')}"
        )
        print(
            f"  low/mid/high VAM {r.get('low_vam')} / {r.get('mid_vam')} / {r.get('high_vam')}"
        )
        if r.get("sanity_issues"):
            for issue in r["sanity_issues"]:
                print(f"  {issue}")

        drift = r.get("drift")
        if drift and drift.get("early") and drift.get("late"):
            e, l = drift["early"], drift["late"]
            print("  Cardiac drift (moving-gain split, rests excluded)")
            print(
                f"    early  VAM {e['vam']:.0f}  HR {e['hr']:.0f}  eff {e['eff']:.2f}  "
                f"{local_time(e['start']).strftime('%H:%M')}–{local_time(e['end']).strftime('%H:%M')}"
            )
            print(
                f"    late   VAM {l['vam']:.0f}  HR {l['hr']:.0f}  eff {l['eff']:.2f}  "
                f"{local_time(l['start']).strftime('%H:%M')}–{local_time(l['end']).strftime('%H:%M')}"
            )
            print(
                f"    HR drift {drift['hr_drift_pct']:.1f}%   "
                f"decoupling {drift['decoupling_pct']:.1f}%"
            )

        if show_rests and r.get("rest_log"):
            print("  Rests")
            for i, rest in enumerate(r["rest_log"], 1):
                print(
                    f"    {i:02d} {rest['phase']:<8} {rest['start']}–{rest['end']}  "
                    f"{rest['min']:5.1f} min  ~{rest['ele']} ft"
                )

        if show_bins and r.get("up_bins"):
            print(f"  Ascent {r.get('bin_ft', 250)}-ft bins")
            for b in r["up_bins"]:
                hr = f"{b['avg_hr']:.0f}" if b.get("avg_hr") else "-"
                print(
                    f"    {b['start_ele']:5.0f}->{b['end_ele']:5.0f}  "
                    f"{b['time_min']:5.1f} min  {b['rate']:5.0f} ft/h  HR {hr}"
                )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Alpine climbing GPX fitness analyzer v3")
    parser.add_argument("gpx", nargs="+", help="GPX file(s)")
    parser.add_argument("--pack", type=int, default=None, help="Pack weight in lbs")
    parser.add_argument("--pack-ascent", type=int, default=None)
    parser.add_argument("--pack-descent", type=int, default=None)
    parser.add_argument("--body", type=int, default=165, help="Body weight in lbs")
    parser.add_argument("--bin-ft", type=int, default=250, help="Vertical bin size in feet")
    parser.add_argument("--bins", action="store_true", help="Print ascent bins")
    parser.add_argument("--no-rests", action="store_true", help="Hide rest log")
    args = parser.parse_args()

    pack_ascent = (
        args.pack_ascent if args.pack_ascent is not None
        else (args.pack if args.pack is not None else 0)
    )
    pack_descent = (
        args.pack_descent if args.pack_descent is not None
        else (args.pack if args.pack is not None else 0)
    )

    if len(args.gpx) == 1:
        r = analyze(
            args.gpx[0],
            pack_weight_ascent=pack_ascent,
            pack_weight_descent=pack_descent,
            body_weight=args.body,
            bin_ft=args.bin_ft,
        )
        if r:
            print_summary([r], show_rests=not args.no_rests, show_bins=args.bins)
        else:
            print("Analysis failed")
    else:
        results = analyze_multiple(
            args.gpx,
            pack_weight_ascent=pack_ascent,
            body_weight=args.body,
            bin_ft=args.bin_ft,
        )
        print_summary(results, show_rests=not args.no_rests, show_bins=args.bins)
