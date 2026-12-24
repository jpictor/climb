"""
Published route figures from research/references/routes.json: distance, gain,
high point, trailhead and landmarks per route, the pages they come from, and
which route each of your GPX files is. `climb-lab crosscheck` compares your
tracks with them.

    from climb_lab import references
    refs = references.load()
    m = refs.match("Mt_Teneriffe_1.gpx")
    m.up.name, m.down.name      # Kamikaze Falls and Serendipity Ridge up, the road trail down
"""

import json
import re
from dataclasses import dataclass
from pathlib import Path

from . import config

PATH = config.RESEARCH_DIR / "references" / "routes.json"


class ReferenceError(ValueError):
    """routes.json has a mistake in it."""


@dataclass(frozen=True)
class Point:
    """A trailhead or landmark: published elevation, distance from the trailhead and coordinate, as available."""
    name: str
    ele_ft: float | None = None
    mi: float | None = None
    lat: float | None = None
    lon: float | None = None
    src: tuple = ()

    @property
    def has_coord(self):
        return self.lat is not None and self.lon is not None


@dataclass(frozen=True)
class Route:
    id: str
    name: str
    short: str
    distance_mi: float          # round trip
    gain_ft: float
    high_point_ft: float
    summit_mi: float | None     # one way to the top, when a source gives it
    basis: str | None
    trailhead: Point
    landmarks: tuple
    sources: tuple              # dicts as in routes.json
    notes: tuple
    names: str | None           # regex for files that aren't listed under climbs

    @property
    def one_way_mi(self):
        return self.summit_mi if self.summit_mi is not None else self.distance_mi / 2.0


@dataclass(frozen=True)
class Match:
    up: Route | None
    down: Route | None
    how: str                    # "listed" (under climbs), "name" (a names pattern), "ambiguous" or "none"
    candidates: tuple = ()      # the routes whose names patterns all match, when ambiguous


def key(name):
    """File name or app label -> the form climbs and names patterns use: no .gpx, underscores for spaces."""
    stem = Path(str(name)).name
    if stem.lower().endswith(".gpx"):
        stem = stem[:-4]
    return re.sub(r"\s+", "_", stem.strip())


def _num(d, k, where, required=False):
    v = d.get(k)
    if v is None:
        if required:
            raise ReferenceError(f"{where}: {k} is required")
        return None
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        raise ReferenceError(f"{where}: {k} must be a number, not {v!r}")
    return float(v)


def _point(d, where, source_ids):
    if not isinstance(d, dict) or not d.get("name"):
        raise ReferenceError(f"{where}: needs a name")
    src = d.get("src") or ()
    src = (src,) if isinstance(src, str) else tuple(src)
    unknown = [s for s in src if s not in source_ids]
    if unknown:
        raise ReferenceError(f"{where}: unknown source {', '.join(unknown)} (sources: {', '.join(source_ids)})")
    p = Point(d["name"], _num(d, "ele_ft", where), _num(d, "mi", where), _num(d, "lat", where),
              _num(d, "lon", where), src)
    if (p.lat is None) != (p.lon is None):
        raise ReferenceError(f"{where}: give both lat and lon, or neither")
    return p


def _route(rid, d):
    where = f"routes.{rid}"
    sources = tuple(d.get("sources") or ())
    if not sources:
        raise ReferenceError(f"{where}: needs at least one source")
    ids = []
    for i, s in enumerate(sources):
        if not s.get("id") or not s.get("url"):
            raise ReferenceError(f"{where}.sources[{i}]: needs an id and a url")
        ids.append(s["id"])
    if len(set(ids)) != len(ids):
        raise ReferenceError(f"{where}: source ids repeat")
    names = d.get("names")
    if names:
        try:
            re.compile(names)
        except re.error as e:
            raise ReferenceError(f"{where}: names pattern: {e}") from None
    return Route(
        id=rid,
        name=d.get("name") or rid,
        short=d.get("short") or d.get("name") or rid,
        distance_mi=_num(d, "distance_mi", where, required=True),
        gain_ft=_num(d, "gain_ft", where, required=True),
        high_point_ft=_num(d, "high_point_ft", where, required=True),
        summit_mi=_num(d, "summit_mi", where),
        basis=d.get("basis"),
        trailhead=_point(d.get("trailhead") or {"name": "trailhead"}, f"{where}.trailhead", ids),
        landmarks=tuple(_point(x, f"{where}.landmarks[{i}]", ids) for i, x in enumerate(d.get("landmarks") or ())),
        sources=sources,
        notes=tuple(d.get("notes") or ()),
        names=names,
    )


class References:
    def __init__(self, data, path=None):
        self.path = path
        self.retrieved = data.get("retrieved")
        self.routes = {rid: _route(rid, r) for rid, r in (data.get("routes") or {}).items()}
        self.climbs = {}
        for stem, c in (data.get("climbs") or {}).items():
            up, down = c.get("up", c.get("route")), c.get("down", c.get("route"))
            if up is None or down is None:
                raise ReferenceError(f"climbs.{stem}: give a route, or both up and down")
            for rid in (up, down):
                if rid not in self.routes:
                    raise ReferenceError(f"climbs.{stem}: unknown route {rid!r}")
            self.climbs[key(stem).lower()] = (up, down)
        self._patterns = [(r, re.compile(r.names, re.IGNORECASE)) for r in self.routes.values() if r.names]

    def match(self, name):
        """Which route(s) a GPX file (or an app climb's file name or label) is."""
        k = key(name)
        listed = self.climbs.get(k.lower())
        if listed:
            up, down = listed
            return Match(self.routes.get(up), self.routes.get(down), "listed")
        hits = tuple(r for r, p in self._patterns if p.search(k))
        if len(hits) == 1:
            return Match(hits[0], hits[0], "name")
        return Match(None, None, "ambiguous" if hits else "none", hits)


def load(path=PATH):
    path = Path(path)
    try:
        data = json.loads(path.read_text())
    except FileNotFoundError:
        raise SystemExit(f"no reference file at {path}") from None
    except ValueError as e:
        raise SystemExit(f"{path}: not valid JSON ({e})") from None
    try:
        return References(data, path)
    except ReferenceError as e:
        raise SystemExit(f"{path}: {e}") from None
