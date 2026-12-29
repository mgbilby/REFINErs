#!/usr/bin/env bash
# bench_or.sh — times a locally running OpenRefine 3.10.x
# headlessly, purely via curl against its HTTP API.
#
# Usage:
#   bash scripts/bench_or.sh [--base-url URL] [--data-dir DIR]
#                            [--keep-projects] [--sizes 10k,100k,1m]
#                            [--only-metrics m1,size:m2,...]
#                            [--reps N] [--profile common|dev|exhaustive]
#                            [--common | --dev | --exhaustive]
#
# Defaults: --base-url http://127.0.0.1:3333 --data-dir scripts/data
#           --sizes 10k,100k,1m (or 10k,100k for --profile dev) --reps 1
#           --profile common
#
# Profiles:
#   common      10 most common shared features (default)
#   dev         REFINErs bottleneck targets across 10k & 100k
#   exhaustive  all UI-reachable parallel features (includes 10k multi-format)
#
# Output: machine-readable lines on STDOUT, one per measurement:
#   RESULT|<dataset>|<metric>|<ms> ms
# Progress and diagnostics go to STDERR. Exit status is non-zero if OpenRefine
# is not reachable or any step fails.
#
# Requires: bash, curl, awk, GNU date (for %N).

set -euo pipefail

BASE_URL="http://127.0.0.1:3333"
DATA_DIR=""
KEEP_PROJECTS=0
SIZES="10k,100k,1m"
SIZES_EXPLICIT=0
ONLY_METRICS_RAW=""
CURRENT_SIZE=""
REPS=1
PROFILE="common"

usage() {
    awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0" >&2
    exit 2
}

while [ $# -gt 0 ]; do
    case "$1" in
        --base-url)      BASE_URL="${2:?--base-url needs a value}"; shift 2 ;;
        --data-dir)      DATA_DIR="${2:?--data-dir needs a value}"; shift 2 ;;
        --keep-projects) KEEP_PROJECTS=1; shift ;;
        --sizes)         SIZES="${2:?--sizes needs a value}"; SIZES_EXPLICIT=1; shift 2 ;;
        --only-metrics)  ONLY_METRICS_RAW="${2:?--only-metrics needs a value}"; shift 2 ;;
        --reps)          REPS="${2:?--reps needs a value}"; shift 2 ;;
        --profile)       PROFILE="${2:?--profile needs a value}"; shift 2 ;;
        --common)        PROFILE="common"; shift ;;
        --dev)           PROFILE="dev"; shift ;;
        --exhaustive)    PROFILE="exhaustive"; shift ;;
        -h|--help)       usage ;;
        *)               echo "unknown argument: $1" >&2; usage ;;
    esac
done

case "$PROFILE" in
    common|dev|exhaustive) ;;
    *) echo "--profile must be common, dev, or exhaustive, got '$PROFILE'" >&2; exit 2 ;;
esac

if [ "$PROFILE" = "dev" ] && [ "$SIZES_EXPLICIT" -eq 0 ]; then
    SIZES="10k,100k"
fi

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

to_ms() { # to_ms <seconds> -> milliseconds with 1 decimal
    awk -v s="$1" 'BEGIN { printf "%.1f", s * 1000.0 }'
}

result() { # result <dataset> <metric> <seconds|FAILED>
    if [ "$3" = "FAILED" ]; then
        printf 'RESULT|%s|%s|FAILED\n' "$1" "$2"
    else
        printf 'RESULT|%s|%s|%s ms\n' "$1" "$2" "$(to_ms "$3")"
    fi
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

want_metric() {
    local m="$1"
    if [ -n "$ONLY_METRICS_RAW" ]; then
        local token sc_lower
        sc_lower="$(printf '%s' "$CURRENT_SIZE" | tr '[:upper:]' '[:lower:]')"
        local -a specs=()
        IFS=',' read -ra specs <<< "$ONLY_METRICS_RAW"
        for token in "${specs[@]}"; do
            token="${token#"${token%%[![:space:]]*}"}"
            token="${token%"${token##*[![:space:]]}"}"
            [ -z "$token" ] && continue
            if [[ "$token" == *:* ]]; then
                local sc="${token%%:*}" mk="${token#*:}"
                sc="$(printf '%s' "$sc" | tr '[:upper:]' '[:lower:]')"
                if [ "$sc" = "$sc_lower" ] && [ "$mk" = "$m" ]; then
                    return 0
                fi
            elif [ "$token" = "$m" ]; then
                return 0
            fi
        done
        return 1
    fi
    case "$PROFILE" in
        common)
            case "$m" in
                create_project|preview_expression|transform_trim_lower|undo_transform|redo_transform|text_facet|sort_asc|compute_clusters|export_rows_csv) return 0 ;;
                *) return 1 ;;
            esac
            ;;
        dev)
            case "$m" in
                create_project|history_extract|history_apply|text_filter|mode_toggle|move_column|rename_column|flag_row|undo_transform|cluster_cologne|transform_if_blank|export_rows_csv) return 0 ;;
                *) return 1 ;;
            esac
            ;;
        exhaustive)
            return 0
            ;;
    esac
}

