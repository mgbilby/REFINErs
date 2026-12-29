#!/usr/bin/env bash
# bench_io.sh — benchmarks the public REFINErs.io deployment
# (https://mgbilby.github.io/REFINErs/) in headless Chromium via scripts/bench_ui.py.
set -euo pipefail

cd "$(dirname "$0")/.."

if [ ! -f scripts/data/customers_10k.csv ] || [ ! -f scripts/data/customers_100k.csv ]; then
    bash scripts/generate_datasets.sh
fi

IO_URL="${REFINERS_IO_URL:-https://mgbilby.github.io/REFINErs/}"
python3 scripts/bench_ui.py --url "$IO_URL" "$@"
