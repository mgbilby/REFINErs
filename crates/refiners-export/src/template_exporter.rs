//! Templating export powered by [minijinja](https://crates.io/crates/minijinja)
//! (Jinja2 syntax).
//!
//! # Syntax mapping from OpenRefine's templating exporter
//!
//! OpenRefine's templating exporter applies a *row template* to every
//! row, wrapped by a prefix and a suffix, and evaluates `{{GREL}}`
//! expressions and `${column}` references inside it. minijinja has no
//! GREL, so the mapping is:
//!
//! | OpenRefine templating exporter | minijinja template |
//! |---|---|
//! | prefix + row template + suffix | one template; the row template becomes the body of `{% for row in rows %}…{% endfor %}` |
//! | `${column name}` | `{{ row["column name"] }}` (or `{{ row.columnname }}` when the name is a valid identifier) |
//! | `{{GREL expression}}` | Jinja2 expressions over the row map; GREL itself is not evaluated inside templates (precompute columns with refiners-core's GREL engine if needed) |
//! | per-row position | `loop.index` / `loop.index0` inside the `for` loop |
//!
//! # Context
//!
//! * `rows` — array of maps, column name → cell value. Cell values map
//!   as follows: null → none, string → string, number → number,
//!   boolean → boolean, date → the ISO-8601 UTC string, error → a map
//!   `{"error": "<message>"}` (the same shape as the JSON exporter).
//!   Note minijinja prints values Python-style: booleans render as
//!   `True`/`False` and none renders as `None`.
//!   With [`TemplateExportOptions::skip_blank`] set, blank cells (null
//!   or empty string — [`CellValue::is_blank`]) are omitted from the
//!   row map entirely (the column key is absent, so `row[col] is
//!   defined` is false), and rows whose cells are all blank are
//!   dropped from `rows` (#1870).
//! * `columns` — array of column names, in grid order.
//! * `row_count` — number of exported rows (after blank-row dropping
//!   when `skip_blank` is set).
//!
//! # Escaping
//!
//! Escaping is format-aware via [`TemplateExportOptions::html`]: with
//! `html: true` values print with minijinja's `AutoEscape::Html`
//! (`<`, `>`, `&`, `"`, `'`, `/` are escaped); with the default
//! `html: false` output is plain text with no auto-escaping, matching
//! OpenRefine, whose templating exporter emits raw text. The `e` /
//! `escape` and `safe` filters are always available for explicit
//! control.
//!
//! # Resource budgets (DoS guards)
//!
//! Templates are untrusted input (they can be pasted into the UI), so
//! rendering is bounded:
//!
//! * [`MAX_TEMPLATE_BYTES`] caps the template source size.
//! * [`MAX_OUTPUT_BYTES`] caps the rendered output size. The cap
//!   binds DURING rendering: output streams through a capped writer
//!   (`CappedWriter`, private to this module) via minijinja's
//!   `render_captured_to`, which
//!   aborts the render as soon as a write would exceed the limit —
//!   the offending chunk is rejected before it is copied, so a
//!   runaway template cannot make the exporter materialize more than
//!   the cap before failing. Block-capture constructs that would buffer
//!   output inside the engine beyond this writer are rejected at parse
//!   time by both validation and export.
//! * [`RENDER_FUEL_BUDGET`] is the base minijinja *fuel* budget for one
//!   render (requires the crate's `fuel` feature): every VM
//!   instruction costs one fuel and every output byte costs 1/64 fuel,
//!   so runaway loops (`{% for %}` over large ranges) fail with an
//!   "engine ran out of fuel" error instead of freezing the tab.
//!   For large grids the budget scales with selected row count at
//!   [`RENDER_FUEL_PER_ROW`] per row, clamped between
//!   [`RENDER_FUEL_BUDGET`] and [`MAX_RENDER_FUEL_BUDGET`].
//!   Fuel charges output bytes only AFTER they are written, so on its
//!   own it would permit up to ~512 MiB of output materialization at
//!   the base budget before tripping — which is why the output cap
//!   is enforced during rendering rather than afterwards. Capture
//!   buffering is prevented separately by parse-time rejection.
//!
//! The environment is built with [`minijinja::Environment::empty`]
//! plus an explicit allowlist (the `e`/`escape`/`escape_html`/
//! `escape_xml`/`escape_csv`/`escape_url`/`safe`/`jsonize`/`chomp`/
//! `substring`/`to_num`/`to_str` filters and the
//! `none`/`defined`/`undefined` tests) instead of `Environment::new()`,
//! whose defaults load every builtin filter, test and global function
//! (`range`, `dict`, `lipsum`, …) — unnecessary surface for a data
//! exporter. Templates using non-allowlisted builtins fail with an
//! unknown-filter/function error.
//!
//! # Example
//!
//! ```text
//! {% for row in rows %}{{ loop.index }}. {% for col in columns %}{{ row[col] }}{% if not loop.last %}, {% endif %}{% endfor %}
//! {% endfor %}
//! ```
//!
//! The same template is available as [`EXAMPLE_TEMPLATE`].


use refiners_core::{CellValue, Grid};

use crate::error::ExportError;

/// A generic example template: one line per row, listing every column
/// value in grid order.
pub const EXAMPLE_TEMPLATE: &str = "{% for row in rows %}{{ loop.index }}. {% for col in columns %}{{ row[col] }}{% if not loop.last %}, {% endif %}{% endfor %}\n{% endfor %}";

/// Maximum accepted template source size, in bytes (64 KiB).
pub const MAX_TEMPLATE_BYTES: usize = 64 * 1024;
/// Maximum rendered output size, in bytes (16 MiB — default for browser/WASM).
pub const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum rendered output size for native server exports (256 MiB).
pub const NATIVE_MAX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Base fuel budget for a single render: roughly 8M VM instructions
/// (each instruction costs one fuel) or 512 MiB of output-byte charges,
/// whichever is hit first. Fuel charges output bytes only after they
/// are written, so on its own it would permit ~512 MiB of
/// materialization before tripping; the output cap
/// ([`MAX_OUTPUT_BYTES`]) is therefore enforced during rendering via
/// a capped writer and binds first for direct output. Larger grids
/// scale up via [`RENDER_FUEL_PER_ROW`] up to
/// [`MAX_RENDER_FUEL_BUDGET`]; block-capture buffering is rejected
/// separately at parse time.
pub const RENDER_FUEL_BUDGET: u64 = 8_000_000;
/// Per-row fuel allowance when scaling the render budget for large
/// grids so single-pass row templates (including inner column loops)
/// complete at 1M rows without exhausting the base budget.
pub const RENDER_FUEL_PER_ROW: u64 = 256;
/// Strict upper cap on the scaled render fuel budget (256M VM
/// instructions) so runaway nested loops stay bounded even on huge
/// grids.
pub const MAX_RENDER_FUEL_BUDGET: u64 = 256_000_000;

/// Returns the fuel budget for rendering `row_count` selected rows:
/// uses [`RENDER_FUEL_BUDGET`] as the floor, scales linearly by
/// [`RENDER_FUEL_PER_ROW`], and caps at [`MAX_RENDER_FUEL_BUDGET`].
#[inline]
fn render_fuel_budget(row_count: usize) -> u64 {
    (row_count as u64)
        .saturating_mul(RENDER_FUEL_PER_ROW)
        .clamp(RENDER_FUEL_BUDGET, MAX_RENDER_FUEL_BUDGET)
}

/// Options for [`export_template`].
#[derive(Clone, Debug)]
pub struct TemplateExportOptions<'a> {
    /// The minijinja template source. Capped at [`MAX_TEMPLATE_BYTES`].
    pub template: &'a str,
    /// Subset of row indices to export, in the given order.
    /// `None` exports all rows.
    pub rows: Option<&'a [usize]>,
    /// Render with HTML auto-escaping (`AutoEscape::Html`). Defaults to
    /// `false`: plain-text output with no auto-escaping, matching
    /// OpenRefine's raw-text templating exporter.
    pub html: bool,
    /// Exclude blank values when rendering (#1870). Blank means
    /// [`CellValue::is_blank`]: null or an empty string. When set,
    /// blank cells are omitted from each row map (the column key is
    /// absent, so templates can test `row[col] is defined`), and rows
    /// whose cells are all blank are dropped from `rows` and
    /// `row_count`. Defaults to `false`, which keeps the output
    /// byte-identical to earlier versions.
    pub skip_blank: bool,
}

impl<'a> Default for TemplateExportOptions<'a> {
    fn default() -> Self {
        Self {
            template: EXAMPLE_TEMPLATE,
            rows: None,
            html: false,
            skip_blank: false,
        }
    }
}

/// Converts a cell value to a minijinja value (see module docs).
fn cell_to_value(value: &CellValue) -> minijinja::Value {
    match value {
        CellValue::Null => minijinja::Value::from(()),
        CellValue::String(s) => minijinja::Value::from(s.as_str()),
        CellValue::Number(n) => minijinja::Value::from(*n),
        CellValue::Boolean(b) => minijinja::Value::from(*b),
        CellValue::Date(iso) => minijinja::Value::from(iso.as_str()),
        CellValue::Error(msg) => {
            minijinja::Value::from_pairs([("error", minijinja::Value::from(msg.as_str()))])
        }
    }
}

