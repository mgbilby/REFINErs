#!/usr/bin/env bash
# openrefine_driver.sh — times a locally running OpenRefine 3.10.x
# headlessly, purely via curl against its HTTP API.
#
# Usage:
#   bash scripts/openrefine_driver.sh [--base-url URL] [--data-dir DIR]
#                                     [--keep-projects] [--sizes 10k,100k,1m]
#                                     [--reps N]
#
# Defaults: --base-url http://127.0.0.1:3333 --data-dir scripts/data
#           (relative to the repository root) --sizes 10k,100k,1m --reps 3
#
# For each dataset CSV (customers_<size>.csv in the data dir) the driver
# reports the MEDIAN of --reps timed runs per measurement:
#   1. project creation from the CSV                   [create_project]
#   2. text transform value.trim().toLowercase()
#      on the `name` column                            [transform_trim_lower]
#   3. text transform if(isBlank(value), "x", value)
#      on the `name` column                            [transform_if_blank]
#   4. text transform cells["city"].value
#      on the `name` column                            [transform_cells_city]
#   5. text transform value (changes no cells)
#      on the `name` column — the fixed-cost floor     [transform_noop]
#   6. expression preview call                         [preview_expression]
#   7. full CSV export of all rows                     [export_rows_csv]
#
# Every transform targets the `name` column, matching
# crates/bench/benches/grel_bench.rs, which evaluates all three of its
# expressions in that column's context.
#
# Measurement validity:
#   * Every transform runs on a FRESH project. Applying one transform twice to
#     the same project is not the same work: the second run changes no cells.
#   * transform_noop exists because a transform's cost has two parts — a fixed
#     dispatch/evaluation cost paid by every run (the expression is evaluated
#     on every row whether or not the result differs) plus a write cost
#     proportional to the cells that actually change. value.trim().toLowercase()
#     rewrites only the padded/uppercase minority of rows, so its total grows
#     slowly with row count; subtracting transform_noop isolates the write cost.
#   * apply-operations completes synchronously in 3.10.1 for these operations
#     and answers {"code":"ok"}. A {"code":"pending"} answer is polled through
#     get-processes until the project's process list is empty.
#   * Timings include HTTP request handling and JSON parsing on both ends; they
#     are not controlled equivalents of a native library call.
#
# Output: machine-readable lines on STDOUT, one per measurement:
#   RESULT|<dataset>|<metric>|<seconds>
# Progress and diagnostics go to STDERR. Exit status is non-zero if OpenRefine
# is not reachable or any step fails.
#
# The endpoint and payload shapes below were verified against a live OpenRefine
# 3.10.1 instance (Temurin 21 JRE) as well as the 3.10.1 source.
#
# Requires: bash, curl, awk, GNU date (for %N). No python, no node, no jq.

set -euo pipefail

BASE_URL="http://127.0.0.1:3333"
DATA_DIR=""
KEEP_PROJECTS=0
SIZES="10k,100k,1m"
REPS=3

usage() {
    awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0" >&2
    exit 2
}

while [ $# -gt 0 ]; do
    case "$1" in
        --base-url)      BASE_URL="${2:?--base-url needs a value}"; shift 2 ;;
        --data-dir)      DATA_DIR="${2:?--data-dir needs a value}"; shift 2 ;;
        --keep-projects) KEEP_PROJECTS=1; shift ;;
        --sizes)         SIZES="${2:?--sizes needs a value}"; shift 2 ;;
        --reps)          REPS="${2:?--reps needs a value}"; shift 2 ;;
        -h|--help)       usage ;;
        *)               echo "unknown argument: $1" >&2; usage ;;
    esac
done

case "$REPS" in
    ''|*[!0-9]*) echo "--reps needs a positive integer, got '$REPS'" >&2; exit 2 ;;
esac
if [ "$REPS" -lt 1 ]; then
    echo "--reps needs a positive integer, got '$REPS'" >&2
    exit 2
fi

# Resolve the data dir relative to the repository root (parent of scripts/).
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
if [ -z "$DATA_DIR" ]; then
    DATA_DIR="$REPO_ROOT/scripts/data"
