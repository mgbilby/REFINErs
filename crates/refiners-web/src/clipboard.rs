//! Clipboard write access (wasm32) with a host stub.
//!
//! Used by the Export panel's "Copy to clipboard" button for text
//! formats. `navigator.clipboard.writeText` requires a secure context
//! (HTTPS or localhost) and a user gesture; both hold for the app served
//! from devserver/trunk on 127.0.0.1 and for real deployments over
//! HTTPS. When the API is unavailable (insecure context, permission
//! denied) the error message says so instead of panicking — the
//! `clipboard` getter is checked via `Reflect` before use because
//! web-sys types it as non-optional while browsers expose `undefined`
//! in insecure contexts.
//!
//! Browser support: the async Clipboard API ships in all current
//! browsers; Safari additionally requires the write to happen directly
//! in a user-gesture handler, which the Export panel's button onclick
//! satisfies.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};

/// Writes `text` to the system clipboard.
///
/// wasm32 only in behavior; host targets get a stub reporting
/// unavailable (same pattern as the other wasm-only modules).
#[cfg(target_arch = "wasm32")]
pub async fn write_text(text: &str) -> Result<(), String> {
    let window = web_sys::window().ok_or_else(|| "no browser window".to_string())?;
    let navigator = window.navigator();
    // The getter is typed non-optional in web-sys but yields undefined
    // in insecure contexts — check via Reflect before touching it so an
    // unavailable API is a clean error, not a JS TypeError trap.
    let value = js_sys::Reflect::get(&navigator, &JsValue::from_str("clipboard"))
        .map_err(|_| "cannot read navigator.clipboard".to_string())?;
    if value.is_undefined() || value.is_null() {
        return Err(
            "clipboard API unavailable — it requires a secure context (HTTPS or localhost)"
                .to_string(),
        );
    }
    let clipboard: web_sys::Clipboard = value.unchecked_into();
    // `write_text` is not catch-style in web-sys: it returns the promise
    // directly and rejections surface through the await.
    wasm_bindgen_futures::JsFuture::from(clipboard.write_text(text))
        .await
        .map_err(|e| {
            let name = js_sys::Reflect::get(&e, &JsValue::from_str("name"))
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            let message = js_sys::Reflect::get(&e, &JsValue::from_str("message"))
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            if name.is_empty() && message.is_empty() {
                format!("clipboard write failed: {e:?}")
            } else {
                format!("clipboard write failed: {name}: {message}")
            }
        })?;
    Ok(())
}

/// Host stub: the clipboard exists only in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub async fn write_text(_text: &str) -> Result<(), String> {
    Err("clipboard is unavailable on this target (browser wasm32 only)".to_string())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn host_stub_reports_unavailable() {
        // Same noop-waker block_on pattern as the other modules' stub
        // tests (the stub future is always ready).
        use std::task::{Context, Poll, Waker};

        fn block_on<F: std::future::Future>(future: F) -> F::Output {
            let mut cx = Context::from_waker(Waker::noop());
            let mut future = std::pin::pin!(future);
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => output,
                Poll::Pending => panic!("stub futures are always ready"),
            }
        }

        let err = block_on(write_text("hello")).unwrap_err();
        assert!(err.contains("unavailable"), "unexpected: {err}");
    }
}