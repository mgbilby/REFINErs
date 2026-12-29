use futures_util::StreamExt;
use refiners_core::{
    is_allowed_url, next_redirect, validate_session_headers, BoxFuture, FetchError, UrlFetcher,
    DEFAULT_MAX_RESPONSE_BYTES, MAX_REDIRECTS,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, LOCATION};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use url::Url;

#[derive(Clone, Debug, Default)]
pub struct EgressPolicy {
    allowed_hosts: Arc<BTreeSet<String>>,
    #[cfg(test)]
    allow_loopback_for_test: bool,
}

impl EgressPolicy {
    pub fn allow_host(&mut self, input: &str) -> Result<(), FetchError> {
        let has_port = if let Some(bracketed) = input.strip_prefix('[') {
            bracketed
                .find(']')
                .is_some_and(|end| bracketed[end + 1..].starts_with(':'))
        } else {
            input.contains(':')
        };
        if has_port {
            return Err(FetchError::new("allowed hosts must not include a port"));
        }
        let url = Url::parse(&format!("https://{input}"))
            .map_err(|error| FetchError::new(format!("invalid allowed host {input:?}: {error}")))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(FetchError::new(
                "allowed hosts must be exact host names without scheme, port, path, or credentials",
            ));
        }
        let host = host_key(&url).ok_or_else(|| FetchError::new("allowed host is missing"))?;
        Arc::make_mut(&mut self.allowed_hosts).insert(host);
        Ok(())
    }

    pub fn allows_url(&self, url: &Url) -> bool {
        if !is_allowed_url(url.as_str()) {
            return false;
        }
        let Some(host) = host_key(url) else {
            return false;
        };
        #[cfg(test)]
        if self.allow_loopback_for_test && is_loopback_host(&host) {
            return true;
        }
        self.allowed_hosts.contains(&host) && url.scheme() == "https"
    }

    #[cfg(test)]
    pub(crate) fn allow_loopback_for_test(&mut self) {
        self.allow_loopback_for_test = true;
    }

    /// Builds a client strictly for a server-configured loopback endpoint
    /// (such as local AI). Does not apply to general user-supplied fetch URLs.
    pub async fn client_for_loopback_url(&self, url: &Url) -> Result<reqwest::Client, FetchError> {
        if !is_allowed_url(url.as_str()) {
            return Err(FetchError::new(format!("rejected loopback URL: {url}")));
        }
        let host = host_key(url).ok_or_else(|| FetchError::new("destination host is missing"))?;
        let port = url
            .port_or_known_default()
            .ok_or_else(|| FetchError::new(format!("destination has no known port: {url}")))?;
        let target = if host == "localhost" {
            ResolvedTarget {
                host,
                address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            }
        } else if let Ok(address) = host.parse::<IpAddr>() {
            if !address.is_loopback() {
                return Err(FetchError::new(format!(
                    "configured local endpoint is not loopback: {url}"
                )));
            }
            ResolvedTarget {
                host,
                address: SocketAddr::new(address, port),
            }
        } else {
            return Err(FetchError::new(format!(
                "configured local endpoint is not loopback: {url}"
            )));
        };
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if target.host.parse::<IpAddr>().is_err() {
            builder = builder.resolve(&target.host, target.address);
        }
        builder
            .build()
            .map_err(|error| FetchError::new(format!("building HTTP client: {error}")))
    }

    pub async fn client_for_url(&self, url: &Url) -> Result<reqwest::Client, FetchError> {
        let target = self.validate_target(url).await?;
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy();
        if target.host.parse::<IpAddr>().is_err() {
            builder = builder.resolve(&target.host, target.address);
        }
        builder
            .build()
            .map_err(|error| FetchError::new(format!("building HTTP client: {error}")))
    }

    async fn validate_target(&self, url: &Url) -> Result<ResolvedTarget, FetchError> {
        if !self.allows_url(url) {
            return Err(FetchError::new(format!(
                "destination is denied by the exact-host egress policy: {url}"
            )));
        }
        let host = host_key(url).ok_or_else(|| FetchError::new("destination host is missing"))?;
        let port = url
            .port_or_known_default()
            .ok_or_else(|| FetchError::new(format!("destination has no known port: {url}")))?;
        if host == "localhost" {
            #[cfg(test)]
            if self.allow_loopback_for_test {
                return Ok(ResolvedTarget {
                    host,
                    address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
                });
            }
            return Err(FetchError::new(format!(
                "destination is denied by the exact-host egress policy: {url}"
            )));
        }
        if let Ok(address) = host.parse::<IpAddr>() {
            #[cfg(test)]
            if self.allow_loopback_for_test && address.is_loopback() {
                return Ok(ResolvedTarget {
                    host,
                    address: SocketAddr::new(address, port),
                });
            }
            if !is_public_unicast(address) {
                return Err(FetchError::new(format!(
                    "destination IP address is not public unicast: {address}"
                )));
            }
            return Ok(ResolvedTarget {
                host,
                address: SocketAddr::new(address, port),
            });
        }
        let addresses = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|error| FetchError::new(format!("resolving {host:?}: {error}")))?
            .collect::<Vec<_>>();
        if addresses.is_empty() {
            return Err(FetchError::new(format!(
                "resolving {host:?} returned no addresses"
            )));
        }
        if addresses
            .iter()
            .any(|address| !is_public_unicast(address.ip()))
        {
            return Err(FetchError::new(format!(
                "destination {host:?} resolved to a non-public address"
            )));
        }
        Ok(ResolvedTarget {
            host,
            address: addresses[0],
        })
    }
}

