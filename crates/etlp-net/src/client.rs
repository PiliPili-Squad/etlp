//! Async HTTP client wrapping `reqwest`.
//!
//! Per-request conventions: User-Agent, `Referer` header, JSON headers, a
//! proxy that skips localhost/`plex.direct`, and a bounded retry loop. TLS
//! uses rustls so the binary needs no system OpenSSL.

use std::time::Duration;

use crate::UA_KISEKI;
use crate::url_tools::{
    build_referer, is_sensitive_header, is_sensitive_query_key,
    redact_sensitive_url, safe_url, sanitize_user_agent,
};
use reqwest::header::{
    ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue, LOCATION, REFERER,
    USER_AGENT,
};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Proxy};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

/// Format a DEBUG-level curl equivalent for an outgoing request with all
/// sensitive URL tokens, query params, `UserId`, and auth headers redacted.
fn redact_json_value(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                if is_sensitive_query_key(k) || is_sensitive_header(k) {
                    *val = serde_json::Value::String("<redacted>".to_owned());
                } else {
                    redact_json_value(val);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_json_value(item);
            }
        }
        _ => {}
    }
}

fn redact_curl_body(body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(mut val) => {
            redact_json_value(&mut val);
            val.to_string()
        }
        Err(_) => "<redacted-body>".to_owned(),
    }
}

fn format_redacted_curl(
    ua: &str,
    method: &str,
    url: &str,
    params: &[(&str, &str)],
    extra_headers: &[(&str, &str)],
    body: Option<&str>,
) -> String {
    let redacted_url = redact_sensitive_url(url);
    let full_url = if params.is_empty() {
        redacted_url
    } else {
        let qs: String = params
            .iter()
            .map(|(k, v)| {
                if is_sensitive_query_key(k) {
                    format!("{k}=<redacted>")
                } else {
                    format!("{k}={v}")
                }
            })
            .collect::<Vec<_>>()
            .join("&");
        let sep = if redacted_url.contains('?') { '&' } else { '?' };
        format!("{redacted_url}{sep}{qs}")
    };
    let mut parts = vec![format!("curl -X {method} '{full_url}'")];
    parts.push(format!("-H 'User-Agent: {ua}'"));
    for (k, v) in extra_headers {
        let safe_val = if is_sensitive_header(k) {
            "<redacted>"
        } else {
            *v
        };
        parts.push(format!("-H '{k}: {safe_val}'"));
    }
    if let Some(b) = body {
        let safe_body = redact_curl_body(b);
        parts.push(format!("-d '{safe_body}'"));
    }
    parts.join(" ")
}

/// Emit a DEBUG-level curl equivalent for the outgoing request.
fn log_curl(
    ua: &str,
    method: &str,
    url: &str,
    params: &[(&str, &str)],
    extra_headers: &[(&str, &str)],
    body: Option<&str>,
) {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    tracing::debug!(
        "{}",
        format_redacted_curl(ua, method, url, params, extra_headers, body)
    );
}

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_RETRY: u32 = 3;

/// Errors raised by the HTTP client.
#[derive(Debug, Error)]
pub enum NetError {
    /// The underlying client could not be constructed.
    #[error("failed to build http client: {0}")]
    Build(String),

    /// All retry attempts failed at the transport layer.
    #[error("request to {url} failed after {tries} tries: {source}")]
    Request {
        url: String,
        tries: u32,
        #[source]
        source: reqwest::Error,
    },

    /// The server returned a non-success status.
    #[error("http status {status} for {url}")]
    Status { status: u16, url: String },

    /// The response body could not be decoded as the requested type.
    #[error("failed to decode response from {url}: {source}")]
    Decode {
        url: String,
        #[source]
        source: reqwest::Error,
    },
}

/// Convenience alias for client results.
pub type Result<T> = std::result::Result<T, NetError>;

/// Builder for [`HttpClient`].
#[derive(Debug, Clone, Default)]
pub struct HttpClientBuilder {
    /// Proxy for HTTP traffic.  Full URL: `http://host:port`.
    proxy_http: Option<String>,
    /// Proxy for HTTPS traffic (CONNECT tunnel).  Usually `http://host:port`.
    proxy_https: Option<String>,
    /// When `false`, all proxy config is ignored and connections are direct.
    proxy_enabled: bool,
    cert_verify: bool,
    timeout: Option<Duration>,
    retry: u32,
    /// User-Agent for normal requests. `None` → [`UA_KISEKI`].
    user_agent: Option<String>,
}

