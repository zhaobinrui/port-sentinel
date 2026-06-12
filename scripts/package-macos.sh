#!/bin/zsh

set -euo pipefail

# This script is the release entrypoint. Keep validation, bundle verification,
# and final artifact copying here so local and shared builds follow one process.
SCRIPT_DIR=${0:A:h}
PROJECT_DIR=${SCRIPT_DIR:h}
OUTPUT_DIR="$PROJECT_DIR/release"
BUNDLE_DIR="$PROJECT_DIR/src-tauri/target/release/bundle"
APP_SOURCE="$BUNDLE_DIR/macos/Port Sentinel.app"

cd "$PROJECT_DIR"

echo "[1/6] Checking frontend..."
npm run build

echo "[2/6] Checking Rust..."
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

echo "[3/6] Building macOS bundles..."
npm run tauri build

# Tauri names the DMG from product/version/architecture. Fail instead of
# publishing an ambiguous result when the expected bundle set changes.
DMG_FILES=("$BUNDLE_DIR"/dmg/*.dmg(N))
if [[ ! -d "$APP_SOURCE" || ${#DMG_FILES[@]} -ne 1 ]]; then
  echo "Expected one App bundle and one DMG bundle, but build outputs were incomplete." >&2
  exit 1
fi

DMG_SOURCE=${DMG_FILES[1]}

echo "[4/6] Verifying bundles..."
# Current local builds use ad-hoc signing. With Developer ID configured, the
# same verification also checks the production signature before distribution.
codesign --verify --deep --strict --verbose=2 "$APP_SOURCE"
hdiutil verify "$DMG_SOURCE"

echo "[5/6] Preparing release directory..."
rm -rf "$OUTPUT_DIR"
mkdir -p "$OUTPUT_DIR"
ditto "$APP_SOURCE" "$OUTPUT_DIR/Port Sentinel.app"
cp "$DMG_SOURCE" "$OUTPUT_DIR/${DMG_SOURCE:t}"

echo "[6/6] Writing checksums..."
(
  cd "$OUTPUT_DIR"
  shasum -a 256 "${DMG_SOURCE:t}" > SHA256SUMS.txt
)

echo
echo "Packaging completed:"
echo "  App: $OUTPUT_DIR/Port Sentinel.app"
echo "  DMG: $OUTPUT_DIR/${DMG_SOURCE:t}"
echo "  SHA: $OUTPUT_DIR/SHA256SUMS.txt"
