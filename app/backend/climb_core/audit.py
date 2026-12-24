"""
climb_core.audit: the master analysis, a plain-text record of how a season's analysis was computed.

It's written for auditing the methodology and the data quality, by a person or an AI. Every number in
the season report can be traced here to its inputs, the rule that produced it and the constants
involved. It comes from the same code as the report, so it can't drift from it:
- the methodology is the code's own documentation (module and function docstrings), and the code
  itself is the last appendix;
- the constants are read from the modules at run time, with the comments next to them in the source;
- the report is rebuilt with report.build_report(trace=...), which records the conditioning block's
  decisions, and each climb carries the analyzer's own decision log (analysis_log);
- the arithmetic behind each number is redone from its inputs and checked (section 9).

master_analysis(results, body_weight, rest_hr, ...) -> str. `results` are full analyzer results (with
bins), with each climb's label fields merged in (conditioning.label_fields) when it has labels. The
settings are applied here, as the report does. Used by src/run_report.py (report/master-analysis.txt)
and by the API (GET /api/report/master).
"""

import inspect
import json
import platform
import re
import statistics
from datetime import datetime, timezone

from . import analyzer, conditioning, report

RULE = "=" * 100
THIN = "-" * 100

# The analyzer's steps in the order _analyze() runs them, with the constants each one uses.
PIPELINE = [
    ("load_gpx", "Read the GPX file", ["MAX_TRACK_POINTS"]),
    ("trim_vehicle", "Trim driving at either end", ["VEHICLE_WINDOW_S", "VEHICLE_FAST_MPH", "VEHICLE_MPH",
                                                    "VEHICLE_NO_HR_MPH", "VEHICLE_MIN_S"]),
    ("classify_motion", "Motion classes used by the trim", ["VEHICLE_WINDOW_S"]),
    ("fill_gaps", "Fill recording pauses", ["PAUSE_S", "FILL_MAX_S", "FILL_STEP_S", "FILL_MAX_POINTS",
                                            "FILL_WINDOW_S", "FILL_TREND_S", "FILL_MIN_DZ_FT", "FILL_MAX_MPH",
                                            "FILL_MAX_UP_FTPH", "FILL_MAX_DOWN_FTPH", "TORT_MIN", "TORT_MAX",
                                            "TORT_DEFAULT", "FILL_SPEED_CAP", "DEFAULT_UP_FTPH",
                                            "DEFAULT_DOWN_FTPH", "DEFAULT_MPH"]),
    ("prepare_elevation", "Clean, split and smooth elevation", ["SPIKE_FT", "SPIKE_WINDOW_S", "BRIDGE_S",
                                                               "STEP_FT_PER_S", "PAUSE_S", "SMOOTH_S"]),
    ("detect_stops", "Find stops", ["STOP_WINDOW_S", "STOP_MAX_HORIZ_FT", "STOP_MAX_VERT_FT", "STOP_MERGE_S",
                                    "STOP_MIN_S"]),
    ("trim_stop", "Trim each stop to where you stood still", ["STOP_EDGE_S", "STOP_EDGE_HORIZ_FT",
                                                              "STOP_EDGE_VERT_FT", "STOP_MIN_S"]),
    ("path_steps", "Measure distance without GPS wander", ["DIST_SMOOTH_S", "DIST_MIN_STEP_FT"]),
    ("interval_gain_loss", "Gain and loss", ["GAIN_HYST_FT"]),
    ("find_summit", "High point and the start of the descent", ["LEAVE_TOP_FT"]),
    ("clip_before_summit_stop", "End the ascent at a stop just below the top", ["NEAR_SUMMIT_FT"]),
    ("find_climb_start", "Skip an opening downhill", []),
    ("unrecorded_gain", "Gain hidden by pauses and dropouts", []),
    ("tw_mean_hr", "Mean heart rate", []),
    ("build_bins", "Bins of moving gain", ["DEFAULT_BIN_FT"]),
    ("band_stats", "Elevation bands", ["BANDS", "BAND_MIN_S", "BAND_MIN_GAIN_FT"]),
    ("drift_metrics", "Cardiac drift", ["WARMUP_S"]),
    ("best_hour", "Best hour of climbing (RMI's hour test)", ["BEST_HOUR_S"]),
    ("compact_track", "Compact ascent and descent tracks (route and descent matching)", ["TRACK_STEP_FT",
                                                                                        "TRACK_MAX_POINTS"]),
    ("solar_elevation_deg", "Sun position", []),
    ("light_breakdown", "Daylight, twilight and dark", ["SUN_DOWN_DEG", "CIVIL_DARK_DEG", "LOW_LIGHT_FRAC"]),
    ("run_sanity_checks", "Sanity checks (listed per climb)", []),
]
REPORT_STEPS = ["apply_settings", "season_window", "trail_match", "route_match", "cluster", "group_routes", "track_section",
                "route_section", "route_name", "mark_partial_descent", "has_descent", "descent_match", "group_descents",
                "descent_section"]
CONDITIONING_STEPS = ["pack_factor", "footwear_factor", "working_hr", "altitude_power", "to_muir", "muir_minutes",
                      "label_fields", "terrain_of", "mixed_surface_factor", "benchmark_of", "required_pack", "meets",
                      "climb_minutes", "guided_band", "mount_si_minutes", "levels_for", "level_at"]

# What a reviewer should know the model doesn't do, or rests on thin evidence. Kept next to the code it's
# about: change these when the model changes.
LIMITATIONS = [
    "Pack cost: a pack pound counts as one body pound (the work of lifting it on a grade; Goldman & Iampietro "
    "1962, Pandolf 1977). Heart-rate-based same-route pairs in test-data suggest about 1.3 +/- 0.2; the gap is "
    "modelled as a fixed heart-rate allowance on pack days (PACK_HR_ALLOWANCE), fitted on three pairs.",
    "Grade is not modelled: VAM is used as the measure of work. Per vertical foot, the energy cost is lowest "
    "around 20-30% grade (Minetti 2002); by Pandolf's terms the same effort gives roughly 10-15% more VAM on "
    "a 25-30% trail than on a 17% one, so comparisons across routes carry that bias.",
    "Heart rate: engine numbers scale VAM by heart-rate reserve (Swain & Leutholtz 1997). Day-to-day HR at a "
    "fixed load varies 3-5 bpm (Lamberts 2004, 2009), which is +/-5-9% on easy days, less on hard ones.",
    "Cardiac drift isn't corrected: mean moving HR includes it, so long, hot or loaded climbs read slower. "
    "Correcting each climb by its own measured drift made the spread worse (per-climb drift is noisy).",
    "Route factor: the snowfield's cost relative to trail comes from the climber's own Muir climb(s) against "
    "eligible bare-trail climbs within CALIBRATION_DAYS, as a median of few ratios. Explicit snow, technical terrain, "
    "snowshoes and incomplete new-layer review are excluded from the trail side; legacy-unlabelled history retains "
    "the earlier behavior. Snow conditions and any unknown snowshoe mode on the Muir day remain calibration uncertainty.",
    "Layer shares: version-1 aggregates approximate ascent moving time from the stored sampled profile. Older labels "
    "fall back to whole-recording wall time and are marked low confidence; only truly unlabeled history uses altitude "
    "as a low-confidence full-snow inference.",
    "Snowshoes: points are plotted with the existing HR-projected raw engine but no snowshoe coefficient, weight "
    "adjustment or HR allowance. They are excluded from the current median until comparable within-person snow data "
    "support a separate travel-mode factor.",
    "Perceived effort: usable measured moving HR is authoritative for engine and hard-day state. Easy or steady cannot "
    "suppress an HR-hard day, and hard or max cannot replace valid HR; hard/max is a fallback only when HR is unusable.",
    "Altitude: 6.3% of aerobic power per 1,000 m above 300 m, measured in trained endurance athletes "
    "(Wehrlin & Hallen 2006); fitter people lose more (Lawler 1988). For Muir itself, errors fold into the "
    "route factor.",
    "Footwear: a pound of boot over trail runners counts as FOOT_COST body pounds, from ski-mountaineering "
    "ankle loading (Tosi 2009) and boot studies on level ground (Jones 1984). Only labelled climbs are "
    "adjusted; unlabelled ones count as trail runners, including an unlabelled Muir climb.",
    "Guided-climb reserve: all-out is taken as GUIDED_RESERVE times the guided pace, from Riegel's exponent "
    "(1981), not from measured guided-climb intensities. It sets the fast end of the entry zone.",
    "Slow outliers: unmarked climbs more than SLOW_OUTLIER x the median engine are set apart as likely "
    "terrain. Unmarked scrambles near that line can flip in or out when the model changes.",
    "Route and descent grouping is single-linkage: the shorter climb's compact track has to run on the "
    "other's trail (TRAIL_SHARE of its points within TRAIL_MATCH_FT, points every TRACK_STEP_FT), so a chain of "
    "climbs can join routes that differ more end to end. Climbs analyzed before v5.2 have no track and fall "
    "back to trailhead, distance and gain thresholds (report.ROUTE_*).",
    "Shared sections: a route's climbs are compared on the elevations they all cover, using the compact "
    "track's moving minutes and heart rate between the crossings. The section numbers are close to, but not "
    "the same as, the whole-climb numbers in the per-climb records; a short section is noisier.",
    "Hour test: the best hour of elapsed time includes stops, as RMI's test does; on ascents under an hour "
    "the whole climb's elapsed rate stands in. It's converted to RMI's 25 lb by the pack cost only, not by "
    "heart rate.",
    "Pauses are filled from the local pace (fill_gaps); filled time and gain count toward VAM but not heart "
    "rate. A long filled pause makes that climb's VAM partly modelled rather than measured.",
    "Season window: only climbs from the WINDOW_DAYS days up to the latest one count (report.season_window). "
    "Route changes, the all-out heart rate, the route factor and the slow-outlier median all come from that "
    "window, so they can shift as older climbs leave it, and a route's first -> last change can't reach back "
    "past it.",
]

