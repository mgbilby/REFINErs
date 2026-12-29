//! Parsing and restoration of the operation history from JSON.
//!
//! Parsing is delegated to [`refiners_core::parse_project_history_json`]
//! — the same parser refiners-core uses for project-archive re-import —
//! so the OPFS load path and the archive import path share one
//! implementation. This module keeps the refiners-web-specific pieces:
//! the `String` error type and [`ParsedHistory`] shape of
//! [`parse_history`], and the [`restore_history`] replay that rebuilds
//! a [`History`] on a throwaway clone of the loaded grid.
//!
//! The wire format is the `history.json` shape written by
//! `refiners_export::archive_exporter::history_to_json` (also stored
//! inside project archives): `{"past": [...], "future": [...]}`, where
//! each operation is an object with an `"op"` discriminator
//! (`set_cell`, `rename_column`, `mass_rename_column`, `mass_edit`,
//! `mass_set_recon`, `add_column`, `remove_column`, `move_column`,
//! `set_recon`, `data_extend`, `append_rows`, `batch`,
//! `transpose_columns_into_rows`, `transpose_columns_into_rows_combined`,
//! `transpose_rows_into_columns`, `split_multi_valued_cells` — all 16
//! variants the exporter emits and the delegated core parser accepts).
//! Cell
//! values use the JSON exporter's mapping (null, boolean, number,
//! string; dates as their ISO-8601 UTC string; errors as
//! `{"error": msg}`) and recon data uses [`refiners_core::Recon::to_json`]'s shape.
//! `past` lists the applied operations oldest first; `future` lists the
//! undone operations in the same vec order [`History::future()`]
//! returns (the last entry is redone first).
//!
//! # Batch operations
//!
//! A `"batch"` operation groups nested operation objects
//! (`{"op":"batch","operations":[...]}`) so one undo/redo step reverts
//! a whole group atomically. The parse rules (enforced by the delegated
//! core parser, [`refiners_core::parse_project_history_json`]): nested
//! batches inside a batch are rejected, empty batches are rejected, and
//! the inner operations count against the same `MAX_PROJECT_HISTORY_OPS`
//! budget as top-level ones. Replay atomicity comes for free: a corrupt
//! inner operation fails the whole batch on the throwaway clone during
//! [`restore_history`], and the real grid is never mutated.
//!
//! # Transpose operations
//!
//! `transpose_columns_into_rows` (#173) and `transpose_rows_into_columns`
//! (#337) capture the full prior grid for undo; `old_grid` serializes in
//! the grid.json row-object matrix shape (the same shape
//! `refiners_export::archive_exporter::operation_to_json` writes — the
//! authoritative serialization). Parsing is delegated to the core parser,
//! which re-validates the params against the reconstructed old grid via
//! the operation constructors. The format's documented limitations
//! apply: key column index and view mode are not stored in `old_grid`,
//! and an empty row array carries no column names and is rejected.
//!
//! # Row flag/star state
//!
//! Row `flagged`/`starred` state rides in two places, both parsed by
//! the delegated core parser (this module adds no parsing of its own):
//!
//! - `grid.json` / `old_grid` row objects carry optional reserved
//!   `"flagged"`/`"starred"` boolean keys (emitted only when true), read
//!   back via `Row::set_flagged`/`set_starred`. The keys are RESERVED
//!   metadata: a non-boolean value under them is a loud parse error
//!   (the collision case of a column literally named `flagged`/
//!   `starred`, which does not round-trip in this shape).
//! - `append_rows` operations carry OPTIONAL parallel `"flagged"`/
//!   `"starred"` boolean arrays (one entry per appended row,
//!   skip-when-none — the GridDto convention) because the cell-array
//!   row shape cannot express row flags. Absent in older archives;
//!   length- and boolean-validated by the core parser
//!   (`parse_optional_flag_array`).
//!
//! # Trust model
//!
//! The input is untrusted (OPFS-loaded). Parsing validates the shape,
//! budgets, row bounds and value/recon well-formedness. Row indices are
//! checked against the loaded grid because no operation changes the row
//! count. Column indices are only sanity-capped here ([`refiners_core::importer::MAX_COLUMNS`])
//! on purpose: column operations change the column count over time, so
//! an operation's column index is not necessarily valid against the
//! *final* grid (a removed last column leaves `index == width`, an
//! early edit can reference a column later removed). The exact bounds
//! and cross-operation consistency are validated by
//! [`restore_history`]'s replay instead: every step goes through
//! [`Operation::apply`]/[`Operation::revert`] and
//! [`History::execute`]/[`History::undo`], which are bounds-checked, so
//! a malicious or corrupt file fails with an error instead of panicking
//! or corrupting the loaded grid — the replay runs on a throwaway clone
//! and the real grid is never mutated.
//!
//! # Value ambiguity
//!
//! The archive format maps both [`refiners_core::CellValue::String`] and
//! [`refiners_core::CellValue::Date`] to JSON strings. Parsing maps a string back to
//! `Date` when it is exactly a canonical ISO-8601 UTC timestamp
//! ([`refiners_core::CellValue::date`] accepts it) and to `String` otherwise. A string
//! cell whose entire content is a canonical timestamp therefore
//! round-trips as a date — an inherent, documented limitation of this
//! format (the GridDto wire format uses tagged enums and does not have
//! this ambiguity).
use refiners_core::{Grid, History, Operation};

