#!/usr/bin/env bash
# test_run_benchmarks.sh — regression test for scripts/run_benchmarks.sh
# skip-flag and stale-result handling, fully mocked: no cargo bench, no
# OpenRefine, no network, no repo-state changes. Everything runs in a
# mktemp sandbox with a stub `cargo` and a stub OpenRefine driver; the
# REAL run_benchmarks.sh (copied into the sandbox) is what executes.
#
# Run: bash scripts/test_run_benchmarks.sh
#
# Scenarios:
#   0. bash -n syntax gate on the real script
#   1. both sides run (stubs)               -> exit 0, both marked "ran",
#                                            stub RESULT value in results.md
#   2. --skip-refiners + pre-seeded stale   -> exit 0, REFINErs marked
#      criterion log                           "skipped", stale content unused,
#                                            driver side still ran
#   3. --skip-openrefine + pre-seeded       -> exit 0, sentinel seconds value
#      stale RESULT lines                     ABSENT from results.md (the
#                                            substantive stale-reuse guard),
#                                            REFINErs side still ran
#   4. stub cargo fails                     -> non-zero exit, "Run failed"
#                                            banner, driver side still ran
#   5. stub driver fails                    -> non-zero exit, banner present
#   6. tee truncation                       -> pre-seeded log sentinel replaced
#                                            by fresh stub output
#
# Safety: before any scenario runs, the test asserts `command -v cargo`
# resolves to the sandbox stub. The sandbox also carries an empty
# crates/bench/Cargo.toml, so even a stub miss makes a real cargo error
# out on manifest parse instantly instead of building anything.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SOURCE="$SCRIPT_DIR/run_benchmarks.sh"

pass() { printf 'ok   %s\n' "$*"; }
fail() {
    printf 'FAIL %s\n' "$*" >&2
    if [ -f "$SANDBOX/last_output.txt" ]; then
        printf '%s\n' '--- last script output (tail) ---' >&2
        tail -n 8 "$SANDBOX/last_output.txt" >&2
    fi
    exit 1
}

# --- scenario 0: syntax gate ------------------------------------------------
bash -n "$SOURCE" || fail "run_benchmarks.sh fails bash -n"
pass "s0 bash -n run_benchmarks.sh"

# --- sandbox -----------------------------------------------------------------
SANDBOX="$(mktemp -d)"
trap 'rm -rf "$SANDBOX"' EXIT
mkdir -p "$SANDBOX/scripts/data" "$SANDBOX/bin" "$SANDBOX/crates/bench"
cp "$SOURCE" "$SANDBOX/scripts/run_benchmarks.sh"
: > "$SANDBOX/scripts/data/customers_1m.csv"  # step 1 sees datasets present
: > "$SANDBOX/crates/bench/Cargo.toml"        # backstop: real cargo errors instantly

cat > "$SANDBOX/bin/cargo" <<'STUB'
#!/usr/bin/env bash
if [ "${CARGO_FAIL:-0}" = "1" ]; then
    echo "stub cargo: simulated bench failure" >&2
    exit 1
fi
echo "stub cargo: criterion benches ran (fresh stub line)"
STUB
chmod +x "$SANDBOX/bin/cargo"

cat > "$SANDBOX/scripts/bench_or.sh" <<'STUB'
#!/usr/bin/env bash
if [ "${DRIVER_FAIL:-0}" = "1" ]; then
    echo "stub driver: simulated failure" >&2
    exit 1
fi
echo "RESULT|customers_10k|create_project|1500.0 ms"
STUB
chmod +x "$SANDBOX/scripts/bench_or.sh"

# stub-interception guard: real cargo must never be reachable
RESOLVED="$(PATH="$SANDBOX/bin:$PATH" command -v cargo)"
[ "$RESOLVED" = "$SANDBOX/bin/cargo" ] \
    || fail "cargo stub not intercepting (resolved: $RESOLVED)"
pass "cargo stub interception verified"

RESULTS_MD="$SANDBOX/scripts/results.md"
RC=0
EXTRA_ENV=()
ARGS=()

clean_results() {
    rm -rf "$SANDBOX/scripts/results" "$SANDBOX/scripts/results.md"
}

run_script() {
    set +e
    env ${EXTRA_ENV[@]+"${EXTRA_ENV[@]}"} PATH="$SANDBOX/bin:$PATH" \
        bash "$SANDBOX/scripts/run_benchmarks.sh" ${ARGS[@]+"${ARGS[@]}"} \
        > "$SANDBOX/last_output.txt" 2>&1
    RC=$?
    set -e
}

