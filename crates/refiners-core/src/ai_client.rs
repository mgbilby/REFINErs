use serde_json::{json, Value};
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use url::Url;

pub const MAX_AI_MESSAGES: usize = 32;
pub const MAX_AI_INPUT_BYTES: usize = 64 * 1024;
pub const MAX_AI_OUTPUT_BYTES: usize = 1024 * 1024;
pub const MAX_AI_MODEL_BYTES: usize = 256;
pub const MAX_AI_API_KEY_BYTES: usize = 4096;

pub const AI_SYSTEM_PROMPT: &str = "You are a data-cleaning assistant. Suggest deterministic REFINErs operations when possible. Do not request credentials, API keys, personal-data mappings, or whole-project exports. Do not claim to have executed an operation.";
pub const AI_REMOTE_CAUTION: &str = "The remote provider may retain or review prompt data. No project grid, credential, API key, or pseudonym mapping is included by REFINErs.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AiProvider {
    #[default]
    Local,
    Remote,
}

impl AiProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input {
            "local" => Some(Self::Local),
            "remote" => Some(Self::Remote),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiChatMessage {
    pub role: String,
    pub content: String,
}

impl AiChatMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
        }
    }
}

#[derive(Clone, Default)]
pub struct AiSettings {
    pub enabled: bool,
    pub provider: AiProvider,
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<String>,
    pub allow_host: String,
    pub remote_risk_accepted: bool,
}

impl fmt::Debug for AiSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AiSettings")
            .field("enabled", &self.enabled)
            .field("provider", &self.provider)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "[redacted]"))
            .field("allow_host", &self.allow_host)
            .field("remote_risk_accepted", &self.remote_risk_accepted)
            .finish()
    }
}

#[derive(Clone)]
pub struct ValidatedAiSettings {
    provider: AiProvider,
    chat_url: String,
    model: String,
    api_key: Option<Arc<str>>,
}

impl ValidatedAiSettings {
    pub fn provider(&self) -> AiProvider {
        self.provider
    }

