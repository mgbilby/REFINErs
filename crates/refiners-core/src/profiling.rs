//! Column profiling: per-column quality statistics for data exploration.
//!
//! Provides the data-profiling dashboard data that Power Query, AWS
//! DataBrew, and Dataiku show per column — null/blank/error counts,
//! distinct values, top-N frequency, and numeric distribution statistics.
//! This is the #1 requested feature in data wrangling tool reviews.
//!
//! Target-agnostic: pure Rust over the existing facet engine, no new
//! dependencies, compiles to both native and WASM targets.

use crate::error::RefineError;
use crate::facet::{numeric_facet, text_facet, NumericFacetStats};
use crate::grid::Grid;
use crate::value::CellValue;
use std::collections::HashSet;

/// Default number of top values shown in a column profile.
pub const DEFAULT_TOP_N: usize = 10;

/// Quality profile for a single column.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnProfile {
    /// Column name.
    pub name: String,
    /// Column index in the grid.
    pub index: usize,
    /// Total number of rows.
    pub total_rows: usize,
    /// Cells that are `null`.
    pub null_count: usize,
    /// Cells that are empty strings ("").
    pub empty_count: usize,
    /// Cells that are whitespace-only strings.
    pub whitespace_count: usize,
    /// Cells containing error values.
    pub error_count: usize,
    /// Number of distinct non-null rendered values.
    pub distinct_count: usize,
    /// Top-N most frequent values with counts (sorted by count desc).
    pub top_values: Vec<(String, usize)>,
    /// Numeric statistics when the column has numeric values.
    pub numeric_stats: Option<NumericFacetStats>,
    /// Inferred type name: "number", "boolean", "date", "string", or "mixed".
    pub inferred_type: &'static str,
}

impl ColumnProfile {
    /// Percentage of null cells (0.0–100.0).
    pub fn null_percent(&self) -> f64 {
        if self.total_rows == 0 {
            0.0
        } else {
            self.null_count as f64 / self.total_rows as f64 * 100.0
        }
    }

    /// Percentage of blank cells (null + empty + whitespace).
    pub fn blank_percent(&self) -> f64 {
        if self.total_rows == 0 {
            0.0
        } else {
            (self.null_count + self.empty_count + self.whitespace_count) as f64
                / self.total_rows as f64
                * 100.0
        }
    }

    /// Percentage of error cells.
    pub fn error_percent(&self) -> f64 {
        if self.total_rows == 0 {
            0.0
        } else {
            self.error_count as f64 / self.total_rows as f64 * 100.0
        }
    }

    /// Whether the column has any quality issues (nulls, errors, etc.).
    pub fn has_issues(&self) -> bool {
        self.null_count > 0 || self.error_count > 0 || self.empty_count > 0
    }
}

/// Infers the dominant type of a column from its non-null values.
fn infer_type(grid: &Grid, col: usize) -> &'static str {
    let mut seen_string = false;
    let mut seen_number = false;
    let mut seen_bool = false;
    let mut seen_date = false;

    for row in grid.rows() {
        let Some(cell) = row.get(col) else { continue };
        match cell.value() {
            CellValue::Null | CellValue::Error(_) => continue,
            CellValue::String(_) => seen_string = true,
            CellValue::Number(_) => seen_number = true,
            CellValue::Boolean(_) => seen_bool = true,
            CellValue::Date(_) => seen_date = true,
        }
    }

    let count = [seen_string, seen_number, seen_bool, seen_date]
        .iter()
        .filter(|&&b| b)
        .count();

    match count {
        0 => "string", // all null/error — default to string
        1 if seen_number => "number",
        1 if seen_bool => "boolean",
        1 if seen_date => "date",
        1 => "string",
        _ => "mixed",
    }
}

