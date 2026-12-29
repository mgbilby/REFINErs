//! Unified proof orchestration.
//!
//! [`run_all_proofs`] is a single call that proves the entire DuckDB
//! pushdown pipeline against `refiners-core` on a given grid: it plans and
//! loads the grid ([`super::plan_grid_load`] → [`super::load_grid`]), then
//! runs every proof function from `compare.rs` and `extended_compare.rs`,
//! recording each outcome individually in a [`ProofReport`]. A failure in
//! one step never stops the remaining proofs — each step's result is
//! recorded independently, and all error messages are collected in
//! [`ProofReport::errors`].
//!
//! # What runs, on which columns
//!
//! - Load: `plan_grid_load` (fail-fast planning, e.g. NUL bytes) then
//!   `load_grid` (which re-plans internally — pure and idempotent).
//! - Single-column proofs run on **column 0**: text facet
//!   ([`super::compare::prove_text_facet`]), numeric facet
//!   ([`super::compare::prove_numeric_facet`]) with
//!   `refiners_core::facet::DEFAULT_BUCKET_COUNT` buckets, column
//!   aggregation, distinct counts (all columns), log-scale buckets
//!   (same bucket count), inverted facet, by-name facet, percentile
//!   contours, text length statistics, and null counts (all columns).
//! - Scatterplot and correlation: columns **0 and 1** when the grid
//!   has at least two columns, otherwise column 0 for both axes (still
//!   exercises the full paths), the scatterplot capped at
//!   [`PROOF_SCATTER_MAX_POINTS`] points.
//! - Write-back round-trips (run last): mass-edit and add-column
//!   proofs that run the module-generated write-back query, apply the
//!   built operation to a **clone** of the grid, verify it against the
//!   pure-Rust reference, then undo and verify the original is
//!   restored ([`super::writeback::prove_writeback_mass_edit`],
//!   [`super::writeback::prove_writeback_add_column`]). They never
//!   mutate the caller's grid or the loaded table. Empty grids pass
//!   the mass-edit proof vacuously. Both are subject to
//!   [`super::writeback::MAX_WRITEBACK_CHANGES`]: grids larger than
//!   the cap record a failure at these steps (v1 limitation).
//!
//! Callers needing different columns, bucket counts, or caps use the
//! individual `prove_*` functions directly.
//!
//! # Target behavior
//!
//! `run_all_proofs` is deliberately **not** cfg-split: `load_grid` and
//! every `prove_*` already have identical signatures on all targets,
//! with host stubs that run the pure-Rust reference and then report
//! [`DuckDbError::Unavailable`]. The host behavior therefore emerges
//! from the stubbed dependencies — on host targets the report comes
//! back with every flag `false` and one "unavailable" error per step
//! (plus a planning error first if the grid itself is unloadable, e.g.
//! NUL bytes) — instead of duplicating the orchestration in a cfg'd
//! body that could drift from the wasm32 one. An empty grid proves
//! cleanly on wasm32: every reference and every SQL result handles the
//! empty case (validated patterns from slices 2–3).
//!
//! # Wiring
//!
//! Done in `mod.rs`: `mod proof;` plus the `pub use proof::{…}`
//! re-export. No other existing file changes; no new dependencies.

use std::fmt;

use refiners_core::Grid;

use super::compare::PushdownError;
#[cfg(target_arch = "wasm32")]
use super::DuckDbError;

/// Scatterplot point cap used by [`run_all_proofs`].
pub const PROOF_SCATTER_MAX_POINTS: usize = 10_000;

