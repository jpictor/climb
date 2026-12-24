#!/usr/bin/env python3
"""
climb_core.analyzer: alpine climbing GPX analyzer (v5 logic).

This is the single implementation used by the web app (Lambda), the local
dev server and the src/ command-line tools.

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

Changes in v5.2
- The descent starts where the track last left the top (find_summit), not
  80-120 ft down: a recording that starts at the summit no longer loses its
  first minutes, and every descent keeps its first stretch below the top.
- Stops are trimmed back to where you stood still (trim_stop): the union of
  2-minute windows reached about 30 s into the slow walking at each end.
- best_hour: the most gain in an hour of elapsed time on the ascent.
- track: compact ascent and descent paths (a point every ~150 ft with
  elevation, moving minutes and HR), kept in the summary so the report can
  match routes on shared trail and compare them on shared elevations.
- summary_of and DETAIL_ONLY_KEYS live here, so the fingerprint of this file
  (fingerprint.py) covers everything stored per climb.

Changes in v5
- Recording pauses are filled in (fill_gaps): a watch that auto-paused
  during slow scrambling, or a resume that got forgotten, no longer drops the
  climbing it hid. Each pause gets moving and stopped time from the local
  pace, synthetic points without heart rate, and a path length from how
  winding the route was nearby. Fills count toward gain, distance, moving
  time and VAM; heart-rate metrics use recorded data only. Pauses over 6 h
  or that need vehicle speed stay unfilled, as before.
- Distance removes GPS wander (path_steps): no distance while stopped,
  positions smoothed over ~5 s, and steps under 20 ft from the last counted
  position ignored. The old point-to-point sum is kept as
  quality.raw_distance_mi.
- New totals: distance_mi, total_gain/total_loss (whole outing),
  ascent_gain (everything climbed on the way up, including stops and fills),
  filled_gain, filled_moving_hr, and a gaps list describing each pause.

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

Metrics (ascent = climb start to summit arrival, moving intervals only;
the moving part of a filled pause counts as moving)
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
import math
import re
import sys
from datetime import datetime, timezone
from pathlib import Path
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

import numpy as np
from defusedxml import ElementTree as SafeET

logger = logging.getLogger(__name__)

# The version label shown with each climb (service.ANALYZER_VERSION). Whether a climb is outdated comes from
# a fingerprint of this file (fingerprint.py), so any change here re-analyzes every climb on the next deploy;
# bump the label when the results change in a way people should see.
# v5.1: per-track decision log (analysis_log), phase times, point counts and HR coverage, for the master analysis.
# v5.2: the descent starts where the track left the top (descent-only files lost their first minutes); stops
#       are trimmed to where you stood still; the best hour of climbing (best_hour, for RMI's hour test);
#       compact ascent and descent tracks (track) for matching routes on the trail they share.
VERSION = "v5.2"
DEFAULT_TZ = "America/Los_Angeles"
LOCAL_TZ = ZoneInfo(DEFAULT_TZ)            # default when no zone is given
_CURRENT_TZ = contextvars.ContextVar("climb_core_tz", default=LOCAL_TZ)
MAX_TRACK_POINTS = 250_000                 # ~70 h at 1 Hz; bounds CPU and memory per upload
PROFILE_POINTS = 1200                      # samples kept for charts and the map in include_profile mode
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
LEAVE_TOP_FT = 10.0        # the descent starts where the track was last this close to the top
STOP_EDGE_S = 30.0         # stop edges are trimmed while the next (or last) 30 s still moved ...
STOP_EDGE_HORIZ_FT = 20.0  # ... at least this far horizontally
STOP_EDGE_VERT_FT = 8.0    # ... or this far vertically
BEST_HOUR_S = 3600.0       # the window for the best hour of climbing (RMI's hour test)
TRACK_STEP_FT = 150.0      # path distance between the points of the compact ascent and descent tracks
TRACK_MAX_POINTS = 300     # per phase; the spacing grows on very long climbs
DETAIL_ONLY_KEYS = ("bins", "profile")   # in the full result only; the stored summary (summary_of) drops them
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
# filling recording pauses (watch auto-pause, forgotten resume)
FILL_MAX_S = 6 * 3600.0    # longer pauses are breaks between sessions and are not filled
FILL_STEP_S = 5.0          # spacing of the synthetic points inside a filled pause
FILL_MAX_POINTS = 2000     # synthetic points per pause (the spacing grows for very long pauses)
FILL_WINDOW_S = 1800.0     # recorded time on each side of a pause that sets the local pace
FILL_TREND_S = 60.0        # +/- window that decides whether a recorded interval was climbing or descending
FILL_MIN_DZ_FT = 20.0      # smaller elevation changes across a pause don't need climbing time
FILL_MAX_MPH = 6.0         # faster straight-line travel across a pause is not on foot (vehicle, lift)
FILL_MAX_UP_FTPH = 3500.0  # faster climbing across a pause is not on foot
FILL_MAX_DOWN_FTPH = 7000.0
TORT_MIN, TORT_MAX, TORT_DEFAULT = 1.0, 2.0, 1.3   # route winding factor (path / straight line) for fills
FILL_SPEED_CAP = 1.25      # a filled path is never faster than this times the local horizontal speed
DEFAULT_UP_FTPH, DEFAULT_DOWN_FTPH, DEFAULT_MPH = 1000.0, 1500.0, 1.5   # pace when nothing is recorded nearby
# distance
DIST_SMOOTH_S = 5.0        # position smoothing before measuring distance
DIST_MIN_STEP_FT = 20.0    # GPS wander below this (~6 m) doesn't count as distance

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
    """
    Parallel arrays for one recording. Interval k spans points k and k+1.
    fill_id[i] is -1 for recorded points and the pause number for synthetic
    points inserted by fill_gaps().
    """

    def __init__(self, times, lat, lon, ele, hr, fill_id=None):
        self.time = list(times)
        self.t = np.array([x.timestamp() for x in self.time], dtype=float)
        self.lat = np.asarray(lat, dtype=float)
        self.lon = np.asarray(lon, dtype=float)
        self.ele_raw = np.asarray(ele, dtype=float)
        self.hr = np.asarray(hr, dtype=float)
        self.fill_id = (np.full(len(self.t), -1, dtype=int) if fill_id is None
                        else np.asarray(fill_id, dtype=int))

    @property
    def filled(self):
        return self.fill_id >= 0

    @classmethod
    def from_rows(cls, rows):
        return cls(
            [r[0] for r in rows], [r[1] for r in rows], [r[2] for r in rows],
            [np.nan if r[3] is None else r[3] for r in rows],
            [np.nan if r[4] is None else r[4] for r in rows],
        )

    def subset(self, a, b):
        return Track(self.time[a:b], self.lat[a:b], self.lon[a:b], self.ele_raw[a:b], self.hr[a:b],
                     self.fill_id[a:b])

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


def _moved(trk, ele, i, j):
    """Whether the track moved at least STOP_EDGE_HORIZ_FT horizontally or STOP_EDGE_VERT_FT vertically from i to j."""
    if haversine_ft(trk.lat[i], trk.lon[i], trk.lat[j], trk.lon[j]) >= STOP_EDGE_HORIZ_FT:
        return True
    return bool(np.isfinite(ele[i]) and np.isfinite(ele[j]) and abs(ele[j] - ele[i]) >= STOP_EDGE_VERT_FT)


def trim_stop(trk, ele, a, b, pc):
    """
    A stop span cut back to where you stood still. The union of 2-minute windows reaches into the slow
    walking on either side of a stop (a window can start up to a minute before you stopped and still have
    its ends close together), so each end moves in while the next (or the last) 30 s still moved
    STOP_EDGE_HORIZ_FT or STOP_EDGE_VERT_FT. Never across a recording pause.
    """
    t = trk.t
    while a < b:
        j = min(b, int(np.searchsorted(t, t[a] + STOP_EDGE_S, side="left")))
        if j <= a or pc[a] != pc[j] or not _moved(trk, ele, a, j):
            break
        a += 1
    while b > a:
        i = max(a, int(np.searchsorted(t, t[b] - STOP_EDGE_S, side="right")) - 1)
        if i >= b or pc[i] != pc[b] or not _moved(trk, ele, i, b):
            break
        b -= 1
    return a, b


def detect_stops(trk, ele):
    """
    Stop spans (a, b) in point indices. A 2-minute window is "still" when its
    endpoints are < 50 ft apart horizontally and < 8 ft vertically; stops are
    the union of still windows, merged across gaps <= 30 s (never across a
    recording pause), with each end trimmed back to where you stood still
    (trim_stop). Stops shorter than 2 minutes after trimming don't count.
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
    trimmed = [trim_stop(trk, ele, a, b, pc) for a, b in merged]
    stops = [(a, b) for a, b in trimmed if t[b] - t[a] >= STOP_MIN_S]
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
# distance with GPS wander removed
# ----------------------------------------------------------------------------

