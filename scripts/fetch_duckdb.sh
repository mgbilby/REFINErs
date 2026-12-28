#!/usr/bin/env bash
# Regenerates crates/refiners-web/static/vendor/duckdb/ (the vendored
# DuckDB-WASM browser distribution, ~67 MiB, committed in-repo). Downloads
# the pinned files, applies the two specifier patches and license /
# modification headers documented in VERSION, and verifies every file
# against its pinned sha256. Bash + curl only.
#
# Usage: bash scripts/fetch_duckdb.sh [dest-dir]
#   dest-dir defaults to crates/refiners-web/static/vendor/duckdb
#
# Prereqs: bash, curl, sha256sum (or shasum on macOS), sed, grep, awk.

set -euo pipefail
cd "$(dirname "$0")/.."

DEST="${1:-crates/refiners-web/static/vendor/duckdb}"
mkdir -p "$DEST"

fail() { echo "fetch_duckdb: $*" >&2; exit 1; }

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    fail "neither sha256sum nor shasum found"
  fi
}

prepend_header() {
  local target="$1"
  local tmp="${target}.tmp"
  { cat; cat "$target"; } > "$tmp"
  mv "$tmp" "$target"
}

# file | url | expected sha256 (after patches + license/modification header, matching VERSION)
FILES=(
  "duckdb-browser.mjs|https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@1.32.0/dist/duckdb-browser.mjs|24d517316785f30a9154fc14a2d9d933d44ab825d12abb22c9a7770874394e24"
  "duckdb-browser-eh.worker.js|https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@1.32.0/dist/duckdb-browser-eh.worker.js|f8ab72b6b90b3ad83077d47426d4a99d5d9a4c7e07cba1a2be37d655adc7c1ab"
  "duckdb-browser-coi.worker.js|https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@1.32.0/dist/duckdb-browser-coi.worker.js|9a4ba8d410bc645406ef878666dda12d1ed4ec299d42b1f71dca0081e88d28a0"
  "duckdb-browser-coi.pthread.worker.js|https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@1.32.0/dist/duckdb-browser-coi.pthread.worker.js|e6784fd24b605da04dd25226d617d1f9bd8ead8771ca085019698f39bcb4f12e"
  "duckdb-eh.wasm|https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@1.32.0/dist/duckdb-eh.wasm|4c221bfa59c11f24dbd750e70c90b9252eca6eec5633936e6a2ec766e55fd879"
  "duckdb-coi.wasm|https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@1.32.0/dist/duckdb-coi.wasm|dfddea58f142a4f61d3e63620cdc659358b5e77a63c1d5df0ec55b00eda03546"
  "apache-arrow.esm.js|https://cdn.jsdelivr.net/npm/apache-arrow@17.0.0/+esm|d62fb28e18955c4c31d98b474aedae8658b80b29223d5f7004ab93dfb6edbe87"
  "flatbuffers.esm.js|https://cdn.jsdelivr.net/npm/flatbuffers@24.3.25/+esm|e2e255fa750cc1ba9c2dbae40290cc8cb00a39546c926f86a49164ad1dea308f"
  "tslib.esm.js|https://cdn.jsdelivr.net/npm/tslib@2.6.3/+esm|4f4982b6423bc56309d1d97cc76b26a4dc0e36c6cec7fee540a2ff8e0f408115"
)

for entry in "${FILES[@]}"; do
  file="${entry%%|*}"
  rest="${entry#*|}"
  url="${rest%%|*}"
  want="${rest##*|}"
  echo "fetch_duckdb: $file"
  curl -fsSL "$url" -o "$DEST/$file" || fail "download failed: $url"

  # Specifier patches and attribution headers documented in VERSION (browser-native
  # ES modules cannot resolve bare specifiers or absolute CDN URLs without a bundler).
  case "$file" in
    duckdb-browser.mjs)
      sed -i 's|from"apache-arrow"|from"./apache-arrow.esm.js"|g' "$DEST/$file"
      prepend_header "$DEST/$file" <<'EOF'
/**
 * @duckdb/duckdb-wasm 1.32.0 (dist/duckdb-browser.mjs)
 * Copyright 2018-2025 Stichting DuckDB Foundation.
 * Licensed under the MIT License (see THIRD-PARTY-NOTICES.md).
 * MODIFIED by REFINErs: rewrote 2 bare "apache-arrow" import specifiers
 * to "./apache-arrow.esm.js" for same-origin ESM loading.
 */
EOF
      ;;
    apache-arrow.esm.js)
      sed -i 's|from"/npm/flatbuffers@24.3.25/+esm"|from"./flatbuffers.esm.js"|g; s|from"/npm/tslib@2.6.3/+esm"|from"./tslib.esm.js"|g' "$DEST/$file"
      prepend_header "$DEST/$file" <<'EOF'
/**
 * Apache Arrow 17.0.0 (Arrow.dom.mjs, bundled via jsDelivr +esm)
 * Copyright 2016-2024 The Apache Software Foundation.
 * Licensed under the Apache License, Version 2.0 (see THIRD-PARTY-NOTICES.md).
 * MODIFIED by REFINErs: rewrote bare/CDN import specifiers for flatbuffers
 * and tslib to ./flatbuffers.esm.js and ./tslib.esm.js for same-origin ESM loading.
 */
EOF
      ;;
  esac

  got="$(sha256_of "$DEST/$file")"
  [ "$got" = "$want" ] || fail "sha256 mismatch for $file: got $got, want $want"
done

# No bare specifiers may remain in the patched ES modules (VERSION check).
if grep -o 'from"[^"]*"' "$DEST/duckdb-browser.mjs" "$DEST/apache-arrow.esm.js" \
     | grep -v 'from"\./' >/dev/null 2>&1; then
  fail "bare module specifier remains in patched files"
fi

echo "fetch_duckdb: OK — $DEST verified against pinned sha256 table"
