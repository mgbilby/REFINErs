//! End-to-end integration scenarios — the final verification suite
//! exercising feature combinations across the crate.
//!
//! # Scope note: the "export" legs
//!
//! `refiners-core` deliberately contains importers only: every exporter
//! (CSV/JSON/HTML/SQL/template/xlsx/archive) lives in `refiners-export`,
//! and operation JSON serialization lives in `refiners-export`'s private
//! `operation_to_json`. The round-trip legs below therefore use
//! refiners-core-native serialization:
//!
//! - per-cell round-trips through the shared [`value_to_json`] /
//!   [`json_to_value`] mapping, and
//! - a minimal test-local CSV writer ([`grid_to_csv`]) whose output is
//!   re-imported through [`import_csv`] (string-only grids).
//!
//! True exporter round-trips and operation-JSON serialization
//! round-trips have companion tests in `refiners-export` (this module
//! covers `refiners-core`).
//!
//! Wire this module into `lib.rs` as `#[cfg(test)] mod
//! integration_tests;` — everything here is test-only.

use crate::cell::Cell;
use crate::cluster::{cluster_column, Keyer};
use crate::column::ColumnModel;
use crate::data_extend::{CellExtData, DataExtProperty, DataExtendOperation};
use crate::error::RefineError;
use crate::facet::{judgment_facet, text_facet};
use crate::fetch_url::plan_url_fetches;
use crate::grel::{eval, transform_column_with_options, OnError, TransformOptions};
use crate::grid::Grid;
use crate::history::{History, Operation};
use crate::importer::{
    import_archive, import_csv, import_json, import_rdf, import_sql, import_xml, ArchiveFormat,
    ArchiveOptions, CsvOptions, JsonOptions, RdfFormat, RdfOptions, SqlOptions, XmlOptions,
};
use crate::recon::{Recon, ReconCandidate, ReconJudgment};
use crate::row::Row;
use crate::value::CellValue;
use crate::value_json::{json_to_value, value_to_json};

/// 0-based index of the column named `name`.
fn col_index(grid: &Grid, name: &str) -> usize {
    grid.column_model()
        .names()
        .iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("column {name:?} not found"))
}

/// The value of the cell at (`row`, `col`).
fn cell(grid: &Grid, row: usize, col: usize) -> &CellValue {
    grid.row(row).unwrap().get(col).unwrap().value()
}

/// Round-trips every cell through the shared JSON mapping, allowing
/// only the mapping's documented losses: dates come back as their ISO
/// strings and non-finite numbers come back as null.
fn assert_json_round_trip(grid: &Grid) {
    for row in grid.rows() {
        for c in row.cells() {
            let v = c.value();
            let back = json_to_value(&value_to_json(v)).unwrap();
            match v {
                CellValue::Date(iso) => assert_eq!(&back, &CellValue::string(iso.clone())),
                CellValue::Number(n) if !n.is_finite() => assert_eq!(back, CellValue::Null),
                _ => assert_eq!(&back, v),
            }
        }
    }
}

