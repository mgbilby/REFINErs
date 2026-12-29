use crate::transport::{read_body, EgressPolicy};
use refiners_core::is_allowed_url;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

pub const MAX_AI_MESSAGES: usize = 32;
pub const MAX_AI_INPUT_BYTES: usize = 64 * 1024;
pub const MAX_AI_OUTPUT_BYTES: usize = 1024 * 1024;

const SYSTEM_PROMPT: &str = "You are a data-cleaning assistant. Suggest deterministic REFINErs operations when possible. Do not request credentials, API keys, personal-data mappings, or whole-project exports. Do not claim to have executed an operation.";
const REMOTE_CAUTION: &str = "The remote provider may retain or review prompt data. No project grid, credential, API key, or pseudonym mapping is included by REFINErs.";

#[derive(Clone, Default)]
pub struct AiConfig {
    local: Option<AiEndpoint>,
    remote: Option<AiEndpoint>,
    remote_risk_accepted: bool,
}

#[derive(Clone)]
struct AiEndpoint {
    url: String,
    api_key: Option<Arc<str>>,
}

impl AiConfig {
    pub fn enable_local(&mut self, endpoint: &str) -> Result<(), AiError> {
        let url = parse_endpoint(endpoint)?;
        if !is_loopback(&url) {
            return Err(AiError::new(
                "local AI requires a loopback llama.cpp endpoint",
            ));
        }
        self.local = Some(AiEndpoint {
            url: endpoint.to_string(),
            api_key: None,
        });
        Ok(())
    }

    pub fn enable_remote(
        &mut self,
        endpoint: &str,
        egress: &EgressPolicy,
        risk_accepted: bool,
    ) -> Result<(), AiError> {
        if !risk_accepted {
            return Err(AiError::new(
                "remote AI requires explicit --accept-remote-ai-risk acknowledgement",
            ));
        }
        let url = parse_endpoint(endpoint)?;
        if url.scheme() != "https" {
            return Err(AiError::new("remote AI requires HTTPS"));
        }
        if is_loopback(&url) {
            return Err(AiError::new(
                "loopback AI endpoints must be configured as local AI",
            ));
        }
        if !egress.allows_url(&url) {
            return Err(AiError::new(
                "remote AI host is not in the exact-host egress allowlist",
            ));
        }
        self.remote = Some(AiEndpoint {
            url: endpoint.to_string(),
            api_key: None,
        });
        self.remote_risk_accepted = true;
        Ok(())
    }

    pub fn set_local_api_key(&mut self, api_key: Option<String>) {
        if let Some(endpoint) = &mut self.local {
            endpoint.api_key = api_key.map(Arc::from);
        }
    }

    pub fn set_remote_api_key(&mut self, api_key: Option<String>) {
        if let Some(endpoint) = &mut self.remote {
            endpoint.api_key = api_key.map(Arc::from);
        }
    }

    pub fn status(&self) -> Value {
        json!({
            "enabled": self.local.is_some() || self.remote.is_some(),
            "local": self.local.is_some(),
            "remote": self.remote.is_some(),
            "preferred": "local",
            "remote_risk_accepted": self.remote_risk_accepted,
        })
    }

    fn select(&self, provider: Option<Provider>) -> Result<(AiEndpoint, Provider), AiError> {
        match provider {
            Some(Provider::Local) => self
                .local
                .clone()
                .map(|endpoint| (endpoint, Provider::Local))
                .ok_or_else(|| AiError::new("local AI is not enabled")),
            Some(Provider::Remote) => self
                .remote
                .clone()
                .map(|endpoint| (endpoint, Provider::Remote))
                .ok_or_else(|| AiError::new("remote AI is not enabled")),
            None => {
                if let Some(endpoint) = &self.local {
                    Ok((endpoint.clone(), Provider::Local))
                } else if let Some(endpoint) = &self.remote {
                    Ok((endpoint.clone(), Provider::Remote))
                } else {
                    Err(AiError::new(
                        "AI is off; opt in with --local-ai or the cautioned remote AI flags",
                    ))
                }
            }
        }
    }
}

impl fmt::Debug for AiConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AiConfig")
            .field("local", &self.local.is_some())
            .field("remote", &self.remote.is_some())
            .field("remote_risk_accepted", &self.remote_risk_accepted)
            .field("api_keys", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Local,
    Remote,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    pub provider: Option<Provider>,
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiError {
    message: String,
}

impl AiError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for AiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AiError {}

pub async fn chat_completion(
    config: &AiConfig,
    egress: &EgressPolicy,
    input: ChatRequest,
) -> Result<Value, AiError> {
    let (endpoint, provider) = config.select(input.provider)?;
    validate_messages(&input.messages)?;
    let url = chat_url(&endpoint.url)?;
    let client = if provider == Provider::Local {
        egress.client_for_loopback_url(&url).await
    } else {
        egress.client_for_url(&url).await
    }
    .map_err(|error| AiError::new(error.message))?;
    let mut messages = Vec::with_capacity(input.messages.len() + 1);
    messages.push(json!({"role": "system", "content": SYSTEM_PROMPT}));
    for message in &input.messages {
        messages.push(json!({"role": message.role, "content": message.content}));
    }
    let body = json!({
        "model": input.model.unwrap_or_else(|| "refiners".to_string()),
        "messages": messages,
        "stream": false,
        "temperature": 0.2,
    });
    let mut request = client
        .post(url)
        .json(&body)
        .timeout(Duration::from_secs(120));
    if let Some(api_key) = &endpoint.api_key {
        request = request.bearer_auth(api_key.as_ref());
    }
    let response = request
        .send()
        .await
        .map_err(|error| AiError::new(format!("AI request failed: {error}")))?;
    if !response.status().is_success() {
        return Err(AiError::new(format!(
            "AI provider returned HTTP {}",
            response.status()
        )));
    }
    let body = read_body(response, MAX_AI_OUTPUT_BYTES)
        .await
        .map_err(|error| AiError::new(error.message))?;
    let value: Value = serde_json::from_str(&body)
        .map_err(|error| AiError::new(format!("AI response is not valid JSON: {error}")))?;
    let content = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| AiError::new("AI response is missing choices[0].message.content"))?;
    let provider_name = match provider {
        Provider::Local => "local",
        Provider::Remote => "remote",
    };
    Ok(json!({
        "content": content,
        "provider": provider_name,
        "caution": if provider == Provider::Remote { Some(REMOTE_CAUTION) } else { None },
    }))
}