AUDIT_PROMPTS = [
    "Are the pipeline thresholds (section 4) plausible for hiking and scrambling recordings at 1-5 s?",
    "Do the per-climb decision logs and quality notes show any climb whose numbers shouldn't be trusted?",
    "Do the consistency checks (section 9) all pass, and are the NOTE items explained?",
    "Is each conditioning conversion (section 8) justified by its stated source, and how sensitive is the "
    "result to PACK_HR_ALLOWANCE, FOOT_COST, GUIDED_RESERVE, the route factor and ALTITUDE_LOSS?",
    "Are the climbs set apart or left out (section 8) the right ones, and are any unmarked climbs suspicious?",
    "Is the evidence for each assumption in section 10 strong enough for how the report uses it?",
]


# ----------------------------------------------------------------------------
# formatting
# ----------------------------------------------------------------------------

def _f(v, nd=0, dash="-"):
    """A number with nd decimals, yes/no for booleans, '-' for nothing."""
    if v is None or v == "":
        return dash
    if isinstance(v, bool):
        return "yes" if v else "no"
    if isinstance(v, (int, float)):
        return f"{v:.{nd}f}"
    return str(v)


def _hm(minutes):
    if minutes is None:
        return "-"
    m = int(round(minutes))
    return f"{m // 60}:{m % 60:02d}"


def _table(headers, rows, indent="  "):
    cells = [[_f(c) if not isinstance(c, str) else c for c in r] for r in rows]
    widths = [max(len(str(h)), *(len(r[i]) for r in cells)) if cells else len(str(h)) for i, h in enumerate(headers)]
    out = [indent + "  ".join(str(h).ljust(w) for h, w in zip(headers, widths)).rstrip()]
    out.append(indent + "  ".join("-" * w for w in widths))
    out += [indent + "  ".join(c.ljust(w) for c, w in zip(r, widths)).rstrip() for r in cells]
    return out


def _wrap(text, width=100, indent="", hang=None):
    """Word-wrapped lines. The first starts with `indent`, the rest with `hang` (spaces as wide, by default)."""
    rest = " " * len(indent) if hang is None else hang
    out, line = [], indent
    for word in str(text).split():
        if len(line) + len(word) + 1 > width and line.strip(" -"):
            out.append(line.rstrip())
            line = rest
        line += word + " "
    if line.strip(" -"):
        out.append(line.rstrip())
    return out


def _doc(obj, indent="    "):
    doc = inspect.getdoc(obj)
    if not doc:
        return [indent + "(no docstring; see the source appendix)"]
    return [indent + ln if ln else "" for ln in doc.splitlines()]


def _constants(module):
    """(name, value, the comments above it and beside it) for each upper-case module constant."""
    out, pending = [], []
    for line in inspect.getsource(module).splitlines():
        stripped = line.strip()
        if stripped.startswith("#"):
            text = stripped.lstrip("#").strip()
            if text and not set(text) <= set("-="):
                pending.append(text)
            continue
        m = re.match(r"^([A-Z][A-Z0-9_]*(?:\s*,\s*[A-Z][A-Z0-9_]*)*)\s*=\s*(.+)$", line)
        if m:
            parts = re.split(r"\s{2,}#\s?", m.group(2), maxsplit=1)
            beside = parts[1].strip() if len(parts) > 1 else ""
            for name in (n.strip() for n in m.group(1).split(",")):
                value = getattr(module, name, None)
                if isinstance(value, re.Pattern):
                    value = f"regex {value.pattern!r}"
                elif callable(value) or isinstance(value, type(re)) or name in ("LEVELS", "UNIT"):
                    continue   # functions and modules aren't constants; levels.json is printed whole in section 5
                out.append((name, value, beside, " ".join(pending)))
        pending = []
    return out


def _value(v):
    if isinstance(v, float):
        return repr(round(v, 6))
    return repr(v)


# ----------------------------------------------------------------------------
# sections
# ----------------------------------------------------------------------------

def _methodology():
    out = ["", RULE, "1. METHODOLOGY: THE ANALYZER (one GPX track at a time)", RULE,
           "Design notes from climb_core/analyzer.py (module docstring, verbatim):", ""]
    out += _doc(analyzer, "  ")
    out += ["", "Pipeline, in the order analyze() runs it. Each step's own docstring, then the constants it uses",
            "(values in section 4):", ""]
    for k, (fn, title, consts) in enumerate(PIPELINE, 1):
        out.append(f"1.{k} {title}  [analyzer.{fn}]")
        out += _doc(getattr(analyzer, fn, None))
        if consts:
            out += _wrap("constants: " + ", ".join(f"{c}={_value(getattr(analyzer, c, '?'))}" for c in consts), indent="    ")
        out.append("")
    out += ["Classification: an outing is an 'ascent' when moving gain >= MIN_ASCENT_GAIN_FT and moving time >= "
            "MIN_ASCENT_MOVING_S; otherwise 'descent-only' when the descent lost >= MIN_ASCENT_GAIN_FT, else",
            "'no-climb'. Ascent metrics use the moving intervals from the climb start to the summit arrival.",
            "Flags: partial-start (no elevation for > 2 min at the start), pause-filled, paused-climbing",
            "(>= 100 ft unrecorded), elevation-dropout, vehicle-trimmed, no-hr, altitude (mean moving elevation",
            ">= ALTITUDE_FT), low-light-ascent / low-light-descent (sun down >= LOW_LIGHT_FRAC of moving time)."]

    out += ["", RULE, "2. METHODOLOGY: THE SEASON REPORT (routes, descents, settings)", RULE,
            "Design notes from climb_core/report.py:", ""]
    out += _doc(report, "  ")
    out.append("")
    for fn in REPORT_STEPS:
        out.append(f"  report.{fn}")
        out += _doc(getattr(report, fn, None), "    ")
        out.append("")

    out += [RULE, "3. METHODOLOGY: CONDITIONING AGAINST REFERENCE LEVELS", RULE,
            "Design notes from climb_core/conditioning.py:", ""]
    out += _doc(conditioning, "  ")
    out.append("")
    for fn in CONDITIONING_STEPS:
        out.append(f"  conditioning.{fn}")
        out += _doc(getattr(conditioning, fn, None), "    ")
        out.append("")
    out += ["  Per climb (conditioning.build, base()):",
            "    base_unscaled = VAM x pack_factor x footwear_factor x altitude_factor",
            "    base_scaled   = base_unscaled x (allout_HR - rest) / (working_HR - rest)",
            "    engine        = muir_minutes(base_scaled x mixed_surface_factor)",
            "    did           = muir_minutes(base_unscaled x mixed_surface_factor) (HR-hard days; hard/max fallback only without usable HR)",
            "    muir_minutes(v) = MUIR_GAIN_FT / v x 60 x STOP_ALLOWANCE",
            "    mixed_surface_factor = 1 / (snow_share + (1 - snow_share) / route_factor)",
            "    Muir itself uses 1.0. Snowshoe travel receives no coefficient and stays raw."]
    return out


