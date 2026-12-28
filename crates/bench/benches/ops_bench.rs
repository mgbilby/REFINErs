//! Benchmark: refiners-core grid-operation modules landed via the external
//! module batches — case.rs, cast.rs, fill.rs, replace.rs, merge.rs,
//! split.rs, search.rs, dedup.rs, join.rs.
//!
//! Context: these are pure grid transforms with NO history Operation
//! variants (grep of history.rs: zero hits), so they get their own
//! target rather than history_bench groups — the same reasoning as
//! sort_bench. The multi-group single-target structure mirrors
//! import_bench (9 groups). sort.rs itself is covered by sort_bench.
//!
//! Scale caps: all grid-MATERIALIZING ops
//! are capped at 10K/100K rows, mirroring the approved
//! sort_rows_materialized cap — memory safety on this 7 GB host takes
//! precedence. DIVERGENCE NOTED: history_bench benches materializing
//! ops at 1M (History::execute by-value clone precedent); this target
//! deliberately does not follow that precedent. Read-only ops
//! (search_rows, find_duplicates) run at datagen::SIZES
//! (10K/100K/1M) with sample_size(10) per the judgment_facets
//! precedent.
//!
//! Cases (fixtures all from existing datagen — no new generators):
//! - `ops_case` — to_uppercase / to_lowercase / to_titlecase on
//!   COL_NAME (materializing).
//! - `ops_cast` — cast_column: COL_SCORE -> Number with
//!   OnCastError::Null (the "N/A" strings i%23 exercise the error
//!   path); COL_AGE -> String (materializing; cast_column clones the
//!   grid internally).
//! - `ops_fill` — fill_empty on COL_AGE (Null blanks i%19): FillDown
//!   and ColumnMean strategies (materializing).
//! - `ops_replace` — find_replace: literal case-insensitive
//!   "smith"->"smithy" on COL_NAME; regex "^user(\\d+)@example\\.com$"
//!   on COL_EMAIL (replace.rs compiles the pattern ONCE up front at
//!   :106 — no per-cell compile there). Materializing (grid.clone()).
//! - `ops_merge` — merge_columns [COL_NAME, COL_CITY] with ", "
//!   (materializing).
//! - `ops_split` — split_column COL_EMAIL on "@": guess_cell_type=true
//!   variant (exercises the guess_type parse attempts) and
//!   remove_original=true variant (materializing).
//! - `ops_search` — search_rows (READ-ONLY, SIZES): Contains "smith"
//!   across all columns, MatchScope::Any; Regex mode "^user\\d+@" on
//!   COL_EMAIL. HONEST-COST NOTE: search.rs recompiles the regex pattern
//!   PER CELL (search.rs:102-107) — the regex case measures that real
//!   cost shape, unlike replace.rs. filter_rows (materializing,
//!   10K/100K) with the Contains params.
//! - `ops_dedup` — find_duplicates (READ-ONLY, SIZES): key_columns
//!   [COL_CITY] (duplicate-heavy: 12 groups of ~N/12 rows each;
//!   dedup.rs treats null as a valid key component, unlike join keys)
//!   and key_columns [] (full-row, mostly-unique path — COL_ID makes
//!   every row distinct). deduplicate [COL_CITY] (materializing,
//!   10K/100K).
//! - `ops_join` — cross_grid_join (materializing, 10K/100K unless
//!   noted): inner join on COL_ID left N x right N (unique sequential
//!   Number keys, 1:1 matches, output N rows); left join left N x
//!   right N/2 (upper half unmatched -> null path; join.rs never
//!   indexes null/error keys, SQL semantics); many-to-many inner join
//!   on COL_CITY at 1K x 1K ONLY (~83K output rows, under
//!   MAX_JOIN_OUTPUT_ROWS = 1M). The 10K x 10K many-to-many case is
//!   deliberately OUT: ~8.3M output rows would exceed the cap and
//!   error (join.rs:267-270 cross-product guard).
//!
//! Construction note (approved): non-Copy params (SearchMode::Regex,
//! FillStrategy) are constructed OUTSIDE the bench closures and
//! captured by reference — the sort_bench `keys` pattern. Join cases
//! capture the right-side grid and params by reference the same way
//! (bench_with_input takes one input; the second grid is captured).
//!
//! Throughput: rows/sec (Throughput::Elements) on all grid cases; the
//! many-to-many join case counts LEFT-side rows (output volume ~83x
//! that, documented above).
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench ops_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{
    cast_column, cross_grid_join, deduplicate, fill_empty, filter_rows, find_duplicates,
    find_replace, merge_columns, search_rows, split_column, to_lowercase, to_titlecase,
    to_uppercase, CastParams, CastTarget, CrossGridJoinParams, DuplicateParams, FillParams,
    FillStrategy, JoinType, MatchScope, MergeColumnsParams, OnCastError, ReplaceMode,
    ReplaceParams, SearchMode, SearchParams, SplitColumnParams,
};