impl HttpClientBuilder {
    /// Start from defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            proxy_enabled: false,
            cert_verify: true,
            timeout: None,
            retry: DEFAULT_RETRY,
            ..Default::default()
        }
    }

    /// Proxy for HTTP traffic (full URL: `http://host:port`).
    #[must_use]
    pub fn proxy_http(mut self, proxy: Option<String>) -> Self {
        self.proxy_http = proxy;
        self
    }

    /// Proxy for HTTPS traffic (full URL: `http://host:port` or `https://...`).
    #[must_use]
    pub fn proxy_https(mut self, proxy: Option<String>) -> Self {
        self.proxy_https = proxy;
        self
    }

    /// Whether any configured proxy is active.
    #[must_use]
    pub fn proxy_enabled(mut self, enabled: bool) -> Self {
        self.proxy_enabled = enabled;
        self
    }

    /// Whether to verify TLS certificates.
    #[must_use]
    pub fn cert_verify(mut self, verify: bool) -> Self {
        self.cert_verify = verify;
        self
    }

    /// Default per-request timeout.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Number of transport-level attempts before giving up.
    #[must_use]
    pub fn retry(mut self, retry: u32) -> Self {
        self.retry = retry.max(1);
        self
    }

    /// Override the User-Agent for normal requests.
    ///
    /// Whitespace is trimmed; empty or invalid HTTP header values fall back to
    /// [`UA_KISEKI`] (logging a warning on invalid values).
    #[must_use]
    pub fn user_agent(mut self, ua: Option<String>) -> Self {
        self.user_agent = ua;
        self
    }

    /// Build the client.
    pub fn build(self) -> Result<HttpClient> {
        let timeout = self.timeout.unwrap_or(DEFAULT_TIMEOUT);
        let proxies = if self.proxy_enabled {
            Some((self.proxy_http, self.proxy_https))
        } else {
            tracing::debug!("http_client: proxy disabled");
            None
        };
        let follow = build_inner(&proxies, self.cert_verify, timeout, true)?;
        let no_follow =
            build_inner(&proxies, self.cert_verify, timeout, false)?;
        let ua = sanitize_user_agent(self.user_agent.as_deref(), UA_KISEKI);
        Ok(HttpClient {
            follow,
            no_follow,
            retry: self.retry,
            user_agent: ua,
        })
    }
}

/// Return `true` for addresses that should always bypass the proxy:
/// loopback, RFC 1918 private ranges, and Plex-direct hostnames.
fn is_bypass_host(host: &str, full_url: &str) -> bool {
    if host == "localhost" || host == "::1" {
        return true;
    }
    if full_url.contains("plex.direct") {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                // Covers loopback (127.x), private (10.x/172.16-31.x/192.168.x),
                // and link-local (169.254.x).
                v4.is_loopback() || v4.is_private() || v4.is_link_local()
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback() || v6.is_unicast_link_local()
            }
        };
    }
    false
}

type ProxyPair = (Option<String>, Option<String>);

fn normalize_proxy_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.contains("://") {
        return Some(raw.to_owned());
    }
    Some(format!("http://{raw}"))
}

fn build_inner(
    proxies: &Option<ProxyPair>,
    cert_verify: bool,
    timeout: Duration,
    follow_redirects: bool,
) -> Result<Client> {
    let policy = if follow_redirects {
        Policy::default()
    } else {
        Policy::none()
    };
    let mut builder = Client::builder().timeout(timeout).redirect(policy);
    if !cert_verify {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if let Some((ph, ps)) = proxies {
        if ph.as_deref().or(ps.as_deref()).is_some() {
            tracing::debug!(
                http = ?ph.as_deref(),
                https = ?ps.as_deref(),
                "http_client: proxy configured"
            );
        } else {
            tracing::debug!("http_client: no proxy configured");
        }
        if let Some(custom) = custom_proxy(ph, ps) {
            builder = builder.proxy(custom);
        }
    } else {
        tracing::debug!("http_client: no proxy configured");
    }
    builder.build().map_err(|e| NetError::Build(e.to_string()))
}

fn select_proxy_for_scheme<'a>(
    scheme: &str,
    proxy_http: Option<&'a str>,
    proxy_https: Option<&'a str>,
) -> Option<&'a str> {
    let non_empty = |s: &'a str| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    };
    let ph = proxy_http.and_then(non_empty);
    let ps = proxy_https.and_then(non_empty);
    match scheme {
        "http" => ph,
        "https" => ps.or(ph),
        _ => None,
    }
}