def _constant_tables():
    out = ["", RULE, "4. CONSTANTS (read from the modules at run time; notes are the comments in the source)", RULE]
    for title, module in (("climb_core.analyzer", analyzer), ("climb_core.report", report),
                          ("climb_core.conditioning", conditioning)):
        out += ["", f"{title}:"]
        for name, value, beside, above in _constants(module):
            out.append(f"  {name} = {_value(value)}" + (f"   # {beside}" if beside else ""))
            if above:
                out += _wrap(above, indent="      ")
    return out


def _reference_data():
    out = ["", RULE, "5. REFERENCE DATA (climb_core/levels.json, verbatim)", RULE]
    out += ["  " + ln for ln in json.dumps(conditioning.LEVELS, indent=2, ensure_ascii=False).splitlines()]
    return out


def _climb(k, a, full, checks):
    """One climb's record: inputs, decisions, every metric with its arithmetic, and the details."""
    key = a.get("id") or a["label"]
    q = a.get("quality") or {}
    out = ["", THIN, f"6.{k}  {a['date']}  {a['label']}  [{a['kind']}]  id={key}", THIN]
    out.append(f"file: {a.get('filename') or a.get('file') or '-'} | start {a.get('start_local')} local | "
               f"route: {a.get('route_id') or '-'} {a.get('route_name') or ''} | descent route: "
               f"{a.get('descent_route_id') or '-'} {a.get('descent_route_name') or ''}".rstrip())
    out.append(f"settings applied: body {a.get('body_weight')} lb, rest {a.get('rest_hr')} bpm, pack "
               f"{a.get('pack_weight') or 0} lb -> load factor {a.get('load_factor')}")
    share = a.get("terrain_share") or {}
    surface = a.get("surface_share") or {}
    mode = a.get("travel_mode_share") or {}
    out.append(f"labels: perceived effort {a.get('effort') or '-'}, footwear {a.get('footwear') or '-'}, basis "
               f"{a.get('label_basis') or 'unlabeled'}; base "
               + (", ".join(f"{t} {v:.0%}" for t, v in sorted(share.items())) if share else "unknown")
               + f"; snow {surface.get('snow', 0):.0%} ({a.get('surface_provenance') or 'unknown'}/"
               f"{a.get('surface_confidence') or 'unknown'}); snowshoes {mode.get('snowshoes', 0):.0%} "
               f"({a.get('travel_mode_provenance') or 'unknown'}/{a.get('travel_mode_confidence') or 'unknown'}); "
               f"filled overlap snow {_f((a.get('surface_filled_overlap_minutes') or {}).get('snow'), 2)} min, "
               f"snowshoes {_f((a.get('travel_mode_filled_overlap_minutes') or {}).get('snowshoes'), 2)} min")
    ph = a.get("phases") or {}
    if ph:
        out.append("phases (local): " + " | ".join(f"{k_.replace('_', ' ')} {v}" for k_, v in ph.items()))
    out.append(f"inputs: {_f(q.get('points'))} points ({_f(q.get('recorded_points'))} recorded), sample interval "
               f"{_f(q.get('sample_interval_s'), 1)} s, HR coverage {_f(q.get('hr_coverage_pct'), 1)}%, has HR "
               f"{_f(q.get('has_hr'))}")
    out.append(f"elevation cleaning: zero {_f(q.get('zero_samples'))}, spikes {_f(q.get('spike_samples'))}, bridged "
               f"{_f(q.get('bridged_samples'))}, masked {_f(q.get('masked_samples'))}, impossible steps "
               f"{_f(q.get('impossible_steps'))}, segments {_f(q.get('segments'))}; masked after start "
               f"{_f(q.get('masked_runs_after_start'))} runs ({_f(q.get('masked_min_after_start'), 1)} min); "
               f"missing at start {_f(q.get('missing_start_min'), 1)} min ({_f(q.get('missing_start_mi'), 2)} mi)")
    vt = q.get("vehicle_trim") or {}
    out.append(f"vehicle trim: start {_f(vt.get('start_trim_min'), 1)} min, end {_f(vt.get('end_trim_min'), 1)} min "
               f"(walking HR 10th percentile {_f(vt.get('walking_hr_p10'))})")
    out.append(f"distance (mi): total {_f(a.get('distance_mi'), 2)} (point to point {_f(q.get('raw_distance_mi'), 2)}, "
               f"GPS wander removed {_f(q.get('gps_wander_mi'), 2)}, filled {_f(q.get('filled_distance_mi'), 2)}); "
               f"ascent {_f(a.get('ascent_dist_mi'), 2)}")
    parts = [a.get(x) or 0 for x in ("moving_hr", "stopped_hr", "paused_hr", "no_elevation_hr")]
    out.append(f"time (h): elapsed {_f(a.get('total_elapsed_hr'), 2)}; ascent {_f(a.get('ascent_hr'), 2)} vs moving "
               f"{_f(a.get('moving_hr'), 2)} + stopped {_f(a.get('stopped_hr'), 2)} + paused {_f(a.get('paused_hr'), 2)} "
               f"+ no elevation {_f(a.get('no_elevation_hr'), 2)} = {sum(parts):.2f}; filled moving "
               f"{_f(a.get('filled_moving_hr'), 2)}, filled stopped {_f(a.get('filled_stopped_hr'), 2)}; whole outing "
               f"moving {_f(a.get('total_moving_hr'), 2)}")
    out.append(f"gain (ft): ascent {_f(a.get('ascent_gain'))} = recorded {_f(a.get('recorded_gain'))} + filled "
               f"{_f(a.get('filled_gain'))}; moving {_f(a.get('moving_gain'))}; unrecorded across pauses "
               f"{_f(a.get('unrecorded_gain'))}; net {_f(a.get('net_gain'))}; whole outing +{_f(a.get('total_gain'))} "
               f"/ -{_f(a.get('total_loss'))}")
    out.append(f"elevation (ft): start {_f(a.get('start_ele'))}, summit {_f(a.get('summit_ele'))}, max "
               f"{_f(a.get('max_ele'))}, mean moving {_f(a.get('mean_moving_ele'))}")

    if a["kind"] == "ascent":
        vam, g, h = a.get("moving_vam"), a.get("moving_gain"), a.get("moving_hr")
        out.append(f"VAM: moving {_f(vam)} ft/h = moving gain {_f(g)} / moving time {_f(h, 2)} h; elapsed "
                   f"{_f(a.get('elapsed_vam'))} ft/h = (ascent gain + unrecorded) / ascent time")
        hour = a.get("best_hour")
        if "best_hour" not in a:
            out.append("best hour: not recorded (analyzed before v5.2; the hour test uses moving VAM)")
        elif hour:
            out.append(f"best hour (RMI's hour test, stops included): {_f(hour.get('gain'))} ft from {hour.get('start')} to "
                       f"{hour.get('end')}, {_f(hour.get('moving_min'), 1)} min of it moving, HR {_f(hour.get('hr'), 1)}")
            checks.append(("best hour gain <= ascent gain", hour["gain"] <= (a.get("ascent_gain") or 0) + 1,
                           f"{a['label']}: {hour['gain']} vs {a.get('ascent_gain')}"))
        else:
            out.append("best hour: none (the ascent took under an hour; the hour test uses the whole climb's elapsed rate)")
        hr, rest, lf = a.get("mean_moving_hr"), a.get("rest_hr"), a.get("load_factor")
        out.append(f"heart rate: mean moving {_f(hr, 1)} bpm (time-weighted, recorded intervals only); economy "
                   f"{_f(a.get('economy'), 2)} = VAM / HR; net economy {_f(a.get('net_economy'), 2)} = VAM / (HR - "
                   f"{rest}); load-adjusted VAM {_f(a.get('load_vam'))} = VAM x {lf}; load net economy "
                   f"{_f(a.get('load_net_economy'), 2)}")
        d = a.get("drift") or {}
        m = d.get("matched") or {}
        if d:
            out.append(f"drift (after {analyzer.WARMUP_S / 60:.0f} min warm-up): matched {_f(m.get('bpm_per_h'), 1)} +/- "
                       f"{_f(m.get('se_bpm_per_h'), 1)} bpm/h ({_f(m.get('pct_per_h'), 1)} +/- {_f(m.get('se_pct_per_h'), 1)} "
                       f"%/h) over {_f(m.get('n_bins'))} bins, {_f(m.get('span_h'), 2)} h; HR per 1000 ft/h "
                       f"{_f(m.get('hr_per_1000_vam'), 1)}; decoupling {_f(d.get('decoupling_pct'), 1)}%; raw HR change "
                       f"{_f(d.get('hr_change_pct'), 1)}%")
            for half in ("early", "late"):
                e = d.get(half) or {}
                out.append(f"  {half} half: {e.get('start')}-{e.get('end')}, gain {_f(e.get('gain'))} ft in "
                           f"{_f(e.get('moving_min'), 1)} min, VAM {_f(e.get('vam'))}, HR {_f(e.get('hr'), 1)}, "
                           f"VAM/HR {_f(e.get('eff'), 2)}")
        bands = a.get("bands") or {}
        if bands:
            out.append("elevation bands: " + "; ".join(
                f"{b} {_f(v.get('gain'))} ft in {_f(v.get('moving_min'), 1)} min, VAM {_f(v.get('vam'))}"
                + (f" ({v['rel']:.2f} of the climb)" if v.get("rel") else "") for b, v in bands.items() if v.get("gain")))
        # checks on this climb's arithmetic
        if vam and g and h:
            rel = abs(g / h - vam) / vam
            checks.append(("VAM = moving gain / moving time", rel <= 0.02, f"{a['label']}: {g}/{h} = {g / h:.0f} vs {vam}"
                           f" ({rel:.1%}; moving time is rounded to 0.01 h)"))
        if a.get("ascent_gain") is not None and a.get("recorded_gain") is not None:
            diff = a["ascent_gain"] - (a["recorded_gain"] + (a.get("filled_gain") or 0))
            checks.append(("ascent gain = recorded + filled", abs(diff) <= 2, f"{a['label']}: difference {diff} ft"))
        if a.get("ascent_hr"):
            diff_min = (sum(parts) - a["ascent_hr"]) * 60
            checks.append(("ascent time vs moving + stopped + paused + no elevation", abs(diff_min) <= max(3, 0.05 * a["ascent_hr"] * 60),
                           f"{a['label']}: {diff_min:+.1f} min (overlaps between stops and dropouts are counted twice)"))
        bw, pack = a.get("body_weight"), a.get("pack_weight") or 0
        if bw:
            checks.append(("load factor = (body + pack) / body", abs(lf - (bw + pack) / bw) < 0.0006,
                           f"{a['label']}: {lf} vs {(bw + pack) / bw:.3f}"))
        if vam and hr and a.get("net_economy"):
            calc = vam / (hr - rest)
            # The analyzer divides unrounded numbers; the ones printed here are rounded (VAM to 1 ft/h, HR to
            # 0.1 bpm, net economy to 0.01), so that much difference is allowed.
            tol = 0.5 / (hr - rest) + vam * 0.05 / (hr - rest) ** 2 + 0.005
            checks.append(("net economy = VAM / (HR - rest)", abs(calc - a["net_economy"]) <= tol,
                           f"{a['label']}: {calc:.3f} vs {a['net_economy']} (rounding allows {tol:.3f})"))
        if vam and a.get("load_vam"):
            checks.append(("load VAM = VAM x load factor", abs(vam * lf - a["load_vam"]) <= 1.5,
                           f"{a['label']}: {vam * lf:.0f} vs {a['load_vam']}"))

    ds = a.get("descent") or {}
    out.append(f"descent: loss {_f(ds.get('loss'))} ft in {_f(ds.get('moving_hr'), 2)} h moving -> "
               f"{_f(ds.get('rate'))} ft/h; mean HR {_f(ds.get('mean_hr'))}; {_f(ds.get('dist_mi'), 2)} mi; partly "
               f"recorded {_f(ds.get('partial'))}")
    lt = a.get("light") or {}
    out.append(f"light: sunrise {lt.get('sunrise') or '-'}, sunset {lt.get('sunset') or '-'}; " + "; ".join(
        f"{ph_} sun down {v['sun_down_pct']}% (day {v['day_min']:.0f}, twilight {v['twilight_min']:.0f}, dark "
        f"{v['dark_min']:.0f} min)" for ph_, v in ((p_, lt.get(p_)) for p_ in ("ascent", "descent")) if v))
    out.append("flags: " + (", ".join(a.get("flags") or []) or "none"))
    track = (full or {}).get("track")
    out.append("compact track: none (analyzed before v5.2; routes and descents matched by trailhead)" if track is None else
               f"compact track: ascent {len(track.get('ascent') or [])} points, descent {len(track.get('descent') or [])} "
               f"points (about every {analyzer.TRACK_STEP_FT:.0f} ft of path; used to match routes and descents)")

    stops = a.get("stop_log") or []
    if stops:
        out.append(f"stops and pauses ({len(stops)}; {a.get('num_stops_ascent')} on the ascent):")
        out += _table(["phase", "type", "start", "end", "min", "ele ft", "filled", "moving min", "stopped min"],
                      [[s.get("phase"), s.get("type"), s.get("start"), s.get("end"), _f(s.get("min"), 1), _f(s.get("ele")),
                        _f(s.get("filled")) if s.get("type") == "pause" else "", _f(s.get("moving_min"), 1),
                        _f(s.get("stopped_min"), 1)] for s in stops], indent="    ")
    gaps = a.get("gaps") or []
    if gaps:
        out.append(f"recording pauses as fill_gaps decided them ({len(gaps)}):")
        for gp in gaps:
            out += _wrap(" ".join(f"{k_}={json.dumps(v)}" for k_, v in gp.items()), indent="    ")
    bins = (full or {}).get("bins") or []
    if bins:
        out.append(f"bins of {a.get('bin_ft')} ft of moving gain ({len(bins)}; sum {sum(b.get('gain') or 0 for b in bins):.0f} ft"
                   f" of {_f(a.get('moving_gain'))} ft moving gain):")
        out += _table(["#", "from ft", "to ft", "gain", "min", "VAM", "HR", "filled min", "clock"],
                      [[i, _f(b.get("start_ele")), _f(b.get("end_ele")), _f(b.get("gain"), 1), _f(b.get("time_min"), 2),
                        _f(b.get("rate")), _f(b.get("avg_hr"), 1), _f(b.get("filled_min"), 2),
                        f"{b.get('start')}-{b.get('end')}"] for i, b in enumerate(bins, 1)], indent="    ")
    log = a.get("analysis_log")
    out.append("analyzer decision log:" if log else
               "analyzer decision log: not recorded (analyzed before it was added; re-analyze the climb to include it)")
    out += ["    " + ln for ln in (log or [])]
    issues = a.get("sanity_issues") or []
    out.append("sanity checks:" if issues else "sanity checks: none raised")
    out += ["    " + ln for ln in issues]
    return out