/// Maximum recursion depth for the `jsonize` filter.
const MAX_JSON_DEPTH: usize = 32;

/// Converts a minijinja value into a `serde_json::Value` with bounded nesting.
/// Non-finite floats serialize as JSON `null` (matching `json_exporter.rs`),
/// and undefined values fail under the exporter's strict semantics.
fn mj_val_to_json(
    val: &minijinja::Value,
    depth: usize,
) -> Result<serde_json::Value, minijinja::Error> {
    if depth > MAX_JSON_DEPTH {
        return Err(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            "jsonize nesting limit exceeded",
        ));
    }
    match val.kind() {
        minijinja::value::ValueKind::Undefined => Err(minijinja::Error::new(
            minijinja::ErrorKind::UndefinedError,
            "cannot jsonize undefined value",
        )),
        minijinja::value::ValueKind::None => Ok(serde_json::Value::Null),
        minijinja::value::ValueKind::Bool => Ok(serde_json::Value::Bool(val.is_true())),
        minijinja::value::ValueKind::Number => {
            if let Ok(n) = i64::try_from(val.clone()) {
                if !val.to_string().contains('.') {
                    return Ok(serde_json::Value::from(n));
                }
            }
            if let Ok(n) = f64::try_from(val.clone()) {
                return Ok(serde_json::Number::from_f64(n)
                    .map_or(serde_json::Value::Null, serde_json::Value::Number));
            }
            if let Ok(n) = u64::try_from(val.clone()) {
                return Ok(serde_json::Value::from(n));
            }
            Ok(serde_json::Value::Null)
        }
        minijinja::value::ValueKind::String => Ok(serde_json::Value::String(val.to_string())),
        minijinja::value::ValueKind::Seq => {
            let iter = val.try_iter()?;
            let mut items = Vec::new();
            for item in iter {
                items.push(mj_val_to_json(&item, depth + 1)?);
            }
            Ok(serde_json::Value::Array(items))
        }
        minijinja::value::ValueKind::Map => {
            let iter = val.try_iter()?;
            let mut map = serde_json::Map::new();
            for key in iter {
                let item = val.get_item(&key)?;
                let _ = map.insert(key.to_string(), mj_val_to_json(&item, depth + 1)?);
            }
            Ok(serde_json::Value::Object(map))
        }
        _ => Ok(serde_json::Value::String(val.to_string())),
    }
}

/// OpenRefine-style `jsonize` filter: emits a compact RFC 8259 JSON literal.
/// Returns a plain `String` so HTML auto-escaping still applies when
/// `html: true` (use `| safe` explicitly if raw JSON is needed in HTML).
fn jsonize_filter(val: minijinja::Value) -> Result<String, minijinja::Error> {
    let json_val = mj_val_to_json(&val, 0)?;
    serde_json::to_string(&json_val).map_err(|err| {
        minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!("jsonize failed: {err}"),
        )
    })
}

/// Rejects undefined values under strict template semantics.
fn require_defined(val: &minijinja::Value, filt: &str) -> Result<(), minijinja::Error> {
    if val.kind() == minijinja::value::ValueKind::Undefined {
        return Err(minijinja::Error::new(
            minijinja::ErrorKind::UndefinedError,
            format!("cannot apply {filt} to undefined value"),
        ));
    }
    Ok(())
}

/// Single-pass HTML escaping matching minijinja's `AutoEscape::Html` table.
fn escape_html_txt(txt: &str) -> String {
    let bytes = txt.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'&' => "&amp;",
            b'"' => "&quot;",
            b'\'' => "&#x27;",
            b'/' => "&#x2f;",
            _ => continue,
        };
        out.push_str(&txt[start..idx]);
        out.push_str(esc);
        start = idx + 1;
    }
    out.push_str(&txt[start..]);
    out
}

/// Single-pass XML escaping for the five predefined XML entities.
fn escape_xml_txt(txt: &str) -> String {
    let bytes = txt.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&apos;",
            _ => continue,
        };
        out.push_str(&txt[start..idx]);
        out.push_str(esc);
        start = idx + 1;
    }
    out.push_str(&txt[start..]);
    out
}

/// Single-pass RFC 4180 CSV field escaping (matches OpenRefine `escape(s, "csv")`).
fn escape_csv_txt(txt: &str) -> String {
    if !txt.bytes().any(|b| matches!(b, b',' | b'"' | b'\r' | b'\n')) {
        return txt.to_string();
    }
    let mut out = String::with_capacity(txt.len() + 2);
    out.push('"');
    let mut start = 0usize;
    for (idx, &b) in txt.as_bytes().iter().enumerate() {
        if b == b'"' {
            out.push_str(&txt[start..=idx]);
            out.push('"');
            start = idx + 1;
        }
    }
    out.push_str(&txt[start..]);
    out.push('"');
    out
}

/// Single-pass URL query encoding matching Java `URLEncoder.encode` / GREL `escape(s, "url")`.
fn escape_url_txt(txt: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bytes = txt.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => continue,
            b' ' => {
                if idx > start {
                    out.push_str(&txt[start..idx]);
                }
                out.push('+');
                start = idx + 1;
            }
            _ => {
                if idx > start {
                    out.push_str(&txt[start..idx]);
                }
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
                start = idx + 1;
            }
        }
    }
    if start < bytes.len() {
        out.push_str(&txt[start..]);
    }
    out
}

/// Single-pass JavaScript string escaping matching GREL `escape(s, "javascript")`.
fn escape_js_txt(txt: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(txt.len());
    let mut start = 0usize;
    for (idx, ch) in txt.char_indices() {
        let esc = match ch {
            '\'' => "\\'",
            '"' => "\\\"",
            '\\' => "\\\\",
            '/' => "\\/",
            '\u{08}' => "\\b",
            '\t' => "\\t",
            '\n' => "\\n",
            '\u{0c}' => "\\f",
            '\r' => "\\r",
            c if (c as u32) < 0x20 || (c as u32) > 0x7f => {
                if idx > start {
                    out.push_str(&txt[start..idx]);
                }
                let mut buf = [0u16; 2];
                for &unit in c.encode_utf16(&mut buf).iter() {
                    let _ = write!(out, "\\u{unit:04x}");
                }
                start = idx + ch.len_utf8();
                continue;
            }
            _ => continue,
        };
        if idx > start {
            out.push_str(&txt[start..idx]);
        }
        out.push_str(esc);
        start = idx + ch.len_utf8();
    }
    if start < txt.len() {
        out.push_str(&txt[start..]);
    }
    out
}

/// OpenRefine-style `escape(mode?)` filter: without a mode delegates to
/// minijinja's built-in `escape` (preserving auto-escape semantics); with
/// a mode accepts `"html"`, `"xml"`, `"csv"`, `"url"`, or `"javascript"`.
fn escape_filter(
    state: &mut minijinja::State,
    val: &minijinja::Value,
    mode: Option<std::borrow::Cow<'_, str>>,
) -> Result<minijinja::Value, minijinja::Error> {
    let Some(mode) = mode else {
        return minijinja::filters::escape(state, val);
    };
    require_defined(val, "escape")?;
    let txt = val.to_string();
    match mode.to_ascii_lowercase().as_str() {
        "html" => {
            if val.is_safe() {
                Ok(val.clone())
            } else {
                Ok(minijinja::Value::from_safe_string(escape_html_txt(&txt)))
            }
        }
        "xml" => {
            if val.is_safe() {
                Ok(val.clone())
            } else {
                Ok(minijinja::Value::from_safe_string(escape_xml_txt(&txt)))
            }
        }
        "csv" => Ok(minijinja::Value::from(escape_csv_txt(&txt))),
        "url" => Ok(minijinja::Value::from(escape_url_txt(&txt))),
        "javascript" => Ok(minijinja::Value::from(escape_js_txt(&txt))),
        other => Err(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!(
                "escape: unrecognized mode '{other}' (accepted: html, xml, csv, url, javascript)"
            ),
        )),
    }
}

/// Convenience alias for `escape("html")`.
fn escape_html_filter(val: &minijinja::Value) -> Result<minijinja::Value, minijinja::Error> {
    require_defined(val, "escape_html")?;
    if val.is_safe() {
        return Ok(val.clone());
    }
    Ok(minijinja::Value::from_safe_string(escape_html_txt(
        &val.to_string(),
    )))
}

/// Convenience alias for `escape("xml")`.
fn escape_xml_filter(val: &minijinja::Value) -> Result<minijinja::Value, minijinja::Error> {
    require_defined(val, "escape_xml")?;
    if val.is_safe() {
        return Ok(val.clone());
    }
    Ok(minijinja::Value::from_safe_string(escape_xml_txt(
        &val.to_string(),
    )))
}

/// Convenience alias for `escape("csv")`.
fn escape_csv_filter(val: &minijinja::Value) -> Result<String, minijinja::Error> {
    require_defined(val, "escape_csv")?;
    Ok(escape_csv_txt(&val.to_string()))
}

/// Convenience alias for `escape("url")`.
fn escape_url_filter(val: &minijinja::Value) -> Result<String, minijinja::Error> {
    require_defined(val, "escape_url")?;
    Ok(escape_url_txt(&val.to_string()))
}

