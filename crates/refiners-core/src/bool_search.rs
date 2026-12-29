//! Boolean search and multi-condition row filter.
//!
//! Parses a bounded boolean query language into a [`BoolExpr`] AST,
//! validates column names and pre-compiles all regular expressions once
//! up front, then evaluates the compiled tree across grid rows with
//! zero per-row regex compilation or column-name lookup.
//!
//! # Query syntax
//!
//! - Operators (case-insensitive): `AND`, `OR`, `NOT`, prefix `-term`
//!   negation, implicit juxtaposition (`a b` means `a AND b`), and
//!   grouping parentheses `(...)`.
//! - Precedence: `NOT` / `-` > `AND` (explicit or implicit) > `OR`.
//! - Text atoms: bare word or `"double-quoted phrase"` matched as a
//!   case-insensitive substring across all columns.
//! - Regex atoms: `/pattern/` or `/pattern/i`. Regexes are
//!   case-insensitive by default unless inline `(?-i)` is used, and
//!   compile through `crate::grid::build_regex` (`1 MiB` NFA/DFA limits).
//! - Field qualifiers: `col:val`, `"First Name":val`, `col:"quoted"`,
//!   `col:/regex/`, and unquoted state predicates `col:blank`,
//!   `col:empty`, `col:null`, `col:error` (quote to match literally, e.g.
//!   `col:"null"`).
//! - Comparisons: `col=val`, `col!=val`, `col<val`, `col<=val`,
//!   `col>val`, `col>=val` (optional whitespace allowed around the
//!   operator).
//!
//! # Null, error, and comparison semantics
//!
//! - **Text & regex matches**: `Null` cells never match. `Error` cells
//!   match against their error message text (consistent with
//!   [`crate::search`]). Numbers format via `crate::facet::fmt_f64_int`
//!   with a `Display` fallback; booleans format as `"true"` / `"false"`;
//!   dates use their ISO-8601 UTC text.
//! - **State predicates**:
//!   - `blank`: `Null` or empty string `""` (`CellValue::is_blank`).
//!   - `empty`: empty string `""` only (distinct from `Null`).
//!   - `null`: `CellValue::Null` only.
//!   - `error`: `CellValue::Error(_)` only.
//! - **Comparisons (`=`, `!=`, `<`, `<=`, `>`, `>=`)**: SQL-like
//!   semantics where `Null` and `Error` cells never match any comparison
//!   (including `!=`); test nullness with `col:null` / `-col:null` /
//!   `col:blank` and errors with `col:error`. When both the cell value
//!   (a `Number` or numeric `String`) and the target parse as finite
//!   `f64`, comparison is numeric; otherwise it is case-insensitive full
//!   string comparison.

use std::cmp::Ordering;
use std::fmt::Write as _;

use crate::column::ColumnModel;
use crate::error::RefineError;
use crate::grid::Grid;
use crate::row::Row;
use crate::search::{contains_ascii_ignore_case, fill_lowercase};
use crate::value::CellValue;

/// Maximum query length in Unicode scalar values.
pub const MAX_BOOL_QUERY_CHARS: usize = 4_096;
/// Maximum nesting depth of parentheses and `NOT`/`-` prefixes.
pub const MAX_BOOL_DEPTH: usize = 32;
/// Maximum total AST node count allowed in a boolean query.
pub const MAX_BOOL_NODES: usize = 128;

/// Comparison operator for field-qualified comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolCmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BoolCmpOp {
    fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    fn matches_ord(self, ord: Ordering) -> bool {
        match self {
            Self::Eq => ord == Ordering::Equal,
            Self::Ne => ord != Ordering::Equal,
            Self::Lt => ord == Ordering::Less,
            Self::Le => ord != Ordering::Greater,
            Self::Gt => ord == Ordering::Greater,
            Self::Ge => ord != Ordering::Less,
        }
    }
}

/// Special cell-state predicate for `col:blank|empty|null|error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolStatePred {
    /// `CellValue::Null` or empty string `""`.
    Blank,
    /// Empty string `""` only (distinct from `Null`).
    Empty,
    /// `CellValue::Null` only.
    Null,
    /// `CellValue::Error(_)` only.
    Error,
}

impl BoolStatePred {
    fn as_str(self) -> &'static str {
        match self {
            Self::Blank => "blank",
            Self::Empty => "empty",
            Self::Null => "null",
            Self::Error => "error",
        }
    }

    fn parse_word(word: &str) -> Option<Self> {
        if word.eq_ignore_ascii_case("blank") {
            Some(Self::Blank)
        } else if word.eq_ignore_ascii_case("empty") {
            Some(Self::Empty)
        } else if word.eq_ignore_ascii_case("null") {
            Some(Self::Null)
        } else if word.eq_ignore_ascii_case("error") {
            Some(Self::Error)
        } else {
            None
        }
    }

    #[inline]
    fn matches(self, val: &CellValue) -> bool {
        match self {
            Self::Blank => val.is_blank(),
            Self::Empty => matches!(val, CellValue::String(s) if s.is_empty()),
            Self::Null => val.is_null(),
            Self::Error => val.is_error(),
        }
    }
}

/// Parsed boolean search expression AST.
#[derive(Clone, Debug, PartialEq)]
pub enum BoolExpr {
    /// Logical AND of two sub-expressions.
    And(Box<BoolExpr>, Box<BoolExpr>),
    /// Logical OR of two sub-expressions.
    Or(Box<BoolExpr>, Box<BoolExpr>),
    /// Logical negation of a sub-expression.
    Not(Box<BoolExpr>),
    /// Case-insensitive substring match across one or all columns.
    Text { col: Option<String>, val: String },
    /// Regular expression match across one or all columns.
    Regex {
        col: Option<String>,
        pattern: String,
        case_insensitive: bool,
    },
    /// Field-qualified comparison (`=`, `!=`, `<`, `<=`, `>`, `>=`).
    Compare {
        col: String,
        op: BoolCmpOp,
        val: String,
    },
    /// Special cell-state predicate (`blank`, `empty`, `null`, `error`).
    State { col: String, pred: BoolStatePred },
}