    pub fn chat_url(&self) -> &str {
        &self.chat_url
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    pub fn build_chat_body(&self, messages: &[AiChatMessage]) -> Result<String, AiClientError> {
        validate_messages(messages)?;
        let mut body_messages = Vec::with_capacity(messages.len() + 1);
        body_messages.push(json!({"role": "system", "content": AI_SYSTEM_PROMPT}));
        for message in messages {
            body_messages.push(json!({
                "role": message.role,
                "content": message.content,
            }));
        }
        Ok(json!({
            "model": self.model,
            "messages": body_messages,
            "stream": false,
            "temperature": 0.2,
        })
        .to_string())
    }
}

impl fmt::Debug for ValidatedAiSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ValidatedAiSettings")
            .field("provider", &self.provider)
            .field("chat_url", &self.chat_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiChatReply {
    pub content: String,
    pub provider: AiProvider,
    pub caution: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiClientError {
    pub message: String,
}

impl AiClientError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for AiClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AiClientError {}

impl AiSettings {
    pub fn validate(&self) -> Result<ValidatedAiSettings, AiClientError> {
        if !self.enabled {
            return Err(AiClientError::new(
                "AI is off; explicitly enable a local or cautioned remote provider",
            ));
        }
        if self.model.trim().is_empty() || self.model.len() > MAX_AI_MODEL_BYTES {
            return Err(AiClientError::new(format!(
                "AI model must contain 1..={MAX_AI_MODEL_BYTES} bytes"
            )));
        }
        if self.model.chars().any(|character| character.is_control()) {
            return Err(AiClientError::new("AI model contains a control character"));
        }
        let api_key = match self.api_key.as_deref() {
            None | Some("") => None,
            Some(key) => {
                if key.len() > MAX_AI_API_KEY_BYTES {
                    return Err(AiClientError::new(format!(
                        "AI API key exceeds the {MAX_AI_API_KEY_BYTES}-byte cap"
                    )));
                }
                if key.chars().any(|character| character.is_control()) {
                    return Err(AiClientError::new("AI API key contains a control character"));
                }
                Some(Arc::from(key))
            }
        };
        let endpoint = parse_endpoint(&self.endpoint)?;
        match self.provider {
            AiProvider::Local => {
                if !is_loopback(&endpoint) {
                    return Err(AiClientError::new(
                        "local AI requires a loopback llama.cpp endpoint",
                    ));
                }
            }
            AiProvider::Remote => {
                if !self.remote_risk_accepted {
                    return Err(AiClientError::new(
                        "remote AI requires explicit risk acknowledgement",
                    ));
                }
                if endpoint.scheme() != "https" {
                    return Err(AiClientError::new("remote AI requires HTTPS"));
                }
                if is_loopback(&endpoint) {
                    return Err(AiClientError::new(
                        "loopback AI endpoints must be configured as local AI",
                    ));
                }
                let allow_host = self.allow_host.trim();
                if allow_host.is_empty()
                    || allow_host.chars().any(|character| {
                        character.is_whitespace() || matches!(character, '/' | '\\' | '@' | ':')
                    })
                    || !endpoint
                        .host_str()
                        .is_some_and(|host| host.eq_ignore_ascii_case(allow_host))
                {
                    return Err(AiClientError::new(
                        "remote AI host is not in the exact-host allowlist",
                    ));
                }
            }
        }
        Ok(ValidatedAiSettings {
            provider: self.provider,
            chat_url: chat_url(endpoint).to_string(),
            model: self.model.trim().to_string(),
            api_key,
        })
    }
}

pub fn parse_chat_response(
    body: &str,
    provider: AiProvider,
) -> Result<AiChatReply, AiClientError> {
    if body.len() > MAX_AI_OUTPUT_BYTES {
        return Err(AiClientError::new(format!(
            "AI response exceeds the {MAX_AI_OUTPUT_BYTES}-byte cap"
        )));
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|error| AiClientError::new(format!("AI response is not valid JSON: {error}")))?;
    let content = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            AiClientError::new("AI response is missing choices[0].message.content")
        })?;
    Ok(AiChatReply {
        content: content.to_string(),
        provider,
        caution: (provider == AiProvider::Remote).then_some(AI_REMOTE_CAUTION),
    })
}

fn parse_endpoint(endpoint: &str) -> Result<Url, AiClientError> {
    if !crate::fetch_url::is_allowed_url(endpoint) {
        return Err(AiClientError::new("AI endpoint failed URL validation"));
    }
    let url = Url::parse(endpoint).map_err(|error| AiClientError::new(error.to_string()))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(AiClientError::new(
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

fn chat_url(endpoint: Url) -> Url {
    let mut url = endpoint;
    let path = url.path().trim_end_matches('/').to_string();
    if !path.ends_with("/v1/chat/completions") {
        url.set_path(&format!("{path}/v1/chat/completions"));
    }
    url
}

fn validate_messages(messages: &[AiChatMessage]) -> Result<(), AiClientError> {
    if messages.is_empty() || messages.len() > MAX_AI_MESSAGES {
        return Err(AiClientError::new(format!(
            "AI chat requires 1..={MAX_AI_MESSAGES} messages"
        )));
    }
    let mut total = 0usize;
    for message in messages {
        if !matches!(message.role.as_str(), "user" | "assistant") {
            return Err(AiClientError::new(
                "AI messages may only have user or assistant roles",
            ));
        }
        if message.content.is_empty() {
            return Err(AiClientError::new("AI message content must not be empty"));
        }
        total = total.saturating_add(message.content.len());
    }
    if total > MAX_AI_INPUT_BYTES {
        return Err(AiClientError::new(format!(
            "AI input exceeds the {MAX_AI_INPUT_BYTES}-byte cap"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_settings() -> AiSettings {
        AiSettings {
            enabled: true,
            provider: AiProvider::Local,
            endpoint: "http://127.0.0.1:8080".to_string(),
            model: "refiners".to_string(),
            ..AiSettings::default()
        }
    }

    // ai is off by default and local is preferred
    #[test]
    fn ai_is_off_by_dfl_and_local_is_preferred() {
        assert!(AiSettings::default().validate().is_err());
        let settings = local_settings().validate().unwrap();
        assert_eq!(settings.provider(), AiProvider::Local);
        assert_eq!(
            settings.chat_url(),
            "http://127.0.0.1:8080/v1/chat/completions"
        );
        let mut remote = local_settings();
        remote.endpoint = "https://example.com".to_string();
        assert!(remote.validate().is_err());
    }

    // remote requires https exact host and risk acceptance
    #[test]
    fn remote_requires_https_exact_host_risk() {
        let mut settings = AiSettings {
            enabled: true,
            provider: AiProvider::Remote,
            endpoint: "https://example.com/api".to_string(),
            model: "refiners".to_string(),
            allow_host: "example.com".to_string(),
            remote_risk_accepted: false,
            ..AiSettings::default()
        };
        assert!(settings.validate().is_err());
        settings.remote_risk_accepted = true;
        assert_eq!(
            settings.validate().unwrap().chat_url(),
            "https://example.com/api/v1/chat/completions"
        );
        settings.allow_host = "other.example".to_string();
        assert!(settings.validate().is_err());
        settings.allow_host = "example.com".to_string();
        settings.endpoint = "http://example.com".to_string();
        assert!(settings.validate().is_err());
        settings.endpoint = "https://127.0.0.1".to_string();
        settings.allow_host = "127.0.0.1".to_string();
        assert!(settings.validate().is_err());
    }

    // request contains only explicit messages and redacts keys
    #[test]
    fn req_contains_explicit_msgs_redacts_keys() {
        let mut settings = local_settings();
        settings.api_key = Some("secret-token".to_string());
        let validated = settings.validate().unwrap();
        let body = validated
            .build_chat_body(&[AiChatMessage::user("Clean this value")])
            .unwrap();
        assert!(body.contains("Clean this value"));
        assert!(body.contains(AI_SYSTEM_PROMPT));
        assert!(!body.contains("secret-token"));
        assert!(!format!("{validated:?}").contains("secret-token"));
        assert!(!format!("{settings:?}").contains("secret-token"));
        assert_eq!(validated.api_key(), Some("secret-token"));
    }

    #[test]
    fn message_and_response_bounds_are_enforced() {
        let validated = local_settings().validate().unwrap();
        assert!(validated.build_chat_body(&[]).is_err());
        assert!(validated
            .build_chat_body(&[AiChatMessage {
                role: "system".to_string(),
                content: "not allowed".to_string(),
            }])
            .is_err());
        assert!(validated
            .build_chat_body(&[AiChatMessage::user("x".repeat(MAX_AI_INPUT_BYTES + 1))])
            .is_err());
        assert!(parse_chat_response("not json", AiProvider::Local).is_err());
        assert!(parse_chat_response("{}", AiProvider::Local).is_err());
        assert!(parse_chat_response(
            &"x".repeat(MAX_AI_OUTPUT_BYTES + 1),
            AiProvider::Local
        )
        .is_err());
        let reply = parse_chat_response(
            &json!({"choices": [{"message": {"content": "Use trim"}}]}).to_string(),
            AiProvider::Remote,
        )
        .unwrap();
        assert_eq!(reply.content, "Use trim");
        assert_eq!(reply.caution, Some(AI_REMOTE_CAUTION));
    }
}
