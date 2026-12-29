//! Deterministic grid and history generators for criterion
//! benchmarks (the `bench` crate's targets).
//!
//! All generators are pure functions of their arguments: the same
//! inputs always produce identical outputs, so benchmark runs are
//! comparable across runs and machines. They are intentionally
//! lightweight (no I/O, no randomness, no clock) and live in
//! refiners-core so every target can use them.
//!
//! [`bench_history`] applies its operations to an internal
//! [`bench_grid`] of [`BENCH_HISTORY_ROWS`] x [`BENCH_HISTORY_COLS`].
//! To benchmark undo/redo, reconstruct the post-state grid by
//! re-applying the recorded operations:
//!
//! ```ignore
//! let h = bench_history(100);
//! let mut g = bench_grid(BENCH_HISTORY_ROWS, BENCH_HISTORY_COLS);
//! for op in h.past() {
//!     op.apply(&mut g).unwrap();
//! }
//! // ... now bench h.undo(&mut g) / h.redo(&mut g) ...
//! ```
//!
//! The same reconstruction works for [`bench_history_mixed`]: every
//! operation applies as a pure write of its captured state, so
//! re-applying `past()` to a fresh
//! `bench_grid(BENCH_HISTORY_ROWS, BENCH_HISTORY_COLS)` reproduces
//! the post-state grid exactly.
//!
//! # Expected usage in criterion targets
//!
//! ```ignore
//! use refiners_core::bench_support::*;
//!
//! // Grid-scale benchmarks (construction is outside the timed loop):
//! let g = bench_large_grid(100_000, 10);
//! // Recon-access benchmarks at a chosen match ratio:
//! let g = bench_grid_with_recon(10_000, 0.75);
//! // Undo/redo benchmarks over a mixed operation workload:
//! let h = bench_history_mixed(500);
//! let mut g = bench_grid(BENCH_HISTORY_ROWS, BENCH_HISTORY_COLS);
//! for op in h.past() {
//!     op.apply(&mut g).unwrap();
//! }
//! ```

use crate::cell::Cell;
use crate::column::ColumnModel;
use crate::grid::Grid;
use crate::grel::{OnError, TransformOptions};
use crate::history::{History, Operation};
use crate::recon::{Recon, ReconCandidate, ReconJudgment};
use crate::row::Row;
use crate::value::CellValue;

/// The internal grid row count used by [`bench_history`].
pub const BENCH_HISTORY_ROWS: usize = 64;
/// The internal grid column count used by [`bench_history`].
pub const BENCH_HISTORY_COLS: usize = 4;

/// A deterministic grid with `rows` rows and `cols` columns.
///
/// Column `c` is named `col{c}`. Cell (r, c) cycles through value
/// types by `(r + c) % 4`: string `"r{r}c{c}"`, number
/// `((r * 31 + c * 7) % 1000) as f64`, boolean `((r + c) % 8) < 4`,
/// then null — so a grid holds a fixed mix of all four storable
/// types.
///
/// # Panics
///
/// Panics when `cols == 0` (a grid needs at least one column).
/// `rows == 0` yields a valid empty grid.
pub fn bench_grid(rows: usize, cols: usize) -> Grid {
    assert!(cols >= 1, "bench_grid requires at least one column");
    let names: Vec<String> = (0..cols).map(|c| format!("col{c}")).collect();
    let column_model =
        ColumnModel::new(names).expect("generated column names are non-empty and distinct");
    let grid_rows: Vec<Row> = (0..rows)
        .map(|r| Row::from_values((0..cols).map(|c| bench_value(r, c)).collect()))
        .collect();
    Grid::with_rows(column_model, grid_rows).expect("generated rows match the column model")
}

/// The deterministic cell value for (r, c) in [`bench_grid`].
fn bench_value(r: usize, c: usize) -> CellValue {
    match (r + c) % 4 {
        0 => CellValue::string(format!("r{r}c{c}")),
        1 => CellValue::number(((r * 31 + c * 7) % 1000) as f64),
        2 => CellValue::boolean((r + c) % 8 < 4),
        _ => CellValue::Null,
    }
}

