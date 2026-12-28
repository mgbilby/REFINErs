#!/usr/bin/env bash
# Builds refiners-web for wasm32-unknown-unknown and runs the wasm-bindgen CLI
# (--target web) to generate the JS bindings + wasm into
# crates/refiners-web/static/pkg/. Bash only — no npm, no wasm-pack.
# The wasm-bindgen CLI version must match the wasm-bindgen crate version
# pinned in Cargo.toml (both 0.2.130).
set -euo pipefail

cd "$(dirname "$0")/../.."
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/refiners-web-target}"

cargo build -p refiners-web --target wasm32-unknown-unknown --release

wasm-bindgen --target web \
  --out-dir crates/refiners-web/static/pkg \
  "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/refiners_web.wasm"

# Remove the stale pre-wasm-bindgen artifact if present.
rm -f crates/refiners-web/static/refiners_web.wasm

echo "OK: wasm-bindgen output in crates/refiners-web/static/pkg/"
echo "Serve with: CARGO_TARGET_DIR=$CARGO_TARGET_DIR cargo run -p devserver -- --dir crates/refiners-web/static"