def _pairs(items, match, group_key, kind, checks):
    """Pairwise match table rows: (pairs in the same group, near misses between groups), with grouping checks."""
    pairs, near = [], []
    for i, a in enumerate(items):
        for b in items[i + 1:]:
            m = match(a, b)
            if not m:
                continue
            trail = m["by"] == "trail"
            far = m.get("start_on_trail_ft", m.get("end_on_trail_ft")) if trail else None
            amount = m.get("shared_gain_diff", m.get("shared_loss_diff")) if trail else m.get("gain_diff", m.get("loss_diff"))
            row = [a["label"][:28], b["label"][:28], m["by"], _f(m["top_ft"]), _f(m.get("start_ft", m.get("end_ft"))),
                   f"{m['trail_share']:.0%}" if trail else "-", _f(far), f"{amount:.1%}", f"{m['dist_diff']:.1%}",
                   "same" if m["same"] else "fails " + ",".join(k for k, v in m["passes"].items() if not v)]
            if a.get(group_key) == b.get(group_key):
                pairs.append(row)
            elif sum(not v for v in m["passes"].values()) == 1:
                near.append(row)
            checks.append((f"{kind} grouping agrees with the pairwise rule",
                           not (m["same"] and a.get(group_key) != b.get(group_key)),
                           f"{a['label']} / {b['label']}: same={m['same']}, groups {a.get(group_key)} / {b.get(group_key)}"))
    return pairs, near


