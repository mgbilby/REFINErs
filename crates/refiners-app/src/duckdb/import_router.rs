//! Import router — the pure planning function implementing the routing
//! arbitration documented in `json_import.rs` / `csv_import.rs`.
//!
//! The module docs of those two files end with the same recommendation:
//! the **engine path wins for large files in the browser** (parse
//! pushdown; the file never materializes in Rust), while the **Rust
//! importer wins wherever parity semantics matter** (explicit header
//! control, `record_path`, flattening, trimming, enforced byte budgets)
//! **and for host-side imports** (DuckDB is unavailable off-browser).
//! [`route_import`] encodes that arbitration as a pure, host-testable
//! function so the import UI can route inputs without
//! duplicating the rules.
//!
//! # Rules (encoded from the documented tables)
//!
//! 1. **Host source → Rust.** DuckDB is unavailable off-browser
//!    ([`DuckDbError::Unavailable`](super::DuckDbError::Unavailable)); the Rust
//!    importer also carries the parity semantics and enforced budgets.
//! 2. **Browser + a format with no engine import path → Rust.** Only
//!    CSV/TSV (`csv_import.rs`) and JSON/NDJSON (`json_import.rs`)
//!    have engine paths; every other format routes to the Rust
//!    importer regardless of size.
//! 3. **Browser + engine-capable format + size ≥
//!    [`ENGINE_IMPORT_MIN_BYTES`] → Engine**; smaller files default to
//!    Rust (the parity path — at small sizes the Rust parse cost is
//!    acceptable and its semantics are the canonical ones).
//!
//! The size threshold is a tunable heuristic constant, not a measured
//! optimum; adjust [`ENGINE_IMPORT_MIN_BYTES`] as benchmarking produces
//! real numbers.
//!
//! # Workflow note
//!
//! An [`ImportPath::Engine`] route implies the file must first be
//! registered in the worker VFS ([`super::register_opfs_file`]) and
//! dropped afterwards ([`super::drop_vfs_file`]); the router only
//! decides *which path*, not the workflow around it.

/// The input file formats the router knows about.
///
/// Only [`ImportFileFormat::Csv`], [`ImportFileFormat::Tsv`],
/// [`ImportFileFormat::Json`] and [`ImportFileFormat::Ndjson`] have
/// engine import paths (`csv_import.rs` / `json_import.rs`); every
/// other variant routes to the Rust importer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFileFormat {
    /// Comma-separated values — engine path: `csv_import.rs`.
    Csv,
    /// Tab-separated values — engine path: `csv_import.rs` with an
    /// explicit tab delimiter.
    Tsv,
    /// JSON (array or auto-detected) — engine path: `json_import.rs`.
    Json,
    /// Newline-delimited JSON — engine path: `json_import.rs` with the
    /// newline-delimited format guard.
    Ndjson,
    /// XML — Rust importer only.
    Xml,
    /// Fixed-width text — Rust importer only.
    FixedWidth,
    /// Excel workbooks — Rust importer only.
    Excel,
    /// SQL dumps — Rust importer only.
    Sql,
    /// MARC bibliographic records — Rust importer only
    /// (`refiners_core::importer::import_marc`, via the marcrs crate).
    /// No engine MARC read function exists on the vendored engine
    /// (CLI-validated: zero `marc` functions in `duckdb_functions()`),
    /// so the Rust path is the only route at 0.1.0; an engine path
    /// could come later if the engine gains one.
    Marc,
    /// Anything else — Rust importer only.
    Other,
}

impl ImportFileFormat {
    /// Whether this format has an engine import path.
    fn has_engine_path(&self) -> bool {
        matches!(
            self,
            ImportFileFormat::Csv
                | ImportFileFormat::Tsv
                | ImportFileFormat::Json
                | ImportFileFormat::Ndjson
        )
    }
}

/// Where the import originates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSourceKind {
    /// A browser file (file picker / OPFS) — the engine path is
    /// available.
    Browser,
    /// A host-side import (CLI, server, tests) — DuckDB is unavailable;
    /// always the Rust importer.
    Host,
}

/// The routed import path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportPath {
    /// Through the DuckDB engine (`csv_import.rs` / `json_import.rs`):
    /// parse pushdown, no Rust-side materialization. Requires the file
    /// to be registered in the worker VFS first.
    Engine,
    /// Through `refiners-core`'s importer: parity semantics, enforced
    /// budgets, available on every target.
    Rust,
}

/// The size threshold above which a browser import of an
/// engine-capable format routes to the engine path.
///
/// A tunable heuristic (8 MiB), not a measured optimum — adjust as
/// Track B benchmarking produces real numbers. Files at or above this
/// size route to [`ImportPath::Engine`] (browser + engine-capable
/// format only); smaller files default to the Rust importer's parity
/// semantics.
pub const ENGINE_IMPORT_MIN_BYTES: u64 = 8 * 1024 * 1024;

