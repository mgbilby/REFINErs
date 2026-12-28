//! Benchmark: `refiners_core::import_marc` (importer.rs) over the
//! hand-built MARC fixtures in `datagen` (`generate_marc_iso2709` /
//! `generate_marc_xml` / `generate_marc_json` / `gzip_store`).
//!
//! Cases:
//! - `marc_iso2709` — ISO 2709 binary streaming import (the
//!   record-at-a-time reader path) at 1K / 10K / 100K records.
//! - `marc_iso2709_gzip` — the same records wrapped in a gzip member
//!   (stored deflate blocks), exercising the magic-byte sniff +
//!   bounded-decompression path, at 10K records. Stored blocks do not
//!   compress, so the gzip fixture is the same byte size as the plain
//!   one — comparing the two groups isolates the decode tax at equal
//!   input size.
//! - `marc_xml` / `marc_json` — whole-document MARCXML / MARC-in-JSON
//!   parses at 10K records (these readers parse whole documents into
//!   memory rather than streaming, so they top out lower).
//!
//! Every case is benched twice per size — once with
//! `Throughput::Elements` (records/sec) and once with
//! `Throughput::Bytes` (input bytes/sec; for the gzip case the
//! compressed input bytes) — under the BenchmarkIds `records` and
//! `bytes`, so the criterion report carries both units.
//!
//! Fixtures are generated once per size outside the timed routines;
//! only parsing + grid construction is timed. Sizes stay modest for
//! the development machine (4 cores, 7 GB RAM). All fixture records
//! carry the same four fields (001, 245$a, 245$c, 650$a), so the
//! imported grid has four columns and 100K records stay far inside
//! the importer's cell budget.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench marc_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{import_marc, MarcFormat, MarcOptions};

/// Benches `import_marc` over `data` at one size, twice: once with
/// records/sec throughput, once with input-bytes/sec.
fn bench_case(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    data: &[u8],
    records: usize,
    options: &MarcOptions,
) {
    group.throughput(Throughput::Elements(records as u64));
    group.bench_with_input(BenchmarkId::new("records", records), data, |b, data| {
        b.iter(|| import_marc(data, options).unwrap())
    });
    group.throughput(Throughput::Bytes(data.len() as u64));
    group.bench_with_input(BenchmarkId::new("bytes", records), data, |b, data| {
        b.iter(|| import_marc(data, options).unwrap())
    });
}

fn bench_marc(c: &mut Criterion) {
    // ----- ISO 2709 streaming -----
    let mut group = c.benchmark_group("marc_iso2709");
    group.sample_size(10);
    let options = MarcOptions::default();
    for records in [1_000usize, 10_000, 100_000] {
        let data = datagen::generate_marc_iso2709(records);
        bench_case(&mut group, &data, records, &options);
    }
    group.finish();

    // ----- gzipped ISO 2709 (sniff + bounded decode path) -----
    let mut group = c.benchmark_group("marc_iso2709_gzip");
    group.sample_size(10);
    const GZIP_RECORDS: usize = 10_000;
    let plain = datagen::generate_marc_iso2709(GZIP_RECORDS);
    let gz = datagen::gzip_store(&plain);
    bench_case(&mut group, &gz, GZIP_RECORDS, &options);
    group.finish();

    // ----- MARCXML whole-document -----
    let mut group = c.benchmark_group("marc_xml");
    group.sample_size(10);
    const TEXT_RECORDS: usize = 10_000;
    let text = datagen::generate_marc_xml(TEXT_RECORDS);
    let options = MarcOptions {
        format: MarcFormat::MarcXml,
        ..MarcOptions::default()
    };
    bench_case(&mut group, text.as_bytes(), TEXT_RECORDS, &options);
    group.finish();

    // ----- MARC-in-JSON whole-document -----
    let mut group = c.benchmark_group("marc_json");
    group.sample_size(10);
    let text = datagen::generate_marc_json(TEXT_RECORDS);
    let options = MarcOptions {
        format: MarcFormat::MarcJson,
        ..MarcOptions::default()
    };
    bench_case(&mut group, text.as_bytes(), TEXT_RECORDS, &options);
    group.finish();
}

criterion_group!(benches, bench_marc);
criterion_main!(benches);
