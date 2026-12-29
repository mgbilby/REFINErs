//! Row sampling over DuckDB read paths (upstream issue #705).
//!
//! # Premise classification (verified against OpenRefine master)
//!
//! - Master's import dialog already offers **Skip Data Rows** and
//!   **Limit Data Rows** — contiguous sampling only. `refiners-core`'s
//!   [`CsvOptions`](refiners_core::importer::CsvOptions) has `max_rows`
//!   (≈ Limit Data Rows) but **no skip-data-rows equivalent** — that is
//!   a parity gap in `refiners-core` (not implemented here).
//! - #705 itself requests **additional** methods (every Kth row for
//!   repeatable sub-sampling, random sampling) that master does not
//!   have — a beyond-parity request, implemented here as a documented
//!   extension (this is not the GREL function surface, so the
//!   beyond-parity policy allows it).
//!
//! # Engine syntax (CLI-validated on v1.4.3, the vendored wasm engine;
//! scripts s11a–s11f.sql)
//!
//! - `FROM <src> USING SAMPLE <n> ROWS` / `USING SAMPLE <pct>%` —
//!   reservoir (the default method).
//! - `FROM <src> USING SAMPLE <pct>% (bernoulli)` — bernoulli.
//! - Seeded forms use the **function style** with a trailing clause:
//!   `USING SAMPLE reservoir(<n> ROWS) REPEATABLE(<seed>)`,
//!   `USING SAMPLE reservoir(<pct>%) REPEATABLE(<seed>)`,
//!   `USING SAMPLE bernoulli(<pct>%) REPEATABLE(<seed>)`. The
//!   parenthesized `(repeatable <seed>)` form and a trailing
//!   `REPEATABLE(<seed>)` after a plain size are **parser errors** on
//!   this engine — the generator only emits the validated forms.
//! - `USING SAMPLE` works on table functions (`read_csv(...)`,
//!   `read_parquet(...)`) and on plain tables, and inside
//!   `CREATE OR REPLACE TABLE ... AS SELECT ...`.
//! - **Bernoulli rejects discrete row counts** ("Sample method
//!   Bernoulli cannot be used with a discrete sample count") — the
//!   whitelist therefore makes [`SampleMethod::Bernoulli`] percent-only
//!   and rejects invalid sizes at generation time.
//! - **Every Kth row has no `USING SAMPLE` mode** — it is generated as
//!   a `row_number()` wrap with `* EXCLUDE (rn)` (validated: K=3 over
//!   10 rows yields rows 1,4,7,10).
//! - `read_csv`'s `delim` option accepts the same `'\t'` escape literal
//!   as `COPY ... DELIMITER` (the option parser unescapes it; plain
//!   string literals do not) — reuses
//!   [`CsvDelimiter::as_sql_literal`](super::CsvDelimiter).
//!
//! # Deviations / limits (documented, engine-determined)
//!
//! - Percent sample sizes are computed by the engine with its own
//!   rounding (12.5% of 10 rows yielded 0 rows unseeded, 1 seeded) —
//!   exact counts are not guaranteed for percent methods.
//! - Bernoulli inclusion is independent per row, so counts vary around
//!   the percent even when seeded.
//! - **Grid reconstruction is the integration point**: the executors
//!   return the sampled rows as JSON (or materialize them into a
//!   table); turning those rows into a `refiners-core` `Grid` (column
//!   names, cell typing) is app-side wiring reusing `persistence.rs`'s
//!   DTO parsing.
//!   Note the analytics table schema (`c{i}` text + `c{i}__num`
//!   shadow) does not carry full `CellValue` fidelity (dates, errors,
//!   recon) — sampling a *loaded grid table* is therefore lossy for
//!   those cell kinds; sampling a *file source* (`read_csv` /
//!   `read_parquet`) inherits the engine's own type inference.
//! - File sources must already exist in the worker VFS (via the
//!   glue's `importFileFromOpfs` or app-side registration) before
//!   `read_csv` / `read_parquet` can see them.
//!
//! # Cleaner-alternative note (reported, not implemented)
//!
//! For imports that stay on the pure-Rust path, adding sampling options
//! to `refiners-core`'s importer (`skip_data_rows` for master parity;
//! every-Kth / seeded reservoir for #705) is cleaner — import semantics
//! (number inference, dates, error cells) live there and no JSON
//! round-trip is involved. The DuckDB path implemented here wins when
//! the file already flows through the engine (browser large-file
//! flows): sampling pushes down and the full dataset is never
//! materialized in Rust. Both observations are reported to the main
//! session; no `refiners-core` files were edited.
//!
//! # Whitelist discipline
//!
//! Sources and methods are closed enums ([`SampleSource`],
//! [`SampleMethod`]) — never raw SQL fragments. Paths go through
//! [`super::escape_literal`], table names through `escape_identifier`;
//! NUL bytes and invalid sizes are rejected fail-fast. Host targets:
//! every executor plans and validates (pure, unit-tested), then reports
//! [`DuckDbError::Unavailable`].