/// Build the bypass-aware custom proxy, or `None` when no proxy URL is set.
///
/// The returned [`Proxy`] routes by request scheme (falling back to
/// `proxy_http` for HTTPS requests when `proxy_https` is unset/empty) and
/// skips local/private/`plex.direct` hosts via [`is_bypass_host`].
fn custom_proxy(
    proxy_http: &Option<String>,
    proxy_https: &Option<String>,
) -> Option<Proxy> {
    if proxy_http.is_none() && proxy_https.is_none() {
        return None;
    }
    let ph = proxy_http.clone();
    let ps = proxy_https.clone();
    Some(Proxy::custom(move |url| {
        let host = url.host_str().unwrap_or("");
        if is_bypass_host(host, url.as_str()) {
            tracing::debug!(
                target_host = %host,
                "http_client: proxy bypassed (local/private/plex)"
            );
            return None;
        }
        // Route by request scheme, falling back to proxy_http for HTTPS.
        let candidate =
            select_proxy_for_scheme(url.scheme(), ph.as_deref(), ps.as_deref());
        candidate.and_then(|proxy_url| {
            tracing::debug!(
                target_url = %url,
                proxy = %proxy_url,
                "http_client: routing via proxy"
            );
            normalize_proxy_url(proxy_url)
                .and_then(|url| url.parse::<url::Url>().ok())
        })
    }))
}

