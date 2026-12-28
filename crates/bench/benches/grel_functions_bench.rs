//! Benchmark: per-function GREL evaluation cost via
//! `refiners_core::transform_column` over a 10K-row generated grid.
//!
//! Coverage model: refiners-core's GREL surface registers 111 unique
//! function names across 489 `register_fn` sites (mostly overloads).
//! Benching all 111 would be boilerplate noise; this target benches 40
//! representative functions in 8 categories (string, dates, arrays,
//! regex, phonetic, math, type/null predicates, JSON/URI) — enough for
//! side-by-side attribution against OpenRefine at the milestone and for
//! regression spotting, not completeness theatre. Controls
//! (if/forEach/...) and expression-level costs live in grel_bench /
//! grel_expr_bench; raw phonetic encoder throughput lives in
//! keyer_bench (the phonetic cases here measure the GREL wrapper
//! overhead only).
//!
//! Honest-cost caveats (same as grel_bench):
//! - the rhai `Engine` is built once per `transform_column` call, but
//!   the expression is re-parsed for every row;
//! - regex literals are compiled at evaluation time (a documented
//!   deviation from OpenRefine's parse-time compilation), so the regex
//!   cases measure compile + execute.
//!
//! Every expression was hand-traced against the function registry to be
//! error-free on every row of its column (`transform_column`'s default
//! `OnError` is fail-fast, so one bad row would panic the bench):
//! chained calls rely on the registry's null-propagation `()`
//! overloads, and cases that would error on null or non-numeric input
//! (math, toNumber, parseJson, parseUri) run on never-null columns
//! (id / joined). Array-valued intermediate results always terminate
//! in a scalar (join/length/sum) because arrays cannot be stored in
//! cells. `range_sum` and `epoch_to_date` include a row-varying term
//! (`+ value` / `value.round()`) so the expression is never
//! constant-foldable.
//!
//! Known surface gap: GREL `match` is not a function in this port (it
//! is a rhai reserved keyword, reachable only as the `cell.recon.match`
//! property path), so the regex category uses
//! find/partition/replace/split instead.

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::transform_column;

/// Dataset size for every case (single scale; see grel_bench for
/// multi-scale expression-level numbers).
const ROWS: usize = 10_000;

