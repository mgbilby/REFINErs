//! Facet export: the facet values and statistics of one column as
//! CSV or JSON (upstream feature request #560 — "export facets").
//!
//! Both exporters cover the five facet kinds refiners-core computes for
//! a column, in one document:
//!
//! * **text** — the value/count pairs of [`refiners_core::text_facet`]
//!   (sorted by count descending, then value ascending);
//! * **numeric** — the [`refiners_core::NumericFacetStats`] of
//!   [`refiners_core::numeric_facet`] (count, null/non-numeric counts,
//!   min/max/mean, histogram buckets);
//! * **judgment** — the [`refiners_core::JudgmentFacetStats`] of
//!   [`refiners_core::judgment_facet`] (cells per recon judgment state);
//! * **best_score** — the [`refiners_core::NumericFacetStats`] of
//!   [`refiners_core::best_score_facet`] (statistics over each cell's
//!   best recon candidate score);
//! * **boolean** — true, false, null and other-value counts from
//!   [`refiners_core::facet::boolean_facet`].
//!
//! Facets that do not apply to the column still appear, with empty
//! statistics (e.g. the numeric facet of an all-string column reports
//! `count = 0` and undefined min/max/mean), so the document shape is
//! stable regardless of the column's contents.
//!
//! # CSV shape
//!
//! A tidy three-column document with the fixed header
//! `facet,key,value`: one row per text-facet value (`text,<value>,
//! <count>`), one row per numeric statistic (`numeric,count,<n>`,
//! `numeric,min,<v>`, …, plus one `numeric,bucket [lo, hi),<count>`
//! row per histogram bucket), one row per judgment state
//! (`judgment,matched,<n>`, …), and the same statistic rows again
//! under the `best_score` facet name. Text facet values are
//! formula-neutralized like the CSV exporter's string cells (a leading
//! `=`, `+`, `-` or `@` gets a single-quote prefix) so the output is
//! safe to open in a spreadsheet. Undefined statistics (min/max/mean
//! when `count = 0`) render as empty fields.
//!
//! # JSON shape
//!
//! ```json
//! {
//!   "column": "name",
//!   "text": [{"value": "Alice", "raw": "Alice", "count": 2}],
//!   "numeric": {"count": 3, "null_count": 1, "non_numeric_count": 0,
//!               "min": 1.0, "max": 5.0, "mean": 3.0,
//!               "buckets": [{"lo": 1.0, "hi": 2.0, "count": 1}]},
//!   "judgment": {"no_recon": 4, "none": 0, "matched": 1,
//!                "new": 0, "error": 0},
//!   "best_score": { "…": "same shape as numeric" },
//!   "boolean": {"true": 1, "false": 0, "null": 0, "other": 3}
//! }
//! ```
//!
//! `value` is the display text (the custom label when a label overlay
//! is applied via [`export_facets_json_with_labels`], otherwise the raw
//! value); `raw` is always the raw facet value, so consumers keep the
//! value's identity under a label overlay.
//!
//! Undefined statistics (non-finite min/max/mean, which occur when
//! `count = 0`) serialize as JSON `null`.

use refiners_core::facet::FacetValueLabels;
use refiners_core::facet::{boolean_facet, BooleanFacetStats};
use refiners_core::{
    best_score_facet, judgment_facet, numeric_facet, text_facet, Grid, JudgmentFacetStats,
    NumericFacetStats,
};

use crate::csv_exporter::{textual_field, write_record};
use crate::error::ExportError;

/// Renders a statistic float for the CSV output: finite values use
/// their `Display` form, non-finite values (undefined statistics such
/// as the mean of an empty facet) render as an empty field.
fn num(v: f64) -> String {
    if v.is_finite() {
        v.to_string()
    } else {
        String::new()
    }
}

/// Renders a statistic float for the JSON output: finite values as
/// numbers, non-finite values as `null`.
fn num_json(v: f64) -> serde_json::Value {
    if v.is_finite() {
        serde_json::json!(v)
    } else {
        serde_json::Value::Null
    }
}

/// The JSON shape of one numeric-style facet (used for both the
/// `numeric` and `best_score` sections).
fn stats_json(stats: &NumericFacetStats) -> serde_json::Value {
    serde_json::json!({
        "count": stats.count,
        "null_count": stats.null_count,
        "non_numeric_count": stats.non_numeric_count,
        "min": num_json(stats.min),
        "max": num_json(stats.max),
        "mean": num_json(stats.mean),
        "buckets": stats
            .buckets
            .iter()
            .map(|(lo, hi, count)| {
                serde_json::json!({"lo": num_json(*lo), "hi": num_json(*hi), "count": count})
            })
            .collect::<Vec<_>>(),
    })
}

