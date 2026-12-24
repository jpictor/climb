#!/usr/bin/env python3
"""
Alpine Climbing Fitness Analyzer v4: frozen reference copy.

This is the v4 analyzer exactly as it was before v5 added pause filling and
GPS-wander-free distance. It is kept, like v3, so old and new results can be
compared side by side; nothing else imports it. The live analyzer is
app/backend/climb_core/analyzer.py (run it with src/alpine_fitness_analyzer_v5.py).

    python src/alpine_fitness_analyzer_v4.py test-data/*.gpx --pack-from-name

Packaging notes for the app
- Depends only on numpy, defusedxml and tzdata (no scipy, no lxml), so it
  fits a plain Lambda zip. Savitzky-Golay smoothing and the median filter are
  numpy re-implementations that match scipy's savgol_filter (mode="interp")
  and median_filter (mode="nearest").
- GPX is untrusted input in the app, so it is parsed with defusedxml
  (no entity expansion, no external entities). analyze() accepts a path or
  raw bytes, and refuses tracks with more than MAX_TRACK_POINTS points.
- Local times use a per-call IANA time zone (the user's setting) instead of a
  fixed Pacific zone.
- analyze(..., include_profile=True) adds a downsampled track for charts.

Fixes vs v3 (from the v3 correctness assessment)
- Recording pauses and elevation dropouts split the track into segments.
  Smoothing runs per segment, and gain is never credited across a pause, a
  dropout or a stop, so VAM's gain and time always come from the same
  intervals. Elevation that changes across a pause is reported separately as
  unrecorded gain.
- Bad elevations (exact 0.0 m dropouts, spikes) are masked instead of deleted,
  so their time and distance stay in the activity. Ascents that start without
  elevation are flagged as partial.
- One gain definition: 10-ft hysteresis on smoothed elevation, attributed to
  the intervals where it happened. The v3 bin-vs-raw 0.6 switch is gone.
  Bins, elevation bands and drift halves share that per-interval gain, and
  every aggregate is time-weighted (total gain / total time).
- Stops come from net displacement over a rolling 2-minute window (horizontal
  and vertical), so slow scrambling counts as moving. Stops merge only across
  gaps of 30 s or less.
- Vehicle segments are trimmed at both ends using sustained speed plus heart
  rate, so running down a road is kept and the drive home is not.
- Economy uses heart-rate reserve (VAM per beat above resting HR). Cardiac
  drift is measured at matched VAM with a per-bin regression.
- Load normalization is linear in total mass (vertical work). The undocumented
  quadratic/power variants, the unused descent pack weight and the
  descent "quality" proxy are removed.
- Light comes from the sun's elevation at each sample's time and position
  (NOAA solar equations, offline). An ascent or descent with the sun down
  for at least half its moving time is flagged low-light (headlamp).
- Descent-only tracks, tracks without HR, HR tags in any namespace and
  Python 3.9 timestamp formats are handled. Windows are time-based, not
  point counts, so non-1-Hz recordings behave the same way.
- The climb-start search only skips an *opening* downhill; it stops once the
  track has climbed 150 ft above the start.

Metrics (ascent = climb start to summit arrival, moving intervals only)
- moving_vam        moving gain / moving time (ft/h)
- net_economy       moving VAM / (mean moving HR - resting HR)
- load_vam, load_net_economy   x (body + pack) / body
- drift.matched     HR change per hour of climbing at constant VAM (bpm/h, +/- SE),
                    after a 10-minute warm-up
- drift.decoupling_pct   % change in HR per unit VAM, late vs early half
"""

import argparse
import contextvars
import io
import logging
import re
import sys
from datetime import datetime, timezone
from pathlib import Path
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

import numpy as np
from defusedxml import ElementTree as SafeET

logger = logging.getLogger(__name__)

DEFAULT_TZ = "America/Los_Angeles"
LOCAL_TZ = ZoneInfo(DEFAULT_TZ)            # default when no zone is given
_CURRENT_TZ = contextvars.ContextVar("climb_core_tz", default=LOCAL_TZ)
MAX_TRACK_POINTS = 250_000                 # ~70 h at 1 Hz; bounds CPU and memory per upload
PROFILE_POINTS = 600                       # samples kept for charts in include_profile mode
EARTH_RADIUS_FT = 20902231.0
FT_PER_M = 3.28084
FTPS_TO_MPH = 0.681818

PAUSE_S = 90.0             # gap between samples treated as a recording pause
SMOOTH_S = 15.0            # Savitzky-Golay window (seconds)
GAIN_HYST_FT = 10.0        # hysteresis threshold for gain/loss
SPIKE_FT = 100.0           # deviation from a rolling median that marks a spike
SPIKE_WINDOW_S = 60.0
STEP_FT_PER_S = 15.0       # impossible vertical rate between consecutive samples
BRIDGE_S = 10.0            # masked holes up to this long are interpolated
STOP_WINDOW_S = 120.0      # stop detection window
STOP_MAX_HORIZ_FT = 50.0   # net horizontal displacement over the window
STOP_MAX_VERT_FT = 8.0     # net vertical change over the window
STOP_MERGE_S = 30.0
STOP_MIN_S = 120.0
VEHICLE_WINDOW_S = 30.0
VEHICLE_FAST_MPH = 20.0    # vehicle regardless of HR
VEHICLE_MPH = 5.0          # vehicle if HR is also low
VEHICLE_NO_HR_MPH = 12.0   # vehicle threshold when HR is missing
VEHICLE_MIN_S = 30.0       # minimum vehicle time before an end gets trimmed
NEAR_SUMMIT_FT = 80.0
MIN_ASCENT_GAIN_FT = 300.0
MIN_ASCENT_MOVING_S = 600.0
WARMUP_S = 600.0           # moving time excluded from drift (HR still rising)
BANDS = ((0, 3000, "<3k"), (3000, 5000, "3-5k"), (5000, 7000, "5-7k"), (7000, None, "7k+"))
BAND_MIN_S = 300.0
BAND_MIN_GAIN_FT = 150.0
ALTITUDE_FT = 5000.0       # mean moving elevation above this is tagged "altitude"
DEFAULT_BODY_LB = 165
DEFAULT_REST_HR = 60
DEFAULT_BIN_FT = 250
SUN_DOWN_DEG = -0.833      # geometric sun elevation at sunrise/sunset (refraction + solar disc)
CIVIL_DARK_DEG = -6.0      # end of civil twilight: dark in the open, well past dark under trees
LOW_LIGHT_FRAC = 0.5       # a phase is low-light when the sun is down for >= half its moving time

PACK_RE = re.compile(r"(\d+)\s*_?\s*lbs?(?![a-z])", re.IGNORECASE)
_TIME_RE = re.compile(r"^(?P<base>[^.]*T\d{2}:\d{2}:\d{2})(?P<frac>\.\d+)?(?P<tz>.*)$")


# ----------------------------------------------------------------------------
# helpers
# ----------------------------------------------------------------------------

def haversine_ft(lat1, lon1, lat2, lon2):
    """Great-circle distance in feet (scalars or numpy arrays)."""
    p1, p2 = np.radians(lat1), np.radians(lat2)
    dp = p2 - p1
    dl = np.radians(np.asarray(lon2, dtype=float) - np.asarray(lon1, dtype=float))
    a = np.sin(dp / 2) ** 2 + np.cos(p1) * np.cos(p2) * np.sin(dl / 2) ** 2
    return 2 * EARTH_RADIUS_FT * np.arctan2(np.sqrt(a), np.sqrt(np.maximum(0.0, 1 - a)))


def parse_time(text):
    """ISO-8601 parser that accepts 'Z' and 1-9 digit fractions on Python 3.9+."""
    s = text.strip()
    if s[-1:] in ("Z", "z"):
        s = s[:-1] + "+00:00"
    m = _TIME_RE.match(s)
    if m:
        frac = m.group("frac") or ""
        if frac:
            frac = "." + (frac[1:] + "000000")[:6]
        s = m.group("base") + frac + m.group("tz")
    dt = datetime.fromisoformat(s)
    return dt if dt.tzinfo else dt.replace(tzinfo=timezone.utc)


