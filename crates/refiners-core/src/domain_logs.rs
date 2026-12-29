//! Pure-Rust bounded importers for Linguistics (CoNLL-U), HTTP access logs
//! (Common/Combined Log Format), and Healthcare HL7 v2 pipe-delimited messages.
//!
//! Zero `unsafe`, zero network calls, zero new dependencies, zero PHI
//! persistence, and `wasm32`-clean.

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::importer::{MAX_COLUMNS, MAX_IMPORT_BYTES, MAX_IMPORT_ROWS, MAX_TOTAL_CELLS};
use crate::row::Row;
use crate::value::CellValue;

const CONLLU_COLS: &[&str] = &[
    "sent_id", "id", "form", "lemma", "upos", "xpos", "feats", "head", "deprel", "deps", "misc",
];

const ACCESS_LOG_COLS: &[&str] = &[
    "host",
    "ident",
    "user",
    "timestamp",
    "method",
    "path",
    "protocol",
    "status",
    "bytes",
    "referer",
    "user_agent",
];

fn err_parse(msg: impl Into<String>) -> RefineError {
    RefineError::CsvParse(msg.into())
}

fn check_bytes(input: &str, label: &str) -> Result<(), RefineError> {
    if input.len() > MAX_IMPORT_BYTES {
        return Err(err_parse(format!(
            "{label} input exceeds {MAX_IMPORT_BYTES} bytes"
        )));
    }
    Ok(())
}

fn check_budget(rows: usize, cols: usize, label: &str) -> Result<(), RefineError> {
    if rows > MAX_IMPORT_ROWS {
        return Err(err_parse(format!(
            "{label} exceeds {MAX_IMPORT_ROWS} rows"
        )));
    }
    if cols > MAX_COLUMNS {
        return Err(err_parse(format!(
            "{label} exceeds {MAX_COLUMNS} columns"
        )));
    }
    let total = (rows as u64).saturating_mul(cols as u64);
    if total > MAX_TOTAL_CELLS {
        return Err(err_parse(format!(
            "{label} exceeds {MAX_TOTAL_CELLS} total cells"
        )));
    }
    Ok(())
}

fn opt_str_or_null(s: &str, null_tok: &str) -> CellValue {
    if s.is_empty() || s == null_tok {
        CellValue::Null
    } else {
        CellValue::string(s)
    }
}

/// Imports a Universal Dependencies CoNLL-U document into a 11-column grid
/// (`sent_id` plus the 10 standard CoNLL-U columns), tracking `# sent_id` and
/// `# text` comments and mapping `_` to `Null`.
pub fn import_conllu(input: &str) -> Result<Grid, RefineError> {
    check_bytes(input, "CoNLL-U")?;
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    let mut rows: Vec<Row> = Vec::new();
    let mut cur_sent_id: Option<String> = None;
    let mut _cur_text: Option<&str> = None;

    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            cur_sent_id = None;
            _cur_text = None;
            continue;
        }
        if line.starts_with('#') {
            if let Some(rest) = line.strip_prefix("# sent_id =") {
                let id = rest.trim();
                cur_sent_id = if id.is_empty() {
                    None
                } else {
                    Some(id.to_string())
                };
            } else if let Some(rest) = line.strip_prefix("# text =") {
                _cur_text = Some(rest.trim());
            }
            continue;
        }

        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 10 {
            return Err(err_parse(format!(
                "CoNLL-U line {} has {} fields (expected 10)",
                idx + 1,
                fields.len()
            )));
        }

        let next_rows = rows.len() + 1;
        check_budget(next_rows, CONLLU_COLS.len(), "CoNLL-U")?;

        let mut vals = Vec::with_capacity(CONLLU_COLS.len());
        vals.push(match &cur_sent_id {
            Some(id) => CellValue::string(id.clone()),
            None => CellValue::Null,
        });
        for f in fields {
            vals.push(opt_str_or_null(f, "_"));
        }
        rows.push(Row::from_values(vals));
    }

    if rows.is_empty() {
        return Err(err_parse("CoNLL-U input contains no token rows"));
    }

    let cm = ColumnModel::new(CONLLU_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

/// Imports Apache/Nginx Common or Combined Log Format lines into an 11-column
/// grid (`host`, `ident`, `user`, `timestamp`, `method`, `path`, `protocol`,
/// `status`, `bytes`, `referer`, `user_agent`), mapping `-` to `Null`.
pub fn import_access_log(input: &str) -> Result<Grid, RefineError> {
    check_bytes(input, "access log")?;
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    let mut rows: Vec<Row> = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parsed = parse_access_log_line(line)
            .ok_or_else(|| err_parse(format!("malformed access log line {}", idx + 1)))?;
        check_budget(rows.len() + 1, ACCESS_LOG_COLS.len(), "access log")?;
        rows.push(Row::from_values(parsed));
    }

    if rows.is_empty() {
        return Err(err_parse("access log input contains no log entries"));
    }

    let cm = ColumnModel::new(ACCESS_LOG_COLS.iter().map(|s| (*s).to_string()).collect())?;
    Grid::with_rows(cm, rows)
}

