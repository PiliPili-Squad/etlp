//! URL helpers (`safe_url`, Referer building).

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;

/// Characters left unescaped when encoding a URL path: the RFC 3986 unreserved
/// set plus `/` (path separator) and `%` (so already-encoded input is kept).
const PATH_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'_')
    .remove(b'.')
    .remove(b'-')
    .remove(b'~')
    .remove(b'/')
    .remove(b'%');

/// Percent-encode only the path component of a URL, leaving scheme, authority,
/// query and fragment untouched. Mirrors `net_tools.safe_url`, making URLs with
/// spaces or non-ASCII characters in the path safe to request.
#[must_use]
pub fn safe_url(url: &str) -> String {
    let (before_frag, fragment) = match url.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (url, None),
    };
    let (before_query, query) = match before_frag.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (before_frag, None),
    };

    let (prefix, path) = match before_query.split_once("://") {
        Some((scheme, rest)) => match rest.split_once('/') {
            Some((authority, path_rest)) => {
                (format!("{scheme}://{authority}/"), path_rest)
            }
            None => (format!("{scheme}://{rest}"), ""),
        },
        None => (String::new(), before_query),
    };

    let mut out = prefix;
    out.push_str(&utf8_percent_encode(path, PATH_SET).to_string());
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Build the `Referer` header value used by the Python client:
/// `<scheme>://<host>[:<port>]/web/index.html`. Returns `None` if the URL
/// cannot be parsed.
#[must_use]
pub fn build_referer(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let mut referer = format!("{}://{}", parsed.scheme(), host);
    if let Some(port) = parsed.port() {
        referer.push_str(&format!(":{port}"));
    }
    referer.push_str("/web/index.html");
    Some(referer)
}

const REDACTED: &str = "<redacted>";

/// Whether an HTTP header name carries sensitive credentials or session tokens.
#[must_use]
pub fn is_sensitive_header(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "authorization"
            | "x-emby-authorization"
            | "x-emby-token"
            | "x-mediabrowser-token"
            | "cookie"
            | "set-cookie"
            | "proxy-authorization"
            | "x-plex-token"
    )
}

/// Whether a URL query parameter name carries sensitive tokens or user identity.
#[must_use]
pub fn is_sensitive_query_key(key: &str) -> bool {
    matches!(
        key.trim().to_ascii_lowercase().as_str(),
        "api_key"
            | "x-emby-token"
            | "x-mediabrowser-token"
            | "playgrant"
            | "token"
            | "userid"
            | "user_id"
            | "x-plex-token"
            | "access_token"
            | "authorization"
            | "x-emby-authorization"
    )
}

/// Redact sensitive tokens, user IDs, and embedded userinfo from a URL before
/// logging or surfacing in errors.
///
/// Always runs unconditionally (independent of `[dev].mix_log`):
/// - strips embedded `user:pass@` authority credentials;
/// - redacts `/Users/<id>/...` path segments;
/// - replaces values of sensitive query parameters (`api_key`, `X-Emby-Token`,
///   `PlayGrant`, `token`, `UserId`, `X-Plex-Token`, etc.) with `<redacted>`.
#[must_use]
pub fn redact_sensitive_url(raw: &str) -> String {
    let (before_frag, fragment) = match raw.split_once('#') {
        Some((head, frag)) => (head, Some(frag)),
        None => (raw, None),
    };
    let (base_part, query_part) = match before_frag.split_once('?') {
        Some((head, q)) => (head, Some(q)),
        None => (before_frag, None),
    };

    let redacted_base = redact_authority_and_users_path(base_part);
    let mut out = redacted_base;

    if let Some(query) = query_part {
        out.push('?');
        let mut first = true;
        for pair in query.split('&') {
            if !first {
                out.push('&');
            }
            first = false;
            if let Some((k, v)) = pair.split_once('=') {
                if is_sensitive_query_key(k) {
                    out.push_str(k);
                    out.push('=');
                    out.push_str(REDACTED);
                } else {
                    out.push_str(k);
                    out.push('=');
                    out.push_str(v);
                }
            } else {
                out.push_str(pair);
            }
        }
    }

    if let Some(frag) = fragment {
        out.push('#');
        out.push_str(frag);
    }

    out
}

fn redact_authority_and_users_path(base: &str) -> String {
    let (scheme_prefix, authority, path_with_slash) = match base
        .split_once("://")
    {
        Some((scheme, rest)) => match rest.split_once('/') {
            Some((auth, path_rest)) => (
                format!("{scheme}://"),
                strip_userinfo(auth),
                format!("/{path_rest}"),
            ),
            None => {
                (format!("{scheme}://"), strip_userinfo(rest), String::new())
            }
        },
        None => (String::new(), String::new(), base.to_owned()),
    };

    let redacted_path = redact_users_path_segment(&path_with_slash);
    format!("{scheme_prefix}{authority}{redacted_path}")
}

fn strip_userinfo(authority: &str) -> String {
    match authority.rsplit_once('@') {
        Some((_, host_port)) => host_port.to_owned(),
        None => authority.to_owned(),
    }
}

fn redact_users_path_segment(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let mut out: Vec<&str> = Vec::new();
    let mut redact_next = false;
    for seg in path.split('/') {
        if redact_next && !seg.is_empty() {
            out.push(REDACTED);
            redact_next = false;
            continue;
        }
        if seg.eq_ignore_ascii_case("users") {
            redact_next = true;
        }
        out.push(seg);
    }
    out.join("/")
}

/// Sanitize and validate a configured HTTP `User-Agent` value.
///
/// Trims surrounding whitespace; falls back to `default_ua` when absent or
/// empty, or when any byte is outside visible ASCII / space (`0x20..=0x7E`) or
/// rejected by `reqwest::header::HeaderValue` (emitting a warning).
#[must_use]
pub fn sanitize_user_agent(raw: Option<&str>, default_ua: &str) -> String {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_ua.to_owned();
    };
    let valid_chars = trimmed.bytes().all(|b| (0x20..=0x7E).contains(&b));
    if valid_chars && reqwest::header::HeaderValue::from_str(trimmed).is_ok() {
        trimmed.to_owned()
    } else {
        tracing::warn!(
            "invalid custom user_agent configured (contains control or non-ASCII characters); falling back to default"
        );
        default_ua.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_url_encodes_spaces_and_unicode_in_path() {
        let got = safe_url("https://h:8096/videos/movie (2020).mkv?x=1");
        assert_eq!(got, "https://h:8096/videos/movie%20%282020%29.mkv?x=1");
    }

    #[test]
    fn safe_url_keeps_already_encoded_and_query() {
        // '%' is preserved, query and fragment are untouched.
        let got = safe_url("https://h/a%20b/c?q=a b#frag x");
        assert_eq!(got, "https://h/a%20b/c?q=a b#frag x");
    }

    #[test]
    fn safe_url_without_path_or_scheme() {
        assert_eq!(safe_url("https://host:8096"), "https://host:8096");
        assert_eq!(safe_url("/local path/x"), "/local%20path/x");
    }

    #[test]
    fn referer_includes_explicit_port_only() {
        assert_eq!(
            build_referer("https://media.example.com:8096/emby/x"),
            Some("https://media.example.com:8096/web/index.html".to_owned())
        );
        assert_eq!(
            build_referer("https://media.example.com/emby/x"),
            Some("https://media.example.com/web/index.html".to_owned())
        );
    }

    #[test]
    fn referer_none_for_unparseable() {
        assert_eq!(build_referer("not a url"), None);
    }
}