/// The individual proof steps recorded in a [`ProofReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofStep {
    /// Grid planning + load into DuckDB.
    Load,
    /// Text facet (count-descending) vs `refiners_core::text_facet`.
    TextFacet,
    /// Numeric facet (linear buckets) vs `refiners_core::numeric_facet_with_buckets`.
    NumericFacet,
    /// Column aggregations vs [`super::extended::reference_column_agg`].
    ColumnAgg,
    /// Per-column distinct counts vs [`super::extended::reference_distinct_counts`].
    DistinctCounts,
    /// Scatterplot pairs vs [`super::extended::reference_scatter`].
    Scatter,
    /// Log-scale buckets vs [`super::extended::reference_log_buckets`].
    LogBuckets,
    /// Inverted text facet vs [`super::extended::reference_text_facet_inverted`].
    InvertedFacet,
    /// By-name text facet vs [`super::extended::reference_text_facet_by_name`].
    ByNameFacet,
    /// Cross-column correlation vs [`super::extended::reference_correlation`].
    Correlation,
    /// Percentile contours vs [`super::extended::reference_percentiles`].
    Percentiles,
    /// Text length statistics vs [`super::extended::reference_text_length_stats`].
    TextLengthStats,
    /// Per-column null counts vs [`super::extended::reference_null_counts`].
    NullCounts,
    /// Mass-edit write-back round-trip (apply → verify against the
    /// pure-Rust reference → undo → verify original).
    WritebackMassEdit,
    /// Add-column write-back round-trip (same structure, `RowNumber`
    /// shape).
    WritebackAddColumn,
}

impl fmt::Display for ProofStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            ProofStep::Load => "load",
            ProofStep::TextFacet => "text_facet",
            ProofStep::NumericFacet => "numeric_facet",
            ProofStep::ColumnAgg => "column_agg",
            ProofStep::DistinctCounts => "distinct_counts",
            ProofStep::Scatter => "scatter",
            ProofStep::LogBuckets => "log_buckets",
            ProofStep::InvertedFacet => "inverted_facet",
            ProofStep::ByNameFacet => "by_name_facet",
            ProofStep::Correlation => "correlation",
            ProofStep::Percentiles => "percentiles",
            ProofStep::TextLengthStats => "text_length_stats",
            ProofStep::NullCounts => "null_counts",
            ProofStep::WritebackMassEdit => "writeback_mass_edit",
            ProofStep::WritebackAddColumn => "writeback_add_column",
        };
        f.write_str(name)
    }
}

/// The outcome of [`run_all_proofs`]: one flag per proof step plus the
/// collected error messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofReport {
    /// Rows of the proven grid.
    pub grid_rows: usize,
    /// Columns of the proven grid.
    pub grid_cols: usize,
    /// Planning + load succeeded.
    pub load_ok: bool,
    /// Text facet pushdown matched `refiners-core`.
    pub text_facet_ok: bool,
    /// Numeric facet pushdown matched `refiners-core`.
    pub numeric_facet_ok: bool,
    /// Column aggregations matched the reference.
    pub column_agg_ok: bool,
    /// Distinct counts matched the reference.
    pub distinct_counts_ok: bool,
    /// Scatterplot (with sampling cap) matched the reference.
    pub scatter_ok: bool,
    /// Log-scale buckets matched the reference.
    pub log_buckets_ok: bool,
    /// Inverted text facet matched the reference.
    pub inverted_facet_ok: bool,
    /// By-name text facet matched the reference.
    pub by_name_facet_ok: bool,
    /// Cross-column correlation matched the reference.
    pub correlation_ok: bool,
    /// Percentile contours matched the reference.
    pub percentiles_ok: bool,
    /// Text length statistics matched the reference.
    pub text_length_stats_ok: bool,
    /// Per-column null counts matched the reference.
    pub null_counts_ok: bool,
    /// Mass-edit write-back round-trip passed.
    pub writeback_mass_edit_ok: bool,
    /// Add-column write-back round-trip passed.
    pub writeback_add_column_ok: bool,
    /// One `"<step>: <message>"` line per failed step, in run order.
    pub errors: Vec<String>,
}

