//! Benchmark: refiners-web DTO wire paths — the browser project
//! load/save serialization (`grid_json` / `parse_grid`) and the
//! history wire format (`history_json::parse_history` /
//! `restore_history` / `load_history`).
//!
//! Context (approved compile-only prep, feasibility report turn-59):
//! refiners-web has a [lib] rlib target (crates/refiners-web/Cargo.toml:
//! 8-11, "rlib: so cargo test -p refiners-web works on the native
//! target" — 87 host tests prove it) and its native dependency delta
//! is wasm-bindgen ONLY: 0.2.130 is already resolved in this
//! workspace's lockfile via criterion's target-gated tree (plotters /
//! uuid / getrandom wasm backends), matching refiners-web's exact pin;
//! js-sys, web-sys, opfs and wasm-bindgen-futures are all
//! cfg(wasm32)-gated and never enter native builds. The bench crate
//! is its own workspace (own lockfile/target dir), so the root
//! workspace build is unaffected.
//!
//! Cases:
//! - `dto_wire` — `grid_json` serialize (Grid -> compact GridDto JSON)
//!   and `parse_grid` parse (JSON -> Grid, including the
//!   MAX_IMPORT_BYTES budget check and GridDto validation) at
//!   10K/100K rows. MATERIALIZING cap per the approved scale ruling
//!   (parse builds a full Grid, serialize builds the output String);
//!   throughput is output/input bytes for both.
//! - `history_wire` — `parse_history` (wire JSON -> ParsedHistory,
//!   delegating to core's parse_project_history_json with its
//!   per-branch operation budget), `restore_history` (ParsedHistory ->
//!   History via the 4-step replay on a throwaway clone) and
//!   `load_history` (the combined OPFS load path), at 1K/10K/100K
//!   SetCell ops over a fixed 1K-row grid. OP-COUNT scaling, not row
//!   scaling. CAP BOUNDARY NOTE: 100K ops sits exactly at
//!   MAX_PROJECT_HISTORY_OPS (100_000) — verified safe by code reading
//!   (importer.rs: `arr.len() > MAX` is strict and
//!   spend_operation_budget errors only at budget == 0 before
//!   decrementing, so exactly 100_000 passes both checks); if the
//!   owner-run smoke nevertheless rejects it, drop the top scale to
//!   50K — the panic message names the budget.
//!
//! Fixtures: datagen::generate_grid + refiners_web::grid_json (DTO JSON
//! pre-serialized outside the timed routine; grid_json/parse_grid are
//! the matched serializer/parser pair — refiners-web's own
//! json_roundtrip_check composes them). History fixture: N SetCell ops
//! executed on a 1K-row datagen grid (old value read fresh per op —
//! the history_bench construction pattern), serialized with
//! refiners_export::archive_exporter::history_to_json, the exact archive
//! shape refiners-web's own history_json round-trip tests use. The loaded grid
//! passed to parse/restore is the POST-execution state so
//! restore_history's rewind replay is exact.
//!
//! Deliberately NOT benched (feasibility report): quota
//! percent/format trivia and projects/fs_access filename string ops
//! (O(len) noise); OPFS wrappers, fetch transports, FS Access pickers
//! and clipboard (cfg(wasm32), not host-reachable); roundtrip_check
//! (redundant composition of the two dto_wire cases).
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench web_dto_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode). COMPILE-ONLY prep at landing:
//! owner runs the compile check and smoke.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{CellValue, Grid, History, Operation};
use refiners_web::history_json::{load_history, parse_history, restore_history};
use refiners_web::{grid_json, parse_grid};

/// Builds a history of `ops` SetCell operations over a fixed 1K-row
/// datagen grid and returns (loaded_grid, wire_json): the
/// post-execution grid state plus its history.json wire text — the
/// matched pair parse_history/restore_history expect (the loaded grid
/// must be the post-execution state so the rewind replay is exact).
/// Old values are read fresh per op (the history_bench construction
/// pattern) so every revert restores its captured prior state.
fn history_fixture(ops: usize) -> (Grid, String) {
    let mut grid = datagen::generate_grid(1_000);
    let mut history = History::new();
    for i in 0..ops {
        let row = i % grid.len();
        let old = grid
            .row(row)
            .unwrap()
            .get(datagen::COL_NAME)
            .unwrap()
            .value()
            .clone();
        history
            .execute(
                Operation::SetCell {
                    row,
                    col: datagen::COL_NAME,
                    old,
                    new: CellValue::string("__bench__"),
                    old_recon: None,
                    old_ext_data: None,
                },
                &mut grid,
            )
            .unwrap();
    }
    // archive_exporter::history_to_json is NOT re-exported at the
    // refiners_export root — the full path is required (the same import
    // refiners-web's own history_json round-trip tests use).
    let json = refiners_export::archive_exporter::history_to_json(&history).to_string();
    (grid, json)
}

fn bench_web_dto(c: &mut Criterion) {
    // ----- dto_wire: project load/save serialization -----
    // E0499 rule: each group is finished before the next is created —
    // no two live groups from the same &mut Criterion.
    let mut dto_group = c.benchmark_group("dto_wire");
    dto_group.sample_size(10);
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        let json = grid_json(&grid);
        dto_group.throughput(Throughput::Bytes(json.len() as u64));
        dto_group.bench_with_input(BenchmarkId::new("serialize_grid_json", rows), &grid, |b, g| {
            b.iter(|| grid_json(g))
        });
        dto_group.bench_with_input(BenchmarkId::new("parse_grid_json", rows), &json, |b, json| {
            b.iter(|| parse_grid(json).unwrap())
        });
    }
    dto_group.finish();

    // ----- history_wire: op-count scaling over a fixed 1K-row grid -----
    // Closure-capture note (standing pre-report check): bindings are
    // grid/json/parsed/ops; no binding is named `a` or `b`; Bencher
    // params stay `b` used only as `b.iter(...)`. Ids are
    // BenchmarkId::new(label, ops) inside this group's namespace —
    // distinct from the dto_wire group's labels.
    let mut hist_group = c.benchmark_group("history_wire");
    hist_group.sample_size(10);
    for ops in [1_000usize, 10_000, 100_000] {
        let (grid, json) = history_fixture(ops);
        // Pre-parse once outside timing: restore_history benches the
        // replay alone, parse_history benches the parse alone, and
        // load_history benches the combined OPFS load path.
        let parsed = parse_history(&json, &grid).unwrap();

        hist_group.throughput(Throughput::Bytes(json.len() as u64));
        hist_group.bench_with_input(BenchmarkId::new("parse_history", ops), &json, |b, json| {
            b.iter(|| parse_history(json, &grid).unwrap())
        });
        hist_group.throughput(Throughput::Elements(ops as u64));
        hist_group.bench_with_input(BenchmarkId::new("restore_history", ops), &parsed, |b, p| {
            b.iter(|| restore_history(&grid, p).unwrap())
        });
        hist_group.throughput(Throughput::Bytes(json.len() as u64));
        hist_group.bench_with_input(BenchmarkId::new("load_history", ops), &json, |b, json| {
            b.iter(|| load_history(json, &grid).unwrap())
        });
    }
    hist_group.finish();
}

criterion_group!(benches, bench_web_dto);
criterion_main!(benches);