def resolve_tz(name):
    """ZoneInfo for an IANA name; falls back to the default zone for unknown names."""
    if not name:
        return LOCAL_TZ
    try:
        return ZoneInfo(str(name))
    except (ZoneInfoNotFoundError, ValueError):
        logger.warning("unknown time zone %r, using %s", name, DEFAULT_TZ)
        return LOCAL_TZ


def local_time(dt):
    try:
        return dt.astimezone(_CURRENT_TZ.get())
    except (ValueError, OverflowError):
        return dt


def savgol_smooth(y, window, polyorder=2):
    """
    Savitzky-Golay smoothing, numerically equivalent to
    scipy.signal.savgol_filter(y, window, polyorder) with the default
    mode="interp": the interior uses the least-squares filter weights, and
    the first/last window//2 samples come from a polynomial fit to the
    first/last window.
    """
    y = np.asarray(y, dtype=float)
    n = len(y)
    if window % 2 == 0 or window <= polyorder or n < window:
        raise ValueError("window must be odd, > polyorder and <= len(y)")
    half = window // 2
    offsets = np.arange(-half, half + 1, dtype=float)
    weights = np.linalg.pinv(np.vander(offsets, polyorder + 1, increasing=True))[0]
    out = np.empty(n)
    out[half:n - half] = np.lib.stride_tricks.sliding_window_view(y, window) @ weights
    x = np.arange(window, dtype=float)
    head = np.polyfit(x, y[:window], polyorder)
    tail = np.polyfit(x, y[n - window:], polyorder)
    out[:half] = np.polyval(head, x[:half])
    out[n - half:] = np.polyval(tail, x[window - half:])
    return out


def median_nearest(y, size, chunk=50_000):
    """Running median with edge replication, like scipy.ndimage.median_filter(mode="nearest")."""
    y = np.asarray(y, dtype=float)
    half = size // 2
    padded = np.pad(y, half, mode="edge")
    out = np.empty(len(y))
    for start in range(0, len(y), chunk):
        stop = min(start + chunk, len(y))
        win = np.lib.stride_tricks.sliding_window_view(padded[start:stop + 2 * half], size)
        out[start:stop] = np.median(win, axis=1)
    return out


def solar_elevation_deg(t, lat, lon):
    """
    Geometric solar elevation in degrees (no refraction) for UTC epoch seconds
    and positions, using the NOAA solar calculator equations. Vectorized.
    """
    t = np.asarray(t, dtype=float)
    jd = t / 86400.0 + 2440587.5
    T = (jd - 2451545.0) / 36525.0
    l0 = np.mod(280.46646 + T * (36000.76983 + T * 0.0003032), 360.0)
    m = np.radians(357.52911 + T * (35999.05029 - 0.0001537 * T))
    ecc = 0.016708634 - T * (0.000042037 + 0.0000001267 * T)
    center = (np.sin(m) * (1.914602 - T * (0.004817 + 0.000014 * T))
              + np.sin(2 * m) * (0.019993 - 0.000101 * T) + np.sin(3 * m) * 0.000289)
    omega = np.radians(125.04 - 1934.136 * T)
    app_long = np.radians(l0 + center - 0.00569 - 0.00478 * np.sin(omega))
    obliq0 = 23.0 + (26.0 + (21.448 - T * (46.815 + T * (0.00059 - T * 0.001813))) / 60.0) / 60.0
    obliq = np.radians(obliq0 + 0.00256 * np.cos(omega))
    decl = np.arcsin(np.sin(obliq) * np.sin(app_long))
    y = np.tan(obliq / 2.0) ** 2
    l0r = np.radians(l0)
    eq_time_min = 4.0 * np.degrees(
        y * np.sin(2 * l0r) - 2 * ecc * np.sin(m) + 4 * ecc * y * np.sin(m) * np.cos(2 * l0r)
        - 0.5 * y * y * np.sin(4 * l0r) - 1.25 * ecc * ecc * np.sin(2 * m))
    true_solar_min = np.mod(np.mod(t, 86400.0) / 60.0 + eq_time_min + 4.0 * np.asarray(lon, dtype=float), 1440.0)
    hour_angle = np.radians(true_solar_min / 4.0 - 180.0)
    latr = np.radians(np.asarray(lat, dtype=float))
    cos_zen = np.sin(latr) * np.sin(decl) + np.cos(latr) * np.cos(decl) * np.cos(hour_angle)
    return 90.0 - np.degrees(np.arccos(np.clip(cos_zen, -1.0, 1.0)))


def sun_times(when, lat, lon):
    """Local sunrise and sunset (HH:MM) on the local calendar day of `when` at a position."""
    day = local_time(when)
    start = datetime(day.year, day.month, day.day, tzinfo=LOCAL_TZ).timestamp()
    ts = start + np.arange(0.0, 86400.0 + 60.0, 60.0)
    up = solar_elevation_deg(ts, lat, lon) >= SUN_DOWN_DEG
    rises = np.where(~up[:-1] & up[1:])[0]
    sets = np.where(up[:-1] & ~up[1:])[0]

    def hhmm(k):
        return local_time(datetime.fromtimestamp(ts[k + 1], tz=timezone.utc)).strftime("%H:%M")

    return (hhmm(rises[0]) if len(rises) else None, hhmm(sets[-1]) if len(sets) else None)


def light_breakdown(sun, dt, sel):
    """Moving minutes in daylight / twilight / dark over the selected intervals."""
    total = float(dt[sel].sum())
    if total <= 0:
        return None
    mid = 0.5 * (sun[:-1] + sun[1:])
    day = float(dt[sel & (mid >= SUN_DOWN_DEG)].sum())
    dark = float(dt[sel & (mid < CIVIL_DARK_DEG)].sum())
    return {
        "day_min": round(day / 60.0, 1),
        "twilight_min": round((total - day - dark) / 60.0, 1),
        "dark_min": round(dark / 60.0, 1),
        "sun_down_pct": int(round(100.0 * (total - day) / total)),
    }


def pack_from_name(name):
    """Pack weight in lb parsed from a filename like 'Mt_Si_40_lbs_Pack.gpx' (0 if absent)."""
    m = PACK_RE.search(Path(name).stem)
    return int(m.group(1)) if m else 0


def _odd(n):
    n = int(n)
    return n if n % 2 == 1 else n + 1


def _local_tag(tag):
    return tag.rsplit("}", 1)[-1] if isinstance(tag, str) else ""


def _finite(x):
    return x is not None and np.isfinite(x)


def _builtin(obj):
    """Convert numpy scalars/arrays inside a result to plain Python types."""
    if isinstance(obj, dict):
        return {k: _builtin(v) for k, v in obj.items()}
    if isinstance(obj, (list, tuple)):
        return [_builtin(v) for v in obj]
    if isinstance(obj, np.integer):
        return int(obj)
    if isinstance(obj, np.floating):
        return None if not np.isfinite(obj) else float(obj)
    if isinstance(obj, float) and not np.isfinite(obj):
        return None
    if isinstance(obj, np.ndarray):
        return _builtin(obj.tolist())
    return obj


def _r(x, nd=0):
    """Round, keeping None for missing values."""
    if not _finite(x):
        return None
    return int(round(x)) if nd == 0 else round(float(x), nd)


# ----------------------------------------------------------------------------
# loading
# ----------------------------------------------------------------------------

class GpxError(ValueError):
    """The upload is not a usable GPX track."""


