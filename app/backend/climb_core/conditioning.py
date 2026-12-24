"""
climb_core.conditioning: a season of climbs on one fixed ladder of reference
levels, for the season report.

The unit is an all-out climb from the Paradise parking lot to Camp Muir on
Mount Rainier (5,420 to 10,080 ft) without a pack, in trail runners, in
minutes. A record, a
guide, the guided-climb standards and every climb of the season then share
one axis. levels.json has the levels, the published standards, the benchmark
routes and the sources.

Each climb with usable heart rate gets two numbers:
- engine: the Muir time its measured moving heart rate points to. Its moving
  VAM is made pack-free (a pack pound costs PACK_COST body pounds: the work of
  lifting it) and put in trail runners (by the footwear label, a pound of boot
  over them costs FOOT_COST body pounds). It's scaled by heart-rate reserve up
  to the climber's all-out heart rate, with the pack-only heart-rate allowance,
  then moved to Muir's altitude. The existing route factor is blended over the
  non-snow share of ascent moving time by mixed_surface_factor; a snow-covered
  scramble therefore receives surface weighting and remains technical terrain.
- did: the same without heart-rate scaling. With usable heart rate, its hard-day
  state comes only from the measured working-HR threshold. Easy or steady cannot
  suppress a high-HR hard day, and hard or max cannot replace valid HR. Only
  when HR is unusable may hard or max be the perceived-effort fallback. The gap
  between engine and did is what something other than heart and lungs (legs,
  knees, load or terrain) cost that day. On a Muir climb, did is the measured
  time without the pack, in trail runners.

Snowshoe travel gets no coefficient, weight correction or HR allowance. Its
existing HR-projected engine remains plotted as a raw estimate and is excluded
from the current median until within-person calibration exists.

Climbs of a route with a published standard (Paradise to Camp Muir, Mount Si)
are benchmarks, scored against it as climbed (only the pack is converted).
Climbs with a pack are scored against RMI's hour test on their best hour of
climbing (hour_rate). The entry zone runs from
the fastest to the slowest of three standards as all-out, pack-free Muir times
in trail runners: Alpine Ascents' Muir standard (a range, its clients in
mountaineering boots), and the two Mount Si benchmarks (The Mountaineers' basic
one, and the same climb with 40 lb), converted like any climb.

Every ascent is on the chart. Climbs without a usable heart rate (none, under
MIN_MOVING_HR of moving, or too close to resting) have no engine number, only
did. Version-1 label aggregates use ascent moving time and keep base terrain,
snow surface and snowshoe mode independent. Legacy labels fall back to clipped
whole-recording shares and disclose that lower-confidence basis. Explicit
snowshoe use is shown raw and excluded from the recent numbers. Technical
terrain at NOT_TRAIL_SHARE is also set apart. Only truly unlabeled history uses
the altitude snow inference and slow-outlier fallback.

Nothing here reads body weight or resting heart rate back out: the block has
no field that a public profile would need to hide (service.PRIVATE_KEYS).
"""

import json
import statistics
from datetime import date
from pathlib import Path

from . import analyzer

LEVELS = json.loads(Path(__file__).with_name("levels.json").read_text(encoding="utf-8"))
UNIT = LEVELS["unit"]
MUIR_GAIN_FT = UNIT["gain_ft"]
MUIR_MEAN_ELE_FT = (UNIT["start"]["ele_ft"] + UNIT["top"]["ele_ft"]) / 2.0

# A pack pound costs what a body pound does on a climb (Goldman & Iampietro 1962; Pandolf's grade term). Pandolf's
# equation gives 0.90-1.15 on the test-data loaded climbs. Load-adjusted VAM and net economy use the same 1.0.
PACK_COST = 1.0               # body pounds per pack pound
# Heart rate on climbs with a pack, less this, matches the work. A pack raised standing heart rate about 9 bpm with no
# rise in oxygen uptake (Holewijn 1990). In test-data, 2.4, 5.2 and 7.2 bpm level the three loaded climbs with the
# unloaded ones of the same route (Mt Si 40 lb, Mailbox 30 and 60 lb). Refit it as same-route pairs come in. Engine only.
PACK_HR_ALLOWANCE = 5         # bpm
PACK_HR_MIN_LB = 10           # lighter than this counts as the day pack every climb has
# Footwear over trail runners, per pair, from the footwear label (unset and "other" count as trail runners). Uphill,
# weight at the ankle costs 1.7x the same weight on the body (Tosi 2009), and a boot's weight is only 48-70% of its
# extra cost (Jones 1984), so a pound of boot counts as about 3 body pounds.
FOOTWEAR_EXTRA_LB = {"hiking-boots": 1.5, "mountaineering-boots": 3.0}
FOOT_COST = 3.0               # body pounds per pound of footwear over trail runners
ALTITUDE_LOSS = 0.063         # share of aerobic power lost per 1,000 m above 300 m (Wehrlin & Hallén 2006)
DEFAULT_ROUTE_FACTOR = 0.73   # Muir snowfield vs. trail at the same heart rate, beyond altitude: one all-out test (2026-07-29)
ROUTE_FACTOR_LIMITS = (0.55, 0.95)
CALIBRATION_DAYS = 31
STOP_ALLOWANCE = 1.06         # elapsed / moving time on an all-out Muir climb (the same test)
# All-out pace over the guided pace ("arriving with reserves"). By Riegel's exponent a 5 h all-out pace is about 4%
# under a 2.5 h one, so 1.1 would put the guided pace at 95% of all-out for the day; 1.2-1.4 puts it at 74-87%.
GUIDED_RESERVE = (1.2, 1.4)
HARD_SHARE = 0.8
MIN_MOVING_HR = 0.5           # hours moving for an estimate
ALLOUT_MIN_MOVING_HR = 1.0    # hours moving for a climb to set the all-out heart rate
MIN_RESERVE_BPM = 10          # moving HR above resting, as for net economy
MIN_ALLOUT_RESERVE_BPM = 20
NOT_TRAIL = ("scramble", "talus", "offtrail")
NOT_TRAIL_SHARE = 0.25
SLOW_OUTLIER = 1.3            # unmarked climbs this much slower than the climber's median are set apart
RECENT_DAYS = 60
MATCH_START_FT = 1600
MATCH_TOP_FT = 1000
HOUR_TEST_MIN_PACK_LB = 25
HOUR_TEST_MIN_MOVING_HR = 0.75