/// Result of evaluating a boolean search against a [`Grid`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoolSearchResult {
    /// Indices of matching rows, in ascending order.
    pub row_indices: Vec<usize>,
    /// Total matching rows found (may exceed `row_indices.len()` when limited).
    pub total_matches: usize,
    /// True when `total_matches > row_indices.len()`.
    pub truncated: bool,
}

fn err_expr(msg: impl Into<String>) -> RefineError {
    RefineError::Expression(msg.into())
}

/// Parses a boolean query string into a [`BoolExpr`] AST.
///
/// Enforces [`MAX_BOOL_QUERY_CHARS`], [`MAX_BOOL_DEPTH`], and
/// [`MAX_BOOL_NODES`].
pub fn parse_bool_query(query: &str) -> Result<BoolExpr, RefineError> {
    if query.chars().count() > MAX_BOOL_QUERY_CHARS {
        return Err(err_expr(format!(
            "boolean query exceeds {MAX_BOOL_QUERY_CHARS} chars"
        )));
    }
    let mut parser = Parser::new(query);
    parser.skip_ws();
    if parser.eof() {
        return Err(err_expr("empty boolean query"));
    }
    let expr = parser.parse_or()?;
    parser.skip_ws();
    if !parser.eof() {
        return Err(err_expr(format!(
            "unexpected trailing token at byte {}",
            parser.pos
        )));
    }
    Ok(expr)
}

/// Parses and evaluates a boolean query string against `grid`.
///
/// All column names are validated up front (exact match first,
/// case-insensitive fallback) and all regexes are compiled once before
/// scanning rows.
pub fn eval_bool_query(
    grid: &Grid,
    query: &str,
    limit: Option<usize>,
) -> Result<BoolSearchResult, RefineError> {
    let expr = parse_bool_query(query)?;
    eval_bool_expr(grid, &expr, limit)
}

/// Evaluates a pre-parsed [`BoolExpr`] against `grid`.
///
/// Validates column names, AST bounds, and compiles regexes once before
/// scanning rows.
pub fn eval_bool_expr(
    grid: &Grid,
    expr: &BoolExpr,
    limit: Option<usize>,
) -> Result<BoolSearchResult, RefineError> {
    let mut node_cnt = 0usize;
    let compiled = compile_expr(expr, grid.column_model(), 0, &mut node_cnt)?;
    let lim = limit.unwrap_or(usize::MAX);
    let cap = limit.map_or(0, |l| l.min(grid.len()));
    let mut row_idxs = Vec::with_capacity(cap);
    let mut total = 0usize;
    let mut buf = EvalBuf::new();
    let width = grid.column_model().len();

    for (row_idx, row) in grid.rows().iter().enumerate() {
        if eval_compiled(&compiled, row, width, &mut buf) {
            total += 1;
            if row_idxs.len() < lim {
                row_idxs.push(row_idx);
            }
        }
    }

    let truncated = total > row_idxs.len();
    Ok(BoolSearchResult {
        row_indices: row_idxs,
        total_matches: total,
        truncated,
    })
}

/// Filters `grid` to rows matching a boolean query string.
///
/// Preserves the column model (including key column index), grid mode,
/// and per-row/per-cell metadata (flags, stars, recon, extension data).
pub fn filter_grid_bool(grid: &Grid, query: &str) -> Result<Grid, RefineError> {
    let res = eval_bool_query(grid, query, None)?;
    let mut new_rows: Vec<Row> = Vec::with_capacity(res.row_indices.len());
    for &idx in &res.row_indices {
        new_rows.push(grid.rows()[idx].clone());
    }
    let mut filtered = Grid::with_rows(grid.column_model().clone(), new_rows)?;
    filtered.set_mode(grid.mode());
    Ok(filtered)
}

/// Returns a compact, inspectable JSON summary of a [`BoolExpr`].
pub fn bool_query_to_json(expr: &BoolExpr) -> serde_json::Value {
    match expr {
        BoolExpr::And(lhs, rhs) => {
            let mut args = Vec::new();
            collect_and(lhs, &mut args);
            collect_and(rhs, &mut args);
            serde_json::json!({ "op": "and", "args": args })
        }
        BoolExpr::Or(lhs, rhs) => {
            let mut args = Vec::new();
            collect_or(lhs, &mut args);
            collect_or(rhs, &mut args);
            serde_json::json!({ "op": "or", "args": args })
        }
        BoolExpr::Not(inner) => {
            serde_json::json!({ "op": "not", "arg": bool_query_to_json(inner) })
        }
        BoolExpr::Text { col, val } => {
            let mut map = serde_json::Map::new();
            map.insert("op".into(), "text".into());
            if let Some(c) = col {
                map.insert("col".into(), c.as_str().into());
            }
            map.insert("val".into(), val.as_str().into());
            serde_json::Value::Object(map)
        }
        BoolExpr::Regex {
            col,
            pattern,
            case_insensitive,
        } => {
            let mut map = serde_json::Map::new();
            map.insert("op".into(), "regex".into());
            if let Some(c) = col {
                map.insert("col".into(), c.as_str().into());
            }
            map.insert("pattern".into(), pattern.as_str().into());
            map.insert("case_insensitive".into(), (*case_insensitive).into());
            serde_json::Value::Object(map)
        }
        BoolExpr::Compare { col, op, val } => {
            serde_json::json!({
                "op": "cmp",
                "col": col,
                "cmp": op.as_str(),
                "val": val,
            })
        }
        BoolExpr::State { col, pred } => {
            serde_json::json!({
                "op": "state",
                "col": col,
                "pred": pred.as_str(),
            })
        }
    }
}

