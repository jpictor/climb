#!/usr/bin/env python3
"""
Alpine Climbing Fitness Analyzer v5 (command-line entry point).

The implementation lives in app/backend/climb_core/analyzer.py so the web
app, the local dev server and these scripts share one analyzer. This file
re-exports it, so `import alpine_fitness_analyzer_v5` and the CLI work:

    python src/alpine_fitness_analyzer_v5.py test-data/*.gpx --pack-from-name

v5 fills in recording pauses (watch auto-pause) and removes GPS wander from
distance; see the module docstring of climb_core.analyzer. The previous
version is kept as src/alpine_fitness_analyzer_v4.py for comparison.
"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "app" / "backend"))

from climb_core.analyzer import *  # noqa: E402,F401,F403
from climb_core.analyzer import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main())
