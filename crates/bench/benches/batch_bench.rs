//! Benchmark: `Operation::Batch` execute/undo cost vs the individual-op
//! baseline — the atomic multi-column write-back shape
//! (`mass_edit_batch_query` in the DuckDB module wraps per-column
//! `MassEdit`s in one `Batch`).
//!
//! Cases:
//! - `batch_setcell` vs `individual_setcell` @ N ∈ {100, 1K, 10K}
//!   distinct-cell `SetCell` ops: one `Batch` of N ops vs N separate
//!   `History::execute` calls, each followed by a full undo. Isolates
//!   the Batch up-front validation pass (apply re-validates every
//!   inner op, then applies; revert re-validates, then reverts in
//!   reverse — history.rs) against the history-entry savings (1 entry
//!   per Batch vs N entries).
//! - `batch_massedit` @ total changes ∈ {1K, 10K, 100K}: the writeback
//!   shape — one `Batch` of one `MassEdit` per grid column, each
//!   covering every row (8 columns × rows = total changes). Inner
//!   validation is O(changes) per `MassEdit`, so this case scales
//!   ~2·K·M (validation + apply) and is the case that prices the
//!   100k-change write-back cap.
//!
//! Clone caveat (documented, consistent with history_bench): 
//! `History::execute` takes the operation by value, so each timed
//! iteration clones the pre-built op — for `batch_massedit` @ 100K
//! that clone copies 100K `(row, CellValue)` changes and may dominate
//! the measurement. The case therefore times clone+apply+undo as a
//! unit; in real use operations are constructed fresh per edit, so
//! construction cost is legitimately part of the path being priced.
//!
//! Every timed iteration leaves the grid in exactly its prior state
//! (execute paired with undo), so one pre-built grid and op set serve
//! all iterations. SetCell ops carry `old` values read from the grid
//! and target distinct cells, so undo restores the true prior value.
//!
//! Throughput: operations/sec (SetCell cases) and changes/sec
//! (MassEdit case) via `Throughput::Elements`.
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench batch_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use std::cell::RefCell;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use refine_bench::datagen;
use refiners_core::{CellValue, Grid, History, Operation};

/// Builds `count` SetCell operations on distinct cells whose `old`
/// values match the current grid, so execute+undo round-trips restore
/// state exactly (same construction as history_bench).
fn make_set_cell_ops(grid: &Grid, count: usize) -> Vec<Operation> {
    let width = grid.column_model().len();
    (0..count)
        .map(|i| {
            let row = i % grid.len();
            let col = i % width;
            let old = grid
                .row(row)
                .unwrap()
                .get(col)
                .unwrap()
                .value()
                .clone();
            Operation::SetCell {
                row,
                col,
                old,
                new: CellValue::string("__batch_bench__"),
                old_recon: None,
                old_ext_data: None,
            }
        })
        .collect()
}

fn bench_batch(c: &mut Criterion) {
    // ----- SetCell: Batch vs individual baseline -----
    // A 10K-row grid gives 80K cells, so N ≤ 10K ops on distinct
    // cells (row = i, col = i % width) never collide.
    let cell = RefCell::new(datagen::generate_grid(10_000));
    let mut group = c.benchmark_group("batch_setcell");
    group.sample_size(10);
    for n in [100usize, 1_000, 10_000] {
        let (ops, batch) = {
            let g = cell.borrow();
            let ops = make_set_cell_ops(&g, n);
            let batch = Operation::batch(&g, ops.clone()).unwrap();
            (ops, batch)
        };
        group.throughput(Throughput::Elements(n as u64));
        group.bench_with_input(BenchmarkId::new("batch", n), &batch, |b, batch| {
            b.iter(|| {
                let mut g = cell.borrow_mut();
                let mut h = History::new();
                h.execute(batch.clone(), &mut g).unwrap();
                assert!(h.undo(&mut g));
            })
        });
        group.bench_with_input(BenchmarkId::new("individual", n), &ops, |b, ops| {
            b.iter(|| {
                let mut g = cell.borrow_mut();
                let mut h = History::new();
                for op in ops.iter() {
                    h.execute(op.clone(), &mut g).unwrap();
                }
                for _ in 0..ops.len() {
                    assert!(h.undo(&mut g));
                }
            })
        });
    }
    group.finish();

    // ----- MassEdit inners: the multi-column write-back shape -----
    // One MassEdit per column, each covering every row: width × rows
    // = total changes. Grid rows = total / width.
    let mut group = c.benchmark_group("batch_massedit");
    group.sample_size(10);
    let width = datagen::COLUMNS.len();
    for total in [1_000usize, 10_000, 100_000] {
        let rows = total / width;
        let grid = datagen::generate_grid(rows);
        let mut inners = Vec::with_capacity(width);
        for col in 0..width {
            let changes: Vec<(usize, CellValue)> = (0..rows)
                .map(|r| (r, CellValue::string("__batch_bench__")))
                .collect();
            inners.push(Operation::mass_edit(&grid, col, changes).unwrap());
        }
        let batch = Operation::batch(&grid, inners).unwrap();
        let cell = RefCell::new(grid);
        group.throughput(Throughput::Elements(total as u64));
        group.bench_with_input(BenchmarkId::from_parameter(total), &batch, |b, batch| {
            b.iter(|| {
                let mut g = cell.borrow_mut();
                let mut h = History::new();
                h.execute(batch.clone(), &mut g).unwrap();
                assert!(h.undo(&mut g));
            })
        });
    }
    group.finish();
}

criterion_group!(benches, bench_batch);
criterion_main!(benches);
