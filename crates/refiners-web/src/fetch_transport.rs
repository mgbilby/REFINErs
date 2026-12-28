//! HTTP transport for fetch-URL column addition (`refiners_core::fetch_url`,
//! #2257).
//!
//! `refiners-core` defines the [`UrlFetcher`] contract and the pure
//! orchestration ([`refiners_core::plan_url_fetches`],
//! [`refiners_core::fetch_url_values`]); this module is the browser half:
//! [`UrlFetchTransport`] implements the trait with `web_sys` `fetch`,
//! awaited through `wasm_bindgen_futures::JsFuture` — the same pattern
//! as `recon_transport.rs`. On non-wasm32 targets the same type is a
//! stub that reports the transport unavailable, so host builds and
//! `cargo test --workspace` stay green.
//!
//! # CORS — read before wiring a run
//!
//! Browsers enforce CORS on cross-origin `fetch` and deliberately hide
//! the details: a blocked request rejects with a generic `TypeError`.
//! Only CORS-enabled origins are reachable from this wasm app; the
//! status line surfaces the failure count either way (per-row failures
//! never abort the run silently — see `refiners_core::FetchReport`).
//!
//! # Timeout without AbortController
//!
//! The per-request `timeout` is honored with `Promise.race` against a
//! `setTimeout` rejection. Documented deviation: the underlying request
//! is **not aborted** (the `AbortController` web-sys feature is not
//! enabled in this crate, and adding features is a main-session call) —
//! the caller-visible timeout is honored, but a slow request may still
//! complete in the background. Core re-checks the response size after
//! the transport returns; this transport additionally caps the body at
//! [`refiners_core::DEFAULT_MAX_RESPONSE_BYTES`] before handing it over.

use std::time::Duration;

use refiners_core::{BoxFuture, FetchError, UrlFetcher};
#[cfg(any(target_arch = "wasm32", test))]
use refiners_core::DEFAULT_MAX_RESPONSE_BYTES;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;

/// The browser `fetch` transport for fetch-URL runs (wasm32 only; a
/// stub elsewhere). Construct with [`UrlFetchTransport::new`]; pass
/// `&transport` to [`refiners_core::fetch_url_values`].
#[cfg(target_arch = "wasm32")]
#[derive(Debug)]
pub struct UrlFetchTransport {
    window: web_sys::Window,
}

#[cfg(target_arch = "wasm32")]
impl UrlFetchTransport {
    /// Builds the transport from the browser window. Fails when there
    /// is no window (non-browser wasm hosts).
    pub fn new() -> Result<Self, FetchError> {
        let window = web_sys::window()
            .ok_or_else(|| FetchError::new("no browser window available"))?;
        Ok(Self { window })
    }
}

#[cfg(target_arch = "wasm32")]
impl UrlFetcher for UrlFetchTransport {
    fn get_text<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
        timeout: Duration,
    ) -> BoxFuture<'a, Result<String, FetchError>> {
        Box::pin(async move {
            let headers_js =
                web_sys::Headers::new().map_err(|e| fetch_error("building headers", e))?;
            for (name, value) in headers {
                headers_js
                    .set(name, value)
                    .map_err(|e| fetch_error("setting a request header", e))?;
            }
            let init = web_sys::RequestInit::new();
            init.set_method("GET");
            init.set_redirect(web_sys::RequestRedirect::Error);
            init.set_cache(web_sys::RequestCache::NoStore);
            init.set_headers_headers(&headers_js);
            let request = web_sys::Request::new_with_str_and_init(url, &init)
                .map_err(|e| fetch_error("building request", e))?;
            // Timeout: race the fetch against a setTimeout rejection.
            // The fetch itself is not aborted (see the module docs).
            let fetch_promise = self.window.fetch_with_request(&request);
            let timeout_promise = reject_after(timeout);
            let raced = js_sys::Array::new();
            raced.push(fetch_promise.as_ref());
            raced.push(timeout_promise.as_ref());
            let value = JsFuture::from(js_sys::Promise::race(raced.as_ref()))
                .await
                .map_err(|e| {
                    fetch_error(
                        "fetch failed or timed out (network error, CORS block, or the timeout elapsed)",
                        e,
                    )
                })?;
            let response = value
                .dyn_into::<web_sys::Response>()
                .map_err(|_| FetchError::new("fetch did not resolve to a Response"))?;
            if !response.ok() {
                return Err(FetchError::new(format!(
                    "HTTP {} {}",
                    response.status(),
                    response.status_text()
                )));
            }
            let promise = response
                .text()
                .map_err(|e| fetch_error("reading response body", e))?;
            let value = JsFuture::from(promise)
                .await
                .map_err(|e| fetch_error("reading response body", e))?;
            let body = value
                .as_string()
                .ok_or_else(|| FetchError::new("response body is not a string"))?;
            check_body_cap(body.len())?;
            Ok(body)
        })
    }

    fn sleep<'a>(&'a self, dur: Duration) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let _ = JsFuture::from(resolve_after(dur)).await;
        })
    }
}

