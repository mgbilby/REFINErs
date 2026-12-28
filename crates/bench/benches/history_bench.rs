//! Benchmark: `refiners_core::History` execute/undo/redo round-trip cost.
//!
//! Measurements:
//!
//! - `history_execute_undo_roundtrip` (existing): at each dataset size,
//!   execute `rows / 10` `SetCell` operations and then undo all of them.
//! - `history_mass_edit_roundtrip` (extended): one `Operation::MassEdit`
//!   covering `rows / 10` cells of the `name` column, executed and
//!   undone per iteration.
//! - `history_redo_roundtrip` (extended): execute `rows / 10` SetCell
//!   ops, undo all, redo all, undo all — each timed iteration leaves
//!   the grid in exactly its prior state.
//! - `history_single_op` / `history_rename_column_roundtrip`
//!   (existing) plus `set_cell_execute_undo_redo` (extended): per-op
//!   overhead on the largest grid, now including a redo cycle.
//!
//! Every timed iteration leaves the grid in exactly its prior state
//! (every execute is paired with undo/redo cycles that restore it), so
//! a single pre-built grid serves all iterations. Operation `i` targets
//! `(row i, col i % width)` with `old` read from the grid, so no two
//! operations ever touch the same cell and undo always restores the
//! true prior value.
//!
//! Note: `History::execute` takes the operation by value, so each
//! iteration clones the pre-built ops; that clone cost is part of what
//! is timed (in real use operations are constructed fresh per edit).
//!
//! Run with `cargo bench --manifest-path crates/bench/Cargo.toml
//! --bench history_bench` (add `-- --quick` for a fast smoke pass;
//! criterion 0.5's built-in quick mode).

use std::cell::RefCell;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use criterion::Throughput;
use refine_bench::datagen;
use refiners_core::{CellValue, Grid, History, Operation};
use refiners_core::transforms::JoinMultiValuedParams;
use refiners_core::recon::{Recon, ReconCandidate, ReconJudgment};
use refiners_core::transforms::{transform_matching_rows, FacetSelection};
use refiners_core::TransformOptions;
use refiners_core::{
    Cluster, Row, SplitMode, SplitMultiValuedParams, TransposeColumnsParams, TransposeCombinedParams,
    TransposeRowsParams,
};

/// Builds `count` SetCell operations whose `old` values match the
/// current grid contents, so execute+undo round-trips restore state
/// exactly.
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
                new: CellValue::string("__bench__"),
                old_recon: None,
                old_ext_data: None,
            }
        })
        .collect()
}

/// Attaches recon data carrying two candidates to every cell of
/// `col`, so the recon judgment operations (mass_set_recon /
/// match_to_best_candidate / discard_judgments) capture a change for
/// every row at construction time.
fn attach_recon_candidates(grid: &mut Grid, col: usize) {
    for row in 0..grid.len() {
        let recon = Recon {
            judgment: ReconJudgment::None,
            matched: None,
            candidates: vec![
                ReconCandidate {
                    id: format!("Q{row}a"),
                    name: format!("candidate {row} a"),
                    types: vec!["Q5".to_string()],
                    score: 100.0,
                },
                ReconCandidate {
                    id: format!("Q{row}b"),
                    name: format!("candidate {row} b"),
                    types: vec!["Q5".to_string()],
                    score: 50.0,
                },
            ],
            service: "https://bench.example/recon".to_string(),
            error: None,
        };
        grid.row_mut(row)
            .unwrap()
            .get_mut(col)
            .unwrap()
            .set_recon(Some(recon));
    }
}