# ----------------------------------------------------------------------------
# small pieces
# ----------------------------------------------------------------------------

def altitude_power(ele_ft):
    """Share of low-elevation aerobic power left at this elevation."""
    km = (ele_ft or 0.0) / 3280.84
    return 1.0 - ALTITUDE_LOSS * max(0.0, km - 0.3)


def to_muir(ele_ft):
    """Speed multiplier from a climb's mean elevation to the Muir climb's."""
    return altitude_power(MUIR_MEAN_ELE_FT) / altitude_power(ele_ft)


def pack_factor(pack_lb, body_lb, cost=PACK_COST):
    """Pack-free speed over loaded speed."""
    return 1.0 + cost * (pack_lb or 0) / body_lb if body_lb > 0 else 1.0


def footwear_factor(footwear, body_lb):
    """Speed in trail runners over speed in this footwear (unset and "other" count as trail runners)."""
    extra = FOOTWEAR_EXTRA_LB.get(footwear or "", 0.0)
    return 1.0 + FOOT_COST * extra / body_lb if body_lb > 0 else 1.0


def working_hr(a):
    """Moving heart rate less what a pack adds without adding work."""
    pack = a.get("pack_weight") or 0
    return a["mean_moving_hr"] - (PACK_HR_ALLOWANCE if pack >= PACK_HR_MIN_LB else 0.0)


def muir_minutes(vam):
    """All-out minutes from Paradise to Camp Muir at this moving VAM (ft/h), stops included."""
    return MUIR_GAIN_FT / vam * 60.0 * STOP_ALLOWANCE


def _r(v, nd=1):
    return None if v is None else round(float(v), nd)


def _day(s):
    return date.fromisoformat(s)


def _ref(a):
    return {"id": a.get("id"), "label": a["label"], "date": a["date"]}


def _layer_meta(reviewed, has_marks, fallback=False):
    """Provenance and confidence for a label layer."""
    provenance = "marked" if reviewed else "partly-marked" if has_marks else "unknown"
    confidence = "low" if fallback and provenance != "unknown" else "high" if reviewed else "partial" if has_marks else "unknown"
    return provenance, confidence


def _covered_share(segments, kinds, start, end):
    """Clipped whole-recording shares, merging overlaps of the same kind."""
    span = (end or 0) - (start or 0)
    if span <= 0:
        return {}
    out = {}
    for kind in kinds:
        ranges = sorted((max(float(s["t0"]), start), min(float(s["t1"]), end))
                        for s in segments if s.get("kind") == kind)
        total, right = 0.0, None
        for left, stop in ranges:
            if stop <= left:
                continue
            if right is None or left > right:
                total += stop - left
            elif stop > right:
                total += stop - right
            right = stop if right is None else max(right, stop)
        out[kind] = round(total / span, 4)
    return out