def enu_ft(lat, lon):
    """Local east/north coordinates in feet (equirectangular around the mean latitude)."""
    lat = np.asarray(lat, dtype=float)
    lon = np.asarray(lon, dtype=float)
    if not len(lat):
        return np.zeros(0), np.zeros(0)
    ft_per_deg = math.radians(1.0) * EARTH_RADIUS_FT
    x = (lon - lon[0]) * ft_per_deg * math.cos(math.radians(float(np.mean(lat))))
    y = (lat - lat[0]) * ft_per_deg
    return x, y


def smooth_positions(t, x, y, blocks, window_s=DIST_SMOOTH_S):
    """Short straight-line fit of x and y within each recording block (never across a pause)."""
    xs, ys = x.copy(), y.copy()
    if len(t) < 3:
        return xs, ys
    dt_med = max(float(np.median(np.diff(t))), 0.5)
    w = _odd(max(3, round(window_s / dt_med)))
    for b in np.unique(blocks):
        idx = np.where(blocks == b)[0]
        win = min(w, len(idx) if len(idx) % 2 else len(idx) - 1)
        if win >= 3:
            xs[idx] = savgol_smooth(x[idx], win, 1)
            ys[idx] = savgol_smooth(y[idx], win, 1)
    return xs, ys


def path_steps(trk, iv_stop, fill_winding=None):
    """
    Horizontal distance per interval in feet, with GPS wander removed:
    positions are smoothed over ~5 s, nothing counts while stopped or across
    an unfilled pause, and along each moving stretch a step only counts once
    the position is at least 20 ft from where the last counted step ended
    (standing still, a watch's position drifts a few feet a second, which adds
    up to fake miles over a long day). Filled intervals (recording paused) use
    the straight line between the recorded ends times that pause's winding
    factor, fill_winding[pause number].

    Returns (cleaned, raw) distance per interval; raw is the plain
    point-to-point sum the old analyzer reported.
    """
    n = len(trk)
    if n < 2:
        return np.zeros(0), np.zeros(0)
    t = trk.t
    x, y = enu_ft(trk.lat, trk.lon)
    raw = np.hypot(np.diff(x), np.diff(y))
    pause = np.diff(t) > PAUSE_S
    xs, ys = smooth_positions(t, x, y, pause_counts(t))
    fid = np.maximum(trk.fill_id[:-1], trk.fill_id[1:])
    filled = fid >= 0
    out = np.zeros(n - 1)
    if filled.any():
        scale = np.ones(n - 1)
        if fill_winding is not None:
            scale[filled] = np.asarray(fill_winding, dtype=float)[fid[filled]]
        sel = filled & ~iv_stop & ~pause
        out[sel] = raw[sel] * scale[sel]
    mov = ~iv_stop & ~pause & ~filled
    min_step = DIST_MIN_STEP_FT
    hypot = math.hypot
    xl, yl = xs.tolist(), ys.tolist()
    k = 0
    while k < n - 1:
        if not mov[k]:
            k += 1
            continue
        m = k
        while m < n - 1 and mov[m]:
            m += 1
        ax, ay = xl[k], yl[k]
        for i in range(k + 1, m + 1):
            d = hypot(xl[i] - ax, yl[i] - ay)
            if d >= min_step:
                out[i - 1] = d
                ax, ay = xl[i], yl[i]
        k = m
    return out, raw


