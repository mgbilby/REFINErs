//! Benchmark: SPARQL SELECT parse cost via
//! `refiners_core::parse_select_query` (parse-only layer built on
//! `spargebra`; no endpoint, no
//! federation, SELECT-only).
//!
//! Case shapes: each query string is copied verbatim from sparql.rs's
//! own test suite, except `prefix_select_star`, which composes two
//! verbatim-proven features (PREFIX prologue scanning and `SELECT *`
//! expansion) into one query — it is the one composed shape and is
//! flagged as such; the verbatim `prefix_select` and `select_star`
//! cases cover both features independently, so a failure of the
//! composed shape would not leave either feature unbenched.
//!
//! These are micro benchmarks: parse cost is microseconds per query,
//! so the group uses a modest sample count and reports throughput in
//! query bytes so shapes are comparable in the report. Query text is
//! far below `MAX_SPARQL_QUERY_BYTES` (64 KiB), so the budget check
//! never binds.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refiners_core::parse_select_query;
use refiners_core::sparql_to_sql;

/// (bench name, query) pairs.
const QUERIES: &[(&str, &str)] = &[
    ("simple_select", "SELECT ?s ?p ?o WHERE { ?s ?p ?o . }"),
    (
        "multi_pattern",
        "SELECT ?s WHERE { ?s <http://ex.org/p> ?o . ?s <http://ex.org/q> \"lit\" }",
    ),
    (
        "optional_filter",
        "SELECT ?s WHERE { ?s ?p ?o . OPTIONAL { ?s ?p2 ?o2 } FILTER(regex(?o, \"^A\")) }",
    ),
    (
        "property_path",
        "SELECT ?s WHERE { ?s <http://ex.org/p>* ?o }",
    ),
    // Composed shape (see the module docs): PREFIX prologue + SELECT *.
    (
        "prefix_select_star",
        "PREFIX ex: <http://ex.org/> SELECT * WHERE { ?s ex:p ?o }",
    ),
    (
        "prefix_select",
        "PREFIX ex: <http://ex.org/> SELECT ?s WHERE { ?s ex:p ?o }",
    ),
    ("select_star", "SELECT * WHERE { ?s ?p ?o }"),
];

/// SQL translation query shapes (covering basic triple patterns,
/// FILTER, and OPTIONAL). Every query is copied verbatim from
/// `sparql.rs`'s translation tests, which `.unwrap()` them.
const TRANSLATE_QUERIES: &[(&str, &str)] = &[
    (
        "sql_simple",
        "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o }",
    ),
    (
        "sql_two_pattern_join",
        "SELECT ?s ?x WHERE { ?s <http://ex.org/p1> ?o . ?o <http://ex.org/p2> ?x }",
    ),
    (
        "sql_sequence_path",
        "SELECT ?s ?o WHERE { ?s <http://ex.org/p>/<http://ex.org/q> ?o }",
    ),
    (
        "sql_distinct_limit",
        "SELECT DISTINCT ?s WHERE { ?s ?p ?o } LIMIT 10 OFFSET 5",
    ),
    // ----- FILTER and OPTIONAL shapes -----
    (
        "sql_filter_regex",
        "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o FILTER(regex(?o, \"^A\")) }",
    ),
    (
        "sql_filter_comparison",
        "SELECT ?s WHERE { ?s ?p ?o FILTER(?o > 30) }",
    ),
    (
        "sql_optional_single",
        "SELECT ?s ?o WHERE { ?s <http://ex.org/p> ?o OPTIONAL { ?s <http://ex.org/p2> ?o2 } }",
    ),
    (
        "sql_optional_inner_filter",
        "SELECT ?s ?o2 WHERE { ?s <http://ex.org/p> ?o OPTIONAL { ?s <http://ex.org/p2> ?o2 FILTER(?o2 != \"x\") } }",
    ),
];

/// Aggregate query shapes (COUNT with GROUP BY). Every query is copied
/// verbatim from `sparql.rs`'s aggregate tests, which `.unwrap()` them.
/// Both global-COUNT variants are
/// included because they exercise distinct inner-projection paths
/// (the var version projects the column; the star version projects
/// the documented `NULL AS "_sparql_row"` dummy). Written against the
/// current `sparql_to_sql` API.
const AGGREGATE_QUERIES: &[(&str, &str)] = &[
    (
        "agg_global_count_var",
        "SELECT (COUNT(?o) AS ?c) WHERE { ?s ?p ?o }",
    ),
    (
        "agg_global_count_star",
        "SELECT (COUNT(*) AS ?c) WHERE { ?s ?p ?o }",
    ),
    (
        "agg_group_by_count",
        "SELECT ?dept (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept } GROUP BY ?dept",
    ),
    (
        "agg_count_distinct",
        "SELECT (COUNT(DISTINCT ?o) AS ?c) WHERE { ?s ?p ?o }",
    ),
    (
        "agg_multi_key_group_by",
        "SELECT ?dept ?role (COUNT(?s) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept . ?s <http://ex.org/q> ?role } GROUP BY ?dept ?role",
    ),
    (
        "agg_with_optional",
        "SELECT ?dept (COUNT(?o) AS ?cnt) WHERE { ?s <http://ex.org/p> ?dept OPTIONAL { ?s <http://ex.org/q> ?o } } GROUP BY ?dept",
    ),
];