/// Renders one CSV field, quoting when required (RFC 4180 style).
fn csv_field(text: &str) -> String {
    if text.chars().any(|c| matches!(c, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// A minimal CSV writer for the round-trip leg: header row from the
/// column names, null cells as empty fields. Exact for
/// string/number/boolean grids; dates and errors render as their plain
/// text (sufficient for these scenarios).
fn grid_to_csv(grid: &Grid) -> String {
    fn render(value: &CellValue) -> String {
        match value {
            CellValue::Null => String::new(),
            CellValue::String(s) => s.clone(),
            CellValue::Number(n) => n.to_string(),
            CellValue::Boolean(b) => b.to_string(),
            CellValue::Date(iso) => iso.clone(),
            CellValue::Error(msg) => msg.clone(),
        }
    }
    let mut out = String::new();
    let header: Vec<String> = grid
        .column_model()
        .names()
        .iter()
        .map(|n| csv_field(n))
        .collect();
    out.push_str(&header.join(","));
    out.push('\n');
    for row in grid.rows() {
        let fields: Vec<String> = row
            .cells()
            .iter()
            .map(|c| csv_field(&render(c.value())))
            .collect();
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    out
}

/// Builds an in-memory ZIP archive (stored entries) for the archive
/// import scenario.
fn zip_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::<u8>::new()));
    for (name, content) in entries {
        // Stored (uncompressed) entries need no compression feature;
        // the default method under this crate's feature set is
        // Deflated, so the method is set explicitly.
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file(*name, options).unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// A recon record with the given judgment and (optional) matched
/// candidate.
fn recon(judgment: ReconJudgment, candidate: Option<ReconCandidate>) -> Recon {
    Recon {
        judgment,
        matched: candidate.clone(),
        candidates: candidate.into_iter().collect(),
        service: "https://example.org/recon".to_string(),
        error: None,
    }
}

/// Serializes a grid to a DTO-style JSON shape mirroring the
/// refiners-web `GridDto` conventions: `{"columns": [...], "rows":
/// [[{"v": value, "r": recon, "ext": ext_data}, ...], ...]}`. The
/// actual `GridDto` type lives in refiners-web (OPFS persistence), not
/// refiners-core, so this helper simulates the save leg with the shared
/// refiners-core serializers ([`value_to_json`], [`Recon::to_json`],
/// [`CellExtData::to_json`]).
fn grid_to_dto_json(grid: &Grid) -> serde_json::Value {
    let columns: Vec<serde_json::Value> = grid
        .column_model()
        .names()
        .iter()
        .map(|n| serde_json::Value::String(n.clone()))
        .collect();
    let rows: Vec<serde_json::Value> = grid
        .rows()
        .iter()
        .map(|row| {
            serde_json::Value::Array(
                row.cells()
                    .iter()
                    .map(|c| {
                        let mut obj = serde_json::Map::new();
                        obj.insert("v".to_string(), value_to_json(c.value()));
                        obj.insert(
                            "r".to_string(),
                            match c.recon() {
                                Some(r) => r.to_json(),
                                None => serde_json::Value::Null,
                            },
                        );
                        obj.insert(
                            "ext".to_string(),
                            match c.ext_data() {
                                Some(e) => e.to_json(),
                                None => serde_json::Value::Null,
                            },
                        );
                        serde_json::Value::Object(obj)
                    })
                    .collect(),
            )
        })
        .collect();
    let mut obj = serde_json::Map::new();
    obj.insert("columns".to_string(), serde_json::Value::Array(columns));
    obj.insert("rows".to_string(), serde_json::Value::Array(rows));
    serde_json::Value::Object(obj)
}

/// Rebuilds a grid from the DTO-style JSON shape produced by
/// [`grid_to_dto_json`] (the simulated load leg).
fn grid_from_dto_json(json: &serde_json::Value) -> Result<Grid, RefineError> {
    let obj = json.as_object().ok_or_else(|| {
        RefineError::Expression("dto: expected a JSON object".to_string())
    })?;
    let columns = obj
        .get("columns")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| RefineError::Expression("dto: missing columns array".to_string()))?;
    let names: Vec<String> = columns
        .iter()
        .map(|c| c.as_str().unwrap_or_default().to_string())
        .collect();
    let column_model = ColumnModel::new(names)?;
    let rows_json = obj
        .get("rows")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| RefineError::Expression("dto: missing rows array".to_string()))?;
    let mut rows = Vec::with_capacity(rows_json.len());
    for row_json in rows_json {
        let cells_json = row_json.as_array().ok_or_else(|| {
            RefineError::Expression("dto: expected a row array".to_string())
        })?;
        let mut cells = Vec::with_capacity(cells_json.len());
        for cell_json in cells_json {
            let cell_obj = cell_json.as_object().ok_or_else(|| {
                RefineError::Expression("dto: expected a cell object".to_string())
            })?;
            let value = json_to_value(cell_obj.get("v").unwrap_or(&serde_json::Value::Null))?;
            let mut cell = Cell::new(value);
            match cell_obj.get("r") {
                Some(serde_json::Value::Null) | None => {}
                Some(r) => cell.set_recon(Some(Recon::from_json(r).map_err(|e| {
                    RefineError::Expression(format!("dto recon: {e}"))
                })?)),
            }
            match cell_obj.get("ext") {
                Some(serde_json::Value::Null) | None => {}
                Some(e) => cell.set_ext_data(Some(CellExtData::from_json(e)?)),
            }
            cells.push(cell);
        }
        rows.push(Row::new(cells));
    }
    Grid::with_rows(column_model, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scenario 1: CSV import -> GREL transform (on-error policy) ->
    /// cluster -> merge -> undo/redo -> serialization round-trips.
    // csv import transform cluster merge round trip
    #[test]
    fn csv_import_transform_cluster_merge_rt() {
        // Import (no number inference: every cell stays a string).
        let csv = "name,city\n\" Alice \",Paris\nalice,Paris\nBob,Lyon\n";
        let options = CsvOptions {
            infer_numbers: false,
            ..CsvOptions::default()
        };
        let mut grid = import_csv(csv, &options).unwrap();
        assert_eq!(grid.len(), 3);
        let name_col = col_index(&grid, "name");
        // Quoted fields keep their interior whitespace.
        assert_eq!(cell(&grid, 0, name_col), &CellValue::string(" Alice "));

        // GREL transform with an explicit on-error policy, applied as
        // a mass-edit operation so it participates in undo/redo.
        let transform_options = TransformOptions {
            on_error: OnError::KeepOriginal,
        };
        let values =
            transform_column_with_options(&grid, name_col, "trim(value)", &transform_options)
                .unwrap();
        let edits: Vec<(usize, CellValue)> = values.into_iter().enumerate().collect();
        let mut history = History::new();
        history
            .execute(
                Operation::mass_edit(&grid, name_col, edits).unwrap(),
                &mut grid,
            )
            .unwrap();
        assert_eq!(cell(&grid, 0, name_col), &CellValue::string("Alice"));
        assert_eq!(cell(&grid, 1, name_col), &CellValue::string("alice"));

        // Cluster with the fingerprint keyer (case-insensitive) and
        // merge the pair.
        let clusters = cluster_column(&grid, name_col, &Keyer::Fingerprint).unwrap();
        let pair = clusters
            .iter()
            .find(|c| c.members.len() == 2)
            .expect("one two-member cluster");
        assert_eq!(pair.members[0].0, 0);
        assert_eq!(pair.members[1].0, 1);
        history
            .execute(
                Operation::merge_cluster(&grid, name_col, pair).unwrap(),
                &mut grid,
            )
            .unwrap();
        // The representative wins the frequency tie by earliest row,
        // so both cells now hold "Alice".
        assert_eq!(cell(&grid, 0, name_col), &CellValue::string("Alice"));
        assert_eq!(cell(&grid, 1, name_col), &CellValue::string("Alice"));

        // Undo/redo the merge.
        assert!(history.undo(&mut grid));
        assert_eq!(cell(&grid, 1, name_col), &CellValue::string("alice"));
        assert!(history.redo(&mut grid));
        assert_eq!(cell(&grid, 1, name_col), &CellValue::string("Alice"));

        // Round-trip legs: the shared JSON mapping per cell, and a CSV
        // text round-trip through the importer.
        assert_json_round_trip(&grid);
        let reimported = import_csv(&grid_to_csv(&grid), &options).unwrap();
        assert_eq!(
            reimported.column_model().names(),
            grid.column_model().names()
        );
        for r in 0..grid.len() {
            for c in 0..grid.column_model().len() {
                assert_eq!(cell(&reimported, r, c), cell(&grid, r, c));
            }
        }
    }

    /// Scenario 2: JSON import -> recon model -> judgment operations
    /// -> GREL/facet visibility -> history undo/redo.
    #[test]
    fn json_import_recon_judgments_undo_redo() {
        let json = r#"[{"name": "Alice", "city": "Paris"}, {"name": "Bob", "city": "Lyon"}]"#;
        let mut grid = import_json(json, &JsonOptions::default()).unwrap();
        assert_eq!(grid.len(), 2);
        let name_col = col_index(&grid, "name");

        // Attach recon data through judgment operations.
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Alice".to_string(),
            types: vec!["Q5".to_string()],
            score: 99.0,
        };
        let mut history = History::new();
        history
            .execute(
                Operation::set_recon(
                    &grid,
                    0,
                    name_col,
                    Some(recon(ReconJudgment::Matched, Some(candidate))),
                )
                .unwrap(),
                &mut grid,
            )
            .unwrap();
        history
            .execute(
                Operation::set_recon(&grid, 1, name_col, Some(recon(ReconJudgment::New, None)))
                    .unwrap(),
                &mut grid,
            )
            .unwrap();

        // GREL sees the judgments; the judgment facet counts them.
        assert_eq!(
            eval("cell.recon.judgment", &grid, 0, name_col).unwrap(),
            CellValue::string("matched")
        );
        assert_eq!(
            eval("cell.recon.judgment", &grid, 1, name_col).unwrap(),
            CellValue::string("new")
        );
        assert_eq!(
            eval("cell.recon.match.id", &grid, 0, name_col).unwrap(),
            CellValue::string("Q42")
        );
        let stats = judgment_facet(&grid, name_col).unwrap();
        assert_eq!(stats.matched, 1);
        assert_eq!(stats.new, 1);
        assert_eq!(stats.no_recon, 0);

        // Undo both judgment operations: no recon anywhere.
        assert!(history.undo(&mut grid));
        assert!(history.undo(&mut grid));
        let stats = judgment_facet(&grid, name_col).unwrap();
        assert_eq!(stats.no_recon, 2);
        assert_eq!(stats.matched, 0);
        assert_eq!(stats.new, 0);

        // Redo restores them exactly.
        assert!(history.redo(&mut grid));
        assert!(history.redo(&mut grid));
        let stats = judgment_facet(&grid, name_col).unwrap();
        assert_eq!(stats.matched, 1);
        assert_eq!(stats.new, 1);
        assert_json_round_trip(&grid);
    }

    /// Scenario 3: RDF import -> GREL bracket access on predicate
    /// IRIs -> facet -> serialization round-trip.
    // rdf import bracket access facet round trip
    #[test]
    fn rdf_import_bracket_access_facet_rt() {
        let ntriples = "<http://ex.org/s1> <http://ex.org/p/name> \"Alice\" .\n\
                        <http://ex.org/s1> <http://ex.org/p/knows> <http://ex.org/s2> .\n\
                        <http://ex.org/s2> <http://ex.org/p/name> \"Bob\" .\n";
        let options = RdfOptions {
            format: RdfFormat::NTriples,
            ..RdfOptions::default()
        };
        let grid = import_rdf(ntriples, &options).unwrap();
        assert_eq!(grid.len(), 2);
        let name_col = col_index(&grid, "http://ex.org/p/name");
        let knows_col = col_index(&grid, "http://ex.org/p/knows");

        // Predicate IRIs are not valid identifiers, so GREL needs
        // bracket access on the `cells` map.
        assert_eq!(
            eval("cells[\"http://ex.org/p/name\"]", &grid, 0, 0).unwrap(),
            CellValue::string("Alice")
        );
        assert_eq!(
            eval("cells[\"http://ex.org/p/knows\"]", &grid, 0, 0).unwrap(),
            CellValue::string("http://ex.org/s2")
        );
        assert_eq!(cell(&grid, 1, name_col), &CellValue::string("Bob"));
        assert_eq!(cell(&grid, 1, knows_col), &CellValue::Null);

        // Facet over the predicate column.
        let facet = text_facet(&grid, name_col).unwrap();
        assert_eq!(facet.len(), 2);
        assert!(facet.contains(&("Alice".to_string(), 1)));
        assert!(facet.contains(&("Bob".to_string(), 1)));

        assert_json_round_trip(&grid);
    }

    /// Scenario 4: data extension — build the operation, apply it,
    /// read the extended data through `cell.recon.ext`, revert.
    #[test]
    fn data_extension_apply_ext_access_revert() {
        let mut grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::string("Alice")]),
                Row::from_values(vec![CellValue::string("Bob")]),
            ],
        )
        .unwrap();
        // Realistic precondition: the source cell carries a recon
        // match (extension fetches data for reconciled cells).
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Alice".to_string(),
            types: vec!["Q5".to_string()],
            score: 99.0,
        };
        let mut history = History::new();
        history
            .execute(
                Operation::set_recon(
                    &grid,
                    0,
                    0,
                    Some(recon(ReconJudgment::Matched, Some(candidate))),
                )
                .unwrap(),
                &mut grid,
            )
            .unwrap();

        let properties = vec![DataExtProperty {
            id: "P569".to_string(),
            name: "date of birth".to_string(),
            target_column_name: "dob".to_string(),
        }];
        let fetched = vec![
            vec![CellValue::string("1952-03-11")],
            vec![CellValue::Null], // no match -> nothing fetched
        ];
        let op = DataExtendOperation::data_extend_with_data(&grid, 0, properties, fetched).unwrap();
        let original = grid.clone();
        history.execute(Operation::DataExtend(op), &mut grid).unwrap();

        // The target column is added and populated.
        let dob_col = col_index(&grid, "dob");
        assert_eq!(cell(&grid, 0, dob_col), &CellValue::string("1952-03-11"));
        assert_eq!(cell(&grid, 1, dob_col), &CellValue::Null);

        // GREL reads the extended data off the source cells.
        assert_eq!(
            eval("cell.recon.ext.P569", &grid, 0, 0).unwrap(),
            CellValue::string("1952-03-11")
        );
        // The null fetched value was not written, so the access
        // yields null.
        assert_eq!(
            eval("cell.recon.ext.P569", &grid, 1, 0).unwrap(),
            CellValue::Null
        );
        // ...and the extended value is also an ordinary column.
        assert_eq!(
            eval("cells[\"dob\"]", &grid, 0, 0).unwrap(),
            CellValue::string("1952-03-11")
        );

        // Revert restores the column model and the ext data exactly.
        assert!(history.undo(&mut grid));
        assert_eq!(grid, original);
    }

    /// Scenario 5: archive import (ZIP, mixed formats) -> multi-file
    /// merge -> GREL transform.
    // archive import mixed formats merge transform
    #[test]
    fn arch_imp_mixed_fmts_merge_xform() {
        let bytes = zip_bytes(&[
            ("people.csv", "name,city\nAlice,Paris\n"),
            ("more.json", r#"[{"name": "Bob", "country": "FR"}]"#),
        ]);
        let mut grid =
            import_archive(&bytes, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap();

        // Rows are concatenated in entry order; columns are the union
        // of names in first-seen order, padded with nulls.
        assert_eq!(grid.len(), 2);
        let name_col = col_index(&grid, "name");
        let city_col = col_index(&grid, "city");
        let country_col = col_index(&grid, "country");
        assert_eq!(cell(&grid, 0, name_col), &CellValue::string("Alice"));
        assert_eq!(cell(&grid, 1, name_col), &CellValue::string("Bob"));
        assert_eq!(cell(&grid, 0, city_col), &CellValue::string("Paris"));
        assert_eq!(cell(&grid, 1, city_col), &CellValue::Null);
        assert_eq!(cell(&grid, 0, country_col), &CellValue::Null);
        assert_eq!(cell(&grid, 1, country_col), &CellValue::string("FR"));

        // Transform the merged grid: add a column computed by GREL.
        let options = TransformOptions {
            on_error: OnError::FailFast,
        };
        let op =
            Operation::add_column(&grid, name_col, "upper", "value.toUppercase()", &options)
                .unwrap();
        let mut history = History::new();
        history.execute(op, &mut grid).unwrap();
        let upper_col = col_index(&grid, "upper");
        assert_eq!(cell(&grid, 0, upper_col), &CellValue::string("ALICE"));
        assert_eq!(cell(&grid, 1, upper_col), &CellValue::string("BOB"));

        assert_json_round_trip(&grid);
    }

    /// Scenario 6: history round-trip across every operation type —
    /// execute a chain covering all variants, then undo everything
    /// back to the original grid and redo everything forward again.
    #[test]
    fn history_round_trip_all_operation_types() {
        let mut grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string(), "age".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::string("Alice"), CellValue::number(30.0)]),
                Row::from_values(vec![CellValue::string("Bob"), CellValue::number(25.0)]),
                Row::from_values(vec![CellValue::string("Carol"), CellValue::number(40.0)]),
            ],
        )
        .unwrap();
        let original = grid.clone();
        let mut history = History::new();

        // 1. SetCell.
        history
            .execute(
                Operation::set_cell(&grid, 0, 0, CellValue::string("Alicia")).unwrap(),
                &mut grid,
            )
            .unwrap();
        // 2. MassEdit.
        history
            .execute(
                Operation::mass_edit(
                    &grid,
                    1,
                    vec![(0, CellValue::number(31.0)), (1, CellValue::number(26.0))],
                )
                .unwrap(),
                &mut grid,
            )
            .unwrap();
        // 3. RenameColumn.
        history
            .execute(
                Operation::RenameColumn {
                    index: 1,
                    old: "age".to_string(),
                    new: "years".to_string(),
                },
                &mut grid,
            )
            .unwrap();
        // 4. AddColumn (GREL-computed).
        let options = TransformOptions {
            on_error: OnError::FailFast,
        };
        history
            .execute(
                Operation::add_column(&grid, 0, "upper", "value.toUppercase()", &options).unwrap(),
                &mut grid,
            )
            .unwrap();
        assert_eq!(cell(&grid, 0, 1), &CellValue::string("ALICIA"));
        // 5. MoveColumn: [name, upper, years] -> [upper, name, years].
        history
            .execute(Operation::move_column(&grid, 1, 0).unwrap(), &mut grid)
            .unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["upper".to_string(), "name".to_string(), "years".to_string()]
        );
        // 6. SetRecon.
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Alicia".to_string(),
            types: vec!["Q5".to_string()],
            score: 77.0,
        };
        history
            .execute(
                Operation::set_recon(
                    &grid,
                    0,
                    0,
                    Some(recon(ReconJudgment::Matched, Some(candidate))),
                )
                .unwrap(),
                &mut grid,
            )
            .unwrap();
        // 7. MassSetRecon.
        history
            .execute(
                Operation::mass_set_recon(
                    &grid,
                    0,
                    vec![(1, Some(recon(ReconJudgment::New, None)))],
                )
                .unwrap(),
                &mut grid,
            )
            .unwrap();
        // 8. RemoveColumn (removes "name" at index 1).
        history
            .execute(Operation::remove_column(&grid, 1).unwrap(), &mut grid)
            .unwrap();
        // 9. DataExtend on the first column.
        let properties = vec![DataExtProperty {
            id: "P31".to_string(),
            name: "instance of".to_string(),
            target_column_name: "instance".to_string(),
        }];
        let fetched = vec![vec![CellValue::string("Q5")]; grid.len()];
        let ext_op =
            DataExtendOperation::data_extend_with_data(&grid, 0, properties, fetched).unwrap();
        history
            .execute(Operation::DataExtend(ext_op), &mut grid)
            .unwrap();

        let final_grid = grid.clone();
        assert_eq!(history.len(), 9);

        // Undo everything: the exact original state returns.
        while history.undo(&mut grid) {}
        assert_eq!(grid, original);
        // Redo everything: the exact final state returns.
        while history.redo(&mut grid) {}
        assert_eq!(grid, final_grid);

        assert_json_round_trip(&grid);
    }

    /// Scenario 7: SQL dump import -> GREL transform -> round-trip
    /// legs (refiners-core-native serialization; see the module docs).
    #[test]
    fn sql_import_transform_round_trip() {
        let dump = "CREATE TABLE people (name TEXT, age INTEGER);\n\
                    INSERT INTO people VALUES ('Alice', 30);\n\
                    INSERT INTO people VALUES ('Bob', NULL);\n";
        let mut grid = import_sql(dump, &SqlOptions::default()).unwrap();
        assert_eq!(grid.len(), 2);
        let name_col = col_index(&grid, "name");
        let age_col = col_index(&grid, "age");
        assert_eq!(cell(&grid, 0, name_col), &CellValue::string("Alice"));
        assert_eq!(cell(&grid, 0, age_col), &CellValue::number(30.0));
        assert_eq!(cell(&grid, 1, age_col), &CellValue::Null);

        // Transform: add a column computed by GREL.
        let options = TransformOptions {
            on_error: OnError::FailFast,
        };
        let op =
            Operation::add_column(&grid, name_col, "upper", "value.toUppercase()", &options)
                .unwrap();
        let mut history = History::new();
        history.execute(op, &mut grid).unwrap();
        let upper_col = col_index(&grid, "upper");
        assert_eq!(cell(&grid, 0, upper_col), &CellValue::string("ALICE"));
        assert_eq!(cell(&grid, 1, upper_col), &CellValue::string("BOB"));

        // Round-trip legs: the shared JSON mapping per cell, and a
        // CSV text round-trip (string/number/null grid, no booleans,
        // which CSV inference would not reproduce).
        assert_json_round_trip(&grid);
        let reimported = import_csv(&grid_to_csv(&grid), &CsvOptions::default()).unwrap();
        assert_eq!(
            reimported.column_model().names(),
            grid.column_model().names()
        );
        for r in 0..grid.len() {
            for c in 0..grid.column_model().len() {
                assert_eq!(cell(&reimported, r, c), cell(&grid, r, c));
            }
        }
    }

    /// Scenario 8: archive import with RDF entries -> facet ->
    /// cluster.
    #[test]
    fn archive_import_rdf_entries_facet_cluster() {
        let bytes = zip_bytes(&[(
            "people.nt",
            "<http://ex.org/s1> <http://ex.org/p/name> \"Alice\" .\n\
             <http://ex.org/s2> <http://ex.org/p/name> \"alice\" .\n\
             <http://ex.org/s3> <http://ex.org/p/name> \"Bob\" .\n",
        )]);
        let grid = import_archive(&bytes, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap();
        assert_eq!(grid.len(), 3);
        let name_col = col_index(&grid, "http://ex.org/p/name");

        // Facet over the predicate column.
        let facet = text_facet(&grid, name_col).unwrap();
        assert_eq!(facet.len(), 3);
        assert!(facet.contains(&("Alice".to_string(), 1)));
        assert!(facet.contains(&("alice".to_string(), 1)));
        assert!(facet.contains(&("Bob".to_string(), 1)));

        // Cluster: the fingerprint keyer (case-insensitive) groups
        // the "Alice"/"alice" variants.
        let clusters = cluster_column(&grid, name_col, &Keyer::Fingerprint).unwrap();
        let pair = clusters
            .iter()
            .find(|c| c.members.len() == 2)
            .expect("one two-member cluster");
        assert_eq!(pair.members[0].0, 0);
        assert_eq!(pair.members[1].0, 1);

        assert_json_round_trip(&grid);
    }

    /// Scenario 9: full data-extension round-trip — simulated fetch
    /// (the operation stores pre-fetched data; the app layer fetches
    /// over HTTP), apply, GREL access, undo, redo.
    #[test]
    fn data_extension_full_round_trip() {
        let mut grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string()]).unwrap(),
            vec![
                Row::from_values(vec![CellValue::string("Alice")]),
                Row::from_values(vec![CellValue::string("Bob")]),
            ],
        )
        .unwrap();
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Alice".to_string(),
            types: vec!["Q5".to_string()],
            score: 99.0,
        };
        let mut history = History::new();
        history
            .execute(
                Operation::set_recon(
                    &grid,
                    0,
                    0,
                    Some(recon(ReconJudgment::Matched, Some(candidate))),
                )
                .unwrap(),
                &mut grid,
            )
            .unwrap();

        // Two properties; the second row fetched nothing (no match).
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
        let fetched = vec![
            vec![
                CellValue::string("1952-03-11"),
                CellValue::string("London"),
            ],
            vec![CellValue::Null, CellValue::Null],
        ];
        let op = DataExtendOperation::data_extend_with_data(&grid, 0, properties, fetched).unwrap();
        let original = grid.clone();
        history.execute(Operation::DataExtend(op), &mut grid).unwrap();
        let applied = grid.clone();

        // Apply: both target columns exist and are populated.
        let dob_col = col_index(&grid, "dob");
        let pob_col = col_index(&grid, "pob");
        assert_eq!(cell(&grid, 0, dob_col), &CellValue::string("1952-03-11"));
        assert_eq!(cell(&grid, 0, pob_col), &CellValue::string("London"));
        assert_eq!(cell(&grid, 1, dob_col), &CellValue::Null);
        // GREL access to both extended properties.
        assert_eq!(
            eval("cell.recon.ext.P569", &grid, 0, 0).unwrap(),
            CellValue::string("1952-03-11")
        );
        assert_eq!(
            eval("cell.recon.ext.P19", &grid, 0, 0).unwrap(),
            CellValue::string("London")
        );
        assert_eq!(
            eval("cell.recon.ext.P569", &grid, 1, 0).unwrap(),
            CellValue::Null
        );

        // Undo: columns and ext data revert; GREL access yields null.
        assert!(history.undo(&mut grid));
        assert_eq!(grid, original);
        assert_eq!(
            eval("cell.recon.ext.P569", &grid, 0, 0).unwrap(),
            CellValue::Null
        );

        // Redo: the applied state returns exactly.
        assert!(history.redo(&mut grid));
        assert_eq!(grid, applied);
        assert_eq!(
            eval("cell.recon.ext.P569", &grid, 0, 0).unwrap(),
            CellValue::string("1952-03-11")
        );

        assert_json_round_trip(&grid);
    }

    /// Scenario 10: OPFS-style save/load round-trip with ext data.
    /// The real `GridDto` lives in refiners-web; this simulates the
    /// DTO conventions at the refiners-core level (see
    /// [`grid_to_dto_json`]) — a companion test against the real
    /// GridDto belongs in refiners-web.
    #[test]
    fn grid_dto_round_trip_with_ext_data() {
        // Build a grid whose first cell carries value + recon + ext
        // data; the second is plain.
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Alice".to_string(),
            types: vec!["Q5".to_string()],
            score: 99.0,
        };
        let mut cell0 = Cell::new(CellValue::string("Alice"));
        cell0.set_recon(Some(recon(ReconJudgment::Matched, Some(candidate))));
        let mut ext = CellExtData::new();
        ext.insert("P569", CellValue::string("1952-03-11"));
        ext.insert("P19", CellValue::string("London"));
        cell0.set_ext_data(Some(ext));
        let grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string()]).unwrap(),
            vec![
                Row::new(vec![cell0]),
                Row::new(vec![Cell::new(CellValue::string("Bob"))]),
            ],
        )
        .unwrap();

        // Save then load: the grid must survive exactly.
        let saved = grid_to_dto_json(&grid);
        let loaded = grid_from_dto_json(&saved).unwrap();
        assert_eq!(loaded, grid);

        // The loaded grid still answers GREL recon/ext access.
        assert_eq!(
            eval("cell.recon.ext.P569", &loaded, 0, 0).unwrap(),
            CellValue::string("1952-03-11")
        );
        assert_eq!(
            eval("cell.recon.judgment", &loaded, 0, 0).unwrap(),
            CellValue::string("matched")
        );

        // A round-trip through the serialized text form, not just
        // the in-memory Value.
        let text = serde_json::to_string(&saved).unwrap();
        let reparsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        let reloaded = grid_from_dto_json(&reparsed).unwrap();
        assert_eq!(reloaded, grid);
    }

    /// Scenario 11: importer element ordering (issue #2863 audit) —
    /// the JSON and XML importers must preserve document order for
    /// columns and rows. Upstream OpenRefine sorts columns by
    /// popularity (the #2863 complaint); these importers never sort —
    /// JSON iterates keys in document order (serde_json
    /// `preserve_order`) and registers columns first-seen, and XML
    /// walks elements in document order with the same first-seen
    /// registration. These tests pin the document-order behavior.
    #[test]
    fn importers_preserve_document_order() {
        // JSON: object keys in non-alphabetical document order,
        // including a nested object (paths joined with "/").
        let grid = import_json(
            "{\"b\": 1, \"a\": 2, \"c\": {\"z\": 1, \"y\": 2}}",
            &JsonOptions::default(),
        )
        .unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "b".to_string(),
                "a".to_string(),
                "c/z".to_string(),
                "c/y".to_string()
            ]
        );

        // XML: sibling elements in non-alphabetical document order;
        // rows also follow document order.
        let grid = import_xml(
            "<root><row><b>1</b><a>2</a></row><row><b>3</b><a>4</a></row></root>",
            &XmlOptions::default(),
        )
        .unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.column_model().names(),
            &["b".to_string(), "a".to_string()]
        );
        assert_eq!(cell(&grid, 0, 0), &CellValue::number(1.0));
        assert_eq!(cell(&grid, 1, 0), &CellValue::number(3.0));
        assert_eq!(cell(&grid, 0, 1), &CellValue::number(2.0));
        assert_eq!(cell(&grid, 1, 1), &CellValue::number(4.0));
    }

    /// Scenario: cross-row `rowAt` access (issue #200) and the GREL
    /// index-bracket semantics (the `.grel_index` rewrite) through the
    /// public transform API, including the on-error policy capturing
    /// the non-indexable-receiver error (bit-field leak fix).
    // cross row row at and index semantics transform
    #[test]
    fn cross_row_at_and_idx_semantics_xform() {
        let csv = "name,city\nAlice,Paris\nBob,Lyon\nCarol,Nice\n";
        let options = CsvOptions {
            infer_numbers: false,
            ..CsvOptions::default()
        };
        let grid = import_csv(csv, &options).unwrap();
        let city_col = col_index(&grid, "city");
        let fail_fast = TransformOptions {
            on_error: OnError::FailFast,
        };

        // Cross-row access: every row reads the FIRST row's city.
        let values =
            transform_column_with_options(&grid, city_col, "rowAt(0).cells[\"city\"]", &fail_fast)
                .unwrap();
        assert_eq!(values.len(), 3);
        for v in &values {
            assert_eq!(v, &CellValue::string("Paris"));
        }

        // Index brackets keep working through the rewrite: map access
        // chained into string char access.
        let values =
            transform_column_with_options(&grid, city_col, "cells[\"city\"][0]", &fail_fast)
                .unwrap();
        assert_eq!(values[0], CellValue::string("P"));
        assert_eq!(values[1], CellValue::string("L"));
        assert_eq!(values[2], CellValue::string("N"));

        // INT receivers are not indexable (bit-field leak fix): the
        // StoreError policy captures the evaluation error message.
        let store = TransformOptions {
            on_error: OnError::StoreError,
        };
        let values =
            transform_column_with_options(&grid, city_col, "rowIndex[0]", &store).unwrap();
        for v in &values {
            match v {
                CellValue::Error(m) => assert!(m.contains("non-indexable"), "message: {m}"),
                other => panic!("expected a stored error, got {other:?}"),
            }
        }

        // Negative array indices error (stricter than rhai native,
        // which counts from the end).
        let values = transform_column_with_options(&grid, city_col, "[1, 2][-1]", &store).unwrap();
        assert!(matches!(&values[0], CellValue::Error(m) if m.contains("out of bounds")));

        // Transforms never modify the grid; the string-only grid
        // round-trips exactly through the shared JSON mapping.
        assert_eq!(cell(&grid, 0, city_col), &CellValue::string("Paris"));
        assert_json_round_trip(&grid);
    }

    /// Scenario: fetch-url PLANNING path (no network) —
    /// `plan_url_fetches` evaluates a URL-building GREL expression per
    /// row through the public `eval` entry point (fetch_url.rs calls
    /// eval in a per-row loop — the perf-sensitive path for the rowAt
    /// conditional grid capture). Pins planning semantics: per-row
    /// evaluation, row selection, empty-result skipping, error
    /// propagation, and that expressions with and without `rowAt`
    /// both plan correctly.
    #[test]
    fn fetch_url_planning_evaluates_per_row() {
        let csv = "id,base\n1,alice\n2,bob\n3,carol\n";
        let options = CsvOptions {
            infer_numbers: false,
            ..CsvOptions::default()
        };
        let grid = import_csv(csv, &options).unwrap();
        let base_col = col_index(&grid, "base");

        // Plain per-row URL building with bracket access (no rowAt:
        // the engine skips the grid capture entirely).
        let planned =
            plan_url_fetches(&grid, base_col, "\"https://example.com/\" + cells[\"base\"]", None)
                .unwrap();
        assert_eq!(
            planned,
            vec![
                (0, "https://example.com/alice".to_string()),
                (1, "https://example.com/bob".to_string()),
                (2, "https://example.com/carol".to_string()),
            ]
        );

        // With rowAt (cross-row access): the conditional capture is
        // active, and every row still plans correctly — each URL uses
        // row 0's base plus the row's own index.
        let planned = plan_url_fetches(
            &grid,
            base_col,
            "\"https://example.com/\" + rowAt(0).cells[\"base\"] + \"/\" + rowIndex",
            None,
        )
        .unwrap();
        assert_eq!(
            planned,
            vec![
                (0, "https://example.com/alice/0".to_string()),
                (1, "https://example.com/alice/1".to_string()),
                (2, "https://example.com/alice/2".to_string()),
            ]
        );

        // Row selection: only the selected rows are visited, in order.
        let planned = plan_url_fetches(
            &grid,
            base_col,
            "\"https://example.com/\" + cells[\"base\"]",
            Some(&[2, 0]),
        )
        .unwrap();
        assert_eq!(
            planned,
            vec![
                (2, "https://example.com/carol".to_string()),
                (0, "https://example.com/alice".to_string()),
            ]
        );

        // Rows whose expression result is empty text are skipped.
        let planned = plan_url_fetches(
            &grid,
            base_col,
            "if(rowIndex == 1, \"\", \"https://example.com/\" + cells[\"base\"])",
            None,
        )
        .unwrap();
        assert_eq!(
            planned,
            vec![
                (0, "https://example.com/alice".to_string()),
                (2, "https://example.com/carol".to_string()),
            ]
        );

        // Expression errors propagate (fail fast), and an out-of-range
        // row selection is an error.
        assert!(plan_url_fetches(&grid, base_col, "1 / 0", None).is_err());
        assert!(plan_url_fetches(&grid, base_col, "value", Some(&[99])).is_err());
    }
}
