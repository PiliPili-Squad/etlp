//! Log masking for sensitive values in log lines.
//!
//! Sensitive values that appear in log lines—explicitly registered API keys,
//! hosts and account names, as well as structured secrets (Emby/Jellyfin/Plex
//! tokens, Bearer/Basic headers, Trakt/TMDB keys, device/user IDs, private
//! URL hosts, non-loopback IPv4 addresses, and OS user home directories)—are
//! replaced with placeholders so logs can be shared safely.
//!
//! Known public service hosts (GitHub, Bangumi, Trakt, TMDB, Greasy Fork) and
//! loopback addresses (`localhost`, `127.0.0.1`, `::1`) are intentionally kept
//! intact so troubleshooting remains readable.

use std::borrow::Cow;
use std::sync::{Arc, OnceLock, RwLock};

use regex::{Captures, Regex};

const HIDE_API_KEY: &str = "_hide_api_key_";
const HIDE_USER: &str = "_hide_user_";
const HIDE_ID: &str = "_hide_id_";
const HIDE_IP: &str = "_hide_ip_";

const PUBLIC_DOMAINS: &[&str] = &[
    "github.com",
    "githubusercontent.com",
    "bgm.tv",
    "bangumi.tv",
    "chii.in",
    "trakt.tv",
    "themoviedb.org",
    "tmdb.org",
    "greasyfork.org",
];

/// Build the half-redacted host placeholder, e.g. `example.com:8096`
/// becomes `examp_mix_host_:8096`.
#[must_use]
pub fn mix_host_gen(netloc: &str) -> String {
    let (host, port) = match netloc.split_once(':') {
        Some((h, p)) => (h, format!(":{p}")),
        None => (netloc, String::new()),
    };
    let keep: String = host.chars().take(host.chars().count() / 2).collect();
    format!("{keep}_mix_host_{port}")
}