def _routes(payload, acts, full, checks):
    out = ["", RULE, "7. SEASON: ROUTES AND DESCENTS", RULE]
    out += _wrap(
        f"Same route = high points within {report.ROUTE_SUMMIT_FT} ft and, for climbs with a compact track, the shorter "
        f"climb's path on the other's trail: {report.TRAIL_SHARE:.0%} of its points within {report.TRAIL_MATCH_FT} ft of "
        f"the other's, its start within {report.TRAIL_MATCH_FT} ft of that trail, and its gain within "
        f"{report.ROUTE_GAIN_TOL:.0%} of what the other gained from that point up. Climbs without a track (analyzed before "
        f"v5.2): trailheads within {report.ROUTE_START_FT} ft, ascent distance within {report.ROUTE_DIST_TOL:.0%} and net "
        f"gain within {report.ROUTE_GAIN_TOL:.0%}. Descents the same way from the top down (the end on the trail, loss "
        f"down to there). Single-linkage groups; every pair in a group and every near miss (one measure failing) is "
        f"listed. A group's climbs are compared on its section, the elevations they all cover (at least "
        f"{report.SECTION_MIN_FT} ft), from the compact tracks' moving minutes and heart rate between the crossings.")
    out.append("")

    def with_track(a):
        """The report's activity with its compact track back (the report drops the tracks once it has grouped)."""
        return {**a, "track": (full.get(a.get("id") or a["label"]) or {}).get("track")}

    asc = [with_track(a) for a in acts if a["kind"] == "ascent"]
    for rt in payload.get("routes") or []:
        ch, sec = rt.get("load_net_economy_change"), rt.get("section")
        out.append(f"{rt['id']} {rt['name']}: {rt['n']} outing(s), median ascent {_f(rt.get('ascent_dist_mi'), 2)} mi; "
                   + (f"section {sec['from_ft']}-{sec['to_ft']} ft; " if sec else "no shared section; " if rt["n"] > 1 else "")
                   + (f"load net economy {ch['from_date']} -> {ch['to_date']}: {ch['pct']:+.1f}% (on the {ch.get('on')})"
                      if ch else "no change computed"))
        members = [a for a in asc if a.get("route_id") == rt["id"]]
        for a in members:
            s = a.get("route_section") if sec else None
            on = (f"; section: {_f(s['moving_min'], 1)} min moving, VAM {_f(s['vam'])}, HR {_f(s['hr'], 1)}, load net "
                  f"economy {_f(s['load_net_economy'], 2)}" if s else "; no section numbers (the track doesn't cross it)"
                  if sec else "")
            out.append(f"    {a['date']} {a['label']}: load net economy {_f(a.get('load_net_economy'), 2)} (whole climb){on}, "
                       f"pack {a.get('pack_weight') or 0} lb"
                       + (" (headlamp: left out of the change)" if "low-light-ascent" in (a.get("flags") or []) else ""))
            if s and s.get("moving_min"):
                calc = (s["to_ft"] - s["from_ft"]) / s["moving_min"] * 60.0
                checks.append(("section VAM = section gain / section moving time", abs(calc - s["vam"]) <= max(2.0, 0.01 * s["vam"]),
                               f"{a['label']}: {calc:.0f} vs {s['vam']} (moving minutes are rounded to 0.1)"))

        def lne(m):
            return (m.get("route_section") or {}).get("load_net_economy") if sec else m.get("load_net_economy")

        used = [m for m in members if lne(m) and "low-light-ascent" not in (m.get("flags") or [])]
        if ch and len(used) >= 2:
            calc = 100.0 * (lne(used[-1]) / lne(used[0]) - 1.0)
            checks.append(("route change = last / first load net economy (daylight)", abs(calc - ch["pct"]) <= 0.051,
                           f"{rt['name']}: {calc:.2f} vs {ch['pct']}"))
    pairs, near = _pairs(asc, report.route_match, "route_id", "route", checks)
    heads = ["climb A", "climb B", "by", "top ft", "start ft", "on trail", "start off ft", "gain diff", "dist diff", "verdict"]
    out += ["", "pairs within a route (single linkage: not every pair has to pass; 'start ft' is between trailheads, "
            "'start off ft' how far the shorter climb starts from the other's trail):"] + (_table(heads, pairs) if pairs else ["  none"])
    out += ["", "near misses between routes:"] + (_table(heads, near) if near else ["  none"])

    out += ["", "descent routes:"]
    downs = [with_track(a) for a in acts if report.has_descent(a)]
    for dr in payload.get("descent_routes") or []:
        ch, sec = dr.get("rate_change"), dr.get("section")
        out.append(f"  {dr['id']} {dr['name']}: {dr['n']} outing(s); "
                   + (f"section {sec['from_ft']}-{sec['to_ft']} ft; " if sec else "no shared section; " if dr["n"] > 1 else "")
                   + (f"daylight change {ch['pct']:+.1f}% (on the {ch.get('on')})" if ch else "no change computed"))
        members = [a for a in downs if a.get("descent_route_id") == dr["id"]]
        for a in members:
            d, s = a.get("descent") or {}, a.get("descent_section") if sec else None
            on = (f"; section: {_f(s['moving_min'], 1)} min moving, {_f(s['rate'])} ft/h, HR {_f(s['hr'], 1)}" if s
                  else "; no section numbers (the track doesn't cross it)" if sec else "")
            out.append(f"      {a['date']} {a['label']}: {_f(d.get('rate'))} ft/h (whole descent){on}, pack {a.get('pack_weight') or 0} lb"
                       + (" (headlamp: left out of the change)" if "low-light-descent" in (a.get("flags") or []) else ""))

        def rate(m):
            return (m.get("descent_section") or {}).get("rate") if sec else (m.get("descent") or {}).get("rate")

        used = [m for m in members if rate(m) and "low-light-descent" not in (m.get("flags") or [])]
        if ch and len(used) >= 2:
            calc = 100.0 * (rate(used[-1]) / rate(used[0]) - 1.0)
            checks.append(("descent change = last / first rate (daylight)", abs(calc - ch["pct"]) <= 0.051,
                           f"{dr['name']}: {calc:.2f} vs {ch['pct']}"))
    pairs, near = _pairs(downs, report.descent_match, "descent_route_id", "descent", checks)
    heads = ["descent A", "descent B", "by", "top ft", "end ft", "on trail", "end off ft", "loss diff", "dist diff", "verdict"]
    out += ["", "  pairs within a descent route:"] + (_table(heads, pairs, indent="    ") if pairs else ["    none"])
    out += ["", "  near misses between descent routes:"] + (_table(heads, near, indent="    ") if near else ["    none"])
    return out