fn bench_sparql(c: &mut Criterion) {
    let mut group = c.benchmark_group("sparql_parse_select");
    group.sample_size(30);
    for &(name, query) in QUERIES {
        group.throughput(Throughput::Bytes(query.len() as u64));
        group.bench_function(name, |b| {
            b.iter(|| parse_select_query(query).unwrap())
        });
    }
    group.finish();

    // ----- SQL translation -----
    // Translation cost (parse + peel + translate), not just parse.
    // Shapes are taken from `sparql.rs`'s translation tests
    // (see `TRANSLATE_QUERIES`), using `sparql_to_sql`.
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `name`/`query`; no binding is named `a` or `b`; Bencher
    // params stay `b` and are used only as `b.iter(...)`. Ids use the
    // sql_* prefix inside their own "sparql_to_sql" group — no
    // collision with the "sparql_parse_select" group's names.
    {
        let mut group = c.benchmark_group("sparql_to_sql");
        group.sample_size(30);
        for &(name, query) in TRANSLATE_QUERIES {
            group.throughput(Throughput::Bytes(query.len() as u64));
            group.bench_function(name, |b| {
                b.iter(|| sparql_to_sql(query).unwrap())
            });
        }
        group.finish();
    }

    // ----- Parse cost vs input size (appended group; every existing
    // case above is byte-identical) -----
    // Data for the MAX_SPARQL_QUERY_BYTES (64 KiB) cap discussion:
    // parse_select_query cost as the query text grows (~1KB / ~4KB /
    // ~16KB), built programmatically by sized_query() with many triple
    // patterns sharing the ?s subject. Ids are the ACTUAL byte lengths
    // (from_parameter(query.len())), so the criterion report shows cost
    // per real input size. 16KB is a quarter of the cap; the cap itself
    // is not benched — a 64KiB query would dominate the group's runtime
    // for margin only.
    //
    // Closure-capture note (standing pre-report check): loop binding is
    // `target`; the built `query` is passed as bench input; no binding
    // is named `a` or `b`; Bencher params stay `b` and are used only as
    // `b.iter(...)`. from_parameter ids are the actual byte lengths —
    // distinct by construction (different magnitudes).
    {
        let mut group = c.benchmark_group("sparql_parse_size_scaling");
        group.sample_size(30);
        for target in [1_000usize, 4_000, 16_000] {
            let query = sized_query(target);
            group.throughput(Throughput::Bytes(query.len() as u64));
            group.bench_with_input(BenchmarkId::from_parameter(query.len()), &query, |b, q| {
                b.iter(|| parse_select_query(q).unwrap())
            });
        }
        group.finish();
    }

    // ----- Aggregates -----
    // Aggregate translation cost (parse + peel + translate including
    // the subquery shape); shapes taken from `sparql.rs`'s aggregate
    // tests (see `AGGREGATE_QUERIES`).
    //
    // Borrow check (standing checks, E0499 lesson): this block is
    // self-contained — agg_group is created AND finished inside the
    // block scope, and every earlier group in this fn (parse at fn
    // level, to_sql and size-scaling in their own blocks) has already
    // been finished, so no two criterion groups are ever live
    // simultaneously from the same &mut Criterion. `agg_group` naming
    // per main-session ruling.
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `name`/`query`; no binding is named `a` or `b`; Bencher
    // params stay `b` and are used only as `b.iter(...)`. Labels use
    // the agg_* prefix inside their own "sparql_to_sql_aggregates"
    // group namespace — no collision with the other groups' names.
    {
        let mut agg_group = c.benchmark_group("sparql_to_sql_aggregates");
        agg_group.sample_size(30);
        for &(name, query) in AGGREGATE_QUERIES {
            agg_group.throughput(Throughput::Bytes(query.len() as u64));
            agg_group.bench_function(name, |b| {
                b.iter(|| sparql_to_sql(query).unwrap())
            });
        }
        agg_group.finish();
    }
}

criterion_group!(benches, bench_sparql);
criterion_main!(benches);

/// Builds a SELECT query of roughly `target_bytes` with many triple
/// patterns (appended helper for the size-scaling group). Patterns
/// share the `?s` subject and use distinct constant predicates and
/// object variables, so the text grows linearly with pattern count;
/// the loop overshoots the target by at most one pattern (~30 bytes).
/// Parse-only input: parse_select_query accepts any valid SELECT, so
/// no translation-support constraints apply here.
fn sized_query(target_bytes: usize) -> String {
    let mut query = String::from("SELECT ?s WHERE { ");
    let mut i = 0usize;
    while query.len() < target_bytes {
        query.push_str(&format!("?s <http://ex.org/p{}> ?o{} . ", i, i));
        i += 1;
    }
    query.push('}');
    query
}
