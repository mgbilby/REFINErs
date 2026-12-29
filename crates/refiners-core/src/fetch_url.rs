//! Fetch-URL column addition (#2257) — core-side logic.
//!
//! Master's `ColumnAdditionByFetchingURLsOperation` evaluates a GREL
//! expression per row to produce a URL, fetches each URL over HTTP,
//! and adds a column holding the response bodies. The HTTP transport
//! stays OUT of refiners-core, exactly like the reconciliation client:
//! [`UrlFetcher`] is implemented by the host — refiners-web via
//! `web_sys` fetch (browser **CORS-limited**: only CORS-enabled
//! origins can be fetched from the wasm app) or the native devserver
//! (no CORS, but see the SSRF note below).
//!
//! Core provides three pieces:
//!
//! 1. [`plan_url_fetches`] — a pure planner evaluating the GREL
//!    expression per selected row (facet-filtered row selection is
//!    caller-supplied: our core has no engine config, so the app
//!    passes its filtered row indices — a documented deviation from
//!    master's engine-driven visit).
//! 2. [`fetch_url_values`] — an async orchestrator driving the
//!    injected transport with the security controls: an http/https
//!    URL whitelist (scheme + structure validation, see
//!    `is_allowed_url`), a response-size cap (default
//!    [`crate::importer::MAX_PROJECT_CELL_TEXT_BYTES`]), a per-request
//!    timeout honored by the implementor, and delay-based rate
//!    limiting via [`UrlFetcher::sleep`].
//! 3. [`FetchReport::column_values`] — maps the outcome to the
//!    per-row values of the existing
//!    [`crate::history::Operation::AddColumn`], which stores the
//!    fetched results so apply / revert / redo are deterministic pure
//!    writes (the same pattern as `DataExtendOperation`: the operation
//!    stores data, not URLs).
//!
//! # Security notes for host implementors
//!
//! - The URL whitelist is enforced core-side per URL by
//!   `is_allowed_url`; rejected URLs are never fetched and are
//!   counted in [`FetchReport::failed`] (and stored as error cells
//!   under [`FetchOnError::StoreError`]). Validation is fail-closed:
//!   anything ambiguous is rejected rather than normalized.
//! - Implementors MUST honor `timeout` and SHOULD cap streamed
//!   response bodies at `max_response_bytes` (core re-checks the
//!   returned string's length, but only after the body is in
//!   memory).
//! - The native devserver path can reach internal networks (SSRF):
//!   deployers should additionally restrict destinations at the
//!   transport layer. The wasm path is limited by browser CORS.
//!
//! # URL validation: rejected and deliberately accepted
//!
//! `is_allowed_url` rejects, before any transport call:
//!
//! - any scheme other than `http`/`https` (case-insensitive per
//!   RFC 3986), including scheme-relative (`//host`), single-slash
//!   (`http:/path`), and no-scheme strings;
//! - URLs containing ASCII control characters or spaces anywhere
//!   (leading, trailing, or embedded) — parsers disagree on
//!   handling them, so they are rejected, never trimmed;
//! - URLs containing backslashes — WHATWG parsers treat `\` as `/`
//!   for http(s) while others do not (`http://host\@evil.com/`);
//! - URLs with an empty host (`http://`, `http:///path`) or with
//!   userinfo credentials (`http://user@host/`) — a phishing and
//!   log-leakage vector.
//!
//! Deliberately ACCEPTED (documented allowances, with rationale):
//!
//! - **IP-literal hosts** (`http://192.168.0.1/`, `http://[::1]/`)
//!   and **non-default ports** (`http://host:8080/`): core-side
//!   filtering would break legitimate internal/devserver use and is
//!   bypassable anyway (DNS rebinding, alternate IP encodings);
//!   destination policy belongs at the transport/egress layer, as
//!   the SSRF note above says.
//! - **Case variants** of the scheme and host (`HTTP://EXAMPLE.COM`):
//!   case-insensitive per RFC 3986; the original string is passed
//!   to the transport unchanged.
//! - **Non-ASCII (internationalized) URLs**: valid IRIs; encoding
//!   is the transport's job.
//! - Host-level canonicalization (percent-encoding, IDNA) is left
//!   to the transport — it is not a whitelist bypass (the scheme
//!   and structure checks above still hold).
//!
//! # Error surfacing (#2257)
//!
//! Per-row failures never abort the run silently: they are counted
//! in [`FetchReport::failed`] and, under [`FetchOnError::StoreError`],
//! stored as error cells — so the app can show both the cells and a
//! summary like "12 of 50 fetches failed".

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use crate::error::RefineError;
use crate::grid::Grid;
use crate::recon_client::BoxFuture;
use crate::value::CellValue;