use std::fmt;

use refiners_export::sql_exporter::escape_identifier;

use super::{CsvDelimiter, DuckDbError};
#[cfg(target_arch = "wasm32")]
use super::{bindings, validate_query};

/// Why a sampling statement could not be planned.
#[derive(Debug, Clone, PartialEq)]
pub enum SampleError {
    /// A file path is empty.
    EmptyPath,
    /// A file path contains a NUL byte (it ends up inside a SQL
    /// literal).
    NulByteInPath,
    /// A table name is empty.
    EmptyTableName,
    /// A table name contains a NUL byte (it ends up inside a quoted
    /// identifier).
    NulByteInTableName,
    /// A contiguous first-N sample was requested with `rows == 0`.
    InvalidRows,
    /// An every-Kth sample was requested with `k == 0`.
    InvalidStride,
    /// A percent sample size is not finite, not in `(0, 100]`.
    InvalidPercent,
}

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SampleError::EmptyPath => write!(f, "path is empty"),
            SampleError::NulByteInPath => write!(
                f,
                "path contains a NUL byte, which SQL literals cannot represent"
            ),
            SampleError::EmptyTableName => write!(f, "table name is empty"),
            SampleError::NulByteInTableName => write!(
                f,
                "table name contains a NUL byte, which quoted identifiers cannot represent"
            ),
            SampleError::InvalidRows => write!(f, "row sample size must be at least 1"),
            SampleError::InvalidStride => write!(f, "every-Kth stride must be at least 1"),
            SampleError::InvalidPercent => {
                write!(f, "percent sample size must be finite and in (0, 100]")
            }
        }
    }
}

impl std::error::Error for SampleError {}

/// The data source a sample is drawn from.
#[derive(Debug, Clone, PartialEq)]
pub enum SampleSource {
    /// An already-loaded table (e.g. a grid table from
    /// [`super::plan_grid_load`]).
    Table {
        /// The table name.
        name: String,
    },
    /// A CSV/TSV file in the worker VFS, read with `read_csv`.
    ReadCsv {
        /// The VFS path.
        path: String,
        /// Whether the first record is a header row.
        header: bool,
        /// The field delimiter.
        delimiter: CsvDelimiter,
    },
    /// A Parquet file in the worker VFS, read with `read_parquet`.
    ReadParquet {
        /// The VFS path.
        path: String,
    },
}

/// A reservoir sample size: an exact row count or a percent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SampleSize {
    /// An exact number of rows.
    Rows(usize),
    /// A percent of the input, in `(0, 100]` (engine-rounded).
    Percent(f64),
}

/// The sampling method (closed whitelist).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SampleMethod {
    /// The contiguous first N rows — master's "Limit Data Rows"
    /// baseline, generated as a plain `LIMIT`.
    First {
        /// How many rows to take.
        rows: usize,
    },
    /// Every Kth row starting at the first (deterministic, repeatable
    /// by construction) — the #705 stride request, generated as a
    /// `row_number()` wrap because `USING SAMPLE` has no stride mode.
    EveryKth {
        /// The stride.
        k: usize,
    },
    /// Reservoir sampling (uniform, without replacement).
    Reservoir {
        /// The sample size.
        size: SampleSize,
        /// Optional seed for a repeatable sample
        /// (`REPEATABLE(<seed>)`).
        seed: Option<u64>,
    },
    /// Bernoulli sampling (independent per-row inclusion; percent
    /// only — the engine rejects discrete counts for bernoulli).
    Bernoulli {
        /// The inclusion percent, in `(0, 100]`.
        percent: f64,
        /// Optional seed for a repeatable sample.
        seed: Option<u64>,
    },
}