def label_fields(labels, start_epoch, end_epoch):
    """
    Report-safe label facts. Prefer server-derived version-1 ascent-moving-time
    aggregates. Older documents fall back to clipped whole-recording shares;
    the fallback basis and lower confidence remain visible. Notes and exact new
    surface/equipment ranges never enter a report.
    """
    if not labels:
        return {}
    out = {
        "effort": labels.get("effort"), "footwear": labels.get("footwear"),
        "layered_labels": "surface" in labels or "travel_mode" in labels,
    }
    derived = labels.get("derived") or {}
    if derived.get("version") == 1 and derived.get("basis") == "ascent-moving-time":
        out["label_basis"] = "ascent-moving-time"
        out["ascent_moving_minutes"] = derived.get("ascent_moving_minutes")
        out["filled_moving_minutes"] = derived.get("filled_moving_minutes")
        for name, field in (("terrain", "terrain_share"), ("surface", "surface_share"),
                            ("travel_mode", "travel_mode_share")):
            layer = derived.get(name) or {}
            out[field] = dict(layer.get("shares") or {})
            out[f"{name}_reviewed"] = bool(layer.get("reviewed"))
            out[f"{name}_provenance"] = layer.get("provenance") or "unknown"
            out[f"{name}_confidence"] = layer.get("confidence") or "unknown"
            out[f"{name}_filled_overlap_minutes"] = dict(layer.get("filled_overlap_minutes") or {})
        return out

    terrain = labels.get("terrain") or []
    surface = labels.get("surface") if isinstance(labels.get("surface"), dict) else None
    mode = labels.get("travel_mode") if isinstance(labels.get("travel_mode"), dict) else None
    base = _covered_share(terrain, ("road", "offtrail", "talus", "scramble"), start_epoch, end_epoch)
    snow_segments = [s for s in terrain if s.get("kind") == "snow"] + list((surface or {}).get("segments") or [])
    mode_segments = list((mode or {}).get("segments") or [])
    out["label_basis"] = "whole-recording-fallback"
    if terrain or labels.get("reviewed"):
        out["terrain_share"] = base
        out["terrain_reviewed"] = bool(labels.get("reviewed"))
        out["terrain_provenance"], out["terrain_confidence"] = _layer_meta(
            bool(labels.get("reviewed")), bool(terrain), fallback=True)
    if snow_segments or labels.get("reviewed") or surface is not None:
        out["surface_share"] = _covered_share(snow_segments, ("snow",), start_epoch, end_epoch)
        reviewed = bool(surface.get("reviewed")) if surface is not None else bool(labels.get("reviewed"))
        out["surface_reviewed"] = reviewed
        out["surface_provenance"], out["surface_confidence"] = _layer_meta(reviewed, bool(snow_segments), fallback=True)
    if mode is not None:
        out["travel_mode_share"] = _covered_share(mode_segments, ("snowshoes",), start_epoch, end_epoch)
        out["travel_mode_reviewed"] = bool(mode.get("reviewed"))
        out["travel_mode_provenance"], out["travel_mode_confidence"] = _layer_meta(
            bool(mode.get("reviewed")), bool(mode_segments), fallback=True)
    return out


def terrain_of(a):
    """Layered surface/mode/base state for one climb, including legacy fallbacks."""
    terrain_share = a.get("terrain_share")
    surface_share = a.get("surface_share")
    mode_share = a.get("travel_mode_share")
    unlabeled = terrain_share is None and surface_share is None and mode_share is None
    inferred = unlabeled and "altitude" in (a.get("flags") or [])
    snow_share = 1.0 if inferred else float((surface_share or {}).get("snow", 0.0))
    technical_share = sum(float((terrain_share or {}).get(k, 0.0)) for k in NOT_TRAIL)
    snowshoe_share = float((mode_share or {}).get("snowshoes", 0.0))
    return {
        "marked": terrain_share is not None,
        "technical_share": technical_share,
        "snow_share": snow_share,
        "snowshoe_share": snowshoe_share,
        "surface_provenance": "inferred" if inferred else a.get("surface_provenance", "unknown"),
        "surface_confidence": "low" if inferred else a.get("surface_confidence", "unknown"),
        "terrain_provenance": a.get("terrain_provenance", "unknown"),
        "terrain_confidence": a.get("terrain_confidence", "unknown"),
        "travel_mode_provenance": a.get("travel_mode_provenance", "unknown"),
        "travel_mode_confidence": a.get("travel_mode_confidence", "unknown"),
        "terrain_reviewed": bool(a.get("terrain_reviewed")),
        "surface_reviewed": bool(a.get("surface_reviewed")),
        "travel_mode_reviewed": bool(a.get("travel_mode_reviewed")),
        "layered": bool(a.get("layered_labels")),
        "basis": a.get("label_basis") or ("altitude-inference" if inferred else "unlabeled"),
        "filled_moving_minutes": a.get("filled_moving_minutes"),
        "terrain_fill": a.get("terrain_filled_overlap_minutes") or {},
        "surface_fill": a.get("surface_filled_overlap_minutes") or {},
        "mode_fill": a.get("travel_mode_filled_overlap_minutes") or {},
    }


def mixed_surface_factor(snow_share, route_factor):
    """Blend the trail-to-snow route factor over ascent moving time."""
    s = min(1.0, max(0.0, float(snow_share or 0.0)))
    if s == 0.0:
        return route_factor
    if s == 1.0:
        return 1.0
    return 1.0 / (s + (1.0 - s) / route_factor)