fn take_word(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(pos) => Some((&s[..pos], &s[pos..])),
        None => Some((s, "")),
    }
}

fn take_bracketed(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start().strip_prefix('[')?;
    let end = s.find(']')?;
    Some((&s[..end], &s[end + 1..]))
}

fn take_quoted(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, ch)) = chars.next() {
        if ch == '\\' {
            if let Some((_, esc)) = chars.next() {
                out.push(esc);
            }
        } else if ch == '"' {
            return Some((out, &s[i + 1..]));
        } else {
            out.push(ch);
        }
    }
    None
}

fn parse_access_log_line(line: &str) -> Option<Vec<CellValue>> {
    let (host, rest) = take_word(line)?;
    let (ident, rest) = take_word(rest)?;
    let (user, rest) = take_word(rest)?;
    let (ts, rest) = take_bracketed(rest)?;
    let (req, rest) = take_quoted(rest)?;
    let (status_tok, rest) = take_word(rest)?;
    let (bytes_tok, rest) = take_word(rest)?;

    let mut req_parts = req.split_whitespace();
    let method = req_parts.next().unwrap_or("");
    let path = req_parts.next().unwrap_or("");
    let protocol = req_parts.next().unwrap_or("");

    let status = if status_tok == "-" {
        CellValue::Null
    } else {
        match status_tok.parse::<f64>() {
            Ok(n) if n.is_finite() => CellValue::number(n),
            _ => CellValue::string(status_tok),
        }
    };
    let bytes = if bytes_tok == "-" {
        CellValue::Null
    } else {
        match bytes_tok.parse::<f64>() {
            Ok(n) if n.is_finite() => CellValue::number(n),
            _ => CellValue::string(bytes_tok),
        }
    };

    let rest_trim = rest.trim_start();
    let (referer, user_agent) = if rest_trim.starts_with('"') {
        let (r_str, rem) = take_quoted(rest_trim)?;
        let ua_trim = rem.trim_start();
        let ua_val = if ua_trim.starts_with('"') {
            let (u_str, _) = take_quoted(ua_trim)?;
            opt_str_or_null(&u_str, "-")
        } else {
            CellValue::Null
        };
        (opt_str_or_null(&r_str, "-"), ua_val)
    } else {
        (CellValue::Null, CellValue::Null)
    };

    Some(vec![
        opt_str_or_null(host, "-"),
        opt_str_or_null(ident, "-"),
        opt_str_or_null(user, "-"),
        opt_str_or_null(ts, "-"),
        opt_str_or_null(method, "-"),
        opt_str_or_null(path, "-"),
        opt_str_or_null(protocol, "-"),
        status,
        bytes,
        referer,
        user_agent,
    ])
}