/// Computes the quality profile for a single column.
///
/// Combines the existing text and numeric facet engines with additional
/// quality metrics (blank/whitespace/error counts, distinct values,
/// type inference). The `top_n` parameter controls how many frequent
/// values are included.
pub fn profile_column(
    grid: &Grid,
    col: usize,
    top_n: usize,
) -> Result<ColumnProfile, RefineError> {
    let names = grid.column_model().names();
    if col >= names.len() {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: names.len(),
        });
    }

    let total_rows = grid.len();
    let mut null_count = 0usize;
    let mut empty_count = 0usize;
    let mut whitespace_count = 0usize;
    let mut error_count = 0usize;
    let mut distinct: HashSet<String> = HashSet::new();

    for row in grid.rows() {
        let cell = row.get(col).expect("row width invariant");
        match cell.value() {
            CellValue::Null => null_count += 1,
            CellValue::Error(_) => {
                error_count += 1;
                distinct.insert(cell.value().to_string());
            }
            CellValue::String(s) if s.is_empty() => {
                empty_count += 1;
                distinct.insert(String::new());
            }
            CellValue::String(s) if s.trim().is_empty() => {
                whitespace_count += 1;
                distinct.insert(s.clone());
            }
            other => {
                distinct.insert(other.to_string());
            }
        }
    }

    // Reuse the existing facet engines for top values and numeric stats.
    let text_result = text_facet(grid, col)?;
    let top_values: Vec<(String, usize)> = text_result
        .into_iter()
        .take(top_n.max(1))
        .collect();

    let numeric_result = numeric_facet(grid, col)?;
    let numeric_stats = if numeric_result.count > 0 {
        Some(numeric_result)
    } else {
        None
    };

    Ok(ColumnProfile {
        name: names[col].clone(),
        index: col,
        total_rows,
        null_count,
        empty_count,
        whitespace_count,
        error_count,
        distinct_count: distinct.len(),
        top_values,
        numeric_stats,
        inferred_type: infer_type(grid, col),
    })
}

/// Computes profiles for all columns in the grid.
pub fn profile_grid(grid: &Grid) -> Result<Vec<ColumnProfile>, RefineError> {
    let col_count = grid.column_model().len();
    (0..col_count)
        .map(|col| profile_column(grid, col, DEFAULT_TOP_N))
        .collect()
}