elif [[ "$DATA_DIR" != /* ]]; then
    DATA_DIR="$REPO_ROOT/$DATA_DIR"
fi
BASE_URL="${BASE_URL%/}"

log() { printf '%s\n' "$*" >&2; }

# --- timing and statistics -------------------------------------------------

now() { date +%s.%N; }

elapsed() { # elapsed <start> <end> -> seconds with 3 decimals
    awk -v a="$1" -v b="$2" 'BEGIN { printf "%.3f", b - a }'
}

median() { # median <value>... -> median, 3 decimals; mean of middle pair if even
    if [ "$#" -eq 0 ]; then
        return 1
    fi
    printf '%s\n' "$@" | sort -n | awk '
        { v[NR] = $1 }
        END {
            if (NR % 2 == 1) {
                printf "%.3f", v[(NR + 1) / 2]
            } else {
                printf "%.3f", (v[NR / 2] + v[NR / 2 + 1]) / 2
            }
        }'
}

result() { # result <dataset> <metric> <seconds>
    printf 'RESULT|%s|%s|%s\n' "$1" "$2" "$3"
}

# --- OpenRefine API helpers ------------------------------------------------

# Fail fast with a clear error if OpenRefine is not running.
check_running() {
    if ! curl -sf -o /dev/null --max-time 5 "$BASE_URL/command/core/get-version"; then
        log "ERROR: OpenRefine does not appear to be running at $BASE_URL"
        log "Start OpenRefine 3.10.x locally (e.g. run ./refine from the OpenRefine"
        log "distribution directory) and re-run, or pass --base-url <url>."
        exit 1
    fi
}

# CSRF token. Verified live against 3.10.1: GET /command/core/get-csrf-token
# responds {"token":"<32 hex chars>"} (GetCSRFTokenCommand), and every
# state-changing POST validates a request parameter named `csrf_token`
# (Command.hasValidCSRFToken / hasValidCSRFTokenAsGET). For the multipart
# create-project upload the token MUST travel in the query string
# (hasValidCSRFTokenAsGET does not read the multipart body); the query string
# works for the other POSTs too, so this script always puts it there.
get_csrf_token() {
    local resp token
    resp=$(curl -sf --max-time 10 "$BASE_URL/command/core/get-csrf-token") \
        || { log "ERROR: failed to obtain CSRF token from $BASE_URL"; exit 1; }
    token=$(printf '%s' "$resp" | sed -n 's/.*"token" *: *"\([^"]*\)".*/\1/p')
    if [ -z "$token" ]; then
        log "ERROR: could not parse CSRF token from response: $resp"
        exit 1
    fi
    printf '%s' "$token"
}

# Poll until the project has no pending or running processes.
# Verified live against 3.10.1: GET /command/core/get-processes?project=<id>
# answers {"processes":[]} while the project is idle, and a non-empty
# "processes" array while work is queued or running. An unparsable body is
# treated as an error rather than as "idle", so a future shape change cannot
# silently truncate a timing.
wait_for_processes() { # wait_for_processes <project-id>
    local pid="$1" i body
    for i in $(seq 1 600); do
        if ! body=$(curl -sf --max-time 10 "$BASE_URL/command/core/get-processes?project=$pid"); then
            log "ERROR: get-processes poll failed for project $pid (curl error)"
            return 1
        fi
        case "$body" in
            *'"processes":[]'*) return 0 ;;
            *'"processes":['*) : ;; # still working
            *) log "ERROR: unexpected get-processes response for project $pid: $body"
               return 1 ;;
        esac
        sleep 1
    done
    log "WARNING: project $pid still has pending processes after 600s"
    return 1
}

# apply_operations <project-id> <operations-json> -> prints the response body
apply_operations() {
    local pid="$1" ops="$2"
    curl -sf --max-time 600 \
        -X POST "$BASE_URL/command/core/apply-operations?project=$pid&csrf_token=$CSRF_TOKEN" \
        --data-urlencode "operations=$ops"
}

# await_operations <project-id> <response-body> <label>
# Verified live against 3.10.1: a completed apply-operations answers
# {"historyEntries":[...],"code":"ok"}; a queued one answers {"code":"pending"}.
await_operations() {
    local pid="$1" resp="$2" label="$3"
    case "$resp" in
        *'"code":"ok"'*)      return 0 ;;
        *'"code":"pending"'*) wait_for_processes "$pid" ;;
        *) log "ERROR: apply-operations failed for $label: $resp"
           return 1 ;;
    esac
}

# cells_changed <response-body> -> the "on N cells" count of the new history
# entry ("0" when the operation changed nothing, "?" if absent).
cells_changed() {
    local n
    n=$(printf '%s' "$1" | grep -o 'on [0-9,]* cells' | head -n1 | tr -cd '0-9' || true)
    if [ -z "$n" ]; then
        n="?"
    fi
    printf '%s' "$n"
}

delete_project() { # delete_project <project-id>
    curl -sf --max-time 60 -o /dev/null \
        -X POST "$BASE_URL/command/core/delete-project?project=$1&csrf_token=$CSRF_TOKEN" \
        || log "WARNING: failed to delete project $1"
}