/// Imports HL7 v2 pipe-delimited messages into a grid with columns
/// `msg_index`, `segment`, `seq`, and dynamic `field_1..field_N`, respecting
/// each `MSH` header's field separator character.
pub fn import_hl7_v2(input: &str) -> Result<Grid, RefineError> {
    check_bytes(input, "HL7 v2")?;
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    let mut records: Vec<(usize, String, usize, Vec<String>)> = Vec::new();
    let mut msg_index = 0usize;
    let mut seen_any = false;
    let mut seq = 0usize;
    let mut sep = '|';
    let mut max_fields = 0usize;

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if line.len() < 4 {
            return Err(err_parse(format!("HL7 v2 segment too short: {line:?}")));
        }

        let seg = &line[..3];
        if !seg.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(err_parse(format!("invalid HL7 v2 segment name: {seg:?}")));
        }

        let fields: Vec<String> = if seg == "MSH" {
            if seen_any {
                msg_index += 1;
                seq = 0;
            }
            sep = line.chars().nth(3).unwrap_or('|');
            let mut f = Vec::new();
            // MSH-1 is the field separator itself.
            f.push(sep.to_string());
            let after_sep = &line[3 + sep.len_utf8()..];
            for part in after_sep.split(sep) {
                f.push(part.to_string());
            }
            f
        } else {
            let after_seg = &line[3..];
            let body = after_seg.strip_prefix(sep).unwrap_or(after_seg);
            body.split(sep).map(|s| s.to_string()).collect()
        };

        seen_any = true;
        seq += 1;
        if fields.len() > max_fields {
            max_fields = fields.len();
        }
        let col_count = 3usize.saturating_add(max_fields);
        check_budget(records.len() + 1, col_count, "HL7 v2")?;
        records.push((msg_index, seg.to_string(), seq, fields));
    }

    if records.is_empty() {
        return Err(err_parse("HL7 v2 input contains no segments"));
    }

    let mut cols = Vec::with_capacity(3 + max_fields);
    cols.push("msg_index".to_string());
    cols.push("segment".to_string());
    cols.push("seq".to_string());
    for i in 1..=max_fields {
        cols.push(format!("field_{i}"));
    }

    let mut rows = Vec::with_capacity(records.len());
    for (mi, seg, s, fields) in records {
        let mut vals = Vec::with_capacity(cols.len());
        vals.push(CellValue::number(mi as f64));
        vals.push(CellValue::string(seg));
        vals.push(CellValue::number(s as f64));
        for f in fields {
            if f.is_empty() {
                vals.push(CellValue::Null);
            } else {
                vals.push(CellValue::string(f));
            }
        }
        while vals.len() < cols.len() {
            vals.push(CellValue::Null);
        }
        rows.push(Row::from_values(vals));
    }

    let cm = ColumnModel::new(cols)?;
    Grid::with_rows(cm, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verifies CoNLL-U parsing, sent_id tracking, and '_' -> Null mapping.
    #[test]
    fn conllu_parse_and_null_map() {
        let doc = concat!(
            "# sent_id = s1\n",
            "# text = Hello world\n",
            "1\tHello\thello\tINTJ\t_\t_\t0\troot\t_\t_\n",
            "2\tworld\tworld\tNOUN\tNN\t_\t1\tvocative\t_\t_\n",
            "\n",
            "1\tAgain\tagain\tADV\t_\t_\t0\troot\t_\t_\n",
        );
        let g = import_conllu(doc).unwrap();
        assert_eq!(g.column_model().len(), 11);
        assert_eq!(g.len(), 3);
        let r0 = g.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::string("s1"));
        assert_eq!(r0.get(5).unwrap().value(), &CellValue::Null);
        assert_eq!(g.row(2).unwrap().get(0).unwrap().value(), &CellValue::Null);
    }

    // Checks Apache/Nginx Common and Combined log line parsing.
    #[test]
    fn access_log_common_and_combined() {
        let doc = concat!(
            "127.0.0.1 - alice [10/Oct/2024:13:55:36 +0000] \"GET /index.html HTTP/1.1\" 200 1024\n",
            "10.0.0.2 - - [10/Oct/2024:13:55:37 +0000] \"POST /api HTTP/2\" 404 - \"-\" \"curl/8.0\"\n",
        );
        let g = import_access_log(doc).unwrap();
        assert_eq!(g.len(), 2);
        let r0 = g.row(0).unwrap();
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::Null);
        assert_eq!(r0.get(7).unwrap().value(), &CellValue::number(200.0));
        assert_eq!(r0.get(8).unwrap().value(), &CellValue::number(1024.0));
        let r1 = g.row(1).unwrap();
        assert_eq!(r1.get(8).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(9).unwrap().value(), &CellValue::Null);
        assert_eq!(r1.get(10).unwrap().value(), &CellValue::string("curl/8.0"));
    }

    // Checks HL7 v2 MSH separator handling and multi-message indexing.
    #[test]
    fn hl7_v2_msh_and_dynamic_fields() {
        let doc = concat!(
            "MSH|^~\\&|LAB|HOSP|REC|DEST|20240101||ORU^R01|1|P|2.5\n",
            "PID|1||12345||Doe^Jane\n",
            "MSH#^~\\&#LAB2#HOSP\n",
        );
        let g = import_hl7_v2(doc).unwrap();
        assert_eq!(g.len(), 3);
        let r0 = g.row(0).unwrap();
        assert_eq!(r0.get(0).unwrap().value(), &CellValue::number(0.0));
        assert_eq!(r0.get(1).unwrap().value(), &CellValue::string("MSH"));
        assert_eq!(r0.get(3).unwrap().value(), &CellValue::string("|"));
        let r2 = g.row(2).unwrap();
        assert_eq!(r2.get(0).unwrap().value(), &CellValue::number(1.0));
        assert_eq!(r2.get(3).unwrap().value(), &CellValue::string("#"));
    }

    // Verifies empty and malformed inputs fail with CsvParse errors.
    #[test]
    fn domain_logs_empty_and_caps() {
        assert!(import_conllu("# comment only\n").is_err());
        assert!(import_conllu("1\tbad\n").is_err());
        assert!(import_access_log("  \n").is_err());
        assert!(import_access_log("not a log line").is_err());
        assert!(import_hl7_v2("").is_err());
        assert!(import_hl7_v2("XX").is_err());
    }
}
