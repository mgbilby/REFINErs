//! Pure-Rust, zero-new-dependency tabular bibliometrics helpers for retraction
//! DOI flagging, COUNTER usage summarization, and canonical export header
//! mapping.
//!
//! Reuses `crate::identifiers::normalize_doi` and `MAX_IMPORT_ROWS`.
//! Zero `unsafe`, zero network calls, zero recursion, and `wasm32`-clean.

use std::collections::{BTreeMap, HashMap};

use crate::error::RefineError;
use crate::grid::Grid;
use crate::identifiers::normalize_doi;
use crate::importer::MAX_IMPORT_ROWS;
use crate::value::CellValue;

/// Single retracted-DOI match returned by [`flag_retracted_dois`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetractionHit {
    pub row: usize,
    pub doi: String,
    pub reason: Option<String>,
}

/// Aggregated COUNTER usage summary per title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CounterSummary {
    pub title: String,
    pub total_requests: u64,
    pub unique_items: u64,
    pub months: usize,
}

/// Common bibliographic export schemas recognized by
/// [`normalize_bib_column_names`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BibSchemaKind {
    WebOfScience,
    Scopus,
    OpenAlexCsv,
    Dimensions,
}

fn check_col(grid: &Grid, col: usize) -> Result<(), RefineError> {
    let width = grid.column_model().len();
    if col >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: col,
            len: width,
        });
    }
    Ok(())
}

fn cell_str(val: &CellValue) -> Option<String> {
    match val {
        CellValue::Null | CellValue::Error(_) => None,
        CellValue::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        other => Some(other.to_string()),
    }
}

fn cell_u64(val: &CellValue) -> Option<u64> {
    match val {
        CellValue::Number(n) if n.is_finite() && *n >= 0.0 => Some(n.trunc() as u64),
        CellValue::String(s) => s.trim().replace(',', "").parse::<u64>().ok(),
        _ => None,
    }
}

/// Flags rows whose normalized DOI in `doi_col` appears in `retracted_dois`.
/// Lookup keys are normalized via [`normalize_doi`] so URL/prefix/case
/// variants match cleanly.
pub fn flag_retracted_dois(
    grid: &Grid,
    doi_col: usize,
    retracted_dois: &HashMap<String, String>,
) -> Result<Vec<RetractionHit>, RefineError> {
    check_col(grid, doi_col)?;
    if retracted_dois.is_empty() {
        return Ok(Vec::new());
    }

    let mut lookup: HashMap<String, String> = HashMap::with_capacity(retracted_dois.len());
    for (k, reason) in retracted_dois {
        let norm = normalize_doi(k).unwrap_or_else(|| k.trim().to_ascii_lowercase());
        if !norm.is_empty() {
            lookup.insert(norm, reason.clone());
        }
    }

    let mut hits: Vec<RetractionHit> = Vec::new();
    for (idx, row) in grid.rows().iter().take(MAX_IMPORT_ROWS).enumerate() {
        let Some(raw) = row.get(doi_col).and_then(|c| cell_str(c.value())) else {
            continue;
        };
        let Some(doi) = normalize_doi(&raw) else {
            continue;
        };
        if let Some(reason_raw) = lookup.get(&doi) {
            let reason = if reason_raw.trim().is_empty() {
                None
            } else {
                Some(reason_raw.clone())
            };
            hits.push(RetractionHit {
                row: idx,
                doi,
                reason,
            });
        }
    }
    Ok(hits)
}

#[derive(Default)]
struct TitleAcc {
    total_requests: u64,
    unique_items: u64,
    months: usize,
}

/// Aggregates a COUNTER-style long usage table into deterministic
/// per-title [`CounterSummary`] records sorted by title.
pub fn summarize_counter_grid(
    grid: &Grid,
    title_col: usize,
    metric_col: usize,
    count_col: usize,
) -> Result<Vec<CounterSummary>, RefineError> {
    check_col(grid, title_col)?;
    check_col(grid, metric_col)?;
    check_col(grid, count_col)?;

    let mut accs: BTreeMap<String, TitleAcc> = BTreeMap::new();
    for row in grid.rows().iter().take(MAX_IMPORT_ROWS) {
        let Some(title) = row.get(title_col).and_then(|c| cell_str(c.value())) else {
            continue;
        };
        let Some(metric) = row.get(metric_col).and_then(|c| cell_str(c.value())) else {
            continue;
        };
        let Some(count) = row.get(count_col).and_then(|c| cell_u64(c.value())) else {
            continue;
        };

        let m_lower = metric.to_ascii_lowercase();
        let entry = accs.entry(title).or_default();
        if m_lower.contains("unique") {
            entry.unique_items = entry.unique_items.saturating_add(count);
        } else {
            entry.total_requests = entry.total_requests.saturating_add(count);
        }
        entry.months += 1;
    }

    Ok(accs
        .into_iter()
        .map(|(title, a)| CounterSummary {
            title,
            total_requests: a.total_requests,
            unique_items: a.unique_items,
            months: a.months,
        })
        .collect())
}

fn to_snake_case(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_us = true;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    if out.ends_with('_') {
        out.pop();
    }
    out
}