needs_pid_first() {
    local m
    for m in \
        create_project preview_expression undo_transform redo_transform \
        history_extract text_facet numeric_facet text_filter blank_facet \
        duplicates_facet history_revert_to sort_asc multi_key_sort \
        mode_toggle star_row flag_row compute_clusters cluster_ngram \
        cluster_cologne cluster_daitch_mokotoff cluster_beider_morse \
        cluster_metaphone3 cluster_knn_levenshtein export_rows_csv \
        export_rows_tsv export_rows_html export_rows_xlsx export_rows_ods \
        export_rows_sql export_rows_template export_project_archive \
        import_project_archive; do
        if want_metric "$m"; then
            return 0
        fi
    done
    return 1
}

# create_upload_timed <file> <mime> <format> <options-json> <label> -> sets PROJECT_ID and CREATE_SECS
create_upload_timed() {
    local file="$1" mime="$2" fmt="$3" opts="$4" label="$5" hdr body t0 t1 pid
    hdr=$(mktemp)
    body=$(mktemp)
    t0=$(now)
    if ! curl -sS --max-time 600 -D "$hdr" -o "$body" \
        -X POST "$BASE_URL/command/core/create-project-from-upload?csrf_token=$CSRF_TOKEN" \
        -F "project-file=@${file};type=${mime}" \
        -F "project-name=bench-${label}-$$-${RANDOM}" \
        -F "format=${fmt}" \
        -F "options=${opts}"; then
        log "ERROR: create-project-from-upload ($fmt) failed for $label"
        log "response body: $(head -c 500 "$body")"
        rm -f "$hdr" "$body"
        return 1
    fi
    t1=$(now)
    CREATE_SECS=$(elapsed "$t0" "$t1")
    pid=$(tr -d '\r' < "$hdr" | sed -n 's/^[Ll]ocation:.*[?&]project=\([0-9][0-9]*\).*/\1/p' | head -n1)
    rm -f "$hdr" "$body"
    if [ -z "$pid" ]; then
        log "ERROR: could not parse project id from create-project headers ($fmt) for $label"
        return 1
    fi
    PROJECT_ID="$pid"
    wait_for_models "$PROJECT_ID" || return 1
}

create_project_timed() {
    create_upload_timed "$1" "text/csv" "text/line-based/*sv" '{"separator":",","guessCellValueType":true}' "$2"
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
# A fresh project per repetition, median time, then delete.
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
    local med
    med=$(median "${times[@]}")
    result "$label" "$metric" "$med"
    log "   $metric ($label): $(to_ms "$med") ms (median of $reps run(s); last run changed $cells cell(s))"
}

run_import_format_metric() {
    local file="$1" mime="$2" fmt="$3" opts="$4" label="$5" metric="$6" reps="$7"
    local -a times=()
    local i
    for i in $(seq 1 "$reps"); do
        if ! create_upload_timed "$file" "$mime" "$fmt" "$opts" "${label}-${metric}"; then
            log "WARNING: $metric failed for $label (continuing)"
            result "$label" "$metric" "FAILED"
            return 0
        fi
        times+=("$CREATE_SECS")
        delete_project "$PROJECT_ID"
    done
    local med
    med=$(median "${times[@]}")
    result "$label" "$metric" "$med"
    log "   $metric ($label): $(to_ms "$med") ms"
}

run_cluster_metric() {
    local pid="$1" label="$2" metric="$3" clusterer_json="$4"
    local failed=0 i t0 t1
    local -a times=()
    for i in $(seq 1 "$REPS"); do
        t0=$(now)
        if ! curl -sf --max-time "${OR_CLUSTER_MAX_TIME:-120}" -o /dev/null \
            -X POST "$BASE_URL/command/core/compute-clusters?project=$pid&csrf_token=$CSRF_TOKEN" \
            --data-urlencode "clusterer=$clusterer_json"; then
            failed=1
            break
        fi
        t1=$(now)
        times+=("$(elapsed "$t0" "$t1")")
    done
    if [ "$failed" -eq 1 ] || [ "${#times[@]}" -eq 0 ]; then
        log "WARNING: $metric failed for $label (continuing)"
        result "$label" "$metric" "FAILED"
    else
        local med
        med=$(median "${times[@]}")
        result "$label" "$metric" "$med"
        log "   $metric ($label): $(to_ms "$med") ms"
    fi
}