# wait_for_models <project-id> — bounded safety net, outside all timings.
wait_for_models() {
    local pid="$1" i
    for i in $(seq 1 30); do
        if curl -sf --max-time 10 "$BASE_URL/command/core/get-models?project=$pid" 2>/dev/null \
            | grep -q '"columnModel"'; then
            return 0
        fi
        sleep 1
    done
    log "ERROR: project $pid models not available after 30s"
    return 1
}

# create_project_timed <csv> <label> -> sets PROJECT_ID and CREATE_SECS
# Verified live against 3.10.1 (CreateProjectCommand): POST multipart to
# /command/core/create-project-from-upload with fields project-file,
# project-name, format and options; the response is a 302 whose Location header
# carries ?project=<id>.
create_project_timed() {
    local csv="$1" label="$2" hdr body t0 t1 pid
    hdr=$(mktemp)
    body=$(mktemp)
    t0=$(now)
    if ! curl -sS --max-time 600 -D "$hdr" -o "$body" \
        -X POST "$BASE_URL/command/core/create-project-from-upload?csrf_token=$CSRF_TOKEN" \
        -F "project-file=@${csv};type=text/csv" \
        -F "project-name=bench-${label}-$$-${RANDOM}" \
        -F "format=text/line-based/*sv" \
        -F 'options={"separator":",","guessCellValueType":true}'; then
        log "ERROR: create-project-from-upload failed for $label"
        log "response body: $(head -c 500 "$body")"
        rm -f "$hdr" "$body"
        return 1
    fi
    t1=$(now)
    CREATE_SECS=$(elapsed "$t0" "$t1")
    pid=$(tr -d '\r' < "$hdr" | sed -n 's/^[Ll]ocation:.*[?&]project=\([0-9][0-9]*\).*/\1/p' | head -n1)
    rm -f "$hdr" "$body"
    if [ -z "$pid" ]; then
        log "ERROR: could not parse the project id from the create-project headers for $label"
        return 1
    fi
    PROJECT_ID="$pid"
    wait_for_models "$PROJECT_ID" || return 1
}

# apply_timed <project-id> <operations-json> <label>
#   -> sets APPLY_SECS (request until confirmed completion) and APPLY_CELLS
apply_timed() {
    local pid="$1" ops="$2" label="$3" resp t0 t1
    t0=$(now)
    resp=$(apply_operations "$pid" "$ops") \
        || { log "ERROR: apply-operations request failed for $label"; return 1; }
    await_operations "$pid" "$resp" "$label" || return 1
    t1=$(now)
    APPLY_SECS=$(elapsed "$t0" "$t1")
    APPLY_CELLS=$(cells_changed "$resp")
}

# run_transform_metric <csv> <label> <metric> <operations-json> <reps>
# A fresh project per repetition (see the header), median time, then delete.
run_transform_metric() {
    local csv="$1" label="$2" metric="$3" ops="$4" reps="$5"
    local -a times=()
    local i cells=""
    for i in $(seq 1 "$reps"); do
        create_project_timed "$csv" "$label" || return 1
        if ! apply_timed "$PROJECT_ID" "$ops" "$metric"; then
            delete_project "$PROJECT_ID"
            return 1
        fi
        times+=("$APPLY_SECS")
        cells="$APPLY_CELLS"
        delete_project "$PROJECT_ID"
    done
    result "$label" "$metric" "$(median "${times[@]}")"
    log "   $metric: median of $reps run(s); last run changed $cells cell(s)"
}

# --- per-dataset driver ----------------------------------------------------

