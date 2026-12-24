"""Copy your climbs from the app to research/data/<env>/, and upload GPX files to it."""

import json
import re
import shutil
import time
from pathlib import Path

from climb_core import analyzer

from . import config
from .client import Client

CLIMB_DIR = re.compile(r"^[0-9a-f]{16}$")


def _read_json(path):
    try:
        return json.loads(path.read_text())
    except FileNotFoundError:
        return None


def _write_json(path, data):
    tmp = path.with_suffix(path.suffix + ".part")
    tmp.write_text(json.dumps(data))
    tmp.replace(path)


def nice_label(filename):
    """Same default name the website gives an upload."""
    return Path(filename).stem.replace("_", " ")


def pull(env, log=print):
    """
    Mirror the app: data/<env>/climbs.json (the list, with labels) and, per
    analyzed climb, <id>/climb.json (climb + the app's analyzer result) and
    <id>/track.gpx (the original file). Results are re-fetched only when the
    climb was re-analyzed; local folders of climbs deleted in the app are removed.
    """
    c = Client(env)
    root = config.data_dir(env)
    root.mkdir(parents=True, exist_ok=True)
    listing = c.list_climbs()
    _write_json(root / "climbs.json", listing)
    keep, fetched, downloaded = set(), 0, 0
    for cl in listing["climbs"]:
        cid = cl["id"]
        keep.add(cid)
        if cl["status"] != "READY":
            continue
        d = root / cid
        d.mkdir(exist_ok=True)
        cached = _read_json(d / "climb.json")
        if cached and cached.get("detail") and cached["climb"].get("processed_at") == cl.get("processed_at"):
            cached["climb"] = cl  # names, pack weight and labels change without re-analysis
            _write_json(d / "climb.json", cached)
        else:
            r = c.get_climb(cid)
            _write_json(d / "climb.json", {"climb": r["climb"], "detail": r["detail"]})
            (d / "windows.json").unlink(missing_ok=True)
            fetched += 1
        if not (d / "track.gpx").exists():
            part = d / "track.gpx.part"
            part.write_bytes(c.gpx(cid))
            part.replace(d / "track.gpx")
            downloaded += 1
    removed = 0
    for d in root.iterdir():
        if d.is_dir() and CLIMB_DIR.match(d.name) and d.name not in keep:
            shutil.rmtree(d)
            removed += 1
    ready = sum(1 for cl in listing["climbs"] if cl["status"] == "READY")
    labeled = sum(1 for cl in listing["climbs"] if (cl.get("labels") or {}).get("terrain") or (cl.get("labels") or {}).get("reviewed"))
    log(f"{env}: {len(listing['climbs'])} climbs ({ready} analyzed, {labeled} with terrain labels) -> {root}")
    log(f"  fetched {fetched} results, downloaded {downloaded} GPX files, removed {removed} deleted climbs")
    return listing


def upload(env, files, force=False, wait=True, log=print):
    """Upload GPX files (pack weight from names like *_40_lbs_Pack.gpx). Skips file names already in the app."""
    c = Client(env)
    existing = {cl["filename"] for cl in c.list_climbs()["climbs"]}
    ids = []
    for f in files:
        p = Path(f)
        if p.suffix.lower() != ".gpx" or not p.is_file():
            log(f"skip {p.name}: not a .gpx file")
            continue
        if p.name in existing and not force:
            log(f"skip {p.name}: already uploaded")
            continue
        pack = analyzer.pack_from_name(p.name)
        climb = c.upload(p, pack, nice_label(p.name))
        ids.append(climb["id"])
        log(f"uploaded {p.name}" + (f" ({pack} lb pack)" if pack else ""))
    if wait and ids:
        wait_until_analyzed(c, ids, log)
    return ids


def wait_until_analyzed(c, ids, log=print, timeout_s=900):
    pending, t0 = set(ids), time.time()
    log(f"waiting for {len(pending)} climbs to be analyzed…")
    while pending and time.time() - t0 < timeout_s:
        time.sleep(3)
        for cl in c.list_climbs()["climbs"]:
            if cl["id"] in pending and cl["status"] in ("READY", "FAILED"):
                pending.discard(cl["id"])
                log(f"  {cl['status'].lower():6s} {cl['filename']}" + (f": {cl['error']}" if cl.get("error") else ""))
    if pending:
        log(f"{len(pending)} still processing; check with: research/climb-lab status")