/// Maps common Web of Science, Scopus, OpenAlex CSV, and Dimensions export
/// column names into canonical `snake_case` schema names.
pub fn normalize_bib_column_names(names: &[String], kind: BibSchemaKind) -> Vec<String> {
    names
        .iter()
        .map(|raw| {
            let trimmed = raw.trim();
            let lower = trimmed.to_ascii_lowercase();
            let mapped = match kind {
                BibSchemaKind::WebOfScience => match lower.as_str() {
                    "ti" => Some("title"),
                    "au" | "af" => Some("authors"),
                    "py" => Some("publication_year"),
                    "so" => Some("source_title"),
                    "di" => Some("doi"),
                    "tc" | "z9" => Some("cited_by_count"),
                    "vl" => Some("volume"),
                    "is" => Some("issue"),
                    "bp" => Some("start_page"),
                    "ep" => Some("end_page"),
                    "ab" => Some("abstract"),
                    "de" | "id" => Some("keywords"),
                    "ut" => Some("wos_id"),
                    "sn" | "ei" => Some("issn"),
                    _ => None,
                },
                BibSchemaKind::Scopus => match lower.as_str() {
                    "title" => Some("title"),
                    "authors" => Some("authors"),
                    "year" => Some("publication_year"),
                    "source title" => Some("source_title"),
                    "doi" => Some("doi"),
                    "cited by" => Some("cited_by_count"),
                    "volume" => Some("volume"),
                    "issue" => Some("issue"),
                    "page start" => Some("start_page"),
                    "page end" => Some("end_page"),
                    "abstract" => Some("abstract"),
                    "author keywords" => Some("keywords"),
                    "eid" => Some("scopus_eid"),
                    "issn" => Some("issn"),
                    _ => None,
                },
                BibSchemaKind::OpenAlexCsv => match lower.as_str() {
                    "id" => Some("openalex_id"),
                    "title" | "display_name" => Some("title"),
                    "publication_year" => Some("publication_year"),
                    "doi" => Some("doi"),
                    "cited_by_count" => Some("cited_by_count"),
                    "authorships" | "authors" => Some("authors"),
                    "primary_location.source.display_name" => Some("source_title"),
                    "type" => Some("work_type"),
                    _ => None,
                },
                BibSchemaKind::Dimensions => match lower.as_str() {
                    "publication id" => Some("dimensions_id"),
                    "title" => Some("title"),
                    "authors" => Some("authors"),
                    "pubyear" | "year" => Some("publication_year"),
                    "source title" | "journal" => Some("source_title"),
                    "doi" => Some("doi"),
                    "times cited" => Some("cited_by_count"),
                    "volume" => Some("volume"),
                    "issue" => Some("issue"),
                    "pagination" => Some("pages"),
                    "abstract" => Some("abstract"),
                    _ => None,
                },
            };
            match mapped {
                Some(canon) => canon.to_string(),
                None => to_snake_case(trimmed),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;

    fn make_grid(cols: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(cols.iter().map(|s| (*s).to_string()).collect()).unwrap();
        let grid_rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    // Matches retracted DOIs across URL, prefix, and case differences.
    #[test]
    fn retract_flags_norm_doi() {
        let g = make_grid(
            &["doi"],
            vec![
                vec![CellValue::string("https://doi.org/10.1000/XYZ")],
                vec![CellValue::string("10.1000/clean")],
                vec![CellValue::Null],
            ],
        );
        let mut map = HashMap::new();
        map.insert("doi:10.1000/xyz".to_string(), "paper mill".to_string());
        let hits = flag_retracted_dois(&g, 0, &map).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].row, 0);
        assert_eq!(hits[0].doi, "10.1000/xyz");
        assert_eq!(hits[0].reason.as_deref(), Some("paper mill"));
    }

    // Aggregates COUNTER total and unique request rows per title.
    #[test]
    fn counter_summary_aggregates() {
        let g = make_grid(
            &["title", "metric", "count"],
            vec![
                vec![
                    CellValue::string("Journal B"),
                    CellValue::string("Total_Item_Requests"),
                    CellValue::number(10.0),
                ],
                vec![
                    CellValue::string("Journal B"),
                    CellValue::string("Unique_Item_Requests"),
                    CellValue::number(7.0),
                ],
                vec![
                    CellValue::string("Journal A"),
                    CellValue::string("Total_Item_Requests"),
                    CellValue::string("1,000"),
                ],
            ],
        );
        let out = summarize_counter_grid(&g, 0, 1, 2).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "Journal A");
        assert_eq!(out[0].total_requests, 1000);
        assert_eq!(out[1].title, "Journal B");
        assert_eq!(out[1].total_requests, 10);
        assert_eq!(out[1].unique_items, 7);
        assert_eq!(out[1].months, 2);
    }

    // Normalizes export column headers across all four bib schemas.
    #[test]
    fn bib_headers_all_four_kinds() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(
            normalize_bib_column_names(&s(&["TI", "AU", "PY", "DI", "TC"]), BibSchemaKind::WebOfScience),
            s(&["title", "authors", "publication_year", "doi", "cited_by_count"])
        );
        assert_eq!(
            normalize_bib_column_names(&s(&["Cited by", "Source title", "Custom Col"]), BibSchemaKind::Scopus),
            s(&["cited_by_count", "source_title", "custom_col"])
        );
        assert_eq!(
            normalize_bib_column_names(&s(&["id", "display_name", "publication_year"]), BibSchemaKind::OpenAlexCsv),
            s(&["openalex_id", "title", "publication_year"])
        );
        assert_eq!(
            normalize_bib_column_names(&s(&["Publication ID", "Times cited", "PubYear"]), BibSchemaKind::Dimensions),
            s(&["dimensions_id", "cited_by_count", "publication_year"])
        );
    }

    // Rejects out-of-bounds column indices with ColumnIndexOutOfBounds.
    #[test]
    fn bib_io_col_oob_guard() {
        let g = make_grid(&["a"], vec![vec![CellValue::string("x")]]);
        assert!(flag_retracted_dois(&g, 2, &HashMap::new()).is_err());
        assert!(summarize_counter_grid(&g, 0, 1, 2).is_err());
    }
}