# --- per-dataset driver ----------------------------------------------------

run_dataset() { # run_dataset <csv-file> <label>
    local csv="$1" label="$2"
    CURRENT_SIZE="$label"
    local -a create_times=() preview_times=()
    local pid_first="" i t0 t1 med

    local ops_trim='[{"op":"core/text-transform","description":"bench: trim+lowercase name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:value.trim().toLowercase()","onError":"keep-original","repeat":false,"repeatCount":10}]'
    local ops_blank='[{"op":"core/text-transform","description":"bench: if-isBlank on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:if(isBlank(value), \"x\", value)","onError":"keep-original","repeat":false,"repeatCount":10}]'
    local ops_if_lazy='[{"op":"core/text-transform","description":"bench: lazy if short-circuit on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:if(value == \"___never___\", value.substring(99), value)","onError":"keep-original","repeat":false,"repeatCount":10}]'
    local ops_cells_city='[{"op":"core/text-transform","description":"bench: cells-city on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:cells[\"city\"].value","onError":"keep-original","repeat":false,"repeatCount":10}]'
    local ops_noop='[{"op":"core/text-transform","description":"bench: no-op floor on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:value","onError":"keep-original","repeat":false,"repeatCount":10}]'
    local ops_add_col='[{"op":"core/column-addition","description":"bench: add_col upper name","engineConfig":{"mode":"row-based","facets":[]},"baseColumnName":"name","expression":"grel:value.toUppercase()","onError":"keep-original","newColumnName":"name_upper","columnInsertIndex":2}]'
    local ops_rename_col='[{"op":"core/column-rename","description":"bench: rename notes","oldColumnName":"notes","newColumnName":"notes_renamed"}]'
    local ops_move_col='[{"op":"core/column-move","description":"bench: move city","columnName":"city","index":1}]'
    local ops_remove_col='[{"op":"core/column-removal","description":"bench: remove notes","columnName":"notes"}]'
    local ops_recipe='[{"op":"core/text-transform","description":"bench: trim+lowercase name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:value.trim().toLowercase()","onError":"keep-original","repeat":false,"repeatCount":10},{"op":"core/text-transform","description":"bench: if-isBlank on name","engineConfig":{"mode":"row-based","facets":[]},"columnName":"name","expression":"grel:if(isBlank(value), \"x\", value)","onError":"keep-original","repeat":false,"repeatCount":10}]'

    log "=== dataset: $label ($csv) [profile=$PROFILE] ==="

    # 1. CSV Import / Project creation. The first project is kept for read/export measurements.
    if needs_pid_first; then
        local create_reps="$REPS"
        if ! want_metric create_project; then
            create_reps=1
        fi
        for i in $(seq 1 "$create_reps"); do
            create_project_timed "$csv" "$label" || return 1
            create_times+=("$CREATE_SECS")
            if [ -z "$pid_first" ]; then
                pid_first="$PROJECT_ID"
            else
                delete_project "$PROJECT_ID"
            fi
        done
        if want_metric create_project; then
            med=$(median "${create_times[@]}")
            result "$label" create_project "$med"
            log "   create_project ($label): $(to_ms "$med") ms (project id: $pid_first)"
        else
            log "   (setup project id for $label: $pid_first)"
        fi
    fi

    # 1b. Exhaustive 10k multi-format imports.
    if [ "$PROFILE" = "exhaustive" ] && [ "$label" = "10k" ]; then
        if want_metric import_tsv && [ -f "$DATA_DIR/customers_10k.tsv" ]; then
            run_import_format_metric "$DATA_DIR/customers_10k.tsv" "text/tab-separated-values" "text/line-based/*sv" '{"separator":"\t","guessCellValueType":true}' "$label" "import_tsv" "$REPS"
        fi
        if want_metric import_json && [ -f "$DATA_DIR/customers_10k.json" ]; then
            run_import_format_metric "$DATA_DIR/customers_10k.json" "application/json" "text/json" '{"recordPath":["_","_"],"guessCellValueType":true}' "$label" "import_json" "$REPS"
        fi
        if want_metric import_xml && [ -f "$DATA_DIR/customers_10k.xml" ]; then
            run_import_format_metric "$DATA_DIR/customers_10k.xml" "application/xml" "text/xml" '{"recordPath":["rows","row"],"guessCellValueType":true}' "$label" "import_xml" "$REPS"
        fi
        if want_metric import_xlsx && [ -f "$DATA_DIR/customers_10k.xlsx" ]; then
            run_import_format_metric "$DATA_DIR/customers_10k.xlsx" "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" "binary/text/xml/xls/xlsx" '{"sheets":[{"fileNameAndSheetIndex":"customers_10k.xlsx#0"}],"guessCellValueType":true}' "$label" "import_xlsx" "$REPS"
        fi
        if want_metric import_ods && [ -f "$DATA_DIR/customers_10k.ods" ]; then
            run_import_format_metric "$DATA_DIR/customers_10k.ods" "application/vnd.oasis.opendocument.spreadsheet" "text/xml/ods" '{"sheets":[{"fileNameAndSheetIndex":"customers_10k.ods#0"}],"guessCellValueType":true}' "$label" "import_ods" "$REPS"
        fi
    fi

    # 2. Transforms, each on its own fresh project per repetition.
    want_metric transform_trim_lower && { run_transform_metric "$csv" "$label" transform_trim_lower "$ops_trim" "$REPS" || return 1; }
    want_metric transform_if_blank && { run_transform_metric "$csv" "$label" transform_if_blank "$ops_blank" "$REPS" || return 1; }
    want_metric transform_if_lazy && { run_transform_metric "$csv" "$label" transform_if_lazy "$ops_if_lazy" "$REPS" || return 1; }
    want_metric transform_cells_city && { run_transform_metric "$csv" "$label" transform_cells_city "$ops_cells_city" "$REPS" || return 1; }
    want_metric transform_noop && { run_transform_metric "$csv" "$label" transform_noop "$ops_noop" "$REPS" || return 1; }

    # 2b. Column ops on fresh project per repetition.
    want_metric add_column && { run_transform_metric "$csv" "$label" add_column "$ops_add_col" "$REPS" || return 1; }
    want_metric rename_column && { run_transform_metric "$csv" "$label" rename_column "$ops_rename_col" "$REPS" || return 1; }
    want_metric move_column && { run_transform_metric "$csv" "$label" move_column "$ops_move_col" "$REPS" || return 1; }
    want_metric remove_column && { run_transform_metric "$csv" "$label" remove_column "$ops_remove_col" "$REPS" || return 1; }
    want_metric history_apply && { run_transform_metric "$csv" "$label" history_apply "$ops_recipe" "$REPS" || return 1; }

    # 3. Expression preview.
    if want_metric preview_expression; then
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
            med=$(median "${preview_times[@]}")
            result "$label" preview_expression "$med"
            log "   preview_expression ($label): $(to_ms "$med") ms"
        fi
    fi

    # 3b. Undo & Redo transform on pid_first.
    if want_metric undo_transform || want_metric redo_transform; then
        local undo_failed=0 redo_failed=0 entry_id="" resp=""
        local -a undo_times=() redo_times=()
        for i in $(seq 1 "$REPS"); do
            if ! resp=$(curl -sf --max-time 600 \
                -X POST "$BASE_URL/command/core/apply-operations?project=$pid_first&csrf_token=$CSRF_TOKEN" \
                --data-urlencode "operations=$ops_trim"); then
                undo_failed=1
                break
            fi
            await_operations "$pid_first" "$resp" "undo_prep" || { undo_failed=1; break; }
            entry_id=$(curl -sf --max-time 10 "$BASE_URL/command/core/get-history?project=$pid_first" \
                | grep -o '"id":[0-9]*' | tail -n1 | tr -dc '0-9' || true)
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/undo-redo?project=$pid_first&lastDoneID=0&csrf_token=$CSRF_TOKEN"; then
                undo_failed=1
                break
            fi
            t1=$(now)
            undo_times+=("$(elapsed "$t0" "$t1")")
            if want_metric redo_transform; then
                if [ -z "$entry_id" ]; then
                    redo_failed=1
                else
                    t0=$(now)
                    if ! curl -sf --max-time 600 -o /dev/null \
                        -X POST "$BASE_URL/command/core/undo-redo?project=$pid_first&lastDoneID=$entry_id&csrf_token=$CSRF_TOKEN"; then
                        redo_failed=1
                    else
                        t1=$(now)
                        redo_times+=("$(elapsed "$t0" "$t1")")
                    fi
                    curl -sf --max-time 600 -o /dev/null \
                        -X POST "$BASE_URL/command/core/undo-redo?project=$pid_first&lastDoneID=0&csrf_token=$CSRF_TOKEN" || true
                fi
            fi
        done
        if want_metric undo_transform; then
            if [ "$undo_failed" -eq 1 ] || [ "${#undo_times[@]}" -eq 0 ]; then
                log "WARNING: undo-redo failed for $label (continuing)"
                result "$label" undo_transform "FAILED"
            else
                med=$(median "${undo_times[@]}")
                result "$label" undo_transform "$med"
                log "   undo_transform ($label): $(to_ms "$med") ms"
            fi
        fi
        if want_metric redo_transform; then
            if [ "$redo_failed" -eq 1 ] || [ "${#redo_times[@]}" -eq 0 ]; then
                log "WARNING: redo failed for $label (continuing)"
                result "$label" redo_transform "FAILED"
            else
                med=$(median "${redo_times[@]}")
                result "$label" redo_transform "$med"
                log "   redo_transform ($label): $(to_ms "$med") ms"
            fi
        fi
    fi

    # 3c. History Extract (get-operations JSON).
    if want_metric history_extract; then
        local he_failed=0
        local -a he_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 60 -o /dev/null "$BASE_URL/command/core/get-operations?project=$pid_first"; then
                he_failed=1
                break
            fi
            t1=$(now)
            he_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$he_failed" -eq 1 ] || [ "${#he_times[@]}" -eq 0 ]; then
            result "$label" history_extract "FAILED"
        else
            med=$(median "${he_times[@]}")
            result "$label" history_extract "$med"
            log "   history_extract ($label): $(to_ms "$med") ms"
        fi
    fi

    # 3d. Facets & Search.
    if want_metric text_facet; then
        local facet_failed=0
        local -a facet_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/compute-facets?project=$pid_first&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[{"type":"list","name":"city","columnName":"city","expression":"value"}],"mode":"row-based"}'; then
                facet_failed=1
                break
            fi
            t1=$(now)
            facet_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$facet_failed" -eq 1 ] || [ "${#facet_times[@]}" -eq 0 ]; then
            log "WARNING: text_facet failed for $label (continuing)"
            result "$label" text_facet "FAILED"
        else
            med=$(median "${facet_times[@]}")
            result "$label" text_facet "$med"
            log "   text_facet ($label): $(to_ms "$med") ms"
        fi
    fi

    if want_metric numeric_facet; then
        local nf_failed=0
        local -a nf_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/compute-facets?project=$pid_first&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[{"type":"range","name":"age","columnName":"age","expression":"value"}],"mode":"row-based"}'; then
                nf_failed=1
                break
            fi
            t1=$(now)
            nf_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$nf_failed" -eq 1 ] || [ "${#nf_times[@]}" -eq 0 ]; then
            log "WARNING: numeric_facet failed for $label (continuing)"
            result "$label" numeric_facet "FAILED"
        else
            med=$(median "${nf_times[@]}")
            result "$label" numeric_facet "$med"
            log "   numeric_facet ($label): $(to_ms "$med") ms"
        fi
    fi

    if want_metric text_filter; then
        local tf_failed=0
        local -a tf_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/compute-facets?project=$pid_first&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[{"type":"text","name":"name","columnName":"name","query":"smith","mode":"text","caseSensitive":false,"invert":false}],"mode":"row-based"}'; then
                tf_failed=1
                break
            fi
            t1=$(now)
            tf_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$tf_failed" -eq 1 ] || [ "${#tf_times[@]}" -eq 0 ]; then
            log "WARNING: text_filter failed for $label (continuing)"
            result "$label" text_filter "FAILED"
        else
            med=$(median "${tf_times[@]}")
            result "$label" text_filter "$med"
            log "   text_filter ($label): $(to_ms "$med") ms"
        fi
    fi

    if want_metric blank_facet; then
        local bf_failed=0
        local -a bf_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/compute-facets?project=$pid_first&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[{"type":"list","name":"blank","columnName":"notes","expression":"isBlank(value)"}],"mode":"row-based"}'; then
                bf_failed=1
                break
            fi
            t1=$(now)
            bf_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$bf_failed" -eq 1 ] || [ "${#bf_times[@]}" -eq 0 ]; then
            result "$label" blank_facet "FAILED"
        else
            med=$(median "${bf_times[@]}")
            result "$label" blank_facet "$med"
            log "   blank_facet ($label): $(to_ms "$med") ms"
        fi
    fi

    if want_metric duplicates_facet; then
        local df_failed=0
        local -a df_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/compute-facets?project=$pid_first&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[{"type":"list","name":"dups","columnName":"city","expression":"facetCount(value, '\''value'\'', '\''city'\'') > 1"}],"mode":"row-based"}'; then
                df_failed=1
                break
            fi
            t1=$(now)
            df_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$df_failed" -eq 1 ] || [ "${#df_times[@]}" -eq 0 ]; then
            result "$label" duplicates_facet "FAILED"
        else
            med=$(median "${df_times[@]}")
            result "$label" duplicates_facet "$med"
            log "   duplicates_facet ($label): $(to_ms "$med") ms"
        fi
    fi

    if want_metric history_revert_to; then
        local hr_failed=0 resp=""
        local -a hr_times=()
        for i in $(seq 1 "$REPS"); do
            if ! resp=$(apply_operations "$pid_first" "$ops_trim"); then
                hr_failed=1
                break
            fi
            await_operations "$pid_first" "$resp" "history_revert_prep1" || { hr_failed=1; break; }
            if ! resp=$(apply_operations "$pid_first" "$ops_blank"); then
                hr_failed=1
                break
            fi
            await_operations "$pid_first" "$resp" "history_revert_prep2" || { hr_failed=1; break; }
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/undo-redo?project=$pid_first&lastDoneID=0&csrf_token=$CSRF_TOKEN"; then
                hr_failed=1
                break
            fi
            t1=$(now)
            hr_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$hr_failed" -eq 1 ] || [ "${#hr_times[@]}" -eq 0 ]; then
            result "$label" history_revert_to "FAILED"
        else
            med=$(median "${hr_times[@]}")
            result "$label" history_revert_to "$med"
            log "   history_revert_to ($label): $(to_ms "$med") ms"
        fi
    fi

    # 3e. Sort ascending, multi-key sort & Rows/Records mode toggle.
    if want_metric sort_asc; then
        local sort_failed=0
        local -a sort_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/get-rows?project=$pid_first&start=0&limit=50&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[],"mode":"row-based"}' \
                --data-urlencode 'sorting={"criteria":[{"column":"name","valueType":"string","reverse":false,"blankPosition":1,"errorPosition":2,"caseSensitive":false}]}'; then
                sort_failed=1
                break
            fi
            t1=$(now)
            sort_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$sort_failed" -eq 1 ] || [ "${#sort_times[@]}" -eq 0 ]; then
            log "WARNING: sort_asc failed for $label (continuing)"
            result "$label" sort_asc "FAILED"
        else
            med=$(median "${sort_times[@]}")
            result "$label" sort_asc "$med"
            log "   sort_asc ($label): $(to_ms "$med") ms"
        fi
    fi

    if want_metric multi_key_sort; then
        local mks_failed=0
        local -a mks_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/get-rows?project=$pid_first&start=0&limit=50&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[],"mode":"row-based"}' \
                --data-urlencode 'sorting={"criteria":[{"column":"name","valueType":"string","reverse":false,"blankPosition":1,"errorPosition":2,"caseSensitive":false},{"column":"city","valueType":"string","reverse":false,"blankPosition":1,"errorPosition":2,"caseSensitive":false}]}'; then
                mks_failed=1
                break
            fi
            t1=$(now)
            mks_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$mks_failed" -eq 1 ] || [ "${#mks_times[@]}" -eq 0 ]; then
            result "$label" multi_key_sort "FAILED"
        else
            med=$(median "${mks_times[@]}")
            result "$label" multi_key_sort "$med"
            log "   multi_key_sort ($label): $(to_ms "$med") ms"
        fi
    fi

    if want_metric mode_toggle; then
        local mt_failed=0
        local -a mt_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/get-rows?project=$pid_first&start=0&limit=50&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[],"mode":"record-based"}'; then
                mt_failed=1
                break
            fi
            t1=$(now)
            mt_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$mt_failed" -eq 1 ] || [ "${#mt_times[@]}" -eq 0 ]; then
            result "$label" mode_toggle "FAILED"
        else
            med=$(median "${mt_times[@]}")
            result "$label" mode_toggle "$med"
            log "   mode_toggle ($label): $(to_ms "$med") ms"
        fi
    fi

    # 3f. Row annotations (Star / Flag).
    if want_metric star_row; then
        local sr_failed=0
        local -a sr_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 60 -o /dev/null \
                -X POST "$BASE_URL/command/core/annotate-one-row?project=$pid_first&row=0&starred=true&csrf_token=$CSRF_TOKEN"; then
                sr_failed=1
                break
            fi
            t1=$(now)
            sr_times+=("$(elapsed "$t0" "$t1")")
        done
        [ "$sr_failed" -eq 1 ] && result "$label" star_row "FAILED" || {
            med=$(median "${sr_times[@]}")
            result "$label" star_row "$med"
            log "   star_row ($label): $(to_ms "$med") ms"
        }
    fi

    if want_metric flag_row; then
        local fr_failed=0
        local -a fr_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 60 -o /dev/null \
                -X POST "$BASE_URL/command/core/annotate-one-row?project=$pid_first&row=0&flagged=true&csrf_token=$CSRF_TOKEN"; then
                fr_failed=1
                break
            fi
            t1=$(now)
            fr_times+=("$(elapsed "$t0" "$t1")")
        done
        [ "$fr_failed" -eq 1 ] && result "$label" flag_row "FAILED" || {
            med=$(median "${fr_times[@]}")
            result "$label" flag_row "$med"
            log "   flag_row ($label): $(to_ms "$med") ms"
        }
    fi

    # 3g. Clustering methods on `name`.
    want_metric compute_clusters && run_cluster_metric "$pid_first" "$label" compute_clusters '{"type":"binning","function":"fingerprint","column":"name","params":{}}'
    want_metric cluster_ngram && run_cluster_metric "$pid_first" "$label" cluster_ngram '{"type":"binning","function":"ngram-fingerprint","column":"name","params":{"ngram-size":2}}'
    want_metric cluster_cologne && run_cluster_metric "$pid_first" "$label" cluster_cologne '{"type":"binning","function":"cologne-phonetic","column":"name","params":{}}'
    want_metric cluster_daitch_mokotoff && run_cluster_metric "$pid_first" "$label" cluster_daitch_mokotoff '{"type":"binning","function":"daitch-mokotoff","column":"name","params":{}}'
    want_metric cluster_beider_morse && run_cluster_metric "$pid_first" "$label" cluster_beider_morse '{"type":"binning","function":"beider-morse","column":"name","params":{}}'
    want_metric cluster_metaphone3 && run_cluster_metric "$pid_first" "$label" cluster_metaphone3 '{"type":"binning","function":"metaphone3","column":"name","params":{}}'
    want_metric cluster_knn_levenshtein && run_cluster_metric "$pid_first" "$label" cluster_knn_levenshtein '{"type":"knn","function":"levenshtein","column":"name","params":{"radius":0.25,"blocking-ngram-size":6}}'

    # 4. Real parallel exports (note: OpenRefine has no built-in json row exporter; use template instead).
    for fmt in csv tsv html xlsx ods sql; do
        want_metric "export_rows_$fmt" || continue
        if [ "$label" = "1m" ] && { [ "$fmt" = "xlsx" ] || [ "$fmt" = "ods" ]; }; then
            continue
        fi
        local -a extra_args=()
        if [ "$fmt" = "sql" ]; then
            local sql_options
            if ! sql_options=$(curl -sf --max-time 30 "$BASE_URL/command/core/get-models?project=$pid_first" | python3 -c '
import json, sys
data = json.load(sys.stdin)
cols = [
    {"name": c["name"], "type": "VARCHAR", "size": "255", "allowNull": True, "defaultValue": "", "nullValueToEmptyStr": True}
    for c in data["columnModel"]["columns"]
]
if not cols:
    raise SystemExit(1)
print(json.dumps({
    "format": "sql",
    "tableName": "bench_export",
    "includeStructure": True,
    "includeContent": True,
    "includeDropStatement": False,
    "includeIfExistWithDropStatement": True,
    "trimColumnNames": False,
    "convertNulltoEmptyString": True,
    "outputBlankRows": False,
    "columns": cols,
}))
'); then
                log "WARNING: export-rows (sql) failed to fetch column model for $label (continuing)"
                result "$label" "export_rows_sql" "FAILED"
                continue
            fi
            extra_args=(--data-urlencode "options=$sql_options")
        fi
        local fmt_failed=0
        local -a fmt_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time "${OR_EXPORT_MAX_TIME:-60}" -o /dev/null \
                -X POST "$BASE_URL/command/core/export-rows/bench_export.$fmt?project=$pid_first&format=$fmt&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[],"mode":"row-based"}' \
                ${extra_args[@]+"${extra_args[@]}"}; then
                fmt_failed=1
                break
            fi
            t1=$(now)
            fmt_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$fmt_failed" -eq 1 ] || [ "${#fmt_times[@]}" -eq 0 ]; then
            log "WARNING: export-rows ($fmt) failed for $label (continuing)"
            result "$label" "export_rows_$fmt" "FAILED"
        else
            med=$(median "${fmt_times[@]}")
            result "$label" "export_rows_$fmt" "$med"
            log "   export_rows_$fmt ($label): $(to_ms "$med") ms"
        fi
    done

    if want_metric export_rows_template; then
        local tpl_failed=0
        local -a tpl_times=()
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o /dev/null \
                -X POST "$BASE_URL/command/core/export-rows/bench_export.txt?project=$pid_first&format=template&csrf_token=$CSRF_TOKEN" \
                --data-urlencode 'engine={"facets":[],"mode":"row-based"}' \
                --data-urlencode 'template={"id":"{{cells['"'"'id'"'"'].value}}","name":"{{cells['"'"'name'"'"'].value}}"}' \
                --data-urlencode 'prefix=[' \
                --data-urlencode 'suffix=]' \
                --data-urlencode 'separator=,'; then
                tpl_failed=1
                break
            fi
            t1=$(now)
            tpl_times+=("$(elapsed "$t0" "$t1")")
        done
        if [ "$tpl_failed" -eq 1 ] || [ "${#tpl_times[@]}" -eq 0 ]; then
            result "$label" export_rows_template "FAILED"
        else
            med=$(median "${tpl_times[@]}")
            result "$label" export_rows_template "$med"
            log "   export_rows_template ($label): $(to_ms "$med") ms"
        fi
    fi

    # 4b. Project Archive Export & 10k Archive Import round-trip.
    if want_metric export_project_archive || { [ "$PROFILE" = "exhaustive" ] && [ "$label" = "10k" ] && want_metric import_project_archive; }; then
        local ar_tmp ar_failed=0
        local -a ar_times=()
        ar_tmp=$(mktemp --suffix=.tar.gz)
        for i in $(seq 1 "$REPS"); do
            t0=$(now)
            if ! curl -sf --max-time 600 -o "$ar_tmp" \
                -X POST "$BASE_URL/command/core/export-project?project=$pid_first"; then
                ar_failed=1
                break
            fi
            t1=$(now)
            ar_times+=("$(elapsed "$t0" "$t1")")
        done
        if want_metric export_project_archive; then
            if [ "$ar_failed" -eq 1 ] || [ "${#ar_times[@]}" -eq 0 ]; then
                result "$label" export_project_archive "FAILED"
            else
                med=$(median "${ar_times[@]}")
                result "$label" export_project_archive "$med"
                log "   export_project_archive ($label): $(to_ms "$med") ms"
            fi
        fi
        if [ "$label" = "10k" ] && want_metric import_project_archive && [ "$ar_failed" -eq 0 ]; then
            local hdr body pid_imp imp_failed=0
            local -a imp_times=()
            hdr=$(mktemp)
            body=$(mktemp)
            for i in $(seq 1 "$REPS"); do
                t0=$(now)
                if ! curl -sS --max-time 600 -D "$hdr" -o "$body" \
                    -X POST "$BASE_URL/command/core/import-project?csrf_token=$CSRF_TOKEN" \
                    -F "project-file=@${ar_tmp};type=application/gzip"; then
                    imp_failed=1
                    break
                fi
                t1=$(now)
                pid_imp=$(tr -d '\r' < "$hdr" | sed -n 's/^[Ll]ocation:.*[?&]project=\([0-9][0-9]*\).*/\1/p' | head -n1)
                if [ -z "$pid_imp" ]; then
                    imp_failed=1
                    break
                fi
                imp_times+=("$(elapsed "$t0" "$t1")")
                wait_for_models "$pid_imp" || true
                delete_project "$pid_imp"
            done
            rm -f "$hdr" "$body"
            if [ "$imp_failed" -eq 1 ] || [ "${#imp_times[@]}" -eq 0 ]; then
                result "$label" import_project_archive "FAILED"
            else
                med=$(median "${imp_times[@]}")
                result "$label" import_project_archive "$med"
                log "   import_project_archive ($label): $(to_ms "$med") ms"
            fi
        fi
        rm -f "$ar_tmp"
    fi

    # 5. Delete the kept project unless asked to keep it.
    if [ -n "$pid_first" ]; then
        if [ "$KEEP_PROJECTS" -eq 0 ]; then
            delete_project "$pid_first"
        else
            log "keeping project $pid_first (--keep-projects)"
        fi
    fi
}

# --- main -------------------------------------------------------------------

check_running
CSRF_TOKEN=$(get_csrf_token)
log "OpenRefine reachable at $BASE_URL (CSRF token acquired); profile=$PROFILE, $REPS run(s) per metric"

if [ "$PROFILE" = "exhaustive" ] && [ -f "$DATA_DIR/customers_10k.csv" ]; then
    if [ ! -f "$DATA_DIR/customers_10k.xlsx" ] || [ ! -f "$DATA_DIR/customers_10k.ods" ]; then
        python3 "$SCRIPT_DIR/generate_exhaustive_fixtures.py" --csv "$DATA_DIR/customers_10k.csv" --out-dir "$DATA_DIR" >&2 || true
    fi
fi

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