struct ResolvedTarget {
    host: String,
    address: SocketAddr,
}

#[cfg(test)]
fn is_loopback_host(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn host_key(url: &Url) -> Option<String> {
    url.host_str().map(|host| {
        host.trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase()
    })
}

fn is_public_unicast(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [a, b, c, _] = address.octets();
            !(a == 0
                || a == 10
                || a == 127
                || a >= 224
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 192 && b == 0 && c == 0)
                || (a == 192 && b == 0 && c == 2)
                || (a == 192 && b == 88 && c == 99)
                || (a == 198 && matches!(b, 18 | 19))
                || (a == 198 && b == 51 && c == 100)
                || (a == 203 && b == 0 && c == 113))
        }
        IpAddr::V6(address) => {
            let segments = address.segments();
            let first_six_zero = segments[..6].iter().all(|segment| *segment == 0);
            !(first_six_zero
                || segments[..6] == [0, 0, 0, 0, 0, 0xffff]
                || segments[0] & 0xfe00 == 0xfc00
                || segments[0] & 0xffc0 == 0xfe80
                || segments[0] & 0xffc0 == 0xfec0
                || segments[0] & 0xff00 == 0xff00
                || (segments[0] == 0x0064 && segments[1] == 0xff9b)
                || (segments[0] == 0x0100
                    && segments[1] == 0
                    && segments[2] == 0
                    && segments[3] == 0)
                || (segments[0] == 0x2001 && segments[1] <= 0x01ff)
                || (segments[0] == 0x2001 && segments[1] == 0x0db8)
                || segments[0] == 0x2002
                || (segments[0] == 0x3fff && segments[1] & 0xf000 == 0))
        }
    }
}

#[derive(Clone)]
pub struct ReqwestUrlFetcher {
    policy: EgressPolicy,
    max_response_bytes: usize,
}

impl ReqwestUrlFetcher {
    pub fn with_default_cap(policy: EgressPolicy) -> Self {
        Self::new(policy, DEFAULT_MAX_RESPONSE_BYTES)
    }

    pub fn new(policy: EgressPolicy, max_response_bytes: usize) -> Self {
        Self {
            policy,
            max_response_bytes,
        }
    }
}