/// A deterministic single-column grid (`name`) whose every cell
/// carries recon data: a string value plus a [`Recon`] with one
/// candidate. Every fourth cell (r % 4 == 3) is unjudged
/// ([`ReconJudgment::None`], no match) but still lists its
/// candidate, mirroring a queried-but-unjudged cell.
///
/// # Panics
///
/// Panics only on internal invariant violations, which cannot happen.
pub fn bench_recon_grid(rows: usize) -> Grid {
    let column_model =
        ColumnModel::new(vec!["name".to_string()]).expect("one non-empty column name");
    let grid_rows: Vec<Row> = (0..rows)
        .map(|r| {
            let candidate = ReconCandidate {
                id: format!("Q{r}"),
                name: format!("Entity {r}"),
                types: vec!["Q5".to_string()],
                score: 100.0 - (r % 50) as f64,
            };
            let judged = r % 4 != 3;
            let mut cell = Cell::new(CellValue::string(format!("Entity {r}")));
            cell.set_recon(Some(Recon {
                judgment: if judged {
                    ReconJudgment::Matched
                } else {
                    ReconJudgment::None
                },
                matched: if judged { Some(candidate.clone()) } else { None },
                candidates: vec![candidate],
                service: "https://bench.example/recon".to_string(),
                error: None,
            }));
            Row::new(vec![cell])
        })
        .collect();
    Grid::with_rows(column_model, grid_rows).expect("generated rows match the column model")
}

/// A history with `ops` set-cell operations, applied in order to an
/// internal [`bench_grid`] of [`BENCH_HISTORY_ROWS`] x
/// [`BENCH_HISTORY_COLS`]. Operation `i` edits cell
/// (i % ROWS, (i / ROWS) % COLS) to the string `"edit{i}"`, cycling
/// over the grid's cells.
///
/// See the module docs for reconstructing the post-state grid to
/// benchmark undo/redo against.
///
/// # Panics
///
/// Panics only on internal invariant violations, which cannot happen.
pub fn bench_history(ops: usize) -> History {
    let mut grid = bench_grid(BENCH_HISTORY_ROWS, BENCH_HISTORY_COLS);
    let mut history = History::new();
    for i in 0..ops {
        let row = i % BENCH_HISTORY_ROWS;
        let col = (i / BENCH_HISTORY_ROWS) % BENCH_HISTORY_COLS;
        let op = Operation::set_cell(&grid, row, col, CellValue::string(format!("edit{i}")))
            .expect("generated indices are in bounds");
        history
            .execute(op, &mut grid)
            .expect("set_cell apply cannot fail on an in-bounds cell");
    }
    history
}

/// A deterministic single-column grid (`name`) whose cells carry
/// recon data with a configurable fraction of matches, for
/// recon-access and facet benchmarks.
///
/// `matched_ratio` is clamped to 0.0..=1.0 (NaN counts as 0.0); the
/// matched row count is `(rows * matched_ratio).round()`. Matched
/// rows are spread evenly across the grid (Bresenham-style): row `r`
/// is matched iff `floor((r+1) * matched / rows) > floor(r * matched
/// / rows)`. A matched row carries a [`ReconJudgment::Matched`]
/// recon whose match is its candidate; an unmatched row still
/// carries recon data — [`ReconJudgment::None`], no match, candidate
/// listed — mirroring a queried-but-unjudged cell (as in
/// [`bench_recon_grid`]), so recon-access benchmarks always have
/// recon present. Cell values and candidates follow
/// [`bench_recon_grid`]'s shapes (`"Entity {r}"`, candidate `Q{r}`).
///
/// # Panics
///
/// Panics only on internal invariant violations, which cannot happen.
pub fn bench_grid_with_recon(rows: usize, matched_ratio: f64) -> Grid {
    let column_model =
        ColumnModel::new(vec!["name".to_string()]).expect("one non-empty column name");
    if rows == 0 {
        return Grid::with_rows(column_model, Vec::new())
            .expect("an empty row set matches any column model");
    }
    let ratio = if matched_ratio.is_nan() {
        0.0
    } else {
        matched_ratio.clamp(0.0, 1.0)
    };
    let matched = ((rows as f64 * ratio).round() as usize).min(rows);
    let grid_rows: Vec<Row> = (0..rows)
        .map(|r| {
            let candidate = ReconCandidate {
                id: format!("Q{r}"),
                name: format!("Entity {r}"),
                types: vec!["Q5".to_string()],
                score: 100.0 - (r % 50) as f64,
            };
            // Even spread of the matched rows (u128 so the products
            // cannot overflow for any realistic row count).
            let is_matched = (((r as u128 + 1) * matched as u128) / rows as u128)
                > ((r as u128 * matched as u128) / rows as u128);
            let mut cell = Cell::new(CellValue::string(format!("Entity {r}")));
            cell.set_recon(Some(Recon {
                judgment: if is_matched {
                    ReconJudgment::Matched
                } else {
                    ReconJudgment::None
                },
                matched: if is_matched { Some(candidate.clone()) } else { None },
                candidates: vec![candidate],
                service: "https://bench.example/recon".to_string(),
                error: None,
            }));
            Row::new(vec![cell])
        })
        .collect();
    Grid::with_rows(column_model, grid_rows).expect("generated rows match the column model")
}