/// Appends the CSV rows of one numeric-style facet (`numeric` or
/// `best_score`) to `out`.
fn write_stats_csv(out: &mut String, facet: &str, stats: &NumericFacetStats) {
    let scalars = [
        ("count", stats.count.to_string()),
        ("null_count", stats.null_count.to_string()),
        ("non_numeric_count", stats.non_numeric_count.to_string()),
        ("min", num(stats.min)),
        ("max", num(stats.max)),
        ("mean", num(stats.mean)),
    ];
    for (key, value) in scalars {
        write_record(
            out,
            &[facet.to_string(), key.to_string(), value],
            &[false, false, false],
            b',',
        );
    }
    for (lo, hi, count) in &stats.buckets {
        let key = format!("bucket [{}, {})", num(*lo), num(*hi));
        write_record(
            out,
            &[facet.to_string(), key, count.to_string()],
            &[false, false, false],
            b',',
        );
    }
}

struct ComputedFacets {
    text: Vec<(String, usize)>,
    numeric: NumericFacetStats,
    judgment: JudgmentFacetStats,
    best_score: NumericFacetStats,
    boolean: BooleanFacetStats,
}

/// Computes all five facets of the column at `col`, or the core error
/// when the column index is out of bounds.
fn compute_facets(grid: &Grid, col: usize) -> Result<ComputedFacets, ExportError> {
    let text = text_facet(grid, col).map_err(ExportError::Core)?;
    let numeric = numeric_facet(grid, col).map_err(ExportError::Core)?;
    let judgment = judgment_facet(grid, col).map_err(ExportError::Core)?;
    let best_score = best_score_facet(grid, col).map_err(ExportError::Core)?;
    let boolean = boolean_facet(grid, col).map_err(ExportError::Core)?;
    Ok(ComputedFacets {
        text,
        numeric,
        judgment,
        best_score,
        boolean,
    })
}

/// Exports the facets of the column at `col` as a tidy CSV document
/// (see the module docs for the shape). Text facet values are
/// formula-neutralized like the CSV exporter's string cells.
pub fn export_facets_csv(grid: &Grid, col: usize) -> Result<String, ExportError> {
    export_facets_csv_impl(grid, col, None)
}

/// Like [`export_facets_csv`], with a facet value label overlay
/// (#1011): text facet rows show the label in place of the raw value
/// (counts still compute on raw values). The CSV value column carries
/// the display label; use the JSON variant when the raw value is
/// needed too.
pub fn export_facets_csv_with_labels(
    grid: &Grid,
    col: usize,
    labels: &FacetValueLabels,
) -> Result<String, ExportError> {
    export_facets_csv_impl(grid, col, Some(labels))
}

fn export_facets_csv_impl(
    grid: &Grid,
    col: usize,
    labels: Option<&FacetValueLabels>,
) -> Result<String, ExportError> {
    let ComputedFacets {
        text,
        numeric,
        judgment,
        best_score,
        boolean,
    } = compute_facets(grid, col)?;

    let mut out = String::new();
    write_record(
        &mut out,
        &["facet".to_string(), "key".to_string(), "value".to_string()],
        &[false, false, false],
        b',',
    );
    for (value, count) in &text {
        let shown = labels.and_then(|l| l.get(value)).unwrap_or(value.as_str());
        let (field, force_quote) = textual_field(shown, true);
        write_record(
            &mut out,
            &["text".to_string(), field, count.to_string()],
            &[false, force_quote, false],
            b',',
        );
    }
    write_stats_csv(&mut out, "numeric", &numeric);
    for (key, count) in [
        ("no_recon", judgment.no_recon),
        ("none", judgment.none),
        ("matched", judgment.matched),
        ("new", judgment.new),
        ("error", judgment.error),
    ] {
        write_record(
            &mut out,
            &["judgment".to_string(), key.to_string(), count.to_string()],
            &[false, false, false],
            b',',
        );
    }
    write_stats_csv(&mut out, "best_score", &best_score);
    for (key, count) in [
        ("true", boolean.true_count),
        ("false", boolean.false_count),
        ("null", boolean.null_count),
        ("other", boolean.other_count),
    ] {
        write_record(
            &mut out,
            &["boolean".to_string(), key.to_string(), count.to_string()],
            &[false, false, false],
            b',',
        );
    }
    let bytes = crate::capped::collect_capped(|w| {
        std::io::Write::write_all(w, out.as_bytes())?;
        Ok(())
    })?;
    Ok(String::from_utf8(bytes)?)
}

/// Exports the facets of the column at `col` as a JSON document (see
/// the module docs for the shape), pretty-printed like
/// [`crate::export_json`].
pub fn export_facets_json(grid: &Grid, col: usize) -> Result<String, ExportError> {
    export_facets_json_impl(grid, col, None)
}