impl UrlFetcher for ReqwestUrlFetcher {
    fn get_text<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
        timeout: Duration,
    ) -> BoxFuture<'a, Result<String, FetchError>> {
        Box::pin(fetch_text(
            &self.policy,
            url,
            headers,
            timeout,
            self.max_response_bytes,
        ))
    }

    fn sleep<'a>(&'a self, duration: Duration) -> BoxFuture<'a, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

pub async fn fetch_text(
    policy: &EgressPolicy,
    url: &str,
    headers: &[(String, String)],
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<String, FetchError> {
    if !is_allowed_url(url) {
        return Err(FetchError::new(format!("rejected URL: {url}")));
    }
    validate_session_headers(headers).map_err(|error| FetchError::new(error.to_string()))?;
    let mut current = Url::parse(url)
        .map_err(|error| FetchError::new(format!("invalid URL {url:?}: {error}")))?;
    let mut current_headers = headers.to_vec();
    for followed in 0..=MAX_REDIRECTS {
        let client = policy.client_for_url(&current).await?;
        let response = client
            .get(current.clone())
            .headers(header_map(&current_headers)?)
            .timeout(timeout)
            .send()
            .await
            .map_err(|error| FetchError::new(format!("fetching {current}: {error}")))?;
        let status = response.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(LOCATION)
                .ok_or_else(|| FetchError::new(format!("HTTP {status} redirect without Location")))?
                .to_str()
                .map_err(|error| FetchError::new(format!("invalid Location header: {error}")))?;
            let (next_url, next_headers) =
                next_redirect(current.as_str(), location, &current_headers, followed)?;
            current = Url::parse(&next_url)
                .map_err(|error| FetchError::new(format!("invalid redirect URL: {error}")))?;
            current_headers = next_headers;
            continue;
        }
        if !status.is_success() {
            return Err(FetchError::new(format!("HTTP {status} from {current}")));
        }
        return read_body(response, max_response_bytes).await;
    }
    Err(FetchError::new(
        "redirect loop exceeded the transport bound",
    ))
}

fn is_restricted_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "upgrade"
            | "cookie"
    )
}

fn header_map(headers: &[(String, String)]) -> Result<HeaderMap, FetchError> {
    let mut output = HeaderMap::new();
    for (name, value) in headers {
        if is_restricted_header(name) {
            return Err(FetchError::new(format!("header {name:?} is not allowed")));
        }
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| FetchError::new(format!("invalid header name {name:?}: {error}")))?;
        let value = HeaderValue::from_str(value).map_err(|error| {
            FetchError::new(format!("invalid header value for {name}: {error}"))
        })?;
        output.append(name, value);
    }
    Ok(output)
}

