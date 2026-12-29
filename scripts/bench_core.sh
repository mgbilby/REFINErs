#!/usr/bin/env bash
# bench_core.sh — quick smoke pass over every criterion target.
#
# Runs each [[bench]] target from crates/bench/Cargo.toml with
# `cargo bench --bench <target> -- --quick`, fast targets first, parses
# criterion's CLI output, and emits a markdown results table
# (target -> case -> time -> throughput) to stdout and to
# scripts/results/bench-smoke-results.md (gitignored; override the
# destination with BENCH_SMOKE_OUT).
#
# Usage:
#   bash scripts/bench_core.sh [--sha <commit-sha>] [--only <t1,t2,...>] [--only-failed]
#
#   --sha <arg>   Stamp the output table with the commit SHA the results
#                 were measured at. RESULTS ARE ONLY CITABLE WITH THE
#                 COMMIT SHA RECORDED ALONGSIDE (the contract in
#                 bench/BENCHMARKING.md); without --sha the output is
#                 marked NOT citable.
#   --only <list> Comma-separated subset of target names to run (e.g.
#                 `--only marc_bench` to check fixture acceptance
#                 quickly). Unknown names are rejected.
#   --only-failed Re-run only targets marked FAILED in existing OUT_MD,
#                 preserving passing rows from that report.
#
# Graceful degradation: a target that fails to build, panics (e.g. a
# rejected fixture), or yields no parseable results is recorded as a
# FAILED row with its error line; the remaining targets still run.
# Exit status is 0 when every selected target produced results, 1 when
# any target FAILED, 2 on usage errors.
#
# Ordering: fast targets first so partial results accumulate early.
# The long poles are grel_expr_bench and cluster_bench (per-row eval
# with per-call engine rebuild; quadratic kNN) and fetch_url_bench —
# even --quick keeps each bench's hardcoded sample_size(10), so those
# targets take minutes each. Use --only to iterate on one target.
#
# Time/throughput values are criterion's middle point estimate from
# its [lower point upper] bracket, not a median of raw samples.
#
# Requires: bash, awk (gawk), grep, sed, mktemp, cargo.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
MANIFEST="$REPO_ROOT/crates/bench/Cargo.toml"
OUT_MD="${BENCH_SMOKE_OUT:-$REPO_ROOT/scripts/results/bench-smoke-results.md}"
mkdir -p "$(dirname "$OUT_MD")"

SHA=""
ONLY=""
ONLY_FAILED=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --sha)         SHA="${2:-}"; shift 2 ;;
    --only)        ONLY="${2:-}"; shift 2 ;;
    --only-failed) ONLY_FAILED=1; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