/// Like [`export_facets_json`], with a facet value label overlay
/// (#1011): each text entry carries both `value` (the display label
/// when set, otherwise the raw value) and `raw` (the raw value), so
/// consumers keep the value's identity.
pub fn export_facets_json_with_labels(
    grid: &Grid,
    col: usize,
    labels: &FacetValueLabels,
) -> Result<String, ExportError> {
    export_facets_json_impl(grid, col, Some(labels))
}

fn export_facets_json_impl(
    grid: &Grid,
    col: usize,
    labels: Option<&FacetValueLabels>,
) -> Result<String, ExportError> {
    let ComputedFacets {
        text,
        numeric,
        judgment,
        best_score,
        boolean,
    } = compute_facets(grid, col)?;
    let column = grid.column_model().name(col).unwrap_or("?");

    let value = serde_json::json!({
        "column": column,
        "text": text
            .iter()
            .map(|(raw, count)| {
                let shown = labels.and_then(|l| l.get(raw)).unwrap_or(raw.as_str());
                serde_json::json!({"value": shown, "raw": raw, "count": count})
            })
            .collect::<Vec<_>>(),
        "numeric": stats_json(&numeric),
        "judgment": {
            "no_recon": judgment.no_recon,
            "none": judgment.none,
            "matched": judgment.matched,
            "new": judgment.new,
            "error": judgment.error,
        },
        "best_score": stats_json(&best_score),
        "boolean": {
            "true": boolean.true_count,
            "false": boolean.false_count,
            "null": boolean.null_count,
            "other": boolean.other_count,
        },
    });
    let bytes = crate::capped::collect_capped(|w| {
        serde_json::to_writer_pretty(w, &value)?;
        Ok(())
    })?;
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::{CellValue, Recon, ReconCandidate, ReconJudgment};

    /// A matched recon whose best candidate scores `score`.
    fn scored_recon(score: f64) -> Recon {
        let candidate = ReconCandidate {
            id: "Q42".to_string(),
            name: "Douglas Adams".to_string(),
            types: vec!["Q5".to_string()],
            score,
        };
        Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(candidate.clone()),
            candidates: vec![candidate],
            service: "https://recon.example/api".to_string(),
            error: None,
        }
    }

    /// A grid exercising every facet kind: duplicate and
    /// formula-like text values, numbers, a null, and recon data with
    /// scores on some cells.
    fn facet_grid() -> Grid {
        let mut g = grid(
            &["name", "score"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(10.0)],
                vec![CellValue::string("Alice"), CellValue::number(20.0)],
                vec![CellValue::string("=cmd"), CellValue::Null],
                vec![CellValue::string("Bob, Jr."), CellValue::string("n/a")],
            ],
        );
        // Recon with scores on the first two rows of column 0.
        g.row_mut(0)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(scored_recon(87.5)));
        g.row_mut(1)
            .unwrap()
            .get_mut(0)
            .unwrap()
            .set_recon(Some(scored_recon(50.0)));
        g
    }

    #[test]
    fn csv_has_the_tidy_three_column_shape() {
        let g = facet_grid();
        let csv = export_facets_csv(&g, 0).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "facet,key,value");
        // Text facet: count-descending order (Alice twice first).
        assert_eq!(lines[1], "text,Alice,2");
        // Formula-like value neutralized and force-quoted.
        assert!(csv.contains("text,\"'=cmd\",1"), "unexpected: {csv}");
        // Value containing a comma is quoted.
        assert!(csv.contains("text,\"Bob, Jr.\",1"), "unexpected: {csv}");
        // Judgment counts: 2 matched, 2 without recon.
        assert!(csv.contains("judgment,matched,2"), "unexpected: {csv}");
        assert!(csv.contains("judgment,no_recon,2"), "unexpected: {csv}");
        // Numeric facet of column 0 (all strings): empty stats.
        assert!(csv.contains("numeric,count,0"), "unexpected: {csv}");
        assert!(csv.contains("numeric,min,"), "unexpected: {csv}");
        // Best-score facet: two scored cells.
        assert!(csv.contains("best_score,count,2"), "unexpected: {csv}");
        assert!(csv.contains("best_score,mean,68.75"), "unexpected: {csv}");
    }

    #[test]
    fn csv_numeric_column_reports_stats_and_buckets() {
        let g = facet_grid();
        let csv = export_facets_csv(&g, 1).unwrap();
        assert!(csv.contains("numeric,count,2"), "unexpected: {csv}");
        assert!(csv.contains("numeric,null_count,1"), "unexpected: {csv}");
        assert!(
            csv.contains("numeric,non_numeric_count,1"),
            "unexpected: {csv}"
        );
        assert!(csv.contains("numeric,min,10"), "unexpected: {csv}");
        assert!(csv.contains("numeric,max,20"), "unexpected: {csv}");
        assert!(csv.contains("numeric,mean,15"), "unexpected: {csv}");
        // Bucket keys contain a comma, so write_record quotes them.
        assert!(csv.contains("numeric,\"bucket "), "unexpected: {csv}");
    }

    #[test]
    fn boolean_facet_is_exported_in_csv_and_json() {
        let g = grid(
            &["active"],
            vec![
                vec![CellValue::boolean(true)],
                vec![CellValue::boolean(false)],
                vec![CellValue::Null],
                vec![CellValue::string("unknown")],
            ],
        );
        let csv = export_facets_csv(&g, 0).unwrap();
        assert!(csv.contains("boolean,true,1"));
        assert!(csv.contains("boolean,false,1"));
        assert!(csv.contains("boolean,null,1"));
        assert!(csv.contains("boolean,other,1"));
        let json = export_facets_json(&g, 0).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["boolean"]["true"], 1);
        assert_eq!(value["boolean"]["false"], 1);
        assert_eq!(value["boolean"]["null"], 1);
        assert_eq!(value["boolean"]["other"], 1);
    }

    #[test]
    fn json_has_all_five_facet_sections() {
        let g = facet_grid();
        let json = export_facets_json(&g, 0).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["column"], serde_json::json!("name"));
        // Text facet, count-descending.
        assert_eq!(v["text"][0]["value"], serde_json::json!("Alice"));
        assert_eq!(v["text"][0]["count"], serde_json::json!(2));
        // Numeric facet of an all-string column: undefined stats null.
        assert_eq!(v["numeric"]["count"], serde_json::json!(0));
        assert_eq!(v["numeric"]["min"], serde_json::Value::Null);
        assert_eq!(v["numeric"]["mean"], serde_json::Value::Null);
        // Judgment counts.
        assert_eq!(v["judgment"]["matched"], serde_json::json!(2));
        assert_eq!(v["judgment"]["no_recon"], serde_json::json!(2));
        // Best-score stats over the two scored cells.
        assert_eq!(v["best_score"]["count"], serde_json::json!(2));
        assert_eq!(v["best_score"]["min"], serde_json::json!(50.0));
        assert_eq!(v["best_score"]["max"], serde_json::json!(87.5));
        assert_eq!(v["best_score"]["mean"], serde_json::json!(68.75));
    }

    #[test]
    fn json_numeric_column_reports_buckets() {
        let g = facet_grid();
        let json = export_facets_json(&g, 1).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["numeric"]["count"], serde_json::json!(2));
        assert_eq!(v["numeric"]["null_count"], serde_json::json!(1));
        assert_eq!(v["numeric"]["min"], serde_json::json!(10.0));
        assert!(!v["numeric"]["buckets"].as_array().unwrap().is_empty());
    }

    #[test]
    fn out_of_bounds_column_is_an_error() {
        let g = facet_grid();
        assert!(matches!(
            export_facets_csv(&g, 99),
            Err(ExportError::Core(
                refiners_core::RefineError::ColumnIndexOutOfBounds { .. }
            ))
        ));
        assert!(export_facets_json(&g, 99).is_err());
    }

    #[test]
    fn empty_grid_column_exports_empty_facets() {
        let g = grid(&["a"], vec![]);
        let csv = export_facets_csv(&g, 0).unwrap();
        // Header plus the fixed statistic/judgment rows, no text rows.
        assert!(csv.starts_with("facet,key,value\n"));
        assert!(!csv.contains("text,"), "unexpected: {csv}");
        assert!(csv.contains("judgment,no_recon,0"), "unexpected: {csv}");
        let json = export_facets_json(&g, 0).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["text"], serde_json::json!([]));
        assert_eq!(v["numeric"]["count"], serde_json::json!(0));
    }

    #[test]
    fn label_overlay_shows_labels_and_keeps_raw_in_json() {
        // #1011: the overlay replaces the display value; JSON keeps
        // the raw value alongside so identity is never lost.
        let g = grid(
            &["name"],
            vec![
                vec![CellValue::string("Alice")],
                vec![CellValue::string("Bob")],
            ],
        );
        let mut labels = FacetValueLabels::new();
        labels.set("Alice", "A. Person");

        let csv = export_facets_csv_with_labels(&g, 0, &labels).unwrap();
        assert!(csv.contains("text,A. Person,1"), "unexpected: {csv}");
        assert!(!csv.contains("text,Alice,"), "unexpected: {csv}");

        let json = export_facets_json_with_labels(&g, 0, &labels).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let entry = v["text"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["raw"] == serde_json::json!("Alice"))
            .expect("Alice row present");
        assert_eq!(entry["value"], serde_json::json!("A. Person"));

        // Without an overlay, value and raw agree.
        let plain = export_facets_json(&g, 0).unwrap();
        let pv: serde_json::Value = serde_json::from_str(&plain).unwrap();
        assert_eq!(pv["text"][0]["value"], pv["text"][0]["raw"]);
    }
}
