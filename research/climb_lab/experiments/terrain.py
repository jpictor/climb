"""
Terrain detector vs. your labels.

On scrambles, talus and brush you move slower than your own trail pace for the
same grade. The detector flags a 10-minute window as technical when its
horizontal speed is below THRESHOLD x your trail speed at that grade. Your
trail speed is the median of your trail-labeled windows per grade band, built
without the climb being scored (leave one climb out), so the scores are honest.

Truth comes from your marks: scramble, talus and off-trail are technical; trail
and road are not; snow, mixed and unmarked windows are left out of the scores.
"""

import math
import statistics as st
from collections import defaultdict

import numpy as np

from .. import dataset, features
from ..dataset import TECHNICAL

BANDS = ((-1.0, 0.10), (0.10, 0.20), (0.20, 0.30), (0.30, 0.40), (0.40, 0.50), (0.50, 2.0))
MIN_VAM = 400            # flatter or downhill windows aren't judged
MIN_TRAIL = 30           # labeled trail windows needed before the curve is built from labels
SWEEP = [round(x, 2) for x in np.arange(0.50, 0.96, 0.05)]


def usable(w):
    return w["vam"] >= MIN_VAM and w["grade"] is not None


def truth(w):
    t = w["terrain"]
    if t in TECHNICAL:
        return True
    if t in ("trail", "road"):
        return False
    return None


def trail_curve(ws):
    """[(grade, median mph, n)] per grade band."""
    curve = []
    for lo, hi in BANDS:
        v = [w["mph"] for w in ws if lo <= w["grade"] < hi]
        if len(v) >= 3:
            curve.append((0.5 * (max(lo, 0.0) + min(hi, 0.65)), st.median(v), len(v)))
    return curve


def expected_mph(curve, grade):
    return math.exp(float(np.interp(grade, [c[0] for c in curve], [math.log(c[1]) for c in curve])))


def scores(pairs):
    tp = sum(1 for d, t in pairs if d and t)
    fp = sum(1 for d, t in pairs if d and not t)
    fn = sum(1 for d, t in pairs if not d and t)
    tn = sum(1 for d, t in pairs if not d and not t)
    precision = tp / (tp + fp) if tp + fp else float("nan")
    recall = tp / (tp + fn) if tp + fn else float("nan")
    f1 = 2 * precision * recall / (precision + recall) if precision + recall else float("nan")
    return {"tp": tp, "fp": fp, "fn": fn, "tn": tn, "precision": precision, "recall": recall, "f1": f1}


def ratios(W, from_labels):
    """mph / your trail mph at that grade, per window (None when not judged)."""
    ref = [w for w in W if usable(w) and (w["terrain"] == "trail" if from_labels else True)]
    climbs = {w["climb"] for w in W}
    curves = {c: trail_curve([w for w in ref if w["climb"] != c]) if from_labels else None for c in climbs}
    whole = trail_curve(ref)
    out = []
    for w in W:
        curve = curves[w["climb"]] or whole
        out.append(w["mph"] / expected_mph(curve, w["grade"]) if usable(w) and len(curve) >= 2 else None)
    return out, whole, len(ref)


def status_of(c):
    if c.reviewed:
        return "done"
    n = len(c.segments)
    return f"{n} mark{'s' if n != 1 else ''}" if n else "–"


def run(env, threshold=0.75):
    climbs = dataset.load(env)
    by_id = {c.id: c for c in climbs}
    W = features.windows(climbs)
    n_trail = sum(1 for w in W if usable(w) and w["terrain"] == "trail")
    from_labels = n_trail >= MIN_TRAIL
    ratio, curve, n_ref = ratios(W, from_labels)
    if not from_labels:
        print(f"Only {n_trail} trail-labeled windows so far (the curve needs {MIN_TRAIL}). Using all windows for a")
        print("provisional trail curve, which runs slow because it includes technical ground. Mark terrain on a")
        print("few climbs (tick 'Done marking'), then run pull again.\n")
    print(f"Your trail speed by grade ({'trail-labeled' if from_labels else 'all'} windows, n={n_ref}): "
          + ", ".join(f"{100 * g:.0f}% {v:.2f} mph" for g, v, _ in curve))
    print(f"Detector: technical below {threshold:.2f}x that speed, judged when VAM >= {MIN_VAM} ft/h.\n")

    per = defaultdict(list)
    for w, r in zip(W, ratio):
        per[w["climb"]].append((w, r))
    print(f"{'date':10s}  {'climb':38s} {'labels':>8s}  {'technical: labels':>17s}  {'detector':>8s}  "
          f"{'starts (labels)':>15s}  {'starts (detector)':>17s}")
    for cid in sorted(per, key=lambda c: by_id[c].date):
        c, rows = by_id[cid], per[cid]
        known = [truth(w) for w, _ in rows if truth(w) is not None]
        det = [r is not None and r < threshold for _, r in rows]
        lab_share = f"{100 * sum(known) / len(known):.0f}%" if known else "–"
        first_det = next((w["e0"] for (w, _), d in zip(rows, det) if d), None)
        ft = c.first_technical()
        print(f"{c.date}  {c.name[:38]:38s} {status_of(c):>8s}  {lab_share:>17s}  {100 * sum(det) / len(rows):7.0f}%  "
              f"{(f'{ft[1]:,.0f} ft' if ft and ft[1] is not None else '–'):>15s}  "
              f"{(f'{first_det:,.0f} ft' if first_det is not None else '–'):>17s}")

    pairs_r = [(r, truth(w)) for w, r in zip(W, ratio) if r is not None and truth(w) is not None]
    if not pairs_r:
        print("\nNo labeled windows to score yet.")
        return
    s = scores([(r < threshold, t) for r, t in pairs_r])
    print(f"\nScored on {len(pairs_r)} labeled windows from {len({w['climb'] for w, r in zip(W, ratio) if r is not None and truth(w) is not None})} climbs "
          f"({sum(t for _, t in pairs_r)} technical):")
    print(f"  at {threshold:.2f}: precision {s['precision']:.2f}, recall {s['recall']:.2f}, F1 {s['f1']:.2f} "
          f"(caught {s['tp']}, missed {s['fn']}, false alarms {s['fp']})")
    sweep = [(th, scores([(r < th, t) for r, t in pairs_r])) for th in SWEEP]
    best = max(sweep, key=lambda x: (-1 if math.isnan(x[1]["f1"]) else x[1]["f1"]))
    print("  threshold sweep: " + "  ".join(f"{th:.2f}:{x['f1']:.2f}" for th, x in sweep))
    print(f"  best F1 {best[1]['f1']:.2f} at {best[0]:.2f} (precision {best[1]['precision']:.2f}, recall {best[1]['recall']:.2f})")
    if not from_labels:
        print("  (scores use the provisional curve; they'll change once enough trail is labeled)")