def benchmark_of(a):
    """
    The benchmark route an ascent climbed, or None. Its top has to be the benchmark's
    top: a climb that went on higher (up the Haystack above Mount Si's boulders, or past
    Camp Muir) has no time for the benchmark.
    """
    if a.get("kind") != "ascent" or not a.get("start_latlon") or not a.get("summit_latlon"):
        return None
    top_ele = a.get("summit_ele") or 0
    for key, b in LEVELS["benchmarks"].items():
        top = b["top"]
        if (analyzer.haversine_ft(*a["start_latlon"], b["start"]["lat"], b["start"]["lon"]) <= MATCH_START_FT
                and analyzer.haversine_ft(*a["summit_latlon"], top["lat"], top["lon"]) <= MATCH_TOP_FT
                and top["min_ele_ft"] <= top_ele <= top.get("max_ele_ft", float("inf"))):
            return key
    return None


def required_pack(std, body_weight):
    """The pack a standard asks for, in pounds."""
    if "pack_share" in std:
        return min(max(std["pack_share"] * body_weight, std["pack_min_lb"]), std["pack_max_lb"])
    return std["pack_lb"]


def meets(std, minutes):
    """Inside a standard's time: "under 2 h" is strict, "2:30 or less" isn't."""
    return minutes < std["max_minutes"] if std.get("under") else minutes <= std["max_minutes"]


def climb_minutes(a):
    """Minutes from the start of the climb (including any start without elevation) to the top."""
    missing = (a.get("quality") or {}).get("missing_start_min") or 0.0
    return (a.get("ascent_hr") or 0.0) * 60.0 + missing


def _round5(minutes):
    return int(5 * round(minutes / 5.0))


# ----------------------------------------------------------------------------
# levels
# ----------------------------------------------------------------------------

def guided_band(body_weight):
    """
    Fastest and slowest Muir time that Alpine Ascents' guided-climb standard
    works out to: their Muir pace with 40 lb in mountaineering boots at a guided
    effort, all-out being GUIDED_RESERVE times faster, made pack-free and put in
    trail runners.
    """
    aai = LEVELS["standards"]["aai-muir"]
    vam = aai["pace_ft_h"] * pack_factor(aai["pack_lb"], body_weight) * footwear_factor(aai.get("footwear"), body_weight)
    times = [muir_minutes(vam * reserve) for reserve in GUIDED_RESERVE]
    return _round5(min(times)), _round5(max(times))


def mount_si_minutes(std, body_weight, route_factor):
    """
    A Mount Si standard as a Muir time: the climb at the standard's time with
    its pack (stops as on an all-out Muir climb), moved to Muir like any climb.
    """
    route = LEVELS["benchmarks"]["mount-si"]
    moving_h = std["max_minutes"] / 60.0 / STOP_ALLOWANCE
    vam = route["gain_ft"] / moving_h * pack_factor(required_pack(std, body_weight), body_weight)
    return muir_minutes(vam * to_muir(route["mean_ele_ft"]) * route_factor)


def entry_parts(body_weight, route_factor):
    """The entry zone's standards as Muir times, fastest first: a range for the guided climb, one time per Mount Si benchmark."""
    entry = next(lv for lv in LEVELS["levels"] if lv["id"] == "entry")
    parts = []
    for sid in entry["standards"]:
        std = LEVELS["standards"][sid]
        part = {"id": sid, "tag": std["tag"], "source": std["source"]}
        if sid == "aai-muir":
            part["fast"], part["slow"] = guided_band(body_weight)
        else:
            part["fast"] = part["slow"] = _r(mount_si_minutes(std, body_weight, route_factor))
        parts.append(part)
    return sorted(parts, key=lambda p: (p["fast"], p["slow"]))


def levels_for(body_weight, route_factor):
    parts = entry_parts(body_weight, route_factor)
    fast, slow = min(p["fast"] for p in parts), max(p["slow"] for p in parts)
    out = []
    for lv in LEVELS["levels"]:
        item = {k: lv[k] for k in ("id", "name", "kind", "short", "detail")}
        item["sources"] = list(lv.get("sources") or [])
        if "minutes" in lv:
            item["minutes"] = lv["minutes"]
        if lv["id"] == "entry":
            item.update({"fast": fast, "slow": slow, "parts": parts})
        if lv["id"] == "beginner":
            item["from"] = slow
        out.append(item)
    return out


def level_at(minutes, levels):
    """The level a Muir time falls in, as the report names it."""
    by = {lv["id"]: lv for lv in levels}
    if minutes <= by["record"]["minutes"]:
        return "Record"
    if minutes <= by["guide"]["minutes"]:
        return by["guide"]["name"]
    if minutes < by["entry"]["fast"]:
        return "Strong amateur"
    if minutes <= by["entry"]["slow"]:
        return by["entry"]["name"]
    return by["beginner"]["name"]


# ----------------------------------------------------------------------------
# the season
# ----------------------------------------------------------------------------