/// OpenRefine-style `chomp(suffix?)` filter: strips `suffix` from the end
/// of the string when present (or a trailing `\r\n`/`\n`/`\r` if omitted).
/// `None` passes through as `None`.
fn chomp_filter(
    val: &minijinja::Value,
    suffix: Option<std::borrow::Cow<'_, str>>,
) -> Result<minijinja::Value, minijinja::Error> {
    require_defined(val, "chomp")?;
    if val.kind() == minijinja::value::ValueKind::None {
        return Ok(minijinja::Value::from(()));
    }
    let txt = val.to_string();
    let trimmed = match suffix {
        Some(suf) => txt.strip_suffix(suf.as_ref()).unwrap_or(&txt),
        None => txt
            .strip_suffix("\r\n")
            .or_else(|| txt.strip_suffix('\n'))
            .or_else(|| txt.strip_suffix('\r'))
            .unwrap_or(&txt),
    };
    Ok(minijinja::Value::from(trimmed))
}

/// Char-safe UTF-8 `substring(start, end?)` filter: negative indices count
/// from the end and out-of-bounds indices clamp cleanly without panicking.
/// `None` passes through as `None`.
fn substring_filter(
    val: &minijinja::Value,
    start: i64,
    end: Option<i64>,
) -> Result<minijinja::Value, minijinja::Error> {
    require_defined(val, "substring")?;
    if val.kind() == minijinja::value::ValueKind::None {
        return Ok(minijinja::Value::from(()));
    }
    let txt = val.to_string();
    let len = txt.chars().count() as i128;
    let raw_from = if start < 0 {
        len + i128::from(start)
    } else {
        i128::from(start)
    };
    let raw_to = match end {
        Some(e) if e < 0 => len + i128::from(e),
        Some(e) => i128::from(e),
        None => len,
    };
    let from = raw_from.clamp(0, len) as usize;
    let to = raw_to.clamp(0, len) as usize;
    if from >= to {
        return Ok(minijinja::Value::from(""));
    }
    let mut byte_start = txt.len();
    let mut byte_end = txt.len();
    for (ci, (bi, _)) in txt.char_indices().enumerate() {
        if ci == from {
            byte_start = bi;
        }
        if ci == to {
            byte_end = bi;
            break;
        }
    }
    Ok(minijinja::Value::from(&txt[byte_start..byte_end]))
}

/// Converts numbers, booleans, or numeric strings to a minijinja number;
/// `None` passes through as `None`. Rejects non-finite or unparseable text.
fn to_num_filter(val: &minijinja::Value) -> Result<minijinja::Value, minijinja::Error> {
    require_defined(val, "to_num")?;
    match val.kind() {
        minijinja::value::ValueKind::None => Ok(minijinja::Value::from(())),
        minijinja::value::ValueKind::Number => Ok(val.clone()),
        minijinja::value::ValueKind::Bool => Ok(minijinja::Value::from(i64::from(val.is_true()))),
        minijinja::value::ValueKind::String => {
            let txt = val.to_string();
            let trimmed = txt.trim();
            if !trimmed.is_empty() && !trimmed.contains(['.', 'e', 'E']) {
                if let Ok(n) = trimmed.parse::<i64>() {
                    return Ok(minijinja::Value::from(n));
                }
            }
            if let Ok(n) = trimmed.parse::<f64>() {
                if n.is_finite() {
                    return Ok(minijinja::Value::from(n));
                }
            }
            Err(minijinja::Error::new(
                minijinja::ErrorKind::InvalidOperation,
                format!("to_num: cannot parse '{txt}' as a number"),
            ))
        }
        _ => Err(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!("to_num: unsupported value kind {:?}", val.kind()),
        )),
    }
}

/// Converts a value to a plain string (`None` becomes `""`).
fn to_str_filter(val: &minijinja::Value) -> Result<String, minijinja::Error> {
    require_defined(val, "to_str")?;
    if val.kind() == minijinja::value::ValueKind::None {
        return Ok(String::new());
    }
    Ok(val.to_string())
}

/// Builds the rendering environment: empty base plus an explicit
/// allowlist of filters/tests, format-aware auto-escaping, strict
/// undefined behavior and the fuel budget (see the module docs).
fn build_environment(html: bool) -> minijinja::Environment<'static> {
    let mut env = minijinja::Environment::empty();
    env.set_auto_escape_callback(move |_| {
        if html {
            minijinja::AutoEscape::Html
        } else {
            minijinja::AutoEscape::None
        }
    });
    env.set_undefined_behavior(minijinja::UndefinedBehavior::Strict);
    // Allowlist: only what the exporter documents. Everything else
    // (range, dict, upper, …) is rejected as unknown.
    env.add_filter("escape", escape_filter);
    env.add_filter("e", escape_filter);
    env.add_filter("escape_html", escape_html_filter);
    env.add_filter("escape_xml", escape_xml_filter);
    env.add_filter("escape_csv", escape_csv_filter);
    env.add_filter("escape_url", escape_url_filter);
    env.add_filter("safe", minijinja::filters::safe);
    env.add_filter("jsonize", jsonize_filter);
    env.add_filter("chomp", chomp_filter);
    env.add_filter("substring", substring_filter);
    env.add_filter("to_num", to_num_filter);
    env.add_filter("to_str", to_str_filter);
    env.add_test("none", minijinja::tests::is_none);
    env.add_test("defined", minijinja::tests::is_defined);
    env.add_test("undefined", minijinja::tests::is_undefined);
    env.set_fuel(Some(RENDER_FUEL_BUDGET));
    env
}

/// A writer that aborts a render once the output would exceed `limit`
/// bytes, rejecting the offending chunk BEFORE copying it — so the
/// buffered output never grows past the limit. Used with
/// minijinja's `render_captured_to`, which forwards each output write
/// as one `write_all` call and aborts the render when the writer
/// errors (re-thrown as a `WriteFailure`), instead of materializing
/// the full output and checking the limit afterwards (which the fuel
/// budget alone would allow up to ~512 MiB of).
///
use crate::capped::CappedWriter;

fn capture_construct_error(construct: &str) -> ExportError {
    ExportError::Template(minijinja::Error::new(
        minijinja::ErrorKind::InvalidOperation,
        format!(
            "template uses {construct}, which buffers rendered output inside the engine beyond the {MAX_OUTPUT_BYTES}-byte output cap; block-capture constructs are not allowed in export templates"
        ),
    ))
}

fn check_stmt(stmt: &minijinja::machinery::ast::Stmt) -> Result<(), ExportError> {
    use minijinja::machinery::ast::Stmt;
    match stmt {
        Stmt::Template(t) => check_stmts(&t.children),
        Stmt::ForLoop(f) => {
            if f.recursive {
                return Err(capture_construct_error("a recursive for-loop"));
            }
            check_stmts(&f.body)?;
            check_stmts(&f.else_body)
        }
        Stmt::IfCond(c) => {
            check_stmts(&c.true_body)?;
            check_stmts(&c.false_body)
        }
        Stmt::WithBlock(w) => check_stmts(&w.body),
        Stmt::AutoEscape(a) => check_stmts(&a.body),
        Stmt::SetBlock(_) => Err(capture_construct_error("a set block capture")),
        Stmt::FilterBlock(_) => Err(capture_construct_error("a filter block")),
        Stmt::Block(_) => Err(capture_construct_error("a block tag")),
        Stmt::Macro(_) => Err(capture_construct_error("a macro definition")),
        Stmt::CallBlock(_) => Err(capture_construct_error("a call block")),
        Stmt::EmitExpr(_) | Stmt::EmitRaw(_) | Stmt::Set(_) | Stmt::Do(_) | Stmt::Import(_)
        | Stmt::FromImport(_) | Stmt::Extends(_) | Stmt::Include(_) => Ok(()),
    }
}

fn check_stmts(stmts: &[minijinja::machinery::ast::Stmt]) -> Result<(), ExportError> {
    for stmt in stmts {
        check_stmt(stmt)?;
    }
    Ok(())
}

fn reject_capture_constructs(
    source: &str,
    env: &minijinja::Environment<'_>,
) -> Result<(), ExportError> {
    let stmt = minijinja::machinery::parse(source, "<template>", env.syntax().clone())?;
    check_stmt(&stmt)
}

const DIGIT_PAIRS: &[u8; 200] = b"\
0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

const SAMPLE_ROW_COUNT: usize = 64;
const REPEAT_01: u64 = 0x0101_0101_0101_0101;
const REPEAT_80: u64 = 0x8080_8080_8080_8080;

#[inline]
fn has_zero_byte(x: u64) -> u64 {
    x.wrapping_sub(REPEAT_01) & !x & REPEAT_80
}

#[inline]
fn output_limit_error(max_output_bytes: usize) -> ExportError {
    ExportError::Template(minijinja::Error::new(
        minijinja::ErrorKind::InvalidOperation,
        format!("rendered output exceeds the {max_output_bytes}-byte limit"),
    ))
}