def _conditioning(block, tr, acts, checks):
    out = ["", RULE, "8. SEASON: CONDITIONING TRACE (every decision and intermediate value)", RULE]
    if not tr:
        return out + ["  no conditioning trace"]
    body, rest = tr.get("body_weight"), tr.get("rest_hr")
    by_key = {a.get("id") or a["label"]: a for a in acts}
    name = {k: v["label"] for k, v in by_key.items()}
    out += [f"inputs: body weight {body} lb, resting HR {rest} bpm, {len(tr.get('usable') or [])} ascents", "",
            "8.1 Which ascents get an engine number (conditioning._unusable, checks in order):"]
    out += _table(["date", "climb", "engine?", "why not"],
                  [[u["date"], u["label"][:40], "yes" if not u["why_not"] else "no", u["why_not"] or ""]
                   for u in tr.get("usable") or []])
    al = tr.get("allout") or {}
    out += ["", "8.2 All-out heart rate: " + al.get("rule", "")]
    out += _table(["date", "climb", "moving h", "mean moving HR"],
                  [[c["date"], c["label"][:40], _f(c.get("moving_hr"), 2), _f(c.get("hr"), 1)] for c in al.get("candidates") or []])
    out.append(f"  chosen: {(al.get('chosen') or {}).get('label', '-')} at {_f(al.get('hr'), 1)} bpm"
               + ("  (no climb was long enough, so all usable climbs were candidates)" if al.get("fell_back_to_all") else ""))
    if block.get("reason"):
        return out + ["", f"  stopped here: {block['reason']}"]
    rf = tr.get("route_factor") or {}
    out += ["", "8.3 Route factor: " + rf.get("rule", "")]
    for cal in rf.get("calibration") or []:
        layers = cal.get("test_layers") or {}
        out.append(f"  Muir climb {cal['test']['date']} {cal['test']['label']}: base {cal['base']:.1f} ft/h; "
                   f"surface {layers.get('surface_provenance', 'unknown')}/{layers.get('surface_confidence', 'unknown')}, "
                   f"travel mode {layers.get('travel_mode_provenance', 'unknown')}/{layers.get('travel_mode_confidence', 'unknown')}")
        out += _table(["date", "climb", "base ft/h", "ratio", "skipped because"],
                      [[r["date"], r["label"][:36], f"{r['base']:.1f}", f"{r['ratio']:.4f}" if r["ratio"] else "",
                        r["skip"] or ""] for r in cal["rows"]], indent="    ")
    ratios = rf.get("ratios") or []
    out.append(f"  ratios used ({len(ratios)}): " + ", ".join(f"{x:.4f}" for x in sorted(ratios)))
    out.append(f"  median {_f(rf.get('median'), 4)} -> route factor {_f(rf.get('value'), 4)} "
               f"({'calibrated' if rf.get('calibrated') else 'default: fewer than 2 ratios'})")
    if ratios and rf.get("calibrated"):
        lo, hi = conditioning.ROUTE_FACTOR_LIMITS
        want = min(hi, max(lo, statistics.median(ratios)))
        checks.append(("route factor = clamped median of the ratios", abs(want - rf["value"]) < 1e-9, f"{want} vs {rf['value']}"))

    out += ["", "8.4 Per climb (see section 3 for the formulas). VAM in ft/h; factors multiply; minutes are h:mm:"]
    rows, pts = [], {p.get("id") or p["label"]: p for p in block.get("points") or []}
    allout = (tr.get("allout") or {}).get("value")
    for key, f in (tr.get("points") or {}).items():
        p = pts.get(key) or {}
        state = f.get("layer_state") or {}
        rows.append([p.get("date"), (name.get(key) or key)[:26], _f(f["vam"]), f"{f['pack_factor']:.3f}",
                     f"{f['footwear_factor']:.3f}", f"{f['altitude_factor']:.4f}", _f(f.get("hr"), 1),
                     _f(f.get("working_hr"), 1), f"{f['hr_scale']:.3f}" if f.get("hr_scale") else "-",
                     f"{state.get('technical_share', 0):.0%}", f"{state.get('snow_share', 0):.0%}",
                     f"{state.get('snowshoe_share', 0):.0%}", f"{f['route_factor']:.3f}",
                     f"{f['base_unscaled']:.0f}", f"{f['base_scaled']:.0f}" if f.get("base_scaled") else "-",
                     _hm(p.get("engine")), _hm(p.get("did")), p.get("normalization"),
                     p.get("perceived_effort") or "-", p.get("hard_source"), "hard" if p.get("hard") else "", f["hard_why"]])
        if p.get("engine") is not None and f.get("base_scaled"):
            calc = conditioning.muir_minutes(f["base_scaled"] * f["mixed_surface_factor"])
            checks.append(("engine = muir_minutes(base_scaled x mixed surface factor)", abs(calc - p["engine"]) <= 0.06,
                           f"{p['label']}: {calc:.2f} vs {p['engine']}"))
            expected_surface = 1.0 if f.get("benchmark") == "camp-muir" else conditioning.mixed_surface_factor(
                (f.get("layer_state") or {}).get("snow_share", 0), rf.get("value"))
            checks.append(("mixed surface factor = 1 / (s + (1-s) / route factor)",
                           abs(expected_surface - f["mixed_surface_factor"]) < 1e-9,
                           f"{p['label']}: {expected_surface:.6f} vs {f['mixed_surface_factor']:.6f}"))
            prod = f["vam"] * f["pack_factor"] * f["footwear_factor"] * f["altitude_factor"] * f["hr_scale"]
            checks.append(("base_scaled = VAM x pack x footwear x altitude x HR scale", abs(prod - f["base_scaled"]) < 1e-6 * prod,
                           f"{p['label']}: {prod:.3f} vs {f['base_scaled']:.3f}"))
            if allout is not None:
                scale = (allout - rest) / (f["working_hr"] - rest)
                checks.append(("HR scale = (all-out - rest) / (working HR - rest)", abs(scale - f["hr_scale"]) < 1e-9,
                               f"{p['label']}: {scale:.4f}"))
        if p.get("did") is not None and not p.get("test"):
            calc = conditioning.muir_minutes(f["base_unscaled"] * f["mixed_surface_factor"])
            checks.append(("did = muir_minutes(base_unscaled x mixed surface factor)", abs(calc - p["did"]) <= 0.06,
                           f"{p['label']}: {calc:.2f} vs {p['did']}"))
        if p.get("snowshoe_share"):
            snow_share = (f.get("layer_state") or {}).get("snow_share", 0)
            expected_surface = (1.0 if f.get("benchmark") == "camp-muir" else
                                conditioning.mixed_surface_factor(snow_share, rf.get("value")))
            checks.append(("snowshoe point stays raw with only the independent snow-surface factor",
                           p.get("normalization") == "shown-raw"
                           and abs(expected_surface - f["mixed_surface_factor"]) < 1e-12,
                           f"{p['label']}: status {p.get('normalization')}, "
                           f"surface {f['mixed_surface_factor']} vs {expected_surface}"))
    out += _table(["date", "climb", "VAM", "pack", "boots", "alt", "HR", "work HR", "HR scale", "tech", "snow",
                   "shoes", "surface", "base", "scaled", "engine", "did", "status", "perceived", "hard source",
                   "hard", "why"], rows)
    out.append("  Layer evidence and fill overlap (shares are ascent moving time when version 1 is available):")
    for p in block.get("points") or []:
        out.append(f"    {p['date']} {p['label']}: technical {_f(p.get('technical_share') * 100 if p.get('technical_share') is not None else None, 1)}%, "
                   f"snow {_f(p.get('snow_share') * 100 if p.get('snow_share') is not None else None, 1)}% "
                   f"({p.get('surface_provenance')}/{p.get('surface_confidence')}), snowshoes "
                   f"{_f(p.get('snowshoe_share') * 100 if p.get('snowshoe_share') is not None else None, 1)}% "
                   f"({p.get('travel_mode_provenance')}/{p.get('travel_mode_confidence')}), filled snow "
                   f"{_f(p.get('surface_filled_minutes'), 2)} min, filled snowshoes {_f(p.get('snowshoe_filled_minutes'), 2)} min, "
                   f"surface factor {_f(p.get('surface_factor'), 4)}, status {p.get('normalization')}; "
                   f"perceived {p.get('perceived_effort') or '-'}, hard source {p.get('hard_source')}")
    out.append("  Muir climbs: 'did' is the measured time / pack factor / footwear factor (conditioning._unloaded_minutes).")
    for p in block.get("points") or []:
        if p.get("test"):
            f = (tr.get("points") or {}).get(p.get("id") or p["label"]) or {}
            out.append(f"    {p['date']} {p['label']}: measured {_hm(p.get('measured'))} ({_f(p.get('measured'), 1)} min) / "
                       f"{f.get('pack_factor', 1):.3f} / {f.get('footwear_factor', 1):.3f} = {_hm(p.get('did'))}")
    sl = tr.get("slow") or {}
    out += ["", "8.5 Set apart as likely terrain: " + sl.get("rule", ""),
            f"  median engine {_hm(sl.get('median'))} ({_f(sl.get('median'), 1)} min); line {_hm(sl.get('threshold'))} "
            f"({_f(sl.get('threshold'), 1)} min); set apart: " + (", ".join(name.get(k, k) for k in sl.get("set_apart") or []) or "none")]
    for p in block.get("points") or []:
        if p.get("terrain"):
            out.append(f"  marked as terrain (left out of the recent numbers): {p['label']}")
        if p.get("snowshoe_share"):
            out.append(f"  explicit snowshoe use (raw engine plotted, no coefficient/weight/HR allowance, left out of recent numbers): {p['label']}")
    for x in block.get("left_out") or []:
        out.append(f"  not on the chart: {x['label']} ({x.get('reason')})")
    now, nt = block.get("now") or {}, tr.get("now") or {}
    out += ["", "8.6 Now: " + nt.get("rule", "")]
    if now:
        rec = [pts[k] for k in nt.get("recent") or [] if k in pts]
        out.append(f"  latest climb {nt.get('latest')}; recent ({len(rec)}): " + ", ".join(
            f"{p['label']} {_hm(p['engine'])}" for p in sorted(rec, key=lambda p: p["engine"])))
        out.append(f"  median engine {_hm(now.get('engine'))} ({now.get('engine')} min) -> level {now.get('level')}")
        b = now.get("best_did")
        out.append(f"  best hard day: {b['label']} {b['date']} did {_hm(b['did'])}" if b else "  best hard day: none")
        if rec:
            med = statistics.median(p["engine"] for p in rec)
            checks.append(("now = median engine of the recent climbs", abs(med - now["engine"]) <= 0.06,
                           f"{med:.2f} vs {now['engine']}"))
        t = now.get("test")
        if t:
            out.append(f"  Muir climb on the card: {t['label']} {t['date']}: {_hm(t['minutes'])} with {t['pack']} lb, "
                       f"footwear {t.get('footwear') or 'not set'} -> {_hm(t['unloaded_minutes'])} without the pack, in trail runners")
    out += _levels(block, body, rf.get("value"), now, checks)
    out += _benchmarks(block, acts)
    return out