/// (bench name, expression, column) triples. Columns refer to the
/// datagen schema: COL_ID (never-null numbers), COL_NAME (strings +
/// nulls, some padded/uppercased), COL_JOINED (never-null YYYY-MM-DD
/// strings).
const CASES: &[(&str, &str, usize)] = &[
    // --- string heavy-hitters (COL_NAME; every chain link has a
    // null-propagation () overload) ---
    ("trim", "value.trim()", datagen::COL_NAME),
    ("to_lowercase", "value.toLowercase()", datagen::COL_NAME),
    ("to_uppercase", "value.toUppercase()", datagen::COL_NAME),
    ("replace_literal", "value.replace(\"e\", \"a\")", datagen::COL_NAME),
    ("split_join", "value.split(\" \").join(\"|\")", datagen::COL_NAME),
    ("smart_split", "value.smartSplit().join(\"|\")", datagen::COL_NAME),
    ("substring", "value.substring(0, 3)", datagen::COL_NAME),
    ("index_of", "value.indexOf(\" \")", datagen::COL_NAME),
    ("contains", "value.contains(\"smith\")", datagen::COL_NAME),
    ("length", "value.length()", datagen::COL_NAME),
    ("normalize", "value.normalize()", datagen::COL_NAME),
    ("escape_url", "value.escape(\"url\")", datagen::COL_NAME),
    // --- dates (COL_JOINED: never-null YYYY-MM-DD strings, proven
    // toDate input format) ---
    ("to_date", "value.toDate()", datagen::COL_JOINED),
    (
        "date_part",
        "value.toDate().datePart(\"year\")",
        datagen::COL_JOINED,
    ),
    (
        "date_diff",
        "value.toDate().diff(toDate(\"2020-01-01\"), \"days\")",
        datagen::COL_JOINED,
    ),
    (
        "date_to_string",
        "value.toDate().toString()",
        datagen::COL_JOINED,
    ),
    (
        "epoch_to_date",
        "timeSinceUnixEpochToDate(value.round()).toString()",
        datagen::COL_ID,
    ),
    // --- arrays (scalar-ending; null-safe chains; zip runs on
    // COL_JOINED because its () overloads do not cover a ((), ())
    // call, and COL_JOINED is never null) ---
    ("sort", "value.split(\" \").sort().join(\"|\")", datagen::COL_NAME),
    (
        "uniques",
        "value.split(\" \").uniques().join(\"|\")",
        datagen::COL_NAME,
    ),
    (
        "slice",
        "value.split(\" \").slice(0, 1).join(\"|\")",
        datagen::COL_NAME,
    ),
    (
        "in_array",
        "value.split(\" \").inArray(\"smith\")",
        datagen::COL_NAME,
    ),
    (
        "zip",
        "value.split(\"-\").zip(value.split(\"-\")).length()",
        datagen::COL_JOINED,
    ),
    ("range_sum", "range(1, 10).sum() + value", datagen::COL_ID),
    // --- regex (compiled at eval time; find/partition are infallible
    // on no-match, replace/split never error) ---
    ("find_regex", "value.find(/[a-z]+/).join(\",\")", datagen::COL_NAME),
    (
        "partition_regex",
        "value.partition(/ /).join(\"|\")",
        datagen::COL_NAME,
    ),
    (
        "replace_regex",
        "value.replace(/[aeiou]/, \"*\")",
        datagen::COL_NAME,
    ),
    ("split_regex", "value.split(/ /).join(\"|\")", datagen::COL_NAME),
    // --- phonetic (GREL wrapper overhead only; raw encoder
    // throughput is keyer_bench) ---
    (
        "phonetic_metaphone3",
        "value.phonetic(\"metaphone3\")",
        datagen::COL_NAME,
    ),
    ("fingerprint", "value.fingerprint()", datagen::COL_NAME),
    // --- math (COL_ID: never-null numbers; FLOAT overloads verified
    // for round/floor/pow/mod) ---
    ("round", "value.round()", datagen::COL_ID),
    ("floor", "value.floor()", datagen::COL_ID),
    ("pow", "value.pow(2)", datagen::COL_ID),
    ("mod", "value.mod(2)", datagen::COL_ID),
    // --- type / null predicates (Dynamic receivers accept any value
    // including null) ---
    ("is_blank", "value.isBlank()", datagen::COL_NAME),
    ("is_null", "value.isNull()", datagen::COL_NAME),
    ("to_number", "value.toNumber()", datagen::COL_ID),
    ("type", "value.type()", datagen::COL_NAME),
    // --- JSON / URI (COL_ID: never-null; value.toString() renders
    // finite floats as valid JSON numbers, and the concatenated URI is
    // always well-formed) ---
    ("parse_json", "parseJson(value.toString())", datagen::COL_ID),
    ("jsonize", "value.jsonize()", datagen::COL_ID),
    (
        "parse_uri",
        "parseUri(\"http://example.org/\" + value.toString()).path",
        datagen::COL_ID,
    ),
];

fn bench_grel_functions(c: &mut Criterion) {
    // Setup (generation + import) is outside the timed routines.
    let grid = datagen::generate_grid(ROWS);
    let mut group = c.benchmark_group("grel_functions");
    group.sample_size(10);
    group.throughput(Throughput::Elements(ROWS as u64));
    for &(name, expr, col) in CASES {
        group.bench_function(name, |bencher| {
            bencher.iter(|| transform_column(&grid, col, expr).unwrap())
        });
    }
    group.finish();
}

criterion_group!(benches, bench_grel_functions);
criterion_main!(benches);