run_dataset() { # run_dataset <csv-file> <label>
    local csv="$1" label="$2"
    local -a create_times=() preview_times=() export_times=()
    local pid_first="" i t0 t1

    # Operation payloads. op id "core/text-transform" with
    # columnName/expression/onError/repeat/repeatCount/engineConfig is the
    # standard TextTransformOperation payload; apply-operations parses a bare
    # JSON array as a Recipe (verified live against 3.10.1).
    local ops_trim='[{"op":"core/text-transform","description":"bench: trim+lowercase name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:value.trim().toLowercase()","onError":"keep-original","repeat":false,"repeatCount":10}]'
    # if_blank and cells_city target `name` to match
    # crates/bench/benches/grel_bench.rs, which evaluates every expression in
    # the context of the name column. Running if_blank on `score` (the earlier
    # choice) changed no cells at all — blank scores are the string "N/A" — so
    # it measured evaluation only and was not comparable to the REFINErs case.
    local ops_blank='[{"op":"core/text-transform","description":"bench: if-isBlank on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:if(isBlank(value), \"x\", value)","onError":"keep-original","repeat":false,"repeatCount":10}]'
    # REFINErs' `cells["city"]` scope returns the neighbouring cell's value; the
    # equivalent OpenRefine expression is cells["city"].value.
    local ops_cells_city='[{"op":"core/text-transform","description":"bench: cells-city on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:cells[\"city\"].value","onError":"keep-original","repeat":false,"repeatCount":10}]'
    local ops_noop='[{"op":"core/text-transform","description":"bench: no-op floor on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:value","onError":"keep-original","repeat":false,"repeatCount":10}]'

    log "=== dataset: $label ($csv) ==="

    # 1. Project creation. The first project is kept for the preview and export
    #    measurements; the remaining samples are deleted right away.
    for i in $(seq 1 "$REPS"); do
        create_project_timed "$csv" "$label" || return 1
        create_times+=("$CREATE_SECS")
        if [ -z "$pid_first" ]; then
            pid_first="$PROJECT_ID"
        else
            delete_project "$PROJECT_ID"
        fi
    done
    result "$label" create_project "$(median "${create_times[@]}")"
    log "project id: $pid_first"

    # 2. Transforms, each on its own fresh project per repetition.
    run_transform_metric "$csv" "$label" transform_trim_lower "$ops_trim" "$REPS" || return 1
    run_transform_metric "$csv" "$label" transform_if_blank "$ops_blank" "$REPS" || return 1
    run_transform_metric "$csv" "$label" transform_cells_city "$ops_cells_city" "$REPS" || return 1
    run_transform_metric "$csv" "$label" transform_noop "$ops_noop" "$REPS" || return 1

    # 3. Expression preview. The API evaluates the expression on a few rows, so
    #    this measures per-evaluation overhead, not a full-column transform.
    local preview_failed=0
    for i in $(seq 1 "$REPS"); do
        t0=$(now)
        if ! curl -sf --max-time 60 -o /dev/null \
            -X POST "$BASE_URL/command/core/preview-expression?project=$pid_first&csrf_token=$CSRF_TOKEN" \
            --data-urlencode "cellIndex=1" \
            --data-urlencode "rowIndices=[0,1,2]" \
            --data-urlencode "expression=grel:value.trim().toLowercase()" \
            --data-urlencode "repeat=false" \
            --data-urlencode "repeatCount=10"; then
            preview_failed=1
            break
        fi
        t1=$(now)
        preview_times+=("$(elapsed "$t0" "$t1")")
    done
    if [ "$preview_failed" -eq 1 ] || [ "${#preview_times[@]}" -eq 0 ]; then
        log "WARNING: preview-expression failed for $label (continuing)"
        result "$label" preview_expression "FAILED"
    else
        result "$label" preview_expression "$(median "${preview_times[@]}")"
    fi

    # 4. Export all rows as CSV (response body downloaded and discarded).
    #    Verified live against 3.10.1 (ExportRowsCommand): POST
    #    /command/core/export-rows/<filename> with parameters project, format,
    #    engine (EngineConfig JSON) and csrf_token; the path-info segment supplies
    #    the download filename.
    local export_failed=0
    for i in $(seq 1 "$REPS"); do
        t0=$(now)
        if ! curl -sf --max-time 600 -o /dev/null \
            -X POST "$BASE_URL/command/core/export-rows/bench_export.csv?project=$pid_first&format=csv&csrf_token=$CSRF_TOKEN" \
            --data-urlencode 'engine={"facets":[],"mode":"row-based"}'; then
            export_failed=1
            break
        fi
        t1=$(now)
        export_times+=("$(elapsed "$t0" "$t1")")
    done
    if [ "$export_failed" -eq 1 ] || [ "${#export_times[@]}" -eq 0 ]; then
        log "WARNING: export-rows failed for $label (continuing)"
        result "$label" export_rows_csv "FAILED"
    else
        result "$label" export_rows_csv "$(median "${export_times[@]}")"
    fi

    # 5. Delete the kept project unless asked to keep it. Per-repetition
    #    transform projects are always deleted.
    if [ "$KEEP_PROJECTS" -eq 0 ]; then
        delete_project "$pid_first"
    else
        log "keeping project $pid_first (--keep-projects)"
    fi
}

# --- main -------------------------------------------------------------------

check_running
CSRF_TOKEN=$(get_csrf_token)
log "OpenRefine reachable at $BASE_URL (CSRF token acquired); $REPS run(s) per metric"

IFS=',' read -ra SIZE_LIST <<< "$SIZES"
status=0
for size in "${SIZE_LIST[@]}"; do
    csv="$DATA_DIR/customers_${size}.csv"
    if [ ! -f "$csv" ]; then
        log "WARNING: dataset $csv not found (run scripts/generate_datasets.sh first); skipping"
        status=1
        continue
    fi
    run_dataset "$csv" "$size" || status=1
done

exit "$status"