fn collect_and(expr: &BoolExpr, out: &mut Vec<serde_json::Value>) {
    if let BoolExpr::And(lhs, rhs) = expr {
        collect_and(lhs, out);
        collect_and(rhs, out);
    } else {
        out.push(bool_query_to_json(expr));
    }
}

fn collect_or(expr: &BoolExpr, out: &mut Vec<serde_json::Value>) {
    if let BoolExpr::Or(lhs, rhs) = expr {
        collect_or(lhs, out);
        collect_or(rhs, out);
    } else {
        out.push(bool_query_to_json(expr));
    }
}

// ---------------------------------------------------------------------------
// Recursive-descent parser
// ---------------------------------------------------------------------------

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    nodes: usize,
}

enum RhsVal {
    Quoted(String),
    Bare(String),
    Regex {
        pattern: String,
        case_insensitive: bool,
    },
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            depth: 0,
            nodes: 0,
        }
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek_char(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn skip_ws(&mut self) {
        let trimmed = self.rest().trim_start();
        self.pos = self.src.len() - trimmed.len();
    }

    fn bump_node(&mut self) -> Result<(), RefineError> {
        self.nodes += 1;
        if self.nodes > MAX_BOOL_NODES {
            return Err(err_expr(format!(
                "boolean query exceeds {MAX_BOOL_NODES} AST nodes"
            )));
        }
        Ok(())
    }

    fn enter_depth(&mut self) -> Result<(), RefineError> {
        self.depth += 1;
        if self.depth > MAX_BOOL_DEPTH {
            return Err(err_expr(format!(
                "boolean query exceeds max nesting depth {MAX_BOOL_DEPTH}"
            )));
        }
        Ok(())
    }

    fn exit_depth(&mut self) {
        self.depth -= 1;
    }

    fn parse_or(&mut self) -> Result<BoolExpr, RefineError> {
        let mut lhs = self.parse_and()?;
        loop {
            self.skip_ws();
            if self.consume_keyword("or") {
                let rhs = self.parse_and()?;
                self.bump_node()?;
                lhs = BoolExpr::Or(Box::new(lhs), Box::new(rhs));
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<BoolExpr, RefineError> {
        let mut lhs = self.parse_not()?;
        loop {
            self.skip_ws();
            if self.eof() || self.peek_char() == Some(')') || self.peek_keyword("or") {
                break;
            }
            let explicit_and = self.consume_keyword("and");
            if explicit_and {
                self.skip_ws();
                if self.eof() || self.peek_char() == Some(')') {
                    return Err(err_expr("expected expression after AND"));
                }
            }
            let rhs = self.parse_not()?;
            self.bump_node()?;
            lhs = BoolExpr::And(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_not(&mut self) -> Result<BoolExpr, RefineError> {
        self.skip_ws();
        if self.consume_keyword("not") {
            self.enter_depth()?;
            let inner = self.parse_not()?;
            self.exit_depth();
            self.bump_node()?;
            return Ok(BoolExpr::Not(Box::new(inner)));
        }
        if self.peek_char() == Some('-') {
            let after = self.rest().get(1..).and_then(|s| s.chars().next());
            match after {
                Some(ch) if !ch.is_whitespace() => {
                    self.pos += 1;
                    self.enter_depth()?;
                    let inner = self.parse_not()?;
                    self.exit_depth();
                    self.bump_node()?;
                    return Ok(BoolExpr::Not(Box::new(inner)));
                }
                _ => {
                    return Err(err_expr("expected term after '-'"));
                }
            }
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<BoolExpr, RefineError> {
        self.skip_ws();
        let Some(ch) = self.peek_char() else {
            return Err(err_expr("unexpected end of boolean query"));
        };
        match ch {
            '(' => {
                self.pos += 1;
                self.enter_depth()?;
                let inner = self.parse_or()?;
                self.exit_depth();
                self.skip_ws();
                if self.peek_char() != Some(')') {
                    return Err(err_expr("unclosed '(' in boolean query"));
                }
                self.pos += 1;
                Ok(inner)
            }
            ')' => Err(err_expr("unexpected ')' in boolean query")),
            '/' => {
                let (pattern, case_insensitive) = self.parse_regex_lit()?;
                self.bump_node()?;
                Ok(BoolExpr::Regex {
                    col: None,
                    pattern,
                    case_insensitive,
                })
            }
            '"' => {
                let txt = self.parse_quoted()?;
                if self.peek_char() == Some(':') {
                    self.pos += 1;
                    return self.finish_field_colon(txt);
                }
                if let Some(op) = self.try_consume_cmp_op_ws() {
                    return self.finish_field_cmp(txt, op);
                }
                self.bump_node()?;
                Ok(BoolExpr::Text {
                    col: None,
                    val: txt,
                })
            }
            _ => {
                if self.peek_keyword("and") || self.peek_keyword("or") {
                    return Err(err_expr("unexpected boolean operator"));
                }
                let word = self.parse_bare_head()?;
                if word.is_empty() {
                    return Err(err_expr(format!(
                        "unexpected character '{}' at byte {}",
                        ch, self.pos
                    )));
                }
                if self.peek_char() == Some(':') {
                    self.pos += 1;
                    return self.finish_field_colon(word);
                }
                if let Some(op) = self.try_consume_cmp_op_ws() {
                    return self.finish_field_cmp(word, op);
                }
                self.bump_node()?;
                Ok(BoolExpr::Text {
                    col: None,
                    val: word,
                })
            }
        }
    }

    fn finish_field_colon(&mut self, col: String) -> Result<BoolExpr, RefineError> {
        if col.is_empty() {
            return Err(err_expr("empty column name before ':'"));
        }
        let rhs = self.parse_rhs(true)?;
        self.bump_node()?;
        match rhs {
            RhsVal::Regex {
                pattern,
                case_insensitive,
            } => Ok(BoolExpr::Regex {
                col: Some(col),
                pattern,
                case_insensitive,
            }),
            RhsVal::Quoted(val) => Ok(BoolExpr::Text {
                col: Some(col),
                val,
            }),
            RhsVal::Bare(val) => {
                if let Some(pred) = BoolStatePred::parse_word(&val) {
                    Ok(BoolExpr::State { col, pred })
                } else {
                    Ok(BoolExpr::Text {
                        col: Some(col),
                        val,
                    })
                }
            }
        }
    }

    fn finish_field_cmp(&mut self, col: String, op: BoolCmpOp) -> Result<BoolExpr, RefineError> {
        if col.is_empty() {
            return Err(err_expr(format!(
                "empty column name before '{}'",
                op.as_str()
            )));
        }
        self.skip_ws();
        let rhs = self.parse_rhs(false)?;
        let val = match rhs {
            RhsVal::Quoted(s) | RhsVal::Bare(s) => s,
            RhsVal::Regex { .. } => {
                return Err(err_expr(format!(
                    "regex not allowed after '{}'; use ':' instead",
                    op.as_str()
                )));
            }
        };
        self.bump_node()?;
        Ok(BoolExpr::Compare { col, op, val })
    }

    fn parse_rhs(&mut self, allow_regex: bool) -> Result<RhsVal, RefineError> {
        let Some(ch) = self.peek_char() else {
            return Err(err_expr("expected value after field operator"));
        };
        if ch.is_whitespace() || ch == ')' || ch == '(' {
            return Err(err_expr("expected value after field operator"));
        }
        if ch == '"' {
            return Ok(RhsVal::Quoted(self.parse_quoted()?));
        }
        if allow_regex && ch == '/' {
            let (pattern, case_insensitive) = self.parse_regex_lit()?;
            return Ok(RhsVal::Regex {
                pattern,
                case_insensitive,
            });
        }
        let val = self.parse_bare_rhs()?;
        if val.is_empty() {
            return Err(err_expr("expected value after field operator"));
        }
        Ok(RhsVal::Bare(val))
    }

    fn try_consume_cmp_op_ws(&mut self) -> Option<BoolCmpOp> {
        let saved = self.pos;
        self.skip_ws();
        let r = self.rest();
        let (op, len) = if r.starts_with("!=") {
            (BoolCmpOp::Ne, 2)
        } else if r.starts_with("<=") {
            (BoolCmpOp::Le, 2)
        } else if r.starts_with(">=") {
            (BoolCmpOp::Ge, 2)
        } else if r.starts_with('<') {
            (BoolCmpOp::Lt, 1)
        } else if r.starts_with('>') {
            (BoolCmpOp::Gt, 1)
        } else if r.starts_with('=') {
            (BoolCmpOp::Eq, 1)
        } else {
            self.pos = saved;
            return None;
        };
        self.pos += len;
        Some(op)
    }

    fn peek_keyword(&self, kw: &str) -> bool {
        let r = self.rest();
        if r.len() < kw.len() {
            return false;
        }
        let head = &r[..kw.len()];
        if !head.eq_ignore_ascii_case(kw) {
            return false;
        }
        match r[kw.len()..].chars().next() {
            None => true,
            Some(ch) => ch.is_whitespace() || ch == '(' || ch == ')',
        }
    }

    fn consume_keyword(&mut self, kw: &str) -> bool {
        if self.peek_keyword(kw) {
            self.pos += kw.len();
            true
        } else {
            false
        }
    }

    fn parse_quoted(&mut self) -> Result<String, RefineError> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        let mut chars = self.rest().char_indices();
        while let Some((off, ch)) = chars.next() {
            match ch {
                '\\' => {
                    let Some((_, esc)) = chars.next() else {
                        return Err(err_expr("unterminated escape in quoted string"));
                    };
                    match esc {
                        '\\' | '"' => out.push(esc),
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                }
                '"' => {
                    self.pos += off + 1;
                    return Ok(out);
                }
                other => out.push(other),
            }
        }
        Err(err_expr("unclosed quoted string in boolean query"))
    }

    fn parse_regex_lit(&mut self) -> Result<(String, bool), RefineError> {
        self.pos += 1; // opening '/'
        let mut pattern = String::new();
        let mut chars = self.rest().char_indices();
        let mut closed_at = None;
        while let Some((off, ch)) = chars.next() {
            match ch {
                '\\' => {
                    let Some((_, esc)) = chars.next() else {
                        return Err(err_expr("unterminated escape in regex literal"));
                    };
                    if esc == '/' {
                        pattern.push('/');
                    } else {
                        pattern.push('\\');
                        pattern.push(esc);
                    }
                }
                '/' => {
                    closed_at = Some(off + 1);
                    break;
                }
                other => pattern.push(other),
            }
        }
        let Some(end_off) = closed_at else {
            return Err(err_expr("unclosed regex literal '/'"));
        };
        self.pos += end_off;
        if pattern.is_empty() {
            return Err(err_expr("empty regex pattern"));
        }

        // Case-insensitive by default unless inline `(?-i)` or flags say otherwise.
        let mut case_insensitive = true;
        let flag_start = self.pos;
        for (off, ch) in self.rest().char_indices() {
            if ch.is_ascii_alphanumeric() {
                if ch == 'i' {
                    case_insensitive = true;
                } else {
                    return Err(err_expr(format!("unsupported regex flag '{ch}'")));
                }
                self.pos = flag_start + off + ch.len_utf8();
            } else {
                break;
            }
        }

        Ok((pattern, case_insensitive))
    }

    fn parse_bare_head(&mut self) -> Result<String, RefineError> {
        let start = self.pos;
        let r = self.rest();
        let mut end = r.len();
        for (off, ch) in r.char_indices() {
            if ch.is_whitespace() || matches!(ch, '(' | ')' | ':' | '=' | '<' | '>') {
                end = off;
                break;
            }
            if ch == '!' && r[off + 1..].starts_with('=') {
                end = off;
                break;
            }
        }
        self.pos = start + end;
        Ok(r[..end].to_string())
    }

    fn parse_bare_rhs(&mut self) -> Result<String, RefineError> {
        let start = self.pos;
        let r = self.rest();
        let mut end = r.len();
        for (off, ch) in r.char_indices() {
            if ch.is_whitespace() || matches!(ch, '(' | ')') {
                end = off;
                break;
            }
        }
        self.pos = start + end;
        Ok(r[..end].to_string())
    }
}

// ---------------------------------------------------------------------------
// Compilation & evaluation
// ---------------------------------------------------------------------------

enum TextMatcher {
    AnyNonNull,
    AsciiLower(String),
    UnicodeLower(String),
}

impl TextMatcher {
    fn new(needle: &str) -> Self {
        if needle.is_empty() {
            Self::AnyNonNull
        } else if needle.is_ascii() {
            Self::AsciiLower(needle.to_ascii_lowercase())
        } else {
            Self::UnicodeLower(needle.to_lowercase())
        }
    }

    #[inline]
    fn matches(&self, txt: &str, lower_buf: &mut String) -> bool {
        match self {
            Self::AnyNonNull => true,
            Self::AsciiLower(needle) => {
                if txt.is_ascii() {
                    contains_ascii_ignore_case(txt.as_bytes(), needle.as_bytes())
                } else {
                    fill_lowercase(txt, lower_buf);
                    lower_buf.contains(needle.as_str())
                }
            }
            Self::UnicodeLower(needle) => {
                fill_lowercase(txt, lower_buf);
                lower_buf.contains(needle.as_str())
            }
        }
    }
}

enum CompiledExpr {
    And(Box<CompiledExpr>, Box<CompiledExpr>),
    Or(Box<CompiledExpr>, Box<CompiledExpr>),
    Not(Box<CompiledExpr>),
    TextAll {
        matcher: TextMatcher,
    },
    TextCol {
        col_idx: usize,
        matcher: TextMatcher,
    },
    RegexAll {
        re: regex::Regex,
    },
    RegexCol {
        col_idx: usize,
        re: regex::Regex,
    },
    Compare {
        col_idx: usize,
        op: BoolCmpOp,
        target_num: Option<f64>,
        target_lower: String,
        target_ascii: bool,
    },
    State {
        col_idx: usize,
        pred: BoolStatePred,
    },
}

fn resolve_col(cm: &ColumnModel, name: &str) -> Result<usize, RefineError> {
    if let Ok(idx) = cm.index_of(name) {
        return Ok(idx);
    }
    let name_ascii = name.is_ascii();
    let name_lower = if name_ascii {
        String::new()
    } else {
        name.to_lowercase()
    };
    for (idx, col_name) in cm.names().iter().enumerate() {
        let matched = if name_ascii && col_name.is_ascii() {
            col_name.eq_ignore_ascii_case(name)
        } else {
            col_name.to_lowercase() == name_lower
        };
        if matched {
            return Ok(idx);
        }
    }
    Err(RefineError::UnknownColumn(name.to_string()))
}

fn parse_finite_f64(s: &str) -> Option<f64> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn compile_expr(
    expr: &BoolExpr,
    cm: &ColumnModel,
    depth: usize,
    node_cnt: &mut usize,
) -> Result<CompiledExpr, RefineError> {
    *node_cnt += 1;
    if *node_cnt > MAX_BOOL_NODES {
        return Err(err_expr(format!(
            "boolean query exceeds {MAX_BOOL_NODES} AST nodes"
        )));
    }
    if depth > MAX_BOOL_DEPTH {
        return Err(err_expr(format!(
            "boolean query exceeds max nesting depth {MAX_BOOL_DEPTH}"
        )));
    }
    match expr {
        BoolExpr::And(lhs, rhs) => Ok(CompiledExpr::And(
            Box::new(compile_expr(lhs, cm, depth + 1, node_cnt)?),
            Box::new(compile_expr(rhs, cm, depth + 1, node_cnt)?),
        )),
        BoolExpr::Or(lhs, rhs) => Ok(CompiledExpr::Or(
            Box::new(compile_expr(lhs, cm, depth + 1, node_cnt)?),
            Box::new(compile_expr(rhs, cm, depth + 1, node_cnt)?),
        )),
        BoolExpr::Not(inner) => Ok(CompiledExpr::Not(Box::new(compile_expr(
            inner,
            cm,
            depth + 1,
            node_cnt,
        )?))),
        BoolExpr::Text { col, val } => {
            let matcher = TextMatcher::new(val);
            match col {
                Some(name) => Ok(CompiledExpr::TextCol {
                    col_idx: resolve_col(cm, name)?,
                    matcher,
                }),
                None => Ok(CompiledExpr::TextAll { matcher }),
            }
        }
        BoolExpr::Regex {
            col,
            pattern,
            case_insensitive,
        } => {
            let re = crate::grid::build_regex(pattern, *case_insensitive)
                .map_err(|err| err_expr(format!("invalid regex pattern '{pattern}': {err}")))?;
            match col {
                Some(name) => Ok(CompiledExpr::RegexCol {
                    col_idx: resolve_col(cm, name)?,
                    re,
                }),
                None => Ok(CompiledExpr::RegexAll { re }),
            }
        }
        BoolExpr::Compare { col, op, val } => {
            let col_idx = resolve_col(cm, col)?;
            let target_num = parse_finite_f64(val);
            let target_ascii = val.is_ascii();
            let target_lower = if target_ascii {
                val.to_ascii_lowercase()
            } else {
                val.to_lowercase()
            };
            Ok(CompiledExpr::Compare {
                col_idx,
                op: *op,
                target_num,
                target_lower,
                target_ascii,
            })
        }
        BoolExpr::State { col, pred } => Ok(CompiledExpr::State {
            col_idx: resolve_col(cm, col)?,
            pred: *pred,
        }),
    }
}

struct EvalBuf {
    stack: [u8; 24],
    num_buf: String,
    lower_buf: String,
}

impl EvalBuf {
    fn new() -> Self {
        Self {
            stack: [0u8; 24],
            num_buf: String::new(),
            lower_buf: String::new(),
        }
    }
}

fn cell_text<'a>(
    val: &'a CellValue,
    stack: &'a mut [u8; 24],
    num_buf: &'a mut String,
) -> Option<&'a str> {
    match val {
        CellValue::Null => None,
        CellValue::String(s) | CellValue::Date(s) | CellValue::Error(s) => Some(s.as_str()),
        CellValue::Boolean(b) => Some(if *b { "true" } else { "false" }),
        CellValue::Number(n) => {
            if let Some(s) = crate::facet::fmt_f64_int(*n, stack) {
                Some(s)
            } else {
                num_buf.clear();
                let _ = write!(num_buf, "{n}");
                Some(num_buf.as_str())
            }
        }
    }
}

fn eval_cmp(
    val: &CellValue,
    op: BoolCmpOp,
    target_num: Option<f64>,
    target_lower: &str,
    target_ascii: bool,
    buf: &mut EvalBuf,
) -> bool {
    if matches!(val, CellValue::Null | CellValue::Error(_)) {
        return false;
    }
    if let Some(rhs) = target_num {
        let lhs_num = match val {
            CellValue::Number(n) if n.is_finite() => Some(*n),
            CellValue::String(s) => parse_finite_f64(s),
            _ => None,
        };
        if let Some(lhs) = lhs_num {
            return lhs.partial_cmp(&rhs).is_some_and(|ord| op.matches_ord(ord));
        }
    }
    let Some(txt) = cell_text(val, &mut buf.stack, &mut buf.num_buf) else {
        return false;
    };
    let ord = if target_ascii && txt.is_ascii() {
        cmp_ascii_ignore_case(txt.as_bytes(), target_lower.as_bytes())
    } else {
        fill_lowercase(txt, &mut buf.lower_buf);
        buf.lower_buf.as_str().cmp(target_lower)
    };
    op.matches_ord(ord)
}

#[inline]
fn cmp_ascii_ignore_case(haystack: &[u8], target_lower: &[u8]) -> Ordering {
    for (&h, &t) in haystack.iter().zip(target_lower.iter()) {
        let c = h.to_ascii_lowercase().cmp(&t);
        if c != Ordering::Equal {
            return c;
        }
    }
    haystack.len().cmp(&target_lower.len())
}

fn eval_compiled(expr: &CompiledExpr, row: &Row, width: usize, buf: &mut EvalBuf) -> bool {
    match expr {
        CompiledExpr::And(lhs, rhs) => {
            eval_compiled(lhs, row, width, buf) && eval_compiled(rhs, row, width, buf)
        }
        CompiledExpr::Or(lhs, rhs) => {
            eval_compiled(lhs, row, width, buf) || eval_compiled(rhs, row, width, buf)
        }
        CompiledExpr::Not(inner) => !eval_compiled(inner, row, width, buf),
        CompiledExpr::TextAll { matcher } => (0..width).any(|col_idx| {
            row.get(col_idx)
                .and_then(|cell| cell_text(cell.value(), &mut buf.stack, &mut buf.num_buf))
                .is_some_and(|txt| matcher.matches(txt, &mut buf.lower_buf))
        }),
        CompiledExpr::TextCol { col_idx, matcher } => row
            .get(*col_idx)
            .and_then(|cell| cell_text(cell.value(), &mut buf.stack, &mut buf.num_buf))
            .is_some_and(|txt| matcher.matches(txt, &mut buf.lower_buf)),
        CompiledExpr::RegexAll { re } => (0..width).any(|col_idx| {
            row.get(col_idx)
                .and_then(|cell| cell_text(cell.value(), &mut buf.stack, &mut buf.num_buf))
                .is_some_and(|txt| re.is_match(txt))
        }),
        CompiledExpr::RegexCol { col_idx, re } => row
            .get(*col_idx)
            .and_then(|cell| cell_text(cell.value(), &mut buf.stack, &mut buf.num_buf))
            .is_some_and(|txt| re.is_match(txt)),
        CompiledExpr::Compare {
            col_idx,
            op,
            target_num,
            target_lower,
            target_ascii,
        } => row
            .get(*col_idx)
            .is_some_and(|cell| eval_cmp(cell.value(), *op, *target_num, target_lower, *target_ascii, buf)),
        CompiledExpr::State { col_idx, pred } => row
            .get(*col_idx)
            .is_some_and(|cell| pred.matches(cell.value())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_extend::CellExtData;
    use crate::grid::GridMode;
    use crate::recon::{Recon, ReconJudgment};

    fn mk_grid(names: &[&str], rows: Vec<Vec<CellValue>>) -> Grid {
        let cm = ColumnModel::new(names.iter().map(|s| s.to_string()).collect()).unwrap();
        let grid_rows = rows.into_iter().map(Row::from_values).collect();
        Grid::with_rows(cm, grid_rows).unwrap()
    }

    // Verifies AND binds tighter than OR and parens override precedence.
    #[test]
    fn parse_precedence_and_parens() {
        let e1 = parse_bool_query("a OR b AND c").unwrap();
        let e2 = parse_bool_query("a OR (b AND c)").unwrap();
        assert_eq!(e1, e2);

        let e3 = parse_bool_query("(a OR b) AND c").unwrap();
        assert_ne!(e1, e3);
        let j = bool_query_to_json(&e1);
        assert_eq!(j["op"], "or");
        assert_eq!(j["args"][1]["op"], "and");
    }

    // Verifies case-insensitive keywords, NOT, -term, and implicit AND.
    #[test]
    fn parse_not_minus_and_implicit_and() {
        let grid = mk_grid(
            &["name", "city"],
            vec![
                vec![CellValue::string("Alice"), CellValue::string("Paris")],
                vec![CellValue::string("Bob"), CellValue::string("Paris")],
                vec![CellValue::string("Alice"), CellValue::string("London")],
            ],
        );
        let r1 = eval_bool_query(&grid, "alice paris", None).unwrap();
        assert_eq!(r1.row_indices, vec![0]);
        let r2 = eval_bool_query(&grid, "paris not alice", None).unwrap();
        assert_eq!(r2.row_indices, vec![1]);
        let r3 = eval_bool_query(&grid, "paris -alice", None).unwrap();
        assert_eq!(r3.row_indices, vec![1]);
        let r4 = eval_bool_query(&grid, "alice or bob and london", None).unwrap();
        assert_eq!(r4.row_indices, vec![0, 2]);
    }

    // Verifies quoted phrases preserve spaces and operator keywords.
    #[test]
    fn parse_quoted_phrase_literal() {
        let grid = mk_grid(
            &["title"],
            vec![
                vec![CellValue::string("Rock and Roll")],
                vec![CellValue::string("Rock Music")],
            ],
        );
        let res = eval_bool_query(&grid, r#""rock and roll""#, None).unwrap();
        assert_eq!(res.row_indices, vec![0]);
    }

    // Verifies bare, quoted, case-insensitive, and unknown column handling.
    #[test]
    fn field_qual_and_unknown_col() {
        let grid = mk_grid(
            &["First Name", "City"],
            vec![
                vec![CellValue::string("Alice"), CellValue::string("New York")],
                vec![CellValue::string("York"), CellValue::string("Boston")],
            ],
        );
        let r1 = eval_bool_query(&grid, r#""First Name":alice"#, None).unwrap();
        assert_eq!(r1.row_indices, vec![0]);
        let r2 = eval_bool_query(&grid, r#"city:"new york""#, None).unwrap();
        assert_eq!(r2.row_indices, vec![0]);
        let r3 = eval_bool_query(&grid, "CITY:york", None).unwrap();
        assert_eq!(r3.row_indices, vec![0]);
        let err = eval_bool_query(&grid, "nope:foo", None).unwrap_err();
        assert_eq!(err, RefineError::UnknownColumn("nope".into()));
    }

    // Verifies blank, empty, null, and error predicates vs quoted literals.
    #[test]
    fn state_preds_blank_empty_null_err() {
        let grid = mk_grid(
            &["val"],
            vec![
                vec![CellValue::Null],
                vec![CellValue::string("")],
                vec![CellValue::string(" ")],
                vec![CellValue::Error("boom".into())],
                vec![CellValue::string("null")],
            ],
        );
        assert_eq!(
            eval_bool_query(&grid, "val:blank", None).unwrap().row_indices,
            vec![0, 1]
        );
        assert_eq!(
            eval_bool_query(&grid, "val:empty", None).unwrap().row_indices,
            vec![1]
        );
        assert_eq!(
            eval_bool_query(&grid, "val:null", None).unwrap().row_indices,
            vec![0]
        );
        assert_eq!(
            eval_bool_query(&grid, "val:error", None).unwrap().row_indices,
            vec![3]
        );
        assert_eq!(
            eval_bool_query(&grid, r#"val:"null""#, None).unwrap().row_indices,
            vec![4]
        );
    }

    // Verifies numeric and string comparisons and SQL-like null/error exclusion.
    #[test]
    fn cmp_numeric_string_and_nulls() {
        let grid = mk_grid(
            &["score", "tag"],
            vec![
                vec![CellValue::Number(2.0), CellValue::string("Beta")],
                vec![CellValue::string("10"), CellValue::string("alpha")],
                vec![CellValue::Number(-5.0), CellValue::string("gamma")],
                vec![CellValue::Null, CellValue::Null],
                vec![CellValue::Error("bad".into()), CellValue::Error("bad".into())],
            ],
        );
        assert_eq!(
            eval_bool_query(&grid, "score>2", None).unwrap().row_indices,
            vec![1]
        );
        assert_eq!(
            eval_bool_query(&grid, "score>=2", None).unwrap().row_indices,
            vec![0, 1]
        );
        assert_eq!(
            eval_bool_query(&grid, "score < 0", None).unwrap().row_indices,
            vec![2]
        );
        assert_eq!(
            eval_bool_query(&grid, "score<=-5", None).unwrap().row_indices,
            vec![2]
        );
        assert_eq!(
            eval_bool_query(&grid, "score=10", None).unwrap().row_indices,
            vec![1]
        );
        assert_eq!(
            eval_bool_query(&grid, "score!=10", None).unwrap().row_indices,
            vec![0, 2]
        );
        assert_eq!(
            eval_bool_query(&grid, "tag<beta", None).unwrap().row_indices,
            vec![1]
        );
        assert_eq!(
            eval_bool_query(&grid, "tag=BETA", None).unwrap().row_indices,
            vec![0]
        );
    }

    // Verifies regex literals, default case-insensitivity, (?-i), and errors.
    #[test]
    fn regex_lit_flags_and_errors() {
        let grid = mk_grid(
            &["code"],
            vec![
                vec![CellValue::string("ABC-12")],
                vec![CellValue::string("abc-34")],
                vec![CellValue::string("a/b")],
            ],
        );
        assert_eq!(
            eval_bool_query(&grid, "/^abc-\\d+$/", None).unwrap().row_indices,
            vec![0, 1]
        );
        assert_eq!(
            eval_bool_query(&grid, "/(?-i)^ABC-/", None).unwrap().row_indices,
            vec![0]
        );
        assert_eq!(
            eval_bool_query(&grid, r"code:/a\/b/i", None).unwrap().row_indices,
            vec![2]
        );
        assert!(eval_bool_query(&grid, "/[unclosed/", None).is_err());
        assert!(eval_bool_query(&grid, "/abc/z", None).is_err());
        // Oversized regex rejected by build_regex's 1 MiB limit.
        assert!(eval_bool_query(&grid, r"/a{50000}/", None).is_err());
    }

    // Verifies filter_grid_bool preserves key col, mode, flags, recon, ext data.
    #[test]
    fn filter_preserves_row_metadata() {
        let mut cm = ColumnModel::new(vec!["id".into(), "name".into()]).unwrap();
        cm.set_key_column_index(1).unwrap();
        let mut r0 = Row::from_values(vec![CellValue::number(1.0), CellValue::string("Alice")]);
        r0.set_flagged(true);
        r0.set_starred(true);
        let mut recon = Recon::new("http://svc");
        recon.judgment = ReconJudgment::Matched;
        r0.get_mut(1).unwrap().set_recon(Some(recon.clone()));
        let mut ext = CellExtData::new();
        ext.insert("P1", CellValue::string("v1"));
        r0.get_mut(1).unwrap().set_ext_data(Some(ext.clone()));
        let r1 = Row::from_values(vec![CellValue::number(2.0), CellValue::string("Bob")]);

        let mut grid = Grid::with_rows(cm, vec![r0, r1]).unwrap();
        grid.set_mode(GridMode::Records);

        let filtered = filter_grid_bool(&grid, "name:alice").unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered.mode(), GridMode::Records);
        assert_eq!(filtered.column_model().key_column_index(), 1);
        let out_row = filtered.row(0).unwrap();
        assert!(out_row.flagged());
        assert!(out_row.starred());
        assert_eq!(out_row.get(1).unwrap().recon(), Some(&recon));
        assert_eq!(out_row.get(1).unwrap().ext_data(), Some(&ext));
    }

    // Verifies query length, nesting depth, and AST node caps reject excess.
    #[test]
    fn limits_len_depth_and_nodes() {
        let long_q = "a".repeat(MAX_BOOL_QUERY_CHARS + 1);
        assert!(parse_bool_query(&long_q).is_err());

        let deep_p = format!("{}a{}", "(".repeat(MAX_BOOL_DEPTH + 1), ")".repeat(MAX_BOOL_DEPTH + 1));
        assert!(parse_bool_query(&deep_p).is_err());

        let deep_not = format!("{}a", "NOT ".repeat(MAX_BOOL_DEPTH + 1));
        assert!(parse_bool_query(&deep_not).is_err());

        // 65 leaf terms + 64 AND nodes = 129 > MAX_BOOL_NODES (128).
        let many = vec!["x"; 65].join(" AND ");
        assert!(parse_bool_query(&many).is_err());
    }

    // Verifies limit truncation reports total_matches and truncated accurately.
    #[test]
    fn eval_limit_sets_truncated() {
        let grid = mk_grid(
            &["name"],
            vec![
                vec![CellValue::string("alpha")],
                vec![CellValue::string("alps")],
                vec![CellValue::string("also")],
            ],
        );
        let res = eval_bool_query(&grid, "al", Some(2)).unwrap();
        assert_eq!(res.row_indices, vec![0, 1]);
        assert_eq!(res.total_matches, 3);
        assert!(res.truncated);
    }

    // Verifies empty and malformed queries return Expression errors.
    #[test]
    fn parse_rejects_malformed_queries() {
        for q in ["", "   ", "()", "AND a", "a AND", "a OR )", "col:", "- ", "a - b"] {
            assert!(parse_bool_query(q).is_err(), "expected error for {q:?}");
        }
    }

    // Verifies bool_query_to_json produces compact summaries for all variants.
    #[test]
    fn json_summary_all_variants() {
        let expr = parse_bool_query(r#"name:al AND age>=20 AND -note:blank AND /x/"#).unwrap();
        let j = bool_query_to_json(&expr);
        assert_eq!(j["op"], "and");
        assert_eq!(j["args"].as_array().unwrap().len(), 4);
        assert_eq!(j["args"][0]["op"], "text");
        assert_eq!(j["args"][1]["op"], "cmp");
        assert_eq!(j["args"][1]["cmp"], ">=");
        assert_eq!(j["args"][2]["op"], "not");
        assert_eq!(j["args"][2]["arg"]["op"], "state");
        assert_eq!(j["args"][3]["op"], "regex");
    }
}