fn parse_endpoint(endpoint: &str) -> Result<Url, AiError> {
    if !is_allowed_url(endpoint) {
        return Err(AiError::new("AI endpoint failed URL validation"));
    }
    let url = Url::parse(endpoint).map_err(|error| AiError::new(error.to_string()))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(AiError::new(
            "AI endpoint must not contain credentials, query, or fragment",
        ));
    }
    Ok(url)
}

fn is_loopback(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .map(|address| address.is_loopback())
        .unwrap_or(false)
}

fn chat_url(endpoint: &str) -> Result<Url, AiError> {
    let mut url = parse_endpoint(endpoint)?;
    let path = url.path().trim_end_matches('/').to_string();
    if !path.ends_with("/v1/chat/completions") {
        url.set_path(&format!("{path}/v1/chat/completions"));
    }
    Ok(url)
}

fn validate_messages(messages: &[ChatMessage]) -> Result<(), AiError> {
    if messages.is_empty() || messages.len() > MAX_AI_MESSAGES {
        return Err(AiError::new(format!(
            "AI chat requires 1..={MAX_AI_MESSAGES} messages"
        )));
    }
    let mut total = 0usize;
    for message in messages {
        if !matches!(message.role.as_str(), "user" | "assistant") {
            return Err(AiError::new(
                "AI messages may only have user or assistant roles",
            ));
        }
        if message.content.is_empty() {
            return Err(AiError::new("AI message content must not be empty"));
        }
        total = total.saturating_add(message.content.len());
    }
    if total > MAX_AI_INPUT_BYTES {
        return Err(AiError::new(format!(
            "AI input exceeds the {MAX_AI_INPUT_BYTES}-byte cap"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;
    use axum::{Json, Router};
    use std::sync::Mutex;

    // ai is off by default and local is preferred
    #[test]
    fn ai_is_off_by_dfl_and_local_is_preferred() {
        let mut config = AiConfig::default();
        assert_eq!(config.status()["enabled"], false);
        assert!(config.select(None).is_err());
        config.enable_local("http://127.0.0.1:8081").unwrap();
        assert!(config.enable_local("https://example.com").is_err());
        let mut egress = EgressPolicy::default();
        egress.allow_host("example.com").unwrap();
        config
            .enable_remote("https://example.com", &egress, true)
            .unwrap();
        assert_eq!(config.select(None).unwrap().1, Provider::Local);
        assert_eq!(config.status()["preferred"], "local");
    }

    // remote ai requires https allowlist and risk acceptance
    #[test]
    fn remote_ai_requires_https_allowlist_risk() {
        let mut config = AiConfig::default();
        let mut egress = EgressPolicy::default();
        assert!(config
            .enable_remote("https://example.com", &egress, true)
            .is_err());
        egress.allow_host("example.com").unwrap();
        assert!(config
            .enable_remote("https://example.com", &egress, false)
            .is_err());
        assert!(config
            .enable_remote("http://example.com", &egress, true)
            .is_err());
        assert!(config
            .enable_remote("https://example.com", &egress, true)
            .is_ok());
    }

    #[tokio::test]
    async fn local_chat_uses_only_explicit_messages() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(None));
        let captured_handler = captured.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let captured = captured_handler.clone();
                async move {
                    *captured.lock().unwrap() = Some(body);
                    Json(json!({"choices": [{"message": {"content": "cleaned"}}]}))
                }
            }),
        );
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let mut config = AiConfig::default();
        config.enable_local(&format!("http://{address}")).unwrap();
        let result = chat_completion(
            &config,
            &EgressPolicy::default(),
            ChatRequest {
                messages: vec![ChatMessage {
                    role: "user".to_string(),
                    content: "Trim this value".to_string(),
                }],
                provider: None,
                model: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(result["content"], "cleaned");
        assert_eq!(result["provider"], "local");
        let captured = captured.lock().unwrap();
        let body = captured.as_ref().unwrap();
        assert!(body.get("grid").is_none());
        assert!(body.get("mapping").is_none());
        assert_eq!(body["messages"].as_array().unwrap().len(), 2);
        drop(captured);
        handle.abort();
    }
}