/// Build a single proxied [`reqwest::Client`] for streaming media downloads.
///
/// Applies the same local/private-host bypass as [`HttpClient`] and the
/// `UA_DOWNLOAD` user agent. No total request timeout is set so large transfers
/// are not cut off. When `proxy_enabled` is `false` the client connects
/// directly regardless of the configured proxy URLs.
pub fn build_media_download_client(
    proxy_http: Option<String>,
    proxy_https: Option<String>,
    proxy_enabled: bool,
    cert_verify: bool,
) -> Result<Client> {
    let mut builder = Client::builder().user_agent(crate::UA_DOWNLOAD);
    if !cert_verify {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if proxy_enabled
        && let Some(proxy) = custom_proxy(&proxy_http, &proxy_https)
    {
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|e| NetError::Build(e.to_string()))
}

/// An async HTTP client with etlp's request conventions baked in.
#[derive(Debug, Clone)]
pub struct HttpClient {
    follow: Client,
    no_follow: Client,
    retry: u32,
    /// Effective User-Agent for normal requests (resolved from config / default).
    user_agent: String,
}

impl HttpClient {
    /// A default client with no proxy, TLS verification enabled, and the
    /// built-in User-Agent.
    pub fn new() -> Result<Self> {
        HttpClientBuilder::new().build()
    }

    fn prepare(
        &self,
        client: &Client,
        method: Method,
        url: &str,
        params: &[(&str, &str)],
        extra_headers: &[(&str, &str)],
    ) -> reqwest::RequestBuilder {
        let safe = safe_url(url);
        let referer = build_referer(&safe);
        let mut rb = client.request(method, safe);
        if !params.is_empty() {
            rb = rb.query(params);
        }
        rb = rb.header(USER_AGENT, &self.user_agent);
        if let Some(referer) = referer {
            rb = rb.header(REFERER, referer);
        }
        for (name, value) in extra_headers {
            match (name.parse::<HeaderName>(), HeaderValue::from_str(value)) {
                (Ok(h_name), Ok(h_val)) => {
                    rb = rb.header(h_name, h_val);
                }
                _ => {
                    tracing::warn!(
                        header = %name,
                        "skipping invalid outgoing HTTP header"
                    );
                }
            }
        }
        rb
    }

    async fn send_with_retry(
        &self,
        url: &str,
        rb: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let redacted = redact_sensitive_url(url);
        let mut last: Option<reqwest::Error> = None;
        for _ in 0..self.retry {
            let Some(attempt) = rb.try_clone() else {
                // Non-cloneable (streaming) body: send once.
                return rb.send().await.map_err(|source| NetError::Request {
                    url: redacted,
                    tries: 1,
                    source: source.without_url(),
                });
            };
            match attempt.send().await {
                Ok(resp) => return Ok(resp),
                Err(e) => last = Some(e),
            }
        }
        match last {
            Some(source) => Err(NetError::Request {
                url: redacted,
                tries: self.retry,
                source: source.without_url(),
            }),
            None => Err(NetError::Build("retry count was zero".to_owned())),
        }
    }

    /// GET a URL and decode the JSON body into `T`.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        params: &[(&str, &str)],
    ) -> Result<T> {
        self.get_json_with_headers(url, params, &[]).await
    }

    /// GET a URL with custom headers and decode the JSON body into `T`.
    pub async fn get_json_with_headers<T: DeserializeOwned>(
        &self,
        url: &str,
        params: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> Result<T> {
        let mut logged_headers = Vec::with_capacity(headers.len() + 1);
        logged_headers.push(("Accept", "application/json"));
        logged_headers.extend_from_slice(headers);
        log_curl(&self.user_agent, "GET", url, params, &logged_headers, None);
        let net_start = std::time::Instant::now();
        let rb = self
            .prepare(&self.follow, Method::GET, url, params, headers)
            .header(ACCEPT, "application/json");
        let resp = self.send_with_retry(url, rb).await;
        let elapsed = net_start.elapsed().as_millis();
        let redacted = redact_sensitive_url(url);
        tracing::debug!(
            method = "GET_JSON",
            url = %redacted,
            elapsed_ms = elapsed,
            ok = resp.is_ok(),
            "http_elapsed"
        );
        let resp = error_for_status(resp?, &redacted)?;
        resp.json::<T>().await.map_err(|source| NetError::Decode {
            url: redacted,
            source: source.without_url(),
        })
    }

    /// GET a URL and return the body as text.
    pub async fn get_text(
        &self,
        url: &str,
        params: &[(&str, &str)],
    ) -> Result<String> {
        log_curl(&self.user_agent, "GET", url, params, &[], None);
        let net_start = std::time::Instant::now();
        let rb = self.prepare(&self.follow, Method::GET, url, params, &[]);
        let resp = self.send_with_retry(url, rb).await;
        let elapsed = net_start.elapsed().as_millis();
        let redacted = redact_sensitive_url(url);
        tracing::debug!(
            method = "GET_TEXT",
            url = %redacted,
            elapsed_ms = elapsed,
            ok = resp.is_ok(),
            "http_elapsed"
        );
        let resp = error_for_status(resp?, &redacted)?;
        resp.text().await.map_err(|source| NetError::Decode {
            url: redacted,
            source: source.without_url(),
        })
    }

    /// POST a JSON body. The response body is ignored (only success is
    /// checked), matching the common Python progress-write-back usage.
    pub async fn post_json<B: Serialize + ?Sized>(
        &self,
        url: &str,
        params: &[(&str, &str)],
        body: &B,
    ) -> Result<()> {
        self.post_json_with_headers(url, params, &[], body).await
    }

    /// POST a JSON body with custom headers. The response body is ignored.
    pub async fn post_json_with_headers<B: Serialize + ?Sized>(
        &self,
        url: &str,
        params: &[(&str, &str)],
        headers: &[(&str, &str)],
        body: &B,
    ) -> Result<()> {
        let body_str = serde_json::to_string(body).unwrap_or_default();
        let mut logged_headers = Vec::with_capacity(headers.len() + 2);
        logged_headers
            .push(("Content-Type", "application/json; charset=utf-8"));
        logged_headers.push(("Accept", "application/json"));
        logged_headers.extend_from_slice(headers);
        log_curl(
            &self.user_agent,
            "POST",
            url,
            params,
            &logged_headers,
            Some(&body_str),
        );
        let net_start = std::time::Instant::now();
        let rb = self
            .prepare(&self.follow, Method::POST, url, params, headers)
            .header(CONTENT_TYPE, "application/json; charset=utf-8")
            .header(ACCEPT, "application/json")
            .json(body);
        let resp = self.send_with_retry(url, rb).await;
        let elapsed = net_start.elapsed().as_millis();
        let redacted = redact_sensitive_url(url);
        tracing::debug!(
            method = "POST_JSON",
            url = %redacted,
            elapsed_ms = elapsed,
            ok = resp.is_ok(),
            "http_elapsed"
        );
        error_for_status(resp?, &redacted)?;
        Ok(())
    }

    /// POST a JSON body with custom headers and decode the JSON response into `T`.
    pub async fn post_json_decode_with_headers<
        B: Serialize + ?Sized,
        T: DeserializeOwned,
    >(
        &self,
        url: &str,
        params: &[(&str, &str)],
        headers: &[(&str, &str)],
        body: &B,
    ) -> Result<T> {
        let body_str = serde_json::to_string(body).unwrap_or_default();
        let mut logged_headers = Vec::with_capacity(headers.len() + 2);
        logged_headers
            .push(("Content-Type", "application/json; charset=utf-8"));
        logged_headers.push(("Accept", "application/json"));
        logged_headers.extend_from_slice(headers);
        log_curl(
            &self.user_agent,
            "POST",
            url,
            params,
            &logged_headers,
            Some(&body_str),
        );
        let net_start = std::time::Instant::now();
        let rb = self
            .prepare(&self.follow, Method::POST, url, params, headers)
            .header(CONTENT_TYPE, "application/json; charset=utf-8")
            .header(ACCEPT, "application/json")
            .json(body);
        let resp = self.send_with_retry(url, rb).await;
        let elapsed = net_start.elapsed().as_millis();
        let redacted = redact_sensitive_url(url);
        tracing::debug!(
            method = "POST_JSON_DECODE",
            url = %redacted,
            elapsed_ms = elapsed,
            ok = resp.is_ok(),
            "http_elapsed"
        );
        let resp = error_for_status(resp?, &redacted)?;
        resp.json::<T>().await.map_err(|source| NetError::Decode {
            url: redacted,
            source: source.without_url(),
        })
    }

    /// Resolve a single redirect hop without following it, returning the
    /// `Location` target, or the original URL when there is no redirect
    /// (mirrors `net_tools.get_redirect_url`).
    pub async fn resolve_redirect(&self, url: &str) -> Result<String> {
        log_curl(&self.user_agent, "GET", url, &[], &[], None);
        let net_start = std::time::Instant::now();
        let rb = self.prepare(&self.no_follow, Method::GET, url, &[], &[]);
        let resp = self.send_with_retry(url, rb).await;
        let elapsed = net_start.elapsed().as_millis();
        let redacted = redact_sensitive_url(url);
        tracing::debug!(
            method = "GET_REDIRECT",
            url = %redacted,
            elapsed_ms = elapsed,
            ok = resp.is_ok(),
            "http_elapsed"
        );
        let resp = resp?;
        if resp.status().is_redirection()
            && let Some(loc) = resp.headers().get(LOCATION)
            && let Ok(target) = loc.to_str()
        {
            return Ok(target.to_owned());
        }
        Ok(url.to_owned())
    }

    /// Issue a `HEAD` request without following redirects and return the raw
    /// HTTP status code alongside the `Location` header (if present).
    ///
    /// Unlike [`Self::get_json`] / [`Self::get_text`], non-2xx statuses (such
    /// as `302`, `403`, `404`, `429`) are returned as `Ok((status, location))`
    /// so callers can distinguish redirects, missing assets, and rate limits.
    pub async fn head_probe(&self, url: &str) -> Result<(u16, Option<String>)> {
        log_curl(&self.user_agent, "HEAD", url, &[], &[], None);
        let net_start = std::time::Instant::now();
        let rb = self.prepare(&self.no_follow, Method::HEAD, url, &[], &[]);
        let resp = self.send_with_retry(url, rb).await;
        let elapsed = net_start.elapsed().as_millis();
        let redacted = redact_sensitive_url(url);
        tracing::debug!(
            method = "HEAD_PROBE",
            url = %redacted,
            elapsed_ms = elapsed,
            ok = resp.is_ok(),
            "http_elapsed"
        );
        let resp = resp?;
        let status = resp.status().as_u16();
        let location = resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        Ok((status, location))
    }
}

fn error_for_status(
    resp: reqwest::Response,
    redacted_url: &str,
) -> Result<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        Ok(resp)
    } else {
        Err(NetError::Status {
            status: status.as_u16(),
            url: redacted_url.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use wiremock::matchers::{header_exists, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[test]
    fn media_download_client_builds_with_and_without_proxy() {
        // Proxy disabled: direct client builds even with URLs present.
        assert!(
            build_media_download_client(
                Some("127.0.0.1:7890".to_owned()),
                None,
                false,
                true,
            )
            .is_ok()
        );
        // Proxy enabled with valid URLs builds successfully.
        assert!(
            build_media_download_client(
                Some("127.0.0.1:7890".to_owned()),
                Some("http://127.0.0.1:7890".to_owned()),
                true,
                true,
            )
            .is_ok()
        );
        // Enabled but no URLs is a direct client (no proxy attached).
        assert!(build_media_download_client(None, None, true, true).is_ok());
    }

    #[test]
    fn proxy_url_accepts_host_port_and_full_url() {
        assert_eq!(
            normalize_proxy_url("127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            normalize_proxy_url("http://127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(normalize_proxy_url("   "), None);
    }

    #[test]
    fn https_scheme_falls_back_to_http_proxy_when_unset_or_blank() {
        let http = Some("http://127.0.0.1:1080");
        let https = Some("http://127.0.0.1:1081");

        // Explicit HTTPS proxy wins for https requests.
        assert_eq!(
            select_proxy_for_scheme("https", http, https),
            Some("http://127.0.0.1:1081")
        );
        // Unset or whitespace-only HTTPS proxy falls back to HTTP proxy.
        assert_eq!(
            select_proxy_for_scheme("https", http, None),
            Some("http://127.0.0.1:1080")
        );
        assert_eq!(
            select_proxy_for_scheme("https", http, Some("   ")),
            Some("http://127.0.0.1:1080")
        );
        // HTTP requests use HTTP proxy only.
        assert_eq!(
            select_proxy_for_scheme("http", http, https),
            Some("http://127.0.0.1:1080")
        );
        assert_eq!(select_proxy_for_scheme("http", None, https), None);
        assert_eq!(select_proxy_for_scheme("https", None, None), None);
    }

    #[derive(Debug, Deserialize, PartialEq, Eq)]
    struct Payload {
        a: i32,
        name: String,
    }

    #[tokio::test]
    async fn get_json_decodes_and_sends_browser_ua() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/item"))
            .and(header_exists("user-agent"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"a": 7, "name": "x"})),
            )
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let url = format!("{}/item", server.uri());
        let got: Payload = client.get_json(&url, &[]).await.expect("get_json");
        assert_eq!(
            got,
            Payload {
                a: 7,
                name: "x".to_owned()
            }
        );
    }

    #[tokio::test]
    async fn custom_user_agent_is_sent() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/item"))
            .and(wiremock::matchers::header("user-agent", "MyCustomUA/1.0"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"a": 1, "name": "y"})),
            )
            .mount(&server)
            .await;

        let client = HttpClientBuilder::new()
            .user_agent(Some("MyCustomUA/1.0".to_owned()))
            .build()
            .expect("client");
        let url = format!("{}/item", server.uri());
        let got: Payload = client.get_json(&url, &[]).await.expect("get_json");
        assert_eq!(got.name, "y");
    }

    #[tokio::test]
    async fn empty_user_agent_falls_back_to_default() {
        let client = HttpClientBuilder::new()
            .user_agent(Some(String::new()))
            .build()
            .expect("client");
        // Verify the effective UA is the built-in default, not empty.
        assert_eq!(client.user_agent, UA_KISEKI);
    }

    #[tokio::test]
    async fn post_json_checks_success() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/Sessions/Playing/Stopped"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let url = format!("{}/Sessions/Playing/Stopped", server.uri());
        client
            .post_json(&url, &[], &serde_json::json!({"PositionTicks": 1}))
            .await
            .expect("post_json");
    }

    #[tokio::test]
    async fn non_success_status_is_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/missing"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let url = format!("{}/missing", server.uri());
        let err = client.get_text(&url, &[]).await.unwrap_err();
        assert!(matches!(err, NetError::Status { status: 404, .. }));
    }

    #[tokio::test]
    async fn resolve_redirect_returns_location() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stream"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", "https://cdn.example.com/real"),
            )
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let url = format!("{}/stream", server.uri());
        let target = client.resolve_redirect(&url).await.expect("redirect");
        assert_eq!(target, "https://cdn.example.com/real");
    }

    #[tokio::test]
    async fn resolve_redirect_without_redirect_returns_original() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/direct"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let url = format!("{}/direct", server.uri());
        let target = client.resolve_redirect(&url).await.expect("redirect");
        assert_eq!(target, url);
    }

    #[tokio::test]
    async fn head_probe_returns_redirect_location_and_404_status() {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .and(path("/latest"))
            .respond_with(ResponseTemplate::new(302).insert_header(
                "location",
                "https://github.com/PiliPili-Team/etlp/releases/tag/v0.4.0",
            ))
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let (status, loc) = client
            .head_probe(&format!("{}/latest", server.uri()))
            .await
            .expect("head_probe");
        assert_eq!(status, 302);
        assert_eq!(
            loc.as_deref(),
            Some("https://github.com/PiliPili-Team/etlp/releases/tag/v0.4.0")
        );

        let (missing_status, missing_loc) = client
            .head_probe(&format!("{}/missing", server.uri()))
            .await
            .expect("head_probe missing");
        assert_eq!(missing_status, 404);
        assert!(missing_loc.is_none());
    }

    #[test]
    fn user_agent_trims_and_rejects_invalid_header_characters() {
        let trimmed = HttpClientBuilder::new()
            .user_agent(Some("  MyClient/2.0  ".to_owned()))
            .build()
            .expect("trimmed");
        assert_eq!(trimmed.user_agent, "MyClient/2.0");

        let blank = HttpClientBuilder::new()
            .user_agent(Some("   ".to_owned()))
            .build()
            .expect("blank");
        assert_eq!(blank.user_agent, UA_KISEKI);

        let crlf = HttpClientBuilder::new()
            .user_agent(Some("Bad\r\nX-Inject: 1".to_owned()))
            .build()
            .expect("crlf");
        assert_eq!(crlf.user_agent, UA_KISEKI);

        let non_ascii = HttpClientBuilder::new()
            .user_agent(Some("Kiseki/中文".to_owned()))
            .build()
            .expect("non-ascii");
        assert_eq!(non_ascii.user_agent, UA_KISEKI);
    }

    #[tokio::test]
    async fn post_json_decode_and_redacted_curl_and_errors_never_leak_tokens() {
        use wiremock::matchers::header;

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/Items/99/PlaybackInfo"))
            .and(header(
                "X-Emby-Authorization",
                "MediaBrowser Token=\"TOPSECRET\"",
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"a": 42, "name": "ok"})),
            )
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let got: Payload = client
            .post_json_decode_with_headers(
                &format!("{}/Items/99/PlaybackInfo", server.uri()),
                &[("X-Emby-Token", "TOK999"), ("UserId", "USER_PRIVATE")],
                &[("X-Emby-Authorization", "MediaBrowser Token=\"TOPSECRET\"")],
                &serde_json::json!({"IsPlayback": true}),
            )
            .await
            .expect("post decode");
        assert_eq!(got.a, 42);

        // Redacted curl string hides query tokens, UserId, path user id, auth headers, and JSON body secrets.
        let curl = format_redacted_curl(
            UA_KISEKI,
            "POST",
            "https://user:pw@media.example/emby/Users/SECRET_UID/Items/1?api_key=K1&PlayGrant=PG1&token=T1",
            &[
                ("X-Emby-Token", "TOK2"),
                ("UserId", "UID2"),
                ("Fields", "Path"),
            ],
            &[
                ("X-Emby-Authorization", "MediaBrowser Token=\"HDR_SECRET\""),
                ("Accept", "application/json"),
            ],
            Some(
                r#"{"UserId":"BODY_UID","token":"BODY_TOK","IsPlayback":true}"#,
            ),
        );
        for secret in [
            "user:pw",
            "SECRET_UID",
            "K1",
            "PG1",
            "T1",
            "TOK2",
            "UID2",
            "HDR_SECRET",
            "BODY_UID",
            "BODY_TOK",
        ] {
            assert!(!curl.contains(secret), "curl leaked {secret}: {curl}");
        }
        assert!(curl.contains("Fields=Path"));
        assert!(curl.contains("Accept: application/json"));
        assert!(curl.contains(r#""IsPlayback":true"#));

        // Non-success status error never leaks URL tokens or UserId.
        let err = client
            .get_json::<Payload>(
                &format!(
                    "{}/Users/UID_ERR/Missing?api_key=KEY_ERR&PlayGrant=GRANT_ERR",
                    server.uri()
                ),
                &[("X-Emby-Token", "TOK_ERR")],
            )
            .await
            .expect_err("404");
        let msg = format!("{err} | {err:?}");
        for secret in ["UID_ERR", "KEY_ERR", "GRANT_ERR", "TOK_ERR"] {
            assert!(!msg.contains(secret), "NetError leaked {secret}: {msg}");
        }
    }
}