/// Returns the byte offset of the first HTML-special byte in `bytes` matching
/// minijinja's `AutoEscape::Html` table (`<`, `>`, `&`, `"`, `'`, `/`),
/// scanning 8 bytes at a time with safe SWAR.
#[inline]
fn first_html_special(bytes: &[u8]) -> Option<usize> {
    const LT: u64 = REPEAT_01 * (b'<' as u64);
    const GT: u64 = REPEAT_01 * (b'>' as u64);
    const AMP: u64 = REPEAT_01 * (b'&' as u64);
    const QUOT: u64 = REPEAT_01 * (b'"' as u64);
    const APOS: u64 = REPEAT_01 * (b'\'' as u64);
    const SLASH: u64 = REPEAT_01 * (b'/' as u64);
    let mut offset = 0usize;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        let w = u64::from_le_bytes(chunk);
        let mask = has_zero_byte(w ^ LT)
            | has_zero_byte(w ^ GT)
            | has_zero_byte(w ^ AMP)
            | has_zero_byte(w ^ QUOT)
            | has_zero_byte(w ^ APOS)
            | has_zero_byte(w ^ SLASH);
        if mask != 0 {
            return Some(offset + ((mask.trailing_zeros() as usize) >> 3));
        }
        offset += 8;
    }
    for (i, &b) in remainder.iter().enumerate() {
        if matches!(b, b'<' | b'>' | b'&' | b'"' | b'\'' | b'/') {
            return Some(offset + i);
        }
    }
    None
}

#[inline]
fn push_capped_slice(out: &mut Vec<u8>, bytes: &[u8], cap: usize) -> Result<(), ExportError> {
    if bytes.len() > cap.saturating_sub(out.len()) {
        return Err(output_limit_error(cap));
    }
    out.extend_from_slice(bytes);
    Ok(())
}

/// Appends `text` to `out`, escaping the 6 ASCII characters in minijinja's
/// `AutoEscape::Html` table (`<`, `>`, `&`, `"`, `'`, `/`) when `html` is true,
/// using single-pass SWAR scanning and slice copies on clean runs.
#[inline]
fn push_maybe_html(
    out: &mut Vec<u8>,
    text: &str,
    html: bool,
    cap: usize,
) -> Result<(), ExportError> {
    let mut rest = text.as_bytes();
    if !html {
        return push_capped_slice(out, rest, cap);
    }
    while let Some(pos) = first_html_special(rest) {
        if pos > 0 {
            push_capped_slice(out, &rest[..pos], cap)?;
        }
        let esc: &[u8] = match rest[pos] {
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'&' => b"&amp;",
            b'"' => b"&quot;",
            b'\'' => b"&#x27;",
            b'/' => b"&#x2f;",
            _ => unreachable!(),
        };
        push_capped_slice(out, esc, cap)?;
        rest = &rest[pos + 1..];
    }
    if !rest.is_empty() {
        push_capped_slice(out, rest, cap)?;
    }
    Ok(())
}

/// Formats `n` identically to `minijinja::Value::from(f64)` Display using a
/// stack buffer for exact integers and 2-decimal floats (avoiding minijinja's
/// per-number heap-allocated `val.to_string()`).
#[inline]
fn push_mj_f64(
    out: &mut Vec<u8>,
    n: f64,
    num_buf: &mut String,
    cap: usize,
) -> Result<(), ExportError> {
    use std::fmt::Write as _;
    if n.is_nan() {
        return push_capped_slice(out, b"NaN", cap);
    }
    if n.is_infinite() {
        return push_capped_slice(out, if n.is_sign_negative() { b"-inf" } else { b"inf" }, cap);
    }
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 {
        let mut stack = [0u8; 24];
        let mut end = stack.len();
        end -= 2;
        stack[end] = b'.';
        stack[end + 1] = b'0';
        let neg = n.is_sign_negative();
        let mut int_n = (if neg { -n } else { n }) as u64;
        while int_n >= 100 {
            let rem = (int_n % 100) as usize * 2;
            int_n /= 100;
            end -= 2;
            stack[end] = DIGIT_PAIRS[rem];
            stack[end + 1] = DIGIT_PAIRS[rem + 1];
        }
        if int_n >= 10 {
            let rem = (int_n as usize) * 2;
            end -= 2;
            stack[end] = DIGIT_PAIRS[rem];
            stack[end + 1] = DIGIT_PAIRS[rem + 1];
        } else {
            end -= 1;
            stack[end] = b'0' + (int_n as u8);
        }
        if neg {
            end -= 1;
            stack[end] = b'-';
        }
        return push_capped_slice(out, &stack[end..], cap);
    }
    if n.abs() <= 10_000_000_000.0 {
        let scaled = (n * 100.0).round();
        if (scaled / 100.0).to_bits() == n.to_bits() {
            let neg = n.is_sign_negative();
            let abs_scaled = (if neg { -scaled } else { scaled }) as u64;
            let int_part = abs_scaled / 100;
            let frac_part = (abs_scaled % 100) as usize;
            let mut stack = [0u8; 32];
            let mut end = stack.len();
            let pair = &DIGIT_PAIRS[frac_part * 2..frac_part * 2 + 2];
            if pair[1] == b'0' {
                end -= 1;
                stack[end] = pair[0];
            } else {
                end -= 2;
                stack[end] = pair[0];
                stack[end + 1] = pair[1];
            }
            end -= 1;
            stack[end] = b'.';
            let mut int_n = int_part;
            while int_n >= 100 {
                let rem = (int_n % 100) as usize * 2;
                int_n /= 100;
                end -= 2;
                stack[end] = DIGIT_PAIRS[rem];
                stack[end + 1] = DIGIT_PAIRS[rem + 1];
            }
            if int_n >= 10 {
                let rem = (int_n as usize) * 2;
                end -= 2;
                stack[end] = DIGIT_PAIRS[rem];
                stack[end + 1] = DIGIT_PAIRS[rem + 1];
            } else {
                end -= 1;
                stack[end] = b'0' + (int_n as u8);
            }
            if neg {
                end -= 1;
                stack[end] = b'-';
            }
            return push_capped_slice(out, &stack[end..], cap);
        }
    }
    num_buf.clear();
    let _ = write!(num_buf, "{n}");
    push_capped_slice(out, num_buf.as_bytes(), cap)?;
    if !num_buf.as_bytes().contains(&b'.') {
        push_capped_slice(out, b".0", cap)?;
    }
    Ok(())
}

#[inline]
fn push_example_cell(
    out: &mut Vec<u8>,
    value: &CellValue,
    html: bool,
    num_buf: &mut String,
    cap: usize,
) -> Result<(), ExportError> {
    match value {
        CellValue::Null => push_capped_slice(out, b"None", cap),
        CellValue::String(s) | CellValue::Date(s) => push_maybe_html(out, s, html, cap),
        CellValue::Number(n) => push_mj_f64(out, *n, num_buf, cap),
        CellValue::Boolean(true) => push_capped_slice(out, b"True", cap),
        CellValue::Boolean(false) => push_capped_slice(out, b"False", cap),
        CellValue::Error(msg) => {
            let rendered =
                minijinja::Value::from_pairs([("error", minijinja::Value::from(msg.as_str()))])
                    .to_string();
            push_maybe_html(out, &rendered, html, cap)
        }
    }
}

fn validate_rows(grid: &Grid, rows: Option<&[usize]>) -> Result<(), ExportError> {
    if let Some(indices) = rows {
        for &idx in indices {
            let _ = grid.row(idx)?;
        }
    }
    Ok(())
}

fn estimate_example_bytes(
    grid: &Grid,
    rows: Option<&[usize]>,
    col_count: usize,
    cap: usize,
) -> usize {
    let grid_rows = grid.rows();
    let row_count = rows.map_or(grid_rows.len(), <[usize]>::len);
    let sample_n = row_count.min(SAMPLE_ROW_COUNT);
    if sample_n == 0 {
        return 0;
    }
    let mut total = 0usize;
    for i in 0..sample_n {
        let row = match rows {
            None => &grid_rows[i],
            Some(indices) => &grid_rows[indices[i]],
        };
        let mut r = 8usize;
        for (ci, cell) in row.cells().iter().take(col_count).enumerate() {
            if ci > 0 {
                r = r.saturating_add(2);
            }
            r = r.saturating_add(match cell.value() {
                CellValue::Null => 4,
                CellValue::String(s) | CellValue::Date(s) => s.len(),
                CellValue::Number(_) => 8,
                CellValue::Boolean(true) => 4,
                CellValue::Boolean(false) => 5,
                CellValue::Error(s) => s.len().saturating_add(12),
            });
        }
        total = total.saturating_add(r);
    }
    let avg = total / sample_n;
    // Add 12.5% headroom to avoid mid-export reallocations.
    row_count
        .saturating_mul(avg.saturating_add(avg >> 3))
        .min(cap)
}

