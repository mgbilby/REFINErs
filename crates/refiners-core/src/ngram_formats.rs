//! Pure-Rust, zero-new-dependency, iterative parsers for syntactic ngrams,
//! GDELT broadcast/radio ngram streams, and static 2-column ngram frequency
//! lists (e.g. Web 1T).
//!
//! Zero `unsafe`, zero network calls, zero recursion, and `wasm32`-clean.

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const SYN_COLS: &[&str] = &[
    "head_word",
    "syntactic_ngram",
    "tokens",
    "pos_tags",
    "dep_labels",
    "total_count",
    "year",
    "count",
];

const GDELT_COLS: &[&str] = &[
    "source",
    "offset_sec",
    "ngram",
    "ngram_order",
    "count",
    "raw_date",
];

const COUNT_COLS: &[&str] = &["ngram", "token", "pos_tag", "ngram_order", "count"];

/// Sorted POS tags recognized when splitting trailing `_POS` suffixes.
const POS_TAGS: &[&str] = &[
    "ADJ", "ADP", "ADV", "AUX", "CCONJ", "CONJ", "DET", "DOT", "END", "INTJ", "NOUN", "NUM",
    "PART", "PRON", "PROPN", "PRT", "PUNCT", "ROOT", "SCONJ", "START", "SYM", "VERB", "X",
];

fn err_parse(msg: impl Into<String>) -> RefineError {
    RefineError::CsvParse(msg.into())
}

fn check_bytes(text: &str, label: &str) -> Result<(), RefineError> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(err_parse(format!(
            "{label} input exceeds {MAX_IMPORT_BYTES} bytes"
        )));
    }
    Ok(())
}

fn check_budget(rows: usize, cols: usize, max_rows: usize, label: &str) -> Result<(), RefineError> {
    if rows > max_rows {
        return Err(err_parse(format!("{label} exceeds {max_rows} rows")));
    }
    let total = (rows as u64).saturating_mul(cols as u64);
    if total > MAX_TOTAL_CELLS {
        return Err(err_parse(format!(
            "{label} exceeds {MAX_TOTAL_CELLS} total cells"
        )));
    }
    Ok(())
}

fn is_pos_tag(s: &str) -> bool {
    POS_TAGS.binary_search(&s).is_ok()
}

/// Splits space-separated syntactic ngram tokens of the form
/// `word/POS/dep/head_idx` from the right so slashes inside `word`
/// (e.g. `and/or/CCONJ/conj/2`) stay intact.
///
/// Returns `(tokens, pos_tags, dep_labels)` space-joined.
pub fn split_syntactic_tokens(syn: &str) -> (String, String, String) {
    let mut tokens: Vec<&str> = Vec::new();
    let mut pos_tags: Vec<&str> = Vec::new();
    let mut dep_labels: Vec<&str> = Vec::new();

    for raw_tok in syn.split_whitespace() {
        if let Some((before_head, head)) = raw_tok.rsplit_once('/') {
            if !head.is_empty() && head.bytes().all(|b| b.is_ascii_digit()) {
                if let Some((before_dep, dep)) = before_head.rsplit_once('/') {
                    if let Some((word, pos)) = before_dep.rsplit_once('/') {
                        if !word.is_empty() && !pos.is_empty() && !dep.is_empty() {
                            tokens.push(word);
                            pos_tags.push(pos);
                            dep_labels.push(dep);
                            continue;
                        }
                    }
                }
            }
        }
        tokens.push(raw_tok);
        pos_tags.push("_");
        dep_labels.push("_");
    }

    (tokens.join(" "), pos_tags.join(" "), dep_labels.join(" "))
}

/// Imports Google Syntactic Ngrams TSV lines
/// (`head_word\tsyntactic_ngram\ttotal_count[\tyear,count...]`) into an
/// 8-column [`Grid`].
pub fn import_syntactic_ngrams(text: &str) -> Result<Grid, RefineError> {
    import_syntactic_ngrams_capped(text, MAX_IMPORT_ROWS)
}