impl ProofReport {
    /// A report for a grid of the given shape, with every step not yet
    /// run (all flags `false`, no errors).
    pub fn new(grid_rows: usize, grid_cols: usize) -> Self {
        Self {
            grid_rows,
            grid_cols,
            load_ok: false,
            text_facet_ok: false,
            numeric_facet_ok: false,
            column_agg_ok: false,
            distinct_counts_ok: false,
            scatter_ok: false,
            log_buckets_ok: false,
            inverted_facet_ok: false,
            by_name_facet_ok: false,
            correlation_ok: false,
            percentiles_ok: false,
            text_length_stats_ok: false,
            null_counts_ok: false,
            writeback_mass_edit_ok: false,
            writeback_add_column_ok: false,
            errors: Vec::new(),
        }
    }

    /// Records one step's outcome: `Ok` sets the step's flag; `Err`
    /// clears it and appends a `"<step>: <message>"` line to `errors`.
    ///
    /// Errors are append-only — a later `Ok` for the same step sets the
    /// flag but does not remove earlier messages. [`run_all_proofs`]
    /// records each step exactly once, so this only matters for direct
    /// use of the aggregation logic.
    pub fn record(&mut self, step: ProofStep, result: Result<(), PushdownError>) {
        match result {
            Ok(()) => self.set_flag(step, true),
            Err(err) => {
                self.set_flag(step, false);
                let mut msg = String::with_capacity(80);
                let _ = fmt::Write::write_fmt(&mut msg, format_args!("{step}: {err}"));
                self.errors.push(msg);
            }
        }
    }

    fn set_flag(&mut self, step: ProofStep, value: bool) {
        match step {
            ProofStep::Load => self.load_ok = value,
            ProofStep::TextFacet => self.text_facet_ok = value,
            ProofStep::NumericFacet => self.numeric_facet_ok = value,
            ProofStep::ColumnAgg => self.column_agg_ok = value,
            ProofStep::DistinctCounts => self.distinct_counts_ok = value,
            ProofStep::Scatter => self.scatter_ok = value,
            ProofStep::LogBuckets => self.log_buckets_ok = value,
            ProofStep::InvertedFacet => self.inverted_facet_ok = value,
            ProofStep::ByNameFacet => self.by_name_facet_ok = value,
            ProofStep::Correlation => self.correlation_ok = value,
            ProofStep::Percentiles => self.percentiles_ok = value,
            ProofStep::TextLengthStats => self.text_length_stats_ok = value,
            ProofStep::NullCounts => self.null_counts_ok = value,
            ProofStep::WritebackMassEdit => self.writeback_mass_edit_ok = value,
            ProofStep::WritebackAddColumn => self.writeback_add_column_ok = value,
        }
    }

    /// True when every step passed and no errors were ever recorded.
    pub fn all_ok(&self) -> bool {
        self.load_ok
            && self.text_facet_ok
            && self.numeric_facet_ok
            && self.column_agg_ok
            && self.distinct_counts_ok
            && self.scatter_ok
            && self.log_buckets_ok
            && self.inverted_facet_ok
            && self.by_name_facet_ok
            && self.correlation_ok
            && self.percentiles_ok
            && self.text_length_stats_ok
            && self.null_counts_ok
            && self.writeback_mass_edit_ok
            && self.writeback_add_column_ok
            && self.errors.is_empty()
    }
}

/// Maps a write-back planning/parsing error into [`PushdownError`] using
/// the same message prefix as `writeback::plan_err`.
#[cfg(target_arch = "wasm32")]
fn writeback_err(err: super::writeback::WritebackError) -> PushdownError {
    let mut msg = String::with_capacity(64);
    let _ = fmt::Write::write_fmt(&mut msg, format_args!("write-back planning failed: {err}"));
    PushdownError::DuckDb(DuckDbError::Failed(msg))
}

/// Runs the apply → compare → undo → compare round-trip against a clone
/// of `grid` without touching the loaded DuckDB table.
#[cfg(target_arch = "wasm32")]
fn verify_writeback_roundtrip(
    grid: &Grid,
    op: refiners_core::Operation,
    expected: Grid,
    applied_mismatch: &'static str,
    undo_mismatch: &'static str,
) -> Result<(), PushdownError> {
    let mut clone = grid.clone();
    let mut history = refiners_core::History::new();
    history.execute(op, &mut clone)?;
    if clone != expected {
        return Err(PushdownError::ProofMismatch(applied_mismatch.to_string()));
    }
    if !history.undo(&mut clone) || clone != *grid {
        return Err(PushdownError::ProofMismatch(undo_mismatch.to_string()));
    }
    Ok(())
}

