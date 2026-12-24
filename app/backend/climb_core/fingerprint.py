"""
climb_core.fingerprint: a short hash of the code whose output is stored with each climb.

Each analyzed climb keeps the analyzer's build (service.ANALYZER_BUILD: the version label plus this
fingerprint). When analyzer.py changes, the fingerprint changes, every climb counts as outdated, and the
next deploy re-analyzes them all (api_stack.py runs the re-analysis when the fingerprint changes). Nobody
has to remember to bump a version for that to happen.

Only analyzer.py is hashed: it produces the stored results and summaries (analyzer.summary_of). The report,
routes and conditioning are worked out from those when they're read, so changing them needs a deploy but
no re-analysis. This module imports nothing heavy, so the CDK app and the operator scripts can run it on a
copy of the code (the Lambda bundle) without numpy.
"""

import hashlib
import re
from pathlib import Path

SOURCES = ("analyzer.py",)


def analysis_fingerprint(root=None):
    """10 hex characters of SHA-256 over SOURCES in `root` (this package's folder by default)."""
    root = Path(root) if root else Path(__file__).resolve().parent
    h = hashlib.sha256()
    for name in SOURCES:
        h.update(name.encode("utf-8") + b"\0")
        h.update((root / name).read_bytes())
    return h.hexdigest()[:10]


def build_label(root=None):
    """The analyzer build of the code in `root`, as service.ANALYZER_BUILD reads there: "<VERSION>+<fingerprint>"."""
    root = Path(root) if root else Path(__file__).resolve().parent
    m = re.search(r'^VERSION = "([^"]+)"', (root / "analyzer.py").read_text(encoding="utf-8"), re.M)
    if not m:
        raise ValueError(f"no VERSION in {root / 'analyzer.py'}")
    return f"{m.group(1)}+{analysis_fingerprint(root)}"
