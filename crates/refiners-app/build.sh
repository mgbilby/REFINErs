#!/usr/bin/env bash
# Builds the REFINErs dioxus web shell (crates/refiners-app) into a static
# bundle (dist/) that any static file server can serve (e.g. devserver
# --dir).
#
# REQUIRED TOOLS (both Rust, cargo-installed; no node/npm, no dx):
#   - trunk — orchestrates the wasm32 cargo build + wasm-bindgen and
#     bundles index.html + JS + wasm into ./dist. Install with:
#       cargo install trunk --locked
#   - wasm-bindgen CLI matching the workspace's resolved wasm-bindgen
#     crate version (0.2.130, pinned exactly by refiners-web and accepted
#     by dioxus-web ^0.2.100). trunk invokes the wasm-bindgen CLI found
#     on PATH, so its version must match the lockfile:
#       cargo install wasm-bindgen-cli --version 0.2.130 --locked
#
# The build entry point is the hand-written index.html in this directory
# (trunk attribute: <link data-trunk rel="rust" ...>). dioxus-web mounts
# the app on the <div id="main"> element by default.
set -euo pipefail

cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"

if [ -n "${PUBLIC_URL:-}" ]; then
    trunk build --release --public-url "$PUBLIC_URL"
else
    trunk build --release
fi

if [ ! -f dist/index.html ]; then
    echo "ERROR: dist/index.html not found after trunk build." >&2
    echo "Check 'trunk build --help' for the output directory options." >&2
    exit 1
fi

echo "OK: static bundle in crates/refiners-app/dist/"
echo "Serve with: cargo run -p devserver -- --dir crates/refiners-app/dist"
echo "  then open http://127.0.0.1:8080/"
