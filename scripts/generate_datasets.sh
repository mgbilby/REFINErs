#!/usr/bin/env bash
# generate_datasets.sh — deterministic synthetic CSV datasets for benchmarking.
#
# Generates into scripts/data/ (or the directory given as $1):
#   customers_10k.csv    10,000 data rows + header
#   customers_100k.csv   100,000 data rows + header
#   customers_1m.csv     1,000,000 data rows + header
#
# The generator is BYTE-IDENTICAL to the Rust generator in
# crates/bench/src/datagen.rs, so the REFINErs criterion benches and the
# OpenRefine HTTP driver (scripts/openrefine_driver.sh) run on exactly
# the same data. Cross-check both generators with:
#
#   cargo run --manifest-path crates/bench/Cargo.toml --bin dump_datasets -- /tmp/rust-data
#   diff -r /tmp/rust-data scripts/data
#
# Dataset spec (keep in sync with crates/bench/src/datagen.rs):
#   - Header: id,name,email,city,age,score,joined,notes
#   - PRNG: Park-Miller MINSTD, state = (48271 * state) mod 2147483647,
#     seed 123456789. All products stay below 2^53, so awk's IEEE-double
#     arithmetic is exact and matches Rust's u64 arithmetic bit-for-bit.
#     Five draws per row, in order s1..s5.
#   - Row i (1-based):
#     id     = i
#     name   = FIRST[s1 % 40] + " " + LAST[int(s1 / 40) % 40], then:
#                if i % 17 == 0 -> "" (else-branch skipped)
#                else if i % 13 == 0 -> "  " + name + " "
#                then if i % 11 == 0 (non-blank) -> toupper(name)
#     email  = "user" + i + "@example.com", blank if i % 37 == 0
#     city   = CITIES[s2 % 12], blank if i % 29 == 0
#     age    = 18 + (s3 % 73), blank if i % 19 == 0
#     score  = int(cents/100) "." two-digit(cents % 100), cents = s4 % 10000;
#              "N/A" if i % 23 == 0
#     joined = "%04d-%02d-%02d" of (2020 + i%5, 1 + i%12, 1 + i%28)
#     notes  = NOTES[s5 % 16], blank if i % 31 == 0
#   - No field contains a comma, quote or newline: no CSV quoting.
#   - Lists are ;-separated for awk's split() because several entries
#     contain spaces (awk arrays are 1-based; the Rust code is 0-based,
#     hence the + 1 on every index below).
#
# Requires: bash, POSIX awk. No python, no node.

set -euo pipefail

cd "$(dirname "$0")"
OUT_DIR="${1:-data}"
mkdir -p "$OUT_DIR"

# generate <rows> <outfile>
generate() {
    local rows="$1" out="$2"
    awk -v N="$rows" '
        function rnd() {
            state = (48271 * state) % 2147483647
            return state
        }
        BEGIN {
            state = 123456789
            nfirst  = split("james;mary;robert;patricia;john;jennifer;michael;lindsey;david;elizabeth;william;barbara;richard;susan;joseph;jessica;thomas;sarah;charles;karen;christopher;lisa;daniel;nancy;matthew;betty;anthony;margaret;mark;sandra;donald;ashley;steven;kimberly;paul;emily;andrew;donna;joshua;michelle", FIRST, ";")
            nlast   = split("smith;johnson;williams;brown;jones;garcia;miller;davis;rodriguez;martinez;hernandez;lopez;gonzalez;wilson;anderson;thomas;taylor;moore;jackson;martin;lee;perez;thompson;white;harris;sanchez;clark;ramirez;lewis;robinson;walker;young;allen;king;wright;scott;torres;nguyen;hill;flores", LAST, ";")
            ncities = split("new york;los angeles;chicago;houston;phoenix;philadelphia;san antonio;san diego;dallas;austin;seattle;denver", CITIES, ";")
            nnotes  = split("ok;needs review;duplicate;call back;urgent;paid;pending;shipped;returned;vip;new;legacy;test;sample;archive;misc", NOTES, ";")

            print "id,name,email,city,age,score,joined,notes"
            for (i = 1; i <= N; i++) {
                s1 = rnd(); s2 = rnd(); s3 = rnd(); s4 = rnd(); s5 = rnd()

                name = FIRST[(s1 % nfirst) + 1] " " LAST[(int(s1 / nfirst) % nlast) + 1]
                if (i % 17 == 0) {
                    name = ""
                } else {
                    if (i % 13 == 0) name = "  " name " "
                    if (i % 11 == 0) name = toupper(name)
                }

                email = (i % 37 == 0) ? "" : ("user" i "@example.com")
                city  = (i % 29 == 0) ? "" : CITIES[(s2 % ncities) + 1]
                age   = (i % 19 == 0) ? "" : sprintf("%d", 18 + (s3 % 73))

                cents = s4 % 10000
                score = (i % 23 == 0) ? "N/A" : sprintf("%d.%02d", int(cents / 100), cents % 100)

                joined = sprintf("%04d-%02d-%02d", 2020 + (i % 5), 1 + (i % 12), 1 + (i % 28))
                notes  = (i % 31 == 0) ? "" : NOTES[(s5 % nnotes) + 1]

                printf "%d,%s,%s,%s,%s,%s,%s,%s\n", i, name, email, city, age, score, joined, notes
            }
        }
    ' > "$out"

    # Self-check: header + exactly N data rows.
    local lines
    lines=$(wc -l < "$out")
    if [ "$lines" -ne $((rows + 1)) ]; then
        echo "ERROR: $out has $lines lines, expected $((rows + 1))" >&2
        exit 1
    fi
    echo "wrote $out ($rows data rows)" >&2
}

generate 10000    "$OUT_DIR/customers_10k.csv"
generate 100000   "$OUT_DIR/customers_100k.csv"
generate 1000000  "$OUT_DIR/customers_1m.csv"