#[inline]
fn write_example_row(
    out: &mut Vec<u8>,
    idx: usize,
    row: &refiners_core::Row,
    col_count: usize,
    html: bool,
    num_buf: &mut String,
    cap: usize,
) -> Result<(), ExportError> {
    let mut prefix = [0u8; 22];
    let mut n = (idx as u64) + 1;
    let mut pos = 20usize;
    while n >= 100 {
        let rem = (n % 100) as usize * 2;
        n /= 100;
        pos -= 2;
        prefix[pos] = DIGIT_PAIRS[rem];
        prefix[pos + 1] = DIGIT_PAIRS[rem + 1];
    }
    if n >= 10 {
        let rem = (n as usize) * 2;
        pos -= 2;
        prefix[pos] = DIGIT_PAIRS[rem];
        prefix[pos + 1] = DIGIT_PAIRS[rem + 1];
    } else {
        pos -= 1;
        prefix[pos] = b'0' + (n as u8);
    }
    prefix[20] = b'.';
    prefix[21] = b' ';
    push_capped_slice(out, &prefix[pos..], cap)?;
    let cells = row.cells();
    let limit_cols = cells.len().min(col_count);
    for (ci, cell) in cells[..limit_cols].iter().enumerate() {
        if ci > 0 {
            push_capped_slice(out, b", ", cap)?;
        }
        push_example_cell(out, cell.value(), html, num_buf, cap)?;
    }
    push_capped_slice(out, b"\n", cap)
}

fn export_example_template(
    grid: &Grid,
    opts: &TemplateExportOptions,
    max_output_bytes: usize,
) -> Result<String, ExportError> {
    validate_rows(grid, opts.rows)?;
    let col_count = grid.column_model().len();
    let est_out = estimate_example_bytes(grid, opts.rows, col_count, max_output_bytes);
    let mut out = Vec::with_capacity(est_out);
    let mut num_buf = String::with_capacity(32);
    let grid_rows = grid.rows();

    match opts.rows {
        None => {
            for (idx, row) in grid_rows.iter().enumerate() {
                write_example_row(
                    &mut out,
                    idx,
                    row,
                    col_count,
                    opts.html,
                    &mut num_buf,
                    max_output_bytes,
                )?;
            }
        }
        Some(indices) => {
            for (idx, &row_idx) in indices.iter().enumerate() {
                write_example_row(
                    &mut out,
                    idx,
                    &grid_rows[row_idx],
                    col_count,
                    opts.html,
                    &mut num_buf,
                    max_output_bytes,
                )?;
            }
        }
    }
    Ok(String::from_utf8(out)?)
}

/// Renders `opts.template` against the grid (or the given row subset)
/// and returns the rendered text, subject to the module's resource
/// budgets.
pub fn export_template(
    grid: &Grid,
    opts: &TemplateExportOptions,
) -> Result<String, ExportError> {
    export_template_with_cap(grid, opts, MAX_OUTPUT_BYTES)
}

/// Renders `opts.template` against the grid with an explicit rendered-output
/// byte cap (used by native `refiners-srv` with [`NATIVE_MAX_OUTPUT_BYTES`]).
pub fn export_template_with_cap(
    grid: &Grid,
    opts: &TemplateExportOptions,
    max_output_bytes: usize,
) -> Result<String, ExportError> {
    if opts.template.len() > MAX_TEMPLATE_BYTES {
        return Err(ExportError::Template(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!(
                "template source exceeds the {MAX_TEMPLATE_BYTES}-byte limit"
            ),
        )));
    }

    // Stream the built-in default template directly without building
    // per-row minijinja maps or burning the VM fuel budget on 100K+ rows.
    // `skip_blank` stays on the minijinja path to preserve strict-undefined
    // error semantics when a row omits a blank cell.
    if opts.template == EXAMPLE_TEMPLATE && !opts.skip_blank {
        return export_example_template(grid, opts, max_output_bytes);
    }

    export_template_minijinja(grid, opts, max_output_bytes)
}

fn export_template_minijinja(
    grid: &Grid,
    opts: &TemplateExportOptions,
    max_output_bytes: usize,
) -> Result<String, ExportError> {
    let mut env = build_environment(opts.html);
    let row_count_sel = opts.rows.map_or(grid.rows().len(), <[usize]>::len);
    env.set_fuel(Some(render_fuel_budget(row_count_sel)));
    reject_capture_constructs(opts.template, &env)?;
    // Compile before materializing row maps so syntax errors fail fast on large grids.
    let template = env.template_from_str(opts.template)?;

    validate_rows(grid, opts.rows)?;
    let grid_rows = grid.rows();
    let names = grid.column_model().names();

    let col_keys: Vec<minijinja::Value> = names
        .iter()
        .map(|n| minijinja::Value::from(n.as_str()))
        .collect();

    // #1870: with skip_blank, rows whose cells are all blank are
    // dropped and blank cells are omitted from the row maps. Reusing
    // pre-interned column Values avoids per-cell String clones (short
    // names stay inline as SmallStr; long names share an Arc<str>).
    let mut row_values = Vec::with_capacity(row_count_sel);
    if opts.skip_blank {
        let mut row_pairs: Vec<(minijinja::Value, minijinja::Value)> =
            Vec::with_capacity(col_keys.len());
        let mut push_row = |row: &refiners_core::Row| {
            row_pairs.clear();
            for (key, cell) in col_keys.iter().zip(row.cells()) {
                let value = cell.value();
                if !value.is_blank() {
                    row_pairs.push((key.clone(), cell_to_value(value)));
                }
            }
            if !row_pairs.is_empty() {
                row_values.push(minijinja::Value::from_pairs(row_pairs.drain(..)));
            }
        };
        match opts.rows {
            None => {
                for row in grid_rows {
                    push_row(row);
                }
            }
            Some(indices) => {
                for &idx in indices {
                    push_row(&grid_rows[idx]);
                }
            }
        }
    } else {
        let mut push_row = |row: &refiners_core::Row| {
            row_values.push(minijinja::Value::from_pairs(
                col_keys
                    .iter()
                    .zip(row.cells())
                    .map(|(key, cell)| (key.clone(), cell_to_value(cell.value()))),
            ));
        };
        match opts.rows {
            None => {
                for row in grid_rows {
                    push_row(row);
                }
            }
            Some(indices) => {
                for &idx in indices {
                    push_row(&grid_rows[idx]);
                }
            }
        }
    }

    let row_count = row_values.len();
    let columns = minijinja::Value::from(col_keys);
    let context = minijinja::Value::from_pairs([
        ("rows", minijinja::Value::from(row_values)),
        ("columns", columns),
        ("row_count", minijinja::Value::from(row_count)),
    ]);

    let est_out = row_count_sel
        .saturating_mul(opts.template.len().max(16))
        .min(4 * 1024 * 1024)
        .min(max_output_bytes);
    let mut writer = CappedWriter::new(Vec::with_capacity(est_out), max_output_bytes);
    // Render through the capped writer so the output limit binds
    // DURING rendering: minijinja forwards each output write as one
    // write_all call and aborts the render when the writer errors,
    // instead of materializing the full output first (which the fuel
    // budget alone would allow up to ~512 MiB of).
    let rendered = template.render_captured_to(context, &mut writer);
    if writer.tripped() {
        // The capped writer aborted the render at the output limit;
        // report the same error the post-hoc check used to produce.
        return Err(output_limit_error(max_output_bytes));
    }
    rendered?;
    Ok(String::from_utf8(writer.into_inner())?)
}

