"""
Your climbs as research objects, from the local copy made by `climb-lab pull`:
the app's result for each climb, your labels, and the original GPX.

    from climb_lab import dataset
    climbs = dataset.load("dev")
    sperry = next(c for c in climbs if "Sperry" in c.name)
    sperry.terrain_at(sperry.detail["start_epoch"] + 3600)
"""

import json
from dataclasses import dataclass
from datetime import date
from pathlib import Path

from . import config

TECHNICAL = ("scramble", "talus", "offtrail")   # terrain that slows you down for reasons other than fitness


@dataclass
class ClimbData:
    id: str
    climb: dict      # as the API returns it: label, pack weight, labels, summary metrics
    detail: dict     # the app's analyzer result for it (all summary fields plus the chart profile)
    gpx_path: Path

    @property
    def name(self):
        return self.climb["label"]

    @property
    def date(self):
        return self.detail["date"]

    @property
    def day(self):
        return date.fromisoformat(self.detail["date"])

    @property
    def kind(self):
        return self.detail["kind"]

    @property
    def pack(self):
        return self.climb.get("pack_weight") or 0

    @property
    def body(self):
        return self.detail.get("body_weight") or 165

    @property
    def labels(self):
        return self.climb.get("labels") or {}

    @property
    def reviewed(self):
        """True when you've said everything that isn't trail is marked."""
        return bool(self.labels.get("reviewed"))

    @property
    def segments(self):
        return self.labels.get("terrain") or []

    def terrain_at(self, epoch):
        """Terrain at a time: a marked kind, 'trail' if the climb is reviewed, else None (unknown)."""
        for s in self.segments:
            if s["t0"] <= epoch < s["t1"]:
                return s["kind"]
        return "trail" if self.reviewed else None

    def terrain_over(self, t0, t1):
        """Share of [t0, t1] in each terrain (None = not known)."""
        total = t1 - t0
        if total <= 0:
            return {}
        out, covered = {}, 0.0
        for s in self.segments:
            a, b = max(t0, s["t0"]), min(t1, s["t1"])
            if b > a:
                out[s["kind"]] = out.get(s["kind"], 0.0) + (b - a) / total
                covered += b - a
        rest = max(0.0, total - covered) / total
        if rest > 1e-9:
            k = "trail" if self.reviewed else None
            out[k] = out.get(k, 0.0) + rest
        return out

    def first_technical(self, phases=("approach", "ascent")):
        """(epoch, elevation ft) where the first technical mark on the way up starts, or None."""
        prof, start = self.detail.get("profile") or [], self.detail.get("start_epoch")
        if not prof or start is None:
            return None
        for s in self.segments:
            if s["kind"] not in TECHNICAL:
                continue
            p = min(prof, key=lambda q: abs(start + q["t"] * 60 - s["t0"]))
            if p["phase"] in phases:
                return s["t0"], p["e"]
        return None


def load(env):
    """Every analyzed climb in the local copy, oldest first."""
    root = config.data_dir(env)
    if not (root / "climbs.json").exists():
        raise SystemExit(f"no local copy of {env} yet; run: research/climb-lab --env {env} pull")
    out = []
    for d in sorted(p for p in root.iterdir() if p.is_dir()):
        f, gpx = d / "climb.json", d / "track.gpx"
        if not f.exists() or not gpx.exists():
            continue
        j = json.loads(f.read_text())
        if j.get("detail"):
            out.append(ClimbData(d.name, j["climb"], j["detail"], gpx))
    out.sort(key=lambda c: (c.date, c.detail.get("start_local", "")))
    return out
