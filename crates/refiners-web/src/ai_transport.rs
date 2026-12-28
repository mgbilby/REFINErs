use refiners_core::ai_client::{AiChatMessage, AiChatReply, AiClientError, ValidatedAiSettings};

#[cfg(target_arch = "wasm32")]
use refiners_core::ai_client::parse_chat_response;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;

#[cfg(target_arch = "wasm32")]
pub async fn chat(
    settings: &ValidatedAiSettings,
    messages: &[AiChatMessage],
) -> Result<AiChatReply, AiClientError> {
    let body = settings.build_chat_body(messages)?;
    let window = web_sys::window()
        .ok_or_else(|| AiClientError::new("no browser window is available for AI chat"))?;
    let headers =
        web_sys::Headers::new().map_err(|error| transport_error("building AI headers", error))?;
    headers
        .set("Content-Type", "application/json")
        .and_then(|_| headers.set("Accept", "application/json"))
        .map_err(|error| transport_error("setting AI headers", error))?;
    if let Some(api_key) = settings.api_key() {
        headers
            .set("Authorization", &format!("Bearer {api_key}"))
            .map_err(|error| transport_error("setting AI authorization", error))?;
    }
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_redirect(web_sys::RequestRedirect::Error);
    init.set_cache(web_sys::RequestCache::NoStore);
    init.set_credentials(web_sys::RequestCredentials::Omit);
    init.set_referrer_policy(web_sys::ReferrerPolicy::NoReferrer);
    init.set_headers_headers(&headers);
    init.set_body_opt_str(Some(&body));
    let request = web_sys::Request::new_with_str_and_init(settings.chat_url(), &init)
        .map_err(|error| transport_error("building AI request", error))?;
    let fetch = window.fetch_with_request(&request);
    let timeout = reject_after_timeout();
    let promises = js_sys::Array::new();
    promises.push(fetch.as_ref());
    promises.push(timeout.as_ref());
    let value = JsFuture::from(js_sys::Promise::race(promises.as_ref()))
        .await
        .map_err(|error| {
            transport_error(
                "AI request failed, timed out, or was blocked by CORS",
                error,
            )
        })?;
    let response = value
        .dyn_into::<web_sys::Response>()
        .map_err(|_| AiClientError::new("AI request did not resolve to an HTTP response"))?;
    if !response.ok() {
        return Err(AiClientError::new(format!(
            "AI provider returned HTTP {} {}",
            response.status(),
            response.status_text()
        )));
    }
    let text = response
        .text()
        .map_err(|error| transport_error("reading AI response", error))?;
    let value = JsFuture::from(text)
        .await
        .map_err(|error| transport_error("reading AI response", error))?;
    let body = value
        .as_string()
        .ok_or_else(|| AiClientError::new("AI response body is not text"))?;
    parse_chat_response(&body, settings.provider())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn chat(
    _settings: &ValidatedAiSettings,
    _messages: &[AiChatMessage],
) -> Result<AiChatReply, AiClientError> {
    Err(AiClientError::new(
        "browser AI transport is unavailable on this target",
    ))
}

#[cfg(target_arch = "wasm32")]
fn reject_after_timeout() -> js_sys::Promise {
    js_sys::Promise::new(&mut |_resolve, reject| {
        let Some(window) = web_sys::window() else {
            let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str("no browser window"));
            return;
        };
        let reject = reject.clone();
        let callback = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = reject.call1(
                &JsValue::UNDEFINED,
                &JsValue::from_str("AI request timed out after 120 seconds"),
            );
        });
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.unchecked_ref::<js_sys::Function>(),
            120_000,
        );
    })
}

#[cfg(target_arch = "wasm32")]
fn transport_error(context: &str, error: JsValue) -> AiClientError {
    let message = js_sys::Reflect::get(&error, &JsValue::from_str("message"))
        .ok()
        .and_then(|value| value.as_string())
        .unwrap_or_else(|| format!("{error:?}"));
    AiClientError::new(format!("{context}: {message}"))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use refiners_core::ai_client::{AiProvider, AiSettings};
    use std::task::{Context, Poll, Waker};

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("host stub pended"),
        }
    }

    #[test]
    fn host_transport_reports_unavailable() {
        let settings = AiSettings {
            enabled: true,
            provider: AiProvider::Local,
            endpoint: "http://127.0.0.1:8080".to_string(),
            model: "refiners".to_string(),
            ..AiSettings::default()
        }
        .validate()
        .unwrap();
        let error = block_on(chat(&settings, &[AiChatMessage::user("hello")])).unwrap_err();
        assert!(error.message.contains("unavailable"));
    }
}