/// The default response-size cap: reuses the project cell-text
/// budget ([`crate::importer::MAX_PROJECT_CELL_TEXT_BYTES`]).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = crate::importer::MAX_PROJECT_CELL_TEXT_BYTES;

/// A fetch failure. The transport owns the details; core only needs
/// a message for error cells and reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchError {
    /// Human-readable failure description.
    pub message: String,
}

impl FetchError {
    /// Builds a fetch error from a displayable message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for FetchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for FetchError {}

/// The host-provided HTTP transport for fetch-URL runs.
///
/// Implementations live outside refiners-core (refiners-web's wasm fetch,
/// the native devserver's HTTP client, test mocks). Both methods
/// return boxed futures so the trait stays object-safe and
/// wasm-friendly (no `Send` bound, like [`BoxFuture`] itself).
pub trait UrlFetcher {
    /// GET `url` with `headers` and return the response body as text.
    ///
    /// `timeout` bounds the request — implementors MUST honor it (wasm
    /// implementors can use an `AbortController`). Implementors SHOULD
    /// also cap the streamed body at the run's size limit; core
    /// re-checks the returned length but only after the body is in
    /// memory.
    fn get_text<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
        timeout: Duration,
    ) -> BoxFuture<'a, Result<String, FetchError>>;

    /// Sleep for `dur` — the rate limiting between requests.
    /// Implementors map this to their runtime's timer (wasm:
    /// `setTimeout` via wasm-bindgen; native: the async runtime's
    /// sleep). Test mocks return immediately.
    fn sleep<'a>(&'a self, dur: Duration) -> BoxFuture<'a, ()>;
}

/// What to do with a failed fetch (master's `OnError`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FetchOnError {
    /// Leave the new column's cell null for that row (master's
    /// SetToBlank).
    #[default]
    SetToBlank,
    /// Store an error cell holding the failure message (master's
    /// StoreError).
    StoreError,
}

/// Options for [`fetch_url_values`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchUrlOptions {
    /// Per-request timeout, honored by the [`UrlFetcher`]
    /// implementor. Default 30 seconds.
    pub timeout: Duration,
    /// Delay between requests (rate limiting), slept through
    /// [`UrlFetcher::sleep`]. Default zero (master's default); 
    /// deployers should set a positive delay for public endpoints.
    pub delay: Duration,
    /// Maximum response body in bytes; larger responses count as
    /// failures. Default [`DEFAULT_MAX_RESPONSE_BYTES`].
    pub max_response_bytes: usize,
    /// Cache responses per URL within one run (master's
    /// `cacheResponses`). Default `true`.
    pub cache: bool,
    /// Failure behavior. Default [`FetchOnError::SetToBlank`].
    pub on_error: FetchOnError,
    /// Extra request headers sent with every fetch. Default empty.
    pub headers: Vec<(String, String)>,
}

impl Default for FetchUrlOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            delay: Duration::ZERO,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            cache: true,
            on_error: FetchOnError::SetToBlank,
            headers: Vec::new(),
        }
    }
}

/// The outcome of one fetch-URL run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FetchReport {
    /// (row index, value) pairs for the new column, in plan order.
    /// Under [`FetchOnError::StoreError`] failures appear here as
    /// error cells; under SetToBlank they are absent (the cell stays
    /// null).
    pub values: Vec<(usize, CellValue)>,
    /// How many planned URLs failed (transport error, oversized
    /// response, or a rejected URL).
    pub failed: usize,
}

impl FetchReport {
    /// The per-row values for the new column — null everywhere except
    /// the reported rows — ready for
    /// [`crate::history::Operation::AddColumn`].
    pub fn column_values(&self, row_count: usize) -> Vec<CellValue> {
        let mut values = vec![CellValue::Null; row_count];
        for (row, value) in &self.values {
            if *row < row_count {
                values[*row] = value.clone();
            }
        }
        values
    }
}

