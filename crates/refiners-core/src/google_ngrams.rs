//! Pure-Rust, zero-new-dependency, bounded parser for Google Books Ngrams
//! v3 wide TSV lines (`ngram\tyear,match_count,volume_count\t...`) and v1/v2
//! tall TSV lines (`ngram\tyear\tmatch_count\t[page_count\t]volume_count`).
//!
//! Splits optional Universal POS suffixes (`word_NOUN`, `word_VERB`, etc.)
//! without mangling underscores inside tokens. Zero `unsafe`, zero network,
//! zero recursion, and `wasm32`-clean.

use serde_json::{json, Value};

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const NGRAM_COLS: &[&str] = &[
    "ngram",
    "base_ngram",
    "pos_tags",
    "year",
    "match_count",
    "page_count",
    "volume_count",
];

/// Recognized Google Books Ngrams Universal / legacy POS suffixes.
const POS_TAGS: &[&str] = &[
    "ADJ", "ADP", "ADV", "AUX", "CCONJ", "CONJ", "DET", "DOT", "END", "INTJ", "NOUN", "NUM",
    "PART", "PRON", "PROPN", "PRT", "PUNCT", "ROOT", "SCONJ", "START", "SYM", "VERB", "X",
];

/// Single expanded observation parsed from a Google Books Ngrams line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NgramRow {
    pub ngram: String,
    pub base_ngram: String,
    pub pos_tags: Option<String>,
    pub year: i32,
    pub match_count: u64,
    pub page_count: Option<u64>,
    pub volume_count: u64,
}

impl NgramRow {
    /// Serializes this observation to JSON (no `serde` derive dep in core).
    pub fn to_json(&self) -> Value {
        json!({
            "ngram": self.ngram,
            "base_ngram": self.base_ngram,
            "pos_tags": self.pos_tags,
            "year": self.year,
            "match_count": self.match_count,
            "page_count": self.page_count,
            "volume_count": self.volume_count,
        })
    }
}

fn err_parse(msg: impl Into<String>) -> RefineError {
    RefineError::CsvParse(msg.into())
}

fn is_pos_tag(s: &str) -> bool {
    POS_TAGS.binary_search(&s).is_ok()
}

/// Splits optional `_POS` suffixes from each whitespace-separated token in
/// `ngram` without stripping underscores that belong to the token itself
/// (e.g. `foo_bar` stays `foo_bar`, `foo_bar_NOUN` yields `foo_bar` + `NOUN`).
fn split_pos_tags(ngram: &str) -> (String, Option<String>) {
    let mut base_parts: Vec<&str> = Vec::new();
    let mut tags: Vec<&str> = Vec::new();
    let mut any_tag = false;

    for tok in ngram.split_whitespace() {
        if let Some((prefix, suffix)) = tok.rsplit_once('_') {
            if !prefix.is_empty() && is_pos_tag(suffix) {
                base_parts.push(prefix);
                tags.push(suffix);
                any_tag = true;
                continue;
            }
        }
        base_parts.push(tok);
        tags.push("_");
    }

    let base_ngram = base_parts.join(" ");
    let pos_tags = if any_tag {
        Some(tags.join(" "))
    } else {
        None
    };
    (base_ngram, pos_tags)
}

fn parse_i32_field(raw: &str, label: &str) -> Result<i32, RefineError> {
    raw.trim()
        .parse::<i32>()
        .map_err(|_| err_parse(format!("invalid ngram {label}: {raw:?}")))
}

fn parse_u64_field(raw: &str, label: &str) -> Result<u64, RefineError> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| err_parse(format!("invalid ngram {label}: {raw:?}")))
}

/// Parses a single Google Books Ngrams line in either v3 wide TSV format
/// (`ngram\tyear,match_count,volume_count[\t...]`) or v1/v2 tall TSV format
/// (`ngram\tyear\tmatch_count\t[page_count\t]volume_count`).
pub fn parse_ngram_line(line: &str) -> Result<Vec<NgramRow>, RefineError> {
    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
    if trimmed.trim().is_empty() {
        return Ok(Vec::new());
    }

    let fields: Vec<&str> = trimmed.split('\t').collect();
    if fields.len() < 2 {
        return Err(err_parse(format!(
            "ngram line has {} fields (expected >= 2)",
            fields.len()
        )));
    }

    let ngram = fields[0].trim();
    if ngram.is_empty() {
        return Err(err_parse("ngram line has empty ngram token"));
    }
    let (base_ngram, pos_tags) = split_pos_tags(ngram);

    // Detect v3 wide format when the second field contains comma-separated tuples.
    if fields[1].contains(',') {
        let mut out = Vec::with_capacity(fields.len() - 1);
        for tup in &fields[1..] {
            let t = tup.trim();
            if t.is_empty() {
                continue;
            }
            let parts: Vec<&str> = t.split(',').collect();
            if parts.len() != 3 {
                return Err(err_parse(format!(
                    "invalid v3 ngram tuple {t:?} (expected year,match_count,volume_count)"
                )));
            }
            let year = parse_i32_field(parts[0], "year")?;
            let match_count = parse_u64_field(parts[1], "match_count")?;
            let volume_count = parse_u64_field(parts[2], "volume_count")?;
            out.push(NgramRow {
                ngram: ngram.to_string(),
                base_ngram: base_ngram.clone(),
                pos_tags: pos_tags.clone(),
                year,
                match_count,
                page_count: None,
                volume_count,
            });
        }
        if out.is_empty() {
            return Err(err_parse("v3 ngram line contains no year tuples"));
        }
        return Ok(out);
    }

    // v1 (5 fields: includes page_count) or v2 (4 fields: no page_count).
    match fields.len() {
        4 => {
            let year = parse_i32_field(fields[1], "year")?;
            let match_count = parse_u64_field(fields[2], "match_count")?;
            let volume_count = parse_u64_field(fields[3], "volume_count")?;
            Ok(vec![NgramRow {
                ngram: ngram.to_string(),
                base_ngram,
                pos_tags,
                year,
                match_count,
                page_count: None,
                volume_count,
            }])
        }
        5 => {
            let year = parse_i32_field(fields[1], "year")?;
            let match_count = parse_u64_field(fields[2], "match_count")?;
            let page_count = parse_u64_field(fields[3], "page_count")?;
            let volume_count = parse_u64_field(fields[4], "volume_count")?;
            Ok(vec![NgramRow {
                ngram: ngram.to_string(),
                base_ngram,
                pos_tags,
                year,
                match_count,
                page_count: Some(page_count),
                volume_count,
            }])
        }
        n => Err(err_parse(format!(
            "tall ngram line has {n} fields (expected 4 or 5)"
        ))),
    }
}