/// Row-count threshold matching `state::IMPORT_ROW_BUDGET` (`500_000`).
/// Once `DataBackend::DuckDb` keeps DuckDB-originated tables resident
/// without round-tripping through Rust `Grid`, browser CSV/TSV/JSON/NDJSON
/// imports at or above this row count (and all Parquet files regardless
/// of size) should stay in DuckDB C++ WASM (`GROUP BY`, `ORDER BY ...
/// LIMIT`, `COPY TO`).
#[allow(dead_code)]
pub const ENGINE_IMPORT_MIN_ROWS: usize = 500_000;

/// Candidate byte threshold (2 MiB) for lowering browser routing once
/// the zero-copy `DataBackend::DuckDb` path avoids Rust↔JS↔Worker
/// full-grid serialization. Kept separate from [`ENGINE_IMPORT_MIN_BYTES`]
/// until Track B benchmarks validate switching the default route.
#[allow(dead_code)]
pub const ENGINE_IMPORT_ZERO_COPY_MIN_BYTES: u64 = 2 * 1024 * 1024;

/// Routes an import given its metadata.
///
/// Pure and host-testable; encodes the arbitration documented in
/// `json_import.rs` / `csv_import.rs` (see the module docs for the
/// rules). `size_bytes` is the input file's byte length; `source` is
/// where the import originates.
pub fn route_import(
    format: ImportFileFormat,
    size_bytes: u64,
    source: ImportSourceKind,
) -> ImportPath {
    match source {
        // Rule 1: host-side imports always use the Rust importer.
        ImportSourceKind::Host => ImportPath::Rust,
        ImportSourceKind::Browser => {
            // Rule 2: formats without an engine path always use Rust.
            if !format.has_engine_path() {
                return ImportPath::Rust;
            }
            // Rule 3: large browser files of engine-capable formats go
            // through the engine; smaller ones keep the Rust
            // importer's parity semantics.
            if size_bytes >= ENGINE_IMPORT_MIN_BYTES {
                ImportPath::Engine
            } else {
                ImportPath::Rust
            }
        }
    }
}

/// Returns `true` when an import should stay inside DuckDB C++ WASM
/// without materializing a Rust `Grid` under the zero-copy
/// `DataBackend::DuckDb` policy: browser-sourced engine-capable files
/// whose size meets [`ENGINE_IMPORT_ZERO_COPY_MIN_BYTES`] or whose
/// known row count meets [`ENGINE_IMPORT_MIN_ROWS`].
#[allow(dead_code)]
pub fn prefers_zero_copy_engine(
    format: ImportFileFormat,
    size_bytes: u64,
    known_rows: Option<usize>,
    source: ImportSourceKind,
) -> bool {
    if !matches!(source, ImportSourceKind::Browser) || !format.has_engine_path() {
        return false;
    }
    size_bytes >= ENGINE_IMPORT_ZERO_COPY_MIN_BYTES
        || known_rows.is_some_and(|rows| rows >= ENGINE_IMPORT_MIN_ROWS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_source_always_routes_to_rust() {
        for format in [
            ImportFileFormat::Csv,
            ImportFileFormat::Tsv,
            ImportFileFormat::Json,
            ImportFileFormat::Ndjson,
            ImportFileFormat::Xml,
            ImportFileFormat::Marc,
            ImportFileFormat::Other,
        ] {
            assert_eq!(
                route_import(format, 64 * 1024 * 1024, ImportSourceKind::Host),
                ImportPath::Rust,
                "host + {format:?} must route to Rust"
            );
        }
    }

    // browser formats without engine path route to rust
    #[test]
    fn browser_fmts_wo_engine_path_route_rust() {
        for format in [
            ImportFileFormat::Xml,
            ImportFileFormat::FixedWidth,
            ImportFileFormat::Excel,
            ImportFileFormat::Sql,
            ImportFileFormat::Marc,
            ImportFileFormat::Other,
        ] {
            // Even huge files of unsupported formats stay on Rust.
            assert_eq!(
                route_import(format, 64 * 1024 * 1024, ImportSourceKind::Browser),
                ImportPath::Rust,
                "browser + {format:?} must route to Rust"
            );
        }
    }

    // browser engine capable formats route by size
    #[test]
    fn browser_engine_capable_fmts_route_size() {
        for format in [
            ImportFileFormat::Csv,
            ImportFileFormat::Tsv,
            ImportFileFormat::Json,
            ImportFileFormat::Ndjson,
        ] {
            // Below the threshold: Rust (parity default).
            assert_eq!(
                route_import(format, ENGINE_IMPORT_MIN_BYTES - 1, ImportSourceKind::Browser),
                ImportPath::Rust,
                "browser + {format:?} below threshold must route to Rust"
            );
            assert_eq!(
                route_import(format, 0, ImportSourceKind::Browser),
                ImportPath::Rust
            );
            // At and above the threshold: Engine.
            assert_eq!(
                route_import(format, ENGINE_IMPORT_MIN_BYTES, ImportSourceKind::Browser),
                ImportPath::Engine,
                "browser + {format:?} at threshold must route to Engine"
            );
            assert_eq!(
                route_import(format, 64 * 1024 * 1024, ImportSourceKind::Browser),
                ImportPath::Engine
            );
        }
    }

    #[test]
    fn threshold_is_the_documented_constant() {
        assert_eq!(ENGINE_IMPORT_MIN_BYTES, 8 * 1024 * 1024);
    }
}
