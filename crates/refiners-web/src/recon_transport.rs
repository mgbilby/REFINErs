//! HTTP transport for the W3C Reconciliation API client
//! (`refiners_core::recon_client`).
//!
//! `refiners-core` defines the [`ReconTransport`] contract (plain-text
//! GET and form-urlencoded POST) and the pure client logic
//! ([`refiners_core::fetch_manifest`], [`refiners_core::reconcile_column`]);
//! this module is the browser half: [`FetchTransport`] implements the
//! trait with `web_sys` `fetch`, awaited through
//! `wasm_bindgen_futures::JsFuture`. On non-wasm32 targets the same
//! type is a stub that reports the transport unavailable, so host
//! builds and `cargo test --workspace` stay green (the same pattern as
//! the duckdb bindings' host stubs in refiners-app).
//!
//! # Transport choice
//!
//! `web_sys::Window::fetch` is used rather than `gloo-net`: web-sys is
//! already a refiners-web dependency (only additional crate *features*
//! are needed), while gloo-net would be a new dependency tree. The
//! well-maintained option already in the workspace wins (see
//! `CONTRIBUTING.md`).
//!
//! # CORS — read before wiring a service
//!
//! Browsers enforce CORS on cross-origin `fetch`, and they
//! **deliberately hide the details**: a blocked request rejects the
//! fetch promise with a generic `TypeError` ("Failed to fetch"), with
//! no access to the response or its headers. Consequences:
//!
//! - Only services that send `Access-Control-Allow-Origin` (and answer
//!   the preflight for the POST's content type) are reachable from
//!   this wasm UI. The W3C Reconciliation Service API spec (§3.3)
//!   mandates CORS for v0.2 services, but many older v0.1 services do
//!   not implement it.
//! - The default service, [`DEFAULT_RECON_SERVICE_URL`] (Wikidata,
//!   the service OpenRefine bundles), is intended for tool
//!   integration; its CORS behavior could not be verified without a
//!   live browser, so the UI appends a CORS hint to every transport
//!   error and the panel documents the limitation. Confirm with a real
//!   browser run before demoing.
//! - Same-origin services (e.g. a devserver proxy) are not CORS-bound.
//!
//! Fetch rejections and non-2xx statuses both map to
//! [`ReconError::Transport`], per the trait's contract.

use refiners_core::{BoxFuture, ReconError, ReconTransport};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;

/// The default reconciliation service offered in the UI: Wikidata's
/// endpoint (the service OpenRefine bundles as its default). Not
/// target-gated so host code (URL validation, tests) can reference it.
pub const DEFAULT_RECON_SERVICE_URL: &str = "https://wikidata.reconci.link/en/api";

/// The browser `fetch` transport (wasm32 only; a stub elsewhere).
///
/// Holds the `web_sys::Window` the requests are issued from. Construct
/// with [`FetchTransport::new`]; pass `&transport` to
/// [`refiners_core::fetch_manifest`] / [`refiners_core::reconcile_column`]
/// (the `&FetchTransport` to `&dyn ReconTransport` coercion happens at
/// the call site).
#[cfg(target_arch = "wasm32")]
pub struct FetchTransport {
    window: web_sys::Window,
}

#[cfg(target_arch = "wasm32")]
impl FetchTransport {
    /// Builds the transport from the browser window. Fails when there
    /// is no window (non-browser wasm hosts).
    pub fn new() -> Result<Self, ReconError> {
        let window = web_sys::window()
            .ok_or_else(|| ReconError::Transport("no browser window available".to_string()))?;
        Ok(Self { window })
    }

    /// Issues one fetch and resolves to the Response, mapping promise
    /// rejections (network errors, CORS blocks) to
    /// [`ReconError::Transport`].
    async fn fetch_response(
        &self,
        request: &web_sys::Request,
    ) -> Result<web_sys::Response, ReconError> {
        let promise = self.window.fetch_with_request(request);
        let value = JsFuture::from(promise).await.map_err(|e| {
            transport_error(
                "fetch failed (network error, or the browser blocked the cross-origin request — CORS)",
                e,
            )
        })?;
        value
            .dyn_into::<web_sys::Response>()
            .map_err(|_| ReconError::Transport("fetch did not resolve to a Response".to_string()))
    }

    async fn request_text(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> Result<String, ReconError> {
        refiners_core::validate_session_headers(headers)
            .map_err(|e| ReconError::InvalidField(format!("headers: {e}")))?;
        let headers_js =
            web_sys::Headers::new().map_err(|e| transport_error("building headers", e))?;
        for (name, value) in headers {
            headers_js
                .set(name, value)
                .map_err(|e| transport_error("setting a request header", e))?;
        }
        let init = web_sys::RequestInit::new();
        init.set_method(method);
        init.set_redirect(web_sys::RequestRedirect::Error);
        init.set_cache(web_sys::RequestCache::NoStore);
        init.set_headers_headers(&headers_js);
        init.set_body_opt_str(body);
        let request = web_sys::Request::new_with_str_and_init(url, &init)
            .map_err(|e| transport_error("building request", e))?;
        let response = self.fetch_response(&request).await?;
        response_text(response).await
    }
}

#[cfg(target_arch = "wasm32")]
impl ReconTransport for FetchTransport {
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<String, ReconError>> {
        Box::pin(self.request_text("GET", url, &[], None))
    }