def load_gpx(source):
    """
    Parse track points as (time, lat, lon, ele_ft | None, hr | None).

    `source` is a path or raw bytes. Parsing uses defusedxml, so entity
    expansion and external entities are refused. Namespace-agnostic
    (GPX 1.0/1.1, any TrackPointExtension version). Points without elevation
    are kept so their time and distance still count. HR outside 25-250 bpm is
    treated as missing. Points are sorted by time and duplicate timestamps
    dropped.
    """
    stream = io.BytesIO(source) if isinstance(source, (bytes, bytearray)) else str(source)
    try:
        root = SafeET.parse(stream).getroot()
    except SafeET.ParseError as e:
        raise GpxError(f"not valid XML: {e}") from None
    except Exception as e:  # defusedxml raises its own errors for DTD/entity abuse
        raise GpxError(f"rejected XML: {type(e).__name__}") from None
    if _local_tag(root.tag) != "gpx":
        raise GpxError("not a GPX file")
    rows = []
    for tp in root.iter():
        if _local_tag(tp.tag) != "trkpt":
            continue
        if len(rows) >= MAX_TRACK_POINTS:
            raise GpxError(f"track has more than {MAX_TRACK_POINTS:,} points")
        ele = when = hr = None
        for ch in tp.iter():
            name = _local_tag(ch.tag)
            text = (ch.text or "").strip()
            if not text:
                continue
            try:
                if name == "ele":
                    ele = float(text) * FT_PER_M
                elif name == "time":
                    when = parse_time(text)
                elif name in ("hr", "heartrate"):
                    v = float(text)
                    hr = v if 25.0 <= v <= 250.0 else None
            except ValueError:
                continue
        if when is None:
            continue
        try:
            lat, lon = float(tp.get("lat")), float(tp.get("lon"))
        except (TypeError, ValueError):
            continue
        rows.append((when, lat, lon, ele, hr))
    rows.sort(key=lambda r: r[0])
    out = []
    for r in rows:
        if out and r[0] <= out[-1][0]:
            continue
        out.append(r)
    return out


class Track:
    """Parallel arrays for one recording. Interval k spans points k and k+1."""

    def __init__(self, times, lat, lon, ele, hr):
        self.time = list(times)
        self.t = np.array([x.timestamp() for x in self.time], dtype=float)
        self.lat = np.asarray(lat, dtype=float)
        self.lon = np.asarray(lon, dtype=float)
        self.ele_raw = np.asarray(ele, dtype=float)
        self.hr = np.asarray(hr, dtype=float)

    @classmethod
    def from_rows(cls, rows):
        return cls(
            [r[0] for r in rows], [r[1] for r in rows], [r[2] for r in rows],
            [np.nan if r[3] is None else r[3] for r in rows],
            [np.nan if r[4] is None else r[4] for r in rows],
        )

    def subset(self, a, b):
        return Track(self.time[a:b], self.lat[a:b], self.lon[a:b], self.ele_raw[a:b], self.hr[a:b])

    def __len__(self):
        return len(self.t)


def pause_counts(t):
    """pause_counts[i] = number of recording pauses before point i."""
    return np.concatenate([[0], np.cumsum(np.diff(t) > PAUSE_S)])


def window_end(t, window_s):
    """Index of the first point at least window_s after each point (len(t) if none)."""
    return np.searchsorted(t, t + window_s, side="left")


# ----------------------------------------------------------------------------
# vehicle trimming (both ends)
# ----------------------------------------------------------------------------

def window_speed_mph(trk, window_s):
    """Path speed over the next window_s seconds; NaN if the window hits a pause or the end."""
    n = len(trk)
    speed = np.full(n, np.nan)
    if n < 2:
        return speed
    step = haversine_ft(trk.lat[:-1], trk.lon[:-1], trk.lat[1:], trk.lon[1:])
    cum = np.concatenate([[0.0], np.cumsum(step)])
    j = window_end(trk.t, window_s)
    pc = pause_counts(trk.t)
    i_ok = np.where(j < n)[0]
    j_ok = j[i_ok]
    dt = trk.t[j_ok] - trk.t[i_ok]
    good = (dt > 0) & (pc[j_ok] == pc[i_ok])
    speed[i_ok[good]] = (cum[j_ok[good]] - cum[i_ok[good]]) / dt[good] * FTPS_TO_MPH
    return speed


def classify_motion(trk):
    """
    Per-point class for the next 30 s: F on foot, V vehicle, S stopped/unknown,
    A ambiguous (slow with low HR). Vehicle = >= 20 mph, or >= 5 mph with HR
    below the 10th percentile of this recording's walking HR (12 mph without HR).
    """
    speed = window_speed_mph(trk, VEHICLE_WINDOW_S)
    hr = trk.hr
    cls = np.full(len(trk), "F", dtype="<U1")
    with np.errstate(invalid="ignore"):
        walking = np.isfinite(hr) & (speed >= 1.5) & (speed <= 4.0)
        hr_low = float(np.percentile(hr[walking], 10)) if walking.sum() >= 60 else None
        if hr_low is not None:
            low = np.isfinite(hr) & (hr < hr_low)
            cls[(speed >= 1.0) & (speed < VEHICLE_MPH) & low] = "A"
            cls[(speed >= VEHICLE_MPH) & low] = "V"
            cls[(speed >= VEHICLE_NO_HR_MPH) & ~np.isfinite(hr)] = "V"
        else:
            cls[speed >= VEHICLE_NO_HR_MPH] = "V"
        cls[speed >= VEHICLE_FAST_MPH] = "V"
        cls[~np.isfinite(speed) | (speed < 1.0)] = "S"
    return cls, hr_low


def trim_vehicle(trk):
    """
    Return (start, end) indices to keep. An end is trimmed when it is a run of
    vehicle/stopped/ambiguous samples that contains at least 30 s of vehicle.
    """
    n = len(trk)
    cls, hr_low = classify_motion(trk)
    dur = np.minimum(np.diff(trk.t, append=trk.t[-1]), PAUSE_S)

    def scan(order):
        vehicle_s = 0.0
        for k in order:
            if cls[k] == "F":
                return k, vehicle_s
            if cls[k] == "V":
                vehicle_s += dur[k]
        return None, vehicle_s

    end = n - 1
    k, v = scan(range(n - 1, -1, -1))
    if k is not None and v >= VEHICLE_MIN_S and k > 0:
        end = k
    start = 0
    k, v = scan(range(n))
    if k is not None and v >= VEHICLE_MIN_S and k < end:
        start = k
    return start, end, {
        "start_trim_min": round((trk.t[start] - trk.t[0]) / 60.0, 1),
        "end_trim_min": round((trk.t[-1] - trk.t[end]) / 60.0, 1),
        "walking_hr_p10": _r(hr_low),
    }


# ----------------------------------------------------------------------------
# elevation: mask, bridge, segment, smooth
# ----------------------------------------------------------------------------