fn import_syntactic_ngrams_capped(text: &str, max_rows: usize) -> Result<Grid, RefineError> {
    check_bytes(text, "syntactic ngrams")?;
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Row> = Vec::new();

    for (line_idx, raw_line) in body.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 3 {
            return Err(err_parse(format!(
                "syntactic ngrams line {} has {} fields (expected >= 3)",
                line_idx + 1,
                fields.len()
            )));
        }
        let head_word = fields[0].trim();
        let syn = fields[1].trim();
        if head_word.is_empty() || syn.is_empty() {
            return Err(err_parse(format!(
                "syntactic ngrams line {} has empty head_word or syntactic_ngram",
                line_idx + 1
            )));
        }
        let total_count = fields[2]
            .trim()
            .parse::<u64>()
            .map_err(|_| err_parse(format!("invalid total_count on line {}", line_idx + 1)))?;
        let (tokens, pos_tags, dep_labels) = split_syntactic_tokens(syn);

        if fields.len() == 3 {
            check_budget(rows.len() + 1, SYN_COLS.len(), max_rows, "syntactic ngrams")?;
            rows.push(Row::from_values(vec![
                CellValue::string(head_word),
                CellValue::string(syn),
                CellValue::string(tokens),
                CellValue::string(pos_tags),
                CellValue::string(dep_labels),
                CellValue::number(total_count as f64),
                CellValue::Null,
                CellValue::Null,
            ]));
        } else {
            let mut emitted = false;
            for tup in &fields[3..] {
                let t = tup.trim();
                if t.is_empty() {
                    continue;
                }
                let Some((y_raw, c_raw)) = t.split_once(',') else {
                    return Err(err_parse(format!(
                        "invalid year,count tuple {t:?} on line {}",
                        line_idx + 1
                    )));
                };
                let year = y_raw
                    .trim()
                    .parse::<i32>()
                    .map_err(|_| err_parse(format!("invalid year {y_raw:?} on line {}", line_idx + 1)))?;
                let count = c_raw
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| err_parse(format!("invalid count {c_raw:?} on line {}", line_idx + 1)))?;
                check_budget(rows.len() + 1, SYN_COLS.len(), max_rows, "syntactic ngrams")?;
                rows.push(Row::from_values(vec![
                    CellValue::string(head_word),
                    CellValue::string(syn),
                    CellValue::string(tokens.clone()),
                    CellValue::string(pos_tags.clone()),
                    CellValue::string(dep_labels.clone()),
                    CellValue::number(total_count as f64),
                    CellValue::number(year as f64),
                    CellValue::number(count as f64),
                ]));
                emitted = true;
            }
            if !emitted {
                check_budget(rows.len() + 1, SYN_COLS.len(), max_rows, "syntactic ngrams")?;
                rows.push(Row::from_values(vec![
                    CellValue::string(head_word),
                    CellValue::string(syn),
                    CellValue::string(tokens),
                    CellValue::string(pos_tags),
                    CellValue::string(dep_labels),
                    CellValue::number(total_count as f64),
                    CellValue::Null,
                    CellValue::Null,
                ]));
            }
        }
    }

    if rows.is_empty() {
        return Err(err_parse("syntactic ngrams input contains no rows"));
    }

    let cm = ColumnModel::new(SYN_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

/// Parses a GDELT ngram filename of the form
/// `<STATION>_<YYYYMMDD>_<HHMMSS>.ngrams.*`, returning `(source, raw_date)`.
pub fn parse_gdelt_filename(path: &str) -> (Option<String>, Option<String>) {
    let base = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .trim();
    let stem = match base.find(".ngrams") {
        Some(pos) => &base[..pos],
        None => match base.find('.') {
            Some(pos) => &base[..pos],
            None => base,
        },
    };

    let parts: Vec<&str> = stem.split('_').collect();
    if parts.len() >= 3 {
        let time = parts[parts.len() - 1];
        let date = parts[parts.len() - 2];
        let station = parts[..parts.len() - 2].join("_");
        let date_ok = date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit());
        let time_ok = time.len() == 6 && time.bytes().all(|b| b.is_ascii_digit());
        if !station.is_empty() && date_ok && time_ok {
            return (Some(station), Some(format!("{date}_{time}")));
        }
    }
    (None, None)
}

fn ngram_order(ngram: &str) -> u64 {
    ngram.split_whitespace().count() as u64
}

fn opt_cell(s: Option<&str>) -> CellValue {
    match s.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => CellValue::string(v),
        None => CellValue::Null,
    }
}

/// Imports GDELT broadcast/web ngram TSV lines into a 6-column [`Grid`]
/// (`source`, `offset_sec`, `ngram`, `ngram_order`, `count`, `raw_date`).
///
/// Skips blank and `#` comment lines and supports:
/// - 2-col timestamp: `offset_sec\tngram`
/// - 2-col count: `ngram\tcount` (when col 0 is non-numeric and col 1 is `u64`)
/// - 3-col timestamp: `offset_sec\tngram\tcount` (or `raw_date\tngram\tcount`)
/// - 4-col summary: `raw_date\tsource\tngram\tcount`
pub fn import_gdelt_ngrams(
    text: &str,
    default_source: Option<&str>,
    default_date: Option<&str>,
) -> Result<Grid, RefineError> {
    import_gdelt_ngrams_capped(text, default_source, default_date, MAX_IMPORT_ROWS)
}