# ----------------------------------------------------------------------------
# filling recording pauses
# ----------------------------------------------------------------------------

def _trend_sign(t, ele):
    """Per interval: +1 if elevation rises over the surrounding +/- 60 s, -1 if it falls, 0 if unknown."""
    n = len(t)
    mid = 0.5 * (t[:-1] + t[1:])
    a = np.clip(np.searchsorted(t, mid - FILL_TREND_S, side="left"), 0, n - 1)
    b = np.clip(np.searchsorted(t, mid + FILL_TREND_S, side="right") - 1, 0, n - 1)
    with np.errstate(invalid="ignore"):
        d = ele[b] - ele[a]
    return np.where(np.isfinite(d), np.sign(d), 0.0)


def fill_gaps(trk):
    """
    Fill recording pauses so totals stay honest. Watches pause on their own
    (auto-pause reads slow scrambling as standing still) and resumes get
    forgotten, so a pause often hides real climbing. For each pause > 90 s:

    - Local pace comes from the recorded half hour on each side: climbing rate
      while climbing, descending rate while descending, horizontal speed (GPS
      wander removed), and how winding the route was over recorded stretches
      as long as the pause (path / straight line, clipped to 1-2).
    - The pause's moving time is what its elevation change and distance need
      at that pace, up to the whole pause; the rest counts as a stop, placed
      first (watches pause when you stop, and the walking came later).
    - Synthetic points every 5 s carry the track across: stationary for the
      stop part, then a straight line to where recording resumed. They have
      no heart rate, so HR metrics use recorded data only. Distance over the
      moving part averages two estimates, never shorter than the straight
      line: the line times the winding factor (capped at 1.25x the local
      speed) and the local speed times the moving time.
    - Checked by cutting 10-60 min out of complete recordings: gain comes
      back within ~2%, VAM within ~9% in the worst case (a pause that hid an
      unusually fast or slow stretch), distance within ~18%.
    - status is "moving" when the pause hid real travel (>= 5 min moving and
      >= 100 ft of elevation or 0.1 mi), else "stopped".
    - Pauses over 6 h, or that would need more than 6 mph straight-line,
      3500 ft/h up or 7000 ft/h down (vehicle, lift, sensor jump), stay
      unfilled and are handled as before (no time, distance or gain credited).

    Returns (track, pause records, path/straight-line factor per pause
    number). Records carry _a/_b: the indices of the recorded points
    bracketing the pause in the returned track.
    """
    t = trk.t
    n = len(t)
    dt = np.diff(t) if n > 1 else np.zeros(0)
    gap_k = np.where(dt > PAUSE_S)[0]
    if not len(gap_k):
        return trk, [], []

    # Pre-pass over the recorded data for the local pace.
    ele0, seg0, _, _, _ = prepare_elevation(trk)
    _, iv_stop0 = detect_stops(trk, ele0)
    gain0, loss0 = interval_gain_loss(ele0, seg0)
    in_seg0 = (seg0[:-1] >= 0) & (seg0[:-1] == seg0[1:])
    pause0 = dt > PAUSE_S
    step0, _ = path_steps(trk, iv_stop0)
    trend = _trend_sign(t, ele0)
    move_h = ~iv_stop0 & ~pause0
    move_v = move_h & in_seg0
    x, y = enu_ft(trk.lat, trk.lon)
    xs, ys = smooth_positions(t, x, y, pause_counts(t))
    cum_mv = np.concatenate([[0.0], np.cumsum(np.where(move_h, dt, 0.0))])
    cum_path = np.concatenate([[0.0], np.cumsum(step0)])

    def rates(sel):
        """(up, down, horizontal) speeds in ft/s over the selected intervals; None when too little data."""
        up_sel, dn_sel, h_sel = sel & move_v & (trend > 0), sel & move_v & (trend < 0), sel & move_h
        up_s, dn_s, h_s = float(dt[up_sel].sum()), float(dt[dn_sel].sum()), float(dt[h_sel].sum())
        v_up = float(gain0[up_sel].sum()) / up_s if up_s >= 300 else None
        v_dn = float(loss0[dn_sel].sum()) / dn_s if dn_s >= 300 else None
        v_h = float(step0[h_sel].sum()) / h_s if h_s >= 300 else None
        return v_up, v_dn, v_h

    whole = rates(np.ones(n - 1, dtype=bool))
    defaults = (DEFAULT_UP_FTPH / 3600.0, DEFAULT_DOWN_FTPH / 3600.0, DEFAULT_MPH / FTPS_TO_MPH)

    def winding(k, T):
        """Median path / straight line over recorded moving stretches of ~T seconds near pause k."""
        W = min(T, FILL_WINDOW_S)
        near = np.where((t >= t[k] - 1.5 * FILL_WINDOW_S) & (t <= t[k + 1] + 1.5 * FILL_WINDOW_S))[0]
        if len(near) < 2:
            return TORT_DEFAULT
        hi, ratios = near[-1], []
        for i in near[::max(1, len(near) // 200)]:
            j = int(np.searchsorted(cum_mv, cum_mv[i] + W))
            if j > hi:
                break
            if pause0[i:j].any():
                continue
            chord = math.hypot(xs[j] - xs[i], ys[j] - ys[i])
            if chord >= 50.0:
                ratios.append((cum_path[j] - cum_path[i]) / chord)
        if len(ratios) < 3:
            return TORT_DEFAULT
        return float(np.clip(np.median(ratios), TORT_MIN, TORT_MAX))

    parts = {k: [] for k in ("time", "lat", "lon", "ele", "hr", "fid")}
    new_index = []          # new index of each original point
    records, windings = [], []
    last, count = 0, 0

    def keep(a, b):
        nonlocal count
        parts["time"].extend(trk.time[a:b])
        for key, arr in (("lat", trk.lat), ("lon", trk.lon), ("ele", trk.ele_raw), ("hr", trk.hr)):
            parts[key].append(arr[a:b])
        parts["fid"].append(trk.fill_id[a:b])
        new_index.extend(range(count, count + (b - a)))
        count += b - a

    def nearest_ele(i, step, limit_s=120.0):
        """Closest good (masked, smoothed) elevation from point i outward, within limit_s."""
        j = i
        while 0 <= j < n and abs(t[j] - t[i]) <= limit_s:
            if np.isfinite(ele0[j]):
                return float(ele0[j])
            j += step
        return None

    for g, k in enumerate(gap_k):
        T = float(dt[k])
        e_a, e_b = nearest_ele(k, -1), nearest_ele(k + 1, 1)
        dz = e_b - e_a if e_a is not None and e_b is not None else None
        chord = math.hypot(x[k + 1] - x[k], y[k + 1] - y[k])
        sel = (t[:-1] >= t[k] - FILL_WINDOW_S) & (t[1:] <= t[k + 1] + FILL_WINDOW_S)
        v_up, v_dn, v_h = (lv or wv or dv for lv, wv, dv in zip(rates(sel), whole, defaults))
        rec = {
            "start": local_time(trk.time[k]).strftime("%H:%M:%S"),
            "end": local_time(trk.time[k + 1]).strftime("%H:%M:%S"),
            "min": round(T / 60.0, 1),
            "ele_change": _r(dz),
            "straight_ft": _r(chord),
            "pace": {"up_ftph": _r(v_up * 3600.0), "down_ftph": _r(v_dn * 3600.0),
                     "mph": _r(v_h * FTPS_TO_MPH, 2)},
            "_k": int(k),
        }
        reason = None
        if T > FILL_MAX_S:
            reason = "longer than 6 hours"
        elif chord / T * FTPS_TO_MPH > FILL_MAX_MPH:
            reason = "too far to have been on foot"
        elif dz is not None and (dz / T * 3600.0 > FILL_MAX_UP_FTPH or -dz / T * 3600.0 > FILL_MAX_DOWN_FTPH):
            reason = "elevation changed too fast to have been on foot"
        if reason:
            rec.update(status="unfilled", reason=reason, moving_min=0.0, stopped_min=0.0,
                       path_ft=0, winding=None)
            records.append(rec)
            windings.append(1.0)
            continue

        tort = winding(k, T)
        t_v = 0.0
        if dz is not None and abs(dz) >= FILL_MIN_DZ_FT:
            t_v = abs(dz) / (v_up if dz > 0 else v_dn)
        # Moving time is what the climb and the distance need at the local pace, up to the
        # whole pause; the rest is a stop. (Rounding a near-full pause up to all-moving was
        # tried and did worse on simulated pauses that hid a rest.)
        t_move = min(T, max(t_v, chord * tort / v_h))
        t_stop = T - t_move
        # Path: the average of two estimates, never shorter than the straight line: the line times
        # how winding the route was nearby (capped at 1.25x the local speed, so a road walk stays
        # straight), and the local horizontal speed times the moving time.
        path = (max(chord, 0.5 * (min(chord * tort, FILL_SPEED_CAP * v_h * t_move) + v_h * t_move))
                if t_move > 0 else 0.0)
        material = t_move >= 300.0 and ((dz is not None and abs(dz) >= 100.0) or path >= 528.0)
        rec.update(status="moving" if material else "stopped", reason=None,
                   moving_min=round(t_move / 60.0, 1), stopped_min=round(t_stop / 60.0, 1),
                   path_ft=_r(path), winding=round(path / chord, 2) if chord >= 1.0 else None)
        records.append(rec)
        windings.append(path / chord if chord >= 1.0 else 1.0)

        keep(last, k + 1)
        last = k + 1
        step = max(FILL_STEP_S, T / FILL_MAX_POINTS)
        ts = t[k] + np.arange(step, T - 0.5, step)
        frac = (np.clip((ts - t[k] - t_stop) / t_move, 0.0, 1.0) if t_move > 0
                else np.zeros(len(ts)))
        parts["time"].extend(datetime.fromtimestamp(float(s), tz=timezone.utc) for s in ts)
        parts["lat"].append(trk.lat[k] + frac * (trk.lat[k + 1] - trk.lat[k]))
        parts["lon"].append(trk.lon[k] + frac * (trk.lon[k + 1] - trk.lon[k]))
        parts["ele"].append(e_a + frac * dz if dz is not None else np.full(len(ts), np.nan))
        parts["hr"].append(np.full(len(ts), np.nan))
        parts["fid"].append(np.full(len(ts), g, dtype=int))
        count += len(ts)
    keep(last, n)

    out = Track(parts["time"], np.concatenate(parts["lat"]), np.concatenate(parts["lon"]),
                np.concatenate(parts["ele"]), np.concatenate(parts["hr"]),
                np.concatenate(parts["fid"]))
    for rec in records:
        k = rec.pop("_k")
        rec["_a"], rec["_b"] = new_index[k], new_index[k + 1]
    return out, records, windings


# ----------------------------------------------------------------------------
# ascent structure
# ----------------------------------------------------------------------------

def find_summit(t, ele):
    """
    Global high point, and where the descent begins: the last time the track was within LEAVE_TOP_FT of the
    top before it went down for good (more than 80 ft below the top, and 120 ft below on average over the
    next 30 s). Starting where you left the top, not at the 80-ft mark, keeps the first part of the way down
    in the descent; in a recording that starts at the summit (a descent-only file) that's its first minutes.
    """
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
            k = i - 1
            while k > summit and not (np.isfinite(ele[k]) and ele[k] >= top - LEAVE_TOP_FT):
                k -= 1
            return summit, k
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


def build_bins(trk, ele, dt, gain_i, idx, bin_ft, filled_iv=None):
    """
    Consecutive bins of ~bin_ft moving gain over the ascent's moving intervals.
    filled_min is the part of a bin's moving time that is a filled pause.
    """
    bins = []
    if len(idx) == 0:
        return bins
    hr = trk.hr
    if filled_iv is None:
        filled_iv = np.zeros(len(dt), dtype=bool)
    g = s = hs = hw = before = fs = 0.0
    k0 = None

    def close(k_end):
        start_e, end_e = ele[k0], ele[k_end + 1]
        # A bin that is mostly a filled pause has only a few recorded HR samples; don't report them.
        hr_ok = hw > 0 and fs <= 0.25 * s
        return {
            "start_ele": _r(start_e),
            "end_ele": _r(end_e),
            "mid_ele": _r(0.5 * (start_e + end_e)),
            "gain": _r(g, 1),
            "time_min": _r(s / 60.0, 2),
            "rate": _r(g / s * 3600.0) if s > 0 else None,
            "avg_hr": _r(hs / hw, 1) if hr_ok else None,
            "filled_min": _r(fs / 60.0, 2),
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
        if filled_iv[k]:
            fs += dt[k]
        h0, h1 = hr[k], hr[k + 1]
        if np.isfinite(h0) and np.isfinite(h1):
            hs += 0.5 * (h0 + h1) * dt[k]
            hw += dt[k]
        last_k = k
        if g >= bin_ft:
            bins.append(close(k))
            before += s
            g = s = hs = hw = fs = 0.0
            k0 = None
    if k0 is not None and g >= 0.3 * bin_ft and s >= 60.0:
        bins.append(close(last_k))
    return bins


def best_hour(trk, dt, gain_i, gain_sel, moving, a, b):
    """
    The most gain in any BEST_HOUR_S of elapsed time on the ascent, points a to b (RMI's hour test is an hour
    of climbing, stops included). Gain counts on the intervals in gain_sel (within an elevation segment,
    filled pauses included, as in ascent_gain). None when the ascent is shorter than the window.
    """
    t = trk.t
    if b <= a or t[b] - t[a] < BEST_HOUR_S:
        return None
    g = np.where(gain_sel[a:b], gain_i[a:b], 0.0)
    cum = np.concatenate([[0.0], np.cumsum(g)])            # gain from point a to each point a..b
    starts = np.arange(a, b + 1)
    ends = np.searchsorted(t, t[starts] + BEST_HOUR_S, side="left")
    ok = ends <= b
    starts, ends = starts[ok], ends[ok]
    gains = cum[ends - a] - cum[starts - a]
    k = int(np.argmax(gains))
    s, e = int(starts[k]), int(ends[k])
    sel = np.zeros(len(dt), dtype=bool)
    sel[s:e] = True
    return {
        "gain": _r(float(gains[k])),
        "start": local_time(trk.time[s]).strftime("%H:%M"),
        "end": local_time(trk.time[e]).strftime("%H:%M"),
        "moving_min": _r(float(dt[sel & moving].sum()) / 60.0, 1),
        "hr": _r(tw_mean_hr(trk.hr, dt, sel & moving), 1),
    }


def compact_track(trk, ele, dt, dist_i, moving, a, b):
    """
    The path from point a to point b as a point every TRACK_STEP_FT of distance (more apart on very long
    climbs, at most TRACK_MAX_POINTS): [lat, lon, elevation ft, moving minutes from a, mean moving HR since
    the previous point]. Small enough to keep in the stored summary: the report matches routes on the trail
    climbs share, and compares them on the elevations they share, with it.
    """
    if b <= a:
        return []
    iv = np.arange(a, b)
    cum_d = np.concatenate([[0.0], np.cumsum(dist_i[iv])])
    cum_m = np.concatenate([[0.0], np.cumsum(np.where(moving[iv], dt[iv], 0.0))])
    h0, h1 = trk.hr[iv], trk.hr[iv + 1]
    hr_ok = moving[iv] & np.isfinite(h0) & np.isfinite(h1)
    cum_hw = np.concatenate([[0.0], np.cumsum(np.where(hr_ok, dt[iv], 0.0))])
    cum_hs = np.concatenate([[0.0], np.cumsum(np.where(hr_ok, 0.5 * (h0 + h1) * dt[iv], 0.0))])
    step = max(TRACK_STEP_FT, cum_d[-1] / max(1, TRACK_MAX_POINTS - 1))
    marks = np.arange(0.0, cum_d[-1], step)
    picks = np.unique(np.concatenate([np.searchsorted(cum_d, marks, side="left"), [len(cum_d) - 1]]))
    out, prev = [], None
    for p in picks:
        i = a + int(p)
        if not np.isfinite(ele[i]):
            continue
        hw = cum_hw[p] - (cum_hw[prev] if prev is not None else 0.0)
        hs = cum_hs[p] - (cum_hs[prev] if prev is not None else 0.0)
        out.append([round(float(trk.lat[i]), 5), round(float(trk.lon[i]), 5), int(round(float(ele[i]))),
                    round(float(cum_m[p]) / 60.0, 2), _r(hs / hw) if hw > 0 else None])
        prev = p
    return out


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
    # Bins that are mostly a filled pause have no heart rate to speak of.
    rows = [b for b in bins if b["avg_hr"] and b["rate"] and b["time_min"]
            and b["moving_start_min"] * 60.0 >= WARMUP_S
            and (b.get("filled_min") or 0) <= 0.25 * b["time_min"]]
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
    notes = []   # the decisions below, in order, kept in the result as analysis_log for auditing

    def note(level, fmt, *args):
        text = fmt % args
        notes.append(f"{logging.getLevelName(level)}: {text}")
        logger.log(level, "%s: %s", name, text)

    rows = load_gpx(source)
    if len(rows) < 50:
        logger.warning("%s: only %d usable track points, skipping", name, len(rows))
        return None
    trk = Track.from_rows(rows)
    note(logging.INFO, "loaded %d track points, %s to %s UTC", len(trk),
         trk.time[0].astimezone(timezone.utc).strftime("%Y-%m-%d %H:%M:%S"),
         trk.time[-1].astimezone(timezone.utc).strftime("%Y-%m-%d %H:%M:%S"))

    a, b, trim = trim_vehicle(trk)
    if a > 0 or b < len(trk) - 1:
        note(logging.INFO, "trimmed vehicle segments (%.1f min at start, %.1f min at end; kept points %d-%d)",
             trim["start_trim_min"], trim["end_trim_min"], a, b)
        trk = trk.subset(a, b + 1)
    trk, gaps, windings = fill_gaps(trk)
    for g in gaps:
        if g["status"] == "moving":
            note(logging.INFO, "recording paused %.1f min at %s (%+d ft); filled as %.1f min moving, %.1f stopped",
                 g["min"], g["start"], g["ele_change"] or 0, g["moving_min"], g["stopped_min"])
        else:
            note(logging.INFO, "recording paused %.1f min at %s: %s%s", g["min"], g["start"], g["status"],
                 f" ({g['reason']})" if g.get("reason") else "")
    n = len(trk)
    t = trk.t

    ele, seg, seg_reason, masked_runs, quality = prepare_elevation(trk)
    if not np.isfinite(ele).any():
        logger.warning("%s: no usable elevation, skipping", name)
        return None
    dt = np.diff(t)
    filled_iv = (trk.fill_id[:-1] >= 0) | (trk.fill_id[1:] >= 0)
    in_seg = (seg[:-1] >= 0) & (seg[:-1] == seg[1:])
    pause = dt > PAUSE_S                      # pauses that could not be filled
    stops, iv_stop = detect_stops(trk, ele)
    dist_i, raw_i = path_steps(trk, iv_stop, windings)
    moving = in_seg & ~iv_stop
    gain_i, loss_i = interval_gain_loss(ele, seg)

    summit, descent_start = find_summit(t, ele)
    pause_spans = [(int(k), int(k) + 1) for k in np.where(pause)[0]]
    note(logging.INFO, "elevation: %d segments, %d samples masked (%d zero, %d spikes), %d bridged, %d impossible "
         "steps; %d stops; median sample interval %.1f s", quality["segments"], quality["masked_samples"],
         quality["zero_samples"], quality["spike_samples"], quality["bridged_samples"], quality["impossible_steps"],
         len(stops), quality["sample_interval_s"])
    summit_c = clip_before_summit_stop(t, ele, summit, stops + pause_spans)
    if summit_c != summit:
        note(logging.INFO, "ascent ends at a stop near the summit (%.1f min before the high point)",
             (t[summit] - t[summit_c]) / 60.0)
    first = int(np.argmax(np.isfinite(ele)))
    first = min(first, summit_c)
    cs = find_climb_start(t, ele, first, summit_c)
    if cs != first:
        note(logging.INFO, "climb start moved %.1f min past an opening downhill (%.0f -> %.0f ft)",
             (t[cs] - t[first]) / 60.0, ele[first], ele[cs])
    note(logging.INFO, "ascent from point %d (%.0f ft) to point %d (%.0f ft); high point at point %d (%.0f ft); "
         "descent from point %d", cs, ele[cs], summit_c, ele[summit_c], summit, ele[summit], descent_start)

    asc = np.zeros(n - 1, dtype=bool)
    asc[cs:summit_c] = True
    am = asc & moving
    asc_idx = np.where(am)[0]
    moving_s = float(dt[am].sum())
    moving_gain = float(gain_i[am].sum())
    ascent_gain = float(gain_i[asc & in_seg].sum())          # everything climbed, stops and fills included
    filled_gain = float(gain_i[asc & in_seg & filled_iv].sum())
    recorded_gain = ascent_gain - filled_gain
    filled_moving_s = float(dt[am & filled_iv].sum())
    filled_stopped_s = float(dt[asc & iv_stop & filled_iv].sum())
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
        "dist_mi": _r(float(dist_i[desc].sum()) / 5280.0, 2),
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
        elapsed_vam = (ascent_gain + unrec) / ascent_s * 3600.0 if ascent_s > 0 else None
        mean_hr = tw_mean_hr(trk.hr, dt, am)
        if mean_hr:
            economy = moving_vam / mean_hr
            if mean_hr - rest_hr >= 10:
                net_econ = moving_vam / (mean_hr - rest_hr)
        load_vam = moving_vam * load_factor
        load_net = net_econ * load_factor if net_econ else None
        mid = 0.5 * (ele[:-1] + ele[1:])
        mean_moving_ele = float(np.sum(mid[am] * dt[am]) / moving_s)
        bins = build_bins(trk, ele, dt, gain_i, asc_idx, bin_ft, filled_iv)
        bands = band_stats(ele, dt, gain_i, am, moving_vam)
        # Heart-rate drift only from recorded intervals (filled pauses have no HR).
        drift = drift_metrics(trk, dt, gain_i, np.where(am & ~filled_iv)[0], bins) if has_hr else None
    hour = best_hour(trk, dt, gain_i, asc & in_seg, moving, cs, summit_c) if kind == "ascent" else None
    if hour:
        note(logging.INFO, "best hour: %d ft from %s to %s (%.1f min moving)", hour["gain"], hour["start"],
             hour["end"], hour["moving_min"])
    track = {"ascent": compact_track(trk, ele, dt, dist_i, moving, cs, summit_c) if kind == "ascent" else [],
             "descent": compact_track(trk, ele, dt, dist_i, moving, descent_start, n - 1)
             if d_loss >= MIN_ASCENT_GAIN_FT else []}

    # stop / pause log
    def phase(i):
        if i < cs:
            return "approach"
        if i < summit_c:
            return "ascent"
        return "descent" if i >= descent_start else "summit"

    fill_pt = trk.filled

    def recorded_parts(sa, sb):
        """A stop span split at filled points; recorded parts of at least STOP_MIN_S."""
        parts, i = [], sa
        while i <= sb:
            if fill_pt[i]:
                i += 1
                continue
            j = i
            while j < sb and not fill_pt[j + 1]:
                j += 1
            if t[j] - t[i] >= STOP_MIN_S:
                parts.append((i, j))
            i = j + 1
        return parts

    def mean_ele(sa, sb):
        vals = [x for x in (ele[sa], ele[sb]) if np.isfinite(x)]
        return _r(np.mean(vals)) if vals else None

    stop_rows = []
    for sa0, sb0 in stops:
        # The stopped part of a filled pause is listed with its pause below.
        for sa, sb in recorded_parts(sa0, sb0) if fill_pt[sa0:sb0 + 1].any() else [(sa0, sb0)]:
            stop_rows.append((sa, {"type": "stop", "phase": phase(sa),
                                   "start": local_time(trk.time[sa]).strftime("%H:%M:%S"),
                                   "end": local_time(trk.time[sb]).strftime("%H:%M:%S"),
                                   "min": round((t[sb] - t[sa]) / 60.0, 1), "ele": mean_ele(sa, sb)}))
    for sa, sb in pause_spans:
        stop_rows.append((sa, {"type": "pause", "phase": phase(sa), "filled": False,
                               "start": local_time(trk.time[sa]).strftime("%H:%M:%S"),
                               "end": local_time(trk.time[sb]).strftime("%H:%M:%S"),
                               "min": round((t[sb] - t[sa]) / 60.0, 1), "ele": mean_ele(sa, sb)}))
    gap_log = []
    for g in gaps:
        a_, b_ = g.pop("_a"), g.pop("_b")
        g["phase"] = phase(a_)
        gap_log.append(g)
        if g["status"] != "unfilled":
            stop_rows.append((a_, {"type": "pause", "phase": g["phase"], "filled": True,
                                   "start": g["start"], "end": g["end"], "min": g["min"],
                                   "ele": mean_ele(a_, b_), "moving_min": g["moving_min"],
                                   "stopped_min": g["stopped_min"]}))
    stop_log = [row for _, row in sorted(stop_rows, key=lambda r: r[0])]
    asc_stops = sum(1 for s in stop_log if s["phase"] == "ascent")

    # totals for the whole outing: everything climbed and covered, filled pauses included
    total_gain = float(gain_i[in_seg].sum())
    total_loss = float(loss_i[in_seg].sum())
    total_moving_s = float(dt[~iv_stop & ~pause].sum())

    # data quality notes
    missing_start_s = float(t[first] - t[0])
    missing_start_mi = float(dist_i[:first].sum()) / 5280.0 if first > 0 else 0.0
    later_masked = [r for r in masked_runs if r[0] > first]
    quality.update({
        "vehicle_trim": trim,
        "missing_start_min": _r(missing_start_s / 60.0, 1),
        "missing_start_mi": _r(missing_start_mi, 2),
        "masked_runs_after_start": len(later_masked),
        "masked_min_after_start": _r(sum(t[r[1]] - t[r[0]] for r in later_masked) / 60.0, 1),
        "has_hr": has_hr,
        "pauses": len(gaps),
        "pauses_filled": sum(1 for g in gaps if g["status"] != "unfilled"),
        "raw_distance_mi": _r(float(raw_i.sum()) / 5280.0, 2),
        "gps_wander_mi": _r(float((raw_i - dist_i)[~filled_iv & ~pause].sum()) / 5280.0, 2),
        "filled_distance_mi": _r(float(dist_i[filled_iv].sum()) / 5280.0, 2),
        # inputs, for auditing: points after vehicle trimming (synthetic fill points included), and how
        # much of the recording carries heart rate
        "points": int(n),
        "recorded_points": int((~fill_pt).sum()),
        "hr_coverage_pct": _r(100.0 * float(np.isfinite(trk.hr[~fill_pt]).sum()) / max(1, int((~fill_pt).sum())), 1),
    })
    phases = {k: local_time(trk.time[i]).strftime("%H:%M:%S") for k, i in (
        ("first_point", 0), ("first_elevation", first), ("climb_start", cs), ("summit_arrival", summit_c),
        ("high_point", summit), ("descent_start", min(descent_start, n - 1)), ("last_point", n - 1))}
    flags = []
    if missing_start_s > 120:
        flags.append("partial-start")
    if any(g["status"] == "moving" for g in gaps):
        flags.append("pause-filled")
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
        # UTC epoch seconds of the first and last analyzed point (after vehicle trimming).
        # Profile times are minutes from start_epoch; terrain labels are stored in epoch seconds.
        "start_epoch": round(float(t[0]), 1),
        "end_epoch": round(float(t[-1]), 1),
        "max_ele": _r(np.nanmax(ele)),
        "start_ele": _r(ele[cs]),
        "summit_ele": _r(ele[summit_c]),
        "total_elapsed_hr": _r((t[-1] - t[0]) / 3600.0, 2),
        "ascent_hr": _r(ascent_s / 3600.0, 2),
        "moving_hr": _r(moving_s / 3600.0, 2),
        "stopped_hr": _r(stopped_s / 3600.0, 2),
        "paused_hr": _r(paused_s / 3600.0, 2),
        "no_elevation_hr": _r(no_ele_s / 3600.0, 2),
        "filled_moving_hr": _r(filled_moving_s / 3600.0, 2),
        "filled_stopped_hr": _r(filled_stopped_s / 3600.0, 2),
        "ascent_gain": _r(ascent_gain),
        "moving_gain": _r(moving_gain),
        "recorded_gain": _r(recorded_gain),
        "filled_gain": _r(filled_gain),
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
        "ascent_dist_mi": _r(float(dist_i[asc].sum()) / 5280.0, 2),
        "distance_mi": _r(float(dist_i.sum()) / 5280.0, 2),
        "total_gain": _r(total_gain),
        "total_loss": _r(total_loss),
        "total_moving_hr": _r(total_moving_s / 3600.0, 2),
        "start_latlon": [round(float(s_lat), 5), round(float(s_lon), 5)],
        "summit_latlon": [round(float(trk.lat[summit]), 5), round(float(trk.lon[summit]), 5)],
        "bands": bands,
        "drift": drift,
        "descent": descent,
        "light": light,
        "phases": phases,
        "best_hour": hour,
        "track": track,
        "num_stops_ascent": asc_stops,
        "num_stops_total": len(stop_log),
        "stop_log": stop_log,
        "gaps": gap_log,
        "bins": bins,
        "quality": quality,
        "flags": flags,
    }
    note(logging.INFO,
         "result: %s; ascent %.2f h (moving %.2f incl. %.2f filled, stopped %.2f, paused %.2f), "
         "ascent gain %d ft (moving %d, filled %d, unrecorded %d), distance %.2f mi (raw %.2f)",
         kind, ascent_s / 3600.0, moving_s / 3600.0, filled_moving_s / 3600.0,
         stopped_s / 3600.0, paused_s / 3600.0, ascent_gain, moving_gain, filled_gain, unrec,
         dist_i.sum() / 5280.0, raw_i.sum() / 5280.0)
    result["analysis_log"] = notes
    result["sanity_issues"] = run_sanity_checks(result)
    if include_profile:
        result["profile"] = build_profile(trk, ele, sun, dist_i, pause, iv_stop, in_seg,
                                          cs, summit_c, descent_start, filled_iv)
    return _builtin(result)


def build_profile(trk, ele, sun, dist_i, pause, iv_stop, in_seg, cs, summit_c, descent_start,
                  filled_iv=None, points=PROFILE_POINTS):
    """
    Downsampled track for charts and the map: one sample about every
    total/points seconds, plus every pause boundary so gaps show up. t is
    minutes from the first point (start_epoch in the result). d is the
    cleaned distance. state is the interval that starts at the sample: move,
    stop, pause (unfilled), fill (recording paused, estimated) or noele.
    """
    t = trk.t
    n = len(t)
    if n < 2:
        return []
    if filled_iv is None:
        filled_iv = np.zeros(n - 1, dtype=bool)
    step = max(5.0, (t[-1] - t[0]) / points)
    marks = np.floor((t - t[0]) / step)
    keep = np.concatenate([[True], marks[1:] != marks[:-1]])
    keep[-1] = True
    edges = np.where(pause | (filled_iv != np.concatenate([[False], filled_iv[:-1]])))[0]
    keep[edges] = True
    keep[np.minimum(edges + 1, n - 1)] = True
    dist = np.concatenate([[0.0], np.cumsum(dist_i)]) / 5280.0
    out = []
    for i in np.where(keep)[0]:
        k = min(i, n - 2)
        if pause[k]:
            state = "pause"
        elif filled_iv[k]:
            state = "fill"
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


def summary_of(result):
    """The per-climb fields stored for the report: the result without the chart-only detail (DETAIL_ONLY_KEYS)."""
    return {k: v for k, v in result.items() if k not in DETAIL_ONLY_KEYS}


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
    for g in r.get("gaps") or []:
        dz = g.get("ele_change")
        dz_txt = f"{dz:+,} ft" if dz is not None else "elevation unknown"
        at = f"recording paused {g['min']:.0f} min at {g['start'][:5]}"
        if g["status"] == "moving":
            stop_txt = f" and {g['stopped_min']:.0f} min stopped" if g["stopped_min"] >= 1 else ""
            issues.append(f"INFO: {at} ({dz_txt}, {g['straight_ft']:,} ft in a straight line); filled in as "
                          f"{g['moving_min']:.0f} min moving{stop_txt}, about {g['path_ft'] / 5280.0:.2f} mi")
        elif g["status"] == "stopped":
            if g["moving_min"] < 1:
                issues.append(f"INFO: {at} without going anywhere; counted as a stop")
            else:
                issues.append(f"INFO: {at}; counted as {g['stopped_min']:.0f} min stopped and "
                              f"{g['moving_min']:.0f} min moving")
        else:
            issues.append(f"WARNING: {at} ({dz_txt}) and not filled in: {g['reason']}")
    wander, raw = q.get("gps_wander_mi") or 0, q.get("raw_distance_mi") or 0
    if wander >= 0.2 and raw and wander / raw >= 0.05:
        issues.append(f"INFO: {wander:.2f} mi of GPS wander removed from the distance "
                      f"({raw:.2f} mi point to point)")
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
        filled_txt = f" ({_f(r.get('filled_moving_hr'), '.2f')} filled)" if r.get("filled_moving_hr") else ""
        print(f"  max {_f(r['max_ele'], 'd')} ft   elapsed {_f(r['total_elapsed_hr'], '.2f')} h   "
              f"ascent {_f(r['ascent_hr'], '.2f')} h = moving {_f(r['moving_hr'], '.2f')}{filled_txt} + "
              f"stopped {_f(r['stopped_hr'], '.2f')} + paused {_f(r['paused_hr'], '.2f')} + "
              f"no-elevation {_f(r['no_elevation_hr'], '.2f')} h")
        print(f"  ascent gain {_f(r['ascent_gain'], 'd')} ft (moving {_f(r['moving_gain'], 'd')}, "
              f"filled {_f(r['filled_gain'], 'd')}, unrecorded {_f(r['unrecorded_gain'], 'd')})   "
              f"net {_f(r['start_ele'], 'd')} -> {_f(r['summit_ele'], 'd')} ft")
        q = r["quality"]
        print(f"  distance {_f(r['distance_mi'], '.2f')} mi (up {_f(r['ascent_dist_mi'], '.2f')}, down "
              f"{_f(r['descent']['dist_mi'], '.2f')}; point to point {_f(q.get('raw_distance_mi'), '.2f')}, "
              f"GPS wander -{_f(q.get('gps_wander_mi'), '.2f')}, filled +{_f(q.get('filled_distance_mi'), '.2f')})"
              f"   total gain/loss {_f(r['total_gain'], 'd')}/{_f(r['total_loss'], 'd')} ft")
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
                fill = (f"  (filled: {s['moving_min']:.1f} min moving, {s['stopped_min']:.1f} stopped)"
                        if s.get("filled") else "")
                print(f"    {i:02d} {s['phase']:<8} {s['type']:<5} {s['start']}-{s['end']}  "
                      f"{s['min']:5.1f} min  ~{_f(s['ele'], 'd')} ft{fill}")

        if show_bins and r["bins"]:
            print(f"  Ascent {r['bin_ft']}-ft bins (moving time only)")
            for b in r["bins"]:
                print(f"    {_f(b['start_ele'], 'd'):>5}->{_f(b['end_ele'], 'd'):>5}  "
                      f"{_f(b['time_min'], '5.1f')} min  {_f(b['rate'], '5d')} ft/h  "
                      f"HR {_f(b['avg_hr'], '.0f')}  {b['start']}-{b['end']}")


def main(argv=None):
    parser = argparse.ArgumentParser(description="Alpine climbing GPX fitness analyzer v5")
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
