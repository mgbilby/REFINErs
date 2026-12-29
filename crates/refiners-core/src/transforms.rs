//! Common transforms: plain Rust implementations of OpenRefine's
//! one-click "Common transforms" menu items (Edit cells → Common
//! transforms) that are not already trivial GREL calls.
//!
//! Each function documents its OpenRefine counterpart, verified
//! against OpenRefine's `menu-edit-cells.js`. Trim and the case
//! transforms are intentionally absent: OpenRefine implements those
//! menu items as exactly the GREL expressions `value.trim()`,
//! `value.toUppercase()`, `value.toLowercase()` and
//! `value.toTitlecase()`, which [`crate::grel`] already provides.
//!
//! | Function | OpenRefine counterpart |
//! |----------|------------------------|
//! | [`collapse_whitespace`] | "Collapse consecutive whitespace" — `value.replace(/[\p{Zs}\s]+/, ' ')` |
//! | [`unescape_html_entities`] | "Unescape HTML entities" — `value.unescape('html')` |
//! | [`smart_quotes_to_ascii`] | "Replace smart quotes with ASCII" — a `replace` chain over the curly-quote code points |
//! | [`dashes_to_ascii`] | no dedicated menu item; the dash replacement commonly combined with the smart-quotes transform as a custom `replace` chain |
//! | [`clean_column_name`] / [`clean_column_names`] / [`unique_column_name`] | issue #1401 "clean column names" (no upstream implementation; rules documented on the functions) — also exposed to expressions as GREL `cleanColumnName(s)` |
//! | [`blank_down`] / [`fill_down`] | Edit cells → "Blank down" / "Fill down" — master's `BlankDownOperation` / `FillDownOperation`, ported as record-aware grid-level transforms |
//! | [`join_multi_valued_cells`] | Edit cells → "Join multi-valued cells" — master's `MultiValuedCellJoinOperation`, the group-by-key-column counterpart of [`crate::grid::split_multi_valued_cells`] |
//! | [`remove_columns`] | Multi-column removal — master's `ColumnMultiRemovalOperation`; grid-level logic for a single history variant (ours is currently a `Batch` of single removals) |
//! | [`transform_matching_rows`] / [`FacetSelection`] / [`matching_rows`] | Facet-driven mass edit (parity §1.3): apply a GREL expression to only the rows matching a facet selection, recorded as one undoable history entry |
//! | [`clean_column_names_with_history`] | issue #1401 as an undoable operation: cleans + deduplicates the grid's column names and records the changed renames as one [`Operation::MassRenameColumn`] history entry |
//!
//! All four menu items run with OpenRefine's "keep original" on-error
//! policy (see [`crate::grel::OnError`]).
//!
//! Each transform also has a `_cell` variant over [`CellValue`]:
//! string cells are transformed and every other type passes through
//! unchanged. (OpenRefine applies these transforms through GREL,
//! where a non-string receiver would raise an error handled by the
//! on-error policy; passing through unchanged is the useful library
//! behavior for a typed data model.)
//!
//! The HTML entity decoder is shared with GREL's
//! `unescape(s, "html")` via `crate::grel::unescape_html_entities`
//! so the menu item and the expression function behave identically.
//!
//! [`blank_down`] and [`fill_down`] are grid-level transforms like
//! the transposes and the multi-valued split in [`crate::grid`]:
//! they read the grid's view mode ([`GridMode`]) as master's engine
//! mode and return a NEW grid with the target column's cells
//! replaced by whole-cell installs, so recon data follows master's
//! `CellChange` semantics (blank-down installs a null cell;
//! fill-down installs the previous cell, recon included) and row
//! flagged/starred metadata is preserved. Wiring them into undoable
//! operations (old-cell capture, `history.rs` variants, archive
//! serialization) is left to the operation layer.
//!
//! [`join_multi_valued_cells`] goes further: it groups rows by the
//! key column, joins each group's values into the group's first row,
//! and drops rows left entirely blank, so the row count can shrink.
//!
//! [`transform_matching_rows`] is the undoable entry point for
//! facet-driven mass edits: it evaluates the expression only on the
//! selected rows (via [`grel::transform_rows_with_options`]) and
//! records the changes as a single [`Operation::MassEdit`] executed
//! through [`History::execute`], so undo/redo are exact — old values,
//! recon data and extension data are captured per cell. No new
//! operation variant is needed: the facet selection is an apply-time
//! concept, and MassEdit's captured changes are sufficient for
//! apply/revert/redo and for archive serialization.
//!
//! [`clean_column_names_with_history`] is the operation-level wiring
//! of issue #1401: it applies [`clean_column_names`] to the grid's
//! column model and records only the names that actually change as a
//! single [`Operation::MassRenameColumn`] executed through
//! [`History::execute`] — the existing variant captures each
//! column's old name, so undo restores the exact original names. An
//! already-clean grid is a no-op returning `Ok(0)` with no history
//! entry. Upstream has no `CleanColumnNamesOperation` to mirror (the
//! issue is still open upstream, verified against OpenRefine
//! master), so the cleaning rule itself remains our documented
//! scheme.

use std::fmt::Write as _;

use crate::cell::Cell;
use crate::error::RefineError;
use crate::grel;
use crate::grid::{Grid, GridMode};
use crate::history::{History, Operation};
use crate::row::Row;
use crate::value::CellValue;

/// Collapses every run of whitespace to a single ASCII space.
///
/// OpenRefine counterpart: Common transforms → "Collapse consecutive
/// whitespace", GREL `value.replace(/[\p{Zs}\s]+/, ' ')` — runs of
/// Unicode space separators and whitespace become one space. Like
/// that expression, leading/trailing whitespace collapses to a
/// single space rather than being removed (use GREL `trim` for
/// that). Rust's `char::is_whitespace` (Unicode White_Space) is used
/// for the run detection; it additionally counts U+0085 (NEL), which
/// Java's `\s` does not — a documented minor deviation.
pub fn collapse_whitespace(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut in_ws = false;
    let mut needs_change = false;
    let mut or_all = 0u8;
    for &b in bytes {
        or_all |= b;
        if b == b' ' {
            if in_ws {
                needs_change = true;
            }
            in_ws = true;
        } else if (0x09..=0x0D).contains(&b) {
            needs_change = true;
            in_ws = true;
        } else {
            in_ws = false;
        }
    }
    if or_all < 0x80 {
        if !needs_change {
            return s.to_owned();
        }
        let mut out = Vec::with_capacity(bytes.len());
        let mut in_ws = false;
        let mut run_start = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let is_ws = b == b' ' || (0x09..=0x0D).contains(&b);
            if is_ws {
                if !in_ws {
                    if run_start < i {
                        out.extend_from_slice(&bytes[run_start..i]);
                    }
                    out.push(b' ');
                    in_ws = true;
                }
                run_start = i + 1;
            } else {
                in_ws = false;
            }
        }
        if run_start < bytes.len() {
            out.extend_from_slice(&bytes[run_start..]);
        }
        return String::from_utf8(out).expect("ascii input");
    }
    collapse_ws_unicode(s)
}

fn collapse_ws_unicode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_whitespace = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !in_whitespace {
                out.push(' ');
                in_whitespace = true;
            }
        } else {
            out.push(c);
            in_whitespace = false;
        }
    }
    out
}

/// Cell variant of [`collapse_whitespace`]: transforms string cells,
/// passes every other type through unchanged.
pub fn collapse_whitespace_cell(value: &CellValue) -> CellValue {
    map_string(value, collapse_whitespace)
}

/// Decodes HTML entities in `s`.
///
/// OpenRefine counterpart: Common transforms → "Unescape HTML
/// entities", GREL `value.unescape('html')`. The decoder (named
/// HTML 4.01 entities plus numeric references) is shared with the
/// GREL function via `grel::unescape_html_entities`; see that
/// function's documentation for the supported entity set and the
/// documented deviations from commons-text.
pub fn unescape_html_entities(s: &str) -> String {
    grel::unescape_html_entities(s)
}

/// Cell variant of [`unescape_html_entities`]: transforms string
/// cells, passes every other type through unchanged.
pub fn unescape_html_entities_cell(value: &CellValue) -> CellValue {
    map_string(value, unescape_html_entities)
}

/// Replaces typographic ("smart") quotation marks with their ASCII
/// equivalents.
///
/// OpenRefine counterpart: Common transforms → "Replace smart quotes
/// with ASCII", GREL
/// `value.replace(/[‘’‚‛‹›]/, "\\'").replace(/[“”«»„]/, "\\\"")`.
/// The code point sets match OpenRefine's exactly:
/// single quotes U+2018 U+2019 U+201A U+201B U+2039 U+203A become
/// `'`, and double quotes U+201C U+201D U+00AB U+00BB U+201E become
/// `"`.
pub fn smart_quotes_to_ascii(s: &str) -> String {
    if s.is_ascii() {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        out.push(match c {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2039}' | '\u{203A}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{00AB}' | '\u{00BB}' | '\u{201E}' => '"',
            other => other,
        });
    }
    out
}

/// Cell variant of [`smart_quotes_to_ascii`]: transforms string
/// cells, passes every other type through unchanged.
pub fn smart_quotes_to_ascii_cell(value: &CellValue) -> CellValue {
    map_string(value, smart_quotes_to_ascii)
}

/// Replaces typographic dashes and the Unicode minus sign with the
/// ASCII hyphen-minus.
///
/// OpenRefine counterpart: there is no dedicated menu item; this is
/// the dash replacement commonly combined with "Replace smart quotes
/// with ASCII" as a custom transform (e.g.
/// `value.replace(/[‐‑‒–—―−]/, "-")`). Mapped code points:
/// U+2010 (hyphen), U+2011 (non-breaking hyphen), U+2012 (figure
/// dash), U+2013 (en dash), U+2014 (em dash), U+2015 (horizontal
/// bar) and U+2212 (minus sign) all become `-`.
pub fn dashes_to_ascii(s: &str) -> String {
    if s.is_ascii() {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        out.push(match c {
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            other => other,
        });
    }
    out
}

/// Cell variant of [`dashes_to_ascii`]: transforms string cells,
/// passes every other type through unchanged.
pub fn dashes_to_ascii_cell(value: &CellValue) -> CellValue {
    map_string(value, dashes_to_ascii)
}

/// Applies a string transform to a string cell; every other type
/// passes through unchanged.
fn map_string(value: &CellValue, f: impl Fn(&str) -> String) -> CellValue {
    match value {
        CellValue::String(s) => CellValue::String(f(s)),
        other => other.clone(),
    }
}

// --- column-name cleaning (OpenRefine issue #1401) ----------------------