fn validate_path(path: &str) -> Result<(), SampleError> {
    if path.is_empty() {
        return Err(SampleError::EmptyPath);
    }
    if path.contains('\0') {
        return Err(SampleError::NulByteInPath);
    }
    Ok(())
}

fn validate_table_name(name: &str) -> Result<(), SampleError> {
    if name.is_empty() {
        return Err(SampleError::EmptyTableName);
    }
    if name.contains('\0') {
        return Err(SampleError::NulByteInTableName);
    }
    Ok(())
}

fn validate_percent(percent: f64) -> Result<(), SampleError> {
    if !percent.is_finite() || percent <= 0.0 || percent > 100.0 {
        return Err(SampleError::InvalidPercent);
    }
    Ok(())
}

/// The `FROM` item for a source (CLI-validated shapes, s11a/s11e/
/// s11f.sql).
fn source_sql(source: &SampleSource) -> Result<String, SampleError> {
    match source {
        SampleSource::Table { name } => {
            validate_table_name(name)?;
            Ok(escape_identifier(name))
        }
        SampleSource::ReadCsv {
            path,
            header,
            delimiter,
        } => {
            validate_path(path)?;
            Ok(format!(
                "read_csv({}, header={}, delim={})",
                super::escape_literal(path),
                header,
                delimiter.as_sql_literal()
            ))
        }
        SampleSource::ReadParquet { path } => {
            validate_path(path)?;
            Ok(format!("read_parquet({})", super::escape_literal(path)))
        }
    }
}

/// The SELECT statement for a source + method (all shapes
/// CLI-validated on the bundled engine, s11f.sql).
pub fn sample_sql(source: &SampleSource, method: &SampleMethod) -> Result<String, SampleError> {
    let src = source_sql(source)?;
    match method {
        SampleMethod::First { rows } => {
            if *rows == 0 {
                return Err(SampleError::InvalidRows);
            }
            Ok(format!("SELECT * FROM {src} LIMIT {rows}"))
        }
        SampleMethod::EveryKth { k } => {
            if *k == 0 {
                return Err(SampleError::InvalidStride);
            }
            Ok(format!(
                "SELECT * EXCLUDE (rn) FROM (SELECT *, row_number() OVER () AS rn FROM {src}) WHERE rn % {k} = 1"
            ))
        }
        SampleMethod::Reservoir { size, seed } => match (size, seed) {
            (SampleSize::Rows(n), None) => {
                if *n == 0 {
                    return Err(SampleError::InvalidRows);
                }
                Ok(format!("SELECT * FROM {src} USING SAMPLE {n} ROWS"))
            }
            (SampleSize::Rows(n), Some(seed)) => {
                if *n == 0 {
                    return Err(SampleError::InvalidRows);
                }
                Ok(format!(
                    "SELECT * FROM {src} USING SAMPLE reservoir({n} ROWS) REPEATABLE({seed})"
                ))
            }
            (SampleSize::Percent(p), None) => {
                validate_percent(*p)?;
                Ok(format!("SELECT * FROM {src} USING SAMPLE {p}%"))
            }
            (SampleSize::Percent(p), Some(seed)) => {
                validate_percent(*p)?;
                Ok(format!(
                    "SELECT * FROM {src} USING SAMPLE reservoir({p}%) REPEATABLE({seed})"
                ))
            }
        },
        SampleMethod::Bernoulli { percent, seed } => {
            validate_percent(*percent)?;
            match seed {
                None => Ok(format!("SELECT * FROM {src} USING SAMPLE {percent}% (bernoulli)")),
                Some(seed) => Ok(format!(
                    "SELECT * FROM {src} USING SAMPLE bernoulli({percent}%) REPEATABLE({seed})"
                )),
            }
        }
    }
}

