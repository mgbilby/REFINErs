//! Benchmark: the pure reconciliation-client paths in `refiners-core`
//! (`recon.rs` / `recon_client.rs`) — service manifest parsing, reconcile
//! query building, response parsing, candidate scoring and form
//! encoding.
//!
//! No network calls: `fetch_manifest` / `reconcile_column` (the
//! `ReconTransport` paths) are deliberately excluded; everything timed
//! here is a pure function over in-memory data.
//!
//! Sizes are kept modest for the development machine (4 cores, 7 GB
//! RAM): query building and response parsing top out at 100K
//! rows/entries because each timed iteration materializes a large
//! `serde_json` tree; the recon-annotated grid tops out at 100K cells
//! because every annotated cell carries a cloned candidate list. Form
//! encoding/decoding runs at 1K / 10K / 100K rows — the 100K case
//! reproduces the triage smoke number for `form_encode`.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench recon_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{
    best_score_facet, build_query_batch, form_decode, form_encode, parse_response_batch,
    QueryOptions, Recon, ReconCandidate, ServiceManifest,
};
use serde_json::{json, Value};

/// A realistic service manifest (spec §3.1) with the optional fields
/// the parser exercises: versions, defaultTypes (object form), view.
fn manifest_value() -> Value {
    json!({
        "name": "Bench Recon Service",
        "identifierSpace": "http://bench.example/id/",
        "schemaSpace": "http://bench.example/schema/",
        "versions": ["v0.1", "v0.2"],
        "defaultTypes": [
            {"id": "Q5", "name": "human"},
            {"id": "Q515", "name": "city"}
        ],
        "view": {"url": "http://bench.example/view/{{id}}"}
    })
}

/// A synthesize reconcile response (spec §4.2): `entries` queries keyed
/// `q{ i }`, each with three scored candidates.
fn response_value(entries: usize) -> Value {
    let mut obj = serde_json::Map::new();
    for i in 0..entries {
        obj.insert(
            format!("q{i}"),
            json!({"result": [
                {"id": format!("Q{i}"), "name": format!("entity {i}"), "types": ["Q5"], "score": 100.0},
                {"id": format!("Q{}", i + 1), "name": format!("other {i}"), "types": [], "score": 50.0},
                {"id": format!("Q{}", i + 2), "name": format!("third {i}"), "types": ["Q5"], "score": 10.0}
            ]}),
        );
    }
    Value::Object(obj)
}

/// A three-candidate recon used to annotate grid cells for the scoring
/// bench.
fn scoring_recon() -> Recon {
    Recon {
        candidates: vec![
            ReconCandidate {
                id: "Q1".to_string(),
                name: "top".to_string(),
                types: vec!["Q5".to_string()],
                score: 95.0,
            },
            ReconCandidate {
                id: "Q2".to_string(),
                name: "mid".to_string(),
                types: vec![],
                score: 60.0,
            },
            ReconCandidate {
                id: "Q3".to_string(),
                name: "low".to_string(),
                types: vec!["Q5".to_string()],
                score: 15.0,
            },
        ],
        service: "bench".to_string(),
        ..Default::default()
    }
}

fn bench_recon(c: &mut Criterion) {
    // ----- manifest parsing -----
    let mut group = c.benchmark_group("recon_manifest_parse");
    let value = manifest_value();
    group.bench_function("service_manifest_from_json", |b| {
        b.iter(|| ServiceManifest::from_json(&value, "http://bench.example/api").unwrap())
    });
    group.finish();

    // ----- query building over generated grids -----
    let mut group = c.benchmark_group("recon_build_query_batch");
    group.sample_size(10);
    let options = QueryOptions {
        type_id: Some("Q5".to_string()),
        limit: Some(3),
        type_strict: Some("should".to_string()),
        properties: vec![("P31".to_string(), datagen::COL_CITY)],
    };
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, grid| {
            b.iter(|| build_query_batch(grid, datagen::COL_NAME, &options).unwrap())
        });
    }
    group.finish();

    // ----- response parsing -----
    let mut group = c.benchmark_group("recon_parse_response_batch");
    group.sample_size(10);
    for entries in [1_000usize, 10_000, 100_000] {
        let value = response_value(entries);
        group.throughput(Throughput::Elements(entries as u64));
        group.bench_with_input(BenchmarkId::from_parameter(entries), &value, |b, value| {
            b.iter(|| parse_response_batch(value, "bench").unwrap())
        });
    }
    group.finish();

    // ----- candidate scoring over recon-annotated cells -----
    let mut group = c.benchmark_group("recon_candidate_scoring");
    group.sample_size(10);
    for rows in [10_000usize, 100_000] {
        let mut grid = datagen::generate_grid(rows);
        for i in 0..grid.len() {
            grid.row_mut(i)
                .unwrap()
                .get_mut(datagen::COL_NAME)
                .unwrap()
                .set_recon(Some(scoring_recon()));
        }
        group.bench_with_input(BenchmarkId::from_parameter(rows), &grid, |b, grid| {
            b.iter(|| best_score_facet(grid, datagen::COL_NAME).unwrap())
        });
    }
    group.finish();

    // ----- best-candidate selection over a large candidate list -----
    let mut group = c.benchmark_group("recon_best_candidate");
    let many = Recon {
        candidates: (0..100_000)
            .map(|i| ReconCandidate {
                id: format!("Q{i}"),
                name: format!("entity {i}"),
                types: vec![],
                score: (i % 1000) as f64,
            })
            .collect(),
        service: "bench".to_string(),
        ..Default::default()
    };
    group.bench_function("best_candidate_100k", |b| {
        b.iter(|| criterion::black_box(many.best_candidate()))
    });
    group.finish();

    // ----- form encoding over dataset text -----
    // Multiple scales (1K / 10K / 100K rows): the 100K case reproduces
    // the triage smoke number for form_encode (~42 ms / ~171 MiB/s at
    // 100K rows); the smaller scales show how per-call overhead and
    // throughput scale down. Decode is timed over the encoded form at
    // the same scales, with throughput measured in encoded bytes.
    const FORM_SIZES: [usize; 3] = [1_000, 10_000, 100_000];
    let mut group = c.benchmark_group("recon_form_encode");
    group.sample_size(10);
    for rows in FORM_SIZES {
        let csv = datagen::generate_csv(rows);
        group.throughput(Throughput::Bytes(csv.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &csv, |b, csv| {
            b.iter(|| form_encode(csv))
        });
    }
    group.finish();

    let mut group = c.benchmark_group("recon_form_decode");
    group.sample_size(10);
    for rows in FORM_SIZES {
        let csv = datagen::generate_csv(rows);
        let encoded = form_encode(&csv);
        group.throughput(Throughput::Bytes(encoded.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(rows), &encoded, |b, encoded| {
            b.iter(|| form_decode(encoded))
        });
    }
    group.finish();
}

criterion_group!(benches, bench_recon);
criterion_main!(benches);