def _benchmarks(asc, body_weight):
    """
    Benchmark climbs scored against each of their route's published standards,
    one row per climb and standard, as climbed (footwear isn't converted). A
    Muir climb with less than the guided pack is scored with the standard's pack
    by the pack cost. A Mount Si climb with less than the standard's pack doesn't
    count: it gets a light-pack row for the basic standard and none for the
    40 lb one.
    """
    stds = LEVELS["standards"]
    rows = []
    for a in asc:
        key = benchmark_of(a)
        if not key:
            continue
        minutes, pack = climb_minutes(a), a.get("pack_weight") or 0
        base_row = {**_ref(a), "benchmark": key, "minutes": _r(minutes),
                    "moving_minutes": _r((a.get("moving_hr") or 0) * 60.0), "pack": pack,
                    "hr": _r(a.get("mean_moving_hr"), 0)}
        for sid in LEVELS["benchmarks"][key]["standards"]:
            std = stds[sid]
            row = {**base_row, "standard": sid}
            scored = minutes
            light = pack + 0.5 < required_pack(std, body_weight)
            if key == "camp-muir":
                row["unloaded_minutes"] = _r(minutes / pack_factor(pack, body_weight))
                if light:  # the same climb carrying the standard's pack
                    scored = minutes / pack_factor(pack, body_weight) * pack_factor(std["pack_lb"], body_weight)
                    row["with_standard_pack"] = _r(scored)
                    row["result"] = "met-converted" if meets(std, scored) else "missed-converted"
                else:
                    row["result"] = "met" if meets(std, minutes) else "missed"
            elif light:
                if "pack_share" not in std:
                    continue
                row["result"], scored = "light-pack", None
            else:
                row["result"] = "met" if meets(std, minutes) else "missed"
            row["margin"] = None if scored is None else _r(std["max_minutes"] - scored)
            rows.append(row)
    return rows


def hour_rate(a):
    """
    Gain per hour for RMI's hour test, and how it was measured: the most gain in an hour of elapsed time
    (stops included, as in the test) when the ascent lasted an hour, otherwise the whole ascent's gain over
    its elapsed time. Climbs analyzed before v5.2 have neither, so their moving VAM stands in.
    """
    hour = a.get("best_hour")
    if hour and hour.get("gain"):
        return hour["gain"], f"best hour, {hour['start']}–{hour['end']}"
    if a.get("best_hour", "absent") is None and a.get("ascent_hr") and a.get("ascent_gain"):
        return a["ascent_gain"] / a["ascent_hr"], "the whole climb, under an hour"
    return a["moving_vam"], "moving VAM"


def _hour_test(asc, body_weight):
    """
    Climbs with a pack, at RMI's 25 lb: the best hour of climbing (hour_rate), for climbs of at least
    45 minutes moving, on home hills (no altitude days or marked terrain).
    """
    std = LEVELS["standards"]["rmi-hour"]
    rows = []
    for a in asc:
        pack = a.get("pack_weight") or 0
        state = terrain_of(a)
        if (pack < HOUR_TEST_MIN_PACK_LB or (a.get("moving_hr") or 0) < HOUR_TEST_MIN_MOVING_HR or not a.get("moving_vam")
                or "altitude" in (a.get("flags") or []) or state["technical_share"] >= NOT_TRAIL_SHARE
                or state["snow_share"] > 0 or state["snowshoe_share"] > 0):
            continue
        rate, basis = hour_rate(a)
        vam = rate * pack_factor(pack, body_weight) / pack_factor(std["pack_lb"], body_weight)
        rows.append({**_ref(a), "pack": pack, "hr": _r(a.get("mean_moving_hr"), 0), "vam": int(round(vam)),
                     "gain_per_hour": int(round(rate)), "basis": basis,
                     "result": "better" if vam >= std["better_ft_h"] else "met" if vam >= std["pace_ft_h"] else "missed"})
    if not rows:
        return None
    best = max(rows, key=lambda r: r["vam"])
    latest = max(rows, key=lambda r: r["date"])
    return {"standard": "rmi-hour", "n": len(rows), "best": best, "latest": latest if latest is not best else None}


def _unusable(a, rest):
    """Why an ascent gets no engine number (the checks, in order), or None when it gets one."""
    if not a.get("moving_vam") or a.get("mean_moving_ele") is None:
        return "no climbing speed or elevation"
    if not a.get("mean_moving_hr"):
        return "no heart rate"
    if (a.get("moving_hr") or 0) < MIN_MOVING_HR:
        return f"moving {a.get('moving_hr')} h, under {MIN_MOVING_HR} h"
    if working_hr(a) - rest < MIN_RESERVE_BPM:
        return f"working heart rate {working_hr(a):.1f} is less than {MIN_RESERVE_BPM} bpm above resting {rest}"
    return None