/// Returns `true` for loopback addresses and known public API hosts that carry
/// no user/private-server identity and should stay readable in logs.
#[must_use]
pub fn is_public_or_local_host(host: &str) -> bool {
    let trimmed = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "localhost" | "127.0.0.1" | "::1" | "0.0.0.0"
    ) {
        return true;
    }
    PUBLIC_DOMAINS.iter().any(|domain| {
        lower == *domain
            || lower
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn is_already_masked(value: &str) -> bool {
    value.contains("_mix_host_")
        || value.contains(HIDE_API_KEY)
        || value.contains(HIDE_USER)
        || value.contains(HIDE_ID)
        || value.contains(HIDE_IP)
        || value.contains("***")
}

fn is_non_secret_literal(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "true" | "false" | "null" | "none" | "some" | "nil" | "-" | "."
    )
}

fn is_valid_ipv4(host: &str) -> bool {
    let mut count = 0usize;
    for part in host.split('.') {
        if part.is_empty() || part.parse::<u8>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn redact_host_only(host: &str) -> Cow<'_, str> {
    if host.is_empty()
        || is_already_masked(host)
        || is_public_or_local_host(host)
    {
        return Cow::Borrowed(host);
    }
    if is_valid_ipv4(host) {
        return Cow::Borrowed(HIDE_IP);
    }
    Cow::Owned(mix_host_gen(host))
}

struct StructuredRules {
    url_creds: Option<Regex>,
    url_host: Option<Regex>,
    host_kv: Option<Regex>,
    secret_kv: Option<Regex>,
    bearer_auth: Option<Regex>,
    device_id_kv: Option<Regex>,
    user_id_kv: Option<Regex>,
    user_name_kv: Option<Regex>,
    users_path: Option<Regex>,
    win_user_dir: Option<Regex>,
    unix_user_dir: Option<Regex>,
    bare_ipv4: Option<Regex>,
}

impl StructuredRules {
    fn init() -> Self {
        Self {
            url_creds: Regex::new(
                r"(?i)\b((?:https?|socks5h?|wss?)://)([^/\s:@\x22'<>]+):([^/\s@\x22'<>]*)@",
            )
            .ok(),
            url_host: Regex::new(
                r"(?i)\b((?:https?|socks5h?|wss?)://(?:[^\s/@\x22'<>]+@)?)(\[[^\]]+\]|[^/\s:\x22'<>?&#]+)(:\d+)?",
            )
            .ok(),
            host_kv: Regex::new(
                r"(?i)\b((?:netloc|server[_-]?host|host)[\x22']?\s*[:=]\s*[\x22']?)([^\s\x22'&,})<>]+)",
            )
            .ok(),
            secret_kv: Regex::new(
                r"(?i)\b((?:api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|token|x-emby-token|x-mediabrowser-token|x-plex-token|client[_-]?id|client[_-]?secret|trakt-api-key|password|passwd|secret)[\x22']?\s*[:=]\s*[\x22']?)([^\s\x22'&,})<>]+)",
            )
            .ok(),
            bearer_auth: Regex::new(
                r"(?i)\b(Bearer|Basic)\s+([^\s\x22'&,})<>]+)",
            )
            .ok(),
            device_id_kv: Regex::new(
                r"(?i)\b((?:device[_-]?id|x-emby-device-id|play[_-]?session[_-]?id)[\x22']?\s*[:=]\s*[\x22']?)([^\s\x22'&,})<>]+)",
            )
            .ok(),
            user_id_kv: Regex::new(
                r"(?i)\b((?:user[_-]?id|userid)[\x22']?\s*[:=]\s*[\x22']?)([^\s\x22'&,})<>]+)",
            )
            .ok(),
            user_name_kv: Regex::new(
                r"(?i)\b((?:user[_-]?name|username|nickname|user)[\x22']?\s*[:=]\s*[\x22']?)([^\s\x22'&,})<>]+)",
            )
            .ok(),
            users_path: Regex::new(r"(?i)(/users/)([^/\s\x22'?&#]+)").ok(),
            win_user_dir: Regex::new(
                r"(?i)([A-Za-z]:\\Users\\)([^\\/\s\x22'<>]+)",
            )
            .ok(),
            unix_user_dir: Regex::new(r"(/(?:Users|home)/)([^/\s\x22'<>]+)")
                .ok(),
            bare_ipv4: Regex::new(
                r"\b(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\b",
            )
            .ok(),
        }
    }

    fn apply(&self, input: &str) -> String {
        let mut out = input.to_owned();

        if let Some(re) = &self.url_creds {
            out = re.replace_all(&out, "${1}***:***@").into_owned();
        }

        if let Some(re) = &self.url_host {
            out = re
                .replace_all(&out, |caps: &Captures<'_>| {
                    let prefix =
                        caps.get(1).map(|m| m.as_str()).unwrap_or_default();
                    let host =
                        caps.get(2).map(|m| m.as_str()).unwrap_or_default();
                    let port =
                        caps.get(3).map(|m| m.as_str()).unwrap_or_default();
                    let masked_host = redact_host_only(host);
                    format!("{prefix}{masked_host}{port}")
                })
                .into_owned();
        }

        if let Some(re) = &self.host_kv {
            out = re
                .replace_all(&out, |caps: &Captures<'_>| {
                    let prefix =
                        caps.get(1).map(|m| m.as_str()).unwrap_or_default();
                    let value =
                        caps.get(2).map(|m| m.as_str()).unwrap_or_default();
                    if is_already_masked(value) || is_non_secret_literal(value)
                    {
                        return format!("{prefix}{value}");
                    }
                    let (host, port) = match value.rsplit_once(':') {
                        Some((h, p))
                            if !h.is_empty()
                                && p.chars().all(|c| c.is_ascii_digit()) =>
                        {
                            (h, format!(":{p}"))
                        }
                        _ => (value, String::new()),
                    };
                    if !host.contains('.') && !is_valid_ipv4(host) {
                        return format!("{prefix}{value}");
                    }
                    let masked_host = redact_host_only(host);
                    format!("{prefix}{masked_host}{port}")
                })
                .into_owned();
        }

        out = replace_kv_if_secret(&out, &self.secret_kv, HIDE_API_KEY);

        if let Some(re) = &self.bearer_auth {
            out = re
                .replace_all(&out, |caps: &Captures<'_>| {
                    let scheme =
                        caps.get(1).map(|m| m.as_str()).unwrap_or_default();
                    let token =
                        caps.get(2).map(|m| m.as_str()).unwrap_or_default();
                    if is_already_masked(token) {
                        format!("{scheme} {token}")
                    } else {
                        format!("{scheme} {HIDE_API_KEY}")
                    }
                })
                .into_owned();
        }

        out = replace_kv_if_secret(&out, &self.device_id_kv, HIDE_ID);
        out = replace_kv_if_secret(&out, &self.user_id_kv, HIDE_USER);
        out = replace_kv_if_secret(&out, &self.user_name_kv, HIDE_USER);

        if let Some(re) = &self.users_path {
            out = re
                .replace_all(&out, |caps: &Captures<'_>| {
                    let prefix =
                        caps.get(1).map(|m| m.as_str()).unwrap_or_default();
                    let slug =
                        caps.get(2).map(|m| m.as_str()).unwrap_or_default();
                    if slug == "-" || is_already_masked(slug) {
                        format!("{prefix}{slug}")
                    } else {
                        format!("{prefix}{HIDE_USER}")
                    }
                })
                .into_owned();
        }

        if let Some(re) = &self.win_user_dir {
            out = re
                .replace_all(&out, |caps: &Captures<'_>| {
                    let prefix =
                        caps.get(1).map(|m| m.as_str()).unwrap_or_default();
                    let name =
                        caps.get(2).map(|m| m.as_str()).unwrap_or_default();
                    if is_already_masked(name)
                        || matches!(
                            name.to_ascii_lowercase().as_str(),
                            "public" | "default" | "temp"
                        )
                    {
                        format!("{prefix}{name}")
                    } else {
                        format!("{prefix}{HIDE_USER}")
                    }
                })
                .into_owned();
        }

        if let Some(re) = &self.unix_user_dir {
            out = re
                .replace_all(&out, |caps: &Captures<'_>| {
                    let prefix =
                        caps.get(1).map(|m| m.as_str()).unwrap_or_default();
                    let name =
                        caps.get(2).map(|m| m.as_str()).unwrap_or_default();
                    if is_already_masked(name)
                        || name.eq_ignore_ascii_case("shared")
                    {
                        format!("{prefix}{name}")
                    } else {
                        format!("{prefix}{HIDE_USER}")
                    }
                })
                .into_owned();
        }

        if let Some(re) = &self.bare_ipv4 {
            out = re
                .replace_all(&out, |caps: &Captures<'_>| {
                    let full =
                        caps.get(0).map(|m| m.as_str()).unwrap_or_default();
                    if !is_valid_ipv4(full) || is_public_or_local_host(full) {
                        full.to_owned()
                    } else {
                        HIDE_IP.to_owned()
                    }
                })
                .into_owned();
        }

        out
    }
}

