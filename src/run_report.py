#!/usr/bin/env python3
"""
Batch-run the analyzer across a directory of GPX tracks (test-data/ unless --data names
another) and write the payload the static HTML report consumes (report/data.json and
report/data.js), plus report/master-analysis.txt. Paths are recorded relative to the
repository root.

The analysis and grouping logic is shared with the web app
(app/backend/climb_core): pack weight per file comes from the filename
(e.g. "..._40_lbs_Pack" -> 40), and repeated routes and descents are grouped
so the report compares like with like.
"""

import argparse
import json
import logging
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "app" / "backend"))

from climb_core import analyzer, audit, report  # noqa: E402


def main(argv=None):
    parser = argparse.ArgumentParser(description="Build report/data.json from the GPX tracks")
    parser.add_argument("--body", type=int, default=analyzer.DEFAULT_BODY_LB)
    parser.add_argument("--rest-hr", type=int, default=analyzer.DEFAULT_REST_HR)
    parser.add_argument("--tz", default=analyzer.DEFAULT_TZ, help="IANA time zone for local times")
    root = Path(__file__).resolve().parent.parent
    parser.add_argument("--data", type=Path, default=root / "test-data",
                        help="directory of .gpx files (default: test-data/)")
    args = parser.parse_args(argv)
    analyzer.configure_cli_logging(logging.WARNING)

    data_dir = args.data.resolve()
    if not data_dir.is_dir():
        parser.error(f"--data {args.data} is not a directory")
    data_rel = os.path.relpath(data_dir, root)
    out_path = root / "report" / "data.json"
    out_path.parent.mkdir(exist_ok=True)

    results = []
    for fp in sorted(data_dir.glob("*.gpx")):
        pack = analyzer.pack_from_name(fp.name)
        try:
            r = analyzer.analyze(str(fp), pack_weight=pack, body_weight=args.body,
                                 rest_hr=args.rest_hr, bin_ft=analyzer.DEFAULT_BIN_FT, tz_name=args.tz)
        except Exception as e:  # keep going if a single file is unreadable
            print(f"SKIP {fp.name}: {e}")
            continue
        if not r:
            print(f"SKIP {fp.name}: not enough usable data")
            continue
        r["file"] = os.path.relpath(fp, root)   # the analyzer records the path it was given
        results.append(r)
        vam = r["moving_vam"] if r["moving_vam"] is not None else "-"
        flags = f"  [{', '.join(r['flags'])}]" if r["flags"] else ""
        print(f"OK   {fp.name:<50} {r['kind']:<12} pack={pack:>2} lb  VAM={vam}{flags}")

    payload = report.build_report(results, body_weight=args.body, rest_hr=args.rest_hr,
                                  generated_from=data_rel)
    routes, descent_routes = payload["routes"], payload["descent_routes"]
    out_path.write_text(json.dumps(payload, indent=2))
    js_path = out_path.parent / "data.js"
    js_path.write_text("window.CLIMB_DATA = " + json.dumps(payload) + ";\n")
    # The master analysis: every step, constant and intermediate value behind the report, as text for auditing.
    master_path = out_path.parent / "master-analysis.txt"
    master_path.write_text(audit.master_analysis(results, body_weight=args.body, rest_hr=args.rest_hr, tz=args.tz,
                                                 source=f"{data_rel} ({len(results)} GPX files)"), encoding="utf-8")
    print(f"\nWrote {len(payload['activities'])} activities and {len(routes)} routes -> "
          f"{out_path}, {js_path.name} and {master_path.name}")
    for rt in routes:
        if rt["n"] > 1:
            ch = rt["load_net_economy_change"]
            txt = f"{ch['pct']:+.1f}% ({ch['from_date']} -> {ch['to_date']})" if ch else "n/a"
            print(f"  route {rt['name']:<16} {rt['n']} outings  load-adj net economy {txt}")
    by_label = {a["label"]: a for a in payload["activities"]}
    for dr in descent_routes:
        if dr["n"] > 1:
            rates = ", ".join(
                f"{by_label[o]['date'][5:]} {by_label[o]['pack_weight']}lb {by_label[o]['descent']['rate']}"
                + (" (headlamp)" if o in dr["low_light"] else "")
                for o in dr["outings"])
            ch = dr["rate_change"]
            txt = f"daylight change {ch['pct']:+.1f}%" if ch else "daylight change n/a"
            print(f"  descent {dr['name']:<22} {dr['n']} outings  ft/h: {rates}  {txt}")


if __name__ == "__main__":
    main()