/// A promise that resolves after `dur` (setTimeout) — the rate-limit
/// sleep. The resolver function itself is the timer callback.
#[cfg(target_arch = "wasm32")]
fn resolve_after(dur: Duration) -> js_sys::Promise {
    js_sys::Promise::new(&mut |resolve, _reject| {
        match web_sys::window() {
            Some(window) => {
                let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                    &resolve,
                    duration_millis(dur),
                );
            }
            None => {
                let _ = resolve.call0(&JsValue::UNDEFINED);
            }
        }
    })
}

/// A promise that rejects after `dur` (setTimeout) — the request
/// timeout half of the `Promise.race`. The rejection callback is a
/// one-shot `Closure` so the timer can call `reject` later.
#[cfg(target_arch = "wasm32")]
fn reject_after(dur: Duration) -> js_sys::Promise {
    js_sys::Promise::new(&mut |_resolve, reject| {
        let Some(window) = web_sys::window() else {
            let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str("no browser window"));
            return;
        };
        let reject = reject.clone();
        let message = format!("timeout elapsed after {} ms", dur.as_millis());
        let callback = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&message));
        });
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.unchecked_ref::<js_sys::Function>(),
            duration_millis(dur),
        );
    })
}

/// The setTimeout delay in whole milliseconds, clamped to the API's
/// i32 range.
#[cfg(target_arch = "wasm32")]
fn duration_millis(dur: Duration) -> i32 {
    dur.as_millis().min(i32::MAX as u128) as i32
}

/// The streamed-body cap check: responses over
/// [`DEFAULT_MAX_RESPONSE_BYTES`] fail here (core re-checks against the
/// run's own cap afterwards). Host-testable.
#[cfg(any(target_arch = "wasm32", test))]
fn check_body_cap(len: usize) -> Result<(), FetchError> {
    if len > DEFAULT_MAX_RESPONSE_BYTES {
        return Err(FetchError::new(format!(
            "response of {len} bytes exceeds the {DEFAULT_MAX_RESPONSE_BYTES} byte cap"
        )));
    }
    Ok(())
}

/// Maps a JS error value to [`FetchError`], preferring the
/// DOMException `message` property (fetch rejections carry one).
#[cfg(target_arch = "wasm32")]
fn fetch_error(context: &str, err: JsValue) -> FetchError {
    let message = js_sys::Reflect::get(&err, &JsValue::from_str("message"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| format!("{err:?}"));
    FetchError::new(format!("{context}: {message}"))
}

/// Host stub: the fetch transport exists only in the browser. Same
/// pattern as `recon_transport.rs`'s stub — executing functions report
/// the module unavailable so host builds and `cargo test --workspace`
/// stay green.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct UrlFetchTransport;

#[cfg(not(target_arch = "wasm32"))]
fn unavailable() -> FetchError {
    FetchError::new("fetch-URL transport is unavailable on this target (browser wasm32 only)")
}

#[cfg(not(target_arch = "wasm32"))]
impl UrlFetchTransport {
    /// Host stub: always reports the transport unavailable.
    pub fn new() -> Result<Self, FetchError> {
        Err(unavailable())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl UrlFetcher for UrlFetchTransport {
    fn get_text<'a>(
        &'a self,
        _url: &'a str,
        _headers: &'a [(String, String)],
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<String, FetchError>> {
        Box::pin(std::future::ready(Err(unavailable())))
    }

    fn sleep<'a>(&'a self, _dur: Duration) -> BoxFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_cap_rejects_oversized_responses() {
        assert!(check_body_cap(0).is_ok());
        assert!(check_body_cap(DEFAULT_MAX_RESPONSE_BYTES).is_ok());
        let err = check_body_cap(DEFAULT_MAX_RESPONSE_BYTES + 1).unwrap_err();
        assert!(
            err.message.contains("exceeds"),
            "unexpected: {}",
            err.message
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_stub_reports_unavailable() {
        // Same noop-waker block_on pattern as projects.rs's stub test.
        use std::task::{Context, Poll, Waker};

        fn block_on<F: std::future::Future>(future: F) -> F::Output {
            let mut cx = Context::from_waker(Waker::noop());
            let mut future = std::pin::pin!(future);
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => output,
                Poll::Pending => panic!("stub futures are always ready"),
            }
        }

        assert!(UrlFetchTransport::new()
            .unwrap_err()
            .message
            .contains("unavailable"));
        let transport = UrlFetchTransport;
        let err = block_on(transport.get_text("https://example.com", &[], Duration::ZERO))
            .unwrap_err();
        assert!(err.message.contains("unavailable"));
        block_on(transport.sleep(Duration::ZERO));
    }
}
