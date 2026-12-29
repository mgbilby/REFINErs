#!/usr/bin/env bash
# bench_all.sh — runs bench_or.sh (OpenRefine), bench_io.sh (public
# mgbilby.github.io/REFINErs), and bench_ui.sh (local devserver) and aggregates
# shared features (in ms) into one three-column Markdown comparison table.
#
# Profiles (each writes to its own separate .md file by default):
#   --common              10 most common shared features (default -> bench/benchmarks_common.md)
#   --dev                 REFINErs bottleneck targets at 10K & 100K (-> bench/benchmarks_dev.md)
#   --exhaustive          All UI-reachable parallel features (-> bench/benchmarks_exhaustive.md)
#
# Options:
#   --profile <tier>      common | dev | exhaustive (alternative to --common/--dev/--exhaustive)
#   --tag <name>          Optional filename prefix, e.g. --tag vm2 -> bench/benchmarks_vm2_<tier>.md
#   --out <path>          Explicit output Markdown file (overrides default naming)
#   --base-url <url>      OpenRefine base URL (default: http://127.0.0.1:3333)
#   --or-dir <path>       OpenRefine checkout dir to (re)start & time App Start
#   --no-restart-or       Do not restart an already-running OpenRefine instance
#   --or-start-ms <ms>    Pre-measured OpenRefine App Start time in ms (skips restart)
#   --io-url <url>        REFINErs.io URL (default: https://mgbilby.github.io/REFINErs/)
#   --reps <N>            Repetitions per benchmark (default: 1)
#   --with-srv            Also run scripts/bench_srv.py and add REFINErs srv columns
#   --srv-bin <path>      Explicit path to refiners-srv binary (used with --with-srv)
#   --include-1m          Pass --include-1m to bench_io.sh / bench_ui.sh (1M rows in browser)
#   --only-1m             Run only the 1M-row scale (implies --include-1m & --fill-missing)
#   --only-failed         Re-run only FAILED cells from existing OUT_FILE (implies --fill-missing)
#   --fill-missing        Merge new results into existing OUT_FILE, filling only `—` / `FAILED` cells
#   --skip-io             Skip bench_io.sh
#   --skip-ui             Skip bench_ui.sh
#   --skip-or             Skip bench_or.sh
set -euo pipefail

cd "$(dirname "$0")/.."

PROFILE="common"
TAG=""
OUT_FILE=""
BASE_URL="http://127.0.0.1:3333"
OR_DIR=""
OR_START_MS=""
RESTART_OR=1
IO_URL="${REFINERS_IO_URL:-https://mgbilby.github.io/REFINErs/}"
REPS=1
WITH_SRV=0
SRV_BIN=""
INCLUDE_1M=0
ONLY_1M=0
ONLY_FAILED=0
FILL_MISSING=0
RUN_IO=1
RUN_UI=1
RUN_OR=1

while [ "$#" -gt 0 ]; do
    case "$1" in
        --common)       PROFILE="common"; shift ;;
        --dev)          PROFILE="dev"; shift ;;
        --exhaustive)   PROFILE="exhaustive"; shift ;;
        --profile)      PROFILE="${2:?--profile needs a value}"; shift 2 ;;
        --tag)          TAG="${2:?--tag needs a value}"; shift 2 ;;
        --out)          OUT_FILE="${2:?--out needs a value}"; shift 2 ;;
        --base-url)     BASE_URL="${2:?--base-url needs a value}"; shift 2 ;;
        --or-dir)       OR_DIR="${2:?--or-dir needs a value}"; shift 2 ;;
        --no-restart-or) RESTART_OR=0; shift ;;
        --or-start-ms)  OR_START_MS="${2:?--or-start-ms needs a value}"; shift 2 ;;
        --io-url)       IO_URL="${2:?--io-url needs a value}"; shift 2 ;;
        --reps)         REPS="${2:?--reps needs a value}"; shift 2 ;;
        --with-srv)     WITH_SRV=1; shift ;;
        --srv-bin)      SRV_BIN="${2:?--srv-bin needs a value}"; shift 2 ;;
        --include-1m)   INCLUDE_1M=1; shift ;;
        --only-1m)      ONLY_1M=1; INCLUDE_1M=1; FILL_MISSING=1; shift ;;
        --only-failed)  ONLY_FAILED=1; FILL_MISSING=1; shift ;;
        --fill-missing) FILL_MISSING=1; shift ;;
        --skip-io)      RUN_IO=0; shift ;;
        --skip-ui)      RUN_UI=0; shift ;;
        --skip-or)      RUN_OR=0; shift ;;
        -h|--help)
            awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 2
            ;;
    esac