/// A history with `ops` operations of mixed types, applied in order
/// to an internal [`bench_grid`] of [`BENCH_HISTORY_ROWS`] x
/// [`BENCH_HISTORY_COLS`], for undo/redo benchmarks over a realistic
/// workload rather than plain set-cell edits.
///
/// Operation `i` uses kind `i % 8`: 0 set-cell, 1 mass-edit,
/// 2 rename-column, 3 move-column, 4 set-recon, 5 mass-set-recon,
/// 6 add-column (a `value` identity expression appended after the
/// last column), 7 remove-column (the last column, only while the
/// width exceeds the original [`BENCH_HISTORY_COLS`]; otherwise a
/// set-cell fallback). Each operation is built against the current
/// grid state, so the chain is always valid; generated column names
/// (`renamed{i}`, `added{i}`) are unique. The width therefore stays
/// bounded near the original column count.
///
/// See the module docs for reconstructing the post-state grid to
/// benchmark undo/redo against.
///
/// # Panics
///
/// Panics only on internal invariant violations, which cannot happen.
pub fn bench_history_mixed(ops: usize) -> History {
    let mut grid = bench_grid(BENCH_HISTORY_ROWS, BENCH_HISTORY_COLS);
    let mut names: Vec<String> = grid.column_model().names().to_vec();
    let mut history = History::new();
    for i in 0..ops {
        let width = names.len();
        let op = match i % 8 {
            0 => Operation::set_cell(
                &grid,
                i % BENCH_HISTORY_ROWS,
                i % width,
                CellValue::string(format!("mixed{i}")),
            ),
            1 => Operation::mass_edit(
                &grid,
                i % width,
                vec![
                    (
                        i % BENCH_HISTORY_ROWS,
                        CellValue::number(100_000.0 + i as f64),
                    ),
                    (
                        (i + 1) % BENCH_HISTORY_ROWS,
                        CellValue::number(200_000.0 + i as f64),
                    ),
                ],
            ),
            2 => {
                let col = i % width;
                let new = format!("renamed{i}");
                let op = Operation::RenameColumn {
                    index: col,
                    old: names[col].clone(),
                    new: new.clone(),
                };
                names[col] = new;
                Ok(op)
            }
            3 => {
                let from = i % width;
                let mut to = (i * 7 + 3) % width;
                if to == from {
                    to = (to + 1) % width;
                }
                let op = Operation::move_column(&grid, from, to);
                if op.is_ok() {
                    let name = names.remove(from);
                    names.insert(to, name);
                }
                op
            }
            4 => {
                let candidate = ReconCandidate {
                    id: format!("Q{i}"),
                    name: format!("Entity {i}"),
                    types: vec!["Q5".to_string()],
                    score: 100.0 - (i % 50) as f64,
                };
                Operation::set_recon(
                    &grid,
                    i % BENCH_HISTORY_ROWS,
                    i % width,
                    Some(Recon {
                        judgment: ReconJudgment::Matched,
                        matched: Some(candidate.clone()),
                        candidates: vec![candidate],
                        service: "https://bench.example/recon".to_string(),
                        error: None,
                    }),
                )
            }
            5 => {
                let candidate = ReconCandidate {
                    id: format!("Q{i}"),
                    name: format!("Entity {i}"),
                    types: vec!["Q5".to_string()],
                    score: 100.0 - (i % 50) as f64,
                };
                Operation::mass_set_recon(
                    &grid,
                    i % width,
                    vec![
                        (
                            i % BENCH_HISTORY_ROWS,
                            Some(Recon {
                                judgment: ReconJudgment::Matched,
                                matched: Some(candidate.clone()),
                                candidates: vec![candidate],
                                service: "https://bench.example/recon".to_string(),
                                error: None,
                            }),
                        ),
                        ((i + 3) % BENCH_HISTORY_ROWS, None),
                    ],
                )
            }
            6 => {
                let name = format!("added{i}");
                let options = TransformOptions {
                    on_error: OnError::FailFast,
                };
                let op = Operation::add_column(&grid, width - 1, &name, "value", &options);
                if op.is_ok() {
                    names.push(name);
                }
                op
            }
            _ => {
                if width > BENCH_HISTORY_COLS {
                    let op = Operation::remove_column(&grid, width - 1);
                    if op.is_ok() {
                        names.pop();
                    }
                    op
                } else {
                    Operation::set_cell(
                        &grid,
                        i % BENCH_HISTORY_ROWS,
                        i % width,
                        CellValue::string(format!("mixed{i}")),
                    )
                }
            }
        }
        .expect("generated mixed operations are valid against the current grid");
        history
            .execute(op, &mut grid)
            .expect("generated mixed operation apply cannot fail");
    }
    history
}