/// Runs the mass-edit write-back proof against a table already loaded in
/// this proof run (no redundant reload; `mass_edit_sql` is read-only).
#[cfg(target_arch = "wasm32")]
async fn prove_writeback_mass_edit_loaded(grid: &Grid, table: &str) -> Result<(), PushdownError> {
    let Some(shape) = super::writeback::pick_mass_edit_proof_shape(grid) else {
        return Ok(());
    };
    let (col, from, to) = match &shape {
        super::writeback::WritebackShape::ReplaceLiteral { col, from, to } => {
            (*col, from.as_deref(), to.as_str())
        }
        super::writeback::WritebackShape::TextTransform { .. } => {
            return Err(PushdownError::ProofMismatch(
                "unexpected transform shape in mass-edit proof".to_string(),
            ));
        }
    };
    let sql = super::writeback::mass_edit_sql(table, &shape).map_err(writeback_err)?;
    let json = super::query(&sql).await?;
    let op = super::writeback::plan_column_writeback(grid, col, &json).map_err(writeback_err)?;
    let expected = super::writeback::expected_mass_edit_grid(grid, col, from, to)?;
    verify_writeback_roundtrip(
        grid,
        op,
        expected,
        "mass-edit write-back: applied grid differs from the pure-Rust reference",
        "mass-edit write-back: undo did not restore the original grid",
    )
}

/// Runs the add-column write-back proof against a table already loaded in
/// this proof run (no redundant reload; `add_column_sql` is read-only).
#[cfg(target_arch = "wasm32")]
async fn prove_writeback_add_column_loaded(grid: &Grid, table: &str) -> Result<(), PushdownError> {
    let name = super::writeback::proof_add_column_name(grid);
    let index = grid.column_model().len();
    let sql = super::writeback::add_column_sql(table, &super::writeback::AddColumnShape::RowNumber)
        .map_err(writeback_err)?;
    let json = super::query(&sql).await?;
    let op = super::writeback::plan_add_column_writeback(grid, index, &name, &json)
        .map_err(writeback_err)?;
    let expected = super::writeback::expected_add_column_grid(grid, index, &name)?;
    verify_writeback_roundtrip(
        grid,
        op,
        expected,
        "add-column write-back: applied grid differs from the pure-Rust reference",
        "add-column write-back: undo did not restore the original grid",
    )
}