/// Maximum number of operations accepted in one history file (each
/// branch). Mirrors refiners-core's budget — parsing is delegated to
/// [`refiners_core::parse_project_history_json`] below; the constant is
/// kept under the historical name for callers and tests.
pub const MAX_HISTORY_OPS: usize = refiners_core::MAX_PROJECT_HISTORY_OPS;

/// The parsed history: the undo branch (oldest first) and the redo
/// branch (in the same vec order [`History::future()`] returns, which
/// is the order the archiver serializes).
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedHistory {
    /// The applied operations, oldest first.
    pub past: Vec<Operation>,
    /// The undone operations, in [`History::future()`] vec order.
    pub future: Vec<Operation>,
}

/// Maps a core history-parse error to the user-facing string the OPFS
/// load path shows. Core wraps history failures with an
/// archive-oriented prefix ("Archive parse error: history.json: ...");
/// the OPFS load path is not an archive import, so the prefix is
/// stripped when present (the full message is kept otherwise).
fn friendly_history_error(e: refiners_core::RefineError) -> String {
    let msg = e.to_string();
    match msg.strip_prefix("Archive parse error: history.json: ") {
        Some(stripped) => stripped.to_string(),
        None => msg,
    }
}

/// Parses a `history.json` string into operations, validating shape,
/// budgets, row bounds and value/recon well-formedness against the
/// loaded `grid`.
///
/// Delegated to [`refiners_core::parse_project_history_json`] — the same
/// parser refiners-core uses for project-archive re-import — so the OPFS
/// load path and the archive import path share one implementation.
/// This wrapper keeps the refiners-web `String` error type and the
/// [`ParsedHistory`] shape. Column bounds and cross-operation
/// consistency are validated later by [`restore_history`]'s replay.
pub fn parse_history(json: &str, grid: &Grid) -> Result<ParsedHistory, String> {
    let log =
        refiners_core::parse_project_history_json(json, grid).map_err(friendly_history_error)?;
    Ok(ParsedHistory {
        past: log.past,
        future: log.future,
    })
}

/// Rebuilds a [`History`] from parsed operations without touching the
/// real grid, using only the public `History` API.
///
/// `History` has no constructor that installs existing operations, so
/// the restore replays them on a throwaway clone of the loaded grid:
///
/// 1. revert the `past` branch in reverse — an exact rewind to the
///    original grid state (each revert restores the captured prior
///    state);
/// 2. re-execute `past` forward — an exact replay of the original
///    applications, leaving the clone at the loaded grid's state and
///    the operations on the undo branch;
/// 3. execute the `future` branch in reverse vec order. Every undone
///    operation was applied after all `past` operations (undos pop from
///    the end of the undo branch, and any new execute clears the redo
///    branch), so reverse vec order is their original application
///    order and this step replays them exactly against the same states
///    they originally saw;
/// 4. undo them again — the undos pop them onto the redo branch in
///    exactly the serialized vec order.
///
/// Every step is bounds-checked by the core, so an inconsistent or
/// malicious history fails here with an error instead of producing a
/// corrupt history; the real grid is never mutated. For histories
/// produced by this application the replay is exact and always
/// succeeds.
pub fn restore_history(grid: &Grid, parsed: &ParsedHistory) -> Result<History, String> {
    let mut scratch = grid.clone();
    // 1. Rewind the past branch to the original grid state.
    for op in parsed.past.iter().rev() {
        op.revert(&mut scratch)
            .map_err(|e| format!("rewinding a past operation failed: {e}"))?;
    }
    // 2. Replay the past branch forward onto the undo branch.
    let mut history = History::new();
    for op in &parsed.past {
        history
            .execute(op.clone(), &mut scratch)
            .map_err(|e| format!("replaying a past operation failed: {e}"))?;
    }
    // 3. Re-apply the future branch in its original application order.
    for op in parsed.future.iter().rev() {
        history
            .execute(op.clone(), &mut scratch)
            .map_err(|e| format!("replaying a future operation failed: {e}"))?;
    }
    // 4. Undo them back onto the redo branch, in serialized order.
    for _ in 0..parsed.future.len() {
        if !history.undo(&mut scratch) {
            return Err(
                "restoring the redo branch failed (an operation revert was rejected)".to_string(),
            );
        }
    }
    Ok(history)
}