/// Evaluates `url_expression` (GREL) in each selected row's context
/// at `base_column` — so `value` in the expression is the base
/// column's cell, as in master — and returns (row index, URL) pairs.
///
/// `rows` selects the rows to visit (the app passes its
/// facet-filtered row indices; `None` visits every row). Rows whose
/// expression result is null or empty text are skipped (master
/// fetches only rows that produced a URL). Expression errors propagate
/// (fail fast, like the transform operations).
pub fn plan_url_fetches(
    grid: &Grid,
    base_column: usize,
    url_expression: &str,
    rows: Option<&[usize]>,
) -> Result<Vec<(usize, String)>, RefineError> {
    let width = grid.column_model().len();
    if base_column >= width {
        return Err(RefineError::ColumnIndexOutOfBounds {
            index: base_column,
            len: width,
        });
    }
    let indices: Vec<usize> = match rows {
        Some(rs) => rs.to_vec(),
        None => (0..grid.len()).collect(),
    };
    let mut planned = Vec::new();
    for row in indices {
        if row >= grid.len() {
            return Err(RefineError::RowIndexOutOfBounds {
                index: row,
                len: grid.len(),
            });
        }
        let value = crate::grel::eval(url_expression, grid, row, base_column)?;
        let text = value.to_string();
        if text.is_empty() {
            continue;
        }
        planned.push((row, text));
    }
    Ok(planned)
}

/// Fetches every planned URL through `fetcher` and maps the results
/// to new-column values.
///
/// Security controls, in order per URL: the http/https URL
/// whitelist (`is_allowed_url` — scheme plus structure validation;
/// rejected URLs are never fetched), the response-size cap
/// (re-checked core-side after the transport returns), and the
/// per-request timeout + inter-request delay honored through the
/// transport. Responses are cached per URL within the run when
/// [`FetchUrlOptions::cache`] is set (master caches 2048 entries for
/// 10 minutes; our single-run cache is simpler — documented
/// deviation).
pub async fn fetch_url_values(
    fetcher: &dyn UrlFetcher,
    planned: &[(usize, String)],
    options: &FetchUrlOptions,
) -> FetchReport {
    let mut report = FetchReport::default();
    let mut cache: HashMap<String, Result<String, FetchError>> = HashMap::new();
    let total = planned.len();
    for (i, (row, url)) in planned.iter().enumerate() {
        if !is_allowed_url(url) {
            report.failed += 1;
            if options.on_error == FetchOnError::StoreError {
                report.values.push((
                    *row,
                    CellValue::Error(format!("rejected URL: {url}")),
                ));
            }
            continue;
        }
        let result = if options.cache {
            match cache.get(url) {
                Some(cached) => cached.clone(),
                None => {
                    let fetched = fetch_one(fetcher, url, options).await;
                    cache.insert(url.clone(), fetched.clone());
                    fetched
                }
            }
        } else {
            fetch_one(fetcher, url, options).await
        };
        match result {
            Ok(body) => report.values.push((*row, CellValue::string(body))),
            Err(e) => {
                report.failed += 1;
                if options.on_error == FetchOnError::StoreError {
                    report.values.push((*row, CellValue::Error(e.message)));
                }
            }
        }
        // Rate limiting: delay between requests, not after the last.
        if i + 1 < total && !options.delay.is_zero() {
            fetcher.sleep(options.delay).await;
        }
    }
    report
}

/// One fetch with the response-size cap re-checked core-side.
async fn fetch_one(
    fetcher: &dyn UrlFetcher,
    url: &str,
    options: &FetchUrlOptions,
) -> Result<String, FetchError> {
    crate::http_headers::validate_session_headers(&options.headers)
        .map_err(|error| FetchError::new(format!("headers: {error}")))?;
    let body = fetcher
        .get_text(url, &options.headers, options.timeout)
        .await?;
    if body.len() > options.max_response_bytes {
        return Err(FetchError::new(format!(
            "response of {} bytes exceeds the {} byte cap",
            body.len(),
            options.max_response_bytes
        )));
    }
    Ok(body)
}