/// Formats a column profile as a human-readable summary string.
pub fn format_profile(profile: &ColumnProfile) -> String {
    let mut lines = vec![
        format!(
            "Column '{}' (index {}): {} rows, type: {}",
            profile.name, profile.index, profile.total_rows, profile.inferred_type
        ),
    ];

    if profile.null_count > 0 {
        lines.push(format!(
            "  null: {} ({:.1}%)",
            profile.null_count,
            profile.null_percent()
        ));
    }
    if profile.empty_count > 0 {
        lines.push(format!("  empty strings: {}", profile.empty_count));
    }
    if profile.whitespace_count > 0 {
        lines.push(format!("  whitespace-only: {}", profile.whitespace_count));
    }
    if profile.error_count > 0 {
        lines.push(format!(
            "  errors: {} ({:.1}%)",
            profile.error_count,
            profile.error_percent()
        ));
    }

    lines.push(format!("  distinct values: {}", profile.distinct_count));

    if !profile.top_values.is_empty() {
        lines.push("  top values:".to_string());
        for (value, count) in profile.top_values.iter().take(5) {
            let display = if value.len() > 40 {
                format!("{}…", &value[..40])
            } else {
                value.clone()
            };
            lines.push(format!("    {} — {}", display, count));
        }
    }

    if let Some(stats) = &profile.numeric_stats {
        lines.push(format!(
            "  numeric: min={:.2}, max={:.2}, mean={:.2}",
            stats.min, stats.max, stats.mean
        ));
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn sample_grid() -> Grid {
        let columns = ColumnModel::new(vec![
            "name".to_string(),
            "age".to_string(),
            "score".to_string(),
        ])
        .unwrap();
        let rows = vec![
            Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::number(30.0),
                CellValue::number(95.5),
            ]),
            Row::from_values(vec![
                CellValue::string("Bob"),
                CellValue::number(25.0),
                CellValue::Null,
            ]),
            Row::from_values(vec![
                CellValue::string("Alice"),
                CellValue::Null,
                CellValue::number(88.0),
            ]),
            Row::from_values(vec![
                CellValue::string(""),
                CellValue::number(35.0),
                CellValue::error("bad score"),
            ]),
            Row::from_values(vec![
                CellValue::Null,
                CellValue::number(28.0),
                CellValue::number(92.0),
            ]),
        ];
        Grid::with_rows(columns, rows).unwrap()
    }

    #[test]
    fn profile_string_column() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 0, 10).unwrap();
        assert_eq!(profile.name, "name");
        assert_eq!(profile.total_rows, 5);
        assert_eq!(profile.null_count, 1);
        assert_eq!(profile.empty_count, 1);
        assert_eq!(profile.inferred_type, "string");
        assert_eq!(profile.distinct_count, 3); // "Alice", "Bob", ""
        assert!(!profile.top_values.is_empty());
        // "Alice" appears twice — should be top.
        assert_eq!(profile.top_values[0].0, "Alice");
        assert_eq!(profile.top_values[0].1, 2);
    }

    #[test]
    fn profile_numeric_column() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 1, 10).unwrap();
        assert_eq!(profile.name, "age");
        assert_eq!(profile.null_count, 1);
        assert_eq!(profile.inferred_type, "number");
        assert!(profile.numeric_stats.is_some());
        let stats = profile.numeric_stats.unwrap();
        assert_eq!(stats.count, 4);
        assert_eq!(stats.min, 25.0);
        assert_eq!(stats.max, 35.0);
    }

    #[test]
    fn profile_column_with_errors() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 2, 10).unwrap();
        assert_eq!(profile.name, "score");
        assert_eq!(profile.null_count, 1);
        assert_eq!(profile.error_count, 1);
        assert!(profile.has_issues());
    }

    #[test]
    fn profile_grid_all_columns() {
        let grid = sample_grid();
        let profiles = profile_grid(&grid).unwrap();
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[0].name, "name");
        assert_eq!(profiles[1].name, "age");
        assert_eq!(profiles[2].name, "score");
    }

    #[test]
    fn profile_out_of_bounds() {
        let grid = sample_grid();
        assert!(profile_column(&grid, 99, 10).is_err());
    }

    #[test]
    fn null_percent_calculation() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 0, 10).unwrap();
        // 1 null out of 5 rows = 20%
        assert!((profile.null_percent() - 20.0).abs() < 0.01);
    }

    #[test]
    fn format_profile_output() {
        let grid = sample_grid();
        let profile = profile_column(&grid, 0, 10).unwrap();
        let text = format_profile(&profile);
        assert!(text.contains("name"));
        assert!(text.contains("string"));
        assert!(text.contains("distinct"));
    }

    #[test]
    fn empty_grid_profile() {
        let columns = ColumnModel::new(vec!["a".to_string()]).unwrap();
        let grid = Grid::new(columns);
        let profile = profile_column(&grid, 0, 10).unwrap();
        assert_eq!(profile.total_rows, 0);
        assert_eq!(profile.null_count, 0);
        assert_eq!(profile.null_percent(), 0.0);
    }

    #[test]
    fn mixed_type_column() {
        let columns = ColumnModel::new(vec!["mixed".to_string()]).unwrap();
        let rows = vec![
            Row::from_values(vec![CellValue::number(1.0)]),
            Row::from_values(vec![CellValue::string("text")]),
            Row::from_values(vec![CellValue::boolean(true)]),
        ];
        let grid = Grid::with_rows(columns, rows).unwrap();
        let profile = profile_column(&grid, 0, 10).unwrap();
        assert_eq!(profile.inferred_type, "mixed");
    }
}
