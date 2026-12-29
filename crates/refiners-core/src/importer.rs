//! Importers: parse text into a [`Grid`].
//!
//! # CSV/TSV (`import_csv`)
//!
//! Mirrors OpenRefine's line-based importer (its "separator based"
//! parser): the first row can serve as column headers, empty fields
//! become `null` cells, and — mirroring OpenRefine's "attempt to parse
//! cell text into numbers" checkbox — fields can be inferred as numbers.
//!
//! Ragged-row policy (documented decision):
//! - In **header mode** the column count is the header's field count.
//!   Data rows with *fewer* fields are padded with [`CellValue::Null`];
//!   data rows with *more* fields than the header are rejected with
//!   [`RefineError::RowWidthMismatch`] rather than silently truncated.
//! - In **no-header mode** the column count is the maximum field count
//!   over all imported rows; shorter rows are padded with `null` and
//!   columns are named `Column 1`, `Column 2`, ... (as OpenRefine names
//!   headerless columns).
//!
//! Other notes:
//! - A leading UTF-8 BOM is stripped before parsing.
//! - **Encoding selection** (#6597): [`import_csv_bytes`] decodes raw
//!   bytes first — a Unicode BOM wins, then `CsvOptions::encoding`
//!   ([`EncodingOption::Auto`] statistical detection via chardetng,
//!   `Utf8`, or an explicit encoding_rs label), then parsing proceeds
//!   as usual. Malformed sequences are replaced with U+FFFD (lossy,
//!   mirroring the JVM decoder's default REPLACE action). Detection
//!   is heuristic: short inputs are unreliable, UTF-16 without a BOM
//!   needs an explicit label, and ISO-8859-1 vs windows-1252 is
//!   ambiguous (both decode through windows-1252 per WHATWG).
//! - `CsvOptions::header_row` selects the n-th row (1-based) as the
//!   header, skipping the rows above it as metadata (#2199), and
//!   `CsvOptions::skip_data_rows` discards records from the top of
//!   the file before parsing (master's "Skip Data Rows", #705).
//! - Blank lines are skipped by the underlying `csv` reader.
//! - With `infer_numbers`, a field is a number only if it parses as a
//!   finite `f64` (so `NaN`, `inf` and whitespace-padded numbers stay
//!   strings, matching JVM `Double.parseDouble` strictness closely).
//! - Edge-case audit notes (documented gaps, not bugs): the delimiter
//!   is an explicit option — there is no OpenRefine-style separator
//!   auto-detection (the quote-unaware content sniffing that can
//!   misdetect single-quoted files as TSV, #4899, lives in
//!   refiners-app's `detect_format`, not here); the quote character is
//!   not yet configurable either, so single-quoted CSVs parse with
//!   literal quote characters; and unlike the JSON/XML/Excel
//!   importers there is no `trim_strings` option yet (OpenRefine's
//!   "trim whitespace" checkbox) — these are tracked for the planned
//!   options cleanup.
//!
//! # JSON (`import_json`)
//!
//! A library-level subset of OpenRefine's UI-driven `JsonImporter`
//! (which lets the user pick record and column paths in the import
//! dialog). Documented deviations:
//! - The value at [`JsonOptions::record_path`] (default: the root)
//!   supplies the rows: array elements become rows, any other value
//!   becomes a single row.
//! - Object fields flatten into columns keyed by their `/`-joined
//!   property path, up to [`JsonOptions::max_depth`] object levels;
//!   deeper objects and all nested arrays render as compact JSON text
//!   in the cell (OpenRefine would offer them as sub-record paths in
//!   the dialog).
//! - Scalar rows (root scalar, or arrays of scalars) land in a single
//!   `_` column, mirroring OpenRefine's `ANONYMOUS` field name.
//! - JSON types map directly: string/number/boolean/null become the
//!   corresponding [`CellValue`]; duplicate object keys collapse to the
//!   last value (serde_json semantics; Jackson's streaming parser in
//!   OpenRefine would see both).
//! - serde_json caps nesting depth at 128 while parsing, which bounds
//!   hostile deep-nesting input before flattening.
//! - Edge-case audit notes: integers beyond f64's exact range (2^53)
//!   lose precision silently (serde_json maps them through `as_f64`);
//!   an empty root array imports zero rows and fails with
//!   [`RefineError::EmptyColumnModel`] (no columns can be named).
//!
//! # XML (`import_xml`)
//!
//! A library-level subset of OpenRefine's UI-driven `XmlImporter`,
//! parsed with `roxmltree` (iterative parser over a flat arena, DTDs
//! disabled, entity-loop detection, node limit — see Cargo.toml).
//! Documented deviations:
//! - Rows are the elements named by [`XmlOptions::record_element`]
//!   (any depth, document order, non-overlapping); with `None`, a
//!   heuristic applies: if the root has two or more element children
//!   that all share one tag name, those children are the rows,
//!   otherwise the root element is the single row.
//! - Each row flattens iteratively (explicit stack, so deep nesting
//!   cannot overflow) into `/`-joined path columns: child elements
//!   extend the path, attributes become `@name` columns, and an
//!   element's direct text children (concatenated) become the cell at
//!   its path — `_` for the row element's own text. Namespace prefixes
//!   are dropped (local names only).
//! - Repeated paths within one row are disambiguated with an index
//!   suffix (`tag`, `tag[2]`, ...); empty text contributes no cell.
//! - Cell text goes through the same number inference as CSV
//!   ([`XmlOptions::infer_numbers`]).
//!
//! # Fixed-width (`import_fixed_width`)
//!
//! Mirrors OpenRefine's `FixedWidthImporter.getCells(line, widths)`:
//! columns are laid end-to-end from cursor 0 by **width** (characters,
//! i.e. Unicode scalar values — OpenRefine uses UTF-16 code units, a
//! documented deviation). A cursor past the line end yields null cells
//! for the missing trailing columns (the cursor is not advanced, as in
//! OpenRefine); column ends clamp to the line end (partial columns
//! keep their available characters); zero-width columns yield null.
//! Residual text past the last column's end is ignored by default or
//! captured in an extra trailing column with
//! [`FixedWidthOptions::capture_overflow`] (OpenRefine always appends
//! the residual as an extra cell; here it is opt-in so the column
//! count stays predictable). Further deviations: column names are
//! generated (`Column 1`, ...), empty lines are skipped, `skip_lines`
//! counts raw lines unconditionally, and `infer_numbers` defaults to
//! true (OpenRefine's fixed-width UI defaults `guessCellValueTypes`
//! to false).
//!
//! # Multi-file (`import_multiple`)
//!
//! Imports several files (each with its format's options) and merges
//! them into one grid. Documented choices: **fail-fast** on the first
//! file error (over skip-and-continue, so a bad file cannot silently
//! drop data); columns reconciled by name in first-seen order (file
//! order, then within-file order) — same-named columns merge, new
//! columns append, missing values pad to null; an optional `_source`
//! provenance column appended last (error on collision with an
//! existing `_source` column); combined row/column/cell budgets
//! enforced on the merged result before any row is built (per-file
//! budgets are enforced by each importer). CSV, JSON, XML, fixed-width,
//! plain text, RDF (via [`ImportFormat::Rdf`]) and SQL dumps (via
//! [`ImportFormat::Sql`]) files all
//! participate in the merge. Excel/ODS input is binary
//! and does not fit `import_multiple`'s text-based file list, so it is
//! not part of the multi-file merge (documented gap).
//!
//! # Excel / ODS (`import_xls`)
//!
//! A library-level subset of OpenRefine's `ExcelImporter`, parsed with
//! the `calamine` crate (pure Rust, no `unsafe`; see Cargo.toml). Input
//! is the raw **binary** file contents (`&[u8]`), unlike the text
//! importers — `.xls` (BIFF), `.xlsx`/`.xlsm` (OOXML), `.xlsb` and
//! `.ods` are all auto-detected by calamine. Documented deviations:
//!
//! - One sheet is imported: the first by default, or selected by
//!   [`XlsOptions::sheet_name`] / [`XlsOptions::sheet_index`]
//!   (mutually exclusive). OpenRefine's UI lets the user pick sheets
//!   per file; multi-sheet merge is not implemented.
//! - The first [`XlsOptions::header_rows`] rows of the sheet are
//!   consumed as headers (default 1); column names come from the
//!   **first** header row and any further header rows are skipped
//!   (OpenRefine offers per-file "ignore lines" instead). With
//!   `header_rows = 0` all rows are data and columns are named
//!   `Column 1`, ... Blank header cells get generated names; header
//!   names are always trimmed; duplicate names are rejected by
//!   [`ColumnModel::new`] as in the CSV importer.
//! - Cell types come from the file, not from text inference (no
//!   `infer_numbers` option): numbers stay numbers, text cells stay
//!   strings even when they look numeric (as OpenRefine's POI-based
//!   importer behaves). Mapping: integer/float → [`CellValue::Number`]
//!   (non-finite floats become strings); string → [`CellValue::String`]
//!   (empty after optional trimming → `null`); boolean →
//!   [`CellValue::Boolean`]; date/time → [`CellValue::Date`] formatted
//!   as ISO-8601 UTC with sub-second precision dropped (invalid
//!   calendar dates such as Excel's 1900-02-29 leap-year bug fall back
//!   to a plain string; duration-formatted cells become the raw serial
//!   number as a string); ISO date/duration strings →
//!   [`CellValue::String`]; error cells → [`CellValue::Error`] with the
//!   Excel error text (`#DIV/0!` etc.); empty cells → `null`.
//! - calamine returns a dense range over the bounding box of non-empty
//!   cells, so leading/trailing fully-empty rows and columns are
//!   trimmed before import; interior empty rows are dropped by default
//!   ([`XlsOptions::skip_empty_rows`]) or kept as all-null rows.
//! - An empty selected sheet is reported as
//!   [`RefineError::EmptyColumnModel`] (as empty CSV input is).
//!
//! Known resource note: calamine materializes the sheet's dense range
//! (bounded by its own 100M-cell cap) before the import budgets below
//! are checked, so a zip-bomb-style file can allocate up to that cap
//! transiently; the budgets still bound what is copied into the grid.
//!
//! # Archives (`import_archive`)
//!
//! Imports a `.zip` or `.tar.gz` archive of text files: each supported
//! entry is imported with the matching importer above and the results
//! are merged through [`import_multiple`] (same name-based column
//! reconciliation, fail-fast errors, optional `_source` provenance
//! column holding the entry path). Entry formats are detected by
//! extension (case-insensitive, on the basename): `.csv` → CSV,
//! `.tsv` → TSV, `.json` → JSON, `.xml` → XML, `.ttl` → Turtle,
//! `.nt` → N-Triples, `.rdf` → RDF/XML, `.jsonld` → JSON-LD (RDF
//! entries carry [`RdfOptions`] with the matching [`RdfFormat`]),
//! `.sql` → SQL dump ([`import_sql`], default [`SqlOptions`]),
//! `.txt` → single-column text ([`import_text`]). Everything else —
//! images, binaries,
//! spreadsheets, fixed-width files (column widths cannot be
//! auto-detected; import those directly with [`import_fixed_width`])
//! — is skipped silently, as are directory entries, symlinks,
//! encrypted entries, entries with unsupported compression methods,
//! and entries whose bytes are not valid UTF-8.
//! - Edge-case audit note: an archive containing two entries with the
//!   same path imports both (they merge like any two files); project
//!   archive re-import takes the first entry with a given path.
//!
//! Archive security limits (untrusted input; all documented here):
//! - The compressed input is capped by [`MAX_IMPORT_BYTES`].
//! - Entry count is capped by [`ArchiveOptions::max_entries`]
//!   (default [`MAX_ARCHIVE_ENTRIES`]); every entry counts, including
//!   directories and skipped ones.
//! - **Path traversal**: entry names that are absolute (`/x`, `\x`,
//!   `C:` drive prefixes), contain NUL bytes, or contain any `..`
//!   component (both `/` and `\` separators) are rejected with an
//!   error — the whole archive fails, nothing is extracted to disk
//!   (entries are only read in memory; the check protects future
//!   disk-writing callers and keeps provenance names honest).
//! - **Zip bombs**: total uncompressed bytes are capped by
//!   [`ArchiveOptions::max_total_bytes`] (default
//!   [`MAX_IMPORT_BYTES`]), enforced three ways for zip: declared
//!   (central-directory) sizes are summed against the budget before
//!   reading, each entry's declared compression ratio is capped by
//!   [`MAX_ARCHIVE_COMPRESSION_RATIO`], and actual bytes read are
//!   capped per entry (lying headers cannot amplify). For `.tar.gz`
//!   the whole gzip stream is decompressed through a hard cap of
//!   `max_total_bytes + 1` bytes before parsing, so a gzip bomb
//!   fails with an error instead of exhausting memory; the
//!   decompressed buffer is therefore bounded by
//!   `max_total_bytes` (lower it for memory-constrained targets).
//! - Per-entry and combined grid budgets are then enforced by the
//!   individual importers and [`import_multiple`].
//!
//! The `format` argument is authoritative (no magic-byte sniffing):
//! callers know the container from the file extension. Errors are
//! [`RefineError::CsvParse`] with an `Archive parse error:` prefix
//! (merge failures keep the inner importer's message after the
//! prefix; non-`CsvParse` variants pass through unchanged).
//!
//! Extended archive codec audit (`.xz`, `.lzma`, `.7z`): no pure-Rust
//! LZMA/XZ/7z crate is present in `Cargo.lock`, and pulling in
//! C-binding crates (`xz2`/`liblzma`) or heavy un-audited decoders
//! would violate the pure-Rust/wasm/binary-size posture. Use
//! [`unsupported_archive_codec_msg`] to give users actionable guidance
//! recommending `.tar.zst`, `.zst`, `.tar.gz`, or `.zip`.
//!
//! # RDF (`import_rdf`)
//!
//! Mirrors OpenRefine's `RdfTripleImporter` (Jena-based), parsed
//! with the oxigraph ecosystem (`oxttl` for N-Triples/Turtle,
//! `oxrdfxml` for RDF/XML, `oxjsonld` for JSON-LD) as a streaming
//! triple iterator — OpenRefine loads the whole model into memory
//! first, REFINErs enforces budgets during iteration instead.
//! Semantics, matched to the Java source:
//! - One row per subject, grouped by subject in first-appearance
//!   order (OpenRefine's `LinkedHashMap subjectToRows`: interleaved
//!   subjects A B A emit A's rows, then B's rows — not triple order).
//! - Column 0 is the `subject` key column (OpenRefine names it
//!   "subject" and sets it as the key column); each predicate IRI
//!   becomes a column in first-seen order, named by the full IRI.
//! - Cells hold the object's `toString()` equivalent: the full IRI
//!   for named nodes, the blank-node label for blank nodes, and the
//!   bare lexical form for literals (datatype/language annotations
//!   dropped, matching Jena's `Literal.toString()`). All values are
//!   strings — no number/bool inference, unlike the text importers.
//! - Multi-value predicates follow OpenRefine's rule exactly: each
//!   value fills the first row of the subject whose cell at the
//!   predicate column is blank (null or empty string — an
//!   empty-string literal counts as blank and is overwritten, as
//!   with OpenRefine's `isNonBlankData`); when every row is taken a
//!   new row is spawned for that subject.
//!
//! Documented deviations:
//! - The subject cell is filled on **every** row of a subject,
//!   including spawned continuation rows (OpenRefine leaves
//!   continuation rows' subject cells blank), so the key column
//!   identifies every row for facets and filtering.
//! - JSON-LD yields quads; the graph name is dropped (named graphs
//!   are flattened into the single grid).
//! - Blank nodes render as their label without the N-Triples "_:"
//!   prefix (oxrdf's `as_str()`), consistently for subjects and
//!   objects so blank-node grouping/joins work.
//! - The soft limits ([`RdfOptions::max_rows`],
//!   [`RdfOptions::max_total_cells`]) stop parsing at the next
//!   row/column creation boundary, so a soft-limited import does not
//!   validate the rest of the document (OpenRefine has no such
//!   limits; its all-or-nothing parse is preserved when no soft
//!   limit is set).
//! - N3 and TriG are not exposed (oxttl parses them; add variants to
//!   [`RdfFormat`] if needed).
//!
//! RDF security limits (untrusted input):
//! - Streaming parsing with budget checks on every row/column
//!   creation, so memory stays bounded by the budgets below rather
//!   than by input size (OpenRefine's in-memory Jena model has no
//!   such bound).
//! - **RDF/XML entity expansion (billion laughs)**: oxrdfxml resolves
//!   internal DTD entities with no expansion limit, so
//!   `import_rdf` rejects any RDF/XML input containing an
//!   `<!ENTITY` declaration outright (external `SYSTEM`/`PUBLIC`
//!   entities are already rejected by the parser itself). Documents
//!   needing entities must be expanded before import.
//! - **JSON-LD remote contexts**: oxjsonld performs no network
//!   access by default — a `@context` URL fails with a parse error
//!   unless the caller installs a load-document callback (none is
//!   installed here), so remote-context fetching is impossible.
//!
//! # SQL dumps (`import_sql`)
//!
//! Imports a `.sql` dump file (parsed with the
//! `sqlparser` crate (pure Rust, zero `unsafe`, wasm-compatible; see
//! Cargo.toml). There is no OpenRefine counterpart to mirror
//! (OpenRefine imports databases over JDBC, server-side), so the
//! semantics are REFINErs' own, kept close to what a single-table
//! dump contains:
//! - The **first `CREATE TABLE`** statement contributes its column
//!   definitions, in order, as the grid columns (names only; types
//!   and constraints are ignored). Later `CREATE TABLE` statements
//!   are ignored, and `CREATE TABLE ... AS SELECT` queries are not
//!   evaluated.
//! - Every **`INSERT ... VALUES (...)`** statement contributes one
//!   grid row per VALUES tuple (multi-row inserts supported). With
//!   an explicit column list, values map to those columns by name
//!   (unknown names append as new columns, like the RDF importer's
//!   predicates) and the tuple width must match the list exactly.
//!   Without a column list, values map positionally: with no schema
//!   yet, columns `Column 1`, `Column 2`, ... are generated from the
//!   first tuple (the CSV no-header convention); once columns exist,
//!   wider tuples are rejected.
//! - **All other statements are ignored** (`SET`, `DROP TABLE`,
//!   `LOCK TABLES`, comments, ...), so real mysqldump/pg_dump output
//!   imports cleanly. `INSERT` with a non-VALUES source
//!   (`INSERT ... SELECT`, `INSERT ... SET`, `DEFAULT VALUES`) is
//!   rejected with an error rather than silently dropped.
//! - **Literal mapping**: numbers -> [`CellValue::Number`] (finite
//!   `f64` only, as in the CSV importer; other numeric text stays a
//!   string), single-quoted strings -> [`CellValue::String`],
//!   `NULL` -> [`CellValue::Null`], `TRUE`/`FALSE` ->
//!   [`CellValue::Boolean`]. Any other expression or literal
//!   (functions, casts, dollar-quoted strings, hex literals, ...)
//!   renders as its SQL text in a string cell.
//! - Multi-table dumps merge into one grid (table names are not
//!   tracked) — import one table per file for clean results.
//! - Edge-case audit notes: duplicate column names (in `CREATE TABLE`
//!   or an INSERT column list) collapse to the first occurrence
//!   rather than erroring; relative IRIs and dialect-specific literal
//!   forms (MySQL backslash escapes, PostgreSQL `E''` strings) follow
//!   the chosen `sqlparser` dialect — unhandled literal forms render
//!   as their SQL text.
//! - Parsing is whole-input (like the JSON importer), bounded by
//!   [`MAX_IMPORT_BYTES`]; the row/column/total-cell budgets are
//!   enforced while the AST is walked, on every row and column
//!   creation, so the padded grid never exceeds them.
//!
//! # Project archive re-import (format helpers)
//!
//! A project archive (`.tar.gz`, produced by refiners-export's
//! `export_project_archive`) holds `grid.json` (the JSON exporter's
//! row-array shape: one object per row keyed by column name, cells
//! with recon as `{"v": …, "r": …}`), `history.json` (the operation
//! log) and an optional `ext_data.json` (per-cell extended data as a
//! matrix of [`CellExtData::to_json`] shapes). The re-import lives
//! here so every track can share it:
//! - [`extract_project_archive_entries`] — raw tar.gz text-entry
//!   extraction with the archive budgets and path-safety checks (no
//!   per-entry format detection, unlike [`import_archive`]);
//! - [`parse_project_grid_json`] — parses `grid.json` back into a
//!   [`Grid`];
//! - [`apply_project_ext_data_json`] — applies `ext_data.json` to a
//!   parsed grid with strict shape validation;
//! - [`parse_project_history_json`] / [`restore_project_history`] —
//!   parse and replay the operation log (the same `history.json`
//!   shape refiners-web's OPFS parser reads; the replay technique
//!   mirrors it);
//! - [`import_project_archive`] — the full re-import orchestration,
//!   returning `(Grid, History)`.
//!
//! Documented format limitations, inherent to the exported shapes:
//! the key column index and grid mode are not stored (re-import
//! defaults to key column 0 in rows mode); a string that is exactly a
//! canonical ISO-8601 UTC timestamp re-imports as a date (the shape
//! carries no type tag — the same choice the OPFS history parser in
//! refiners-web makes); non-finite numbers were exported as `null`; an
//! empty grid carries no column names and is rejected; archives
//! exported with a row subset cannot replay their history against the
//! subset grid. The operation log can also contain `append_rows`
//! operations ([`Operation::AppendRows`], #715): since operations can
//! then reference rows appended by other operations, row indices are
//! checked at parse time against a bound — the loaded grid's row
//! count plus every row the log's `append_rows` operations declare —
//! and validated exactly by the replay. Note the operation-log wire
//! shape is also written by refiners-web's OPFS save path; refiners-web's
//! `history_json.rs` delegates parsing to [`parse_project_history_json`],
//! so this parser is the single implementation both paths share.
//!
//! # Error mapping (documented reuse)
//!
//! All importers report parse and budget failures as
//! [`RefineError::CsvParse`] — the public error enum is unchanged and
//! `CsvParse` serves as the shared import-error variant until a
//! planned error.rs cleanup adds dedicated variants. Messages are
//! prefixed (`JSON parse error: ...`, `XML parse error: ...`,
//! `Fixed-width parse error: ...`, `Excel parse error: ...`,
//! `Archive parse error: ...`, `RDF parse error: ...`,
//! `SQL parse error: ...`, `MARC parse error: ...`) so the source format stays identifiable. Budget violations use the shared
//! `limit_exceeded` wording without a prefix, as in the text
//! importers.
//!
//! # Import budgets (resource-exhaustion guards)
//!
//! Untrusted input is bounded before any grid allocation, so a
//! malicious file cannot amplify O(N) input into O(N^2) cells (e.g. an
//! N-column header followed by N one-field rows would otherwise pad to
//! N^2 null cells). Violations are reported as
//! [`RefineError::CsvParse`] (the public error enum is unchanged).
//! The budgets are generous constants, tunable here:
//!
//! - [`MAX_IMPORT_BYTES`]: input text length.
//! - [`MAX_COLUMNS`]: fields in any single record (header width), and
//!   the column count of JSON/XML/RDF imports.
//! - [`MAX_IMPORT_ROWS`]: data rows, independent of
//!   [`CsvOptions::max_rows`] (which stays a soft, silent limit).
//! - [`MAX_TOTAL_CELLS`]: sum over data rows of the padded row width,
//!   checked after parsing and before any row is built, so the
//!   null-padding of ragged rows is never quadratic. XML parsing
//!   additionally bounds total nodes by this budget via roxmltree's
//!   `nodes_limit`. The RDF importer checks it during streaming, on
//!   every row or column creation (the only events that change
//!   rows × width).

use crate::cell::Cell;
use crate::column::ColumnModel;
use crate::data_extend::{CellExtData, DataExtProperty, DataExtendOperation};
use crate::transforms::JoinMultiValuedParams;
use crate::error::RefineError;
use crate::grid::{
    Grid, SplitMode, SplitMultiValuedParams, TransposeColumnsParams, TransposeCombinedParams,
    TransposeRowsParams,
};
use crate::history::{
    CellChange, History, MassRenameChange, Operation, ReconChange, RemovedColumn, RowFlagChange,
};
use crate::progress::{Progress, ProgressCallback};
use crate::recon::Recon;
use crate::row::Row;
use crate::value::CellValue;
use std::collections::HashMap;

/// Maximum accepted input text length, in bytes (256 MiB).
pub const MAX_IMPORT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum fields in any single record (and thus the maximum column
/// count of the imported grid).
pub const MAX_COLUMNS: usize = 10_000;
/// Maximum number of data rows imported, independent of
/// [`CsvOptions::max_rows`].
pub const MAX_IMPORT_ROWS: usize = 1_000_000;
/// Maximum total cells of the imported grid, counting each data row at
/// its padded width (the column count). Checked before any row is
/// allocated, which bounds the null-padding of ragged rows.
pub const MAX_TOTAL_CELLS: u64 = 10_000_000;

/// Error helper for budget violations (keeps the public
/// [`RefineError`] enum unchanged).
fn limit_exceeded(what: &str, limit: usize, actual: usize) -> RefineError {
    RefineError::CsvParse(format!(
        "import exceeds the {what} limit of {limit} (got {actual})"
    ))
}

/// How raw import bytes are decoded to text before parsing (#6597 —
/// encoding selection on import, mirroring the encoding selector in
/// OpenRefine's import dialog).
///
/// Resolution order in [`decode_import_bytes`]: a Unicode BOM wins
/// over everything (UTF-8 / UTF-16LE / UTF-16BE, sniffed with
/// encoding_rs), then an explicit choice, then statistical detection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum EncodingOption {
    /// Detect the encoding from the bytes: BOM first, then
    /// chardetng's statistical guess, decoded with encoding_rs.
    /// Default.
    ///
    /// Confidence limits (heuristic detector, documented): short
    /// inputs are unreliable — chardetng needs enough bytes to score
    /// candidates; UTF-16 without a BOM is not auto-detected (pass an
    /// explicit `utf-16le`/`utf-16be` label); ISO-8859-1 vs
    /// windows-1252 is inherently ambiguous (the WHATWG standard maps
    /// both labels to windows-1252, which decodes the accented range
    /// identically).
    #[default]
    Auto,
    /// Decode as UTF-8 (a leading BOM is still honored and stripped
    /// first). Malformed sequences are replaced with U+FFFD.
    Utf8,
    /// Decode with the named encoding — an encoding_rs label such as
    /// `"windows-1252"`, `"shift_jis"` or `"utf-16le"` (matching is
    /// case-insensitive and accepts the WHATWG alias set). Unknown or
    /// unsupported labels (including ones encoding_rs maps to its
    /// REPLACEMENT encoding) are an error.
    Label(String),
}

/// Options controlling how [`import_csv`] interprets the input text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvOptions {
    /// The field delimiter byte (default `b','`; use `b'\t'` for TSV).
    pub delimiter: u8,
    /// Whether the first record is a header row of column names
    /// (default `true`).
    pub has_header: bool,
    /// Whether to parse numeric-looking fields into
    /// [`CellValue::Number`] (default `true`, mirroring OpenRefine's
    /// "attempt to parse cell text into numbers").
    pub infer_numbers: bool,
    /// Optional limit on the number of *data* rows imported (the header
    /// row, when present, does not count against the limit).
    pub max_rows: Option<usize>,
    /// Optional 1-based row number to use as the header row (#2199):
    /// the rows above it are skipped as metadata and the selected row
    /// provides the column names. `None` (default) keeps the current
    /// behavior — the first record is the header when `has_header` is
    /// true. When set, this takes precedence over `has_header`. Data
    /// rows are those after the header row and `max_rows` counts them
    /// as before; a selection beyond the input's records is an error,
    /// as is `Some(0)` (row numbers are 1-based).
    pub header_row: Option<usize>,
    /// Number of records to skip from the top of the file before
    /// parsing (master's "Skip Data Rows" / `ignoreLines` option,
    /// #705). Skipped records are never inspected (no field-count
    /// validation) and count against neither `max_rows` nor the row
    /// budgets. `header_row` counts records AFTER the skipped ones.
    /// Deviation from master: master skips raw lines; we skip parsed
    /// records — identical for CSV without newlines inside quoted
    /// fields. Default `0`.
    pub skip_data_rows: usize,
    /// How raw bytes are decoded to text by [`import_csv_bytes`]
    /// (#6597). Inert for [`import_csv`], which takes pre-decoded
    /// text — existing callers are unaffected. Default
    /// [`EncodingOption::Auto`].
    pub encoding: EncodingOption,
}

impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            delimiter: b',',
            has_header: true,
            infer_numbers: true,
            max_rows: None,
            header_row: None,
            skip_data_rows: 0,
            encoding: EncodingOption::Auto,
        }
    }
}

impl CsvOptions {
    /// Options for tab-separated input with a header row.
    pub fn tsv() -> Self {
        Self {
            delimiter: b'\t',
            ..Self::default()
        }
    }
}

/// Parses CSV/TSV `text` into a [`Grid`] according to `options`.
///
/// The returned grid is in [`crate::grid::GridMode::Rows`] mode with the
/// key column defaulting to the first column.
pub fn import_csv(text: &str, options: &CsvOptions) -> Result<Grid, RefineError> {
    import_csv_with_progress(text, options, None)
}

/// Minimum and maximum buffer capacity for the streaming CSV reader.
const CSV_READ_BUF_MIN: usize = 8 * 1024;
const CSV_READ_BUF_MAX: usize = 64 * 1024;

/// Like [`import_csv`], with an optional progress callback (#4236):
/// the callback fires once per record read, with `done` = the byte
/// offset at which that record starts and `total` = the input's byte
/// length.
pub fn import_csv_with_progress(
    text: &str,
    options: &CsvOptions,
    mut progress: ProgressCallback<'_>,
) -> Result<Grid, RefineError> {
    // Strip a UTF-8 BOM if present (common in spreadsheet-exported CSV).
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);

    if text.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, text.len()));
    }

    // #2199: an explicit 1-based header row selection skips the rows
    // above it (metadata rows) and takes precedence over `has_header`.
    let header_index: Option<usize> = match options.header_row {
        Some(0) => {
            return Err(RefineError::CsvParse(
                "CSV parse error: header row is 1-based, got 0".to_string(),
            ))
        }
        Some(n) => Some(n - 1),
        None => None,
    };
    let has_header = header_index.is_some() || options.has_header;
    let total_bytes = text.len() as u64;
    let mut rows: Vec<Row> = Vec::new();

    let can_fast_scan =
        options.delimiter.is_ascii() && !matches!(options.delimiter, b'"' | b'\r' | b'\n');
    let fast_header = if has_header
        && header_index.is_none()
        && options.skip_data_rows == 0
        && can_fast_scan
    {
        parse_csv_header_fast(text, options.delimiter)?
    } else {
        None
    };

    if let Some((column_model, header_start, data_start)) = fast_header {
        if let Some(cb) = progress.as_deref_mut() {
            cb(Progress::new(header_start as u64, total_bytes));
        }
        let width = column_model.len();
        let fallback_at = if let Some(cb) = progress.as_deref_mut() {
            csv_read_rows_fast::<true>(text, data_start, &mut rows, width, options, Some(cb))?
        } else {
            csv_read_rows_fast::<false>(text, data_start, &mut rows, width, options, None)?
        };
        if let Some(offset) = fallback_at {
            let mut record = csv::StringRecord::new();
            let mut fb_reader = csv::ReaderBuilder::new()
                .delimiter(options.delimiter)
                .buffer_capacity((text.len() - offset).clamp(CSV_READ_BUF_MIN, CSV_READ_BUF_MAX))
                .has_headers(false)
                .flexible(true)
                .from_reader(&text.as_bytes()[offset..]);
            if let Some(cb) = progress {
                csv_read_rows::<true>(
                    &mut fb_reader,
                    &mut record,
                    &mut rows,
                    width,
                    options,
                    text.len(),
                    offset as u64,
                    Some(cb),
                )?;
            } else {
                csv_read_rows::<false>(
                    &mut fb_reader,
                    &mut record,
                    &mut rows,
                    width,
                    options,
                    text.len(),
                    offset as u64,
                    None,
                )?;
            }
        }
        return Grid::with_rows(column_model, rows);
    }

    let mut reader = csv::ReaderBuilder::new()
        .delimiter(options.delimiter)
        .buffer_capacity(text.len().clamp(CSV_READ_BUF_MIN, CSV_READ_BUF_MAX))
        // Headers are handled manually below so we can validate them
        // (empty names, duplicates) and generate names in no-header mode.
        .has_headers(false)
        // Allow records of varying length; ragged rows are normalized
        // below according to the documented policy.
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut record = csv::StringRecord::new();
    let mut record_index = 0usize;

    if has_header {
        let mut column_model: Option<ColumnModel> = None;
        while reader
            .read_record(&mut record)
            .map_err(|e| RefineError::CsvParse(format!("CSV parse error: {e}")))?
        {
            if let Some(cb) = progress.as_deref_mut() {
                // The record carries its own start position (the reader
                // itself is mutably borrowed during parsing).
                let done = record.position().map(|p| p.byte()).unwrap_or(0);
                cb(Progress::new(done, total_bytes));
            }
            // Master's ignoreLines: skipped records are never inspected.
            if record_index < options.skip_data_rows {
                record_index += 1;
                continue;
            }
            if record.len() > MAX_COLUMNS {
                return Err(limit_exceeded("column", MAX_COLUMNS, record.len()));
            }
            // Indices below count records AFTER the skipped ones.
            let effective_index = record_index - options.skip_data_rows;
            let is_header = match header_index {
                Some(h) => effective_index == h,
                None => options.has_header && effective_index == 0,
            };
            let before_header = match header_index {
                Some(h) => effective_index < h,
                None => false,
            };
            if before_header {
                // Pre-header (metadata) rows are skipped entirely.
                record_index += 1;
                continue;
            }
            if is_header {
                let names: Vec<String> = record.iter().map(str::to_owned).collect();
                if names.iter().any(|n| n.is_empty()) {
                    return Err(RefineError::EmptyHeader);
                }
                // Validates uniqueness of names and the non-empty column list.
                let cm = ColumnModel::new(names)?;
                column_model = Some(cm);
                record_index += 1;
                break;
            }
            record_index += 1;
        }
        let Some(column_model) = column_model else {
            if let Some(h) = header_index {
                let remaining = record_index.saturating_sub(options.skip_data_rows);
                if remaining <= h {
                    return Err(RefineError::CsvParse(format!(
                        "CSV parse error: header row {} not found: input has {remaining} records after skipping {}",
                        h + 1,
                        options.skip_data_rows
                    )));
                }
            }
            // No records at all: ColumnModel::new rejects the empty
            // name list with EmptyColumnModel.
            return Err(RefineError::EmptyColumnModel);
        };
        let width = column_model.len();
        let data_start = reader.position().byte().min(text.len() as u64) as usize;
        if can_fast_scan {
            let fallback_at = if let Some(cb) = progress.as_deref_mut() {
                csv_read_rows_fast::<true>(
                    text,
                    data_start,
                    &mut rows,
                    width,
                    options,
                    Some(cb),
                )?
            } else {
                csv_read_rows_fast::<false>(text, data_start, &mut rows, width, options, None)?
            };
            if let Some(offset) = fallback_at {
                let mut fb_reader = csv::ReaderBuilder::new()
                    .delimiter(options.delimiter)
                    .buffer_capacity(
                        (text.len() - offset).clamp(CSV_READ_BUF_MIN, CSV_READ_BUF_MAX),
                    )
                    .has_headers(false)
                    .flexible(true)
                    .from_reader(&text.as_bytes()[offset..]);
                if let Some(cb) = progress {
                    csv_read_rows::<true>(
                        &mut fb_reader,
                        &mut record,
                        &mut rows,
                        width,
                        options,
                        text.len(),
                        offset as u64,
                        Some(cb),
                    )?;
                } else {
                    csv_read_rows::<false>(
                        &mut fb_reader,
                        &mut record,
                        &mut rows,
                        width,
                        options,
                        text.len(),
                        offset as u64,
                        None,
                    )?;
                }
            }
        } else if let Some(cb) = progress {
            csv_read_rows::<true>(
                &mut reader,
                &mut record,
                &mut rows,
                width,
                options,
                text.len(),
                0,
                Some(cb),
            )?;
        } else {
            csv_read_rows::<false>(
                &mut reader,
                &mut record,
                &mut rows,
                width,
                options,
                text.len(),
                0,
                None,
            )?;
        }
        Grid::with_rows(column_model, rows)
    } else {
        let mut skipped_all = true;
        if options.skip_data_rows > 0 {
            while record_index < options.skip_data_rows {
                if !reader
                    .read_record(&mut record)
                    .map_err(|e| RefineError::CsvParse(format!("CSV parse error: {e}")))?
                {
                    skipped_all = false;
                    break;
                }
                if let Some(cb) = progress.as_deref_mut() {
                    let done = record.position().map(|p| p.byte()).unwrap_or(0);
                    cb(Progress::new(done, total_bytes));
                }
                record_index += 1;
            }
        }
        let max_width = if !skipped_all {
            0
        } else if let Some(cb) = progress {
            csv_read_no_hdr::<true>(
                &mut reader,
                &mut record,
                &mut rows,
                options,
                text.len(),
                Some(cb),
            )?
        } else {
            csv_read_no_hdr::<false>(
                &mut reader,
                &mut record,
                &mut rows,
                options,
                text.len(),
                None,
            )?
        };
        let names = (1..=max_width).map(|i| format!("Column {i}")).collect();
        let column_model = ColumnModel::new(names)?;
        // Pad short rows with null cells to the maximum column count.
        for row in &mut rows {
            if row.len() < max_width {
                row.cells_vec_mut().resize_with(max_width, Cell::null);
            }
        }
        Grid::with_rows(column_model, rows)
    }
}

/// Effective data-row cap from `max_rows`, [`MAX_IMPORT_ROWS`], and
/// [`MAX_TOTAL_CELLS`] for a grid of column `width`.
#[inline]
fn csv_row_cap(width: usize, max_rows: Option<usize>) -> usize {
    let max_by_cells = (MAX_TOTAL_CELLS / width.max(1) as u64).min(usize::MAX as u64) as usize;
    max_rows
        .unwrap_or(MAX_IMPORT_ROWS)
        .min(MAX_IMPORT_ROWS)
        .min(max_by_cells)
}

/// Resolves a hit on `csv_row_cap` to either a soft `max_rows` stop
/// (`Ok(())`) or the matching budget error.
#[cold]
fn csv_cap_err(data_rows: usize, width: usize, max_rows: Option<usize>) -> Result<(), RefineError> {
    if let Some(max) = max_rows {
        if data_rows >= max {
            return Ok(());
        }
    }
    if data_rows >= MAX_IMPORT_ROWS {
        return Err(limit_exceeded("row", MAX_IMPORT_ROWS, data_rows + 1));
    }
    let next_cells = (data_rows + 1) as u64 * width as u64;
    Err(RefineError::CsvParse(format!(
        "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {next_cells} cells)"
    )))
}

/// Builds a 256-byte lookup table flagging CSV sentinel bytes:
/// `0` = normal, `1` = `delim`, `2` = `\n`, `3` = `\r`, `4` = `"`.
#[inline]
fn csv_special_lut(delim: u8) -> [u8; 256] {
    let mut lut = [0u8; 256];
    lut[delim as usize] = 1;
    lut[b'\n' as usize] = 2;
    lut[b'\r' as usize] = 3;
    lut[b'"' as usize] = 4;
    lut
}

/// Scans forward from `pos` using the sentinel LUT, returning `(index, kind)`
/// of the first special byte (or `(bytes.len(), 0)`). Returning `kind` avoids
/// a second bounds check and LUT lookup per field.
#[inline]
fn csv_find_special(bytes: &[u8], mut pos: usize, lut: &[u8; 256]) -> (usize, u8) {
    let len = bytes.len();
    while pos < len {
        let kind = lut[bytes[pos] as usize];
        if kind != 0 {
            return (pos, kind);
        }
        pos += 1;
    }
    (len, 0)
}

/// Fast unquoted header-line parser, avoiding `csv::Reader` construction
/// (64 KiB buffer alloc/copy and `StringRecord`) for plain CSV/TSV inputs.
/// Returns `Ok(Some((column_model, header_start, data_start)))`, `Ok(None)`
/// to fall back to `csv::Reader` (quotes or lone `\r`), or an error for
/// empty/duplicate/oversized headers or empty input.
fn parse_csv_header_fast(
    text: &str,
    delim: u8,
) -> Result<Option<(ColumnModel, usize, usize)>, RefineError> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let lut = csv_special_lut(delim);
    let mut pos = 0usize;

    // Skip leading empty lines (matches csv::Reader).
    while pos < len {
        let b = bytes[pos];
        if b == b'\n' {
            pos += 1;
        } else if b == b'\r' {
            if pos + 1 < len && bytes[pos + 1] == b'\n' {
                pos += 2;
            } else {
                return Ok(None);
            }
        } else {
            break;
        }
    }
    if pos >= len {
        return Err(RefineError::EmptyColumnModel);
    }

    let header_start = pos;
    let mut names: Vec<String> = Vec::new();
    let mut field_start = pos;
    let data_start;
    loop {
        let (hit, kind) = csv_find_special(bytes, pos, &lut);
        pos = hit;
        if kind == 4 || (kind == 3 && !(pos + 1 < len && bytes[pos + 1] == b'\n')) {
            // Quote character or lone '\r' in header: delegate to csv::Reader.
            return Ok(None);
        }
        if field_start == pos {
            return Err(RefineError::EmptyHeader);
        }
        if names.len() >= MAX_COLUMNS {
            return Err(limit_exceeded("column", MAX_COLUMNS, names.len() + 1));
        }
        names.push(text[field_start..pos].to_owned());
        match kind {
            1 => {
                pos += 1;
                field_start = pos;
            }
            2 => {
                data_start = pos + 1;
                break;
            }
            3 => {
                data_start = pos + 2;
                break;
            }
            _ => {
                data_start = len;
                break;
            }
        }
    }

    let cm = ColumnModel::new(names)?;
    Ok(Some((cm, header_start, data_start)))
}

/// Converts a raw CSV field slice to a [`Cell`] without constructing a `&str`
/// for empty fields or short integer/decimal literals.
#[inline]
fn field_bytes_to_cell(
    text: &str,
    bytes: &[u8],
    field_start: usize,
    field_end: usize,
    infer_numbers: bool,
) -> Cell {
    if field_start == field_end {
        return Cell::null();
    }
    if infer_numbers {
        let first = bytes[field_start];
        if first.wrapping_sub(b'0') <= 9 || matches!(first, b'-' | b'+' | b'.') {
            let field_bytes = &bytes[field_start..field_end];
            match parse_short_num(field_bytes) {
                ShortNum::Num(num) => return Cell::new(CellValue::Number(num)),
                ShortNum::NotNum => {}
                ShortNum::Fallback => {
                    if could_be_finite_f64(field_bytes) {
                        let s = &text[field_start..field_end];
                        if let Ok(n) = s.parse::<f64>() {
                            if n.is_finite() {
                                return Cell::new(CellValue::Number(n));
                            }
                        }
                        return Cell::new(CellValue::String(s.to_owned()));
                    }
                }
            }
        }
    }
    Cell::new(CellValue::String(text[field_start..field_end].to_owned()))
}

/// Fast single-pass CSV data loop for unquoted lines, bypassing `csv::Reader`'s
/// buffered copy, state machine, scratch `StringRecord`, and redundant UTF-8
/// validation (since `text` is already valid UTF-8 and all sentinel bytes are
/// ASCII). Returns `Ok(Some(offset))` at the start of the first line that
/// contains `"`, a lone `\r`, or more than `width` fields so the caller can
/// resume seamlessly with `csv::Reader`.
fn csv_read_rows_fast<const WITH_PROG: bool>(
    text: &str,
    start: usize,
    rows: &mut Vec<Row>,
    width: usize,
    options: &CsvOptions,
    mut progress: ProgressCallback<'_>,
) -> Result<Option<usize>, RefineError> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let lut = csv_special_lut(options.delimiter);
    let infer_numbers = options.infer_numbers;
    let max_rows = options.max_rows;
    let row_cap = csv_row_cap(width, max_rows);
    let total_bytes = len as u64;
    let mut pos = start;

    while pos < len {
        // Skip empty lines (matches csv::Reader).
        let b0 = bytes[pos];
        if b0 == b'\n' {
            pos += 1;
            continue;
        }
        if b0 == b'\r' {
            if pos + 1 < len && bytes[pos + 1] == b'\n' {
                pos += 2;
                continue;
            }
            // Lone '\r': delegate to csv::Reader for exact terminator rules.
            return Ok(Some(pos));
        }

        let line_start = pos;
        let data_rows = rows.len();
        if data_rows >= row_cap {
            if WITH_PROG {
                if let Some(cb) = progress.as_deref_mut() {
                    cb(Progress::new(line_start as u64, total_bytes));
                }
            }
            csv_cap_err(data_rows, width, max_rows)?;
            return Ok(None);
        }

        let mut cells = Vec::with_capacity(width);
        let mut field_start = pos;
        let mut field_idx = 0usize;
        let mut fell_back = false;

        loop {
            let (hit, kind) = csv_find_special(bytes, pos, &lut);
            pos = hit;
            if kind == 4 || (kind == 3 && !(pos + 1 < len && bytes[pos + 1] == b'\n')) || field_idx >= width {
                fell_back = true;
                break;
            }
            cells.push(field_bytes_to_cell(
                text,
                bytes,
                field_start,
                pos,
                infer_numbers,
            ));
            field_idx += 1;
            match kind {
                1 => {
                    pos += 1;
                    field_start = pos;
                }
                2 => {
                    pos += 1;
                    break;
                }
                3 => {
                    pos += 2;
                    break;
                }
                _ => break,
            }
        }

        if fell_back {
            return Ok(Some(line_start));
        }
        if WITH_PROG {
            if let Some(cb) = progress.as_deref_mut() {
                cb(Progress::new(line_start as u64, total_bytes));
            }
        }
        if field_idx < width {
            cells.resize_with(width, Cell::null);
        }
        if data_rows == 0 {
            let est_bytes_per_row = (pos - line_start).max(width.saturating_mul(2)).max(16);
            let remaining = len.saturating_sub(pos);
            rows.reserve((remaining / est_bytes_per_row).min(row_cap));
        }
        rows.push(Row::new(cells));
    }

    Ok(None)
}

/// Header-mode CSV data loop specialized on `WITH_PROG` so the common
/// `progress.is_none()` path compiles out callback checks and
/// `record.position()`.
#[allow(clippy::too_many_arguments)]
fn csv_read_rows<const WITH_PROG: bool>(
    reader: &mut csv::Reader<&[u8]>,
    record: &mut csv::StringRecord,
    rows: &mut Vec<Row>,
    width: usize,
    options: &CsvOptions,
    text_len: usize,
    base_offset: u64,
    mut progress: ProgressCallback<'_>,
) -> Result<(), RefineError> {
    let infer_numbers = options.infer_numbers;
    let max_rows = options.max_rows;
    let row_cap = csv_row_cap(width, max_rows);
    let total_bytes = text_len as u64;
    while reader
        .read_record(record)
        .map_err(|e| RefineError::CsvParse(format!("CSV parse error: {e}")))?
    {
        if WITH_PROG {
            if let Some(cb) = progress.as_deref_mut() {
                let done = base_offset
                    .saturating_add(record.position().map(|p| p.byte()).unwrap_or(0));
                cb(Progress::new(done, total_bytes));
            }
        }
        let data_rows = rows.len();
        if data_rows >= row_cap {
            return csv_cap_err(data_rows, width, max_rows);
        }
        if record.len() > width {
            return Err(RefineError::RowWidthMismatch {
                row: data_rows,
                expected: width,
                actual: record.len(),
            });
        }
        if data_rows == 0 {
            rows.reserve(estimate_csv_row_capacity(
                text_len.saturating_sub(base_offset as usize),
                record,
                width,
                max_rows,
            ));
        }
        rows.push(record_to_row(record, width, infer_numbers));
    }
    Ok(())
}

/// No-header CSV data loop specialized on `WITH_PROG` so the common
/// `progress.is_none()` path compiles out callback checks and
/// `record.position()`.
fn csv_read_no_hdr<const WITH_PROG: bool>(
    reader: &mut csv::Reader<&[u8]>,
    record: &mut csv::StringRecord,
    rows: &mut Vec<Row>,
    options: &CsvOptions,
    text_len: usize,
    mut progress: ProgressCallback<'_>,
) -> Result<usize, RefineError> {
    let infer_numbers = options.infer_numbers;
    let max_rows = options.max_rows;
    let total_bytes = text_len as u64;
    let mut max_width = 0usize;
    let mut row_cap = max_rows.unwrap_or(MAX_IMPORT_ROWS).min(MAX_IMPORT_ROWS);
    while reader
        .read_record(record)
        .map_err(|e| RefineError::CsvParse(format!("CSV parse error: {e}")))?
    {
        if WITH_PROG {
            if let Some(cb) = progress.as_deref_mut() {
                let done = record.position().map(|p| p.byte()).unwrap_or(0);
                cb(Progress::new(done, total_bytes));
            }
        }
        let rec_len = record.len();
        if rec_len > MAX_COLUMNS {
            return Err(limit_exceeded("column", MAX_COLUMNS, rec_len));
        }
        let data_rows = rows.len();
        if data_rows >= row_cap {
            csv_cap_err(data_rows, max_width.max(rec_len), max_rows)?;
            break;
        }
        if rec_len > max_width {
            max_width = rec_len;
            row_cap = csv_row_cap(max_width, max_rows);
            if data_rows >= row_cap {
                csv_cap_err(data_rows, max_width, max_rows)?;
                break;
            }
        }
        if data_rows == 0 {
            rows.reserve(estimate_csv_row_capacity(
                text_len,
                record,
                max_width,
                max_rows,
            ));
        }
        rows.push(record_to_row(record, rec_len, infer_numbers));
    }
    Ok(max_width)
}

/// Conservatively estimates initial `Vec<Row>` capacity from the input
/// byte length and the first data record, clamped against import budgets
/// and `max_rows`.
fn estimate_csv_row_capacity(
    text_len: usize,
    first_record: &csv::StringRecord,
    width: usize,
    max_rows: Option<usize>,
) -> usize {
    let est_bytes_per_row = first_record
        .as_slice()
        .len()
        .saturating_add(width)
        .max(width.saturating_mul(2))
        .max(16);
    let cap = csv_row_cap(width, max_rows);
    let remaining_bytes = first_record
        .position()
        .map(|p| text_len.saturating_sub(p.byte().min(usize::MAX as u64) as usize))
        .unwrap_or(text_len);
    (remaining_bytes / est_bytes_per_row).min(cap)
}

/// Converts a single CSV record directly into a [`Row`] with one
/// `Vec<Cell>` allocation of capacity `width`, padding short rows with
/// null cells.
#[inline]
fn record_to_row(record: &csv::StringRecord, width: usize, infer_numbers: bool) -> Row {
    if record.len() == width {
        let cells: Vec<Cell> = record
            .iter()
            .map(|field| Cell::new(field_to_value(field, infer_numbers)))
            .collect();
        return Row::new(cells);
    }
    let mut cells = Vec::with_capacity(width);
    cells.extend(
        record
            .iter()
            .map(|field| Cell::new(field_to_value(field, infer_numbers))),
    );
    cells.resize_with(width, Cell::null);
    Row::new(cells)
}

/// Decodes raw import bytes to text according to `encoding` (#6597).
///
/// Resolution order: a Unicode BOM wins over everything — UTF-8,
/// UTF-16LE or UTF-16BE, sniffed with encoding_rs's `for_bom` — then
/// an explicit [`EncodingOption`] choice, then chardetng's
/// statistical detection ([`EncodingOption::Auto`]).
///
/// Malformed byte sequences are replaced with U+FFFD (lossy),
/// mirroring the JVM `CharsetDecoder`'s default REPLACE action — the
/// behavior OpenRefine's `InputStreamReader`-based import has.
///
/// Confidence limits of the Auto path (heuristic detector, documented
/// on [`EncodingOption::Auto`]): short inputs are unreliable, UTF-16
/// without a BOM is not auto-detected, and ISO-8859-1 vs windows-1252
/// is ambiguous. Detection composes with the existing BOM handling:
/// the BOM is consumed here, so the decoded text never carries a
/// leading U+FEFF for [`import_csv`]'s own BOM strip to see.
///
/// Errors are [`RefineError::CsvParse`] with an
/// `import encoding error:` prefix (unknown/unsupported label).
pub fn decode_import_bytes(
    data: &[u8],
    encoding: &EncodingOption,
) -> Result<String, RefineError> {
    dec_imp_bytes(data, encoding).map(std::borrow::Cow::into_owned)
}

/// Zero-copy internal decoder returning [`std::borrow::Cow::Borrowed`] when
/// `data` is already valid UTF-8 (or pure ASCII under `Auto` / single-byte
/// decoders), avoiding full-input `String` copies in the byte importers.
fn dec_imp_bytes<'a>(
    data: &'a [u8],
    enc_opt: &EncodingOption,
) -> Result<std::borrow::Cow<'a, str>, RefineError> {
    // BOM wins over sniffing and over explicit labels.
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(data) {
        let (txt, _had_err) = enc.decode_without_bom_handling(&data[bom_len..]);
        return Ok(txt);
    }
    match enc_opt {
        EncodingOption::Utf8 => Ok(String::from_utf8_lossy(data)),
        EncodingOption::Label(lbl) => {
            // for_label_no_replacement: labels encoding_rs maps to its
            // REPLACEMENT encoding (e.g. "replacement", "iso-2022-cn")
            // are refused rather than decoded to error characters.
            let enc = encoding_rs::Encoding::for_label_no_replacement(lbl.as_bytes())
                .ok_or_else(|| {
                    RefineError::CsvParse(format!(
                        "import encoding error: unknown or unsupported encoding label {lbl:?}"
                    ))
                })?;
            let (txt, _had_err) = enc.decode_without_bom_handling(data);
            Ok(txt)
        }
        EncodingOption::Auto => {
            // Pure ASCII has no BOM (checked above) and decodes identically
            // under every encoding chardetng can return (ISO-2022-JP is
            // denied in `sniff_encoding`), so borrow directly and skip the
            // full-buffer statistical scan.
            if data.is_ascii() {
                if let Ok(txt) = std::str::from_utf8(data) {
                    return Ok(std::borrow::Cow::Borrowed(txt));
                }
            }
            // (A BOM was already handled above, so this is pure
            // statistical detection — see `sniff_encoding`.)
            let enc = sniff_encoding(data);
            let (txt, _had_err) = enc.decode_without_bom_handling(data);
            Ok(txt)
        }
    }
}

/// Statistical encoding detection (chardetng), one-shot over the whole
/// buffer. Shared by [`decode_import_bytes`]'s Auto path and
/// [`detect_encoding`], so the UI always displays the charset the Auto
/// decode actually uses. UTF-8 guesses are allowed (the browser
/// rationale for denying them — script-executing Web content — does
/// not apply to a local data tool); ISO-2022-JP guesses are denied
/// (stateful escape encoding, rare in data files).
fn sniff_encoding(data: &[u8]) -> &'static encoding_rs::Encoding {
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(data, true);
    detector.guess(None, chardetng::Utf8Detection::Allow)
}

/// Returns the name of the encoding [`decode_import_bytes`] would use
/// for `data` under [`EncodingOption::Auto`]: a Unicode BOM wins, then
/// chardetng's statistical guess. The name is an encoding_rs (WHATWG)
/// name — `"UTF-8"`, `"UTF-16LE"`, `"windows-1252"`, `"Shift_JIS"`,
/// … — suitable for display in the UI encoding selector (#6597).
/// Like the Auto decode itself this is heuristic: short inputs are
/// unreliable (see [`EncodingOption::Auto`]).
pub fn detect_encoding(data: &[u8]) -> &'static str {
    if let Some((enc, _bom_len)) = encoding_rs::Encoding::for_bom(data) {
        return enc.name();
    }
    if data.is_ascii() {
        return encoding_rs::UTF_8.name();
    }
    sniff_encoding(data).name()
}

/// Imports CSV/TSV from raw bytes (#6597): decodes with
/// `options.encoding` (see [`decode_import_bytes`]) and parses with
/// [`import_csv`]. This is the encoding-aware entry point;
/// [`import_csv`] itself keeps taking pre-decoded text and is
/// unchanged. The raw input is checked against [`MAX_IMPORT_BYTES`]
/// before decoding (the decoded text is checked again by
/// [`import_csv`]).
pub fn import_csv_bytes(data: &[u8], options: &CsvOptions) -> Result<Grid, RefineError> {
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    let txt = dec_imp_bytes(data, &options.encoding)?;
    import_csv(&txt, options)
}

/// Like [`import_csv_bytes`], with the #4236 per-record progress
/// callback threaded through to [`import_csv_with_progress`]: decodes
/// with `options.encoding` and parses with progress reporting, so the
/// app can use the nominal bytes entry point on the picked-file path
/// without silently dropping progress (the reason the encoding
/// selector routed through decode-then-`import_csv_with_progress`
/// instead — this function is that route, named).
pub fn import_csv_bytes_with_progress(
    data: &[u8],
    options: &CsvOptions,
    progress: ProgressCallback<'_>,
) -> Result<Grid, RefineError> {
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    let txt = dec_imp_bytes(data, &options.encoding)?;
    import_csv_with_progress(&txt, options, progress)
}

/// Fast byte-level superset check for strings that Rust's
/// `str::parse::<f64>()` can parse into a finite `f64`.
///
/// Rejects text cells (e.g. `"Alice"`, `"New York"`), `NaN`/`inf`,
/// whitespace-padded numbers, ISO dates (`"2024-01-15"`), and phone
/// numbers without entering `dec2flt`, while preserving exact parsing
/// semantics for every valid finite float literal.
#[inline]
fn could_be_finite_f64(bytes: &[u8]) -> bool {
    let Some((&first, rest)) = bytes.split_first() else {
        return false;
    };
    if !first.is_ascii_digit() && !matches!(first, b'-' | b'+' | b'.') {
        return false;
    }
    let Some(&last) = bytes.last() else {
        return false;
    };
    if !last.is_ascii_digit() && last != b'.' {
        return false;
    }
    if rest.is_empty() {
        return first.is_ascii_digit();
    }
    let mut prev = first;
    for &b in rest {
        if b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E') {
            prev = b;
            continue;
        }
        if (b == b'-' || b == b'+') && (prev == b'e' || prev == b'E') {
            prev = b;
            continue;
        }
        return false;
    }
    true
}

enum ShortNum {
    Num(f64),
    NotNum,
    Fallback,
}

/// Zero-alloc fast parser for short pure-ASCII integers (up to 15 digits)
/// and simple decimals (up to 15 total digits, one `.` with at least one
/// digit on each side), optional leading `-`, and no leading zero unless
/// `"0"` or `"0."`.
///
/// Every integer `< 10^15` and every power `10^0..=10^14` is exact in
/// IEEE-754 `f64`, so both integer casts and `(acc as f64) / POW10[frac_len]`
/// match `str::parse::<f64>()` bit-for-bit (Clinger 1990), including signed
/// zero (`"-0"`, `"-0.0"` -> `-0.0`). Anything else returns `ShortNum::Fallback`
/// to fall back to `could_be_finite_f64` + `str::parse::<f64>()`, or
/// `ShortNum::NotNum` when a non-numeric byte appears before any exponent.
#[inline]
fn parse_short_num(bytes: &[u8]) -> ShortNum {
    let Some((&first, rest)) = bytes.split_first() else {
        return ShortNum::NotNum;
    };
    let (neg, digits) = if first == b'-' {
        (true, rest)
    } else {
        (false, bytes)
    };
    let len = digits.len();
    // Up to 15 digits plus at most one '.' (16 bytes max); even 16 digits
    // fit in u64 without overflow and are rejected when dot_pos is None.
    if len == 0 {
        return ShortNum::NotNum;
    }
    if len > 16 {
        return ShortNum::Fallback;
    }
    let d0 = digits[0].wrapping_sub(b'0');
    if d0 > 9 {
        return ShortNum::Fallback;
    }
    let mut acc = u64::from(d0);
    let mut dot_pos: Option<usize> = None;
    for (i, &b) in digits[1..].iter().enumerate() {
        if b == b'.' {
            if dot_pos.is_some() || (i > 0 && d0 == 0) {
                return ShortNum::Fallback;
            }
            dot_pos = Some(i + 1);
            continue;
        }
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            // No 'e'/'E' has been seen yet, so anything other than 'e'/'E'
            // (e.g. '-', '/', ':', ' ' in ISO dates or codes) cannot parse as f64.
            return if matches!(b, b'e' | b'E') {
                ShortNum::Fallback
            } else {
                ShortNum::NotNum
            };
        }
        acc = acc * 10 + u64::from(d);
    }
    let num = match dot_pos {
        None => {
            if len > 15 || (len > 1 && d0 == 0) {
                return ShortNum::Fallback;
            }
            acc as f64
        }
        Some(pos) => {
            let frac_len = len - pos - 1;
            if frac_len == 0 {
                return ShortNum::Fallback;
            }
            const POW10: [f64; 15] = [
                1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14,
            ];
            (acc as f64) / POW10[frac_len]
        }
    };
    ShortNum::Num(if neg { -num } else { num })
}

/// Converts one raw field to a cell value: empty fields become `null`;
/// with inference enabled, finite-`f64`-parseable fields become numbers;
/// everything else stays a string.
#[inline]
fn field_to_value(field: &str, infer_numbers: bool) -> CellValue {
    if field.is_empty() {
        return CellValue::Null;
    }
    if infer_numbers {
        let bytes = field.as_bytes();
        let first = bytes[0];
        if first.wrapping_sub(b'0') <= 9 || matches!(first, b'-' | b'+' | b'.') {
            match parse_short_num(bytes) {
                ShortNum::Num(num) => return CellValue::Number(num),
                ShortNum::NotNum => {}
                ShortNum::Fallback => {
                    if could_be_finite_f64(bytes) {
                        if let Ok(n) = field.parse::<f64>() {
                            if n.is_finite() {
                                return CellValue::Number(n);
                            }
                        }
                    }
                }
            }
        }
    }
    CellValue::String(field.to_owned())
}

// ----- JSON importer --------------------------------------------------------

/// Options controlling how [`import_json`] interprets the input text.
/// See the module docs for the flattening rules and deviations from
/// OpenRefine's UI-driven `JsonImporter`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonOptions {
    /// Maximum object nesting depth below the row root that flattens
    /// into `/`-joined path columns; deeper objects render as compact
    /// JSON text. Default 8. (Nesting is additionally bounded by
    /// serde_json's parse-time depth cap of 128.)
    pub max_depth: usize,
    /// Path of object keys to the value whose elements become rows
    /// (OpenRefine's recordPath concept). Default: empty — the root
    /// value itself supplies the rows.
    pub record_path: Vec<String>,
    /// Optional soft limit on the number of rows imported.
    pub max_rows: Option<usize>,
    /// Trim leading/trailing whitespace from string cells.
    pub trim_strings: bool,
}

impl Default for JsonOptions {
    fn default() -> Self {
        Self {
            max_depth: 8,
            record_path: Vec::new(),
            max_rows: None,
            trim_strings: false,
        }
    }
}

/// Parses JSON `text` into a [`Grid`] according to `options`.
///
/// The returned grid is in [`crate::grid::GridMode::Rows`] mode with
/// the key column defaulting to the first column. Parse failures and
/// budget violations are reported as [`RefineError::CsvParse`] (see
/// the module docs for the error-mapping reuse).
pub fn import_json(text: &str, options: &JsonOptions) -> Result<Grid, RefineError> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if text.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, text.len()));
    }
    // serde_json rejects malformed JSON and caps nesting depth (128),
    // bounding hostile deep-nesting input at parse time.
    let root: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| RefineError::CsvParse(format!("JSON parse error: {e}")))?;

    // Resolve the record path to the value whose elements become rows.
    let mut record_value = &root;
    for segment in &options.record_path {
        record_value = match record_value {
            serde_json::Value::Object(obj) => obj.get(segment).ok_or_else(|| {
                RefineError::CsvParse(format!("JSON record path segment {segment:?} not found"))
            })?,
            _ => {
                return Err(RefineError::CsvParse(format!(
                    "JSON record path segment {segment:?} does not name an object field"
                )))
            }
        };
    }

    // Array elements become rows; any other value becomes a single row.
    let row_values: Vec<&serde_json::Value> = match record_value {
        serde_json::Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };

    let mut rows: Vec<Vec<(String, CellValue)>> = Vec::new();
    for value in row_values {
        if let Some(max) = options.max_rows {
            if rows.len() >= max {
                break;
            }
        }
        if rows.len() >= MAX_IMPORT_ROWS {
            return Err(limit_exceeded("row", MAX_IMPORT_ROWS, rows.len() + 1));
        }
        let mut cells: Vec<(String, CellValue)> = Vec::new();
        flatten_json_row(value, options, &mut cells);
        rows.push(cells);
    }
    build_grid_from_flattened(rows)
}

/// Flattens one JSON row value into (column path, cell) pairs.
fn flatten_json_row(
    value: &serde_json::Value,
    options: &JsonOptions,
    cells: &mut Vec<(String, CellValue)>,
) {
    match value {
        serde_json::Value::Object(obj) => {
            for (key, field) in obj {
                flatten_json_field(key, field, 1, options, cells);
            }
        }
        // Scalar row (root scalar, or an array of scalars/arrays):
        // the anonymous column, mirroring OpenRefine's ANONYMOUS ("_")
        // field name. Arrays render as JSON text.
        other => cells.push(("_".to_string(), json_scalar_to_cell(other, options))),
    }
}

/// Flattens one object field at `path` (already joined), recursing
/// into nested objects while `depth < max_depth`.
fn flatten_json_field(
    path: &str,
    value: &serde_json::Value,
    depth: usize,
    options: &JsonOptions,
    cells: &mut Vec<(String, CellValue)>,
) {
    match value {
        serde_json::Value::Object(obj) if depth < options.max_depth => {
            for (key, field) in obj {
                let child_path = format!("{path}/{key}");
                flatten_json_field(&child_path, field, depth + 1, options, cells);
            }
        }
        // Nested arrays always render as JSON text (deviation: OpenRefine
        // offers them as sub-record paths in the import dialog), as do
        // objects beyond max_depth.
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            cells.push((path.to_string(), CellValue::string(value.to_string())));
        }
        scalar => cells.push((path.to_string(), json_scalar_to_cell(scalar, options))),
    }
}

/// Maps a JSON value to its cell value for the anonymous column.
/// Objects and arrays (whole-row values, e.g. an array of arrays)
/// render as compact JSON text.
fn json_scalar_to_cell(value: &serde_json::Value, options: &JsonOptions) -> CellValue {
    match value {
        serde_json::Value::Null => CellValue::Null,
        serde_json::Value::Bool(b) => CellValue::Boolean(*b),
        serde_json::Value::Number(n) => n
            .as_f64()
            .map(CellValue::Number)
            .unwrap_or(CellValue::Null),
        serde_json::Value::String(s) => {
            let s = if options.trim_strings {
                s.trim()
            } else {
                s.as_str()
            };
            CellValue::string(s)
        }
        other => CellValue::string(other.to_string()),
    }
}

// ----- XML importer ---------------------------------------------------------

/// Options controlling how [`import_xml`] interprets the input text.
/// See the module docs for the flattening rules and deviations from
/// OpenRefine's UI-driven `XmlImporter`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlOptions {
    /// Tag name whose elements become rows (any depth, document
    /// order, non-overlapping), or a '/'-joined tag path from the
    /// root element (#2992: the first segment must name the root,
    /// each later segment names a child of the previous matches).
    /// Default `None`: a heuristic applies —
    /// if the root element has two or more element children that all
    /// share one tag name, those children are the rows; otherwise the
    /// root element is the single row.
    pub record_element: Option<String>,
    /// Optional soft limit on the number of rows imported.
    pub max_rows: Option<usize>,
    /// Trim leading/trailing whitespace from text cells.
    pub trim_strings: bool,
    /// Parse numeric-looking text into [`CellValue::Number`] (default
    /// `true`, same semantics as [`CsvOptions::infer_numbers`]).
    pub infer_numbers: bool,
}

impl Default for XmlOptions {
    fn default() -> Self {
        Self {
            record_element: None,
            max_rows: None,
            trim_strings: false,
            infer_numbers: true,
        }
    }
}

/// Parses XML `text` into a [`Grid`] according to `options`.
///
/// The returned grid is in [`crate::grid::GridMode::Rows`] mode with
/// the key column defaulting to the first column. Parse failures and
/// budget violations are reported as [`RefineError::CsvParse`]. DTDs
/// are rejected outright (roxmltree default, a billion-laughs guard)
/// and total nodes are bounded by [`MAX_TOTAL_CELLS`].
pub fn import_xml(text: &str, options: &XmlOptions) -> Result<Grid, RefineError> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if text.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, text.len()));
    }
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            // DTDs rejected outright; roxmltree additionally detects
            // entity-reference loops (billion laughs).
            allow_dtd: false,
            nodes_limit: MAX_TOTAL_CELLS as u32,
            entity_resolver: None,
        },
    )
    .map_err(|e| RefineError::CsvParse(format!("XML parse error: {e}")))?;

    let root = doc.root_element();
    let row_elements: Vec<roxmltree::Node<'_, '_>> = match &options.record_element {
        Some(spec) if spec.contains('/') => {
            // #2992: a '/'-joined tag path from the root element.
            collect_elements_by_path(root, spec)?
        }
        Some(name) => collect_elements_by_name(root, name),
        None => {
            let children: Vec<roxmltree::Node<'_, '_>> =
                root.children().filter(|n| n.is_element()).collect();
            let first_tag = children.first().map(|n| n.tag_name().name());
            let all_same_tag = first_tag.is_some()
                && children
                    .iter()
                    .all(|n| n.tag_name().name() == first_tag.unwrap());
            if children.len() >= 2 && all_same_tag {
                children
            } else {
                vec![root]
            }
        }
    };

    let mut rows: Vec<Vec<(String, CellValue)>> = Vec::new();
    for row_element in row_elements {
        if let Some(max) = options.max_rows {
            if rows.len() >= max {
                break;
            }
        }
        if rows.len() >= MAX_IMPORT_ROWS {
            return Err(limit_exceeded("row", MAX_IMPORT_ROWS, rows.len() + 1));
        }
        let mut cells: Vec<(String, CellValue)> = Vec::new();
        flatten_xml_row(&row_element, options, &mut cells);
        rows.push(cells);
    }
    build_grid_from_flattened(rows)
}

/// Collects non-overlapping descendant elements (including `root`
/// itself) whose tag name equals `name`, in document order. The walk
/// is iterative, so deep nesting cannot overflow the stack; matched
/// elements are not descended into (rows never nest).
fn collect_elements_by_name<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Vec<roxmltree::Node<'a, 'input>> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if !node.is_element() {
            continue;
        }
        if node.tag_name().name() == name {
            out.push(node);
            continue;
        }
        // Push children in reverse so they pop in document order.
        let children: Vec<roxmltree::Node<'a, 'input>> = node.children().collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    out
}

/// Collects the elements matching a '/'-joined tag path (#2992): the
/// first segment must name the root element itself, and each later
/// segment names a child of the previous matches. All matching
/// elements are returned in document order. Empty segments are
/// rejected.
fn collect_elements_by_path<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    path: &str,
) -> Result<Vec<roxmltree::Node<'a, 'input>>, RefineError> {
    let segments: Vec<&str> = path.split('/').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return Err(RefineError::CsvParse(format!(
            "XML parse error: invalid record path {path:?}: empty segment"
        )));
    }
    let mut current = vec![root];
    for (i, segment) in segments.iter().enumerate() {
        let mut next = Vec::new();
        for node in &current {
            if i == 0 {
                if node.tag_name().name() == *segment {
                    next.push(*node);
                }
            } else {
                for child in node
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == *segment)
                {
                    next.push(child);
                }
            }
        }
        current = next;
    }
    Ok(current)
}

/// Flattens one row element into (column path, cell) pairs with an
/// iterative preorder walk (explicit stack; children pushed in reverse
/// to preserve document order).
fn flatten_xml_row(
    row: &roxmltree::Node<'_, '_>,
    options: &XmlOptions,
    cells: &mut Vec<(String, CellValue)>,
) {
    let mut stack: Vec<(roxmltree::Node<'_, '_>, String)> = vec![(*row, String::new())];
    while let Some((node, path)) = stack.pop() {
        // Attributes become `@name` columns at this element's path.
        for attr in node.attributes() {
            let attr_path = if path.is_empty() {
                format!("@{}", attr.name())
            } else {
                format!("{path}/@{}", attr.name())
            };
            push_xml_cell(cells, attr_path, attr.value(), options);
        }
        // Direct text children (concatenated) become the cell at this
        // path — `_` for the row element's own text.
        let mut text = String::new();
        for child in node.children() {
            if child.is_text() {
                if let Some(t) = child.text() {
                    text.push_str(t);
                }
            }
        }
        if !text.is_empty() {
            let text_path = if path.is_empty() {
                "_".to_string()
            } else {
                path.clone()
            };
            push_xml_cell(cells, text_path, &text, options);
        }
        // Element children extend the path; pushed in reverse so they
        // are visited in document order.
        let children: Vec<roxmltree::Node<'_, '_>> =
            node.children().filter(|n| n.is_element()).collect();
        for child in children.into_iter().rev() {
            let child_path = if path.is_empty() {
                child.tag_name().name().to_string()
            } else {
                format!("{path}/{}", child.tag_name().name())
            };
            stack.push((child, child_path));
        }
    }
}

/// Pushes one XML text value as a cell, applying trimming and number
/// inference. Empty (post-trim) text contributes no cell — the column
/// may still exist from other rows, where this row pads to null.
fn push_xml_cell(
    cells: &mut Vec<(String, CellValue)>,
    path: String,
    raw: &str,
    options: &XmlOptions,
) {
    let trimmed = if options.trim_strings { raw.trim() } else { raw };
    if trimmed.is_empty() {
        return;
    }
    cells.push((path, field_to_value(trimmed, options.infer_numbers)));
}

// ----- shared grid construction ---------------------------------------------

/// Builds a [`Grid`] from flattened rows of (column path, cell) pairs
/// (the shared tail of the JSON and XML importers).
///
/// Columns are the union of all paths in first-seen order; repeated
/// paths within one row are disambiguated with an index suffix
/// (`path`, `path[2]`, ...; a literal path already ending in such a
/// suffix can still collide — pathological inputs only). Rows missing
/// a column pad to [`CellValue::Null`]. Enforces [`MAX_COLUMNS`] and [`MAX_TOTAL_CELLS`]
/// before any grid row is allocated; an empty column set is rejected
/// with [`RefineError::EmptyColumnModel`] (as empty CSV input is).
fn build_grid_from_flattened(
    rows: Vec<Vec<(String, CellValue)>>,
) -> Result<Grid, RefineError> {
    let mut names: Vec<String> = Vec::new();
    let mut column_index: HashMap<String, usize> = HashMap::new();
    let mut indexed_rows: Vec<Vec<(usize, CellValue)>> = Vec::with_capacity(rows.len());
    for row in &rows {
        // Occurrence count per path within this row, for the index
        // suffix that keeps duplicate paths distinct.
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut indexed: Vec<(usize, CellValue)> = Vec::with_capacity(row.len());
        for (path, value) in row {
            let count = seen.entry(path.as_str()).or_insert(0);
            *count += 1;
            let unique = if *count == 1 {
                path.clone()
            } else {
                format!("{path}[{}]", *count)
            };
            let idx = *column_index.entry(unique.clone()).or_insert_with(|| {
                names.push(unique.clone());
                names.len() - 1
            });
            if names.len() > MAX_COLUMNS {
                return Err(limit_exceeded("column", MAX_COLUMNS, names.len()));
            }
            indexed.push((idx, value.clone()));
        }
        indexed_rows.push(indexed);
    }
    if names.is_empty() {
        return Err(RefineError::EmptyColumnModel);
    }
    // Total-cell budget, checked before any grid row is built: each
    // row costs the full column count in cells, so many narrow rows
    // under a wide column set cannot amplify into quadratic padding.
    let total_cells = rows.len() as u64 * names.len() as u64;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {total_cells} cells)"
        )));
    }
    let column_model = ColumnModel::new(names)?;
    let width = column_model.len();
    let mut grid = Grid::new(column_model);
    for indexed in indexed_rows {
        let mut values = vec![CellValue::Null; width];
        for (idx, value) in indexed {
            values[idx] = value;
        }
        grid.push_row(Row::from_values(values))?;
    }
    Ok(grid)
}

// ----- fixed-width importer -------------------------------------------------

/// Options controlling how [`import_fixed_width`] splits lines into
/// cells. Mirrors OpenRefine's `FixedWidthImporter` (its
/// `getCells(line, widths)`), which lays columns end-to-end by width
/// from the start of each line; see the module docs for deviations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixedWidthOptions {
    /// Column widths in characters (Unicode scalar values), laid
    /// end-to-end from the start of each line. OpenRefine's UI produces
    /// these by guessing space runs or by user clicks; convert
    /// start-offset boundaries b0 < b1 < ... < bn to widths
    /// (b1-b0, b2-b1, ..., line_end-bn). Must be non-empty.
    pub column_widths: Vec<usize>,
    /// Trim leading/trailing whitespace from each cell.
    pub trim_strings: bool,
    /// Number of leading lines to skip unconditionally (header rows);
    /// counted over raw lines, before empty-line skipping.
    pub skip_lines: usize,
    /// Optional soft limit on the number of data rows imported.
    pub max_rows: Option<usize>,
    /// Parse numeric-looking cells into [`CellValue::Number`] (default
    /// `true`, as in CSV/XML; OpenRefine's fixed-width UI defaults
    /// `guessCellValueTypes` to false).
    pub infer_numbers: bool,
    /// Capture text past the last column's end in an extra trailing
    /// column (default `false`: residual text is ignored). OpenRefine
    /// always appends the residual as an extra cell; here it is opt-in
    /// so the column count stays predictable. When enabled, every row
    /// emits the overflow cell (null when there is no residual) so row
    /// width stays fixed.
    pub capture_overflow: bool,
}

impl Default for FixedWidthOptions {
    fn default() -> Self {
        Self {
            column_widths: Vec::new(),
            trim_strings: false,
            skip_lines: 0,
            max_rows: None,
            infer_numbers: true,
            capture_overflow: false,
        }
    }
}

/// Parses fixed-width `text` into a [`Grid`] according to `options`.
///
/// The returned grid is in [`crate::grid::GridMode::Rows`] mode with
/// generated column names (`Column 1`, ...). Errors are reported as
/// [`RefineError::CsvParse`] with a `Fixed-width parse error:` prefix
/// (see the module docs for the error-mapping reuse). Input is already
/// decoded (`&str`); no encoding handling is needed.
pub fn import_fixed_width(
    text: &str,
    options: &FixedWidthOptions,
) -> Result<Grid, RefineError> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if text.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, text.len()));
    }
    if options.column_widths.is_empty() {
        return Err(RefineError::CsvParse(
            "Fixed-width parse error: no column widths given".to_string(),
        ));
    }
    let width = options.column_widths.len() + usize::from(options.capture_overflow);
    if width > MAX_COLUMNS {
        return Err(limit_exceeded("column", MAX_COLUMNS, width));
    }
    let names: Vec<String> = (1..=width).map(|i| format!("Column {i}")).collect();
    let column_model = ColumnModel::new(names)?;

    let mut rows: Vec<Vec<CellValue>> = Vec::new();
    for (line_index, line) in text.lines().enumerate() {
        if line_index < options.skip_lines {
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if let Some(max) = options.max_rows {
            if rows.len() >= max {
                break;
            }
        }
        if rows.len() >= MAX_IMPORT_ROWS {
            return Err(limit_exceeded("row", MAX_IMPORT_ROWS, rows.len() + 1));
        }
        rows.push(fixed_width_cells(line, options));
    }
    // Total-cell budget, checked before any grid row is built.
    let total_cells = rows.len() as u64 * width as u64;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {total_cells} cells)"
        )));
    }
    let mut grid = Grid::new(column_model);
    for row in rows {
        grid.push_row(Row::from_values(row))?;
    }
    Ok(grid)
}

/// Splits one line into cells by column widths, mirroring
/// OpenRefine's `FixedWidthImporter.getCells`: columns are laid
/// end-to-end from cursor 0; a cursor past the line end yields null
/// cells (the cursor is not advanced, as in OpenRefine); column ends
/// clamp to the line end; zero-width columns yield null. With
/// `capture_overflow` the residual cell is always emitted (null when
/// there is no residual) so row width stays fixed.
fn fixed_width_cells(line: &str, options: &FixedWidthOptions) -> Vec<CellValue> {
    let chars: Vec<char> = line.chars().collect();
    let line_len = chars.len();
    let mut cells: Vec<CellValue> = Vec::with_capacity(options.column_widths.len() + 1);
    let mut cursor = 0usize;
    for &col_width in &options.column_widths {
        if cursor >= line_len {
            // Short line: missing trailing column. OpenRefine does not
            // advance the cursor here either.
            cells.push(CellValue::Null);
            continue;
        }
        let end = cursor.saturating_add(col_width).min(line_len);
        if end <= cursor {
            // Zero-width column.
            cells.push(CellValue::Null);
            continue;
        }
        let slice: String = chars[cursor..end].iter().collect();
        cursor = end;
        cells.push(fixed_width_value(&slice, options));
    }
    if options.capture_overflow {
        if cursor < line_len {
            let rest: String = chars[cursor..].iter().collect();
            cells.push(fixed_width_value(&rest, options));
        } else {
            cells.push(CellValue::Null);
        }
    }
    cells
}

/// One fixed-width cell: trimmed per options, then the shared
/// empty/number/string conversion.
fn fixed_width_value(raw: &str, options: &FixedWidthOptions) -> CellValue {
    let trimmed = if options.trim_strings {
        raw.trim()
    } else {
        raw
    };
    field_to_value(trimmed, options.infer_numbers)
}

// ----- plain-text importer ---------------------------------------------------

/// Imports plain text as a single-column grid: one row per non-empty
/// line in a `Column 1` column, each line converted with the shared
/// field conversion (number inference on, as in CSV). Blank lines are
/// skipped, as in the CSV importer. Budgets: [`MAX_IMPORT_BYTES`] on
/// the input and [`MAX_IMPORT_ROWS`] on lines (one cell per row, so
/// the row budget dominates [`MAX_TOTAL_CELLS`]).
pub fn import_text(text: &str) -> Result<Grid, RefineError> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, text.len()));
    }
    let column_model = ColumnModel::new(vec!["Column 1".to_string()])?;
    let mut grid = Grid::new(column_model);
    let mut rows = 0usize;
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if rows >= MAX_IMPORT_ROWS {
            return Err(limit_exceeded("row", MAX_IMPORT_ROWS, rows + 1));
        }
        rows += 1;
        grid.push_row(Row::from_values(vec![field_to_value(line, true)]))?;
    }
    Ok(grid)
}

// ----- MARC (via the marcrs crate) -------------------------------------------

/// The MARC serialization read by [`import_marc`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarcFormat {
    /// ISO 2709 binary interchange (`.mrc`) — streamed record by
    /// record, one error per damaged record.
    #[default]
    Iso2709,
    /// MARCXML (Library of Congress slim schema) — whole-document
    /// parse (the crate's reader is not streaming).
    MarcXml,
    /// MARC-in-JSON — whole-document parse.
    MarcJson,
}

/// The character encoding of ISO 2709 field data (maps to
/// `marcrs::Encoding`). MARC-8 is decoded to Unicode at read time by
/// the crate; every reader produces NFC-normalized values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarcEncoding {
    /// Follow Leader/09: `a` means UTF-8, anything else means MARC-8.
    #[default]
    Auto,
    /// Force MARC-8 decoding.
    Marc8,
    /// Force UTF-8.
    Utf8,
}

/// Options for [`import_marc`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarcOptions {
    /// The serialization of the input. Default: ISO 2709.
    pub format: MarcFormat,
    /// The character encoding of ISO 2709 input (the text formats are
    /// Unicode already and ignore this). Default: Auto.
    pub encoding: MarcEncoding,
    /// Separator joining the repeated values of one column (repeated
    /// subfields of one field, or repeated fields sharing a tag), in
    /// record order. Default `"; "`.
    pub join_separator: String,
    /// Optional soft limit on the number of records imported: parsing
    /// stops silently once reached (the [`MAX_IMPORT_ROWS`] hard
    /// budget still applies).
    pub max_rows: Option<usize>,
    /// Skip damaged records instead of failing on the first one (ISO
    /// 2709 only — the text formats parse whole documents and cannot
    /// skip). Default `false`, matching the fail-fast convention of
    /// the other importers.
    pub skip_damaged: bool,
}

impl Default for MarcOptions {
    fn default() -> Self {
        Self {
            format: MarcFormat::Iso2709,
            encoding: MarcEncoding::Auto,
            join_separator: "; ".to_string(),
            max_rows: None,
            skip_damaged: false,
        }
    }
}

/// Maximum JSON nesting depth accepted on the MARC-in-JSON import
/// path. marcrs's hand-rolled JSON reader (`json.rs`) recurses once
/// per nesting level — `value()` calls `object()`/`array()` which call
/// `value()` again — with no depth limit of its own, so a crafted
/// deeply-nested document would overflow the stack (a process abort,
/// not a catchable error) before any import budget applies. The
/// pre-scan in `marcjson_max_depth` rejects such documents loudly
/// instead. The cap mirrors serde_json's default recursion limit of
/// 128, which the rest of refiners-core's JSON parsing inherits; real
/// MARC-in-JSON nests about five levels (envelope, record, fields,
/// field object, subfields), so the cap is far above legitimate input.
pub const MAX_MARCJSON_DEPTH: usize = 128;

/// Iteratively computes the maximum JSON bracket nesting depth of
/// `text`, tracking string and escape state so brackets inside string
/// literals are not counted. Pure and allocation-free; used to bound
/// the recursion depth of marcrs's hand-rolled MARC-in-JSON reader
/// before calling it (see [`MAX_MARCJSON_DEPTH`]). Unbalanced closers
/// saturate at zero — malformed JSON still fails in the reader itself
/// with its own error; this scan only bounds depth.
fn marcjson_max_depth(text: &str) -> usize {
    let mut depth = 0usize;
    let mut max_depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for c in text.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' | '[' => {
                depth += 1;
                if depth > max_depth {
                    max_depth = depth;
                }
            }
            '}' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max_depth
}

/// Imports MARC records into a [`Grid`] (#794/#3006), one row per
/// record, using the `marcrs` crate (pure Rust, no dependencies,
/// MIT) for ISO 2709 / MARCXML / MARC-in-JSON reading and MARC-8
/// decoding.
///
/// Shape (confirmed design): one column per control-field tag
/// (`001`, `008`, … — tags ordering before `010`) and one column per
/// data-field tag-and-subfield pair (`245$a`, `650$a`, …), in
/// first-seen order across records; repeated values of one column
/// are joined with [`MarcOptions::join_separator`] in record order;
/// all cells are strings (no number/bool inference — bibliographic
/// data is textual, as in the RDF importer). Records missing a
/// column get null cells.
///
/// Documented deviations and choices: the leader and the two
/// indicators are not projected (the confirmed shape has no columns
/// for them — say the word if they should be); ISO 2709 input is
/// binary, so this entry point takes `&[u8]` and does not flow
/// through the text-only [`import_multiple`] pipeline (see
/// [`ImportFormat::Marc`]); the MARCXML/MARCJSON readers parse whole
/// documents into memory rather than streaming: the full record list
/// is materialized before the grid budgets apply, so peak memory is
/// roughly the input size times the per-record structure overhead
/// (a few× for MARCXML's verbose elements, an order of magnitude for
/// compact MARC-in-JSON — a large crafted document can therefore
/// exhaust memory before any row or cell budget fires; tightening the
/// input cap for these formats is an open owner decision). The
/// MARC-in-JSON path additionally pre-scans the nesting depth
/// iteratively and rejects documents deeper than
/// [`MAX_MARCJSON_DEPTH`], because marcrs's hand-rolled JSON reader
/// recurses per level with no limit of its own and a crafted
/// deeply-nested document would otherwise overflow the stack.
///
/// Errors are [`RefineError::CsvParse`] with a `MARC parse error:`
/// prefix; the four shared budgets ([`MAX_IMPORT_BYTES`],
/// [`MAX_COLUMNS`], [`MAX_IMPORT_ROWS`], [`MAX_TOTAL_CELLS`]) are
/// enforced, the cell budget checked against the padded grid width
/// as columns are discovered.
pub fn import_marc(data: &[u8], options: &MarcOptions) -> Result<Grid, RefineError> {
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    // Compressed sources (`.mrc.gz` / `.mrc.zst`, and equally gzipped
    // MARCXML/JSON): sniff the magic bytes — unambiguous against
    // ISO 2709, whose records start with ASCII digits — and decompress
    // through a BOUNDED reader (archive-bomb guard, the same pattern
    // as the archive importer: output beyond MAX_IMPORT_BYTES is cut
    // off and reported, never fully allocated).
    let decompressed: Vec<u8>;
    let data: &[u8] = if marcrs::compress::is_gzip(data) {
        decompressed = marc_gunzip_bounded(data, MAX_IMPORT_BYTES as u64)?;
        &decompressed
    } else if marcrs::compress::is_zstd(data) {
        decompressed = marc_unzstd_bounded(data, MAX_IMPORT_BYTES as u64)?;
        &decompressed
    } else {
        data
    };
    match options.format {
        MarcFormat::Iso2709 => {
            let encoding = match options.encoding {
                MarcEncoding::Auto => marcrs::Encoding::Auto,
                MarcEncoding::Marc8 => marcrs::Encoding::Marc8,
                MarcEncoding::Utf8 => marcrs::Encoding::Utf8,
            };
            let mut builder = MarcGridBuilder::new(options);
            for (index, record) in marcrs::read_records(data, encoding).enumerate() {
                if let Some(max) = options.max_rows {
                    if builder.rows_len() >= max {
                        break;
                    }
                }
                match record {
                    Ok(record) => builder.push_record(&record)?,
                    Err(e) => {
                        if options.skip_damaged {
                            builder.count_damaged();
                            continue;
                        }
                        return Err(RefineError::CsvParse(format!(
                            "MARC parse error: record {}: {e}",
                            index + 1
                        )));
                    }
                }
            }
            builder.finish()
        }
        MarcFormat::MarcXml | MarcFormat::MarcJson => {
            let text = std::str::from_utf8(data).map_err(|_| {
                RefineError::CsvParse(
                    "MARC parse error: input is not valid UTF-8".to_string(),
                )
            })?;
            if options.format == MarcFormat::MarcJson {
                // Depth pre-scan (see MAX_MARCJSON_DEPTH): marcrs's
                // JSON reader recurses per nesting level with no limit
                // of its own, so reject deeply-nested documents
                // loudly before the reader can overflow the stack.
                let depth = marcjson_max_depth(text);
                if depth > MAX_MARCJSON_DEPTH {
                    return Err(RefineError::CsvParse(format!(
                        "MARC parse error: JSON nesting depth {depth} exceeds the {MAX_MARCJSON_DEPTH} limit"
                    )));
                }
            }
            let records = match options.format {
                MarcFormat::MarcXml => marcrs::marcxml::parse(text),
                _ => marcrs::marcjson::parse(text),
            }
            .map_err(|e| RefineError::CsvParse(format!("MARC parse error: {e}")))?;
            let mut builder = MarcGridBuilder::new(options);
            for record in &records {
                if let Some(max) = options.max_rows {
                    if builder.rows_len() >= max {
                        break;
                    }
                }
                builder.push_record(record)?;
            }
            builder.finish()
        }
    }
}

/// Decompresses a gzip member (or multi-member file) through a bounded
/// reader: output beyond `cap` bytes is cut off and reported as a
/// budget violation rather than fully allocated (archive-bomb guard).
/// `import_marc` passes [`MAX_IMPORT_BYTES`]; the parameter exists so
/// the cut-off path is testable at small scale. `flate2` is already a
/// direct dependency for the archive importer.
fn marc_gunzip_bounded(data: &[u8], cap: u64) -> Result<Vec<u8>, RefineError> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(data)
        .take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|e| RefineError::CsvParse(format!("MARC parse error: gzip: {e}")))?;
    if out.len() as u64 > cap {
        return Err(limit_exceeded("input byte", cap as usize, out.len()));
    }
    Ok(out)
}

/// Decompresses a zstd frame through a bounded reader, same guard as
/// [`marc_gunzip_bounded`]. `ruzstd` is a direct dependency (already
/// resolved through marcrs's `zstd` feature) precisely so the decode
/// stays bounded — marcrs's own `compress::unzstd` reads to end
/// unbounded. Note the decoder never pre-allocates from the frame
/// header's declared content size (the window is capped at ruzstd's
/// 128 MiB default), so the `.take(cap + 1)` cut is the real guard
/// against decompression bombs.
fn marc_unzstd_bounded(data: &[u8], cap: u64) -> Result<Vec<u8>, RefineError> {
    use std::io::Read;
    let decoder = ruzstd::decoding::StreamingDecoder::new(data)
        .map_err(|e| RefineError::CsvParse(format!("MARC parse error: zstd: {e}")))?;
    let mut out = Vec::new();
    decoder
        .take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|e| RefineError::CsvParse(format!("MARC parse error: zstd: {e}")))?;
    if out.len() as u64 > cap {
        return Err(limit_exceeded("input byte", cap as usize, out.len()));
    }
    Ok(out)
}

/// Accumulates MARC records into the grid shape: sparse rows of
/// (column index, joined value) pairs, materialized against the
/// first-seen column list in [`MarcGridBuilder::finish`].
struct MarcGridBuilder<'a> {
    options: &'a MarcOptions,
    names: Vec<String>,
    index: HashMap<String, usize>,
    rows: Vec<Vec<(usize, String)>>,
    damaged: usize,
}

impl<'a> MarcGridBuilder<'a> {
    fn new(options: &'a MarcOptions) -> Self {
        Self {
            options,
            names: Vec::new(),
            index: HashMap::new(),
            rows: Vec::new(),
            damaged: 0,
        }
    }

    fn rows_len(&self) -> usize {
        self.rows.len()
    }

    fn count_damaged(&mut self) {
        self.damaged += 1;
    }

    /// Registers a column name, returning its index. Enforces
    /// [`MAX_COLUMNS`] and the padded-grid cell budget ([`MAX_TOTAL_CELLS`]).
    fn column_index(&mut self, name: &str) -> Result<usize, RefineError> {
        if let Some(&idx) = self.index.get(name) {
            return Ok(idx);
        }
        if self.names.len() >= MAX_COLUMNS {
            return Err(limit_exceeded("column", MAX_COLUMNS, self.names.len() + 1));
        }
        // Every existing row (plus the one in progress) pads one cell
        // wider with the new column.
        let cells = (self.rows.len() as u64 + 1) * (self.names.len() as u64 + 1);
        if cells > MAX_TOTAL_CELLS {
            return Err(RefineError::CsvParse(format!(
                "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {cells} cells)"
            )));
        }
        let idx = self.names.len();
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), idx);
        Ok(idx)
    }

    /// Appends one value to the in-progress row, joining repeats of
    /// the same column in encounter order.
    fn push_value(
        &mut self,
        cells: &mut Vec<(usize, String)>,
        name: &str,
        value: &str,
    ) -> Result<(), RefineError> {
        let idx = self.column_index(name)?;
        match cells.iter_mut().find(|(i, _)| *i == idx) {
            Some((_, existing)) => {
                existing.push_str(&self.options.join_separator);
                existing.push_str(value);
            }
            None => cells.push((idx, value.to_string())),
        }
        Ok(())
    }

    /// Projects one record into a sparse row. The row budget is
    /// checked by the caller (soft `max_rows` stop, hard
    /// [`MAX_IMPORT_ROWS`]); the padded-cell budget is checked here.
    fn push_record(&mut self, record: &marcrs::Record) -> Result<(), RefineError> {
        if self.rows.len() >= MAX_IMPORT_ROWS {
            return Err(limit_exceeded("row", MAX_IMPORT_ROWS, self.rows.len() + 1));
        }
        let cells_now = (self.rows.len() as u64 + 1) * self.names.len() as u64;
        if cells_now > MAX_TOTAL_CELLS {
            return Err(RefineError::CsvParse(format!(
                "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {cells_now} cells)"
            )));
        }
        let mut cells: Vec<(usize, String)> = Vec::new();
        for field in &record.fields {
            if field.is_control() {
                if let Some(value) = &field.control_value {
                    self.push_value(&mut cells, &field.tag, value)?;
                }
            } else {
                for subfield in &field.subfields {
                    let name = format!("{}${}", field.tag, subfield.code);
                    self.push_value(&mut cells, &name, &subfield.value)?;
                }
            }
        }
        self.rows.push(cells);
        Ok(())
    }

    /// Materializes the grid: columns in first-seen order, rows
    /// padded with null cells to the full width.
    fn finish(self) -> Result<Grid, RefineError> {
        if self.names.is_empty() {
            return Err(RefineError::CsvParse(format!(
                "MARC parse error: no records found{}",
                if self.damaged > 0 {
                    format!(" ({} damaged record(s) skipped)", self.damaged)
                } else {
                    String::new()
                }
            )));
        }
        let width = self.names.len();
        let column_model = ColumnModel::new(self.names)?;
        let mut grid = Grid::new(column_model);
        for cells in self.rows {
            let mut values = vec![CellValue::Null; width];
            for (idx, value) in cells {
                values[idx] = CellValue::string(value);
            }
            grid.push_row(Row::from_values(values))?;
        }
        Ok(grid)
    }
}

// ----- multi-file orchestration ----------------------------------------------

/// The format of one input file for [`import_multiple`], carrying that
/// format's options.
#[derive(Clone, Debug, PartialEq)]
pub enum ImportFormat {
    /// CSV/TSV text with its [`CsvOptions`].
    Csv(CsvOptions),
    /// JSON text with its [`JsonOptions`].
    Json(JsonOptions),
    /// XML text with its [`XmlOptions`].
    Xml(XmlOptions),
    /// Fixed-width text with its [`FixedWidthOptions`].
    FixedWidth(FixedWidthOptions),
    /// RDF text with its [`RdfOptions`] (the `format` field selects
    /// the serialization: N-Triples, Turtle, RDF/XML or JSON-LD).
    Rdf(RdfOptions),
    /// SQL dump text with its [`SqlOptions`] (CREATE TABLE / INSERT
    /// parsing — see [`import_sql`]).
    Sql(SqlOptions),
    /// Plain text: one row per non-empty line in a single column
    /// (see [`import_text`]).
    Text,
    /// MARC records with their [`MarcOptions`] (see [`import_marc`]).
    /// Only the text serializations ([`MarcFormat::MarcXml`],
    /// [`MarcFormat::MarcJson`]) can flow through [`import_multiple`];
    /// binary ISO 2709 must go through [`import_marc`] directly with
    /// the raw bytes.
    Marc(MarcOptions),
}

/// Options for [`import_multiple`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MultiFileOptions {
    /// Add a `_source` column (appended last) holding each row's
    /// filename. It is an error if an imported file already has a
    /// `_source` column.
    pub add_provenance_column: bool,
}

/// Registers a column name in the merged model, returning its index.
/// Enforces [`MAX_COLUMNS`].
fn register_column(
    names: &mut Vec<String>,
    index: &mut HashMap<String, usize>,
    name: &str,
) -> Result<usize, RefineError> {
    if let Some(&idx) = index.get(name) {
        return Ok(idx);
    }
    if names.len() >= MAX_COLUMNS {
        return Err(limit_exceeded("column", MAX_COLUMNS, names.len() + 1));
    }
    let idx = names.len();
    names.push(name.to_string());
    index.insert(name.to_string(), idx);
    Ok(idx)
}

/// Imports several files and merges them into one [`Grid`]; see the
/// module docs for the merge semantics and documented choices
/// (fail-fast errors, name-based column reconciliation, optional
/// `_source` provenance column, combined budgets).
pub fn import_multiple(
    files: &[(&str, &str, ImportFormat)],
    options: &MultiFileOptions,
) -> Result<Grid, RefineError> {
    import_multiple_with_progress(files, options, None)
}

/// Like [`import_multiple`], with an optional progress callback
/// (#4236): the callback fires once per file imported, with `done` =
/// files completed and `total` = the file count.
pub fn import_multiple_with_progress(
    files: &[(&str, &str, ImportFormat)],
    options: &MultiFileOptions,
    mut progress: ProgressCallback<'_>,
) -> Result<Grid, RefineError> {
    // Import each file with its format's options (per-file budgets
    // apply); fail fast on the first error.
    let mut grids: Vec<(&str, Grid)> = Vec::with_capacity(files.len());
    let total_files = files.len() as u64;
    for (i, (filename, content, format)) in files.iter().enumerate() {
        let grid = match format {
            ImportFormat::Csv(o) => import_csv(content, o)?,
            ImportFormat::Json(o) => import_json(content, o)?,
            ImportFormat::Xml(o) => import_xml(content, o)?,
            ImportFormat::FixedWidth(o) => import_fixed_width(content, o)?,
            ImportFormat::Rdf(o) => import_rdf(content, o)?,
            ImportFormat::Sql(o) => import_sql(content, o)?,
            ImportFormat::Text => import_text(content)?,
            ImportFormat::Marc(o) => match o.format {
                // Binary ISO 2709 cannot flow through the &str content
                // of the multi-file pipeline without corruption.
                MarcFormat::Iso2709 => {
                    return Err(RefineError::CsvParse(
                        "MARC parse error: ISO 2709 input is binary and cannot flow through the text multi-file path; call import_marc with the raw bytes".to_string(),
                    ))
                }
                _ => import_marc(content.as_bytes(), o)?,
            },
        };
        grids.push((*filename, grid));
        if let Some(cb) = progress.as_deref_mut() {
            cb(Progress::new(i as u64 + 1, total_files));
        }
    }

    // Merge column models: union of names in first-seen order.
    let mut names: Vec<String> = Vec::new();
    let mut column_index: HashMap<String, usize> = HashMap::new();
    for (_, grid) in &grids {
        for name in grid.column_model().names() {
            register_column(&mut names, &mut column_index, name)?;
        }
    }
    let provenance_index = if options.add_provenance_column {
        if column_index.contains_key("_source") {
            return Err(RefineError::CsvParse(
                "Multi-file parse error: provenance column _source collides with an existing column"
                    .to_string(),
            ));
        }
        Some(register_column(&mut names, &mut column_index, "_source")?)
    } else {
        None
    };

    // Combined budgets on the merged result, checked before any row is
    // built.
    let total_rows: usize = grids.iter().map(|(_, g)| g.len()).sum();
    if total_rows > MAX_IMPORT_ROWS {
        return Err(limit_exceeded("row", MAX_IMPORT_ROWS, total_rows));
    }
    if names.is_empty() {
        return Err(RefineError::EmptyColumnModel);
    }
    let width = names.len();
    let total_cells = total_rows as u64 * width as u64;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (merged grid would pad to {total_cells} cells)"
        )));
    }

    let column_model = ColumnModel::new(names)?;
    let mut grid = Grid::new(column_model);
    for (filename, source_grid) in &grids {
        let source_names = source_grid.column_model().names();
        for row in source_grid.rows() {
            let mut values = vec![CellValue::Null; width];
            for (i, cell) in row.cells().iter().enumerate() {
                // Every source column was registered above.
                let idx = column_index[source_names[i].as_str()];
                values[idx] = cell.value().clone();
            }
            if let Some(pidx) = provenance_index {
                values[pidx] = CellValue::string(*filename);
            }
            grid.push_row(Row::from_values(values))?;
        }
    }
    Ok(grid)
}

// ----- Excel / ODS importer (calamine) ----------------------------------------

/// Options controlling how [`import_xls`] interprets a spreadsheet.
/// See the module docs for the type mapping and the deviations from
/// OpenRefine's `ExcelImporter`.
///
/// Note: calamine exports its own `calamine::XlsOptions`; this type is
/// `refiners_core::importer::XlsOptions` — import them by full path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XlsOptions {
    /// Name of the sheet to import. Mutually exclusive with
    /// [`XlsOptions::sheet_index`]; when both are `None` the first
    /// sheet is imported.
    pub sheet_name: Option<String>,
    /// Zero-based index of the sheet to import (default: the first
    /// sheet). Mutually exclusive with [`XlsOptions::sheet_name`].
    pub sheet_index: Option<usize>,
    /// Number of leading rows consumed as headers (default 1). Column
    /// names come from the first header row; further header rows are
    /// skipped. `0` means no header: every row is data and columns are
    /// named `Column 1`, `Column 2`, ...
    pub header_rows: usize,
    /// Optional soft limit on the number of data rows imported (empty
    /// rows skipped via [`XlsOptions::skip_empty_rows`] do not count).
    pub max_rows: Option<usize>,
    /// Trim leading/trailing whitespace from string cells (default
    /// `false`). Header names are always trimmed regardless.
    pub trim_strings: bool,
    /// Drop data rows whose cells are all blank (default `true`).
    /// "Blank" follows [`CellValue::is_blank`]: null or empty string.
    pub skip_empty_rows: bool,
}

impl Default for XlsOptions {
    fn default() -> Self {
        Self {
            sheet_name: None,
            sheet_index: None,
            header_rows: 1,
            max_rows: None,
            trim_strings: false,
            skip_empty_rows: true,
        }
    }
}

/// Parses the binary contents of an Excel (`.xls`/`.xlsx`/`.xlsb`) or
/// OpenDocument (`.ods`) spreadsheet into a [`Grid`] according to
/// `options`. The format is auto-detected by calamine.
///
/// The returned grid is in [`crate::grid::GridMode::Rows`] mode with
/// the key column defaulting to the first column. Errors are reported
/// as [`RefineError::CsvParse`] with an `Excel parse error:` prefix
/// (see the module docs for the error-mapping reuse); budget
/// violations use the shared limit-exceeded wording. An empty
/// selected sheet yields [`RefineError::EmptyColumnModel`].
pub fn import_xls(data: &[u8], options: &XlsOptions) -> Result<Grid, RefineError> {
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    if options.sheet_name.is_some() && options.sheet_index.is_some() {
        return Err(RefineError::CsvParse(
            "Excel parse error: sheet_name and sheet_index are mutually exclusive".to_string(),
        ));
    }

    use calamine::Reader as _;
    let cursor = std::io::Cursor::new(data);
    let mut workbook = calamine::open_workbook_auto_from_rs(cursor)
        .map_err(|e| RefineError::CsvParse(format!("Excel parse error: {e}")))?;

    let range = if let Some(name) = &options.sheet_name {
        workbook
            .worksheet_range(name)
            .map_err(|e| RefineError::CsvParse(format!("Excel parse error: {e}")))?
    } else {
        let index = options.sheet_index.unwrap_or(0);
        match workbook.worksheet_range_at(index) {
            Some(Ok(range)) => range,
            Some(Err(e)) => {
                return Err(RefineError::CsvParse(format!("Excel parse error: {e}")));
            }
            None => {
                let count = workbook.sheet_names().len();
                return Err(RefineError::CsvParse(format!(
                    "Excel parse error: sheet index {index} out of range ({count} sheets)"
                )));
            }
        }
    };

    if range.is_empty() {
        // The selected sheet has no non-empty cells.
        return Err(RefineError::EmptyColumnModel);
    }
    let width = range.width();
    let rows: Vec<&[calamine::Data]> = range.rows().collect();
    xls_rows_to_grid(&rows, width, options)
}

/// Builds the grid from a sheet's rows (each exactly `width` cells,
/// as yielded by calamine's dense [`calamine::Range::rows`]).
///
/// Two passes: the first plans header names and counts the kept data
/// rows — enforcing the row and total-cell budgets — **before any
/// cell value is built**, so a budget rejection allocates nothing
/// proportional to the input; the second pass builds the rows.
fn xls_rows_to_grid(
    rows: &[&[calamine::Data]],
    width: usize,
    options: &XlsOptions,
) -> Result<Grid, RefineError> {
    if width == 0 {
        return Err(RefineError::EmptyColumnModel);
    }
    if width > MAX_COLUMNS {
        return Err(limit_exceeded("column", MAX_COLUMNS, width));
    }

    // Pass 1: plan. No CellValue is constructed here.
    let mut header_names: Vec<String> = Vec::new();
    let mut kept = 0usize;
    for (i, row) in rows.iter().enumerate() {
        if i < options.header_rows {
            if i == 0 {
                header_names = row
                    .iter()
                    .enumerate()
                    .map(|(c, cell)| xls_header_name(cell, c, options.trim_strings))
                    .collect();
                // Defensive: real calamine rows are exactly `width`.
                header_names.truncate(width);
                while header_names.len() < width {
                    header_names.push(format!("Column {}", header_names.len() + 1));
                }
            }
            continue;
        }
        if !xls_row_kept(row, kept, options) {
            continue;
        }
        if kept >= MAX_IMPORT_ROWS {
            return Err(limit_exceeded("row", MAX_IMPORT_ROWS, kept + 1));
        }
        kept += 1;
    }
    let total_cells = kept as u64 * width as u64;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {total_cells} cells)"
        )));
    }

    let names = if header_names.is_empty() {
        (1..=width).map(|i| format!("Column {i}")).collect()
    } else {
        header_names
    };
    // Validates uniqueness of names and the non-empty column list.
    let column_model = ColumnModel::new(names)?;

    // Pass 2: build. The keep predicate is a pure function of the row
    // and the running kept count, so it selects exactly the rows
    // counted in pass 1.
    let mut grid = Grid::new(column_model);
    let mut kept = 0usize;
    for (i, row) in rows.iter().enumerate() {
        if i < options.header_rows {
            continue;
        }
        if !xls_row_kept(row, kept, options) {
            continue;
        }
        kept += 1;
        let mut values: Vec<CellValue> = row
            .iter()
            .map(|cell| xls_cell_value(cell, options.trim_strings))
            .collect();
        // Defensive padding; real calamine rows are exactly `width`.
        values.resize(width, CellValue::Null);
        grid.push_row(Row::from_values(values))?;
    }
    Ok(grid)
}

/// Whether a data row is imported: not skipped as all-blank (when
/// [`XlsOptions::skip_empty_rows`]) and under the soft
/// [`XlsOptions::max_rows`] limit, which counts kept rows only. The
/// hard [`MAX_IMPORT_ROWS`] budget is enforced by the caller.
fn xls_row_kept(row: &[calamine::Data], kept_so_far: usize, options: &XlsOptions) -> bool {
    if options.skip_empty_rows
        && row
            .iter()
            .all(|cell| xls_cell_is_blank(cell, options.trim_strings))
    {
        return false;
    }
    if let Some(max) = options.max_rows {
        if kept_so_far >= max {
            return false;
        }
    }
    true
}

/// Whether a cell maps to a blank [`CellValue`] (null or empty
/// string) — kept in sync with [`xls_cell_value`] so the empty-row
/// predicate matches the built grid exactly, without allocating.
fn xls_cell_is_blank(cell: &calamine::Data, trim_strings: bool) -> bool {
    match cell {
        calamine::Data::Empty => true,
        calamine::Data::String(s) => {
            if trim_strings {
                s.trim().is_empty()
            } else {
                s.is_empty()
            }
        }
        calamine::Data::DateTimeIso(s) | calamine::Data::DurationIso(s) => s.is_empty(),
        _ => false,
    }
}

/// Maps one calamine cell to a [`CellValue`]; see the module docs for
/// the mapping table. String cells get no number inference: spreadsheet
/// cells carry explicit types.
fn xls_cell_value(cell: &calamine::Data, trim_strings: bool) -> CellValue {
    match cell {
        calamine::Data::Int(i) => CellValue::Number(*i as f64),
        calamine::Data::Float(f) => {
            if f.is_finite() {
                CellValue::Number(*f)
            } else {
                // NaN/inf cannot be represented as a grid number (as in
                // the CSV importer's inference rule).
                CellValue::string(f.to_string())
            }
        }
        calamine::Data::String(s) => {
            let s = if trim_strings { s.trim() } else { s.as_str() };
            if s.is_empty() {
                CellValue::Null
            } else {
                CellValue::string(s)
            }
        }
        calamine::Data::Bool(b) => CellValue::Boolean(*b),
        calamine::Data::DateTime(dt) => xls_datetime_value(dt),
        calamine::Data::DateTimeIso(s) | calamine::Data::DurationIso(s) => {
            if s.is_empty() {
                CellValue::Null
            } else {
                CellValue::string(s.as_str())
            }
        }
        calamine::Data::Error(e) => CellValue::error(e.to_string()),
        calamine::Data::Empty => CellValue::Null,
    }
}

/// Maps an Excel serial date/time to a [`CellValue::Date`] (ISO-8601
/// UTC, second precision). Duration-formatted cells become the raw
/// serial number as a string; calendar-invalid results of the
/// conversion (Excel's 1900-02-29 leap-year bug, years beyond 9999)
/// fall back to a plain string rather than failing the import.
fn xls_datetime_value(dt: &calamine::ExcelDateTime) -> CellValue {
    if !dt.is_datetime() {
        return CellValue::string(dt.as_f64().to_string());
    }
    let (year, month, day, hour, minute, second, _millis) = dt.to_ymd_hms_milli();
    let iso = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z");
    CellValue::date(&iso).unwrap_or_else(|_| CellValue::string(iso))
}

/// The column name for a header cell: the cell's string form, always
/// trimmed; blank, null and error cells get a generated
/// `Column {n}` name (1-based, as in the CSV no-header mode).
fn xls_header_name(cell: &calamine::Data, index: usize, trim_strings: bool) -> String {
    let generated = || format!("Column {}", index + 1);
    match xls_cell_value(cell, trim_strings) {
        CellValue::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                generated()
            } else {
                trimmed.to_string()
            }
        }
        CellValue::Number(n) => n.to_string(),
        CellValue::Boolean(b) => b.to_string(),
        CellValue::Date(s) => s,
        CellValue::Null | CellValue::Error(_) => generated(),
    }
}

// ----- archive importer (zip / tar.gz) ----------------------------------------

/// Default cap on the number of entries read from one archive
/// ([`ArchiveOptions::max_entries`]).
pub const MAX_ARCHIVE_ENTRIES: usize = 100;

/// Maximum accepted compression ratio of a zip entry (declared
/// uncompressed bytes per compressed byte). Text files compress
/// single-digit; anything beyond this is treated as a bomb attempt.
pub const MAX_ARCHIVE_COMPRESSION_RATIO: u64 = 1000;

/// The container format of an [`import_archive`] input. Authoritative:
/// no magic-byte sniffing is performed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFormat {
    /// A `.zip` archive.
    Zip,
    /// A gzip-compressed `.tar` archive (`.tar.gz` / `.tgz`).
    TarGz,
    /// A zstd-compressed `.tar` archive (`.tar.zst` / `.tzst`).
    TarZst,
}

/// Options controlling how [`import_archive`] reads an archive. See
/// the module docs for the security limits these control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveOptions {
    /// Maximum number of entries read from the archive (default
    /// [`MAX_ARCHIVE_ENTRIES`]). Every entry counts, including
    /// directories and skipped entries.
    pub max_entries: usize,
    /// Cap on the total uncompressed bytes read from the archive
    /// (default [`MAX_IMPORT_BYTES`]). For `.tar.gz` this also bounds
    /// the decompressed buffer held in memory.
    pub max_total_bytes: usize,
    /// Optional glob-like filter on entry paths: `*` matches any
    /// byte sequence (including `/`), `?` matches one byte, everything
    /// else matches literally. `None` (default) accepts all entries.
    pub file_pattern: Option<String>,
    /// Add a `_source` column holding each row's entry path (passed
    /// through to [`MultiFileOptions::add_provenance_column`]).
    pub add_provenance_column: bool,
}

impl Default for ArchiveOptions {
    fn default() -> Self {
        Self {
            max_entries: MAX_ARCHIVE_ENTRIES,
            max_total_bytes: MAX_IMPORT_BYTES,
            file_pattern: None,
            add_provenance_column: false,
        }
    }
}

/// Error helper for archive failures (keeps the public [`RefineError`]
/// enum unchanged; see the module docs for the error-mapping reuse).
fn archive_err(msg: String) -> RefineError {
    RefineError::CsvParse(format!("Archive parse error: {msg}"))
}

/// Imports a `.zip` or `.tar.gz` archive of text files into a single
/// [`Grid`]: each supported entry is imported with its format's
/// importer and the results are merged through [`import_multiple`]
/// (fail-fast; columns reconciled by name; optional `_source`
/// provenance column with the entry path). See the module docs for
/// the format-detection table, the skip rules, and the security
/// limits (entry count, path traversal, zip/gzip bombs, byte budgets).
/// Merge failures reported as [`RefineError::CsvParse`] get the
/// `Archive parse error:` prefix ahead of the inner importer's
/// message; other error variants pass through unchanged.
pub fn import_archive(
    data: &[u8],
    format: ArchiveFormat,
    options: &ArchiveOptions,
) -> Result<Grid, RefineError> {
    import_archive_with_progress(data, format, options, None)
}

/// Like [`import_archive`], with an optional progress callback
/// (#4236): the callback fires once per extracted entry imported
/// (per-file progress through [`import_multiple_with_progress`]).
/// Per-entry progress during the extraction/decompression phase
/// itself is a documented follow-up.
pub fn import_archive_with_progress(
    data: &[u8],
    format: ArchiveFormat,
    options: &ArchiveOptions,
    progress: ProgressCallback<'_>,
) -> Result<Grid, RefineError> {
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    let entries = match format {
        ArchiveFormat::Zip => archive_zip_entries(data, options)?,
        ArchiveFormat::TarGz => archive_targz_entries(data, options)?,
        ArchiveFormat::TarZst => archive_tarzst_entries(data, options)?,
    };
    if entries.is_empty() {
        return Err(archive_err("no supported entries found".to_string()));
    }
    let files: Vec<(&str, &str, ImportFormat)> = entries
        .iter()
        .map(|(name, content, fmt)| (name.as_str(), content.as_str(), fmt.clone()))
        .collect();
    let multi = MultiFileOptions {
        add_provenance_column: options.add_provenance_column,
    };
    import_multiple_with_progress(&files, &multi, progress).map_err(|e| match e {
        RefineError::CsvParse(msg) => archive_err(msg),
        other => other,
    })
}

/// Extracts the supported entries of a zip archive as
/// (entry path, text, format) triples, enforcing the entry-count,
/// path-safety, declared-size, compression-ratio and actual-read
/// limits from the module docs.
fn archive_zip_entries(
    data: &[u8],
    options: &ArchiveOptions,
) -> Result<Vec<(String, String, ImportFormat)>, RefineError> {
    use std::io::Read;
    let cursor = std::io::Cursor::new(data);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|e| archive_err(e.to_string()))?;
    let count = archive.len();
    if count > options.max_entries {
        return Err(archive_err(format!(
            "entry count {count} exceeds the limit of {}",
            options.max_entries
        )));
    }
    let cap = options.max_total_bytes as u64;
    let mut total_bytes: u64 = 0;
    let mut out: Vec<(String, String, ImportFormat)> = Vec::new();
    for i in 0..count {
        let entry = archive.by_index(i).map_err(|e| archive_err(e.to_string()))?;
        let name = entry
            .name()
            .map_err(|e| archive_err(e.to_string()))?
            .into_owned();
        if !is_safe_archive_path(&name) {
            return Err(archive_err(format!("unsafe entry path: {name:?}")));
        }
        // Skip rules: directories, encrypted entries, unsupported
        // compression methods (documented in the module docs).
        if entry.is_dir() || entry.encrypted() {
            continue;
        }
        let method = entry.compression();
        if method != zip::CompressionMethod::STORE && method != zip::CompressionMethod::DEFLATE {
            continue;
        }
        if let Some(pattern) = &options.file_pattern {
            if !glob_matches(pattern, &name) {
                continue;
            }
        }
        let Some(format) = archive_entry_format(&name) else {
            continue;
        };
        // Bomb guards: declared size against the remaining budget,
        // then the declared compression ratio, then the actual read.
        let remaining = cap.saturating_sub(total_bytes);
        let declared = entry.size();
        if declared > remaining {
            return Err(archive_err(format!(
                "entry {name:?} declared size {declared} exceeds the remaining byte budget of {remaining}"
            )));
        }
        let compressed = entry.compressed_size();
        let ratio_cap = if compressed > 0 {
            Some(compressed.saturating_mul(MAX_ARCHIVE_COMPRESSION_RATIO))
        } else {
            None
        };
        if let Some(rc) = ratio_cap {
            if declared > rc {
                return Err(archive_err(format!(
                    "entry {name:?} compression ratio exceeds {MAX_ARCHIVE_COMPRESSION_RATIO}:1 (declared {declared} bytes from {compressed} compressed)"
                )));
            }
        }
        let read_cap = ratio_cap.map_or(remaining, |rc| remaining.min(rc));
        let mut buf = Vec::new();
        entry
            .take(read_cap.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| archive_err(format!("entry {name:?}: {e}")))?;
        let actual = buf.len() as u64;
        if actual > remaining {
            return Err(archive_err(format!(
                "entry {name:?} exceeds the remaining byte budget of {remaining} (archive bomb?)"
            )));
        }
        if let Some(rc) = ratio_cap {
            if actual > rc {
                return Err(archive_err(format!(
                    "entry {name:?} compression ratio exceeds {MAX_ARCHIVE_COMPRESSION_RATIO}:1 (decompressed at least {actual} bytes from {compressed} compressed)"
                )));
            }
        }
        total_bytes += actual;
        // Invalid UTF-8 means a binary file with a text extension:
        // skip it like any other unsupported entry.
        let Ok(text) = String::from_utf8(buf) else {
            continue;
        };
        out.push((name, text, format));
    }
    Ok(out)
}

/// Decompresses a zstd frame through a bounded reader, enforcing both
/// the caller's decompressed byte budget (`cap`) and
/// [`MAX_ARCHIVE_COMPRESSION_RATIO`] (decompression-bomb guard).
/// `ruzstd`'s streaming decoder never pre-allocates from the frame
/// header's declared content size, so the `.take(effective + 1)` cut
/// is the actual bound.
fn archive_unzstd_bounded(data: &[u8], cap: u64) -> Result<Vec<u8>, RefineError> {
    use std::io::Read;
    let ratio_cap = (data.len() as u64).saturating_mul(MAX_ARCHIVE_COMPRESSION_RATIO);
    let effective_cap = if data.is_empty() {
        cap
    } else {
        cap.min(ratio_cap)
    };
    let decoder = ruzstd::decoding::StreamingDecoder::new(data)
        .map_err(|e| archive_err(format!("zstd decompression failed: {e}")))?;
    let mut decompressed = Vec::new();
    decoder
        .take(effective_cap.saturating_add(1))
        .read_to_end(&mut decompressed)
        .map_err(|e| archive_err(format!("zstd decompression failed: {e}")))?;
    let out_len = decompressed.len() as u64;
    if out_len > cap {
        return Err(archive_err(format!(
            "decompressed size exceeds the byte budget of {cap} (archive bomb?)"
        )));
    }
    if !data.is_empty() && out_len > ratio_cap {
        return Err(archive_err(format!(
            "zstd compression ratio exceeds {MAX_ARCHIVE_COMPRESSION_RATIO}:1 (decompressed at least {out_len} bytes from {} compressed)",
            data.len()
        )));
    }
    Ok(decompressed)
}

/// Extracts supported entries from an already-decompressed `.tar`
/// buffer, enforcing entry-count, path-safety, regular-file, glob,
/// declared-size, and actual-read byte budgets.
fn archive_tar_entries(
    decompressed: &[u8],
    options: &ArchiveOptions,
) -> Result<Vec<(String, String, ImportFormat)>, RefineError> {
    use std::io::Read;
    let cap = options.max_total_bytes as u64;
    let mut archive = tar::Archive::new(decompressed);
    let mut seen = 0usize;
    let mut total_bytes: u64 = 0;
    let mut out: Vec<(String, String, ImportFormat)> = Vec::new();
    let entries = archive.entries().map_err(|e| archive_err(e.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|e| archive_err(e.to_string()))?;
        seen += 1;
        if seen > options.max_entries {
            return Err(archive_err(format!(
                "entry count exceeds the limit of {}",
                options.max_entries
            )));
        }
        let name = entry
            .path()
            .map_err(|e| archive_err(e.to_string()))?
            .to_string_lossy()
            .into_owned();
        if !is_safe_archive_path(&name) {
            return Err(archive_err(format!("unsafe entry path: {name:?}")));
        }
        // Only regular files are imported: directories, symlinks and
        // other entry kinds are skipped (documented in the module docs).
        if !entry.header().entry_type().is_file() {
            continue;
        }
        if let Some(pattern) = &options.file_pattern {
            if !glob_matches(pattern, &name) {
                continue;
            }
        }
        let Some(format) = archive_entry_format(&name) else {
            continue;
        };
        let remaining = cap.saturating_sub(total_bytes);
        let declared = entry.size();
        if declared > remaining {
            return Err(archive_err(format!(
                "entry {name:?} declared size {declared} exceeds the remaining byte budget of {remaining}"
            )));
        }
        let mut buf = Vec::new();
        entry
            .take(remaining.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| archive_err(format!("entry {name:?}: {e}")))?;
        if buf.len() as u64 > remaining {
            return Err(archive_err(format!(
                "entry {name:?} exceeds the remaining byte budget of {remaining} (archive bomb?)"
            )));
        }
        total_bytes += buf.len() as u64;
        let Ok(text) = String::from_utf8(buf) else {
            continue;
        };
        out.push((name, text, format));
    }
    Ok(out)
}

/// Decompresses a (possibly multi-member) gzip stream through a bounded
/// reader, enforcing both the caller's decompressed byte budget (`cap`) and
/// [`MAX_ARCHIVE_COMPRESSION_RATIO`] (decompression-bomb guard).
fn archive_ungz_bounded(data: &[u8], cap: u64) -> Result<Vec<u8>, RefineError> {
    use std::io::Read;
    let ratio_cap = (data.len() as u64).saturating_mul(MAX_ARCHIVE_COMPRESSION_RATIO);
    let effective_cap = if data.is_empty() {
        cap
    } else {
        cap.min(ratio_cap)
    };
    let decoder = flate2::read::MultiGzDecoder::new(data);
    // Pure capacity hint (never trusted for security): clamp to 16x compressed
    // size, effective_cap, and 64 MiB so hostile trailers cannot over-allocate.
    const MAX_GZIP_PREALLOC: usize = 64 * 1024 * 1024;
    let hint_cap = data
        .len()
        .saturating_mul(16)
        .min(effective_cap.min(usize::MAX as u64) as usize)
        .min(MAX_GZIP_PREALLOC);
    let est_decomp = if data.len() >= 18 {
        let trailer = &data[data.len() - 4..];
        let isize = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]) as usize;
        if isize >= data.len() {
            isize.min(hint_cap)
        } else {
            data.len().saturating_mul(8).min(hint_cap)
        }
    } else {
        data.len().saturating_mul(8).min(hint_cap)
    };
    let mut decompressed = Vec::with_capacity(est_decomp);
    decoder
        .take(effective_cap.saturating_add(1))
        .read_to_end(&mut decompressed)
        .map_err(|e| archive_err(format!("gzip decompression failed: {e}")))?;
    let out_len = decompressed.len() as u64;
    if out_len > cap {
        return Err(archive_err(format!(
            "decompressed size exceeds the byte budget of {cap} (archive bomb?)"
        )));
    }
    if !data.is_empty() && out_len > ratio_cap {
        return Err(archive_err(format!(
            "gzip compression ratio exceeds {MAX_ARCHIVE_COMPRESSION_RATIO}:1 (decompressed at least {out_len} bytes from {} compressed)",
            data.len()
        )));
    }
    Ok(decompressed)
}

/// Extracts the supported entries of a `.tar.gz` archive. The gzip
/// stream is decompressed through [`archive_ungz_bounded`] enforcing both
/// `max_total_bytes` and [`MAX_ARCHIVE_COMPRESSION_RATIO`], then the tar
/// is parsed from memory with the same per-entry limits as the zip path.
fn archive_targz_entries(
    data: &[u8],
    options: &ArchiveOptions,
) -> Result<Vec<(String, String, ImportFormat)>, RefineError> {
    let decompressed = archive_ungz_bounded(data, options.max_total_bytes as u64)?;
    archive_tar_entries(&decompressed, options)
}

/// Extracts the supported entries of a `.tar.zst` / `.tzst` archive
/// using `ruzstd::decoding::StreamingDecoder`, enforcing both
/// `max_total_bytes` and [`MAX_ARCHIVE_COMPRESSION_RATIO`] before
/// parsing tar entries with the shared limits.
fn archive_tarzst_entries(
    data: &[u8],
    options: &ArchiveOptions,
) -> Result<Vec<(String, String, ImportFormat)>, RefineError> {
    let decompressed = archive_unzstd_bounded(data, options.max_total_bytes as u64)?;
    archive_tar_entries(&decompressed, options)
}

/// Imports a single zstd-compressed text file (e.g. `data.csv.zst`,
/// where `entry_name` is the inner filename `"data.csv"`). Enforces
/// [`MAX_IMPORT_BYTES`], `options.max_entries >= 1`, path safety,
/// `options.file_pattern`, `options.max_total_bytes`, and
/// [`MAX_ARCHIVE_COMPRESSION_RATIO`] via `ruzstd`.
pub fn import_zst(
    data: &[u8],
    entry_name: &str,
    options: &ArchiveOptions,
) -> Result<Grid, RefineError> {
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    if options.max_entries == 0 {
        return Err(archive_err("entry count exceeds the limit of 0".to_string()));
    }
    if !is_safe_archive_path(entry_name) {
        return Err(archive_err(format!("unsafe entry path: {entry_name:?}")));
    }
    if let Some(pattern) = &options.file_pattern {
        if !glob_matches(pattern, entry_name) {
            return Err(archive_err("no supported entries found".to_string()));
        }
    }
    let Some(format) = archive_entry_format(entry_name) else {
        if let Some(msg) = unsupported_archive_codec_msg(entry_name) {
            return Err(archive_err(msg));
        }
        return Err(archive_err(format!(
            "unsupported entry format for {entry_name:?}"
        )));
    };
    let decompressed = archive_unzstd_bounded(data, options.max_total_bytes as u64)?;
    let text = String::from_utf8(decompressed)
        .map_err(|e| archive_err(format!("entry {entry_name:?} is not valid UTF-8: {e}")))?;
    let multi = MultiFileOptions {
        add_provenance_column: options.add_provenance_column,
    };
    import_multiple(&[(entry_name, text.as_str(), format)], &multi).map_err(|e| match e {
        RefineError::CsvParse(msg) => archive_err(msg),
        other => other,
    })
}

/// Returns actionable guidance when `path` uses an extended archive
/// codec (`.xz`, `.txz`, `.tar.xz`, `.lzma`, `.tlz`, `.tar.lzma`,
/// `.7z`) that is intentionally excluded to keep the core build
/// pure-Rust, wasm-friendly, and free of C-binding (`liblzma`) crates.
pub fn unsupported_archive_codec_msg(path: &str) -> Option<String> {
    let base = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    let matched = [
        ".tar.xz",
        ".txz",
        ".xz",
        ".tar.lzma",
        ".tlz",
        ".lzma",
        ".7z",
    ]
    .into_iter()
    .find(|ext| base.ends_with(ext))?;
    Some(format!(
        "unsupported archive codec {matched:?} for {path:?}: LZMA/XZ/7z codecs are not bundled (pure-Rust build avoids C liblzma bindings); recompress as .tar.zst, .zst, .tar.gz, or .zip"
    ))
}

/// Whether an archive entry path is safe to accept: non-empty, no NUL
/// bytes, not absolute (unix `/`, windows `\`, or a `C:` drive
/// prefix), and no `..` component under either separator style. Any
/// violation fails the whole archive (see the module docs).
fn is_safe_archive_path(name: &str) -> bool {
    if name.is_empty() || name.contains('\0') {
        return false;
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return false;
    }
    !name.split(['/', '\\']).any(|component| component == "..")
}

/// Glob-like match of `pattern` against `name`: `*` matches any byte
/// sequence (including `/`), `?` matches exactly one byte, all other
/// bytes match literally. Linear-time single-star backtracking;
/// byte-based, so patterns are expected to be ASCII.
fn glob_matches(pattern: &str, name: &str) -> bool {
    let p = pattern.as_bytes();
    let n = name.as_bytes();
    let (mut pi, mut ni) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// Detects the import format of an archive entry from its basename
/// extension (case-insensitive). Returns `None` for unsupported
/// types, which are skipped (see the module docs).
fn archive_entry_format(name: &str) -> Option<ImportFormat> {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    if base.ends_with(".csv") {
        Some(ImportFormat::Csv(CsvOptions::default()))
    } else if base.ends_with(".tsv") {
        Some(ImportFormat::Csv(CsvOptions::tsv()))
    } else if base.ends_with(".jsonld") {
        Some(ImportFormat::Rdf(RdfOptions {
            format: RdfFormat::JsonLd,
            ..RdfOptions::default()
        }))
    } else if base.ends_with(".marcjson") {
        // Must precede the ".json" check (".marcjson" ends with it).
        Some(ImportFormat::Marc(MarcOptions {
            format: MarcFormat::MarcJson,
            ..MarcOptions::default()
        }))
    } else if base.ends_with(".marcxml") {
        // Must precede the ".xml" check (".marcxml" ends with it).
        // Binary ISO 2709 (".mrc"/".marc") is deliberately NOT mapped:
        // it cannot flow through the text archive pipeline — use
        // import_marc with the raw bytes.
        Some(ImportFormat::Marc(MarcOptions {
            format: MarcFormat::MarcXml,
            ..MarcOptions::default()
        }))
    } else if base.ends_with(".json") {
        Some(ImportFormat::Json(JsonOptions::default()))
    } else if base.ends_with(".xml") {
        Some(ImportFormat::Xml(XmlOptions::default()))
    } else if base.ends_with(".ttl") {
        Some(ImportFormat::Rdf(RdfOptions {
            format: RdfFormat::Turtle,
            ..RdfOptions::default()
        }))
    } else if base.ends_with(".nt") {
        Some(ImportFormat::Rdf(RdfOptions {
            format: RdfFormat::NTriples,
            ..RdfOptions::default()
        }))
    } else if base.ends_with(".rdf") {
        Some(ImportFormat::Rdf(RdfOptions {
            format: RdfFormat::RdfXml,
            ..RdfOptions::default()
        }))
    } else if base.ends_with(".sql") {
        Some(ImportFormat::Sql(SqlOptions::default()))
    } else if base.ends_with(".txt") {
        Some(ImportFormat::Text)
    } else {
        None
    }
}

// ----- RDF importer ---------------------------------------------------------

/// RDF serialization formats accepted by [`import_rdf`]. The format
/// is authoritative (no auto-detection): callers know it from the
/// file extension, as with [`ArchiveFormat`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RdfFormat {
    /// N-Triples, parsed with `oxttl::NTriplesParser`.
    NTriples,
    /// Turtle, parsed with `oxttl::TurtleParser`.
    Turtle,
    /// RDF/XML, parsed with `oxrdfxml::RdfXmlParser`.
    RdfXml,
    /// JSON-LD, parsed with `oxjsonld::JsonLdParser` (yields quads
    /// whose graph name is dropped — see the module docs).
    JsonLd,
}

/// Options controlling how [`import_rdf`] interprets the input text.
/// See the module docs for the OpenRefine `RdfTripleImporter`
/// semantics and the documented deviations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RdfOptions {
    /// Serialization format of the input. Default:
    /// [`RdfFormat::Turtle`].
    pub format: RdfFormat,
    /// Optional soft limit on the number of rows imported: parsing
    /// stops silently once reached. Checked when a new row would be
    /// created, so fills of existing rows still apply below the
    /// limit.
    pub max_rows: Option<usize>,
    /// Optional soft limit on total cells (rows × column count):
    /// parsing stops silently before the row/column creation that
    /// would exceed it.
    pub max_total_cells: Option<u64>,
}

impl Default for RdfOptions {
    fn default() -> Self {
        Self {
            format: RdfFormat::Turtle,
            max_rows: None,
            max_total_cells: None,
        }
    }
}

/// Parses RDF `data` into a [`Grid`] according to `options`,
/// mirroring OpenRefine's `RdfTripleImporter` (see the module docs
/// for the semantics, deviations and security limits).
///
/// The returned grid is in [`crate::grid::GridMode::Rows`] mode with
/// the key column defaulting to the first column (the `subject`
/// column, as in OpenRefine). Parse failures are reported as
/// [`RefineError::CsvParse`] with an `RDF parse error:` prefix;
/// budget violations use the shared `limit_exceeded` wording.
pub fn import_rdf(data: &str, options: &RdfOptions) -> Result<Grid, RefineError> {
    let data = data.strip_prefix('\u{FEFF}').unwrap_or(data);
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    // Billion-laughs guard: oxrdfxml resolves internal DTD entities
    // with no expansion limit, so entity declarations are rejected
    // outright (external SYSTEM/PUBLIC entities are already rejected
    // by the parser itself). Documents needing entities must be
    // expanded before import.
    if options.format == RdfFormat::RdfXml && data.contains("<!ENTITY") {
        return Err(RefineError::CsvParse(
            "RDF parse error: DTD entity declarations are not supported".to_string(),
        ));
    }
    match options.format {
        RdfFormat::NTriples => import_rdf_triples(
            oxttl::NTriplesParser::new().for_reader(data.as_bytes()),
            options,
        ),
        RdfFormat::Turtle => import_rdf_triples(
            oxttl::TurtleParser::new().for_reader(data.as_bytes()),
            options,
        ),
        RdfFormat::RdfXml => import_rdf_triples(
            oxrdfxml::RdfXmlParser::new().for_reader(data.as_bytes()),
            options,
        ),
        RdfFormat::JsonLd => {
            // JSON-LD yields quads; the graph name is dropped
            // (documented deviation: named graphs are flattened).
            let triples = oxjsonld::JsonLdParser::new()
                .for_reader(data.as_bytes())
                .map(|item| {
                    item.map(|quad| oxrdf::Triple {
                        subject: quad.subject,
                        predicate: quad.predicate,
                        object: quad.object,
                    })
                });
            import_rdf_triples(triples, options)
        }
    }
}

/// Streaming core of [`import_rdf`]: consumes triples from any
/// oxigraph-ecosystem parser (generic over the parser's error type)
/// and builds the grid with OpenRefine's grouping rules. Every row
/// is held at the current column count at all times (widened with
/// nulls when a new predicate column appears), so the row-width
/// invariant holds at every step and the total-cell budget is
/// checked exactly on each row/column creation — the only events
/// that change rows × width.
fn import_rdf_triples<E: std::fmt::Display>(
    triples: impl Iterator<Item = Result<oxrdf::Triple, E>>,
    options: &RdfOptions,
) -> Result<Grid, RefineError> {
    // Column 0 is the subject key column; predicate IRIs become
    // columns in first-seen order (OpenRefine appends them the same
    // way). `column_index` maps predicate IRI -> column index.
    let mut names: Vec<String> = vec!["subject".to_string()];
    let mut column_index: HashMap<String, usize> = HashMap::new();
    // Rows grouped by subject, emitted in subject first-appearance
    // order at assembly (OpenRefine's LinkedHashMap subjectToRows:
    // interleaved subjects A B A yield A's rows, then B's rows).
    let mut subject_order: Vec<String> = Vec::new();
    let mut subject_rows: HashMap<String, Vec<Vec<CellValue>>> = HashMap::new();
    let mut total_rows: usize = 0;

    'triples: for item in triples {
        let triple =
            item.map_err(|e| RefineError::CsvParse(format!("RDF parse error: {e}")))?;
        let subject = rdf_subject_string(&triple.subject);
        let object = rdf_term_string(&triple.object);

        // Resolve the predicate column, creating it (and widening
        // every existing row) on first sight.
        let col = match column_index.get(triple.predicate.as_str()) {
            Some(&idx) => idx,
            None => {
                if names.len() >= MAX_COLUMNS {
                    return Err(limit_exceeded("column", MAX_COLUMNS, names.len() + 1));
                }
                if !rdf_cell_budget_ok(total_rows, names.len() + 1, options)? {
                    break 'triples;
                }
                names.push(triple.predicate.as_str().to_string());
                let idx = names.len() - 1;
                column_index.insert(triple.predicate.as_str().to_string(), idx);
                for rows in subject_rows.values_mut() {
                    for row in rows.iter_mut() {
                        row.push(CellValue::Null);
                    }
                }
                idx
            }
        };

        let rows = subject_rows.entry(subject.clone()).or_insert_with(|| {
            subject_order.push(subject.clone());
            Vec::new()
        });

        // OpenRefine's multi-value rule: the value fills the first
        // row of this subject whose cell at the predicate column is
        // blank; when every row is taken a new row is spawned.
        match rows.iter().position(|row| rdf_cell_is_blank(&row[col])) {
            Some(i) => {
                rows[i][col] = CellValue::string(object);
            }
            None => {
                // Soft row limit: stop silently at the boundary
                // (checked only when a new row is needed, so fills
                // of existing rows still apply).
                if let Some(max) = options.max_rows {
                    if total_rows >= max {
                        break 'triples;
                    }
                }
                if total_rows >= MAX_IMPORT_ROWS {
                    return Err(limit_exceeded("row", MAX_IMPORT_ROWS, total_rows + 1));
                }
                if !rdf_cell_budget_ok(total_rows + 1, names.len(), options)? {
                    break 'triples;
                }
                let mut row = vec![CellValue::Null; names.len()];
                // Deviation from OpenRefine: the subject cell is
                // filled on every row of the subject (OpenRefine
                // leaves continuation rows' subject cells blank), so
                // the key column identifies every row.
                row[0] = CellValue::string(subject.as_str());
                row[col] = CellValue::string(object);
                rows.push(row);
                total_rows += 1;
            }
        }
    }

    let column_model = ColumnModel::new(names)?;
    let mut grid = Grid::new(column_model);
    for subject in &subject_order {
        if let Some(rows) = subject_rows.remove(subject) {
            for row in rows {
                grid.push_row(Row::from_values(row))?;
            }
        }
    }
    Ok(grid)
}

/// Cell-budget check for the RDF importer, run before every row or
/// column creation with the *prospective* row count and width.
/// Returns `Ok(false)` when the soft [`RdfOptions::max_total_cells`]
/// limit would be exceeded (the caller stops parsing silently);
/// hard-budget violations are errors.
fn rdf_cell_budget_ok(
    total_rows: usize,
    width: usize,
    options: &RdfOptions,
) -> Result<bool, RefineError> {
    let cells = total_rows as u64 * width as u64;
    if cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {cells} cells)"
        )));
    }
    if let Some(max) = options.max_total_cells {
        if cells > max {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Renders a triple subject the way OpenRefine's Jena-based importer
/// renders `triple.getSubject().toString()`: the full IRI for named
/// nodes, the label for blank nodes. oxrdf's `Display` adds
/// N-Triples syntax (`<iri>`, `_:label`), so the variants are
/// matched explicitly.
fn rdf_subject_string(node: &oxrdf::NamedOrBlankNode) -> String {
    match node {
        oxrdf::NamedOrBlankNode::NamedNode(named) => named.as_str().to_string(),
        oxrdf::NamedOrBlankNode::BlankNode(blank) => blank.as_str().to_string(),
    }
}

/// Renders a triple object the way OpenRefine renders
/// `triple.getObject().toString()`: the full IRI for named nodes,
/// the label for blank nodes, and the bare lexical form for
/// literals (datatype and language annotations are dropped, matching
/// Jena's `Literal.toString()`). See [`rdf_subject_string`] for why
/// the variants are matched explicitly.
fn rdf_term_string(term: &oxrdf::Term) -> String {
    match term {
        oxrdf::Term::NamedNode(named) => named.as_str().to_string(),
        oxrdf::Term::BlankNode(blank) => blank.as_str().to_string(),
        oxrdf::Term::Literal(literal) => literal.value().to_string(),
    }
}

/// OpenRefine's `ExpressionUtils.isNonBlankData` for the string/null
/// cells this importer produces: null and empty-string cells count
/// as blank (so a later value overwrites an empty-string literal,
/// exactly as OpenRefine does).
fn rdf_cell_is_blank(cell: &CellValue) -> bool {
    match cell {
        CellValue::Null => true,
        CellValue::String(s) => s.is_empty(),
        _ => false,
    }
}

// ----- SQL dump importer ----------------------------------------------------

/// SQL dialects accepted by [`import_sql`], selecting the
/// `sqlparser` dialect used for parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlDialect {
    /// Generic ANSI SQL (`sqlparser::dialect::GenericDialect`).
    Generic,
    /// MySQL / MariaDB (`sqlparser::dialect::MySqlDialect`): backtick
    /// identifiers and other MySQL syntax.
    MySql,
    /// PostgreSQL (`sqlparser::dialect::PostgreSqlDialect`):
    /// dollar-quoted strings, `::` casts and other PostgreSQL syntax.
    PostgreSql,
    /// SQLite (`sqlparser::dialect::SQLiteDialect`).
    SQLite,
}

/// Options controlling how [`import_sql`] interprets the input text.
/// See the module docs for the dump semantics and deviations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlOptions {
    /// Dialect to parse with. Default: [`SqlDialect::Generic`].
    pub dialect: SqlDialect,
    /// Optional soft limit on the number of rows imported: parsing
    /// stops silently once reached.
    pub max_rows: Option<usize>,
}

impl Default for SqlOptions {
    fn default() -> Self {
        Self {
            dialect: SqlDialect::Generic,
            max_rows: None,
        }
    }
}

/// Parses a SQL dump `data` into a [`Grid`] according to `options`.
///
/// Semantics (see the module docs for the full list and deviations):
/// the first `CREATE TABLE` statement contributes its column
/// definitions in order; every `INSERT ... VALUES ...` statement
/// contributes one grid row per VALUES tuple, mapped by its explicit
/// column list or positionally; all other statements are ignored.
/// Literal mapping: numbers -> [`CellValue::Number`], single-quoted
/// strings -> [`CellValue::String`], `NULL` -> [`CellValue::Null`],
/// `TRUE`/`FALSE` -> [`CellValue::Boolean`]; any other expression
/// renders as its SQL text. Parse failures are
/// [`RefineError::CsvParse`] with an `SQL parse error:` prefix;
/// budget violations use the shared `limit_exceeded` wording.
pub fn import_sql(data: &str, options: &SqlOptions) -> Result<Grid, RefineError> {
    let data = data.strip_prefix('\u{FEFF}').unwrap_or(data);
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    // All four dialects are zero-sized; bind them to locals so the
    // match can hand out references with a clear lifetime.
    let generic = sqlparser::dialect::GenericDialect;
    let mysql = sqlparser::dialect::MySqlDialect::default();
    let postgres = sqlparser::dialect::PostgreSqlDialect::default();
    let sqlite = sqlparser::dialect::SQLiteDialect::default();
    let dialect: &dyn sqlparser::dialect::Dialect = match options.dialect {
        SqlDialect::Generic => &generic,
        SqlDialect::MySql => &mysql,
        SqlDialect::PostgreSql => &postgres,
        SqlDialect::SQLite => &sqlite,
    };
    // Whole-input parse, like the JSON importer: the input is capped
    // by MAX_IMPORT_BYTES above, and the row/column/cell budgets are
    // enforced while the AST is walked below.
    let statements = sqlparser::parser::Parser::parse_sql(dialect, data)
        .map_err(|e| RefineError::CsvParse(format!("SQL parse error: {e}")))?;

    let mut names: Vec<String> = Vec::new();
    let mut column_index: HashMap<String, usize> = HashMap::new();
    let mut rows: Vec<Vec<CellValue>> = Vec::new();
    let mut saw_create_table = false;

    'statements: for statement in &statements {
        match statement {
            sqlparser::ast::Statement::CreateTable(create) => {
                // Only the first CREATE TABLE contributes columns;
                // later ones (multi-table dumps) are ignored.
                if saw_create_table {
                    continue;
                }
                saw_create_table = true;
                for column in &create.columns {
                    sql_register_column(
                        &mut names,
                        &mut column_index,
                        &mut rows,
                        &column.name.value,
                    )?;
                }
            }
            sqlparser::ast::Statement::Insert(insert) => {
                // Resolve the VALUES tuples; any other source is
                // rejected (fail-fast, like the other importers).
                let values = match &insert.source {
                    Some(source) => match source.body.as_ref() {
                        sqlparser::ast::SetExpr::Values(values) => values,
                        _ => {
                            return Err(RefineError::CsvParse(
                                "SQL parse error: INSERT with a non-VALUES source (e.g. INSERT ... SELECT) is not supported"
                                    .to_string(),
                            ))
                        }
                    },
                    None => {
                        return Err(RefineError::CsvParse(
                            "SQL parse error: INSERT without a VALUES source is not supported"
                                .to_string(),
                        ))
                    }
                };
                // Resolve the target column indices from the explicit
                // column list, if any (unknown names append as new
                // columns, like the RDF importer's predicates).
                let listed: Option<Vec<usize>> = if insert.columns.is_empty() {
                    None
                } else {
                    let mut idx = Vec::with_capacity(insert.columns.len());
                    for column in &insert.columns {
                        let name = sql_object_name_last_ident(column).ok_or_else(|| {
                            RefineError::CsvParse(
                                "SQL parse error: unsupported column name in INSERT column list"
                                    .to_string(),
                            )
                        })?;
                        idx.push(sql_register_column(
                            &mut names,
                            &mut column_index,
                            &mut rows,
                            &name,
                        )?);
                    }
                    Some(idx)
                };
                for tuple in &values.rows {
                    if let Some(max) = options.max_rows {
                        if rows.len() >= max {
                            break 'statements;
                        }
                    }
                    if rows.len() >= MAX_IMPORT_ROWS {
                        return Err(limit_exceeded("row", MAX_IMPORT_ROWS, rows.len() + 1));
                    }
                    let exprs = &tuple.content;
                    // Positional mapping needs a schema: with no
                    // columns yet, generate `Column 1..N` from this
                    // tuple (the CSV no-header convention); once
                    // columns exist, wider tuples are rejected.
                    if listed.is_none() && exprs.len() > names.len() {
                        if names.is_empty() {
                            for j in 0..exprs.len() {
                                sql_register_column(
                                    &mut names,
                                    &mut column_index,
                                    &mut rows,
                                    &format!("Column {}", j + 1),
                                )?;
                            }
                        } else {
                            return Err(RefineError::CsvParse(format!(
                                "SQL parse error: VALUES row has {} values but the table has {} columns",
                                exprs.len(),
                                names.len()
                            )));
                        }
                    }
                    if let Some(listed) = &listed {
                        if exprs.len() != listed.len() {
                            return Err(RefineError::CsvParse(format!(
                                "SQL parse error: INSERT lists {} columns but the VALUES row has {} values",
                                listed.len(),
                                exprs.len()
                            )));
                        }
                    }
                    let cells = (rows.len() + 1) as u64 * names.len() as u64;
                    if cells > MAX_TOTAL_CELLS {
                        return Err(RefineError::CsvParse(format!(
                            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {cells} cells)"
                        )));
                    }
                    let mut row = vec![CellValue::Null; names.len()];
                    match &listed {
                        Some(listed) => {
                            for (expr, &target) in exprs.iter().zip(listed.iter()) {
                                row[target] = sql_expr_to_cell(expr);
                            }
                        }
                        None => {
                            for (j, expr) in exprs.iter().enumerate() {
                                row[j] = sql_expr_to_cell(expr);
                            }
                        }
                    }
                    rows.push(row);
                }
            }
            // SET / DROP / LOCK / comments and every other statement
            // a dump may contain are ignored (documented).
            _ => {}
        }
    }

    if names.is_empty() {
        return Err(RefineError::EmptyColumnModel);
    }
    let column_model = ColumnModel::new(names)?;
    let mut grid = Grid::new(column_model);
    for row in rows {
        grid.push_row(Row::from_values(row))?;
    }
    Ok(grid)
}

/// Registers a column name for the SQL importer, returning its
/// index. New columns widen every existing row with nulls so the
/// row-width invariant holds at each step. Enforces [`MAX_COLUMNS`]
/// and [`MAX_TOTAL_CELLS`] against the prospective grid shape.
fn sql_register_column(
    names: &mut Vec<String>,
    column_index: &mut HashMap<String, usize>,
    rows: &mut [Vec<CellValue>],
    name: &str,
) -> Result<usize, RefineError> {
    if let Some(&idx) = column_index.get(name) {
        return Ok(idx);
    }
    if names.len() >= MAX_COLUMNS {
        return Err(limit_exceeded("column", MAX_COLUMNS, names.len() + 1));
    }
    let prospective = rows.len() as u64 * (names.len() + 1) as u64;
    if prospective > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {prospective} cells)"
        )));
    }
    names.push(name.to_string());
    let idx = names.len() - 1;
    column_index.insert(name.to_string(), idx);
    for row in rows.iter_mut() {
        row.push(CellValue::Null);
    }
    Ok(idx)
}

/// The last identifier part of an object name — the column name in
/// an INSERT column list — as a string. Returns `None` for
/// dialect-specific function parts, which are rejected.
fn sql_object_name_last_ident(name: &sqlparser::ast::ObjectName) -> Option<String> {
    name.0
        .iter()
        .rev()
        .find_map(|part| part.as_ident().map(|ident| ident.value.clone()))
}

/// Maps a VALUES expression to a cell: plain literals map to their
/// [`CellValue`] (see [`import_sql`]); signed numeric literals (which
/// parse as a unary operator over the literal) fold into numbers;
/// any other expression renders as its SQL text.
fn sql_expr_to_cell(expr: &sqlparser::ast::Expr) -> CellValue {
    use sqlparser::ast::{Expr, UnaryOperator, Value};
    match expr {
        Expr::Value(value) => sql_value_to_cell(&value.value),
        Expr::UnaryOp { op, expr: inner } => {
            let sign = match op {
                UnaryOperator::Minus => Some("-"),
                UnaryOperator::Plus => Some("+"),
                _ => None,
            };
            if let (Some(sign), Expr::Value(v)) = (sign, inner.as_ref()) {
                if let Value::Number(n, _) = &v.value {
                    let text = format!("{sign}{}", n);
                    return match text.parse::<f64>() {
                        Ok(f) if f.is_finite() => CellValue::Number(f),
                        _ => CellValue::string(text),
                    };
                }
            }
            CellValue::string(expr.to_string())
        }
        other => CellValue::string(other.to_string()),
    }
}

/// Maps a SQL literal to a cell value: `NULL`, booleans, numbers
/// (finite `f64` only, as in the CSV importer) and single-quoted
/// strings; every other literal renders as its SQL text.
fn sql_value_to_cell(value: &sqlparser::ast::Value) -> CellValue {
    use sqlparser::ast::Value;
    match value {
        Value::Null => CellValue::Null,
        Value::Boolean(b) => CellValue::Boolean(*b),
        Value::Number(n, _) => {
            // `n` is the literal's text (a String with default
            // features; `to_string` keeps this robust if the
            // bigdecimal feature is ever enabled workspace-wide).
            let text = n.to_string();
            match text.parse::<f64>() {
                Ok(f) if f.is_finite() => CellValue::Number(f),
                _ => CellValue::string(text),
            }
        }
        Value::SingleQuotedString(s) => CellValue::string(s.as_str()),
        other => CellValue::string(other.to_string()),
    }
}

// ----- project archive re-import (format helpers) ---------------------------

/// Path of the grid JSON entry inside a project archive.
pub const PROJECT_ARCHIVE_GRID_JSON: &str = "grid.json";
/// Path of the history JSON entry inside a project archive.
pub const PROJECT_ARCHIVE_HISTORY_JSON: &str = "history.json";
/// Path of the optional extended-data entry inside a project archive.
pub const PROJECT_ARCHIVE_EXT_DATA_JSON: &str = "ext_data.json";

/// Per-cell text budget for project archive re-import, mirroring the
/// OPFS load path's cell text cap in refiners-web: a single string,
/// error message or column name may not exceed this many bytes. The
/// input byte budget bounds the aggregate. Also reused as the default
/// response-size cap of the fetch-URL orchestrator
/// ([`crate::fetch_url`]).
pub const MAX_PROJECT_CELL_TEXT_BYTES: usize = 16 * 1024 * 1024;

/// Extracts the text entries of a project archive (`.tar.gz`) as
/// (path, content) pairs, without per-entry format detection (unlike
/// [`import_archive`], which imports each entry as data).
///
/// Budgets and safety (untrusted input): the compressed input is
/// capped by [`MAX_IMPORT_BYTES`]; the decompressed stream is capped
/// at `max_total_bytes` (gzip-bomb guard — pass [`MAX_IMPORT_BYTES`]
/// as `u64` for the standard budget); the entry count is capped by
/// [`MAX_ARCHIVE_ENTRIES`]; entry paths must pass the same
/// path-traversal checks as [`import_archive`]; non-file entries
/// (directories, symlinks) and non-UTF-8 entries are skipped.
pub fn extract_project_archive_entries(
    data: &[u8],
    max_total_bytes: u64,
) -> Result<Vec<(String, String)>, RefineError> {
    use std::io::Read;
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    let decompressed = archive_ungz_bounded(data, max_total_bytes)?;
    let mut archive = tar::Archive::new(&decompressed[..]);
    let mut seen = 0usize;
    let mut out: Vec<(String, String)> = Vec::new();
    let entries = archive.entries().map_err(|e| archive_err(e.to_string()))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| archive_err(e.to_string()))?;
        seen += 1;
        if seen > MAX_ARCHIVE_ENTRIES {
            return Err(archive_err(format!(
                "entry count exceeds the limit of {MAX_ARCHIVE_ENTRIES}"
            )));
        }
        let name = entry
            .path()
            .map_err(|e| archive_err(e.to_string()))?
            .to_string_lossy()
            .into_owned();
        if !is_safe_archive_path(&name) {
            return Err(archive_err(format!("unsafe entry path: {name:?}")));
        }
        // Only regular files are extracted: directories, symlinks and
        // other entry kinds are skipped.
        if !entry.header().entry_type().is_file() {
            continue;
        }
        // The whole decompressed stream is already capped above, so
        // reading an entry to end cannot exceed the budget.
        let est_size = (entry.size().min(decompressed.len() as u64)) as usize;
        let mut buf = Vec::with_capacity(est_size);
        entry
            .read_to_end(&mut buf)
            .map_err(|e| archive_err(format!("entry {name:?}: {e}")))?;
        // Non-UTF-8 entries are skipped like binary files.
        let Ok(text) = String::from_utf8(buf) else {
            continue;
        };
        out.push((name, text));
    }
    Ok(out)
}

/// Zero-alloc check matching `crate::value::validate_iso8601_utc`: strict
/// `YYYY-MM-DDTHH:MM:SSZ` (exactly 20 bytes) with calendar/range checks.
#[inline]
fn is_iso8601_utc(b: &[u8]) -> bool {
    if b.len() != 20 {
        return false;
    }
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'Z'
    {
        return false;
    }
    #[inline(always)]
    fn u2(b: &[u8], i: usize) -> Option<u32> {
        let d0 = b[i].wrapping_sub(b'0');
        let d1 = b[i + 1].wrapping_sub(b'0');
        if d0 > 9 || d1 > 9 {
            return None;
        }
        Some(u32::from(d0) * 10 + u32::from(d1))
    }
    let (Some(y_hi), Some(y_lo), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        u2(b, 0),
        u2(b, 2),
        u2(b, 5),
        u2(b, 8),
        u2(b, 11),
        u2(b, 14),
        u2(b, 17),
    ) else {
        return false;
    };
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return false;
    }
    let year = y_hi * 100 + y_lo;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    day >= 1 && day <= max_day
}

#[inline]
fn export_str_to_val(s: String) -> CellValue {
    if is_iso8601_utc(s.as_bytes()) {
        CellValue::Date(s)
    } else {
        CellValue::String(s)
    }
}

const JSON_WS: [bool; 256] = {
    let mut t = [false; 256];
    t[b' ' as usize] = true;
    t[b'\t' as usize] = true;
    t[b'\n' as usize] = true;
    t[b'\r' as usize] = true;
    t
};

/// Skips JSON whitespace bytes (` `, `\t`, `\n`, `\r`).
#[inline]
fn json_skip_ws(bytes: &[u8], pos: &mut usize) {
    let len = bytes.len();
    let mut i = *pos;
    while i < len && JSON_WS[bytes[i] as usize] {
        i += 1;
    }
    *pos = i;
}

/// Result of scanning a JSON string literal starting at `bytes[*pos] == b'"'`.
enum JsonStrTok<'a> {
    Plain(&'a str),
    Escaped(usize, usize),
}

/// Scans a JSON string token starting at `bytes[*pos] == b'"'`, returning
/// a zero-copy `&str` slice when unescaped or the byte bounds `[open, close]`
/// when backslash escapes are present. Returns `None` on malformed syntax.
const JSON_STR_STOP: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < 0x20 {
        t[i] = true;
        i += 1;
    }
    t[b'"' as usize] = true;
    t[b'\\' as usize] = true;
    t
};

#[inline]
fn json_scan_str<'a>(json: &'a str, bytes: &[u8], pos: &mut usize) -> Option<JsonStrTok<'a>> {
    let len = bytes.len();
    let open = *pos;
    if open >= len || bytes[open] != b'"' {
        return None;
    }
    let start = open + 1;
    let mut i = start;
    // Fast path for unescaped strings (the common case in exported grid.json).
    while i < len && !JSON_STR_STOP[bytes[i] as usize] {
        i += 1;
    }
    if i < len && bytes[i] == b'"' {
        *pos = i + 1;
        return Some(JsonStrTok::Plain(&json[start..i]));
    }
    while i < len {
        let b = bytes[i];
        if b == b'"' {
            *pos = i + 1;
            return Some(JsonStrTok::Escaped(open, i));
        }
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b < 0x20 {
            return None;
        }
        i += 1;
    }
    None
}

/// Finds the exclusive end offset of a balanced JSON object starting at
/// `bytes[start] == b'{'`, respecting string literals/escapes and capping
/// nesting depth at 128 (matching serde_json).
fn json_scan_obj_end(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    if start >= len || bytes[start] != b'{' {
        return None;
    }
    let mut i = start + 1;
    let mut depth = 1usize;
    let mut in_str = false;
    while i < len {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            } else if b < 0x20 {
                return None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > 128 {
                    return None;
                }
            }
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return if b == b'}' { Some(i + 1) } else { None };
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Parses a single JSON non-negative integer token as `usize` without leading
/// zeros (except `"0"`). Returns `None` on invalid syntax or overflow.
#[inline]
fn json_scan_usize(bytes: &[u8], pos: &mut usize) -> Option<usize> {
    let len = bytes.len();
    let start = *pos;
    if start >= len {
        return None;
    }
    let d0 = bytes[start].wrapping_sub(b'0');
    if d0 > 9 {
        return None;
    }
    if d0 == 0 {
        let next = start + 1;
        if next < len
            && (bytes[next].is_ascii_digit()
                || matches!(bytes[next], b'.' | b'e' | b'E' | b'-' | b'+'))
        {
            return None;
        }
        *pos = next;
        return Some(0);
    }
    let mut acc = usize::from(d0);
    let mut i = start + 1;
    while i < len {
        let b = bytes[i];
        let d = b.wrapping_sub(b'0');
        if d <= 9 {
            acc = acc.checked_mul(10)?.checked_add(usize::from(d))?;
            i += 1;
        } else if matches!(b, b'.' | b'e' | b'E' | b'-' | b'+') {
            return None;
        } else {
            break;
        }
    }
    *pos = i;
    Some(acc)
}

/// Parses a single JSON number token starting at `pos` in one pass for short
/// integers and simple decimals, falling back to `serde_json::Number` for
/// exponents / long integers / unusual syntax.
#[inline]
fn json_scan_num(
    json: &str,
    bytes: &[u8],
    pos: &mut usize,
) -> Option<Result<f64, ()>> {
    const POW10: [f64; 15] = [
        1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14,
    ];
    let len = bytes.len();
    let start = *pos;
    let mut i = start;
    if i >= len {
        return None;
    }
    let neg = if bytes[i] == b'-' {
        i += 1;
        true
    } else {
        false
    };
    let d_start = i;
    if i < len {
        let d0 = bytes[i].wrapping_sub(b'0');
        if d0 <= 9 {
            let mut acc = u64::from(d0);
            let mut digits = 1usize;
            let mut dot_pos: Option<usize> = None;
            let mut simple = true;
            i += 1;
            while i < len {
                let b = bytes[i];
                let d = b.wrapping_sub(b'0');
                if d <= 9 {
                    digits += 1;
                    if digits > 15 {
                        simple = false;
                        i += 1;
                        break;
                    }
                    acc = acc * 10 + u64::from(d);
                    i += 1;
                } else if b == b'.' {
                    if dot_pos.is_some() || (i - d_start > 1 && d0 == 0) {
                        simple = false;
                        i += 1;
                        break;
                    }
                    dot_pos = Some(i);
                    i += 1;
                } else if matches!(b, b'e' | b'E' | b'-' | b'+') {
                    simple = false;
                    i += 1;
                    break;
                } else {
                    break;
                }
            }
            if simple {
                let num = match dot_pos {
                    None => {
                        if digits > 1 && d0 == 0 {
                            None
                        } else {
                            Some(acc as f64)
                        }
                    }
                    Some(dp) => {
                        let frac_len = i - dp - 1;
                        if frac_len == 0 || frac_len >= POW10.len() {
                            None
                        } else {
                            Some((acc as f64) / POW10[frac_len])
                        }
                    }
                };
                if let Some(n) = num {
                    *pos = i;
                    return Some(Ok(if neg { -n } else { n }));
                }
            }
        }
    }
    // Fallback: advance over remaining number characters and use serde_json.
    while i < len {
        let b = bytes[i];
        if b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E') {
            i += 1;
        } else {
            break;
        }
    }
    if i == start {
        return None;
    }
    let tok = &json[start..i];
    let n: serde_json::Number = serde_json::from_str(tok).ok()?;
    *pos = i;
    Some(n.as_f64().ok_or(()))
}

/// Fast single-pass streaming parser for project archive `grid.json`.
/// Avoids allocating `serde_json::Value` DOM trees, per-row `IndexMap`s,
/// duplicate column-name keys, per-cell error context strings, and
/// `InvalidDate` error allocations.
///
/// Returns `Ok(Some(grid))` on success, `Ok(None)` to delegate to
/// `parse_proj_grid_dom` (escaped/duplicate row-0 keys or syntax errors so
/// canonical `serde_json` errors and semantics are preserved), or `Err(e)` on
/// budget/schema/cell-validation failures.
fn parse_proj_grid_fast(json: &str) -> Result<Option<Grid>, RefineError> {
    let bytes = json.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    json_skip_ws(bytes, &mut pos);
    if pos >= len || bytes[pos] != b'[' {
        return Ok(None);
    }
    pos += 1;
    json_skip_ws(bytes, &mut pos);
    if pos >= len {
        return Ok(None);
    }
    if bytes[pos] == b']' {
        pos += 1;
        json_skip_ws(bytes, &mut pos);
        if pos != len {
            return Ok(None);
        }
        return Err(archive_err(
            "grid.json: empty row array carries no column names".to_string(),
        ));
    }
    if bytes[pos] != b'{' {
        return Ok(None);
    }

    // Parse row 0 to discover columns in document order without duplicates.
    let row0_start = pos;
    pos += 1;
    let mut names: Vec<String> = Vec::new();
    let mut col_idx: HashMap<&str, usize> = HashMap::new();
    let mut row0_cells: Vec<Cell> = Vec::new();
    let mut row0_flagged = false;
    let mut row0_starred = false;

    json_skip_ws(bytes, &mut pos);
    if pos < len && bytes[pos] == b'}' {
        return Err(RefineError::EmptyColumnModel);
    }
    loop {
        json_skip_ws(bytes, &mut pos);
        let key = match json_scan_str(json, bytes, &mut pos) {
            Some(JsonStrTok::Plain(k)) => k,
            _ => return Ok(None),
        };
        json_skip_ws(bytes, &mut pos);
        if pos >= len || bytes[pos] != b':' {
            return Ok(None);
        }
        pos += 1;
        json_skip_ws(bytes, &mut pos);
        if is_reserved_row_key(key) {
            let Some(b) = parse_json_bool(bytes, &mut pos) else {
                // Non-boolean value or syntax error: verify it is valid JSON value via DOM.
                return Ok(None);
            };
            if key == "flagged" {
                row0_flagged = b;
            } else {
                row0_starred = b;
            }
        } else {
            if col_idx.contains_key(key) {
                // Duplicate key in row 0: fall back to DOM for last-key-wins parity.
                return Ok(None);
            }
            if names.len() >= MAX_COLUMNS {
                return Err(limit_exceeded("column", MAX_COLUMNS, names.len() + 1));
            }
            let idx = names.len();
            col_idx.insert(key, idx);
            let cell = match parse_json_cell_fast(json, bytes, &mut pos, 0, key)? {
                Some(c) => c,
                None => return Ok(None),
            };
            names.push(key.to_owned());
            row0_cells.push(cell);
        }
        json_skip_ws(bytes, &mut pos);
        if pos >= len {
            return Ok(None);
        }
        match bytes[pos] {
            b',' => pos += 1,
            b'}' => {
                pos += 1;
                break;
            }
            _ => return Ok(None),
        }
    }

    if names.is_empty() {
        return Err(RefineError::EmptyColumnModel);
    }
    let width = names.len();
    let row_cap = (MAX_TOTAL_CELLS / width as u64)
        .min(MAX_IMPORT_ROWS as u64)
        .min(usize::MAX as u64) as usize;
    if 1 > row_cap {
        let total_cells = width as u64;
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {total_cells} cells)"
        )));
    }

    let est_row_bytes = (pos - row0_start).max(width.saturating_mul(4)).max(16);
    let est_rows = (len.saturating_sub(row0_start) / est_row_bytes)
        .saturating_add(1)
        .min(row_cap);
    let mut rows: Vec<Row> = Vec::with_capacity(est_rows);
    let mut row0 = Row::new(row0_cells);
    if row0_flagged {
        row0.set_flagged(true);
    }
    if row0_starred {
        row0.set_starred(true);
    }
    rows.push(row0);

    // Precompute exact pretty-printed key prefixes (`    "<name>": `) for
    // zero-scan column-order matching on refiners-export output.
    let pred_prefixes: Vec<Vec<u8>> = names
        .iter()
        .map(|name| {
            let mut p = Vec::with_capacity(name.len() + 8);
            p.extend_from_slice(b"    \"");
            p.extend_from_slice(name.as_bytes());
            p.extend_from_slice(b"\": ");
            p
        })
        .collect();

    // Parse remaining rows with column-order prediction (zero HashMap lookups
    // when rows emit keys in column order, which refiners-export always does).
    loop {
        json_skip_ws(bytes, &mut pos);
        if pos >= len {
            return Ok(None);
        }
        match bytes[pos] {
            b',' => pos += 1,
            b']' => {
                pos += 1;
                break;
            }
            _ => return Ok(None),
        }
        json_skip_ws(bytes, &mut pos);
        if pos >= len || bytes[pos] != b'{' {
            return Ok(None);
        }
        let row_idx = rows.len();
        if row_idx >= row_cap {
            if row_idx >= MAX_IMPORT_ROWS {
                return Err(limit_exceeded("row", MAX_IMPORT_ROWS, row_idx + 1));
            }
            let total_cells = (row_idx + 1) as u64 * width as u64;
            return Err(RefineError::CsvParse(format!(
                "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {total_cells} cells)"
            )));
        }
        pos += 1;

        let mut cells: Vec<Cell> = Vec::with_capacity(width);
        let mut flagged = false;
        let mut starred = false;
        let mut pred_col = 0usize;
        let mut padded = false;

        if pos < len && bytes[pos] == b'\n' {
            pos += 1;
        } else {
            json_skip_ws(bytes, &mut pos);
            if pos < len && bytes[pos] == b'}' {
                pos += 1;
                cells.resize_with(width, Cell::null);
                rows.push(Row::new(cells));
                continue;
            }
        }
        loop {
            if !padded && pred_col < width {
                let prefix = &pred_prefixes[pred_col];
                if bytes[pos..].starts_with(prefix) {
                    pos += prefix.len();
                    let col_name = &names[pred_col];
                    let cell = match parse_json_cell_fast(json, bytes, &mut pos, row_idx, col_name)? {
                        Some(c) => c,
                        None => return Ok(None),
                    };
                    cells.push(cell);
                    pred_col += 1;
                    if pos < len && bytes[pos] == b',' {
                        pos += 1;
                        if pos < len && bytes[pos] == b'\n' {
                            pos += 1;
                        }
                        continue;
                    }
                    if pos < len && bytes[pos] == b'\n' {
                        pos += 1;
                        if bytes[pos..].starts_with(b"  }") {
                            pos += 3;
                            break;
                        }
                    }
                    json_skip_ws(bytes, &mut pos);
                    if pos >= len {
                        return Ok(None);
                    }
                    match bytes[pos] {
                        b',' => pos += 1,
                        b'}' => {
                            pos += 1;
                            break;
                        }
                        _ => return Ok(None),
                    }
                    continue;
                }
            }

            json_skip_ws(bytes, &mut pos);
            let key_owned: String;
            let key: &str = match json_scan_str(json, bytes, &mut pos) {
                Some(JsonStrTok::Plain(k)) => k,
                Some(JsonStrTok::Escaped(open, close)) => {
                    let Ok(s) = serde_json::from_str::<String>(&json[open..=close]) else {
                        return Ok(None);
                    };
                    key_owned = s;
                    &key_owned
                }
                None => return Ok(None),
            };
            json_skip_ws(bytes, &mut pos);
            if pos >= len || bytes[pos] != b':' {
                return Ok(None);
            }
            pos += 1;
            json_skip_ws(bytes, &mut pos);

            // Fast path: key matches the predicted next column name in order.
            if !padded && pred_col < width && key == names[pred_col] {
                let cell = match parse_json_cell_fast(json, bytes, &mut pos, row_idx, key)? {
                    Some(c) => c,
                    None => return Ok(None),
                };
                cells.push(cell);
                pred_col += 1;
            } else if is_reserved_row_key(key) {
                let Some(b) = parse_json_bool(bytes, &mut pos) else {
                    return Ok(None);
                };
                if key == "flagged" {
                    flagged = b;
                } else {
                    starred = b;
                }
            } else {
                let Some(&idx) = col_idx.get(key) else {
                    return Err(archive_err(format!(
                        "grid.json: row {row_idx} has unknown column {key:?}"
                    )));
                };
                if !padded {
                    cells.resize_with(width, Cell::null);
                    padded = true;
                }
                let cell = match parse_json_cell_fast(json, bytes, &mut pos, row_idx, key)? {
                    Some(c) => c,
                    None => return Ok(None),
                };
                cells[idx] = cell;
            }

            json_skip_ws(bytes, &mut pos);
            if pos >= len {
                return Ok(None);
            }
            match bytes[pos] {
                b',' => pos += 1,
                b'}' => {
                    pos += 1;
                    break;
                }
                _ => return Ok(None),
            }
        }
        if !padded && cells.len() < width {
            cells.resize_with(width, Cell::null);
        }
        let mut row = Row::new(cells);
        if flagged {
            row.set_flagged(true);
        }
        if starred {
            row.set_starred(true);
        }
        rows.push(row);
    }

    json_skip_ws(bytes, &mut pos);
    if pos != len {
        return Ok(None);
    }
    let column_model = ColumnModel::new(names)?;
    Grid::with_rows(column_model, rows).map(Some)
}

#[inline]
fn parse_json_bool(bytes: &[u8], pos: &mut usize) -> Option<bool> {
    let rem = &bytes[*pos..];
    if rem.starts_with(b"true") {
        *pos += 4;
        Some(true)
    } else if rem.starts_with(b"false") {
        *pos += 5;
        Some(false)
    } else {
        None
    }
}

/// Parses one JSON cell value in `parse_proj_grid_fast`. Returns `Ok(None)`
/// on malformed syntax so the caller can delegate to `parse_proj_grid_dom`.
#[inline]
fn parse_json_cell_fast(
    json: &str,
    bytes: &[u8],
    pos: &mut usize,
    row_idx: usize,
    col_name: &str,
) -> Result<Option<Cell>, RefineError> {
    let i = *pos;
    if i >= bytes.len() {
        return Ok(None);
    }
    match bytes[i] {
        b'"' => {
            let s = match json_scan_str(json, bytes, pos) {
                Some(JsonStrTok::Plain(raw)) => {
                    if raw.len() > MAX_PROJECT_CELL_TEXT_BYTES {
                        return Err(archive_err(format!(
                            "grid.json: row {row_idx} column {col_name:?}: string of {} bytes exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte cell text budget",
                            raw.len()
                        )));
                    }
                    raw.to_owned()
                }
                Some(JsonStrTok::Escaped(open, close)) => {
                    let Ok(unesc) = serde_json::from_str::<String>(&json[open..=close]) else {
                        return Ok(None);
                    };
                    if unesc.len() > MAX_PROJECT_CELL_TEXT_BYTES {
                        return Err(archive_err(format!(
                            "grid.json: row {row_idx} column {col_name:?}: string of {} bytes exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte cell text budget",
                            unesc.len()
                        )));
                    }
                    unesc
                }
                None => return Ok(None),
            };
            Ok(Some(Cell::new(export_str_to_val(s))))
        }
        b'n' => {
            if bytes[i..].starts_with(b"null") {
                *pos = i + 4;
                Ok(Some(Cell::null()))
            } else {
                Ok(None)
            }
        }
        b't' => {
            if bytes[i..].starts_with(b"true") {
                *pos = i + 4;
                Ok(Some(Cell::new(CellValue::Boolean(true))))
            } else {
                Ok(None)
            }
        }
        b'f' => {
            if bytes[i..].starts_with(b"false") {
                *pos = i + 5;
                Ok(Some(Cell::new(CellValue::Boolean(false))))
            } else {
                Ok(None)
            }
        }
        b'-' | b'0'..=b'9' => match json_scan_num(json, bytes, pos) {
            Some(Ok(n)) => Ok(Some(Cell::new(CellValue::Number(n)))),
            Some(Err(())) => Err(archive_err(format!(
                "grid.json: row {row_idx} column {col_name:?}: number is not representable as f64"
            ))),
            None => Ok(None),
        },
        b'{' => {
            let Some(end) = json_scan_obj_end(bytes, i) else {
                return Ok(None);
            };
            let Ok(obj_val) = serde_json::from_str::<serde_json::Value>(&json[i..end]) else {
                return Ok(None);
            };
            *pos = end;
            let cell = parse_project_cell(&obj_val, row_idx, col_name)?;
            Ok(Some(cell))
        }
        b'[' => Err(archive_err(format!(
            "grid.json: row {row_idx} column {col_name:?}: array cell value"
        ))),
        _ => Ok(None),
    }
}

/// Parses the `grid.json` entry of a project archive back into a
/// [`Grid`]. The shape is the JSON exporter's row array: one object
/// per row keyed by column name in grid column order; a cell carrying
/// recon serializes as `{"v": <value>, "r": <recon JSON>}`; an error
/// value as `{"error": "<message>"}`.
///
/// Columns are taken from the first row's keys, in order (the
/// `preserve_order` feature keeps the exported column order); later
/// rows may omit keys (read as null) but may not introduce unknown
/// ones. See the module docs for the format's documented round-trip
/// limitations (key column index and mode are not stored; ISO-looking
/// strings re-import as dates; an empty row array carries no column
/// names and is rejected).
///
/// # Reserved row keys: `flagged` / `starred`
///
/// The exporter emits row flag/star state as extra row-object keys
/// `"flagged": true` / `"starred": true` (boolean, only when true, so
/// unflagged grids stay byte-identical). These keys are RESERVED
/// metadata on parse: they are never treated as column names, are
/// exempt from the unknown-column check, and read back into
/// [`Row::set_flagged`] / [`Row::set_starred`]. A non-boolean value
/// under a reserved key is rejected — that is the collision case of a
/// column literally named `flagged`/`starred`, which **does not
/// round-trip** in this row-object shape (ruling: reserve on parse;
/// rename such columns). `parse_project_old_grid` inherits all of
/// this by delegation.
pub fn parse_project_grid_json(json: &str) -> Result<Grid, RefineError> {
    if json.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, json.len()));
    }
    if let Some(grid) = parse_proj_grid_fast(json)? {
        return Ok(grid);
    }
    parse_proj_grid_dom(json)
}

/// DOM fallback for `parse_project_grid_json` (handles escaped/duplicate row-0
/// keys and produces canonical `serde_json` syntax errors). Takes ownership of
/// cell strings instead of cloning them.
fn parse_proj_grid_dom(json: &str) -> Result<Grid, RefineError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| archive_err(format!("grid.json: {e}")))?;
    let serde_json::Value::Array(arr) = value else {
        return Err(archive_err(
            "grid.json: top level is not an array".to_string(),
        ));
    };
    if arr.len() > MAX_IMPORT_ROWS {
        return Err(limit_exceeded("row", MAX_IMPORT_ROWS, arr.len()));
    }
    // Columns come from the first row's keys, in order, excluding the
    // reserved row-metadata keys.
    let first = arr.first().ok_or_else(|| {
        archive_err("grid.json: empty row array carries no column names".to_string())
    })?;
    let first_obj = first
        .as_object()
        .ok_or_else(|| archive_err("grid.json: row 0 is not an object".to_string()))?;
    let names: Vec<String> = first_obj
        .keys()
        .filter(|k| !is_reserved_row_key(k))
        .cloned()
        .collect();
    if names.len() > MAX_COLUMNS {
        return Err(limit_exceeded("column", MAX_COLUMNS, names.len()));
    }
    if names.is_empty() {
        return Err(RefineError::EmptyColumnModel);
    }
    let column_index: HashMap<String, usize> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.clone(), i))
        .collect();
    let total_cells = arr.len() as u64 * names.len() as u64;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(RefineError::CsvParse(format!(
            "import exceeds the total cell limit of {MAX_TOTAL_CELLS} (would pad to {total_cells} cells)"
        )));
    }
    let width = names.len();
    let mut rows: Vec<Row> = Vec::with_capacity(arr.len());
    for (i, item) in arr.into_iter().enumerate() {
        let serde_json::Value::Object(obj) = item else {
            return Err(archive_err(format!("grid.json: row {i} is not an object")));
        };
        let mut cells: Vec<Cell> = Vec::with_capacity(width);
        cells.resize_with(width, Cell::null);
        let mut flagged = false;
        let mut starred = false;
        for (key, val) in obj {
            if is_reserved_row_key(&key) {
                let Some(b) = val.as_bool() else {
                    return Err(archive_err(format!(
                        "grid.json: row {i} has non-boolean reserved key {key:?}; columns named \"flagged\"/\"starred\" do not round-trip in the archive row-object shape (rename the column)"
                    )));
                };
                if key == "flagged" {
                    flagged = b;
                } else {
                    starred = b;
                }
                continue;
            }
            let Some(&idx) = column_index.get(&key) else {
                return Err(archive_err(format!(
                    "grid.json: row {i} has unknown column {key:?}"
                )));
            };
            cells[idx] = match val {
                serde_json::Value::Null => Cell::null(),
                serde_json::Value::Bool(b) => Cell::new(CellValue::Boolean(b)),
                serde_json::Value::Number(n) => {
                    let f = n.as_f64().ok_or_else(|| {
                        archive_err(format!(
                            "grid.json: row {i} column {key:?}: number is not representable as f64"
                        ))
                    })?;
                    Cell::new(CellValue::Number(f))
                }
                serde_json::Value::String(s) => {
                    if s.len() > MAX_PROJECT_CELL_TEXT_BYTES {
                        return Err(archive_err(format!(
                            "grid.json: row {i} column {key:?}: string of {} bytes exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte cell text budget",
                            s.len()
                        )));
                    }
                    Cell::new(export_str_to_val(s))
                }
                other => parse_project_cell(&other, i, &key)?,
            };
        }
        let mut row = Row::new(cells);
        if flagged {
            row.set_flagged(true);
        }
        if starred {
            row.set_starred(true);
        }
        rows.push(row);
    }
    let column_model = ColumnModel::new(names)?;
    Grid::with_rows(column_model, rows)
}

/// The row-object keys reserved for row metadata (flag/star state) in
/// the project grid shape. They are never column names on parse.
fn is_reserved_row_key(key: &str) -> bool {
    key == "flagged" || key == "starred"
}

/// Parses one cell of the project `grid.json` shape: a bare value, an
/// `{"error": msg}` object, or a `{"v": value, "r": recon}` wrapper.
fn parse_project_cell(
    v: &serde_json::Value,
    row: usize,
    column: &str,
) -> Result<Cell, RefineError> {
    parse_cell_with_ctx(v, &format!("grid.json: row {row} column {column:?}"))
}

/// Parses one cell of the project-archive cell shape — a bare value,
/// an `{"error": msg}` object, a `{"v": value}` wrapper (the shape
/// refiners-export's append_rows emission writes for every cell), or a
/// `{"v": value, "r": recon}` wrapper — with `ctx` prefixing every
/// error message. Shared by the `grid.json` parser
/// ([`parse_project_cell`]) and the `history.json` `append_rows`
/// parser.
fn parse_cell_with_ctx(v: &serde_json::Value, ctx: &str) -> Result<Cell, RefineError> {
    if let serde_json::Value::Object(obj) = v {
        if let Some(r) = obj.get("r") {
            // Recon wrapper: {"v": <value>, "r": <recon JSON>}.
            let value = match obj.get("v") {
                Some(inner) => parse_export_value(inner, ctx)?,
                None => return Err(archive_err(format!("{ctx}: recon wrapper without 'v'"))),
            };
            let recon = Recon::from_json(r)
                .map_err(|e| archive_err(format!("{ctx}: invalid recon JSON: {e}")))?;
            let mut cell = Cell::new(value);
            cell.set_recon(Some(recon));
            return Ok(cell);
        }
        // Value wrapper without recon: {"v": <value>}. refiners-export's
        // append_rows emission writes every cell in this shape (with
        // "r" added when the cell carries recon), while the grid.json
        // emitter writes recon-less cells as bare values — so the
        // parser accepts both. An "error" object keeps its existing
        // meaning (falls through to parse_export_value below).
        if obj.get("error").is_none() {
            if let Some(inner) = obj.get("v") {
                return Ok(Cell::new(parse_export_value(inner, ctx)?));
            }
        }
    }
    Ok(Cell::new(parse_export_value(v, ctx)?))
}

/// Parses one bare cell value of the JSON exporter's mapping (shared
/// by the project `grid.json` parser and the `history.json` operation
/// parser): null, boolean, number, string (with the documented
/// ISO-date detection), or an `{"error": msg}` object. `ctx` prefixes
/// every error message (e.g. `grid.json: row 0 column "a"`).
fn parse_export_value(v: &serde_json::Value, ctx: &str) -> Result<CellValue, RefineError> {
    match v {
        serde_json::Value::Null => Ok(CellValue::Null),
        serde_json::Value::Bool(b) => Ok(CellValue::Boolean(*b)),
        serde_json::Value::Number(n) => n
            .as_f64()
            .map(CellValue::Number)
            .ok_or_else(|| archive_err(format!("{ctx}: number is not representable as f64"))),
        serde_json::Value::String(s) => {
            if s.len() > MAX_PROJECT_CELL_TEXT_BYTES {
                return Err(archive_err(format!(
                    "{ctx}: string of {} bytes exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte cell text budget",
                    s.len()
                )));
            }
            // Date/string ambiguity (documented in the module docs): a
            // canonical ISO-8601 UTC string parses as a date, anything
            // else as a plain string — the same choice the OPFS history
            // parser in refiners-web makes for this shape.
            Ok(export_str_to_val(s.clone()))
        }
        serde_json::Value::Object(obj) => match obj.get("error") {
            Some(serde_json::Value::String(msg)) => {
                if msg.len() > MAX_PROJECT_CELL_TEXT_BYTES {
                    return Err(archive_err(format!(
                        "{ctx}: error message exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte cell text budget"
                    )));
                }
                Ok(CellValue::Error(msg.clone()))
            }
            _ => Err(archive_err(format!(
                "{ctx}: object cell value without an 'error' string"
            ))),
        },
        serde_json::Value::Array(_) => {
            Err(archive_err(format!("{ctx}: array cell value")))
        }
    }
}

/// Applies the `ext_data.json` entry of a project archive to an
/// already-parsed grid. The entry is a matrix matching the grid's
/// shape where entry (i, j) is the [`CellExtData::to_json`] shape of
/// the cell at (i, j) or null. The whole shape and every entry are
/// validated before any cell is mutated (untrusted input), so a
/// failure leaves the grid untouched. Archives without the entry
/// (ext-data-free) simply never call this.
pub fn apply_project_ext_data_json(
    grid: &mut Grid,
    json: &str,
) -> Result<(), RefineError> {
    if json.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, json.len()));
    }
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| archive_err(format!("ext_data.json: {e}")))?;
    let matrix = value
        .as_array()
        .ok_or_else(|| archive_err("ext_data.json: top level is not an array".to_string()))?;
    if matrix.len() != grid.len() {
        return Err(archive_err(format!(
            "ext_data.json: matrix has {} rows, expected {}",
            matrix.len(),
            grid.len()
        )));
    }
    let width = grid.column_model().len();
    // Validate the shape and parse every entry before mutating.
    let mut parsed: Vec<Vec<Option<CellExtData>>> = Vec::with_capacity(matrix.len());
    for (i, row) in matrix.iter().enumerate() {
        let cells = row
            .as_array()
            .ok_or_else(|| archive_err(format!("ext_data.json: row {i} is not an array")))?;
        if cells.len() != width {
            return Err(archive_err(format!(
                "ext_data.json: row {i} has {} entries, expected {width}",
                cells.len()
            )));
        }
        let mut parsed_row: Vec<Option<CellExtData>> = Vec::with_capacity(cells.len());
        for (j, cell) in cells.iter().enumerate() {
            match cell {
                serde_json::Value::Null => parsed_row.push(None),
                other => parsed_row.push(Some(CellExtData::from_json(other).map_err(|e| {
                    archive_err(format!("ext_data.json: row {i} column {j}: {e}"))
                })?)),
            }
        }
        parsed.push(parsed_row);
    }
    for (i, row) in parsed.into_iter().enumerate() {
        let grid_row = grid.row_mut(i)?;
        for (j, ext) in row.into_iter().enumerate() {
            if let Some(ext) = ext {
                // Bounds were validated above; the grid's rows are
                // full-width by invariant.
                if let Some(cell) = grid_row.get_mut(j) {
                    cell.set_ext_data(Some(ext));
                }
            }
        }
    }
    Ok(())
}

// ----- project archive re-import (history log) ------------------------------

/// Maximum number of operations accepted in one `history.json` branch
/// (judgment-call budget, mirroring the OPFS load path in refiners-web:
/// far beyond any interactive session; the input byte budget bounds
/// the total work regardless).
pub const MAX_PROJECT_HISTORY_OPS: usize = 100_000;

/// Sanity cap for row indices and row-counted arrays in
/// `history.json`. Row indices are checked against a parse-time
/// *bound* — the loaded grid's row count plus every row appended by
/// `append_rows` operations in the same log (see
/// `history_check_row`) — and this cap bounds that bound, so
/// absurd values fail early with a clear error. The exact validity
/// of every index is validated by [`restore_project_history`]'s
/// replay regardless.
pub const MAX_HISTORY_ROW_INDEX: usize = 100_000_000;

/// The parsed operation log of a project archive's `history.json`:
/// the undo branch (oldest first) and the redo branch (in
/// [`History::future`] vec order — the last entry is redone first).
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectHistoryLog {
    /// The applied operations, oldest first.
    pub past: Vec<Operation>,
    /// The undone operations, in [`History::future`] vec order.
    pub future: Vec<Operation>,
}

/// Error helper for `history.json` failures.
fn history_err(msg: String) -> RefineError {
    archive_err(format!("history.json: {msg}"))
}

/// Error helper for field-shape failures inside `history.json`.
fn hist_inv(what: &str) -> RefineError {
    history_err(format!("invalid history: {what}"))
}

fn history_as_object<'a>(
    v: &'a serde_json::Value,
    what: &str,
) -> Result<&'a serde_json::Map<String, serde_json::Value>, RefineError> {
    v.as_object()
        .ok_or_else(|| hist_inv(&format!("{what} is not an object")))
}

fn history_get<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a serde_json::Value, RefineError> {
    obj.get(key)
        .ok_or_else(|| hist_inv(&format!("missing field '{key}'")))
}

fn history_get_usize(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<usize, RefineError> {
    history_get(obj, key)?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| hist_inv(&format!("field '{key}' is not a non-negative integer")))
}

/// Reads a boolean history field.
fn history_get_bool(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<bool, RefineError> {
    history_get(obj, key)?
        .as_bool()
        .ok_or_else(|| hist_inv(&format!("field '{key}' is not a boolean")))
}

/// Parses an optional parallel boolean array of an operation entry
/// (the append_rows "flagged"/"starred" arrays): absent means None
/// (skip-when-none convention); present must be an array of booleans
/// with exactly `expected_len` entries (one per appended row).
fn parse_optional_flag_array(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    expected_len: usize,
) -> Result<Option<Vec<bool>>, RefineError> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv(&format!("'{key}' is not an array")))?;
    if arr.len() != expected_len {
        return Err(hist_inv(&format!(
            "'{key}' has {} entries, expected {expected_len} (one per appended row)",
            arr.len()
        )));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        out.push(item.as_bool().ok_or_else(|| {
            hist_inv(&format!("'{key}' entry {i} is not a boolean"))
        })?);
    }
    Ok(Some(out))
}

fn history_get_str<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a str, RefineError> {
    history_get(obj, key)?
        .as_str()
        .ok_or_else(|| hist_inv(&format!("field '{key}' is not a string")))
}

/// Checks a row index against the parse-time row bound: the loaded
/// grid's row count plus every row appended by `append_rows`
/// operations in the same log. The loaded grid's row count alone is
/// not an upper bound, because operations can reference rows
/// appended by other operations — a future-branch edit can target
/// rows a future-branch append adds (the future branch holds undone
/// operations whose effects are not in the loaded grid). The bound
/// is still only a bound: the exact validity of each index is
/// validated by [`restore_project_history`]'s replay, which applies
/// and reverts every operation against the actual grid states.
fn history_check_row(row: usize, row_bound: usize) -> Result<(), RefineError> {
    if row >= row_bound {
        return Err(hist_inv(&format!(
            "row index {row} out of bounds for {row_bound} rows"
        )));
    }
    Ok(())
}

/// Pre-scans a raw history branch for `append_rows` operations and
/// returns the total number of rows they declare (saturating at
/// [`MAX_HISTORY_ROW_INDEX`]). Used to compute the parse-time row
/// bound before the branches are parsed in full; malformed
/// `append_rows` operations count as 0 here and are rejected by the
/// full parse anyway, so the pre-scan can only ever loosen the bound
/// for inputs the replay re-validates exactly.
fn history_appended_rows(v: &serde_json::Value) -> usize {
    let Some(arr) = v.as_array() else {
        return 0;
    };
    let mut total = 0usize;
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("op").and_then(|o| o.as_str()) != Some("append_rows") {
            continue;
        }
        let declared = obj
            .get("rows")
            .and_then(|r| r.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        total = total.saturating_add(declared).min(MAX_HISTORY_ROW_INDEX);
    }
    total
}

/// Sanity-caps a column index. The exact bounds are validated by the
/// [`restore_project_history`] replay — column operations change the
/// column count over time, so an operation's column index is not
/// necessarily valid against the *final* grid.
fn history_check_column(col: usize) -> Result<(), RefineError> {
    if col >= MAX_COLUMNS {
        return Err(hist_inv(&format!(
            "column index {col} exceeds the {MAX_COLUMNS}-column budget"
        )));
    }
    Ok(())
}

/// Checks a text field (column name, service URL) against the cell
/// text budget.
fn history_check_text(text: &str, what: &str) -> Result<(), RefineError> {
    if text.len() > MAX_PROJECT_CELL_TEXT_BYTES {
        return Err(hist_inv(&format!(
            "{what} of {} bytes exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte budget",
            text.len()
        )));
    }
    Ok(())
}

/// Parses a recon field: JSON null clears the recon data, anything
/// else must parse via [`Recon::from_json`] (which enforces the recon
/// invariants, so malicious recon JSON is rejected here).
fn history_parse_recon(v: &serde_json::Value) -> Result<Option<Recon>, RefineError> {
    match v {
        serde_json::Value::Null => Ok(None),
        other => Recon::from_json(other)
            .map(Some)
            .map_err(|e| hist_inv(&format!("invalid recon JSON: {e}"))),
    }
}

/// Parses an optional recon field (`old_recon`): absent means no
/// prior recon data.
fn history_parse_optional_recon(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<Recon>, RefineError> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => history_parse_recon(v),
    }
}

/// Parses an optional `old_ext_data` field (`{"entries": […]}`),
/// with the same 1000-entry budget as the OPFS load path in
/// refiners-web. Missing key or null yields None.
fn history_parse_optional_ext_data(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<CellExtData>, RefineError> {
    match obj.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => {
            if let Some(entries) = v.get("entries").and_then(|e| e.as_array()) {
                if entries.len() > 1000 {
                    return Err(hist_inv(&format!(
                        "'{key}.entries' exceeds the 1000 entry budget"
                    )));
                }
            }
            CellExtData::from_json(v)
                .map(Some)
                .map_err(|e| hist_inv(&format!("invalid ext data JSON: {e}")))
        }
    }
}

/// Parses the `changes` array of a `mass_edit` operation.
fn parse_project_cell_changes(
    v: &serde_json::Value,
    row_bound: usize,
) -> Result<Vec<CellChange>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'changes' is not an array"))?;
    // A mass edit touches each row at most once in practice; the cap
    // bounds the work for malicious input.
    if arr.len() > row_bound {
        return Err(hist_inv(&format!(
            "{} cell changes exceed the {row_bound} row budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|c| {
            let obj = history_as_object(c, "cell change")?;
            let row = history_get_usize(obj, "row")?;
            history_check_row(row, row_bound)?;
            let old = parse_export_value(
                history_get(obj, "old")?,
                "history.json: mass_edit change 'old'",
            )?;
            let new = parse_export_value(
                history_get(obj, "new")?,
                "history.json: mass_edit change 'new'",
            )?;
            let old_recon = history_parse_optional_recon(obj, "old_recon")?;
            let old_ext_data = history_parse_optional_ext_data(obj, "old_ext_data")?;
            Ok(CellChange {
                row,
                old,
                new,
                old_recon,
                old_ext_data,
            })
        })
        .collect()
}

/// Parses the `changes` array of a `mass_set_recon` operation.
fn parse_project_recon_changes(
    v: &serde_json::Value,
    row_bound: usize,
) -> Result<Vec<ReconChange>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'changes' is not an array"))?;
    if arr.len() > row_bound {
        return Err(hist_inv(&format!(
            "{} recon changes exceed the {row_bound} row budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|c| {
            let obj = history_as_object(c, "recon change")?;
            let row = history_get_usize(obj, "row")?;
            history_check_row(row, row_bound)?;
            let old = history_parse_recon(history_get(obj, "old")?)?;
            let new = history_parse_recon(history_get(obj, "new")?)?;
            Ok(ReconChange { row, old, new })
        })
        .collect()
}

/// Parses the `values` array of an `add_column` / `remove_column`
/// operation (one value per row at the operation's apply time — which
/// the parse-time row bound bounds, not the loaded grid's row count:
/// a future-branch column op can follow a future-branch append).
fn parse_project_values(v: &serde_json::Value, row_bound: usize) -> Result<Vec<CellValue>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'values' is not an array"))?;
    if arr.len() > row_bound {
        return Err(hist_inv(&format!(
            "{} values exceed the {row_bound} row budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|v| parse_export_value(v, "history.json: column values"))
        .collect()
}

/// Parses the `properties` array of a `data_extend` operation.
fn parse_project_extend_properties(
    v: &serde_json::Value,
) -> Result<Vec<DataExtProperty>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'properties' is not an array"))?;
    if arr.is_empty() {
        return Err(hist_inv("'properties' must not be empty"));
    }
    if arr.len() > MAX_COLUMNS {
        return Err(hist_inv(&format!(
            "{} properties exceed the {MAX_COLUMNS}-column budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|p| {
            let obj = history_as_object(p, "extend property")?;
            let id = history_get_str(obj, "id")?;
            history_check_text(id, "property id")?;
            let name = history_get_str(obj, "name")?;
            history_check_text(name, "property name")?;
            let target_column_name = history_get_str(obj, "target_column_name")?;
            history_check_text(target_column_name, "target column name")?;
            Ok(DataExtProperty {
                id: id.to_string(),
                name: name.to_string(),
                target_column_name: target_column_name.to_string(),
            })
        })
        .collect()
}

/// Parses the `fetched_rows` array of a `data_extend` operation
/// (row-major: one inner array per grid row at the operation's apply
/// time, each as wide as `property_count`). The inner width is
/// enforced exactly because `DataExtendOperation::apply` indexes
/// each row by property position; the row count is bounded by the
/// parse-time row bound and validated exactly by the replay.
fn parse_project_extend_rows(
    v: &serde_json::Value,
    row_bound: usize,
    property_count: usize,
) -> Result<Vec<Vec<CellValue>>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'fetched_rows' is not an array"))?;
    if arr.len() > row_bound {
        return Err(hist_inv(&format!(
            "{} fetched rows exceed the {row_bound} row budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|row| {
            let row_arr = row
                .as_array()
                .ok_or_else(|| hist_inv("'fetched_rows' entry is not an array"))?;
            if row_arr.len() != property_count {
                return Err(hist_inv(&format!(
                    "fetched row has {} values, expected {property_count}",
                    row_arr.len()
                )));
            }
            row_arr
                .iter()
                .map(|v| parse_export_value(v, "history.json: fetched_rows"))
                .collect()
        })
        .collect()
}

/// Parses the `old_column_names` array of a `data_extend` operation.
fn parse_project_old_column_names(v: &serde_json::Value) -> Result<Vec<String>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'old_column_names' is not an array"))?;
    if arr.len() > MAX_COLUMNS {
        return Err(hist_inv(&format!(
            "{} column names exceed the {MAX_COLUMNS}-column budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|n| {
            let s = n
                .as_str()
                .ok_or_else(|| hist_inv("'old_column_names' entry is not a string"))?;
            history_check_text(s, "column name")?;
            Ok(s.to_string())
        })
        .collect()
}

/// Parses an optional `old_ext_data` array for a `data_extend`
/// operation: one entry per grid row at the operation's apply time,
/// each null or a CellExtData JSON object. Missing key or null yields
/// None (preserving prior revert behavior). The row count
/// is bounded by the parse-time row bound; the exact match against
/// the grid is validated by `DataExtendOperation`'s own re-validation
/// during the replay.
fn parse_project_optional_old_ext_data_rows(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    row_bound: usize,
) -> Result<Option<Vec<Option<CellExtData>>>, RefineError> {
    match obj.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| hist_inv("'old_ext_data' is not an array"))?;
            if arr.len() > row_bound {
                return Err(hist_inv(&format!(
                    "'old_ext_data' has {} rows, exceeding the {row_bound} row budget",
                    arr.len()
                )));
            }
            let mut rows = Vec::with_capacity(arr.len());
            for (i, entry) in arr.iter().enumerate() {
                if entry.is_null() {
                    rows.push(None);
                } else {
                    let ext = CellExtData::from_json(entry).map_err(|e| {
                        hist_inv(&format!("'old_ext_data' row {i}: {e}"))
                    })?;
                    rows.push(Some(ext));
                }
            }
            Ok(Some(rows))
        }
    }
}

/// Spends one operation from the parse budget. Every operation —
/// top-level or nested inside a `batch` — spends one, so batches
/// cannot bypass the operation budget.
fn spend_operation_budget(budget: &mut usize) -> Result<(), RefineError> {
    if *budget == 0 {
        return Err(hist_inv(&format!(
            "operation count exceeds the {MAX_PROJECT_HISTORY_OPS}-operation budget"
        )));
    }
    *budget -= 1;
    Ok(())
}

/// Parses the `old_grid` a transpose operation captures for undo. The
/// shape is the grid.json row-object matrix (see
/// [`parse_project_grid_json`]) — the value is re-serialized and run
/// through that parser so every budget and well-formedness check
/// applies. The format's documented limitations apply here too: key
/// column index and view mode are not stored, and an empty row array
/// carries no column names and is rejected (a transpose built on a
/// row-less grid therefore does not round-trip).
fn parse_project_old_grid(v: &serde_json::Value) -> Result<Grid, RefineError> {
    let json = serde_json::to_string(v)
        .map_err(|e| hist_inv(&format!("old_grid is not serializable: {e}")))?;
    parse_project_grid_json(&json)
        .map_err(|e| hist_inv(&format!("invalid old_grid: {e}")))
}

/// Parses one operation object (the shape written by refiners-export's
/// archive exporter; the same shape refiners-web's OPFS history parser
/// reads). `row_bound` is the parse-time row bound computed by
/// [`parse_project_history_json`] (the loaded grid's row count plus
/// every row the log's `append_rows` operations declare). `budget` is
/// the remaining operation budget (see [`spend_operation_budget`]).
fn parse_project_operation(
    v: &serde_json::Value,
    grid: &Grid,
    row_bound: usize,
    budget: &mut usize,
) -> Result<Operation, RefineError> {
    spend_operation_budget(budget)?;
    let obj = history_as_object(v, "operation")?;
    let op_name = history_get_str(obj, "op")?;
    match op_name {
        "set_cell" => {
            let row = history_get_usize(obj, "row")?;
            let col = history_get_usize(obj, "col")?;
            history_check_row(row, row_bound)?;
            history_check_column(col)?;
            let old = parse_export_value(history_get(obj, "old")?, "history.json: set_cell 'old'")?;
            let new = parse_export_value(history_get(obj, "new")?, "history.json: set_cell 'new'")?;
            let old_recon = history_parse_optional_recon(obj, "old_recon")?;
            let old_ext_data = history_parse_optional_ext_data(obj, "old_ext_data")?;
            Ok(Operation::SetCell {
                row,
                col,
                old,
                new,
                old_recon,
                old_ext_data,
            })
        }
        "rename_column" => {
            let index = history_get_usize(obj, "index")?;
            history_check_column(index)?;
            let old = history_get_str(obj, "old")?;
            let new = history_get_str(obj, "new")?;
            history_check_text(old, "column name")?;
            history_check_text(new, "column name")?;
            Ok(Operation::RenameColumn {
                index,
                old: old.to_string(),
                new: new.to_string(),
            })
        }
        "mass_rename_column" => {
            let arr = history_get(obj, "changes")?
                .as_array()
                .ok_or_else(|| hist_inv("'changes' is not an array"))?;
            if arr.len() > MAX_COLUMNS {
                return Err(hist_inv(&format!(
                    "{} renames exceed the {MAX_COLUMNS}-column budget",
                    arr.len()
                )));
            }
            let mut changes = Vec::with_capacity(arr.len());
            for c in arr {
                let cobj = history_as_object(c, "rename change")?;
                let index = history_get_usize(cobj, "index")?;
                history_check_column(index)?;
                let old_name = history_get_str(cobj, "old")?;
                let new_name = history_get_str(cobj, "new")?;
                history_check_text(old_name, "column name")?;
                history_check_text(new_name, "column name")?;
                changes.push(MassRenameChange {
                    index,
                    old_name: old_name.to_string(),
                    new_name: new_name.to_string(),
                });
            }
            Ok(Operation::MassRenameColumn { changes })
        }
        "mass_edit" => {
            let col = history_get_usize(obj, "col")?;
            history_check_column(col)?;
            let changes = parse_project_cell_changes(history_get(obj, "changes")?, row_bound)?;
            Ok(Operation::MassEdit { col, changes })
        }
        "mass_set_recon" => {
            let col = history_get_usize(obj, "col")?;
            history_check_column(col)?;
            let changes = parse_project_recon_changes(history_get(obj, "changes")?, row_bound)?;
            Ok(Operation::MassSetRecon { col, changes })
        }
        "add_column" => {
            let index = history_get_usize(obj, "index")?;
            history_check_column(index)?;
            let name = history_get_str(obj, "name")?;
            history_check_text(name, "column name")?;
            let values = parse_project_values(history_get(obj, "values")?, row_bound)?;
            let old_key_column_index = history_get_usize(obj, "old_key_column_index")?;
            history_check_column(old_key_column_index)?;
            Ok(Operation::AddColumn {
                index,
                name: name.to_string(),
                values,
                old_key_column_index,
            })
        }
        "remove_column" => {
            let index = history_get_usize(obj, "index")?;
            history_check_column(index)?;
            let name = history_get_str(obj, "name")?;
            history_check_text(name, "column name")?;
            let values = parse_project_values(history_get(obj, "values")?, row_bound)?;
            let old_key_column_index = history_get_usize(obj, "old_key_column_index")?;
            history_check_column(old_key_column_index)?;
            Ok(Operation::RemoveColumn {
                index,
                name: name.to_string(),
                values,
                old_key_column_index,
            })
        }
        "remove_columns" => {
            // Shape: {"op": "remove_columns", "cols": [i, ...],
            // "removed": [{"index": i, "name": n, "cells": [cell,
            // ...]}, ...], "old_key_column_index": k}. `removed` is
            // parallel to `cols` (same length, same strictly
            // ascending order, matching indices); each cell uses the
            // append_rows cell shape — {"v": value} with optional
            // "r": recon — parsed by parse_cell_with_ctx (bare
            // values and {"error": msg} objects are accepted too).
            // Emitted by refiners-export's archive_exporter. Cell
            // extension data does not round-trip yet: the "e" key is
            // not emitted by the exporter (queued) and not parsed
            // here, the same gap as the append_rows cells.
            let cols_arr = history_get(obj, "cols")?
                .as_array()
                .ok_or_else(|| hist_inv("'cols' is not an array"))?;
            if cols_arr.is_empty() {
                return Err(hist_inv("'cols' must not be empty"));
            }
            if cols_arr.len() > MAX_COLUMNS {
                return Err(hist_inv(&format!(
                    "{} removed columns exceed the {MAX_COLUMNS}-column budget",
                    cols_arr.len()
                )));
            }
            let mut cols: Vec<usize> = Vec::with_capacity(cols_arr.len());
            for (i, item) in cols_arr.iter().enumerate() {
                let index = item
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| {
                        hist_inv(&format!("'cols' entry {i} is not a non-negative integer"))
                    })?;
                history_check_column(index)?;
                cols.push(index);
            }
            // Strictly ascending and deduplicated — the
            // constructor's invariant; a crafted entry violating it
            // is rejected here rather than at replay time.
            for pair in cols.windows(2) {
                if pair[0] >= pair[1] {
                    return Err(hist_inv(
                        "'cols' must be strictly ascending and deduplicated",
                    ));
                }
            }
            let removed_arr = history_get(obj, "removed")?
                .as_array()
                .ok_or_else(|| hist_inv("'removed' is not an array"))?;
            if removed_arr.len() != cols.len() {
                return Err(hist_inv(&format!(
                    "'removed' has {} entries, expected {} (one per entry of 'cols')",
                    removed_arr.len(),
                    cols.len()
                )));
            }
            let mut removed: Vec<RemovedColumn> = Vec::with_capacity(removed_arr.len());
            let mut total_cells: u64 = 0;
            for (i, item) in removed_arr.iter().enumerate() {
                let entry = history_as_object(item, "'removed' entry")?;
                let index = history_get_usize(entry, "index")?;
                history_check_column(index)?;
                if index != cols[i] {
                    return Err(hist_inv(&format!(
                        "'removed' entry {i} has index {index}, expected {} (parallel to 'cols')",
                        cols[i]
                    )));
                }
                let name = history_get_str(entry, "name")?;
                history_check_text(name, "column name")?;
                let cells_arr = history_get(entry, "cells")?
                    .as_array()
                    .ok_or_else(|| {
                        hist_inv(&format!("'removed' entry {i} 'cells' is not an array"))
                    })?;
                if cells_arr.len() > row_bound {
                    return Err(hist_inv(&format!(
                        "'removed' entry {i} has {} cells, exceeding the {row_bound} row budget",
                        cells_arr.len()
                    )));
                }
                total_cells += cells_arr.len() as u64;
                if total_cells > MAX_TOTAL_CELLS {
                    return Err(hist_inv(&format!(
                        "removed columns exceed the total cell limit of {MAX_TOTAL_CELLS}"
                    )));
                }
                let mut cells: Vec<Cell> = Vec::with_capacity(cells_arr.len());
                for (j, c) in cells_arr.iter().enumerate() {
                    cells.push(parse_cell_with_ctx(
                        c,
                        &format!("history.json: remove_columns entry {i} row {j}"),
                    )?);
                }
                removed.push(RemovedColumn {
                    index,
                    name: name.to_string(),
                    cells,
                });
            }
            let old_key_column_index = history_get_usize(obj, "old_key_column_index")?;
            history_check_column(old_key_column_index)?;
            Ok(Operation::RemoveColumns {
                cols,
                removed,
                old_key_column_index,
            })
        }
        "move_column" => {
            let from = history_get_usize(obj, "from")?;
            let to = history_get_usize(obj, "to")?;
            history_check_column(from)?;
            history_check_column(to)?;
            let old_key_column_index = history_get_usize(obj, "old_key_column_index")?;
            history_check_column(old_key_column_index)?;
            Ok(Operation::MoveColumn {
                from,
                to,
                old_key_column_index,
            })
        }
        "set_recon" => {
            let row = history_get_usize(obj, "row")?;
            let col = history_get_usize(obj, "col")?;
            history_check_row(row, row_bound)?;
            history_check_column(col)?;
            let old = history_parse_recon(history_get(obj, "old")?)?;
            let new = history_parse_recon(history_get(obj, "new")?)?;
            Ok(Operation::SetRecon { row, col, old, new })
        }
        "data_extend" => {
            let col = history_get_usize(obj, "col")?;
            history_check_column(col)?;
            let service_url = history_get_str(obj, "service_url")?;
            history_check_text(service_url, "service URL")?;
            let properties = parse_project_extend_properties(history_get(obj, "properties")?)?;
            let fetched_rows = parse_project_extend_rows(
                history_get(obj, "fetched_rows")?,
                row_bound,
                properties.len(),
            )?;
            let inserted_at = history_get_usize(obj, "inserted_at")?;
            history_check_column(inserted_at)?;
            let old_column_names =
                parse_project_old_column_names(history_get(obj, "old_column_names")?)?;
            let old_key_column_index = history_get_usize(obj, "old_key_column_index")?;
            history_check_column(old_key_column_index)?;
            let old_ext_data =
                parse_project_optional_old_ext_data_rows(obj, "old_ext_data", row_bound)?;
            Ok(Operation::DataExtend(DataExtendOperation {
                col,
                service_url: service_url.to_string(),
                properties,
                fetched_rows,
                inserted_at,
                old_column_names,
                old_key_column_index,
                old_ext_data,
            }))
        }
        "append_rows" => {
            // Shape: {"op": "append_rows", "prior_row_count": N,
            // "rows": [[cell, ...], ...]} plus OPTIONAL parallel
            // "flagged"/"starred" boolean arrays (one entry per
            // appended row, skip-when-none — the GridDto convention)
            // carrying the rows' flag state, which the cell-array
            // shape cannot express. Emitted by refiners-export's
            // archive_exporter; absent in older archives.
            let prior_row_count = history_get_usize(obj, "prior_row_count")?;
            if prior_row_count > MAX_HISTORY_ROW_INDEX {
                return Err(hist_inv(&format!(
                    "prior_row_count {prior_row_count} exceeds the {MAX_HISTORY_ROW_INDEX} row sanity cap"
                )));
            }
            let arr = history_get(obj, "rows")?
                .as_array()
                .ok_or_else(|| hist_inv("'rows' is not an array"))?;
            if arr.len() > MAX_IMPORT_ROWS {
                return Err(hist_inv(&format!(
                    "{} appended rows exceed the {MAX_IMPORT_ROWS} row budget",
                    arr.len()
                )));
            }
            let width = grid.column_model().len();
            let mut rows: Vec<Row> = Vec::with_capacity(arr.len());
            let mut total_cells: u64 = 0;
            for (i, item) in arr.iter().enumerate() {
                let cells = item.as_array().ok_or_else(|| {
                    hist_inv(&format!("'rows' entry {i} is not an array"))
                })?;
                if cells.len() != width {
                    return Err(hist_inv(&format!(
                        "'rows' entry {i} has {} cells, expected {width}",
                        cells.len()
                    )));
                }
                total_cells += cells.len() as u64;
                if total_cells > MAX_TOTAL_CELLS {
                    return Err(hist_inv(&format!(
                        "appended rows exceed the total cell limit of {MAX_TOTAL_CELLS}"
                    )));
                }
                let mut parsed_cells: Vec<Cell> = Vec::with_capacity(cells.len());
                for (j, c) in cells.iter().enumerate() {
                    parsed_cells.push(parse_cell_with_ctx(
                        c,
                        &format!("history.json: append_rows row {i} column {j}"),
                    )?);
                }
                rows.push(Row::new(parsed_cells));
            }
            let flagged = parse_optional_flag_array(obj, "flagged", rows.len())?;
            let starred = parse_optional_flag_array(obj, "starred", rows.len())?;
            for (i, row) in rows.iter_mut().enumerate() {
                if let Some(f) = &flagged {
                    row.set_flagged(f[i]);
                }
                if let Some(s) = &starred {
                    row.set_starred(s[i]);
                }
            }
            Ok(Operation::AppendRows {
                rows,
                prior_row_count,
            })
        }
        "batch" => {
            // REFINErs history-format extension: a batch of
            // value/recon edits applied as one atomic history entry.
            // It is not flattened for OpenRefine export compatibility.
            let arr = history_get(obj, "operations")?
                .as_array()
                .ok_or_else(|| hist_inv("'operations' is not an array"))?;
            if arr.is_empty() {
                return Err(hist_inv("'operations' must not be empty"));
            }
            let mut operations = Vec::with_capacity(arr.len());
            for item in arr {
                // Inner ops spend from the same budget (bypass
                // prevention) and get their own bounds checks.
                let op = parse_project_operation(item, grid, row_bound, budget)?;
                // v1 restriction, mirroring Operation::batch:
                // value/recon edits only, no nested batches.
                match &op {
                    Operation::SetCell { .. }
                    | Operation::MassEdit { .. }
                    | Operation::SetRecon { .. }
                    | Operation::MassSetRecon { .. } => {}
                    Operation::Batch { .. } => {
                        return Err(hist_inv("nested batches are not allowed"))
                    }
                    other => {
                        return Err(hist_inv(&format!(
                            "batch inner operation is not a value/recon edit: {other:?}"
                        )))
                    }
                }
                operations.push(op);
            }
            Ok(Operation::Batch { operations })
        }
        "transpose_columns_into_rows" => {
            // Shape mirrors refiners-export's operation_to_json arm:
            // the params fields plus old_grid in the grid.json
            // row-object matrix shape. The constructor re-validates
            // the params against the reconstructed old_grid and
            // captures it for undo.
            let start_column = history_get_usize(obj, "start_column")?;
            let column_count = history_get_usize(obj, "column_count")?;
            let ignore_blank_cells = history_get_bool(obj, "ignore_blank_cells")?;
            let fill_down = history_get_bool(obj, "fill_down")?;
            let key_column_name = history_get_str(obj, "key_column_name")?;
            history_check_text(key_column_name, "key column name")?;
            let value_column_name = history_get_str(obj, "value_column_name")?;
            history_check_text(value_column_name, "value column name")?;
            let old_grid = parse_project_old_grid(history_get(obj, "old_grid")?)?;
            Operation::transpose_columns_into_rows(
                &old_grid,
                TransposeColumnsParams {
                    start_column,
                    column_count,
                    ignore_blank_cells,
                    fill_down,
                    key_column_name: key_column_name.to_string(),
                    value_column_name: value_column_name.to_string(),
                },
            )
            .map_err(|e| hist_inv(&format!("invalid transpose_columns_into_rows: {e}")))
        }
        "transpose_rows_into_columns" => {
            let column = history_get_usize(obj, "column")?;
            let row_count = history_get_usize(obj, "row_count")?;
            let old_grid = parse_project_old_grid(history_get(obj, "old_grid")?)?;
            Operation::transpose_rows_into_columns(&old_grid, TransposeRowsParams { column, row_count })
                .map_err(|e| hist_inv(&format!("invalid transpose_rows_into_columns: {e}")))
        }
        "transpose_columns_into_rows_combined" => {
            // Combined-column mode (#173): a separate operation
            // variant from "transpose_columns_into_rows" so the
            // history shape stays unambiguous (see
            // Operation::TransposeColumnsIntoRowsCombined).
            let start_column = history_get_usize(obj, "start_column")?;
            let column_count = history_get_usize(obj, "column_count")?;
            let ignore_blank_cells = history_get_bool(obj, "ignore_blank_cells")?;
            let fill_down = history_get_bool(obj, "fill_down")?;
            let combined_column_name = history_get_str(obj, "combined_column_name")?;
            history_check_text(combined_column_name, "combined column name")?;
            let prepend_column_name = history_get_bool(obj, "prepend_column_name")?;
            let separator = history_get_str(obj, "separator")?;
            history_check_text(separator, "separator")?;
            let old_grid = parse_project_old_grid(history_get(obj, "old_grid")?)?;
            Operation::transpose_columns_into_rows_combined(
                &old_grid,
                TransposeCombinedParams {
                    start_column,
                    column_count,
                    ignore_blank_cells,
                    fill_down,
                    combined_column_name: combined_column_name.to_string(),
                    prepend_column_name,
                    separator: separator.to_string(),
                },
            )
            .map_err(|e| {
                hist_inv(&format!("invalid transpose_columns_into_rows_combined: {e}"))
            })
        }
        "split_multi_valued_cells" => {
            // Shape: params fields plus old_grid in the grid.json
            // matrix shape; mode is {"separator": ..., "regex": bool}
            // or {"lengths": [..]} (see Operation::SplitMultiValuedCells).
            let column = history_get_usize(obj, "column")?;
            let key_column = history_get_usize(obj, "key_column")?;
            let mode_obj = history_as_object(history_get(obj, "mode")?, "mode")?;
            let mode = if let Some(sep) = mode_obj.get("separator") {
                let separator = sep
                    .as_str()
                    .ok_or_else(|| hist_inv("field 'separator' is not a string"))?;
                history_check_text(separator, "separator")?;
                let regex = match mode_obj.get("regex") {
                    Some(v) => v
                        .as_bool()
                        .ok_or_else(|| hist_inv("field 'regex' is not a boolean"))?,
                    None => false,
                };
                SplitMode::Separator {
                    separator: separator.to_string(),
                    regex,
                }
            } else if let Some(lengths) = mode_obj.get("lengths") {
                let arr = lengths
                    .as_array()
                    .ok_or_else(|| hist_inv("field 'lengths' is not an array"))?;
                if arr.len() > MAX_COLUMNS {
                    return Err(hist_inv(&format!(
                        "{} field lengths exceed the {MAX_COLUMNS}-column budget",
                        arr.len()
                    )));
                }
                let mut field_lengths = Vec::with_capacity(arr.len());
                for v in arr {
                    let n = v
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or_else(|| {
                            hist_inv("field 'lengths' entry is not a non-negative integer")
                        })?;
                    field_lengths.push(n);
                }
                SplitMode::Lengths { field_lengths }
            } else {
                return Err(hist_inv("mode must have 'separator' or 'lengths'"));
            };
            let old_grid = parse_project_old_grid(history_get(obj, "old_grid")?)?;
            Operation::split_multi_valued_cells(
                &old_grid,
                SplitMultiValuedParams {
                    column,
                    key_column,
                    mode,
                },
            )
            .map_err(|e| hist_inv(&format!("invalid split_multi_valued_cells: {e}")))
        }
        "blank_down" | "fill_down" => {
            // Shape: {"op": "blank_down"|"fill_down", "column": name,
            // "old_cells": [<cell>, ...]} — one full cell per grid row
            // at build time (see Operation::BlankDown/FillDown).
            let column = history_get_str(obj, "column")?;
            history_check_text(column, "column name")?;
            let old_cells = parse_project_old_cells(history_get(obj, "old_cells")?, row_bound)?;
            Ok(if op_name == "blank_down" {
                Operation::BlankDown {
                    column: column.to_string(),
                    old_cells,
                }
            } else {
                Operation::FillDown {
                    column: column.to_string(),
                    old_cells,
                }
            })
        }
        "flag_rows" | "star_rows" => {
            // Shape: {"op": "flag_rows"|"star_rows", "changes":
            // [{"row": N, "old": bool, "new": bool}, ...]}
            // (see Operation::FlagRows/StarRows).
            let changes =
                parse_project_row_flag_changes(history_get(obj, "changes")?, row_bound)?;
            Ok(if op_name == "flag_rows" {
                Operation::FlagRows { changes }
            } else {
                Operation::StarRows { changes }
            })
        }
        "join_multi_valued_cells" => {
            // Shape: params fields plus old_grid in the grid.json
            // matrix shape (see Operation::JoinMultiValuedCells).
            let column = history_get_usize(obj, "column")?;
            let key_column = history_get_usize(obj, "key_column")?;
            let separator = history_get_str(obj, "separator")?;
            history_check_text(separator, "separator")?;
            let old_grid = parse_project_old_grid(history_get(obj, "old_grid")?)?;
            Operation::join_multi_valued_cells(
                &old_grid,
                JoinMultiValuedParams {
                    column,
                    key_column,
                    separator: separator.to_string(),
                },
            )
            .map_err(|e| hist_inv(&format!("invalid join_multi_valued_cells: {e}")))
        }
        other => Err(hist_inv(&format!("unknown operation '{other}'"))),
    }
}

/// Parses the `old_cells` array of a `blank_down`/`fill_down`
/// operation: one full cell per grid row at build time. Bounded by
/// the row bound; the exact match against the grid is validated by
/// the operation's own stale checks during apply/revert.
fn parse_project_old_cells(
    v: &serde_json::Value,
    row_bound: usize,
) -> Result<Vec<Cell>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'old_cells' is not an array"))?;
    if arr.len() > row_bound {
        return Err(hist_inv(&format!(
            "{} old cells exceed the {row_bound} row budget",
            arr.len()
        )));
    }
    arr.iter()
        .enumerate()
        .map(|(i, c)| parse_project_full_cell(c, &format!("history.json: old_cells row {i}")))
        .collect()
}

/// Parses one full cell of a `blank_down`/`fill_down` `old_cells`
/// array: the shared archive cell shape (bare value, `{"error":…}`,
/// `{"v":…}`, `{"v":…,"r":…}`) plus an optional `"e"` key carrying
/// the cell's extension data — the same convention `mass_edit` uses
/// for `old_ext_data`.
fn parse_project_full_cell(v: &serde_json::Value, ctx: &str) -> Result<Cell, RefineError> {
    let mut cell = parse_cell_with_ctx(v, ctx)?;
    if let serde_json::Value::Object(obj) = v {
        cell.set_ext_data(history_parse_optional_ext_data(obj, "e")?);
    }
    Ok(cell)
}

/// Parses the `changes` array of a `flag_rows`/`star_rows` operation.
/// Bounded by the row bound; each entry captures the row's prior flag
/// for revert, mirroring the `mass_edit` change shape.
fn parse_project_row_flag_changes(
    v: &serde_json::Value,
    row_bound: usize,
) -> Result<Vec<RowFlagChange>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("'changes' is not an array"))?;
    if arr.len() > row_bound {
        return Err(hist_inv(&format!(
            "{} row flag changes exceed the {row_bound} row budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|c| {
            let obj = history_as_object(c, "row flag change")?;
            let row = history_get_usize(obj, "row")?;
            history_check_row(row, row_bound)?;
            let old = history_get_bool(obj, "old")?;
            let new = history_get_bool(obj, "new")?;
            Ok(RowFlagChange { row, old, new })
        })
        .collect()
}

/// Parses one branch (`past` or `future`) of the history. `budget`
/// counts every operation in the branch, including ops nested inside
/// `batch` operations (bypass prevention).
fn parse_project_history_branch(
    v: &serde_json::Value,
    grid: &Grid,
    row_bound: usize,
    budget: &mut usize,
) -> Result<Vec<Operation>, RefineError> {
    let arr = v
        .as_array()
        .ok_or_else(|| hist_inv("history branch is not an array"))?;
    if arr.len() > MAX_PROJECT_HISTORY_OPS {
        return Err(hist_inv(&format!(
            "{} operations exceed the {MAX_PROJECT_HISTORY_OPS}-operation budget",
            arr.len()
        )));
    }
    arr.iter()
        .map(|op| parse_project_operation(op, grid, row_bound, budget))
        .collect()
}

/// Parses a single bare cell value (`null`, `bool`, `number`, `string`) in the
/// fast history parser. Returns `Ok(None)` for objects/arrays/syntax errors so
/// the caller delegates to the DOM parser.
#[inline]
fn parse_hist_val_fast(
    json: &str,
    bytes: &[u8],
    pos: &mut usize,
    ctx: &str,
) -> Result<Option<CellValue>, RefineError> {
    let i = *pos;
    if i >= bytes.len() {
        return Ok(None);
    }
    match bytes[i] {
        b'"' => {
            let s = match json_scan_str(json, bytes, pos) {
                Some(JsonStrTok::Plain(raw)) => {
                    if raw.len() > MAX_PROJECT_CELL_TEXT_BYTES {
                        return Err(archive_err(format!(
                            "{ctx}: string of {} bytes exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte cell text budget",
                            raw.len()
                        )));
                    }
                    raw.to_owned()
                }
                Some(JsonStrTok::Escaped(open, close)) => {
                    let Ok(unesc) = serde_json::from_str::<String>(&json[open..=close]) else {
                        return Ok(None);
                    };
                    if unesc.len() > MAX_PROJECT_CELL_TEXT_BYTES {
                        return Err(archive_err(format!(
                            "{ctx}: string of {} bytes exceeds the {MAX_PROJECT_CELL_TEXT_BYTES}-byte cell text budget",
                            unesc.len()
                        )));
                    }
                    unesc
                }
                None => return Ok(None),
            };
            Ok(Some(export_str_to_val(s)))
        }
        b'n' => {
            if bytes[i..].starts_with(b"null") {
                *pos = i + 4;
                Ok(Some(CellValue::Null))
            } else {
                Ok(None)
            }
        }
        b't' => {
            if bytes[i..].starts_with(b"true") {
                *pos = i + 4;
                Ok(Some(CellValue::Boolean(true)))
            } else {
                Ok(None)
            }
        }
        b'f' => {
            if bytes[i..].starts_with(b"false") {
                *pos = i + 5;
                Ok(Some(CellValue::Boolean(false)))
            } else {
                Ok(None)
            }
        }
        b'-' | b'0'..=b'9' => match json_scan_num(json, bytes, pos) {
            Some(Ok(n)) => Ok(Some(CellValue::Number(n))),
            Some(Err(())) => Err(archive_err(format!(
                "{ctx}: number is not representable as f64"
            ))),
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

/// Parses a JSON string token into an owned `String`, delegating to `Ok(None)`
/// on malformed syntax.
#[inline]
fn parse_hist_str_fast(json: &str, bytes: &[u8], pos: &mut usize) -> Option<String> {
    match json_scan_str(json, bytes, pos) {
        Some(JsonStrTok::Plain(raw)) => Some(raw.to_owned()),
        Some(JsonStrTok::Escaped(open, close)) => serde_json::from_str::<String>(&json[open..=close]).ok(),
        None => None,
    }
}

/// Fast single-pass streaming parser for a `mass_edit` `changes` array when
/// entries contain only `row`, `old`, and `new` (no `old_recon`/`old_ext_data`
/// or object/array values). Returns `Ok(None)` on anything else (including
/// `row >= row_bound`, since a later `append_rows` op could widen `row_bound`).
fn parse_hist_mass_edit_changes_fast(
    json: &str,
    bytes: &[u8],
    pos: &mut usize,
    row_bound: usize,
) -> Result<Option<Vec<CellChange>>, RefineError> {
    let len = bytes.len();
    json_skip_ws(bytes, pos);
    if *pos >= len || bytes[*pos] != b'[' {
        return Ok(None);
    }
    *pos += 1;
    json_skip_ws(bytes, pos);
    if *pos >= len {
        return Ok(None);
    }
    if bytes[*pos] == b']' {
        *pos += 1;
        return Ok(Some(Vec::new()));
    }

    let mut changes: Vec<CellChange> = Vec::new();
    let mut est_reserved = false;
    loop {
        if changes.len() >= row_bound {
            // Delegate so append_rows row_bound widening / exact error applies.
            return Ok(None);
        }
        let item_start = *pos;
        if bytes[*pos] != b'{' {
            return Ok(None);
        }
        *pos += 1;

        // Ultra-fast path for pretty-printed archive_exporter output:
        //   {
        //     "row": N,
        //     "old": V,
        //     "new": V
        //   }
        let (row, old, new) = if *pos < len && bytes[*pos] == b'\n' {
            let mut p = *pos + 1;
            let mut fast_ok = false;
            let mut r_val = 0usize;
            let mut o_val = CellValue::Null;
            let mut n_val = CellValue::Null;
            if bytes[p..].starts_with(b"          \"row\": ") {
                p += 17;
                if let Some(r) = json_scan_usize(bytes, &mut p) {
                    if bytes[p..].starts_with(b",\n          \"old\": ") {
                        p += 19;
                        if let Some(o) = parse_hist_val_fast(
                            json,
                            bytes,
                            &mut p,
                            "history.json: mass_edit change 'old'",
                        )? {
                            if bytes[p..].starts_with(b",\n          \"new\": ") {
                                p += 19;
                                if let Some(n) = parse_hist_val_fast(
                                    json,
                                    bytes,
                                    &mut p,
                                    "history.json: mass_edit change 'new'",
                                )? {
                                    if bytes[p..].starts_with(b"\n        }") {
                                        p += 10;
                                        *pos = p;
                                        r_val = r;
                                        o_val = o;
                                        n_val = n;
                                        fast_ok = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if fast_ok {
                if r_val >= row_bound {
                    return Ok(None);
                }
                (r_val, o_val, n_val)
            } else {
                // Fall back to general single-entry key loop from `{` + 1.
                let Some(parsed) = parse_hist_cell_change_general(json, bytes, pos, row_bound)?
                else {
                    return Ok(None);
                };
                parsed
            }
        } else {
            let Some(parsed) = parse_hist_cell_change_general(json, bytes, pos, row_bound)? else {
                return Ok(None);
            };
            parsed
        };

        if !est_reserved && changes.is_empty() {
            let entry_bytes = (*pos).saturating_sub(item_start).max(16);
            let remaining = len.saturating_sub(*pos);
            let est = (remaining / entry_bytes).saturating_add(1).min(row_bound);
            changes.reserve(est);
            est_reserved = true;
        }
        changes.push(CellChange {
            row,
            old,
            new,
            old_recon: None,
            old_ext_data: None,
        });

        if bytes[*pos..].starts_with(b",\n        ") {
            *pos += 10;
            continue;
        }
        json_skip_ws(bytes, pos);
        if *pos >= len {
            return Ok(None);
        }
        match bytes[*pos] {
            b',' => {
                *pos += 1;
                json_skip_ws(bytes, pos);
                if *pos >= len {
                    return Ok(None);
                }
            }
            b']' => {
                *pos += 1;
                break;
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(changes))
}

fn parse_hist_cell_change_general(
    json: &str,
    bytes: &[u8],
    pos: &mut usize,
    row_bound: usize,
) -> Result<Option<(usize, CellValue, CellValue)>, RefineError> {
    let len = bytes.len();
    let mut row: Option<usize> = None;
    let mut old: Option<CellValue> = None;
    let mut new: Option<CellValue> = None;
    loop {
        json_skip_ws(bytes, pos);
        let Some(JsonStrTok::Plain(k)) = json_scan_str(json, bytes, pos) else {
            return Ok(None);
        };
        json_skip_ws(bytes, pos);
        if *pos >= len || bytes[*pos] != b':' {
            return Ok(None);
        }
        *pos += 1;
        json_skip_ws(bytes, pos);
        match k {
            "row" if row.is_none() => {
                let Some(r) = json_scan_usize(bytes, pos) else {
                    return Ok(None);
                };
                if r >= row_bound {
                    return Ok(None);
                }
                row = Some(r);
            }
            "old" if old.is_none() => {
                let Some(v) = parse_hist_val_fast(
                    json,
                    bytes,
                    pos,
                    "history.json: mass_edit change 'old'",
                )?
                else {
                    return Ok(None);
                };
                old = Some(v);
            }
            "new" if new.is_none() => {
                let Some(v) = parse_hist_val_fast(
                    json,
                    bytes,
                    pos,
                    "history.json: mass_edit change 'new'",
                )?
                else {
                    return Ok(None);
                };
                new = Some(v);
            }
            _ => return Ok(None),
        }
        json_skip_ws(bytes, pos);
        if *pos >= len {
            return Ok(None);
        }
        match bytes[*pos] {
            b',' => *pos += 1,
            b'}' => {
                *pos += 1;
                break;
            }
            _ => return Ok(None),
        }
    }
    let (Some(r), Some(o), Some(n)) = (row, old, new) else {
        return Ok(None);
    };
    Ok(Some((r, o, n)))
}

fn parse_hist_flag_changes_fast(
    json: &str,
    bytes: &[u8],
    pos: &mut usize,
    row_bound: usize,
) -> Result<Option<Vec<RowFlagChange>>, RefineError> {
    let len = bytes.len();
    json_skip_ws(bytes, pos);
    if *pos >= len || bytes[*pos] != b'[' {
        return Ok(None);
    }
    *pos += 1;
    json_skip_ws(bytes, pos);
    if *pos >= len {
        return Ok(None);
    }
    if bytes[*pos] == b']' {
        *pos += 1;
        return Ok(Some(Vec::new()));
    }
    let mut changes: Vec<RowFlagChange> = Vec::new();
    loop {
        if changes.len() >= row_bound || bytes[*pos] != b'{' {
            return Ok(None);
        }
        *pos += 1;
        let mut row: Option<usize> = None;
        let mut old: Option<bool> = None;
        let mut new: Option<bool> = None;
        loop {
            json_skip_ws(bytes, pos);
            let Some(JsonStrTok::Plain(k)) = json_scan_str(json, bytes, pos) else {
                return Ok(None);
            };
            json_skip_ws(bytes, pos);
            if *pos >= len || bytes[*pos] != b':' {
                return Ok(None);
            }
            *pos += 1;
            json_skip_ws(bytes, pos);
            match k {
                "row" if row.is_none() => {
                    let Some(r) = json_scan_usize(bytes, pos) else {
                        return Ok(None);
                    };
                    if r >= row_bound {
                        return Ok(None);
                    }
                    row = Some(r);
                }
                "old" if old.is_none() => {
                    let Some(b) = parse_json_bool(bytes, pos) else {
                        return Ok(None);
                    };
                    old = Some(b);
                }
                "new" if new.is_none() => {
                    let Some(b) = parse_json_bool(bytes, pos) else {
                        return Ok(None);
                    };
                    new = Some(b);
                }
                _ => return Ok(None),
            }
            json_skip_ws(bytes, pos);
            if *pos >= len {
                return Ok(None);
            }
            match bytes[*pos] {
                b',' => *pos += 1,
                b'}' => {
                    *pos += 1;
                    break;
                }
                _ => return Ok(None),
            }
        }
        let (Some(r), Some(o), Some(n)) = (row, old, new) else {
            return Ok(None);
        };
        changes.push(RowFlagChange {
            row: r,
            old: o,
            new: n,
        });
        json_skip_ws(bytes, pos);
        if *pos >= len {
            return Ok(None);
        }
        match bytes[*pos] {
            b',' => {
                *pos += 1;
                json_skip_ws(bytes, pos);
                if *pos >= len {
                    return Ok(None);
                }
            }
            b']' => {
                *pos += 1;
                break;
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(changes))
}

fn parse_hist_branch_fast(
    json: &str,
    bytes: &[u8],
    pos: &mut usize,
    row_bound: usize,
) -> Result<Option<Vec<Operation>>, RefineError> {
    let len = bytes.len();
    json_skip_ws(bytes, pos);
    if *pos >= len || bytes[*pos] != b'[' {
        return Ok(None);
    }
    *pos += 1;
    json_skip_ws(bytes, pos);
    if *pos >= len {
        return Ok(None);
    }
    if bytes[*pos] == b']' {
        *pos += 1;
        return Ok(Some(Vec::new()));
    }
    let mut ops: Vec<Operation> = Vec::new();
    loop {
        if ops.len() >= MAX_PROJECT_HISTORY_OPS || bytes[*pos] != b'{' {
            return Ok(None);
        }
        *pos += 1;
        json_skip_ws(bytes, pos);
        let Some(JsonStrTok::Plain("op")) = json_scan_str(json, bytes, pos) else {
            return Ok(None);
        };
        json_skip_ws(bytes, pos);
        if *pos >= len || bytes[*pos] != b':' {
            return Ok(None);
        }
        *pos += 1;
        json_skip_ws(bytes, pos);
        let Some(JsonStrTok::Plain(op_name)) = json_scan_str(json, bytes, pos) else {
            return Ok(None);
        };
        let op = match op_name {
            "mass_edit" => {
                let mut col: Option<usize> = None;
                let mut changes: Option<Vec<CellChange>> = None;
                loop {
                    json_skip_ws(bytes, pos);
                    if *pos >= len {
                        return Ok(None);
                    }
                    match bytes[*pos] {
                        b',' => *pos += 1,
                        b'}' => {
                            *pos += 1;
                            break;
                        }
                        _ => return Ok(None),
                    }
                    json_skip_ws(bytes, pos);
                    let Some(JsonStrTok::Plain(k)) = json_scan_str(json, bytes, pos) else {
                        return Ok(None);
                    };
                    json_skip_ws(bytes, pos);
                    if *pos >= len || bytes[*pos] != b':' {
                        return Ok(None);
                    }
                    *pos += 1;
                    json_skip_ws(bytes, pos);
                    match k {
                        "col" if col.is_none() => {
                            let Some(c) = json_scan_usize(bytes, pos) else {
                                return Ok(None);
                            };
                            history_check_column(c)?;
                            col = Some(c);
                        }
                        "changes" if changes.is_none() => {
                            let Some(ch) =
                                parse_hist_mass_edit_changes_fast(json, bytes, pos, row_bound)?
                            else {
                                return Ok(None);
                            };
                            changes = Some(ch);
                        }
                        _ => return Ok(None),
                    }
                }
                let (Some(col), Some(changes)) = (col, changes) else {
                    return Ok(None);
                };
                Operation::MassEdit { col, changes }
            }
            "flag_rows" | "star_rows" => {
                let mut changes: Option<Vec<RowFlagChange>> = None;
                loop {
                    json_skip_ws(bytes, pos);
                    if *pos >= len {
                        return Ok(None);
                    }
                    match bytes[*pos] {
                        b',' => *pos += 1,
                        b'}' => {
                            *pos += 1;
                            break;
                        }
                        _ => return Ok(None),
                    }
                    json_skip_ws(bytes, pos);
                    let Some(JsonStrTok::Plain(k)) = json_scan_str(json, bytes, pos) else {
                        return Ok(None);
                    };
                    json_skip_ws(bytes, pos);
                    if *pos >= len || bytes[*pos] != b':' {
                        return Ok(None);
                    }
                    *pos += 1;
                    json_skip_ws(bytes, pos);
                    match k {
                        "changes" if changes.is_none() => {
                            let Some(ch) =
                                parse_hist_flag_changes_fast(json, bytes, pos, row_bound)?
                            else {
                                return Ok(None);
                            };
                            changes = Some(ch);
                        }
                        _ => return Ok(None),
                    }
                }
                let Some(changes) = changes else {
                    return Ok(None);
                };
                if op_name == "flag_rows" {
                    Operation::FlagRows { changes }
                } else {
                    Operation::StarRows { changes }
                }
            }
            "set_cell" => {
                let mut row: Option<usize> = None;
                let mut col: Option<usize> = None;
                let mut old: Option<CellValue> = None;
                let mut new: Option<CellValue> = None;
                loop {
                    json_skip_ws(bytes, pos);
                    if *pos >= len {
                        return Ok(None);
                    }
                    match bytes[*pos] {
                        b',' => *pos += 1,
                        b'}' => {
                            *pos += 1;
                            break;
                        }
                        _ => return Ok(None),
                    }
                    json_skip_ws(bytes, pos);
                    let Some(JsonStrTok::Plain(k)) = json_scan_str(json, bytes, pos) else {
                        return Ok(None);
                    };
                    json_skip_ws(bytes, pos);
                    if *pos >= len || bytes[*pos] != b':' {
                        return Ok(None);
                    }
                    *pos += 1;
                    json_skip_ws(bytes, pos);
                    match k {
                        "row" if row.is_none() => {
                            let Some(r) = json_scan_usize(bytes, pos) else {
                                return Ok(None);
                            };
                            if r >= row_bound {
                                return Ok(None);
                            }
                            row = Some(r);
                        }
                        "col" if col.is_none() => {
                            let Some(c) = json_scan_usize(bytes, pos) else {
                                return Ok(None);
                            };
                            history_check_column(c)?;
                            col = Some(c);
                        }
                        "old" if old.is_none() => {
                            let Some(v) =
                                parse_hist_val_fast(json, bytes, pos, "history.json: set_cell 'old'")?
                            else {
                                return Ok(None);
                            };
                            old = Some(v);
                        }
                        "new" if new.is_none() => {
                            let Some(v) =
                                parse_hist_val_fast(json, bytes, pos, "history.json: set_cell 'new'")?
                            else {
                                return Ok(None);
                            };
                            new = Some(v);
                        }
                        _ => return Ok(None),
                    }
                }
                let (Some(row), Some(col), Some(old), Some(new)) = (row, col, old, new) else {
                    return Ok(None);
                };
                Operation::SetCell {
                    row,
                    col,
                    old,
                    new,
                    old_recon: None,
                    old_ext_data: None,
                }
            }
            "rename_column" => {
                let mut index: Option<usize> = None;
                let mut old: Option<String> = None;
                let mut new: Option<String> = None;
                loop {
                    json_skip_ws(bytes, pos);
                    if *pos >= len {
                        return Ok(None);
                    }
                    match bytes[*pos] {
                        b',' => *pos += 1,
                        b'}' => {
                            *pos += 1;
                            break;
                        }
                        _ => return Ok(None),
                    }
                    json_skip_ws(bytes, pos);
                    let Some(JsonStrTok::Plain(k)) = json_scan_str(json, bytes, pos) else {
                        return Ok(None);
                    };
                    json_skip_ws(bytes, pos);
                    if *pos >= len || bytes[*pos] != b':' {
                        return Ok(None);
                    }
                    *pos += 1;
                    json_skip_ws(bytes, pos);
                    match k {
                        "index" if index.is_none() => {
                            let Some(idx) = json_scan_usize(bytes, pos) else {
                                return Ok(None);
                            };
                            history_check_column(idx)?;
                            index = Some(idx);
                        }
                        "old" if old.is_none() => {
                            let Some(s) = parse_hist_str_fast(json, bytes, pos) else {
                                return Ok(None);
                            };
                            history_check_text(&s, "column name")?;
                            old = Some(s);
                        }
                        "new" if new.is_none() => {
                            let Some(s) = parse_hist_str_fast(json, bytes, pos) else {
                                return Ok(None);
                            };
                            history_check_text(&s, "column name")?;
                            new = Some(s);
                        }
                        _ => return Ok(None),
                    }
                }
                let (Some(index), Some(old), Some(new)) = (index, old, new) else {
                    return Ok(None);
                };
                Operation::RenameColumn { index, old, new }
            }
            _ => return Ok(None),
        };
        ops.push(op);
        json_skip_ws(bytes, pos);
        if *pos >= len {
            return Ok(None);
        }
        match bytes[*pos] {
            b',' => {
                *pos += 1;
                json_skip_ws(bytes, pos);
                if *pos >= len {
                    return Ok(None);
                }
            }
            b']' => {
                *pos += 1;
                break;
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(ops))
}

/// Fast single-pass streaming parser for `history.json`, avoiding
/// `serde_json::Value` DOM allocation for the common `mass_edit` / `flag_rows` /
/// `star_rows` / `set_cell` / `rename_column` histories emitted by
/// `refiners-export`. Returns `Ok(None)` to fall back to the DOM parser for
/// complex operations (`append_rows`, `batch`, recon/ext_data, error objects),
/// duplicate/unknown keys, potential `append_rows` row-bound widening, or
/// syntax errors.
fn parse_proj_history_fast(
    json: &str,
    grid: &Grid,
) -> Result<Option<ProjectHistoryLog>, RefineError> {
    let bytes = json.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    json_skip_ws(bytes, &mut pos);
    if pos >= len || bytes[pos] != b'{' {
        return Ok(None);
    }
    pos += 1;
    let row_bound = grid.len().min(MAX_HISTORY_ROW_INDEX);
    let mut past: Option<Vec<Operation>> = None;
    let mut future: Option<Vec<Operation>> = None;
    loop {
        json_skip_ws(bytes, &mut pos);
        let Some(JsonStrTok::Plain(k)) = json_scan_str(json, bytes, &mut pos) else {
            return Ok(None);
        };
        json_skip_ws(bytes, &mut pos);
        if pos >= len || bytes[pos] != b':' {
            return Ok(None);
        }
        pos += 1;
        match k {
            "past" if past.is_none() => {
                let Some(branch) = parse_hist_branch_fast(json, bytes, &mut pos, row_bound)?
                else {
                    return Ok(None);
                };
                past = Some(branch);
            }
            "future" if future.is_none() => {
                let Some(branch) = parse_hist_branch_fast(json, bytes, &mut pos, row_bound)?
                else {
                    return Ok(None);
                };
                future = Some(branch);
            }
            _ => return Ok(None),
        }
        json_skip_ws(bytes, &mut pos);
        if pos >= len {
            return Ok(None);
        }
        match bytes[pos] {
            b',' => pos += 1,
            b'}' => {
                pos += 1;
                break;
            }
            _ => return Ok(None),
        }
    }
    json_skip_ws(bytes, &mut pos);
    if pos != len {
        return Ok(None);
    }
    let (Some(past), Some(future)) = (past, future) else {
        return Ok(None);
    };
    Ok(Some(ProjectHistoryLog { past, future }))
}

/// Parses a project archive's `history.json` into operations,
/// validating shape, budgets, row bounds and value/recon
/// well-formedness against the loaded `grid`. Column bounds and
/// cross-operation consistency are validated later by
/// [`restore_project_history`]'s replay.
///
/// Row indices are checked against a parse-time bound — the loaded
/// grid's row count plus every row the log's `append_rows` operations
/// declare — because operations can reference rows appended by other
/// operations (a future-branch edit can target rows a future-branch
/// append adds); the exact validity of each index is validated by the
/// replay.
pub fn parse_project_history_json(
    json: &str,
    grid: &Grid,
) -> Result<ProjectHistoryLog, RefineError> {
    if json.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, json.len()));
    }
    if let Some(log) = parse_proj_history_fast(json, grid)? {
        return Ok(log);
    }
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| history_err(e.to_string()))?;
    let obj = history_as_object(&value, "top level")?;
    let past_v = history_get(obj, "past")?;
    let future_v = history_get(obj, "future")?;
    let appended = history_appended_rows(past_v).saturating_add(history_appended_rows(future_v));
    let row_bound = grid
        .len()
        .saturating_add(appended)
        .min(MAX_HISTORY_ROW_INDEX);
    // Each branch gets its own operation budget; ops nested inside
    // `batch` operations spend from it too.
    let mut past_budget = MAX_PROJECT_HISTORY_OPS;
    let past = parse_project_history_branch(past_v, grid, row_bound, &mut past_budget)?;
    let mut future_budget = MAX_PROJECT_HISTORY_OPS;
    let future = parse_project_history_branch(future_v, grid, row_bound, &mut future_budget)?;
    Ok(ProjectHistoryLog { past, future })
}

/// Rebuilds a [`History`] from parsed operations without touching the
/// real grid, using only the public `History` API — the same replay
/// technique as the OPFS load path in refiners-web:
///
/// 1. revert the `past` branch in reverse on a throwaway clone (an
///    exact rewind to the original grid state — each revert restores
///    the captured prior state);
/// 2. re-execute `past` forward (leaving the clone at the loaded
///    grid's state with the operations on the undo branch);
/// 3. execute the `future` branch in reverse vec order (their original
///    application order);
/// 4. undo them again (popping them onto the redo branch in serialized
///    vec order).
///
/// Every step is bounds-checked by the core, so an inconsistent or
/// malicious history fails with an error instead of producing a
/// corrupt history; the real grid is never mutated. For histories
/// produced by the exporter the replay is exact and always succeeds.
pub fn restore_project_history(
    grid: &Grid,
    log: &ProjectHistoryLog,
) -> Result<History, RefineError> {
    if log.past.is_empty() && log.future.is_empty() {
        return Ok(History::new());
    }
    let mut scratch = grid.clone();
    // 1. Rewind the past branch to the original grid state.
    for op in log.past.iter().rev() {
        op.revert(&mut scratch)
            .map_err(|e| history_err(format!("rewinding a past operation failed: {e}")))?;
    }
    // 2. Replay the past branch forward onto the undo branch.
    let mut history = History::new();
    for op in &log.past {
        history
            .execute(op.clone(), &mut scratch)
            .map_err(|e| history_err(format!("replaying a past operation failed: {e}")))?;
    }
    // 3. Re-apply the future branch in its original application order.
    for op in log.future.iter().rev() {
        history
            .execute(op.clone(), &mut scratch)
            .map_err(|e| history_err(format!("replaying a future operation failed: {e}")))?;
    }
    // 4. Undo them back onto the redo branch, in serialized order.
    for _ in 0..log.future.len() {
        if !history.undo(&mut scratch) {
            return Err(history_err(
                "restoring the redo branch failed (an operation revert was rejected)".to_string(),
            ));
        }
    }
    Ok(history)
}

/// Returns true when `op` only validates/mutates grid shape, column names,
/// row flags, or overwrites cells without inspecting existing cell values.
#[inline]
fn is_value_independent_history_op(op: &Operation) -> bool {
    matches!(
        op,
        Operation::MassEdit { .. }
            | Operation::FlagRows { .. }
            | Operation::StarRows { .. }
            | Operation::SetCell { .. }
            | Operation::RenameColumn { .. }
    )
}

/// Owned counterpart of [`restore_project_history`] that moves operations into
/// the rebuilt [`History`] instead of cloning large `MassEdit` change vectors,
/// and avoids cloning existing cell `String` payloads when every operation is
/// value-independent (preserving `column_model`, row count, and flag/star
/// bits so all stale-state and bounds checks run identically).
fn restore_project_history_owned(
    grid: &Grid,
    log: ProjectHistoryLog,
) -> Result<History, RefineError> {
    if log.past.is_empty() && log.future.is_empty() {
        return Ok(History::new());
    }
    let all_independent = log.past.iter().all(is_value_independent_history_op)
        && log.future.iter().all(is_value_independent_history_op);
    let mut scratch = if all_independent {
        let width = grid.column_model().len();
        let src_rows = grid.rows();
        let mut rows = Vec::with_capacity(src_rows.len());
        for src in src_rows {
            let mut r = Row::new(vec![Cell::null(); width]);
            if src.flagged() {
                r.set_flagged(true);
            }
            if src.starred() {
                r.set_starred(true);
            }
            rows.push(r);
        }
        Grid::with_rows(grid.column_model().clone(), rows)?
    } else {
        grid.clone()
    };
    // 1. Rewind the past branch to the original grid state.
    for op in log.past.iter().rev() {
        op.revert(&mut scratch)
            .map_err(|e| history_err(format!("rewinding a past operation failed: {e}")))?;
    }
    // 2. Replay the past branch forward onto the undo branch (moving each op).
    let mut history = History::new();
    for op in log.past {
        history
            .execute(op, &mut scratch)
            .map_err(|e| history_err(format!("replaying a past operation failed: {e}")))?;
    }
    // 3. Re-apply the future branch in its original application order.
    let future_len = log.future.len();
    for op in log.future.into_iter().rev() {
        history
            .execute(op, &mut scratch)
            .map_err(|e| history_err(format!("replaying a future operation failed: {e}")))?;
    }
    // 4. Undo them back onto the redo branch, in serialized order.
    for _ in 0..future_len {
        if !history.undo(&mut scratch) {
            return Err(history_err(
                "restoring the redo branch failed (an operation revert was rejected)".to_string(),
            ));
        }
    }
    Ok(history)
}

/// Parses and restores a project archive's `history.json` against the
/// loaded `grid` in one call — the exact counterpart of refiners-web's
/// `history_json::load_history`, so the OPFS load path can delegate to
/// this parser (mapping [`RefineError`] to its error string).
pub fn load_project_history(json: &str, grid: &Grid) -> Result<History, RefineError> {
    let log = parse_project_history_json(json, grid)?;
    restore_project_history_owned(grid, log)
}

/// Applies an exported operation history to `grid` (#655) —
/// OpenRefine's "apply operations" flow: the `past` branch of the
/// `history.json` shape is re-executed in order (oldest first) on the
/// target grid, each operation recorded in a fresh [`History`] that is
/// returned. The `future` branch (operations that were undone in the
/// source project) is NOT applied — documenting the deviation from a
/// full log replay, since re-applying undone operations would surprise.
///
/// Parsing validates the log against the TARGET grid (row bound,
/// budgets, shapes), so out-of-bounds references fail before anything
/// is applied. Operations then execute sequentially via
/// [`History::execute`]; if one fails (e.g. a stale-state check), the
/// operations applied so far REMAIN applied — matching master's
/// sequential apply — and the error is returned.
pub fn apply_operation_history(json: &str, grid: &mut Grid) -> Result<History, RefineError> {
    let log = parse_project_history_json(json, grid)?;
    let mut history = History::new();
    for op in &log.past {
        history
            .execute(op.clone(), grid)
            .map_err(|e| history_err(format!("applying an operation failed: {e}")))?;
    }
    Ok(history)
}

/// Re-imports a project archive (`.tar.gz` as produced by
/// refiners-export's `export_project_archive`): extracts `grid.json`,
/// `history.json` and the optional `ext_data.json`, parses the grid,
/// applies the extended data, and restores the operation history by
/// replay.
///
/// `grid.json` and `history.json` are required; `ext_data.json` is
/// optional (ext-data-free archives simply skip it). See
/// the module docs for the format's documented round-trip limitations
/// (key column index and mode are not stored; ISO-looking strings
/// re-import as dates; row-subset archives cannot replay their
/// history). Errors are [`RefineError::CsvParse`] with an
/// `Archive parse error:` prefix.
pub fn import_project_archive(data: &[u8]) -> Result<(Grid, History), RefineError> {
    use std::io::Read;
    if data.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("input byte", MAX_IMPORT_BYTES, data.len()));
    }
    let decompressed = archive_ungz_bounded(data, MAX_IMPORT_BYTES as u64)?;

    let mut archive = tar::Archive::new(&decompressed[..]);
    let mut seen = 0usize;
    let mut grid_str: Option<&str> = None;
    let mut ext_str: Option<&str> = None;
    let mut hist_str: Option<&str> = None;
    let mut grid_fb: Option<String> = None;
    let mut ext_fb: Option<String> = None;
    let mut hist_fb: Option<String> = None;

    let entries = archive.entries().map_err(|e| archive_err(e.to_string()))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| archive_err(e.to_string()))?;
        seen += 1;
        if seen > MAX_ARCHIVE_ENTRIES {
            return Err(archive_err(format!(
                "entry count exceeds the limit of {MAX_ARCHIVE_ENTRIES}"
            )));
        }
        let name = entry
            .path()
            .map_err(|e| archive_err(e.to_string()))?
            .to_string_lossy()
            .into_owned();
        if !is_safe_archive_path(&name) {
            return Err(archive_err(format!("unsafe entry path: {name:?}")));
        }
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let slot = if name == PROJECT_ARCHIVE_GRID_JSON && grid_str.is_none() && grid_fb.is_none() {
            Some(0u8)
        } else if name == PROJECT_ARCHIVE_EXT_DATA_JSON && ext_str.is_none() && ext_fb.is_none() {
            Some(1u8)
        } else if name == PROJECT_ARCHIVE_HISTORY_JSON && hist_str.is_none() && hist_fb.is_none() {
            Some(2u8)
        } else {
            None
        };
        let Some(slot) = slot else {
            continue;
        };
        let raw_pos = entry.raw_file_position() as usize;
        let size = entry.size() as usize;
        if let Some(end) = raw_pos.checked_add(size).filter(|&e| e <= decompressed.len()) {
            // Non-UTF-8 entries are skipped like binary files.
            if let Ok(text) = std::str::from_utf8(&decompressed[raw_pos..end]) {
                match slot {
                    0 => grid_str = Some(text),
                    1 => ext_str = Some(text),
                    _ => hist_str = Some(text),
                }
            }
        } else {
            let mut buf = Vec::with_capacity(size.min(decompressed.len()));
            entry
                .read_to_end(&mut buf)
                .map_err(|e| archive_err(format!("entry {name:?}: {e}")))?;
            if let Ok(text) = String::from_utf8(buf) {
                match slot {
                    0 => grid_fb = Some(text),
                    1 => ext_fb = Some(text),
                    _ => hist_fb = Some(text),
                }
            }
        }
    }

    let grid_json = grid_fb
        .as_deref()
        .or(grid_str)
        .ok_or_else(|| archive_err(format!("project archive is missing {PROJECT_ARCHIVE_GRID_JSON}")))?;
    let mut grid = parse_project_grid_json(grid_json)?;

    if let Some(ext_json) = ext_fb.as_deref().or(ext_str) {
        apply_project_ext_data_json(&mut grid, ext_json)?;
    }

    let history_json = hist_fb
        .as_deref()
        .or(hist_str)
        .ok_or_else(|| {
            archive_err(format!("project archive is missing {PROJECT_ARCHIVE_HISTORY_JSON}"))
        })?;
    let history = load_project_history(history_json, &grid)?;
    Ok((grid, history))
}

// ---------------------------------------------------------------------------
// PC-Axis (.px) and Wikitext table importers (pure Rust, zero new deps)
// ---------------------------------------------------------------------------

/// Replaces blank header names with `Column N` and deduplicates repeated
/// names by appending ` (2)`, ` (3)`, ... so `ColumnModel::new` succeeds.
fn dedup_import_headers(raw: Vec<String>) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::with_capacity(raw.len());
    let mut out = Vec::with_capacity(raw.len());
    for (idx, name) in raw.into_iter().enumerate() {
        let trimmed = name.trim();
        let base = if trimmed.is_empty() {
            format!("Column {}", idx + 1)
        } else {
            trimmed.to_string()
        };
        let unique = match seen.get(&base).copied() {
            None => {
                seen.insert(base.clone(), 1);
                base
            }
            Some(count) => {
                let mut n = count + 1;
                loop {
                    let candidate = format!("{base} ({n})");
                    if !seen.contains_key(&candidate) {
                        seen.insert(base.clone(), n);
                        seen.insert(candidate.clone(), 1);
                        break candidate;
                    }
                    n += 1;
                }
            }
        };
        out.push(unique);
    }
    out
}

/// Parses a comma-separated list of optionally quoted PC-Axis strings.
fn parse_px_string_list(raw: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == ',' {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut s = String::new();
            while let Some(ch) = chars.next() {
                if ch == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        s.push('"');
                    } else {
                        break;
                    }
                } else {
                    s.push(ch);
                }
            }
            items.push(s);
        } else {
            let mut s = String::new();
            while let Some(&ch) = chars.peek() {
                if ch == ',' {
                    break;
                }
                s.push(ch);
                chars.next();
            }
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                items.push(trimmed.to_string());
            }
        }
    }
    items
}

/// Splits PC-Axis text into `KEYWORD[(arg)]=VALUE` statements, respecting
/// quoted strings (with doubled `""` escapes) so embedded `;` never split.
fn split_px_statements(input: &str) -> Vec<&str> {
    let mut statements = Vec::new();
    let mut in_quotes = false;
    let mut start = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                if in_quotes && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_quotes = !in_quotes;
            }
            b';' if !in_quotes => {
                let stmt = input[start..i].trim();
                if !stmt.is_empty() {
                    statements.push(stmt);
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        statements.push(tail);
    }
    statements
}

/// Parses a single PC-Axis `DATA` token into a [`CellValue`].
fn parse_px_data_token(tok: &str, quoted: bool) -> CellValue {
    if matches!(tok, ".." | "..." | "." | "-" | ":") {
        return CellValue::Null;
    }
    if !quoted {
        if let Ok(n) = tok.parse::<f64>() {
            if n.is_finite() {
                return CellValue::Number(n);
            }
        }
    }
    CellValue::String(tok.to_string())
}

/// Tokenizes the PC-Axis `DATA=` body into `(token, was_quoted)` pairs,
/// bounded by `max_tokens` so oversized cubes fail fast.
fn parse_px_data_tokens(raw: &str, max_tokens: usize) -> Result<Vec<(String, bool)>, RefineError> {
    let mut tokens = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let (tok, quoted) = if c == '"' {
            chars.next();
            let mut s = String::new();
            while let Some(ch) = chars.next() {
                if ch == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        s.push('"');
                    } else {
                        break;
                    }
                } else {
                    s.push(ch);
                }
            }
            (s, true)
        } else {
            let mut s = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() {
                    break;
                }
                s.push(ch);
                chars.next();
            }
            (s, false)
        };
        if tokens.len() >= max_tokens {
            return Err(limit_exceeded("total cells", max_tokens, tokens.len() + 1));
        }
        tokens.push((tok, quoted));
    }
    Ok(tokens)
}

/// Computes the checked cartesian-product size of a list of dimension lengths.
fn checked_product(dims: &[Vec<String>]) -> Result<usize, RefineError> {
    let mut prod = 1usize;
    for dim in dims {
        if dim.is_empty() {
            return Err(RefineError::CsvParse(
                "PC-Axis dimension has no values".to_string(),
            ));
        }
        prod = prod.checked_mul(dim.len()).ok_or_else(|| {
            RefineError::CsvParse("PC-Axis dimension product overflows usize".to_string())
        })?;
    }
    Ok(prod)
}

/// Imports a pure-Rust bounded PC-Axis (`.px`) statistical cube as a flat
/// table (`STUB` dimensions as leading columns, `HEADING` cartesian tuples
/// as value columns). Enforces [`MAX_IMPORT_BYTES`], [`MAX_COLUMNS`],
/// [`MAX_IMPORT_ROWS`], and [`MAX_TOTAL_CELLS`] before allocating rows.
pub fn import_pc_axis(input: &str) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("import bytes", MAX_IMPORT_BYTES, input.len()));
    }
    let mut stub_dims: Vec<String> = Vec::new();
    let mut heading_dims: Vec<String> = Vec::new();
    let mut values_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut codes_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut data_raw: Option<&str> = None;

    for stmt in split_px_statements(input) {
        let Some(eq_pos) = stmt.find('=') else {
            continue;
        };
        let lhs = stmt[..eq_pos].trim();
        let rhs = stmt[eq_pos + 1..].trim();

        let (kw, arg) = if let Some(paren_open) = lhs.find('(') {
            let kw = lhs[..paren_open].trim().to_ascii_uppercase();
            let inner = lhs[paren_open + 1..].trim().trim_end_matches(')').trim();
            let unquoted = inner
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(inner)
                .replace("\"\"", "\"");
            (kw, Some(unquoted))
        } else {
            (lhs.to_ascii_uppercase(), None)
        };

        match kw.as_str() {
            "STUB" if stub_dims.is_empty() => stub_dims = parse_px_string_list(rhs),
            "HEADING" if heading_dims.is_empty() => heading_dims = parse_px_string_list(rhs),
            "VALUES" => {
                if let Some(dim) = arg {
                    values_map.entry(dim).or_insert_with(|| parse_px_string_list(rhs));
                }
            }
            "CODES" => {
                if let Some(dim) = arg {
                    codes_map.entry(dim).or_insert_with(|| parse_px_string_list(rhs));
                }
            }
            "DATA" => data_raw = Some(rhs),
            _ => {}
        }
    }

    let data_str = data_raw.ok_or_else(|| {
        RefineError::CsvParse("PC-Axis error: missing DATA= section".to_string())
    })?;
    if stub_dims.is_empty() && heading_dims.is_empty() {
        return Err(RefineError::CsvParse(
            "PC-Axis error: missing STUB/HEADING dimensions".to_string(),
        ));
    }

    let lookup_dim = |name: &str| -> Result<Vec<String>, RefineError> {
        values_map
            .get(name)
            .or_else(|| codes_map.get(name))
            .cloned()
            .ok_or_else(|| {
                RefineError::CsvParse(format!(
                    "PC-Axis error: missing VALUES/CODES for dimension '{name}'"
                ))
            })
    };

    let mut stub_values = Vec::with_capacity(stub_dims.len());
    for d in &stub_dims {
        stub_values.push(lookup_dim(d)?);
    }
    let mut heading_values = Vec::with_capacity(heading_dims.len());
    for d in &heading_dims {
        heading_values.push(lookup_dim(d)?);
    }

    let row_count = checked_product(&stub_values)?;
    let value_cols = checked_product(&heading_values)?;
    let total_cols = stub_dims.len().checked_add(value_cols).ok_or_else(|| {
        RefineError::CsvParse("PC-Axis column count overflows usize".to_string())
    })?;
    if total_cols > MAX_COLUMNS {
        return Err(limit_exceeded("columns", MAX_COLUMNS, total_cols));
    }
    if row_count > MAX_IMPORT_ROWS {
        return Err(limit_exceeded("rows", MAX_IMPORT_ROWS, row_count));
    }
    let total_cells = (row_count as u64)
        .checked_mul(total_cols as u64)
        .ok_or_else(|| RefineError::CsvParse("PC-Axis cell count overflows u64".to_string()))?;
    if total_cells > MAX_TOTAL_CELLS {
        return Err(limit_exceeded(
            "total cells",
            MAX_TOTAL_CELLS as usize,
            total_cells as usize,
        ));
    }
    let expected_data_points = row_count.checked_mul(value_cols).ok_or_else(|| {
        RefineError::CsvParse("PC-Axis data point count overflows usize".to_string())
    })?;

    let tokens = parse_px_data_tokens(data_str, expected_data_points)?;
    if tokens.len() != expected_data_points {
        return Err(RefineError::CsvParse(format!(
            "PC-Axis error: expected {expected_data_points} DATA values, got {}",
            tokens.len()
        )));
    }

    // Build column headers: STUB dimension names + HEADING tuple labels.
    let mut headers = Vec::with_capacity(total_cols);
    headers.extend(stub_dims.iter().cloned());
    if heading_values.is_empty() {
        headers.push("value".to_string());
    } else {
        for h_idx in 0..value_cols {
            let mut rem = h_idx;
            let mut parts = vec![String::new(); heading_values.len()];
            for d in (0..heading_values.len()).rev() {
                let len = heading_values[d].len();
                parts[d] = heading_values[d][rem % len].clone();
                rem /= len;
            }
            headers.push(parts.join(" / "));
        }
    }
    let headers = dedup_import_headers(headers);
    let column_model = ColumnModel::new(headers)?;

    let mut rows = Vec::with_capacity(row_count);
    for r_idx in 0..row_count {
        let mut cells = Vec::with_capacity(total_cols);
        // Stub coordinate labels (row-major).
        let mut rem = r_idx;
        let mut stub_labels = vec![String::new(); stub_values.len()];
        for d in (0..stub_values.len()).rev() {
            let len = stub_values[d].len();
            stub_labels[d] = stub_values[d][rem % len].clone();
            rem /= len;
        }
        for label in stub_labels {
            cells.push(CellValue::String(label));
        }
        let base = r_idx * value_cols;
        for c_idx in 0..value_cols {
            let (tok, quoted) = &tokens[base + c_idx];
            cells.push(parse_px_data_token(tok, *quoted));
        }
        rows.push(Row::from_values(cells));
    }

    Grid::with_rows(column_model, rows)
}

/// Splits a Wikitext cell line on `sep` (`"||"` or `"!!"`), ignoring
/// occurrences inside `[[...]]` links or `{{...}}` templates.
fn split_wikitext_inline<'a>(line: &'a str, sep: &str) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let bytes = line.as_bytes();
    let sep_bytes = sep.as_bytes();
    let mut link_depth = 0usize;
    let mut tpl_depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            link_depth += 1;
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b']' && bytes[i + 1] == b']' {
            link_depth = link_depth.saturating_sub(1);
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            tpl_depth += 1;
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'}' && bytes[i + 1] == b'}' {
            tpl_depth = tpl_depth.saturating_sub(1);
            i += 2;
            continue;
        }
        if link_depth == 0
            && tpl_depth == 0
            && bytes[i..].starts_with(sep_bytes)
        {
            parts.push(&line[start..i]);
            i += sep_bytes.len();
            start = i;
            continue;
        }
        i += 1;
    }
    parts.push(&line[start..]);
    parts
}

/// Strips an optional `attr | ` prefix from a single Wikitext cell while
/// preserving pipes inside `[[Page|Display]]` and `{{tpl|arg}}`.
fn strip_wikitext_cell_attrs(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let mut link_depth = 0usize;
    let mut tpl_depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            link_depth += 1;
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b']' && bytes[i + 1] == b']' {
            link_depth = link_depth.saturating_sub(1);
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            tpl_depth += 1;
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'}' && bytes[i + 1] == b'}' {
            tpl_depth = tpl_depth.saturating_sub(1);
            i += 2;
            continue;
        }
        if link_depth == 0 && tpl_depth == 0 && bytes[i] == b'|' {
            return raw[i + 1..].trim();
        }
        i += 1;
    }
    raw.trim()
}

/// Imports the first MediaWiki Wikitext table (`{| ... |}`) from `input`.
/// Supports captions (`|+`), row separators (`|-`), header cells (`!` / `!!`),
/// data cells (`|` / `||`), cell attribute stripping, and wikilinks/templates
/// containing pipes. Enforces [`MAX_IMPORT_BYTES`], [`MAX_COLUMNS`],
/// [`MAX_IMPORT_ROWS`], and [`MAX_TOTAL_CELLS`].
pub fn import_wikitext(input: &str) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(limit_exceeded("import bytes", MAX_IMPORT_BYTES, input.len()));
    }
    let mut in_table = false;
    let mut table_found = false;
    let mut parsed_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut max_cols = 0usize;

    for raw_line in input.lines() {
        let line = raw_line.trim();
        if !in_table {
            if line.starts_with("{|") {
                in_table = true;
                table_found = true;
            }
            continue;
        }
        if line.starts_with("|}") {
            if !current_row.is_empty() {
                max_cols = max_cols.max(current_row.len());
                parsed_rows.push(std::mem::take(&mut current_row));
            }
            break;
        }
        if line.starts_with("|-") {
            if !current_row.is_empty() {
                max_cols = max_cols.max(current_row.len());
                parsed_rows.push(std::mem::take(&mut current_row));
                if parsed_rows.len() > MAX_IMPORT_ROWS + 1 {
                    return Err(limit_exceeded(
                        "rows",
                        MAX_IMPORT_ROWS,
                        parsed_rows.len() - 1,
                    ));
                }
            }
            continue;
        }
        if line.starts_with("|+") || line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('!') {
            for cell in split_wikitext_inline(rest, "!!") {
                current_row.push(strip_wikitext_cell_attrs(cell).to_string());
                if current_row.len() > MAX_COLUMNS {
                    return Err(limit_exceeded("columns", MAX_COLUMNS, current_row.len()));
                }
            }
        } else if let Some(rest) = line.strip_prefix('|') {
            for cell in split_wikitext_inline(rest, "||") {
                current_row.push(strip_wikitext_cell_attrs(cell).to_string());
                if current_row.len() > MAX_COLUMNS {
                    return Err(limit_exceeded("columns", MAX_COLUMNS, current_row.len()));
                }
            }
        } else if let Some(last) = current_row.last_mut() {
            if !last.is_empty() {
                last.push('\n');
            }
            last.push_str(line);
        }
    }

    if !table_found || parsed_rows.is_empty() || max_cols == 0 {
        return Err(RefineError::CsvParse(
            "Wikitext error: no table ({| ... |}) with rows found".to_string(),
        ));
    }

    let mut header_raw = parsed_rows.remove(0);
    if header_raw.len() < max_cols {
        header_raw.resize(max_cols, String::new());
    }
    let headers = dedup_import_headers(header_raw);

    let data_row_count = parsed_rows.len();
    if data_row_count > MAX_IMPORT_ROWS {
        return Err(limit_exceeded("rows", MAX_IMPORT_ROWS, data_row_count));
    }
    let total_cells = (data_row_count as u64).saturating_mul(max_cols as u64);
    if total_cells > MAX_TOTAL_CELLS {
        return Err(limit_exceeded(
            "total cells",
            MAX_TOTAL_CELLS as usize,
            total_cells as usize,
        ));
    }

    let column_model = ColumnModel::new(headers)?;
    let mut rows = Vec::with_capacity(data_row_count);
    for raw_cells in parsed_rows {
        let mut cells = Vec::with_capacity(max_cols);
        for c in 0..max_cols {
            let val = match raw_cells.get(c) {
                Some(s) if !s.is_empty() => CellValue::String(s.clone()),
                _ => CellValue::Null,
            };
            cells.push(val);
        }
        rows.push(Row::from_values(cells));
    }
    Grid::with_rows(column_model, rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_extend::MAX_CELL_EXT_ENTRIES;

    fn opts() -> CsvOptions {
        CsvOptions::default()
    }

    #[test]
    fn basic_csv_with_header_and_inference() {
        let grid = import_csv("name,age,city\nAlice,30,Paris\nBob,25,\n", &opts()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string(), "city".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::string("Paris"));
        // Empty field becomes null.
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
        assert!(row1.get(2).unwrap().is_blank());
    }

    // quoted fields with embedded commas and newlines
    #[test]
    fn quoted_fields_embedded_commas_newlines() {
        let text = "id,quote,note\n1,\"Smith, John\",\"line one\nline two\"\n2,plain,\"a \"\"quoted\"\" word\"\n";
        let grid = import_csv(text, &opts()).unwrap();
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Smith, John"));
        assert_eq!(
            row0.get(2).unwrap().value(),
            &CellValue::string("line one\nline two")
        );
        let row1 = grid.row(1).unwrap();
        assert_eq!(
            row1.get(2).unwrap().value(),
            &CellValue::string("a \"quoted\" word")
        );
    }

    #[test]
    fn tsv_input() {
        let grid = import_csv("a\tb\n1\t2\n", &CsvOptions::tsv()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["a".to_string(), "b".to_string()]
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(2.0)
        );
    }

    // no header mode names columns and treats first row as data
    #[test]
    fn no_hdr_mode_names_cols_treats_first_row() {
        let options = CsvOptions {
            has_header: false,
            ..opts()
        };
        let grid = import_csv("x,1\ny,2\n", &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Column 1".to_string(), "Column 2".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("x")
        );
    }

    // no header mode pads ragged rows to max width
    #[test]
    fn no_hdr_mode_pads_ragged_rows_max_width() {
        let options = CsvOptions {
            has_header: false,
            ..opts()
        };
        let grid = import_csv("a\nb,c\n", &options).unwrap();
        assert_eq!(grid.column_model().len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("a"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn inference_can_be_disabled() {
        let options = CsvOptions {
            infer_numbers: false,
            ..opts()
        };
        let grid = import_csv("n\n3.5\n42\n", &options).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("3.5")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("42")
        );
    }

    // non finite and padded numbers stay strings
    #[test]
    fn non_finite_and_padded_nums_stay_txts() {
        let grid = import_csv("n\nNaN\ninf\n 1.5\n1e3\n.5\n", &opts()).unwrap();
        let col = |i: usize| grid.row(i).unwrap().get(0).unwrap().value().clone();
        assert_eq!(col(0), CellValue::string("NaN"));
        assert_eq!(col(1), CellValue::string("inf"));
        assert_eq!(col(2), CellValue::string(" 1.5"));
        assert_eq!(col(3), CellValue::number(1000.0));
        assert_eq!(col(4), CellValue::number(0.5));
    }

    #[test]
    fn ragged_short_rows_are_padded_with_null() {
        let grid = import_csv("a,b,c\n1,2\n3,4,5\n", &opts()).unwrap();
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.len(), 3);
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::number(5.0));
    }

    #[test]
    fn rows_longer_than_header_are_rejected() {
        let err = import_csv("a,b\n1,2,3\n", &opts()).unwrap_err();
        assert_eq!(
            err,
            RefineError::RowWidthMismatch {
                row: 0,
                expected: 2,
                actual: 3
            }
        );
    }

    #[test]
    fn duplicate_headers_are_rejected() {
        let err = import_csv("a,b,a\n1,2,3\n", &opts()).unwrap_err();
        assert_eq!(err, RefineError::DuplicateColumnName("a".to_string()));
    }

    #[test]
    fn empty_header_names_are_rejected() {
        let err = import_csv("a,,c\n1,2,3\n", &opts()).unwrap_err();
        assert_eq!(err, RefineError::EmptyHeader);
    }

    #[test]
    fn empty_input_is_rejected() {
        assert_eq!(
            import_csv("", &opts()).unwrap_err(),
            RefineError::EmptyColumnModel
        );
        let options = CsvOptions {
            has_header: false,
            ..opts()
        };
        assert_eq!(
            import_csv("", &options).unwrap_err(),
            RefineError::EmptyColumnModel
        );
    }

    #[test]
    fn max_rows_limits_data_rows_only() {
        let options = CsvOptions {
            max_rows: Some(1),
            ..opts()
        };
        let grid = import_csv("a\n1\n2\n3\n", &options).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );

        // A limit of zero keeps the header but no data rows.
        let options = CsvOptions {
            max_rows: Some(0),
            ..opts()
        };
        let grid = import_csv("a\n1\n", &options).unwrap();
        assert_eq!(grid.len(), 0);
        assert_eq!(grid.column_model().len(), 1);
    }

    #[test]
    fn header_row_selection_skips_metadata_rows() {
        // #2199: data files that start with metadata rows; row 3 is
        // the header.
        let text = "meta1,meta2\nmeta3,meta4\nname,age\nAlice,30\nBob,25\n";
        let options = CsvOptions {
            header_row: Some(3),
            ..opts()
        };
        let grid = import_csv(text, &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(25.0)
        );
        // Row 1 as header is the default behavior.
        let options = CsvOptions {
            header_row: Some(1),
            ..opts()
        };
        let grid = import_csv("a,b\n1,2\n", &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["a".to_string(), "b".to_string()]
        );
        assert_eq!(grid.len(), 1);
        // The selection takes precedence over has_header = false.
        let options = CsvOptions {
            has_header: false,
            header_row: Some(2),
            ..opts()
        };
        let grid = import_csv("meta\nname,age\nAlice,30\n", &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 1);
    }

    // header row selection errors and max rows interaction
    #[test]
    fn hdr_row_sel_errs_max_rows_interaction() {
        // Beyond the input's records.
        let options = CsvOptions {
            header_row: Some(5),
            ..opts()
        };
        let err = import_csv("a,b\n1,2\n", &options).unwrap_err();
        assert!(
            err.to_string().contains("header row 5 not found"),
            "{err}"
        );
        // Row numbers are 1-based.
        let options = CsvOptions {
            header_row: Some(0),
            ..opts()
        };
        let err = import_csv("a,b\n", &options).unwrap_err();
        assert!(err.to_string().contains("1-based"), "{err}");
        // max_rows counts the data rows after the selected header.
        let options = CsvOptions {
            header_row: Some(3),
            max_rows: Some(2),
            ..opts()
        };
        let grid = import_csv("m1\nm2\nname\nAlice\nBob\nCarol\n", &options).unwrap();
        assert_eq!(grid.column_model().names(), &["name".to_string()]);
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        // A header-only selection yields zero data rows, not an error.
        let options = CsvOptions {
            header_row: Some(2),
            ..opts()
        };
        let grid = import_csv("m\nname,age\n", &options).unwrap();
        assert_eq!(grid.len(), 0);
        assert_eq!(grid.column_model().len(), 2);
    }

    // csv single quoted sample is never misdetected
    #[test]
    fn csv_single_quoted_sample_never() {
        // #4899 verify-first: the core importer has no format or
        // delimiter detection — the delimiter is an explicit option —
        // so a single-quoted sample cannot be misdetected as TSV
        // here. (The quote-unaware content sniffing that misdetects
        // such files lives in refiners-app's detect_format; see the
        // module docs.) With the delimiter given explicitly, parsing
        // is deterministic; the quote character is not yet
        // configurable, so single quotes are literal characters.
        let text = "'a','b\tc'\n'd','e'\n";
        let grid = import_csv(text, &opts()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["'a'".to_string(), "'b\tc'".to_string()]
        );
        assert_eq!(grid.len(), 1);
        // The same text with the TSV delimiter splits at the embedded
        // tab instead — the caller's choice is authoritative.
        let grid = import_csv(text, &CsvOptions::tsv()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["'a','b".to_string(), "c'".to_string()]
        );
    }

    // skip data rows skips records from the top
    #[test]
    fn skip_data_rows_skips_recs_from_the_top() {
        // #705 relay: master's "Skip Data Rows" (ignoreLines) — N
        // records are discarded from the top before parsing, so the
        // header comes after them.
        let options = CsvOptions {
            skip_data_rows: 2,
            ..opts()
        };
        let grid = import_csv("junk1\njunk2\nname,age\nAlice,30\n", &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        // Skipped records do not count against max_rows.
        let options = CsvOptions {
            skip_data_rows: 1,
            max_rows: Some(1),
            ..opts()
        };
        let grid = import_csv("junk\nname\nAlice\nBob\n", &options).unwrap();
        assert_eq!(grid.column_model().names(), &["name".to_string()]);
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        // header_row counts records AFTER the skipped ones.
        let options = CsvOptions {
            skip_data_rows: 1,
            header_row: Some(2),
            ..opts()
        };
        let grid = import_csv("junk\nmeta\nname,age\nAlice,30\n", &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 1);
        // Skipping beyond the input leaves nothing to parse.
        let options = CsvOptions {
            skip_data_rows: 5,
            ..opts()
        };
        assert!(import_csv("a,b\n1,2\n", &options).is_err());
    }

    #[test]
    fn crlf_line_endings_and_bom_are_handled() {
        let grid = import_csv("\u{FEFF}a,b\r\n1,2\r\n", &opts()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["a".to_string(), "b".to_string()]
        );
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
    }

    #[test]
    fn blank_lines_are_skipped() {
        let grid = import_csv("a,b\n\n1,2\n\n", &opts()).unwrap();
        assert_eq!(grid.len(), 1);
    }

    // header only input yields empty grid with columns
    #[test]
    fn hdr_only_input_yields_emp_grid_with_cols() {
        let grid = import_csv("a,b,c\n", &opts()).unwrap();
        assert_eq!(grid.len(), 0);
        assert_eq!(grid.column_model().len(), 3);
    }

    #[test]
    fn unterminated_quote_at_eof_is_tolerated() {
        // The `csv` crate is deliberately lenient: an unterminated
        // quoted field consumes the rest of the input instead of
        // failing. `RefineError::CsvParse` remains in the API for
        // byte-level entry points where malformed input can occur.
        let grid = import_csv("a,b\n\"unterminated,2\n", &opts()).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("unterminated,2\n")
        );
        assert_eq!(grid.row(0).unwrap().get(1).unwrap().value(), &CellValue::Null);
    }

    // ----- import budgets (resource-exhaustion guards) ----------------

    // oversized header is rejected before padding
    #[test]
    fn oversized_hdr_is_rej_pre_padding() {
        // A header with more fields than MAX_COLUMNS.
        let header = (0..=MAX_COLUMNS)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let text = format!("{header}\nx\n");
        let err = import_csv(&text, &opts()).unwrap_err();
        assert!(matches!(err, RefineError::CsvParse(_)), "{err:?}");
    }

    // quadratic ragged input is rejected before any row is built
    #[test]
    fn quadratic_ragged_input_rej_pre_any_row() {
        // The amplification case: a wide header followed by many
        // one-field rows would pad to width * rows cells. The
        // total-cell budget must fire before any grid allocation.
        let width = 1_000usize;
        let header = (0..width)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        // 20_000 one-field rows x 1_000 columns = 20M cells > limit.
        let rows = "x\n".repeat(20_000);
        let text = format!("{header}\n{rows}");
        let err = import_csv(&text, &opts()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("total cell limit"), "{msg}")
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn input_within_budgets_still_imports() {
        // A ragged import just under the total-cell budget succeeds.
        let width = 100usize;
        let header = (0..width)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let rows = "x\n".repeat(1_000); // 100_000 cells, well under.
        let text = format!("{header}\n{rows}");
        let grid = import_csv(&text, &opts()).unwrap();
        assert_eq!(grid.len(), 1_000);
        assert_eq!(grid.column_model().len(), width);
        assert_eq!(
            grid.row(0).unwrap().get(width - 1).unwrap().value(),
            &CellValue::Null
        );
    }

    #[test]
    fn too_many_rows_are_rejected() {
        // One column, more data rows than MAX_IMPORT_ROWS. The input
        // stays small (2 bytes per row) so the test is cheap.
        let text = format!("a\n{}", "x\n".repeat(MAX_IMPORT_ROWS + 1));
        let err = import_csv(&text, &opts()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("row limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // The user's own max_rows stays a soft limit below the hard cap.
        let options = CsvOptions {
            max_rows: Some(5),
            ..opts()
        };
        let text = format!("a\n{}", "x\n".repeat(MAX_IMPORT_ROWS + 1));
        let grid = import_csv(&text, &options).unwrap();
        assert_eq!(grid.len(), 5);
    }

    // ----- JSON importer ----------------------------------------------------

    #[test]
    fn json_array_of_objects_flattens_to_rows() {
        let text = r#"[{"name":"Alice","age":30},{"name":"Bob","age":25,"city":"Paris"}]"#;
        let grid = import_json(text, &JsonOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "name".to_string(),
                "age".to_string(),
                "city".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        // Missing key pads to null.
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::string("Paris"));
    }

    // json nested objects flatten with path columns
    #[test]
    fn json_nested_objects_flatten_path_cols() {
        let grid = import_json(r#"{"a":{"b":{"c":1}}}"#, &JsonOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["a/b/c".to_string()]);
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
    }

    #[test]
    fn json_column_names_are_not_mangled() {
        // #1017 verify-first: OpenRefine mangles duplicate/nested
        // column names with " - " suffixes; our importer never does.
        // Nested objects flatten to '/'-joined paths, and the rare
        // within-row path collision (a literal key that equals a
        // nested path) gets an index suffix.
        let grid = import_json(
            r#"[{"a": {"b": 1}, "a/b": 2, "c": [1, 2]}]"#,
            &JsonOptions::default(),
        )
        .unwrap();
        let names = grid.column_model().names();
        assert_eq!(
            names,
            &[
                "a/b".to_string(),
                "a/b[2]".to_string(),
                "c".to_string(),
            ]
        );
        assert!(!names.iter().any(|n| n.contains(" - ")));
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(2.0)
        );
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("[1,2]")
        );
    }

    // json max depth renders deeper objects as text
    #[test]
    fn json_max_depth_renders_deeper_objects() {
        let options = JsonOptions {
            max_depth: 1,
            ..JsonOptions::default()
        };
        let grid = import_json(r#"{"a":{"b":1}}"#, &options).unwrap();
        assert_eq!(grid.column_model().names(), &["a".to_string()]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("{\"b\":1}")
        );
    }

    #[test]
    fn json_nested_arrays_render_as_json_text() {
        let grid = import_json(r#"{"tags":["x","y"]}"#, &JsonOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["tags".to_string()]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("[\"x\",\"y\"]")
        );
    }

    #[test]
    fn json_record_path_selects_the_rows() {
        let options = JsonOptions {
            record_path: vec!["response".to_string(), "results".to_string()],
            ..JsonOptions::default()
        };
        let grid =
            import_json(r#"{"response":{"results":[{"id":1},{"id":2}]}}"#, &options).unwrap();
        assert_eq!(grid.column_model().names(), &["id".to_string()]);
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::number(2.0)
        );
        // A missing segment is an error.
        let options = JsonOptions {
            record_path: vec!["nope".to_string()],
            ..JsonOptions::default()
        };
        assert!(matches!(
            import_json(r#"{"a":[{"b":1}]}"#, &options).unwrap_err(),
            RefineError::CsvParse(_)
        ));
        // A segment through a non-object is an error.
        let options = JsonOptions {
            record_path: vec!["a".to_string(), "b".to_string()],
            ..JsonOptions::default()
        };
        assert!(matches!(
            import_json(r#"{"a":1}"#, &options).unwrap_err(),
            RefineError::CsvParse(_)
        ));
    }

    // json scalar rows use the anonymous column
    #[test]
    fn json_scalar_rows_use_the_anonymous_col() {
        let grid = import_json(r#"["a","b"]"#, &JsonOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["_".to_string()]);
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("a")
        );
        // A root scalar is a single row.
        let grid = import_json(r#""hello""#, &JsonOptions::default()).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello")
        );
    }

    #[test]
    fn json_types_map_to_cell_values() {
        let grid =
            import_json(r#"{"a":null,"b":true,"c":"x","d":1.5}"#, &JsonOptions::default())
                .unwrap();
        let row = grid.row(0).unwrap();
        assert_eq!(row.get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(row.get(1).unwrap().value(), &CellValue::boolean(true));
        assert_eq!(row.get(2).unwrap().value(), &CellValue::string("x"));
        assert_eq!(row.get(3).unwrap().value(), &CellValue::number(1.5));
    }

    #[test]
    fn json_trim_strings_option() {
        let options = JsonOptions {
            trim_strings: true,
            ..JsonOptions::default()
        };
        let grid = import_json(r#"{"a":"  x  "}"#, &options).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("x")
        );
        // Default: whitespace preserved.
        let grid = import_json(r#"{"a":"  x  "}"#, &JsonOptions::default()).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("  x  ")
        );
    }

    // json malformed and hostile input is rejected
    #[test]
    fn json_malformed_and_hostile_input_is_rej() {
        // Malformed JSON.
        assert!(matches!(
            import_json("{not json", &JsonOptions::default()).unwrap_err(),
            RefineError::CsvParse(_)
        ));
        // Deep nesting beyond serde_json's parse-time cap (128).
        let deep = format!("{}0{}", "[".repeat(200), "]".repeat(200));
        let err = import_json(&deep, &JsonOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("JSON parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // An empty array yields no columns.
        assert_eq!(
            import_json("[]", &JsonOptions::default()).unwrap_err(),
            RefineError::EmptyColumnModel
        );
    }

    #[test]
    fn json_budgets_are_enforced() {
        // More columns than MAX_COLUMNS.
        let mut text = String::from("[{");
        for i in 0..=MAX_COLUMNS {
            text.push_str(&format!("\"k{i}\":1,"));
        }
        text.pop();
        text.push_str("}]");
        let err = import_json(&text, &JsonOptions::default()).unwrap_err();
        assert!(matches!(err, RefineError::CsvParse(_)), "{err:?}");

        // Rows x columns over MAX_TOTAL_CELLS: one wide row plus many
        // narrow rows that would pad quadratically.
        let mut text = String::from("[{");
        for i in 0..5000 {
            text.push_str(&format!("\"k{i}\":1,"));
        }
        text.pop();
        text.push('}');
        for _ in 0..3000 {
            text.push_str(",{\"k0\":1}");
        }
        text.push(']');
        let err = import_json(&text, &JsonOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("total cell limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }

        // The soft max_rows limit still applies below the hard caps.
        let options = JsonOptions {
            max_rows: Some(2),
            ..JsonOptions::default()
        };
        let grid = import_json(r#"[{"a":1},{"a":2},{"a":3}]"#, &options).unwrap();
        assert_eq!(grid.len(), 2);
    }

    // ----- XML importer -----------------------------------------------------

    #[test]
    fn xml_repeated_children_become_rows() {
        let text = "<rows><row><name>Alice</name><age>30</age></row><row><name>Bob</name></row></rows>";
        let grid = import_xml(text, &XmlOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
    }

    // xml distinct child tags make the root the row
    #[test]
    fn xml_distinct_child_tags_make_root_row() {
        let grid = import_xml(
            "<person><name>Alice</name><age>30</age></person>",
            &XmlOptions::default(),
        )
        .unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 1);
    }

    // xml record element overrides the heuristic
    #[test]
    fn xml_rec_element_ovr_the_heuristic() {
        let options = XmlOptions {
            record_element: Some("item".to_string()),
            ..XmlOptions::default()
        };
        let grid = import_xml(
            "<a><b><item><x>1</x></item></b><item><x>2</x></item></a>",
            &options,
        )
        .unwrap();
        assert_eq!(grid.column_model().names(), &["x".to_string()]);
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::number(2.0)
        );
    }

    #[test]
    fn xml_record_element_accepts_a_tag_path() {
        // #2992: a '/'-joined tag path from the root element.
        let text = "<root><group><item><a>1</a></item><item><a>2</a></item></group><item><a>3</a></item></root>";
        // Bare tag name: any depth (existing behavior) — all 3 items.
        let options = XmlOptions {
            record_element: Some("item".to_string()),
            ..XmlOptions::default()
        };
        let grid = import_xml(text, &options).unwrap();
        assert_eq!(grid.len(), 3);
        // Path-qualified: only the items under <group>.
        let options = XmlOptions {
            record_element: Some("root/group/item".to_string()),
            ..XmlOptions::default()
        };
        let grid = import_xml(text, &options).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::number(2.0)
        );
        // The first segment must name the root element.
        let options = XmlOptions {
            record_element: Some("other/group/item".to_string()),
            ..XmlOptions::default()
        };
        assert!(import_xml(text, &options).is_err());
        // Empty segments are rejected.
        let options = XmlOptions {
            record_element: Some("root//item".to_string()),
            ..XmlOptions::default()
        };
        assert!(import_xml(text, &options).is_err());
    }

    #[test]
    fn xml_attributes_become_columns() {
        // One child, so the root is the row; its attribute and the
        // child element both become columns.
        let grid = import_xml(r#"<row id="1"><name>A</name></row>"#, &XmlOptions::default())
            .unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["@id".to_string(), "name".to_string()]
        );
        let row = grid.row(0).unwrap();
        assert_eq!(row.get(0).unwrap().value(), &CellValue::number(1.0));
        assert_eq!(row.get(1).unwrap().value(), &CellValue::string("A"));
    }

    // xml nested elements flatten with path columns
    #[test]
    fn xml_nested_elements_flatten_path_cols() {
        let grid = import_xml(
            "<row><address><city>Paris</city></address></row>",
            &XmlOptions::default(),
        )
        .unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["address/city".to_string()]
        );
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Paris")
        );
    }

    #[test]
    fn xml_duplicate_paths_get_an_index_suffix() {
        let options = XmlOptions {
            record_element: Some("row".to_string()),
            ..XmlOptions::default()
        };
        let grid = import_xml("<row><tag>a</tag><tag>b</tag></row>", &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["tag".to_string(), "tag[2]".to_string()]
        );
        let row = grid.row(0).unwrap();
        assert_eq!(row.get(0).unwrap().value(), &CellValue::string("a"));
        assert_eq!(row.get(1).unwrap().value(), &CellValue::string("b"));
    }

    #[test]
    fn xml_infer_numbers_can_be_disabled() {
        let options = XmlOptions {
            infer_numbers: false,
            ..XmlOptions::default()
        };
        let grid = import_xml("<r><age>30</age></r>", &options).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("30")
        );
        // Default: inferred.
        let grid = import_xml("<r><age>30</age></r>", &XmlOptions::default()).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(30.0)
        );
    }

    // xml malformed dtd and empty input are rejected
    #[test]
    fn xml_malformed_dtd_and_emp_input_are_rej() {
        // Mismatched tags.
        assert!(matches!(
            import_xml("<r><a></r>", &XmlOptions::default()).unwrap_err(),
            RefineError::CsvParse(_)
        ));
        // DTDs are rejected outright (billion-laughs guard).
        assert!(matches!(
            import_xml("<!DOCTYPE r [<!ENTITY x \"y\">]><r>&x;</r>", &XmlOptions::default())
                .unwrap_err(),
            RefineError::CsvParse(_)
        ));
        // No root element.
        assert!(matches!(
            import_xml("", &XmlOptions::default()).unwrap_err(),
            RefineError::CsvParse(_)
        ));
        assert!(matches!(
            import_xml("just text", &XmlOptions::default()).unwrap_err(),
            RefineError::CsvParse(_)
        ));
    }

    #[test]
    fn xml_deep_nesting_is_handled_iteratively() {
        // 10_000 levels of nesting: the parser and the flattening walk
        // are both iterative, so this cannot overflow the stack.
        let depth = 10_000;
        let text = format!("{}x{}", "<a>".repeat(depth), "</a>".repeat(depth));
        let grid = import_xml(&text, &XmlOptions::default()).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(grid.column_model().len(), 1);
    }

    #[test]
    fn xml_budgets_are_enforced() {
        // More columns than MAX_COLUMNS (distinct child tags, so the
        // root is the row).
        let mut text = String::from("<r>");
        for i in 0..=MAX_COLUMNS {
            text.push_str(&format!("<c{i}>1</c{i}>"));
        }
        text.push_str("</r>");
        let err = import_xml(&text, &XmlOptions::default()).unwrap_err();
        assert!(matches!(err, RefineError::CsvParse(_)), "{err:?}");

        // Rows x columns over MAX_TOTAL_CELLS.
        let mut text = String::from("<rows><row>");
        for i in 0..5000 {
            text.push_str(&format!("<c{i}>1</c{i}>"));
        }
        text.push_str("</row>");
        for _ in 0..3000 {
            text.push_str("<row><c0>1</c0></row>");
        }
        text.push_str("</rows>");
        let err = import_xml(&text, &XmlOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("total cell limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }

        // The soft max_rows limit still applies below the hard caps.
        let options = XmlOptions {
            max_rows: Some(2),
            ..XmlOptions::default()
        };
        let grid = import_xml(
            "<rows><row><a>1</a></row><row><a>2</a></row><row><a>3</a></row></rows>",
            &options,
        )
        .unwrap();
        assert_eq!(grid.len(), 2);
    }

    // ----- fixed-width importer ----------------------------------------------

    fn fw(widths: &[usize]) -> FixedWidthOptions {
        FixedWidthOptions {
            column_widths: widths.to_vec(),
            ..FixedWidthOptions::default()
        }
    }

    #[test]
    fn fixed_width_basic_parse() {
        let grid = import_fixed_width("Alice30\nBobby25\n", &fw(&[5, 2])).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Column 1".to_string(), "Column 2".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Bobby"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::number(25.0));
    }

    #[test]
    fn fixed_width_short_lines_yield_null_cells() {
        let grid = import_fixed_width("Alice30\nBob\n", &fw(&[5, 2, 4])).unwrap();
        assert_eq!(grid.column_model().len(), 3);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
    }

    // fixed width long lines residual ignored or captured
    #[test]
    fn fixed_width_long_lines_residual_ignored() {
        // Default: residual text past the last column is ignored.
        let grid = import_fixed_width("abcdefgh\n", &fw(&[3, 2])).unwrap();
        assert_eq!(grid.column_model().len(), 2);
        let row = grid.row(0).unwrap();
        assert_eq!(row.get(0).unwrap().value(), &CellValue::string("abc"));
        assert_eq!(row.get(1).unwrap().value(), &CellValue::string("de"));

        // Opt-in: residual captured in an extra trailing column, with
        // null padding for lines without residual.
        let options = FixedWidthOptions {
            column_widths: vec![3, 2],
            capture_overflow: true,
            ..FixedWidthOptions::default()
        };
        let grid = import_fixed_width("abcdefgh\nxy\n", &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "Column 1".to_string(),
                "Column 2".to_string(),
                "Column 3".to_string()
            ]
        );
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::string("fgh"));
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("xy"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn fixed_width_trim_and_blank_cells() {
        let options = FixedWidthOptions {
            column_widths: vec![4],
            trim_strings: true,
            ..FixedWidthOptions::default()
        };
        let grid = import_fixed_width("  x \n    \n", &options).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("x")
        );
        // All-whitespace cell trims to empty, which maps to null.
        assert_eq!(grid.row(1).unwrap().get(0).unwrap().value(), &CellValue::Null);
        // Default: whitespace preserved.
        let grid = import_fixed_width("  x \n", &fw(&[4])).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("  x ")
        );
    }

    #[test]
    fn fixed_width_skip_lines_and_empty_input() {
        let options = FixedWidthOptions {
            column_widths: vec![2],
            skip_lines: 2,
            ..FixedWidthOptions::default()
        };
        let grid = import_fixed_width("h1\nh2\naa\nbb\n", &options).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("aa")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("bb")
        );
        // Empty input keeps the generated columns (like CSV header-only).
        let grid = import_fixed_width("", &fw(&[2, 2])).unwrap();
        assert_eq!(grid.len(), 0);
        assert_eq!(grid.column_model().len(), 2);
    }

    // fixed width zero width column yields null
    #[test]
    fn fixed_width_zero_width_col_yields_null() {
        let grid = import_fixed_width("abcd\n", &fw(&[2, 0, 2])).unwrap();
        let row = grid.row(0).unwrap();
        assert_eq!(row.get(0).unwrap().value(), &CellValue::string("ab"));
        assert_eq!(row.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row.get(2).unwrap().value(), &CellValue::string("cd"));
    }

    #[test]
    fn fixed_width_budgets_and_errors() {
        // No column widths.
        assert!(matches!(
            import_fixed_width("abc\n", &FixedWidthOptions::default()).unwrap_err(),
            RefineError::CsvParse(_)
        ));
        // Too many columns.
        let options = FixedWidthOptions {
            column_widths: vec![1; MAX_COLUMNS + 1],
            ..FixedWidthOptions::default()
        };
        assert!(matches!(
            import_fixed_width("abc\n", &options).unwrap_err(),
            RefineError::CsvParse(_)
        ));
        // Rows x columns over MAX_TOTAL_CELLS (cheap input: narrow lines).
        let options = FixedWidthOptions {
            column_widths: vec![1; 5000],
            ..FixedWidthOptions::default()
        };
        let text = "x\n".repeat(3000);
        let err = import_fixed_width(&text, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("total cell limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Soft max_rows limit.
        let options = FixedWidthOptions {
            column_widths: vec![2],
            max_rows: Some(2),
            ..FixedWidthOptions::default()
        };
        let grid = import_fixed_width("aa\nbb\ncc\n", &options).unwrap();
        assert_eq!(grid.len(), 2);
    }

    // ----- multi-file orchestration -------------------------------------------

    #[test]
    fn multi_file_same_format_merge() {
        let files = [
            (
                "a.csv",
                "name,age\nAlice,30\n",
                ImportFormat::Csv(CsvOptions::default()),
            ),
            (
                "b.csv",
                "name,age\nBob,25\n",
                ImportFormat::Csv(CsvOptions::default()),
            ),
        ];
        let grid = import_multiple(&files, &MultiFileOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(25.0)
        );
    }

    // multi file mixed formats and column reconciliation
    #[test]
    fn multi_file_mixed_fmts_and_col_recon() {
        let files = [
            (
                "a.csv",
                "name,age\nAlice,30\n",
                ImportFormat::Csv(CsvOptions::default()),
            ),
            (
                "b.json",
                r#"[{"name":"Bob","city":"Paris"}]"#,
                ImportFormat::Json(JsonOptions::default()),
            ),
        ];
        let grid = import_multiple(&files, &MultiFileOptions::default()).unwrap();
        // csv columns first, then the json-only column appended.
        assert_eq!(
            grid.column_model().names(),
            &[
                "name".to_string(),
                "age".to_string(),
                "city".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::string("Paris"));
    }

    #[test]
    fn multi_file_column_order_is_first_seen() {
        let files = [
            ("a.csv", "b,a\n1,2\n", ImportFormat::Csv(CsvOptions::default())),
            ("b.csv", "a,c\n3,4\n", ImportFormat::Csv(CsvOptions::default())),
        ];
        let grid = import_multiple(&files, &MultiFileOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["b".to_string(), "a".to_string(), "c".to_string()]
        );
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::number(1.0));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(2.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::number(3.0));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::number(4.0));
    }

    #[test]
    fn multi_file_all_formats() {
        let files = [
            ("a.csv", "name\nAlice\n", ImportFormat::Csv(CsvOptions::default())),
            (
                "b.json",
                r#"[{"name":"Bob"}]"#,
                ImportFormat::Json(JsonOptions::default()),
            ),
            (
                "c.xml",
                "<rows><row><name>Cid</name></row><row><name>Dee</name></row></rows>",
                ImportFormat::Xml(XmlOptions::default()),
            ),
            (
                "d.txt",
                "Dana",
                ImportFormat::FixedWidth(fw(&[4])),
            ),
        ];
        let grid = import_multiple(&files, &MultiFileOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "Column 1".to_string()]
        );
        assert_eq!(grid.len(), 5);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("Cid")
        );
        // The fixed-width row lands in its generated column only.
        let row4 = grid.row(4).unwrap();
        assert_eq!(row4.get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(row4.get(1).unwrap().value(), &CellValue::string("Dana"));
    }

    #[test]
    fn multi_file_rdf_and_csv_merge() {
        let files = [
            (
                "people.csv",
                "subject,city\nhttp://ex/a,Paris\n",
                ImportFormat::Csv(CsvOptions::default()),
            ),
            (
                "data.ttl",
                "@prefix ex: <http://ex/> .\nex:a ex:name \"Alice\" .\n",
                ImportFormat::Rdf(RdfOptions::default()),
            ),
        ];
        let grid = import_multiple(&files, &MultiFileOptions::default()).unwrap();
        // CSV columns first, then the RDF-only predicate column
        // appended; the shared "subject" column reconciles by name.
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "city".to_string(),
                "http://ex/name".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(
            row0.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Paris"));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(
            row1.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::string("Alice"));
    }

    #[test]
    fn multi_file_provenance_column() {
        let options = MultiFileOptions {
            add_provenance_column: true,
        };
        let files = [
            ("a.csv", "name\nAlice\n", ImportFormat::Csv(CsvOptions::default())),
            ("b.csv", "name\nBob\n", ImportFormat::Csv(CsvOptions::default())),
        ];
        let grid = import_multiple(&files, &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["name".to_string(), "_source".to_string()]
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("a.csv")
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("b.csv")
        );
        // Collision with an existing _source column is an error.
        let files = [(
            "a.csv",
            "_source\nx\n",
            ImportFormat::Csv(CsvOptions::default()),
        )];
        assert!(matches!(
            import_multiple(&files, &options).unwrap_err(),
            RefineError::CsvParse(_)
        ));
    }

    #[test]
    fn multi_file_budget_on_merged_grid() {
        // File 1: 5000 columns, 1 row. File 2: 1 column, 3000 rows.
        // Merged: 3001 rows x 5000 columns > MAX_TOTAL_CELLS.
        let mut header = String::new();
        for i in 0..5000 {
            header.push_str(&format!("c{i},"));
        }
        header.pop();
        let file1 = format!("{header}\nx\n");
        let mut file2 = String::from("c0\n");
        for _ in 0..3000 {
            file2.push_str("v\n");
        }
        let files = [
            (
                "wide.csv",
                file1.as_str(),
                ImportFormat::Csv(CsvOptions::default()),
            ),
            (
                "tall.csv",
                file2.as_str(),
                ImportFormat::Csv(CsvOptions::default()),
            ),
        ];
        let err = import_multiple(&files, &MultiFileOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("total cell limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn multi_file_fail_fast_and_empty_input() {
        // The first file's error wins; the second file is never read.
        let files = [
            (
                "bad.json",
                "{not json",
                ImportFormat::Json(JsonOptions::default()),
            ),
            (
                "bad.xml",
                "<r><a></r>",
                ImportFormat::Xml(XmlOptions::default()),
            ),
        ];
        let err = import_multiple(&files, &MultiFileOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("JSON parse error"), "first error wins: {msg}")
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Empty file list.
        assert_eq!(
            import_multiple(&[], &MultiFileOptions::default()).unwrap_err(),
            RefineError::EmptyColumnModel
        );
    }

    // ----- Excel / ODS importer (calamine) -----------------------------------

    /// A calamine string cell, for synthetic-row tests.
    fn s(v: &str) -> calamine::Data {
        calamine::Data::String(v.to_string())
    }

    /// CRC-32 (IEEE 802.3, as used by ZIP), computed bitwise.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// Builds a store-only (uncompressed) ZIP archive from
    /// (name, contents) entries — just enough structure for
    /// calamine's XLSX/ODS readers. Test-only: no compression, no
    /// data descriptors, and local headers kept consistent with the
    /// central directory (calamine reads with header-consistency
    /// enforced).
    fn zip_store(entries: &[(&str, &[u8])]) -> Vec<u8> {
        fn u16le(out: &mut Vec<u8>, v: u16) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        fn u32le(out: &mut Vec<u8>, v: u32) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let mut out: Vec<u8> = Vec::new();
        let mut offsets: Vec<u32> = Vec::with_capacity(entries.len());
        for (name, contents) in entries {
            offsets.push(out.len() as u32);
            let crc = crc32(contents);
            let size = contents.len() as u32;
            u32le(&mut out, 0x0403_4b50); // local file header signature
            u16le(&mut out, 20); // version needed to extract
            u16le(&mut out, 0); // general purpose flags
            u16le(&mut out, 0); // compression method: store
            u16le(&mut out, 0); // last mod file time
            u16le(&mut out, 0x21); // last mod file date: 1980-01-01
            u32le(&mut out, crc);
            u32le(&mut out, size); // compressed size
            u32le(&mut out, size); // uncompressed size
            u16le(&mut out, name.len() as u16);
            u16le(&mut out, 0); // extra field length
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(contents);
        }
        let cd_offset = out.len() as u32;
        let mut central: Vec<u8> = Vec::new();
        for ((name, contents), &offset) in entries.iter().zip(offsets.iter()) {
            let crc = crc32(contents);
            let size = contents.len() as u32;
            u32le(&mut central, 0x0201_4b50); // central header signature
            u16le(&mut central, 20); // version made by
            u16le(&mut central, 20); // version needed to extract
            u16le(&mut central, 0); // flags
            u16le(&mut central, 0); // method: store
            u16le(&mut central, 0); // mod time
            u16le(&mut central, 0x21); // mod date
            u32le(&mut central, crc);
            u32le(&mut central, size);
            u32le(&mut central, size);
            u16le(&mut central, name.len() as u16);
            u16le(&mut central, 0); // extra field length
            u16le(&mut central, 0); // comment length
            u16le(&mut central, 0); // disk number start
            u16le(&mut central, 0); // internal attributes
            u32le(&mut central, 0); // external attributes
            u32le(&mut central, offset); // local header offset
            central.extend_from_slice(name.as_bytes());
        }
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        u32le(&mut out, 0x0605_4b50); // end of central directory
        u16le(&mut out, 0); // disk number
        u16le(&mut out, 0); // disk with the central directory
        u16le(&mut out, entries.len() as u16); // entries on this disk
        u16le(&mut out, entries.len() as u16); // total entries
        u32le(&mut out, cd_size);
        u32le(&mut out, cd_offset);
        u16le(&mut out, 0); // comment length
        out
    }

    /// Builds a minimal in-memory XLSX workbook from (sheet name,
    /// sheetData inner XML) pairs plus an optional sharedStrings.xml
    /// document. The parts are deliberately minimal (no content-types,
    /// styles, theme or dimension parts — calamine does not require
    /// them).
    fn xlsx_fixture(sheets: &[(&str, &str)], shared_strings: Option<&str>) -> Vec<u8> {
        let mut workbook = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>");
        let mut rels = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
        let mut parts: Vec<(String, Vec<u8>)> = vec![(
            "_rels/.rels".to_string(),
            b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>".to_vec(),
        )];
        for (i, (name, body)) in sheets.iter().enumerate() {
            let rid = format!("rId{}", i + 1);
            let target = format!("worksheets/sheet{}.xml", i + 1);
            workbook.push_str(&format!(
                "<sheet name=\"{name}\" sheetId=\"{}\" r:id=\"{rid}\"/>",
                i + 1
            ));
            rels.push_str(&format!(
                "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"{target}\"/>"
            ));
            let sheet_xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{body}</sheetData></worksheet>"
            );
            parts.push((format!("xl/{target}"), sheet_xml.into_bytes()));
        }
        workbook.push_str("</sheets></workbook>");
        rels.push_str("</Relationships>");
        parts.push(("xl/workbook.xml".to_string(), workbook.into_bytes()));
        parts.push(("xl/_rels/workbook.xml.rels".to_string(), rels.into_bytes()));
        if let Some(ss) = shared_strings {
            parts.push(("xl/sharedStrings.xml".to_string(), ss.as_bytes().to_vec()));
        }
        let refs: Vec<(&str, &[u8])> = parts
            .iter()
            .map(|(name, contents)| (name.as_str(), contents.as_slice()))
            .collect();
        zip_store(&refs)
    }

    /// Builds a minimal in-memory ODS from a content.xml document.
    fn ods_fixture(content_xml: &str) -> Vec<u8> {
        let entries: [(&str, &[u8]); 3] = [
            (
                "mimetype",
                &b"application/vnd.oasis.opendocument.spreadsheet"[..],
            ),
            (
                "META-INF/manifest.xml",
                &b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"/>"[..],
            ),
            ("content.xml", content_xml.as_bytes()),
        ];
        zip_store(&entries)
    }

    #[test]
    fn xls_cell_type_mapping() {
        use calamine::Data;
        // Numbers; non-finite floats stay strings (as in CSV
        // inference).
        assert_eq!(xls_cell_value(&Data::Int(42), false), CellValue::number(42.0));
        assert_eq!(
            xls_cell_value(&Data::Float(3.5), false),
            CellValue::number(3.5)
        );
        assert_eq!(
            xls_cell_value(&Data::Float(f64::NAN), false),
            CellValue::string("NaN")
        );
        // Strings: no number inference; empty becomes null.
        assert_eq!(
            xls_cell_value(&s("30"), false),
            CellValue::string("30")
        );
        assert_eq!(xls_cell_value(&s(""), false), CellValue::Null);
        // Trimming is opt-in.
        assert_eq!(
            xls_cell_value(&s("  x  "), true),
            CellValue::string("x")
        );
        assert_eq!(xls_cell_value(&s("   "), true), CellValue::Null);
        assert_eq!(
            xls_cell_value(&s("  x  "), false),
            CellValue::string("  x  ")
        );
        // Booleans, errors, empty cells.
        assert_eq!(
            xls_cell_value(&Data::Bool(true), false),
            CellValue::boolean(true)
        );
        assert_eq!(
            xls_cell_value(&Data::Error(calamine::CellErrorType::Div0), false),
            CellValue::error("#DIV/0!")
        );
        assert_eq!(xls_cell_value(&Data::Empty, false), CellValue::Null);
        // ISO date/duration strings pass through as strings; empty
        // ones become null.
        assert_eq!(
            xls_cell_value(&Data::DateTimeIso("2025-10-13T12:59:02".to_string()), false),
            CellValue::string("2025-10-13T12:59:02")
        );
        assert_eq!(
            xls_cell_value(&Data::DurationIso("PT12H".to_string()), false),
            CellValue::string("PT12H")
        );
        assert_eq!(
            xls_cell_value(&Data::DateTimeIso(String::new()), false),
            CellValue::Null
        );
    }

    #[test]
    fn xls_datetime_cells_become_iso_dates() {
        use calamine::{Data, ExcelDateTime, ExcelDateTimeType};
        // Serial 45943.541 = 2025-10-13 12:59:02.400 (calamine's own
        // documented example); sub-second precision is dropped.
        let dt = ExcelDateTime::new(45943.541, ExcelDateTimeType::DateTime, false);
        assert_eq!(
            xls_cell_value(&Data::DateTime(dt), false),
            CellValue::Date("2025-10-13T12:59:02Z".to_string())
        );
        // Excel's 1900 leap-year bug: serial 60 converts to the
        // invalid 1900-02-29, which fails date validation and falls
        // back to a plain string instead of failing the import.
        let leap_bug = ExcelDateTime::new(60.0, ExcelDateTimeType::DateTime, false);
        assert_eq!(
            xls_cell_value(&Data::DateTime(leap_bug), false),
            CellValue::string("1900-02-29T00:00:00Z")
        );
        // Duration-formatted cells become the raw serial as a string.
        let duration = ExcelDateTime::new(0.5, ExcelDateTimeType::TimeDelta, false);
        assert_eq!(
            xls_cell_value(&Data::DateTime(duration), false),
            CellValue::string("0.5")
        );
    }

    // xls header names are trimmed and generated for blanks
    #[test]
    fn xls_hdr_names_trimmed_generated_blanks() {
        use calamine::Data;
        assert_eq!(xls_header_name(&Data::Empty, 0, false), "Column 1");
        // Header names are always trimmed, even with trim_strings
        // off; a whitespace-only name is blank and gets generated.
        assert_eq!(xls_header_name(&s("  "), 1, false), "Column 2");
        assert_eq!(xls_header_name(&s(" Name "), 2, false), "Name");
        // Numbers stringify without a trailing ".0".
        assert_eq!(xls_header_name(&Data::Float(30.0), 3, false), "30");
        assert_eq!(xls_header_name(&Data::Bool(true), 4, false), "true");
        assert_eq!(
            xls_header_name(&Data::Error(calamine::CellErrorType::NA), 5, false),
            "Column 6"
        );
    }

    // xls rows to grid headers types and blank names
    #[test]
    fn xls_rows_grid_hdrs_types_blank_names() {
        let header = [s("Name"), s("Age"), calamine::Data::Empty];
        let alice = [s("Alice"), calamine::Data::Float(30.0), calamine::Data::Bool(true)];
        let bob = [s("Bob"), calamine::Data::Int(25), calamine::Data::Empty];
        let rows: Vec<&[calamine::Data]> = vec![&header[..], &alice[..], &bob[..]];
        let grid = xls_rows_to_grid(&rows, 3, &XlsOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Name".to_string(), "Age".to_string(), "Column 3".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::boolean(true));
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::number(25.0));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
    }

    // xls rows to grid header rows and generated names
    #[test]
    fn xls_rows_grid_hdr_rows_generated_names() {
        let r0 = [s("h1"), s("h2")];
        let r1 = [s("skip"), s("me")];
        let r2 = [s("a"), calamine::Data::Int(1)];
        let rows: Vec<&[calamine::Data]> = vec![&r0[..], &r1[..], &r2[..]];
        // Two header rows: names come from the first; the second is
        // consumed, not imported as data.
        let options = XlsOptions {
            header_rows: 2,
            ..XlsOptions::default()
        };
        let grid = xls_rows_to_grid(&rows, 2, &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["h1".to_string(), "h2".to_string()]
        );
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("a")
        );
        // No header: every row is data and names are generated.
        let options = XlsOptions {
            header_rows: 0,
            ..XlsOptions::default()
        };
        let grid = xls_rows_to_grid(&rows, 2, &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Column 1".to_string(), "Column 2".to_string()]
        );
        assert_eq!(grid.len(), 3);
    }

    // xls rows to grid skips empty rows and applies max rows
    #[test]
    fn xls_rows_grid_skips_emp_rows_applies_max() {
        let header = [s("A")];
        let full = [calamine::Data::Int(1)];
        let empty = [calamine::Data::Empty];
        let blank_str = [s("")];
        let rows: Vec<&[calamine::Data]> = vec![
            &header[..],
            &full[..],
            &empty[..],
            &blank_str[..],
            &full[..],
        ];
        // Default: all-blank rows (empty cells or empty strings) are
        // dropped and do not count against max_rows.
        let options = XlsOptions {
            max_rows: Some(1),
            ..XlsOptions::default()
        };
        let grid = xls_rows_to_grid(&rows, 1, &options).unwrap();
        assert_eq!(grid.len(), 1);
        // Keeping empty rows: they import as all-null rows.
        let options = XlsOptions {
            skip_empty_rows: false,
            ..XlsOptions::default()
        };
        let grid = xls_rows_to_grid(&rows, 1, &options).unwrap();
        assert_eq!(grid.len(), 4);
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::Null
        );
    }

    // xls rows to grid enforces budgets before building
    #[test]
    fn xls_rows_grid_enforces_budgets_pre() {
        let row = [calamine::Data::Int(1)];
        // Column budget: checked from the width alone.
        let rows: Vec<&[calamine::Data]> = vec![&row[..]];
        let err = xls_rows_to_grid(&rows, MAX_COLUMNS + 1, &XlsOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("column limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Row budget: MAX_IMPORT_ROWS+1 kept data rows. All rows
        // share one slice, so the test input stays small.
        let header = [s("A")];
        let mut rows: Vec<&[calamine::Data]> = vec![&header[..]];
        rows.extend(std::iter::repeat_n(&row[..], MAX_IMPORT_ROWS + 1));
        let err = xls_rows_to_grid(&rows, 1, &XlsOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("row limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Total-cell budget: 1001 kept rows x 10_000 columns would
        // pad to 10_010_000 cells (> MAX_TOTAL_CELLS; 1000 x 10_000
        // would be exactly at the limit and pass). The error is
        // raised in the planning pass, before any cell value is
        // built.
        let mut rows: Vec<&[calamine::Data]> = vec![&header[..]];
        rows.extend(std::iter::repeat_n(&row[..], 1001));
        let err = xls_rows_to_grid(&rows, MAX_COLUMNS, &XlsOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("total cell limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn import_xls_reads_xlsx_cells_end_to_end() {
        let body = concat!(
            "<row>",
            "<c t=\"inlineStr\"><is><t>Name</t></is></c>",
            "<c t=\"inlineStr\"><is><t>Age</t></is></c>",
            "<c t=\"inlineStr\"><is><t>Valid</t></is></c>",
            "<c t=\"inlineStr\"><is><t>Note</t></is></c>",
            "</row>",
            "<row>",
            "<c t=\"inlineStr\"><is><t>Alice</t></is></c>",
            "<c><v>30</v></c>",
            "<c t=\"b\"><v>1</v></c>",
            "<c t=\"e\"><v>#DIV/0!</v></c>",
            "</row>",
            "<row>",
            "<c t=\"s\"><v>0</v></c>",
            "<c><v>25.5</v></c>",
            "<c t=\"b\"><v>0</v></c>",
            "<c/>",
            "</row>"
        );
        let shared_strings = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"1\" uniqueCount=\"1\"><si><t>Bob</t></si></sst>";
        let data = xlsx_fixture(&[("Sheet1", body)], Some(shared_strings));
        let grid = import_xls(&data, &XlsOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "Name".to_string(),
                "Age".to_string(),
                "Valid".to_string(),
                "Note".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::boolean(true));
        assert_eq!(
            row0.get(3).unwrap().value(),
            &CellValue::error("#DIV/0!")
        );
        let row1 = grid.row(1).unwrap();
        // Shared string, float, false, and an empty cell -> null.
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::number(25.5));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::boolean(false));
        assert_eq!(row1.get(3).unwrap().value(), &CellValue::Null);
    }

    // import xls maps iso date cells to strings
    #[test]
    fn imp_xls_maps_iso_date_cells_to_txts() {
        // t="d" cells carry ISO 8601 text and map to strings; the
        // serial-date path to CellValue::Date is covered by unit
        // tests (it needs number-format styles to trigger).
        let body = concat!(
            "<row><c t=\"inlineStr\"><is><t>When</t></is></c></row>",
            "<row><c t=\"d\"><v>2025-10-13T12:59:02</v></c></row>"
        );
        let data = xlsx_fixture(&[("Sheet1", body)], None);
        let grid = import_xls(&data, &XlsOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["When".to_string()]
        );
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("2025-10-13T12:59:02")
        );
    }

    #[test]
    fn import_xls_sheet_selection_and_errors() {
        let body1 =
            "<row><c t=\"inlineStr\"><is><t>A</t></is></c></row><row><c><v>1</v></c></row>";
        let body2 =
            "<row><c t=\"inlineStr\"><is><t>B</t></is></c></row><row><c><v>2</v></c></row>";
        let data = xlsx_fixture(&[("First", body1), ("Second", body2)], None);

        // Default: the first sheet.
        let grid = import_xls(&data, &XlsOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["A".to_string()]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );

        // By name.
        let options = XlsOptions {
            sheet_name: Some("Second".to_string()),
            ..XlsOptions::default()
        };
        let grid = import_xls(&data, &options).unwrap();
        assert_eq!(grid.column_model().names(), &["B".to_string()]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(2.0)
        );

        // By index.
        let options = XlsOptions {
            sheet_index: Some(1),
            ..XlsOptions::default()
        };
        let grid = import_xls(&data, &options).unwrap();
        assert_eq!(grid.column_model().names(), &["B".to_string()]);

        // Unknown sheet name.
        let options = XlsOptions {
            sheet_name: Some("Nope".to_string()),
            ..XlsOptions::default()
        };
        let err = import_xls(&data, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("Excel parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }

        // Out-of-range sheet index.
        let options = XlsOptions {
            sheet_index: Some(5),
            ..XlsOptions::default()
        };
        let err = import_xls(&data, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("out of range"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }

        // Name and index are mutually exclusive.
        let options = XlsOptions {
            sheet_name: Some("First".to_string()),
            sheet_index: Some(0),
            ..XlsOptions::default()
        };
        let err = import_xls(&data, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("mutually exclusive"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    // import xls rejects malformed and empty input
    #[test]
    fn imp_xls_rej_malformed_and_emp_input() {
        // Not a spreadsheet at all: no format auto-detects.
        let err = import_xls(b"this is not a spreadsheet", &XlsOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("Excel parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // A truncated archive also fails detection.
        let data = xlsx_fixture(&[("Sheet1", "<row><c><v>1</v></c></row>")], None);
        let err = import_xls(&data[..data.len() / 2], &XlsOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("Excel parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // A workbook whose selected sheet has no cells.
        let data = xlsx_fixture(&[("Empty", "")], None);
        let err = import_xls(&data, &XlsOptions::default()).unwrap_err();
        assert_eq!(err, RefineError::EmptyColumnModel);
    }

    #[test]
    fn import_xls_reads_ods_end_to_end() {
        let content = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<office:document-content",
            " xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\"",
            " xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\"",
            " xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\">",
            "<office:body><office:spreadsheet>",
            "<table:table table:name=\"Sheet1\">",
            "<table:table-row>",
            "<table:table-cell office:value-type=\"string\" office:string-value=\"Name\"/>",
            "<table:table-cell office:value-type=\"string\" office:string-value=\"Age\"/>",
            "</table:table-row>",
            "<table:table-row>",
            "<table:table-cell office:value-type=\"string\" office:string-value=\"Alice\"/>",
            "<table:table-cell office:value-type=\"float\" office:value=\"30\"/>",
            "</table:table-row>",
            "<table:table-row>",
            "<table:table-cell office:value-type=\"string\" office:string-value=\"Bob\"/>",
            "<table:table-cell office:value-type=\"float\" office:value=\"25.5\"/>",
            "</table:table-row>",
            "</table:table>",
            "</office:spreadsheet></office:body>",
            "</office:document-content>"
        );
        let data = ods_fixture(content);
        let grid = import_xls(&data, &XlsOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Name".to_string(), "Age".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(30.0)
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(25.5)
        );
    }

    // ----- archive importer (zip / tar.gz) -----------------------------------

    /// Builds a `.tar.gz` from (path, content) pairs using the tar
    /// crate's own builder (the same pattern as refiners-export's
    /// archive exporter). The builder rejects `..` and absolute
    /// paths, so malicious fixtures use `raw_tar` below.
    fn targz_fixture(entries: &[(&str, &str)]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(encoder);
        for (path, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_path(*path).expect("entry path");
            header.set_size(content.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append(&header, content.as_bytes()).expect("append entry");
        }
        tar.finish().expect("finish tar");
        let encoder = tar.into_inner().expect("inner encoder");
        encoder.finish().expect("finish gzip")
    }

    /// Gzip-compresses raw bytes (for hand-built tar fixtures).
    fn gz_compress(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).expect("gzip write");
        encoder.finish().expect("gzip finish")
    }

    /// Builds a single-entry tar archive with a hand-written ustar
    /// header — needed because the tar crate's builder refuses the
    /// malicious paths and lying sizes these fixtures require.
    /// `declared_size` overrides the size recorded in the header.
    fn raw_tar(name: &str, content: &[u8], declared_size: Option<u64>) -> Vec<u8> {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        assert!(name_bytes.len() < 100, "test name too long");
        header[..name_bytes.len()].copy_from_slice(name_bytes);
        header[100..108].copy_from_slice(b"0000644\0"); // mode
        header[108..116].copy_from_slice(b"0000000\0"); // uid
        header[116..124].copy_from_slice(b"0000000\0"); // gid
        let size = declared_size.unwrap_or(content.len() as u64);
        let size_str = format!("{size:011o}\0");
        assert_eq!(size_str.len(), 12, "test size too large");
        header[124..136].copy_from_slice(size_str.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0"); // mtime
        header[148..156].copy_from_slice(b"        "); // chksum: spaces while summing
        header[156] = b'0'; // typeflag: regular file
        header[257..263].copy_from_slice(b"ustar\0"); // magic
        header[263..265].copy_from_slice(b"00"); // version
        let sum: u64 = header.iter().map(|&b| u64::from(b)).sum();
        let chksum_str = format!("{sum:06o}\0 ");
        debug_assert_eq!(chksum_str.len(), 8);
        header[148..156].copy_from_slice(chksum_str.as_bytes());
        let mut out = Vec::new();
        out.extend_from_slice(&header);
        out.extend_from_slice(content);
        let pad = (512 - content.len() % 512) % 512;
        out.extend(std::iter::repeat_n(0u8, pad));
        out.extend_from_slice(&[0u8; 1024]); // two zero end blocks
        out
    }

    /// Builds a single-entry store-only zip whose local and central
    /// headers both declare a custom uncompressed size (for bomb
    /// tests; the actual data is `content`). Header-consistency
    /// checks pass because both headers carry the same lie.
    fn zip_store_lie(name: &str, content: &[u8], declared_uncompressed: u64) -> Vec<u8> {
        fn u16le(out: &mut Vec<u8>, v: u16) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        fn u32le(out: &mut Vec<u8>, v: u32) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let crc = crc32(content);
        let compressed = content.len() as u32;
        let declared = declared_uncompressed as u32;
        let mut out: Vec<u8> = Vec::new();
        // Local file header.
        u32le(&mut out, 0x0403_4b50);
        u16le(&mut out, 20);
        u16le(&mut out, 0);
        u16le(&mut out, 0); // store
        u16le(&mut out, 0);
        u16le(&mut out, 0x21);
        u32le(&mut out, crc);
        u32le(&mut out, compressed);
        u32le(&mut out, declared); // lied uncompressed size
        u16le(&mut out, name.len() as u16);
        u16le(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(content);
        // Central directory.
        let cd_offset = out.len() as u32;
        let mut central: Vec<u8> = Vec::new();
        u32le(&mut central, 0x0201_4b50);
        u16le(&mut central, 20);
        u16le(&mut central, 20);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0x21);
        u32le(&mut central, crc);
        u32le(&mut central, compressed);
        u32le(&mut central, declared); // same lie
        u16le(&mut central, name.len() as u16);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u32le(&mut central, 0);
        u32le(&mut central, 0); // local header offset
        central.extend_from_slice(name.as_bytes());
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        u32le(&mut out, 0x0605_4b50);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 1);
        u16le(&mut out, 1);
        u32le(&mut out, cd_size);
        u32le(&mut out, cd_offset);
        u16le(&mut out, 0);
        out
    }

    #[test]
    fn import_text_single_column_with_inference() {
        let grid = import_text("hello\n42\n\n3.5\n").unwrap();
        assert_eq!(grid.column_model().names(), &["Column 1".to_string()]);
        // Blank lines are skipped.
        assert_eq!(grid.len(), 3);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::number(42.0)
        );
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::number(3.5)
        );
        // Empty input yields an empty single-column grid.
        assert_eq!(import_text("").unwrap().len(), 0);
    }

    #[test]
    fn import_text_row_budget() {
        let text = "x\n".repeat(MAX_IMPORT_ROWS + 1);
        let err = import_text(&text).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("row limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn glob_matching() {
        assert!(glob_matches("*.csv", "a.csv"));
        // `*` crosses directory separators.
        assert!(glob_matches("*.csv", "data/a.csv"));
        assert!(glob_matches("data/*", "data/a/b.csv"));
        assert!(glob_matches("?.csv", "a.csv"));
        assert!(!glob_matches("?.csv", "ab.csv"));
        assert!(glob_matches("a*c", "abc"));
        assert!(glob_matches("a*c", "ac"));
        assert!(!glob_matches("*.csv", "a.txt"));
        assert!(!glob_matches("", "a"));
        assert!(glob_matches("", ""));
        assert!(glob_matches("plain.csv", "plain.csv"));
        assert!(!glob_matches("plain.csv", "plain.csv.bak"));
    }

    #[test]
    fn archive_path_safety() {
        assert!(is_safe_archive_path("data/a.csv"));
        assert!(is_safe_archive_path("a/./b.csv"));
        assert!(!is_safe_archive_path(""));
        assert!(!is_safe_archive_path("../evil.csv"));
        assert!(!is_safe_archive_path("a/../../evil.csv"));
        assert!(!is_safe_archive_path("a/../evil.csv"));
        assert!(!is_safe_archive_path("..\\evil.csv"));
        assert!(!is_safe_archive_path("/etc/passwd"));
        assert!(!is_safe_archive_path("\\etc\\passwd"));
        assert!(!is_safe_archive_path("C:/evil.csv"));
        assert!(!is_safe_archive_path("c:\\evil.csv"));
        assert!(!is_safe_archive_path("a\0b.csv"));
    }

    #[test]
    fn archive_entry_format_detection() {
        assert_eq!(
            archive_entry_format("Data/CSVFile.CSV"),
            Some(ImportFormat::Csv(CsvOptions::default()))
        );
        assert_eq!(
            archive_entry_format("a.tsv"),
            Some(ImportFormat::Csv(CsvOptions::tsv()))
        );
        assert_eq!(
            archive_entry_format("a.json"),
            Some(ImportFormat::Json(JsonOptions::default()))
        );
        assert_eq!(
            archive_entry_format("a.xml"),
            Some(ImportFormat::Xml(XmlOptions::default()))
        );
        assert_eq!(
            archive_entry_format("a.ttl"),
            Some(ImportFormat::Rdf(RdfOptions {
                format: RdfFormat::Turtle,
                ..RdfOptions::default()
            }))
        );
        assert_eq!(
            archive_entry_format("Data/NTriples.NT"),
            Some(ImportFormat::Rdf(RdfOptions {
                format: RdfFormat::NTriples,
                ..RdfOptions::default()
            }))
        );
        assert_eq!(
            archive_entry_format("a.rdf"),
            Some(ImportFormat::Rdf(RdfOptions {
                format: RdfFormat::RdfXml,
                ..RdfOptions::default()
            }))
        );
        assert_eq!(
            archive_entry_format("a.jsonld"),
            Some(ImportFormat::Rdf(RdfOptions {
                format: RdfFormat::JsonLd,
                ..RdfOptions::default()
            }))
        );
        assert_eq!(archive_entry_format("a.txt"), Some(ImportFormat::Text));
        assert_eq!(archive_entry_format("a.png"), None);
        assert_eq!(archive_entry_format("a"), None);
        assert_eq!(archive_entry_format("dir.with.dots/file"), None);
    }

    #[test]
    fn import_archive_zip_with_rdf_entries() {
        // RDF entries are detected by extension (.ttl -> Turtle,
        // .nt -> N-Triples) and merged with the CSV entry through
        // import_multiple's name-based column reconciliation.
        let data = zip_store(&[
            (
                "data.ttl",
                b"@prefix ex: <http://ex/> .\nex:a ex:name \"Alice\" .\n".as_slice(),
            ),
            (
                "more.nt",
                b"<http://ex/b> <http://ex/name> \"Bob\" .\n".as_slice(),
            ),
            (
                "people.csv",
                b"subject,city\nhttp://ex/a,Paris\n".as_slice(),
            ),
        ]);
        let grid = import_archive(&data, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap();
        // Entry order: ttl, nt, csv; columns in first-seen order.
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "http://ex/name".to_string(),
                "city".to_string()
            ]
        );
        assert_eq!(grid.len(), 3);
        let row0 = grid.row(0).unwrap();
        assert_eq!(
            row0.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(
            row1.get(0).unwrap().value(),
            &CellValue::string("http://ex/b")
        );
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
        let row2 = grid.row(2).unwrap();
        assert_eq!(
            row2.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row2.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row2.get(2).unwrap().value(), &CellValue::string("Paris"));
    }

    #[test]
    fn import_archive_zip_merges_csv_entries() {
        let data = zip_store(&[
            ("data/a.csv", b"name,age\nAlice,30\n".as_slice()),
            ("b.csv", b"name,city\nBob,Paris\n".as_slice()),
        ]);
        let grid = import_archive(&data, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap();
        // Columns reconcile by name in first-seen order.
        assert_eq!(
            grid.column_model().names(),
            &[
                "name".to_string(),
                "age".to_string(),
                "city".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::string("Paris"));
    }

    #[test]
    fn import_archive_provenance_and_pattern() {
        let data = zip_store(&[
            ("data/a.csv", b"x\n1\n".as_slice()),
            ("b.json", b"[{\"y\": 2}]".as_slice()),
        ]);
        // Pattern filters entries before import.
        let options = ArchiveOptions {
            file_pattern: Some("*.csv".to_string()),
            ..ArchiveOptions::default()
        };
        let grid = import_archive(&data, ArchiveFormat::Zip, &options).unwrap();
        assert_eq!(grid.column_model().names(), &["x".to_string()]);
        assert_eq!(grid.len(), 1);
        // Provenance column carries the entry path.
        let options = ArchiveOptions {
            add_provenance_column: true,
            ..ArchiveOptions::default()
        };
        let grid = import_archive(&data, ArchiveFormat::Zip, &options).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["x".to_string(), "y".to_string(), "_source".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("data/a.csv")
        );
        assert_eq!(
            grid.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("b.json")
        );
    }

    #[test]
    fn import_archive_skips_unsupported_entries() {
        // An image, a binary-with-text-extension (invalid UTF-8) and
        // an unknown extension are skipped; the CSV imports.
        let data = zip_store(&[
            ("pic.png", b"\x89PNG\r\n\x1a\n".as_slice()),
            ("bad.csv", [0xFF, 0xFE, 0x00].as_slice()),
            ("notes.txt", b"hello\n".as_slice()),
            ("good.csv", b"a\n1\n".as_slice()),
        ]);
        let grid = import_archive(&data, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Column 1".to_string(), "a".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("hello")
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(1.0)
        );
        // An archive with no supported entries at all is an error.
        let data = zip_store(&[("pic.png", b"\x89PNG".as_slice())]);
        let err = import_archive(&data, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("no supported entries"), "{msg}")
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn import_archive_rejects_path_traversal() {
        for name in ["../../../etc/passwd", "/etc/passwd", "a/../../evil.csv"] {
            let data = zip_store(&[(name, b"x\n1\n".as_slice())]);
            let err =
                import_archive(&data, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap_err();
            match err {
                RefineError::CsvParse(msg) => {
                    assert!(msg.contains("unsafe entry path"), "{name}: {msg}")
                }
                other => panic!("expected CsvParse, got {other:?}"),
            }
        }
        // Same for tar.gz (hand-built header: the tar builder refuses
        // to create such entries).
        let data = gz_compress(&raw_tar("../evil.csv", b"x\n1\n", None));
        let err = import_archive(&data, ArchiveFormat::TarGz, &ArchiveOptions::default())
            .unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("unsafe entry path"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn import_archive_entry_count_limit() {
        let data = zip_store(&[
            ("a.csv", b"x\n1\n".as_slice()),
            ("b.csv", b"x\n2\n".as_slice()),
        ]);
        let options = ArchiveOptions {
            max_entries: 1,
            ..ArchiveOptions::default()
        };
        let err = import_archive(&data, ArchiveFormat::Zip, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("entry count"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        let data = targz_fixture(&[("a.csv", "x\n1\n"), ("b.csv", "x\n2\n")]);
        let err = import_archive(&data, ArchiveFormat::TarGz, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("entry count"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn import_archive_zip_bomb_guards() {
        // Declared uncompressed size over the byte budget.
        let data = zip_store_lie("big.csv", b"x\n1\n", 5000);
        let options = ArchiveOptions {
            max_total_bytes: 1000,
            ..ArchiveOptions::default()
        };
        let err = import_archive(&data, ArchiveFormat::Zip, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("declared size"), "{msg}")
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Declared compression ratio over the limit (declared size
        // within budget, but 3000x the compressed size).
        let data = zip_store_lie("ratio.csv", &[b'x'; 100], 300_000);
        let options = ArchiveOptions {
            max_total_bytes: 1_000_000,
            ..ArchiveOptions::default()
        };
        let err = import_archive(&data, ArchiveFormat::Zip, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("compression ratio"), "{msg}")
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // tar.gz: decompressed stream over the byte budget.
        let big = "x\n".repeat(5000);
        let data = targz_fixture(&[("big.csv", big.as_str())]);
        let options = ArchiveOptions {
            max_total_bytes: 1000,
            ..ArchiveOptions::default()
        };
        let err = import_archive(&data, ArchiveFormat::TarGz, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("decompressed size"), "{msg}")
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // tar: entry declaring a size over the remaining budget (cap
        // chosen so the decompressed buffer itself — 2048 bytes —
        // fits, isolating the declared-size check).
        let data = gz_compress(&raw_tar("big.csv", b"x\n1\n", Some(5000)));
        let options = ArchiveOptions {
            max_total_bytes: 3000,
            ..ArchiveOptions::default()
        };
        let err = import_archive(&data, ArchiveFormat::TarGz, &options).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("declared size"), "{msg}")
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn import_archive_targz_mixed_entries() {
        let data = targz_fixture(&[
            ("a.csv", "x,y\n1,2\n"),
            ("b.txt", "hello\nworld\n"),
            ("c.json", "[1, 2]"),
            ("d.png", "not really a png"),
        ]);
        let grid =
            import_archive(&data, ArchiveFormat::TarGz, &ArchiveOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "x".to_string(),
                "y".to_string(),
                "Column 1".to_string(),
                "_".to_string()
            ]
        );
        // 1 CSV row + 2 text lines + 2 JSON scalars; the png is skipped.
        assert_eq!(grid.len(), 5);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            grid.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("hello")
        );
        assert_eq!(
            grid.row(2).unwrap().get(2).unwrap().value(),
            &CellValue::string("world")
        );
        assert_eq!(
            grid.row(3).unwrap().get(3).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            grid.row(4).unwrap().get(3).unwrap().value(),
            &CellValue::number(2.0)
        );
    }

    #[test]
    fn import_archive_malformed_input() {
        for format in [ArchiveFormat::Zip, ArchiveFormat::TarGz] {
            let err = import_archive(b"this is not an archive", format, &ArchiveOptions::default())
                .unwrap_err();
            match err {
                RefineError::CsvParse(msg) => {
                    assert!(msg.contains("Archive parse error"), "{msg}")
                }
                other => panic!("expected CsvParse, got {other:?}"),
            }
            let err = import_archive(b"", format, &ArchiveOptions::default()).unwrap_err();
            match err {
                RefineError::CsvParse(msg) => {
                    assert!(msg.contains("Archive parse error"), "{msg}")
                }
                other => panic!("expected CsvParse, got {other:?}"),
            }
        }
        // A merge failure keeps the inner importer's message after
        // the archive prefix.
        let data = zip_store(&[("bad.json", b"{not json".as_slice())]);
        let err = import_archive(&data, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("Archive parse error"), "{msg}");
                assert!(msg.contains("JSON parse error"), "{msg}");
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    // extended archive codecs return actionable guidance
    #[test]
    fn imp_arch_ext_codec_err_guidance() {
        for path in [
            "dump.tar.xz",
            "dir/data.XZ",
            "archive.txz",
            "data.csv.lzma",
            "data.tar.lzma",
            "data.tlz",
            "bundle.7z",
        ] {
            let msg = unsupported_archive_codec_msg(path).expect(path);
            assert!(msg.contains(".tar.zst"), "{msg}");
            assert!(msg.contains(".tar.gz"), "{msg}");
            assert!(msg.contains(".zip"), "{msg}");
            assert!(msg.contains("LZMA/XZ/7z"), "{msg}");
        }
        assert!(unsupported_archive_codec_msg("data.csv").is_none());
        assert!(unsupported_archive_codec_msg("data.tar.zst").is_none());

        let err = import_zst(b"", "data.csv.xz", &ArchiveOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("Archive parse error"), "{msg}");
                assert!(msg.contains(".tar.zst"), "{msg}");
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    // ----- RDF importer -----------------------------------------------------

    fn rdf_opts(format: RdfFormat) -> RdfOptions {
        RdfOptions {
            format,
            ..RdfOptions::default()
        }
    }

    // rdf ntriples basic subject grouping and columns
    #[test]
    fn rdf_ntriples_basic_subject_grouping_cols() {
        let text = "<http://ex/a> <http://ex/name> \"Alice\" .\n\
                    <http://ex/a> <http://ex/age> \"30\" .\n\
                    <http://ex/b> <http://ex/name> \"Bob\" .\n";
        let grid = import_rdf(text, &rdf_opts(RdfFormat::NTriples)).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "http://ex/name".to_string(),
                "http://ex/age".to_string()
            ]
        );
        // The subject column is the key column, as in OpenRefine.
        assert_eq!(grid.column_model().key_column_index(), 0);
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(
            row0.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Alice"));
        // All values are strings: no number inference, unlike CSV.
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::string("30"));
        let row1 = grid.row(1).unwrap();
        assert_eq!(
            row1.get(0).unwrap().value(),
            &CellValue::string("http://ex/b")
        );
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
    }

    // rdf turtle prefixes and named node objects
    #[test]
    fn rdf_turtle_prefixes_named_node_objects() {
        // Default options are Turtle.
        let text = "@prefix ex: <http://ex/> .\n\
                    ex:a ex:name \"Alice\" .\n\
                    ex:a ex:knows ex:b .\n\
                    ex:b ex:name \"Bob\" .\n";
        let grid = import_rdf(text, &RdfOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "http://ex/name".to_string(),
                "http://ex/knows".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(
            row0.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Alice"));
        // A named-node object renders as its full IRI.
        assert_eq!(
            row0.get(2).unwrap().value(),
            &CellValue::string("http://ex/b")
        );
        let row1 = grid.row(1).unwrap();
        assert_eq!(
            row1.get(0).unwrap().value(),
            &CellValue::string("http://ex/b")
        );
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn rdf_multi_value_predicates_spawn_rows() {
        let text = "<http://ex/a> <http://ex/name> \"Alice\" .\n\
                    <http://ex/a> <http://ex/alias> \"Al\" .\n\
                    <http://ex/a> <http://ex/alias> \"Ally\" .\n\
                    <http://ex/a> <http://ex/alias> \"Ali\" .\n";
        let grid = import_rdf(text, &rdf_opts(RdfFormat::NTriples)).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "http://ex/name".to_string(),
                "http://ex/alias".to_string()
            ]
        );
        assert_eq!(grid.len(), 3);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::string("Al"));
        // Deviation from OpenRefine: the subject cell is filled on
        // every spawned row, so the key column identifies each row.
        let row1 = grid.row(1).unwrap();
        assert_eq!(
            row1.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::string("Ally"));
        let row2 = grid.row(2).unwrap();
        assert_eq!(
            row2.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row2.get(2).unwrap().value(), &CellValue::string("Ali"));
    }

    // rdf interleaved subjects emit grouped rows
    #[test]
    fn rdf_interleaved_subjects_emit_grouped() {
        // Triple order is a, b, a; OpenRefine groups all of a's rows
        // before b's (its LinkedHashMap subjectToRows), so the second
        // row belongs to a, not b.
        let text = "<http://ex/a> <http://ex/p> \"1\" .\n\
                    <http://ex/b> <http://ex/p> \"2\" .\n\
                    <http://ex/a> <http://ex/p> \"3\" .\n";
        let grid = import_rdf(text, &rdf_opts(RdfFormat::NTriples)).unwrap();
        assert_eq!(grid.len(), 3);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("1")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("3")
        );
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("http://ex/b")
        );
        assert_eq!(
            grid.row(2).unwrap().get(1).unwrap().value(),
            &CellValue::string("2")
        );
    }

    #[test]
    fn rdf_soft_limits_stop_silently() {
        let text = "<http://ex/a> <http://ex/p> \"1\" .\n\
                    <http://ex/a> <http://ex/p> \"2\" .\n\
                    <http://ex/a> <http://ex/p> \"3\" .\n";
        let options = RdfOptions {
            max_rows: Some(2),
            ..rdf_opts(RdfFormat::NTriples)
        };
        let grid = import_rdf(text, &options).unwrap();
        assert_eq!(grid.len(), 2);

        // Soft total-cell limit: a second row at width 2 would make
        // 4 cells, over the limit of 2, so parsing stops after one.
        let options = RdfOptions {
            max_total_cells: Some(2),
            ..rdf_opts(RdfFormat::NTriples)
        };
        let grid = import_rdf(text, &options).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(grid.column_model().names().len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("1")
        );
    }

    #[test]
    fn rdf_hard_budgets_are_enforced() {
        // More predicate columns than MAX_COLUMNS (the subject column
        // counts toward the limit).
        let mut text = String::new();
        for i in 0..MAX_COLUMNS {
            text.push_str(&format!("<http://ex/s> <http://ex/p{i}> \"v\" .\n"));
        }
        let err = import_rdf(&text, &rdf_opts(RdfFormat::NTriples)).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("column limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }

        // Just under the column limit the import succeeds: one wide
        // row holding every predicate value.
        let mut text = String::new();
        for i in 0..MAX_COLUMNS - 1 {
            text.push_str(&format!("<http://ex/s> <http://ex/p{i}> \"v\" .\n"));
        }
        let grid = import_rdf(&text, &rdf_opts(RdfFormat::NTriples)).unwrap();
        assert_eq!(grid.column_model().names().len(), MAX_COLUMNS);
        assert_eq!(grid.len(), 1);

        // Rows x width over MAX_TOTAL_CELLS: 3_200 columns (subject +
        // 3_199 predicates) and enough multi-value rows on p0 to push
        // the padded total past 10M cells (3_126 x 3_200 > 10M).
        let mut text = String::new();
        for i in 0..3_199 {
            text.push_str(&format!("<http://ex/s> <http://ex/p{i}> \"v\" .\n"));
        }
        for i in 0..3_200 {
            text.push_str(&format!("<http://ex/s> <http://ex/p0> \"w{i}\" .\n"));
        }
        let err = import_rdf(&text, &rdf_opts(RdfFormat::NTriples)).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("total cell limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn rdf_malformed_input_is_an_error() {
        let err = import_rdf("this is not rdf at all", &rdf_opts(RdfFormat::NTriples))
            .unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("RDF parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        let err = import_rdf("@@invalid@@", &rdf_opts(RdfFormat::Turtle)).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("RDF parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    // rdf empty input yields subject column only
    #[test]
    fn rdf_emp_input_yields_subject_col_only() {
        let grid = import_rdf("", &RdfOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["subject".to_string()]);
        assert_eq!(grid.len(), 0);
    }

    #[test]
    fn rdf_xml_basic() {
        let text = r#"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:ex="http://ex/">
  <rdf:Description rdf:about="http://ex/a">
    <ex:name>Alice</ex:name>
    <ex:age>30</ex:age>
  </rdf:Description>
  <rdf:Description rdf:about="http://ex/b">
    <ex:name>Bob</ex:name>
  </rdf:Description>
</rdf:RDF>"#;
        let grid = import_rdf(text, &rdf_opts(RdfFormat::RdfXml)).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "http://ex/name".to_string(),
                "http://ex/age".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(
            row0.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::string("30"));
        let row1 = grid.row(1).unwrap();
        assert_eq!(
            row1.get(0).unwrap().value(),
            &CellValue::string("http://ex/b")
        );
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn rdf_xml_rejects_dtd_entities() {
        // Billion-laughs guard: internal DTD entities are rejected
        // before parsing (oxrdfxml expands them without a limit).
        let text = r#"<?xml version="1.0"?>
<!DOCTYPE rdf:RDF [ <!ENTITY boom "expanded"> ]>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="http://ex/a">
    <rdf:value>&boom;</rdf:value>
  </rdf:Description>
</rdf:RDF>"#;
        let err = import_rdf(text, &rdf_opts(RdfFormat::RdfXml)).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => {
                assert!(msg.contains("RDF parse error"), "{msg}");
                assert!(msg.contains("entity"), "{msg}");
            }
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn rdf_jsonld_basic() {
        let text = r#"{
  "@context": { "ex": "http://ex/" },
  "@id": "http://ex/a",
  "ex:name": "Alice",
  "ex:knows": { "@id": "http://ex/b" }
}"#;
        let grid = import_rdf(text, &rdf_opts(RdfFormat::JsonLd)).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "http://ex/name".to_string(),
                "http://ex/knows".to_string()
            ]
        );
        assert_eq!(grid.len(), 1);
        let row0 = grid.row(0).unwrap();
        assert_eq!(
            row0.get(0).unwrap().value(),
            &CellValue::string("http://ex/a")
        );
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("Alice"));
        // A node-object value renders as its full IRI; the JSON-LD
        // graph name is dropped (default graph here).
        assert_eq!(
            row0.get(2).unwrap().value(),
            &CellValue::string("http://ex/b")
        );
    }

    #[test]
    fn rdf_blank_nodes_and_literal_annotations() {
        let text = "@prefix ex: <http://ex/> .\n\
                    _:a ex:p \"30\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n\
                    _:a ex:q \"hello\"@en .\n\
                    _:a ex:r _:b .\n";
        let grid = import_rdf(text, &rdf_opts(RdfFormat::Turtle)).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "subject".to_string(),
                "http://ex/p".to_string(),
                "http://ex/q".to_string(),
                "http://ex/r".to_string()
            ]
        );
        assert_eq!(grid.len(), 1);
        let row0 = grid.row(0).unwrap();
        // Blank nodes render as their label (no "_:" prefix).
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("a"));
        // Literals render as their bare lexical form: datatype and
        // language annotations are dropped (Jena toString semantics).
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("30"));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::string("hello"));
        assert_eq!(row0.get(3).unwrap().value(), &CellValue::string("b"));
    }

    #[test]
    fn rdf_empty_string_literal_counts_as_blank() {
        // OpenRefine's isNonBlankData treats an empty-string cell as
        // blank, so the second value overwrites it in the same row
        // instead of spawning a new one.
        let text = "<http://ex/a> <http://ex/p> \"\" .\n\
                    <http://ex/a> <http://ex/p> \"x\" .\n";
        let grid = import_rdf(text, &rdf_opts(RdfFormat::NTriples)).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("x")
        );
    }

    // ----- SQL dump importer ------------------------------------------------

    fn sql_opts(dialect: SqlDialect) -> SqlOptions {
        SqlOptions {
            dialect,
            ..SqlOptions::default()
        }
    }

    #[test]
    fn sql_basic_create_table_and_insert() {
        let text = "CREATE TABLE people (city TEXT, age INTEGER);\n\
                    INSERT INTO people VALUES ('Paris', 30);\n\
                    INSERT INTO people VALUES ('Lyon', NULL);\n";
        let grid = import_sql(text, &SqlOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["city".to_string(), "age".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Paris"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Lyon"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
    }

    #[test]
    fn sql_multi_row_insert_with_column_list() {
        let text = "CREATE TABLE t (a INT, b INT, c INT);\n\
                    INSERT INTO t (a, c) VALUES (1, 3), (2, 4);\n";
        let grid = import_sql(text, &SqlOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert_eq!(grid.len(), 2);
        // The unlisted column b stays null in both rows.
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::number(1.0));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::number(3.0));
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::number(2.0));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::number(4.0));
    }

    #[test]
    fn sql_literal_mapping() {
        let text = "CREATE TABLE t (a INT, b TEXT, c BOOLEAN, d INT);\n\
                    INSERT INTO t VALUES (NULL, 'hello', TRUE, 1.5);\n\
                    INSERT INTO t VALUES (42, 'it''s', FALSE, -7);\n";
        let grid = import_sql(text, &SqlOptions::default()).unwrap();
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::Null);
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::string("hello"));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::boolean(true));
        assert_eq!(row0.get(3).unwrap().value(), &CellValue::number(1.5));
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::number(42.0));
        // Escaped quote: 'it''s' is the string it's.
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::string("it's"));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::boolean(false));
        // A negative literal parses as a unary minus over the number
        // and folds back into a number.
        assert_eq!(row1.get(3).unwrap().value(), &CellValue::number(-7.0));
    }

    // sql insert without schema generates columns
    #[test]
    fn sql_insert_wo_schema_gen_cols() {
        // No CREATE TABLE and no column list: Column 1..N are
        // generated from the first tuple (CSV no-header convention).
        let text = "INSERT INTO t VALUES (1, 'x');\nINSERT INTO t VALUES (2, 'y');\n";
        let grid = import_sql(text, &SqlOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Column 1".to_string(), "Column 2".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::string("y")
        );
    }

    #[test]
    fn sql_dialect_variants() {
        // MySQL backtick-quoted identifiers (the quote is stripped
        // from the column name).
        let text = "CREATE TABLE `t` (`a b` INT);\nINSERT INTO `t` VALUES (1);\n";
        let grid = import_sql(text, &sql_opts(SqlDialect::MySql)).unwrap();
        assert_eq!(grid.column_model().names(), &["a b".to_string()]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );

        // PostgreSQL dollar-quoted strings parse; they render as
        // their SQL text (not a plain literal mapping).
        let text = "CREATE TABLE t (a TEXT);\nINSERT INTO t VALUES ($$hi$$);\n";
        let grid = import_sql(text, &sql_opts(SqlDialect::PostgreSql)).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("$$hi$$")
        );

        // SQLite parses standard dumps like the generic dialect.
        let text = "CREATE TABLE t (a INT);\nINSERT INTO t VALUES (5);\n";
        let grid = import_sql(text, &sql_opts(SqlDialect::SQLite)).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(5.0)
        );
    }

    #[test]
    fn sql_ignored_statements_and_soft_max_rows() {
        // Dump noise (comments / DROP TABLE) is ignored.
        let text = "-- a comment\n\
                    DROP TABLE IF EXISTS t;\n\
                    CREATE TABLE t (a INT);\n\
                    INSERT INTO t VALUES (1);\n\
                    INSERT INTO t VALUES (2);\n\
                    INSERT INTO t VALUES (3);\n";
        let grid = import_sql(text, &SqlOptions::default()).unwrap();
        assert_eq!(grid.len(), 3);

        // The soft max_rows limit stops silently.
        let options = SqlOptions {
            max_rows: Some(2),
            ..SqlOptions::default()
        };
        let grid = import_sql(text, &options).unwrap();
        assert_eq!(grid.len(), 2);
    }

    #[test]
    fn sql_budget_enforcement() {
        // More columns than MAX_COLUMNS.
        let mut text = String::from("CREATE TABLE t (");
        for i in 0..=MAX_COLUMNS {
            text.push_str(&format!("c{i} INT,"));
        }
        text.pop();
        text.push_str(");\n");
        let err = import_sql(&text, &SqlOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("column limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }

        // Rows x width over MAX_TOTAL_CELLS: one tuple generates
        // 3_200 columns, then narrow tuples pad each new row to that
        // width until (rows + 1) x 3_200 exceeds 10M cells.
        let mut text = String::from("INSERT INTO t VALUES (");
        for j in 0..3_200 {
            text.push_str(&format!("{j},"));
        }
        text.pop();
        text.push_str(");\nINSERT INTO t VALUES ");
        for i in 0..3_200 {
            text.push_str(&format!("({i}),"));
        }
        text.pop();
        text.push_str(";\n");
        let err = import_sql(&text, &SqlOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("total cell limit"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
    }

    #[test]
    fn sql_malformed_and_unsupported_input() {
        // Not SQL at all.
        let err = import_sql("THIS IS NOT SQL;", &SqlOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("SQL parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // INSERT ... SELECT is rejected, not silently dropped.
        let text = "CREATE TABLE t (a INT);\nINSERT INTO t SELECT 1;\n";
        let err = import_sql(text, &SqlOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("SQL parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // A column-list/VALUES arity mismatch is rejected.
        let text = "CREATE TABLE t (a INT, b INT);\nINSERT INTO t (a, b) VALUES (1);\n";
        let err = import_sql(text, &SqlOptions::default()).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("SQL parse error"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Empty input yields no columns.
        assert!(matches!(
            import_sql("", &SqlOptions::default()),
            Err(RefineError::EmptyColumnModel)
        ));
    }

    #[test]
    fn sql_multi_file_and_archive_integration() {
        // Multi-file: SQL + CSV merge through import_multiple.
        let files = [
            (
                "data.sql",
                "CREATE TABLE t (city TEXT, age INT);\nINSERT INTO t VALUES ('Paris', 30);\n",
                ImportFormat::Sql(SqlOptions::default()),
            ),
            (
                "extra.csv",
                "city,town\nParis,Lutece\n",
                ImportFormat::Csv(CsvOptions::default()),
            ),
        ];
        let grid = import_multiple(&files, &MultiFileOptions::default()).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["city".to_string(), "age".to_string(), "town".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Paris"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Paris"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::string("Lutece"));

        // Archive: a .sql entry is detected and imported.
        let data = zip_store(&[(
            "dump.sql",
            b"CREATE TABLE t (a INT);\nINSERT INTO t VALUES (1);\n".as_slice(),
        )]);
        let grid = import_archive(&data, ArchiveFormat::Zip, &ArchiveOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["a".to_string()]);
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::number(1.0)
        );

        // Extension detection.
        assert_eq!(
            archive_entry_format("dump.SQL"),
            Some(ImportFormat::Sql(SqlOptions::default()))
        );
    }

    // ----- project archive re-import (format helpers) -----------------------

    /// Builds a multi-member `.tar.gz` archive: the full tar payload is
    /// split across two gzip members, then concatenated. Single-member
    /// `GzDecoder` silently truncates at the first member; `MultiGzDecoder`
    /// reads through all of them and reconstructs the complete tar stream.
    fn tar_gz_store_multi_member(entries: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write;
        let tar_data: Vec<u8> = {
            let mut builder = tar::Builder::new(Vec::new());
            for (path, content) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_entry_type(tar::EntryType::Regular);
                let name = path.as_bytes();
                header.as_mut_bytes()[..name.len()].copy_from_slice(name);
                header.set_cksum();
                builder.append(&header, content.as_bytes()).unwrap();
            }
            builder.into_inner().unwrap()
        };
        let midpoint = tar_data.len() / 2;
        let mut bytes: Vec<u8> = Vec::new();
        for chunk in [&tar_data[..midpoint], &tar_data[midpoint..]] {
            let mut member: Vec<u8> = Vec::new();
            {
                let mut encoder = flate2::write::GzEncoder::new(
                    &mut member,
                    flate2::Compression::default(),
                );
                encoder.write_all(chunk).unwrap();
                encoder.finish().unwrap();
            }
            bytes.write_all(&member).unwrap();
        }
        bytes
    }

    /// Builds a `.tar.gz` archive with the given (path, content) text
    /// entries, writing entry names as raw header bytes so fixtures
    /// can include paths `set_path` would reject (e.g. "..").
    fn tar_gz_store(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut bytes: Vec<u8> = Vec::new();
        {
            let encoder =
                flate2::write::GzEncoder::new(&mut bytes, flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            for (path, content) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_entry_type(tar::EntryType::Regular);
                let name = path.as_bytes();
                header.as_mut_bytes()[..name.len()].copy_from_slice(name);
                header.set_cksum();
                builder.append(&header, content.as_bytes()).unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap();
        }
        bytes
    }

    #[test]
    fn project_archive_extraction_round_trip() {
        let data = tar_gz_store(&[
            ("grid.json", "[{\"a\": 1}]"),
            ("history.json", "{\"past\": [], \"future\": []}"),
            ("ext_data.json", "[[null]]"),
        ]);
        let entries = extract_project_archive_entries(&data, MAX_IMPORT_BYTES as u64).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].0, PROJECT_ARCHIVE_GRID_JSON);
        assert_eq!(entries[0].1, "[{\"a\": 1}]");
        assert_eq!(entries[1].0, PROJECT_ARCHIVE_HISTORY_JSON);
        assert_eq!(entries[2].0, PROJECT_ARCHIVE_EXT_DATA_JSON);
        assert_eq!(entries[2].1, "[[null]]");
    }

    // project archive extraction handles multi member gzip
    #[test]
    fn proj_arch_extraction_hnd_multi_member() {
        let data = tar_gz_store_multi_member(&[
            ("grid.json", "[{\"a\": 1}]"),
            ("history.json", "{\"past\": [], \"future\": []}"),
            ("ext_data.json", "[[null]]"),
        ]);
        let entries = extract_project_archive_entries(&data, MAX_IMPORT_BYTES as u64).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].0, PROJECT_ARCHIVE_GRID_JSON);
        assert_eq!(entries[0].1, "[{\"a\": 1}]");
        assert_eq!(entries[1].0, PROJECT_ARCHIVE_HISTORY_JSON);
        assert_eq!(entries[2].0, PROJECT_ARCHIVE_EXT_DATA_JSON);
        assert_eq!(entries[2].1, "[[null]]");
    }

    // project archive extraction enforces safety budgets
    #[test]
    fn proj_arch_extraction_enforces_safety() {
        // Path traversal is rejected.
        let data = tar_gz_store(&[("../evil.json", "{}")]);
        let err = extract_project_archive_entries(&data, MAX_IMPORT_BYTES as u64).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("unsafe entry path"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Gzip bomb: the decompressed cap is enforced.
        let big = "A".repeat(1024 * 1024);
        let data = tar_gz_store(&[("big.json", big.as_str())]);
        let err = extract_project_archive_entries(&data, 1024).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("byte budget"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Entry count cap.
        let owned: Vec<(String, String)> = (0..=MAX_ARCHIVE_ENTRIES)
            .map(|i| (format!("f{i}.json"), "{}".to_string()))
            .collect();
        let refs: Vec<(&str, &str)> = owned
            .iter()
            .map(|(p, c)| (p.as_str(), c.as_str()))
            .collect();
        let data = tar_gz_store(&refs);
        let err = extract_project_archive_entries(&data, MAX_IMPORT_BYTES as u64).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("entry count"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Not a gzip stream at all.
        let err =
            extract_project_archive_entries(b"not a gzip", MAX_IMPORT_BYTES as u64).unwrap_err();
        assert!(matches!(err, RefineError::CsvParse(_)));
    }

    // project grid json parses types and column order
    #[test]
    fn proj_grid_json_parse_types_and_col_order() {
        let json = r#"[{"city": "Paris", "age": 30, "ok": true, "nil": null}, {"city": "Lyon", "age": 25.5, "ok": false, "nil": null}]"#;
        let grid = parse_project_grid_json(json).unwrap();
        // Columns come from the first row's keys, in document order.
        assert_eq!(
            grid.column_model().names(),
            &[
                "city".to_string(),
                "age".to_string(),
                "ok".to_string(),
                "nil".to_string()
            ]
        );
        assert_eq!(grid.len(), 2);
        let row0 = grid.row(0).unwrap();
        assert_eq!(row0.get(0).unwrap().value(), &CellValue::string("Paris"));
        assert_eq!(row0.get(1).unwrap().value(), &CellValue::number(30.0));
        assert_eq!(row0.get(2).unwrap().value(), &CellValue::boolean(true));
        assert_eq!(row0.get(3).unwrap().value(), &CellValue::Null);
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("Lyon"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::number(25.5));
        assert_eq!(row1.get(2).unwrap().value(), &CellValue::boolean(false));
    }

    // project grid json parses recon errors dates and missing keys
    #[test]
    fn proj_grid_json_parse_recon_errs_dates() {
        use crate::recon::{ReconCandidate, ReconJudgment};

        let recon = Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(ReconCandidate {
                id: "Q42".to_string(),
                name: "Douglas Adams".to_string(),
                types: vec!["Q5".to_string()],
                score: 87.5,
            }),
            candidates: vec![],
            service: "https://recon.example/api".to_string(),
            error: None,
        };
        let json = serde_json::json!([
            {
                "a": {"v": "x", "r": recon.to_json()},
                "b": {"error": "boom"},
                "c": "2026-01-02T03:04:05Z",
                "d": "plain"
            },
            {
                "a": "y",
                "c": "not a date"
            }
        ])
        .to_string();
        let grid = parse_project_grid_json(&json).unwrap();
        assert_eq!(grid.len(), 2);
        // Recon wrapper: value plus parsed recon data.
        let cell = grid.row(0).unwrap().get(0).unwrap();
        assert_eq!(cell.value(), &CellValue::string("x"));
        let parsed_recon = cell.recon().unwrap();
        assert_eq!(parsed_recon.judgment, ReconJudgment::Matched);
        assert_eq!(parsed_recon.matched.as_ref().unwrap().id, "Q42");
        assert_eq!(parsed_recon.service, "https://recon.example/api");
        // Error object.
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::Error("boom".to_string())
        );
        // ISO-looking string re-imports as a date (documented
        // limitation); other strings stay strings.
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::Date("2026-01-02T03:04:05Z".to_string())
        );
        assert_eq!(
            grid.row(0).unwrap().get(3).unwrap().value(),
            &CellValue::string("plain")
        );
        // Row 1 omits "b" and "d" (read as null).
        let row1 = grid.row(1).unwrap();
        assert_eq!(row1.get(0).unwrap().value(), &CellValue::string("y"));
        assert_eq!(row1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(
            row1.get(2).unwrap().value(),
            &CellValue::string("not a date")
        );
        assert_eq!(row1.get(3).unwrap().value(), &CellValue::Null);
    }

    // project grid json rejects malformed input
    #[test]
    fn proj_grid_json_rej_malformed_input() {
        // Not an array / not JSON.
        assert!(parse_project_grid_json("{}").is_err());
        assert!(parse_project_grid_json("not json").is_err());
        // Row not an object.
        assert!(parse_project_grid_json("[1]").is_err());
        // Empty row array carries no column names.
        assert!(parse_project_grid_json("[]").is_err());
        // Empty first object: no columns.
        assert!(matches!(
            parse_project_grid_json("[{}]"),
            Err(RefineError::EmptyColumnModel)
        ));
        // Unknown column in a later row.
        assert!(parse_project_grid_json(r#"[{"a": 1}, {"a": 2, "b": 3}]"#).is_err());
        // Array cell value.
        assert!(parse_project_grid_json(r#"[{"a": [1]}]"#).is_err());
        // Recon wrapper without "v".
        assert!(parse_project_grid_json(r#"[{"a": {"r": {}}}]"#).is_err());
    }

    #[test]
    fn project_ext_data_json_application() {
        // A 2x2 grid.
        let column_model = ColumnModel::new(vec!["a".to_string(), "b".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::string("x"), CellValue::Null]),
            Row::from_values(vec![CellValue::Null, CellValue::string("y")]),
        ];
        let mut grid = Grid::with_rows(column_model, rows).unwrap();

        let mut ext = CellExtData::new();
        ext.insert("P1", CellValue::string("v1"));
        ext.insert("P2", CellValue::number(2.0));
        let matrix = serde_json::json!([
            [ext.to_json(), serde_json::Value::Null],
            [serde_json::Value::Null, serde_json::Value::Null]
        ])
        .to_string();
        apply_project_ext_data_json(&mut grid, &matrix).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().ext_data(),
            Some(&ext)
        );
        assert_eq!(grid.row(0).unwrap().get(1).unwrap().ext_data(), None);
        assert_eq!(grid.row(1).unwrap().get(0).unwrap().ext_data(), None);
        assert_eq!(grid.row(1).unwrap().get(1).unwrap().ext_data(), None);

        // Shape and entry errors leave the grid untouched.
        let before = grid.clone();
        // Wrong row count.
        assert!(apply_project_ext_data_json(&mut grid, "[[null]]").is_err());
        // Wrong row width.
        assert!(
            apply_project_ext_data_json(&mut grid, "[[null, null, null], [null, null]]").is_err()
        );
        // Malformed entry.
        assert!(
            apply_project_ext_data_json(&mut grid, "[[{\"bogus\": 1}, null], [null, null]]")
                .is_err()
        );
        // Not JSON.
        assert!(apply_project_ext_data_json(&mut grid, "not json").is_err());
        assert_eq!(grid, before);
    }

    // ----- project archive re-import (history log + orchestration) ----------

    /// A 2x2 test grid: columns ["a", "b"], rows [["x", 1], ["y", 2]].
    fn project_test_grid() -> Grid {
        let column_model = ColumnModel::new(vec!["a".to_string(), "b".to_string()]).unwrap();
        Grid::with_rows(
            column_model,
            vec![
                Row::from_values(vec![CellValue::string("x"), CellValue::number(1.0)]),
                Row::from_values(vec![CellValue::string("y"), CellValue::number(2.0)]),
            ],
        )
        .unwrap()
    }

    // project history json parses all operation types
    #[test]
    fn proj_hist_json_parse_all_op_types() {
        let grid = project_test_grid();
        let json = serde_json::json!({
            "past": [
                {"op": "set_cell", "row": 0, "col": 0, "old": "x", "new": "z"},
                {"op": "rename_column", "index": 1, "old": "b", "new": "b2"},
                {"op": "mass_edit", "col": 1, "changes": [{"row": 0, "old": 1, "new": 10}]},
                {"op": "mass_set_recon", "col": 0, "changes": [{"row": 1, "old": null, "new": null}]},
                {"op": "add_column", "index": 2, "name": "c", "values": [1, 2], "old_key_column_index": 0},
                {"op": "remove_column", "index": 2, "name": "c", "values": [1, 2], "old_key_column_index": 0},
                {"op": "move_column", "from": 0, "to": 1, "old_key_column_index": 0},
                {"op": "set_recon", "row": 0, "col": 0, "old": null, "new": null},
                {"op": "data_extend", "col": 0, "service_url": "https://x.example",
                 "properties": [{"id": "P1", "name": "p1", "target_column_name": "p1col"}],
                 "fetched_rows": [["v1"], ["v2"]], "inserted_at": 1,
                 "old_column_names": ["a", "b"], "old_key_column_index": 0}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 9);
        assert!(log.future.is_empty());
        assert_eq!(
            log.past[0],
            Operation::SetCell {
                row: 0,
                col: 0,
                old: CellValue::string("x"),
                new: CellValue::string("z"),
                old_recon: None,
                old_ext_data: None,
            }
        );
        assert_eq!(
            log.past[1],
            Operation::RenameColumn {
                index: 1,
                old: "b".to_string(),
                new: "b2".to_string()
            }
        );
        assert_eq!(
            log.past[2],
            Operation::MassEdit {
                col: 1,
                changes: vec![CellChange {
                    row: 0,
                    old: CellValue::number(1.0),
                    new: CellValue::number(10.0),
                    old_recon: None,
                    old_ext_data: None,
                }],
            }
        );
        assert_eq!(
            log.past[3],
            Operation::MassSetRecon {
                col: 0,
                changes: vec![ReconChange {
                    row: 1,
                    old: None,
                    new: None
                }],
            }
        );
        assert_eq!(
            log.past[4],
            Operation::AddColumn {
                index: 2,
                name: "c".to_string(),
                values: vec![CellValue::number(1.0), CellValue::number(2.0)],
                old_key_column_index: 0,
            }
        );
        assert_eq!(
            log.past[5],
            Operation::RemoveColumn {
                index: 2,
                name: "c".to_string(),
                values: vec![CellValue::number(1.0), CellValue::number(2.0)],
                old_key_column_index: 0,
            }
        );
        assert_eq!(
            log.past[6],
            Operation::MoveColumn {
                from: 0,
                to: 1,
                old_key_column_index: 0
            }
        );
        assert_eq!(
            log.past[7],
            Operation::SetRecon {
                row: 0,
                col: 0,
                old: None,
                new: None
            }
        );
        match &log.past[8] {
            Operation::DataExtend(op) => {
                assert_eq!(op.col, 0);
                assert_eq!(op.service_url, "https://x.example");
                assert_eq!(op.properties.len(), 1);
                assert_eq!(op.properties[0].id, "P1");
                assert_eq!(op.fetched_rows.len(), 2);
                assert_eq!(op.fetched_rows[0], vec![CellValue::string("v1")]);
                assert_eq!(op.inserted_at, 1);
                assert_eq!(op.old_column_names, vec!["a".to_string(), "b".to_string()]);
                assert_eq!(op.old_key_column_index, 0);
                assert_eq!(op.old_ext_data, None);
            }
            other => panic!("expected DataExtend, got {other:?}"),
        }
    }

    // project history json rejects malformed input
    #[test]
    fn proj_hist_json_rej_malformed_input() {
        let column_model = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let grid = Grid::with_rows(
            column_model,
            vec![Row::from_values(vec![CellValue::string("x")])],
        )
        .unwrap();
        // Unknown operation.
        assert!(
            parse_project_history_json("{\"past\": [{\"op\": \"nope\"}], \"future\": []}", &grid)
                .is_err()
        );
        // Missing field.
        assert!(
            parse_project_history_json(
                "{\"past\": [{\"op\": \"set_cell\", \"row\": 0}], \"future\": []}",
                &grid
            )
            .is_err()
        );
        // Row out of bounds.
        assert!(
            parse_project_history_json(
                "{\"past\": [{\"op\": \"set_cell\", \"row\": 5, \"col\": 0, \"old\": null, \"new\": null}], \"future\": []}",
                &grid
            )
            .is_err()
        );
        // Branch not an array.
        assert!(
            parse_project_history_json("{\"past\": {}, \"future\": []}", &grid).is_err()
        );
        // Top level not an object.
        assert!(parse_project_history_json("[]", &grid).is_err());
        // Not JSON.
        assert!(parse_project_history_json("nope", &grid).is_err());
        // data_extend with a short fetched row.
        assert!(
            parse_project_history_json(
                "{\"past\": [{\"op\": \"data_extend\", \"col\": 0, \"service_url\": \"u\", \"properties\": [{\"id\": \"P\", \"name\": \"p\", \"target_column_name\": \"c\"}], \"fetched_rows\": [[1, 2]], \"inserted_at\": 1, \"old_column_names\": [\"a\"], \"old_key_column_index\": 0}], \"future\": []}",
                &grid
            )
            .is_err()
        );
    }

    // project history data extend parse bounds are loud
    #[test]
    fn proj_hist_data_extend_parse_bounds_loud() {
        let grid = project_test_grid();
        // An old_ext_data cell carrying more entries than the
        // cell-ext budget is rejected at parse time, not deferred to
        // apply/revert.
        let entries: Vec<serde_json::Value> = (0..=MAX_CELL_EXT_ENTRIES)
            .map(|i| serde_json::json!({"id": format!("P{i}"), "value": i}))
            .collect();
        let json = serde_json::json!({
            "past": [{
                "op": "data_extend", "col": 0, "service_url": "u",
                "properties": [{"id": "P", "name": "p", "target_column_name": "c"}],
                "fetched_rows": [["v"], ["v"]],
                "inserted_at": 1,
                "old_column_names": ["a", "b"],
                "old_key_column_index": 0,
                "old_ext_data": [null, {"entries": entries}]
            }],
            "future": []
        });
        let err = parse_project_history_json(&json.to_string(), &grid).unwrap_err();
        // hist_inv wraps field failures in CsvParse; the
        // inner cell-ext message survives the wrapping.
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("entry budget")),
            "unexpected error: {err:?}"
        );
        // fetched_rows with more rows than the grid-relative row
        // bound is rejected at parse time too.
        let json = serde_json::json!({
            "past": [{
                "op": "data_extend", "col": 0, "service_url": "u",
                "properties": [{"id": "P", "name": "p", "target_column_name": "c"}],
                "fetched_rows": [["v"], ["v"], ["v"]],
                "inserted_at": 1,
                "old_column_names": ["a", "b"],
                "old_key_column_index": 0
            }],
            "future": []
        });
        assert!(parse_project_history_json(&json.to_string(), &grid).is_err());
        // Unknown extra fields on a property object are tolerated
        // (forward compatibility); a missing required field is not.
        let json = serde_json::json!({
            "past": [{
                "op": "data_extend", "col": 0, "service_url": "u",
                "properties": [{"id": "P", "name": "p", "target_column_name": "c",
                                "future_field": 1}],
                "fetched_rows": [["v"], ["v"]],
                "inserted_at": 1,
                "old_column_names": ["a", "b"],
                "old_key_column_index": 0
            }],
            "future": []
        });
        assert!(parse_project_history_json(&json.to_string(), &grid).is_ok());
        let json = serde_json::json!({
            "past": [{
                "op": "data_extend", "col": 0, "service_url": "u",
                "properties": [{"id": "P", "target_column_name": "c"}],
                "fetched_rows": [["v"], ["v"]],
                "inserted_at": 1,
                "old_column_names": ["a", "b"],
                "old_key_column_index": 0
            }],
            "future": []
        });
        assert!(parse_project_history_json(&json.to_string(), &grid).is_err());
        // Archive shape without an `old_ext_data` key parses (None =
        // prior state not captured; revert leaves ext data untouched).
        let json = serde_json::json!({
            "past": [{
                "op": "data_extend", "col": 0, "service_url": "u",
                "properties": [{"id": "P", "name": "p", "target_column_name": "c"}],
                "fetched_rows": [["v"], ["v"]],
                "inserted_at": 1,
                "old_column_names": ["a", "b"],
                "old_key_column_index": 0
            }],
            "future": []
        });
        let log = parse_project_history_json(&json.to_string(), &grid).unwrap();
        match &log.past[0] {
            Operation::DataExtend(op) => assert!(op.old_ext_data.is_none()),
            other => panic!("expected DataExtend, got {other:?}"),
        }
    }

    // project history parses the down flag and join operations
    #[test]
    fn proj_hist_parse_down_flag_join_ops() {
        let grid = project_test_grid();
        // blank_down / fill_down with the shared cell shapes (value
        // wrapper, bare value, error object) plus an "e" ext-data key.
        let json = serde_json::json!({
            "past": [
                {"op": "blank_down", "column": "a",
                 "old_cells": [{"v": "x", "e": {"entries": [{"id": "P", "value": "q"}]}}, 1]},
                {"op": "fill_down", "column": "b",
                 "old_cells": ["y", {"error": "boom"}]},
                {"op": "flag_rows", "changes": [{"row": 0, "old": false, "new": true}]},
                {"op": "star_rows", "changes": [{"row": 1, "old": true, "new": false}]}
            ],
            "future": []
        });
        let log = parse_project_history_json(&json.to_string(), &grid).unwrap();
        assert_eq!(log.past.len(), 4);
        match &log.past[0] {
            Operation::BlankDown { column, old_cells } => {
                assert_eq!(column, "a");
                assert_eq!(old_cells.len(), 2);
                assert_eq!(old_cells[0].value(), &CellValue::string("x"));
                assert_eq!(
                    old_cells[0].ext_data().and_then(|e| e.get("P")),
                    Some(&CellValue::string("q"))
                );
                assert_eq!(old_cells[1].value(), &CellValue::Number(1.0));
            }
            other => panic!("expected BlankDown, got {other:?}"),
        }
        match &log.past[1] {
            Operation::FillDown { column, old_cells } => {
                assert_eq!(column, "b");
                assert_eq!(old_cells[0].value(), &CellValue::string("y"));
                assert_eq!(
                    old_cells[1].value(),
                    &CellValue::Error("boom".to_string())
                );
            }
            other => panic!("expected FillDown, got {other:?}"),
        }
        match &log.past[2] {
            Operation::FlagRows { changes } => {
                assert_eq!(
                    changes.as_slice(),
                    &[RowFlagChange {
                        row: 0,
                        old: false,
                        new: true
                    }]
                );
            }
            other => panic!("expected FlagRows, got {other:?}"),
        }
        match &log.past[3] {
            Operation::StarRows { changes } => {
                assert_eq!(
                    changes.as_slice(),
                    &[RowFlagChange {
                        row: 1,
                        old: true,
                        new: false
                    }]
                );
            }
            other => panic!("expected StarRows, got {other:?}"),
        }

        // join_multi_valued_cells: params fields plus old_grid in the
        // grid.json matrix shape; the constructor re-validates.
        let json = serde_json::json!({
            "past": [{
                "op": "join_multi_valued_cells",
                "column": 1, "key_column": 0, "separator": ", ",
                "old_grid": [{"a": "x", "b": 1}, {"a": "y", "b": 2}]
            }],
            "future": []
        });
        let log = parse_project_history_json(&json.to_string(), &grid).unwrap();
        match &log.past[0] {
            Operation::JoinMultiValuedCells { params, old_grid } => {
                assert_eq!(params.column, 1);
                assert_eq!(params.key_column, 0);
                assert_eq!(params.separator, ", ");
                assert_eq!(*old_grid, grid);
            }
            other => panic!("expected JoinMultiValuedCells, got {other:?}"),
        }

        // Malformed shapes are loud errors.
        let bad = serde_json::json!({"past": [{"op": "flag_rows",
            "changes": [{"row": 0, "old": "x", "new": true}]}], "future": []});
        assert!(parse_project_history_json(&bad.to_string(), &grid).is_err());
        let bad = serde_json::json!({"past": [{"op": "blank_down", "old_cells": []}],
            "future": []});
        assert!(parse_project_history_json(&bad.to_string(), &grid).is_err());
        let bad = serde_json::json!({"past": [{"op": "star_rows",
            "changes": [{"row": 99, "old": false, "new": true}]}], "future": []});
        assert!(parse_project_history_json(&bad.to_string(), &grid).is_err());
        let bad = serde_json::json!({"past": [{"op": "join_multi_valued_cells",
            "column": 9, "key_column": 0, "separator": ";",
            "old_grid": [{"a": "x", "b": 1}, {"a": "y", "b": 2}]}], "future": []});
        assert!(parse_project_history_json(&bad.to_string(), &grid).is_err());
    }

    // import csv bytes with progress decodes and reports
    #[test]
    fn imp_csv_bytes_progress_decodes_reports() {
        // windows-1252 bytes with an explicit label: decoding happens
        // first, then the progress-aware parse reports per record.
        let text = "a,b\n1,x\n2,y\n";
        let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(text);
        let options = CsvOptions {
            encoding: EncodingOption::Label("windows-1252".to_string()),
            ..CsvOptions::default()
        };
        let mut seen: Vec<Progress> = Vec::new();
        let grid = {
            let mut cb = |p: Progress| seen.push(p);
            import_csv_bytes_with_progress(&bytes, &options, Some(&mut cb)).unwrap()
        };
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.column_model().names(), &["a", "b"]);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("x")
        );
        // One callback per record (header + 2 data rows), with the
        // decoded text's byte length as total.
        assert_eq!(seen.len(), 3);
        assert!(seen.iter().all(|p| p.total == text.len() as u64));
        assert_eq!(seen[0].done, 0);
        // No callback: same grid as the plain bytes entry point.
        let plain = import_csv_bytes(&bytes, &options).unwrap();
        assert_eq!(grid, plain);
    }

    #[test]
    fn project_history_restore_replays_exactly() {
        let grid0 = project_test_grid();
        // Execute two set_cell ops, then undo the second (redo branch).
        let mut history = History::new();
        let mut work = grid0.clone();
        let op1 = Operation::set_cell(&work, 0, 0, CellValue::string("z")).unwrap();
        history.execute(op1.clone(), &mut work).unwrap();
        let op2 = Operation::set_cell(&work, 1, 1, CellValue::number(20.0)).unwrap();
        history.execute(op2.clone(), &mut work).unwrap();
        assert!(history.undo(&mut work));
        // work is now the post-op1 state; history: past=[op1], future=[op2].
        let json = serde_json::json!({
            "past": [
                {"op": "set_cell", "row": 0, "col": 0, "old": "x", "new": "z"}
            ],
            "future": [
                {"op": "set_cell", "row": 1, "col": 1, "old": 2, "new": 20}
            ]
        })
        .to_string();
        let log = parse_project_history_json(&json, &work).unwrap();
        let restored = restore_project_history(&work, &log).unwrap();
        assert_eq!(restored, history);
        assert_eq!(restored.past(), &[op1]);
        assert_eq!(restored.future(), &[op2]);
    }

    #[test]
    fn import_project_archive_round_trip() {
        // Final grid state after two set_cell ops, with ext data on (0,0).
        let mut ext = CellExtData::new();
        ext.insert("P1", CellValue::string("v1"));
        let grid_json = serde_json::json!([{"a": "z", "b": 1}, {"a": "y", "b": 20}]).to_string();
        let history_json = serde_json::json!({
            "past": [
                {"op": "set_cell", "row": 0, "col": 0, "old": "x", "new": "z"},
                {"op": "set_cell", "row": 1, "col": 1, "old": 2, "new": 20}
            ],
            "future": []
        })
        .to_string();
        let ext_json = serde_json::json!([
            [ext.to_json(), serde_json::Value::Null],
            [serde_json::Value::Null, serde_json::Value::Null]
        ])
        .to_string();
        let data = tar_gz_store(&[
            (PROJECT_ARCHIVE_GRID_JSON, grid_json.as_str()),
            (PROJECT_ARCHIVE_HISTORY_JSON, history_json.as_str()),
            (PROJECT_ARCHIVE_EXT_DATA_JSON, ext_json.as_str()),
        ]);
        let (grid, history) = import_project_archive(&data).unwrap();
        // Grid: columns, values, ext data.
        assert_eq!(
            grid.column_model().names(),
            &["a".to_string(), "b".to_string()]
        );
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("z")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::number(1.0)
        );
        assert_eq!(
            grid.row(1).unwrap().get(1).unwrap().value(),
            &CellValue::number(20.0)
        );
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().ext_data(),
            Some(&ext)
        );
        assert_eq!(grid.row(1).unwrap().get(1).unwrap().ext_data(), None);
        // History: both ops on the undo branch, redo empty.
        assert_eq!(history.past().len(), 2);
        assert!(history.future().is_empty());
        assert_eq!(
            history.past()[0],
            Operation::SetCell {
                row: 0,
                col: 0,
                old: CellValue::string("x"),
                new: CellValue::string("z"),
                old_recon: None,
                old_ext_data: None,
            }
        );
        assert_eq!(
            history.past()[1],
            Operation::SetCell {
                row: 1,
                col: 1,
                old: CellValue::number(2.0),
                new: CellValue::number(20.0),
                old_recon: None,
                old_ext_data: None,
            }
        );
    }

    // import project archive round trip preserves row flags
    #[test]
    fn imp_proj_arch_rt_keep_row_flags() {
        // End-to-end: grid.json reserved keys + history append_rows
        // flag arrays, through parse, restore-replay, and undo/redo.
        // The fixture mirrors what the emitter writes: grid.json is
        // the POST-append state (4 rows, appended rows carrying the
        // reserved keys), history past holds the append op with
        // prior_row_count 2 and parallel flag arrays.
        let grid_json = serde_json::json!([
            {"a": "x", "b": 1},
            {"a": "y", "b": 2},
            {"a": "z", "b": 3, "flagged": true},
            {"a": "w", "b": 4, "starred": true}
        ])
        .to_string();
        let history_json = serde_json::json!({
            "past": [
                {"op": "append_rows", "prior_row_count": 2, "rows": [
                    ["z", 3],
                    ["w", 4]
                ], "flagged": [true, false], "starred": [false, true]}
            ],
            "future": []
        })
        .to_string();
        let data = tar_gz_store(&[
            (PROJECT_ARCHIVE_GRID_JSON, grid_json.as_str()),
            (PROJECT_ARCHIVE_HISTORY_JSON, history_json.as_str()),
        ]);
        let (grid, history) = import_project_archive(&data).unwrap();

        // grid.json: reserved keys read back as row flags, not columns.
        assert_eq!(grid.column_model().names(), &["a", "b"]);
        assert_eq!(grid.len(), 4);
        assert!(grid.row(2).unwrap().flagged());
        assert!(!grid.row(2).unwrap().starred());
        assert!(!grid.row(3).unwrap().flagged());
        assert!(grid.row(3).unwrap().starred());
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("z")
        );

        // history.json: the append op carries the flag arrays.
        assert_eq!(history.past().len(), 1);
        assert!(history.future().is_empty());
        let Operation::AppendRows {
            rows,
            prior_row_count,
        } = &history.past()[0]
        else {
            panic!("expected AppendRows");
        };
        assert_eq!(*prior_row_count, 2);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].flagged());
        assert!(!rows[0].starred());
        assert!(!rows[1].flagged());
        assert!(rows[1].starred());

        // The restore replay already rewound and re-applied the op on
        // a scratch clone; undo/redo on the loaded state preserves
        // the flags too.
        let mut g = grid.clone();
        let mut h = history;
        assert!(h.undo(&mut g));
        assert_eq!(g.len(), 2);
        assert!(h.redo(&mut g));
        assert_eq!(g.len(), 4);
        assert!(g.row(2).unwrap().flagged());
        assert!(g.row(3).unwrap().starred());
    }

    #[test]
    fn import_project_archive_legacy_and_errors() {
        let grid_json = "[{\"a\": \"z\"}]";
        let history_json = "{\"past\": [], \"future\": []}";
        // Archive without an `ext_data.json` entry.
        let data = tar_gz_store(&[
            (PROJECT_ARCHIVE_GRID_JSON, grid_json),
            (PROJECT_ARCHIVE_HISTORY_JSON, history_json),
        ]);
        let (grid, history) = import_project_archive(&data).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(grid.row(0).unwrap().get(0).unwrap().ext_data(), None);
        assert!(history.past().is_empty());
        assert!(history.future().is_empty());
        // Missing grid.json.
        let data = tar_gz_store(&[(PROJECT_ARCHIVE_HISTORY_JSON, history_json)]);
        let err = import_project_archive(&data).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("missing grid.json"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Missing history.json.
        let data = tar_gz_store(&[(PROJECT_ARCHIVE_GRID_JSON, grid_json)]);
        let err = import_project_archive(&data).unwrap_err();
        match err {
            RefineError::CsvParse(msg) => assert!(msg.contains("missing history.json"), "{msg}"),
            other => panic!("expected CsvParse, got {other:?}"),
        }
        // Not a gzip stream.
        assert!(import_project_archive(b"not a gzip").is_err());
    }

    // project history json parses mass rename column
    #[test]
    fn proj_hist_json_parse_mass_rename_col() {
        let grid = project_test_grid();
        let json = serde_json::json!({
            "past": [
                {"op": "mass_rename_column", "changes": [
                    {"index": 0, "old": "a", "new": "a2"},
                    {"index": 1, "old": "b", "new": "b2"}
                ]}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        assert_eq!(
            log.past[0],
            Operation::MassRenameColumn {
                changes: vec![
                    MassRenameChange {
                        index: 0,
                        old_name: "a".to_string(),
                        new_name: "a2".to_string(),
                    },
                    MassRenameChange {
                        index: 1,
                        old_name: "b".to_string(),
                        new_name: "b2".to_string(),
                    },
                ],
            }
        );
        // Malformed changes are rejected.
        let bad = serde_json::json!({
            "past": [{"op": "mass_rename_column", "changes": [{"index": 0, "old": "a"}]}],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&bad, &grid).is_err());
    }

    #[test]
    fn project_history_json_parses_append_rows() {
        let grid = project_test_grid();
        // A recon-carrying cell uses the grid.json cell wrapper shape.
        let recon_json = serde_json::json!({
            "j": "matched",
            "m": {"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 87.5},
            "c": [{"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 87.5}],
            "service": "https://recon.example/api"
        });
        let json = serde_json::json!({
            "past": [
                {"op": "append_rows", "prior_row_count": 2, "rows": [
                    ["z", 3],
                    [{"v": "q", "r": recon_json}, null]
                ]}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        match &log.past[0] {
            Operation::AppendRows {
                rows,
                prior_row_count,
            } => {
                assert_eq!(*prior_row_count, 2);
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].len(), 2);
                assert_eq!(
                    rows[0].get(0).unwrap().value(),
                    &CellValue::string("z")
                );
                assert_eq!(
                    rows[0].get(1).unwrap().value(),
                    &CellValue::number(3.0)
                );
                // The recon wrapper cell carries its recon data.
                assert_eq!(
                    rows[1].get(0).unwrap().value(),
                    &CellValue::string("q")
                );
                assert!(rows[1].get(0).unwrap().recon().is_some());
                assert!(rows[1].get(1).unwrap().value().is_null());
            }
            other => panic!("expected AppendRows, got {other:?}"),
        }
        // Malformed shapes are rejected.
        // Wrong row width.
        let bad = serde_json::json!({
            "past": [{"op": "append_rows", "prior_row_count": 2, "rows": [["only-one"]]}],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&bad, &grid).is_err());
        // 'rows' not an array.
        let bad = serde_json::json!({
            "past": [{"op": "append_rows", "prior_row_count": 2, "rows": {"a": 1}}],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&bad, &grid).is_err());
        // Missing prior_row_count.
        let bad = serde_json::json!({
            "past": [{"op": "append_rows", "rows": []}],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&bad, &grid).is_err());
    }

    // project history json parses remove columns
    #[test]
    fn proj_hist_json_parse_remove_cols() {
        let grid = project_test_grid();
        // A recon-carrying captured cell uses the append_rows cell
        // wrapper shape ({"v": value, "r": recon}).
        let recon_json = serde_json::json!({
            "j": "matched",
            "m": {"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 87.5},
            "c": [{"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 87.5}],
            "service": "https://recon.example/api"
        });
        let json = serde_json::json!({
            "past": [
                {"op": "remove_columns", "cols": [1],
                 "removed": [{"index": 1, "name": "b",
                              "cells": [1, {"v": 2, "r": recon_json}]}],
                 "old_key_column_index": 0}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        match &log.past[0] {
            Operation::RemoveColumns {
                cols,
                removed,
                old_key_column_index,
            } => {
                assert_eq!(cols, &vec![1]);
                assert_eq!(*old_key_column_index, 0);
                assert_eq!(removed.len(), 1);
                assert_eq!(removed[0].index, 1);
                assert_eq!(removed[0].name, "b");
                assert_eq!(removed[0].cells.len(), 2);
                assert_eq!(
                    removed[0].cells[0].value(),
                    &CellValue::number(1.0)
                );
                // The recon wrapper cell carries its recon data.
                assert_eq!(
                    removed[0].cells[1].value(),
                    &CellValue::number(2.0)
                );
                assert!(removed[0].cells[1].recon().is_some());
            }
            other => panic!("expected RemoveColumns, got {other:?}"),
        }
    }

    // project history json remove columns rejects malformed
    #[test]
    fn proj_hist_json_remove_cols_rej_malformed() {
        let grid = project_test_grid();
        let parse = |op: serde_json::Value| {
            let json = serde_json::json!({"past": [op], "future": []}).to_string();
            parse_project_history_json(&json, &grid)
        };
        let good_removed = || {
            serde_json::json!([{"index": 1, "name": "b", "cells": [1, 2]}])
        };
        // Empty cols.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [],
            "removed": [], "old_key_column_index": 0})).is_err());
        // Non-ascending cols.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [1, 0],
            "removed": [{"index": 1, "name": "b", "cells": [1, 2]},
                        {"index": 0, "name": "a", "cells": ["x", "y"]}],
            "old_key_column_index": 0})).is_err());
        // Duplicated cols.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [1, 1],
            "removed": [{"index": 1, "name": "b", "cells": [1, 2]},
                        {"index": 1, "name": "b", "cells": [1, 2]}],
            "old_key_column_index": 0})).is_err());
        // cols entry not a non-negative integer.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": ["x"],
            "removed": good_removed(), "old_key_column_index": 0})).is_err());
        // removed/cols length mismatch.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [0, 1],
            "removed": good_removed(), "old_key_column_index": 0})).is_err());
        // removed entry index not parallel to cols.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [0],
            "removed": good_removed(), "old_key_column_index": 0})).is_err());
        // cells not an array.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [1],
            "removed": [{"index": 1, "name": "b", "cells": {"a": 1}}],
            "old_key_column_index": 0})).is_err());
        // More captured cells than the parse-time row bound (2 rows).
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [1],
            "removed": [{"index": 1, "name": "b", "cells": [1, 2, 3]}],
            "old_key_column_index": 0})).is_err());
        // Missing old_key_column_index.
        assert!(parse(serde_json::json!({"op": "remove_columns", "cols": [1],
            "removed": good_removed()})).is_err());
    }

    // project history remove columns restore replays exactly
    #[test]
    fn proj_hist_remove_cols_restore_replays() {
        // Hand-written emitter-shape JSON must parse and replay to the same
        // history as the in-memory operation.
        let grid0 = project_test_grid();
        let mut history = History::new();
        let mut work = grid0.clone();
        let op = Operation::remove_columns(&work, &[1]).unwrap();
        history.execute(op.clone(), &mut work).unwrap();
        assert_eq!(work.column_model().names(), &["a"]);
        let json = serde_json::json!({
            "past": [
                {"op": "remove_columns", "cols": [1],
                 "removed": [{"index": 1, "name": "b", "cells": [1, 2]}],
                 "old_key_column_index": 0}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &work).unwrap();
        let restored = restore_project_history(&work, &log).unwrap();
        assert_eq!(restored, history);
        assert_eq!(restored.past(), &[op]);
        assert!(restored.future().is_empty());
    }

    // project history round trip with append rows in both branches
    #[test]
    fn proj_hist_rt_append_rows_both_branches() {
        // The scenario the append-aware row bound exists for: a
        // future-branch edit targets a row that only a future-branch
        // append added, so its row index is beyond the loaded grid's
        // row count.
        let cm = ColumnModel::new(vec!["a".to_string(), "b".to_string()]).unwrap();
        let mut g = Grid::new(cm);
        let mut h = History::new();
        // A: append two rows (past).
        let op_a = Operation::append_rows(
            &g,
            vec![
                Row::from_values(vec![CellValue::string("r0"), CellValue::number(0.0)]),
                Row::from_values(vec![CellValue::string("r1"), CellValue::number(1.0)]),
            ],
        )
        .unwrap();
        h.execute(op_a, &mut g).unwrap();
        // B: edit a cell of an appended row (past).
        let op_b = Operation::set_cell(&g, 1, 1, CellValue::number(99.0)).unwrap();
        h.execute(op_b, &mut g).unwrap();
        // C: append one more row, then D: edit the row only C added;
        // undo both (future branch, serialized [D, C]).
        let op_c = Operation::append_rows(
            &g,
            vec![Row::from_values(vec![
                CellValue::string("r2"),
                CellValue::number(2.0),
            ])],
        )
        .unwrap();
        h.execute(op_c, &mut g).unwrap();
        let op_d = Operation::set_cell(&g, 2, 1, CellValue::number(42.0)).unwrap();
        h.execute(op_d, &mut g).unwrap();
        assert!(h.undo(&mut g)); // undo D
        assert!(h.undo(&mut g)); // undo C
        // The saved grid is the post-A/B state: 2 rows.
        assert_eq!(g.len(), 2);
        let saved_grid = g.clone();

        // The archive shape the exporter writes for these operations.
        let json = serde_json::json!({
            "past": [
                {"op": "append_rows", "prior_row_count": 0, "rows": [["r0", 0], ["r1", 1]]},
                {"op": "set_cell", "row": 1, "col": 1, "old": 1, "new": 99}
            ],
            "future": [
                {"op": "set_cell", "row": 2, "col": 1, "old": 2, "new": 42},
                {"op": "append_rows", "prior_row_count": 2, "rows": [["r2", 2]]}
            ]
        })
        .to_string();

        // Parsing accepts the future-branch edit of row 2 even though
        // the loaded grid has only 2 rows (the append-aware bound).
        let log = parse_project_history_json(&json, &saved_grid).unwrap();
        assert_eq!(log.past.len(), 2);
        assert_eq!(log.future.len(), 2);

        // The replay restores an equivalent history without touching
        // the real grid.
        let restored = restore_project_history(&saved_grid, &log).unwrap();
        assert_eq!(saved_grid.len(), 2);
        assert_eq!(restored.past().len(), 2);
        assert_eq!(restored.future().len(), 2);
        // Undoing the restored history on a clone rewinds to the
        // original empty grid; redoing re-applies everything.
        let mut g2 = saved_grid.clone();
        let mut h2 = restored;
        assert!(h2.undo(&mut g2)); // undo B
        assert!(h2.undo(&mut g2)); // undo A
        assert!(g2.is_empty());
        assert!(h2.redo(&mut g2)); // redo A
        assert!(h2.redo(&mut g2)); // redo B
        assert_eq!(g2, saved_grid);
        // The redo branch replays in original application order: C
        // (at the end of the future vec) is redone first, then D.
        assert!(h2.redo(&mut g2)); // redo C
        assert_eq!(g2.len(), 3);
        assert!(h2.redo(&mut g2)); // redo D
        assert_eq!(
            g2.row(2).unwrap().get(1).unwrap().value(),
            &CellValue::number(42.0)
        );
    }

    // import csv with progress reports per record
    #[test]
    fn imp_csv_with_progress_reports_per_rec() {
        let text = "a,b\n1,2\n3,4\n";
        let mut seen: Vec<Progress> = Vec::new();
        {
            let mut cb = |p: Progress| seen.push(p);
            let grid =
                import_csv_with_progress(text, &CsvOptions::default(), Some(&mut cb)).unwrap();
            assert_eq!(grid.len(), 2);
        }
        // One callback per record (header + 2 data rows).
        assert_eq!(seen.len(), 3);
        let total = text.len() as u64;
        assert!(seen.iter().all(|p| p.total == total));
        // Done values are the records' start offsets: non-decreasing,
        // first at 0, last before the end.
        assert_eq!(seen[0].done, 0);
        assert!(seen.windows(2).all(|w| w[0].done <= w[1].done));
        assert!(seen[2].done < total);
        // No callback, same result as the plain entry point.
        let plain = import_csv(text, &CsvOptions::default()).unwrap();
        let mut seen2: Vec<Progress> = Vec::new();
        {
            let mut cb = |p: Progress| seen2.push(p);
            let via = import_csv_with_progress(text, &CsvOptions::default(), Some(&mut cb)).unwrap();
            assert_eq!(via, plain);
        }
        assert_eq!(seen2.len(), 3);
    }

    // import multiple with progress reports per file
    #[test]
    fn imp_multi_with_progress_reports_per_file() {
        let files: Vec<(&str, &str, ImportFormat)> = vec![
            ("one.csv", "a\n1\n", ImportFormat::Csv(CsvOptions::default())),
            ("two.csv", "a\n2\n", ImportFormat::Csv(CsvOptions::default())),
        ];
        let mut seen: Vec<Progress> = Vec::new();
        {
            let mut cb = |p: Progress| seen.push(p);
            let grid = import_multiple_with_progress(
                &files,
                &MultiFileOptions::default(),
                Some(&mut cb),
            )
            .unwrap();
            assert_eq!(grid.len(), 2);
        }
        assert_eq!(
            seen,
            vec![Progress::new(1, 2), Progress::new(2, 2)]
        );
    }

    // project history json parses batch round trip
    #[test]
    fn project_history_json_parses_batch_rt() {
        let mut grid = project_test_grid();
        let original = grid.clone();
        let op1 = Operation::set_cell(&grid, 0, 1, CellValue::number(10.0)).unwrap();
        let op2 = Operation::mass_edit(&grid, 0, vec![(1, CellValue::string("why"))]).unwrap();
        let batch = Operation::batch(&grid, vec![op1, op2]).unwrap();
        let mut history = History::new();
        history.execute(batch, &mut grid).unwrap();
        // `grid` is now the saved (post-batch) state.
        let json = serde_json::json!({
            "past": [
                {"op": "batch", "operations": [
                    {"op": "set_cell", "row": 0, "col": 1, "old": 1, "new": 10},
                    {"op": "mass_edit", "col": 0, "changes": [{"row": 1, "old": "y", "new": "why"}]}
                ]}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        match &log.past[0] {
            Operation::Batch { operations } => assert_eq!(operations.len(), 2),
            other => panic!("expected Batch, got {other:?}"),
        }
        // The replay restores an equivalent history (parsed inner ops
        // equal the constructed ones), and undoing it rewinds to the
        // original grid.
        let restored = restore_project_history(&grid, &log).unwrap();
        assert_eq!(restored.past(), history.past());
        let mut g2 = grid.clone();
        let mut h2 = restored;
        assert!(h2.undo(&mut g2));
        assert_eq!(g2, original);
    }

    #[test]
    fn project_history_json_rejects_bad_batches() {
        let grid = project_test_grid();
        // Empty operations.
        let json =
            serde_json::json!({"past": [{"op": "batch", "operations": []}], "future": []})
                .to_string();
        assert!(parse_project_history_json(&json, &grid).is_err());
        // Nested batch.
        let json = serde_json::json!({
            "past": [{"op": "batch", "operations": [
                {"op": "batch", "operations": [
                    {"op": "set_cell", "row": 0, "col": 0, "old": "x", "new": "z"}
                ]}
            ]}],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&json, &grid).is_err());
        // Non-value/recon inner op.
        let json = serde_json::json!({
            "past": [{"op": "batch", "operations": [
                {"op": "rename_column", "index": 0, "old": "a", "new": "a2"}
            ]}],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&json, &grid).is_err());
        // 'operations' not an array.
        let json =
            serde_json::json!({"past": [{"op": "batch", "operations": {}}], "future": []})
                .to_string();
        assert!(parse_project_history_json(&json, &grid).is_err());
    }

    // project history json counts batch inner ops against the budget
    #[test]
    fn proj_hist_json_cnts_batch_inner_ops() {
        let grid = project_test_grid();
        // A branch of 2 top-level ops where the first is a batch with
        // MAX_PROJECT_HISTORY_OPS inner ops: the batch wrapper plus
        // its inner ops spend the whole branch budget, so parsing
        // fails with the budget error (bypass prevention).
        let inner = serde_json::json!({"op": "set_cell", "row": 0, "col": 0, "old": "x", "new": "z"});
        let inner = inner.to_string();
        let mut operations = String::new();
        for i in 0..MAX_PROJECT_HISTORY_OPS {
            if i > 0 {
                operations.push(',');
            }
            operations.push_str(&inner);
        }
        let json = format!(
            "{{\"past\": [{{\"op\": \"batch\", \"operations\": [{operations}]}}, {inner}], \"future\": []}}"
        );
        let err = parse_project_history_json(&json, &grid).unwrap_err();
        assert!(err.to_string().contains("operation budget"), "{err}");
    }

    // apply operation history reexecutes the past branch
    #[test]
    fn apply_op_hist_reexecutes_the_past_branch() {
        // #655: apply an exported history to a fresh target grid.
        let mut source = project_test_grid();
        let mut source_history = History::new();
        let op1 = Operation::set_cell(&source, 0, 1, CellValue::number(10.0)).unwrap();
        source_history.execute(op1, &mut source).unwrap();
        let op2 = Operation::mass_edit(&source, 0, vec![(1, CellValue::string("why"))]).unwrap();
        source_history.execute(op2, &mut source).unwrap();
        // The exported log (hand-written in the archiver shape).
        let json = serde_json::json!({
            "past": [
                {"op": "set_cell", "row": 0, "col": 1, "old": 1, "new": 10},
                {"op": "mass_edit", "col": 0, "changes": [{"row": 1, "old": "y", "new": "why"}]}
            ],
            "future": [
                {"op": "set_cell", "row": 0, "col": 0, "old": "x", "new": "undone"}
            ]
        })
        .to_string();
        // A fresh target grid identical to the source's original.
        let mut target = project_test_grid();
        let history = apply_operation_history(&json, &mut target).unwrap();
        // The past branch re-executed: target now equals the source.
        assert_eq!(target, source);
        assert_eq!(history.len(), 2);
        // The future (undone) branch was NOT applied.
        assert_eq!(
            target.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("x")
        );
        // The returned history can undo the applied operations.
        let mut h = history;
        assert!(h.undo(&mut target));
        assert!(h.undo(&mut target));
        assert_eq!(target, project_test_grid());
    }

    // apply operation history rejects out of bounds ops
    #[test]
    fn apply_operation_history_rejects_oob_ops() {
        let mut target = project_test_grid();
        let before = target.clone();
        // Row 5 does not exist in the 2-row target: parsing fails
        // before anything is applied.
        let json = serde_json::json!({
            "past": [{"op": "set_cell", "row": 5, "col": 0, "old": null, "new": "z"}],
            "future": []
        })
        .to_string();
        assert!(apply_operation_history(&json, &mut target).is_err());
        assert_eq!(target, before);
    }

    // ----- transpose operation history parsing (#173/#337) ----------

    /// The authoritative old_grid matrix shape for the 2x2 test grid,
    /// as refiners-export's operation_to_json writes it.
    fn transpose_old_grid_json() -> serde_json::Value {
        serde_json::json!([
            {"a": "x", "b": 1},
            {"a": "y", "b": 2}
        ])
    }

    // history json parses transpose columns into rows
    #[test]
    fn hist_json_parse_xpose_cols_into_rows() {
        let grid = project_test_grid();
        let json = serde_json::json!({
            "past": [{
                "op": "transpose_columns_into_rows",
                "start_column": 1,
                "column_count": 0,
                "ignore_blank_cells": true,
                "fill_down": false,
                "key_column_name": "key",
                "value_column_name": "value",
                "old_grid": transpose_old_grid_json(),
            }],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        let expected = Operation::transpose_columns_into_rows(
            &grid,
            TransposeColumnsParams {
                start_column: 1,
                column_count: 0,
                ignore_blank_cells: true,
                fill_down: false,
                key_column_name: "key".to_string(),
                value_column_name: "value".to_string(),
            },
        )
        .unwrap();
        assert_eq!(log.past[0], expected);

        // The parsed operation applies and reverts cleanly.
        let mut g = grid.clone();
        let original = g.clone();
        log.past[0].apply(&mut g).unwrap();
        assert_eq!(g.column_model().names(), &["a", "key", "value"]);
        assert_eq!(g.rows().len(), 2);
        log.past[0].revert(&mut g).unwrap();
        assert_eq!(g, original);
    }

    // history json parses transpose rows into columns
    #[test]
    fn hist_json_parse_xpose_rows_into_cols() {
        let grid = project_test_grid();
        let json = serde_json::json!({
            "past": [{
                "op": "transpose_rows_into_columns",
                "column": 1,
                "row_count": 2,
                "old_grid": transpose_old_grid_json(),
            }],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        let expected = Operation::transpose_rows_into_columns(
            &grid,
            TransposeRowsParams {
                column: 1,
                row_count: 2,
            },
        )
        .unwrap();
        assert_eq!(log.past[0], expected);

        // Hand-traced transform of the 2x2 grid: columns
        // ["a", "b 1", "b 2"], rows ["x", 1, 2] and ["y", null, null].
        let mut g = grid.clone();
        let original = g.clone();
        log.past[0].apply(&mut g).unwrap();
        assert_eq!(g.column_model().names(), &["a", "b 1", "b 2"]);
        assert_eq!(g.rows().len(), 2);
        assert_eq!(g.rows()[0].get(1).unwrap().value(), &CellValue::number(1.0));
        assert_eq!(g.rows()[0].get(2).unwrap().value(), &CellValue::number(2.0));
        assert_eq!(g.rows()[1].get(1).unwrap().value(), &CellValue::Null);
        log.past[0].revert(&mut g).unwrap();
        assert_eq!(g, original);
    }

    // history json rejects malformed transpose ops
    #[test]
    fn hist_json_rej_malformed_xpose_ops() {
        let grid = project_test_grid();
        let mut cases: Vec<serde_json::Value> = Vec::new();
        // Missing old_grid.
        cases.push(serde_json::json!({
            "op": "transpose_rows_into_columns", "column": 1, "row_count": 2
        }));
        // Empty old_grid carries no column names.
        cases.push(serde_json::json!({
            "op": "transpose_rows_into_columns", "column": 1, "row_count": 2,
            "old_grid": []
        }));
        // start_column out of bounds for the old_grid's width.
        cases.push(serde_json::json!({
            "op": "transpose_columns_into_rows", "start_column": 5, "column_count": 0,
            "ignore_blank_cells": true, "fill_down": false,
            "key_column_name": "key", "value_column_name": "value",
            "old_grid": transpose_old_grid_json()
        }));
        // ignore_blank_cells is not a boolean.
        cases.push(serde_json::json!({
            "op": "transpose_columns_into_rows", "start_column": 1, "column_count": 0,
            "ignore_blank_cells": 1, "fill_down": false,
            "key_column_name": "key", "value_column_name": "value",
            "old_grid": transpose_old_grid_json()
        }));
        // row_count 0 is rejected by the constructor's validation.
        cases.push(serde_json::json!({
            "op": "transpose_rows_into_columns", "column": 1, "row_count": 0,
            "old_grid": transpose_old_grid_json()
        }));
        // Key column name colliding with a surviving column.
        cases.push(serde_json::json!({
            "op": "transpose_columns_into_rows", "start_column": 1, "column_count": 0,
            "ignore_blank_cells": true, "fill_down": false,
            "key_column_name": "a", "value_column_name": "value",
            "old_grid": transpose_old_grid_json()
        }));
        for (i, op) in cases.iter().enumerate() {
            let json = serde_json::json!({"past": [op], "future": []}).to_string();
            assert!(
                parse_project_history_json(&json, &grid).is_err(),
                "case {i} should be rejected: {op}"
            );
        }
    }

    // history json parses transpose columns into rows combined
    #[test]
    fn hist_json_parse_xpose_cols_rows_comb() {
        let grid = project_test_grid();
        let json = serde_json::json!({
            "past": [{
                "op": "transpose_columns_into_rows_combined",
                "start_column": 1,
                "column_count": 0,
                "ignore_blank_cells": true,
                "fill_down": false,
                "combined_column_name": "val",
                "prepend_column_name": true,
                "separator": ":",
                "old_grid": transpose_old_grid_json(),
            }],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        let expected = Operation::transpose_columns_into_rows_combined(
            &grid,
            TransposeCombinedParams {
                start_column: 1,
                column_count: 0,
                ignore_blank_cells: true,
                fill_down: false,
                combined_column_name: "val".to_string(),
                prepend_column_name: true,
                separator: ":".to_string(),
            },
        )
        .unwrap();
        assert_eq!(log.past[0], expected);

        // Hand-traced transform of the 2x2 grid: columns ["a", "val"],
        // rows ["x", "b:1"] and ["y", "b:2"].
        let mut g = grid.clone();
        let original = g.clone();
        log.past[0].apply(&mut g).unwrap();
        assert_eq!(g.column_model().names(), &["a", "val"]);
        assert_eq!(g.rows().len(), 2);
        assert_eq!(
            g.rows()[0].get(1).unwrap().value(),
            &CellValue::string("b:1")
        );
        log.past[0].revert(&mut g).unwrap();
        assert_eq!(g, original);

        // Missing separator field is rejected.
        let bad = serde_json::json!({
            "past": [{
                "op": "transpose_columns_into_rows_combined",
                "start_column": 1,
                "column_count": 0,
                "ignore_blank_cells": true,
                "fill_down": false,
                "combined_column_name": "val",
                "prepend_column_name": true,
                "old_grid": transpose_old_grid_json(),
            }],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&bad, &grid).is_err());
    }

    // history json parses split multi valued cells
    #[test]
    fn history_json_parses_split_mv_cells() {
        let grid = project_test_grid();
        // old_grid: columns [key, val], rows ("r1", "a,b") and
        // (null, null) — the second row is the reuse candidate.
        let old_grid = serde_json::json!([
            {"key": "r1", "val": "a,b"},
            {"key": null, "val": null}
        ]);
        let json = serde_json::json!({
            "past": [{
                "op": "split_multi_valued_cells",
                "column": 1,
                "key_column": 0,
                "mode": {"separator": ",", "regex": false},
                "old_grid": old_grid,
            }],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);

        // Rebuild the expected operation on the same old grid.
        let old = parse_project_grid_json(
            &serde_json::json!([
                {"key": "r1", "val": "a,b"},
                {"key": null, "val": null}
            ])
            .to_string(),
        )
        .unwrap();
        let expected = Operation::split_multi_valued_cells(
            &old,
            SplitMultiValuedParams {
                column: 1,
                key_column: 0,
                mode: SplitMode::Separator {
                    separator: ",".to_string(),
                    regex: false,
                },
            },
        )
        .unwrap();
        assert_eq!(log.past[0], expected);

        // Hand-traced: the second value reuses the following blank row.
        let mut g = old.clone();
        let original = g.clone();
        log.past[0].apply(&mut g).unwrap();
        assert_eq!(g.rows().len(), 2);
        assert_eq!(g.rows()[0].get(1).unwrap().value(), &CellValue::string("a"));
        assert_eq!(g.rows()[1].get(1).unwrap().value(), &CellValue::string("b"));
        log.past[0].revert(&mut g).unwrap();
        assert_eq!(g, original);

        // Lengths mode parses too.
        let json = serde_json::json!({
            "past": [{
                "op": "split_multi_valued_cells",
                "column": 1,
                "key_column": 0,
                "mode": {"lengths": [1, 1]},
                "old_grid": old_grid,
            }],
            "future": []
        })
        .to_string();
        assert!(parse_project_history_json(&json, &grid).is_ok());

        // Malformed modes are rejected.
        for mode in [
            serde_json::json!({"bogus": 1}),
            serde_json::json!({"separator": ",", "regex": "yes"}),
            serde_json::json!({"lengths": ["x"]}),
        ] {
            let bad = serde_json::json!({
                "past": [{
                    "op": "split_multi_valued_cells",
                    "column": 1,
                    "key_column": 0,
                    "mode": mode,
                    "old_grid": old_grid,
                }],
                "future": []
            })
            .to_string();
            assert!(parse_project_history_json(&bad, &grid).is_err());
        }
    }

    // ----- MARC importer (#794/#3006, via the marcrs crate) ----------

    /// Builds a minimal MARC record with the crate's own model.
    /// `marcrs::write_record` recomputes the leader's length and
    /// encoding positions, so this leader only carries type codes.
    /// Records are hand-built here (no copied fixtures).
    fn marc_test_record(fields: Vec<marcrs::Field>) -> marcrs::Record {
        let mut record = marcrs::Record::new("00000nam a2200000 a 4500");
        for field in fields {
            record.fields.push(field);
        }
        record
    }

    fn marc_iso_bytes(records: &[marcrs::Record], encoding: marcrs::Encoding) -> Vec<u8> {
        let mut bytes = Vec::new();
        for record in records {
            bytes.extend(marcrs::write_record(record, encoding).unwrap());
        }
        bytes
    }

    // marc iso2709 projects records to tag subfield columns
    #[test]
    fn marc_iso2709_projs_recs_tag_subfield() {
        let record = marc_test_record(vec![
            marcrs::Field::control("001", "ocm123"),
            marcrs::Field::data("245", '1', '0')
                .with('a', "Title")
                .with('b', "subtitle"),
            marcrs::Field::data("650", ' ', ' ')
                .with('a', "Art")
                .with('a', "History"),
        ]);
        let grid = import_marc(
            &marc_iso_bytes(&[record], marcrs::Encoding::Utf8),
            &MarcOptions::default(),
        )
        .unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["001", "245$a", "245$b", "650$a"]
        );
        assert_eq!(grid.len(), 1);
        let row = grid.row(0).unwrap();
        assert_eq!(row.get(0).unwrap().value(), &CellValue::string("ocm123"));
        assert_eq!(row.get(1).unwrap().value(), &CellValue::string("Title"));
        assert_eq!(row.get(2).unwrap().value(), &CellValue::string("subtitle"));
        // Repeated subfields join in record order, default separator.
        assert_eq!(
            row.get(3).unwrap().value(),
            &CellValue::string("Art; History")
        );
    }

    // marc late columns pad earlier rows with null
    #[test]
    fn marc_late_cols_pad_earlier_rows_null() {
        let r1 = marc_test_record(vec![
            marcrs::Field::control("001", "n1"),
            marcrs::Field::data("245", '1', '0').with('a', "First"),
        ]);
        let r2 = marc_test_record(vec![
            marcrs::Field::control("001", "n2"),
            marcrs::Field::data("650", ' ', ' ').with('a', "Art"),
        ]);
        let grid = import_marc(
            &marc_iso_bytes(&[r1, r2], marcrs::Encoding::Utf8),
            &MarcOptions::default(),
        )
        .unwrap();
        assert_eq!(grid.column_model().names(), &["001", "245$a", "650$a"]);
        assert_eq!(grid.len(), 2);
        assert_eq!(grid.row(0).unwrap().get(2).unwrap().value(), &CellValue::Null);
        assert_eq!(grid.row(1).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(
            grid.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("Art")
        );
    }

    // marc repeated fields join with configurable separator
    #[test]
    fn marc_repeated_fields_join_configurable() {
        let record = marc_test_record(vec![
            marcrs::Field::data("650", ' ', ' ').with('a', "Art"),
            marcrs::Field::data("650", ' ', ' ').with('a', "History"),
        ]);
        let bytes = marc_iso_bytes(&[record], marcrs::Encoding::Utf8);
        let grid = import_marc(&bytes, &MarcOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["650$a"]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Art; History")
        );
        let options = MarcOptions {
            join_separator: " | ".to_string(),
            ..MarcOptions::default()
        };
        let grid = import_marc(&bytes, &options).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Art | History")
        );
    }

    #[test]
    fn marc_marc8_is_decoded_at_read_time() {
        // The crate's own suite round-trips these characters through
        // MARC-8; the writer marks Leader/09 for MARC-8 and Auto
        // decoding follows it.
        let record = marc_test_record(vec![
            marcrs::Field::data("245", '1', '0').with('a', "Łódź café"),
        ]);
        let bytes = marc_iso_bytes(&[record], marcrs::Encoding::Marc8);
        let grid = import_marc(&bytes, &MarcOptions::default()).unwrap();
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Łódź café")
        );
    }

    #[test]
    fn marc_damaged_records_fail_fast_or_skip() {
        let good = marc_test_record(vec![marcrs::Field::control("001", "n1")]);
        let good_bytes = marc_iso_bytes(&[good], marcrs::Encoding::Utf8);
        // A truncated tail without a record terminator is yielded as a
        // final damaged record by the crate's splitter.
        let mut data = good_bytes.clone();
        data.extend_from_slice(&good_bytes[..10]);

        let err = import_marc(&data, &MarcOptions::default()).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("MARC parse error")),
            "unexpected error: {err:?}"
        );

        let options = MarcOptions {
            skip_damaged: true,
            ..MarcOptions::default()
        };
        let grid = import_marc(&data, &options).unwrap();
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("n1")
        );
    }

    #[test]
    fn marc_max_rows_soft_stop() {
        let records: Vec<marcrs::Record> = (0..3)
            .map(|i| marc_test_record(vec![marcrs::Field::control("001", format!("n{i}"))]))
            .collect();
        let bytes = marc_iso_bytes(&records, marcrs::Encoding::Utf8);
        let options = MarcOptions {
            max_rows: Some(2),
            ..MarcOptions::default()
        };
        let grid = import_marc(&bytes, &options).unwrap();
        assert_eq!(grid.len(), 2);
    }

    #[test]
    fn marc_column_budget_is_enforced() {
        // 900 tags x 12 subfield codes = 10800 distinct columns, over
        // the MAX_COLUMNS budget of 10000. All-ASCII tags and codes
        // keep every field well under the ISO 2709 length caps.
        let mut fields = Vec::new();
        for tag in 100..1000 {
            let mut field = marcrs::Field::data(tag.to_string(), ' ', ' ');
            for code in 'a'..='l' {
                field = field.with(code, "x");
            }
            fields.push(field);
        }
        let record = marc_test_record(fields);
        let bytes = marc_iso_bytes(&[record], marcrs::Encoding::Utf8);
        let err = import_marc(&bytes, &MarcOptions::default()).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("column")),
            "unexpected error: {err:?}"
        );
    }

    // marc xml and json formats project the same shape
    #[test]
    fn marc_xml_json_fmts_proj_same_shape() {
        let record = marc_test_record(vec![
            marcrs::Field::control("001", "ocm123"),
            marcrs::Field::data("245", '1', '0').with('a', "Title"),
        ]);
        let xml = marcrs::marcxml::write_record(&record);
        let grid = import_marc(
            xml.as_bytes(),
            &MarcOptions {
                format: MarcFormat::MarcXml,
                ..MarcOptions::default()
            },
        )
        .unwrap();
        assert_eq!(grid.column_model().names(), &["001", "245$a"]);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Title")
        );

        let json = marcrs::marcjson::write_record(&record);
        let grid = import_marc(
            json.as_bytes(),
            &MarcOptions {
                format: MarcFormat::MarcJson,
                ..MarcOptions::default()
            },
        )
        .unwrap();
        assert_eq!(grid.column_model().names(), &["001", "245$a"]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("ocm123")
        );
    }

    // marc import format dispatch and archive detection
    #[test]
    fn marc_imp_fmt_dispatch_and_arch_detection() {
        let record = marc_test_record(vec![marcrs::Field::control("001", "n1")]);
        let xml = marcrs::marcxml::write_record(&record);

        // Text MARC flows through the multi-file pipeline.
        let files = vec![(
            "r.marcxml",
            xml.as_str(),
            ImportFormat::Marc(MarcOptions {
                format: MarcFormat::MarcXml,
                ..MarcOptions::default()
            }),
        )];
        let grid = import_multiple(&files, &MultiFileOptions::default()).unwrap();
        assert_eq!(grid.len(), 1);

        // Binary ISO 2709 is refused on the text path with a clear
        // error pointing at import_marc.
        let bytes = marc_iso_bytes(&[record], marcrs::Encoding::Utf8);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let files = vec![(
            "r.mrc",
            text.as_str(),
            ImportFormat::Marc(MarcOptions::default()),
        )];
        let err = import_multiple(&files, &MultiFileOptions::default()).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("import_marc")),
            "unexpected error: {err:?}"
        );

        // Archive detection maps the text extensions (before the
        // generic .xml/.json checks) and leaves binary .mrc unmapped.
        assert_eq!(
            archive_entry_format("data.marcxml"),
            Some(ImportFormat::Marc(MarcOptions {
                format: MarcFormat::MarcXml,
                ..MarcOptions::default()
            }))
        );
        assert_eq!(
            archive_entry_format("data.marcjson"),
            Some(ImportFormat::Marc(MarcOptions {
                format: MarcFormat::MarcJson,
                ..MarcOptions::default()
            }))
        );
        assert_eq!(archive_entry_format("data.mrc"), None);
    }

    #[test]
    fn marc_empty_input_errors() {
        let err = import_marc(b"", &MarcOptions::default()).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("no records")),
            "unexpected error: {err:?}"
        );
    }

    // marc gzipped iso2709 input is decompressed
    #[test]
    fn marc_gzipped_iso2709_input_decompressed() {
        let record = marc_test_record(vec![
            marcrs::Field::control("001", "n1"),
            marcrs::Field::data("245", '1', '0').with('a', "Title"),
        ]);
        let plain = marc_iso_bytes(&[record], marcrs::Encoding::Utf8);
        // Fixture compressed with flate2 directly (a direct dependency,
        // so the test compiles regardless of marcrs feature wiring).
        use std::io::Write;
        let mut encoder =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&plain).unwrap();
        let gz = encoder.finish().unwrap();
        assert!(marcrs::compress::is_gzip(&gz));
        assert!(!marcrs::compress::is_gzip(&plain));
        let grid = import_marc(&gz, &MarcOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["001", "245$a"]);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("Title")
        );
    }

    // ----- zstd-compressed MARC sources --------------------------------

    /// Ground-truth zstd frame (98 bytes) of a one-record ISO 2709
    /// file, generated with the reference `zstd` CLI (v1.5.7) and
    /// verified by decoding it back with the same CLI. The record:
    /// leader `00102nam a2200049 a 4500`, control field 001 =
    /// `ocm00000001`, data field 245 ind1=`1` ind2=`0` with $a
    /// `The zstd fixture title` and $c `Test Author`.
    const ZSTD_COMPRESSED_MARC: [u8; 98] = [
        0x28, 0xb5, 0x2f, 0xfd, 0x24, 0x66, 0xad, 0x02, 0x00, 0x22, 0x85, 0x11,
        0x17, 0x80, 0x35, 0x6e, 0x19, 0x26, 0x33, 0x19, 0x7b, 0x7a, 0x70, 0x89,
        0x35, 0x82, 0xa7, 0x5e, 0x22, 0x94, 0x0f, 0xb7, 0xd8, 0x9a, 0xc0, 0x42,
        0x02, 0x69, 0x2c, 0xf5, 0x2b, 0xb0, 0x1d, 0x1f, 0x54, 0x18, 0xd0, 0xaa,
        0x91, 0xdb, 0x6b, 0x81, 0x3a, 0xd0, 0x68, 0x37, 0x40, 0x4e, 0x67, 0xcb,
        0x93, 0x2c, 0xc4, 0x88, 0xa6, 0xd1, 0x3f, 0xff, 0xfc, 0xff, 0xc1, 0xe0,
        0x22, 0x61, 0xfe, 0xab, 0x2e, 0xae, 0x0d, 0xe8, 0xf3, 0x0f, 0x05, 0x04,
        0x01, 0x44, 0x01, 0x50, 0x2d, 0x97, 0xe6, 0xd0, 0xa6, 0x13, 0xf2, 0x3e,
        0x3b, 0x6f,
    ];

    /// The expected decompressed output of [`ZSTD_COMPRESSED_MARC`]
    /// (102 bytes), captured from the reference CLI decode
    /// (`zstd -d`), so the bounded ruzstd wrapper is pinned against
    /// ground truth rather than against itself.
    const PLAIN_ISO2709_MARC: [u8; 102] = [
        0x30, 0x30, 0x31, 0x30, 0x32, 0x6e, 0x61, 0x6d, 0x20, 0x61, 0x32, 0x32,
        0x30, 0x30, 0x30, 0x34, 0x39, 0x20, 0x61, 0x20, 0x34, 0x35, 0x30, 0x30,
        0x30, 0x30, 0x31, 0x30, 0x30, 0x31, 0x32, 0x30, 0x30, 0x30, 0x30, 0x30,
        0x32, 0x34, 0x35, 0x30, 0x30, 0x34, 0x30, 0x30, 0x30, 0x30, 0x31, 0x32,
        0x1e, 0x6f, 0x63, 0x6d, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x31,
        0x1e, 0x31, 0x30, 0x1f, 0x61, 0x54, 0x68, 0x65, 0x20, 0x7a, 0x73, 0x74,
        0x64, 0x20, 0x66, 0x69, 0x78, 0x74, 0x75, 0x72, 0x65, 0x20, 0x74, 0x69,
        0x74, 0x6c, 0x65, 0x1f, 0x63, 0x54, 0x65, 0x73, 0x74, 0x20, 0x41, 0x75,
        0x74, 0x68, 0x6f, 0x72, 0x1e, 0x1d,
    ];

    // marc zstd compressed iso2709 input is decompressed
    #[test]
    fn marc_zstd_compressed_iso2709_input() {
        // Magic sniffing: the frame is zstd, the plain record is not.
        assert!(marcrs::compress::is_zstd(&ZSTD_COMPRESSED_MARC));
        assert!(!marcrs::compress::is_zstd(&PLAIN_ISO2709_MARC));
        assert!(!marcrs::compress::is_gzip(&ZSTD_COMPRESSED_MARC));
        // The bounded wrapper reproduces the CLI ground truth exactly.
        let decoded =
            marc_unzstd_bounded(&ZSTD_COMPRESSED_MARC, MAX_IMPORT_BYTES as u64).unwrap();
        assert_eq!(decoded, PLAIN_ISO2709_MARC);
        // Importing the compressed source yields the same grid as the
        // plain source (Grid: PartialEq), with the expected shape.
        let from_zstd = import_marc(&ZSTD_COMPRESSED_MARC, &MarcOptions::default()).unwrap();
        let from_plain = import_marc(&PLAIN_ISO2709_MARC, &MarcOptions::default()).unwrap();
        assert_eq!(from_zstd, from_plain);
        assert_eq!(
            from_zstd.column_model().names(),
            &["001", "245$a", "245$c"]
        );
        assert_eq!(from_zstd.len(), 1);
        let row = from_zstd.row(0).unwrap();
        assert_eq!(
            row.get(0).unwrap().value(),
            &CellValue::string("ocm00000001")
        );
        assert_eq!(
            row.get(1).unwrap().value(),
            &CellValue::string("The zstd fixture title")
        );
        assert_eq!(
            row.get(2).unwrap().value(),
            &CellValue::string("Test Author")
        );
    }

    #[test]
    fn marc_compressed_bomb_cap_cut_is_enforced() {
        // The `.take(cap + 1)` cut must trigger the budget error, not
        // an unbounded allocation: at cap 50 the 102-byte record is
        // cut at 51 bytes and reported. (The production cap is
        // MAX_IMPORT_BYTES; the parameterized helper lets the test
        // exercise the identical code path at small scale.)
        let err = marc_unzstd_bounded(&ZSTD_COMPRESSED_MARC, 50).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("import exceeds the input byte limit of 50")),
            "unexpected error: {err:?}"
        );
        // Boundary: a cap equal to the decompressed size passes.
        assert_eq!(
            marc_unzstd_bounded(&ZSTD_COMPRESSED_MARC, 102).unwrap(),
            PLAIN_ISO2709_MARC
        );
        // Same guard on the gzip path.
        use std::io::Write;
        let mut encoder =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&PLAIN_ISO2709_MARC).unwrap();
        let gz = encoder.finish().unwrap();
        let err = marc_gunzip_bounded(&gz, 50).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("import exceeds the input byte limit of 50")),
            "unexpected error: {err:?}"
        );
        assert_eq!(
            marc_gunzip_bounded(&gz, 102).unwrap(),
            PLAIN_ISO2709_MARC
        );
    }

    // ----- MARC-in-JSON depth pre-scan (stack-overflow guard) --------

    // marcjson max depth counts brackets outside strings only
    #[test]
    fn marcjson_max_depth_cnts_brackets_outside() {
        // Plain nesting.
        assert_eq!(marcjson_max_depth("[]"), 1);
        assert_eq!(marcjson_max_depth("[[[]]]"), 3);
        assert_eq!(marcjson_max_depth("{\"a\": [{\"b\": 1}]}"), 3);
        // Brackets inside strings are not counted.
        assert_eq!(marcjson_max_depth("\"[[[[[[[[\""), 0);
        assert_eq!(marcjson_max_depth("{\"a\": \"[[[[[[[[\"}}"), 1);
        // An escaped quote does not end the string early (the four
        // brackets after it stay inside the string).
        assert_eq!(marcjson_max_depth("\"a\\\"b[[[[\""), 0);
        // Unbalanced closers saturate at zero; the reader itself
        // reports malformed JSON — this scan only bounds depth.
        assert_eq!(marcjson_max_depth("]]]]"), 0);
        assert_eq!(marcjson_max_depth(""), 0);
    }

    // import marc rejects excessively nested marcjson
    #[test]
    fn imp_marc_rej_excessively_nested_marcjson() {
        // 200 levels of array nesting: the pre-scan rejects loudly
        // before marcrs's recursive reader can overflow the stack.
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        let err = import_marc(
            deep.as_bytes(),
            &MarcOptions {
                format: MarcFormat::MarcJson,
                ..MarcOptions::default()
            },
        )
        .unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("nesting depth")),
            "unexpected error: {err:?}"
        );
        // At the cap the pre-scan passes; the reader then reports its
        // own shape error for this non-MARC document — not the depth
        // error.
        let at_cap = format!(
            "{}1{}",
            "[".repeat(MAX_MARCJSON_DEPTH),
            "]".repeat(MAX_MARCJSON_DEPTH)
        );
        let err = import_marc(
            at_cap.as_bytes(),
            &MarcOptions {
                format: MarcFormat::MarcJson,
                ..MarcOptions::default()
            },
        )
        .unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if !msg.contains("nesting depth")),
            "unexpected error: {err:?}"
        );
    }

    // import marc marcjson brackets inside strings do not trip the pre scan
    #[test]
    fn imp_marc_marcjson_brackets_inside_txts() {
        // A valid MARC-in-JSON record whose subfield value is 200
        // brackets: the scanner ignores string contents, so the import
        // succeeds exactly as it would without the pre-scan.
        let brackets = "[".repeat(200);
        let record = marc_test_record(vec![
            marcrs::Field::control("001", "ocm123"),
            marcrs::Field::data("245", '1', '0').with('a', brackets.as_str()),
        ]);
        let json = marcrs::marcjson::write_record(&record);
        let grid = import_marc(
            json.as_bytes(),
            &MarcOptions {
                format: MarcFormat::MarcJson,
                ..MarcOptions::default()
            },
        )
        .unwrap();
        assert_eq!(grid.column_model().names(), &["001", "245$a"]);
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string(brackets)
        );
    }

    // ----- reserved row keys: flagged / starred ------------------------

    // grid json reserved flag keys read back into rows
    #[test]
    fn grid_json_reserved_flag_keys_read_back() {
        // The exporter emits "flagged"/"starred" only when true; the
        // keys are metadata, never columns — including in later rows
        // (exempt from the unknown-column check).
        let json = serde_json::json!([
            {"a": "x", "flagged": true},
            {"a": "y", "starred": true},
            {"a": "z", "flagged": false}
        ])
        .to_string();
        let grid = parse_project_grid_json(&json).unwrap();
        assert_eq!(grid.column_model().names(), &["a"]);
        assert_eq!(grid.len(), 3);
        assert!(grid.row(0).unwrap().flagged());
        assert!(!grid.row(0).unwrap().starred());
        assert!(!grid.row(1).unwrap().flagged());
        assert!(grid.row(1).unwrap().starred());
        // "flagged": false is accepted leniently (never emitted, but
        // harmless).
        assert!(!grid.row(2).unwrap().flagged());
        assert_eq!(
            grid.row(2).unwrap().get(0).unwrap().value(),
            &CellValue::string("z")
        );
    }

    // grid json unflagged input parses exactly as before
    #[test]
    fn grid_json_unflagged_input_parse_exactly() {
        // Byte-identity principle: without the reserved keys the parse
        // is unchanged (columns, values, null padding).
        let json = serde_json::json!([{"a": "x", "b": 1}, {"a": "y"}]).to_string();
        let grid = parse_project_grid_json(&json).unwrap();
        assert_eq!(grid.column_model().names(), &["a", "b"]);
        assert_eq!(grid.len(), 2);
        assert!(!grid.row(0).unwrap().flagged());
        assert!(!grid.row(0).unwrap().starred());
        assert_eq!(grid.row(1).unwrap().get(1).unwrap().value(), &CellValue::Null);
    }

    // grid json reserved key collision is rejected
    #[test]
    fn grid_json_reserved_key_collision_is_rej() {
        // A column literally named "flagged"/"starred" does not
        // round-trip in the row-object shape (ruling: reserve on
        // parse): a non-boolean value under the reserved key is the
        // collision case and is rejected loudly, not silently dropped.
        let json = serde_json::json!([{"a": "x", "flagged": "a column value"}]).to_string();
        let err = parse_project_grid_json(&json).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(msg) if msg.contains("do not round-trip")),
            "unexpected error: {err:?}"
        );
        // A first row carrying only reserved keys has no columns.
        let json = serde_json::json!([{"flagged": true}]).to_string();
        assert!(matches!(
            parse_project_grid_json(&json).unwrap_err(),
            RefineError::EmptyColumnModel
        ));
    }

    // transpose old grid reserved keys round trip
    #[test]
    fn transpose_old_grid_reserved_keys_rt() {
        // parse_project_old_grid delegates to parse_project_grid_json,
        // so reserved keys work inside operation old_grids too.
        let grid = project_test_grid();
        let old_grid = serde_json::json!([
            {"a": "x", "b": 1, "flagged": true},
            {"a": "y", "b": 2}
        ]);
        let json = serde_json::json!({
            "past": [{
                "op": "transpose_rows_into_columns",
                "column": 1,
                "row_count": 2,
                "old_grid": old_grid,
            }],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        assert_eq!(log.past.len(), 1);
        let Operation::TransposeRowsIntoColumns { old_grid, .. } = &log.past[0] else {
            panic!("expected a transpose op");
        };
        assert!(old_grid.row(0).unwrap().flagged());
        assert!(!old_grid.row(1).unwrap().flagged());
        assert_eq!(old_grid.column_model().names(), &["a", "b"]);

        // Apply/revert preserves the flag through the operation.
        let mut g = old_grid.clone();
        log.past[0].apply(&mut g).unwrap();
        assert!(!g.row(0).unwrap().flagged()); // fresh transposed rows
        log.past[0].revert(&mut g).unwrap();
        assert_eq!(&g, old_grid);
        assert!(g.row(0).unwrap().flagged());
    }

    // history json append rows carries row flags
    #[test]
    fn hist_json_append_rows_carries_row_flags() {
        let grid = project_test_grid();
        // Optional parallel flag arrays (skip-when-none convention).
        let json = serde_json::json!({
            "past": [
                {"op": "append_rows", "prior_row_count": 2, "rows": [
                    ["z", 3],
                    ["q", null]
                ], "flagged": [true, false], "starred": [false, true]}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        let Operation::AppendRows { rows, .. } = &log.past[0] else {
            panic!("expected AppendRows");
        };
        assert!(rows[0].flagged());
        assert!(!rows[0].starred());
        assert!(!rows[1].flagged());
        assert!(rows[1].starred());

        // Absent arrays (older archives): flags default to false.
        let json = serde_json::json!({
            "past": [
                {"op": "append_rows", "prior_row_count": 2, "rows": [["z", 3]]}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        let Operation::AppendRows { rows, .. } = &log.past[0] else {
            panic!("expected AppendRows");
        };
        assert!(!rows[0].flagged());
        assert!(!rows[0].starred());

        // Malformed arrays are rejected.
        for bad in [
            // Wrong length (one entry per appended row required).
            serde_json::json!({"op": "append_rows", "prior_row_count": 2, "rows": [["z", 3]], "flagged": [true, false]}),
            // Not an array.
            serde_json::json!({"op": "append_rows", "prior_row_count": 2, "rows": [["z", 3]], "flagged": "yes"}),
            // Non-boolean entry.
            serde_json::json!({"op": "append_rows", "prior_row_count": 2, "rows": [["z", 3]], "starred": [1]}),
        ] {
            let json = serde_json::json!({"past": [bad], "future": []}).to_string();
            assert!(
                parse_project_history_json(&json, &grid).is_err(),
                "should reject: {bad}"
            );
        }
    }

    // history json append rows parses the emitter cell shape
    #[test]
    fn hist_json_append_rows_parse_emitter_cell() {
        // Round-trip audit fix: refiners-export's append_rows emission
        // wraps EVERY cell as {"v": <value>} (adding "r" when the cell
        // carries recon), unlike grid.json's bare-value cells. The
        // parser must accept that shape for any archive with
        // an append_rows op failed re-import. This fixture is the
        // emitter's exact output shape.
        let grid = project_test_grid();
        let recon_json = serde_json::json!({
            "j": "matched",
            "m": {"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 87.5},
            "c": [{"id": "Q42", "name": "Douglas Adams", "types": ["Q5"], "score": 87.5}],
            "service": "https://recon.example/api"
        });
        let json = serde_json::json!({
            "past": [
                {"op": "append_rows", "prior_row_count": 2, "rows": [
                    [{"v": "z"}, {"v": 3}],
                    [{"v": "q", "r": recon_json}, {"v": {"error": "boom"}}]
                ], "flagged": [true, false], "starred": [false, true]}
            ],
            "future": []
        })
        .to_string();
        let log = parse_project_history_json(&json, &grid).unwrap();
        let Operation::AppendRows {
            rows,
            prior_row_count,
        } = &log.past[0]
        else {
            panic!("expected AppendRows");
        };
        assert_eq!(*prior_row_count, 2);
        assert_eq!(rows.len(), 2);
        // Row 0: plain wrapped cells, flagged.
        assert_eq!(rows[0].get(0).unwrap().value(), &CellValue::string("z"));
        assert_eq!(rows[0].get(1).unwrap().value(), &CellValue::number(3.0));
        assert!(rows[0].get(0).unwrap().recon().is_none());
        assert!(rows[0].flagged());
        assert!(!rows[0].starred());
        // Row 1: recon wrapper cell + wrapped error cell, starred.
        let cell = rows[1].get(0).unwrap();
        assert_eq!(cell.value(), &CellValue::string("q"));
        let recon = cell.recon().expect("recon preserved");
        assert_eq!(recon.judgment, crate::recon::ReconJudgment::Matched);
        assert_eq!(
            rows[1].get(1).unwrap().value(),
            &CellValue::Error("boom".to_string())
        );
        assert!(!rows[1].flagged());
        assert!(rows[1].starred());

        // Apply -> undo -> redo restores state with flags intact.
        let mut g = grid.clone();
        let mut h = crate::history::History::new();
        h.execute(log.past[0].clone(), &mut g).unwrap();
        assert_eq!(g.len(), 4);
        assert!(g.row(2).unwrap().flagged());
        assert!(g.row(3).unwrap().starred());
        assert_eq!(
            g.row(3).unwrap().get(1).unwrap().value(),
            &CellValue::Error("boom".to_string())
        );
        assert!(h.undo(&mut g));
        assert_eq!(g.len(), 2);
        assert!(h.redo(&mut g));
        assert_eq!(g.len(), 4);
        assert!(g.row(2).unwrap().flagged());
        assert!(g.row(3).unwrap().starred());
    }

    // ----- encoding detection on import (#6597) ------------------------

    /// UTF-16 bytes of `s` behind a two-byte prefix (a BOM, or dummy
    /// bytes the caller strips to test BOM-less input).
    fn utf16_fixture(s: &str, prefix: [u8; 2], little_endian: bool) -> Vec<u8> {
        let mut data = prefix.to_vec();
        for unit in s.encode_utf16() {
            let bytes = if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            data.extend_from_slice(&bytes);
        }
        data
    }

    // decode import bytes bom wins over sniffing and labels
    #[test]
    fn decode_imp_bytes_bom_wins_over_sniffing() {
        // UTF-16LE BOM + ASCII content: sniffing alone never guesses
        // UTF-16; the BOM decides.
        let data = utf16_fixture("name,city", [0xFF, 0xFE], true);
        assert_eq!(
            decode_import_bytes(&data, &EncodingOption::Auto).unwrap(),
            "name,city"
        );
        // UTF-16BE BOM.
        let data = utf16_fixture("name,city", [0xFE, 0xFF], false);
        assert_eq!(
            decode_import_bytes(&data, &EncodingOption::Auto).unwrap(),
            "name,city"
        );
        // UTF-8 BOM is consumed (no leading U+FEFF in the output).
        let mut data = vec![0xEF, 0xBB, 0xBF];
        data.extend_from_slice(b"a,b");
        assert_eq!(
            decode_import_bytes(&data, &EncodingOption::Auto).unwrap(),
            "a,b"
        );
        // The BOM wins even over an explicit conflicting label.
        assert_eq!(
            decode_import_bytes(&data, &EncodingOption::Label("windows-1252".to_string()))
                .unwrap(),
            "a,b"
        );
    }

    #[test]
    fn decode_import_bytes_explicit_labels() {
        // windows-1252 smart quotes (bytes undefined in ISO-8859-1).
        let data = [0x93, 0x48, 0x69, 0x94]; // “Hi”
        let expected = "\u{201C}Hi\u{201D}";
        assert_eq!(
            decode_import_bytes(&data, &EncodingOption::Label("windows-1252".to_string()))
                .unwrap(),
            expected
        );
        // Label matching is case-insensitive.
        assert_eq!(
            decode_import_bytes(&data, &EncodingOption::Label("Windows-1252".to_string()))
                .unwrap(),
            expected
        );
        // Shift-JIS: 0x82 0xA0 is hiragana a.
        assert_eq!(
            decode_import_bytes(&[0x82, 0xA0], &EncodingOption::Label("shift_jis".to_string()))
                .unwrap(),
            "\u{3042}"
        );
        // UTF-16LE without a BOM via an explicit label.
        let data = utf16_fixture("ab", [0x00, 0x00], true);
        assert_eq!(
            decode_import_bytes(&data[2..], &EncodingOption::Label("utf-16le".to_string()))
                .unwrap(),
            "ab"
        );
        // Unknown labels are a clear error.
        assert!(matches!(
            decode_import_bytes(b"abc", &EncodingOption::Label("x-made-up".to_string())),
            Err(RefineError::CsvParse(msg)) if msg.contains("import encoding error")
        ));
        // Labels encoding_rs maps to its REPLACEMENT encoding are
        // refused, not decoded to error characters.
        assert!(matches!(
            decode_import_bytes(b"abc", &EncodingOption::Label("replacement".to_string())),
            Err(RefineError::CsvParse(msg)) if msg.contains("import encoding error")
        ));
        // The Utf8 option decodes lossily.
        assert_eq!(
            decode_import_bytes(&[0x61, 0xFF, 0x62], &EncodingOption::Utf8).unwrap(),
            "a\u{FFFD}b"
        );
    }

    // decode import bytes auto detects representative samples
    #[test]
    fn decode_imp_bytes_auto_detects_repr() {
        // Empty and pure-ASCII inputs decode identically under any
        // guess.
        assert_eq!(decode_import_bytes(b"", &EncodingOption::Auto).unwrap(), "");
        assert_eq!(
            decode_import_bytes(b"a,b,c", &EncodingOption::Auto).unwrap(),
            "a,b,c"
        );
        // Valid multibyte UTF-8 is detected as UTF-8 (repeated for
        // detector signal — short inputs are unreliable, documented).
        let text = "München,Łódź,東京;".repeat(4);
        assert_eq!(
            decode_import_bytes(text.as_bytes(), &EncodingOption::Auto).unwrap(),
            text
        );
        // windows-1252 smart quotes + em dash + é (fixture encoded
        // with encoding_rs's own encoder; the DETECTOR is what is
        // under test). Repeated for signal.
        let text = "\u{201C}caf\u{00E9}\u{201D} \u{2014} ok. ".repeat(16);
        let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(&text);
        assert_eq!(
            decode_import_bytes(&bytes, &EncodingOption::Auto).unwrap(),
            text
        );
        // Shift-JIS Japanese text, repeated for signal.
        let text = "日本語のテキストです。".repeat(8);
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode(&text);
        assert_eq!(
            decode_import_bytes(&bytes, &EncodingOption::Auto).unwrap(),
            text
        );
    }

    #[test]
    fn import_csv_bytes_end_to_end() {
        // UTF-16LE with BOM through the whole pipeline (deterministic:
        // the BOM path, no heuristics), number inference included.
        let data = utf16_fixture("a,b\n1,x\n", [0xFF, 0xFE], true);
        let grid = import_csv_bytes(&data, &CsvOptions::default()).unwrap();
        assert_eq!(grid.column_model().names(), &["a", "b"]);
        assert_eq!(grid.len(), 1);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::Number(1.0)
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("x")
        );
        // Explicit windows-1252 label end-to-end.
        let text = "name,quote\ncaf\u{00E9},\u{201C}hi\u{201D}\n";
        let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(text);
        let options = CsvOptions {
            encoding: EncodingOption::Label("windows-1252".to_string()),
            ..CsvOptions::default()
        };
        let grid = import_csv_bytes(&bytes, &options).unwrap();
        assert_eq!(grid.column_model().names(), &["name", "quote"]);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("café")
        );
        assert_eq!(
            grid.row(0).unwrap().get(1).unwrap().value(),
            &CellValue::string("\u{201C}hi\u{201D}")
        );
        // The encoding option is inert on the pre-decoded &str path:
        // same text, same grid, with or without the option set.
        let plain = import_csv(text, &CsvOptions::default()).unwrap();
        let with_label = import_csv(text, &options).unwrap();
        assert_eq!(plain, with_label);
        assert_eq!(
            plain.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("café")
        );
    }

    #[test]
    fn detect_encoding_reports_bom_encodings() {
        // Deterministic: the BOM decides, no heuristics involved.
        let mut utf8 = vec![0xEF, 0xBB, 0xBF];
        utf8.extend_from_slice(b"a,b");
        assert_eq!(detect_encoding(&utf8), "UTF-8");
        assert_eq!(
            detect_encoding(&utf16_fixture("a,b", [0xFF, 0xFE], true)),
            "UTF-16LE"
        );
        assert_eq!(
            detect_encoding(&utf16_fixture("a,b", [0xFE, 0xFF], false)),
            "UTF-16BE"
        );
    }

    // detect encoding names the encoding auto decode uses
    #[test]
    fn detect_enc_names_enc_auto_decode_uses() {
        // Consistency contract for the UI: the displayed name is a
        // valid encoding_rs label, and decoding with it reproduces
        // exactly what the Auto path decodes. This deliberately does
        // NOT pin the heuristic guess itself (short-input and
        // candidate-scoring limits are documented on
        // EncodingOption::Auto).
        let samples: Vec<Vec<u8>> = vec![
            b"plain ascii,1,2\n".to_vec(),
            "München,Łódź,東京;".repeat(4).into_bytes(),
            {
                let text = "\u{201C}caf\u{00E9}\u{201D} \u{2014} ok. ".repeat(16);
                let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(&text);
                bytes.into_owned()
            },
            {
                let text = "日本語のテキストです。".repeat(8);
                let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode(&text);
                bytes.into_owned()
            },
            Vec::new(), // empty input
        ];
        for data in &samples {
            let name = detect_encoding(data);
            assert!(!name.is_empty(), "empty name for {data:?}");
            let enc = encoding_rs::Encoding::for_label(name.as_bytes())
                .unwrap_or_else(|| panic!("detected name {name:?} is not a valid label"));
            let (via_name, _) = enc.decode_without_bom_handling(data);
            let via_auto = decode_import_bytes(data, &EncodingOption::Auto).unwrap();
            assert_eq!(
                via_name.into_owned(),
                via_auto,
                "detected name {name:?} inconsistent with the Auto decode"
            );
        }
    }

    fn make_px_vals(prefix: &str, count: usize) -> String {
        (0..count)
            .map(|i| format!("\"{prefix}{i}\""))
            .collect::<Vec<_>>()
            .join(",")
    }

    #[test]
    fn pc_axis_expands_stub_and_heading_cube() {
        let px = concat!(
            "STUB=\"region\",\"sector\";\n",
            "HEADING=\"year\",\"metric\";\n",
            "VALUES(\"region\")=\"North\",\"South\";\n",
            "VALUES(\"sector\")=\"Agri\",\"Tech\";\n",
            "VALUES(\"year\")=\"2020\",\"2021\";\n",
            "VALUES(\"metric\")=\"pop\",\"gdp\";\n",
            "DATA=1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16;\n",
        );
        let grid = import_pc_axis(px).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "region".to_string(),
                "sector".to_string(),
                "2020 / pop".to_string(),
                "2020 / gdp".to_string(),
                "2021 / pop".to_string(),
                "2021 / gdp".to_string(),
            ]
        );
        assert_eq!(grid.len(), 4);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("North"));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("Agri"));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::number(1.0));
        assert_eq!(r0.get(5).unwrap().value(), &CellValue::number(4.0));
        let r3 = grid.row(3).unwrap();
        assert_eq!(r3.get(0).unwrap().value(), &CellValue::string("South"));
        assert_eq!(r3.get(1).unwrap().value(), &CellValue::string("Tech"));
        assert_eq!(r3.get(2).unwrap().value(), &CellValue::number(13.0));
        assert_eq!(r3.get(5).unwrap().value(), &CellValue::number(16.0));
    }

    // pc axis falls back to codes handles escapes and dedups headers
    #[test]
    fn pc_axis_falls_back_codes_hnd_escapes() {
        let px = concat!(
            "STUB=\"B\";\n",
            "HEADING=\"metric\";\n",
            "CODES(\"B\")=\"row;\"\"1\"\"\",\"row2\";\n",
            "VALUES(\"metric\")=\"B\",\"B\";\n",
            "DATA=\"42\" 42 \"say \"\"hi\"\";ok\" ..;\n",
        );
        let grid = import_pc_axis(px).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["B".to_string(), "B (2)".to_string(), "B (3)".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("row;\"1\""));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("42"));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::number(42.0));
        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(0).unwrap().value(), &CellValue::string("row2"));
        assert_eq!(
            r1.get(1).unwrap().value(),
            &CellValue::string("say \"hi\";ok")
        );
        assert_eq!(r1.get(2).unwrap().value(), &CellValue::Null);
    }

    // pc axis maps missing tokens and distinguishes finite floats
    #[test]
    fn pc_axis_maps_miss_tokens_distinguishes() {
        let px = format!(
            "STUB=\"k\";\nVALUES(\"k\")={};\nDATA=.. ... . - : \"..\" \"-\" \":\" 0 -3.5 1.25e2 NaN inf abc;\n",
            make_px_vals("u", 14)
        );
        let grid = import_pc_axis(&px).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["k".to_string(), "value".to_string()]
        );
        assert_eq!(grid.len(), 14);
        for i in 0..8 {
            assert_eq!(
                grid.row(i).unwrap().get(1).unwrap().value(),
                &CellValue::Null,
                "row {i} missing token should be null"
            );
        }
        assert_eq!(
            grid.row(8).unwrap().get(1).unwrap().value(),
            &CellValue::number(0.0)
        );
        assert_eq!(
            grid.row(9).unwrap().get(1).unwrap().value(),
            &CellValue::number(-3.5)
        );
        assert_eq!(
            grid.row(10).unwrap().get(1).unwrap().value(),
            &CellValue::number(125.0)
        );
        assert_eq!(
            grid.row(11).unwrap().get(1).unwrap().value(),
            &CellValue::string("NaN")
        );
        assert_eq!(
            grid.row(12).unwrap().get(1).unwrap().value(),
            &CellValue::string("inf")
        );
        assert_eq!(
            grid.row(13).unwrap().get(1).unwrap().value(),
            &CellValue::string("abc")
        );
    }

    // pc axis errors on missing sections mismatch and budgets
    #[test]
    fn pc_axis_errs_miss_sections_mismatch() {
        let err = import_pc_axis("STUB=\"x\"; VALUES(\"x\")=\"a\";").unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("missing DATA=")),
            "unexpected: {err:?}"
        );

        let err = import_pc_axis("DATA=1 2;").unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("missing STUB/HEADING")),
            "unexpected: {err:?}"
        );

        let err = import_pc_axis("STUB=\"x\"; DATA=1;").unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("missing VALUES/CODES")),
            "unexpected: {err:?}"
        );

        let err = import_pc_axis("STUB=\"x\"; VALUES(\"x\")=\"a\",\"b\"; DATA=1;").unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("expected 2 DATA values, got 1")),
            "unexpected: {err:?}"
        );

        let err =
            import_pc_axis("STUB=\"x\"; VALUES(\"x\")=\"a\",\"b\"; DATA=1 2 3;").unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("total cells limit of 2")),
            "unexpected: {err:?}"
        );

        let err = parse_px_data_tokens("1 2 3", 2).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("total cells limit of 2")),
            "unexpected: {err:?}"
        );

        let too_many_cols = format!(
            "HEADING=\"a\",\"b\"; VALUES(\"a\")={}; VALUES(\"b\")={}; DATA=0;",
            make_px_vals("a", 101),
            make_px_vals("b", 100)
        );
        let err = import_pc_axis(&too_many_cols).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("columns limit")),
            "unexpected: {err:?}"
        );

        let too_many_rows = format!(
            "STUB=\"r1\",\"r2\"; VALUES(\"r1\")={}; VALUES(\"r2\")={}; DATA=0;",
            make_px_vals("x", 1001),
            make_px_vals("y", 1000)
        );
        let err = import_pc_axis(&too_many_rows).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("rows limit")),
            "unexpected: {err:?}"
        );

        let too_many_cells = format!(
            "STUB=\"r1\",\"r2\"; HEADING=\"c1\",\"c2\"; VALUES(\"r1\")={}; VALUES(\"r2\")={}; VALUES(\"c1\")={}; VALUES(\"c2\")={}; DATA=0;",
            make_px_vals("r", 500),
            make_px_vals("s", 500),
            make_px_vals("c", 100),
            make_px_vals("d", 50)
        );
        let err = import_pc_axis(&too_many_cells).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("total cells limit")),
            "unexpected: {err:?}"
        );
    }

    // wikitext parses caption headers rows and multiline cells
    #[test]
    fn wikitext_parse_caption_hdrs_rows() {
        let wt = concat!(
            "Intro prose before table.\n",
            "{| class=\"wikitable\"\n",
            "|+ Team Roster\n",
            "! Name !! Role\n",
            "|-\n",
            "| Alice\n",
            "| Engineer\n",
            "line two\n",
            "|-\n",
            "| Bob || Analyst\n",
            "|}\n",
            "Trailing prose.\n",
        );
        let grid = import_wikitext(wt).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["Name".to_string(), "Role".to_string()]
        );
        assert_eq!(grid.len(), 2);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(
            r0.get(1).unwrap().value(),
            &CellValue::string("Engineer\nline two")
        );
        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(0).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(r1.get(1).unwrap().value(), &CellValue::string("Analyst"));
    }

    // wikitext strips attrs and preserves link and template pipes
    #[test]
    fn wikitext_strips_attrs_keep_link_tmpl() {
        let wt = concat!(
            "{|\n",
            "! scope=\"col\" | [[Header|H]] !! {{tpl|a|b}}\n",
            "|-\n",
            "| style=\"color:red\" | [[Paris|City of Light]] || {{cite|web|url=x}}\n",
            "|}\n",
        );
        let grid = import_wikitext(wt).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &["[[Header|H]]".to_string(), "{{tpl|a|b}}".to_string()]
        );
        assert_eq!(grid.len(), 1);
        let r0 = grid.row(0).unwrap();
        assert_eq!(
            r0.get(0).unwrap().value(),
            &CellValue::string("[[Paris|City of Light]]")
        );
        assert_eq!(
            r0.get(1).unwrap().value(),
            &CellValue::string("{{cite|web|url=x}}")
        );

        assert_eq!(
            split_wikitext_inline("[[A||B]] || {{T||U}} || C", "||"),
            vec!["[[A||B]] ", " {{T||U}} ", " C"]
        );
        assert_eq!(
            strip_wikitext_cell_attrs(" class=\"num\" | {{val|1}}"),
            "{{val|1}}"
        );
        assert_eq!(
            strip_wikitext_cell_attrs(" [[Page|Display]]"),
            "[[Page|Display]]"
        );
    }

    // wikitext pads ragged rows dedups headers and nulls empty cells
    #[test]
    fn wikitext_pads_ragged_rows_dedups_hdrs() {
        let wt = concat!(
            "{|\n",
            "! Name !! !! Name\n",
            "|-\n",
            "| Alice || || note || extra\n",
            "|-\n",
            "| Bob\n",
            "|}\n",
        );
        let grid = import_wikitext(wt).unwrap();
        assert_eq!(
            grid.column_model().names(),
            &[
                "Name".to_string(),
                "Column 2".to_string(),
                "Name (2)".to_string(),
                "Column 4".to_string(),
            ]
        );
        assert_eq!(grid.len(), 2);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("Alice"));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::string("note"));
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::string("extra"));
        let r1 = grid.row(1).unwrap();
        assert_eq!(r1.get(0).unwrap().value(), &CellValue::string("Bob"));
        assert_eq!(r1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(2).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(3).unwrap().value(), &CellValue::Null);
    }

    // wikitext errors when no table or column budget exceeded
    #[test]
    fn wikitext_errs_no_table_or_col_budget() {
        let err = import_wikitext("just plain text without a table").unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("no table")),
            "unexpected: {err:?}"
        );

        let err = import_wikitext("{|\n|+ only caption\n|}\n").unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("no table")),
            "unexpected: {err:?}"
        );

        let header = (0..=MAX_COLUMNS)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(" !! ");
        let wt = format!("{{|\n! {header}\n|}}\n");
        let err = import_wikitext(&wt).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("columns limit")),
            "unexpected: {err:?}"
        );
    }

    // ----- .zst / .tar.zst archive importer ------------------------------

    /// Builds a valid RFC 8878 zstd frame containing raw (uncompressed)
    /// blocks so tests stay pure Rust without needing a zstd encoder dep.
    fn zstd_raw_frame(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 16);
        // Magic (0xFD2FB528 LE) + Frame_Header_Descriptor (0x00) +
        // Window_Descriptor (0x50 = 1 MiB window).
        out.extend_from_slice(&[0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x50]);
        let mut pos = 0usize;
        loop {
            let end = (pos + 131_072).min(data.len());
            let chunk = &data[pos..end];
            pos = end;
            let last = u32::from(pos >= data.len());
            let header = ((chunk.len() as u32) << 3) | last;
            let le = header.to_le_bytes();
            out.extend_from_slice(&le[..3]);
            out.extend_from_slice(chunk);
            if last == 1 {
                break;
            }
        }
        out
    }

    /// 22-byte real `zstd -19` frame decompressing to 50,000 `'a'` bytes
    /// (ratio 2,272.7:1 > MAX_ARCHIVE_COMPRESSION_RATIO = 1,000:1).
    const ZSTD_BOMB_50K: [u8; 22] = [
        0x28, 0xb5, 0x2f, 0xfd, 0x04, 0x68, 0x4d, 0x00, 0x00, 0x08, 0x61, 0x01,
        0x00, 0x4c, 0x43, 0x1d, 0x08, 0x01, 0x99, 0x19, 0x9c, 0x62,
    ];

    fn tarzst_fixture(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (path, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_path(*path).expect("entry path");
            header.set_size(content.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append(&header, content.as_bytes()).expect("append entry");
        }
        tar.finish().expect("finish tar");
        let tar_bytes = tar.into_inner().expect("inner vec");
        zstd_raw_frame(&tar_bytes)
    }

    // tarzst imports supported entries and provenance
    #[test]
    fn tarzst_imps_supported_entries_provenance() {
        let data = tarzst_fixture(&[
            ("a.csv", "name,score\nAlice,10\n"),
            ("skip.bin", "ignored binary"),
            ("b.csv", "name,score\nBob,20\n"),
        ]);
        let options = ArchiveOptions {
            add_provenance_column: true,
            ..ArchiveOptions::default()
        };
        let grid = import_archive(&data, ArchiveFormat::TarZst, &options).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.column_model().names(),
            &[
                "name".to_string(),
                "score".to_string(),
                "_source".to_string(),
            ]
        );
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("a.csv")
        );
        assert_eq!(
            grid.row(1).unwrap().get(0).unwrap().value(),
            &CellValue::string("Bob")
        );
        assert_eq!(
            grid.row(1).unwrap().get(2).unwrap().value(),
            &CellValue::string("b.csv")
        );
    }

    // tarzst rejects unsafe paths and entry cap
    #[test]
    fn tarzst_rej_unsafe_paths_and_entry_cap() {
        let bad = zstd_raw_frame(&raw_tar("../evil.csv", b"a\n1\n", None));
        let err = import_archive(&bad, ArchiveFormat::TarZst, &ArchiveOptions::default())
            .unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("unsafe entry path")),
            "unexpected: {err:?}"
        );

        let two = tarzst_fixture(&[("a.csv", "a\n1\n"), ("b.csv", "a\n2\n")]);
        let options = ArchiveOptions {
            max_entries: 1,
            ..ArchiveOptions::default()
        };
        let err = import_archive(&two, ArchiveFormat::TarZst, &options).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("entry count exceeds the limit of 1")),
            "unexpected: {err:?}"
        );
    }

    // tarzst enforces byte budget and compression ratio guard
    #[test]
    fn tarzst_enforces_byte_budget_compression() {
        let data = tarzst_fixture(&[("a.csv", "name,note\nAlice,some payload text\n")]);
        let small_budget = ArchiveOptions {
            max_total_bytes: 64,
            ..ArchiveOptions::default()
        };
        let err = import_archive(&data, ArchiveFormat::TarZst, &small_budget).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("decompressed size exceeds the byte budget of 64")),
            "unexpected: {err:?}"
        );

        let err = import_archive(
            &ZSTD_BOMB_50K,
            ArchiveFormat::TarZst,
            &ArchiveOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("compression ratio exceeds 1000:1")),
            "unexpected: {err:?}"
        );
    }

    // import zst round trips csv and enforces guards
    #[test]
    fn imp_zst_round_trips_csv_enforces_guards() {
        let payload = b"name,age\nAlice,30\nBob,25\n";
        let compressed = zstd_raw_frame(payload);
        let options = ArchiveOptions {
            add_provenance_column: true,
            ..ArchiveOptions::default()
        };
        let grid = import_zst(&compressed, "people.csv", &options).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(0).unwrap().value(),
            &CellValue::string("Alice")
        );
        assert_eq!(
            grid.row(0).unwrap().get(2).unwrap().value(),
            &CellValue::string("people.csv")
        );

        let err = import_zst(&compressed, "people.bin", &ArchiveOptions::default()).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("unsupported entry format")),
            "unexpected: {err:?}"
        );
        let err = import_zst(&compressed, "../people.csv", &ArchiveOptions::default()).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("unsafe entry path")),
            "unexpected: {err:?}"
        );
        let err = import_zst(
            &compressed,
            "people.csv",
            &ArchiveOptions {
                max_entries: 0,
                ..ArchiveOptions::default()
            },
        )
        .unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("entry count exceeds the limit of 0")),
            "unexpected: {err:?}"
        );
        let err = import_zst(b"not a zstd frame", "people.csv", &ArchiveOptions::default())
            .unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("zstd decompression failed")),
            "unexpected: {err:?}"
        );
        let err = import_zst(&ZSTD_BOMB_50K, "bomb.csv", &ArchiveOptions::default()).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("compression ratio exceeds 1000:1")),
            "unexpected: {err:?}"
        );
    }

    // fast csv header and data paths match quoted crlf unicode and numeric edges
    #[test]
    fn csv_fast_hdr_crlf_unicode_nums() {
        let input = "\r\n\nnom,ville,score,date,note\r\n\
            1,M\u{00FC}nchen,12.50,2024-01-15,ok\r\n\
            -0,T\u{014D}ky\u{014D},1e5,2024-02-29,N/A\r\n\
            +42,Paris,,,-0.0";
        let g = import_csv(input, &CsvOptions::default()).unwrap();
        assert_eq!(g.column_model().names(), &["nom", "ville", "score", "date", "note"]);
        assert_eq!(g.len(), 3);
        let r0 = g.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::number(1.0));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("M\u{00FC}nchen"));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::number(12.5));
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::string("2024-01-15"));
        let r1 = g.row(1).unwrap();
        assert_eq!(r1.get(0).unwrap().value(), &CellValue::number(-0.0));
        assert!(r1.get(0).unwrap().value().to_string().starts_with('-') || matches!(r1.get(0).unwrap().value(), CellValue::Number(n) if n.is_sign_negative()));
        assert_eq!(r1.get(2).unwrap().value(), &CellValue::number(1e5));
        assert_eq!(r1.get(4).unwrap().value(), &CellValue::string("N/A"));
        let r2 = g.row(2).unwrap();
        assert_eq!(r2.get(0).unwrap().value(), &CellValue::number(42.0));
        assert_eq!(r2.get(2).unwrap().value(), &CellValue::Null);
        assert!(matches!(r2.get(4).unwrap().value(), CellValue::Number(n) if *n == 0.0 && n.is_sign_negative()));
    }

    // fast csv falls back cleanly on quoted headers quoted rows lone cr and errors
    #[test]
    fn csv_fast_fallback_quote_cr_errs() {
        let qhdr = "\"a,1\",b\n10,hi\n";
        let g = import_csv(qhdr, &CsvOptions::default()).unwrap();
        assert_eq!(g.column_model().names(), &["a,1", "b"]);
        assert_eq!(g.row(0).unwrap().get(0).unwrap().value(), &CellValue::number(10.0));

        let mid = "a,b\n1,plain\n2,\"has,comma\nand nl\"\n3,after\n";
        let g = import_csv(mid, &CsvOptions::default()).unwrap();
        assert_eq!(g.len(), 3);
        assert_eq!(g.row(1).unwrap().get(1).unwrap().value(), &CellValue::string("has,comma\nand nl"));
        assert_eq!(g.row(2).unwrap().get(0).unwrap().value(), &CellValue::number(3.0));

        let lone_cr = "a,b\r1,2\r3,4";
        let g = import_csv(lone_cr, &CsvOptions::default()).unwrap();
        assert_eq!(g.len(), 2);

        assert!(matches!(import_csv("a,,c\n1,2,3\n", &CsvOptions::default()), Err(RefineError::EmptyHeader)));
        assert!(matches!(import_csv("\r\n\n", &CsvOptions::default()), Err(RefineError::EmptyColumnModel)));
        assert!(matches!(import_csv("a,b\n1,2\n3,4,5\n", &CsvOptions::default()), Err(RefineError::RowWidthMismatch { row: 1, expected: 2, actual: 3 })));
    }

    // detect encoding ascii fast path matches auto decode semantics
    #[test]
    fn detect_enc_ascii_fast_path() {
        let sample = b"id,name,score\n1,alice,9.5\n2,bob,8.0\n";
        assert_eq!(detect_encoding(sample), "UTF-8");
        let g = import_csv_bytes(sample, &CsvOptions::default()).unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!(detect_encoding(b""), "UTF-8");
    }

    // streaming grid json parser handles escapes order flags wrappers and dates
    #[test]
    fn proj_grid_fast_esc_flags_wrap() {
        let json = r#"[
            {"a":"line\n1","b":1e3,"c":"2024-02-29T00:00:00Z","flagged":true},
            {"c":"2023-02-29T00:00:00Z","a":"x\"y","starred":true},
            {"a":{"error":"bad"},"b":null,"c":{"v":"ok"}}
        ]"#;
        let g = parse_project_grid_json(json).unwrap();
        assert_eq!(g.column_model().names(), &["a", "b", "c"]);
        assert_eq!(g.len(), 3);
        let r0 = g.row(0).unwrap();
        assert!(r0.flagged());
        assert!(!r0.starred());
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("line\n1"));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::number(1000.0));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::Date("2024-02-29T00:00:00Z".to_string()));
        let r1 = g.row(1).unwrap();
        assert!(r1.starred());
        assert_eq!(r1.get(0).unwrap().value(), &CellValue::string("x\"y"));
        assert_eq!(r1.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(2).unwrap().value(), &CellValue::string("2023-02-29T00:00:00Z"));
        let r2 = g.row(2).unwrap();
        assert_eq!(r2.get(0).unwrap().value(), &CellValue::Error("bad".to_string()));
        assert_eq!(r2.get(2).unwrap().value(), &CellValue::string("ok"));
    }

    // streaming grid json falls back cleanly on escaped or dup row0 keys and errors
    #[test]
    fn proj_grid_fast_fallback_and_errs() {
        let g = parse_project_grid_json(r#"[{"a\nb":1},{"a\nb":2}]"#).unwrap();
        assert_eq!(g.column_model().names(), &["a\nb"]);
        assert_eq!(g.row(1).unwrap().get(0).unwrap().value(), &CellValue::number(2.0));

        let g = parse_project_grid_json(r#"[{"a":1,"a":2}]"#).unwrap();
        assert_eq!(g.row(0).unwrap().get(0).unwrap().value(), &CellValue::number(2.0));

        assert!(parse_project_grid_json(r#"[{"a":1,"flagged":"yes"}]"#).is_err());
        assert!(parse_project_grid_json(r#"[{"a":1}, {"a":2, "z":3}]"#).is_err());
        assert!(parse_project_grid_json(r#"[{"a":1}] trailing"#).is_err());
        assert!(parse_project_grid_json("[{\"a\":\"bad\nraw\"}]").is_err());
    }

    // project archive import takes first entry skips non utf8 and empty hist works
    #[test]
    fn proj_arch_imp_dup_and_empty_hist() {
        let mut tar_buf = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tar_buf);
            let entries: [(&str, &[u8]); 4] = [
                ("bin.dat", b"\xFF\xFE\x00"),
                (PROJECT_ARCHIVE_GRID_JSON, br#"[{"k":"first","n":1}]"#),
                (PROJECT_ARCHIVE_GRID_JSON, br#"[{"k":"second","n":2}]"#),
                (PROJECT_ARCHIVE_HISTORY_JSON, br#"{"past":[],"future":[]}"#),
            ];
            for (name, bytes) in entries {
                let mut hdr = tar::Header::new_gnu();
                hdr.set_size(bytes.len() as u64);
                hdr.set_mode(0o644);
                hdr.set_cksum();
                b.append_data(&mut hdr, name, bytes).unwrap();
            }
            b.finish().unwrap();
        }
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&tar_buf).unwrap();
        let gz = enc.finish().unwrap();
        let (grid, hist) = import_project_archive(&gz).unwrap();
        assert_eq!(grid.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("first"));
        assert!(hist.past().is_empty() && hist.future().is_empty());
    }

    // gzip and zip actual decompressed length enforce compression ratio cap
    #[test]
    fn gzip_and_zip_actual_ratio_rejected() {
        use std::io::Write;
        let payload = vec![b'a'; 4 * 1024 * 1024];

        // Gzip bomb (best deflate ratio ~1028:1 > 1000:1).
        let mut gz_enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        gz_enc.write_all(&payload).unwrap();
        let gz_bomb = gz_enc.finish().unwrap();
        let opts = ArchiveOptions::default();
        for err in [
            import_archive(&gz_bomb, ArchiveFormat::TarGz, &opts).unwrap_err(),
            extract_project_archive_entries(&gz_bomb, MAX_IMPORT_BYTES as u64).unwrap_err(),
            import_project_archive(&gz_bomb).unwrap_err(),
        ] {
            assert!(
                matches!(&err, RefineError::CsvParse(m) if m.contains("compression ratio exceeds 1000:1")),
                "unexpected error: {err:?}"
            );
        }

        // ZIP deflate entry lying about declared uncompressed size (declared=16).
        let mut def_enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        def_enc.write_all(&payload).unwrap();
        let compressed = def_enc.finish().unwrap();
        let name = b"bomb.csv";
        let crc = crc32(&payload);
        let mut zip_bytes = Vec::new();
        let u16le = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_le_bytes());
        let u32le = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
        u32le(&mut zip_bytes, 0x0403_4b50);
        u16le(&mut zip_bytes, 20);
        u16le(&mut zip_bytes, 0);
        u16le(&mut zip_bytes, 8); // DEFLATE
        u16le(&mut zip_bytes, 0);
        u16le(&mut zip_bytes, 0x21);
        u32le(&mut zip_bytes, crc);
        u32le(&mut zip_bytes, compressed.len() as u32);
        u32le(&mut zip_bytes, 16); // lied declared uncompressed size
        u16le(&mut zip_bytes, name.len() as u16);
        u16le(&mut zip_bytes, 0);
        zip_bytes.extend_from_slice(name);
        zip_bytes.extend_from_slice(&compressed);
        let cd_offset = zip_bytes.len() as u32;
        let mut central = Vec::new();
        u32le(&mut central, 0x0201_4b50);
        u16le(&mut central, 20);
        u16le(&mut central, 20);
        u16le(&mut central, 0);
        u16le(&mut central, 8); // DEFLATE
        u16le(&mut central, 0);
        u16le(&mut central, 0x21);
        u32le(&mut central, crc);
        u32le(&mut central, compressed.len() as u32);
        u32le(&mut central, 16); // same lie
        u16le(&mut central, name.len() as u16);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u32le(&mut central, 0);
        u32le(&mut central, 0);
        central.extend_from_slice(name);
        let cd_size = central.len() as u32;
        zip_bytes.extend_from_slice(&central);
        u32le(&mut zip_bytes, 0x0605_4b50);
        u16le(&mut zip_bytes, 0);
        u16le(&mut zip_bytes, 0);
        u16le(&mut zip_bytes, 1);
        u16le(&mut zip_bytes, 1);
        u32le(&mut zip_bytes, cd_size);
        u32le(&mut zip_bytes, cd_offset);
        u16le(&mut zip_bytes, 0);

        // Lied declared size: zip reader rejects stream exceeding header size.
        let err = import_archive(&zip_bytes, ArchiveFormat::Zip, &opts).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("larger than its declared uncompressed size")),
            "unexpected zip error: {err:?}"
        );

        // Honest declared size with ratio > 1000:1 hits ratio guard.
        let payload_len = (payload.len() as u32).to_le_bytes();
        zip_bytes[22..26].copy_from_slice(&payload_len);
        zip_bytes[cd_offset as usize + 24..cd_offset as usize + 28].copy_from_slice(&payload_len);
        let err = import_archive(&zip_bytes, ArchiveFormat::Zip, &opts).unwrap_err();
        assert!(
            matches!(&err, RefineError::CsvParse(m) if m.contains("compression ratio exceeds 1000:1")),
            "unexpected zip ratio error: {err:?}"
        );
    }
}