//! Prepared statements for repeated query patterns, plus the
//! host-testable workload analysis that identifies them.
//!
//! # Engine support (verified in the vendored bundle)
//!
//! duckdb-wasm 1.32.0 supports reusable prepared statements end to end
//! (verified against `duckdb-browser.mjs` / `duckdb-browser-eh.worker.js`):
//! `connection.prepare(sql)` posts `CREATE_PREPARED` → the worker's
//! `duckdb_web_prepared_create` returns a statement id; the statement
//! object persists and `stmt.query(...params)` posts `RUN_PREPARED` →
//! `duckdb_web_prepared_run` **as many times as needed**; `stmt.close()`
//! posts `CLOSE_PREPARED` → `duckdb_web_prepared_close`. The glue already
//! uses this for one-shot `queryParams` (prepare → bind → execute →
//! close); this module exposes the reusable form: prepare once, run many.
//!
//! # API
//!
//! [`PreparedStatement`] is a handle to a glue-side statement on the
//! **analytics** connection: [`PreparedStatement::prepare`] validates and
//! prepares, [`PreparedStatement::query`] runs it with JSON-array
//! parameters (same conventions and 2^53 integer limitation as
//! [`super::query_params`]), [`PreparedStatement::close`] frees the
//! engine-side resources. Host targets report
//! [`DuckDbError::Unavailable`] after running the same validation.
//!
//! # When to use prepared statements
//!
//! Prepared statements pay off when the same statement SHAPE runs many
//! times with different values (facet panel refreshes, repeated
//! write-back queries, batch validation). [`detect_repeated_patterns`]
//! analyzes a query workload and reports the repeated shapes
//! ([`normalize_query_shape`] strips literals so `… = 'foo'` and
//! `… = 'bar'` group together) — the host-testable half of the
//! "should this be prepared?" decision. One-shot statements keep using
//! [`super::query`] / [`super::query_params`]; preparation adds a
//! round-trip and engine-side state, so it is not free.

use super::DuckDbError;
#[cfg(target_arch = "wasm32")]
use super::bindings;

/// A reusable prepared statement on the analytics connection.
///
/// Create with [`PreparedStatement::prepare`], run with
/// [`PreparedStatement::query`], release with [`PreparedStatement::close`].
/// The handle is inert data (a glue-side id); on host targets it can
/// never be constructed because `prepare` reports unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreparedStatement {
    id: u32,
}

impl PreparedStatement {
    /// Prepares `sql` on the analytics connection. The SQL is validated
    /// with [`super::validate_query`] first — prepared statements are
    /// single-statement by nature.
    ///
    /// Host targets: validates, then reports [`DuckDbError::Unavailable`].
    #[cfg(target_arch = "wasm32")]
    pub async fn prepare(sql: &str) -> Result<Self, DuckDbError> {
        super::validate_query(sql).map_err(DuckDbError::InvalidSql)?;
        let id = bindings::prepare_statement(sql)
            .await
            .map_err(DuckDbError::Failed)?;
        Ok(Self { id })
    }

    /// Host stub: validates, then reports unavailable.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn prepare(sql: &str) -> Result<Self, DuckDbError> {
        super::validate_query(sql).map_err(DuckDbError::InvalidSql)?;
        Err(DuckDbError::Unavailable)
    }

    /// Runs the prepared statement with JSON-array parameters (bound
    /// positionally, like [`super::query_params`]). Returns the result
    /// rows as a JSON array string.
    ///
    /// Host targets: validates the parameters, then reports
    /// [`DuckDbError::Unavailable`].
    #[cfg(target_arch = "wasm32")]
    pub async fn query(&self, params_json: &str) -> Result<String, DuckDbError> {
        super::validate_params_json(params_json).map_err(DuckDbError::InvalidSql)?;
        bindings::query_prepared(self.id, params_json)
            .await
            .map_err(DuckDbError::Failed)
    }

    /// Host stub: validates, then reports unavailable.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn query(&self, params_json: &str) -> Result<String, DuckDbError> {
        super::validate_params_json(params_json).map_err(DuckDbError::InvalidSql)?;
        Err(DuckDbError::Unavailable)
    }

    /// Closes the prepared statement, freeing the engine-side resources.
    /// Closing an already-closed statement is a no-op in the glue.
    ///
    /// Host targets: reports [`DuckDbError::Unavailable`].
    #[cfg(target_arch = "wasm32")]
    pub async fn close(self) -> Result<(), DuckDbError> {
        bindings::close_prepared(self.id)
            .await
            .map_err(DuckDbError::Failed)
    }

    /// Host stub: reports unavailable.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn close(self) -> Result<(), DuckDbError> {
        Err(DuckDbError::Unavailable)
    }

    /// The glue-side statement id (diagnostics).
    pub fn id(&self) -> u32 {
        self.id
    }
}