/// Validates `source` as a template for [`export_template`] without
/// rendering it: enforces the [`MAX_TEMPLATE_BYTES`] cap and parses +
/// compiles the source with the same environment (filter/test
/// allowlist, strict undefined) used for rendering, so syntax errors,
/// unclosed tags and malformed expressions are reported up front.
///
/// Not checked here (minijinja resolves these at render time): unknown
/// filters/functions/tests and undefined variables — those still
/// surface as render errors on export.
pub fn validate_template(source: &str) -> Result<(), ExportError> {
    if source.len() > MAX_TEMPLATE_BYTES {
        return Err(ExportError::Template(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!(
                "template source exceeds the {MAX_TEMPLATE_BYTES}-byte limit"
            ),
        )));
    }
    // Auto-escaping does not affect parsing; build the plain-text
    // environment so validation matches the default export options.
    let env = build_environment(false);
    reject_capture_constructs(source, &env)?;
    env.template_from_str(source)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::grid;
    use refiners_core::{CellValue, Grid};

    fn name_age_grid() -> Grid {
        grid(
            &["name", "age"],
            vec![
                vec![CellValue::string("Alice"), CellValue::number(30.5)],
                vec![CellValue::string("Bob"), CellValue::number(25.5)],
            ],
        )
    }

    /// Renders with default options (plain text, all rows).
    fn render(g: &Grid, template: &str) -> Result<String, ExportError> {
        export_template(
            g,
            &TemplateExportOptions {
                template,
                ..Default::default()
            },
        )
    }

    #[test]
    fn renders_row_loop_with_column_access() {
        let g = name_age_grid();
        let out = render(
            &g,
            "{% for row in rows %}{{ row[\"name\"] }}={{ row[\"age\"] }};{% endfor %}",
        )
        .unwrap();
        assert_eq!(out, "Alice=30.5;Bob=25.5;");
    }

    #[test]
    fn example_template_renders_generic_rows() {
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("x"), CellValue::string("y")]],
        );
        let out = render(&g, EXAMPLE_TEMPLATE).unwrap();
        assert_eq!(out, "1. x, y\n");
    }

    #[test]
    fn row_count_and_columns_are_exposed() {
        let g = name_age_grid();
        let out = render(&g, "{{ row_count }}:{{ columns[0] }}-{{ columns[1] }}").unwrap();
        assert_eq!(out, "2:name-age");
    }

    // plain text output is not escaped by default
    #[test]
    fn plain_text_output_is_not_esc_by_dfl() {
        let g = grid(&["html"], vec![vec![CellValue::string("<b>x</b>")]]);
        let out = render(&g, "{% for row in rows %}{{ row[\"html\"] }}{% endfor %}").unwrap();
        assert_eq!(out, "<b>x</b>");
    }

    #[test]
    fn html_option_escapes_markup() {
        let g = grid(&["html"], vec![vec![CellValue::string("<b>x</b>")]]);
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{% for row in rows %}{{ row[\"html\"] }}{% endfor %}",
                html: true,
                ..Default::default()
            },
        )
        .unwrap();
        // minijinja's Html escape table (v_htmlescape feature off):
        // < > & " ' / → &lt; &gt; &amp; &quot; &#x27; &#x2f;
        assert_eq!(out, "&lt;b&gt;x&lt;&#x2f;b&gt;");
    }

    #[test]
    fn escape_filter_is_available_in_both_modes() {
        let g = grid(&["html"], vec![vec![CellValue::string("<b>x</b>")]]);
        let out = render(&g, "{{ rows[0][\"html\"] | e }}").unwrap();
        assert_eq!(out, "&lt;b&gt;x&lt;&#x2f;b&gt;");
    }

    #[test]
    fn non_allowlisted_builtins_are_rejected() {
        let g = name_age_grid();
        // `upper` was a default builtin filter; the allowlist drops it.
        assert!(matches!(
            render(&g, "{{ rows[0][\"name\"] | upper }}"),
            Err(ExportError::Template(_))
        ));
        // `range` was a default global function.
        assert!(matches!(
            render(&g, "{% for i in range(10) %}{{ i }}{% endfor %}"),
            Err(ExportError::Template(_))
        ));
    }

    #[test]
    fn null_tests_as_none_and_errors_are_maps() {
        let g = grid(
            &["z", "e"],
            vec![vec![CellValue::Null, CellValue::error("boom")]],
        );
        let out = render(
            &g,
            "{% for row in rows %}{{ row[\"z\"] is none }}|{{ row[\"e\"][\"error\"] }}{% endfor %}",
        )
        .unwrap();
        // minijinja prints booleans Python-style ("True"/"False").
        assert_eq!(out, "True|boom");
    }

    #[test]
    fn unknown_variables_are_errors() {
        let g = name_age_grid();
        assert!(matches!(
            render(&g, "{{ nope }}"),
            Err(ExportError::Template(_))
        ));
        assert!(matches!(
            render(&g, "{% for row in rows %}{{ row[\"nosuchcol\"] }}{% endfor %}"),
            Err(ExportError::Template(_))
        ));
    }

    #[test]
    fn invalid_template_syntax_is_an_error() {
        let g = name_age_grid();
        assert!(matches!(
            render(&g, "{% for row in rows %"),
            Err(ExportError::Template(_))
        ));
    }

    #[test]
    fn row_subset_is_honored() {
        let g = name_age_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{% for row in rows %}{{ row[\"name\"] }};{% endfor %}",
                rows: Some(&[1]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(out, "Bob;");
    }

    /// A grid with a null cell, an empty-string cell, an all-blank row
    /// and fully non-blank rows (#1870 test shape).
    fn blank_grid() -> Grid {
        grid(
            &["name", "note"],
            vec![
                vec![CellValue::string("Alice"), CellValue::Null],
                vec![CellValue::string("Bob"), CellValue::string("")],
                vec![CellValue::Null, CellValue::string("")],
                vec![CellValue::string("Carol"), CellValue::string("hi")],
            ],
        )
    }

    // skip blank omits null and empty string cells
    #[test]
    fn skip_blank_omits_null_and_emp_txt_cells() {
        // #1870: with skip_blank, blank cells are absent from the row
        // map, so `is defined` tests distinguish them; non-blank cells
        // render exactly as before.
        let g = blank_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{% for row in rows %}{{ row[\"name\"] }}:{{ row[\"note\"] is defined }};{% endfor %}",
                skip_blank: true,
                ..Default::default()
            },
        )
        .unwrap();
        // Alice's note is null (omitted), Bob's is an empty string
        // (omitted), Carol's is present. The all-blank row is dropped.
        // minijinja renders booleans Python-style (True/False).
        assert_eq!(out, "Alice:False;Bob:False;Carol:True;");
    }

    // skip blank drops all blank rows and counts the rest
    #[test]
    fn skip_blank_drops_blank_rows_cnts_rest() {
        let g = blank_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ row_count }}:{% for row in rows %}{{ row[\"name\"] }};{% endfor %}",
                skip_blank: true,
                ..Default::default()
            },
        )
        .unwrap();
        // The all-blank row (null + empty string) is dropped; the
        // remaining three rows are counted.
        assert_eq!(out, "3:Alice;Bob;Carol;");
    }

    // skip blank unset keeps output byte identical
    #[test]
    fn skip_blank_unset_keeps_output_byte() {
        // Default off: blank cells render as before (null → None,
        // empty string → ""), all rows present.
        let g = blank_grid();
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ row_count }}:{% for row in rows %}{{ row[\"name\"] }}|{{ row[\"note\"] }};{% endfor %}",
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(out, "4:Alice|None;Bob|;None|;Carol|hi;");
    }

    #[test]
    fn out_of_bounds_row_index_is_an_error() {
        let g = name_age_grid();
        assert!(matches!(
            export_template(
                &g,
                &TemplateExportOptions {
                    template: "{{ row_count }}",
                    rows: Some(&[9]),
                    ..Default::default()
                }
            ),
            Err(ExportError::Core(_))
        ));
    }

    // ---- resource budgets ----

    #[test]
    fn oversized_template_source_is_rejected() {
        let g = name_age_grid();
        let big = "x".repeat(MAX_TEMPLATE_BYTES + 1);
        let err = render(&g, &big).unwrap_err();
        assert!(
            err.to_string().contains("template source"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn oversized_rendered_output_is_rejected() {
        let g = grid(
            &["big"],
            vec![vec![CellValue::string("y".repeat(MAX_OUTPUT_BYTES + 1))]],
        );
        let err = render(&g, "{{ rows[0][\"big\"] }}").unwrap_err();
        assert!(
            err.to_string().contains("output"),
            "unexpected error: {err}"
        );
    }

    // capped writer rejects over limit writes before copying
    #[test]
    fn capped_writer_rej_over_limit_writes_pre() {
        let mut w = CappedWriter::new(Vec::new(), 4);
        assert_eq!(std::io::Write::write(&mut w, b"abc").unwrap(), 3);
        // A write that would exceed the limit is rejected WITHOUT
        // being copied, and trips the writer permanently.
        assert!(std::io::Write::write(&mut w, b"de").is_err());
        assert!(w.tripped());
        assert_eq!(w.into_inner(), b"abc");
        let mut w2 = CappedWriter::new(Vec::new(), 4);
        assert!(std::io::Write::write(&mut w2, b"abcde").is_err());
        // Once tripped, even a write that would fit fails.
        assert!(std::io::Write::write(&mut w2, b"").is_err());
        // An exact-limit write is accepted and does not trip.
        let mut exact = CappedWriter::new(Vec::new(), 4);
        assert_eq!(std::io::Write::write(&mut exact, b"abcd").unwrap(), 4);
        assert!(!exact.tripped());
        assert_eq!(exact.into_inner(), b"abcd");
    }

    // output cap binds during rendering before fuel exhaustion
    #[test]
    fn output_cap_binds_during_rendering_pre() {
        // Repro for the post-materialization cap gap: one write just
        // over the output cap, then a loop that would exhaust the
        // fuel budget. Before the capped writer, the over-cap write
        // was fully materialized and the render failed LATER with the
        // out-of-fuel error; now the cap trips on the first write and
        // the error is the output-limit error. (17 MiB: over the
        // 16 MiB cap, far under the ~512 MiB fuel byte-charge bound.)
        let rows: Vec<Vec<CellValue>> = (0..200)
            .map(|i| {
                if i == 0 {
                    vec![CellValue::string("y".repeat(MAX_OUTPUT_BYTES + 1024 * 1024))]
                } else {
                    vec![CellValue::string("x")]
                }
            })
            .collect();
        let g = grid(&["big"], rows);
        let err = render(
            &g,
            "{{ rows[0][\"big\"] }}{% for a in rows %}{% for b in rows %}{% for c in rows %}{{ c }}{% endfor %}{% endfor %}{% endfor %}",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("output"),
            "the output cap should bind before fuel exhaustion, got: {err}"
        );
    }

    #[test]
    fn runaway_loops_exhaust_the_fuel_budget() {
        // 200 rows with three nested loops: 8M inner iterations, far
        // beyond the fuel budget, so the render must fail with the
        // out-of-fuel error instead of running (near-)forever.
        let rows: Vec<Vec<CellValue>> = (0..200).map(|_| vec![CellValue::string("x")]).collect();
        let g = grid(&["a"], rows);
        let err = render(
            &g,
            "{% for a in rows %}{% for b in rows %}{% for c in rows %}{{ c }}{% endfor %}{% endfor %}{% endfor %}",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("fuel"),
            "unexpected error: {err}"
        );
    }

    // fuel scales for 1m rows with strict cap and runaway guard
    // custom cap allows larger outputs and rejects smaller limits
    #[test]
    fn export_template_with_cap_enforces() {
        let g = grid(&["a"], vec![vec![CellValue::string("hello world")]]);
        let opts = TemplateExportOptions {
            template: "{{ rows[0][\"a\"] }}",
            ..Default::default()
        };
        let err = export_template_with_cap(&g, &opts, 5).unwrap_err();
        assert!(err.to_string().contains("5-byte limit"), "got: {err}");
        assert_eq!(export_template_with_cap(&g, &opts, 64).unwrap(), "hello world");
    }

    #[test]
    fn fuel_budget_scales_for_1m_rows() {
        assert_eq!(render_fuel_budget(0), RENDER_FUEL_BUDGET);
        assert_eq!(render_fuel_budget(200), RENDER_FUEL_BUDGET);
        assert_eq!(render_fuel_budget(1_000_000), MAX_RENDER_FUEL_BUDGET);
        assert_eq!(render_fuel_budget(10_000_000), MAX_RENDER_FUEL_BUDGET);
        assert_eq!(render_fuel_budget(usize::MAX), MAX_RENDER_FUEL_BUDGET);

        let rows: Vec<Vec<CellValue>> = (0..1_000_000)
            .map(|_| vec![CellValue::string("x")])
            .collect();
        let g = grid(&["a"], rows);
        let tmpl =
            "{% for row in rows %}{{ row[\"a\"] }}{% if not loop.last %},{% endif %}{% endfor %}";
        let out = render(&g, tmpl).unwrap();
        assert_eq!(out.len(), 1_999_999);
    }

    // validate template accepts the example and allowlisted constructs
    #[test]
    fn vld_tmpl_accepts_example_allowlisted() {
        assert!(validate_template(EXAMPLE_TEMPLATE).is_ok());
        assert!(validate_template("{{ rows[0][\"name\"] | e }}").is_ok());
        assert!(validate_template("{% if row_count is defined %}{{ row_count }}{% endif %}").is_ok());
        assert!(validate_template("").is_ok());
    }

    #[test]
    fn validate_template_rejects_syntax_errors() {
        // Unclosed tag.
        let err = validate_template("{% for row in rows %}").unwrap_err();
        assert!(matches!(err, ExportError::Template(_)));
        // Unclosed variable tag.
        assert!(validate_template("{{ row").is_err());
    }

    // validate template is parse level filter errors surface at render
    #[test]
    fn vld_tmpl_parse_level_filt_errs_surface() {
        // minijinja resolves filters at VM runtime, so a non-allowlisted
        // filter parses fine but fails when rendered. Validation is
        // parse-level; the render error is unchanged.
        let source = "{{ rows | upper }}";
        assert!(validate_template(source).is_ok());
        let g = name_age_grid();
        let err = render(&g, source).unwrap_err();
        assert!(
            err.to_string().contains("unknown"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn validate_template_enforces_the_size_cap() {
        let big = "x".repeat(MAX_TEMPLATE_BYTES + 1);
        let err = validate_template(&big).unwrap_err();
        assert!(
            err.to_string().contains("limit"),
            "unexpected error: {err}"
        );
    }

    // capture bypass is rejected before rendering
    #[test]
    fn capture_bypass_is_rej_pre_rendering() {
        let g = grid(
            &["big"],
            vec![vec![CellValue::string(
                "y".repeat(MAX_OUTPUT_BYTES + 1024 * 1024),
            )]],
        );
        let source = "{% set x %}{{ rows[0][\"big\"] }}{% endset %}ok";
        let export_err = render(&g, source).unwrap_err();
        let validation_err = validate_template(source).unwrap_err();
        assert!(export_err.to_string().contains("block-capture"));
        assert!(validation_err.to_string().contains("block-capture"));
    }

    // capture constructs are rejected in nested positions
    #[test]
    fn capture_constructs_rej_nested_positions() {
        let cases = [
            "{% filter e %}x{% endfilter %}",
            "{% macro m() %}x{% endmacro %}{{ m() }}",
            "{% call m() %}x{% endcall %}",
            "{% block b %}x{% endblock %}",
            "{% for r in rows recursive %}{{ loop(rows) }}{% endfor %}",
            "{% if true %}{% set x %}y{% endset %}{% endif %}",
            "{% for r in rows %}{% set x %}y{% endset %}{% endfor %}",
        ];
        for source in cases {
            assert!(validate_template(source).is_err(), "{source}");
            assert!(render(&name_age_grid(), source).is_err(), "{source}");
        }
    }

    // assignment set remains allowed and output capped
    #[test]
    fn assignment_set_remains_allowed_output() {
        let g = name_age_grid();
        assert_eq!(render(&g, "{% set x = 1 %}{{ x }}").unwrap(), "1");
        assert!(validate_template("{% set x = rows[0] %}{{ x }}").is_ok());

        let big = grid(
            &["big"],
            vec![vec![CellValue::string(
                "y".repeat(MAX_OUTPUT_BYTES + 1024 * 1024),
            )]],
        );
        let err = render(&big, "{% set x = rows[0][\"big\"] %}{{ x }}").unwrap_err();
        assert!(err.to_string().contains("output"));
    }

    // example template fast path matches minijinja byte for byte
    #[test]
    fn example_tmpl_fast_path_match_minijinja() {
        let g = grid(
            &["s", "n", "b", "d", "null", "err"],
            vec![
                vec![
                    CellValue::string("<b>Alice & \"Bob\" 'x'/y</b>"),
                    CellValue::number(30.5),
                    CellValue::Boolean(true),
                    CellValue::date("2021-02-03T04:05:06Z").unwrap(),
                    CellValue::Null,
                    CellValue::error("boom <\"&'/1>"),
                ],
                vec![
                    CellValue::string(""),
                    CellValue::number(42.0),
                    CellValue::Boolean(false),
                    CellValue::string("plain"),
                    CellValue::number(-0.0),
                    CellValue::number(f64::NAN),
                ],
            ],
        );
        for html in [false, true] {
            let opts = TemplateExportOptions {
                template: EXAMPLE_TEMPLATE,
                html,
                ..Default::default()
            };
            let fast = export_template(&g, &opts).unwrap();
            let engine = export_template_minijinja(&g, &opts, MAX_OUTPUT_BYTES).unwrap();
            assert_eq!(fast, engine, "mismatch for html={html}");
        }
        let subset_opts = TemplateExportOptions {
            template: EXAMPLE_TEMPLATE,
            rows: Some(&[1]),
            html: false,
            skip_blank: false,
        };
        assert_eq!(
            export_template(&g, &subset_opts).unwrap(),
            export_template_minijinja(&g, &subset_opts, MAX_OUTPUT_BYTES).unwrap()
        );
    }

    // example template fast path enforces output cap
    #[test]
    fn example_tmpl_fast_path_enforces_output() {
        let g = grid(
            &["big"],
            vec![vec![CellValue::string("y".repeat(MAX_OUTPUT_BYTES + 1))]],
        );
        let err = render(&g, EXAMPLE_TEMPLATE).unwrap_err();
        assert!(
            err.to_string().contains("output"),
            "unexpected error: {err}"
        );
    }

    // example template 100k rows succeeds without fuel exhaustion
    #[test]
    fn example_tmpl_100k_rows_succeeds_wo_fuel() {
        let rows: Vec<Vec<CellValue>> = (0..100_000)
            .map(|i| {
                vec![
                    CellValue::number(i as f64),
                    CellValue::string("paul anderson"),
                    CellValue::string("user1@example.com"),
                    CellValue::string("san diego"),
                    CellValue::number(35.0),
                    CellValue::number(37.38),
                    CellValue::string("2021-02-02"),
                    CellValue::string("call back"),
                ]
            })
            .collect();
        let g = grid(
            &["id", "name", "email", "city", "age", "score", "joined", "notes"],
            rows,
        );
        let out = render(&g, EXAMPLE_TEMPLATE).unwrap();
        assert!(out.len() <= MAX_OUTPUT_BYTES);
        assert!(out.starts_with("1. 0.0, paul anderson, user1@example.com, san diego, 35.0, 37.38, 2021-02-02, call back\n"));
        assert!(out.ends_with("100000. 99999.0, paul anderson, user1@example.com, san diego, 35.0, 37.38, 2021-02-02, call back\n"));
    }

    // jsonize emits valid json for cell types
    #[test]
    fn jsonize_emits_vld_json_cell_types() {
        let g = grid(
            &["txt", "num", "nan", "flag", "nil", "err"],
            vec![vec![
                CellValue::string("a\"b\\c\n"),
                CellValue::number(30.5),
                CellValue::number(f64::NAN),
                CellValue::boolean(true),
                CellValue::Null,
                CellValue::error("boom"),
            ]],
        );
        let out = render(
            &g,
            "{{ rows[0][\"txt\"] | jsonize }}|{{ rows[0][\"num\"] | jsonize }}|{{ rows[0][\"nan\"] | jsonize }}|{{ rows[0][\"flag\"] | jsonize }}|{{ rows[0][\"nil\"] | jsonize }}|{{ rows[0][\"err\"] | jsonize }}",
        )
        .unwrap();
        assert_eq!(
            out,
            "\"a\\\"b\\\\c\\n\"|30.5|null|true|null|{\"error\":\"boom\"}"
        );
    }

    // jsonize respects html escape and skip blank
    #[test]
    fn jsonize_respects_html_and_skip_blank() {
        let g = grid(
            &["name", "note"],
            vec![vec![CellValue::string("<b>x</b>"), CellValue::Null]],
        );
        let html_out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ rows[0] | jsonize }}",
                html: true,
                skip_blank: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(html_out, "{&quot;name&quot;:&quot;&lt;b&gt;x&lt;&#x2f;b&gt;&quot;}");
        let raw_out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ rows[0] | jsonize | safe }}",
                html: true,
                skip_blank: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(raw_out, "{\"name\":\"<b>x</b>\"}");
    }

    // jsonize rejects deep nested and undefined values
    #[test]
    fn jsonize_rej_deep_nested_vals() {
        let mut nested = minijinja::Value::from(1);
        for _ in 0..=MAX_JSON_DEPTH {
            nested = minijinja::Value::from(vec![nested]);
        }
        let err = jsonize_filter(nested).unwrap_err();
        assert!(err.to_string().contains("nesting limit"));
        assert!(jsonize_filter(minijinja::Value::UNDEFINED).is_err());
    }

    // empty row subset renders zero count
    #[test]
    fn empty_subset_renders_zero_cnt() {
        let g = name_age_grid();
        let ex = export_template(
            &g,
            &TemplateExportOptions {
                template: EXAMPLE_TEMPLATE,
                rows: Some(&[]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ex, "");
        let custom = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ row_count }}",
                rows: Some(&[]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(custom, "0");
    }

    // chomp strips matching suffix or trailing newline and preserves none
    #[test]
    fn chomp_strips_suffix_and_newline() {
        let g = grid(
            &["a", "b", "c", "nil"],
            vec![vec![
                CellValue::string("foo/"),
                CellValue::string("bar"),
                CellValue::string("line\r\n"),
                CellValue::Null,
            ]],
        );
        let out = render(
            &g,
            "{{ rows[0][\"a\"] | chomp(\"/\") }}|{{ rows[0][\"b\"] | chomp(\"/\") }}|{{ rows[0][\"c\"] | chomp }}|{{ rows[0][\"nil\"] | chomp(\"/\") }}",
        )
        .unwrap();
        assert_eq!(out, "foo|bar|line|None");
        assert!(chomp_filter(&minijinja::Value::UNDEFINED, None).is_err());
    }

    // escape modes handle html xml csv url javascript and reject unknown
    #[test]
    fn escape_modes_match_openrefine_rules() {
        let g = grid(
            &["markup", "csv", "url", "js"],
            vec![vec![
                CellValue::string("<a href=\"x\">'&'</a>"),
                CellValue::string("a, \"b\"\nc"),
                CellValue::string("café a+b"),
                CellValue::string("a'b\"c\\/\n😀"),
            ]],
        );
        let out = render(
            &g,
            "{{ rows[0][\"markup\"] | escape(\"html\") }}\n{{ rows[0][\"markup\"] | escape(\"xml\") }}\n{{ rows[0][\"csv\"] | escape(\"csv\") }}\n{{ rows[0][\"url\"] | escape(\"url\") }}\n{{ rows[0][\"js\"] | escape(\"javascript\") }}",
        )
        .unwrap();
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(
            lines[0],
            "&lt;a href=&quot;x&quot;&gt;&#x27;&amp;&#x27;&lt;&#x2f;a&gt;"
        );
        assert_eq!(
            lines[1],
            "&lt;a href=&quot;x&quot;&gt;&apos;&amp;&apos;&lt;/a&gt;"
        );
        assert_eq!(lines[2], "\"a, \"\"b\"\"");
        assert_eq!(lines[3], "c\"");
        assert_eq!(lines[4], "caf%C3%A9+a%2Bb");
        assert_eq!(lines[5], "a\\'b\\\"c\\\\\\/\\n\\ud83d\\ude00");
        assert!(matches!(
            render(&g, "{{ rows[0][\"markup\"] | escape(\"bogus\") }}"),
            Err(ExportError::Template(_))
        ));
    }

    // escape aliases avoid double escaping in html mode and escape csv url
    #[test]
    fn escape_aliases_and_html_auto_esc() {
        let g = grid(
            &["markup", "csv", "url"],
            vec![vec![
                CellValue::string("<b>'&'</b>"),
                CellValue::string("x,y"),
                CellValue::string("a b&c"),
            ]],
        );
        let out = export_template(
            &g,
            &TemplateExportOptions {
                template: "{{ rows[0][\"markup\"] | escape_html }}|{{ rows[0][\"markup\"] | escape_xml }}|{{ rows[0][\"csv\"] | escape_csv }}|{{ rows[0][\"url\"] | escape_url }}",
                html: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            out,
            "&lt;b&gt;&#x27;&amp;&#x27;&lt;&#x2f;b&gt;|&lt;b&gt;&apos;&amp;&apos;&lt;/b&gt;|&quot;x,y&quot;|a+b%26c"
        );
    }

    // substring slices utf8 safely with negative and oob indices
    #[test]
    fn substring_handles_utf8_and_oob() {
        let g = grid(
            &["s", "emoji", "nil"],
            vec![vec![
                CellValue::string("café"),
                CellValue::string("a😀b"),
                CellValue::Null,
            ]],
        );
        let out = render(
            &g,
            "{{ rows[0][\"s\"] | substring(0, 3) }}|{{ rows[0][\"s\"] | substring(3) }}|{{ rows[0][\"s\"] | substring(-1) }}|{{ rows[0][\"s\"] | substring(-10, 2) }}|{{ rows[0][\"s\"] | substring(10, 20) }}|{{ rows[0][\"s\"] | substring(3, 1) }}|{{ rows[0][\"emoji\"] | substring(1, 2) }}|{{ rows[0][\"nil\"] | substring(0, 2) }}",
        )
        .unwrap();
        assert_eq!(out, "caf|é|é|ca|||😀|None");
        assert_eq!(
            substring_filter(&minijinja::Value::from("café"), i64::MIN, Some(i64::MAX))
                .unwrap()
                .to_string(),
            "café"
        );
        assert!(substring_filter(&minijinja::Value::UNDEFINED, 0, None).is_err());
    }

    // to_num and to_str convert values safely and reject bad numbers
    #[test]
    fn to_num_and_to_str_convert_safely() {
        let g = grid(
            &["i", "f", "b", "nil", "bad"],
            vec![vec![
                CellValue::string(" 42 "),
                CellValue::string("3.5"),
                CellValue::boolean(true),
                CellValue::Null,
                CellValue::string("NaN"),
            ]],
        );
        let out = render(
            &g,
            "{{ (rows[0][\"i\"] | to_num) + 1 }}|{{ rows[0][\"f\"] | to_num }}|{{ rows[0][\"b\"] | to_num }}|{{ rows[0][\"nil\"] | to_str | chomp(\"!\") }}|{{ rows[0][\"b\"] | to_str }}",
        )
        .unwrap();
        assert_eq!(out, "43|3.5|1||True");
        assert!(matches!(
            render(&g, "{{ rows[0][\"bad\"] | to_num }}"),
            Err(ExportError::Template(_))
        ));
        assert!(to_num_filter(&minijinja::Value::UNDEFINED).is_err());
        assert!(to_str_filter(&minijinja::Value::UNDEFINED).is_err());
    }

    // fast minijinja f64 matches Value Display across edge values
    #[test]
    fn tmpl_fast_f64_matches_mj() {
        let mut num_buf = String::new();
        let vals = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            42.0,
            42.5,
            42.57,
            -0.01,
            -0.5,
            99.99,
            123456.78,
            1234567890.12,
            1e15,
            9_007_199_254_740_991.0,
            9_007_199_254_740_992.0,
            1.005,
            1.2300000000000002,
            0.0001,
            1e20,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for v in vals {
            let mut out = Vec::new();
            push_mj_f64(&mut out, v, &mut num_buf, MAX_OUTPUT_BYTES).unwrap();
            let expected = minijinja::Value::from(v).to_string();
            assert_eq!(String::from_utf8(out).unwrap(), expected, "val={v:?}");
        }
    }

    // swar html scan and example html mode escape all six chars
    #[test]
    fn tmpl_swar_html_escapes_six() {
        let samples = [
            "",
            "1234567",
            "12345678",
            "1234567<x>",
            "01234567&'\"/",
            "plain text spanning multiple words",
        ];
        for s in samples {
            let b = s.as_bytes();
            let naive = b
                .iter()
                .position(|&c| matches!(c, b'<' | b'>' | b'&' | b'"' | b'\'' | b'/'));
            assert_eq!(first_html_special(b), naive, "s={s:?}");
        }
        let g = grid(
            &["a", "b"],
            vec![vec![CellValue::string("<b>a&'\"/</b>"), CellValue::number(7.0)]],
        );
        let out = export_template(
            &g,
            &TemplateExportOptions {
                html: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(out, "1. &lt;b&gt;a&amp;&#x27;&quot;&#x2f;&lt;&#x2f;b&gt;, 7.0\n");
    }
}