pub async fn read_body(
    response: reqwest::Response,
    max_response_bytes: usize,
) -> Result<String, FetchError> {
    if response
        .content_length()
        .is_some_and(|length| length > max_response_bytes as u64)
    {
        return Err(FetchError::new(format!(
            "response exceeds the {max_response_bytes}-byte cap"
        )));
    }
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|error| FetchError::new(format!("reading response body: {error}")))?;
        if body.len().saturating_add(chunk.len()) > max_response_bytes {
            return Err(FetchError::new(format!(
                "response exceeds the {max_response_bytes}-byte cap"
            )));
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body)
        .map_err(|error| FetchError::new(format!("response is not UTF-8: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::Redirect;
    use axum::routing::get;
    use axum::Router;
    use std::sync::Mutex;
    use tokio::task::JoinHandle;

    // egress is default deny and exact host only
    #[test]
    fn egress_is_dfl_deny_and_exact_host_only() {
        let mut policy = EgressPolicy::default();
        assert!(!policy.allows_url(&Url::parse("http://127.0.0.1:8080/x").unwrap()));
        assert!(!policy.allows_url(&Url::parse("http://[::1]:8080/x").unwrap()));
        assert!(!policy.allows_url(&Url::parse("http://localhost:8080/x").unwrap()));
        assert!(!policy.allows_url(&Url::parse("https://127.0.0.1:8443/x").unwrap()));
        assert!(!policy.allows_url(&Url::parse("https://example.com/").unwrap()));
        policy.allow_host("example.com").unwrap();
        assert!(policy.allows_url(&Url::parse("https://example.com/").unwrap()));
        assert!(!policy.allows_url(&Url::parse("http://example.com/").unwrap()));
        assert!(!policy.allows_url(&Url::parse("https://sub.example.com/").unwrap()));
        assert!(!policy.allows_url(&Url::parse("https://example.com.evil.invalid/").unwrap()));
        assert!(policy.allow_host("https://example.com").is_err());
        assert!(policy.allow_host("example.com/path").is_err());
        assert!(policy.allow_host("example.com:443").is_err());
    }

    #[test]
    fn header_map_rejects_restricted_headers() {
        for name in ["Host", "Cookie", "Content-Length", "Transfer-Encoding", "Connection"] {
            let err = header_map(&[(name.to_string(), "value".to_string())]).unwrap_err();
            assert!(err.message.contains("not allowed"), "unexpected: {err}");
        }
        assert!(header_map(&[("Accept".to_string(), "text/plain".to_string())]).is_ok());
    }

    // non public and transition addresses are rejected
    #[test]
    fn non_public_transition_addresses_rej() {
        for address in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "2002::1",
            "64:ff9b::1",
        ] {
            assert!(!is_public_unicast(address.parse().unwrap()), "{address}");
        }
        for address in [
            "8.8.8.8",
            "93.184.216.34",
            "2606:4700::1111",
            "2001:4860::8888",
        ] {
            assert!(is_public_unicast(address.parse().unwrap()), "{address}");
        }
    }

    async fn test_server() -> (SocketAddr, Arc<Mutex<Vec<HeaderMap>>>, JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let same_location = format!("http://{address}/final");
        let cross_location = format!("http://localhost:{}/final", address.port());
        let final_seen = seen.clone();
        let app = Router::new()
            .route(
                "/same",
                get(move || {
                    let location = same_location.clone();
                    async move { Redirect::to(&location) }
                }),
            )
            .route(
                "/cross",
                get(move || {
                    let location = cross_location.clone();
                    async move { Redirect::to(&location) }
                }),
            )
            .route("/loop", get(|| async { Redirect::to("/loop") }))
            .route("/large", get(|| async { "x".repeat(1_025) }))
            .route(
                "/final",
                get(move |headers: HeaderMap| {
                    let seen = final_seen.clone();
                    async move {
                        seen.lock().unwrap().push(headers);
                        "ok"
                    }
                }),
            );
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (address, seen, handle)
    }

    // transport validates redirects headers and body caps
    #[tokio::test]
    async fn transport_vld_redirects_hdrs_body_caps() {
        let (address, seen, handle) = test_server().await;
        let mut policy = EgressPolicy::default();
        policy.allow_loopback_for_test();
        let headers = vec![
            ("Authorization".to_string(), "Bearer test".to_string()),
            ("Accept".to_string(), "text/plain".to_string()),
        ];
        let body = fetch_text(
            &policy,
            &format!("http://{address}/same"),
            &headers,
            Duration::from_secs(5),
            1_024,
        )
        .await
        .unwrap();
        assert_eq!(body, "ok");
        assert!(seen
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .contains_key("authorization"));

        let body = fetch_text(
            &policy,
            &format!("http://{address}/cross"),
            &headers,
            Duration::from_secs(5),
            1_024,
        )
        .await
        .unwrap();
        assert_eq!(body, "ok");
        {
            let seen = seen.lock().unwrap();
            let last = seen.last().unwrap();
            assert!(!last.contains_key("authorization"));
            assert_eq!(last.get("accept").unwrap(), "text/plain");
        }

        let error = fetch_text(
            &policy,
            &format!("http://{address}/loop"),
            &[],
            Duration::from_secs(5),
            1_024,
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("too many redirects"));
        let error = fetch_text(
            &policy,
            &format!("http://{address}/large"),
            &[],
            Duration::from_secs(5),
            16,
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("cap"));
        handle.abort();
    }
}