/// Streams Google Books Ngrams TSV input (v3 wide or v1/v2 tall) into a
/// 7-column [`Grid`], enforcing `MAX_IMPORT_BYTES`, `MAX_IMPORT_ROWS`, and
/// `MAX_TOTAL_CELLS`.
pub fn import_google_ngrams(input: &str) -> Result<Grid, RefineError> {
    import_google_ngrams_capped(input, MAX_IMPORT_ROWS)
}

fn import_google_ngrams_capped(input: &str, max_rows: usize) -> Result<Grid, RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(err_parse(format!(
            "google ngrams input exceeds {MAX_IMPORT_BYTES} bytes"
        )));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut rows: Vec<Row> = Vec::new();
    let cols_u64 = NGRAM_COLS.len() as u64;

    for (line_idx, raw_line) in text.lines().enumerate() {
        if raw_line.trim().is_empty() {
            continue;
        }
        let parsed = parse_ngram_line(raw_line).map_err(|e| {
            err_parse(format!("google ngrams line {}: {e}", line_idx + 1))
        })?;
        for item in parsed {
            let next_rows = rows.len() + 1;
            if next_rows > max_rows {
                return Err(err_parse(format!(
                    "google ngrams exceeds {max_rows} rows"
                )));
            }
            if (next_rows as u64).saturating_mul(cols_u64) > MAX_TOTAL_CELLS {
                return Err(err_parse(format!(
                    "google ngrams exceeds {MAX_TOTAL_CELLS} total cells"
                )));
            }
            rows.push(Row::from_values(vec![
                CellValue::string(item.ngram),
                CellValue::string(item.base_ngram),
                item.pos_tags
                    .map_or(CellValue::Null, CellValue::string),
                CellValue::number(item.year as f64),
                CellValue::number(item.match_count as f64),
                item.page_count
                    .map_or(CellValue::Null, |p| CellValue::number(p as f64)),
                CellValue::number(item.volume_count as f64),
            ]));
        }
    }

    if rows.is_empty() {
        return Err(err_parse("google ngrams input contains no rows"));
    }

    let cm = ColumnModel::new(NGRAM_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Checks v3 wide TSV expansion into multiple observation rows.
    #[test]
    fn ngrams_v3_wide_parse() {
        let line = "climate change\t1990,12,5\t2000,48,19\n";
        let grid = import_google_ngrams(line).unwrap();
        assert_eq!(grid.len(), 2);
        let r0 = grid.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("climate change"));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::Null);
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::number(1990.0));
        assert_eq!(r0.get(4).unwrap().value(), &CellValue::number(12.0));
        assert_eq!(r0.get(5).unwrap().value(), &CellValue::Null);
        assert_eq!(r0.get(6).unwrap().value(), &CellValue::number(5.0));
        assert_eq!(
            grid.row(1).unwrap().get(3).unwrap().value(),
            &CellValue::number(2000.0)
        );
    }

    // Checks v1 (5-field) and v2 (4-field) tall TSV rows.
    #[test]
    fn ngrams_v1_v2_tall_parse() {
        let input = "data\t1985\t100\t80\t25\nscience\t1995\t250\t40\n";
        let grid = import_google_ngrams(input).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!(
            grid.row(0).unwrap().get(5).unwrap().value(),
            &CellValue::number(80.0)
        );
        assert_eq!(
            grid.row(0).unwrap().get(6).unwrap().value(),
            &CellValue::number(25.0)
        );
        assert_eq!(grid.row(1).unwrap().get(5).unwrap().value(), &CellValue::Null);
        assert_eq!(
            grid.row(1).unwrap().get(6).unwrap().value(),
            &CellValue::number(40.0)
        );
    }

    // Verifies POS splitting keeps internal token underscores intact.
    #[test]
    fn ngrams_pos_tag_splitting() {
        let rows = parse_ngram_line("foo_bar_NOUN run_VERB plain_tok\t2020,7,3").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].base_ngram, "foo_bar run plain_tok");
        assert_eq!(rows[0].pos_tags.as_deref(), Some("NOUN VERB _"));

        let no_pos = parse_ngram_line("foo_bar\t2020,1,1").unwrap();
        assert_eq!(no_pos[0].base_ngram, "foo_bar");
        assert_eq!(no_pos[0].pos_tags, None);
    }

    // Enforces row budget cap and rejects malformed lines cleanly.
    #[test]
    fn ngrams_row_cap_enforced() {
        let input = "a\t1990,1,1\t1991,2,2\t1992,3,3\n";
        assert!(import_google_ngrams_capped(input, 2).is_err());
        assert!(import_google_ngrams_capped(input, 3).is_ok());
        assert!(import_google_ngrams("   \n").is_err());
        assert!(parse_ngram_line("bad\t1990,1").is_err());
    }
}