fn replace_kv_if_secret(
    input: &str,
    re: &Option<Regex>,
    placeholder: &str,
) -> String {
    let Some(re) = re else {
        return input.to_owned();
    };
    re.replace_all(input, |caps: &Captures<'_>| {
        let prefix = caps.get(1).map(|m| m.as_str()).unwrap_or_default();
        let value = caps.get(2).map(|m| m.as_str()).unwrap_or_default();
        if is_already_masked(value) || is_non_secret_literal(value) {
            format!("{prefix}{value}")
        } else {
            format!("{prefix}{placeholder}")
        }
    })
    .into_owned()
}

fn structured_rules() -> &'static StructuredRules {
    static STRUCTURED: OnceLock<StructuredRules> = OnceLock::new();
    STRUCTURED.get_or_init(StructuredRules::init)
}

/// The set of substrings to redact and their replacements.
#[derive(Debug, Clone, Default)]
struct Rules {
    /// When false, masking is a no-op (the `dev.mix_log = no` case).
    enabled: bool,
    api_key: String,
    netloc: String,
    netloc_replace: String,
    /// User-identifying strings to redact: the OS user plus the configured
    /// Bangumi / Trakt account names. Empty entries are never stored, so a
    /// blank config field can never blank-replace the whole line.
    users: Vec<String>,
}

impl Rules {
    fn apply(&self, input: &str) -> String {
        if !self.enabled {
            return input.to_owned();
        }
        let mut out = input.to_owned();
        if !self.api_key.is_empty() {
            out = out.replace(&self.api_key, HIDE_API_KEY);
        }
        if !self.netloc.is_empty() {
            out = out.replace(&self.netloc, &self.netloc_replace);
        }
        for user in &self.users {
            out = out.replace(user, HIDE_USER);
        }
        structured_rules().apply(&out)
    }
}

/// A shareable, mutable masking ruleset.
///
/// Cloning shares the same underlying rules (it is `Arc`-backed), so a logging
/// layer and request handlers see the same redaction settings.
#[derive(Debug, Clone)]
pub struct Masker {
    rules: Arc<RwLock<Rules>>,
}

impl Default for Masker {
    fn default() -> Self {
        Self::new(true)
    }
}

