#!/usr/bin/env bash
# Build the Rust weather Lambdas (app/build/rust-lambda) for Lambda's arm64 provided.al2023 runtime, without
# Docker: cargo-zigbuild with zig from pip (pinned in app/rust/build-requirements.txt, installed into app/.venv),
# linking against glibc 2.34. The same command runs on a Mac and on the arm64 CI runners.
#
#   app/build/rust-lambda/weather-acquire/bootstrap
#   app/build/rust-lambda/weather-enrich/bootstrap
#   app/build/rust-lambda/weather-build.txt   weather-v1+<first 10 hex of a SHA-256 over app/rust/Cargo.lock and
#                                             every file under the contracts, weather and Lambda crates' src/>
#
# Paths are remapped so the binaries hold no builder paths, and two builds of the same code are identical.
set -euo pipefail
APP="$(cd "$(dirname "$0")/.." && pwd)"
RUST="$APP/rust"
PY="$APP/.venv/bin/python"
OUT="$APP/build/rust-lambda"
TARGET=aarch64-unknown-linux-gnu
GLIBC=2.34
CRATES=(climb-contracts climb-weather climb-weather-lambda)
BINARIES=(weather-acquire weather-enrich)
[[ -x "$PY" ]] || { echo "error: $PY not found; create app/.venv first (README 'Setup')" >&2; exit 1; }
"$PY" -m pip install --quiet --disable-pip-version-check -r "$RUST/build-requirements.txt"
export PATH="$APP/.venv/bin:$PATH"
CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME_DIR="${RUSTUP_HOME:-$HOME/.rustup}"
export RUSTFLAGS="--remap-path-prefix=$RUST=/climb --remap-path-prefix=$CARGO_HOME_DIR=/cargo --remap-path-prefix=$RUSTUP_HOME_DIR=/rustup"
# C sources (aws-lc) are compiled by zig cc: map their paths too.
export CFLAGS="-ffile-prefix-map=$RUST=/climb -ffile-prefix-map=$CARGO_HOME_DIR=/cargo"
export CXXFLAGS="$CFLAGS"
cd "$RUST"
cargo zigbuild --release --locked -p climb-weather-lambda --target "$TARGET.$GLIBC" \
  $(printf -- '--bin %s ' "${BINARIES[@]}")
rm -rf "$OUT"
for name in "${BINARIES[@]}"; do
  mkdir -p "$OUT/$name"
  install -m 755 "target/$TARGET/release/$name" "$OUT/$name/bootstrap"
done
SOURCES="$( { echo Cargo.lock; for crate in "${CRATES[@]}"; do find "crates/$crate/src" -type f; done; } | LC_ALL=C sort)"
DIGEST="$(while IFS= read -r file; do
  printf '%s  %s\n' "$(shasum -a 256 "$file" | cut -d' ' -f1)" "$file"
done <<< "$SOURCES" | shasum -a 256 | cut -c1-10)"
printf 'weather-v1+%s\n' "$DIGEST" > "$OUT/weather-build.txt"
for name in "${BINARIES[@]}"; do
  echo "Rust Lambda: $name ($(du -h "$OUT/$name/bootstrap" | awk '{print $1}'))"
done
echo "Weather build: $(cat "$OUT/weather-build.txt")"