def _levels(block, body, route_factor, now, checks):
    out = ["", "8.7 Levels and how each standard becomes a Muir time"]
    lv = {x["id"]: x for x in block.get("levels") or []}
    for x in block.get("levels") or []:
        span = f"{_hm(x.get('fast'))}-{_hm(x.get('slow'))}" if x["id"] == "entry" else _hm(x.get("minutes") or x.get("from"))
        out.append(f"  {x['name']} [{x['kind']}]: {span}. {x.get('short', '')}")
    std = conditioning.LEVELS["standards"]
    aai = std["aai-muir"]
    pf = conditioning.pack_factor(aai["pack_lb"], body)
    ff = conditioning.footwear_factor(aai.get("footwear"), body)
    out.append(f"  Guided climb: {aai['pace_ft_h']} ft/h x pack factor {pf:.4f} ({aai['pack_lb']} lb on {body} lb) x footwear "
               f"factor {ff:.4f} ({aai.get('footwear') or 'trail runners'}) = {aai['pace_ft_h'] * pf * ff:.1f} ft/h at a guided effort")
    times = []
    for r in conditioning.GUIDED_RESERVE:
        v = aai["pace_ft_h"] * pf * ff * r
        times.append(conditioning.muir_minutes(v))
        out.append(f"    x reserve {r} = {v:.1f} ft/h -> {conditioning.MUIR_GAIN_FT} / {v:.1f} x 60 x {conditioning.STOP_ALLOWANCE} "
                   f"= {times[-1]:.1f} min (rounded to 5 min)")
    gb = conditioning.guided_band(body)
    part = next((p for p in (lv.get("entry") or {}).get("parts") or [] if p["id"] == "aai-muir"), None)
    if part:
        checks.append(("guided band recomputed", (part["fast"], part["slow"]) == gb, f"{gb} vs {(part['fast'], part['slow'])}"))
    route = conditioning.LEVELS["benchmarks"]["mount-si"]
    for sid in ("mountaineers-si", "mountaineers-si-40"):
        s = std[sid]
        pack = conditioning.required_pack(s, body)
        moving_h = s["max_minutes"] / 60.0 / conditioning.STOP_ALLOWANCE
        v0 = route["gain_ft"] / moving_h
        pf_ = conditioning.pack_factor(pack, body)
        alt = conditioning.to_muir(route["mean_ele_ft"])
        v = v0 * pf_ * alt * (route_factor or conditioning.DEFAULT_ROUTE_FACTOR)
        mins = conditioning.muir_minutes(v)
        out.append(f"  {s['tag']}: {route['gain_ft']} ft in {s['max_minutes']} min with stops -> moving {moving_h:.3f} h -> "
                   f"{v0:.1f} ft/h; x pack factor {pf_:.4f} ({pack:.1f} lb) x altitude {alt:.4f} x route factor "
                   f"{_f(route_factor, 4)} = {v:.1f} ft/h -> {mins:.1f} min ({_hm(mins)})")
        part = next((p for p in (lv.get("entry") or {}).get("parts") or [] if p["id"] == sid), None)
        if part:
            checks.append((f"{s['tag']} recomputed", abs(part["fast"] - mins) <= 0.06, f"{mins:.2f} vs {part['fast']}"))
    if now and lv:
        checks.append(("level label matches the zones", conditioning.level_at(now["engine"], block["levels"]) == now["level"],
                       f"{now['engine']} min -> {now['level']}"))
    return out