# All target names, derived from the [[bench]] entries so new targets
# are picked up automatically.
mapfile -t ALL_TARGETS < <(grep -A1 '^\[\[bench\]\]' "$MANIFEST" | grep -o 'name = "[A-Za-z0-9_]*"' | cut -d'"' -f2)
if [[ ${#ALL_TARGETS[@]} -eq 0 ]]; then
  echo "no [[bench]] targets found in $MANIFEST" >&2
  exit 2
fi

if [[ "$ONLY_FAILED" -eq 1 ]]; then
  if [[ ! -f "$OUT_MD" ]]; then
    echo "--only-failed requires an existing report at $OUT_MD" >&2
    exit 2
  fi
  failed_csv=$(awk -F'|' '
    NF >= 4 {
      t = $2; c = $3
      gsub(/^[ \t]+|[ \t]+$/, "", t)
      gsub(/^[ \t]+|[ \t]+$/, "", c)
      if (t != "" && t != "Target" && t !~ /^-+$/ && c == "FAILED" && !(t in seen)) {
        seen[t] = 1
        out = (out == "" ? t : out "," t)
      }
    }
    END { print out }
  ' "$OUT_MD")
  if [[ -z "$failed_csv" ]]; then
    echo "No FAILED targets found in $OUT_MD; nothing to re-run." >&2
    exit 0
  fi
  if [[ -n "$ONLY" ]]; then
    ONLY=$(awk -v a="$ONLY" -v b="$failed_csv" 'BEGIN {
      na = split(a, aa, ","); nb = split(b, bb, ",")
      for (i = 1; i <= nb; i++) fail[bb[i]] = 1
      for (i = 1; i <= na; i++) if (aa[i] in fail && !(aa[i] in seen)) {
        seen[aa[i]] = 1
        out = (out == "" ? aa[i] : out "," aa[i])
      }
      print out
    }')
    if [[ -z "$ONLY" ]]; then
      echo "None of the requested --only targets are FAILED in $OUT_MD; nothing to re-run." >&2
      exit 0
    fi
  else
    ONLY="$failed_csv"
  fi
  echo "=== --only-failed selected: $ONLY ===" >&2
fi

# Fast-first priority order; targets not listed here (added after this
# script was written) run last, in Cargo.toml order.
PRIORITY=(
  keyer_bench
  distance_bench
  batch_bench
  marc_bench
  history_bench
  facet_bench
  project_json_bench
  recon_bench
  export_flags_bench
  import_bench
  fetch_url_bench
  grel_bench
  export_bench
  grel_expr_bench
  cluster_bench
)

TARGETS=()
for t in "${PRIORITY[@]}"; do
  for a in "${ALL_TARGETS[@]}"; do
    if [[ "$a" == "$t" ]]; then TARGETS+=("$t"); break; fi
  done
done
for a in "${ALL_TARGETS[@]}"; do
  found=0
  for t in "${TARGETS[@]}"; do
    if [[ "$t" == "$a" ]]; then found=1; break; fi
  done
  [[ $found -eq 0 ]] && TARGETS+=("$a")
done

# Optional subset filter (keeps the fast-first order above).
if [[ -n "$ONLY" ]]; then
  IFS=',' read -ra WANTED <<< "$ONLY"
  for w in "${WANTED[@]}"; do
    ok=0
    for a in "${ALL_TARGETS[@]}"; do
      if [[ "$a" == "$w" ]]; then ok=1; break; fi
    done
    if [[ $ok -eq 0 ]]; then
      echo "unknown target in --only: $w" >&2
      exit 2
    fi
  done
  FILTERED=()
  for t in "${TARGETS[@]}"; do
    for w in "${WANTED[@]}"; do
      if [[ "$t" == "$w" ]]; then FILTERED+=("$t"); break; fi
    done
  done
  TARGETS=("${FILTERED[@]}")
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
ROWS="$TMP/rows.md"
: > "$ROWS"
if [[ "$ONLY_FAILED" -eq 1 && -f "$OUT_MD" ]]; then
  # Preserve existing non-FAILED rows for targets we are not re-running.
  awk -F'|' -v only="$ONLY" '
    BEGIN { n = split(only, arr, ","); for (i = 1; i <= n; i++) retry[arr[i]] = 1 }
    /^\|/ && NF >= 5 {
      t = $2; c = $3
      gsub(/^[ \t]+|[ \t]+$/, "", t)
      gsub(/^[ \t]+|[ \t]+$/, "", c)
      if (t == "Target" || t == "Field" || t ~ /^-+$/ || t == "Generated" || t == "Commit SHA" || t == "Mode") next
      if (!(t in retry) && c != "FAILED") print $0
    }
  ' "$OUT_MD" >> "$ROWS"
fi
FAILED=0

# parse_log <target> <logfile> — emit markdown rows to stdout.
# Handles both criterion CLI layouts: ids up to 23 chars share the
# time: line (padded to 24); longer ids print on their own line
# immediately before it. ANSI color codes are stripped first.
parse_log() {
  local target="$1" log="$2"
  sed -e 's/\x1b\[[0-9;]*m//g' "$log" | awk -v target="$target" '
    /^[A-Za-z0-9_]+(\/[A-Za-z0-9_]+)*$/ { id = $0; in_change = 0; next }
    /^[ \t]*change:[ \t]*$/ { in_change = 1; next }
    in_change && /(No change in performance|Performance has )/ { in_change = 0; next }
    !in_change && /time:/ {
      pre = $0; sub(/time:.*/, "", pre)
      gsub(/^[ \t]+|[ \t]+$/, "", pre)
      if (pre != "") id = pre
      if (match($0, /\[[^]]*\]/)) {
        br = substr($0, RSTART + 1, RLENGTH - 2)
        n = split(br, tok, " ")
        mid = (n >= 4) ? tok[3] " " tok[4] : br
        if (!(id in seen)) { seen[id] = 1; order[++cnt] = id }
        time[id] = mid
        last = id
      }
      next
    }
    !in_change && /thrpt:/ {
      if (match($0, /\[[^]]*\]/)) {
        br = substr($0, RSTART + 1, RLENGTH - 2)
        n = split(br, tok, " ")
        thrpt[last] = (n >= 4) ? tok[3] " " tok[4] : br
      }
      next
    }
    END {
      for (i = 1; i <= cnt; i++)
        printf "| %s | %s | %s | %s |\n", target, order[i], time[order[i]], (order[i] in thrpt) ? thrpt[order[i]] : "—"
    }
  '
}

for target in "${TARGETS[@]}"; do
  log="$TMP/$target.log"
  echo "=== smoke: $target ===" >&2
  if cargo bench --manifest-path "$MANIFEST" --bench "$target" -- --quick >"$log" 2>&1; then
    before=$(wc -l < "$ROWS")
    parse_log "$target" "$log" >> "$ROWS"
    after=$(wc -l < "$ROWS")
    if [[ "$after" -eq "$before" ]]; then
      printf '| %s | FAILED | no parseable results (exit 0) | — |\n' "$target" >> "$ROWS"
      FAILED=1
    fi
  else
    err_line=$(grep -m1 -iE 'panicked|^error' "$log" || tail -n 1 "$log")
    err_line=$(printf '%s' "$err_line" | tr -d '|' | head -c 160)
    printf '| %s | FAILED | %s | — |\n' "$target" "$err_line" >> "$ROWS"
    FAILED=1
  fi
done

{
  echo "# Bench smoke results"
  echo
  echo "| Field | Value |"
  echo "|---|---|"
  echo "| Generated | $(date -u +%Y-%m-%dT%H:%M:%SZ) |"
  if [[ -n "$SHA" ]]; then
    echo "| Commit SHA | $SHA |"
  else
    echo "| Commit SHA | NOT PROVIDED — results NOT citable per bench/BENCHMARKING.md |"
  fi
  echo "| Mode | criterion --quick smoke pass (not milestone numbers) |"
  echo
  echo "| Target | Case | Time (point est.) | Throughput (point est.) |"
  echo "|---|---|---|---|"
  cat "$ROWS"
} | tee "$OUT_MD"

echo "wrote $OUT_MD" >&2
exit "$FAILED"