fn bench_history(c: &mut Criterion) {
    let mut group = c.benchmark_group("history_execute_undo_roundtrip");
    group.sample_size(10);
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let ops = make_set_cell_ops(&grid, rows / 10);
        let cell = RefCell::new(grid);
        group.bench_with_input(BenchmarkId::from_parameter(rows), &ops, |b, ops| {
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

    // MassEdit round-trip: ONE operation covering rows/10 cells of the
    // name column, executed and undone per iteration.
    let mut mass = c.benchmark_group("history_mass_edit_roundtrip");
    mass.sample_size(10);
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let changes: Vec<(usize, CellValue)> = (0..rows / 10)
            .map(|i| (i, CellValue::string("__bench__")))
            .collect();
        let op = Operation::mass_edit(&grid, datagen::COL_NAME, changes).unwrap();
        let cell = RefCell::new(grid);
        mass.bench_with_input(BenchmarkId::from_parameter(rows), &op, |b, op| {
            b.iter(|| {
                let mut g = cell.borrow_mut();
                let mut h = History::new();
                h.execute(op.clone(), &mut g).unwrap();
                assert!(h.undo(&mut g));
            })
        });
    }
    mass.finish();

    // Redo round-trip: execute N ops, undo all, redo all, undo all —
    // the grid ends each iteration in its prior state.
    let mut redo = c.benchmark_group("history_redo_roundtrip");
    redo.sample_size(10);
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let ops = make_set_cell_ops(&grid, rows / 10);
        let cell = RefCell::new(grid);
        redo.bench_with_input(BenchmarkId::from_parameter(rows), &ops, |b, ops| {
            b.iter(|| {
                let mut g = cell.borrow_mut();
                let mut h = History::new();
                for op in ops.iter() {
                    h.execute(op.clone(), &mut g).unwrap();
                }
                for _ in 0..ops.len() {
                    assert!(h.undo(&mut g));
                }
                for _ in 0..ops.len() {
                    assert!(h.redo(&mut g));
                }
                for _ in 0..ops.len() {
                    assert!(h.undo(&mut g));
                }
            })
        });
    }
    redo.finish();

    // Per-op overhead on the largest grid.
    let grid = datagen::generate_grid(datagen::SIZES[2]);
    let cell = RefCell::new(grid);

    let mut single = c.benchmark_group("history_single_op");
    single.bench_function("set_cell_execute_undo", |b| {
        b.iter(|| {
            let mut g = cell.borrow_mut();
            let mut h = History::new();
            let old = g.row(0).unwrap().get(datagen::COL_NAME).unwrap().value().clone();
            h.execute(
                Operation::SetCell {
                    row: 0,
                    col: datagen::COL_NAME,
                    old,
                    new: CellValue::string("__bench__"),
                    old_recon: None,
                    old_ext_data: None,
                },
                &mut g,
            )
            .unwrap();
            assert!(h.undo(&mut g));
        })
    });
    single.bench_function("rename_column_execute_undo", |b| {
        b.iter(|| {
            let mut g = cell.borrow_mut();
            let mut h = History::new();
            h.execute(
                Operation::RenameColumn {
                    index: datagen::COL_NAME,
                    old: "name".to_string(),
                    new: "name_bench".to_string(),
                },
                &mut g,
            )
            .unwrap();
            assert!(h.undo(&mut g));
        })
    });
    single.bench_function("set_cell_execute_undo_redo", |b| {
        b.iter(|| {
            let mut g = cell.borrow_mut();
            let mut h = History::new();
            let old = g.row(0).unwrap().get(datagen::COL_NAME).unwrap().value().clone();
            h.execute(
                Operation::SetCell {
                    row: 0,
                    col: datagen::COL_NAME,
                    old,
                    new: CellValue::string("__bench__"),
                    old_recon: None,
                    old_ext_data: None,
                },
                &mut g,
            )
            .unwrap();
            assert!(h.undo(&mut g));
            assert!(h.redo(&mut g));
            assert!(h.undo(&mut g));
        })
    });
    single.finish();

    // ----- New history ops (appended group; every existing case above
    // is byte-identical) -----
    // BlankDown/FillDown/FlagRows/StarRows/JoinMultiValuedCells/
    // RemoveColumn (history.rs) had no bench coverage. Constructors:
    // Operation::blank_down/fill_down(grid, column) capture the prior
    // column's whole cells; flag_rows/star_rows(grid, rows, value)
    // capture per-row flag changes (rows already in the target state are
    // skipped, duplicates visited once); join_multi_valued_cells(grid,
    // params) runs the transform once at construction and captures the
    // FULL prior grid (apply stale-checks against it, revert restores
    // it); remove_column(grid, index) captures the removed column.
    //
    // Clone caveat (standing documentation practice): History::execute
    // takes the op by value, so each timed iteration clones the
    // pre-built op. For blank_down/fill_down/remove_column that clone
    // copies O(rows) captured cells; for join_multi_valued_cells it
    // copies the FULL prior grid (O(rows × width) cells) and revert
    // re-runs the transform plus a full-grid compare and clone — at
    // 100K rows the clone can dominate, so the join case times
    // clone+execute+undo as a unit (in real use the op is constructed
    // fresh per edit and construction itself clones the grid, so this
    // is the honest path cost). Join sizes are capped at 10K/100K rows
    // for that reason.
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `rows`/`label`/`op`/`params`; no binding is named `a` or `b`;
    // Bencher params stay `b` and are used only as `b.iter(...)`.
    // Benchmark ids use distinct labels per op (from_parameter(rows)
    // would collide between join and remove_column within this group).
    let mut group = c.benchmark_group("history_new_ops");
    group.sample_size(10);
    let name_column = datagen::COLUMNS[datagen::COL_NAME];

    // Blank down / fill down on the name column (carries blanks — every
    // 17th row — so fill-down has real work).
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let blank = Operation::blank_down(&grid, name_column).unwrap();
        let fill = Operation::fill_down(&grid, name_column).unwrap();
        let cell = RefCell::new(grid);
        for (label, op) in [("blank_down", blank), ("fill_down", fill)] {
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::new(label, rows), &op, |b, op| {
                b.iter(|| {
                    let mut g = cell.borrow_mut();
                    let mut h = History::new();
                    h.execute(op.clone(), &mut g).unwrap();
                    assert!(h.undo(&mut g));
                })
            });
        }
    }

    // Flag rows / star rows: every row targeted (none pre-flagged, so
    // the captured change list covers all rows).
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let all_rows: Vec<usize> = (0..rows).collect();
        let flag = Operation::flag_rows(&grid, &all_rows, true).unwrap();
        let star = Operation::star_rows(&grid, &all_rows, true).unwrap();
        let cell = RefCell::new(grid);
        for (label, op) in [("flag_rows", flag), ("star_rows", star)] {
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::new(label, rows), &op, |b, op| {
                b.iter(|| {
                    let mut g = cell.borrow_mut();
                    let mut h = History::new();
                    h.execute(op.clone(), &mut g).unwrap();
                    assert!(h.undo(&mut g));
                })
            });
        }
    }

    // Join multi-valued cells: key column = city (blank every 29th row,
    // so real multi-row groups form), joined column = name. NOTE: the
    // datagen id column is never blank, so the transform's
    // remove-entirely-blank-rows sub-path never triggers on this data —
    // the join/blank-cells path does.
    for rows in [10_000usize, 100_000] {
        let grid = datagen::generate_grid(rows);
        let params = JoinMultiValuedParams {
            column: datagen::COL_NAME,
            key_column: datagen::COL_CITY,
            separator: "; ".to_string(),
        };
        let op = Operation::join_multi_valued_cells(&grid, params).unwrap();
        let cell = RefCell::new(grid);
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(
            BenchmarkId::new("join_multi_valued_cells", rows),
            &op,
            |b, op| {
                b.iter(|| {
                    let mut g = cell.borrow_mut();
                    let mut h = History::new();
                    h.execute(op.clone(), &mut g).unwrap();
                    assert!(h.undo(&mut g));
                })
            },
        );
    }

    // Remove column: a middle column (age, index 4) so both remove and
    // re-insert exercise the column shift.
    for rows in datagen::SIZES {
        let grid = datagen::generate_grid(rows);
        let op = Operation::remove_column(&grid, datagen::COL_AGE).unwrap();
        let cell = RefCell::new(grid);
        group.throughput(Throughput::Elements(rows as u64));
        group.bench_with_input(BenchmarkId::new("remove_column", rows), &op, |b, op| {
            b.iter(|| {
                let mut g = cell.borrow_mut();
                let mut h = History::new();
                h.execute(op.clone(), &mut g).unwrap();
                assert!(h.undo(&mut g));
            })
        });
    }

    group.finish();

    // ----- RemoveColumns + recon judgment ops (appended groups; every
    // existing case above is byte-identical) -----
    // Operation::RemoveColumns (history.rs) landed after the
    // history_new_ops group was written; remove_columns(grid, columns)
    // captures every removed column for revert. The recon judgment
    // operations (mass_set_recon / match_to_best_candidate /
    // discard_judgments) had no bench coverage: recon_bench covers the
    // client paths (form encode/decode, manifest parse, query building,
    // response parsing, candidate scoring), these groups cover the
    // history-level judgment application. Fixtures carry recon data on
    // every name-column cell (attach_recon_candidates), so each op
    // captures O(rows) changes. Recon scales top out at 100K rows: the
    // fixture attaches two candidates per row outside the timed region
    // and each iteration's op clone copies O(rows) Recon values
    // (standing clone caveat: History::execute takes the op by value).
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `rows`/`label`/`op`/`row`; no binding is named `a` or `b`;
    // Bencher params stay `b` and are used only as `b.iter(...)`.
    // Ids: remove_columns uses BenchmarkId::new("remove_columns", rows)
    // inside its own group; the recon group uses a distinct label per
    // op — no collision with each other or with history_new_ops.
    {
        let mut group = c.benchmark_group("history_remove_columns");
        group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            let op =
                Operation::remove_columns(&grid, &[datagen::COL_AGE, datagen::COL_SCORE]).unwrap();
            let cell = RefCell::new(grid);
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::new("remove_columns", rows), &op, |b, op| {
                b.iter(|| {
                    let mut g = cell.borrow_mut();
                    let mut h = History::new();
                    h.execute(op.clone(), &mut g).unwrap();
                    assert!(h.undo(&mut g));
                })
            });
        }
        group.finish();
    }

    {
        let mut group = c.benchmark_group("history_recon_ops");
        group.sample_size(10);
        for rows in [10_000usize, 100_000] {
            let mut grid = datagen::generate_grid(rows);
            attach_recon_candidates(&mut grid, datagen::COL_NAME);

            // mass_set_recon: every row gets a Matched judgment with
            // the first candidate as the matched value (the fixture's
            // prior state is judgment None with two candidates, so
            // every row produces a change).
            let new_states: Vec<(usize, Option<Recon>)> = (0..rows)
                .map(|row| {
                    let matched = ReconCandidate {
                        id: format!("Q{row}a"),
                        name: format!("candidate {row} a"),
                        types: vec!["Q5".to_string()],
                        score: 100.0,
                    };
                    let new = Recon {
                        judgment: ReconJudgment::Matched,
                        matched: Some(matched),
                        candidates: Vec::new(),
                        service: "https://bench.example/recon".to_string(),
                        error: None,
                    };
                    (row, Some(new))
                })
                .collect();
            let mass = Operation::mass_set_recon(&grid, datagen::COL_NAME, new_states).unwrap();
            let match_best =
                Operation::match_to_best_candidate(&grid, datagen::COL_NAME).unwrap();
            let discard = Operation::discard_judgments(&grid, datagen::COL_NAME).unwrap();
            let cell = RefCell::new(grid);
            for (label, op) in [
                ("mass_set_recon", mass),
                ("match_to_best_candidate", match_best),
                ("discard_judgments", discard),
            ] {
                group.throughput(Throughput::Elements(rows as u64));
                group.bench_with_input(BenchmarkId::new(label, rows), &op, |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                });
            }
        }
        group.finish();
    }

    // ----- transform_matching_rows (appended group; every existing
    // case above is byte-identical) -----
    // transforms.rs (sub1, just landed): applies a GREL expression to
    // only the rows matching a FacetSelection and records the result
    // as a MassEdit in the given History. Placed here because it is a
    // history-recording transform and this file owns the execute/undo
    // restore pattern. Selection: FacetSelection::Value on city =
    // "new york" — 12 distinct cities, so ~1/12 (≈8%, the requested
    // ~10% subset) of rows match. Transform: value.toUppercase() on
    // the name column of the matched rows; null names and
    // already-uppercase names (every 11th row) evaluate to no-ops and
    // are skipped, so the recorded MassEdit is slightly smaller than
    // the matched set (transforms.rs's honest-count behavior).
    //
    // Each timed iteration runs the transform (which executes the
    // MassEdit through the history) and then undoes it, restoring the
    // grid exactly — the same restore contract as the groups above.
    // The History is reused across iterations: History::execute
    // clears the redo stack (history.rs), so past/future stay
    // bounded.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; closure captures are `cell`/`options`; no binding is
    // named `a` or `b`; Bencher params stay `b` and are used only as
    // `b.iter(...)`. from_parameter ids inside their own group — no
    // collision with the groups above.
    {
        let mut group = c.benchmark_group("transform_matching_rows");
        group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            let selection = FacetSelection::Value {
                col: datagen::COL_CITY,
                value: CellValue::string("new york"),
            };
            let options = TransformOptions::default();
            let cell = RefCell::new((grid, History::new()));
            group.throughput(Throughput::Elements(rows as u64));
            group.bench_with_input(BenchmarkId::from_parameter(rows), &selection, |b, sel| {
                b.iter(|| {
                    let mut pair = cell.borrow_mut();
                    let (g, h) = &mut *pair;
                    transform_matching_rows(
                        g,
                        h,
                        sel,
                        datagen::COL_NAME,
                        "value.toUppercase()",
                        &options,
                    )
                    .unwrap();
                    assert!(h.undo(g));
                })
            });
        }
        group.finish();
    }

    // ----- Column/row operations (appended group; every existing case
    // above is byte-identical) -----
    // move_column / mass_rename_columns / append_rows (history.rs) had
    // no bench coverage (parity.md "Unbenched headless surface"). All
    // three follow the file's execute+undo restore pattern.
    //
    // append_rows measurement design (main-session ruling): a FIXED
    // 10K-row base grid with varying append counts (1K/10K/100K)
    // isolates the append cost from grid size; the op clone copies the
    // appended rows each iteration (standing clone caveat:
    // History::execute takes the op by value), so throughput is
    // reported in appended rows. New rows carry 8 datagen-shaped cells
    // with id values continuing the base sequence.
    //
    // Borrow check (standing checks, E0499 lesson): both groups in
    // this edit are self-contained blocks — created AND finished
    // inside their `{ }` scope, after every earlier group in this fn
    // has finished — so no two criterion groups are ever live from
    // the same &mut Criterion. Distinct binding names per standing
    // checks.
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `rows`/`append`/`i`; no binding is named `a` or `b`; Bencher
    // params stay `b` and are used only as `b.iter(...)`. Ids use
    // BenchmarkId::new(label, size) inside their own groups — no
    // collision with the groups above.
    {
        let mut col_ops_group = c.benchmark_group("history_column_row_ops");
        col_ops_group.sample_size(10);

        // move_column: middle column (age, index 4) to position 1 so
        // both removal and re-insertion exercise the column shift.
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            let op = Operation::move_column(&grid, datagen::COL_AGE, 1).unwrap();
            let cell = RefCell::new(grid);
            col_ops_group.throughput(Throughput::Elements(rows as u64));
            col_ops_group.bench_with_input(BenchmarkId::new("move_column", rows), &op, |b, op| {
                b.iter(|| {
                    let mut g = cell.borrow_mut();
                    let mut h = History::new();
                    h.execute(op.clone(), &mut g).unwrap();
                    assert!(h.undo(&mut g));
                })
            });
        }

        // mass_rename_columns: three of the eight columns renamed.
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            let renames: Vec<(usize, String)> = vec![
                (0, "record_id".to_string()),
                (1, "full_name".to_string()),
                (2, "contact_email".to_string()),
            ];
            let op = Operation::mass_rename_columns(&grid, &renames).unwrap();
            let cell = RefCell::new(grid);
            col_ops_group.throughput(Throughput::Elements(rows as u64));
            col_ops_group.bench_with_input(
                BenchmarkId::new("mass_rename_columns", rows),
                &op,
                |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                },
            );
        }

        // append_rows: fixed 10K base grid, varying append counts.
        let base_rows = 10_000usize;
        for append in [1_000usize, 10_000, 100_000] {
            let grid = datagen::generate_grid(base_rows);
            let new_rows: Vec<Row> = (0..append)
                .map(|i| {
                    Row::from_values(vec![
                        CellValue::Number((base_rows + i + 1) as f64),
                        CellValue::string(format!("appended {i}")),
                        CellValue::string(format!("user{}@example.com", base_rows + i + 1)),
                        CellValue::string("new york"),
                        CellValue::Number(30.0),
                        CellValue::Number(50.0),
                        CellValue::string("2024-01-01"),
                        CellValue::string("ok"),
                    ])
                })
                .collect();
            let op = Operation::append_rows(&grid, new_rows).unwrap();
            let cell = RefCell::new(grid);
            col_ops_group.throughput(Throughput::Elements(append as u64));
            col_ops_group.bench_with_input(BenchmarkId::new("append_rows", append), &op, |b, op| {
                b.iter(|| {
                    let mut g = cell.borrow_mut();
                    let mut h = History::new();
                    h.execute(op.clone(), &mut g).unwrap();
                    assert!(h.undo(&mut g));
                })
            });
        }

        col_ops_group.finish();
    }

    // ----- Transform operations (appended group; every existing case
    // above is byte-identical) -----
    // transpose family / split_multi_valued_cells / transform_all_columns
    // / merge_cluster (history.rs + grid.rs params) had no bench
    // coverage (parity.md "Unbenched headless surface"). Reshaping ops
    // (transpose, split) are capped at 10K/100K rows: they capture the
    // FULL prior grid for undo (split captures old_grid: grid.clone(),
    // history.rs:962) and reshape row counts — the same caveat class as
    // the join_multi_valued_cells cap in history_new_ops.
    // transform_all_columns is capped at 10K/100K: it evaluates the
    // GREL expression on all 8 columns (8x the per-column cost).
    //
    // merge_cluster fixture is SYNTHETIC (main-session ruling): members
    // are the first rows/10 non-null name cells with their actual
    // values, representative is the constant "__merged__", so every
    // member is a real change. This isolates merge-APPLY cost from
    // cluster DETECTION, which cluster_bench already covers.
    // merge_cluster_edits (cluster.rs:835-862) validates only row/col
    // bounds and skips blanks/already-representative cells — it never
    // reads the members' recorded values — so the synthetic fixture
    // passes cleanly. Throughput is reported in merged members.
    //
    // transform_all_columns returns an Operation::Batch of per-column
    // MassEdits (history.rs:895-905); the expr `value.toString()` is
    // type-safe on every datagen column type and always produces real
    // changes (nulls render as "null" strings), so the no-changes error
    // path cannot trigger. Its op clone copies all per-column changes
    // (standing clone caveat).
    //
    // Borrow check (standing checks, E0499 lesson): self-contained
    // block, created and finished inside its scope after all earlier
    // groups have finished; distinct binding name per standing checks.
    //
    // Closure-capture note (standing pre-report check): loop bindings
    // are `rows`/`i`; no binding is named `a` or `b`; Bencher params
    // stay `b` and are used only as `b.iter(...)`.
    {
        let mut transform_ops_group = c.benchmark_group("history_transform_ops");
        transform_ops_group.sample_size(10);

        // transpose columns-into-rows: key/value mode over name+email
        // (key column id stays in place).
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            let params = TransposeColumnsParams {
                start_column: 1,
                column_count: 2,
                ignore_blank_cells: true,
                fill_down: false,
                key_column_name: "column".to_string(),
                value_column_name: "value".to_string(),
            };
            let op = Operation::transpose_columns_into_rows(&grid, params).unwrap();
            let cell = RefCell::new(grid);
            transform_ops_group.throughput(Throughput::Elements(rows as u64));
            transform_ops_group.bench_with_input(
                BenchmarkId::new("transpose_columns_into_rows", rows),
                &op,
                |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                },
            );
        }

        // transpose rows-into-columns: pairs of rows combined, name
        // values spread across new columns.
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            let params = TransposeRowsParams {
                column: datagen::COL_NAME,
                row_count: 2,
            };
            let op = Operation::transpose_rows_into_columns(&grid, params).unwrap();
            let cell = RefCell::new(grid);
            transform_ops_group.throughput(Throughput::Elements(rows as u64));
            transform_ops_group.bench_with_input(
                BenchmarkId::new("transpose_rows_into_columns", rows),
                &op,
                |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                },
            );
        }

        // transpose columns-into-rows combined: name+email combined
        // into one column per old row, column names prepended.
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            let params = TransposeCombinedParams {
                start_column: 1,
                column_count: 2,
                ignore_blank_cells: true,
                fill_down: false,
                combined_column_name: "combined".to_string(),
                prepend_column_name: true,
                separator: " | ".to_string(),
            };
            let op = Operation::transpose_columns_into_rows_combined(&grid, params).unwrap();
            let cell = RefCell::new(grid);
            transform_ops_group.throughput(Throughput::Elements(rows as u64));
            transform_ops_group.bench_with_input(
                BenchmarkId::new("transpose_columns_into_rows_combined", rows),
                &op,
                |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                },
            );
        }

        // split multi-valued cells: names split on the literal space
        // separator (all tokens preserved) into multiple rows each.
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            let params = SplitMultiValuedParams {
                column: datagen::COL_NAME,
                key_column: datagen::COL_ID,
                mode: SplitMode::Separator {
                    separator: " ".to_string(),
                    regex: false,
                },
            };
            let op = Operation::split_multi_valued_cells(&grid, params).unwrap();
            let cell = RefCell::new(grid);
            transform_ops_group.throughput(Throughput::Elements(rows as u64));
            transform_ops_group.bench_with_input(
                BenchmarkId::new("split_multi_valued_cells", rows),
                &op,
                |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                },
            );
        }

        // transform_all_columns: toString over all 8 columns (Batch op).
        for rows in [10_000usize, 100_000] {
            let grid = datagen::generate_grid(rows);
            let options = TransformOptions::default();
            let op = Operation::transform_all_columns(&grid, "value.toString()", &options).unwrap();
            let cell = RefCell::new(grid);
            transform_ops_group.throughput(Throughput::Elements(rows as u64));
            transform_ops_group.bench_with_input(
                BenchmarkId::new("transform_all_columns", rows),
                &op,
                |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                },
            );
        }

        // merge_cluster: synthetic volume fixture (see block docs).
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            let member_target = rows / 10;
            let mut members: Vec<(usize, String)> = Vec::with_capacity(member_target);
            for i in 0..rows {
                let cell = grid.row(i).unwrap().get(datagen::COL_NAME).unwrap();
                if let CellValue::String(name) = cell.value() {
                    members.push((i, name.clone()));
                    if members.len() >= member_target {
                        break;
                    }
                }
            }
            let member_count = members.len();
            let cluster = Cluster {
                key: "__bench_cluster__".to_string(),
                members,
                representative: "__merged__".to_string(),
            };
            let op = Operation::merge_cluster(&grid, datagen::COL_NAME, &cluster).unwrap();
            let cell = RefCell::new(grid);
            transform_ops_group.throughput(Throughput::Elements(member_count as u64));
            transform_ops_group.bench_with_input(
                BenchmarkId::new("merge_cluster", rows),
                &op,
                |b, op| {
                    b.iter(|| {
                        let mut g = cell.borrow_mut();
                        let mut h = History::new();
                        h.execute(op.clone(), &mut g).unwrap();
                        assert!(h.undo(&mut g));
                    })
                },
            );
        }

        transform_ops_group.finish();
    }

    // ----- add_column (appended group; every existing case above is
    // byte-identical) -----
    // Operation::add_column (history.rs:515) — expression-based column
    // addition — had no bench coverage (parity.md §1.5). Tier-2
    // follow-up per main-session ruling. The expr value.toUppercase()
    // runs on the name column (strings + nulls; null-propagation yields
    // null cells in the new column, no evaluation errors), and the new
    // column name "name_upper" collides with no datagen column name
    // (add_column rejects duplicates, history.rs:521-523).
    //
    // Borrow check (standing checks, E0499 lesson): self-contained
    // block — add_col_group is created AND finished inside its `{ }`
    // scope after every earlier group (including transform_ops_group)
    // has finished, so no two criterion groups are ever live from the
    // same &mut Criterion.
    //
    // Closure-capture note (standing pre-report check): loop binding
    // is `rows`; the closure captures `cell`/`options` by reference;
    // no binding is named `a` or `b`; Bencher params stay `b` and are
    // used only as `b.iter(...)`.
    {
        let mut add_col_group = c.benchmark_group("history_add_column_ops");
        add_col_group.sample_size(10);
        for rows in datagen::SIZES {
            let grid = datagen::generate_grid(rows);
            let options = TransformOptions::default();
            let op = Operation::add_column(
                &grid,
                datagen::COL_NAME,
                "name_upper",
                "value.toUppercase()",
                &options,
            )
            .unwrap();
            let cell = RefCell::new(grid);
            add_col_group.throughput(Throughput::Elements(rows as u64));
            add_col_group.bench_with_input(BenchmarkId::new("add_column", rows), &op, |b, op| {
                b.iter(|| {
                    let mut g = cell.borrow_mut();
                    let mut h = History::new();
                    h.execute(op.clone(), &mut g).unwrap();
                    assert!(h.undo(&mut g));
                })
            });
        }
        add_col_group.finish();
    }
}

criterion_group!(benches, bench_history);
criterion_main!(benches);