/// Cleans a single column name (OpenRefine issue #1401, "clean column
/// names" — upstream has no implementation, so the rules here are a
/// documented design decision):
///
/// - leading/trailing whitespace is removed and internal whitespace
///   runs collapse to single spaces;
/// - control characters other than whitespace are dropped outright;
/// - Unicode letters and digits are kept, as are `-`, `_` and `.`;
/// - every other character becomes a word boundary (a single space),
///   so "first(name)" cleans to "first name" rather than
///   "firstname".
///
/// Returns "" when nothing keepable remains; callers substitute a
/// default — [`clean_column_names`] uses "Column".
pub fn clean_column_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending_space = false;
    for c in name.chars() {
        if c.is_whitespace() {
            pending_space = true;
        } else if c.is_control() {
            // Non-whitespace control characters are dropped.
            continue;
        } else if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
        } else {
            // Any other special character becomes a word boundary.
            pending_space = true;
        }
    }
    out
}

/// Ensures a column name is unique against the names in `taken`.
///
/// An empty `base` becomes "Column". When `base` is already taken,
/// numeric suffixes are appended — "name", "name 2", "name 3", ... —
/// until the name is free. Design decision (documented): upstream
/// issue #1401 has no canonical suffix scheme; this one is ours.
pub fn unique_column_name(base: &str, taken: &[String]) -> String {
    let base = if base.is_empty() { "Column" } else { base };
    if !taken.iter().any(|t| t == base) {
        return base.to_string();
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base} {n}");
        if !taken.iter().any(|t| t == &candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Cleans a list of column names and makes them unique, preserving
/// order: each name is cleaned with [`clean_column_name`], then
/// deduplicated against the names already emitted via
/// [`unique_column_name`] (the first occurrence keeps the cleaned
/// name). Names that clean to nothing become "Column", "Column 2",
/// ...
///
/// This is the one-call helper for import/app layers wiring issue
/// #1401; [`clean_column_names_with_history`] is the undoable
/// operation-level wiring over a grid. GREL exposes the single-name
/// cleaner as `cleanColumnName(s)` (see [`crate::grel`]).
pub fn clean_column_names(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let cleaned = clean_column_name(name);
        let unique = unique_column_name(&cleaned, &out);
        out.push(unique);
    }
    out
}

/// The cleaned, deduplicated names for a grid's current columns —
/// the read-only half of wiring issue #1401 into rename flows. An
/// operation or app-layer action applies these names to the column
/// model; import options apply them before the model is built.
///
/// Wiring notes for the flows outside this module:
/// - `importer.rs`: a `clean_names: bool` option (default `false` to
///   preserve current behavior) applied to the collected names
///   BEFORE `ColumnModel::new`, because cleaning can create
///   duplicates that `ColumnModel::new` rejects —
///   [`clean_column_names`] deduplicates them first.
/// - Operation layer: [`clean_column_names_with_history`] applies
///   the names as one undoable [`Operation::MassRenameColumn`]
///   (the existing variant captures each old name; no new variant
///   or serialization arm is needed).
pub fn cleaned_column_names(grid: &crate::grid::Grid) -> Vec<String> {
    clean_column_names(grid.column_model().names())
}

/// Cleans the grid's column names and records the rename as one
/// undoable history entry — the operation-level wiring of issue
/// #1401. The cleaning and deduplication rules are
/// [`clean_column_names`]'s (documented on [`clean_column_name`]
/// and [`unique_column_name`]); upstream has no
/// `CleanColumnNamesOperation` to mirror (the issue is still open
/// upstream, verified against OpenRefine master), so the rule
/// remains our documented scheme.
///
/// Only the columns whose names actually change are renamed, and
/// the renames are recorded as a single
/// [`Operation::MassRenameColumn`] via
/// [`Operation::mass_rename_columns`] + [`History::execute`] — the
/// existing variant captures each column's old name, so undo
/// restores the exact original names and redo re-applies the
/// cleaned ones; no new operation variant or serialization arm is
/// needed (the same reuse precedent as
/// [`transform_matching_rows`]'s MassEdit). When every name is
/// already clean and unique this is a no-op returning `Ok(0)` and
/// recording no history entry (`mass_rename_columns` requires a
/// non-empty rename list).
///
/// Returns the number of columns renamed. Cell data is untouched —
/// only the column model's names change.
pub fn clean_column_names_with_history(
    grid: &mut Grid,
    history: &mut History,
) -> Result<usize, RefineError> {
    let names = grid.column_model().names();
    let cleaned = clean_column_names(names);
    let mut renames: Vec<(usize, String)> = Vec::with_capacity(names.len());
    for (index, (old, new)) in names.iter().zip(cleaned).enumerate() {
        if old != &new {
            renames.push((index, new));
        }
    }
    if renames.is_empty() {
        return Ok(0);
    }
    let applied = renames.len();
    let op = Operation::mass_rename_columns(grid, &renames)?;
    history.execute(op, grid)?;
    Ok(applied)
}

/// Master's blank test for the down-filling transforms —
/// `ExpressionUtils.isNonBlankData` negated
/// (`modules/core/src/main/java/com/google/refine/expr/ExpressionUtils.java:111-115`):
/// a value is blank when it is null, an error, or an empty string.
/// Master does not trim, so whitespace-only strings are non-blank.
/// Mirrors the private `is_blank_data` in [`crate::grid`] (same
/// rule; kept local because that helper is not exported). This is
/// NOT [`CellValue::is_blank`], which does not count error values.
fn is_blank_data(value: &CellValue) -> bool {
    match value {
        CellValue::Null | CellValue::Error(_) => true,
        CellValue::String(s) => s.is_empty(),
        _ => false,
    }
}

/// OpenRefine's "Blank down" cell transform (Edit cells → Blank
/// down; master's `BlankDownOperation`, with the `RowVisitor.visit`
/// logic ported from `BlankDownOperation.java`): within a run of
/// equal non-blank values in `column`, every value after the first
/// is replaced by a null cell.
///
/// Returns a NEW grid; the input is untouched. Blanking installs
/// [`Cell::null`] — master's `CellChange` installs a null cell, so
/// any recon or extension data on a blanked cell is dropped, exactly
/// as upstream. Row flagged/starred metadata is preserved (master
/// mutates cells in place on the `Row` objects and likewise leaves
/// row flags alone).
///
/// The running "previous cell" resets:
/// - at every row whose KEY-column cell is non-blank, when the grid
///   is in [`GridMode::Records`] (master's `Mode.RecordBased`
///   engine), and
/// - at every blank cell in the target column (master's `else`
///   branch), in both modes.
///
/// Documented deviations from master:
/// - Master's operation is engine-dependent: it visits only the rows
///   matching the current facets/filters and carries the previous
///   cell across visited rows only. This port computes over all
///   rows; row selection is the caller's responsibility, the same
///   split as [`crate::grel::transform_column`].
/// - The record reset ports the operation's visitor rule (reset iff
///   the row's key cell is non-blank), which is not the
///   `RecordModel` range grouping of [`Grid::records`]: a
///   fully-blank row does not itself trigger the key reset (its
///   blank target cell resets the run through the blank branch).
/// - Master compares values with Java `equals`, which distinguishes
///   an `Integer` 5 from a `Double` 5.0; our single
///   [`CellValue::Number`] variant cannot, so 5 and 5.0 compare
///   equal here.
/// - Master takes the column by name and the mode from the engine
///   config; this port takes the column index and reads
///   [`Grid::mode`].
pub fn blank_down(grid: &Grid, column: usize) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    if column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: column,
            len: width,
        });
    }
    let key = grid.column_model().key_column_index();
    let records_mode = grid.mode() == GridMode::Records;
    let mut result = grid.clone();
    let mut previous: Option<&CellValue> = None;
    for (i, row) in grid.rows().iter().enumerate() {
        if records_mode && row.get(key).is_some_and(|c| !is_blank_data(c.value())) {
            previous = None;
        }
        let value = row.get(column).expect("row width invariant").value();
        if is_blank_data(value) {
            // Master's else branch: a blank cell resets the run and
            // passes through unchanged.
            previous = None;
        } else {
            // Master updates previousCell to the current cell even
            // when it just blanked it, so long runs collapse to
            // their first value.
            let blanked = previous.is_some_and(|p| p == value);
            previous = Some(value);
            if blanked {
                *result
                    .row_mut(i)
                    .expect("row index invariant")
                    .get_mut(column)
                    .expect("row width invariant") =
                    Cell::null();
            }
        }
    }
    Ok(result)
}

/// OpenRefine's "Fill down" cell transform (Edit cells → Fill down;
/// master's `FillDownOperation`): every blank cell in `column`
/// inherits the nearest non-blank cell above it.
///
/// Returns a NEW grid; the input is untouched. Filling installs a
/// clone of the previous CELL — master's `CellChange` installs the
/// previous `Cell` object, so recon is copied along with the value,
/// exactly as upstream and as the transpose's internal fill-down in
/// [`crate::grid`] does. Our beyond-parity extension data travels
/// with the cell the same way: the whole cell object is installed,
/// not just its value. Row flagged/starred metadata is preserved.
///
/// Blank, reset, and mode rules are the same as [`blank_down`]
/// (master's `ExpressionUtils.isNonBlankData`; key-cell reset in
/// [`GridMode::Records`] only), including the documented deviations
/// listed there. One consequence worth knowing: because the reset
/// rule is the visitor's key-cell rule and not the `RecordModel`
/// grouping, a fully-blank row following a non-blank key row IS
/// filled in records mode.
pub fn fill_down(grid: &Grid, column: usize) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    if column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: column,
            len: width,
        });
    }
    let key = grid.column_model().key_column_index();
    let records_mode = grid.mode() == GridMode::Records;
    let mut result = grid.clone();
    let mut previous: Option<&Cell> = None;
    for (i, row) in grid.rows().iter().enumerate() {
        if records_mode && row.get(key).is_some_and(|c| !is_blank_data(c.value())) {
            previous = None;
        }
        let cell = row.get(column).expect("row width invariant");
        if is_blank_data(cell.value()) {
            if let Some(p) = previous {
                *result
                    .row_mut(i)
                    .expect("row index invariant")
                    .get_mut(column)
                    .expect("row width invariant") =
                    p.clone();
            }
        } else {
            previous = Some(cell);
        }
    }
    Ok(result)
}

/// Master's `Row.isValueBlank` (Row.java:162-164): null, or a string
/// that trims to empty — whitespace-only strings ARE blank here, and
/// error values are NOT blank. Used for group detection (master's
/// `Row.isCellBlank`) and the post-join row-removal test (master's
/// `Row.isEmpty`). Mirrors the private `is_value_blank` in
/// [`crate::grid`] (same rule, kept local because that helper is not
/// exported). Unlike [`is_blank_data`] — master's
/// `ExpressionUtils.isNonBlankData` negated, used for value
/// collection — this test trims and does not count errors.
/// Minor deviation: master trims with Guava's `CharMatcher.whitespace()`,
/// while Rust's `str::trim` uses the Unicode White_Space property;
/// they differ on edge characters (U+00A0 NO-BREAK SPACE and U+0085
/// NEL are whitespace for Rust but not for Guava, U+001C–U+001F the
/// reverse).
fn is_value_blank(value: &CellValue) -> bool {
    match value {
        CellValue::Null => true,
        CellValue::String(s) => match s.as_bytes().first() {
            None => true,
            Some(&b) if b > b' ' && b < 0x80 => false,
            Some(_) => s.trim().is_empty(),
        },
        _ => false,
    }
}