impl Masker {
    /// Create a masker. `enabled` corresponds to `dev.mix_log`.
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            rules: Arc::new(RwLock::new(Rules {
                enabled,
                ..Rules::default()
            })),
        }
    }

    /// Enable or disable log redaction at runtime (corresponds to `dev.mix_log`).
    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut rules) = self.rules.write() {
            rules.enabled = enabled;
        }
    }

    /// Update the per-request secrets (the Python `logger_setup`).
    pub fn set_request(&self, api_key: &str, netloc: &str) {
        if let Ok(mut rules) = self.rules.write() {
            rules.api_key = api_key.to_owned();
            rules.netloc = netloc.to_owned();
            rules.netloc_replace = mix_host_gen(netloc);
        }
    }

    /// Set the OS user name to redact, replacing any previously registered
    /// users. An empty name clears the list rather than redacting everything.
    pub fn set_user(&self, user_name: &str) {
        if let Ok(mut rules) = self.rules.write() {
            rules.users.clear();
            if !user_name.is_empty() {
                rules.users.push(user_name.to_owned());
            }
        }
    }

    /// Replace the registered user-identifying strings with `user_names`,
    /// ignoring empty or duplicate entries.
    pub fn set_users(&self, user_names: &[&str]) {
        if let Ok(mut rules) = self.rules.write() {
            rules.users.clear();
            for &name in user_names {
                if !name.is_empty() && !rules.users.iter().any(|u| u == name) {
                    rules.users.push(name.to_owned());
                }
            }
        }
    }

    /// Register an additional account name (e.g. a Bangumi / Trakt user) to
    /// redact. Empty or already-registered names are ignored, so a blank config
    /// field is a no-op and duplicates do not pile up.
    pub fn add_user(&self, user_name: &str) {
        if user_name.is_empty() {
            return;
        }
        if let Ok(mut rules) = self.rules.write()
            && !rules.users.iter().any(|u| u == user_name)
        {
            rules.users.push(user_name.to_owned());
        }
    }

    /// Apply masking to a log line. On lock poisoning, returns the input
    /// unchanged rather than panicking (logging must never crash the process).
    #[must_use]
    pub fn mask(&self, input: &str) -> String {
        match self.rules.read() {
            Ok(rules) => rules.apply(input),
            Err(_) => input.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_host_keeps_leading_half_and_port() {
        assert_eq!(mix_host_gen("example.com:8096"), "examp_mix_host_:8096");
        assert_eq!(mix_host_gen("abcd"), "ab_mix_host_");
        assert_eq!(mix_host_gen("1.2.3.4:443"), "1.2_mix_host_:443");
    }

    #[test]
    fn masking_redacts_all_secrets() {
        let m = Masker::new(true);
        m.set_request("SECRETKEY", "media.example.com:8096");
        m.set_user("alice");
        let line = "user alice hit https://media.example.com:8096/?\
                    api_key=SECRETKEY";
        let masked = m.mask(line);
        assert!(!masked.contains("SECRETKEY"));
        assert!(!masked.contains("alice"));
        assert!(!masked.contains("media.example.com:8096"));
        assert!(masked.contains("_hide_api_key_"));
        assert!(masked.contains("_hide_user_"));
        assert!(masked.contains("_mix_host_"));
    }

    #[test]
    fn add_user_redacts_multiple_accounts() {
        // Both the Bangumi `user=` field and the Trakt URL slug must go.
        let m = Masker::new(true);
        m.add_user("alice");
        m.add_user("bob");
        let line = "bangumi: GET /me user=alice -> trakt users/bob/history";
        let masked = m.mask(line);
        assert!(!masked.contains("alice"));
        assert!(!masked.contains("bob"));
        assert_eq!(masked.matches("_hide_user_").count(), 2);
    }

    #[test]
    fn add_user_ignores_empty_and_duplicates() {
        let m = Masker::new(true);
        m.add_user(""); // a blank config field must not blank the whole line
        m.add_user("alice");
        m.add_user("alice"); // duplicates do not stack
        assert_eq!(m.mask("nothing to hide"), "nothing to hide");
        assert_eq!(m.mask("user=alice"), "user=_hide_user_");
    }

    #[test]
    fn set_users_replaces_and_deduplicates_entries() {
        let m = Masker::new(true);
        m.set_users(&["alice", "", "bob", "alice"]);
        assert_eq!(m.mask("alice and bob"), "_hide_user_ and _hide_user_");
        m.set_users(&["charlie"]);
        assert_eq!(m.mask("alice and charlie"), "alice and _hide_user_");
    }

    #[test]
    fn disabled_masker_is_identity() {
        let m = Masker::new(false);
        m.set_request("SECRETKEY", "media.example.com:8096");
        assert_eq!(m.mask("api_key=SECRETKEY"), "api_key=SECRETKEY");
    }

    #[test]
    fn masker_toggles_enabled_live() {
        let m = Masker::new(false);
        m.set_request("SECRETKEY", "media.example.com:8096");
        assert_eq!(m.mask("api_key=SECRETKEY"), "api_key=SECRETKEY");
        m.set_enabled(true);
        assert_ne!(m.mask("api_key=SECRETKEY"), "api_key=SECRETKEY");
        m.set_enabled(false);
        assert_eq!(m.mask("api_key=SECRETKEY"), "api_key=SECRETKEY");
    }

    #[test]
    fn empty_rules_leave_input_untouched() {
        let m = Masker::new(true);
        assert_eq!(m.mask("nothing to hide"), "nothing to hide");
    }

    #[test]
    fn public_and_local_hosts_are_not_redacted() {
        let m = Masker::new(true);
        let github = "curl -X GET 'https://api.github.com/repos/PiliPili-Team/etlp/releases/latest'";
        assert_eq!(m.mask(github), github);

        let local = "listen http://127.0.0.1:58000 and http://localhost:58000/trakt_auth";
        assert_eq!(m.mask(local), local);

        let bgm_batch =
            "PATCH 'https://api.bgm.tv/v0/users/-/collections/12345/episodes'";
        assert_eq!(m.mask(bgm_batch), bgm_batch);
    }

    #[test]
    fn structured_redaction_catches_emby_bangumi_trakt_tmdb_without_set_request()
     {
        let m = Masker::new(true);

        let emby = "curl -X GET 'https://emby.private.example:8096/emby/Users/deadbeef0123/Items/1910?X-Emby-Token=tok_secret&X-Emby-Device-Id=dev-1234&UserId=deadbeef0123'";
        let masked_emby = m.mask(emby);
        assert!(!masked_emby.contains("emby.private.example"));
        assert!(!masked_emby.contains("tok_secret"));
        assert!(!masked_emby.contains("dev-1234"));
        assert!(!masked_emby.contains("deadbeef0123"));
        assert!(masked_emby.contains("_mix_host_:8096"));
        assert!(masked_emby.contains("X-Emby-Token=_hide_api_key_"));
        assert!(masked_emby.contains("X-Emby-Device-Id=_hide_id_"));
        assert!(masked_emby.contains("/Users/_hide_user_/"));

        let bgm = "curl -X GET 'https://api.bgm.tv/v0/users/alice/collections/1' -H 'authorization: Bearer bgm_secret_token'";
        let masked_bgm = m.mask(bgm);
        assert!(
            masked_bgm.contains("https://api.bgm.tv/v0/users/_hide_user_/")
        );
        assert!(!masked_bgm.contains("bgm_secret_token"));
        assert!(masked_bgm.contains("Bearer _hide_api_key_"));

        let trakt = "open_url: \"https://trakt.tv/oauth/authorize?client_id=cid_secret&client_secret=csec_secret\"";
        let masked_trakt = m.mask(trakt);
        assert!(masked_trakt.contains("https://trakt.tv/oauth/authorize"));
        assert!(!masked_trakt.contains("cid_secret"));
        assert!(!masked_trakt.contains("csec_secret"));

        let tmdb = "curl -X GET 'https://api.themoviedb.org/3/tv/1?api_key=tmdb_secret_key'";
        let masked_tmdb = m.mask(tmdb);
        assert!(masked_tmdb.contains("https://api.themoviedb.org/3/tv/1"));
        assert!(!masked_tmdb.contains("tmdb_secret_key"));
        assert!(masked_tmdb.contains("api_key=_hide_api_key_"));
    }

    #[test]
    fn redacts_user_paths_private_ips_and_netloc_without_breaking_temp() {
        let m = Masker::new(true);
        let line = r"backup C:\Users\alice\AppData\Roaming\etlp temp=D:\TEMP\Users\Temp ip=192.168.1.50 local=127.0.0.1 netloc=media.secret.org:8096";
        let masked = m.mask(line);
        assert!(masked.contains(r"C:\Users\_hide_user_\AppData"));
        assert!(masked.contains(r"D:\TEMP\Users\Temp"));
        assert!(!masked.contains("192.168.1.50"));
        assert!(masked.contains("ip=_hide_ip_"));
        assert!(masked.contains("local=127.0.0.1"));
        assert!(!masked.contains("media.secret.org"));
        assert!(masked.contains("_mix_host_:8096"));
    }
}