def _benchmarks(block, acts):
    out = ["", "8.8 Benchmarks: which climbs matched a benchmark route (start within "
           f"{conditioning.MATCH_START_FT} ft, top within {conditioning.MATCH_TOP_FT} ft and inside the top's elevation range)"]
    for key, b in conditioning.LEVELS["benchmarks"].items():
        top = b["top"]
        out.append(f"  {b['name']} (top {top['min_ele_ft']}-{top.get('max_ele_ft', 'any')} ft):")
        for a in acts:
            if a["kind"] != "ascent" or not a.get("start_latlon"):
                continue
            ds = analyzer.haversine_ft(*a["start_latlon"], b["start"]["lat"], b["start"]["lon"])
            if ds > 3 * conditioning.MATCH_START_FT:
                continue
            dt = analyzer.haversine_ft(*a["summit_latlon"], top["lat"], top["lon"])
            out.append(f"    {a['date']} {a['label'][:36]}: start {ds:.0f} ft, top {dt:.0f} ft, top elevation "
                       f"{a.get('summit_ele')} ft -> {'matched' if conditioning.benchmark_of(a) == key else 'not matched'}")
    rows = block.get("benchmarks") or []
    if rows:
        out.append("  scored rows:")
        out += _table(["date", "climb", "standard", "minutes", "moving", "pack", "result", "margin", "with std pack"],
                      [[r["date"], r["label"][:30], r["standard"], _f(r.get("minutes"), 1), _f(r.get("moving_minutes"), 1),
                        r.get("pack"), r.get("result"), _f(r.get("margin"), 1), _f(r.get("with_standard_pack"), 1)] for r in rows],
                      indent="    ")
    h = block.get("hour_test")
    if h:
        out.append(f"  hour test (RMI; the rate as climbed, converted to 25 lb by the pack cost), {h['n']} climbs qualified "
                   "(conditioning.hour_rate):")
        for tag, r in (("best", h["best"]), ("latest", h.get("latest"))):
            if r:
                out.append(f"    {tag}: {r['date']} {r['label']}: {_f(r.get('gain_per_hour'))} ft/h ({r.get('basis') or 'moving VAM'}) "
                           f"with {r.get('pack')} lb -> {r['vam']} ft/h at 25 lb ({r['result']})")
    return out


def _headline(block):
    """What the season report's conditioning cards and zones show, so a reader knows what's being audited."""
    now, a = block.get("now") or {}, block.get("assumptions") or {}
    if not now:
        return [f"report headline: {block.get('reason') or 'no conditioning numbers'}"]
    lv = {x["id"]: x for x in block.get("levels") or []}
    t, b, e = now.get("test"), now.get("best_did"), lv.get("entry") or {}
    return ["report headline (conditioning, all-out Paradise to Camp Muir without a pack, in trail runners):",
            f"  engine since {now['since']}: {_hm(now['engine'])} ({now['level']}, median of {now['n']} climbs); best hard "
            f"day {_hm(b['did']) + ' (' + b['label'] + ')' if b else '-'}; entry zone {_hm(e.get('fast'))}-{_hm(e.get('slow'))}",
            f"  Muir climb measured {_hm(t['minutes']) + ' (' + t['date'] + ')' if t else '-'}; all-out HR {a.get('allout_hr')} "
            f"bpm; route factor {a.get('route_factor')}"]


def _checks(checks):
    out = ["", RULE, "9. CONSISTENCY CHECKS (the arithmetic redone from the printed inputs)", RULE]
    by = {}
    for name, ok, detail in checks:
        by.setdefault(name, []).append((ok, detail))
    total_fail = sum(1 for _, ok, _ in checks if not ok)
    out.append(f"{len(checks)} checks, {total_fail} not passing.")
    for name, items in by.items():
        fails = [d for ok, d in items if not ok]
        out.append(f"  [{'PASS' if not fails else 'CHECK'}] {name}: {len(items) - len(fails)} of {len(items)} pass")
        out += ["      " + d for d in fails]
    return out


def _source_appendix():
    out = ["", RULE, "APPENDIX: SOURCE CODE OF THE ANALYSIS (verbatim, as it ran)", RULE]
    for title, module in (("climb_core/analyzer.py", analyzer), ("climb_core/report.py", report),
                          ("climb_core/conditioning.py", conditioning)):
        out += ["", THIN, title, THIN]
        out += inspect.getsource(module).splitlines()
    return out


# ----------------------------------------------------------------------------
# the document
# ----------------------------------------------------------------------------

def master_analysis(results, body_weight, rest_hr, tz=None, source="", generated_at=None, include_source=True):
    """
    The master analysis as plain text (see the module docstring). Each result may carry the analyzer
    version it was analyzed with (analyzer_version) and its filename; the header lists the versions.
    """
    trace = {}
    payload = report.build_report(results, body_weight=body_weight, rest_hr=rest_hr, trace=trace)
    acts, window = payload["activities"], payload.get("window")
    full = {r.get("id") or r["label"]: r for r in results}
    when = (generated_at or datetime.now(timezone.utc)).strftime("%Y-%m-%d %H:%M:%S UTC")
    kinds = {}
    for a in acts:
        kinds[a["kind"]] = kinds.get(a["kind"], 0) + 1
    checks = []

    out = [RULE, "CLIMB MASTER ANALYSIS", RULE]
    out += _wrap("A complete plain-text record of how this season's analysis was computed, for auditing the "
                 "methodology and the data quality, by a person or an AI. Every number in the season report can be "
                 "traced here to its inputs, the rule that produced it and the constants involved. It's generated "
                 "by the same code that computes the report, from the same data.")
    versions = sorted({str(r.get("analyzer_version") or "") for r in results} - {""})
    out += ["", f"generated: {when}", f"source: {source or '-'}",
            f"code: analyzer {analyzer.VERSION} (climb_core.analyzer); report and conditioning from climb_core"
            + (f"; climbs analyzed with {', '.join(versions)}" if versions else ""),
            f"runtime: Python {platform.python_version()} on {platform.system()} {platform.machine()}",
            f"settings: body weight {body_weight} lb; resting heart rate {rest_hr} bpm; time zone {tz or analyzer.DEFAULT_TZ}; "
            f"bins of {payload.get('bin_ft')} ft",
            f"activities: {len(acts)} (" + ", ".join(f"{n} {k}" for k, n in sorted(kinds.items())) + f"), "
            f"{min((a['date'] for a in acts), default='-')} to {max((a['date'] for a in acts), default='-')}",
            *([f"season window: the {window['days']} days up to the latest climb, {window['from']} to {window['to']}; "
               f"{window['older']} older {'activity' if window['older'] == 1 else 'activities'} left out "
               "(report.season_window)"] if window else []),
            *_headline(payload.get("conditioning") or {}),
            "units: feet, miles, hours (h) or minutes (min, or h:mm), bpm, ft/h. Clock times are local unless marked UTC.",
            "VAM = vertical ascent rate (ft/h). 'Moving' excludes stops, unfilled pauses and elevation dropouts.",
            "", "Contents:",
            "  1. Methodology: the analyzer      2. Methodology: the season report   3. Methodology: conditioning",
            "  4. Constants                      5. Reference data (levels.json)     6. Per-climb records",
            "  7. Routes and descents            8. Conditioning trace               9. Consistency checks",
            "  10. Assumptions and limitations   Appendix: source code", "", "Questions for an audit:"]
    out += [ln for q in AUDIT_PROMPTS for ln in _wrap(q, indent="  - ")]

    out += _methodology()
    out += _constant_tables()
    out += _reference_data()
    out += ["", RULE, f"6. PER-CLIMB RECORDS ({len(acts)}, oldest first; settings applied as in the report)", RULE]
    for k, a in enumerate(acts, 1):
        out += _climb(k, a, full.get(a.get("id") or a["label"]), checks)
    out += _routes(payload, acts, full, checks)
    out += _conditioning(payload.get("conditioning") or {}, trace.get("conditioning"), acts, checks)
    out += _checks(checks)
    out += ["", RULE, "10. ASSUMPTIONS AND LIMITATIONS", RULE]
    out += [ln for item in LIMITATIONS for ln in _wrap(item, indent="  - ")]
    if include_source:
        out += _source_appendix()
    out += ["", RULE, "END OF MASTER ANALYSIS", RULE, ""]
    return "\n".join(out)