/// The `CREATE OR REPLACE TABLE <dest> AS <sample select>` statement
/// materializing a sample into a table (shape CLI-validated, s11e/
/// s11f.sql).
pub fn sample_into_table_sql(
    source: &SampleSource,
    method: &SampleMethod,
    dest: &str,
) -> Result<String, SampleError> {
    validate_table_name(dest)?;
    let select = sample_sql(source, method)?;
    Ok(format!(
        "CREATE OR REPLACE TABLE {} AS {select}",
        escape_identifier(dest)
    ))
}

// ----- wasm32 executors + host stubs -----

/// Runs one generated statement (wasm32).
#[cfg(target_arch = "wasm32")]
async fn run_sql(sql: &str) -> Result<String, DuckDbError> {
    validate_query(sql).map_err(DuckDbError::InvalidSql)?;
    bindings::query(sql).await.map_err(DuckDbError::Failed)
}

/// Host-side validation shared by the stubs.
#[cfg(not(target_arch = "wasm32"))]
fn validate_generated(sql: &str) -> Result<(), DuckDbError> {
    super::validate_query(sql).map_err(DuckDbError::InvalidSql)
}

/// Maps a planning error into the module's error type (same pattern as
/// `parquet.rs` / `csv_export.rs`: no dedicated `DuckDbError` variant).
fn plan_err(err: SampleError) -> DuckDbError {
    DuckDbError::Failed(format!("sample planning failed: {err}"))
}