/// Master's `Row.isEmpty` (Row.java:126-133): true when every cell is
/// value-blank ([`is_value_blank`]). This is NOT [`Row::is_empty`],
/// which only checks for zero cells.
fn row_value_blank(row: &Row) -> bool {
    row.cells().iter().all(|c| is_value_blank(c.value()))
}

/// Parameters for [`join_multi_valued_cells`] (master's
/// `MultiValuedCellJoinOperation`).
#[derive(Clone, Debug, PartialEq)]
pub struct JoinMultiValuedParams {
    /// Index of the column whose cell values are joined (master takes
    /// the column name).
    pub column: usize,
    /// Index of the key column whose value-blank cells mark group
    /// continuation rows (master takes the key column name).
    pub key_column: usize,
    /// Separator inserted between joined values.
    pub separator: String,
}

/// OpenRefine's "Join multi-valued cells" transform (master's
/// `MultiValuedCellJoinOperation`, ported from its `createHistoryEntry`;
/// the counterpart of [`crate::grid::split_multi_valued_cells`]): rows
/// are grouped by the key column, each group's non-blank values in
/// `column` are joined with `separator` into the group's first row,
/// and rows left entirely blank are removed — so the row count can
/// shrink.
///
/// Grouping ports master exactly: a group starts at a row whose key
/// cell is NOT value-blank (`is_value_blank`: null or a string
/// trimming to empty) and continues through the following
/// value-blank-key rows. Note that error key cells are NON-blank
/// under this test, unlike [`blank_down`]/[`fill_down`], whose key
/// reset uses master's `isNonBlankData` (where errors ARE blank) —
/// master uses the two different blank tests in the two operations,
/// and this port keeps that distinction. Single-row groups and
/// leading value-blank-key rows (those before any group) pass through
/// unchanged.
///
/// Within a group, values are collected with master's
/// `ExpressionUtils.isNonBlankData` (`is_blank_data`: null, error,
/// and empty-string values are skipped; whitespace-only strings are
/// collected) and rendered with [`CellValue`]'s `Display` — the same
/// value-to-text mapping our split and transpose use. Master renders
/// with Java's `value.toString()`; documented deviations: Java's
/// `Double.toString(5.0)` is `"5.0"` where ours renders `"5"`, and
/// date values render as our ISO-8601 string rather than Java's
/// `Date.toString()`.
///
/// The joined string is installed into the first row as a FRESH cell
/// (master's `new Cell(joined, null)`), so any recon or extension
/// data on that cell is dropped; continuation rows get a null cell.
/// Rows that are entirely value-blank afterwards (master's
/// `Row.isEmpty`) are dropped; the first row of a group always
/// survives because its key cell is non-blank. Row flagged/starred
/// metadata is preserved on kept rows (master's `Row.dup()` copies
/// both fields; this port clones rows), and dropped rows take their
/// flags with them.
///
/// Unlike [`blank_down`]/[`fill_down`], master's join operation is
/// NOT engine-dependent — it processes all rows — so there is no
/// row-filtering deviation. Master takes both columns by name; this
/// port takes indices. The grid's view mode is carried over to the
/// result but does not affect grouping (master has no rows/records
/// mode switch for this operation).
pub fn join_multi_valued_cells(
    grid: &Grid,
    params: &JoinMultiValuedParams,
) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    if params.column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.column,
            len: width,
        });
    }
    if params.key_column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: params.key_column,
            len: width,
        });
    }
    let col = params.column;
    let key = params.key_column;
    let rows = grid.rows();
    let mut new_rows: Vec<Row> = Vec::with_capacity(rows.len());
    let mut joined = String::with_capacity(64);
    let mut num_buf = String::with_capacity(32);
    let mut r = 0usize;
    while r < rows.len() {
        let key_blank = rows[r].get(key).is_none_or(|c| is_value_blank(c.value()));
        if key_blank {
            // Outside any group: master dups the row unchanged.
            new_rows.push(rows[r].clone());
            r += 1;
            continue;
        }
        // Group = [r, r2): this row plus the following value-blank-key rows.
        let mut r2 = r + 1;
        while r2 < rows.len() && rows[r2].get(key).is_none_or(|c| is_value_blank(c.value())) {
            r2 += 1;
        }
        if r2 == r + 1 {
            // Single-row group: master dups without joining.
            new_rows.push(rows[r].clone());
            r += 1;
            continue;
        }
        // Collect the group's non-blank values (master's isNonBlankData).
        joined.clear();
        for row in &rows[r..r2] {
            let value = row.get(col).expect("row width invariant").value();
            if !is_blank_data(value) {
                if !joined.is_empty() {
                    joined.push_str(&params.separator);
                }
                match value {
                    CellValue::Null => {}
                    CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                        joined.push_str(s);
                    }
                    CellValue::Boolean(b) => {
                        joined.push_str(if *b { "true" } else { "false" });
                    }
                    CellValue::Number(n) => {
                        num_buf.clear();
                        let _ = write!(num_buf, "{n}");
                        joined.push_str(&num_buf);
                    }
                }
            }
        }
        for (offset, row) in rows[r..r2].iter().enumerate() {
            let mut new_row = row.clone();
            let cell = new_row.get_mut(col).expect("row width invariant");
            if offset == 0 {
                // Master installs new Cell(joined, null): a fresh cell,
                // so recon and extension data are dropped.
                *cell = Cell::new(CellValue::string(joined.as_str()));
            } else {
                *cell = Cell::null();
            }
            // Master drops rows that are entirely value-blank afterwards.
            if !row_value_blank(&new_row) {
                new_rows.push(new_row);
            }
        }
        r = r2;
    }
    let mut result = Grid::with_rows(grid.column_model().clone(), new_rows)?;
    result.set_mode(grid.mode());
    Ok(result)
}

/// Removes several columns at once — the grid-level logic for
/// master's `ColumnMultiRemovalOperation` (which upstream applies as
/// a `ColumnReorderChange` over the remaining column names).
///
/// Returns a NEW grid; the input is untouched. The result is identical
/// to removing the columns one by one with [`Grid::remove_column`]
/// (which is what our current `Batch`-of-`RemoveColumn` history
/// does), so a single history variant built on this helper differs
/// from the batch only in undo granularity: one entry instead of one
/// per column.
///
/// * Indices are validated ALL up front, so a bad index never applies
///   a partial removal; duplicates are ignored and the order of
///   `columns` does not matter (master dedupes via a name set); an
///   empty list is a no-op.
/// * Documented deviations from master: master takes column NAMES and
///   silently ignores unknown ones, where this port takes indices and
///   rejects any out-of-range one (stricter, consistent with
///   [`Grid::remove_column`]); master's operation itself does not
///   guard against removing every column (its UI does), where this
///   port returns [`RefineError::CannotRemoveLastColumn`] (consistent
///   with our single removal); and master leaves `keyColumnIndex`
///   unadjusted through the reorder-change (its `generateMaps()`
///   never touches it), where this port inherits our single removal's
///   follow-the-logical-column adjustment — an existing deviation,
///   extended here to multi-removal.
/// * Row flagged/starred metadata is preserved ([`Grid::remove_column`]
///   rebuilds rows through `Row::set_cells`, which keeps the flags),
///   and the view mode is carried over by the grid clone.
pub fn remove_columns(grid: &Grid, columns: &[usize]) -> Result<Grid, RefineError> {
    let width = grid.column_model().len();
    let mut unique: Vec<usize> = columns.to_vec();
    unique.sort_unstable();
    unique.dedup();
    for &index in &unique {
        if index >= width {
            return Err(RefineError::ColumnIndexOutOfBounds {
                index,
                len: width,
            });
        }
    }
    if unique.len() >= width {
        return Err(RefineError::CannotRemoveLastColumn);
    }
    let mut result = grid.clone();
    // Descending order keeps the remaining indices valid as columns
    // shift left; every call is pre-validated above, so these cannot
    // fail.
    for &index in unique.iter().rev() {
        result.remove_column(index)?;
    }
    Ok(result)
}

/// A facet selection: which rows a facet-driven mass edit applies to.
///
/// The selection is an apply-time concept only — the recorded history
/// entry ([`Operation::MassEdit`]) captures the old and new cell
/// values (plus recon and extension data) itself, so undo/redo never
/// need the selection back.
#[derive(Clone, Debug)]
pub enum FacetSelection {
    /// Rows whose cell in `col` equals `value` — a facet value click.
    /// Null matches null cells; error values match by message.
    Value { col: usize, value: CellValue },
    /// Rows whose non-null cell in `col` has the same rendered display
    /// string as `rendered`. This matches text-facet grouping even when
    /// different cell types share one display value. Nulls are skipped so
    /// they do not join the empty-string facet group.
    Rendered { col: usize, rendered: String },
    /// Rows whose cell in `col` satisfies `predicate`.
    Where { col: usize, predicate: fn(&CellValue) -> bool },
}

/// The row indices matching `selection`, in grid order.
///
/// The facet column is bounds-checked up front; cells are read
/// through the row width invariant.
pub fn matching_rows(grid: &Grid, selection: &FacetSelection) -> Result<Vec<usize>, RefineError> {
    let col = match selection {
        FacetSelection::Value { col, .. }
        | FacetSelection::Rendered { col, .. }
        | FacetSelection::Where { col, .. } => *col,
    };
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    let mut rows = Vec::new();
    match selection {
        FacetSelection::Value { value: expected, .. } => {
            for (index, row) in grid.rows().iter().enumerate() {
                if row.get(col).expect("row width invariant").value() == expected {
                    rows.push(index);
                }
            }
        }
        FacetSelection::Rendered { rendered: expected, .. } => {
            let mut num_buf = String::with_capacity(32);
            for (index, row) in grid.rows().iter().enumerate() {
                let value = row.get(col).expect("row width invariant").value();
                let matches = match value {
                    CellValue::Null => false,
                    CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => {
                        s.as_str() == expected.as_str()
                    }
                    CellValue::Boolean(b) => {
                        (if *b { "true" } else { "false" }) == expected.as_str()
                    }
                    CellValue::Number(n) => {
                        num_buf.clear();
                        let _ = write!(num_buf, "{n}");
                        num_buf.as_str() == expected.as_str()
                    }
                };
                if matches {
                    rows.push(index);
                }
            }
        }
        FacetSelection::Where { predicate, .. } => {
            for (index, row) in grid.rows().iter().enumerate() {
                let value = row.get(col).expect("row width invariant").value();
                if predicate(value) {
                    rows.push(index);
                }
            }
        }
    }
    Ok(rows)
}

