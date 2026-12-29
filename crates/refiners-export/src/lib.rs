//! # refiners-export
//!
//! Exporters for REFINErs grids: CSV/TSV, HTML table, Markdown (`.md`),
//! Quarto (`.qmd`), SQL, JSON, a minijinja-based templating exporter,
//! Excel `.xls` (BIFF8) and `.xlsx`, OpenDocument `.ods`, MARC (ISO 2709,
//! UNIMARC, Aleph sequential) and the project archive (`.tar.gz`). Every
//! exporter takes a [`refiners_core::Grid`] and renders it to a `String`
//! or, for the binary formats (`.xls`, `.xlsx`, `.ods`, `.tar.gz`, MARC
//! ISO 2709 and UNIMARC), a `Vec<u8>`.
//!
//! All exporters accept an optional subset of row indices, so that
//! facet/filtered export (export matching rows only, as OpenRefine's
//! exporters do) can plug in later without changing these signatures.
//! The custom tabular exporter ([`export_custom_tabular`]) additionally
//! accepts a subset of column indices in a chosen order and a
//! date-format pattern for `Date` cells — the library-level semantics
//! of OpenRefine's custom tabular exporter. Invalid exporter options,
//! such as an unsupported date-format pattern letter, are reported as
//! [`ExportError::Options`].
//!
//! Deferred exporters (not in this crate): Google Sheets,
//! Wikibase/QuickStatements and the scatterplot PNG.
//!
//! ODS writer note (audit of `spreadsheet-ods` 1.0.4,
//! github.com/thscharler/spreadsheet-ods): the crate itself is
//! actively maintained (releases 1.0.2–1.0.4 within Dec 2025–Mar 2026,
//! multiple contributors), but its dependency tree does not compile
//! for `wasm32-unknown-unknown`: `zip`'s `time` feature pulls in the
//! `time` crate, which hard-fails compilation on that target unless
//! its `wasm-bindgen` feature is enabled, and `chrono`'s `clock`
//! feature adds further wasm-only dependencies. refiners-export must
//! build for wasm (the refiners-app UI exports in the browser), so
//! [`ods_exporter`] assembles the package directly — stored zip
//! entries via the `zip` crate (default features off: no `time`,
//! wasm-clean, deterministic timestamps) plus a hand-generated
//! `content.xml`. Its write API is also round-trip-oriented (read +
//! write back, per its README) rather than from-scratch authoring.
//! Re-audit when a wasm-clean ODS writer crate appears;

pub mod archive_exporter;
pub mod capped;
pub mod csv_exporter;
pub mod error;
pub mod facet_exporter;
pub mod html_exporter;
pub mod json_exporter;
pub mod marc_exporter;
pub mod markdown_exporter;
pub mod ods_exporter;
pub mod sql_exporter;
pub mod template_exporter;
pub mod xls_exporter;
pub mod xlsx_exporter;

pub use archive_exporter::export_project_archive;
pub use capped::MAX_EXPORT_OUTPUT_BYTES;
pub use csv_exporter::{
    export_csv, export_csv_to_writer, export_custom_tabular, export_custom_tabular_to_writer,
    CsvExportOptions, CustomTabularExportOptions,
};
pub use error::ExportError;
pub use facet_exporter::{
    export_facets_csv, export_facets_csv_with_labels, export_facets_json,
    export_facets_json_with_labels, export_scatterplot_svg, ScatterplotSvgOptions,
    MAX_SCATTERPLOT_POINTS,
};
pub use html_exporter::{export_html, export_html_to_writer, try_export_html};
pub use json_exporter::{export_json, export_json_to_writer};
pub use marc_exporter::{
    export_marc_alephseq, export_marc_iso2709, export_marc_unimarc, MarcExportOptions,
};
pub use markdown_exporter::{export_markdown, export_quarto, QuartoExportOptions};
pub use ods_exporter::{export_ods, OdsExportOptions};
pub use sql_exporter::{export_sql, export_sql_to_writer, SqlExportOptions};
pub use template_exporter::{
    export_template, export_template_with_cap, validate_template, TemplateExportOptions,
    NATIVE_MAX_OUTPUT_BYTES,
};
pub use xls_exporter::{export_xls, export_xls_capped, XlsExportOptions};
pub use xlsx_exporter::{export_xlsx, XlsxExportOptions};

use refiners_core::{Grid, Row};

/// Resolves the optional row-index subset against the grid.
///
/// `None` selects every row. `Some(indices)` selects the rows at those
/// indices, in the given order; an index outside the grid is an error
/// ([`ExportError::Core`] wrapping
/// [`refiners_core::RefineError::RowIndexOutOfBounds`]).
pub(crate) fn selected_rows<'g>(
    grid: &'g Grid,
    rows: Option<&[usize]>,
) -> Result<Vec<&'g Row>, ExportError> {
    match rows {
        None => Ok(grid.rows().iter().collect()),
        Some(indices) => indices
            .iter()
            .map(|&i| grid.row(i).map_err(ExportError::Core))
            .collect(),
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    //! Shared grid builders for the exporter tests.

    use refiners_core::{CellValue, ColumnModel, Grid, Row};

    pub fn column_model(names: &[&str]) -> ColumnModel {
        ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap()
    }

    /// Builds a grid from column names and rows of raw cell values.
    pub fn grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(column_model(names), rows).unwrap()
    }
}