def prepare_elevation(trk):
    """
    Mask exact-zero dropouts and spikes, interpolate holes up to 10 s, split
    into segments at pauses / masked runs / impossible steps, and smooth each
    segment separately. Returns (smoothed ele with NaN where masked, segment id
    per point with -1 where masked, reason each segment starts, masked runs,
    quality dict).
    """
    n = len(trk)
    t = trk.t
    ele = trk.ele_raw.copy()
    zero = ele == 0.0
    bad = ~np.isfinite(ele) | zero
    dt_med = max(float(np.median(np.diff(t))) if n > 1 else 1.0, 0.5)
    pc = pause_counts(t)

    spikes = np.zeros(n, dtype=bool)
    w = _odd(max(5, round(SPIKE_WINDOW_S / dt_med)))
    for block in np.unique(pc):
        idx = np.where((pc == block) & ~bad)[0]
        if len(idx) < w:
            continue
        med = median_nearest(ele[idx], w)
        spikes[idx[np.abs(ele[idx] - med) > SPIKE_FT]] = True
    bad |= spikes

    bridged = np.zeros(n, dtype=bool)
    i = 0
    while i < n:
        if not bad[i]:
            i += 1
            continue
        j = i
        while j < n and bad[j]:
            j += 1
        a, b = i - 1, j
        if a >= 0 and b < n and pc[a] == pc[b] and t[b] - t[a] <= BRIDGE_S:
            ele[i:j] = np.interp(t[i:j], [t[a], t[b]], [ele[a], ele[b]])
            bad[i:j] = False
            bridged[i:j] = True
        i = j
    ele[bad] = np.nan

    seg = np.full(n, -1, dtype=int)
    seg_reason = []  # why each segment starts: start / masked / pause / step
    sid, steps = -1, 0
    for k in range(n):
        if bad[k]:
            continue
        reason = None
        if k == 0:
            reason = "start"
        elif bad[k - 1]:
            reason = "masked"
        else:
            dt = t[k] - t[k - 1]
            if dt > PAUSE_S:
                reason = "pause"
            elif abs(ele[k] - ele[k - 1]) / max(dt, 1.0) > STEP_FT_PER_S:
                reason = "step"
                steps += 1
        if reason:
            sid += 1
            seg_reason.append(reason)
        seg[k] = sid

    smooth = np.full(n, np.nan)
    w_s = _odd(max(5, round(SMOOTH_S / dt_med)))
    for s in range(sid + 1):
        idx = np.where(seg == s)[0]
        length = len(idx)
        if length >= 5:
            win = min(w_s, length if length % 2 else length - 1)
            smooth[idx] = savgol_smooth(ele[idx], win, 2)
        else:
            smooth[idx] = ele[idx]

    runs = []
    k = 0
    while k < n:
        if bad[k]:
            j = k
            while j < n and bad[j]:
                j += 1
            runs.append((k, j - 1))
            k = j
        else:
            k += 1

    quality = {
        "sample_interval_s": round(dt_med, 1),
        "zero_samples": int(zero.sum()),
        "spike_samples": int(spikes.sum()),
        "bridged_samples": int(bridged.sum()),
        "masked_samples": int(bad.sum()),
        "impossible_steps": steps,
        "segments": sid + 1,
        "pauses": int((np.diff(t) > PAUSE_S).sum()),
    }
    return smooth, seg, seg_reason, runs, quality


# ----------------------------------------------------------------------------
# intervals: gain/loss, stops
# ----------------------------------------------------------------------------

def interval_gain_loss(ele, seg, thr=GAIN_HYST_FT):
    """
    Hysteresis gain/loss per interval. Each confirmed step of >= thr feet is
    spread over the intervals that produced it, in proportion to their rise
    (or drop). Runs per segment, so nothing is credited across a pause or
    dropout.
    """
    n = len(ele)
    gain = np.zeros(max(n - 1, 0))
    loss = np.zeros(max(n - 1, 0))
    for s in np.unique(seg[seg >= 0]):
        idx = np.where(seg == s)[0]
        if len(idx) < 2:
            continue
        base = idx[0]
        e = ele[idx]
        d = np.diff(e)
        ref, ref_k = e[0], 0
        for k in range(1, len(e)):
            step = e[k] - ref
            if step >= thr:
                part = np.clip(d[ref_k:k], 0, None)
                tot = part.sum()
                if tot > 0:
                    gain[base + ref_k:base + k] += part * (step / tot)
                ref, ref_k = e[k], k
            elif step <= -thr:
                part = np.clip(-d[ref_k:k], 0, None)
                tot = part.sum()
                if tot > 0:
                    loss[base + ref_k:base + k] += part * (-step / tot)
                ref, ref_k = e[k], k
    return gain, loss


def detect_stops(trk, ele):
    """
    Stop spans (a, b) in point indices. A 2-minute window is "still" when its
    endpoints are < 50 ft apart horizontally and < 8 ft vertically; stops are
    the union of still windows, merged across gaps <= 30 s (never across a
    recording pause).
    """
    n = len(trk)
    if n < 3:
        return [], np.zeros(max(n - 1, 0), dtype=bool)
    t = trk.t
    j = window_end(t, STOP_WINDOW_S)
    pc = pause_counts(t)
    i_ok = np.where(j < n)[0]
    j_ok = j[i_ok]
    same = pc[i_ok] == pc[j_ok]
    i_ok, j_ok = i_ok[same], j_ok[same]
    horiz = haversine_ft(trk.lat[i_ok], trk.lon[i_ok], trk.lat[j_ok], trk.lon[j_ok])
    ei, ej = ele[i_ok], ele[j_ok]
    both = np.isfinite(ei) & np.isfinite(ej)
    vert = np.zeros(len(i_ok))
    vert[both] = np.abs(ej[both] - ei[both])
    still = (horiz < STOP_MAX_HORIZ_FT) & (vert < STOP_MAX_VERT_FT)
    cover = np.zeros(n + 1, dtype=int)
    np.add.at(cover, i_ok[still], 1)
    np.add.at(cover, j_ok[still], -1)
    iv_cover = np.cumsum(cover)[: n - 1] > 0

    spans, k = [], 0
    while k < n - 1:
        if iv_cover[k]:
            m = k
            while m < n - 1 and iv_cover[m]:
                m += 1
            spans.append([k, m])
            k = m
        else:
            k += 1
    merged = []
    for a, b in spans:
        if merged and t[a] - t[merged[-1][1]] <= STOP_MERGE_S and pc[a] == pc[merged[-1][1]]:
            merged[-1][1] = b
        else:
            merged.append([a, b])
    stops = [(a, b) for a, b in merged if t[b] - t[a] >= STOP_MIN_S]
    iv_stop = np.zeros(n - 1, dtype=bool)
    for a, b in stops:
        iv_stop[a:b] = True
    return stops, iv_stop


def tw_mean_hr(hr, dt, sel):
    """Time-weighted mean HR over the selected intervals (boolean mask)."""
    h0, h1 = hr[:-1], hr[1:]
    ok = sel & np.isfinite(h0) & np.isfinite(h1)
    w = dt[ok]
    tot = float(w.sum())
    if tot <= 0:
        return None
    return float(np.sum(0.5 * (h0[ok] + h1[ok]) * w) / tot)


def unrecorded_gain(ele, seg, seg_reason, i0, i1):
    """
    Positive elevation change across pauses and dropouts in [i0, i1]. Changes
    across impossible steps are sensor glitches and are not counted.
    """
    g = 0.0
    last_seg = last_e = None
    for k in range(i0, i1 + 1):
        s = seg[k]
        if s < 0:
            continue
        if last_seg is not None and s != last_seg and seg_reason[s] in ("pause", "masked"):
            g += max(0.0, ele[k] - last_e)
        last_seg, last_e = s, ele[k]
    return g


# ----------------------------------------------------------------------------
# ascent structure
# ----------------------------------------------------------------------------

def find_summit(t, ele):
    """Global high point and the first point where a sustained descent begins."""
    summit = int(np.nanargmax(ele))
    top = ele[summit]
    n = len(ele)
    for i in range(summit + 1, n):
        e = ele[i]
        if not np.isfinite(e) or e >= top - 80.0:
            continue
        j = int(np.searchsorted(t, t[i] + 30.0, side="right"))
        win = ele[i:j]
        win = win[np.isfinite(win)]
        if win.size and win.mean() < top - 120.0:
            return summit, i
    return summit, min(n - 1, int(np.searchsorted(t, t[summit] + 10.0)))


def clip_before_summit_stop(t, ele, summit, spans, min_s=90.0):
    """If you stopped or paused within 80 ft of the top, end the ascent where that began."""
    top = ele[summit]
    for a, b in sorted(spans):
        if a > summit or t[b] - t[a] < min_s:
            continue
        vals = [x for x in (ele[a], ele[b]) if np.isfinite(x)]
        if vals and np.mean(vals) >= top - NEAR_SUMMIT_FT:
            return a
    return summit


