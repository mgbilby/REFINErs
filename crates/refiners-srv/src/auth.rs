use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::collections::BTreeSet;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub struct AuthState {
    token: Arc<str>,
    expected_hosts: Arc<BTreeSet<String>>,
}

impl AuthState {
    pub fn new(address: SocketAddr) -> Result<Self, AuthError> {
        if !address.ip().is_loopback() {
            return Err(AuthError::NonLoopback(address));
        }
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| AuthError::Randomness(error.to_string()))?;
        let mut token = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            use fmt::Write as _;
            write!(&mut token, "{byte:02x}").expect("writing to a string cannot fail");
        }
        let expected_hosts = [
            format!("127.0.0.1:{}", address.port()),
            format!("localhost:{}", address.port()),
            format!("[::1]:{}", address.port()),
        ]
        .into_iter()
        .collect();
        Ok(Self {
            token: Arc::from(token),
            expected_hosts: Arc::new(expected_hosts),
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    fn valid_host(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            .map(|host| self.expected_hosts.contains(&host.to_ascii_lowercase()))
            .unwrap_or(false)
    }

    fn valid_origin(&self, headers: &HeaderMap) -> bool {
        let Some(origin) = headers.get(header::ORIGIN) else {
            return true;
        };
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        let Some(host) = headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
        else {
            return false;
        };
        origin == format!("http://{host}")
    }

    fn valid_fetch_site(&self, headers: &HeaderMap) -> bool {
        headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
            .map(|value| matches!(value, "same-origin" | "none"))
            .unwrap_or(true)
    }

    fn valid_token(&self, headers: &HeaderMap) -> bool {
        let mut presented = Vec::new();
        if let Some(value) = headers.get(header::AUTHORIZATION) {
            let Ok(value) = value.to_str() else {
                return false;
            };
            let Some(token) = value.strip_prefix("Bearer ") else {
                return false;
            };
            presented.push(token);
        }
        if let Some(value) = headers.get("x-refine-token") {
            let Ok(value) = value.to_str() else {
                return false;
            };
            presented.push(value);
        }
        !presented.is_empty()
            && presented
                .into_iter()
                .all(|token| constant_time_eq(token.as_bytes(), self.token.as_bytes()))
    }
}

#[derive(Debug)]
pub enum AuthError {
    NonLoopback(SocketAddr),
    Randomness(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonLoopback(address) => {
                write!(formatter, "refusing non-loopback bind address {address}")
            }
            Self::Randomness(message) => {
                write!(formatter, "cannot generate session token: {message}")
            }
        }
    }
}

impl std::error::Error for AuthError {}

pub async fn authenticate(State(auth): State<AuthState>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    if !auth.valid_host(headers) || !auth.valid_origin(headers) || !auth.valid_fetch_site(headers) {
        return rejection(StatusCode::FORBIDDEN);
    }
    if !auth.valid_token(headers) {
        return rejection(StatusCode::UNAUTHORIZED);
    }
    let mut response = next.run(request).await;
    secure_headers(response.headers_mut());
    response
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && bool::from(left.ct_eq(right))
}

fn rejection(status: StatusCode) -> Response {
    let mut response = status.into_response();
    secure_headers(response.headers_mut());
    response
}

fn secure_headers(headers: &mut HeaderMap) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    fn auth() -> AuthState {
        AuthState::new("127.0.0.1:3333".parse().unwrap()).unwrap()
    }

    async fn request(
        auth: AuthState,
        host: &str,
        token: Option<&str>,
        origin: Option<&str>,
    ) -> StatusCode {
        let app = Router::new()
            .route("/api/health", get(|| async { StatusCode::OK }))
            .layer(axum::middleware::from_fn_with_state(
                auth.clone(),
                authenticate,
            ));
        let mut builder = Request::builder()
            .uri("/api/health")
            .header(header::HOST, host);
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        app.oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    // tokens are random and non loopback binds are rejected
    #[test]
    fn tokens_random_non_loopback_binds_rej() {
        let first = auth();
        let second = auth();
        assert_eq!(first.token().len(), 64);
        assert_ne!(first.token(), second.token());
        assert!(AuthState::new("0.0.0.0:3333".parse().unwrap()).is_err());
        assert!(AuthState::new("192.0.2.1:3333".parse().unwrap()).is_err());
    }

    // authentication checks token host and origin
    #[tokio::test]
    async fn authentication_checks_token_host_origin() {
        let auth = auth();
        assert_eq!(
            request(auth.clone(), "127.0.0.1:3333", None, None).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request(auth.clone(), "127.0.0.1:3333", Some("wrong"), None).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request(auth.clone(), "evil.invalid:3333", Some(auth.token()), None).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            request(
                auth.clone(),
                "127.0.0.1:3333",
                Some(auth.token()),
                Some("https://evil.invalid")
            )
            .await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            request(
                auth.clone(),
                "127.0.0.1:3333",
                Some(auth.token()),
                Some("http://127.0.0.1:3333")
            )
            .await,
            StatusCode::OK
        );
    }
}
