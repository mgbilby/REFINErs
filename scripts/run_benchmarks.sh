#!/usr/bin/env bash
# run_benchmarks.sh — runs the full REFINErs-vs-OpenRefine benchmark
# suite end to end and writes a combined scripts/results.md.
#
# Usage:
#   bash scripts/run_benchmarks.sh [--skip-refiners] [--skip-openrefine]
#                                  [--base-url URL] [--keep-projects]
#
# Steps:
#   1. generates the synthetic datasets (scripts/generate_datasets.sh)
#      unless they already exist (delete scripts/data/ to force)
#   2. REFINErs side: runs the criterion benches
#        cargo bench --manifest-path crates/bench/Cargo.toml
#      log: scripts/results/refiners_criterion.log (rewritten each run)
#      HTML report: crates/bench/target/criterion/report/index.html
#   3. OpenRefine side: runs scripts/openrefine_driver.sh against a
#      locally running OpenRefine 3.10.x (default http://127.0.0.1:3333)
#      raw RESULT lines: scripts/results/openrefine_results.txt
#      (rewritten each run)
#   4. writes scripts/results.md: OpenRefine numbers filled in from the
#      RESULT lines of THIS run, REFINErs numbers left as placeholders
#      pointing at the criterion report / estimates.json files. The
#      template lists all current criterion targets (21; see
#      docs/BENCHMARKING.md for the per-target measures).
#
# Exit status is non-zero when a requested side (the REFINErs benches
# or the OpenRefine driver) fails; the other side still runs so both
# logs are available for diagnosis. A side skipped with --skip-* is not
# run, and its output files from earlier runs are NOT read: results.md
# marks the side as skipped instead of silently reusing stale numbers.
#
# Any extra arguments are passed through to openrefine_driver.sh.
#
# Requires: bash, awk, curl, GNU date, a Rust toolchain (cargo), and —
# for step 3 — OpenRefine 3.10.x running locally.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

RUN_REFINE=1
RUN_OPENREFINE=1
DRIVER_ARGS=()

while [ $# -gt 0 ]; do
    case "$1" in
        --skip-refiners)  RUN_REFINE=0; shift ;;
        --skip-openrefine) RUN_OPENREFINE=0; shift ;;
        *)                DRIVER_ARGS+=("$1"); shift ;;
    esac
done

RESULTS_DIR="$SCRIPT_DIR/results"
mkdir -p "$RESULTS_DIR"

STATUS=0

log() { printf '%s\n' "$*" >&2; }

# --- step 1: datasets -------------------------------------------------------

if [ ! -f "$SCRIPT_DIR/data/customers_1m.csv" ]; then
    log "== generating datasets =="
    bash "$SCRIPT_DIR/generate_datasets.sh"
else
    log "== datasets already present in scripts/data/ (delete the directory to regenerate) =="
fi

# --- step 2: REFINErs criterion benches -------------------------------------

if [ "$RUN_REFINE" -eq 1 ]; then
    log "== running REFINErs criterion benches (cargo bench) =="
    log "   (large-input benches use sample_size(10); expect several minutes)"
    # tee truncates the log, so a run never leaves a stale log behind;
    # a failed run is remembered in STATUS and exits non-zero below.
    if ! cargo bench --manifest-path crates/bench/Cargo.toml \
        2>&1 | tee "$RESULTS_DIR/refiners_criterion.log"; then
        log "ERROR: cargo bench failed; see $RESULTS_DIR/refiners_criterion.log"
        log "       continuing with the remaining steps, but this script will exit non-zero"
        STATUS=1
    fi
    log "   criterion HTML report: crates/bench/target/criterion/report/index.html"
else
    log "== skipping REFINErs benches (--skip-refiners) =="
    log "   any existing $RESULTS_DIR/refiners_criterion.log is from an earlier run and will NOT be used"
fi

# --- step 3: OpenRefine driver ------------------------------------------------

if [ "$RUN_OPENREFINE" -eq 1 ]; then
    log "== running OpenRefine driver =="
    driver_cmd=(bash "$SCRIPT_DIR/openrefine_driver.sh")
    if [ "${#DRIVER_ARGS[@]}" -gt 0 ]; then
        driver_cmd+=("${DRIVER_ARGS[@]}")
    fi
    # tee truncates the output file, so a run never leaves stale RESULT
    # lines behind; a failed run is remembered in STATUS and exits
    # non-zero below.
    if ! "${driver_cmd[@]}" | tee "$RESULTS_DIR/openrefine_results.txt"; then
        log "ERROR: OpenRefine driver reported failures; see $RESULTS_DIR/openrefine_results.txt"
        log "       continuing with the remaining steps, but this script will exit non-zero"
        STATUS=1
    fi