def find_climb_start(t, ele, first, last, min_drop_ft=40.0, look_ahead_s=3600.0):
    """Skip an opening downhill (e.g. Sperry's road from Barlow Pass) before the climb."""
    start_e = ele[first]
    min_e, min_i = start_e, first
    for i in range(first, last + 1):
        if t[i] - t[first] > look_ahead_s:
            break
        e = ele[i]
        if not np.isfinite(e):
            continue
        if e < min_e:
            min_e, min_i = e, i
        if e > start_e + 150.0:
            break
    if start_e - min_e >= min_drop_ft:
        return min_i
    return first


def build_bins(trk, ele, dt, gain_i, idx, bin_ft):
    """Consecutive bins of ~bin_ft moving gain over the ascent's moving intervals."""
    bins = []
    if len(idx) == 0:
        return bins
    hr = trk.hr
    g = s = hs = hw = before = 0.0
    k0 = None

    def close(k_end):
        start_e, end_e = ele[k0], ele[k_end + 1]
        return {
            "start_ele": _r(start_e),
            "end_ele": _r(end_e),
            "mid_ele": _r(0.5 * (start_e + end_e)),
            "gain": _r(g, 1),
            "time_min": _r(s / 60.0, 2),
            "rate": _r(g / s * 3600.0) if s > 0 else None,
            "avg_hr": _r(hs / hw, 1) if hw > 0 else None,
            "moving_start_min": round(before / 60.0, 2),   # moving time before this bin
            "moving_mid_h": round((before + s / 2.0) / 3600.0, 4),
            "start": local_time(trk.time[k0]).strftime("%H:%M"),
            "end": local_time(trk.time[k_end + 1]).strftime("%H:%M"),
        }

    last_k = None
    for k in idx:
        if k0 is None:
            k0 = k
        g += gain_i[k]
        s += dt[k]
        h0, h1 = hr[k], hr[k + 1]
        if np.isfinite(h0) and np.isfinite(h1):
            hs += 0.5 * (h0 + h1) * dt[k]
            hw += dt[k]
        last_k = k
        if g >= bin_ft:
            bins.append(close(k))
            before += s
            g = s = hs = hw = 0.0
            k0 = None
    if k0 is not None and g >= 0.3 * bin_ft and s >= 60.0:
        bins.append(close(last_k))
    return bins


def band_stats(ele, dt, gain_i, sel, moving_vam):
    """Time-weighted VAM per absolute elevation band, plus VAM relative to the whole climb."""
    with np.errstate(invalid="ignore"):
        mid = 0.5 * (ele[:-1] + ele[1:])
        out = {}
        for lo, hi, name in BANDS:
            m = sel & (mid >= lo)
            if hi is not None:
                m &= mid < hi
            secs = float(dt[m].sum())
            g = float(gain_i[m].sum())
            vam = g / secs * 3600.0 if secs >= BAND_MIN_S and g >= BAND_MIN_GAIN_FT else None
            out[name] = {
                "gain": _r(g),
                "moving_min": _r(secs / 60.0, 1),
                "vam": _r(vam),
                "rel": _r(vam / moving_vam, 3) if vam and moving_vam else None,
            }
    return out


def drift_metrics(trk, dt, gain_i, idx, bins):
    """
    Cardiac drift after a 10-minute warm-up (HR is still rising then).

    - Early vs late halves, split at 50% of the remaining moving gain.
    - Matched-VAM drift: time-weighted least squares of bin HR on bin VAM and
      moving hours. The hours coefficient is HR change per hour of climbing at
      constant VAM. Any altitude effect along the climb is folded into it.
    """
    if len(idx) < 40:
        return None
    hr = trk.hr
    moving_before = np.concatenate([[0.0], np.cumsum(dt[idx])[:-1]])
    idx = idx[moving_before >= WARMUP_S]
    if len(idx) < 40:
        return None
    cum = np.cumsum(gain_i[idx])
    total = float(cum[-1])
    if total < 200.0:
        return None
    k = int(np.searchsorted(cum, total / 2.0))
    k = min(max(k, 5), len(idx) - 6)
    n_iv = len(dt)

    def half(ix):
        mask = np.zeros(n_iv, dtype=bool)
        mask[ix] = True
        gain = float(gain_i[ix].sum())
        secs = float(dt[ix].sum())
        vam = gain / secs * 3600.0 if secs > 0 else None
        mhr = tw_mean_hr(hr, dt, mask)
        return {
            "gain": _r(gain),
            "moving_min": _r(secs / 60.0, 1),
            "vam": _r(vam),
            "hr": _r(mhr, 1),
            "eff": _r(vam / mhr, 2) if vam and mhr else None,
            "start": local_time(trk.time[ix[0]]).strftime("%H:%M"),
            "end": local_time(trk.time[ix[-1] + 1]).strftime("%H:%M"),
            "_vam": vam,
            "_hr": mhr,
        }

    early, late = half(idx[:k + 1]), half(idx[k + 1:])
    hr_change = decoupling = None
    if early["_hr"] and late["_hr"] and early["_vam"] and late["_vam"]:
        hr_change = (late["_hr"] / early["_hr"] - 1.0) * 100.0
        decoupling = ((late["_hr"] / late["_vam"]) / (early["_hr"] / early["_vam"]) - 1.0) * 100.0
    for h in (early, late):
        h.pop("_vam")
        h.pop("_hr")

    matched = None
    rows = [b for b in bins if b["avg_hr"] and b["rate"] and b["time_min"]
            and b["moving_start_min"] * 60.0 >= WARMUP_S]
    if len(rows) >= 6:
        vam = np.array([b["rate"] for b in rows], dtype=float) / 1000.0
        hours = np.array([b["moving_mid_h"] for b in rows], dtype=float)
        y = np.array([b["avg_hr"] for b in rows], dtype=float)
        w = np.array([b["time_min"] for b in rows], dtype=float)
        X = np.column_stack([np.ones_like(vam), vam, hours])
        sw = np.sqrt(w)
        Xw, yw = X * sw[:, None], y * sw
        coef, *_ = np.linalg.lstsq(Xw, yw, rcond=None)
        dof = len(y) - 3
        if dof > 0:
            resid = yw - Xw @ coef
            cov = (float(resid @ resid) / dof) * np.linalg.pinv(Xw.T @ Xw)
            se = float(np.sqrt(max(cov[2, 2], 0.0)))
            mean_hr = float(np.average(y, weights=w))
            matched = {
                "bpm_per_h": _r(coef[2], 1),
                "se_bpm_per_h": _r(se, 1),
                "pct_per_h": _r(100.0 * coef[2] / mean_hr, 1),
                "se_pct_per_h": _r(100.0 * se / mean_hr, 1),
                "hr_per_1000_vam": _r(coef[1], 1),
                "n_bins": len(y),
                "span_h": _r(float(hours.max() - hours.min()), 2),
            }

    return {
        "early": early,
        "late": late,
        "hr_change_pct": _r(hr_change, 1),
        "decoupling_pct": _r(decoupling, 1),
        "matched": matched,
        "note": (
            "First 10 min of moving time excluded (warm-up). Halves split at 50% of the "
            "remaining moving gain. hr_change_pct is raw (not output-matched). decoupling_pct "
            "is the change in HR per unit VAM. matched.bpm_per_h is HR change per hour of "
            "climbing at constant VAM from a per-bin regression; it includes any altitude "
            "effect along the climb."
        ),
    }


# ----------------------------------------------------------------------------
# analysis
# ----------------------------------------------------------------------------

def analyze(source, label=None, pack_weight=0, body_weight=DEFAULT_BODY_LB,
            rest_hr=DEFAULT_REST_HR, bin_ft=DEFAULT_BIN_FT, tz_name=None, include_profile=False):
    """
    Analyze one GPX track. `source` is a path or raw bytes (then pass `label`).
    Local times use `tz_name` (IANA, default America/Los_Angeles). Returns a
    JSON-ready dict, or None when the track has too little usable data.
    Raises GpxError for files that are not valid GPX.
    """
    token = _CURRENT_TZ.set(resolve_tz(tz_name))
    try:
        return _analyze(source, label, pack_weight, body_weight, rest_hr, bin_ft, include_profile)
    finally:
        _CURRENT_TZ.reset(token)


