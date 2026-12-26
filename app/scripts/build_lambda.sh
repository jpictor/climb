#!/usr/bin/env bash
# Build the Lambda code bundle (app/build/lambda) without Docker:
# Linux arm64 wheels for Python 3.12, plus the climb_core and climb_api packages.
set -euo pipefail

APP="$(cd "$(dirname "$0")/.." && pwd)"
PY="$APP/.venv/bin/python"
OUT="$APP/build/lambda"

if ! "$PY" -m pip --version >/dev/null 2>&1; then
  "$PY" -m ensurepip --upgrade >/dev/null
fi

rm -rf "$OUT"
mkdir -p "$OUT"
"$PY" -m pip install --quiet --disable-pip-version-check --no-compile --target "$OUT" \
  --platform manylinux_2_28_aarch64 --platform manylinux2014_aarch64 \
  --implementation cp --python-version 3.12 --only-binary=:all: \
  -r "$APP/backend/requirements.txt"
cp -R "$APP/backend/climb_core" "$APP/backend/climb_api" "$OUT/"

# Trim what Lambda never uses.
find "$OUT" -type d -name __pycache__ -prune -exec rm -rf {} +
find "$OUT/numpy" -type d -name tests -prune -exec rm -rf {} +
rm -f "$OUT/climb_api/storage_local.py"
# Console scripts' shebangs hold the builder's venv path and RECORD hashes them: drop both, so every machine
# builds the same bundle.
rm -rf "$OUT/bin"
rm -f "$OUT"/*.dist-info/RECORD

echo "Lambda bundle: $OUT ($(du -sh "$OUT" | cut -f1))"