// ----- workload analysis (pure, host-tested) -----

/// A repeated query shape detected in a workload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryPattern {
    /// The normalized shape (literals replaced by `?`).
    pub shape: String,
    /// How many workload statements match this shape.
    pub count: usize,
    /// Up to three example statements, in workload order.
    pub examples: Vec<String>,
}

/// How many examples [`detect_repeated_patterns`] keeps per pattern.
const MAX_PATTERN_EXAMPLES: usize = 3;

/// Normalizes a SQL statement to its shape: string literals and number
/// literals are replaced by `?`, whitespace runs collapse to one space,
/// comments are stripped, and one trailing semicolon is removed.
/// Quoted identifiers are preserved verbatim (they are structure, not
/// values), and a digit following an identifier character does not
/// start a number literal (`c1`, `c2__num` stay intact).
///
/// Literal-aware in the same style as `super::has_stacked_statements`:
/// quotes and semicolons inside literals do not confuse the scanner, and
/// splicing only ever happens at ASCII boundaries, so non-ASCII text
/// (e.g. a `'🎉'` literal) is handled safely. This is a heuristic for
/// workload grouping, not a SQL parser: expressions like `a-1` may
/// normalize as if `1` were a literal — consistent grouping is what
/// matters, not perfect parsing.
pub fn normalize_query_shape(sql: &str) -> String {
    let mut out = Vec::with_capacity(sql.len());
    normalize_query_shape_into(sql, &mut out);
    // Safe: the input is valid UTF-8 and splicing only removes or
    // replaces ASCII segments at ASCII boundaries.
    String::from_utf8(out).expect("normalization preserves UTF-8 validity")
}