/// Materializing-op scales (approved cap; see header).
const MAT_SIZES: [usize; 2] = [10_000, 100_000];

fn bench_ops(c: &mut Criterion) {
    // ----- case conversion (materializing) -----
    // E0499 rule: each group below is finished before the next is
    // created — no two live groups from the same &mut Criterion.
    let mut case_group = c.benchmark_group("ops_case");
    case_group.sample_size(10);
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        case_group.throughput(Throughput::Elements(rows as u64));
        case_group.bench_with_input(BenchmarkId::new("to_uppercase", rows), &grid, |b, g| {
            b.iter(|| to_uppercase(g, datagen::COL_NAME).unwrap())
        });
        case_group.bench_with_input(BenchmarkId::new("to_lowercase", rows), &grid, |b, g| {
            b.iter(|| to_lowercase(g, datagen::COL_NAME).unwrap())
        });
        case_group.bench_with_input(BenchmarkId::new("to_titlecase", rows), &grid, |b, g| {
            b.iter(|| to_titlecase(g, datagen::COL_NAME).unwrap())
        });
    }
    case_group.finish();

    // ----- cast (materializing; params constructed outside closures) -----
    let mut cast_group = c.benchmark_group("ops_cast");
    cast_group.sample_size(10);
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        let score_to_number = CastParams {
            column: datagen::COL_SCORE,
            target: CastTarget::Number,
            on_error: OnCastError::Null,
        };
        let age_to_string = CastParams {
            column: datagen::COL_AGE,
            target: CastTarget::String,
            on_error: OnCastError::KeepOriginal,
        };
        cast_group.throughput(Throughput::Elements(rows as u64));
        cast_group.bench_with_input(BenchmarkId::new("score_to_number", rows), &grid, |b, g| {
            b.iter(|| cast_column(g, &score_to_number).unwrap())
        });
        cast_group.bench_with_input(BenchmarkId::new("age_to_string", rows), &grid, |b, g| {
            b.iter(|| cast_column(g, &age_to_string).unwrap())
        });
    }
    cast_group.finish();

    // ----- fill (materializing) -----
    let mut fill_group = c.benchmark_group("ops_fill");
    fill_group.sample_size(10);
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        let fill_down = FillParams {
            column: datagen::COL_AGE,
            strategy: FillStrategy::FillDown,
            treat_blank_strings_as_empty: true,
        };
        let fill_mean = FillParams {
            column: datagen::COL_AGE,
            strategy: FillStrategy::ColumnMean,
            treat_blank_strings_as_empty: true,
        };
        fill_group.throughput(Throughput::Elements(rows as u64));
        fill_group.bench_with_input(BenchmarkId::new("fill_down_age", rows), &grid, |b, g| {
            b.iter(|| fill_empty(g, &fill_down).unwrap())
        });
        fill_group.bench_with_input(BenchmarkId::new("fill_mean_age", rows), &grid, |b, g| {
            b.iter(|| fill_empty(g, &fill_mean).unwrap())
        });
    }
    fill_group.finish();

    // ----- find/replace (materializing) -----
    let mut replace_group = c.benchmark_group("ops_replace");
    replace_group.sample_size(10);
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        let literal = ReplaceParams {
            search: "smith".to_string(),
            replace: "smithy".to_string(),
            columns: vec![datagen::COL_NAME],
            mode: ReplaceMode::Literal,
            case_insensitive: true,
            first_only: false,
            include_errors: false,
        };
        let regex = ReplaceParams {
            search: "^user(\\d+)@example\\.com$".to_string(),
            replace: "u$1@example.com".to_string(),
            columns: vec![datagen::COL_EMAIL],
            mode: ReplaceMode::Regex,
            case_insensitive: false,
            first_only: false,
            include_errors: false,
        };
        replace_group.throughput(Throughput::Elements(rows as u64));
        replace_group.bench_with_input(BenchmarkId::new("literal_name", rows), &grid, |b, g| {
            b.iter(|| find_replace(g, &literal).unwrap())
        });
        replace_group.bench_with_input(BenchmarkId::new("regex_email", rows), &grid, |b, g| {
            b.iter(|| find_replace(g, &regex).unwrap())
        });
    }
    replace_group.finish();

    // ----- merge columns (materializing) -----
    let mut merge_group = c.benchmark_group("ops_merge");
    merge_group.sample_size(10);
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        let params = MergeColumnsParams {
            columns: vec![datagen::COL_NAME, datagen::COL_CITY],
            delimiter: ", ".to_string(),
            output_column_name: "name_city".to_string(),
            remove_sources: false,
        };
        merge_group.throughput(Throughput::Elements(rows as u64));
        merge_group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, g| {
            b.iter(|| merge_columns(g, &params).unwrap())
        });
    }
    merge_group.finish();

    // ----- split column (materializing) -----
    let mut split_group = c.benchmark_group("ops_split");
    split_group.sample_size(10);
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        let guess_types = SplitColumnParams {
            column: datagen::COL_EMAIL,
            delimiter: "@".to_string(),
            remove_original: false,
            guess_cell_type: true,
            max_columns: None,
            column_name_prefix: None,
        };
        let remove_source = SplitColumnParams {
            column: datagen::COL_EMAIL,
            delimiter: "@".to_string(),
            remove_original: true,
            guess_cell_type: false,
            max_columns: None,
            column_name_prefix: None,
        };
        split_group.throughput(Throughput::Elements(rows as u64));
        split_group.bench_with_input(BenchmarkId::new("email_guess_types", rows), &grid, |b, g| {
            b.iter(|| split_column(g, &guess_types).unwrap())
        });
        split_group.bench_with_input(BenchmarkId::new("email_remove_source", rows), &grid, |b, g| {
            b.iter(|| split_column(g, &remove_source).unwrap())
        });
    }
    split_group.finish();

    // ----- search (read-only at SIZES; filter_rows materializing) -----
    // Closure-capture note (standing pre-report check): loop binding is
    // `rows`; params binding is `params`; no binding is named `a` or
    // `b`; Bencher params stay `b` used only as `b.iter(...)`.
    let mut search_group = c.benchmark_group("ops_search");
    search_group.sample_size(10);
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let contains_all = SearchParams {
            query: "smith".to_string(),
            columns: vec![],
            mode: SearchMode::Contains,
            scope: MatchScope::Any,
            limit: None,
        };
        let regex_email = SearchParams {
            query: "^user\\d+@".to_string(),
            columns: vec![datagen::COL_EMAIL],
            mode: SearchMode::Regex("^user\\d+@".to_string()),
            scope: MatchScope::Any,
            limit: None,
        };
        search_group.throughput(Throughput::Elements(rows as u64));
        search_group.bench_with_input(BenchmarkId::new("contains_all_cols", rows), &grid, |b, g| {
            b.iter(|| search_rows(g, &contains_all).unwrap())
        });
        search_group.bench_with_input(BenchmarkId::new("regex_email", rows), &grid, |b, g| {
            b.iter(|| search_rows(g, &regex_email).unwrap())
        });
    }
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        let contains_all = SearchParams {
            query: "smith".to_string(),
            columns: vec![],
            mode: SearchMode::Contains,
            scope: MatchScope::Any,
            limit: None,
        };
        search_group.throughput(Throughput::Elements(rows as u64));
        search_group.bench_with_input(BenchmarkId::new("filter_contains", rows), &grid, |b, g| {
            b.iter(|| filter_rows(g, &contains_all).unwrap())
        });
    }
    search_group.finish();

    // ----- dedup (find_duplicates read-only at SIZES; deduplicate materializing) -----
    let mut dedup_group = c.benchmark_group("ops_dedup");
    dedup_group.sample_size(10);
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let city_keys = DuplicateParams {
            key_columns: vec![datagen::COL_CITY],
        };
        let full_row = DuplicateParams { key_columns: vec![] };
        dedup_group.throughput(Throughput::Elements(rows as u64));
        dedup_group.bench_with_input(BenchmarkId::new("find_city_keys", rows), &grid, |b, g| {
            b.iter(|| find_duplicates(g, &city_keys).unwrap())
        });
        dedup_group.bench_with_input(BenchmarkId::new("find_full_row", rows), &grid, |b, g| {
            b.iter(|| find_duplicates(g, &full_row).unwrap())
        });
    }
    for rows in MAT_SIZES {
        let grid = datagen::generate_grid(rows);
        let city_keys = DuplicateParams {
            key_columns: vec![datagen::COL_CITY],
        };
        dedup_group.throughput(Throughput::Elements(rows as u64));
        dedup_group.bench_with_input(BenchmarkId::new("deduplicate_city", rows), &grid, |b, g| {
            b.iter(|| deduplicate(g, &city_keys).unwrap())
        });
    }
    dedup_group.finish();

    // ----- cross-grid join (materializing; second grid captured by ref) -----
    let mut join_group = c.benchmark_group("ops_join");
    join_group.sample_size(10);
    for rows in MAT_SIZES {
        let left = datagen::generate_grid(rows);
        let right = datagen::generate_grid(rows);
        let inner_id = CrossGridJoinParams {
            left_key_column: datagen::COL_ID,
            right_key_column: datagen::COL_ID,
            join_type: JoinType::Inner,
            right_column_prefix: Some("right_".to_string()),
        };
        join_group.throughput(Throughput::Elements(rows as u64));
        join_group.bench_with_input(BenchmarkId::new("inner_id", rows), &left, |b, g| {
            b.iter(|| cross_grid_join(g, &right, &inner_id).unwrap())
        });
    }
    for rows in MAT_SIZES {
        let left = datagen::generate_grid(rows);
        let right = datagen::generate_grid(rows / 2);
        let left_partial = CrossGridJoinParams {
            left_key_column: datagen::COL_ID,
            right_key_column: datagen::COL_ID,
            join_type: JoinType::Left,
            right_column_prefix: Some("right_".to_string()),
        };
        join_group.throughput(Throughput::Elements(rows as u64));
        join_group.bench_with_input(BenchmarkId::new("left_partial", rows), &left, |b, g| {
            b.iter(|| cross_grid_join(g, &right, &left_partial).unwrap())
        });
    }
    {
        // Many-to-many on COL_CITY at 1K x 1K ONLY (~83K output rows,
        // under MAX_JOIN_OUTPUT_ROWS = 1M; 10K x 10K would exceed the
        // cap and error — see header). Throughput
        // counts left-side rows.
        let left = datagen::generate_grid(1_000);
        let right = datagen::generate_grid(1_000);
        let many_to_many = CrossGridJoinParams {
            left_key_column: datagen::COL_CITY,
            right_key_column: datagen::COL_CITY,
            join_type: JoinType::Inner,
            right_column_prefix: Some("right_".to_string()),
        };
        join_group.throughput(Throughput::Elements(1_000));
        join_group.bench_with_input(BenchmarkId::new("many_to_many_city", 1_000), &left, |b, g| {
            b.iter(|| cross_grid_join(g, &right, &many_to_many).unwrap())
        });
    }
    join_group.finish();
}

criterion_group!(benches, bench_ops);
criterion_main!(benches);