def _calibration_skip(a, test, day):
    """Why a climb doesn't calibrate the bare-trail route factor, or None."""
    state = terrain_of(a)
    if a is test:
        return "the Muir climb itself"
    if benchmark_of(a) == "camp-muir":
        return "another Muir climb"
    if state["snow_share"] > 0:
        return "explicit snow" if state["surface_provenance"] != "inferred" else "snow inferred from altitude"
    if state["snowshoe_share"] > 0:
        return "explicit snowshoe travel"
    # New layered documents must establish bare trail, bare surface and on-foot
    # travel. Legacy history keeps its prior threshold behavior.
    if state["layered"] and not (state["terrain_reviewed"] and state["surface_reviewed"]
                                 and state["travel_mode_reviewed"]):
        return "new label layers are not all reviewed"
    if state["layered"] and state["technical_share"] > 0:
        return "explicit technical terrain"
    if not state["layered"] and state["marked"] and state["technical_share"] >= NOT_TRAIL_SHARE:
        return "marked as terrain"
    days = abs((_day(a["date"]) - day).days)
    if days > CALIBRATION_DAYS:
        return f"{days} days away (over {CALIBRATION_DAYS})"
    return None


def build(acts, body_weight, rest_hr, trace=None):
    """
    The conditioning block of the season report from its activities (summaries
    with settings applied, oldest first). When `trace` is a dict, it's filled
    with every decision and intermediate value behind the block (audit.py
    prints it in the master analysis); the block itself doesn't change.
    """
    rest = rest_hr
    asc = [a for a in acts if a.get("kind") == "ascent"]
    usable = [a for a in asc if _unusable(a, rest) is None]
    if trace is not None:
        trace.update({"body_weight": body_weight, "rest_hr": rest,
                      "usable": [{**_ref(a), "why_not": _unusable(a, rest)} for a in asc]})
    block = {
        "unit": {"name": UNIT["name"], "from": UNIT["start"]["name"], "to": UNIT["top"]["name"], "gain_ft": MUIR_GAIN_FT},
        "standards": {k: {f: s[f] for f in ("name", "short", "text", "source", "benchmark", "pack_lb", "pace_ft_h",
                                              "better_ft_h", "max_minutes", "footwear") if f in s}
                      for k, s in LEVELS["standards"].items()},
        "sources": {k: {"publisher": s["publisher"], "title": s["title"], "url": s["url"]} for k, s in LEVELS["sources"].items()},
        "benchmarks": _benchmarks(asc, body_weight),
        "hour_test": _hour_test(asc, body_weight),
        "points": [],
        "left_out": [],
    }
    long_ = [a for a in usable if (a.get("moving_hr") or 0) >= ALLOUT_MIN_MOVING_HR] or usable
    ref = max(long_, key=lambda a: a["mean_moving_hr"]) if long_ else None
    if trace is not None:
        trace["allout"] = {
            "rule": f"highest mean moving HR on a usable climb of {ALLOUT_MIN_MOVING_HR} h or more moving "
                    "(any usable climb if none is that long)",
            "fell_back_to_all": bool(usable) and not any((a.get("moving_hr") or 0) >= ALLOUT_MIN_MOVING_HR for a in usable),
            "candidates": [{**_ref(a), "moving_hr": a.get("moving_hr"), "hr": a["mean_moving_hr"]}
                           for a in sorted(long_, key=lambda a: -a["mean_moving_hr"])],
            "chosen": _ref(ref) if ref else None, "hr": ref["mean_moving_hr"] if ref else None,
        }
    if ref is None or ref["mean_moving_hr"] - rest < MIN_ALLOUT_RESERVE_BPM:
        block["levels"] = levels_for(body_weight, DEFAULT_ROUTE_FACTOR)
        block["reason"] = "Needs climbs with heart rate, including at least one hard one."
        return block
    allout = ref["mean_moving_hr"]

    def base(a, scaled=True):
        """Muir-altitude moving VAM, pack-free and in trail runners, before the route factor."""
        v = (a["moving_vam"] * pack_factor(a.get("pack_weight"), body_weight)
             * footwear_factor(a.get("footwear"), body_weight) * to_muir(a["mean_moving_ele"]))
        return v * (allout - rest) / (working_hr(a) - rest) if scaled else v

    # The route factor: the climber's Muir climbs against their trail climbs from the weeks around them.
    tests = [a for a in usable if benchmark_of(a) == "camp-muir"]
    ratios, used, calibration = [], [], []
    for t in tests:
        day = _day(t["date"])
        near, rows = [], []
        for a in usable:
            skip = _calibration_skip(a, t, day)
            if skip is None:
                near.append(base(t) / base(a))
            rows.append({**_ref(a), "skip": skip, "base": base(a), "ratio": None if skip else near[-1]})
        if near:
            ratios += near
            used.append(_ref(t))
        calibration.append({"test": _ref(t), "test_layers": terrain_of(t), "base": base(t), "rows": rows})
    if len(ratios) >= 2:
        lo, hi = ROUTE_FACTOR_LIMITS
        route_factor, route_from = min(hi, max(lo, statistics.median(ratios))), used
    else:
        route_factor, route_from = DEFAULT_ROUTE_FACTOR, None
    if trace is not None:
        trace["allout"]["value"] = allout
        trace["route_factor"] = {
            "rule": f"median of base(Muir climb) / base(trail climb) over trail climbs within {CALIBRATION_DAYS} days, "
                    f"clamped to {ROUTE_FACTOR_LIMITS}; needs 2+ ratios, else the default {DEFAULT_ROUTE_FACTOR}",
            "calibration": calibration, "ratios": ratios,
            "median": statistics.median(ratios) if ratios else None, "value": route_factor,
            "calibrated": route_from is not None,
        }
    levels = levels_for(body_weight, route_factor)

    # Every ascent is a point. Without a usable heart rate there's no engine number, only what was done.
    points, usable_ids = [], {id(a) for a in usable}
    for a in asc:
        entry = {**_ref(a), "pack": a.get("pack_weight") or 0}
        if not a.get("moving_vam") or a.get("mean_moving_ele") is None:
            block["left_out"].append({**entry, "reason": "no climbing speed"})
            continue
        state = terrain_of(a)
        bench = benchmark_of(a)
        surface_factor = 1.0 if bench == "camp-muir" else mixed_surface_factor(state["snow_share"], route_factor)
        perceived = a.get("effort")
        entry.update({
            "hr": _r(a.get("mean_moving_hr"), 0), "engine": None,
            "snow": state["snow_share"] > 0, "snow_share": _r(state["snow_share"], 3),
            "snowshoe_share": _r(state["snowshoe_share"], 3),
            "technical_share": _r(state["technical_share"], 3),
            "marked": state["marked"], "terrain": state["technical_share"] >= NOT_TRAIL_SHARE,
            "effort": perceived, "perceived_effort": perceived,
            "footwear": a.get("footwear"), "route": a.get("route_name"),
            "surface_factor": _r(surface_factor, 4), "label_basis": state["basis"],
            "surface_provenance": state["surface_provenance"],
            "surface_confidence": state["surface_confidence"],
            "terrain_provenance": state["terrain_provenance"],
            "terrain_confidence": state["terrain_confidence"],
            "travel_mode_provenance": state["travel_mode_provenance"],
            "travel_mode_confidence": state["travel_mode_confidence"],
            "filled_moving_minutes": state["filled_moving_minutes"],
            "surface_filled_minutes": _r((state["surface_fill"] or {}).get("snow", 0.0), 2),
            "snowshoe_filled_minutes": _r((state["mode_fill"] or {}).get("snowshoes", 0.0), 2),
            "normalization": "shown-raw" if state["snowshoe_share"] > 0 else "normalized",
        })
        if id(a) in usable_ids:
            # Usable measured HR is authoritative, regardless of perceived effort.
            hr_share = (working_hr(a) - rest) / (allout - rest)
            hard = hr_share >= HARD_SHARE
            hard_source = "heart-rate"
            entry["engine"] = _r(muir_minutes(base(a) * surface_factor))
        else:
            hard = perceived in ("hard", "max")
            hard_source = "perceived-fallback" if hard else "none"
            entry["no_engine"] = ("no heart rate" if not a.get("mean_moving_hr") else
                                  "too short" if (a.get("moving_hr") or 0) < MIN_MOVING_HR else
                                  "heart rate too close to resting")
        entry["hard"] = bool(hard)
        entry["hard_source"] = hard_source
        entry["effort_source"] = hard_source
        if bench == "camp-muir":  # measured as it was climbed; did is the same climb without the pack, in trail runners
            entry["test"] = True
            entry["measured"] = _r(climb_minutes(a))
            entry["did"] = _r(_unloaded_minutes(a, body_weight))
        elif hard or entry["engine"] is None:
            entry["did"] = _r(muir_minutes(base(a, scaled=False) * surface_factor))
        points.append(entry)
        if trace is not None:
            hr = a.get("mean_moving_hr")
            factors = {
                "vam": a["moving_vam"], "pack_factor": pack_factor(a.get("pack_weight"), body_weight),
                "footwear_factor": footwear_factor(a.get("footwear"), body_weight), "mean_ele": a["mean_moving_ele"],
                "altitude_factor": to_muir(a["mean_moving_ele"]), "route_factor": surface_factor,
                "mixed_surface_factor": surface_factor, "benchmark": bench,
                "terrain_share": a.get("terrain_share"), "surface_share": a.get("surface_share"),
                "travel_mode_share": a.get("travel_mode_share"), "layer_state": state, "flags": a.get("flags"),
                "base_unscaled": base(a, scaled=False),
            }
            if id(a) in usable_ids:
                factors.update({"hr": hr, "working_hr": working_hr(a), "hr_scale": (allout - rest) / (working_hr(a) - rest),
                                "base_scaled": base(a), "hr_share": (working_hr(a) - rest) / (allout - rest)})
            factors["hard_why"] = (
                f"usable HR share {factors['hr_share']:.2f} vs {HARD_SHARE}; "
                f"perceived {perceived or 'unset'} is context only"
                if "hr_share" in factors else
                f"unusable HR; perceived {perceived} fallback" if hard_source == "perceived-fallback" else
                f"unusable HR; perceived {perceived or 'unset'} is not a hard fallback")
            factors["hard_source"] = entry["hard_source"]
            trace.setdefault("points", {})[entry.get("id") or entry["label"]] = factors

    # Unmarked climbs far slower than the climber's usual are kept, but set apart as likely terrain.
    engines = [p["engine"] for p in points if p["engine"] is not None and not p["terrain"]
               and not p["snowshoe_share"]]
    usual = statistics.median(engines) if engines else None
    for p in points:
        p["slow"] = bool(usual and p["engine"] is not None and not p["marked"] and not p.get("test")
                         and p["engine"] > SLOW_OUTLIER * usual)
        if p["normalization"] != "shown-raw" and (p["terrain"] or p["slow"]):
            p["normalization"] = "set-apart"
    if trace is not None:
        trace["slow"] = {"rule": f"unmarked, not a Muir climb, engine over {SLOW_OUTLIER} x the median engine of climbs "
                                 "not marked as terrain",
                         "median": usual, "threshold": SLOW_OUTLIER * usual if usual else None,
                         "set_apart": [p.get("id") or p["label"] for p in points if p["slow"]]}

    block.update({
        "levels": levels,
        "points": points,
        "assumptions": {
            "allout_hr": _r(allout, 0), "allout_from": _ref(ref),
            "route_factor": round(route_factor, 3), "route_factor_from": route_from,
            "default_route_factor": DEFAULT_ROUTE_FACTOR, "pack_cost": PACK_COST,
            "pack_hr_allowance": PACK_HR_ALLOWANCE, "pack_hr_min_lb": PACK_HR_MIN_LB,
            "foot_cost": FOOT_COST, "footwear_extra_lb": dict(FOOTWEAR_EXTRA_LB), "guided_reserve": list(GUIDED_RESERVE),
            "altitude_loss_per_1000m": ALTITUDE_LOSS, "stop_allowance": STOP_ALLOWANCE, "hard_share": HARD_SHARE,
            "slow_outlier": SLOW_OUTLIER, "not_trail_share": NOT_TRAIL_SHARE,
            "surface_formula": "1 / (snow_share + (1 - snow_share) / route_factor)",
            "route_calibration": [{"test": c["test"], "surface_provenance": c["test_layers"]["surface_provenance"],
                                   "surface_confidence": c["test_layers"]["surface_confidence"],
                                   "travel_mode_provenance": c["test_layers"]["travel_mode_provenance"],
                                   "travel_mode_confidence": c["test_layers"]["travel_mode_confidence"]}
                                  for c in calibration],
            "snowshoe_normalization": "unavailable",
            "effort_rule": "usable measured HR is primary; hard/max is fallback only when HR is unusable",
        },
    })
    block["now"] = _now(points, tests, body_weight, levels, trace)
    return block