/// The http/https URL whitelist, shared crate-wide (the
/// reconciliation client's manifest validation uses the same rules).
/// Fail-closed validation, applied before any transport call (see the
/// module docs for the full rejected/accepted lists and the
/// rationale):
///
/// 1. No ASCII control characters or spaces anywhere in the string
///    (leading, trailing, or embedded) — rejected, never trimmed,
///    because parsers disagree on handling them.
/// 2. No backslashes — WHATWG parsers treat `\` as `/` for http(s),
///    others do not.
/// 3. The scheme must be `http` or `https`, case-insensitive
///    (RFC 3986).
/// 4. The authority (up to the first `/`, `?`, `#`) must be a
///    non-empty host with no userinfo (`@` — credentials are a
///    phishing and log-leakage vector).
///
/// Deliberately accepted: IP-literal hosts, non-default ports,
/// case variants, and non-ASCII (internationalized) URLs — see the
/// module docs. The original string is passed to the transport
/// unchanged; host canonicalization is the transport's job.
pub fn is_allowed_url(url: &str) -> bool {
    if url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return false;
    }
    if url.contains('\\') {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("http://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else {
        return false;
    };
    let authority_end = rest
        .find(['/', '?', '#'])
        .unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    !authority.is_empty() && !authority.contains('@')
}

pub const MAX_REDIRECTS: usize = 5;

pub fn resolve_redirect_url(base: &str, location: &str) -> Result<String, FetchError> {
    if !is_allowed_url(base) {
        return Err(FetchError::new(format!("invalid redirect base URL: {base}")));
    }
    let location = location.trim();
    if location.is_empty() {
        return Err(FetchError::new("empty Location header"));
    }
    if location.bytes().any(|b| b <= 0x20 || b == 0x7f) || location.contains('\\') {
        return Err(FetchError::new("redirect Location contains rejected characters"));
    }
    let base_url = url::Url::parse(base)
        .map_err(|e| FetchError::new(format!("invalid redirect base URL {base:?}: {e}")))?;
    let resolved = base_url
        .join(location)
        .map_err(|e| FetchError::new(format!("invalid redirect Location {location:?}: {e}")))?;
    let resolved = resolved.to_string();
    if !is_allowed_url(&resolved) {
        return Err(FetchError::new(format!(
            "redirect target rejected by URL policy: {resolved}"
        )));
    }
    Ok(resolved)
}