/// Applies a GREL expression to only the rows matching `selection`,
/// as one undoable history entry — OpenRefine's facet-filtered mass
/// edit (parity §1.3).
///
/// `col` is the column the expression transforms; it may differ from
/// the selection's facet column (facet on one column, edit another).
/// The expression is evaluated ONLY on the matching rows (via
/// [`grel::transform_rows_with_options`]), so under fail-fast an
/// expression that fails on a non-matching row still succeeds, and
/// the on-error policy applies to the matching rows exactly as in
/// [`grel::transform_column_with_options`].
///
/// Returns the number of cells actually changed. An empty selection —
/// or a transform whose results all equal the current values — is a
/// no-op returning `Ok(0)` and recording no history entry. A failing
/// expression (under fail-fast) leaves the grid untouched and records
/// nothing.
///
/// The changes are recorded as a single [`Operation::MassEdit`]
/// executed through [`History::execute`]: the operation captures each
/// changed cell's old value, recon data and extension data, so undo
/// restores them exactly and redo re-applies the new values. No new
/// operation variant is needed — the selection is an apply-time
/// concept, and MassEdit's captured changes suffice for
/// apply/revert/redo and for archive serialization.
pub fn transform_matching_rows(
    grid: &mut Grid,
    history: &mut History,
    selection: &FacetSelection,
    col: usize,
    expr: &str,
    options: &grel::TransformOptions,
) -> Result<usize, RefineError> {
    let rows = matching_rows(grid, selection)?;
    transform_rows(grid, history, &rows, col, expr, options)
}