/// Runs the entire pushdown proof pipeline on `grid` and returns the
/// per-step report. Failures never stop subsequent proofs.
///
/// Works on all targets: on wasm32 every step runs against the real
/// DuckDB engine using a single batched grid load; on host targets
/// `load_grid_batched` and the `prove_*` functions are the unavailable
/// stubs (which still run the pure-Rust references), so the report comes
/// back with all flags `false` and one "unavailable" error per step —
/// plus a planning error first if the grid itself is unloadable.
pub async fn run_all_proofs(grid: &Grid, table: &str) -> ProofReport {
    let mut report = ProofReport::new(grid.len(), grid.column_model().len());

    // Load once using batched INSERT streaming (validates fail-fast on
    // NUL bytes and empty table names without a redundant plan pass).
    let load_result: Result<(), PushdownError> = super::load_grid_batched(grid, table)
        .await
        .map(|_| ())
        .map_err(PushdownError::DuckDb);
    report.record(ProofStep::Load, load_result);
    if !report.load_ok {
        // Reserve for the remaining 14 steps only on the failure path so
        // passing runs keep zero error-vec allocation.
        report.errors.reserve(14);
    }

    // Single-column proofs run on column 0; the scatterplot uses columns
    // 0 and 1 when available, else column 0 for both axes.
    let column = 0;
    let (scatter_x, scatter_y) = if grid.column_model().len() >= 2 {
        (0, 1)
    } else {
        (0, 0)
    };
    let bucket_count = refiners_core::facet::DEFAULT_BUCKET_COUNT;

    // Each proof is recorded independently: a failure never stops the
    // remaining proofs. All 12 read-only proofs reuse the single load.
    report.record(
        ProofStep::TextFacet,
        super::compare::prove_text_facet(grid, table, column).await,
    );
    report.record(
        ProofStep::NumericFacet,
        super::compare::prove_numeric_facet(grid, table, column, bucket_count).await,
    );
    report.record(
        ProofStep::ColumnAgg,
        super::extended_compare::prove_column_agg(grid, table, column).await,
    );
    report.record(
        ProofStep::DistinctCounts,
        super::extended_compare::prove_distinct_counts(grid, table).await,
    );
    report.record(
        ProofStep::Scatter,
        super::extended_compare::prove_scatter(
            grid,
            table,
            scatter_x,
            scatter_y,
            PROOF_SCATTER_MAX_POINTS,
        )
        .await,
    );
    report.record(
        ProofStep::LogBuckets,
        super::extended_compare::prove_log_buckets(grid, table, column, bucket_count).await,
    );
    report.record(
        ProofStep::InvertedFacet,
        super::extended_compare::prove_text_facet_inverted(grid, table, column).await,
    );
    report.record(
        ProofStep::ByNameFacet,
        super::extended_compare::prove_text_facet_by_name(grid, table, column).await,
    );
    report.record(
        ProofStep::Correlation,
        super::extended_compare::prove_correlation(grid, table, scatter_x, scatter_y).await,
    );
    report.record(
        ProofStep::Percentiles,
        super::extended_compare::prove_percentiles(grid, table, column).await,
    );
    report.record(
        ProofStep::TextLengthStats,
        super::extended_compare::prove_text_length_stats(grid, table, column).await,
    );
    report.record(
        ProofStep::NullCounts,
        super::extended_compare::prove_null_counts(grid, table).await,
    );
    // Write-back round-trip proofs run last: their SQL queries are
    // read-only SELECTs and only mutate a Rust clone of `grid`, so when
    // the initial load succeeded we reuse the loaded table instead of
    // reloading the grid twice more.
    #[cfg(target_arch = "wasm32")]
    let mass_edit_result = if report.load_ok {
        prove_writeback_mass_edit_loaded(grid, table).await
    } else {
        super::writeback::prove_writeback_mass_edit(grid, table).await
    };
    #[cfg(not(target_arch = "wasm32"))]
    let mass_edit_result = super::writeback::prove_writeback_mass_edit(grid, table).await;
    report.record(ProofStep::WritebackMassEdit, mass_edit_result);

    #[cfg(target_arch = "wasm32")]
    let add_column_result = if report.load_ok {
        prove_writeback_add_column_loaded(grid, table).await
    } else {
        super::writeback::prove_writeback_add_column(grid, table).await
    };
    #[cfg(not(target_arch = "wasm32"))]
    let add_column_result = super::writeback::prove_writeback_add_column(grid, table).await;
    report.record(ProofStep::WritebackAddColumn, add_column_result);

    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duckdb::DuckDbError;
    #[cfg(not(target_arch = "wasm32"))]
    use refiners_core::{CellValue, ColumnModel, Row};

    #[cfg(not(target_arch = "wasm32"))]
    fn grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, rows).unwrap()
    }

    fn err_result(message: &str) -> Result<(), PushdownError> {
        Err(PushdownError::DuckDb(DuckDbError::Failed(message.to_string())))
    }

    #[test]
    fn new_report_is_all_false_with_no_errors() {
        let report = ProofReport::new(5, 3);
        assert_eq!(report.grid_rows, 5);
        assert_eq!(report.grid_cols, 3);
        assert!(!report.load_ok);
        assert!(!report.text_facet_ok);
        assert!(!report.numeric_facet_ok);
        assert!(!report.column_agg_ok);
        assert!(!report.distinct_counts_ok);
        assert!(!report.scatter_ok);
        assert!(!report.log_buckets_ok);
        assert!(!report.inverted_facet_ok);
        assert!(!report.by_name_facet_ok);
        assert!(!report.correlation_ok);
        assert!(!report.percentiles_ok);
        assert!(!report.text_length_stats_ok);
        assert!(!report.null_counts_ok);
        assert!(!report.writeback_mass_edit_ok);
        assert!(!report.writeback_add_column_ok);
        assert!(report.errors.is_empty());
        assert!(!report.all_ok());
    }

    #[test]
    fn record_ok_sets_the_flag_without_errors() {
        let mut report = ProofReport::new(1, 1);
        report.record(ProofStep::Load, Ok(()));
        assert!(report.load_ok);
        assert!(report.errors.is_empty());
        // Other flags untouched.
        assert!(!report.text_facet_ok);
        assert!(!report.all_ok());
    }

    // record err clears the flag and appends a labeled message
    #[test]
    fn rec_err_clears_flag_appends_labeled_msg() {
        let mut report = ProofReport::new(1, 1);
        report.record(ProofStep::Load, Ok(()));
        report.record(ProofStep::TextFacet, err_result("boom"));
        assert!(report.load_ok); // earlier success untouched
        assert!(!report.text_facet_ok);
        assert_eq!(report.errors.len(), 1);
        // PushdownError::DuckDb displays "DuckDB pushdown failed: …" and
        // DuckDbError::Failed displays "DuckDB-WASM failure: …".
        assert_eq!(
            report.errors[0],
            "text_facet: DuckDB pushdown failed: DuckDB-WASM failure: boom"
        );
    }

    #[test]
    fn record_is_append_only_for_errors() {
        let mut report = ProofReport::new(1, 1);
        report.record(ProofStep::Scatter, err_result("first"));
        report.record(ProofStep::Scatter, Ok(()));
        // The later Ok sets the flag but does not erase the earlier error.
        assert!(report.scatter_ok);
        assert_eq!(report.errors.len(), 1);
        assert!(!report.all_ok());
    }

    // errors accumulate in run order across steps
    #[test]
    fn errs_accumulate_run_order_across_steps() {
        let mut report = ProofReport::new(1, 1);
        report.record(ProofStep::Load, err_result("load failed"));
        report.record(ProofStep::TextFacet, Ok(()));
        report.record(ProofStep::NumericFacet, err_result("numeric failed"));
        assert_eq!(report.errors.len(), 2);
        assert!(report.errors[0].starts_with("load: "));
        assert!(report.errors[1].starts_with("numeric_facet: "));
        assert!(report.text_facet_ok);
        assert!(!report.load_ok);
        assert!(!report.numeric_facet_ok);
    }

    #[test]
    fn all_ok_requires_every_flag_and_no_errors() {
        let mut report = ProofReport::new(1, 1);
        let steps = [
            ProofStep::Load,
            ProofStep::TextFacet,
            ProofStep::NumericFacet,
            ProofStep::ColumnAgg,
            ProofStep::DistinctCounts,
            ProofStep::Scatter,
            ProofStep::LogBuckets,
            ProofStep::InvertedFacet,
            ProofStep::ByNameFacet,
            ProofStep::Correlation,
            ProofStep::Percentiles,
            ProofStep::TextLengthStats,
            ProofStep::NullCounts,
            ProofStep::WritebackMassEdit,
            ProofStep::WritebackAddColumn,
        ];
        for step in steps {
            report.record(step, Ok(()));
        }
        assert!(report.all_ok());
        // One failure anywhere breaks it.
        report.record(ProofStep::Scatter, err_result("late failure"));
        assert!(!report.all_ok());
    }

    #[test]
    fn proof_step_display_names() {
        assert_eq!(ProofStep::Load.to_string(), "load");
        assert_eq!(ProofStep::TextFacet.to_string(), "text_facet");
        assert_eq!(ProofStep::NumericFacet.to_string(), "numeric_facet");
        assert_eq!(ProofStep::ColumnAgg.to_string(), "column_agg");
        assert_eq!(ProofStep::DistinctCounts.to_string(), "distinct_counts");
        assert_eq!(ProofStep::Scatter.to_string(), "scatter");
        assert_eq!(ProofStep::LogBuckets.to_string(), "log_buckets");
        assert_eq!(ProofStep::InvertedFacet.to_string(), "inverted_facet");
        assert_eq!(ProofStep::ByNameFacet.to_string(), "by_name_facet");
        assert_eq!(ProofStep::Correlation.to_string(), "correlation");
        assert_eq!(ProofStep::Percentiles.to_string(), "percentiles");
        assert_eq!(ProofStep::TextLengthStats.to_string(), "text_length_stats");
        assert_eq!(ProofStep::NullCounts.to_string(), "null_counts");
        assert_eq!(
            ProofStep::WritebackMassEdit.to_string(),
            "writeback_mass_edit"
        );
        assert_eq!(
            ProofStep::WritebackAddColumn.to_string(),
            "writeback_add_column"
        );
    }

    // ----- run_all_proofs on the host -----

    #[cfg(not(target_arch = "wasm32"))]
    // host run all proofs reports unavailable per step
    #[test]
    fn host_run_proofs_reports_unavailable_per() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["name", "salary"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(95000.0)],
                vec![CellValue::string("Bob"), CellValue::number(58000.0)],
            ],
        );
        let report = match std::pin::pin!(run_all_proofs(&g, "refine_grid")).as_mut().poll(&mut cx) {
            std::task::Poll::Ready(report) => report,
            std::task::Poll::Pending => panic!("host stub must be immediately ready"),
        };
        assert_eq!(report.grid_rows, 2);
        assert_eq!(report.grid_cols, 2);
        // Every flag false…
        assert!(!report.load_ok);
        assert!(!report.text_facet_ok);
        assert!(!report.numeric_facet_ok);
        assert!(!report.column_agg_ok);
        assert!(!report.distinct_counts_ok);
        assert!(!report.scatter_ok);
        assert!(!report.log_buckets_ok);
        assert!(!report.inverted_facet_ok);
        assert!(!report.by_name_facet_ok);
        assert!(!report.correlation_ok);
        assert!(!report.percentiles_ok);
        assert!(!report.text_length_stats_ok);
        assert!(!report.null_counts_ok);
        assert!(!report.writeback_mass_edit_ok);
        assert!(!report.writeback_add_column_ok);
        assert!(!report.all_ok());
        // …and one "unavailable" error per step (load + 14 proofs).
        assert_eq!(report.errors.len(), 15);
        for message in &report.errors {
            assert!(
                message.contains("unavailable"),
                "expected an unavailable error, got: {message}"
            );
        }
        assert!(report.errors[0].starts_with("load: "));
        assert!(report.errors[1].starts_with("text_facet: "));
    }

    #[cfg(not(target_arch = "wasm32"))]
    // host run all proofs surfaces planning errors first
    #[test]
    fn host_run_proofs_surfaces_planning_errs() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        let g = grid(
            &["a"],
            vec![vec![CellValue::string("bad\0news")]],
        );
        let report = match std::pin::pin!(run_all_proofs(&g, "t")).as_mut().poll(&mut cx) {
            std::task::Poll::Ready(report) => report,
            std::task::Poll::Pending => panic!("host stub must be immediately ready"),
        };
        assert!(!report.load_ok);
        assert_eq!(report.errors.len(), 15);
        // The load step carries the planning (NUL byte) error…
        assert!(report.errors[0].starts_with("load: "));
        assert!(report.errors[0].contains("NUL byte"));
        // …the remaining steps report unavailable.
        for message in &report.errors[1..] {
            assert!(message.contains("unavailable"), "got: {message}");
        }
    }
}