    fn post_form<'a>(
        &'a self,
        url: &'a str,
        body: &'a str,
    ) -> BoxFuture<'a, Result<String, ReconError>> {
        let headers = vec![(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        )];
        Box::pin(async move { self.request_text("POST", url, &headers, Some(body)).await })
    }

    fn request<'a>(
        &'a self,
        method: &'a str,
        url: &'a str,
        headers: &'a [(String, String)],
        body: Option<&'a str>,
    ) -> BoxFuture<'a, Result<String, ReconError>> {
        Box::pin(self.request_text(method, url, headers, body))
    }
}

/// Reads a fetch Response body as text, rejecting non-2xx statuses
/// with the HTTP status line.
#[cfg(target_arch = "wasm32")]
async fn response_text(response: web_sys::Response) -> Result<String, ReconError> {
    if !response.ok() {
        return Err(ReconError::Transport(format!(
            "HTTP {} {}",
            response.status(),
            response.status_text()
        )));
    }
    let promise = response
        .text()
        .map_err(|e| transport_error("reading response body", e))?;
    let value = JsFuture::from(promise)
        .await
        .map_err(|e| transport_error("reading response body", e))?;
    value
        .as_string()
        .ok_or_else(|| ReconError::Transport("response body is not a string".to_string()))
}

/// Maps a JS error value to [`ReconError::Transport`], preferring the
/// DOMException `message` property (fetch rejections carry one).
#[cfg(target_arch = "wasm32")]
fn transport_error(context: &str, err: JsValue) -> ReconError {
    ReconError::Transport(format!("{context}: {}", js_value_message(&err)))
}

/// Extracts a human-readable message from a JS error value, falling
/// back to its debug representation.
#[cfg(target_arch = "wasm32")]
fn js_value_message(err: &JsValue) -> String {
    js_sys::Reflect::get(err, &JsValue::from_str("message"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| format!("{err:?}"))
}

/// Host stub: the fetch transport exists only in the browser. Same
/// pattern as the duckdb bindings' host stubs — executing functions
/// report the module unavailable so host builds and
/// `cargo test --workspace` stay green. `ReconError` has no dedicated
/// `Unavailable` variant (and refiners-core is not this crate to edit),
/// so the stub uses [`ReconError::Transport`] with a clear message.
#[cfg(not(target_arch = "wasm32"))]
pub struct FetchTransport;

#[cfg(not(target_arch = "wasm32"))]
fn unavailable() -> ReconError {
    ReconError::Transport(
        "recon transport is unavailable on this target (browser wasm32 only)".to_string(),
    )
}

#[cfg(not(target_arch = "wasm32"))]
impl FetchTransport {
    /// Host stub: always reports the transport unavailable.
    pub fn new() -> Result<Self, ReconError> {
        Err(unavailable())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ReconTransport for FetchTransport {
    fn get<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<String, ReconError>> {
        Box::pin(std::future::ready(Err(unavailable())))
    }

    fn post_form<'a>(
        &'a self,
        _url: &'a str,
        _body: &'a str,
    ) -> BoxFuture<'a, Result<String, ReconError>> {
        Box::pin(std::future::ready(Err(unavailable())))
    }

    fn request<'a>(
        &'a self,
        _method: &'a str,
        _url: &'a str,
        _headers: &'a [(String, String)],
        _body: Option<&'a str>,
    ) -> BoxFuture<'a, Result<String, ReconError>> {
        Box::pin(std::future::ready(Err(unavailable())))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::task::{Context, Poll, Waker};

    /// Drives a future to completion; panics if it ever pends (the
    /// stub futures are always immediately ready).
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("future pended; stub futures are always ready"),
        }
    }

    #[test]
    fn host_stub_reports_unavailable() {
        assert!(FetchTransport::new().is_err());
        let transport = FetchTransport;
        let err = block_on(transport.get("https://example.com/api")).unwrap_err();
        assert!(matches!(err, ReconError::Transport(_)));
        assert!(err.to_string().contains("unavailable"), "unexpected: {err}");
        let err =
            block_on(transport.post_form("https://example.com/api", "queries=%7B%7D")).unwrap_err();
        assert!(err.to_string().contains("unavailable"), "unexpected: {err}");
    }

    // default service url is the wikidata endpoint
    #[test]
    fn dfl_svc_url_is_the_wikidata_ep() {
        assert_eq!(
            DEFAULT_RECON_SERVICE_URL,
            "https://wikidata.reconci.link/en/api"
        );
        assert!(DEFAULT_RECON_SERVICE_URL.starts_with("https://"));
    }
}