def _analyze(source, label, pack_weight, body_weight, rest_hr, bin_ft, include_profile):
    from_path = not isinstance(source, (bytes, bytearray))
    name = label or (Path(source).stem if from_path else "track")
    rows = load_gpx(source)
    if len(rows) < 50:
        logger.warning("%s: only %d usable track points, skipping", name, len(rows))
        return None
    trk = Track.from_rows(rows)

    a, b, trim = trim_vehicle(trk)
    if a > 0 or b < len(trk) - 1:
        logger.info("%s: trimmed vehicle segments (%.1f min at start, %.1f min at end)",
                    name, trim["start_trim_min"], trim["end_trim_min"])
        trk = trk.subset(a, b + 1)
    n = len(trk)
    t = trk.t

    ele, seg, seg_reason, masked_runs, quality = prepare_elevation(trk)
    if not np.isfinite(ele).any():
        logger.warning("%s: no usable elevation, skipping", name)
        return None
    dt = np.diff(t)
    dx = haversine_ft(trk.lat[:-1], trk.lon[:-1], trk.lat[1:], trk.lon[1:])
    in_seg = (seg[:-1] >= 0) & (seg[:-1] == seg[1:])
    pause = dt > PAUSE_S
    stops, iv_stop = detect_stops(trk, ele)
    moving = in_seg & ~iv_stop
    gain_i, loss_i = interval_gain_loss(ele, seg)

    summit, descent_start = find_summit(t, ele)
    pause_spans = [(int(k), int(k) + 1) for k in np.where(pause)[0]]
    summit_c = clip_before_summit_stop(t, ele, summit, stops + pause_spans)
    if summit_c != summit:
        logger.info("%s: ascent ends at a stop near the summit (%.1f min before the high point)",
                    name, (t[summit] - t[summit_c]) / 60.0)
    first = int(np.argmax(np.isfinite(ele)))
    first = min(first, summit_c)
    cs = find_climb_start(t, ele, first, summit_c)
    if cs != first:
        logger.info("%s: climb start moved %.1f min past an opening downhill (%.0f -> %.0f ft)",
                    name, (t[cs] - t[first]) / 60.0, ele[first], ele[cs])

    asc = np.zeros(n - 1, dtype=bool)
    asc[cs:summit_c] = True
    am = asc & moving
    asc_idx = np.where(am)[0]
    moving_s = float(dt[am].sum())
    moving_gain = float(gain_i[am].sum())
    recorded_gain = float(gain_i[asc & in_seg].sum())
    stopped_s = float(dt[asc & iv_stop].sum())
    paused_s = float(dt[asc & pause].sum())
    no_ele_s = float(dt[asc & ~in_seg & ~pause].sum())
    ascent_s = float(t[summit_c] - t[cs])
    unrec = unrecorded_gain(ele, seg, seg_reason, cs, summit_c)

    desc = np.zeros(n - 1, dtype=bool)
    desc[descent_start:] = True
    dm = desc & moving
    d_loss = float(loss_i[dm].sum())
    d_s = float(dt[dm].sum())
    descent = {
        "loss": _r(d_loss),
        "moving_hr": _r(d_s / 3600.0, 2),
        "rate": _r(d_loss / d_s * 3600.0) if d_s >= 300 else None,
        "mean_hr": _r(tw_mean_hr(trk.hr, dt, dm)),
        "dist_mi": _r(float(dx[desc].sum()) / 5280.0, 2),
        "end_latlon": [round(float(trk.lat[-1]), 5), round(float(trk.lon[-1]), 5)],
    }

    kind = "ascent"
    if moving_gain < MIN_ASCENT_GAIN_FT or moving_s < MIN_ASCENT_MOVING_S:
        kind = "descent-only" if d_loss >= MIN_ASCENT_GAIN_FT else "no-climb"

    # light: where the sun was for every sample, summarized over each phase's moving time
    sun = solar_elevation_deg(t, trk.lat, trk.lon)
    sunrise, sunset = sun_times(trk.time[0], trk.lat[cs], trk.lon[cs])
    light = {
        "sunrise": sunrise,
        "sunset": sunset,
        "ascent": light_breakdown(sun, dt, am) if kind == "ascent" else None,
        "descent": light_breakdown(sun, dt, dm) if descent["rate"] else None,
    }

    has_hr = bool(np.isfinite(trk.hr).any())
    moving_vam = elapsed_vam = mean_hr = economy = net_econ = load_vam = load_net = None
    mean_moving_ele = None
    bins, bands, drift = [], {}, None
    load_factor = (body_weight + pack_weight) / body_weight if body_weight > 0 else 1.0
    if kind == "ascent":
        moving_vam = moving_gain / moving_s * 3600.0
        elapsed_vam = (recorded_gain + unrec) / ascent_s * 3600.0 if ascent_s > 0 else None
        mean_hr = tw_mean_hr(trk.hr, dt, am)
        if mean_hr:
            economy = moving_vam / mean_hr
            if mean_hr - rest_hr >= 10:
                net_econ = moving_vam / (mean_hr - rest_hr)
        load_vam = moving_vam * load_factor
        load_net = net_econ * load_factor if net_econ else None
        mid = 0.5 * (ele[:-1] + ele[1:])
        mean_moving_ele = float(np.sum(mid[am] * dt[am]) / moving_s)
        bins = build_bins(trk, ele, dt, gain_i, asc_idx, bin_ft)
        bands = band_stats(ele, dt, gain_i, am, moving_vam)
        drift = drift_metrics(trk, dt, gain_i, asc_idx, bins) if has_hr else None

    # stop / pause log
    def phase(i):
        if i < cs:
            return "approach"
        if i < summit_c:
            return "ascent"
        return "descent" if i >= descent_start else "summit"

    stop_log = []
    for sa, sb in sorted(stops + pause_spans):
        vals = [x for x in (ele[sa], ele[sb]) if np.isfinite(x)]
        stop_log.append({
            "type": "pause" if (sa, sb) in pause_spans else "stop",
            "phase": phase(sa),
            "start": local_time(trk.time[sa]).strftime("%H:%M:%S"),
            "end": local_time(trk.time[sb]).strftime("%H:%M:%S"),
            "min": round((t[sb] - t[sa]) / 60.0, 1),
            "ele": _r(np.mean(vals)) if vals else None,
        })
    asc_stops = sum(1 for s in stop_log if s["phase"] == "ascent")

    # data quality notes
    missing_start_s = float(t[first] - t[0])
    missing_start_mi = float(dx[:first].sum()) / 5280.0 if first > 0 else 0.0
    later_masked = [r for r in masked_runs if r[0] > first]
    quality.update({
        "vehicle_trim": trim,
        "missing_start_min": _r(missing_start_s / 60.0, 1),
        "missing_start_mi": _r(missing_start_mi, 2),
        "masked_runs_after_start": len(later_masked),
        "masked_min_after_start": _r(sum(t[r[1]] - t[r[0]] for r in later_masked) / 60.0, 1),
        "has_hr": has_hr,
    })
    flags = []
    if missing_start_s > 120:
        flags.append("partial-start")
    if unrec >= 100:
        flags.append("paused-climbing")
    if later_masked:
        flags.append("elevation-dropout")
    if trim["start_trim_min"] or trim["end_trim_min"]:
        flags.append("vehicle-trimmed")
    if not has_hr:
        flags.append("no-hr")
    if mean_moving_ele and mean_moving_ele >= ALTITUDE_FT:
        flags.append("altitude")
    for phase in ("ascent", "descent"):
        b = light[phase]
        if b and b["sun_down_pct"] >= 100 * LOW_LIGHT_FRAC:
            flags.append(f"low-light-{phase}")

    s_lat, s_lon = trk.lat[cs], trk.lon[cs]
    result = {
        "file": str(source) if from_path else None,
        "label": name,
        "kind": kind,
        "pack_weight": pack_weight,
        "body_weight": body_weight,
        "rest_hr": rest_hr,
        "bin_ft": bin_ft,
        "date": local_time(trk.time[0]).strftime("%Y-%m-%d"),
        "start_local": local_time(trk.time[0]).strftime("%H:%M"),
        "max_ele": _r(np.nanmax(ele)),
        "start_ele": _r(ele[cs]),
        "summit_ele": _r(ele[summit_c]),
        "total_elapsed_hr": _r((t[-1] - t[0]) / 3600.0, 2),
        "ascent_hr": _r(ascent_s / 3600.0, 2),
        "moving_hr": _r(moving_s / 3600.0, 2),
        "stopped_hr": _r(stopped_s / 3600.0, 2),
        "paused_hr": _r(paused_s / 3600.0, 2),
        "no_elevation_hr": _r(no_ele_s / 3600.0, 2),
        "moving_gain": _r(moving_gain),
        "recorded_gain": _r(recorded_gain),
        "unrecorded_gain": _r(unrec),
        "net_gain": _r(ele[summit_c] - ele[cs]),
        "moving_vam": _r(moving_vam),
        "elapsed_vam": _r(elapsed_vam),
        "mean_moving_hr": _r(mean_hr, 1),
        "economy": _r(economy, 2),
        "net_economy": _r(net_econ, 2),
        "load_factor": round(load_factor, 3),
        "load_vam": _r(load_vam),
        "load_net_economy": _r(load_net, 2),
        "mean_moving_ele": _r(mean_moving_ele),
        "ascent_dist_mi": _r(float(dx[asc].sum()) / 5280.0, 2),
        "start_latlon": [round(float(s_lat), 5), round(float(s_lon), 5)],
        "summit_latlon": [round(float(trk.lat[summit]), 5), round(float(trk.lon[summit]), 5)],
        "bands": bands,
        "drift": drift,
        "descent": descent,
        "light": light,
        "num_stops_ascent": asc_stops,
        "num_stops_total": len(stop_log),
        "stop_log": stop_log,
        "bins": bins,
        "quality": quality,
        "flags": flags,
    }
    logger.info(
        "%s: %s, ascent %.2f h (moving %.2f, stopped %.2f, paused %.2f), moving gain %d ft, "
        "unrecorded %d ft", name, kind, ascent_s / 3600.0, moving_s / 3600.0,
        stopped_s / 3600.0, paused_s / 3600.0, moving_gain, unrec,
    )
    result["sanity_issues"] = run_sanity_checks(result)
    if include_profile:
        result["profile"] = build_profile(trk, ele, sun, dx, pause, iv_stop, in_seg,
                                          cs, summit_c, descent_start)
    return _builtin(result)