fn import_gdelt_ngrams_capped(
    text: &str,
    default_source: Option<&str>,
    default_date: Option<&str>,
    max_rows: usize,
) -> Result<Grid, RefineError> {
    check_bytes(text, "GDELT ngrams")?;
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Row> = Vec::new();

    for (line_idx, raw_line) in body.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let (source, offset_sec, ngram, count, raw_date) = match fields.len() {
            2 => {
                let a = fields[0].trim();
                let b = fields[1].trim();
                if let Ok(off) = a.parse::<f64>() {
                    if off.is_finite() {
                        (default_source, Some(off), b, 1u64, default_date)
                    } else {
                        return Err(err_parse(format!("non-finite offset on line {}", line_idx + 1)));
                    }
                } else if let Ok(cnt) = b.parse::<u64>() {
                    (default_source, None, a, cnt, default_date)
                } else {
                    return Err(err_parse(format!(
                        "unrecognized 2-col GDELT line {}",
                        line_idx + 1
                    )));
                }
            }
            3 => {
                let a = fields[0].trim();
                let ng = fields[1].trim();
                let cnt = fields[2]
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| err_parse(format!("invalid GDELT count on line {}", line_idx + 1)))?;
                if let Ok(off) = a.parse::<f64>() {
                    if off.is_finite() {
                        (default_source, Some(off), ng, cnt, default_date)
                    } else {
                        return Err(err_parse(format!("non-finite offset on line {}", line_idx + 1)));
                    }
                } else {
                    (default_source, None, ng, cnt, Some(a))
                }
            }
            4 => {
                let dt = fields[0].trim();
                let src = fields[1].trim();
                let ng = fields[2].trim();
                let cnt = fields[3]
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| err_parse(format!("invalid GDELT count on line {}", line_idx + 1)))?;
                (Some(src), None, ng, cnt, Some(dt))
            }
            n => {
                return Err(err_parse(format!(
                    "GDELT line {} has {n} fields (expected 2, 3, or 4)",
                    line_idx + 1
                )));
            }
        };

        if ngram.is_empty() {
            return Err(err_parse(format!(
                "GDELT line {} has empty ngram",
                line_idx + 1
            )));
        }
        check_budget(rows.len() + 1, GDELT_COLS.len(), max_rows, "GDELT ngrams")?;
        rows.push(Row::from_values(vec![
            opt_cell(source),
            offset_sec.map_or(CellValue::Null, CellValue::number),
            CellValue::string(ngram),
            CellValue::number(ngram_order(ngram) as f64),
            CellValue::number(count as f64),
            opt_cell(raw_date),
        ]));
    }

    if rows.is_empty() {
        return Err(err_parse("GDELT ngrams input contains no rows"));
    }

    let cm = ColumnModel::new(GDELT_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

fn split_count_token_pos(ngram: &str) -> (String, Option<String>) {
    let mut toks: Vec<&str> = Vec::new();
    let mut tags: Vec<&str> = Vec::new();
    let mut any_tag = false;
    for tok in ngram.split_whitespace() {
        if let Some((prefix, suffix)) = tok.rsplit_once('_') {
            if !prefix.is_empty() && is_pos_tag(suffix) {
                toks.push(prefix);
                tags.push(suffix);
                any_tag = true;
                continue;
            }
        }
        toks.push(tok);
        tags.push("_");
    }
    let pos_tag = if any_tag { Some(tags.join(" ")) } else { None };
    (toks.join(" "), pos_tag)
}

/// Imports 2-column static ngram frequency lists (e.g. Web 1T: `ngram\tcount`)
/// into a 5-column [`Grid`] (`ngram`, `token`, `pos_tag`, `ngram_order`, `count`).
pub fn import_ngram_counts(text: &str) -> Result<Grid, RefineError> {
    import_ngram_counts_capped(text, MAX_IMPORT_ROWS)
}

fn import_ngram_counts_capped(text: &str, max_rows: usize) -> Result<Grid, RefineError> {
    check_bytes(text, "ngram counts")?;
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Row> = Vec::new();

    for (line_idx, raw_line) in body.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((ng_raw, cnt_raw)) = line.split_once('\t') else {
            return Err(err_parse(format!(
                "ngram counts line {} missing tab separator",
                line_idx + 1
            )));
        };
        if cnt_raw.contains('\t') {
            return Err(err_parse(format!(
                "ngram counts line {} has extra tab fields (expected 2)",
                line_idx + 1
            )));
        }
        let ngram = ng_raw.trim();
        if ngram.is_empty() {
            return Err(err_parse(format!(
                "ngram counts line {} has empty ngram",
                line_idx + 1
            )));
        }
        let count = cnt_raw
            .trim()
            .parse::<u64>()
            .map_err(|_| err_parse(format!("invalid count on line {}", line_idx + 1)))?;
        let (token, pos_tag) = split_count_token_pos(ngram);
        check_budget(rows.len() + 1, COUNT_COLS.len(), max_rows, "ngram counts")?;
        rows.push(Row::from_values(vec![
            CellValue::string(ngram),
            CellValue::string(token),
            pos_tag.map_or(CellValue::Null, CellValue::string),
            CellValue::number(ngram_order(ngram) as f64),
            CellValue::number(count as f64),
        ]));
    }

    if rows.is_empty() {
        return Err(err_parse("ngram counts input contains no rows"));
    }

    let cm = ColumnModel::new(COUNT_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Preserves slashes inside tokens when peeling POS/dep/head from right.
    #[test]
    fn syn_tokens_embedded_slashes() {
        let (toks, pos, dep) = split_syntactic_tokens("and/or/CCONJ/conj/2 cat/NOUN/ROOT/0 plain");
        assert_eq!(toks, "and/or cat plain");
        assert_eq!(pos, "CCONJ NOUN _");
        assert_eq!(dep, "conj ROOT _");
    }

    // Verifies syntactic ngram expansion and summary-only row handling.
    #[test]
    fn syn_ngrams_round_trip() {
        let data = concat!(
            "runs\tdog/NOUN/nsubj/2 runs/VERB/ROOT/0\t15\t1990,5\t2000,10\n",
            "walk\tcat/NOUN/nsubj/0\t3\n",
        );
        let g = import_syntactic_ngrams(data).unwrap();
        assert_eq!(g.len(), 3);
        let r0 = g.row(0).unwrap();
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::string("dog runs"));
        assert_eq!(r0.get(6).unwrap().value(), &CellValue::number(1990.0));
        assert_eq!(r0.get(7).unwrap().value(), &CellValue::number(5.0));
        assert_eq!(g.row(2).unwrap().get(6).unwrap().value(), &CellValue::Null);
    }

    // Checks GDELT filename parsing and all four TSV line layouts.
    #[test]
    fn gdelt_filename_and_layouts() {
        let (src, dt) = parse_gdelt_filename("/tmp/CNN_20240115_120000.ngrams.txt.gz");
        assert_eq!(src.as_deref(), Some("CNN"));
        assert_eq!(dt.as_deref(), Some("20240115_120000"));
        assert_eq!(parse_gdelt_filename("plain.txt"), (None, None));

        let data = concat!(
            "# comment\n",
            "12.5\tbreaking news\n",
            "25\tweather alert\t3\n",
            "20240115\tBBC\tworld cup\t9\n",
            "climate change\t42\n",
        );
        let g = import_gdelt_ngrams(data, src.as_deref(), dt.as_deref()).unwrap();
        assert_eq!(g.len(), 4);
        assert_eq!(g.row(0).unwrap().get(0).unwrap().value(), &CellValue::string("CNN"));
        assert_eq!(g.row(0).unwrap().get(1).unwrap().value(), &CellValue::number(12.5));
        assert_eq!(g.row(1).unwrap().get(4).unwrap().value(), &CellValue::number(3.0));
        assert_eq!(g.row(2).unwrap().get(0).unwrap().value(), &CellValue::string("BBC"));
        assert_eq!(g.row(3).unwrap().get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(g.row(3).unwrap().get(4).unwrap().value(), &CellValue::number(42.0));
    }

    // Verifies 2-col static frequency counts and row-cap enforcement.
    #[test]
    fn ngram_counts_and_row_cap() {
        let data = "foo_bar_NOUN run\t120\nplain_tok\t7\n";
        let g = import_ngram_counts(data).unwrap();
        assert_eq!(g.len(), 2);
        let r0 = g.row(0).unwrap();
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("foo_bar run"));
        assert_eq!(r0.get(2).unwrap().value(), &CellValue::string("NOUN _"));
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::number(2.0));
        assert_eq!(r0.get(4).unwrap().value(), &CellValue::number(120.0));
        assert_eq!(g.row(1).unwrap().get(2).unwrap().value(), &CellValue::Null);

        assert!(import_ngram_counts_capped(data, 1).is_err());
        assert!(import_ngram_counts("bad line\n").is_err());
    }
}