# --- scenario 1: both sides run ---------------------------------------------
clean_results
EXTRA_ENV=(); ARGS=()
run_script
[ "$RC" -eq 0 ] || fail "s1: expected exit 0, got $RC"
[ -f "$RESULTS_MD" ] || fail "s1: results.md not written"
grep -qF "criterion benches ran in this run" "$RESULTS_MD" \
    || fail "s1: REFINErs ran marker missing"
grep -qF "driver ran in this run" "$RESULTS_MD" \
    || fail "s1: driver ran marker missing"
grep -qF "customers_10k" "$RESULTS_MD" || fail "s1: stub dataset row missing"
grep -qF "1500.0 ms" "$RESULTS_MD" || fail "s1: stub RESULT value missing"
pass "s1 both sides run (stubs), exit 0, results.md complete"

# --- scenario 2: --skip-refiners with a stale criterion log ------------------
clean_results
mkdir -p "$SANDBOX/scripts/results"
echo "STALE_SENTINEL_CRITERION_LOG" > "$SANDBOX/scripts/results/refiners_criterion.log"
EXTRA_ENV=(); ARGS=(--skip-refiners)
run_script
[ "$RC" -eq 0 ] || fail "s2: expected exit 0, got $RC"
grep -qF 'REFINErs side: **skipped**' "$RESULTS_MD" \
    || fail "s2: REFINErs skipped marker missing"
grep -qF "driver ran in this run" "$RESULTS_MD" \
    || fail "s2: driver side should still have run"
if grep -qF "STALE_SENTINEL_CRITERION_LOG" "$RESULTS_MD"; then
    fail "s2: stale criterion log content leaked into results.md"
fi
pass "s2 --skip-refiners: skipped marker present, stale log unused, exit 0"

# --- scenario 3: --skip-openrefine with stale RESULT lines -------------------
clean_results
mkdir -p "$SANDBOX/scripts/results"
echo "RESULT|customers_10k|create_project|999000.0 ms" \
    > "$SANDBOX/scripts/results/openrefine_results.txt"
EXTRA_ENV=(); ARGS=(--skip-openrefine)
run_script
[ "$RC" -eq 0 ] || fail "s3: expected exit 0, got $RC"
grep -qF 'OpenRefine side: **skipped**' "$RESULTS_MD" \
    || fail "s3: OpenRefine skipped marker missing"
grep -qF "criterion benches ran in this run" "$RESULTS_MD" \
    || fail "s3: REFINErs side should still have run"
if grep -qF "999000.0 ms" "$RESULTS_MD"; then
    fail "s3: stale RESULT seconds value was reused in results.md"
fi
grep -qF "OpenRefine driver was skipped in this run (--skip-openrefine)" "$RESULTS_MD" \
    || fail "s3: skipped (none) table row missing"
pass "s3 --skip-openrefine: stale RESULT lines not reused, exit 0"

# --- scenario 4: stub cargo fails --------------------------------------------
clean_results
EXTRA_ENV=(CARGO_FAIL=1); ARGS=()
run_script
[ "$RC" -ne 0 ] || fail "s4: expected non-zero exit when cargo fails"
grep -qF "Run failed" "$RESULTS_MD" || fail "s4: failure banner missing"
grep -qF "driver ran in this run" "$RESULTS_MD" \
    || fail "s4: OpenRefine side should still run after a REFINErs failure"
pass "s4 cargo failure: non-zero exit, banner present, other side still ran"

# --- scenario 5: stub driver fails -------------------------------------------
clean_results
EXTRA_ENV=(DRIVER_FAIL=1); ARGS=()
run_script
[ "$RC" -ne 0 ] || fail "s5: expected non-zero exit when driver fails"
grep -qF "Run failed" "$RESULTS_MD" || fail "s5: failure banner missing"
pass "s5 driver failure: non-zero exit, banner present"

# --- scenario 6: tee truncates stale logs ------------------------------------
clean_results
mkdir -p "$SANDBOX/scripts/results"
echo "STALE_SENTINEL_OLD_LOG" > "$SANDBOX/scripts/results/refiners_criterion.log"
EXTRA_ENV=(); ARGS=()
run_script
[ "$RC" -eq 0 ] || fail "s6: expected exit 0, got $RC"
if grep -qF "STALE_SENTINEL_OLD_LOG" "$SANDBOX/scripts/results/refiners_criterion.log"; then
    fail "s6: stale log sentinel survived the run (tee did not truncate)"
fi
grep -qF "fresh stub line" "$SANDBOX/scripts/results/refiners_criterion.log" \
    || fail "s6: fresh stub output missing from log"
pass "s6 tee truncation: stale log replaced by fresh output"

printf '%s\n' "ALL SCENARIOS PASSED"