/// Parses and restores a `history.json` string against the loaded
/// `grid` in one call (the OPFS load path).
pub fn load_history(json: &str, grid: &Grid) -> Result<History, String> {
    let parsed = parse_history(json, grid)?;
    restore_history(grid, &parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo_grid;
    use refiners_core::importer::MAX_COLUMNS;
    use refiners_core::{
        CellValue, DataExtProperty, DataExtendOperation, Recon, ReconCandidate, ReconJudgment,
        TransposeColumnsParams, TransposeRowsParams, TransformOptions,
    };

    /// A matched recon state with one candidate.
    fn sample_recon() -> Recon {
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score: 87.5,
        };
        Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![candidate],
            service: "https://recon.example/api".to_string(),
            error: None,
        }
    }

    /// A new-entity recon state named `name`.
    fn new_recon(name: &str) -> Recon {
        Recon {
            judgment: ReconJudgment::New,
            matched: Some(ReconCandidate {
                id: String::new(),
                name: name.to_string(),
                types: vec![],
                score: 0.0,
            }),
            candidates: vec![],
            service: "svc".to_string(),
            error: None,
        }
    }

    /// Builds the demo grid and a history exercising every operation
    /// variant — including recon-carrying edits and a non-empty redo
    /// branch — returning the final grid and history.
    fn full_history() -> (Grid, History) {
        let mut grid = demo_grid();
        let mut history = History::new();

        // set_cell
        let op = Operation::set_cell(&grid, 0, 0, CellValue::string("Alicia")).unwrap();
        history.execute(op, &mut grid).unwrap();
        // rename_column (direct construction; no constructor exists)
        history
            .execute(
                Operation::RenameColumn {
                    index: 1,
                    old: "dept".to_string(),
                    new: "team".to_string(),
                },
                &mut grid,
            )
            .unwrap();
        // mass_edit on the salary column
        let op = Operation::mass_edit(
            &grid,
            2,
            vec![
                (0, CellValue::number(1.0)),
                (1, CellValue::number(2.0)),
            ],
        )
        .unwrap();
        history.execute(op, &mut grid).unwrap();
        // set_recon with a matched recon
        let op = Operation::set_recon(&grid, 0, 0, Some(sample_recon())).unwrap();
        history.execute(op, &mut grid).unwrap();
        // mass_set_recon with new-entity judgments
        let op = Operation::mass_set_recon(
            &grid,
            0,
            vec![(1, Some(new_recon("Bob"))), (2, Some(new_recon("Carol")))],
        )
        .unwrap();
        history.execute(op, &mut grid).unwrap();
        // set_cell on a recon-carrying cell: old_recon is captured
        let op = Operation::set_cell(&grid, 0, 0, CellValue::string("Douglas")).unwrap();
        history.execute(op, &mut grid).unwrap();
        // mass_edit on a recon-carrying column: old_recon per change
        let op = Operation::mass_edit(&grid, 0, vec![(1, CellValue::string("Robert"))]).unwrap();
        history.execute(op, &mut grid).unwrap();
        // add_column based on column 0
        let op = Operation::add_column(
            &grid,
            0,
            "upper",
            "value.toUppercase()",
            &TransformOptions::default(),
        )
        .unwrap();
        history.execute(op, &mut grid).unwrap();
        // move_column 1 -> 3
        let op = Operation::move_column(&grid, 1, 3).unwrap();
        history.execute(op, &mut grid).unwrap();
        // remove_column index 2
        let op = Operation::remove_column(&grid, 2).unwrap();
        history.execute(op, &mut grid).unwrap();
        // data_extend: two properties fetched for column 0 (values
        // chosen to avoid the date/string wire ambiguity — see the
        // module docs)
        let properties = vec![
            DataExtProperty {
                id: "P569".to_string(),
                name: "date of birth".to_string(),
                target_column_name: "dob".to_string(),
            },
            DataExtProperty {
                id: "P19".to_string(),
                name: "place of birth".to_string(),
                target_column_name: "pob".to_string(),
            },
        ];
        let fetched_rows: Vec<Vec<CellValue>> = (0..grid.len())
            .map(|r| {
                vec![
                    CellValue::string(format!("value-{r}")),
                    if r % 2 == 0 {
                        CellValue::number(r as f64)
                    } else {
                        CellValue::Null
                    },
                ]
            })
            .collect();
        let op = DataExtendOperation::data_extend_with_data(&grid, 0, properties, fetched_rows)
            .unwrap()
            .with_service_url("https://recon.example/api");
        history.execute(Operation::DataExtend(op), &mut grid).unwrap();
        // Undo twice: the redo branch holds data_extend, remove_column.
        assert!(history.undo(&mut grid));
        assert!(history.undo(&mut grid));
        (grid, history)
    }

    /// Serializes a history the way the save path does (the archiver's
    /// shape) — refiners-export is a dev-dependency for exactly this.
    fn serialize(history: &History) -> String {
        serde_json::to_string(&refiners_export::archive_exporter::history_to_json(history)).unwrap()
    }

    // round trip through the archiver shape preserves all operations
    #[test]
    fn rt_through_archiver_shape_keep_ops() {
        let (grid, history) = full_history();
        let json = serialize(&history);
        let parsed = parse_history(&json, &grid).unwrap();
        assert_eq!(parsed.past.as_slice(), history.past());
        assert_eq!(parsed.future.as_slice(), history.future());

        let restored = restore_history(&grid, &parsed).unwrap();
        assert_eq!(restored.past(), history.past());
        assert_eq!(restored.future(), history.future());
    }

    // restored history behaves identically on the real grid
    #[test]
    fn restored_hist_behaves_identically_real() {
        let (grid, history) = full_history();
        let json = serialize(&history);
        let restored = load_history(&json, &grid).unwrap();

        // Redo on the restored history must match redo on the original.
        let mut g2 = grid.clone();
        let mut h2 = restored;
        let mut g3 = grid.clone();
        let mut h3 = history;
        assert_eq!(h2.redo(&mut g2), h3.redo(&mut g3));
        assert_eq!(g2, g3);
        assert_eq!(h2.redo(&mut g2), h3.redo(&mut g3));
        assert_eq!(g2, g3);
        // And undo as well.
        assert_eq!(h2.undo(&mut g2), h3.undo(&mut g3));
        assert_eq!(g2, g3);
    }

    #[test]
    fn empty_history_round_trips() {
        let grid = demo_grid();
        let json = "{\"past\":[],\"future\":[]}";
        let parsed = parse_history(json, &grid).unwrap();
        assert!(parsed.past.is_empty());
        assert!(parsed.future.is_empty());
        let restored = restore_history(&grid, &parsed).unwrap();
        assert!(restored.is_empty());
        assert!(!restored.can_undo());
        assert!(!restored.can_redo());
    }

    #[test]
    fn parse_rejects_unknown_operation() {
        let grid = demo_grid();
        let err = parse_history("{\"past\":[{\"op\":\"teleport\"}],\"future\":[]}", &grid)
            .unwrap_err();
        assert!(err.contains("unknown operation"), "unexpected: {err}");
    }

    // parse rejects missing fields and wrong types
    #[test]
    fn parse_rej_miss_fields_and_wrong_types() {
        let grid = demo_grid();
        // Missing "new".
        let err = parse_history(
            "{\"past\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":null}],\"future\":[]}",
            &grid,
        )
        .unwrap_err();
        assert!(err.contains("missing field"), "unexpected: {err}");
        // Row as a string.
        let err = parse_history(
            "{\"past\":[{\"op\":\"set_cell\",\"row\":\"0\",\"col\":0,\"old\":null,\"new\":null}],\"future\":[]}",
            &grid,
        )
        .unwrap_err();
        assert!(err.contains("non-negative integer"), "unexpected: {err}");
        // Branch not an array.
        assert!(parse_history("{\"past\":{},\"future\":[]}", &grid).is_err());
        // Not JSON at all.
        assert!(parse_history("not json {", &grid).is_err());
    }

    #[test]
    fn parse_rejects_out_of_bounds_row() {
        let grid = demo_grid();
        let err = parse_history(
            "{\"past\":[{\"op\":\"set_cell\",\"row\":99,\"col\":0,\"old\":null,\"new\":null}],\"future\":[]}",
            &grid,
        )
        .unwrap_err();
        assert!(err.contains("row index 99"), "unexpected: {err}");
    }

    #[test]
    fn parse_rejects_malformed_data_extend() {
        let grid = demo_grid();
        let base = "\"op\":\"data_extend\",\"col\":0,\"service_url\":\"https://recon.example/api\",\"inserted_at\":1,\"old_column_names\":[\"name\",\"dept\",\"salary\"],\"old_key_column_index\":0";
        let properties = "\"properties\":[{\"id\":\"P569\",\"name\":\"dob\",\"target_column_name\":\"dob\"}]";
        let rows = "\"fetched_rows\":[[\"v0\"],[\"v1\"],[\"v2\"],[\"v3\"],[\"v4\"]]";

        // Empty properties.
        let json = format!(
            "{{\"past\":[{{{base},\"properties\":[],{rows}}}],\"future\":[]}}"
        );
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(err.contains("must not be empty"), "unexpected: {err}");

        // Fetched row narrower than the property list (would panic in
        // apply without the parse-time width check).
        let wide_properties = "\"properties\":[{\"id\":\"P569\",\"name\":\"dob\",\"target_column_name\":\"dob\"},{\"id\":\"P19\",\"name\":\"pob\",\"target_column_name\":\"pob\"}]";
        let json = format!(
            "{{\"past\":[{{{base},{wide_properties},{rows}}}],\"future\":[]}}"
        );
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(err.contains("expected 2"), "unexpected: {err}");

        // Fetched rows entry not an array.
        let json = format!(
            "{{\"past\":[{{{base},{properties},\"fetched_rows\":[\"nope\"]}}],\"future\":[]}}"
        );
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(err.contains("entry is not an array"), "unexpected: {err}");

        // Property missing a field.
        let json = format!(
            "{{\"past\":[{{{base},\"properties\":[{{\"id\":\"P569\"}}],{rows}}}],\"future\":[]}}"
        );
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(err.contains("missing field"), "unexpected: {err}");

        // inserted_at beyond the column budget.
        let huge = format!("\"inserted_at\":{}", MAX_COLUMNS);
        let json = format!(
            "{{\"past\":[{{\"op\":\"data_extend\",\"col\":0,\"service_url\":\"s\",{properties},{rows},{huge},\"old_column_names\":[\"name\"],\"old_key_column_index\":0}}],\"future\":[]}}"
        );
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(err.contains("column budget"), "unexpected: {err}");

        // More fetched rows than the grid has rows (budget).
        let many_rows = "\"fetched_rows\":[[\"v\"],[\"v\"],[\"v\"],[\"v\"],[\"v\"],[\"v\"]]";
        let json = format!(
            "{{\"past\":[{{{base},{properties},{many_rows}}}],\"future\":[]}}"
        );
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(err.contains("row budget"), "unexpected: {err}");
    }

    #[test]
    fn parse_rejects_malicious_recon_json() {
        let grid = demo_grid();
        // Error message together with a non-empty candidate list
        // violates OpenRefine's invariant.
        let json = "{\"past\":[{\"op\":\"set_recon\",\"row\":0,\"col\":0,\"old\":null,\"new\":{\"j\":\"error\",\"e\":\"boom\",\"c\":[{\"id\":\"Q1\",\"name\":\"x\",\"types\":[],\"score\":1.0}]}}],\"future\":[]}";
        let err = parse_history(json, &grid).unwrap_err();
        assert!(err.contains("recon"), "unexpected: {err}");
        // Unknown judgment string.
        let json = "{\"past\":[{\"op\":\"set_recon\",\"row\":0,\"col\":0,\"old\":null,\"new\":{\"j\":\"supermatched\"}}],\"future\":[]}";
        assert!(parse_history(json, &grid).unwrap_err().contains("recon"));
    }

    #[test]
    fn parse_rejects_unknown_value_shapes() {
        let grid = demo_grid();
        // Array value.
        let json = "{\"past\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":[1,2],\"new\":null}],\"future\":[]}";
        assert!(parse_history(json, &grid).is_err());
        // Object without an "error" string.
        let json = "{\"past\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":{\"foo\":1},\"new\":null}],\"future\":[]}";
        assert!(parse_history(json, &grid).is_err());
    }

    // date strings parse as dates and plain strings as strings
    #[test]
    fn date_txts_parse_dates_plain_txts_txts() {
        let grid = demo_grid();
        // A canonical ISO-8601 UTC string round-trips as a Date.
        let json = "{\"past\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":\"2024-03-05T14:30:07Z\",\"new\":null}],\"future\":[]}";
        let parsed = parse_history(json, &grid).unwrap();
        assert_eq!(
            parsed.past[0],
            Operation::SetCell {
                row: 0,
                col: 0,
                old: CellValue::date("2024-03-05T14:30:07Z").unwrap(),
                new: CellValue::Null,
                old_recon: None,
                old_ext_data: None,
            }
        );
        // A plain string (and a non-canonical date-like string) stays a
        // String — see the module docs for the ambiguity.
        let json = "{\"past\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":\"hello\",\"new\":\"2024-03-05\"}],\"future\":[]}";
        let parsed = parse_history(json, &grid).unwrap();
        assert_eq!(
            parsed.past[0],
            Operation::SetCell {
                row: 0,
                col: 0,
                old: CellValue::string("hello"),
                new: CellValue::string("2024-03-05"),
                old_recon: None,
                old_ext_data: None,
            }
        );
    }

    #[test]
    fn restore_rejects_column_out_of_bounds() {
        // Column 99 passes the parse-time sanity cap but is out of
        // bounds for the 3-column demo grid: the replay must reject it.
        let grid = demo_grid();
        let json = "{\"past\":[{\"op\":\"set_cell\",\"row\":0,\"col\":99,\"old\":null,\"new\":null}],\"future\":[]}";
        let err = load_history(json, &grid).unwrap_err();
        assert!(!err.is_empty());
    }

    // restore rejects a history inconsistent with the grid
    #[test]
    fn restore_rej_hist_inconsistent_grid() {
        // A remove_column op consistent with the loaded grid (the grid
        // is the post-removal state, as a real save would be) restores
        // fine.
        let mut grid = demo_grid();
        let op = Operation::remove_column(&grid, 2).unwrap();
        let mut history = History::new();
        history.execute(op, &mut grid).unwrap();
        let json = serialize(&history);
        assert!(load_history(&json, &grid).is_ok());
        // The same JSON against the pre-removal grid fails the replay
        // safely: rewinding would re-insert a column that already
        // exists. The real grid is never mutated by the attempt.
        let original = demo_grid();
        let before = original.clone();
        assert!(load_history(&json, &original).is_err());
        assert_eq!(original, before);
    }

    #[test]
    fn parse_rejects_oversized_operation_lists() {
        let grid = demo_grid();
        let ops = vec!["{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":null,\"new\":null}"; MAX_HISTORY_OPS + 1];
        let json = format!("{{\"past\":[{}],\"future\":[]}}", ops.join(","));
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(err.contains("operation budget"), "unexpected: {err}");
    }

    // load history restores old recon end to end
    #[test]
    fn load_hist_restores_old_recon_end_to_end() {
        // A hand-written history in the exact archiver shape, covering
        // old_recon serialization. The loaded grid is the
        // post-operation state: (0,0) holds the new value with the
        // recon cleared (value edits discard judgments).
        let mut grid = demo_grid();
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_value(CellValue::string("Alicia"));
        let json = "{\"past\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":\"Alice\",\"new\":\"Alicia\",\"old_recon\":{\"j\":\"matched\",\"m\":{\"id\":\"Q42\",\"name\":\"Douglas Adams\",\"types\":[\"Q5\"],\"score\":87.5},\"c\":[{\"id\":\"Q42\",\"name\":\"Douglas Adams\",\"types\":[\"Q5\"],\"score\":87.5}],\"service\":\"https://recon.example/api\"}}],\"future\":[]}";
        let history = load_history(json, &grid).unwrap();
        assert_eq!(history.len(), 1);
        match &history.past()[0] {
            Operation::SetCell { old_recon, .. } => {
                assert_eq!(old_recon.as_ref(), Some(&sample_recon()));
            }
            other => panic!("unexpected operation: {other:?}"),
        }
        // Undo on the real grid restores both the value and the recon.
        let mut g2 = grid.clone();
        let mut h2 = history;
        assert!(h2.undo(&mut g2));
        assert_eq!(
            g2.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            g2.row(0).unwrap().get(0).unwrap().recon(),
            Some(&sample_recon())
        );
    }

    // ---- Operation::Batch (parse side) ----
    //
    // These tests exercise the web layer's batch handling through the
    // delegated core parser (`Operation::Batch`: "op":"batch"
    // discriminator, {"op":"batch","operations":[...]}; nested and
    // empty batches rejected, inner ops counted against
    // MAX_PROJECT_HISTORY_OPS).

    #[test]
    fn parse_rejects_nested_batch() {
        let grid = demo_grid();
        let json = "{\"past\":[{\"op\":\"batch\",\"operations\":[{\"op\":\"batch\",\"operations\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":null,\"new\":null}]}]}],\"future\":[]}";
        let err = parse_history(json, &grid).unwrap_err();
        assert!(err.contains("batch"), "unexpected: {err}");
    }

    #[test]
    fn parse_rejects_empty_batch() {
        let grid = demo_grid();
        let json = "{\"past\":[{\"op\":\"batch\",\"operations\":[]}],\"future\":[]}";
        let err = parse_history(json, &grid).unwrap_err();
        // The parser's message names the offending field, not the op.
        assert!(err.contains("empty"), "unexpected: {err}");
    }

    // batch inner ops count against the operation budget
    #[test]
    fn batch_inner_ops_cnt_against_op_budget() {
        let grid = demo_grid();
        let inner = "{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":null,\"new\":null}";
        let ops = vec![inner; MAX_HISTORY_OPS + 1];
        let json = format!(
            "{{\"past\":[{{\"op\":\"batch\",\"operations\":[{}]}}],\"future\":[]}}",
            ops.join(",")
        );
        let err = parse_history(&json, &grid).unwrap_err();
        assert!(
            err.contains("batch") || err.contains("budget"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn batch_loads_and_undoes_atomically() {
        // The loaded grid is the post-batch state, as a real save
        // would be: (0,0) and (3,0) already hold the new values.
        let mut grid = demo_grid();
        grid.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_value(CellValue::string("Alicia"));
        grid.row_mut(3)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_value(CellValue::string("Robert"));
        let json = "{\"past\":[{\"op\":\"batch\",\"operations\":[{\"op\":\"set_cell\",\"row\":0,\"col\":0,\"old\":\"Alice\",\"new\":\"Alicia\"},{\"op\":\"set_cell\",\"row\":3,\"col\":0,\"old\":\"Bob\",\"new\":\"Robert\"}]}],\"future\":[]}";
        let history = load_history(json, &grid).unwrap();
        // One undoable step for the whole batch.
        assert_eq!(history.len(), 1);

        // Undo reverts every inner operation in one step.
        let mut g2 = grid.clone();
        let mut h2 = history;
        assert!(h2.undo(&mut g2));
        assert_eq!(
            g2.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            g2.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        // Redo reapplies them together.
        assert!(h2.redo(&mut g2));
        assert_eq!(
            g2.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alicia")
        );
        assert_eq!(
            g2.row(3).unwrap().get(0).unwrap().value(),
            &CellValue::string("Robert")
        );
    }

    // ---- Transpose operations (#173/#337) ----
    //
    // Parsing is delegated to the core parser, whose arms mirror
    // refiners-export's operation_to_json serialization (the
    // authoritative shape); these tests prove the round trip end to
    // end through parse_history/restore_history.

    /// Builds a history holding both transpose operations, executed on
    /// the demo grid, returning the final grid and history.
    fn transpose_history() -> (Grid, History) {
        let mut grid = demo_grid();
        let mut history = History::new();

        // Columns-into-rows: dept + salary become key/value columns.
        let op = Operation::transpose_columns_into_rows(
            &grid,
            TransposeColumnsParams {
                start_column: 1,
                column_count: 2,
                ignore_blank_cells: true,
                fill_down: false,
                key_column_name: "key".to_string(),
                value_column_name: "value".to_string(),
            },
        )
        .unwrap();
        history.execute(op, &mut grid).unwrap();

        // Rows-into-columns on the resulting grid: pairs of rows
        // combine, the name values spread across new columns.
        let op = Operation::transpose_rows_into_columns(
            &grid,
            TransposeRowsParams {
                column: 0,
                row_count: 2,
            },
        )
        .unwrap();
        history.execute(op, &mut grid).unwrap();
        (grid, history)
    }

    // transpose operations round trip through the archiver shape
    #[test]
    fn xpose_ops_rt_through_the_archiver_shape() {
        let (grid, history) = transpose_history();
        let json = serialize(&history);
        // The serialized shape carries both discriminators and the
        // old_grid matrices.
        assert!(json.contains("\"transpose_columns_into_rows\""), "unexpected: {json}");
        assert!(json.contains("\"transpose_rows_into_columns\""), "unexpected: {json}");
        assert!(json.contains("\"old_grid\""), "unexpected: {json}");

        let parsed = parse_history(&json, &grid).unwrap();
        assert_eq!(parsed.past.as_slice(), history.past());
        assert_eq!(parsed.future.as_slice(), history.future());

        let restored = restore_history(&grid, &parsed).unwrap();
        assert_eq!(restored.past(), history.past());
        assert_eq!(restored.future(), history.future());
    }

    // restored transpose history undoes one operation at a time
    #[test]
    fn restored_xpose_hist_undoes_one_op_at() {
        let (grid, history) = transpose_history();
        let json = serialize(&history);
        let restored = load_history(&json, &grid).unwrap();
        assert_eq!(restored.len(), 2);

        // Undo reverts the rows-into-columns transpose first, then the
        // columns-into-rows one, each in a single step.
        let mut g2 = grid.clone();
        let mut h2 = restored;
        let after_first = {
            let mut g = demo_grid();
            let op = Operation::transpose_columns_into_rows(
                &g,
                TransposeColumnsParams {
                    start_column: 1,
                    column_count: 2,
                    ignore_blank_cells: true,
                    fill_down: false,
                    key_column_name: "key".to_string(),
                    value_column_name: "value".to_string(),
                },
            )
            .unwrap();
            let mut h = History::new();
            h.execute(op, &mut g).unwrap();
            g
        };
        assert!(h2.undo(&mut g2));
        assert_eq!(g2, after_first);
        assert!(h2.undo(&mut g2));
        assert_eq!(g2, demo_grid());
        // And redo replays both.
        assert!(h2.redo(&mut g2));
        assert!(h2.redo(&mut g2));
        assert_eq!(g2, grid);
    }

    // parse rejects malformed transpose operations
    #[test]
    fn parse_rej_malformed_xpose_ops() {
        let grid = demo_grid();
        // Missing old_grid.
        let json = "{\"past\":[{\"op\":\"transpose_rows_into_columns\",\"column\":0,\"row_count\":2}],\"future\":[]}";
        assert!(parse_history(json, &grid).is_err());
        // Empty old_grid matrix carries no column names (documented
        // format limitation) and is rejected.
        let json = "{\"past\":[{\"op\":\"transpose_rows_into_columns\",\"column\":0,\"row_count\":2,\"old_grid\":[]}],\"future\":[]}";
        assert!(parse_history(json, &grid).is_err());
        // Wrong type for a params field.
        let json = "{\"past\":[{\"op\":\"transpose_rows_into_columns\",\"column\":\"0\",\"row_count\":2,\"old_grid\":[{\"name\":\"Alice\"}]}],\"future\":[]}";
        assert!(parse_history(json, &grid).is_err());
        // Params invalid against the reconstructed old grid (start
        // column beyond its width) — the constructor re-validates.
        let json = "{\"past\":[{\"op\":\"transpose_columns_into_rows\",\"start_column\":99,\"column_count\":1,\"ignore_blank_cells\":true,\"fill_down\":false,\"key_column_name\":\"k\",\"value_column_name\":\"v\",\"old_grid\":[{\"name\":\"Alice\",\"dept\":\"Engineering\",\"salary\":95000}]}],\"future\":[]}";
        assert!(parse_history(json, &grid).is_err());
        // old_grid cells in an unknown shape.
        let json = "{\"past\":[{\"op\":\"transpose_rows_into_columns\",\"column\":0,\"row_count\":2,\"old_grid\":[{\"name\":[1,2]}]}],\"future\":[]}";
        assert!(parse_history(json, &grid).is_err());
    }
}