pub fn next_redirect(
    current_url: &str,
    location: &str,
    headers: &[(String, String)],
    followed: usize,
) -> Result<(String, Vec<(String, String)>), FetchError> {
    if followed >= MAX_REDIRECTS {
        return Err(FetchError::new(format!(
            "too many redirects (>{MAX_REDIRECTS})"
        )));
    }
    let next_url = resolve_redirect_url(current_url, location)?;
    let current = url::Url::parse(current_url)
        .map_err(|e| FetchError::new(format!("invalid redirect base URL: {e}")))?;
    let next = url::Url::parse(&next_url)
        .map_err(|e| FetchError::new(format!("invalid redirect target URL: {e}")))?;
    let same_origin = current.scheme() == next.scheme()
        && current.host_str() == next.host_str()
        && current.port_or_known_default() == next.port_or_known_default();
    let next_headers = if same_origin {
        headers.to_vec()
    } else {
        headers
            .iter()
            .filter(|(name, _)| {
                name.eq_ignore_ascii_case("accept")
                    || name.eq_ignore_ascii_case("accept-language")
            })
            .cloned()
            .collect()
    };
    Ok((next_url, next_headers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::ColumnModel;
    use crate::row::Row;
    use std::cell::RefCell;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    /// Drives a future to completion; panics if it ever pends (the
    /// mock fetcher below is always immediately ready).
    fn block_on<F: Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("future pended; mock fetcher is always ready"),
        }
    }

    /// A mock fetcher: canned per-URL responses, recorded calls and
    /// sleeps.
    struct MockFetcher {
        responses: RefCell<HashMap<String, Result<String, FetchError>>>,
        got: RefCell<Vec<String>>,
        got_headers: RefCell<Vec<Vec<(String, String)>>>,
        slept: RefCell<Vec<Duration>>,
    }

    impl MockFetcher {
        fn new() -> Self {
            Self {
                responses: RefCell::new(HashMap::new()),
                got: RefCell::new(Vec::new()),
                got_headers: RefCell::new(Vec::new()),
                slept: RefCell::new(Vec::new()),
            }
        }

        fn respond(&self, url: &str, body: &str) {
            self.responses
                .borrow_mut()
                .insert(url.to_string(), Ok(body.to_string()));
        }

        fn fail(&self, url: &str, message: &str) {
            self.responses
                .borrow_mut()
                .insert(url.to_string(), Err(FetchError::new(message)));
        }
    }

    impl UrlFetcher for MockFetcher {
        fn get_text<'a>(
            &'a self,
            url: &'a str,
            headers: &'a [(String, String)],
            _timeout: Duration,
        ) -> BoxFuture<'a, Result<String, FetchError>> {
            self.got.borrow_mut().push(url.to_string());
            self.got_headers.borrow_mut().push(headers.to_vec());
            let result = self
                .responses
                .borrow()
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(FetchError::new("no canned response")));
            Box::pin(std::future::ready(result))
        }

        fn sleep<'a>(&'a self, dur: Duration) -> BoxFuture<'a, ()> {
            self.slept.borrow_mut().push(dur);
            Box::pin(std::future::ready(()))
        }
    }

    fn url_grid() -> Grid {
        let cm = ColumnModel::new(vec!["id".to_string(), "link".to_string()]).unwrap();
        Grid::with_rows(
            cm,
            vec![
                Row::from_values(vec![
                    CellValue::string("r1"),
                    CellValue::string("https://example.com/a"),
                ]),
                Row::from_values(vec![
                    CellValue::string("r2"),
                    CellValue::string("https://example.com/b"),
                ]),
                Row::from_values(vec![CellValue::string("r3"), CellValue::Null]),
            ],
        )
        .unwrap()
    }

    #[test]
    fn planner_evaluates_the_expression_per_row() {
        let grid = url_grid();
        // `value` is the base column's cell; the null row is skipped.
        let planned = plan_url_fetches(&grid, 1, "value", None).unwrap();
        assert_eq!(
            planned,
            vec![
                (0, "https://example.com/a".to_string()),
                (1, "https://example.com/b".to_string())
            ]
        );
        // Row selection restricts the visit.
        let planned = plan_url_fetches(&grid, 1, "value", Some(&[1])).unwrap();
        assert_eq!(planned, vec![(1, "https://example.com/b".to_string())]);
        // Bounds are validated.
        assert!(plan_url_fetches(&grid, 7, "value", None).is_err());
        assert!(plan_url_fetches(&grid, 1, "value", Some(&[9])).is_err());
    }

    // orchestrator maps responses and counts failures
    #[test]
    fn orchestrator_maps_resps_cnts_failures() {
        let mock = MockFetcher::new();
        mock.respond("https://example.com/a", "body-a");
        mock.fail("https://example.com/b", "connection refused");
        let planned = vec![
            (0, "https://example.com/a".to_string()),
            (1, "https://example.com/b".to_string()),
        ];

        // SetToBlank: the failure is absent from the values.
        let report = block_on(fetch_url_values(&mock, &planned, &FetchUrlOptions::default()));
        assert_eq!(report.failed, 1);
        assert_eq!(
            report.values,
            vec![(0, CellValue::string("body-a"))]
        );
        assert_eq!(
            report.column_values(3),
            vec![
                CellValue::string("body-a"),
                CellValue::Null,
                CellValue::Null
            ]
        );

        // StoreError: the failure becomes an error cell.
        let options = FetchUrlOptions {
            on_error: FetchOnError::StoreError,
            ..FetchUrlOptions::default()
        };
        let report = block_on(fetch_url_values(&mock, &planned, &options));
        assert_eq!(report.failed, 1);
        assert_eq!(report.values.len(), 2);
        assert_eq!(
            report.values[1],
            (1, CellValue::Error("connection refused".to_string()))
        );
    }

    // orchestrator validates and forwards headers
    #[test]
    fn orchestrator_vld_and_forwards_hdrs() {
        let mock = MockFetcher::new();
        let planned = vec![(0, "https://example.com/a".to_string())];
        mock.respond("https://example.com/a", "body-a");
        let headers = vec![("Authorization".to_string(), "Bearer token".to_string())];
        let options = FetchUrlOptions {
            headers: headers.clone(),
            ..FetchUrlOptions::default()
        };
        let report = block_on(fetch_url_values(&mock, &planned, &options));
        assert_eq!(report.failed, 0);
        assert_eq!(mock.got_headers.borrow().as_slice(), &[headers]);

        let options = FetchUrlOptions {
            on_error: FetchOnError::StoreError,
            headers: vec![
                ("X-Test".to_string(), "one".to_string()),
                ("x-test".to_string(), "two".to_string()),
            ],
            ..FetchUrlOptions::default()
        };
        let report = block_on(fetch_url_values(&mock, &planned, &options));
        assert_eq!(report.failed, 1);
        assert!(report.values[0].1.to_string().contains("duplicate"));
        assert_eq!(mock.got.borrow().len(), 1);
    }

    // orchestrator enforces the scheme whitelist
    #[test]
    fn orchestrator_enforces_scheme_whitelist() {
        let mock = MockFetcher::new();
        let planned = vec![
            (0, "file:///etc/passwd".to_string()),
            (1, "ftp://example.com/x".to_string()),
            (2, "https://example.com/ok".to_string()),
        ];
        mock.respond("https://example.com/ok", "fine");
        let options = FetchUrlOptions {
            on_error: FetchOnError::StoreError,
            ..FetchUrlOptions::default()
        };
        let report = block_on(fetch_url_values(&mock, &planned, &options));
        // Only the https URL was ever fetched.
        assert_eq!(&*mock.got.borrow(), &["https://example.com/ok".to_string()]);
        assert_eq!(report.failed, 2);
        assert_eq!(report.values.len(), 3);
        assert!(matches!(&report.values[0].1, CellValue::Error(m) if m.contains("rejected URL")));
    }

    // url validation pins the accepted and rejected sets
    #[test]
    fn url_vld_pins_the_accepted_and_rej_sets() {
        // Accepted: http/https in any case, hosts with ports, IP
        // literals, query/fragment, internationalized paths, and a
        // host with no trailing slash (documented allowances).
        for ok in [
            "http://example.com/",
            "https://example.com/path?q=1#frag",
            "HTTP://EXAMPLE.COM/UPPER",
            "Http://Example.COM/Mixed",
            "http://example.com:8080/port",
            "http://192.168.0.1/internal",
            "http://[::1]:8080/v6",
            "https://example.com/ünïcode/päth",
            "http://example.com",
            "http://example.com/@mention-in-path",
        ] {
            assert!(is_allowed_url(ok), "should accept: {ok:?}");
        }
        // Rejected, fail closed: scheme bypasses, parser-disagreement
        // characters, empty hosts, and userinfo credentials.
        for bad in [
            "",
            "example.com/x",
            "//example.com/x",
            "http:/example.com",
            "http:example.com",
            "https:/example.com",
            "ftp://example.com/x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html;base64,xxx",
            " http://example.com/x",
            "http://example.com/x ",
            "http://example.com/\t",
            "http://exa\nmple.com/",
            "http://example.com\u{7f}/x",
            "http://example.com\\@evil.com/",
            "http:\\example.com",
            "http://",
            "http:///path",
            "https://?q=1",
            "https://#frag",
            "http://user@example.com/",
            "http://user:pass@example.com/",
            "https://@example.com/",
        ] {
            assert!(!is_allowed_url(bad), "should reject: {bad:?}");
        }
    }

    #[test]
    fn orchestrator_never_fetches_rejected_urls() {
        let mock = MockFetcher::new();
        let planned = vec![
            (0, "http://example.com/x ".to_string()),
            (1, "http://user@example.com/".to_string()),
            (2, "http://".to_string()),
            (3, "http://example.com\\@evil.com/".to_string()),
            (4, "https://example.com/ok".to_string()),
        ];
        mock.respond("https://example.com/ok", "fine");
        // StoreError: every rejected row becomes an error cell and
        // only the valid URL ever reaches the transport.
        let options = FetchUrlOptions {
            on_error: FetchOnError::StoreError,
            ..FetchUrlOptions::default()
        };
        let report = block_on(fetch_url_values(&mock, &planned, &options));
        assert_eq!(
            &*mock.got.borrow(),
            &["https://example.com/ok".to_string()]
        );
        assert_eq!(report.failed, 4);
        assert_eq!(report.values.len(), 5);
        for (_, value) in &report.values[..4] {
            assert!(
                matches!(value, CellValue::Error(m) if m.contains("rejected URL")),
                "unexpected value: {value:?}"
            );
        }
        // SetToBlank: rejected rows leave null cells, still counted.
        let report = block_on(fetch_url_values(&mock, &planned, &FetchUrlOptions::default()));
        assert_eq!(report.failed, 4);
        assert_eq!(report.values, vec![(4, CellValue::string("fine"))]);
        assert_eq!(
            report.column_values(5),
            vec![
                CellValue::Null,
                CellValue::Null,
                CellValue::Null,
                CellValue::Null,
                CellValue::string("fine")
            ]
        );
    }

    #[test]
    fn orchestrator_caps_response_size() {
        let mock = MockFetcher::new();
        mock.respond("https://example.com/big", &"x".repeat(100));
        let planned = vec![(0, "https://example.com/big".to_string())];
        let options = FetchUrlOptions {
            max_response_bytes: 10,
            on_error: FetchOnError::StoreError,
            ..FetchUrlOptions::default()
        };
        let report = block_on(fetch_url_values(&mock, &planned, &options));
        assert_eq!(report.failed, 1);
        assert!(matches!(&report.values[0].1, CellValue::Error(m) if m.contains("cap")));
    }

    #[test]
    fn orchestrator_caches_and_delays() {
        let mock = MockFetcher::new();
        mock.respond("https://example.com/a", "body-a");
        // The same URL planned twice: one transport call with cache.
        let planned = vec![
            (0, "https://example.com/a".to_string()),
            (1, "https://example.com/a".to_string()),
        ];
        let options = FetchUrlOptions {
            delay: Duration::from_millis(50),
            ..FetchUrlOptions::default()
        };
        let report = block_on(fetch_url_values(&mock, &planned, &options));
        assert_eq!(report.failed, 0);
        assert_eq!(report.values.len(), 2);
        assert_eq!(mock.got.borrow().len(), 1);
        // One sleep between the two planned rows.
        assert_eq!(&*mock.slept.borrow(), &[Duration::from_millis(50)]);

        // Without cache both rows hit the transport.
        let mock2 = MockFetcher::new();
        mock2.respond("https://example.com/a", "body-a");
        let options = FetchUrlOptions {
            cache: false,
            ..FetchUrlOptions::default()
        };
        block_on(fetch_url_values(&mock2, &planned, &options));
        assert_eq!(mock2.got.borrow().len(), 2);
        // No delay configured: no sleeps.
        assert!(mock2.slept.borrow().is_empty());
    }

    // redirect resolution handles rfc reference forms
    #[test]
    fn redirect_resolution_hnd_rfc_ref_forms() {
        let base = "https://example.com/a/b/page?old=1#old";
        let cases = [
            ("https://other.example/x", "https://other.example/x"),
            ("//other.example/x", "https://other.example/x"),
            ("/root?q=1", "https://example.com/root?q=1"),
            ("next", "https://example.com/a/b/next"),
            ("../next", "https://example.com/a/next"),
            ("?q=2", "https://example.com/a/b/page?q=2"),
            ("#new", "https://example.com/a/b/page?old=1#new"),
        ];
        for (location, expected) in cases {
            assert_eq!(resolve_redirect_url(base, location).unwrap(), expected);
        }
        for location in [
            "",
            "file:///etc/passwd",
            "https://user@example.com/",
            "https://example.com/a b",
            "https://example.com\\@evil.com/",
            "/bad\npath",
        ] {
            assert!(resolve_redirect_url(base, location).is_err(), "{location:?}");
        }
    }

    // redirects are capped and cross origin headers are stripped
    #[test]
    fn redirects_capped_cross_origin_hdrs() {
        let headers = vec![
            ("Authorization".to_string(), "Bearer secret".to_string()),
            ("X-Api-Key".to_string(), "secret".to_string()),
            ("Accept".to_string(), "text/plain".to_string()),
            ("Accept-Language".to_string(), "en".to_string()),
        ];
        let (url, next_headers) = next_redirect(
            "https://example.com/a",
            "https://other.example/b",
            &headers,
            0,
        )
        .unwrap();
        assert_eq!(url, "https://other.example/b");
        assert_eq!(
            next_headers,
            vec![
                ("Accept".to_string(), "text/plain".to_string()),
                ("Accept-Language".to_string(), "en".to_string()),
            ]
        );

        let (_, same_origin_headers) =
            next_redirect("https://example.com/a", "/b", &headers, 0).unwrap();
        assert_eq!(same_origin_headers, headers);
        assert!(next_redirect("https://example.com/a", "/b", &headers, MAX_REDIRECTS).is_err());
    }
}
