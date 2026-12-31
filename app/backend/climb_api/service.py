"""
Business logic for the climb app, independent of where data is stored.

Every call takes the caller's user id (the Cognito `sub` in AWS) and only ever
touches that user's items and objects:
    raw/{user}/{climb_id}.gpx       the uploaded file
    results/{user}/{climb_id}.json  full analyzer result (bins, chart profile)
    weather-context/{user}/{climb_id}/<build>.{owner,private}.json   its conditions estimate
and one item per climb plus one settings item in the table.

Settings that only change derived numbers (body weight, resting HR, pack
weight) are applied when data is read, so changing them never re-processes
files. A time-zone change does re-process, because local times are part of
the analysis.

Each analyzed climb records the analyzer build that made its results
(ANALYZER_BUILD: the version plus a hash of analyzer.py). Climbs from any
other build are outdated. queue_reanalysis re-analyzes them across every
account, after each deploy that changes the analyzer (api_stack.py) or when
a sysop asks. That re-analysis is quiet: climbs stay READY, with their
results on show, until the new results replace them, so reports keep every
climb throughout, and a climb the new analyzer can't handle keeps its
previous results.

Labels are what the climber says about a climb (ground truth for research):
independent base-terrain, snow-surface and travel-mode segments in UTC epoch
seconds, whether each layer is fully marked, effort, footwear and notes. The
server adds ascent-moving-time aggregates from the stored analysis profile.
Labels live on the climb item, so re-analysis keeps them and deleting the climb
deletes them.

Profiles: sign-up ends by creating one, with the name, birth month and year,
and whether it's public. It also gets its address for good, the handle
(first-last-NNNN, like jay-painter-4821), which the site's URLs use:
/u/<handle>. A separate item per handle points back to the account, so
handles stay unique. Profiles are private by default. Public ones can be
read without signing in (the public_* methods), and those reads never
include file names, notes, weight, resting heart rate or settings.

Conditions estimates (weather): after each analysis the climb is queued for an
estimate (weather_jobs.py) unless it lies outside the covered area. The Rust
weather functions write the snapshot objects and the climb's `weather` field;
this service only queues, reads and deletes them. Estimates are owner-only:
visitor responses never carry `weather`, and nothing here feeds the report or
conditioning.
"""

import json
import logging
import math
import re
import secrets
import unicodedata
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone

from climb_core import analyzer, audit, conditioning, fingerprint, report

log = logging.getLogger("climb_api")