/// Runs [`sample_sql`] and returns the sampled rows as a JSON array
/// string. Grid reconstruction from the rows is the app-side
/// integration point (see the module docs).
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn sample_json(
    source: &SampleSource,
    method: &SampleMethod,
) -> Result<String, DuckDbError> {
    let sql = sample_sql(source, method).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn sample_json(
    source: &SampleSource,
    method: &SampleMethod,
) -> Result<String, DuckDbError> {
    let sql = sample_sql(source, method).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

/// Runs [`sample_into_table_sql`], materializing the sample into
/// `dest` (replacing any existing table of that name), and returns the
/// raw JSON result (the engine's `Count` row).
///
/// Host targets: plans and validates, then reports
/// [`DuckDbError::Unavailable`] (planning errors surface first).
#[cfg(target_arch = "wasm32")]
pub async fn sample_into_table(
    source: &SampleSource,
    method: &SampleMethod,
    dest: &str,
) -> Result<String, DuckDbError> {
    let sql = sample_into_table_sql(source, method, dest).map_err(plan_err)?;
    run_sql(&sql).await
}

/// Host stub: plans and validates, then reports unavailable.
#[cfg(not(target_arch = "wasm32"))]
pub async fn sample_into_table(
    source: &SampleSource,
    method: &SampleMethod,
    dest: &str,
) -> Result<String, DuckDbError> {
    let sql = sample_into_table_sql(source, method, dest).map_err(plan_err)?;
    validate_generated(&sql)?;
    Err(DuckDbError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn csv_source() -> SampleSource {
        SampleSource::ReadCsv {
            path: "/input.csv".to_string(),
            header: true,
            delimiter: CsvDelimiter::Comma,
        }
    }

    fn parquet_source() -> SampleSource {
        SampleSource::ReadParquet {
            path: "/input.parquet".to_string(),
        }
    }

    fn table_source() -> SampleSource {
        SampleSource::Table {
            name: "grid".to_string(),
        }
    }

    // ----- exact generator shapes (CLI-validated, s11f.sql) -----

    // reservoir rows shapes match cli validated sql
    #[test]
    fn reservoir_rows_shapes_match_cli() {
        assert_eq!(
            sample_sql(
                &csv_source(),
                &SampleMethod::Reservoir {
                    size: SampleSize::Rows(4),
                    seed: None,
                }
            )
            .unwrap(),
            "SELECT * FROM read_csv('/input.csv', header=true, delim=',') USING SAMPLE 4 ROWS"
        );
        assert_eq!(
            sample_sql(
                &table_source(),
                &SampleMethod::Reservoir {
                    size: SampleSize::Rows(3),
                    seed: Some(42),
                }
            )
            .unwrap(),
            "SELECT * FROM \"grid\" USING SAMPLE reservoir(3 ROWS) REPEATABLE(42)"
        );
    }

    // reservoir percent shapes match cli validated sql
    #[test]
    fn reservoir_percent_shapes_match_cli() {
        assert_eq!(
            sample_sql(
                &table_source(),
                &SampleMethod::Reservoir {
                    size: SampleSize::Percent(12.5),
                    seed: None,
                }
            )
            .unwrap(),
            "SELECT * FROM \"grid\" USING SAMPLE 12.5%"
        );
        assert_eq!(
            sample_sql(
                &table_source(),
                &SampleMethod::Reservoir {
                    size: SampleSize::Percent(30.0),
                    seed: Some(7),
                }
            )
            .unwrap(),
            "SELECT * FROM \"grid\" USING SAMPLE reservoir(30%) REPEATABLE(7)"
        );
    }

    #[test]
    fn bernoulli_shapes_match_cli_validated_sql() {
        assert_eq!(
            sample_sql(
                &parquet_source(),
                &SampleMethod::Bernoulli {
                    percent: 50.0,
                    seed: None,
                }
            )
            .unwrap(),
            "SELECT * FROM read_parquet('/input.parquet') USING SAMPLE 50% (bernoulli)"
        );
        assert_eq!(
            sample_sql(
                &parquet_source(),
                &SampleMethod::Bernoulli {
                    percent: 50.0,
                    seed: Some(7),
                }
            )
            .unwrap(),
            "SELECT * FROM read_parquet('/input.parquet') USING SAMPLE bernoulli(50%) REPEATABLE(7)"
        );
    }

    // every kth and first shapes match cli validated sql
    #[test]
    fn every_kth_first_shapes_match_cli() {
        assert_eq!(
            sample_sql(&parquet_source(), &SampleMethod::EveryKth { k: 3 }).unwrap(),
            "SELECT * EXCLUDE (rn) FROM (SELECT *, row_number() OVER () AS rn FROM \
             read_parquet('/input.parquet')) WHERE rn % 3 = 1"
        );
        assert_eq!(
            sample_sql(&table_source(), &SampleMethod::First { rows: 3 }).unwrap(),
            "SELECT * FROM \"grid\" LIMIT 3"
        );
    }

    // read csv tab delimiter uses the escape literal
    #[test]
    fn read_csv_tab_delim_uses_the_esc_literal() {
        let source = SampleSource::ReadCsv {
            path: "/input.tsv".to_string(),
            header: true,
            delimiter: CsvDelimiter::Tab,
        };
        let sql = sample_sql(
            &source,
            &SampleMethod::Reservoir {
                size: SampleSize::Rows(3),
                seed: Some(42),
            },
        )
        .unwrap();
        // The two-character escape \t (NOT a raw tab) — the read_csv
        // option parser unescapes it (CLI-validated, s11e.sql).
        assert!(sql.contains("delim='\\t'"));
        assert!(!sql.contains("delim='\t'"));
        assert!(sql.ends_with("USING SAMPLE reservoir(3 ROWS) REPEATABLE(42)"));
    }

    // into table shape matches cli validated sql
    #[test]
    fn into_table_shape_match_cli_validated_sql() {
        assert_eq!(
            sample_into_table_sql(
                &table_source(),
                &SampleMethod::Reservoir {
                    size: SampleSize::Percent(30.0),
                    seed: Some(7),
                },
                "sampled",
            )
            .unwrap(),
            "CREATE OR REPLACE TABLE \"sampled\" AS SELECT * FROM \"grid\" USING SAMPLE reservoir(30%) REPEATABLE(7)"
        );
    }

    // escaping applies to paths and table names
    #[test]
    fn esc_applies_to_paths_and_table_names() {
        let source = SampleSource::ReadCsv {
            path: "/O'Brien.csv".to_string(),
            header: false,
            delimiter: CsvDelimiter::Comma,
        };
        let sql = sample_sql(&source, &SampleMethod::First { rows: 10 }).unwrap();
        assert!(sql.contains("read_csv('/O''Brien.csv', header=false, delim=',')"));
        let named = SampleSource::Table {
            name: "my table".to_string(),
        };
        let sql = sample_sql(&named, &SampleMethod::First { rows: 1 }).unwrap();
        assert!(sql.contains("FROM \"my table\" LIMIT 1"));
    }

    // ----- validation -----

    #[test]
    fn invalid_inputs_are_rejected_fail_fast() {
        let bad_path = SampleSource::ReadParquet {
            path: String::new(),
        };
        assert_eq!(
            sample_sql(&bad_path, &SampleMethod::First { rows: 1 }),
            Err(SampleError::EmptyPath)
        );
        let nul_path = SampleSource::ReadParquet {
            path: "/a\0b".to_string(),
        };
        assert_eq!(
            sample_sql(&nul_path, &SampleMethod::First { rows: 1 }),
            Err(SampleError::NulByteInPath)
        );
        let bad_table = SampleSource::Table {
            name: String::new(),
        };
        assert_eq!(
            sample_sql(&bad_table, &SampleMethod::First { rows: 1 }),
            Err(SampleError::EmptyTableName)
        );
        let nul_table = SampleSource::Table {
            name: "a\0b".to_string(),
        };
        assert_eq!(
            sample_sql(&nul_table, &SampleMethod::First { rows: 1 }),
            Err(SampleError::NulByteInTableName)
        );
        assert_eq!(
            sample_sql(&table_source(), &SampleMethod::First { rows: 0 }),
            Err(SampleError::InvalidRows)
        );
        assert_eq!(
            sample_sql(&table_source(), &SampleMethod::EveryKth { k: 0 }),
            Err(SampleError::InvalidStride)
        );
        assert_eq!(
            sample_sql(
                &table_source(),
                &SampleMethod::Reservoir {
                    size: SampleSize::Rows(0),
                    seed: None,
                }
            ),
            Err(SampleError::InvalidRows)
        );
        for bad in [0.0, -1.0, 100.5, f64::NAN, f64::INFINITY] {
            assert_eq!(
                sample_sql(
                    &table_source(),
                    &SampleMethod::Reservoir {
                        size: SampleSize::Percent(bad),
                        seed: None,
                    }
                ),
                Err(SampleError::InvalidPercent)
            );
            assert_eq!(
                sample_sql(
                    &table_source(),
                    &SampleMethod::Bernoulli {
                        percent: bad,
                        seed: None,
                    }
                ),
                Err(SampleError::InvalidPercent)
            );
        }
        // The destination table is validated too.
        assert_eq!(
            sample_into_table_sql(&table_source(), &SampleMethod::First { rows: 1 }, ""),
            Err(SampleError::EmptyTableName)
        );
        assert_eq!(
            sample_into_table_sql(&table_source(), &SampleMethod::First { rows: 1 }, "a\0b"),
            Err(SampleError::NulByteInTableName)
        );
    }

    // ----- host stubs -----

    #[cfg(not(target_arch = "wasm32"))]
    // host stubs validate then report unavailable
    #[test]
    fn host_stubs_vld_then_report_unavailable() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // Bound locals: the futures borrow their arguments, so the
        // sources and methods must outlive the pinned futures (a
        // temporary `&source()` would be E0716).
        let csv = csv_source();
        let reservoir = SampleMethod::Reservoir {
            size: SampleSize::Rows(100),
            seed: Some(1),
        };
        let parquet = parquet_source();
        let every_kth = SampleMethod::EveryKth { k: 10 };
        let table = table_source();
        let bad_percent = SampleMethod::Bernoulli {
            percent: 0.0,
            seed: None,
        };

        // Valid requests report unavailable.
        let mut f = std::pin::pin!(sample_json(&csv, &reservoir));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut f = std::pin::pin!(sample_into_table(&parquet, &every_kth, "sampled"));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // Planning errors surface before the unavailable stub.
        let mut f = std::pin::pin!(sample_json(&table, &bad_percent));
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Failed(message))) => {
                assert!(message.contains("sample planning failed"));
                assert!(message.contains("percent sample size"));
            }
            other => panic!("expected planning Failed error, got {other:?}"),
        }
    }
}
