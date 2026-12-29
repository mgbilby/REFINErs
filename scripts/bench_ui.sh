#!/usr/bin/env bash
# Zero-click UI benchmark runner for REFINErs (crates/refiners-app).
# Builds the WASM bundle and datasets if missing, starts devserver in the
# background, runs scripts/bench_ui.py, and tears down devserver on exit.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

if [ ! -f crates/refiners-app/dist/index.html ]; then
    bash crates/refiners-app/build.sh
fi

if [ ! -f scripts/data/customers_10k.csv ] || [ ! -f scripts/data/customers_100k.csv ]; then
    bash scripts/generate_datasets.sh
fi

cargo build --release -p devserver
./target/release/devserver --dir crates/refiners-app/dist >/tmp/refiners-devserver.log 2>&1 &
DEVSERVER_PID=$!
trap 'kill "$DEVSERVER_PID" 2>/dev/null || true' EXIT

python3 scripts/bench_ui.py "$@"