MAX_UPLOAD_BYTES = 30 * 1024 * 1024
MAX_CLIMBS_PER_USER = 2000
MAX_LABEL = 120
MAX_FILENAME = 200
ANALYZER_VERSION = analyzer.VERSION   # the version people see, e.g. "v5.2"
# The build each climb's results come from: the version plus a hash of analyzer.py, so any change to the
# analyzer makes every climb outdated, whether or not the version was bumped (climb_core/fingerprint.py).
ANALYZER_BUILD = f"{analyzer.VERSION}+{fingerprint.analysis_fingerprint()}"
REANALYSIS_STALE_S = 15 * 60      # a queued re-analysis not done by then counts as lost (see the dead-letter queue)
# Base terrain that isn't trail. Legacy documents may still use snow here; new labels put it in surface.
TERRAIN_KINDS = ("road", "offtrail", "talus", "scramble", "snow")
SURFACE_KINDS = ("snow",)
TRAVEL_MODE_KINDS = ("snowshoes",)
EFFORTS = ("easy", "steady", "hard", "max")
FOOTWEAR = ("trail-runners", "hiking-boots", "mountaineering-boots", "other")
MAX_SEGMENTS = 300
MAX_NOTES = 2000
MIN_SEGMENT_S = 1.0
SYSOP_GROUP = "sysop"             # Cognito group of system operators (see http.py)
DEFAULT_SETTINGS = {"body_weight_lb": 165, "rest_hr": 60, "tz": analyzer.DEFAULT_TZ}
USER_RE = re.compile(r"^[A-Za-z0-9._:@-]{1,128}$")
ID_RE = re.compile(r"^[0-9a-f]{16}$")
# Profile addresses: lowercase words and digits joined by hyphens. No dots: the site serves any
# path whose last part has a dot as a file (web_stack.py, SPA_REWRITE).
HANDLE_RE = re.compile(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
MAX_HANDLE = 60
HANDLE_TRIES = 12                 # random numbers tried for a name before giving up
MAX_NAME = 40
MIN_AGE = 13
NOT_PUBLIC = "This profile is private or doesn't exist."
# Fields a public profile never shows, wherever they appear in a result or report.
PRIVATE_KEYS = frozenset({"body_weight", "rest_hr", "file", "filename", "settings", "weather"})
# A climb's conditions estimate (`weather` on the item). The Rust enrichment writes READY, PARTIAL,
# WAITING_CACHE, FAILED, STALE, NOT_APPLICABLE and OUTSIDE_COVERAGE; this service writes QUEUED,
# NOT_APPLICABLE and OUTSIDE_COVERAGE. NOT_REQUESTED means there's no `weather` yet; PROCESSING is reserved.
WEATHER_STATES = ("NOT_REQUESTED", "QUEUED", "WAITING_CACHE", "PROCESSING", "READY", "PARTIAL", "FAILED", "STALE",
                  "NOT_APPLICABLE", "OUTSIDE_COVERAGE")
WEATHER_PENDING = ("QUEUED", "WAITING_CACHE", "PROCESSING")
# A pending estimate not written to for this long counts as lost (an SQS send failure, a rejected or dead-lettered
# job): the owner can ask again. A cache wait is redelivered every 15 min for at most 12 receives, about 3 h.
WEATHER_STALE_S = 4 * 3600
# The weather coverage, pnw-v1: Washington, Oregon and Idaho plus about half a degree, inclusive. The Rust twin
# is climb_weather::coverage::PNW_V1; both must equal "pnw_v1_bounds" in
# app/rust/fixtures/contracts/weather-window-requests-v1.json.
PNW_V1_BOUNDS = {"south": 41.5, "north": 49.5, "west": -125.3, "east": -110.5}
OUTSIDE_COVERAGE = ("No conditions estimate: this climb is outside the weather coverage "
                    "(Washington, Oregon and Idaho).")
WEATHER_SUMMARY_KEYS = ("temperature", "precipitation", "wind", "snow_ground", "overall_confidence")
WEATHER_BACKFILL_DAYS = 62
WEATHER_BACKFILL_LIMIT = 50
METRIC_KEYS = (
    "kind", "date", "start_local", "start_epoch", "end_epoch", "total_elapsed_hr",
    "max_ele", "moving_gain", "ascent_gain", "distance_mi",
    "total_gain", "total_loss", "moving_hr", "moving_vam", "load_vam",
    "mean_moving_hr", "net_economy", "load_net_economy", "num_stops_ascent", "flags",
)


class ApiError(Exception):
    def __init__(self, status, message):
        super().__init__(message)
        self.status = status
        self.message = message


class HandleTaken(Exception):
    """Raised by a store when another account already has that profile address."""


class ProfileExists(Exception):
    """Raised by a store when the account already has a profile."""


def _slug(text, max_len=20):
    """'José' -> 'jose': ASCII letters and digits, other runs become one hyphen."""
    ascii_text = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode("ascii")
    return re.sub(r"[^a-z0-9]+", "-", ascii_text.lower()).strip("-")[:max_len].strip("-")


def handle_base(first, last):
    """'Jay', 'Painter' -> 'jay-painter'. Names without any Latin letters or digits become 'climber'."""
    return "-".join(p for p in (_slug(first), _slug(last)) if p) or "climber"


def age_of(year, month, today=None):
    """Whole years from a birth month and year (the birthday counts from the first of its month)."""
    today = today or datetime.now(timezone.utc).date()
    return today.year - year - (1 if today.month < month else 0)


def strip_private(obj):
    """Copy without the owner-only fields (PRIVATE_KEYS), at any depth."""
    if isinstance(obj, dict):
        return {k: strip_private(v) for k, v in obj.items() if k not in PRIVATE_KEYS}
    if isinstance(obj, list):
        return [strip_private(v) for v in obj]
    return obj


def now_iso():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def is_outdated(item):
    """Analyzed (or failed) by another build of the analyzer: re-analysis could change its results."""
    return item.get("status") in ("READY", "FAILED") and item.get("analyzer_build") != ANALYZER_BUILD


def reanalysis_state(item, now=None):
    """
    Where a background re-analysis of this climb by this build stands: "queued", "failed" (the new analysis
    failed, so the climb keeps its results), "stalled" (queued over REANALYSIS_STALE_S ago and never done), or
    None when none is under way. Climbs already on this build can be queued too (a re-run of every climb).
    """
    r = item.get("reanalysis") or {}
    if r.get("build") != ANALYZER_BUILD or item.get("status") not in ("READY", "FAILED"):
        return None
    if r.get("error"):
        return "failed"
    try:
        queued = datetime.strptime(r.get("queued_at") or "", "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
    except ValueError:
        return None
    age = ((now or datetime.now(timezone.utc)) - queued).total_seconds()
    return "queued" if age < REANALYSIS_STALE_S else "stalled"


def weather_compact(item):
    """What a climb's own page shows about its estimate (no object keys), or None when never requested."""
    w = item.get("weather")
    if not isinstance(w, dict):
        return None
    return {**{k: w.get(k) for k in ("state", "generated_at", "summary", "error")}, "stalled": weather_stalled(w)}
def weather_stalled(w, now=None):
    """True when a pending estimate (WEATHER_PENDING) was last written over WEATHER_STALE_S ago, so its job is lost."""
    if not isinstance(w, dict) or w.get("state") not in WEATHER_PENDING:
        return False
    times = []
    for key in ("updated_at", "requested_at"):
        try:
            times.append(datetime.strptime(w.get(key) or "", "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc))
        except (TypeError, ValueError):
            pass
    if not times:
        return True
    return ((now or datetime.now(timezone.utc)) - max(times)).total_seconds() >= WEATHER_STALE_S


def weather_coverage(result):
    """
    "inside", "outside" (any point of the stored profile outside PNW_V1_BOUNDS; a non-finite position counts as
    outside) or None when the result has no profile positions (nothing to estimate).
    """
    points = [p for p in (result or {}).get("profile") or [] if p.get("lat") is not None and p.get("lon") is not None]
    if not points or (result or {}).get("start_epoch") is None:
        return None
    b = PNW_V1_BOUNDS
    for p in points:
        lat, lon = p["lat"], p["lon"]
        if not (isinstance(lat, (int, float)) and isinstance(lon, (int, float))
                and math.isfinite(lat) and math.isfinite(lon)
                and b["south"] <= lat <= b["north"] and b["west"] <= lon <= b["east"]):
            return "outside"
    return "inside"


def weather_context_prefix(user, climb_id=None):
    return f"weather-context/{user}/" + (f"{climb_id}/" if climb_id else "")


def raw_key(user, climb_id):
    return f"raw/{user}/{climb_id}.gpx"


def result_key(user, climb_id):
    return f"results/{user}/{climb_id}.json"


def parse_object_key(key):
    """(user, climb_id) for raw/{user}/{climb_id}.gpx, else None."""
    m = re.match(r"^raw/([^/]+)/([0-9a-f]{16})\.gpx$", key)
    if not m or not USER_RE.match(m.group(1)):
        return None
    return m.group(1), m.group(2)


def check_user(user):
    if not isinstance(user, str) or not USER_RE.match(user):
        raise ApiError(401, "not signed in")
    return user


def check_climb_id(climb_id):
    if not isinstance(climb_id, str) or not ID_RE.match(climb_id):
        raise ApiError(404, "climb not found")
    return climb_id


def _number(body, key, lo, hi, required=False, integer=False):
    if key not in body or body[key] is None:
        if required:
            raise ApiError(400, f"{key} is required")
        return None
    v = body[key]
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        raise ApiError(400, f"{key} must be a number")
    if not lo <= v <= hi:
        raise ApiError(400, f"{key} must be between {lo} and {hi}")
    return int(round(v)) if integer else round(float(v), 1)


def _text(body, key, max_len, required=False):
    v = body.get(key)
    if v is None:
        if required:
            raise ApiError(400, f"{key} is required")
        return None
    if not isinstance(v, str):
        raise ApiError(400, f"{key} must be text")
    v = " ".join(v.split())  # collapse whitespace and drop control characters
    v = "".join(ch for ch in v if ch.isprintable())
    if not v:
        if required:
            raise ApiError(400, f"{key} is required")
        return None
    if len(v) > max_len:
        raise ApiError(400, f"{key} must be at most {max_len} characters")
    return v


def _tz(value):
    if not isinstance(value, str) or len(value) > 64:
        raise ApiError(400, "tz must be an IANA time zone name, e.g. America/Denver")
    try:
        analyzer.ZoneInfo(value)
    except Exception:
        raise ApiError(400, f"unknown time zone: {value}") from None
    return value


def _choice(body, key, allowed):
    v = body.get(key)
    if v is None:
        return None
    if v not in allowed:
        raise ApiError(400, f"{key} must be one of: {', '.join(allowed)}")
    return v


def _flag(body, key):
    v = body.get(key)
    if v is not None and not isinstance(v, bool):
        raise ApiError(400, f"{key} must be true or false")
    return v


def _birth(body, required, current=None):
    """(year, month) from the body, falling back to the current profile's; checks the minimum age."""
    year = _number(body, "birth_year", 1900, datetime.now(timezone.utc).year, required=required, integer=True)
    month = _number(body, "birth_month", 1, 12, required=required, integer=True)
    if current:
        year = current["birth_year"] if year is None else year
        month = current["birth_month"] if month is None else month
    if year is not None and month is not None and age_of(year, month) < MIN_AGE:
        raise ApiError(400, f"Climb is for people {MIN_AGE} and older")
    return year, month


def _notes(v):
    """Free text that keeps line breaks; other control characters are dropped."""
    if v is None:
        return None
    if not isinstance(v, str):
        raise ApiError(400, "notes must be text")
    v = v.replace("\r\n", "\n").replace("\r", "\n")
    v = "".join(ch for ch in v if ch == "\n" or ch.isprintable()).strip()
    if len(v) > MAX_NOTES:
        raise ApiError(400, f"notes must be at most {MAX_NOTES} characters")
    return v or None


def _epoch(v, where):
    if isinstance(v, bool) or not isinstance(v, (int, float)) or not math.isfinite(v) or v <= 0:
        raise ApiError(400, f"{where} must be a time in UTC epoch seconds")
    return float(v)


CLIENT_ERROR_KINDS = ("error", "rejection", "render", "api")
# What could point at a person comes out of a browser's error report before it's logged. The browser
# scrubs the same way (errorReport.ts); this is the copy that counts.
_REPORT_SCRUB = [
    (re.compile(r"eyJ[\w-]+\.[\w-]+\.[\w-]+"), "<token>"),
    (re.compile(r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+"), "<email>"),
    (re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", re.I), "<uuid>"),
    (re.compile(r"\b[0-9a-f]{16}\b"), "<id>"),
    (re.compile(r"/u/[^/\s?#'\"]+"), "/u/<handle>"),
    (re.compile(r"/climbs/[^/\s?#'\"]+"), "/climbs/<id>"),
    (re.compile(r"\?[^\s'\"#)]*"), ""),   # query strings, such as a sign-in callback's code
]


def _report_text(v, limit):
    """Text from an error report: printable, scrubbed and clipped. Anything that isn't text is dropped."""
    if not isinstance(v, str):
        return ""
    v = "".join(ch for ch in v if ch in "\n\t" or ch.isprintable())
    for rx, rep in _REPORT_SCRUB:
        v = rx.sub(rep, v)
    return v.strip()[:limit]


def _parse_segments(value, name, kinds, start, end):
    if not isinstance(value, list):
        raise ApiError(400, f"{name} must be a list of segments")
    known = start is not None and end is not None
    segs = []
    for i, segment in enumerate(value):
        where = f"{name}[{i}]"
        if not isinstance(segment, dict):
            raise ApiError(400, f"{where} must be an object")
        kind = segment.get("kind")
        if kind not in kinds:
            raise ApiError(400, f"{where}.kind must be one of: {', '.join(kinds)}")
        t0 = _epoch(segment.get("t0"), f"{where}.t0")
        t1 = _epoch(segment.get("t1"), f"{where}.t1")
        if t1 <= t0:
            raise ApiError(400, f"{where} must end after it starts")
        if known:
            t0, t1 = max(t0, start), min(t1, end)
            if t1 - t0 < MIN_SEGMENT_S:
                raise ApiError(400, f"{where} is outside the recording")
        t0, t1 = round(t0, 1), round(t1, 1)
        if t1 - t0 < MIN_SEGMENT_S:
            raise ApiError(400, f"{where} is shorter than {MIN_SEGMENT_S:.0f} second")
        segs.append({"t0": t0, "t1": t1, "kind": kind})
    segs.sort(key=lambda x: x["t0"])
    for first, second in zip(segs, segs[1:]):
        if second["t0"] < first["t1"]:
            raise ApiError(400, f"{name} segments overlap")
    return segs


def _parse_layer(body, name, kinds, start, end):
    value = body.get(name)
    if not isinstance(value, dict):
        raise ApiError(400, f"{name} must be an object")
    reviewed = value.get("reviewed", False)
    if not isinstance(reviewed, bool):
        raise ApiError(400, f"{name}.reviewed must be true or false")
    return {
        "reviewed": reviewed,
        "segments": _parse_segments(value.get("segments", []), f"{name}.segments", kinds, start, end),
    }


def parse_labels(body, start=None, end=None):
    """
    Validate the client-owned parts of a labels document. Segments are clipped
    to the recording and may overlap across layers, but not within one layer.
    Legacy snow remains valid in terrain. Derived values always belong to the
    server and are rejected when supplied by a client.
    """
    if not isinstance(body, dict):
        raise ApiError(400, "labels must be an object")
    if "derived" in body:
        raise ApiError(400, "derived labels are computed by the server")

    terrain_value = body.get("terrain", [])
    surface_value = body.get("surface")
    mode_value = body.get("travel_mode")
    counts = [len(terrain_value) if isinstance(terrain_value, list) else 0]
    for value in (surface_value, mode_value):
        counts.append(len(value.get("segments", [])) if isinstance(value, dict)
                      and isinstance(value.get("segments", []), list) else 0)
    if sum(counts) > MAX_SEGMENTS:
        raise ApiError(400, f"at most {MAX_SEGMENTS} label segments")

    terrain = _parse_segments(terrain_value, "terrain", TERRAIN_KINDS, start, end)
    reviewed = body.get("reviewed", False)
    if not isinstance(reviewed, bool):
        raise ApiError(400, "reviewed must be true or false")
    labels = {
        "terrain": terrain,
        "reviewed": reviewed,
        "effort": _choice(body, "effort", EFFORTS),
        "footwear": _choice(body, "footwear", FOOTWEAR),
        "notes": _notes(body.get("notes")),
        "updated_at": now_iso(),
    }
    if surface_value is not None:
        labels["surface"] = _parse_layer(body, "surface", SURFACE_KINDS, start, end)
    if mode_value is not None:
        labels["travel_mode"] = _parse_layer(body, "travel_mode", TRAVEL_MODE_KINDS, start, end)
    return labels


def _kind_at(segments, epoch):
    for segment in segments:
        if segment.get("t0", 0) <= epoch < segment.get("t1", 0):
            return segment.get("kind")
    return None


def _layer_state(reviewed, has_marks):
    if reviewed:
        return "marked", "high"
    if has_marks:
        return "partly-marked", "partial"
    return "unknown", "unknown"


def _derived_layer(reviewed, has_marks, minutes, filled, total):
    provenance, confidence = _layer_state(reviewed, has_marks)
    return {
        "reviewed": reviewed,
        "provenance": provenance,
        "confidence": confidence,
        "minutes": {kind: round(value, 3) for kind, value in minutes.items()},
        "shares": {kind: round(value / total, 4) if total else 0.0 for kind, value in minutes.items()},
        "filled_overlap_minutes": {kind: round(value, 3) for kind, value in filled.items()},
    }


def derive_labels(labels, result):
    """
    Add version 1 ascent-moving-time aggregates without changing user fields.
    Profile times are elapsed minutes; each adjacent interval is assigned by
    its midpoint and by the starting point's analyzer phase/state.
    """
    out = dict(labels)
    out.pop("derived", None)
    profile = result.get("profile") if isinstance(result, dict) else None
    start = result.get("start_epoch") if isinstance(result, dict) else None
    if not isinstance(profile, list) or len(profile) < 2 or isinstance(start, bool) \
            or not isinstance(start, (int, float)) or not math.isfinite(start):
        return out

    terrain_segments = labels.get("terrain") if isinstance(labels.get("terrain"), list) else []
    surface = labels.get("surface") if isinstance(labels.get("surface"), dict) else None
    mode = labels.get("travel_mode") if isinstance(labels.get("travel_mode"), dict) else None
    surface_segments = surface.get("segments", []) if isinstance(surface, dict) else []
    mode_segments = mode.get("segments", []) if isinstance(mode, dict) else []
    surface_segments = surface_segments if isinstance(surface_segments, list) else []
    mode_segments = mode_segments if isinstance(mode_segments, list) else []

    terrain_reviewed = bool(labels.get("reviewed"))
    # A reviewed legacy document meant every unmarked interval was trail and
    # every interval not marked snow was bare. Travel mode was never recorded.
    surface_reviewed = bool(surface.get("reviewed")) if surface is not None else terrain_reviewed
    mode_reviewed = bool(mode.get("reviewed")) if mode is not None else False
    base_kinds = ("trail", "road", "offtrail", "talus", "scramble")
    minutes = {
        "terrain": {kind: 0.0 for kind in base_kinds},
        "surface": {"snow": 0.0},
        "travel_mode": {"snowshoes": 0.0},
    }
    filled = {name: {kind: 0.0 for kind in values} for name, values in minutes.items()}
    total = total_filled = 0.0

    for first, second in zip(profile, profile[1:]):
        if not isinstance(first, dict) or not isinstance(second, dict):
            continue
        t0, t1 = first.get("t"), second.get("t")
        if any(isinstance(t, bool) or not isinstance(t, (int, float)) or not math.isfinite(t) for t in (t0, t1)):
            continue
        dt = float(t1) - float(t0)
        if dt <= 0 or first.get("phase") != "ascent" or first.get("state") not in ("move", "fill"):
            continue
        epoch = float(start) + (float(t0) + float(t1)) * 30.0
        terrain_kind = _kind_at(terrain_segments, epoch)
        base_kind = terrain_kind if terrain_kind in base_kinds[1:] else ("trail" if terrain_reviewed else None)
        snow = terrain_kind == "snow" or _kind_at(surface_segments, epoch) == "snow"
        snowshoes = _kind_at(mode_segments, epoch) == "snowshoes"
        state_fill = first.get("state") == "fill"
        total += dt
        if state_fill:
            total_filled += dt
        for layer, kind in (("terrain", base_kind), ("surface", "snow" if snow else None),
                            ("travel_mode", "snowshoes" if snowshoes else None)):
            if kind is None:
                continue
            minutes[layer][kind] += dt
            if state_fill:
                filled[layer][kind] += dt

    terrain_marks = any(s.get("kind") in base_kinds[1:] for s in terrain_segments if isinstance(s, dict))
    snow_marks = (any(s.get("kind") == "snow" for s in terrain_segments if isinstance(s, dict))
                  or bool(surface_segments))
    derived = {
        "version": 1,
        "basis": "ascent-moving-time",
        "ascent_moving_minutes": round(total, 3),
        "filled_moving_minutes": round(total_filled, 3),
        "terrain": _derived_layer(terrain_reviewed, terrain_marks, minutes["terrain"], filled["terrain"], total),
        "surface": _derived_layer(surface_reviewed, snow_marks, minutes["surface"], filled["surface"], total),
        "travel_mode": _derived_layer(mode_reviewed, bool(mode_segments), minutes["travel_mode"],
                                      filled["travel_mode"], total),
    }
    out["derived"] = derived
    return out


def public_labels(labels):
    """Project labels for visitors without new surface or equipment ranges."""
    if not isinstance(labels, dict):
        return labels
    out = {key: value for key, value in labels.items() if key not in ("notes", "surface", "travel_mode")}
    out["notes"] = None
    derived = labels.get("derived") if isinstance(labels.get("derived"), dict) else {}
    for name in ("surface", "travel_mode"):
        layer = labels.get(name)
        layer_derived = derived.get(name) if isinstance(derived.get(name), dict) else {}
        if isinstance(layer, dict) or layer_derived:
            out[name] = {"reviewed": bool(layer.get("reviewed")) if isinstance(layer, dict)
                         else bool(layer_derived.get("reviewed"))}
    return out


def _refresh_derived_labels(store, user, climb_id, result):
    """
    Recompute aggregates from the latest labels after analysis completes.

    The API and processor Lambdas can write the same climb concurrently, so a
    quiet re-analysis must not replace labels read before analysis began. The
    AWS path compares the exact stored JSON string in DynamoDB. The local path
    holds LocalStore's item lock. A simple store used by a caller gets a
    compare-and-retry fallback.
    """
    table = getattr(store, "table", None)
    pk = getattr(store, "_pk", None)
    if table is not None and callable(pk):
        key = {"pk": pk(user), "sk": f"CLIMB#{climb_id}"}
        for _ in range(8):
            raw_item = table.get_item(Key=key, ConsistentRead=True).get("Item")
            if not raw_item:
                return
            old_json = raw_item.get("labels_json")
            if not old_json:
                return
            labels = json.loads(old_json)
            if not isinstance(labels, dict):
                return
            new_json = json.dumps(derive_labels(labels, result))
            try:
                table.update_item(
                    Key=key,
                    UpdateExpression="SET #labels = :new",
                    ConditionExpression="attribute_exists(pk) AND #labels = :old",
                    ExpressionAttributeNames={"#labels": "labels_json"},
                    ExpressionAttributeValues={":old": old_json, ":new": new_json},
                )
                return
            except Exception as e:
                if getattr(e, "response", {}).get("Error", {}).get("Code") != "ConditionalCheckFailedException":
                    raise
        return

    lock = getattr(store, "lock", None)
    if lock is not None:
        with lock:
            item = store.get_climb(user, climb_id)
            if item and isinstance(item.get("labels"), dict):
                store.update_climb(user, climb_id, {"labels": derive_labels(item["labels"], result)})
        return

    for _ in range(8):
        item = store.get_climb(user, climb_id)
        if not item or not isinstance(item.get("labels"), dict):
            return
        old = item["labels"]
        latest = store.get_climb(user, climb_id)
        if latest and latest.get("labels") == old:
            store.update_climb(user, climb_id, {"labels": derive_labels(old, result)})
            return


class ClimbService:
    def __init__(self, store, reprocess_async, directory=None, system=None, dlq_depth=None, max_accounts=None,
                 reanalyze_async=None, weather_jobs=None, weather_dlq_depths=None, weather_build=None):
        """
        store: storage backend (storage_aws.AwsStore or storage_local.LocalStore)
        reprocess_async(user, climb_ids): schedules process() for those climbs
        directory: user accounts for sysop pages (storage_aws.CognitoDirectory), or None
        system: names of the deployment's resources, shown to sysops (links to the AWS console)
        dlq_depth(): messages waiting in the processing dead-letter queue, or None
        max_accounts: the sign-up cap (the user pool's pre sign-up trigger enforces it), or None
        reanalyze_async(only_outdated): runs queue_reanalysis in the background (the re-analysis function in
            AWS); None runs it during the request
        weather_jobs: weather_jobs.WeatherJobs, or None where there are no weather functions (local mode)
        weather_dlq_depths(): {"acquire": n, "enrich": n} messages in the weather dead-letter queues, or None
        weather_build: the deployed weather build, if known (the sysop backfill skips climbs already on it)
        """
        self.store = store
        self.reprocess_async = reprocess_async
        self.reanalyze_async = reanalyze_async
        self.directory = directory
        self.system = dict(system or {})
        self.dlq_depth = dlq_depth
        self.max_accounts = max_accounts
        self.weather_jobs = weather_jobs
        self.weather_dlq_depths = weather_dlq_depths
        self.weather_build = weather_build

    # ------------------------------------------------------------------ settings
    def get_settings(self, user):
        s = dict(DEFAULT_SETTINGS)
        s.update(self.store.get_settings(user) or {})
        return s

    def put_settings(self, user, body):
        old = self.get_settings(user)
        new = dict(old)
        bw = _number(body, "body_weight_lb", 60, 450)
        rh = _number(body, "rest_hr", 30, 110, integer=True)
        if bw is not None:
            new["body_weight_lb"] = bw
        if rh is not None:
            new["rest_hr"] = rh
        if body.get("tz") is not None:
            new["tz"] = _tz(body["tz"])
        self.store.put_settings(user, new)
        queued = 0
        if new["tz"] != old["tz"]:
            ids = [c["climb_id"] for c in self.store.list_climbs(user) if c["status"] in ("READY", "FAILED")]
            queued = self._queue_reprocess(user, ids)
        return {"settings": new, "reprocessing": queued}

    # ------------------------------------------------------------------ uploads
    def create_upload(self, user, body):
        filename = _text(body, "filename", MAX_FILENAME, required=True)
        filename = filename.replace("\\", "/").split("/")[-1]
        if not filename.lower().endswith(".gpx") or len(filename) <= 4:
            raise ApiError(400, "only .gpx files are supported")
        label = _text(body, "label", MAX_LABEL) or filename[:-4]
        pack = _number(body, "pack_weight_lb", 0, 150)
        if pack is None:
            pack = analyzer.pack_from_name(filename)
        if len(self.store.list_climbs(user)) >= MAX_CLIMBS_PER_USER:
            raise ApiError(409, f"limit of {MAX_CLIMBS_PER_USER} climbs reached; delete some to upload more")
        climb_id = secrets.token_hex(8)
        item = {
            "climb_id": climb_id, "status": "UPLOADING", "filename": filename, "label": label,
            "pack_weight": pack, "uploaded_at": now_iso(), "processed_at": None, "error": None,
            "summary": None, "date": None,
        }
        self.store.put_climb(user, item)
        upload = self.store.presign_upload(raw_key(user, climb_id), MAX_UPLOAD_BYTES)
        return {"climb": self.public_climb(item, self.get_settings(user)), "upload": upload}

    # ------------------------------------------------------------------ processing
    def process(self, user, climb_id):
        """
        Analyze the uploaded GPX for one climb and store the result. Never raises for bad files.

        New uploads, and re-analysis a climber asks for (which sets PROCESSING first), show PROCESSING and
        end READY or FAILED. A climb that is READY or FAILED when its job starts is being re-analyzed in the
        background (queue_reanalysis) and keeps its status meanwhile. A READY one keeps its results until the
        new ones replace them; if the new analysis fails, they stay, and `reanalysis` records the failure.
        """
        item = self.store.get_climb(user, climb_id)
        if not item:
            log.warning("process: no climb item for %s/%s (deleted?)", user, climb_id)
            self.store.delete_objects([raw_key(user, climb_id)])
            return None
        quiet = item["status"] in ("READY", "FAILED")
        if not quiet:
            try:
                self.store.update_climb(user, climb_id, {"status": "PROCESSING", "error": None})
            except KeyError:
                return None
        settings = self.get_settings(user)

        def fail(message):
            if item["status"] == "READY":   # keep the results this climb has
                log.warning("re-analysis failed for %s/%s; it keeps its %s results: %s",
                            user, climb_id, item.get("analyzer_build") or item.get("analyzer_version"), message)
                changes = {"reanalysis": {"build": ANALYZER_BUILD, "error": message, "at": now_iso()}}
            else:
                changes = {"status": "FAILED", "error": message, "processed_at": now_iso(),
                           "analyzer_version": ANALYZER_VERSION, "analyzer_build": ANALYZER_BUILD,
                           "reanalysis": None}
            try:
                self.store.update_climb(user, climb_id, changes)
            except KeyError:
                pass  # deleted meanwhile
            return None

        try:
            data = self.store.get_object(raw_key(user, climb_id))
        except KeyError:
            return fail("the upload was not received; try uploading again")
        if len(data) > MAX_UPLOAD_BYTES:
            return fail(f"file is larger than {MAX_UPLOAD_BYTES // (1024 * 1024)} MB")
        try:
            result = analyzer.analyze(
                data, label=item["label"], pack_weight=item.get("pack_weight") or 0,
                body_weight=settings["body_weight_lb"], rest_hr=settings["rest_hr"],
                tz_name=settings["tz"], include_profile=True,
            )
        except analyzer.GpxError as e:
            return fail(f"not a usable GPX track: {e}")
        except Exception:  # unexpected analyzer failure: log it, show a generic message
            log.exception("analysis failed for %s/%s", user, climb_id)
            return fail("this track could not be processed")
        if result is None:
            return fail("not enough usable track data (needs timestamps, elevation and 50+ points)")
        result["filename"] = item["filename"]
        self.store.put_object(result_key(user, climb_id), json.dumps(result).encode("utf-8"),
                              "application/json")
        summary = analyzer.summary_of(result)
        changes = {
            "status": "READY", "error": None, "processed_at": now_iso(), "summary": summary,
            "date": result["date"], "analyzer_version": ANALYZER_VERSION, "analyzer_build": ANALYZER_BUILD,
            "reanalysis": None,
        }
        try:
            stored = self.store.update_climb(user, climb_id, changes)
        except KeyError:  # the climb was deleted while processing: don't leave its files behind
            self.store.delete_objects([raw_key(user, climb_id), result_key(user, climb_id)])
            return None
        # Read labels only after the new analysis is stored. The compare-and-set
        # refresh cannot overwrite an owner save racing a quiet re-analysis.
        _refresh_derived_labels(self.store, user, climb_id, result)
        if self.weather_jobs:
            try:
                self._queue_weather(user, stored, result)
            except Exception:   # the estimate is extra: never fail the analysis over it
                log.warning("could not queue the weather estimate for %s/%s", user, climb_id, exc_info=True)
        return summary

    def _queue_weather(self, user, item, result):
        """
        Ask for this climb's conditions estimate and record it on the item: QUEUED (keeping the current
        snapshot's keys, so it stays readable until the new one replaces it), or OUTSIDE_COVERAGE or
        NOT_APPLICABLE without sending anything. Returns the new `weather`.
        """
        climb_id, now = item["climb_id"], now_iso()
        old = item.get("weather") if isinstance(item.get("weather"), dict) else {}
        coverage = weather_coverage(result)
        if coverage != "inside":
            weather = {"version": 1, "state": "OUTSIDE_COVERAGE" if coverage == "outside" else "NOT_APPLICABLE",
                       "requested_at": now}
            self.store.update_climb(user, climb_id, {"weather": weather})
            return weather
        keep = {k: old.get(k) for k in ("weather_build", "generated_at", "owner_key", "private_key", "summary")}
        weather = {"version": 1, "state": "QUEUED", **keep, "error": None, "requested_at": now}
        self.store.update_climb(user, climb_id, {"weather": weather})
        previous = None
        summary = old.get("summary")
        # A snapshot the climb still has (READY, PARTIAL, STALE, or one kept while queued or waiting).
        if (old.get("owner_key") and old.get("weather_build") and old.get("generated_at")
                and isinstance(summary, dict) and all(k in summary for k in WEATHER_SUMMARY_KEYS)):
            previous = {"weather_build": old["weather_build"], "generated_at": old["generated_at"],
                        "summary": {k: summary[k] for k in WEATHER_SUMMARY_KEYS}}
        end = result.get("end_epoch")
        if end is None:
            end = result["start_epoch"] + 60 * max((p.get("t") or 0) for p in result["profile"])
        self.weather_jobs.queue(user, climb_id, result["start_epoch"], end, previous)
        return weather

    def _queue_reprocess(self, user, climb_ids):
        """Re-analyze these climbs now: they show as processing until done (a climber's own request)."""
        queued = []
        for cid in climb_ids:
            try:
                self.store.update_climb(user, cid, {"status": "PROCESSING", "error": None})
                queued.append(cid)
            except KeyError:
                pass
        if queued:
            self.reprocess_async(user, queued)
        return len(queued)

    def _queue_quiet(self, user, items, at):
        """
        Re-analyze these READY or FAILED climbs in the background. They keep their status and results until
        process() replaces them; `reanalysis` says it's queued (for this build, since `at`).
        """
        queued = []
        for item in items:
            try:
                self.store.update_climb(user, item["climb_id"], {"reanalysis": {"build": ANALYZER_BUILD, "queued_at": at}})
                queued.append(item["climb_id"])
            except KeyError:
                pass   # deleted since it was listed
        if queued:
            self.reprocess_async(user, queued)
        return len(queued)

    def queue_reanalysis(self, only_outdated=True):
        """
        Re-analyze climbs in every account: those from another analyzer build (outdated), or every analyzed
        or failed climb with only_outdated=False. It's quiet (see process()): reports keep every climb while
        it runs. Climbs already uploading or processing are left alone; they get this build anyway. Runs in
        the re-analysis function (handler_reanalyze.py) after a deploy that changes the analyzer, or when a
        sysop asks. Returns how many climbs were queued.
        """
        at, jobs = now_iso(), {}
        for user, item in self.store.scan_climbs():
            if item["status"] in ("READY", "FAILED") and (not only_outdated or is_outdated(item)):
                jobs.setdefault(user, []).append(item)
        queued = sum(self._queue_quiet(user, items, at) for user, items in jobs.items())
        log.info("re-analysis with %s: %d climbs queued in %d accounts (%s)", ANALYZER_BUILD, queued, len(jobs),
                 "outdated only" if only_outdated else "every climb")
        return {"queued": queued, "users": len(jobs), "only_outdated": only_outdated, "build": ANALYZER_BUILD}

    # ------------------------------------------------------------------ reads
    def _view_summary(self, item, settings):
        s = item.get("summary")
        if not s:
            return None
        s = report.apply_settings(s, settings["body_weight_lb"], settings["rest_hr"],
                                  item.get("pack_weight") or 0)
        s["label"] = item["label"]
        s["id"] = item["climb_id"]
        return s

    def public_climb(self, item, settings, summary=None):
        s = summary if summary is not None else self._view_summary(item, settings)
        state = reanalysis_state(item)
        re_run = item.get("reanalysis") or {}
        return {
            "id": item["climb_id"],
            "status": item["status"],
            "filename": item.get("filename"),
            "label": item.get("label"),
            "pack_weight": item.get("pack_weight") or 0,
            "uploaded_at": item.get("uploaded_at"),
            "processed_at": item.get("processed_at"),
            "error": item.get("error"),
            "date": item.get("date"),
            "analyzer_version": item.get("analyzer_version"),
            "analyzer_build": item.get("analyzer_build"),
            # From another analyzer build than the current one, and where its re-analysis stands.
            "outdated": is_outdated(item),
            "reanalysis": ({"state": state, "error": re_run.get("error"),
                            "at": re_run.get("at") or re_run.get("queued_at")} if state else None),
            "labels": item.get("labels"),
            "metrics": {k: s.get(k) for k in METRIC_KEYS} if s else None,
            # The conditions estimate's state (owner only: _shared_climb drops it).
            "weather": weather_compact(item),
        }

    def list_climbs(self, user):
        settings = self.get_settings(user)
        items = self.store.list_climbs(user)
        items.sort(key=lambda i: (i.get("date") or "", i.get("uploaded_at") or ""), reverse=True)
        return {"climbs": [self.public_climb(i, settings) for i in items], "settings": settings,
                "analyzer_version": ANALYZER_VERSION, "analyzer_build": ANALYZER_BUILD}

    def get_climb(self, user, climb_id):
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        settings = self.get_settings(user)
        detail = None
        if item["status"] == "READY":
            try:
                result = json.loads(self.store.get_object(result_key(user, climb_id)))
            except KeyError:
                result = None
            if result:
                detail = report.apply_settings(result, settings["body_weight_lb"], settings["rest_hr"],
                                               item.get("pack_weight") or 0)
                detail["label"] = item["label"]
                detail["id"] = climb_id
                report.mark_partial_descent(detail)
        return {"climb": self.public_climb(item, settings), "detail": detail, "settings": settings,
                "analyzer_version": ANALYZER_VERSION, "analyzer_build": ANALYZER_BUILD}

    def update_climb(self, user, climb_id, body):
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        changes = {}
        label = _text(body, "label", MAX_LABEL)
        if label is not None:
            changes["label"] = label
        pack = _number(body, "pack_weight_lb", 0, 150)
        if pack is not None:
            changes["pack_weight"] = pack
        if not changes:
            raise ApiError(400, "nothing to change (label, pack_weight_lb)")
        item = self.store.update_climb(user, climb_id, changes)
        return {"climb": self.public_climb(item, self.get_settings(user))}

    def reprocess(self, user, climb_id):
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        if item["status"] == "UPLOADING":
            raise ApiError(409, "the file has not finished uploading")
        self._queue_reprocess(user, [climb_id])
        return {"queued": 1}

    def reprocess_all(self, user, body):
        """
        Re-analyze every finished climb of this account, or (default) only outdated ones. In the background,
        like the site-wide re-analysis: the report keeps every climb while it runs.
        """
        only_outdated = body.get("only_outdated", True)
        if not isinstance(only_outdated, bool):
            raise ApiError(400, "only_outdated must be true or false")
        items = [c for c in self.store.list_climbs(user)
                 if c["status"] in ("READY", "FAILED") and (not only_outdated or is_outdated(c))]
        return {"queued": self._queue_quiet(user, items, now_iso()), "analyzer_version": ANALYZER_VERSION,
                "analyzer_build": ANALYZER_BUILD}

    # ------------------------------------------------------------------ conditions estimate (owner only)
    def get_weather(self, user, climb_id):
        """The climb's estimate state and its owner snapshot (None until one exists or if it can't be read)."""
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        snapshot = None
        key = (item.get("weather") or {}).get("owner_key") if isinstance(item.get("weather"), dict) else None
        if isinstance(key, str) and key.startswith(weather_context_prefix(user, climb_id)) and key.endswith(".owner.json"):
            try:
                snapshot = json.loads(self.store.get_object(key))
            except KeyError:
                snapshot = None
            except Exception:   # unreadable: show the state without it rather than fail the page
                log.warning("could not read the weather snapshot of %s/%s", user, climb_id, exc_info=True)
                snapshot = None
        return {"weather": weather_compact(item), "snapshot": snapshot}

    def refresh_weather(self, user, climb_id):
        """Ask again for this climb's estimate (after the sources have caught up, say)."""
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        if item["status"] != "READY":
            raise ApiError(409, "the climb has to be analyzed first")
        if (item.get("weather") or {}).get("state") == "OUTSIDE_COVERAGE":
            raise ApiError(409, OUTSIDE_COVERAGE)
        if not self.weather_jobs:
            raise ApiError(503, "weather estimates are not available here")
        try:
            result = json.loads(self.store.get_object(result_key(user, climb_id)))
        except KeyError:
            raise ApiError(409, "the climb has to be analyzed first") from None
        try:
            weather = self._queue_weather(user, item, result)
        except KeyError:
            raise ApiError(404, "climb not found") from None
        if weather["state"] == "OUTSIDE_COVERAGE":
            raise ApiError(409, OUTSIDE_COVERAGE)
        return {"weather": weather_compact({"weather": weather})}

    # ------------------------------------------------------------------ labels
    def put_labels(self, user, climb_id, body):
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        s = item.get("summary") or {}
        labels = parse_labels(body, s.get("start_epoch"), s.get("end_epoch"))
        try:
            result = json.loads(self.store.get_object(result_key(user, climb_id)))
        except (KeyError, json.JSONDecodeError, TypeError, UnicodeDecodeError):
            result = None
        if isinstance(result, dict):
            labels = derive_labels(labels, result)
        try:
            item = self.store.update_climb(user, climb_id, {"labels": labels})
        except KeyError:
            raise ApiError(404, "climb not found") from None
        return {"climb": self.public_climb(item, self.get_settings(user))}

    # ------------------------------------------------------------------ downloads
    def gpx_download(self, user, climb_id):
        """A short-lived link to the original GPX file."""
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        if item["status"] == "UPLOADING":
            raise ApiError(409, "the file has not finished uploading")
        filename = item.get("filename") or f"{climb_id}.gpx"
        link = self.store.presign_download(raw_key(user, climb_id), filename)
        return {"url": link["url"], "expires_in": link["expires_in"], "filename": filename}

    def delete_climb(self, user, climb_id):
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item:
            raise ApiError(404, "climb not found")
        self.store.delete_objects([raw_key(user, climb_id), result_key(user, climb_id)])
        self.store.delete_prefix(weather_context_prefix(user, climb_id))
        self.store.delete_climb(user, climb_id)
        return None

    def delete_all_data(self, user):
        items = self.store.list_climbs(user)
        keys = []
        for i in items:
            keys += [raw_key(user, i["climb_id"]), result_key(user, i["climb_id"])]
        self.store.delete_objects(keys)
        self.store.delete_prefix(weather_context_prefix(user))
        for i in items:
            self.store.delete_climb(user, i["climb_id"])
        self.store.delete_settings(user)
        profile = self.store.get_profile(user)
        if profile:  # signing in again starts a new profile, with a new address
            self.store.delete_profile(user, profile["handle"])
        return {"deleted_climbs": len(items), "deleted_profile": bool(profile)}

    def get_report(self, user):
        settings = self.get_settings(user)
        summaries = []
        for i in self.store.list_climbs(user):
            s = self._view_summary(i, settings) if i["status"] == "READY" else None
            if s:
                # Effort, footwear and terrain shares for the conditioning chart (never the notes).
                s.update(conditioning.label_fields(i.get("labels"), s.get("start_epoch"), s.get("end_epoch")))
                summaries.append(s)
        payload = report.build_report(summaries, body_weight=settings["body_weight_lb"],
                                      rest_hr=settings["rest_hr"])
        payload["settings"] = settings
        return payload

    def master_analysis(self, user):
        """
        The master analysis of this user's season (climb_core.audit) as text: every step, constant and
        intermediate value behind GET /api/report, for auditing. It reads the full results (with bins) and
        rebuilds the report the same way get_report does. Owner only: it has their settings and file names.
        """
        settings = self.get_settings(user)
        items = [i for i in self.store.list_climbs(user) if i["status"] == "READY"]

        def load(item):
            try:
                r = json.loads(self.store.get_object(result_key(user, item["climb_id"])))
            except KeyError:
                return None
            r.pop("profile", None)   # chart samples: not part of the analysis
            r = report.apply_settings(r, settings["body_weight_lb"], settings["rest_hr"], item.get("pack_weight") or 0)
            r.update({"label": item["label"], "id": item["climb_id"], "filename": item.get("filename"),
                      "analyzer_version": item.get("analyzer_build") or item.get("analyzer_version")})
            r.update(conditioning.label_fields(item.get("labels"), r.get("start_epoch"), r.get("end_epoch")))
            return r

        with ThreadPoolExecutor(max_workers=8) as pool:
            results = [r for r in pool.map(load, items) if r]
        text = audit.master_analysis(results, body_weight=settings["body_weight_lb"], rest_hr=settings["rest_hr"],
                                     tz=settings["tz"], source=f"this account's {len(results)} analyzed climbs")
        return {"text": text, "filename": f"climb-master-analysis-{datetime.now(timezone.utc):%Y-%m-%d}.txt"}

    def me(self, user, sysop=False):
        profile = self.store.get_profile(user)
        return {"user": {"id": user}, "settings": self.get_settings(user),
                "settings_saved": self.store.get_settings(user) is not None,
                # None until sign-up's last step (create_profile); the site asks for it first.
                "profile": self._profile_out(profile, owner=True) if profile else None,
                "analyzer_version": ANALYZER_VERSION,
                "analyzer_build": ANALYZER_BUILD,
                "sysop": bool(sysop),
                "limits": {"max_upload_mb": MAX_UPLOAD_BYTES // (1024 * 1024),
                           "max_climbs": MAX_CLIMBS_PER_USER}}

    # ------------------------------------------------------------------ profile
    @staticmethod
    def _profile_out(p, owner):
        """The profile as its owner sees it, or only the name and address for everyone else."""
        name = f"{p['first_name']} {p['last_name']}".strip()
        if not owner:
            return {"handle": p["handle"], "name": name}
        return {"handle": p["handle"], "name": name, "first_name": p["first_name"], "last_name": p["last_name"],
                "birth_year": p["birth_year"], "birth_month": p["birth_month"],
                "age": age_of(p["birth_year"], p["birth_month"]), "public": bool(p.get("public")),
                "created_at": p.get("created_at")}

    def create_profile(self, user, body):
        """
        Sign-up's last step: name, birth month and year, weight (which becomes the body-weight
        setting), whether the profile is public, and optionally the browser's time zone. The
        profile's address is picked here, from the name plus a random number, and never changes.
        """
        if self.store.get_profile(user):
            raise ApiError(409, "your profile already exists")
        first = _text(body, "first_name", MAX_NAME, required=True)
        last = _text(body, "last_name", MAX_NAME, required=True)
        year, month = _birth(body, required=True)
        weight = _number(body, "weight_lb", 60, 450, required=True)
        public = bool(_flag(body, "public"))
        tz = _tz(body["tz"]) if body.get("tz") is not None else None
        base, now = handle_base(first, last), now_iso()
        for attempt in range(HANDLE_TRIES):
            digits = 4 if attempt < HANDLE_TRIES - 4 else 6   # a few longer numbers if a name gets crowded
            handle = f"{base}-{10 ** (digits - 1) + secrets.randbelow(9 * 10 ** (digits - 1))}"
            profile = {"handle": handle, "first_name": first, "last_name": last, "birth_year": year,
                       "birth_month": month, "public": public, "created_at": now, "updated_at": now}
            try:
                self.store.create_profile(user, profile)
                break
            except HandleTaken:
                continue
            except ProfileExists:
                raise ApiError(409, "your profile already exists") from None
        else:
            raise ApiError(503, "couldn't pick a profile address; try again")
        changes = {"body_weight_lb": weight, **({"tz": tz} if tz else {})}
        return {"profile": self._profile_out(profile, owner=True), **self.put_settings(user, changes)}

    def update_profile(self, user, body):
        """Name, birth month and year, and whether the profile is public. The address stays the same."""
        current = self.store.get_profile(user)
        if not current:
            raise ApiError(404, "create your profile first")
        changes = {}
        for key in ("first_name", "last_name"):
            v = _text(body, key, MAX_NAME)
            if v is not None:
                changes[key] = v
        changes["birth_year"], changes["birth_month"] = _birth(body, required=False, current=current)
        public = _flag(body, "public")
        if public is not None:
            changes["public"] = public
        profile = {**current, **changes, "updated_at": now_iso()}
        self.store.put_profile(user, profile)
        return {"profile": self._profile_out(profile, owner=True)}

    # ------------------------------------------------------------------ public profiles (no sign-in)
    def _public_owner(self, handle):
        """(user, profile) behind a public profile's address. Unknown and private ones get the same 404."""
        if not isinstance(handle, str) or len(handle) > MAX_HANDLE or not HANDLE_RE.match(handle):
            raise ApiError(404, NOT_PUBLIC)
        user = self.store.user_for_handle(handle)
        profile = self.store.get_profile(user) if user else None
        if not profile or not profile.get("public") or profile.get("handle") != handle:
            raise ApiError(404, NOT_PUBLIC)
        return user, profile

    def _shared_climb(self, item, settings):
        """A climb as visitors see it: no file name, no notes, nothing about its re-analysis or weather."""
        c = self.public_climb(item, settings)
        for key in ("outdated", "reanalysis", "analyzer_build", "weather"):
            c.pop(key)
        c["filename"] = None
        if c.get("labels"):
            c["labels"] = public_labels(c["labels"])
        return c

    def public_profile(self, handle):
        """A public profile: its name and analyzed climbs, newest first."""
        user, profile = self._public_owner(handle)
        settings = self.get_settings(user)
        items = [i for i in self.store.list_climbs(user) if i["status"] == "READY"]
        items.sort(key=lambda i: (i.get("date") or "", i.get("uploaded_at") or ""), reverse=True)
        return {"profile": self._profile_out(profile, owner=False),
                "climbs": [self._shared_climb(i, settings) for i in items],
                "tz": settings["tz"], "analyzer_version": ANALYZER_VERSION}

    def public_climb_detail(self, handle, climb_id):
        user, profile = self._public_owner(handle)
        item = self.store.get_climb(user, check_climb_id(climb_id))
        if not item or item["status"] != "READY":
            raise ApiError(404, "climb not found")
        r = self.get_climb(user, climb_id)
        return {"profile": self._profile_out(profile, owner=False),
                "climb": self._shared_climb(item, r["settings"]),
                "detail": strip_private(r["detail"]),
                "tz": r["settings"]["tz"], "analyzer_version": ANALYZER_VERSION}

    def public_report(self, handle):
        user, profile = self._public_owner(handle)
        payload = strip_private(self.get_report(user))
        payload["profile"] = self._profile_out(profile, owner=False)
        return payload

    def people(self):
        """Every public profile on this site, most recently active first."""
        out = []
        for user, profile in self.store.scan_profiles():
            if not profile.get("public"):
                continue
            dates = [i["date"] for i in self.store.list_climbs(user) if i["status"] == "READY" and i.get("date")]
            out.append({**self._profile_out(profile, owner=False), "climbs": len(dates),
                        "last_climb": max(dates) if dates else None})
        out.sort(key=lambda p: p["name"].lower())
        out.sort(key=lambda p: p["last_climb"] or "", reverse=True)
        return {"people": out}

    # ------------------------------------------------------------------ browser error reports (public)
    def client_error(self, body):
        """
        A browser's error report. Nothing is stored: it becomes one scrubbed, size-capped "client-error"
        line in this function's log, which the client-errors alarm counts. Who sent it isn't known (the
        route takes no token), and nothing in it is trusted beyond being text.
        """
        message = _report_text(body.get("message"), 500)
        if not message:
            raise ApiError(400, "message is required")
        status = body.get("status")
        record = {
            "kind": body.get("kind") if body.get("kind") in CLIENT_ERROR_KINDS else "error",
            "message": message,
            "page": _report_text(body.get("page"), 200),
            "request": _report_text(body.get("request"), 200),
            "status": status if isinstance(status, int) and not isinstance(status, bool) and 0 <= status < 1000 else None,
            "build": _report_text(body.get("build"), 80),
            "browser": _report_text(body.get("browser"), 200),
            "stack": _report_text(body.get("stack"), 4000),
            "component": _report_text(body.get("component"), 1000),
        }
        log.warning("client-error %s", json.dumps({k: v for k, v in record.items() if v not in ("", None)},
                                                  separators=(",", ":")))
        return None

    # ------------------------------------------------------------------ sysop (gated in http.py)
    def _safely(self, what, fn):
        try:
            return fn()
        except Exception:  # an unavailable extra (directory, queue) shouldn't break the page
            log.exception("sysop: could not read %s", what)
            return None

    def sysop_overview(self):
        """Counts across every account, plus the deployment's resource names. No tracks or labels."""
        rows = self.store.scan_climbs()
        ready = [i for _, i in rows if i["status"] == "READY"]
        labels = [i.get("labels") or {} for _, i in rows]
        accounts = self._safely("user directory", lambda: len(self.directory.list_users())) if self.directory else None
        now = datetime.now(timezone.utc)
        outdated = [i for _, i in rows if is_outdated(i)]
        # Every analyzed or failed climb in exactly one state: a re-analysis under way, else current or waiting.
        states = Counter(reanalysis_state(i, now) or ("waiting" if is_outdated(i) else "current")
                         for _, i in rows if i["status"] in ("READY", "FAILED"))
        queued_at = [(i.get("reanalysis") or {}).get("queued_at") for _, i in rows
                     if (i.get("reanalysis") or {}).get("build") == ANALYZER_BUILD]
        return {
            "analyzer_version": ANALYZER_VERSION,
            "analyzer_build": ANALYZER_BUILD,
            "users": {"accounts": accounts, "with_climbs": len({u for u, _ in rows}),
                      "max_accounts": self.max_accounts},
            "climbs": {
                "total": len(rows),
                "by_status": dict(Counter(i["status"] for _, i in rows)),
                "by_version": dict(Counter(i.get("analyzer_version") or "none" for i in ready)),
                "by_build": dict(Counter(i.get("analyzer_build") or "none" for i in ready)),
                "outdated": len(outdated),
                "terrain_done": sum(1 for lab in labels if lab.get("reviewed")),
                "terrain_marked": sum(1 for lab in labels if lab.get("terrain")),
            },
            # Analyzed and failed climbs, each in one state: current (on this build, nothing under way), queued,
            # failed (the re-analysis failed and it kept its results), stalled, or waiting (outdated, not asked
            # for). "outdated" counts those not on this build, whatever their state.
            "reanalysis": {
                "build": ANALYZER_BUILD,
                "outdated": len(outdated),
                **{k: states.get(k, 0) for k in ("current", "queued", "failed", "stalled", "waiting")},
                # Uploads being analyzed and single re-analyses (not uploads that never finished uploading).
                "processing": sum(1 for _, i in rows if i["status"] == "PROCESSING"),
                "last_queued_at": max((t for t in queued_at if t), default=None),
            },
            "processing": {"dlq_messages": self._safely("dead-letter queue", self.dlq_depth) if self.dlq_depth else None},
            # Analyzed climbs by estimate state (NOT_REQUESTED: never asked for) and build, and the weather DLQs.
            "weather": {
                "available": self.weather_jobs is not None,
                "build": self.weather_build,
                "by_state": dict(Counter((i.get("weather") or {}).get("state") or "NOT_REQUESTED" for i in ready)),
                "by_build": dict(Counter((i.get("weather") or {}).get("weather_build") or "none" for i in ready)),
                "dlq_messages": (self._safely("weather dead-letter queues", self.weather_dlq_depths)
                                 if self.weather_dlq_depths else None),
            },
            "system": self.system,
        }

    def sysop_users(self):
        """Accounts with their climb counts (no climb contents)."""
        zero = {"climbs": 0, "ready": 0, "failed": 0, "terrain_done": 0, "last_upload": None}
        stats = {}
        for user, i in self.store.scan_climbs():
            s = stats.setdefault(user, dict(zero))
            s["climbs"] += 1
            s["ready"] += i["status"] == "READY"
            s["failed"] += i["status"] == "FAILED"
            s["terrain_done"] += bool((i.get("labels") or {}).get("reviewed"))
            up = i.get("uploaded_at")
            if up and (s["last_upload"] is None or up > s["last_upload"]):
                s["last_upload"] = up
        people = self._safely("user directory", self.directory.list_users) if self.directory else None
        sysops = (self._safely("sysop group", lambda: self.directory.group_members(SYSOP_GROUP)) or set()) if self.directory else set()
        profiles = {u: {"handle": p.get("handle"), "public": bool(p.get("public"))}
                    for u, p in (self._safely("profiles", self.store.scan_profiles) or [])}
        no_profile = {"handle": None, "public": False}
        if people is None:
            people = [{"id": u, "email": None, "status": None, "enabled": True, "created": None} for u in stats]
        out = [{**p, **stats.get(p["id"], zero), **profiles.get(p["id"], no_profile), "sysop": p["id"] in sysops}
               for p in people]
        known = {p["id"] for p in people}
        out += [{"id": u, "email": None, "status": "not in the user pool", "enabled": False, "created": None,
                 **s, **profiles.get(u, no_profile), "sysop": False} for u, s in stats.items() if u not in known]
        out.sort(key=lambda r: ((r.get("email") or "~").lower(), r["id"]))
        return {"users": out, "directory": self.directory is not None}

    def sysop_reprocess(self, body):
        """
        Re-analyze climbs in every account (queue_reanalysis): by default only outdated ones, or every
        analyzed and failed climb with only_outdated false. It starts in the background where there's a
        re-analysis function (AWS); the overview's "reanalysis" counts show how far it's got.
        """
        only_outdated = body.get("only_outdated", True)
        if not isinstance(only_outdated, bool):
            raise ApiError(400, "only_outdated must be true or false")
        base = {"only_outdated": only_outdated, "build": ANALYZER_BUILD, "analyzer_version": ANALYZER_VERSION}
        if self.reanalyze_async:
            self.reanalyze_async(only_outdated)
            return {**base, "started": True, "queued": None}
        return {**base, "started": True, **self.queue_reanalysis(only_outdated)}

    def sysop_weather_backfill(self, body):
        """
        Queue conditions estimates for one account's analyzed climbs dated from..to (at most
        WEATHER_BACKFILL_DAYS apart), oldest first, at most `limit` of them. With only_missing (the default)
        climbs that already have a READY or PARTIAL estimate (on the deployed weather build, when it's known)
        are skipped. It never touches another account.
        """
        if not self.weather_jobs:
            raise ApiError(503, "weather estimates are not available here")
        handle = body.get("handle")
        user = (self.store.user_for_handle(handle)
                if isinstance(handle, str) and len(handle) <= MAX_HANDLE and HANDLE_RE.match(handle) else None)
        if not user:
            raise ApiError(404, "no account has that handle")
        try:
            start = datetime.strptime(str(body.get("from")), "%Y-%m-%d").date()
            end = datetime.strptime(str(body.get("to")), "%Y-%m-%d").date()
        except ValueError:
            raise ApiError(400, "from and to must be dates (YYYY-MM-DD)") from None
        if not 0 <= (end - start).days <= WEATHER_BACKFILL_DAYS:
            raise ApiError(400, f"to must be from 0 to {WEATHER_BACKFILL_DAYS} days after from")
        only_missing = body.get("only_missing", True)
        if not isinstance(only_missing, bool):
            raise ApiError(400, "only_missing must be true or false")
        limit = body.get("limit", 20)
        if isinstance(limit, bool) or not isinstance(limit, int) or not 1 <= limit <= WEATHER_BACKFILL_LIMIT:
            raise ApiError(400, f"limit must be a whole number from 1 to {WEATHER_BACKFILL_LIMIT}")

        def done(item):
            w = item.get("weather") or {}
            return (w.get("state") in ("READY", "PARTIAL")
                    and (not self.weather_build or w.get("weather_build") == self.weather_build))

        items = [i for i in self.store.list_climbs(user)
                 if i["status"] == "READY" and i.get("date") and start.isoformat() <= i["date"] <= end.isoformat()
                 and not (only_missing and done(i))]
        items.sort(key=lambda i: (i["date"], i.get("uploaded_at") or ""))
        states, dates = Counter(), set()
        for item in items[:limit]:
            try:
                result = json.loads(self.store.get_object(result_key(user, item["climb_id"])))
                weather = self._queue_weather(user, item, result)
            except KeyError:
                continue   # deleted since it was listed
            states[weather["state"]] += 1
            if weather["state"] == "QUEUED":
                dates.add(item["date"])
        log.info("weather backfill %s..%s: %d queued on %d dates, %d not queued, %d more matching", start, end,
                 states["QUEUED"], len(dates), sum(states.values()) - states["QUEUED"], max(0, len(items) - limit))
        return {"queued": states["QUEUED"], "dates": len(dates), "not_queued": {k: n for k, n in states.items() if k != "QUEUED"},
                "remaining": max(0, len(items) - limit)}