def build_profile(trk, ele, sun, dx, pause, iv_stop, in_seg, cs, summit_c, descent_start,
                  points=PROFILE_POINTS):
    """
    Downsampled track for charts (and a future map): one sample about every
    total/points seconds, plus every pause boundary so gaps show up.
    state is the interval that starts at the sample: move, stop, pause or noele.
    """
    t = trk.t
    n = len(t)
    if n < 2:
        return []
    step = max(5.0, (t[-1] - t[0]) / points)
    marks = np.floor((t - t[0]) / step)
    keep = np.concatenate([[True], marks[1:] != marks[:-1]])
    keep[-1] = True
    pk = np.where(pause)[0]
    keep[pk] = True
    keep[np.minimum(pk + 1, n - 1)] = True
    dist = np.concatenate([[0.0], np.cumsum(dx)]) / 5280.0
    out = []
    for i in np.where(keep)[0]:
        k = min(i, n - 2)
        if pause[k]:
            state = "pause"
        elif not in_seg[k]:
            state = "noele"
        elif iv_stop[k]:
            state = "stop"
        else:
            state = "move"
        phase = ("approach" if i < cs else "ascent" if i < summit_c
                 else "descent" if i >= descent_start else "summit")
        out.append({
            "t": round((t[i] - t[0]) / 60.0, 2),
            "d": round(float(dist[i]), 3),
            "e": _r(ele[i]),
            "hr": _r(trk.hr[i]),
            "sun": round(float(sun[i]), 1),
            "lat": round(float(trk.lat[i]), 5),
            "lon": round(float(trk.lon[i]), 5),
            "state": state,
            "phase": phase,
        })
    return out


def run_sanity_checks(r):
    issues = []
    q = r["quality"]
    if r["kind"] != "ascent":
        issues.append(f"INFO: {r['kind']} track; ascent metrics skipped")
    else:
        if r["moving_vam"] > 4000:
            issues.append("WARNING: moving VAM above 4000 ft/h")
        elif r["moving_vam"] < 300:
            issues.append("WARNING: moving VAM below 300 ft/h")
        idle = (r["stopped_hr"] or 0) + (r["paused_hr"] or 0)
        if r["ascent_hr"] and idle / r["ascent_hr"] > 0.4:
            issues.append("WARNING: stopped or paused for more than 40% of the ascent")
        if r["num_stops_ascent"] > 15:
            issues.append("WARNING: more than 15 stops on the ascent")
    if (r["unrecorded_gain"] or 0) >= 100:
        issues.append(f"WARNING: {r['unrecorded_gain']} ft climbed while recording was paused "
                      "(excluded from VAM)")
    if (q["missing_start_min"] or 0) > 2:
        issues.append(f"WARNING: no elevation for the first {q['missing_start_min']} min "
                      f"({q['missing_start_mi']} mi); ascent metrics start at {r['start_ele']} ft")
    if q["masked_runs_after_start"]:
        issues.append(f"INFO: {q['masked_runs_after_start']} elevation dropout(s) "
                      f"({q['masked_min_after_start']} min) masked")
    vt = q["vehicle_trim"]
    if vt["start_trim_min"] or vt["end_trim_min"]:
        issues.append(f"INFO: vehicle segments trimmed ({vt['start_trim_min']} min at start, "
                      f"{vt['end_trim_min']} min at end)")
    if not q["has_hr"]:
        issues.append("INFO: no heart-rate data; HR metrics skipped")
    lt = r.get("light") or {}
    for phase in ("ascent", "descent"):
        b = lt.get(phase)
        if b and f"low-light-{phase}" in r["flags"]:
            issues.append(f"INFO: {phase} mostly in low light ({b['sun_down_pct']}% of moving time with the "
                          f"sun down: {b['twilight_min']:.0f} min twilight, {b['dark_min']:.0f} min dark; "
                          f"sunrise {lt.get('sunrise')}, sunset {lt.get('sunset')})")
    if r["total_elapsed_hr"] < 0.5:
        issues.append("WARNING: very short activity (<0.5 h)")
    for msg in issues:
        (logger.warning if msg.startswith("WARNING") else logger.info)("%s: %s", r["label"], msg)
    return issues


def configure_cli_logging(level=logging.INFO):
    """Console logging for command-line use (the library itself never configures logging)."""
    logging.basicConfig(level=level, format="%(asctime)s - %(levelname)s - %(message)s",
                        handlers=[logging.StreamHandler()])


def analyze_multiple(filepaths, pack_weight=0, pack_from_filename=False,
                     body_weight=DEFAULT_BODY_LB, rest_hr=DEFAULT_REST_HR, bin_ft=DEFAULT_BIN_FT,
                     tz_name=None):
    results = []
    for fp in filepaths:
        pack = pack_from_name(fp) if pack_from_filename and pack_from_name(fp) else pack_weight
        r = analyze(fp, pack_weight=pack, body_weight=body_weight, rest_hr=rest_hr, bin_ft=bin_ft,
                    tz_name=tz_name)
        if r:
            results.append(r)
    results.sort(key=lambda x: (x["date"], x["start_local"]))
    for prev, cur in zip(results, results[1:]):
        gap = (datetime.strptime(cur["date"], "%Y-%m-%d")
               - datetime.strptime(prev["date"], "%Y-%m-%d")).days
        cur["consecutive_day"] = gap == 1
    return results