/// Applies a GREL expression to explicit original row indices with the
/// same evaluation, no-op and single-MassEdit semantics as
/// [`transform_matching_rows`].
pub fn transform_rows(
    grid: &mut Grid,
    history: &mut History,
    rows: &[usize],
    col: usize,
    expr: &str,
    options: &grel::TransformOptions,
) -> Result<usize, RefineError> {
    if rows.is_empty() {
        return Ok(0);
    }
    let values = grel::transform_rows_with_options(grid, rows, col, expr, options)?;
    // Skip no-op results so the returned count is honest and no empty
    // operation is built (mass_edit skips them too, but counting here
    // keeps the entry meaningful).
    let mut new_values = Vec::new();
    for (row, new_value) in values {
        let old = grid
            .row(row)?
            .get(col)
            .expect("row width invariant")
            .value();
        if *old != new_value {
            new_values.push((row, new_value));
        }
    }
    if new_values.is_empty() {
        return Ok(0);
    }
    let applied = new_values.len();
    let op = Operation::mass_edit(grid, col, new_values)?;
    history.execute(op, grid)?;
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    // collapse whitespace collapses runs to single spaces
    #[test]
    fn collapse_ws_collapses_runs_single_spaces() {
        assert_eq!(collapse_whitespace("a  b\t\tc"), "a b c");
        assert_eq!(collapse_whitespace("  lead and trail  "), " lead and trail ");
        // No whitespace: unchanged.
        assert_eq!(collapse_whitespace("abc"), "abc");
        assert_eq!(collapse_whitespace(""), "");
        // Newlines and Unicode space separators collapse too.
        assert_eq!(collapse_whitespace("a\n\nb"), "a b");
        assert_eq!(collapse_whitespace("a\u{a0}\u{2003}b"), "a b");
    }

    // collapse whitespace cell only transforms strings
    #[test]
    fn collapse_ws_cell_only_xforms_txts() {
        assert_eq!(
            collapse_whitespace_cell(&CellValue::string("a  b")),
            CellValue::string("a b")
        );
        assert_eq!(
            collapse_whitespace_cell(&CellValue::number(3.0)),
            CellValue::number(3.0)
        );
        assert_eq!(collapse_whitespace_cell(&CellValue::Null), CellValue::Null);
        assert_eq!(
            collapse_whitespace_cell(&CellValue::Boolean(true)),
            CellValue::Boolean(true)
        );
    }

    // unescape html entities decodes named and numeric
    #[test]
    fn unescape_html_entities_decodes_named_num() {
        // OpenRefine's documented examples (&nbsp; for a space).
        assert_eq!(unescape_html_entities("a&nbsp;b"), "a\u{a0}b");
        assert_eq!(
            unescape_html_entities("&lt;tag&gt; &amp; &quot;quotes&quot;"),
            "<tag> & \"quotes\""
        );
        assert_eq!(unescape_html_entities("&#65;&#x42;"), "AB");
        assert_eq!(unescape_html_entities("&eacute;"), "é");
        // Unknown and unterminated references pass through.
        assert_eq!(unescape_html_entities("&nope; &amp"), "&nope; &amp");
        // Plain text is unchanged.
        assert_eq!(unescape_html_entities("plain"), "plain");
    }

    // unescape html entities cell only transforms strings
    #[test]
    fn unescape_html_entities_cell_xforms_txts() {
        assert_eq!(
            unescape_html_entities_cell(&CellValue::string("&amp;")),
            CellValue::string("&")
        );
        assert_eq!(
            unescape_html_entities_cell(&CellValue::number(1.0)),
            CellValue::number(1.0)
        );
        assert_eq!(
            unescape_html_entities_cell(&CellValue::Null),
            CellValue::Null
        );
    }

    // smart quotes to ascii replaces curly quotes
    #[test]
    fn smart_quotes_to_ascii_repl_curly_quotes() {
        // The cypress fixture of OpenRefine's own test:
        // “0a” -> "0a" and ‘1a’ -> '1a'.
        assert_eq!(smart_quotes_to_ascii("\u{201C}0a\u{201D}"), "\"0a\"");
        assert_eq!(smart_quotes_to_ascii("\u{2018}1a\u{2019}"), "'1a'");
        // The full code point sets of OpenRefine's transform.
        assert_eq!(
            smart_quotes_to_ascii("\u{201A}\u{201B}\u{2039}\u{203A}"),
            "''''"
        );
        assert_eq!(
            smart_quotes_to_ascii("\u{00AB}\u{00BB}\u{201E}"),
            "\"\"\""
        );
        // Straight quotes and other text are unchanged.
        assert_eq!(smart_quotes_to_ascii("\"already\" 'ascii'"), "\"already\" 'ascii'");
        assert_eq!(smart_quotes_to_ascii(""), "");
    }

    // smart quotes to ascii cell only transforms strings
    #[test]
    fn smart_quotes_ascii_cell_xforms_txts() {
        assert_eq!(
            smart_quotes_to_ascii_cell(&CellValue::string("\u{201C}x\u{201D}")),
            CellValue::string("\"x\"")
        );
        assert_eq!(
            smart_quotes_to_ascii_cell(&CellValue::date("2026-12-20T00:00:00Z").unwrap()),
            CellValue::date("2026-12-20T00:00:00Z").unwrap()
        );
        assert_eq!(
            smart_quotes_to_ascii_cell(&CellValue::Null),
            CellValue::Null
        );
    }

    // dashes to ascii replaces typographic dashes
    #[test]
    fn dashes_to_ascii_repl_typographic_dashes() {
        assert_eq!(dashes_to_ascii("a\u{2014}b"), "a-b"); // em dash
        assert_eq!(dashes_to_ascii("a\u{2013}b"), "a-b"); // en dash
        assert_eq!(
            dashes_to_ascii("\u{2010}\u{2011}\u{2012}\u{2015}\u{2212}"),
            "-----"
        );
        // ASCII hyphens and other text are unchanged.
        assert_eq!(dashes_to_ascii("a-b"), "a-b");
        assert_eq!(dashes_to_ascii(""), "");
    }

    // dashes to ascii cell only transforms strings
    #[test]
    fn dashes_to_ascii_cell_only_xforms_txts() {
        assert_eq!(
            dashes_to_ascii_cell(&CellValue::string("a\u{2014}b")),
            CellValue::string("a-b")
        );
        assert_eq!(
            dashes_to_ascii_cell(&CellValue::error("boom")),
            CellValue::error("boom")
        );
        assert_eq!(dashes_to_ascii_cell(&CellValue::Null), CellValue::Null);
    }

    #[test]
    fn transforms_compose_like_the_menu_chain() {
        // Unescape HTML, then smart quotes, then collapse whitespace
        // — the combination OpenRefine users typically chain.
        let input = "&ldquo;hello&nbsp;&nbsp;world&rdquo;";
        let step1 = unescape_html_entities(input);
        assert_eq!(step1, "\u{201C}hello\u{a0}\u{a0}world\u{201D}");
        let step2 = smart_quotes_to_ascii(&step1);
        assert_eq!(step2, "\"hello\u{a0}\u{a0}world\"");
        let step3 = collapse_whitespace(&step2);
        assert_eq!(step3, "\"hello world\"");
    }

    // clean column name strips specials and normalizes whitespace
    #[test]
    fn clean_col_name_strips_specials_norm_ws() {
        assert_eq!(clean_column_name("  First   Name  "), "First Name");
        assert_eq!(clean_column_name("first(name)"), "first name");
        assert_eq!(clean_column_name("a\tb\nc"), "a b c");
        // Kept punctuation and Unicode letters pass through.
        assert_eq!(clean_column_name("name.with.dots-and_dashes"), "name.with.dots-and_dashes");
        assert_eq!(clean_column_name("café naïve"), "café naïve");
        // Control characters that are not whitespace are dropped.
        assert_eq!(clean_column_name("a\u{0}b"), "ab");
        // Nothing keepable remains.
        assert_eq!(clean_column_name("!!!"), "");
        assert_eq!(clean_column_name(""), "");
    }

    // unique column name appends numeric suffixes
    #[test]
    fn unique_col_name_appends_num_suffixes() {
        let taken = vec!["name".to_string(), "name 2".to_string()];
        assert_eq!(unique_column_name("name", &taken), "name 3");
        assert_eq!(unique_column_name("other", &taken), "other");
        // Empty bases become "Column".
        assert_eq!(unique_column_name("", &[]), "Column");
        assert_eq!(
            unique_column_name("", &["Column".to_string()]),
            "Column 2"
        );
    }

    // clean column names cleans then deduplicates in order
    #[test]
    fn clean_col_names_cleans_then_deduplicates() {
        let names = vec![
            "a".to_string(),
            "a".to_string(),
            " b ".to_string(),
            "b".to_string(),
            "!!!".to_string(),
            "???".to_string(),
        ];
        assert_eq!(
            clean_column_names(&names),
            vec![
                "a".to_string(),
                "a 2".to_string(),
                "b".to_string(),
                "b 2".to_string(),
                "Column".to_string(),
                "Column 2".to_string(),
            ]
        );
        // Already-clean unique names pass through unchanged.
        let clean = vec!["x".to_string(), "y".to_string()];
        assert_eq!(clean_column_names(&clean), clean);
    }

    // cleaned column names reads the grid column model
    #[test]
    fn cleaned_col_names_reads_grid_col_model() {
        // Names distinct under any trimming behavior, so the test
        // does not depend on ColumnModel::new's validation details.
        let grid = crate::grid::Grid::with_rows(
            crate::column::ColumnModel::new(vec![
                " b ".to_string(),
                "a".to_string(),
                "!!!".to_string(),
            ])
            .unwrap(),
            vec![crate::row::Row::from_values(vec![
                CellValue::Null,
                CellValue::Null,
                CellValue::Null,
            ])],
        )
        .unwrap();
        assert_eq!(
            cleaned_column_names(&grid),
            vec!["b".to_string(), "a".to_string(), "Column".to_string()]
        );
    }

    // ----- clean_column_names_with_history (issue #1401 operation
    // wiring) -----

    /// A one-row, all-null grid whose column names are `names`; the
    /// raw names must be distinct for `ColumnModel::new` (it rejects
    /// only duplicates — empty and whitespace-only names are allowed).
    fn named_grid(names: &[&str]) -> Grid {
        Grid::with_rows(
            crate::column::ColumnModel::new(names.iter().map(|s| s.to_string()).collect())
                .unwrap(),
            vec![crate::row::Row::from_values(vec![
                CellValue::Null;
                names.len()
            ])],
        )
        .unwrap()
    }

    // clean column names with history cleans and deduplicates
    #[test]
    fn clean_col_names_hist_cleans_deduplicates() {
        let mut grid = named_grid(&["  First   Name ", "a!", "a?"]);
        let mut history = History::new();
        let changed = clean_column_names_with_history(&mut grid, &mut history).unwrap();
        // "  First   Name " -> "First Name" (trim + collapse);
        // "a!"/"a?" both clean to "a", deduplicated to "a"/"a 2".
        assert_eq!(changed, 3);
        assert_eq!(col_names(&grid), vec!["First Name", "a", "a 2"]);
        assert!(history.can_undo());
        // A rename leaves the cell data untouched.
        assert_eq!(grid.len(), 1);
    }

    // clean column names with history renames only changed columns
    #[test]
    fn clean_col_names_hist_renames_changed() {
        let mut grid = named_grid(&["keep", "a!", "also keep"]);
        let mut history = History::new();
        let changed = clean_column_names_with_history(&mut grid, &mut history).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(col_names(&grid), vec!["keep", "a", "also keep"]);
        // Undo restores the exact original names, changed and
        // unchanged alike.
        assert!(history.undo(&mut grid));
        assert_eq!(col_names(&grid), vec!["keep", "a!", "also keep"]);
    }

    // clean column names with history noop on already clean names
    #[test]
    fn clean_col_names_hist_noop_already_clean() {
        let mut grid = named_grid(&["a", "b 2", "Column"]);
        let original = grid.clone();
        let mut history = History::new();
        let changed = clean_column_names_with_history(&mut grid, &mut history).unwrap();
        assert_eq!(changed, 0);
        assert!(!history.can_undo());
        assert_eq!(grid, original);
    }

    // clean column names with history undo redo round trip
    #[test]
    fn clean_col_names_with_hist_undo_redo_rt() {
        let mut grid = named_grid(&["  First   Name ", "a!", "a?"]);
        let original = grid.clone();
        let mut history = History::new();
        clean_column_names_with_history(&mut grid, &mut history).unwrap();
        assert!(history.undo(&mut grid));
        // Exact restore: names and cells alike.
        assert_eq!(grid, original);
        assert!(!history.can_undo());
        assert!(history.redo(&mut grid));
        assert_eq!(col_names(&grid), vec!["First Name", "a", "a 2"]);
    }

    // clean column names with history blank and empty names
    #[test]
    fn clean_col_names_hist_blank_emp_names() {
        // Whitespace-only and punctuation-only names clean to
        // nothing and become "Column", "Column 2", ... in order.
        let mut grid = named_grid(&["", "   ", "!!!", "???"]);
        let mut history = History::new();
        let changed = clean_column_names_with_history(&mut grid, &mut history).unwrap();
        assert_eq!(changed, 4);
        assert_eq!(
            col_names(&grid),
            vec!["Column", "Column 2", "Column 3", "Column 4"]
        );
    }

    // ----- blank_down / fill_down (master's BlankDownOperation /
    // FillDownOperation) -----

    fn down_grid(keys: Vec<CellValue>, vals: Vec<CellValue>) -> Grid {
        let rows = keys
            .into_iter()
            .zip(vals)
            .map(|(k, v)| crate::row::Row::from_values(vec![k, v]))
            .collect();
        Grid::with_rows(
            crate::column::ColumnModel::new(vec!["key".to_string(), "val".to_string()]).unwrap(),
            rows,
        )
        .unwrap()
    }

    fn one_col_grid(vals: Vec<CellValue>) -> Grid {
        let rows = vals
            .into_iter()
            .map(|v| crate::row::Row::from_values(vec![v]))
            .collect();
        Grid::with_rows(
            crate::column::ColumnModel::new(vec!["val".to_string()]).unwrap(),
            rows,
        )
        .unwrap()
    }

    fn col_values(grid: &Grid, column: usize) -> Vec<CellValue> {
        grid.rows()
            .iter()
            .map(|r| r.get(column).expect("row width invariant").value().clone())
            .collect()
    }

    fn strings(values: &[&str]) -> Vec<CellValue> {
        values.iter().map(|s| CellValue::string(*s)).collect()
    }

    fn recon_cell(value: &str) -> Cell {
        let mut cell = Cell::new(CellValue::string(value));
        cell.set_recon(Some(crate::recon::Recon {
            judgment: crate::recon::ReconJudgment::Matched,
            ..Default::default()
        }));
        cell
    }

    // blank down collapses runs to their first value
    #[test]
    fn blank_down_collapses_runs_first_val() {
        // Rows mode: no record resets. Master's visitor updates
        // previousCell even after blanking it, so a run of three
        // collapses to its first value.
        let grid = down_grid(vec![CellValue::Null; 6], strings(&["a", "a", "a", "b", "b", "a"]));
        let result = blank_down(&grid, 1).unwrap();
        assert_eq!(
            col_values(&result, 1),
            vec![
                CellValue::string("a"),
                CellValue::Null,
                CellValue::Null,
                CellValue::string("b"),
                CellValue::Null,
                CellValue::string("a"),
            ]
        );
        // The input grid is untouched.
        assert_eq!(col_values(&grid, 1), strings(&["a", "a", "a", "b", "b", "a"]));
    }

    // blank down blank cells reset the run and pass through
    #[test]
    fn blank_down_blank_cells_reset_run_pass() {
        // Null, empty string, and error values are all blank per
        // master's isNonBlankData: each resets the run and is left
        // unchanged, so the value after a blank is never blanked.
        let vals = vec![
            CellValue::string("a"),
            CellValue::Null,
            CellValue::string("a"),
            CellValue::string(""),
            CellValue::string("a"),
            CellValue::error("boom"),
        ];
        let grid = down_grid(vec![CellValue::Null; 6], vals.clone());
        let result = blank_down(&grid, 1).unwrap();
        assert_eq!(col_values(&result, 1), vals);
    }

    // blank down whitespace only strings are non blank
    #[test]
    fn blank_down_ws_only_txts_are_non_blank() {
        // Master does not trim: " " is non-blank data and
        // participates in runs.
        let grid = down_grid(vec![CellValue::Null; 3], strings(&[" ", " ", "a"]));
        let result = blank_down(&grid, 1).unwrap();
        assert_eq!(
            col_values(&result, 1),
            vec![CellValue::string(" "), CellValue::Null, CellValue::string("a")]
        );
    }

    // blank down records mode resets at non blank key cells
    #[test]
    fn blank_down_recs_mode_resets_at_non_blank() {
        let keys = strings(&["x", "", "y", ""]);
        let vals = strings(&["a", "a", "a", "a"]);
        let mut grid = down_grid(keys, vals);
        // Rows mode: no resets, one run of four.
        let rows_result = blank_down(&grid, 1).unwrap();
        assert_eq!(
            col_values(&rows_result, 1),
            vec![
                CellValue::string("a"),
                CellValue::Null,
                CellValue::Null,
                CellValue::Null,
            ]
        );
        // Records mode: each non-blank key cell starts a fresh run.
        grid.set_mode(GridMode::Records);
        let records_result = blank_down(&grid, 1).unwrap();
        assert_eq!(
            col_values(&records_result, 1),
            vec![
                CellValue::string("a"),
                CellValue::Null,
                CellValue::string("a"),
                CellValue::Null,
            ]
        );
    }

    // blank down single column grid in records mode never blanks
    #[test]
    fn blank_down_single_col_grid_recs_mode() {
        // The key column IS the target column, so every non-blank
        // row resets the run before its own value is compared.
        let mut grid = one_col_grid(strings(&["a", "a"]));
        grid.set_mode(GridMode::Records);
        let result = blank_down(&grid, 0).unwrap();
        assert_eq!(col_values(&result, 0), strings(&["a", "a"]));
        let mut rows_grid = one_col_grid(strings(&["a", "a"]));
        rows_grid.set_mode(GridMode::Rows);
        let rows_result = blank_down(&rows_grid, 0).unwrap();
        assert_eq!(
            col_values(&rows_result, 0),
            vec![CellValue::string("a"), CellValue::Null]
        );
    }

    #[test]
    fn blank_down_mixed_types_compare_by_value() {
        // Booleans and numbers are non-blank and compare by value.
        // Documented deviation: master's Java equals distinguishes
        // Integer 5 from Double 5.0; our single Number(f64) variant
        // cannot, so equal doubles blank each other.
        let vals = vec![
            CellValue::Boolean(true),
            CellValue::Boolean(true),
            CellValue::number(5.0),
            CellValue::number(5.0),
            CellValue::number(5.5),
        ];
        let grid = down_grid(vec![CellValue::Null; 5], vals);
        let result = blank_down(&grid, 1).unwrap();
        assert_eq!(
            col_values(&result, 1),
            vec![
                CellValue::Boolean(true),
                CellValue::Null,
                CellValue::number(5.0),
                CellValue::Null,
                CellValue::number(5.5),
            ]
        );
    }

    #[test]
    fn blank_down_drops_recon_on_blanked_cells() {
        // Master's CellChange installs a null CELL, so a blanked
        // cell loses its recon data along with its value.
        let rows = vec![
            crate::row::Row::new(vec![Cell::null(), recon_cell("a")]),
            crate::row::Row::new(vec![Cell::null(), recon_cell("a")]),
        ];
        let grid = Grid::with_rows(
            crate::column::ColumnModel::new(vec!["key".to_string(), "val".to_string()]).unwrap(),
            rows,
        )
        .unwrap();
        let result = blank_down(&grid, 1).unwrap();
        let first = result.rows()[0].get(1).expect("row width invariant");
        assert_eq!(first.value(), &CellValue::string("a"));
        assert!(first.recon().is_some());
        let second = result.rows()[1].get(1).expect("row width invariant");
        assert_eq!(second.value(), &CellValue::Null);
        assert!(second.recon().is_none());
    }

    #[test]
    fn blank_down_rejects_out_of_range_column() {
        let grid = down_grid(vec![CellValue::Null], strings(&["a"]));
        assert!(matches!(
            blank_down(&grid, 3),
            Err(RefineError::ColumnIndexOutOfBounds { index: 3, len: 2 })
        ));
    }

    // fill down fills blank cells from the nearest value above
    #[test]
    fn fill_down_fills_blank_cells_nearest_val() {
        // Null, empty string, and error cells are all blank per
        // master's isNonBlankData, so fill-down overwrites error
        // cells too. Leading blanks with no value above stay blank.
        let vals = vec![
            CellValue::Null,
            CellValue::string("a"),
            CellValue::Null,
            CellValue::string(""),
            CellValue::string("b"),
            CellValue::Null,
            CellValue::error("boom"),
        ];
        let grid = down_grid(vec![CellValue::Null; 7], vals);
        let result = fill_down(&grid, 1).unwrap();
        assert_eq!(
            col_values(&result, 1),
            vec![
                CellValue::Null,
                CellValue::string("a"),
                CellValue::string("a"),
                CellValue::string("a"),
                CellValue::string("b"),
                CellValue::string("b"),
                CellValue::string("b"),
            ]
        );
        // The input grid is untouched.
        assert_eq!(col_values(&grid, 1)[0], CellValue::Null);
        assert_eq!(col_values(&grid, 1)[6], CellValue::error("boom"));
    }

    // fill down records mode resets at non blank key cells
    #[test]
    fn fill_down_recs_mode_resets_at_non_blank() {
        let keys = strings(&["x", "", "y", ""]);
        let vals = vec![
            CellValue::string("a"),
            CellValue::Null,
            CellValue::Null,
            CellValue::Null,
        ];
        let mut grid = down_grid(keys, vals);
        // Rows mode: the value above carries across the whole grid.
        let rows_result = fill_down(&grid, 1).unwrap();
        assert_eq!(col_values(&rows_result, 1), strings(&["a", "a", "a", "a"]));
        // Records mode: the reset at row 2 (non-blank key) leaves
        // rows 2-3 without a value above.
        grid.set_mode(GridMode::Records);
        let records_result = fill_down(&grid, 1).unwrap();
        assert_eq!(
            col_values(&records_result, 1),
            vec![
                CellValue::string("a"),
                CellValue::string("a"),
                CellValue::Null,
                CellValue::Null,
            ]
        );
    }

    // fill down records mode fills fully blank rows after a key row
    #[test]
    fn fill_down_recs_mode_fills_fully_blank() {
        // Pins the visitor-level reset rule (reset iff the row's key
        // cell is non-blank) against the RecordModel range grouping,
        // under which fully-blank rows open their own record: the
        // operation's visitor does NOT reset on a fully-blank row,
        // so fill-down fills it while blank-down merely resets.
        let keys = strings(&["x", "", ""]);
        let vals = strings(&["a", "", ""]);
        let mut grid = down_grid(keys, vals);
        grid.set_mode(GridMode::Records);
        let filled = fill_down(&grid, 1).unwrap();
        assert_eq!(col_values(&filled, 1), strings(&["a", "a", "a"]));
        let blanked = blank_down(&grid, 1).unwrap();
        assert_eq!(col_values(&blanked, 1), strings(&["a", "", ""]));
    }

    #[test]
    fn fill_down_copies_the_whole_previous_cell() {
        // Master's CellChange installs the previous Cell object, so
        // the filled cell inherits recon data along with the value.
        let rows = vec![
            crate::row::Row::new(vec![Cell::null(), recon_cell("a")]),
            crate::row::Row::new(vec![Cell::null(), Cell::null()]),
        ];
        let grid = Grid::with_rows(
            crate::column::ColumnModel::new(vec!["key".to_string(), "val".to_string()]).unwrap(),
            rows,
        )
        .unwrap();
        let result = fill_down(&grid, 1).unwrap();
        let filled = result.rows()[1].get(1).expect("row width invariant");
        assert_eq!(filled.value(), &CellValue::string("a"));
        let recon = filled.recon().expect("recon copied with the cell");
        assert_eq!(recon.judgment, crate::recon::ReconJudgment::Matched);
        // The input grid is untouched.
        assert_eq!(
            grid.rows()[1].get(1).expect("row width invariant").value(),
            &CellValue::Null
        );
    }

    #[test]
    fn fill_down_rejects_out_of_range_column() {
        let grid = down_grid(vec![CellValue::Null], strings(&["a"]));
        assert!(matches!(
            fill_down(&grid, 3),
            Err(RefineError::ColumnIndexOutOfBounds { index: 3, len: 2 })
        ));
    }

    // down transforms preserve row flags and mode
    #[test]
    fn down_xforms_keep_row_flags_and_mode() {
        // Master mutates cells in place on Row objects and leaves
        // row flags alone; our whole-grid clone plus value-only
        // cell installs preserves flagged/starred by construction.
        let mut rows = vec![
            crate::row::Row::from_values(vec![CellValue::string("x"), CellValue::string("a")]),
            crate::row::Row::from_values(vec![CellValue::Null, CellValue::string("a")]),
            crate::row::Row::from_values(vec![CellValue::string("y"), CellValue::Null]),
        ];
        rows[1].set_flagged(true);
        rows[1].set_starred(true);
        let mut grid = Grid::with_rows(
            crate::column::ColumnModel::new(vec!["key".to_string(), "val".to_string()]).unwrap(),
            rows,
        )
        .unwrap();
        grid.set_mode(GridMode::Records);

        let blanked = blank_down(&grid, 1).unwrap();
        let filled = fill_down(&grid, 1).unwrap();

        // Records mode: row 1's "a" repeats row 0's within the
        // record, so blank-down blanks it; fill-down leaves the
        // non-blank value and cannot fill row 2 (reset at key "y").
        assert_eq!(
            col_values(&blanked, 1),
            vec![CellValue::string("a"), CellValue::Null, CellValue::Null]
        );
        assert_eq!(
            col_values(&filled, 1),
            vec![CellValue::string("a"), CellValue::string("a"), CellValue::Null]
        );
        for result in [&blanked, &filled] {
            assert!(result.rows()[1].flagged());
            assert!(result.rows()[1].starred());
            assert!(!result.rows()[0].flagged());
            assert_eq!(result.mode(), GridMode::Records);
        }
        // The input grid is untouched, flags included.
        assert_eq!(
            col_values(&grid, 1),
            vec![
                CellValue::string("a"),
                CellValue::string("a"),
                CellValue::Null,
            ]
        );
        assert!(grid.rows()[1].flagged());
        assert!(grid.rows()[1].starred());
    }

    // ----- join_multi_valued_cells (master's MultiValuedCellJoinOperation) -----

    fn join_params(column: usize, key_column: usize, separator: &str) -> JoinMultiValuedParams {
        JoinMultiValuedParams {
            column,
            key_column,
            separator: separator.to_string(),
        }
    }

    // join multi valued cells joins groups and drops blanked rows
    #[test]
    fn join_mv_cells_joins_groups_drops_blanked() {
        // Group = the non-blank-key row plus the following blank-key
        // rows; the joined string lands in the first row and the
        // continuation rows — left entirely blank — are removed.
        let grid = down_grid(
            strings(&["a", "", "", "b"]),
            strings(&["x", "y", "z", "w"]),
        );
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(col_values(&result, 0), strings(&["a", "b"]));
        assert_eq!(col_values(&result, 1), strings(&["x|y|z", "w"]));
        // The input grid is untouched.
        assert_eq!(grid.len(), 4);
    }

    // join multi valued cells keeps continuation rows with other data
    #[test]
    fn join_mv_cells_keeps_continuation_rows() {
        // A continuation row survives when another column still holds
        // non-blank data (master's Row.isEmpty test).
        let rows = vec![
            crate::row::Row::from_values(vec![
                CellValue::string("a"),
                CellValue::string("x"),
                CellValue::string("p"),
            ]),
            crate::row::Row::from_values(vec![
                CellValue::string(""),
                CellValue::string("y"),
                CellValue::string("q"),
            ]),
        ];
        let grid = Grid::with_rows(
            crate::column::ColumnModel::new(vec![
                "key".to_string(),
                "val".to_string(),
                "extra".to_string(),
            ])
            .unwrap(),
            rows,
        )
        .unwrap();
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, ",")).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(
            col_values(&result, 1),
            vec![CellValue::string("x,y"), CellValue::Null],
            "the joined string lands in the first row; the continuation row's cell is nulled"
        );
        assert_eq!(col_values(&result, 2), strings(&["p", "q"]));
    }

    // join multi valued cells single row groups pass through unchanged
    #[test]
    fn join_mv_cells_single_row_groups_pass() {
        let grid = down_grid(strings(&["a", "b"]), strings(&["x", "y"]));
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(col_values(&result, 1), strings(&["x", "y"]));
    }

    // join multi valued cells leading blank key rows pass through
    #[test]
    fn join_mv_cells_lead_blank_key_rows_pass() {
        // Rows before the first non-blank key row are outside any
        // group: master dups them unchanged, values unjoined.
        let grid = down_grid(strings(&["", "a", ""]), strings(&["x", "y", "z"]));
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(col_values(&result, 0), strings(&["", "a"]));
        assert_eq!(col_values(&result, 1), strings(&["x", "y|z"]));
    }

    // join multi valued cells collection skips null empty and error
    #[test]
    fn join_mv_cells_collection_skips_null_emp() {
        // Value collection uses master's isNonBlankData: null, empty
        // string, and error values are skipped, but a whitespace-only
        // string IS collected (master does not trim here).
        let vals = vec![
            CellValue::string("x"),
            CellValue::string(""),
            CellValue::string(" "),
            CellValue::Null,
            CellValue::error("boom"),
        ];
        let grid = down_grid(strings(&["a", "", "", "", ""]), vals);
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(col_values(&result, 1), strings(&["x| "]));
    }

    // join multi valued cells error key cells start groups
    #[test]
    fn join_mv_cells_err_key_cells_start_groups() {
        // Group detection uses master's Row.isValueBlank, under which
        // an error value is NOT blank — unlike blank_down/fill_down,
        // whose key test (isNonBlankData) treats errors as blank.
        let grid = down_grid(
            vec![CellValue::error("e"), CellValue::string("")],
            strings(&["x", "y"]),
        );
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(col_values(&result, 0), vec![CellValue::error("e")]);
        assert_eq!(col_values(&result, 1), strings(&["x|y"]));
    }

    // join multi valued cells whitespace only key cells continue groups
    #[test]
    fn join_mv_cells_ws_key_cells_continue() {
        // Row.isValueBlank trims: a whitespace-only key cell is blank
        // and continues the group (again unlike blank_down/fill_down).
        let grid = down_grid(strings(&["a", " "]), strings(&["x", "y"]));
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(col_values(&result, 1), strings(&["x|y"]));
    }

    // join multi valued cells all blank group installs empty string
    #[test]
    fn join_mv_cells_blank_group_installs_emp() {
        // Master installs new Cell("", null) even when nothing was
        // collected: the first row gets an empty-string cell, not null.
        let grid = down_grid(
            strings(&["a", ""]),
            vec![CellValue::Null, CellValue::Null],
        );
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(col_values(&result, 1), vec![CellValue::string("")]);
    }

    // join multi valued cells drops recon on the joined cell
    #[test]
    fn join_mv_cells_drops_recon_joined_cell() {
        // Master installs a fresh Cell(joined, null): recon (and
        // extension data) on the first row's cell is dropped.
        let rows = vec![
            crate::row::Row::new(vec![Cell::new(CellValue::string("a")), recon_cell("x")]),
            crate::row::Row::new(vec![Cell::null(), recon_cell("y")]),
        ];
        let grid = Grid::with_rows(
            crate::column::ColumnModel::new(vec!["key".to_string(), "val".to_string()]).unwrap(),
            rows,
        )
        .unwrap();
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 1);
        let joined = result.rows()[0].get(1).expect("row width invariant");
        assert_eq!(joined.value(), &CellValue::string("x|y"));
        assert!(joined.recon().is_none());
        // The input grid is untouched.
        assert!(grid.rows()[0]
            .get(1)
            .expect("row width invariant")
            .recon()
            .is_some());
    }

    // join multi valued cells preserves flags on kept rows
    #[test]
    fn join_mv_cells_keep_flags_on_kept_rows() {
        // Master's Row.dup() copies flagged/starred; dropped rows take
        // their flags with them.
        let mut rows = vec![
            crate::row::Row::from_values(vec![CellValue::string("a"), CellValue::string("x")]),
            crate::row::Row::from_values(vec![CellValue::string(""), CellValue::string("y")]),
            crate::row::Row::from_values(vec![CellValue::string("b"), CellValue::string("w")]),
        ];
        rows[0].set_flagged(true);
        rows[1].set_starred(true);
        rows[2].set_flagged(true);
        rows[2].set_starred(true);
        let grid = Grid::with_rows(
            crate::column::ColumnModel::new(vec!["key".to_string(), "val".to_string()]).unwrap(),
            rows,
        )
        .unwrap();
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 2);
        assert!(result.rows()[0].flagged());
        assert!(!result.rows()[0].starred());
        assert!(result.rows()[1].flagged());
        assert!(result.rows()[1].starred());
        // The input grid is untouched, flags included.
        assert_eq!(grid.len(), 3);
        assert!(grid.rows()[1].starred());
    }

    // join multi valued cells renders values with cell value display
    #[test]
    fn join_mv_cells_renders_vals_cell_val() {
        // Numbers, booleans, and dates render through CellValue's
        // Display (the mapping our split and transpose use). Documented
        // deviation: Java's Double.toString(5.0) would give "5.0"
        // where ours renders "5".
        let d1 = CellValue::date("2026-12-20T00:00:00Z").unwrap();
        let d2 = CellValue::date("2027-01-01T00:00:00Z").unwrap();
        let vals = vec![
            CellValue::number(5.0),
            CellValue::number(5.5),
            CellValue::Boolean(true),
            CellValue::Boolean(false),
            d1,
            d2,
        ];
        let grid = down_grid(strings(&["a", "", "b", "", "c", ""]), vals);
        let result = join_multi_valued_cells(&grid, &join_params(1, 0, "|")).unwrap();
        assert_eq!(result.len(), 3);
        assert_eq!(
            col_values(&result, 1),
            vec![
                CellValue::string("5|5.5"),
                CellValue::string("true|false"),
                CellValue::string("2026-12-20T00:00:00Z|2027-01-01T00:00:00Z"),
            ]
        );
    }

    // join multi valued cells rejects out of range columns
    #[test]
    fn join_mv_cells_rej_out_of_range_cols() {
        let grid = down_grid(strings(&["a"]), strings(&["x"]));
        assert!(matches!(
            join_multi_valued_cells(&grid, &join_params(5, 0, "|")),
            Err(RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 })
        ));
        assert!(matches!(
            join_multi_valued_cells(&grid, &join_params(1, 5, "|")),
            Err(RefineError::ColumnIndexOutOfBounds { index: 5, len: 2 })
        ));
    }

    // join multi valued cells carries mode but ignores it for grouping
    #[test]
    fn join_mv_cells_carries_mode_but_ignores() {
        // Master has no rows/records switch for this operation; the
        // view mode is carried to the result unchanged.
        let mut rows_grid = down_grid(strings(&["a", ""]), strings(&["x", "y"]));
        rows_grid.set_mode(GridMode::Rows);
        let mut records_grid = down_grid(strings(&["a", ""]), strings(&["x", "y"]));
        records_grid.set_mode(GridMode::Records);
        let params = join_params(1, 0, "|");
        let rows_result = join_multi_valued_cells(&rows_grid, &params).unwrap();
        let records_result = join_multi_valued_cells(&records_grid, &params).unwrap();
        assert_eq!(rows_result.mode(), GridMode::Rows);
        assert_eq!(records_result.mode(), GridMode::Records);
        assert_eq!(col_values(&rows_result, 1), col_values(&records_result, 1));
        assert_eq!(rows_result.len(), records_result.len());
    }

    // ----- remove_columns (master's ColumnMultiRemovalOperation) -----

    fn four_col_grid() -> Grid {
        let rows = vec![
            crate::row::Row::from_values(strings(&["a1", "b1", "c1", "d1"])),
            crate::row::Row::from_values(strings(&["a2", "b2", "c2", "d2"])),
        ];
        Grid::with_rows(
            crate::column::ColumnModel::new(vec![
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
            ])
            .unwrap(),
            rows,
        )
        .unwrap()
    }

    fn col_names(grid: &Grid) -> Vec<&str> {
        grid.column_model()
            .names()
            .iter()
            .map(|s| s.as_str())
            .collect()
    }

    // remove columns removes several columns in one pass
    #[test]
    fn remove_cols_removes_several_cols_one() {
        let grid = four_col_grid();
        let result = remove_columns(&grid, &[1, 3]).unwrap();
        // The remaining columns keep their original relative order.
        assert_eq!(col_names(&result), vec!["a", "c"]);
        assert_eq!(result.len(), 2);
        assert_eq!(col_values(&result, 0), strings(&["a1", "a2"]));
        assert_eq!(col_values(&result, 1), strings(&["c1", "c2"]));
        // The input grid is untouched.
        assert_eq!(grid.column_model().len(), 4);
    }

    // remove columns is order insensitive and dedupes
    #[test]
    fn remove_cols_is_order_ci_and_dedupes() {
        // Master dedupes via a name set; the request order is
        // irrelevant and repeats are ignored.
        let grid = four_col_grid();
        let a = remove_columns(&grid, &[1, 3]).unwrap();
        let b = remove_columns(&grid, &[3, 1]).unwrap();
        let c = remove_columns(&grid, &[1, 1, 3, 3]).unwrap();
        assert_eq!(a, b);
        assert_eq!(a, c);
    }

    #[test]
    fn remove_columns_empty_list_is_a_no_op() {
        let grid = four_col_grid();
        let result = remove_columns(&grid, &[]).unwrap();
        assert_eq!(result, grid);
    }

    // remove columns rejects out of range indices up front
    #[test]
    fn remove_cols_rej_out_range_idxs_up_front() {
        let grid = four_col_grid();
        assert!(matches!(
            remove_columns(&grid, &[0, 7]),
            Err(RefineError::ColumnIndexOutOfBounds { index: 7, len: 4 })
        ));
        // Nothing was applied: the input is untouched.
        assert_eq!(grid.column_model().len(), 4);
    }

    // remove columns rejects removing every column
    #[test]
    fn remove_cols_rej_removing_every_col() {
        let grid = four_col_grid();
        assert!(matches!(
            remove_columns(&grid, &[0, 1, 2, 3]),
            Err(RefineError::CannotRemoveLastColumn)
        ));
        let two = down_grid(strings(&["k"]), strings(&["v"]));
        assert!(matches!(
            remove_columns(&two, &[0, 1]),
            Err(RefineError::CannotRemoveLastColumn)
        ));
        // But removing all but one is fine.
        let one_left = remove_columns(&grid, &[1, 2, 3]).unwrap();
        assert_eq!(col_names(&one_left), vec!["a"]);
    }

    // remove columns key column follows the logical column
    #[test]
    fn remove_cols_key_col_follows_logical_col() {
        // Our single removal adjusts the key index to keep pointing at
        // the same logical column; multi-removal inherits that (master
        // leaves keyColumnIndex unadjusted — documented deviation).
        let mut grid = four_col_grid();
        grid.column_model_mut().set_key_column_index(2).unwrap(); // key = "c"
        let result = remove_columns(&grid, &[1, 3]).unwrap(); // removes b, d
        assert_eq!(result.column_model().key_column_index(), 1);
        assert_eq!(result.column_model().name(1).unwrap(), "c");
    }

    // remove columns key column removed keeps its index
    #[test]
    fn remove_cols_key_col_removed_keeps_idx() {
        // When the key column itself is removed, the inherited
        // single-removal rule leaves the index pointing at the column
        // that shifts into its place.
        let mut grid = four_col_grid();
        grid.column_model_mut().set_key_column_index(1).unwrap(); // key = "b"
        let result = remove_columns(&grid, &[1]).unwrap();
        assert_eq!(result.column_model().key_column_index(), 1);
        assert_eq!(result.column_model().name(1).unwrap(), "c");
    }

    #[test]
    fn remove_columns_preserves_flags_and_mode() {
        let mut rows = vec![
            crate::row::Row::from_values(strings(&["a1", "b1", "c1", "d1"])),
            crate::row::Row::from_values(strings(&["a2", "b2", "c2", "d2"])),
        ];
        rows[0].set_flagged(true);
        rows[1].set_starred(true);
        let mut grid = Grid::with_rows(
            crate::column::ColumnModel::new(vec![
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
            ])
            .unwrap(),
            rows,
        )
        .unwrap();
        grid.set_mode(GridMode::Records);
        let result = remove_columns(&grid, &[1, 3]).unwrap();
        assert!(result.rows()[0].flagged());
        assert!(result.rows()[1].starred());
        assert_eq!(result.mode(), GridMode::Records);
        // The input grid is untouched, flags and mode included.
        assert!(grid.rows()[0].flagged());
        assert!(grid.rows()[1].starred());
        assert_eq!(grid.mode(), GridMode::Records);
        assert_eq!(grid.column_model().len(), 4);
    }

    // ----- facet-driven mass edit (transform_matching_rows) -----

    /// A grid for the facet mass-edit tests: a key column, a facet
    /// column and a target column. In records mode the rows group as
    /// records [0..1] and [2..3] (key column 0).
    fn facet_grid() -> Grid {
        let cm = crate::column::ColumnModel::new(vec![
            "key".to_string(),
            "facet".to_string(),
            "target".to_string(),
        ])
        .unwrap();
        let rows = vec![
            crate::row::Row::from_values(vec![
                CellValue::string("a"),
                CellValue::string("x"),
                CellValue::string("t1"),
            ]),
            crate::row::Row::from_values(vec![
                CellValue::string(""),
                CellValue::string("y"),
                CellValue::string("t2"),
            ]),
            crate::row::Row::from_values(vec![
                CellValue::string("b"),
                CellValue::string("x"),
                CellValue::string("t3"),
            ]),
            crate::row::Row::from_values(vec![
                CellValue::string(""),
                CellValue::Null,
                CellValue::string("t4"),
            ]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    /// A grid whose facet column mixes a date-parseable and an
    /// unparseable value, for the on-error policy tests (mirroring the
    /// app's on-error test grid: `toDate(value)` fails on row 1).
    fn date_facet_grid() -> Grid {
        let cm = crate::column::ColumnModel::new(vec!["d".to_string(), "target".to_string()])
            .unwrap();
        let rows = vec![
            crate::row::Row::from_values(vec![
                CellValue::string("2026-01-15"),
                CellValue::string("t1"),
            ]),
            crate::row::Row::from_values(vec![
                CellValue::string("not a date"),
                CellValue::string("t2"),
            ]),
            crate::row::Row::from_values(vec![
                CellValue::string("2026-03-01"),
                CellValue::string("t3"),
            ]),
        ];
        Grid::with_rows(cm, rows).unwrap()
    }

    fn value_selection(col: usize, value: &str) -> FacetSelection {
        FacetSelection::Value {
            col,
            value: CellValue::string(value),
        }
    }

    // rendered selection matches display groups and skips nulls
    #[test]
    fn rendered_sel_match_display_groups_skips() {
        let columns = crate::column::ColumnModel::new(vec!["value".to_string()]).unwrap();
        let grid = Grid::with_rows(
            columns,
            vec![
                crate::row::Row::from_values(vec![CellValue::number(1.0)]),
                crate::row::Row::from_values(vec![CellValue::string("1")]),
                crate::row::Row::from_values(vec![CellValue::Null]),
                crate::row::Row::from_values(vec![CellValue::string("")]),
            ],
        )
        .unwrap();
        let one = FacetSelection::Rendered {
            col: 0,
            rendered: "1".to_string(),
        };
        assert_eq!(matching_rows(&grid, &one).unwrap(), vec![0, 1]);
        let empty = FacetSelection::Rendered {
            col: 0,
            rendered: String::new(),
        };
        assert_eq!(matching_rows(&grid, &empty).unwrap(), vec![3]);
    }

    // transform matching rows transforms only matching rows
    #[test]
    fn xform_match_rows_xforms_only_match_rows() {
        let mut grid = facet_grid();
        let mut history = History::new();
        // Facet on column 1, transform column 2 — the columns may differ.
        let selection = value_selection(1, "x");
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            2,
            "value + \"!\"",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 2);
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("t1!")
        );
        assert_eq!(
            grid.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("t2")
        );
        assert_eq!(
            grid.row(2).unwrap().get(2).unwrap().value(),
            &CellValue::string("t3!")
        );
        assert_eq!(
            grid.row(3).unwrap().get(2).unwrap().value(),
            &CellValue::string("t4")
        );
        assert!(history.can_undo());
        assert!(!history.can_redo());
    }

    // transform matching rows undo redo restores exactly
    #[test]
    fn xform_match_rows_undo_redo_restores() {
        let mut grid = facet_grid();
        let original = grid.clone();
        let mut history = History::new();
        let selection = value_selection(1, "x");
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            2,
            "value + \"!\"",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 2);
        assert!(history.undo(&mut grid));
        assert_eq!(grid, original);
        assert!(history.can_redo());
        assert!(history.redo(&mut grid));
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("t1!")
        );
        assert_eq!(
            grid.row(2).unwrap().get(2).unwrap().value(),
            &CellValue::string("t3!")
        );
        assert!(!history.can_redo());
    }

    // transform matching rows on error policies
    #[test]
    fn xform_match_rows_on_err_policies() {
        // Fail-fast on a selection that includes the failing row:
        // the grid is untouched and nothing is recorded.
        let mut grid = date_facet_grid();
        let original = grid.clone();
        let mut history = History::new();
        let all = FacetSelection::Where {
            col: 0,
            predicate: |_| true,
        };
        let err = transform_matching_rows(
            &mut grid,
            &mut history,
            &all,
            0,
            "toDate(value)",
            &grel::TransformOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(err, RefineError::Expression(_)));
        assert_eq!(grid, original);
        assert!(!history.can_undo());

        // Fail-fast with a selection that excludes the failing row:
        // the non-matching row is never evaluated, so the transform
        // succeeds (OpenRefine's facet-filtered semantics).
        let mut grid = date_facet_grid();
        let mut history = History::new();
        let selection = value_selection(0, "2026-01-15");
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            0,
            "toDate(value)",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 1);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("not a date")
        );

        // Keep-original: the failing matching row keeps its value and
        // is not counted as changed.
        let mut grid = date_facet_grid();
        let mut history = History::new();
        let options = grel::TransformOptions {
            on_error: grel::OnError::KeepOriginal,
        };
        let changed =
            transform_matching_rows(&mut grid, &mut history, &all, 0, "toDate(value)", &options)
                .unwrap();
        assert_eq!(changed, 2);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("not a date")
        );
        assert!(matches!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            CellValue::Date(_)
        ));

        // Store-error: the failing row stores an error cell.
        let mut grid = date_facet_grid();
        let mut history = History::new();
        let options = grel::TransformOptions {
            on_error: grel::OnError::StoreError,
        };
        let changed =
            transform_matching_rows(&mut grid, &mut history, &all, 0, "toDate(value)", &options)
                .unwrap();
        assert_eq!(changed, 3);
        assert!(matches!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            CellValue::Error(_)
        ));

        // Store-blank: the failing row stores null.
        let mut grid = date_facet_grid();
        let mut history = History::new();
        let options = grel::TransformOptions {
            on_error: grel::OnError::StoreBlank,
        };
        let changed =
            transform_matching_rows(&mut grid, &mut history, &all, 0, "toDate(value)", &options)
                .unwrap();
        assert_eq!(changed, 3);
        assert_eq!(grid.row(1).unwrap().get(0).unwrap().value(), &CellValue::Null);
    }

    // transform matching rows empty selection is noop
    #[test]
    fn xform_match_rows_emp_sel_is_noop() {
        let mut grid = facet_grid();
        let original = grid.clone();
        let mut history = History::new();
        let selection = value_selection(1, "zzz");
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            2,
            "value + \"!\"",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 0);
        assert_eq!(grid, original);
        assert!(!history.can_undo());
    }

    // transform matching rows noop results record nothing
    #[test]
    fn xform_match_rows_noop_results_rec() {
        let mut grid = facet_grid();
        let original = grid.clone();
        let mut history = History::new();
        let selection = value_selection(1, "x");
        // Identity expression: every result equals the current value.
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            2,
            "value",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 0);
        assert_eq!(grid, original);
        assert!(!history.can_undo());
    }

    // transform matching rows where predicate selection
    #[test]
    fn xform_match_rows_where_predicate_sel() {
        let mut grid = facet_grid();
        let mut history = History::new();
        let selection = FacetSelection::Where {
            col: 1,
            predicate: |cell| matches!(cell, CellValue::String(s) if s == "x"),
        };
        let rows = matching_rows(&grid, &selection).unwrap();
        assert_eq!(rows, vec![0, 2]);
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            2,
            "value + \"!\"",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 2);
    }

    // transform matching rows null value selection
    #[test]
    fn xform_match_rows_null_val_sel() {
        let mut grid = facet_grid();
        let mut history = History::new();
        // A null facet value matches the null cell (row 3) only.
        let selection = FacetSelection::Value {
            col: 1,
            value: CellValue::Null,
        };
        let rows = matching_rows(&grid, &selection).unwrap();
        assert_eq!(rows, vec![3]);
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            2,
            "value + \"!\"",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 1);
        assert_eq!(
            grid.row(3).unwrap().get(2).unwrap().value(),
            &CellValue::string("t4!")
        );
    }

    // transform matching rows record mode scope
    #[test]
    fn xform_match_rows_rec_mode_scope() {
        let mut grid = facet_grid();
        grid.set_mode(GridMode::Records);
        let mut history = History::new();
        // Record scope is available to the expression on the selected
        // rows (mode-independent in this engine; the mode is set here
        // to pin that facet edits work with it set). Records group as
        // [0..1] and [2..3], so fromRowIndex is 0, 0, 2, 2.
        let all = FacetSelection::Where {
            col: 1,
            predicate: |_| true,
        };
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &all,
            2,
            "row.record.fromRowIndex",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 4);
        for (row, expected) in [(0, 0.0), (1, 0.0), (2, 2.0), (3, 2.0)] {
            assert_eq!(
                grid.row(row).unwrap().get(2).unwrap().value(),
                &CellValue::number(expected)
            );
        }
    }

    // transform matching rows undo restores recon
    #[test]
    fn xform_match_rows_undo_restores_recon() {
        // A target cell carrying recon data: the mass edit captures it,
        // so undo restores both the value and the recon judgment.
        let cm = crate::column::ColumnModel::new(vec![
            "key".to_string(),
            "facet".to_string(),
            "target".to_string(),
        ])
        .unwrap();
        let rows = vec![crate::row::Row::new(vec![
            Cell::new(CellValue::string("a")),
            Cell::new(CellValue::string("x")),
            recon_cell("t1"),
        ])];
        let mut grid = Grid::with_rows(cm, rows).unwrap();
        let mut history = History::new();
        let selection = value_selection(1, "x");
        let changed = transform_matching_rows(
            &mut grid,
            &mut history,
            &selection,
            2,
            "value + \"!\"",
            &grel::TransformOptions::default(),
        )
        .unwrap();
        assert_eq!(changed, 1);
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("t1!")
        );
        assert!(history.undo(&mut grid));
        let cell = grid.row(0).unwrap().get(2).unwrap();
        assert_eq!(cell.value(), &CellValue::string("t1"));
        let recon = cell.recon().expect("recon restored by undo");
        assert_eq!(recon.judgment, crate::recon::ReconJudgment::Matched);
    }

    #[test]
    fn transform_matching_rows_bounds_errors() {
        let mut grid = facet_grid();
        let mut history = History::new();
        let options = grel::TransformOptions::default();
        // Facet column out of range.
        let bad_facet = FacetSelection::Value {
            col: 99,
            value: CellValue::string("x"),
        };
        assert!(matches!(
            transform_matching_rows(&mut grid, &mut history, &bad_facet, 2, "value", &options),
            Err(RefineError::ColumnIndexOutOfBounds { index: 99, .. })
        ));
        // Transform column out of range (selection valid).
        let selection = value_selection(1, "x");
        assert!(matches!(
            transform_matching_rows(&mut grid, &mut history, &selection, 99, "value", &options),
            Err(RefineError::ColumnIndexOutOfBounds { index: 99, .. })
        ));
        // Nothing was recorded either way.
        assert!(!history.can_undo());
    }
}