done

case "$PROFILE" in
    common|dev|exhaustive) ;;
    *) echo "Invalid profile '$PROFILE' (expected common, dev, or exhaustive)" >&2; exit 2 ;;
esac

if [ -z "$OUT_FILE" ]; then
    if [ -n "$TAG" ]; then
        OUT_FILE="bench/benchmarks_${TAG}_${PROFILE}.md"
    else
        OUT_FILE="bench/benchmarks_${PROFILE}.md"
    fi
fi

mkdir -p "$(dirname "$OUT_FILE")" scripts/results
TMP_DIR="$(mktemp -d)"
OR_PID=""
cleanup() {
    if [ -n "$OR_PID" ]; then
        pkill -TERM -P "$OR_PID" 2>/dev/null || true
        kill -TERM "$OR_PID" 2>/dev/null || true
        for _ in $(seq 1 20); do
            kill -0 "$OR_PID" 2>/dev/null || break
            sleep 0.1
        done
        pkill -KILL -P "$OR_PID" 2>/dev/null || true
        kill -KILL "$OR_PID" 2>/dev/null || true
    fi
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT

stop_existing_openrefine() {
    local url="$1" port="$2" pids=""
    if command -v lsof >/dev/null 2>&1; then
        pids="$(lsof -tiTCP:"$port" -sTCP:LISTEN 2>/dev/null || true)"
    elif command -v fuser >/dev/null 2>&1; then
        pids="$(fuser -n tcp "$port" 2>/dev/null | tr -s ' ' '\n' || true)"
    fi
    if [ -n "$pids" ]; then
        # shellcheck disable=SC2086
        kill -TERM $pids 2>/dev/null || true
    fi
    pkill -TERM -f 'com\.google\.refine\.Refine' 2>/dev/null || true
    for _ in $(seq 1 100); do
        if ! curl -sf --max-time 1 "$url/command/core/get-version" >/dev/null 2>&1; then
            sleep 0.3
            return 0
        fi
        sleep 0.1
    done
    if [ -n "$pids" ]; then
        # shellcheck disable=SC2086
        kill -KILL $pids 2>/dev/null || true
    fi
    pkill -KILL -f 'com\.google\.refine\.Refine' 2>/dev/null || true
    for _ in $(seq 1 50); do
        if ! curl -sf --max-time 1 "$url/command/core/get-version" >/dev/null 2>&1; then
            sleep 0.3
            return 0
        fi
        sleep 0.1
    done
    echo "WARN: existing OpenRefine at $url did not stop cleanly" >&2
    return 1
}

SHA="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
IO_OUT="$TMP_DIR/io.txt"
UI_OUT="$TMP_DIR/ui.txt"
OR_OUT="$TMP_DIR/or.txt"
SRV_OUT="$TMP_DIR/srv.txt"

FEATURES_FILE="$TMP_DIR/features.tsv"
cat <<'TSV' >"$FEATURES_FILE"
CSV Import	create_project
TSV Import	import_tsv
JSON Import	import_json
XML Import	import_xml
XLSX Import	import_xlsx
ODS Import	import_ods
Project Archive Import	import_project_archive
Preview expression	preview_expression
Transform: `trim_lower`	transform_trim_lower
Transform: `if_blank`	transform_if_blank
Transform: `if_lazy` (short-circuit)	transform_if_lazy
Transform: `cells_city`	transform_cells_city
Transform: `noop` (floor)	transform_noop
Undo transform	undo_transform
Redo transform	redo_transform
History Revert-to-entry	history_revert_to
History Extract	history_extract
History Apply	history_apply
Text Facet (`city`)	text_facet
Numeric Facet (`age`)	numeric_facet
Blank Facet (`notes`)	blank_facet
Duplicates Facet (`city`)	duplicates_facet
Text Filter / Search (`name`)	text_filter
Sort ascending (`name`)	sort_asc
Multi-key sort (`name`, `city`)	multi_key_sort
Rows / Records toggle	mode_toggle
Add column (`name_upper`)	add_column
Rename column (`notes`)	rename_column
Move column (`city`)	move_column
Remove column (`notes`)	remove_column
Star row	star_row
Flag row	flag_row
Clustering (`fingerprint`)	compute_clusters
Clustering (`ngram-fingerprint`)	cluster_ngram
Clustering (`cologne-phonetic`)	cluster_cologne
Clustering (`daitch-mokotoff`)	cluster_daitch_mokotoff
Clustering (`beider-morse`)	cluster_beider_morse
Clustering (`metaphone3`)	cluster_metaphone3
Clustering (`kNN Levenshtein`)	cluster_knn_levenshtein
CSV Export	export_rows_csv
TSV Export	export_rows_tsv
HTML Export	export_rows_html
Template Export	export_rows_template
XLSX Export	export_rows_xlsx
ODS Export	export_rows_ods
SQL Export	export_rows_sql
Project Archive Export	export_project_archive
TSV

OR_ONLY_SIZES=""
OR_ONLY_METRICS=""
OR_START_FAILED=0
IO_ONLY_SIZES=""
IO_ONLY_METRICS=""
UI_ONLY_SIZES=""
UI_ONLY_METRICS=""
SRV_ONLY_SIZES=""
SRV_ONLY_METRICS=""
SRV_START_FAILED=0

if [ "$ONLY_FAILED" -eq 1 ]; then
    if [ ! -f "$OUT_FILE" ]; then
        echo "ERROR: --only-failed requires an existing report at $OUT_FILE" >&2
        exit 2
    fi
    PLAN_FILE="$TMP_DIR/only_failed_plan.sh"
    python3 - "$OUT_FILE" "$FEATURES_FILE" "$ONLY_1M" "$RUN_OR" "$RUN_IO" "$RUN_UI" "$WITH_SRV" <<'PY' >"$PLAN_FILE"
import shlex
import sys

out_path, features_path, only_1m_f, run_or_f, run_io_f, run_ui_f, with_srv_f = sys.argv[1:8]
only_1m = only_1m_f == "1"
enabled = {
    "or": run_or_f == "1",
    "io": run_io_f == "1",
    "ui": run_ui_f == "1",
    "srv": with_srv_f == "1",
}

label_to_key = {}
with open(features_path, encoding="utf-8") as f:
    for line in f:
        line = line.rstrip("\n")
        if line:
            lbl, key = line.split("\t", 1)
            label_to_key[lbl] = key

failed = {eng: [] for eng in ("or", "io", "ui", "srv")}
start_failed = {eng: False for eng in ("or", "io", "ui", "srv")}
unknown = []

with open(out_path, encoding="utf-8") as f:
    for line in f:
        if not line.startswith("| **"):
            continue
        parts = [p.strip() for p in line.strip().strip("|").split("|")]
        if len(parts) not in (5, 7):
            continue
        head = parts[0]
        if not (head.startswith("**") and head.endswith("**")):
            continue
        head = head[2:-2]
        cells = {
            "or": parts[1],
            "io": parts[2],
            "ui": parts[3],
            "srv": parts[5] if len(parts) == 7 else "—",
        }
        if head == "App Start":
            for eng, val in cells.items():
                if val == "FAILED":
                    start_failed[eng] = True
            continue
        if " — " not in head:
            continue
        lbl, ds_up = head.rsplit(" — ", 1)
        ds = ds_up.lower()
        if only_1m and ds != "1m":
            continue
        key = label_to_key.get(lbl)
        for eng, val in cells.items():
            if val == "FAILED":
                if key is None:
                    unknown.append(f"{eng}:{ds}:{lbl}")
                else:
                    failed[eng].append((ds, key))

if unknown:
    sys.stderr.write("WARN: ignoring unrecognized FAILED row(s): " + ", ".join(unknown) + "\n")

scale_order = {"10k": 0, "100k": 1, "1m": 2}
for eng in ("or", "io", "ui", "srv"):
    pairs = failed[eng]
    if eng in ("io", "ui") and start_failed[eng]:
        pairs.append(("10k", "wasm_mount"))
    # Deduplicate preserving order
    seen = set()
    uniq = []
    for p in pairs:
        if p not in seen:
            seen.add(p)
            uniq.append(p)
    sizes = sorted({ds for ds, _ in uniq}, key=lambda s: scale_order.get(s, 99))
    metrics = [f"{ds}:{k}" for ds, k in uniq]
    if eng == "srv" and start_failed[eng]:
        metrics.append("app_start")
    up = eng.upper()
    print(f"{up}_ONLY_SIZES={shlex.quote(','.join(sizes))}")
    print(f"{up}_ONLY_METRICS={shlex.quote(','.join(metrics))}")
    if eng in ("or", "srv"):
        print(f"{up}_START_FAILED={1 if start_failed[eng] else 0}")
    if enabled[eng]:
        if metrics or (eng == "or" and start_failed[eng]):
            desc = metrics + (["app_start"] if eng == "or" and start_failed[eng] else [])
            sys.stderr.write(f"  [--only-failed] {eng}: {', '.join(desc)}\n")
        else:
            sys.stderr.write(f"  [--only-failed] {eng}: no FAILED cells; skipping\n")
PY
    # shellcheck disable=SC1090
    source "$PLAN_FILE"

    ANY_TO_RUN=0
    if [ "$RUN_OR" -eq 1 ]; then
        if [ -z "$OR_ONLY_METRICS" ] && [ "$OR_START_FAILED" -eq 0 ]; then
            RUN_OR=0
        else
            ANY_TO_RUN=1
            if [ "$OR_START_FAILED" -eq 0 ]; then
                RESTART_OR=0
            fi
        fi
    fi
    if [ "$RUN_IO" -eq 1 ]; then
        if [ -z "$IO_ONLY_METRICS" ]; then
            RUN_IO=0
        else
            ANY_TO_RUN=1
        fi
    fi
    if [ "$RUN_UI" -eq 1 ]; then
        if [ -z "$UI_ONLY_METRICS" ]; then
            RUN_UI=0
        else
            ANY_TO_RUN=1
        fi
    fi
    if [ "$WITH_SRV" -eq 1 ]; then
        if [ -z "$SRV_ONLY_METRICS" ]; then
            WITH_SRV=0
        else
            ANY_TO_RUN=1
        fi
    fi
    if [ "$ANY_TO_RUN" -eq 0 ]; then
        echo "No FAILED cells found for enabled engine(s) in $OUT_FILE; nothing to re-run."
        exit 0
    fi
fi

if [ "$RUN_OR" -eq 1 ] || [ "$RUN_IO" -eq 1 ] || [ "$RUN_UI" -eq 1 ] || [ "$WITH_SRV" -eq 1 ]; then
    if [ ! -f scripts/data/customers_10k.csv ] || [ ! -f scripts/data/customers_100k.csv ] || [ ! -f scripts/data/customers_1m.csv ]; then
        echo "== Generating deterministic CSV datasets =="
        bash scripts/generate_datasets.sh
    fi

    if [ "$PROFILE" = "exhaustive" ]; then
        if [ ! -f scripts/data/customers_10k.tsv ] || [ ! -f scripts/data/customers_10k.json ] || [ ! -f scripts/data/customers_10k.xml ] || [ ! -f scripts/data/customers_10k.xlsx ] || [ ! -f scripts/data/customers_10k.ods ]; then
            echo "== Generating 10k multi-format fixtures for --exhaustive =="
            python3 scripts/generate_exhaustive_fixtures.py --csv scripts/data/customers_10k.csv
        fi
    fi
fi

RUN_RC=0
if [ "$RUN_OR" -eq 1 ]; then
    if [ -z "$OR_DIR" ] && [ -x "../OpenRefine/refine" ]; then
        OR_DIR="../OpenRefine"
    fi
    OR_PORT="$(python3 -c 'import sys, urllib.parse; u = urllib.parse.urlparse(sys.argv[1]); print(u.port or (443 if u.scheme == "https" else 80))' "$BASE_URL")"
    OR_ALREADY_UP=0
    if curl -sf "${BASE_URL%/}/command/core/get-version" >/dev/null 2>&1; then
        OR_ALREADY_UP=1
    fi
    NEED_START=0
    if [ "$OR_ALREADY_UP" -eq 0 ]; then
        NEED_START=1
    elif [ -z "$OR_START_MS" ] && [ "$RESTART_OR" -eq 1 ] && [ -n "$OR_DIR" ] && [ -x "$OR_DIR/refine" ]; then
        echo "== Stopping running OpenRefine at $BASE_URL to measure App Start =="
        if stop_existing_openrefine "${BASE_URL%/}" "$OR_PORT"; then
            NEED_START=1
        fi
    fi
    if [ "$NEED_START" -eq 1 ] && [ -n "$OR_DIR" ] && [ -x "$OR_DIR/refine" ]; then
        echo "== Starting OpenRefine from $OR_DIR on port $OR_PORT (timing App Start) =="
        or_t0=$(date +%s%N)
        "$OR_DIR/refine" -m 4096M -p "$OR_PORT" >"$TMP_DIR/openrefine.log" 2>&1 &
        OR_PID=$!
        for _ in $(seq 1 300); do
            if ! kill -0 "$OR_PID" 2>/dev/null; then
                echo "WARN: OpenRefine exited early; see $TMP_DIR/openrefine.log" >&2
                break
            fi
            if curl -sf --max-time 1 "${BASE_URL%/}/command/core/get-version" >/dev/null 2>&1; then
                or_t1=$(date +%s%N)
                OR_START_MS=$(awk -v a="$or_t0" -v b="$or_t1" 'BEGIN { printf "%.1f", (b - a) / 1000000.0 }')
                echo "  [OpenRefine] app_start: ${OR_START_MS} ms"
                break
            fi
            sleep 0.1
        done
    fi
    if [ "$ONLY_FAILED" -eq 1 ] && [ -z "$OR_ONLY_METRICS" ]; then
        echo "== OpenRefine App Start re-measured (no failed row metrics) =="
    elif curl -sf "${BASE_URL%/}/command/core/get-version" >/dev/null 2>&1; then
        echo "== Running OpenRefine (scripts/bench_or.sh --profile $PROFILE) =="
        OR_EXTRA=()
        if [ "$ONLY_FAILED" -eq 1 ]; then
            OR_EXTRA+=(--sizes "$OR_ONLY_SIZES" --only-metrics "$OR_ONLY_METRICS")
        elif [ "$ONLY_1M" -eq 1 ]; then
            OR_EXTRA+=(--sizes 1m)
        fi
        bash scripts/bench_or.sh --base-url "$BASE_URL" --reps "$REPS" --profile "$PROFILE" "${OR_EXTRA[@]}" | tee "$OR_OUT" || {
            RC=$?
            echo "WARN: bench_or.sh exited with status $RC; continuing to write report" >&2
            RUN_RC=$RC
        }
    else
        echo "WARN: OpenRefine not reachable at $BASE_URL; skipping bench_or.sh" >&2
    fi
fi

UI_EXTRA=()
if [ "$INCLUDE_1M" -eq 1 ]; then
    UI_EXTRA+=(--include-1m)
fi

if [ "$RUN_IO" -eq 1 ]; then
    IO_EXTRA=("${UI_EXTRA[@]}")
    if [ "$ONLY_FAILED" -eq 1 ]; then
        IO_EXTRA=(--scales "$IO_ONLY_SIZES" --only-metrics "$IO_ONLY_METRICS")
    fi
    echo "== Running REFINErs.io (scripts/bench_io.sh -> $IO_URL, --profile $PROFILE) =="
    REFINERS_IO_URL="$IO_URL" bash scripts/bench_io.sh --reps "$REPS" --profile "$PROFILE" "${IO_EXTRA[@]}" | tee "$IO_OUT" || {
        RC=$?
        echo "WARN: bench_io.sh exited with status $RC; continuing to write report" >&2
        RUN_RC=$RC
    }
fi

if [ "$RUN_UI" -eq 1 ]; then
    UI_RUN_EXTRA=("${UI_EXTRA[@]}")
    if [ "$ONLY_FAILED" -eq 1 ]; then
        UI_RUN_EXTRA=(--scales "$UI_ONLY_SIZES" --only-metrics "$UI_ONLY_METRICS")
    fi
    echo "== Running REFINErs.ui (scripts/bench_ui.sh --profile $PROFILE) =="
    bash scripts/bench_ui.sh --reps "$REPS" --profile "$PROFILE" "${UI_RUN_EXTRA[@]}" | tee "$UI_OUT" || {
        RC=$?
        echo "WARN: bench_ui.sh exited with status $RC; continuing to write report" >&2
        RUN_RC=$RC
    }
fi

if [ "$WITH_SRV" -eq 1 ]; then
    echo "== Running REFINErs srv (scripts/bench_srv.py --profile $PROFILE) =="
    SRV_ARGS=(--reps "$REPS" --profile "$PROFILE")
    if [ "$ONLY_FAILED" -eq 1 ]; then
        SRV_ARGS+=(--scales "$SRV_ONLY_SIZES" --only-metrics "$SRV_ONLY_METRICS")
    elif [ "$ONLY_1M" -eq 1 ]; then
        SRV_ARGS+=(--scales 1m)
    fi
    if [ -n "$SRV_BIN" ]; then
        SRV_ARGS+=(--bin "$SRV_BIN")
    fi
    python3 scripts/bench_srv.py "${SRV_ARGS[@]}" | tee "$SRV_OUT" || {
        RC=$?
        echo "WARN: bench_srv.py exited with status $RC; continuing to write report" >&2
        RUN_RC=$RC
    }
fi

python3 - "$OUT_FILE" "$PROFILE" "$SHA" "$IO_URL" "$IO_OUT" "$UI_OUT" "$OR_OUT" "${OR_START_MS:-}" "$WITH_SRV" "$SRV_OUT" "$FILL_MISSING" "$FEATURES_FILE" <<'PY'
import datetime
import os
import platform
import shutil
import statistics
import subprocess
import sys

out_path, profile, sha, io_url, io_path, ui_path, or_path, or_start_ms, with_srv_flag, srv_path, fill_missing_flag, features_path = sys.argv[1:13]
with_srv = with_srv_flag == "1"
fill_missing = fill_missing_flag == "1"

PROFILE_DESCRIPTIONS = {
    "common": "10 most common shared features across OpenRefine, REFINErs.io, and REFINErs.ui",
    "dev": "Strict top REFINErs 100K gaps vs OpenRefine from vm1/vm2 exhaustive bench (history_extract, history_apply, text_filter, mode_toggle, move_column, rename_column, flag_row, undo_transform, cluster_cologne, transform_if_blank, export_rows_csv)",
    "exhaustive": "All UI-reachable parallel features across OpenRefine, REFINErs.io, REFINErs.ui, and REFINErs srv",
}

ALL_FEATURES = []
with open(features_path, encoding="utf-8") as _ff:
    for _line in _ff:
        _line = _line.rstrip("\n")
        if _line:
            _lbl, _key = _line.split("\t", 1)
            ALL_FEATURES.append((_lbl, _key))


def cmd_out(cmd):
    try:
        return subprocess.check_output(cmd, stderr=subprocess.DEVNULL, text=True).strip()
    except Exception:
        return ""


def detect_hardware():
    cpu_model = platform.processor() or "unknown"
    cores = str(os.cpu_count() or "unknown")
    lscpu = cmd_out(["lscpu"])
    if lscpu:
        for line in lscpu.splitlines():
            if line.startswith("Model name:"):
                cpu_model = line.split(":", 1)[1].strip()
            elif line.startswith("CPU(s):"):
                cores = line.split(":", 1)[1].strip()
    mem_mib = "unknown"
    swap_mib = "0"
    free_out = cmd_out(["free", "-m"])
    if free_out:
        for line in free_out.splitlines():
            parts = line.split()
            if parts and parts[0].startswith("Mem:"):
                mem_mib = f"{int(parts[1]):,} MiB"
            elif parts and parts[0].startswith("Swap:"):
                swap_mib = f"{int(parts[1]):,} MiB"
    os_name = platform.platform()
    if os.path.isfile("/etc/os-release"):
        with open("/etc/os-release") as f:
            for line in f:
                if line.startswith("PRETTY_NAME="):
                    os_name = line.split("=", 1)[1].strip().strip('"')
                    break
    rustc_v = cmd_out(["rustc", "--version"]) or "unknown"
    try:
        java_v = subprocess.check_output(["java", "-version"], stderr=subprocess.STDOUT, text=True).splitlines()[0]
    except Exception:
        java_v = "not installed"
    chrome_v = "not found"
    for c in ("google-chrome", "chromium", "chromium-browser"):
        if shutil.which(c):
            chrome_v = cmd_out([c, "--version"]) or c
            break
    if chrome_v == "not found":
        pw_v = cmd_out([
            sys.executable, "-c",
            "from playwright.sync_api import sync_playwright\n"
            "with sync_playwright() as p:\n"
            "    b = p.chromium.launch(headless=True)\n"
            "    print('Playwright Chromium ' + b.version)\n"
            "    b.close()"
        ])
        if pw_v:
            chrome_v = pw_v
    return {
        "CPU": f"{cpu_model} ({cores} CPUs, {platform.machine()})",
        "Memory": f"{mem_mib} RAM + {swap_mib} swap",
        "OS": os_name,
        "Rust": f"`{rustc_v}` (commit `{sha}`)",
        "Java": f"`{java_v}`",
        "Browser": f"`{chrome_v}`",
        "REFINErs.io": f"`{io_url}`",
    }


def parse_ui_results(path):
    res = {}
    mounts = []
    if os.path.isfile(path):
        with open(path) as f:
            for line in f:
                if line.startswith("UI_RESULT|"):
                    _, ds, metric, ms = line.strip().split("|")
                    if ms in ("UNSUPPORTED", "FAILED"):
                        if metric != "wasm_mount":
                            res[(ds, metric)] = "—" if ms == "UNSUPPORTED" else "FAILED"
                        continue
                    val = float(ms.removesuffix(" ms").strip())
                    if metric == "wasm_mount":
                        mounts.append(val)
                    else:
                        res[(ds, metric)] = f"{val:,.1f} ms"
    mount_str = f"{statistics.median(mounts):,.1f} ms" if mounts else "—"
    return mount_str, res


def parse_or_results(path):
    res = {}
    if os.path.isfile(path):
        with open(path) as f:
            for line in f:
                if line.startswith("RESULT|"):
                    _, ds, metric, raw = line.strip().split("|")
                    if raw == "FAILED":
                        res[(ds, metric)] = "FAILED"
                    elif raw.endswith(" ms"):
                        res[(ds, metric)] = f"{float(raw.removesuffix(' ms').strip()):,.1f} ms"
                    else:
                        res[(ds, metric)] = f"{float(raw) * 1000.0:,.1f} ms"
    return res


def parse_srv_results(path):
    res = {}
    start_str = "—"
    if os.path.isfile(path):
        with open(path) as f:
            for line in f:
                if line.startswith("SRV_RESULT|"):
                    _, ds, metric, raw = line.strip().split("|")
                    if raw in ("UNSUPPORTED", "FAILED"):
                        if metric != "app_start":
                            res[(ds, metric)] = "—" if raw == "UNSUPPORTED" else "FAILED"
                        continue
                    val = float(raw.removesuffix(" ms").strip())
                    if metric == "app_start":
                        start_str = f"{val:,.1f} ms"
                    else:
                        res[(ds, metric)] = f"{val:,.1f} ms"
    return start_str, res


def parse_ms(cell):
    if not cell or cell in ("—", "FAILED", "UNSUPPORTED"):
        return None
    if cell.endswith(" ms"):
        try:
            return float(cell.removesuffix(" ms").replace(",", "").strip())
        except ValueError:
            return None
    return None


def fmt_speedup(or_cell, ui_cell):
    or_v = parse_ms(or_cell)
    ui_v = parse_ms(ui_cell)
    if or_v is None or ui_v is None or ui_v <= 0.0:
        return "—"
    return f"{or_v / ui_v:.2f}×"


def is_valid_cell(cell):
    return bool(cell) and cell not in ("—", "FAILED")


def load_existing_md(path):
    """Loads existing Markdown benchmark rows into (has_srv, app_start_map, data_map)."""
    if not os.path.isfile(path):
        return False, {}, {}
    has_srv = False
    app_start = {}
    data = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            if not line.startswith("| **"):
                continue
            parts = [p.strip() for p in line.strip().strip("|").split("|")]
            if len(parts) not in (5, 7):
                continue
            if len(parts) == 7:
                has_srv = True
            head = parts[0]
            if not (head.startswith("**") and head.endswith("**")):
                continue
            head = head[2:-2]
            if head == "App Start":
                app_start = {
                    "or": parts[1],
                    "io": parts[2],
                    "ui": parts[3],
                    "srv": parts[5] if len(parts) == 7 else "—",
                }
            elif " — " in head:
                lbl, ds_up = head.rsplit(" — ", 1)
                data[(ds_up.lower(), lbl)] = {
                    "or": parts[1],
                    "io": parts[2],
                    "ui": parts[3],
                    "srv": parts[5] if len(parts) == 7 else "—",
                }
    return has_srv, app_start, data


def pick_cell(existing, incoming):
    """Prefers existing valid value during --fill-missing; fills gaps with incoming."""
    if is_valid_cell(existing):
        return existing, False
    if is_valid_cell(incoming):
        return incoming, True
    if incoming == "FAILED" or existing == "FAILED":
        return "FAILED", False
    return "—", False


io_mount, io_res = parse_ui_results(io_path)
ui_mount, ui_res = parse_ui_results(ui_path)
or_res = parse_or_results(or_path)
srv_start_str, srv_res = parse_srv_results(srv_path) if with_srv else ("—", {})

or_start_str = f"{float(or_start_ms):,.1f} ms" if or_start_ms else "—"
existing_data = {}
filled_count = 0
if fill_missing:
    ex_has_srv, ex_start, existing_data = load_existing_md(out_path)
    if ex_has_srv:
        with_srv = True
    or_start_str, f1 = pick_cell(ex_start.get("or", "—"), or_start_str)
    io_mount, f2 = pick_cell(ex_start.get("io", "—"), io_mount)
    ui_mount, f3 = pick_cell(ex_start.get("ui", "—"), ui_mount)
    srv_start_str, f4 = pick_cell(ex_start.get("srv", "—"), srv_start_str)
    filled_count += sum((f1, f2, f3, f4))

hw = detect_hardware()
now_utc = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

lines = [
    f"# Benchmarks — `{profile}` (`{sha}`)",
    "",
    f"- **Profile:** `--{profile}` ({PROFILE_DESCRIPTIONS[profile]})",
    f"- **Generated:** `{now_utc}` — all timings in **milliseconds (ms)**.",
    "",
    "## Hardware & Environment",
    "",
    "| Component | Specification |",
    "|---|---|",
]
for k, v in hw.items():
    lines.append(f"| **{k}** | {v} |")

if with_srv:
    lines += [
        "",
        "---",
        "",
        "## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local) vs REFINErs srv (local)",
        "",
        "*`Speedup` = `OpenRefine / REFINErs.ui`; `Speedup (OR/srv)` = `OpenRefine / REFINErs srv` (`> 1.00×` = faster than OpenRefine).*",
        "",
        "| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup | REFINErs srv | Speedup (OR/srv) |",
        "|---|---:|---:|---:|---:|---:|---:|",
        f"| **App Start** | {or_start_str} | {io_mount} | {ui_mount} | {fmt_speedup(or_start_str, ui_mount)} | {srv_start_str} | {fmt_speedup(or_start_str, srv_start_str)} |",
    ]
else:
    lines += [
        "",
        "---",
        "",
        "## Parallel Feature Comparison: OpenRefine vs REFINErs.io (`github.io`) vs REFINErs.ui (local)",
        "",
        "*`Speedup` = `OpenRefine / REFINErs.ui` (`> 1.00×` = REFINErs.ui faster than OpenRefine; pass `--with-srv` to include `REFINErs srv`).*",
        "",
        "| Feature / Scale | OpenRefine | REFINErs.io | REFINErs.ui | Speedup |",
        "|---|---:|---:|---:|---:|",
        f"| **App Start** | {or_start_str} | {io_mount} | {ui_mount} | {fmt_speedup(or_start_str, ui_mount)} |",
    ]

for label, key in ALL_FEATURES:
    for ds in ("10k", "100k", "1m"):
        or_v = or_res.get((ds, key), "—")
        io_v = io_res.get((ds, key), "—")
        ui_v = ui_res.get((ds, key), "—")
        srv_v = srv_res.get((ds, key), "—") if with_srv else "—"
        if fill_missing:
            ex = existing_data.get((ds, label), {})
            or_v, f1 = pick_cell(ex.get("or", "—"), or_v)
            io_v, f2 = pick_cell(ex.get("io", "—"), io_v)
            ui_v, f3 = pick_cell(ex.get("ui", "—"), ui_v)
            srv_v, f4 = pick_cell(ex.get("srv", "—"), srv_v)
            filled_count += sum((f1, f2, f3, f4))
        if (
            (or_v != "—" and or_v != "FAILED")
            or (io_v != "—")
            or (ui_v != "—")
            or (or_v == "FAILED")
            or (with_srv and srv_v != "—")
        ):
            sp = fmt_speedup(or_v, ui_v)
            if with_srv:
                sp_srv = fmt_speedup(or_v, srv_v)
                lines.append(
                    f"| **{label} — {ds.upper()}** | {or_v} | {io_v} | {ui_v} | {sp} | {srv_v} | {sp_srv} |"
                )
            else:
                lines.append(f"| **{label} — {ds.upper()}** | {or_v} | {io_v} | {ui_v} | {sp} |")

report = "\n".join(lines) + "\n"
with open(out_path, "w") as f:
    f.write(report)
if fill_missing:
    print(f"\nwrote {out_path} (--fill-missing: filled {filled_count} gap cell(s))\n")
else:
    print(f"\nwrote {out_path}\n")
print(report)
PY

exit "$RUN_RC"