# ----------------------------------------------------------------------------
# printing
# ----------------------------------------------------------------------------

def _f(x, spec="", dash="-"):
    if x is None or (isinstance(x, float) and not np.isfinite(x)):
        return dash
    try:
        return format(x, spec)
    except (TypeError, ValueError):
        return dash


def print_summary(results, show_stops=True, show_bins=False):
    hdr = (f"{'Date':<11} {'Climb':<24} {'Pk':>3} {'MovVAM':>6} {'LdVAM':>6} {'HR':>5} "
           f"{'NetEc':>6} {'LdNet':>6} {'bpm/h':>6} {'Decp%':>6} {'Stops':>5}")
    print(hdr)
    print("-" * len(hdr))
    for r in results:
        d = r.get("drift") or {}
        m = d.get("matched") or {}
        print(
            f"{r['date']:<11} {r['label'][:24]:<24} {r['pack_weight']:>3} "
            f"{_f(r['moving_vam'], 'd'):>6} {_f(r['load_vam'], 'd'):>6} "
            f"{_f(r['mean_moving_hr'], '.0f'):>5} {_f(r['net_economy'], '.2f'):>6} "
            f"{_f(r['load_net_economy'], '.2f'):>6} {_f(m.get('bpm_per_h'), '+.1f'):>6} "
            f"{_f(d.get('decoupling_pct'), '+.1f'):>6} {r['num_stops_ascent']:>5}"
        )

    for r in results:
        print()
        tag = "" if r["kind"] == "ascent" else f"  [{r['kind']}]"
        flags = f"  flags: {', '.join(r['flags'])}" if r["flags"] else ""
        print(f"=== {r['label']}  {r['date']}  pack={r['pack_weight']} lb{tag}{flags}")
        print(f"  max {_f(r['max_ele'], 'd')} ft   elapsed {_f(r['total_elapsed_hr'], '.2f')} h   "
              f"ascent {_f(r['ascent_hr'], '.2f')} h = moving {_f(r['moving_hr'], '.2f')} + "
              f"stopped {_f(r['stopped_hr'], '.2f')} + paused {_f(r['paused_hr'], '.2f')} + "
              f"no-elevation {_f(r['no_elevation_hr'], '.2f')} h")
        print(f"  gain moving {_f(r['moving_gain'], 'd')} / recorded {_f(r['recorded_gain'], 'd')} / "
              f"unrecorded {_f(r['unrecorded_gain'], 'd')} ft   net {_f(r['start_ele'], 'd')} -> "
              f"{_f(r['summit_ele'], 'd')} ft")
        if r["kind"] == "ascent":
            print(f"  moving VAM {_f(r['moving_vam'], 'd')}   elapsed VAM {_f(r['elapsed_vam'], 'd')}   "
                  f"load VAM {_f(r['load_vam'], 'd')} (x{r['load_factor']:.3f})")
            print(f"  moving HR {_f(r['mean_moving_hr'], '.0f')}   economy {_f(r['economy'], '.2f')} VAM/HR   "
                  f"net economy {_f(r['net_economy'], '.2f')} VAM/(HR-{r['rest_hr']})   "
                  f"load-adj {_f(r['load_net_economy'], '.2f')}")
            band_txt = "   ".join(
                f"{k} {_f(v['vam'], 'd')}" + (f" ({v['rel'] * 100:.0f}%)" if v.get("rel") else "")
                for k, v in r["bands"].items() if v["vam"] is not None
            )
            print(f"  bands (time-weighted VAM, % of climb) {band_txt or '-'}")
        dsc = r["descent"]
        print(f"  descent {_f(dsc['loss'], 'd')} ft in {_f(dsc['moving_hr'], '.2f')} h moving, "
              f"{_f(dsc['rate'], 'd')} ft/h, HR {_f(dsc['mean_hr'], 'd')}")
        lt = r.get("light") or {}
        light_txt = "   ".join(
            f"{ph} {_f(b['day_min'], '.0f')}/{_f(b['twilight_min'], '.0f')}/{_f(b['dark_min'], '.0f')} min "
            f"({b['sun_down_pct']}% sun down)"
            for ph, b in (("ascent", lt.get("ascent")), ("descent", lt.get("descent"))) if b)
        print(f"  light   sunrise {lt.get('sunrise') or '-'}  sunset {lt.get('sunset') or '-'}   "
              f"day/twilight/dark: {light_txt or '-'}")
        for issue in r["sanity_issues"]:
            print(f"  {issue}")

        d = r.get("drift")
        if d:
            e, l = d["early"], d["late"]
            print("  Cardiac drift (after 10 min warm-up, split at 50% of moving gain)")
            for nm, h in (("early", e), ("late", l)):
                print(f"    {nm:<5}  VAM {_f(h['vam'], 'd'):>5}  HR {_f(h['hr'], '.0f'):>4}  "
                      f"eff {_f(h['eff'], '.2f'):>5}  {h['start']}-{h['end']}")
            m = d.get("matched")
            matched_txt = (f"{_f(m['bpm_per_h'], '+.1f')} +/- {_f(m['se_bpm_per_h'], '.1f')} bpm/h "
                           f"({_f(m['pct_per_h'], '+.1f')}%/h, {m['n_bins']} bins)" if m else "-")
            print(f"    HR change {_f(d['hr_change_pct'], '+.1f')}% (raw)   decoupling "
                  f"{_f(d['decoupling_pct'], '+.1f')}%   matched-VAM drift {matched_txt}")

        if show_stops and r["stop_log"]:
            print("  Stops and pauses")
            for i, s in enumerate(r["stop_log"], 1):
                print(f"    {i:02d} {s['phase']:<8} {s['type']:<5} {s['start']}-{s['end']}  "
                      f"{s['min']:5.1f} min  ~{_f(s['ele'], 'd')} ft")

        if show_bins and r["bins"]:
            print(f"  Ascent {r['bin_ft']}-ft bins (moving time only)")
            for b in r["bins"]:
                print(f"    {_f(b['start_ele'], 'd'):>5}->{_f(b['end_ele'], 'd'):>5}  "
                      f"{_f(b['time_min'], '5.1f')} min  {_f(b['rate'], '5d')} ft/h  "
                      f"HR {_f(b['avg_hr'], '.0f')}  {b['start']}-{b['end']}")


def main(argv=None):
    parser = argparse.ArgumentParser(description="Alpine climbing GPX fitness analyzer v4")
    parser.add_argument("gpx", nargs="+", help="GPX file(s)")
    parser.add_argument("--pack", type=int, default=0, help="Pack weight in lb for every file")
    parser.add_argument("--pack-from-name", action="store_true",
                        help="Use the pack weight in each filename (e.g. _40_lbs_) when present")
    parser.add_argument("--body", type=int, default=DEFAULT_BODY_LB, help="Body weight in lb")
    parser.add_argument("--rest-hr", type=int, default=DEFAULT_REST_HR,
                        help="Resting heart rate for net economy (default %(default)s)")
    parser.add_argument("--bin-ft", type=int, default=DEFAULT_BIN_FT, help="Vertical bin size in ft")
    parser.add_argument("--bins", action="store_true", help="Print ascent bins")
    parser.add_argument("--no-rests", action="store_true", help="Hide the stop/pause log")
    parser.add_argument("--tz", default=DEFAULT_TZ, help="IANA time zone for local times")
    args = parser.parse_args(argv)
    configure_cli_logging()

    results = analyze_multiple(
        args.gpx, pack_weight=args.pack, pack_from_filename=args.pack_from_name,
        body_weight=args.body, rest_hr=args.rest_hr, bin_ft=args.bin_ft, tz_name=args.tz,
    )
    if not results:
        print("Analysis failed")
        return 1
    print_summary(results, show_stops=not args.no_rests, show_bins=args.bins)
    return 0


if __name__ == "__main__":
    sys.exit(main())