def _now(points, tests, body_weight, levels, trace=None):
    """
    The recent picture: the measured Muir time, and the last RECENT_DAYS of engine
    numbers and hard days. Set-apart terrain, raw snowshoe points and climbs
    without an engine number don't count.
    """
    kept = [p for p in points if p["engine"] is not None and not p["slow"] and not p["terrain"]
            and not p["snowshoe_share"]]
    if not kept:
        return None
    last = max(_day(p["date"]) for p in kept)
    recent = [p for p in kept if (last - _day(p["date"])).days <= RECENT_DAYS]
    if trace is not None:
        trace["now"] = {"rule": f"median engine of climbs with an engine number, not set apart and with no explicit "
                                f"snowshoe use, within {RECENT_DAYS} days of the latest one; best hard day = lowest "
                                "'did' among them",
                        "latest": last.isoformat(), "recent": [p.get("id") or p["label"] for p in recent],
                        "left_out": [p.get("id") or p["label"] for p in points if p not in kept]}
    engine = statistics.median([p["engine"] for p in recent])
    hard = [p for p in recent if p["hard"] and p.get("did") is not None]
    best = min(hard, key=lambda p: p["did"]) if hard else None
    test = max(tests, key=lambda a: a["date"]) if tests else None
    return {
        "since": min(p["date"] for p in recent), "until": last.isoformat(), "n": len(recent),
        "engine": _r(engine), "level": level_at(engine, levels),
        "best_did": {**{k: best[k] for k in ("id", "label", "date", "pack")}, "did": best["did"]} if best else None,
        "test": {**_ref(test), "minutes": _r(climb_minutes(test)), "pack": test.get("pack_weight") or 0,
                 "footwear": test.get("footwear"), "unloaded_minutes": _r(_unloaded_minutes(test, body_weight))}
        if test else None,
    }


def _unloaded_minutes(a, body_weight):
    """A measured Muir climb's time without the pack, in trail runners."""
    return climb_minutes(a) / pack_factor(a.get("pack_weight"), body_weight) / footwear_factor(a.get("footwear"), body_weight)