/// The string pool [`bench_large_grid`] draws string cells from,
/// avoiding a per-cell `format!` allocation at 100k+ row scales.
const LARGE_GRID_STRING_POOL: [&str; 16] = [
    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
    "kilo", "lima", "mike", "november", "oscar", "papa",
];

/// A deterministic grid with `rows` rows and `cols` columns, built
/// for 100k+ row benchmarks.
///
/// Same contract as [`bench_grid`] — column `c` is named `col{c}` and
/// cell (r, c) cycles through value types by `(r + c) % 4` (string,
/// number, boolean, null) with the same number and boolean formulas —
/// but constructed with pre-allocated vectors and string cells drawn
/// from a fixed 16-entry pool (index `(r * 31 + c * 17) % 16`)
/// instead of per-cell `format!` strings, so construction at 100k+
/// rows stays cheap. String cell contents therefore differ from
/// [`bench_grid`] by design; the type mix and shape are identical.
///
/// # Panics
///
/// Panics when `cols == 0` (a grid needs at least one column).
/// `rows == 0` yields a valid empty grid.
pub fn bench_large_grid(rows: usize, cols: usize) -> Grid {
    assert!(cols >= 1, "bench_large_grid requires at least one column");
    let names: Vec<String> = (0..cols).map(|c| format!("col{c}")).collect();
    let column_model =
        ColumnModel::new(names).expect("generated column names are non-empty and distinct");
    let mut grid_rows: Vec<Row> = Vec::with_capacity(rows);
    for r in 0..rows {
        let mut values: Vec<CellValue> = Vec::with_capacity(cols);
        for c in 0..cols {
            values.push(match (r + c) % 4 {
                0 => CellValue::string(LARGE_GRID_STRING_POOL[(r * 31 + c * 17) % 16]),
                1 => CellValue::number(((r * 31 + c * 7) % 1000) as f64),
                2 => CellValue::boolean((r + c) % 8 < 4),
                _ => CellValue::Null,
            });
        }
        grid_rows.push(Row::from_values(values));
    }
    Grid::with_rows(column_model, grid_rows).expect("generated rows match the column model")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_grid_is_deterministic() {
        assert_eq!(bench_grid(5, 3), bench_grid(5, 3));
        assert_ne!(bench_grid(5, 3), bench_grid(5, 4));
        assert_ne!(bench_grid(5, 3), bench_grid(6, 3));
    }

    // bench grid has the documented shape and values
    #[test]
    fn bench_grid_has_documented_shape_vals() {
        let g = bench_grid(3, 2);
        assert_eq!(g.len(), 3);
        assert_eq!(
            g.column_model().names().to_vec(),
            vec!["col0".to_string(), "col1".to_string()]
        );
        // (r + c) % 4 cycles string, number, boolean, null.
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("r0c0")
        );
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(7.0)
        );
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::number(31.0)
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::boolean(true)
        );
        // (0 + 3) % 4 == 3 -> null; needs a fourth column.
        let g3 = bench_grid(1, 4);
        assert_eq!(g3.row(0).unwrap().get(3).unwrap().value(), &CellValue::Null);
        // (1 + 1) % 4 == 2 selects the boolean arm and (1 + 1) % 8 == 2
        // < 4 -> true (asserted above); (3 + 3) % 4 == 2 and
        // (3 + 3) % 8 == 6 -> false.
        assert_eq!(
            bench_grid(4, 4).row(3).unwrap().get(3).unwrap().value(),
            &CellValue::boolean(false)
        );
        // Zero rows is a valid empty grid.
        assert_eq!(bench_grid(0, 2).len(), 0);
    }

    // bench recon grid is deterministic and carries recon
    #[test]
    fn bench_recon_grid_deterministic_carries() {
        assert_eq!(bench_recon_grid(6), bench_recon_grid(6));
        let g = bench_recon_grid(6);
        assert_eq!(g.len(), 6);
        // Judged cells: Matched with the candidate as match.
        let cell = g.row(0).unwrap().get(0).unwrap();
        assert_eq!(cell.value(), &CellValue::string("Entity 0"));
        let recon = cell.recon().expect("every cell carries recon data");
        assert_eq!(recon.judgment, ReconJudgment::Matched);
        assert_eq!(recon.matched.as_ref().unwrap().id, "Q0");
        assert_eq!(recon.candidates.len(), 1);
        assert_eq!(recon.service, "https://bench.example/recon");
        // Every fourth cell is unjudged but still lists its candidate.
        let unjudged = g.row(3).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(unjudged.judgment, ReconJudgment::None);
        assert!(unjudged.matched.is_none());
        assert_eq!(unjudged.candidates.len(), 1);
        assert_eq!(unjudged.candidates[0].id, "Q3");
    }

    #[test]
    fn bench_history_is_deterministic() {
        assert_eq!(bench_history(10), bench_history(10));
        assert_ne!(bench_history(10), bench_history(11));
        assert_eq!(bench_history(0).len(), 0);
        assert_eq!(bench_history(10).len(), 10);
    }

    // bench history ops reconstruct and undo cleanly
    #[test]
    fn bench_hist_ops_reconstruct_undo_cleanly() {
        let h = bench_history(10);
        let original = bench_grid(BENCH_HISTORY_ROWS, BENCH_HISTORY_COLS);
        // Reconstruct the post-state grid by re-applying the ops.
        let mut g = original.clone();
        for op in h.past() {
            op.apply(&mut g).unwrap();
        }
        assert_ne!(g, original);
        // Operation 0 edited cell (0, 0) to "edit0".
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("edit0")
        );
        // Undoing everything restores the original grid exactly.
        let mut h2 = h.clone();
        while h2.undo(&mut g) {}
        assert_eq!(g, original);
        assert_eq!(h2.len(), 0);
        // And redoing re-applies them.
        while h2.redo(&mut g) {}
        assert_eq!(h2.len(), 10);
        assert_eq!(
            g.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("edit0")
        );
    }

    // bench grid with recon is deterministic and spreads matches
    #[test]
    fn bench_grid_recon_deterministic_spreads() {
        assert_eq!(
            bench_grid_with_recon(10, 0.5),
            bench_grid_with_recon(10, 0.5)
        );
        let g = bench_grid_with_recon(10, 0.5);
        assert_eq!(g.len(), 10);
        // 5 matched rows, spread evenly: the odd rows.
        let matched: Vec<usize> = (0..10)
            .filter(|&r| {
                g.row(r).unwrap().get(0).unwrap().recon().unwrap().judgment
                    == ReconJudgment::Matched
            })
            .collect();
        assert_eq!(matched, vec![1, 3, 5, 7, 9]);
        // Unmatched rows still carry recon data (unjudged, candidate
        // listed, no match).
        let unjudged = g.row(0).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(unjudged.judgment, ReconJudgment::None);
        assert!(unjudged.matched.is_none());
        assert_eq!(unjudged.candidates.len(), 1);
        // A matched row's match is its candidate.
        let m = g.row(1).unwrap().get(0).unwrap().recon().unwrap();
        assert_eq!(m.matched.as_ref().unwrap().id, "Q1");
        // Ratio extremes and clamping.
        assert!(bench_grid_with_recon(4, 0.0).rows().iter().all(|row| {
            row.get(0).unwrap().recon().unwrap().judgment == ReconJudgment::None
        }));
        assert!(bench_grid_with_recon(4, 1.0).rows().iter().all(|row| {
            row.get(0).unwrap().recon().unwrap().judgment == ReconJudgment::Matched
        }));
        assert_eq!(bench_grid_with_recon(4, 5.0), bench_grid_with_recon(4, 1.0));
        assert_eq!(bench_grid_with_recon(4, -1.0), bench_grid_with_recon(4, 0.0));
        // Zero rows is a valid empty grid.
        assert_eq!(bench_grid_with_recon(0, 0.5).len(), 0);
    }

    // bench history mixed is deterministic and varied
    #[test]
    fn bench_hist_mixed_deterministic_varied() {
        assert_eq!(bench_history_mixed(16), bench_history_mixed(16));
        assert_ne!(bench_history_mixed(16), bench_history_mixed(17));
        assert_eq!(bench_history_mixed(0).len(), 0);
        let h = bench_history_mixed(16);
        assert_eq!(h.len(), 16);
        // Two full cycles cover all eight operation kinds.
        let mut kinds = std::collections::HashSet::new();
        for op in h.past() {
            kinds.insert(std::mem::discriminant(op));
        }
        assert_eq!(kinds.len(), 8);
    }

    // bench history mixed reconstructs and undoes cleanly
    #[test]
    fn bench_hist_mixed_reconstructs_undoes() {
        let h = bench_history_mixed(24);
        let original = bench_grid(BENCH_HISTORY_ROWS, BENCH_HISTORY_COLS);
        // Reconstruct the post-state grid by re-applying the ops.
        let mut g = original.clone();
        for op in h.past() {
            op.apply(&mut g).unwrap();
        }
        assert_ne!(g, original);
        // Undoing everything restores the original grid exactly.
        let mut h2 = h.clone();
        while h2.undo(&mut g) {}
        assert_eq!(g, original);
        // Redoing re-applies them all, back to the post-state grid.
        while h2.redo(&mut g) {}
        assert_eq!(h2.len(), 24);
        let mut expected = original.clone();
        for op in h.past() {
            op.apply(&mut expected).unwrap();
        }
        assert_eq!(g, expected);
    }

    // bench large grid is deterministic with the documented shape
    #[test]
    fn bench_large_grid_deterministic() {
        assert_eq!(bench_large_grid(5, 3), bench_large_grid(5, 3));
        assert_ne!(bench_large_grid(5, 3), bench_large_grid(5, 4));
        let g = bench_large_grid(3, 2);
        assert_eq!(g.len(), 3);
        assert_eq!(
            g.column_model().names().to_vec(),
            vec!["col0".to_string(), "col1".to_string()]
        );
        // Same type cycle and number/boolean formulas as bench_grid.
        assert_eq!(
            g.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(7.0)
        );
        assert_eq!(
            g.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::number(31.0)
        );
        assert_eq!(
            g.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::boolean(true)
        );
        // String cells draw from the pool: (0,0) -> index 0 and
        // (4,0) -> (4*31) % 16 = 12.
        assert_eq!(
            bench_large_grid(1, 1).row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string(LARGE_GRID_STRING_POOL[0])
        );
        assert_eq!(
            bench_large_grid(5, 1).row(4).unwrap().get(0).unwrap().value(),
            &CellValue::string(LARGE_GRID_STRING_POOL[12])
        );
        // (0 + 3) % 4 == 3 -> null.
        assert_eq!(
            bench_large_grid(1, 4).row(0).unwrap().get(3).unwrap().value(),
            &CellValue::Null
        );
        assert_eq!(bench_large_grid(0, 2).len(), 0);
    }
}