/// Writes the normalized shape of `sql` into `out`, clearing `out` first
/// so callers can reuse one scratch buffer across many statements.
fn normalize_query_shape_into(sql: &str, out: &mut Vec<u8>) {
    out.clear();
    let bytes = sql.as_bytes();
    out.reserve(bytes.len());
    let mut i = 0;
    // Whitespace collapsing: treat the start as "just emitted a space"
    // so leading whitespace is trimmed.
    let mut last_was_space = true;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            if !last_was_space {
                out.push(b' ');
                last_was_space = true;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => {
                // String literal → placeholder; '' is an escaped quote.
                out.push(b'?');
                last_was_space = false;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\'' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'"' => {
                // Quoted identifier: copy verbatim ("" is an escaped quote).
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'"' {
                        if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                out.extend_from_slice(&bytes[start..i]);
                last_was_space = false;
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                // Line comment: strip to the newline (emits one space).
                if !last_was_space {
                    out.push(b' ');
                    last_was_space = true;
                }
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                // Block comment: strip to the closing */ (or end).
                if !last_was_space {
                    out.push(b' ');
                    last_was_space = true;
                }
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            _ if is_number_start(bytes, i) => {
                out.push(b'?');
                last_was_space = false;
                i += 1;
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit()
                        || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
                {
                    i += 1;
                }
            }
            _ => {
                // Copy contiguous ordinary bytes in one slice instead of
                // pushing byte-by-byte.
                let start = i;
                i += 1;
                while i < bytes.len() {
                    let nb = bytes[i];
                    if nb.is_ascii_whitespace()
                        || matches!(nb, b'\'' | b'"' | b'-' | b'/')
                        || is_number_start(bytes, i)
                    {
                        break;
                    }
                    i += 1;
                }
                out.extend_from_slice(&bytes[start..i]);
                last_was_space = false;
            }
        }
    }
    // Strip trailing whitespace and one optional trailing semicolon so
    // `SELECT 1` and `SELECT 1;` share a shape.
    while matches!(out.last(), Some(b' ')) {
        out.pop();
    }
    if matches!(out.last(), Some(b';')) {
        out.pop();
        while matches!(out.last(), Some(b' ')) {
            out.pop();
        }
    }
}

/// Whether a number literal starts at `i`: a digit, or a sign/dot
/// followed by a digit — but never immediately after an identifier
/// character (so `c1` and `c2__num` are not mangled).
fn is_number_start(bytes: &[u8], i: usize) -> bool {
    let b = bytes[i];
    let digit_follows = |j: usize| j < bytes.len() && bytes[j].is_ascii_digit();
    let starts = match b {
        b'0'..=b'9' => true,
        b'.' => digit_follows(i + 1),
        b'-' | b'+' => {
            digit_follows(i + 1)
                || (bytes.get(i + 1) == Some(&b'.') && digit_follows(i + 2))
        }
        _ => false,
    };
    if !starts {
        return false;
    }
    // Not a literal when glued to an identifier character.
    if i > 0 {
        let prev = bytes[i - 1];
        if prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'"' {
            return false;
        }
    }
    true
}

/// Detects repeated query shapes in a workload — the statements that
/// benefit from prepared statements (prepare once, run many with
/// different parameters). Groups by [`normalize_query_shape`], keeps
/// shapes occurring at least `min_count` times (clamped to ≥ 1), and
/// returns them sorted by count descending, then shape ascending
/// (deterministic). Each pattern keeps up to three example statements.
pub fn detect_repeated_patterns(sqls: &[String], min_count: usize) -> Vec<QueryPattern> {
    let mut groups: std::collections::HashMap<String, (usize, Vec<String>)> =
        std::collections::HashMap::with_capacity(sqls.len().min(64));
    let mut shape_buf = Vec::new();
    for sql in sqls {
        normalize_query_shape_into(sql, &mut shape_buf);
        // Safe: normalization preserves UTF-8 validity.
        let shape = std::str::from_utf8(&shape_buf)
            .expect("normalization preserves UTF-8 validity");
        if let Some(entry) = groups.get_mut(shape) {
            entry.0 += 1;
            if entry.1.len() < MAX_PATTERN_EXAMPLES {
                entry.1.push(sql.clone());
            }
        } else {
            groups.insert(shape.to_owned(), (1, vec![sql.clone()]));
        }
    }
    let min_count = min_count.max(1);
    let matching = groups.values().filter(|(count, _)| *count >= min_count).count();
    let mut patterns: Vec<QueryPattern> = Vec::with_capacity(matching);
    for (shape, (count, examples)) in groups {
        if count >= min_count {
            patterns.push(QueryPattern {
                shape,
                count,
                examples,
            });
        }
    }
    patterns.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.shape.cmp(&b.shape))
    });
    patterns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_replaces_string_literals() {
        assert_eq!(
            normalize_query_shape("SELECT * FROM t WHERE c = 'foo'"),
            "SELECT * FROM t WHERE c = ?"
        );
        // Escaped quote inside the literal.
        assert_eq!(
            normalize_query_shape("SELECT 'it''s' AS v"),
            "SELECT ? AS v"
        );
        // Non-ASCII literal (multi-byte safe).
        assert_eq!(normalize_query_shape("SELECT '🎉'"), "SELECT ?");
        // Semicolon inside a literal does not confuse the scanner.
        assert_eq!(
            normalize_query_shape("SELECT 'a;b' AS v;"),
            "SELECT ? AS v"
        );
    }

    #[test]
    fn normalize_replaces_number_literals() {
        assert_eq!(
            normalize_query_shape("SELECT * FROM t WHERE x > 5"),
            "SELECT * FROM t WHERE x > ?"
        );
        assert_eq!(
            normalize_query_shape("SELECT * FROM t WHERE x > 10.5"),
            "SELECT * FROM t WHERE x > ?"
        );
        assert_eq!(
            normalize_query_shape("SELECT * FROM t WHERE x > -3e2"),
            "SELECT * FROM t WHERE x > ?"
        );
        // Same shape for different literal values.
        assert_eq!(
            normalize_query_shape("SELECT * FROM t WHERE x > 5"),
            normalize_query_shape("SELECT * FROM t WHERE x > 10.5")
        );
    }

    // normalize preserves identifiers and structure
    #[test]
    fn norm_keep_ids_and_structure() {
        // Digits glued to identifiers are not literals.
        assert_eq!(
            normalize_query_shape("SELECT c1, c2__num FROM t"),
            "SELECT c1, c2__num FROM t"
        );
        // Quoted identifiers are verbatim.
        assert_eq!(
            normalize_query_shape("SELECT \"c2__num\" FROM \"my table\""),
            "SELECT \"c2__num\" FROM \"my table\""
        );
        // Keywords and operators untouched.
        assert_eq!(
            normalize_query_shape("SELECT COUNT(*) FROM t WHERE c IS NOT NULL"),
            "SELECT COUNT(*) FROM t WHERE c IS NOT NULL"
        );
    }

    // normalize collapses whitespace and strips comments
    #[test]
    fn norm_collapses_ws_and_strips_comments() {
        assert_eq!(
            normalize_query_shape("  SELECT   *\nFROM   t  "),
            "SELECT * FROM t"
        );
        assert_eq!(
            normalize_query_shape("SELECT 1 -- trailing comment\n"),
            "SELECT ?"
        );
        assert_eq!(
            normalize_query_shape("SELECT /* mid */ 1"),
            "SELECT ?"
        );
        // Trailing semicolon stripped so both forms share a shape.
        assert_eq!(
            normalize_query_shape("SELECT 1;"),
            normalize_query_shape("SELECT 1")
        );
    }

    #[test]
    fn detect_groups_repeated_shapes() {
        let workload: Vec<String> = [
            "SELECT * FROM t WHERE c = 'foo'",
            "SELECT * FROM t WHERE c = 'bar'",
            "SELECT * FROM t WHERE c = 'baz'",
            "SELECT COUNT(*) FROM t",
            "SELECT * FROM t WHERE x > 1",
            "SELECT * FROM t WHERE x > 2",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let patterns = detect_repeated_patterns(&workload, 2);
        assert_eq!(patterns.len(), 2);
        // Sorted by count descending.
        assert_eq!(patterns[0].count, 3);
        assert_eq!(patterns[0].shape, "SELECT * FROM t WHERE c = ?");
        assert_eq!(patterns[0].examples.len(), 3);
        assert_eq!(patterns[1].count, 2);
        assert_eq!(patterns[1].shape, "SELECT * FROM t WHERE x > ?");
        // min_count filters singletons.
        assert!(detect_repeated_patterns(&workload, 4).is_empty());
        // min_count clamps to >= 1: everything appears.
        assert_eq!(detect_repeated_patterns(&workload, 0).len(), 3);
        // Examples cap at three.
        let many: Vec<String> = (0..10)
            .map(|i| format!("SELECT * FROM t WHERE c = 'v{i}'"))
            .collect();
        let patterns = detect_repeated_patterns(&many, 1);
        assert_eq!(patterns.len(), 1);
        assert_eq!(patterns[0].count, 10);
        assert_eq!(patterns[0].examples.len(), 3);
    }

    #[cfg(not(target_arch = "wasm32"))]
    // host prepared statement stubs validate then report unavailable
    #[test]
    fn host_prepared_statement_stubs_vld_then() {
        use std::future::Future;
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);

        // prepare validates first.
        let mut ok = std::pin::pin!(PreparedStatement::prepare("SELECT ?"));
        match ok.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut bad = std::pin::pin!(PreparedStatement::prepare(""));
        match bad.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::InvalidSql(_))) => {}
            other => panic!("expected InvalidSql, got {other:?}"),
        }
        // A hand-constructed handle (unreachable in practice on host)
        // still validates parameters before reporting unavailable.
        let stmt = PreparedStatement { id: 1 };
        let mut q = std::pin::pin!(stmt.query("not json"));
        match q.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::InvalidSql(_))) => {}
            other => panic!("expected InvalidSql, got {other:?}"),
        }
        let mut q = std::pin::pin!(stmt.query("[1]"));
        match q.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        let mut c = std::pin::pin!(stmt.close());
        match c.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Err(DuckDbError::Unavailable)) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
        assert_eq!(stmt.id(), 1);
    }

    // ----- shape grouping driving the prepared path -----

    /// Documents where prepare-once/query-many applies and where it
    /// cannot. Cross-column repetition does NOT group: column indices
    /// are baked into quoted identifiers, which normalization preserves
    /// — and identifiers cannot be bound parameters in SQL, so
    /// prepare-once-across-columns is impossible. Value-varying
    /// repetition (bucket counts, max-point caps) DOES group after
    /// normalization but still differs in SQL text, which is what the
    /// prepared generator variants solve by binding the values as
    /// `?::BIGINT` parameters (numeric_facet_buckets_prepared_sql,
    /// numeric_facet_log_buckets_prepared_sql, scatterplot_prepared_sql
    /// in the parent modules).
    // module generator shapes group by value not by column
    #[test]
    fn module_generator_shapes_group_val_not() {
        use crate::duckdb::extended;
        use crate::duckdb::{
            numeric_facet_buckets_params_json, numeric_facet_buckets_prepared_sql,
            numeric_facet_buckets_sql,
        };

        // Cross-column: the same query over different columns does not
        // group — the quoted identifiers differ and are preserved.
        let col0 = numeric_facet_buckets_sql("t", 0, 4);
        let col1 = numeric_facet_buckets_sql("t", 1, 4);
        assert_ne!(normalize_query_shape(&col0), normalize_query_shape(&col1));
        assert!(detect_repeated_patterns(&[col0, col1], 2).is_empty());

        // Value-varying: different bucket counts over the SAME column
        // group after normalization (number literals → ?), but the SQL
        // text still differs, so the engine would parse per count…
        let n4 = numeric_facet_buckets_sql("t", 0, 4);
        let n8 = numeric_facet_buckets_sql("t", 0, 8);
        assert_eq!(normalize_query_shape(&n4), normalize_query_shape(&n8));
        assert_ne!(n4, n8);
        let patterns = detect_repeated_patterns(&[n4, n8], 2);
        assert_eq!(patterns.len(), 1);
        assert_eq!(patterns[0].count, 2);

        // …which the prepared form solves: ONE statement text for every
        // count, with the count bound as parameters.
        let prepared = numeric_facet_buckets_prepared_sql("t", 0);
        assert!(prepared.contains("?::BIGINT"));
        assert!(!prepared.contains(" 4 "));
        assert_ne!(
            numeric_facet_buckets_params_json(4),
            numeric_facet_buckets_params_json(8)
        );
        // The clamp matches the literal form (0 → 1 in both).
        assert_eq!(
            numeric_facet_buckets_params_json(0),
            numeric_facet_buckets_params_json(1)
        );

        // Same for the scatterplot cap.
        let s10 = extended::scatterplot_sql("t", 0, 1, 10);
        let s100 = extended::scatterplot_sql("t", 0, 1, 100);
        assert_eq!(normalize_query_shape(&s10), normalize_query_shape(&s100));
        assert_ne!(s10, s100);
        let prepared_s = extended::scatterplot_prepared_sql("t", 0, 1);
        assert!(prepared_s.contains("?::BIGINT"));
        assert_ne!(
            extended::scatterplot_params_json(10),
            extended::scatterplot_params_json(100)
        );
        assert_eq!(
            extended::scatterplot_params_json(0),
            extended::scatterplot_params_json(1)
        );
    }
}