else
    log "== skipping OpenRefine driver (--skip-openrefine) =="
    log "   any existing $RESULTS_DIR/openrefine_results.txt is from an earlier run and will NOT be used"
fi

# --- step 4: combined results.md ----------------------------------------------

log "== writing scripts/results.md =="

# Only read driver output when the driver ran in THIS invocation;
# otherwise point awk at /dev/null so stale RESULT lines from an
# earlier run are never reused.
OR_RESULTS=/dev/null
if [ "$RUN_OPENREFINE" -eq 1 ] && [ -f "$RESULTS_DIR/openrefine_results.txt" ]; then
    OR_RESULTS="$RESULTS_DIR/openrefine_results.txt"
fi

awk -v results_file="$OR_RESULTS" \
    -v run_refiners="$RUN_REFINE" \
    -v run_openrefine="$RUN_OPENREFINE" \
    -v status="$STATUS" '
    BEGIN {
        # Load OpenRefine results: RESULT|<dataset>|<metric>|<seconds>
        while ((getline line < results_file) > 0) {
            if (line ~ /^RESULT\|/) {
                split(line, f, "|")
                vals[f[2] "|" f[3]] = f[4]
                datasets[f[2]] = 1
            }
        }
        close(results_file)

        split("create_project transform_trim_lower transform_if_blank transform_cells_city transform_noop preview_expression export_rows_csv", metric_list, " ")

        print "# Benchmark results — REFINErs vs OpenRefine"
        print ""
        if (status != 0) {
            print "> **Run failed**: a requested side reported errors, so the"
            print "> orchestrator exited non-zero. Treat every number below as"
            print "> suspect, inspect the logs, fix the cause and re-run."
            print ""
        }
        if (run_refiners) {
            print "REFINErs side: criterion benches ran in this run (console log:"
            print "scripts/results/refiners_criterion.log)."
        } else {
            print "REFINErs side: **skipped** in this run (--skip-refiners); any older"
            print "scripts/results/refiners_criterion.log was not used."
        }
        if (run_openrefine) {
            print "OpenRefine side: driver ran in this run (raw output:"
            print "scripts/results/openrefine_results.txt)."
        } else {
            print "OpenRefine side: **skipped** in this run (--skip-openrefine); any older"
            print "scripts/results/openrefine_results.txt was not used."
        }
        print ""
        print "Generated by scripts/run_benchmarks.sh. Datasets: synthetic"
        print "customers CSVs (10K / 100K / 1M rows, 8 columns:"
        print "id,name,email,city,age,score,joined,notes), generated identically"
        print "by scripts/generate_datasets.sh (awk) and crates/bench/src/datagen.rs"
        print "(Rust)."
        print ""
        print "Caveat: the REFINErs numbers are pure library-function times"
        print ("(criterion, native); the OpenRefine numbers are HTTP round-trip")
        print "times against a locally running OpenRefine 3.10.x (JVM, incl. request"
        print "parsing and, for transforms, async-process polling). Compare orders"
        print "of magnitude, not exact ratios."
        print ""
        print "## OpenRefine 3.10.x (HTTP API, via scripts/openrefine_driver.sh)"
        print ""
        print "| dataset | metric | seconds |"
        print "|---|---|---|"
        found = 0
        for (d in datasets) {
            for (m in metric_list) {
                key = d "|" metric_list[m]
                if (key in vals) {
                    printf "| %s | %s | %s |\n", d, metric_list[m], vals[key]
                    found = 1
                }
            }
        }
        if (!found) {
            if (run_openrefine) {
                print "| (none) | OpenRefine driver produced no RESULT lines | |"
            } else {
                print "| (none) | OpenRefine driver was skipped in this run (--skip-openrefine) | |"
            }
        }
        print ""
        if (run_openrefine) {
            print "Raw driver output: scripts/results/openrefine_results.txt"
            print ""
        }
        print "## REFINErs refiners-core (criterion, native)"
        print ""
        if (run_refiners) {
            print "Fill these in from the criterion HTML report at"
            print "crates/bench/target/criterion/report/index.html (per-benchmark"
            print "estimates.json files live under crates/bench/target/criterion/<group>/<bench>/)."
            print "Full criterion console log: scripts/results/refiners_criterion.log"
        } else {
            print "The REFINErs benches were skipped in this run (--skip-refiners), so"
            print "the placeholders below were not refreshed; fill them in from the"
            print "criterion HTML report at"
            print "crates/bench/target/criterion/report/index.html after a run with"
            print "the REFINErs side enabled (per-benchmark estimates.json files live"
            print "under crates/bench/target/criterion/<group>/<bench>/)."
        }
        print ""
        print "| bench group | benchmark | rows | mean time (placeholder) |"
        print "|---|---|---|---|"
        print "| import_bench | import_csv / json / xml / fixed_width / multiple / xls / ods / rdf / sql | 10K / 100K / 1M (format groups vary) | TODO |"
        print "| facet_bench | text / numeric / blank / duplicates / word / text_length facets | 10K / 100K / 1M | TODO |"
        print "| grel_bench | eval single cell / transform_column | single cell; 10K / 100K / 1M | TODO |"
        print "| grel_expr_bench | per-row eval (arithmetic / concat / regex / rowAt) | 10K / 100K | TODO |"
        print "| grel_functions_bench | 40 per-function cases | 10K | TODO |"
        print "| history_bench | execute/undo/redo / MassEdit / new ops / remove_columns / recon ops / transform_matching_rows | 10K / 100K / 1M (groups vary) | TODO |"
        print "| batch_bench | Operation::Batch vs individual | N=100 / 1K / 10K | TODO |"
        print "| export_bench | csv / json / html / sql / archive / template / xlsx / marc writers / rdf_ntriples / ods / rdf_syntax | 10K / 100K / 1M (groups vary) | TODO |"
        print "| export_flags_bench | flagged/starred emission overhead | 10K / 100K | TODO |"
        print "| cluster_bench | keyer / distance / cluster_column / kNN | 10K / 100K / 1M (micro 10K values) | TODO |"
        print "| distance_bench | pairwise distances / micro | 1K / 10K pairs | TODO |"
        print "| keyer_bench | six keyers over surnames | 1K surnames | TODO |"
        print "| recon_bench | recon client pure paths | 1K / 10K / 100K | TODO |"
        print "| marc_bench | import_marc ISO 2709 / gzip / MARCXML / MARCJSON | 1K / 10K / 100K records | TODO |"
        print "| fetch_url_bench | plan_url_fetches | 1K / 10K / 100K | TODO |"
        print "| project_json_bench | parse_project_grid_json | 10K / 100K | TODO |"
        print "| sparql_bench | parse / translate (incl. filters, aggregates, HAVING, EXISTS) / size-scaling | per-query micro; ~1KB / 4KB / 16KB | TODO |"
        print "| profiling_bench | profile_column / profile_grid | 10K / 100K / 1M (grid 10K / 100K) | TODO |"
        print "| arrow_ipc_bench | arrow encode / decode / roundtrip | 10K / 100K | TODO |"
        print "| sort_bench | comparator / single-key indices / multi-key indices / materialized sort | micro; 10K / 100K / 1M (groups vary) | TODO |"
        print "| ops_bench | case / cast / fill / replace / merge / split / search / filter / dedup / join | 10K / 100K / 1M (groups vary); many-to-many join 1K x 1K | TODO |"
        print ""
        print "## Side-by-side (fill in after both sides have run)"
        print ""
        print "| operation | dataset | REFINErs (library) | OpenRefine (HTTP) |"
        print "|---|---|---|---|"
        print "| import CSV | 10K / 100K / 1M | TODO (import_bench / import_csv) | create_project |"
        print "| text transform (trim+lower) | 10K / 100K / 1M | TODO (grel_bench / grel_transform_column / trim_lower) | transform_trim_lower |"
        print "| text transform (if isBlank) | 10K / 100K / 1M | TODO (grel_bench / grel_transform_column / if_blank) | transform_if_blank |"
        print "| export CSV | 10K / 100K / 1M | TODO (export_bench / csv) | export_rows_csv |"
    }
' > "$SCRIPT_DIR/results.md"

if [ "$STATUS" -ne 0 ]; then
    log "ERROR: one or more requested sides failed; exiting non-zero (results.md carries a failure banner)"
fi
log "wrote $SCRIPT_DIR/results.md"
exit "$STATUS"
