//! Structured sync outcome reporting, range formatting, and desktop
//! notification text formatting for Bangumi and Trakt.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use etlp_config::SyncNotifyMode;
use serde::{Deserialize, Serialize};

/// Channel sender used by `etlp-server` to emit aggregated sync batch
/// summaries to an optional GUI host. `None` in headless CLI mode.
pub type SyncNotifySender =
    tokio::sync::mpsc::UnboundedSender<SyncBatchSummary>;

static NEXT_RECORD_ID: AtomicU64 = AtomicU64::new(1);

/// Allocate a monotonically increasing in-memory identifier for a [`SyncRecord`].
#[must_use]
pub fn next_record_id() -> u64 {
    NEXT_RECORD_ID.fetch_add(1, Ordering::Relaxed)
}

/// Advance the record-id counter so it is at least `min_next_id`.
///
/// Called after restoring persisted recent-sync records on startup with the
/// highest restored id plus one, guaranteeing ids minted by
/// [`next_record_id`] can never collide with a restored record.
pub fn seed_next_record_id(min_next_id: u64) {
    let _ = NEXT_RECORD_ID.fetch_max(min_next_id, Ordering::Relaxed);
}

/// Current wall-clock timestamp in Unix milliseconds.
#[must_use]
pub fn now_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Supported external watch-history sync platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPlatform {
    Bangumi,
    Trakt,
}

impl SyncPlatform {
    /// Short display label used in notifications and Overview details.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Bangumi => "BGM",
            Self::Trakt => "Trakt",
        }
    }
}

/// Structured outcome for one platform entry within a [`SyncRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncOutcome {
    /// Actual progress was marked with no errors.
    Succeeded {
        target_title: String,
        #[serde(default)]
        current_summary: String,
        #[serde(default)]
        backfill_summary: String,
        #[serde(default)]
        backfill_count: usize,
        #[serde(default)]
        backfill_single_segment: bool,
        episodes_summary: String,
        url: Option<String>,
    },
    /// Completed episode(s) or movie were already marked watched on this platform.
    AlreadyWatched {
        target_title: String,
        #[serde(default)]
        current_summary: String,
        episodes_summary: String,
        url: Option<String>,
    },
    /// Some items succeeded while others failed or remained unmatched.
    Partial {
        target_title: String,
        #[serde(default)]
        current_summary: String,
        #[serde(default)]
        backfill_summary: String,
        #[serde(default)]
        backfill_count: usize,
        #[serde(default)]
        backfill_single_segment: bool,
        episodes_summary: String,
        url: Option<String>,
        reason: String,
    },
    /// Sync failed for this entry.
    Failed {
        target_title: String,
        reason: String,
        url: Option<String>,
        /// Whether the Overview failure badge should jump to Bangumi ID Mapping.
        #[serde(default)]
        open_mapping: bool,
        /// Optional provider prefix to prefill in Bangumi ID Mapping.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mapping_hint: Option<String>,
        /// Optional Bangumi search URL paired with `open_mapping` so Overview
        /// can offer a side-by-side search action without overriding mapping jump.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        search_url: Option<String>,
    },
    /// Intentional no-op (disabled, unconfigured, skipped).
    NoOp,
}

impl SyncOutcome {
    /// Whether this outcome represents a failure or partial failure.
    #[must_use]
    pub const fn is_failure_like(&self) -> bool {
        matches!(self, Self::Partial { .. } | Self::Failed { .. })
    }

    /// Whether this outcome represents newly marked progress or a failure
    /// (i.e. eligible to trigger a desktop notification). `AlreadyWatched`
    /// alone does not wake desktop notifications.
    #[must_use]
    pub const fn is_progress_or_failure(&self) -> bool {
        matches!(
            self,
            Self::Succeeded { .. } | Self::Partial { .. } | Self::Failed { .. }
        )
    }

    /// Whether this outcome is worth storing in Overview.
    #[must_use]
    pub const fn is_actionable(&self) -> bool {
        !matches!(self, Self::NoOp)
    }

    /// Backfilled episode count recorded on this platform outcome.
    #[must_use]
    pub const fn backfill_count(&self) -> usize {
        match self {
            Self::Succeeded { backfill_count, .. }
            | Self::Partial { backfill_count, .. } => *backfill_count,
            Self::AlreadyWatched { .. } | Self::Failed { .. } | Self::NoOp => 0,
        }
    }

    /// Display priority tier for ordering multi-subject results and 4-line
    /// toast truncation (lower value means higher priority):
    /// - `0`: failure or partial failure
    /// - `1`: current-session watched progress or already-watched
    /// - `2`: backfill-only success
    /// - `3`: no-op
    #[must_use]
    pub fn display_priority(&self) -> u8 {
        match self {
            Self::Failed { .. } | Self::Partial { .. } => 0,
            Self::AlreadyWatched { .. } => 1,
            Self::Succeeded {
                current_summary,
                backfill_count,
                ..
            } => {
                if !current_summary.is_empty() || *backfill_count == 0 {
                    1
                } else {
                    2
                }
            }
            Self::NoOp => 3,
        }
    }
}

/// Per-platform result attached to a [`SyncRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPlatformResult {
    pub platform: SyncPlatform,
    pub outcome: SyncOutcome,
}

/// Sanitized diagnostic snapshot attached to a failed, partially failed, or
/// unmatched Bangumi sync record.
///
/// Every field is derived from media metadata, `[bangumi]` configuration, and
/// the classified failure reason. Credentials, tokens, and server hosts/URLs
/// are never captured here, so a record can be copied into a public issue
/// without further redaction.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BangumiSyncDiagnostic {
    /// Series (or movie) title as reported by the media server.
    #[serde(default)]
    pub series_name: String,
    /// Native/original title when the media server reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    /// `"episode"` for TV entries, `"movie"` for movies.
    #[serde(default)]
    pub media_type: String,
    /// Season number for TV entries (absent for movies).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season_number: Option<u32>,
    /// Episode numbers involved in this sync attempt.
    #[serde(default)]
    pub episodes: Vec<u32>,
    /// TMDB id from the media server's provider ids, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_id: Option<String>,
    /// Series first-air date reported by the media server (Emby/Jellyfin).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emby_series_premiere: Option<String>,
    /// Episode (or movie) premiere date reported by the media server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emby_episode_air_date: Option<String>,
    /// Series first-air date fetched from TMDB, when fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_series_premiere: Option<String>,
    /// Episode (or movie) air date fetched from TMDB, when fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_episode_air_date: Option<String>,
    /// Effective `[bangumi].date_preference` (`"emby"` or `"tmdb"`).
    #[serde(default)]
    pub date_preference: String,
    /// Effective `[bangumi].genres` pattern.
    #[serde(default)]
    pub genres: String,
    /// Effective `[bangumi].title_search_fallback`.
    #[serde(default)]
    pub title_search_fallback: bool,
    /// Effective `[bangumi].history_follow_media_server`.
    #[serde(default)]
    pub history_follow_media_server: bool,
    /// Whether this attempt resolved through a user-pinned `subject_map` entry.
    #[serde(default)]
    pub subject_map_hit: bool,
    /// Classified failure/skip reason shown to the user.
    #[serde(default)]
    pub reason: String,
    /// Unix milliseconds when the diagnostic was captured.
    #[serde(default)]
    pub timestamp_ms: u64,
}

/// Safe, credential-free local playback metadata attached to a [`SyncRecord`].
///
/// Enables timeline node jump-back to Emby / Jellyfin item pages and renders
/// a local-only activity timeline even when no third-party sync provider is
/// configured. Never stores API keys, tokens, headers, or local file paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackMeta {
    /// Lowercase media server identifier (`"emby"`, `"jellyfin"`, `"plex"`).
    pub server: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season_number: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_type: Option<String>,
    /// Safe `host[:port]` label with credentials, paths, and queries stripped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_label: Option<String>,
    /// Validated `http`/`https` item page URL for Emby or Jellyfin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
    /// Optional non-sensitive media source anchor used by local direct replay
    /// to preserve version continuity. Excluded from diagnostic Markdown export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_source_id: Option<String>,
    /// Optional token-independent, irreversible account fingerprint derived from
    /// `(server, canonical_origin, user_id)`. Excluded from diagnostic export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_fingerprint: Option<String>,
}

/// Sanitize a media-server `netloc` down to a credential-free `host[:port]`
/// label. Returns `None` if empty or malformed.
#[must_use]
pub fn sanitize_host_label(netloc: &str) -> Option<String> {
    let trimmed = netloc.trim();
    if trimmed.is_empty() || trimmed.contains('\\') {
        return None;
    }
    // Truncate any path/query/fragment BEFORE stripping `userinfo@` so an `@`
    // inside a path or query string can never hijack the host authority.
    let authority = trimmed.split(['/', '?', '#']).next().unwrap_or("").trim();
    // Strip any embedded userinfo (`user:pass@host`) so secrets never persist.
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .trim();
    if host.is_empty()
        || host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(host.to_owned())
}

/// Percent-encode a media server item ID for safe inclusion in a query string.
fn percent_encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~')
        {
            out.push(char::from(*byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Whether `segment` is a WHATWG double-dot path segment (`..`, `.%2e`,
/// `%2e.`, or `%2e%2e`, matched ASCII case-insensitively).
fn is_whatwg_double_dot_segment(segment: &str) -> bool {
    segment.to_ascii_lowercase().replace("%2e", ".") == ".."
}

/// Split a media-server `netloc` into a credential-free `host[:port]` and a
/// validated base path prefix (empty when absent, leading/trailing `/` stripped).
///
/// Rejects `?`/`#`, backslashes, whitespace/control characters, and WHATWG
/// double-dot path segments so reverse-proxy subpaths stay inside the
/// configured base.
fn split_netloc_for_web_url(netloc: &str) -> Option<(String, String)> {
    let trimmed = netloc.trim();
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
    {
        return None;
    }
    let (authority, raw_path) = match trimmed.split_once('/') {
        Some((authority, rest)) => (authority, Some(rest)),
        None => (trimmed, None),
    };
    let host = sanitize_host_label(authority)?;
    let base_path = match raw_path {
        None => String::new(),
        Some(raw) => {
            if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return None;
            }
            let path = raw.trim_matches('/');
            if path.is_empty() {
                String::new()
            } else {
                if path.split('/').any(is_whatwg_double_dot_segment) {
                    return None;
                }
                format!("/{path}")
            }
        }
    };
    Some((host, base_path))
}

/// Construct a safe, external-browser item URL for Emby or Jellyfin.
///
/// Only accepts `http`/`https` schemes, strips any userinfo from `netloc`,
/// preserves a validated reverse-proxy base path, and returns `None` for
/// Plex or missing/malformed inputs.
#[must_use]
pub fn build_playback_web_url(
    server: &str,
    scheme: &str,
    netloc: &str,
    item_id: &str,
) -> Option<String> {
    let scheme_lc = scheme.trim().to_ascii_lowercase();
    if scheme_lc != "http" && scheme_lc != "https" {
        return None;
    }
    let (host, base_path) = split_netloc_for_web_url(netloc)?;
    let id = item_id.trim();
    if id.is_empty() || id.chars().any(char::is_control) {
        return None;
    }
    let encoded = percent_encode_query_component(id);
    if server.eq_ignore_ascii_case("emby") {
        Some(format!(
            "{scheme_lc}://{host}{base_path}/web/index.html#!/item?id={encoded}"
        ))
    } else if server.eq_ignore_ascii_case("jellyfin") {
        Some(format!(
            "{scheme_lc}://{host}{base_path}/web/index.html#!/details?id={encoded}"
        ))
    } else {
        None
    }
}

/// One media/season entry shown in the Overview recent-sync list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRecord {
    pub id: u64,
    pub timestamp_ms: u64,
    pub title: String,
    #[serde(default)]
    pub series_title: String,
    #[serde(default)]
    pub season_label: Option<String>,
    #[serde(default)]
    pub watched_summary: String,
    #[serde(default)]
    pub backfill_count: usize,
    #[serde(default)]
    pub is_movie: bool,
    pub results: Vec<SyncPlatformResult>,
    /// Sanitized Bangumi diagnostic snapshot. `None` for records that succeeded
    /// or were already watched, so persisted history carries no extra weight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bangumi_diagnostic: Option<BangumiSyncDiagnostic>,
    /// Optional safe media-server playback metadata for local-only timelines
    /// and click-through back to the Emby / Jellyfin item page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback: Option<PlaybackMeta>,
}

impl SyncRecord {
    /// Whether any platform result in this record failed or partially failed.
    #[must_use]
    pub fn has_failure(&self) -> bool {
        self.results.iter().any(|r| r.outcome.is_failure_like())
    }

    /// Whether this record contains at least one actionable sync result or
    /// local playback metadata for the timeline.
    #[must_use]
    pub fn is_actionable(&self) -> bool {
        self.results.iter().any(|r| r.outcome.is_actionable())
            || self.playback.is_some()
    }

    /// Whether this record contains at least one newly marked or failed sync
    /// result. Local-only playback records always return `false` so they never
    /// emit sync desktop notifications.
    #[must_use]
    pub fn has_progress_or_failure(&self) -> bool {
        self.results
            .iter()
            .any(|r| r.outcome.is_progress_or_failure())
    }

    /// Base show/movie title without trailing season label.
    #[must_use]
    pub fn base_title(&self) -> &str {
        if !self.series_title.trim().is_empty() {
            self.series_title.trim()
        } else {
            self.title.trim()
        }
    }

    /// Highest display priority across this record's platform results.
    #[must_use]
    pub fn display_priority(&self) -> u8 {
        self.results
            .iter()
            .map(|r| r.outcome.display_priority())
            .min()
            .unwrap_or(3)
    }
}

/// Aggregated results from a single playback settlement batch (regular stop or
/// orphan session recovery). May contain multiple [`SyncRecord`] items when a
/// session spans multiple shows or seasons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBatchSummary {
    pub timestamp_ms: u64,
    pub items: Vec<SyncRecord>,
}

impl SyncBatchSummary {
    /// Remove any `NoOp` platform results and records that carry neither
    /// actionable sync results nor local playback metadata.
    #[must_use]
    pub fn retain_actionable(mut self) -> Self {
        for item in &mut self.items {
            item.results.retain(|r| r.outcome.is_actionable());
        }
        self.items
            .retain(|item| !item.results.is_empty() || item.playback.is_some());
        self
    }

    /// Whether this batch contains at least one failure or partial failure.
    #[must_use]
    pub fn has_failure(&self) -> bool {
        self.items.iter().any(SyncRecord::has_failure)
    }

    /// Whether this batch has any actionable result or local playback record.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.items.iter().any(SyncRecord::is_actionable)
    }

    /// Whether this batch has at least one newly marked progress or failure
    /// result (batches with only `AlreadyWatched` / `NoOp` / local-only
    /// playback return `false`).
    #[must_use]
    pub fn has_progress_or_failure(&self) -> bool {
        self.items.iter().any(SyncRecord::has_progress_or_failure)
    }
}

/// One aligned two-column row for clean native Windows Toast rendering (N3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastRow {
    /// Left muted column (`"Bangumi"`, `"Trakt"`, or `""` for consecutive
    /// Bangumi rows to avoid repeating the platform label).
    pub label: String,
    /// Right value column — concise and free of rough status symbols.
    pub value: String,
    pub is_failure: bool,
}

/// Rendered desktop notification (plain-text fallback + N3 structured fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedNotification {
    pub title: String,
    pub body: String,
    /// Clean two-column rows for native Windows WinRT `<group><subgroup>` XML.
    pub rows: Vec<ToastRow>,
    /// Muted bottom attribution footer (`placement="attribution"`).
    pub attribution: String,
    /// Stable WinRT notification group identifier for in-place replacement.
    pub dedup_group: String,
    /// Stable WinRT notification tag (≤ 16 ASCII chars) scoped to the batch's
    /// media identity so repeat notifications replace in place.
    pub dedup_tag: String,
}

/// Structured breakdown of newly watched vs. backfilled episodes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EpisodeSummaryParts {
    pub current_summary: String,
    pub backfill_summary: String,
    pub backfill_count: usize,
    pub backfill_single_segment: bool,
    pub combined_summary: String,
}

/// Build the Bangumi web page URL for a subject ID.
#[must_use]
pub fn bangumi_subject_url(subject_id: u64) -> String {
    format!("https://bgm.tv/subject/{subject_id}")
}

/// Build a Bangumi anime search fallback URL (`cat=2`, covering TV and movies)
/// when subject search fails before locking a specific `subject_id`.
///
/// Returns `None` for blank keywords or path segments such as `.` / `..` that
/// collapse or escape `/subject_search/`.
#[must_use]
pub fn bangumi_search_url(keyword: &str) -> Option<String> {
    let trimmed = keyword.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut url = url::Url::parse("https://bgm.tv/subject_search").ok()?;
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.push(trimmed);
    }
    let tail = url.path().strip_prefix("/subject_search/")?;
    if tail.is_empty() {
        return None;
    }
    url.set_query(Some("cat=2"));
    Some(url.into())
}

/// Build a direct Trakt web page URL using canonical `slug` (preferred) or
/// numeric `trakt` ID: `https://app.trakt.tv/{shows|movies}/{slug_or_id}`.
///
/// Returns `None` when neither canonical identifier is available — legacy
/// `/search/{provider}/{id}` web URLs 404 on `app.trakt.tv`.
#[must_use]
pub fn trakt_direct_url(
    ids: &etlp_sync::TraktIds,
    is_movie: bool,
) -> Option<String> {
    let section = if is_movie { "movies" } else { "shows" };
    if let Some(slug) =
        ids.slug.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        return Some(format!("https://app.trakt.tv/{section}/{slug}"));
    }
    ids.trakt
        .map(|id| format!("https://app.trakt.tv/{section}/{id}"))
}

/// Classify a [`etlp_sync::SyncError`] into a concise user-facing reason.
#[must_use]
pub fn classify_sync_error(err: &etlp_sync::SyncError) -> &'static str {
    match err {
        etlp_sync::SyncError::Unauthorized => "认证已过期",
        etlp_sync::SyncError::Http(e) if e.is_timeout() => "请求超时",
        etlp_sync::SyncError::Http(_) => "网络错误",
        etlp_sync::SyncError::Api { status, .. }
            if *status == 401 || *status == 403 =>
        {
            "认证已过期"
        }
        etlp_sync::SyncError::Api { status, .. } if *status == 404 => {
            "未匹配到条目（可加 ID 映射）"
        }
        etlp_sync::SyncError::Api { status, .. } if *status == 408 => {
            "请求超时"
        }
        etlp_sync::SyncError::Api { status, .. } if *status >= 500 => {
            "服务端错误"
        }
        etlp_sync::SyncError::Api { .. } => "请求失败",
        etlp_sync::SyncError::Json(_) => "响应解析失败",
        etlp_sync::SyncError::Io(_) => "本地读写失败",
        etlp_sync::SyncError::TokenNotFound { .. }
        | etlp_sync::SyncError::InvalidRefreshToken => "认证已过期",
        etlp_sync::SyncError::DeviceFlowTimeout => "请求超时",
        etlp_sync::SyncError::MissingField { .. } => "响应解析失败",
    }
}

/// Classify an upstream media-server error (e.g. Emby/Jellyfin series lookup)
/// into the same concise user-facing reason vocabulary as [`classify_sync_error`].
#[must_use]
pub fn classify_media_server_error(err: &etlp_net::NetError) -> &'static str {
    match err {
        etlp_net::NetError::Request { source, .. } if source.is_timeout() => {
            "请求超时"
        }
        etlp_net::NetError::Request { .. } => "网络错误",
        etlp_net::NetError::Decode { source, .. } if source.is_timeout() => {
            "请求超时"
        }
        etlp_net::NetError::Decode { .. } => "响应解析失败",
        etlp_net::NetError::Status { status, .. }
            if *status == 401 || *status == 403 =>
        {
            "认证已过期"
        }
        etlp_net::NetError::Status { status, .. } if *status == 404 => {
            REASON_MEDIA_SERVER_NOT_FOUND
        }
        etlp_net::NetError::Status { status, .. } if *status == 408 => {
            "请求超时"
        }
        etlp_net::NetError::Status { status, .. } if *status >= 500 => {
            "服务端错误"
        }
        etlp_net::NetError::Status { .. } | etlp_net::NetError::Build(_) => {
            "请求失败"
        }
    }
}

/// Return the standard concise reason when no Bangumi subject matched.
pub const REASON_UNMATCHED: &str = "未匹配到条目（可加 ID 映射）";

/// Return the standard concise reason when no Trakt item matched
/// (distinct from [`REASON_UNMATCHED`] because Trakt has no ID Mapping).
pub const REASON_TRAKT_UNMATCHED: &str = "未匹配到条目";

/// Return the standard concise reason when a media-server series lookup
/// returns HTTP 404 (distinct from [`REASON_UNMATCHED`] because adding a
/// Bangumi ID mapping cannot fix a missing media-server item).
pub const REASON_MEDIA_SERVER_NOT_FOUND: &str = "媒体服务器条目不存在";

/// Resolved three-tier language used by native shell copy and OS notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyLang {
    ZhHans,
    ZhHant,
    En,
}

impl NotifyLang {
    /// Resolve a locale tag (such as `"zh-CN"`, `"zh-TW"`, `"zh_HK.UTF-8"`,
    /// `"en"`, or `"ja"`) into the three-tier native language enum.
    #[must_use]
    pub fn from_locale_tag(tag: &str) -> Self {
        let primary = tag.split(':').next().unwrap_or(tag);
        let lower = primary.trim().to_ascii_lowercase().replace('_', "-");
        if lower.starts_with("zh") {
            let is_hant = lower.contains("-tw")
                || lower.contains("-hk")
                || lower.contains("-mo")
                || lower.contains("-hant");
            if is_hant { Self::ZhHant } else { Self::ZhHans }
        } else {
            Self::En
        }
    }

    #[must_use]
    pub const fn pick<T: Copy>(self, hans: T, hant: T, en: T) -> T {
        match self {
            Self::ZhHans => hans,
            Self::ZhHant => hant,
            Self::En => en,
        }
    }
}

/// Traditional Chinese and English display forms for the stored Chinese reason
/// vocabulary produced by [`classify_sync_error`],
/// [`classify_media_server_error`], and the `REASON_*` constants.
const REASON_TRANSLATIONS: &[(&str, &str, &str)] = &[
    ("认证已过期", "驗證已過期", "Authentication expired"),
    ("请求超时", "請求逾時", "Request timed out"),
    ("网络错误", "網路錯誤", "Network error"),
    (
        "未匹配到条目（可加 ID 映射）",
        "未符合任何條目（可新增 ID 對應）",
        "No matching item (add an ID mapping)",
    ),
    ("未匹配到条目", "未符合任何條目", "No matching item"),
    (
        "媒体服务器条目不存在",
        "媒體伺服器條目不存在",
        "Media server item not found",
    ),
    ("服务端错误", "伺服器錯誤", "Server error"),
    ("请求失败", "請求失敗", "Request failed"),
    ("响应解析失败", "回應解析失敗", "Failed to parse response"),
    ("本地读写失败", "本機讀寫失敗", "Local read/write failed"),
];

fn translate_reason_segment(
    segment: &str,
    lang: NotifyLang,
) -> Option<&'static str> {
    let trimmed = segment.trim();
    REASON_TRANSLATIONS
        .iter()
        .find(|(hans, _, _)| *hans == trimmed)
        .map(|(hans, hant, en)| lang.pick(*hans, *hant, *en))
}

/// Render a stored failure/partial reason for display without mutating the
/// persisted record. Simplified Chinese notifications keep the original
/// wording; Traditional Chinese and English notifications translate the known
/// reason vocabulary, including `" / "`-joined multi-reason strings.
fn display_reason(reason: &str, lang: NotifyLang) -> String {
    if lang == NotifyLang::ZhHans {
        return reason.to_owned();
    }
    if let Some(translated) = translate_reason_segment(reason, lang) {
        return translated.to_owned();
    }
    if reason.contains(" / ") {
        return reason
            .split(" / ")
            .map(|part| {
                translate_reason_segment(part, lang)
                    .unwrap_or_else(|| part.trim())
            })
            .collect::<Vec<_>>()
            .join(" / ");
    }
    reason.to_owned()
}

/// Compress positive episode indices into sorted, deduplicated range segments
/// (e.g. `[1, 2, 3, 5, 6]` → `["E1–E3", "E5–E6"]`).
fn episode_range_segments(indices: &[i64]) -> (Vec<String>, usize) {
    let mut nums: Vec<i64> =
        indices.iter().copied().filter(|&n| n > 0).collect();
    if nums.is_empty() {
        return (Vec::new(), 0);
    }
    nums.sort_unstable();
    nums.dedup();
    let total = nums.len();

    let Some(&first) = nums.first() else {
        return (Vec::new(), 0);
    };
    let mut segments = Vec::new();
    let mut start = first;
    let mut end = first;
    for &n in nums.iter().skip(1) {
        if n == end.saturating_add(1) {
            end = n;
        } else {
            segments.push(format_segment(start, end));
            start = n;
            end = n;
        }
    }
    segments.push(format_segment(start, end));
    (segments, total)
}

fn format_segment(start: i64, end: i64) -> String {
    if start == end {
        format!("E{start}")
    } else {
        format!("E{start}–E{end}")
    }
}

/// Format sorted, deduplicated positive episode indices with range compression.
#[must_use]
pub fn format_episode_ranges(indices: &[i64]) -> String {
    let (segments, _) = episode_range_segments(indices);
    segments.join(", ")
}

/// Maximum length of a full backfill segment list kept in Overview details.
/// Longer lists (including long multi-episode ranges) collapse to
/// `first-segment 等 N 集` so the platform row never squeezes the left title.
const MAX_FULL_BACKFILL_CHARS: usize = 28;

/// Format the backfill segment list for Overview details, truncating when there
/// are more than 6 segments OR the full text exceeds 28 characters AND the
/// truncated form is strictly shorter.
fn format_backfill_part(backfilled: &[i64]) -> (String, usize, bool) {
    let (segments, total) = episode_range_segments(backfilled);
    if segments.is_empty() {
        return (String::new(), 0, false);
    }
    let single_segment = segments.len() == 1;
    let full = segments.join(", ");
    if (segments.len() > 6 || full.chars().count() > MAX_FULL_BACKFILL_CHARS)
        && let Some(first_seg) = segments.first()
    {
        let short = format!("{first_seg} 等 {total} 集");
        if short.chars().count() < full.chars().count() {
            return (short, total, false);
        }
    }
    (full, total, single_segment)
}

/// Build structured current/backfill episode summaries using `+` notation
/// without parenthesized "补标" labels.
#[must_use]
pub fn build_episode_summary_parts(
    current: &[i64],
    backfilled: &[i64],
    is_movie: bool,
) -> EpisodeSummaryParts {
    let mut cur_nums: Vec<i64> =
        current.iter().copied().filter(|&n| n > 0).collect();
    cur_nums.sort_unstable();
    cur_nums.dedup();

    // Ensure episodes already shown as current do not repeat inside backfill.
    let bf_filtered: Vec<i64> = backfilled
        .iter()
        .copied()
        .filter(|&n| n > 0 && cur_nums.binary_search(&n).is_err())
        .collect();

    let mut current_summary = format_episode_ranges(&cur_nums);
    let (backfill_summary, backfill_count, backfill_single_segment) =
        format_backfill_part(&bf_filtered);

    if current_summary.is_empty() && backfill_summary.is_empty() && is_movie {
        current_summary = "电影".to_owned();
    }

    let combined_summary =
        match (current_summary.is_empty(), backfill_summary.is_empty()) {
            (false, false) => format!("{current_summary} +{backfill_summary}"),
            (false, true) => current_summary.clone(),
            (true, false) => format!("+{backfill_summary}"),
            (true, true) => String::new(),
        };

    EpisodeSummaryParts {
        current_summary,
        backfill_summary,
        backfill_count,
        backfill_single_segment,
        combined_summary,
    }
}

/// Format newly watched and backfilled episodes separately using `+` notation
/// (e.g. `E5–E6 +E2, E4`).
#[must_use]
pub fn format_episode_summary(
    current: &[i64],
    backfilled: &[i64],
    is_movie: bool,
) -> String {
    build_episode_summary_parts(current, backfilled, is_movie).combined_summary
}

fn format_toast_backfill(
    backfill_count: usize,
    lang: NotifyLang,
) -> Option<String> {
    if backfill_count == 0 {
        return None;
    }
    Some(match lang {
        NotifyLang::ZhHans => format!("· 回补 {backfill_count} 集"),
        NotifyLang::ZhHant => format!("· 回補 {backfill_count} 集"),
        NotifyLang::En => format!("· Backfill {backfill_count} eps"),
    })
}

fn format_display_current(current_summary: &str, lang: NotifyLang) -> String {
    if current_summary == "电影" {
        lang.pick("电影", "電影", "Movie").to_owned()
    } else {
        current_summary.to_owned()
    }
}

fn record_progress_segment(rec: &SyncRecord, lang: NotifyLang) -> String {
    let watched = format_display_current(rec.watched_summary.trim(), lang);
    if rec.is_movie {
        return if !watched.is_empty() {
            watched
        } else if rec.has_failure() {
            String::new()
        } else {
            lang.pick("电影", "電影", "Movie").to_owned()
        };
    }
    match (rec.season_label.as_deref(), watched.is_empty()) {
        (Some(season), false) => format!("{season} {watched}"),
        (Some(season), true) => {
            if rec.backfill_count > 0 && !rec.has_failure() {
                match lang {
                    NotifyLang::ZhHans => format!("{season}（历史回填）"),
                    NotifyLang::ZhHant => format!("{season}（歷史回補）"),
                    NotifyLang::En => format!("{season} (Backfill)"),
                }
            } else {
                season.to_owned()
            }
        }
        (None, false) => watched,
        (None, true) => {
            if rec.backfill_count > 0 && !rec.has_failure() {
                lang.pick("历史回填", "歷史回補", "Backfill").to_owned()
            } else {
                String::new()
            }
        }
    }
}

fn outcome_visible_under_mode(
    outcome: &SyncOutcome,
    mode: SyncNotifyMode,
) -> bool {
    match mode {
        SyncNotifyMode::Off => false,
        SyncNotifyMode::FailureOnly => outcome.is_failure_like(),
        SyncNotifyMode::All => outcome.is_actionable(),
    }
}

/// Maximum body lines rendered in a Windows desktop toast without truncation.
const MAX_TOAST_BODY_LINES: usize = 4;

struct ToastLineEntry {
    line: String,
    /// Clean N3 right-column value with no `✓`/`✗`/`✕`/`⚠` symbols.
    clean_value: String,
    priority: u8,
    is_failure: bool,
    backfill_count: usize,
}

fn format_clean_collapsed_bgm_value(
    collapsed: &[ToastLineEntry],
    all_collapsed: bool,
    lang: NotifyLang,
) -> String {
    let count = collapsed.len();
    let has_error = collapsed.iter().any(|e| e.is_failure);
    let total_eps: usize = collapsed
        .iter()
        .fold(0usize, |acc, e| acc.saturating_add(e.backfill_count));
    if has_error {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => format!("{count} 个条目（含异常）"),
            (NotifyLang::ZhHans, false) => {
                format!("另有 {count} 个条目（含异常）")
            }
            (NotifyLang::ZhHant, true) => format!("{count} 個條目（含異常）"),
            (NotifyLang::ZhHant, false) => {
                format!("另有 {count} 個條目（含異常）")
            }
            (NotifyLang::En, true) => format!("{count} subjects (with errors)"),
            (NotifyLang::En, false) => {
                format!("{count} more subjects (with errors)")
            }
        }
    } else if total_eps > 0 {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => {
                format!("{count} 个条目 · 回补 {total_eps} 集")
            }
            (NotifyLang::ZhHans, false) => {
                format!("另有 {count} 个条目 · 回补 {total_eps} 集")
            }
            (NotifyLang::ZhHant, true) => {
                format!("{count} 個條目 · 回補 {total_eps} 集")
            }
            (NotifyLang::ZhHant, false) => {
                format!("另有 {count} 個條目 · 回補 {total_eps} 集")
            }
            (NotifyLang::En, true) => {
                format!("{count} subjects · Backfill {total_eps} eps")
            }
            (NotifyLang::En, false) => {
                format!("{count} more subjects · Backfill {total_eps} eps")
            }
        }
    } else {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => format!("{count} 个条目已同步"),
            (NotifyLang::ZhHans, false) => format!("另有 {count} 个条目已同步"),
            (NotifyLang::ZhHant, true) => format!("{count} 個條目已同步"),
            (NotifyLang::ZhHant, false) => format!("另有 {count} 個條目已同步"),
            (NotifyLang::En, true) => format!("{count} subjects synced"),
            (NotifyLang::En, false) => format!("{count} more subjects synced"),
        }
    }
}

fn format_clean_collapsed_trakt_value(
    collapsed: &[ToastLineEntry],
    all_collapsed: bool,
    lang: NotifyLang,
) -> String {
    let count = collapsed.len();
    let has_error = collapsed.iter().any(|e| e.is_failure);
    if has_error {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => format!("{count} 项（含异常）"),
            (NotifyLang::ZhHans, false) => format!("另有 {count} 项（含异常）"),
            (NotifyLang::ZhHant, true) => format!("{count} 項（含異常）"),
            (NotifyLang::ZhHant, false) => format!("另有 {count} 項（含異常）"),
            (NotifyLang::En, true) => format!("{count} items (with errors)"),
            (NotifyLang::En, false) => {
                format!("{count} more items (with errors)")
            }
        }
    } else {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => format!("{count} 项已同步"),
            (NotifyLang::ZhHans, false) => format!("另有 {count} 项已同步"),
            (NotifyLang::ZhHant, true) => format!("{count} 項已同步"),
            (NotifyLang::ZhHant, false) => format!("另有 {count} 項已同步"),
            (NotifyLang::En, true) => format!("{count} items synced"),
            (NotifyLang::En, false) => format!("{count} more items synced"),
        }
    }
}

fn push_budgeted_rows(
    out: &mut Vec<ToastRow>,
    entries: &[ToastLineEntry],
    budget: usize,
    is_bgm: bool,
    lang: NotifyLang,
) {
    if budget == 0 || entries.is_empty() {
        return;
    }
    let platform_label = if is_bgm { "Bangumi" } else { "Trakt" };
    let mut emitted_for_platform = false;
    let mut push_one = |value: String, is_failure: bool| {
        let label = if emitted_for_platform {
            String::new()
        } else {
            emitted_for_platform = true;
            platform_label.to_owned()
        };
        out.push(ToastRow {
            label,
            value,
            is_failure,
        });
    };

    if entries.len() <= budget {
        for e in entries {
            push_one(e.clean_value.clone(), e.is_failure);
        }
        return;
    }
    if budget == 1 {
        let value = if is_bgm {
            format_clean_collapsed_bgm_value(entries, true, lang)
        } else {
            format_clean_collapsed_trakt_value(entries, true, lang)
        };
        let is_failure = entries.iter().any(|e| e.is_failure);
        push_one(value, is_failure);
        return;
    }
    let keep = budget - 1;
    for e in entries.iter().take(keep) {
        push_one(e.clean_value.clone(), e.is_failure);
    }
    if let Some(rest) = entries.get(keep..) {
        let value = if is_bgm {
            format_clean_collapsed_bgm_value(rest, false, lang)
        } else {
            format_clean_collapsed_trakt_value(rest, false, lang)
        };
        let is_failure = rest.iter().any(|e| e.is_failure);
        push_one(value, is_failure);
    }
}

/// Strip legacy plain-text platform prefix and rough status symbols (`✓`/`✗`/
/// `✕`/`⚠`) so N3 two-column rows stay clean and restrained.
fn strip_toast_prefix_and_symbols(line: &str, prefix: &str) -> String {
    let rest = line.strip_prefix(prefix).unwrap_or(line).trim_start();
    let rest = rest.trim_start_matches(['✓', '✗', '✕', '⚠']).trim_start();
    // Drop verbose parenthesized mapping hint suffix in clean Toast rows;
    // the Overview page already provides the inline mapping action.
    rest.replace("（可加 ID 映射）", "")
        .replace("（可新增 ID 對應）", "")
        .replace(" (add an ID mapping)", "")
        .trim()
        .to_owned()
}

/// Compute a short, deterministic WinRT `Tag` (≤ 16 ASCII chars) scoped to the
/// batch's media items so repeat notifications for the same show/item replace
/// in place without colliding across different shows.
fn build_toast_dedup_tag(
    active_records: &[(&SyncRecord, Vec<&SyncPlatformResult>)],
) -> String {
    let mut keys: Vec<String> = active_records
        .iter()
        .map(|(rec, _)| {
            if let Some(pb) = &rec.playback
                && let Some(id) =
                    pb.series_id.as_deref().or(pb.item_id.as_deref())
            {
                return format!(
                    "{}:{}:{}",
                    pb.server,
                    id,
                    rec.season_label.as_deref().unwrap_or("")
                );
            }
            format!(
                "{}:{}:{}",
                rec.base_title(),
                rec.season_label.as_deref().unwrap_or(""),
                rec.is_movie
            )
        })
        .collect();
    keys.sort();
    keys.dedup();
    // 64-bit FNV-1a over the sorted identity keys -> 12 lowercase hex chars.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for key in &keys {
        for &b in key.as_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let truncated = hash & 0x0000_ffff_ffff_ffff;
    format!("s-{truncated:012x}")
}

fn format_collapsed_bgm_summary(
    collapsed: &[ToastLineEntry],
    all_collapsed: bool,
    lang: NotifyLang,
) -> String {
    let count = collapsed.len();
    let has_error = collapsed.iter().any(|e| e.is_failure);
    let total_eps: usize = collapsed
        .iter()
        .fold(0usize, |acc, e| acc.saturating_add(e.backfill_count));
    if has_error {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => {
                format!("BGM ⚠ {count} 个条目（含异常）")
            }
            (NotifyLang::ZhHans, false) => {
                format!("BGM ⚠ 另有 {count} 个条目（含异常）")
            }
            (NotifyLang::ZhHant, true) => {
                format!("BGM ⚠ {count} 個條目（含異常）")
            }
            (NotifyLang::ZhHant, false) => {
                format!("BGM ⚠ 另有 {count} 個條目（含異常）")
            }
            (NotifyLang::En, true) => {
                format!("BGM ⚠ {count} subjects (with errors)")
            }
            (NotifyLang::En, false) => {
                format!("BGM ⚠ {count} more subjects (with errors)")
            }
        }
    } else if total_eps > 0 {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => {
                format!("BGM ✓ {count} 个条目 · 回补 {total_eps} 集")
            }
            (NotifyLang::ZhHans, false) => {
                format!("BGM ✓ 另有 {count} 个条目 · 回补 {total_eps} 集")
            }
            (NotifyLang::ZhHant, true) => {
                format!("BGM ✓ {count} 個條目 · 回補 {total_eps} 集")
            }
            (NotifyLang::ZhHant, false) => {
                format!("BGM ✓ 另有 {count} 個條目 · 回補 {total_eps} 集")
            }
            (NotifyLang::En, true) => {
                format!("BGM ✓ {count} subjects · Backfill {total_eps} eps")
            }
            (NotifyLang::En, false) => {
                format!(
                    "BGM ✓ {count} more subjects · Backfill {total_eps} eps"
                )
            }
        }
    } else {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => format!("BGM ✓ {count} 个条目"),
            (NotifyLang::ZhHans, false) => format!("BGM ✓ 另有 {count} 个条目"),
            (NotifyLang::ZhHant, true) => format!("BGM ✓ {count} 個條目"),
            (NotifyLang::ZhHant, false) => format!("BGM ✓ 另有 {count} 個條目"),
            (NotifyLang::En, true) => format!("BGM ✓ {count} subjects"),
            (NotifyLang::En, false) => format!("BGM ✓ {count} more subjects"),
        }
    }
}

fn format_collapsed_trakt_summary(
    collapsed: &[ToastLineEntry],
    all_collapsed: bool,
    lang: NotifyLang,
) -> String {
    let count = collapsed.len();
    let has_error = collapsed.iter().any(|e| e.is_failure);
    if has_error {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => {
                format!("Trakt ⚠ {count} 项（含异常）")
            }
            (NotifyLang::ZhHans, false) => {
                format!("Trakt ⚠ 另有 {count} 项（含异常）")
            }
            (NotifyLang::ZhHant, true) => {
                format!("Trakt ⚠ {count} 項（含異常）")
            }
            (NotifyLang::ZhHant, false) => {
                format!("Trakt ⚠ 另有 {count} 項（含異常）")
            }
            (NotifyLang::En, true) => {
                format!("Trakt ⚠ {count} items (with errors)")
            }
            (NotifyLang::En, false) => {
                format!("Trakt ⚠ {count} more items (with errors)")
            }
        }
    } else {
        match (lang, all_collapsed) {
            (NotifyLang::ZhHans, true) => format!("Trakt ✓ {count} 项"),
            (NotifyLang::ZhHans, false) => format!("Trakt ✓ 另有 {count} 项"),
            (NotifyLang::ZhHant, true) => format!("Trakt ✓ {count} 項"),
            (NotifyLang::ZhHant, false) => format!("Trakt ✓ 另有 {count} 項"),
            (NotifyLang::En, true) => format!("Trakt ✓ {count} items"),
            (NotifyLang::En, false) => format!("Trakt ✓ {count} more items"),
        }
    }
}

fn push_budgeted_lines(
    out: &mut Vec<String>,
    entries: &[ToastLineEntry],
    budget: usize,
    is_bgm: bool,
    lang: NotifyLang,
) {
    if budget == 0 || entries.is_empty() {
        return;
    }
    if entries.len() <= budget {
        for e in entries {
            out.push(e.line.clone());
        }
        return;
    }
    if budget == 1 {
        let summary = if is_bgm {
            format_collapsed_bgm_summary(entries, true, lang)
        } else {
            format_collapsed_trakt_summary(entries, true, lang)
        };
        out.push(summary);
        return;
    }
    let keep = budget - 1;
    for e in entries.iter().take(keep) {
        out.push(e.line.clone());
    }
    if let Some(rest) = entries.get(keep..) {
        let summary = if is_bgm {
            format_collapsed_bgm_summary(rest, false, lang)
        } else {
            format_collapsed_trakt_summary(rest, false, lang)
        };
        out.push(summary);
    }
}

/// Format a concise plain-text desktop notification (title + body) for `batch`
/// under `mode`, or return `None` when no desktop notification should be emitted.
///
/// Kept as a thin wrapper around [`format_notification_with_lang`] for callers
/// and tests that only distinguish Simplified Chinese vs English.
#[must_use]
pub fn format_notification(
    batch: &SyncBatchSummary,
    mode: SyncNotifyMode,
    chinese: bool,
) -> Option<FormattedNotification> {
    format_notification_with_lang(
        batch,
        mode,
        if chinese {
            NotifyLang::ZhHans
        } else {
            NotifyLang::En
        },
    )
}

/// Format a concise plain-text desktop notification (title + body) for `batch`
/// under `mode` in the requested three-tier [`NotifyLang`].
#[must_use]
pub fn format_notification_with_lang(
    batch: &SyncBatchSummary,
    mode: SyncNotifyMode,
    lang: NotifyLang,
) -> Option<FormattedNotification> {
    if mode == SyncNotifyMode::Off || !batch.has_progress_or_failure() {
        return None;
    }

    let active_records: Vec<(&SyncRecord, Vec<&SyncPlatformResult>)> = batch
        .items
        .iter()
        .filter_map(|rec| {
            let visible: Vec<&SyncPlatformResult> = rec
                .results
                .iter()
                .filter(|r| outcome_visible_under_mode(&r.outcome, mode))
                .collect();
            if visible.is_empty() {
                None
            } else {
                Some((rec, visible))
            }
        })
        .collect();

    if active_records.is_empty() {
        return None;
    }

    let is_error = active_records
        .iter()
        .any(|(_, res)| res.iter().any(|r| r.outcome.is_failure_like()));

    let mut distinct_titles: Vec<&str> = Vec::new();
    for (rec, _) in &active_records {
        let base = rec.base_title();
        if !base.is_empty() && !distinct_titles.contains(&base) {
            distinct_titles.push(base);
        }
    }
    let single_show = distinct_titles.len() == 1;

    let title = if single_show {
        let show = distinct_titles.first().copied().unwrap_or_default();
        let mut progress_segments: Vec<String> = Vec::new();
        for (rec, _) in &active_records {
            let seg = record_progress_segment(rec, lang);
            if !seg.is_empty() && !progress_segments.contains(&seg) {
                progress_segments.push(seg);
            }
        }
        let progress = progress_segments.join(" / ");
        if is_error {
            let prefix = lang.pick("同步异常", "同步異常", "Sync Error");
            if progress.is_empty() {
                format!("{prefix} · {show}")
            } else {
                format!("{prefix} · {show} {progress}")
            }
        } else if progress.is_empty() {
            show.to_owned()
        } else {
            format!("{show} · {progress}")
        }
    } else {
        let count = active_records.len();
        if is_error {
            match lang {
                NotifyLang::ZhHans => format!("同步异常 ({count} 项)"),
                NotifyLang::ZhHant => format!("同步異常 ({count} 項)"),
                NotifyLang::En => format!("Sync Error ({count} items)"),
            }
        } else {
            match lang {
                NotifyLang::ZhHans => format!("同步完成 ({count} 项)"),
                NotifyLang::ZhHant => format!("同步完成 ({count} 項)"),
                NotifyLang::En => format!("Sync Complete ({count} items)"),
            }
        }
    };

    let mut bgm_entries: Vec<ToastLineEntry> = Vec::new();
    let mut trakt_raw: Vec<(&SyncRecord, &SyncOutcome)> = Vec::new();

    for (rec, visible) in &active_records {
        let same_show_multi_season = !rec.is_movie
            && rec.season_label.is_some()
            && active_records.iter().any(|(other, _)| {
                !other.is_movie
                    && other.base_title() == rec.base_title()
                    && other.season_label != rec.season_label
            });
        for r in visible {
            match r.platform {
                SyncPlatform::Bangumi => {
                    if let Some(line) = format_bgm_toast_line(
                        rec,
                        &r.outcome,
                        single_show,
                        same_show_multi_season,
                        lang,
                    ) {
                        let clean_value =
                            strip_toast_prefix_and_symbols(&line, "BGM");
                        bgm_entries.push(ToastLineEntry {
                            line,
                            clean_value,
                            priority: r.outcome.display_priority(),
                            is_failure: r.outcome.is_failure_like(),
                            backfill_count: r.outcome.backfill_count(),
                        });
                    }
                }
                SyncPlatform::Trakt => {
                    trakt_raw.push((rec, &r.outcome));
                }
            }
        }
    }

    bgm_entries.sort_by_key(|e| e.priority);

    let can_merge_trakt = single_show
        && !trakt_raw.is_empty()
        && trakt_raw.iter().all(|(rec, o)| {
            !rec.is_movie
                && rec.season_label.is_some()
                && matches!(o, SyncOutcome::Succeeded { .. })
        });

    let mut trakt_entries: Vec<ToastLineEntry> = Vec::new();
    if can_merge_trakt {
        let mut entries: Vec<(String, String)> = Vec::new();
        let mut min_prio = 3u8;
        for (rec, outcome) in &trakt_raw {
            min_prio = min_prio.min(outcome.display_priority());
            if let SyncOutcome::Succeeded {
                target_title,
                current_summary,
                backfill_count,
                episodes_summary,
                ..
            } = outcome
            {
                let season = rec.season_label.as_deref().unwrap_or_default();
                let mut seg = season.to_owned();
                let cur = format_display_current(current_summary, lang);
                if !cur.is_empty() {
                    if !seg.is_empty() {
                        seg.push(' ');
                    }
                    seg.push_str(&cur);
                } else if *backfill_count == 0 && !episodes_summary.is_empty() {
                    if !seg.is_empty() {
                        seg.push(' ');
                    }
                    seg.push_str(&format_display_current(
                        episodes_summary,
                        lang,
                    ));
                }
                if let Some(bf) = format_toast_backfill(*backfill_count, lang) {
                    if !seg.is_empty() {
                        seg.push(' ');
                    }
                    seg.push_str(&bf);
                }
                if !seg.is_empty() {
                    let show = clean_trakt_toast_target_title(
                        target_title,
                        rec.base_title(),
                        rec.season_label.as_deref(),
                    );
                    entries.push((show, seg));
                }
            }
        }
        if !entries.is_empty() {
            let joined = entries
                .iter()
                .map(|(_, seg)| seg.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            let first_show = entries
                .first()
                .map(|(show, _)| show.as_str())
                .unwrap_or_default();
            let clean_value = if !first_show.is_empty()
                && entries.iter().all(|(show, _)| show == first_show)
            {
                format!("{first_show} {joined}")
            } else {
                entries
                    .iter()
                    .map(|(show, seg)| {
                        if show.is_empty() {
                            seg.clone()
                        } else {
                            format!("{show} {seg}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            trakt_entries.push(ToastLineEntry {
                line: format!("Trakt ✓ {joined}"),
                clean_value,
                priority: min_prio,
                is_failure: false,
                backfill_count: 0,
            });
        }
    } else {
        for (rec, outcome) in trakt_raw {
            if let Some((line, clean_value)) =
                format_trakt_toast_entry(rec, outcome, single_show, lang)
            {
                trakt_entries.push(ToastLineEntry {
                    line,
                    clean_value,
                    priority: outcome.display_priority(),
                    is_failure: outcome.is_failure_like(),
                    backfill_count: outcome.backfill_count(),
                });
            }
        }
        trakt_entries.sort_by_key(|e| e.priority);
    }

    let b = bgm_entries.len();
    let t = trakt_entries.len();
    let (bgm_budget, trakt_budget) = if b + t <= MAX_TOAST_BODY_LINES {
        (b, t)
    } else if b == 0 {
        (0, MAX_TOAST_BODY_LINES.min(t))
    } else if t == 0 {
        (MAX_TOAST_BODY_LINES.min(b), 0)
    } else {
        let tb = if b == 1 {
            t.min(MAX_TOAST_BODY_LINES - 1)
        } else {
            t.min(2)
        };
        let bb = (MAX_TOAST_BODY_LINES - tb).min(b);
        (bb, tb)
    };

    let mut lines: Vec<String> = Vec::with_capacity(MAX_TOAST_BODY_LINES);
    push_budgeted_lines(&mut lines, &bgm_entries, bgm_budget, true, lang);
    push_budgeted_lines(&mut lines, &trakt_entries, trakt_budget, false, lang);

    let mut rows: Vec<ToastRow> = Vec::with_capacity(MAX_TOAST_BODY_LINES);
    push_budgeted_rows(&mut rows, &bgm_entries, bgm_budget, true, lang);
    push_budgeted_rows(&mut rows, &trakt_entries, trakt_budget, false, lang);

    if lines.is_empty() {
        None
    } else {
        let has_success = active_records.iter().any(|(_, res)| {
            res.iter().any(|r| {
                matches!(
                    r.outcome,
                    SyncOutcome::Succeeded { .. }
                        | SyncOutcome::AlreadyWatched { .. }
                )
            })
        });
        let has_backfill = active_records.iter().any(|(rec, res)| {
            rec.backfill_count > 0
                || res.iter().any(|r| r.outcome.backfill_count() > 0)
        });
        let attribution = if is_error {
            if has_success {
                lang.pick(
                    "部分异常 · 点击查看轨迹",
                    "部分異常 · 點擊檢視軌跡",
                    "Partial issue · Click to view trail",
                )
            } else {
                lang.pick(
                    "同步异常 · 点击查看轨迹",
                    "同步異常 · 點擊檢視軌跡",
                    "Sync error · Click to view trail",
                )
            }
        } else if has_backfill {
            lang.pick(
                "同步完成 · 含历史回补",
                "同步完成 · 含歷史回補",
                "Sync complete · Includes backfill",
            )
        } else if rows.len() > 2 {
            lang.pick(
                "多条目同步完成",
                "多條目同步完成",
                "Multi-entry sync complete",
            )
        } else {
            lang.pick("同步完成", "同步完成", "Sync complete")
        }
        .to_owned();

        let dedup_tag = build_toast_dedup_tag(&active_records);
        Some(FormattedNotification {
            title,
            body: lines.join("\n"),
            rows,
            attribution,
            dedup_group: "kiseki-sync".to_owned(),
            dedup_tag,
        })
    }
}

fn format_bgm_toast_line(
    rec: &SyncRecord,
    outcome: &SyncOutcome,
    single_show: bool,
    same_show_multi_season: bool,
    lang: NotifyLang,
) -> Option<String> {
    let already_label = lang.pick("已看过", "已看過", "Already watched");
    match outcome {
        SyncOutcome::NoOp => None,
        SyncOutcome::Succeeded {
            target_title,
            current_summary,
            backfill_count,
            episodes_summary,
            ..
        } => {
            let mut text = format!("BGM ✓ {target_title}");
            if !rec.is_movie {
                let cur = format_display_current(current_summary, lang);
                if !cur.is_empty() {
                    text.push(' ');
                    text.push_str(&cur);
                } else if backfill_count == &0 && !episodes_summary.is_empty() {
                    text.push(' ');
                    text.push_str(&format_display_current(
                        episodes_summary,
                        lang,
                    ));
                }
                if let Some(bf) = format_toast_backfill(*backfill_count, lang) {
                    text.push(' ');
                    text.push_str(&bf);
                }
            }
            Some(text)
        }
        SyncOutcome::AlreadyWatched {
            target_title,
            current_summary,
            episodes_summary,
            ..
        } => {
            let cur = if rec.is_movie {
                String::new()
            } else if !current_summary.is_empty() {
                format_display_current(current_summary, lang)
            } else {
                format_display_current(episodes_summary, lang)
            };
            if cur.is_empty() {
                Some(format!("BGM ✓ {target_title} · {already_label}"))
            } else {
                Some(format!("BGM ✓ {target_title} {cur} · {already_label}"))
            }
        }
        SyncOutcome::Partial {
            target_title,
            current_summary,
            backfill_count,
            episodes_summary,
            reason,
            ..
        } => {
            let mut text = format!("BGM ⚠ {target_title}");
            if !rec.is_movie {
                let cur = format_display_current(current_summary, lang);
                if !cur.is_empty() {
                    text.push(' ');
                    text.push_str(&cur);
                } else if backfill_count == &0 && !episodes_summary.is_empty() {
                    text.push(' ');
                    text.push_str(&format_display_current(
                        episodes_summary,
                        lang,
                    ));
                }
                if let Some(bf) = format_toast_backfill(*backfill_count, lang) {
                    text.push(' ');
                    text.push_str(&bf);
                }
            }
            text.push_str(" · ");
            text.push_str(&display_reason(reason, lang));
            Some(text)
        }
        SyncOutcome::Failed {
            target_title,
            reason,
            ..
        } => {
            let reason = display_reason(reason, lang);
            let show_target = !single_show
                || same_show_multi_season
                || (!target_title.is_empty()
                    && target_title.as_str() != rec.title.as_str()
                    && target_title.as_str() != rec.base_title());
            if show_target {
                let is_generic_title = target_title.is_empty()
                    || target_title.as_str() == rec.base_title()
                    || target_title.as_str() == rec.title.as_str();
                if is_generic_title {
                    let label = if single_show {
                        rec.season_label
                            .as_deref()
                            .filter(|_| !rec.is_movie)
                            .unwrap_or(target_title.as_str())
                    } else if !rec.title.is_empty() {
                        rec.title.as_str()
                    } else {
                        target_title.as_str()
                    };
                    if label.is_empty() {
                        Some(format!("BGM ✗ {reason}"))
                    } else {
                        Some(format!("BGM ✗ {label} · {reason}"))
                    }
                } else if same_show_multi_season
                    && let Some(season) =
                        rec.season_label.as_deref().filter(|_| !rec.is_movie)
                    && !target_title.split_whitespace().any(|t| t == season)
                {
                    Some(format!("BGM ✗ {target_title} {season} · {reason}"))
                } else {
                    Some(format!("BGM ✗ {target_title} · {reason}"))
                }
            } else {
                Some(format!("BGM ✗ {reason}"))
            }
        }
    }
}

fn normalize_trakt_char(ch: char) -> char {
    let code = u32::from(ch);
    if (0xFF01..=0xFF5E).contains(&code) {
        match char::from_u32(code - 0xFEE0) {
            Some(mapped) => mapped,
            None => ch,
        }
    } else if ch == '\u{3000}' {
        ' '
    } else {
        ch
    }
}

fn normalize_trakt_width(raw: &str) -> String {
    raw.chars().map(normalize_trakt_char).collect()
}

fn strip_outer_bracket_chars(s: &str) -> Option<&str> {
    let mut chars = s.chars();
    let first = chars.next()?;
    let last = chars.next_back()?;
    let expected = match first {
        '(' => ')',
        '[' => ']',
        '【' => '】',
        _ => return None,
    };
    if last != expected {
        return None;
    }
    let end = s.len().checked_sub(last.len_utf8())?;
    if first.len_utf8() >= end {
        return None;
    }
    s.get(first.len_utf8()..end)
}

/// Canonical season key: ASCII/fullwidth-insensitive, whitespace-insensitive,
/// case-insensitive, zero-padding-insensitive, and bracket-insensitive
/// (`S1`, `s01`, `Season 1`, `Ｓ１`, `(S1)` all normalize to `s1`).
fn canonical_trakt_season(raw: &str) -> String {
    let compact: String = normalize_trakt_width(raw)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let compact = strip_outer_bracket_chars(&compact)
        .map(str::to_owned)
        .unwrap_or(compact);
    if compact.is_empty() {
        return String::new();
    }
    let digits = compact
        .strip_prefix("season")
        .or_else(|| compact.strip_prefix('s'))
        .map(str::to_owned);
    let Some(digits) = digits else {
        return compact;
    };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
        return compact;
    }
    let trimmed = digits.trim_start_matches('0');
    let normalized = if trimmed.is_empty() { "0" } else { trimmed };
    format!("s{normalized}")
}

fn closing_trakt_bracket(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '【' => Some('】'),
        _ => None,
    }
}

fn is_trakt_trailing_punct(ch: char) -> bool {
    matches!(
        ch,
        ':' | '：'
            | '!'
            | '！'
            | ','
            | '，'
            | '.'
            | '。'
            | ';'
            | '；'
            | '-'
            | '–'
            | '—'
    )
}

fn is_trakt_dangling_separator(token: &str) -> bool {
    !token.is_empty()
        && token.chars().all(|ch| {
            matches!(ch, '-' | '－' | '–' | '—' | ':' | '：' | '/' | '·' | '|')
        })
}

fn trim_trakt_dangling_trailing_sep(token: &str) -> &str {
    token.trim_end_matches([':', '：', '-', '－', '–', '—'])
}

/// Match a bracket-wrapped season designator starting anywhere in
/// `tokens[start]` (for example `Show(S1)`, `Show(S1`, `1)`, `Show( S1 )`,
/// `Show(Sub(S1))`, or `Show(S1):`), optionally closing in a later token.
///
/// Tracks matching bracket depth so nested brackets like `Show(Sub(S1))`
/// match only the inner `(S1)`, and preserves trailing punctuation or outer
/// closing brackets immediately after the matched closer.
/// Returns `(prefix, suffix, end_token_index)`.
fn bracket_season_match(
    tokens: &[&str],
    start: usize,
    target: &str,
) -> Option<(String, String, usize)> {
    let token = *tokens.get(start)?;
    let original_chars: Vec<char> = token.chars().collect();
    let normalized_chars: Vec<char> = original_chars
        .iter()
        .map(|&ch| normalize_trakt_char(ch))
        .collect();
    for (open_pos, open_norm) in normalized_chars.iter().copied().enumerate() {
        let Some(close) = closing_trakt_bracket(open_norm) else {
            continue;
        };
        let mut depth = 0usize;
        let mut end = start;
        let mut matched_close: Option<(usize, usize)> = None;
        while let Some(candidate) = tokens.get(end).copied() {
            let start_char = if end == start {
                open_pos.saturating_add(1)
            } else {
                0
            };
            for (pos, ch) in candidate.chars().enumerate().skip(start_char) {
                let norm = normalize_trakt_char(ch);
                if norm == open_norm {
                    depth = depth.saturating_add(1);
                } else if norm == close {
                    if depth == 0 {
                        matched_close = Some((end, pos));
                        break;
                    }
                    depth = depth.saturating_sub(1);
                }
            }
            if matched_close.is_some() {
                break;
            }
            end = end.saturating_add(1);
        }
        let Some((close_tok, close_pos)) = matched_close else {
            continue;
        };
        let close_chars: Vec<char> = tokens
            .get(close_tok)
            .copied()
            .unwrap_or_default()
            .chars()
            .collect();
        let suffix: String = close_chars
            .iter()
            .skip(close_pos.saturating_add(1))
            .copied()
            .collect();
        let valid_suffix = suffix.is_empty()
            || suffix.chars().all(|ch| {
                let norm = normalize_trakt_char(ch);
                matches!(norm, ')' | ']' | '】')
                    || is_trakt_trailing_punct(norm)
            });
        if !valid_suffix {
            continue;
        }
        let inner = if close_tok == start {
            let inner_len =
                close_pos.saturating_sub(open_pos.saturating_add(1));
            if inner_len == 0 {
                String::new()
            } else {
                original_chars
                    .iter()
                    .skip(open_pos.saturating_add(1))
                    .take(inner_len)
                    .copied()
                    .collect()
            }
        } else {
            let mut parts: Vec<String> = Vec::new();
            let first_rest: String = original_chars
                .iter()
                .skip(open_pos.saturating_add(1))
                .copied()
                .collect();
            if !first_rest.is_empty() {
                parts.push(first_rest);
            }
            let mut middle = start.saturating_add(1);
            while middle < close_tok {
                if let Some(part) = tokens.get(middle).copied()
                    && !part.is_empty()
                {
                    parts.push(part.to_owned());
                }
                middle = middle.saturating_add(1);
            }
            let last_prefix: String =
                close_chars.iter().take(close_pos).copied().collect();
            if !last_prefix.is_empty() {
                parts.push(last_prefix);
            }
            parts.join(" ")
        };
        if !inner.is_empty() && canonical_trakt_season(&inner) == target {
            let prefix: String =
                original_chars.iter().take(open_pos).copied().collect();
            return Some((prefix, suffix, close_tok));
        }
    }
    None
}

fn strip_trakt_season_designators(
    raw: &str,
    target_season: Option<&str>,
) -> (String, bool) {
    let Some(target) = target_season.filter(|target| !target.is_empty()) else {
        return (raw.trim().to_owned(), false);
    };
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    let mut kept: Vec<String> = Vec::with_capacity(tokens.len());
    let mut removed = false;
    // Only clean leading separators when the designator itself was removed
    // from the start of the title (e.g. `S1 - Show` -> `Show`), never an
    // original leading separator elsewhere (`- Show S1` keeps `- Show`).
    let mut removed_leading_designator = false;
    // Whether the final kept token still abuts a trailing designator that
    // was removed, so only then should its dangling trailing punctuation be
    // trimmed (e.g. `Show: S1` -> `Show`, but `Show S1 Part:` keeps `Part:`).
    let mut trim_after_removal = false;
    let mut index = 0usize;
    while let Some(token) = tokens.get(index).copied() {
        if let Some((prefix, suffix, end)) =
            bracket_season_match(&tokens, index, target)
        {
            removed = true;
            trim_after_removal = true;
            if prefix.is_empty() && kept.is_empty() {
                removed_leading_designator = true;
            }
            if !prefix.is_empty() {
                kept.push(format!("{prefix}{suffix}"));
            } else if !suffix.is_empty() {
                // Drop any dangling separator immediately before the removed
                // group so punctuation/closing brackets never glue onto it
                // (`Show - (S1): Subtitle` -> `Show: Subtitle`,
                // `Show (Part 1 - (S1))` -> `Show (Part 1)`).
                while kept
                    .last()
                    .is_some_and(|tok| is_trakt_dangling_separator(tok))
                {
                    let _ = kept.pop();
                }
                if let Some(last) = kept.last_mut() {
                    // Outer closing brackets / trailing punctuation that sat
                    // immediately after the removed group belong to the
                    // previous kept token, e.g. `Show (Sub (S1))` -> `Show (Sub)`
                    // and `Show (S1): Subtitle` -> `Show: Subtitle`.
                    last.push_str(&suffix);
                }
            }
            index = end.saturating_add(1);
            continue;
        }
        if canonical_trakt_season(token) == target {
            removed = true;
            trim_after_removal = true;
            if kept.is_empty() {
                removed_leading_designator = true;
            }
            index = index.saturating_add(1);
            continue;
        }
        let normalized_token =
            normalize_trakt_width(token).to_ascii_lowercase();
        if (normalized_token == "season" || normalized_token == "s")
            && let Some(next) = tokens.get(index.saturating_add(1)).copied()
        {
            let combined = format!("{token} {next}");
            if canonical_trakt_season(&combined) == target {
                removed = true;
                trim_after_removal = true;
                if kept.is_empty() {
                    removed_leading_designator = true;
                }
                index = index.saturating_add(2);
                continue;
            }
        }
        if !is_trakt_dangling_separator(token) {
            trim_after_removal = false;
        }
        kept.push(token.to_owned());
        index = index.saturating_add(1);
    }
    if removed {
        if removed_leading_designator {
            let leading = kept
                .iter()
                .take_while(|tok| is_trakt_dangling_separator(tok))
                .count();
            kept.drain(..leading);
        }
        while kept
            .last()
            .is_some_and(|tok| is_trakt_dangling_separator(tok))
        {
            let _ = kept.pop();
        }
        if trim_after_removal && let Some(last) = kept.last_mut() {
            let trimmed = trim_trakt_dangling_trailing_sep(last);
            if trimmed.len() != last.len() {
                *last = trimmed.to_owned();
                if last.is_empty() {
                    let _ = kept.pop();
                }
            }
        }
    }
    (kept.join(" "), removed)
}

fn has_trakt_season_designator(raw: &str, season_label: &str) -> bool {
    let target = canonical_trakt_season(season_label);
    if target.is_empty() {
        return false;
    }
    strip_trakt_season_designators(raw, Some(&target)).1
}

fn is_single_wrapped_bracket_group(s: &str) -> bool {
    let mut chars = s.chars().map(normalize_trakt_char);
    let Some(open) = chars.next() else {
        return false;
    };
    let Some(close) = closing_trakt_bracket(open) else {
        return false;
    };
    let mut depth = 0usize;
    let mut inner_non_empty = false;
    while let Some(ch) = chars.next() {
        if ch == open {
            depth = depth.saturating_add(1);
            inner_non_empty = true;
        } else if ch == close {
            if depth == 0 {
                // True only when the matching closer is the very last char.
                return inner_non_empty && chars.next().is_none();
            }
            depth = depth.saturating_sub(1);
        } else {
            inner_non_empty = true;
        }
    }
    false
}

/// Normalize a Trakt target title for clean N3 rows, dropping a season token
/// already embedded in the title because the season is appended separately.
/// Falls back to the cleaned fallback title when the target was season-only
/// (or stripped down to a standalone parenthesized qualifier like `(2024)`).
fn clean_trakt_toast_target_title(
    target_title: &str,
    fallback_title: &str,
    season_label: Option<&str>,
) -> String {
    let target = season_label
        .map(str::trim)
        .filter(|season| !season.is_empty())
        .map(canonical_trakt_season)
        .filter(|season| !season.is_empty());
    let (cleaned, removed) =
        strip_trakt_season_designators(target_title, target.as_deref());
    let only_bracketed_qualifier =
        removed && is_single_wrapped_bracket_group(&cleaned);
    if !cleaned.is_empty() && !only_bracketed_qualifier {
        return cleaned;
    }
    let (fallback, _) =
        strip_trakt_season_designators(fallback_title, target.as_deref());
    if !fallback.is_empty() {
        fallback
    } else {
        cleaned
    }
}

fn is_generic_movie_token(token: &str) -> bool {
    matches!(token.trim(), "电影" | "電影" | "Movie")
}

/// Format a non-merged Trakt toast entry returning `(plain_line, clean_value)`.
///
/// Builds `clean_value` directly from structured outcome fields rather than
/// reverse-parsing `plain_line`, avoiding title/episode collisions (e.g.
/// `Movie 43` or a show titled `E1`) and missing movie titles on empty or
/// backfill-only summaries. Failure-like outcomes keep concise stripped
/// reasons consistent with existing toast formatting.
fn format_trakt_toast_entry(
    rec: &SyncRecord,
    outcome: &SyncOutcome,
    single_show: bool,
    lang: NotifyLang,
) -> Option<(String, String)> {
    let scope_prefix = |target_title: &str| -> String {
        if !single_show {
            let title = target_title.trim();
            if rec.is_movie || title.is_empty() {
                return title.to_owned();
            }
            // Trakt target titles are clean series names; multi-show batches
            // still need the season to distinguish records from one show.
            if let Some(season) = rec.season_label.as_deref()
                && !has_trakt_season_designator(title, season)
            {
                return format!("{title} {season}");
            }
            return title.to_owned();
        }
        if rec.is_movie {
            String::new()
        } else if let Some(season) = rec.season_label.as_deref() {
            season.to_owned()
        } else {
            String::new()
        }
    };

    let clean_non_failure = |target_title: &str,
                             cur_or_eps: &str,
                             backfill: Option<&str>,
                             already_label: Option<&str>,
                             fallback_line: &str|
     -> String {
        let show = clean_trakt_toast_target_title(
            target_title,
            rec.base_title(),
            rec.season_label.as_deref(),
        );
        let show_ref = if show.is_empty() {
            None
        } else {
            Some(show.as_str())
        };
        if rec.is_movie {
            let Some(title) = show_ref else {
                let stripped =
                    strip_toast_prefix_and_symbols(fallback_line, "Trakt");
                return if stripped.is_empty() {
                    lang.pick("已同步", "已同步", "Synced").to_owned()
                } else {
                    stripped
                };
            };
            let mut parts: Vec<&str> = vec![title];
            if !cur_or_eps.is_empty() && !is_generic_movie_token(cur_or_eps) {
                parts.push(cur_or_eps);
            }
            if let Some(bf) = backfill
                && !bf.is_empty()
            {
                parts.push(bf);
            }
            let head = parts.join(" ");
            return if let Some(already) = already_label {
                format!("{head} · {already}")
            } else {
                head
            };
        }
        let mut parts: Vec<&str> = Vec::new();
        if let Some(title) = show_ref {
            parts.push(title);
        }
        if let Some(season) = rec
            .season_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(season);
        }
        if !cur_or_eps.is_empty() {
            parts.push(cur_or_eps);
        }
        if let Some(bf) = backfill
            && !bf.is_empty()
        {
            parts.push(bf);
        }
        let head = parts.join(" ");
        if head.is_empty() {
            if let Some(already) = already_label {
                already.to_owned()
            } else {
                lang.pick("已同步", "已同步", "Synced").to_owned()
            }
        } else if let Some(already) = already_label {
            format!("{head} · {already}")
        } else {
            head
        }
    };

    match outcome {
        SyncOutcome::NoOp => None,
        SyncOutcome::Succeeded {
            target_title,
            current_summary,
            backfill_count,
            episodes_summary,
            ..
        } => {
            let mut parts: Vec<String> = Vec::new();
            let prefix = scope_prefix(target_title);
            if !prefix.is_empty() {
                parts.push(prefix);
            }
            let cur = format_display_current(current_summary, lang);
            let cur_or_eps = if !cur.is_empty() {
                cur
            } else if *backfill_count == 0 && !episodes_summary.is_empty() {
                format_display_current(episodes_summary, lang)
            } else {
                String::new()
            };
            if !cur_or_eps.is_empty() {
                parts.push(cur_or_eps.clone());
            }
            let bf = format_toast_backfill(*backfill_count, lang);
            if let Some(bf_str) = bf.as_deref() {
                parts.push(bf_str.to_owned());
            }
            let line = if parts.is_empty() {
                "Trakt ✓".to_owned()
            } else {
                format!("Trakt ✓ {}", parts.join(" "))
            };
            let clean_value = clean_non_failure(
                target_title,
                &cur_or_eps,
                bf.as_deref(),
                None,
                &line,
            );
            Some((line, clean_value))
        }
        SyncOutcome::AlreadyWatched {
            target_title,
            current_summary,
            episodes_summary,
            ..
        } => {
            let already_label =
                lang.pick("已看过", "已看過", "Already watched");
            let prefix = scope_prefix(target_title);
            let cur = if !current_summary.is_empty() {
                format_display_current(current_summary, lang)
            } else {
                format_display_current(episodes_summary, lang)
            };
            let mut parts = Vec::new();
            if !prefix.is_empty() {
                parts.push(prefix);
            }
            if !cur.is_empty() {
                parts.push(cur.clone());
            }
            let line = if parts.is_empty() {
                format!("Trakt ✓ {already_label}")
            } else {
                format!("Trakt ✓ {} · {already_label}", parts.join(" "))
            };
            let clean_value = clean_non_failure(
                target_title,
                &cur,
                None,
                Some(already_label),
                &line,
            );
            Some((line, clean_value))
        }
        SyncOutcome::Partial {
            target_title,
            current_summary,
            backfill_count,
            episodes_summary,
            reason,
            ..
        } => {
            let reason = display_reason(reason, lang);
            let mut parts = Vec::new();
            let prefix = scope_prefix(target_title);
            if !prefix.is_empty() {
                parts.push(prefix);
            }
            let cur = format_display_current(current_summary, lang);
            if !cur.is_empty() {
                parts.push(cur);
            } else if *backfill_count == 0 && !episodes_summary.is_empty() {
                parts.push(format_display_current(episodes_summary, lang));
            }
            if let Some(bf) = format_toast_backfill(*backfill_count, lang) {
                parts.push(bf);
            }
            let line = if parts.is_empty() {
                format!("Trakt ⚠ {reason}")
            } else {
                format!("Trakt ⚠ {} · {reason}", parts.join(" "))
            };
            let clean_value = strip_toast_prefix_and_symbols(&line, "Trakt");
            Some((line, clean_value))
        }
        SyncOutcome::Failed {
            target_title,
            reason,
            ..
        } => {
            let reason = display_reason(reason, lang);
            let prefix = if !single_show && target_title.trim().is_empty() {
                rec.season_label
                    .as_deref()
                    .filter(|_| !rec.is_movie)
                    .unwrap_or_default()
                    .to_owned()
            } else {
                scope_prefix(target_title)
            };
            let line = if prefix.is_empty() {
                format!("Trakt ✗ {reason}")
            } else {
                format!("Trakt ✗ {prefix} · {reason}")
            };
            let clean_value = strip_toast_prefix_and_symbols(&line, "Trakt");
            Some((line, clean_value))
        }
    }
}

#[cfg(test)]
fn format_trakt_toast_line(
    rec: &SyncRecord,
    outcome: &SyncOutcome,
    single_show: bool,
    chinese: bool,
) -> Option<String> {
    format_trakt_toast_entry(
        rec,
        outcome,
        single_show,
        if chinese {
            NotifyLang::ZhHans
        } else {
            NotifyLang::En
        },
    )
    .map(|(line, _)| line)
}

/// Extract clean base media title without season suffix.
///
/// Prefers `series_name`; when absent, strips any `|` filename suffix carried
/// by `media_title` (aligned with movie title normalization).
#[must_use]
pub fn media_base_title(series_name: &str, media_title: &str) -> String {
    let series = series_name.trim();
    if !series.is_empty() {
        return series.to_owned();
    }
    let media = media_title.trim();
    let head = media.split('|').next().unwrap_or(media).trim();
    if head.is_empty() {
        media.to_owned()
    } else {
        head.to_owned()
    }
}

/// Format an optional season number as `"S{n}"`.
#[must_use]
pub fn format_season_tag(
    season_number: Option<i64>,
    is_movie: bool,
) -> Option<String> {
    if is_movie {
        return None;
    }
    season_number.filter(|&s| s >= 0).map(|s| format!("S{s}"))
}

/// Build a concise display title for a series/episode entry.
#[must_use]
pub fn media_entry_title(
    series_name: &str,
    media_title: &str,
    season_number: Option<i64>,
    is_movie: bool,
) -> String {
    let base = media_base_title(series_name, media_title);
    if let Some(s) = format_season_tag(season_number, is_movie) {
        format!("{base} {s}")
    } else {
        base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_succeeded(
        target_title: &str,
        current: &[i64],
        backfill: &[i64],
        is_movie: bool,
        url: Option<&str>,
    ) -> SyncOutcome {
        let parts = build_episode_summary_parts(current, backfill, is_movie);
        SyncOutcome::Succeeded {
            target_title: target_title.to_owned(),
            current_summary: parts.current_summary,
            backfill_summary: parts.backfill_summary,
            backfill_count: parts.backfill_count,
            backfill_single_segment: parts.backfill_single_segment,
            episodes_summary: parts.combined_summary,
            url: url.map(str::to_owned),
        }
    }

    fn sample_batch(
        bangumi: SyncOutcome,
        trakt: SyncOutcome,
    ) -> SyncBatchSummary {
        SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 1,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 1,
                title: "药屋少女的呢喃 S1".to_owned(),
                series_title: "药屋少女的呢喃".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E5".to_owned(),
                backfill_count: bangumi
                    .backfill_count()
                    .max(trakt.backfill_count()),
                is_movie: false,
                results: vec![
                    SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: bangumi,
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: trakt,
                    },
                ],
            }],
        }
    }

    #[test]
    fn episode_ranges_compress_and_deduplicate() {
        assert_eq!(
            format_episode_ranges(&[6, 5, 3, 2, 1, 5, 0, -1]),
            "E1–E3, E5–E6"
        );
        assert_eq!(format_episode_ranges(&[1, 3, 5]), "E1, E3, E5");
        assert_eq!(format_episode_ranges(&[]), "");
    }

    #[test]
    fn episode_summary_separates_current_and_backfill_with_plus() {
        assert_eq!(
            format_episode_summary(&[5, 6], &[2, 4, 5], false),
            "E5–E6 +E2, E4"
        );
        assert_eq!(format_episode_summary(&[5], &[], false), "E5");
        assert_eq!(format_episode_summary(&[], &[2, 4], false), "+E2, E4");
        assert_eq!(format_episode_summary(&[], &[], true), "电影");
    }

    #[test]
    fn episode_summary_truncates_backfill_over_six_segments_or_28_chars() {
        let four = build_episode_summary_parts(&[9], &[1, 3, 5, 7], false);
        assert_eq!(four.backfill_summary, "E1, E3, E5, E7");
        assert_eq!(four.backfill_count, 4);
        assert!(!four.backfill_single_segment);
        assert_eq!(four.combined_summary, "E9 +E1, E3, E5, E7");

        let six = build_episode_summary_parts(
            &[20],
            &[1, 2, 3, 4, 6, 8, 10, 12, 14],
            false,
        );
        assert_eq!(six.backfill_summary, "E1–E4, E6, E8, E10, E12, E14");
        assert_eq!(six.backfill_count, 9);
        assert!(!six.backfill_single_segment);

        let long_four = build_episode_summary_parts(
            &[20],
            &[1, 2, 4, 5, 7, 8, 10, 11],
            false,
        );
        assert_eq!(long_four.backfill_summary, "E1–E2, E4–E5, E7–E8, E10–E11");
        assert_eq!(long_four.backfill_count, 8);
        assert!(!long_four.backfill_single_segment);

        let long_five = build_episode_summary_parts(
            &[20],
            &[1, 2, 3, 5, 6, 7, 9, 10, 11, 13, 14, 15, 17, 18, 19],
            false,
        );
        assert_eq!(long_five.backfill_summary, "E1–E3 等 15 集");
        assert_eq!(long_five.backfill_count, 15);
        assert!(!long_five.backfill_single_segment);

        let seven =
            build_episode_summary_parts(&[15], &[1, 3, 5, 7, 9, 11, 13], false);
        assert_eq!(seven.current_summary, "E15");
        assert_eq!(seven.backfill_summary, "E1 等 7 集");
        assert_eq!(seven.backfill_count, 7);
        assert!(!seven.backfill_single_segment);
        assert_eq!(seven.combined_summary, "E15 +E1 等 7 集");

        let single = build_episode_summary_parts(&[7], &[2, 3, 4, 5], false);
        assert_eq!(single.backfill_summary, "E2–E5");
        assert_eq!(single.backfill_count, 4);
        assert!(single.backfill_single_segment);
    }

    #[test]
    fn trakt_direct_url_prefers_slug_then_trakt_id() {
        let both = etlp_sync::TraktIds {
            trakt: Some(202569),
            slug: Some("the-apothecary-diaries".to_owned()),
            tmdb: Some(211089),
            tvdb: Some(430000),
            imdb: Some("tt26743760".to_owned()),
        };
        assert_eq!(
            trakt_direct_url(&both, false).as_deref(),
            Some("https://app.trakt.tv/shows/the-apothecary-diaries")
        );

        let id_only = etlp_sync::TraktIds {
            trakt: Some(202569),
            slug: None,
            tmdb: Some(211089),
            tvdb: None,
            imdb: None,
        };
        assert_eq!(
            trakt_direct_url(&id_only, true).as_deref(),
            Some("https://app.trakt.tv/movies/202569")
        );

        let external_only = etlp_sync::TraktIds {
            trakt: None,
            slug: None,
            tmdb: Some(302020),
            tvdb: Some(123),
            imdb: Some("tt123".to_owned()),
        };
        assert_eq!(trakt_direct_url(&external_only, false), None);
    }

    #[test]
    fn notification_keeps_episode_number_and_formats_all_scenarios() {
        // 1. Single episode normal
        let normal = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 1,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 1,
                title: "铁旅！邂逅铁道少女 S1".to_owned(),
                series_title: "铁旅！邂逅铁道少女".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E1".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![
                    SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: mk_succeeded(
                            "铁旅！meet with 铁道少女",
                            &[1],
                            &[],
                            false,
                            Some("https://bgm.tv/subject/590553"),
                        ),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded(
                            "铁旅！邂逅铁道少女 S1",
                            &[1],
                            &[],
                            false,
                            Some("https://app.trakt.tv/shows/300891"),
                        ),
                    },
                ],
            }],
        };
        let n = format_notification(&normal, SyncNotifyMode::All, true);
        assert_eq!(
            n.map(|x| (x.title, x.body)),
            Some((
                "铁旅！邂逅铁道少女 · S1 E1".to_owned(),
                "BGM ✓ 铁旅！meet with 铁道少女 E1\nTrakt ✓ S1 E1".to_owned(),
            ))
        );

        // 2. Bangumi AlreadyWatched + Trakt Succeeded
        let already_bgm = SyncOutcome::AlreadyWatched {
            target_title: "药屋少女的呢喃".to_owned(),
            current_summary: "E7–E8".to_owned(),
            episodes_summary: "E7–E8".to_owned(),
            url: Some("https://bgm.tv/subject/420628".to_owned()),
        };
        let trakt_ok = mk_succeeded(
            "药屋少女的呢喃 S1",
            &[7, 8],
            &[],
            false,
            Some("https://app.trakt.tv/shows/the-apothecary-diaries"),
        );
        let mixed_already = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 2,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 1,
                title: "药屋少女的呢喃 S1".to_owned(),
                series_title: "药屋少女的呢喃".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E7–E8".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![
                    SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: already_bgm.clone(),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: trakt_ok,
                    },
                ],
            }],
        };
        let n2 = format_notification(&mixed_already, SyncNotifyMode::All, true);
        assert_eq!(
            n2.map(|x| (x.title, x.body)),
            Some((
                "药屋少女的呢喃 · S1 E7–E8".to_owned(),
                "BGM ✓ 药屋少女的呢喃 E7–E8 · 已看过\nTrakt ✓ S1 E7–E8"
                    .to_owned(),
            ))
        );

        // 3. AlreadyWatched-only batch stays silent in desktop notifications
        let already_only = sample_batch(already_bgm, SyncOutcome::NoOp);
        assert!(!already_only.is_empty());
        assert!(!already_only.has_progress_or_failure());
        assert_eq!(
            format_notification(&already_only, SyncNotifyMode::All, true),
            None
        );

        // 4. Movie omits redundant trailing "电影" on the BGM line while keeping
        //    title "片名 · 电影" and Trakt "Trakt ✓ 电影".
        let movie_batch = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 3,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 1,
                title: "疯狂动物城2".to_owned(),
                series_title: "疯狂动物城2".to_owned(),
                season_label: None,
                watched_summary: "电影".to_owned(),
                backfill_count: 0,
                is_movie: true,
                results: vec![
                    SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: mk_succeeded(
                            "疯狂动物城2",
                            &[],
                            &[],
                            true,
                            Some("https://bgm.tv/subject/1"),
                        ),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded(
                            "疯狂动物城2",
                            &[],
                            &[],
                            true,
                            Some("https://app.trakt.tv/movies/1"),
                        ),
                    },
                ],
            }],
        };
        assert_eq!(
            format_notification(&movie_batch, SyncNotifyMode::All, true)
                .map(|x| (x.title, x.body)),
            Some((
                "疯狂动物城2 · 电影".to_owned(),
                "BGM ✓ 疯狂动物城2\nTrakt ✓ 电影".to_owned(),
            ))
        );
    }

    #[test]
    fn notification_handles_multi_season_and_multi_bgm_without_semicolons() {
        let batch = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![
                SyncRecord {
                    id: 1,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 1,
                    title: "进击的巨人 S1".to_owned(),
                    series_title: "进击的巨人".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E25".to_owned(),
                    backfill_count: 4,
                    is_movie: false,
                    results: vec![
                        SyncPlatformResult {
                            platform: SyncPlatform::Bangumi,
                            outcome: mk_succeeded(
                                "进击的巨人",
                                &[25],
                                &[18, 19, 20, 22],
                                false,
                                None,
                            ),
                        },
                        SyncPlatformResult {
                            platform: SyncPlatform::Trakt,
                            outcome: mk_succeeded(
                                "进击的巨人 S1",
                                &[25],
                                &[18, 19, 20, 22],
                                false,
                                None,
                            ),
                        },
                    ],
                },
                SyncRecord {
                    id: 2,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 1,
                    title: "进击的巨人 S2".to_owned(),
                    series_title: "进击的巨人".to_owned(),
                    season_label: Some("S2".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![
                        SyncPlatformResult {
                            platform: SyncPlatform::Bangumi,
                            outcome: mk_succeeded(
                                "进击的巨人 第二季",
                                &[1],
                                &[],
                                false,
                                None,
                            ),
                        },
                        SyncPlatformResult {
                            platform: SyncPlatform::Trakt,
                            outcome: mk_succeeded(
                                "进击的巨人 S2",
                                &[1],
                                &[],
                                false,
                                None,
                            ),
                        },
                    ],
                },
                SyncRecord {
                    id: 3,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 1,
                    title: "进击的巨人 S3".to_owned(),
                    series_title: "进击的巨人".to_owned(),
                    season_label: Some("S3".to_owned()),
                    watched_summary: "E2".to_owned(),
                    backfill_count: 1,
                    is_movie: false,
                    results: vec![
                        SyncPlatformResult {
                            platform: SyncPlatform::Bangumi,
                            outcome: mk_succeeded(
                                "进击的巨人 第三季",
                                &[2],
                                &[1],
                                false,
                                None,
                            ),
                        },
                        SyncPlatformResult {
                            platform: SyncPlatform::Trakt,
                            outcome: mk_succeeded(
                                "进击的巨人 S3",
                                &[2],
                                &[1],
                                false,
                                None,
                            ),
                        },
                    ],
                },
            ],
        };
        let n = format_notification(&batch, SyncNotifyMode::All, true)
            .expect("expected notification");
        assert_eq!(n.title, "进击的巨人 · S1 E25 / S2 E1 / S3 E2");
        assert_eq!(
            n.body,
            concat!(
                "BGM ✓ 进击的巨人 E25 · 回补 4 集\n",
                "BGM ✓ 进击的巨人 第二季 E1\n",
                "BGM ✓ 进击的巨人 第三季 E2 · 回补 1 集\n",
                "Trakt ✓ S1 E25 · 回补 4 集 · S2 E1 · S3 E2 · 回补 1 集"
            )
        );
        assert_eq!(
            n.rows.get(3).map(|row| row.value.as_str()),
            Some("进击的巨人 S1 E25 · 回补 4 集 · S2 E1 · S3 E2 · 回补 1 集"),
            "merged clean row keeps the Trakt show title once across seasons"
        );
    }

    #[test]
    fn trakt_clean_rows_show_target_title_and_season_episode() {
        let batch = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 7,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 1,
                title: "冷淡的佐藤同学只对我撒娇 S1".to_owned(),
                series_title: "冷淡的佐藤同学只对我撒娇".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E6".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded(
                        "冷淡的佐藤同学只对我撒娇",
                        &[6],
                        &[],
                        false,
                        None,
                    ),
                }],
            }],
        };
        let zh = format_notification(&batch, SyncNotifyMode::All, true)
            .expect("expected notification");
        assert_eq!(zh.title, "冷淡的佐藤同学只对我撒娇 · S1 E6");
        assert_eq!(zh.body, "Trakt ✓ S1 E6");
        assert_eq!(zh.rows.len(), 1);
        assert_eq!(
            zh.rows.first().map(|row| row.label.as_str()),
            Some("Trakt")
        );
        assert_eq!(
            zh.rows.first().map(|row| row.value.as_str()),
            Some("冷淡的佐藤同学只对我撒娇 S1 E6")
        );
        let en = format_notification(&batch, SyncNotifyMode::All, false)
            .expect("expected notification");
        assert_eq!(
            en.rows.first().map(|row| row.value.as_str()),
            Some("冷淡的佐藤同学只对我撒娇 S1 E6")
        );

        // A Trakt target_title that already embeds the season must not repeat it.
        let embedded = SyncBatchSummary {
            timestamp_ms: 2,
            items: vec![SyncRecord {
                id: 8,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 2,
                title: "冷淡的佐藤同学只对我撒娇 S1".to_owned(),
                series_title: "冷淡的佐藤同学只对我撒娇".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E6".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded(
                        "冷淡的佐藤同学只对我撒娇 S1",
                        &[6],
                        &[],
                        false,
                        None,
                    ),
                }],
            }],
        };
        let embedded_notif =
            format_notification(&embedded, SyncNotifyMode::All, true)
                .expect("expected notification");
        assert_eq!(
            embedded_notif.rows.first().map(|row| row.value.as_str()),
            Some("冷淡的佐藤同学只对我撒娇 S1 E6")
        );
    }

    #[test]
    fn clean_trakt_toast_target_title_normalizes_season_variants() {
        assert_eq!(
            clean_trakt_toast_target_title("Show s1", "Fallback", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title("Show Ｓ１", "Fallback", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title("Show S01", "Fallback", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show Season 1",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show Season1",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title("Show S 1", "Fallback", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show Ｓ０１",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title("S1", "Show", Some("S1")),
            "Show"
        );
        assert_eq!(clean_trakt_toast_target_title("S1", "S1", Some("S1")), "");
        assert_eq!(
            clean_trakt_toast_target_title("", "Show S1", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title("   ", "   ", Some("S1")),
            ""
        );
        assert_eq!(clean_trakt_toast_target_title("Show", "", None), "Show");
        assert_eq!(
            clean_trakt_toast_target_title("Show (S1)", "Fallback", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show（S1）",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title("Show(S1)", "Fallback", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title("Show [S1]", "Fallback", Some("S1")),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show【S1】",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show (Season 1)",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "铁旅！邂逅铁道少女 S1",
                "Fallback",
                Some("S1")
            ),
            "铁旅！邂逅铁道少女"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "铁旅！邂逅铁道少女",
                "Fallback",
                Some("S1")
            ),
            "铁旅！邂逅铁道少女"
        );
        assert!(has_trakt_season_designator("Show (S1)", "S1"));
        assert!(has_trakt_season_designator("Show（S1）", "S1"));
        assert!(has_trakt_season_designator("Show(S1)", "S1"));
        assert!(has_trakt_season_designator("Show [S1]", "S1"));
        assert!(has_trakt_season_designator("Show【S1】", "S1"));
        assert!(has_trakt_season_designator("Show(Season 1)", "S1"));
        assert!(has_trakt_season_designator("Show（Season 1）", "S1"));
        assert!(has_trakt_season_designator("Show( S1 )", "S1"));
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show(Season 1)",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show（Season 1）",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show( S1 )",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show: Season 1",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show - Season 1",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Season 1 (2024)",
                "My Show",
                Some("S1")
            ),
            "My Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Season 1 （2024）",
                "My Show",
                Some("S1")
            ),
            "My Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "(My Show) (2024) Season 1",
                "Other Name",
                Some("S1")
            ),
            "(My Show) (2024)"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show(Sub(S1))",
                "Fallback",
                Some("S1")
            ),
            "Show(Sub)"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show(S1): Subtitle",
                "Fallback",
                Some("S1")
            ),
            "Show: Subtitle"
        );
        assert_eq!(
            clean_trakt_toast_target_title("Show(S1)!", "Fallback", Some("S1")),
            "Show!"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show(S1)Extra",
                "Fallback",
                Some("S1")
            ),
            "Show(S1)Extra"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show (Sub (S1))",
                "Fallback",
                Some("S1")
            ),
            "Show (Sub)"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show (Director's Cut (S1))",
                "Fallback",
                Some("S1")
            ),
            "Show (Director's Cut)"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show (S1): Subtitle",
                "Fallback",
                Some("S1")
            ),
            "Show: Subtitle"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show（S1）－",
                "Fallback",
                Some("S1")
            ),
            "Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "S1 - Leading Season",
                "Fallback",
                Some("S1")
            ),
            "Leading Season"
        );
        assert_eq!(
            clean_trakt_toast_target_title("- Show S1", "Fallback", Some("S1")),
            "- Show"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show - (S1): Subtitle",
                "Fallback",
                Some("S1")
            ),
            "Show: Subtitle"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show (Part 1 - (S1))",
                "Fallback",
                Some("S1")
            ),
            "Show (Part 1)"
        );
        assert_eq!(
            clean_trakt_toast_target_title(
                "Show S1 Part:",
                "Fallback",
                Some("S1")
            ),
            "Show Part:"
        );
        assert!(has_trakt_season_designator("铁旅！邂逅铁道少女 S1", "S1"));
    }

    #[test]
    fn trakt_non_merged_rows_restore_target_titles() {
        let movie_batch = SyncBatchSummary {
            timestamp_ms: 3,
            items: vec![SyncRecord {
                id: 9,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 3,
                title: "疯狂动物城2".to_owned(),
                series_title: "疯狂动物城2".to_owned(),
                season_label: None,
                watched_summary: "电影".to_owned(),
                backfill_count: 0,
                is_movie: true,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded("疯狂动物城2", &[], &[], true, None),
                }],
            }],
        };
        let movie =
            format_notification(&movie_batch, SyncNotifyMode::All, true)
                .expect("expected movie notification");
        assert_eq!(movie.body, "Trakt ✓ 电影");
        assert_eq!(
            movie.rows.first().map(|row| row.value.as_str()),
            Some("疯狂动物城2")
        );
        let movie_en =
            format_notification(&movie_batch, SyncNotifyMode::All, false)
                .expect("expected English movie notification");
        assert_eq!(movie_en.body, "Trakt ✓ Movie");
        assert_eq!(
            movie_en.rows.first().map(|row| row.value.as_str()),
            Some("疯狂动物城2")
        );

        let mixed_batch = SyncBatchSummary {
            timestamp_ms: 4,
            items: vec![
                SyncRecord {
                    id: 10,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 4,
                    title: "Show S1".to_owned(),
                    series_title: "Show".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("Show", &[1], &[], false, None),
                    }],
                },
                SyncRecord {
                    id: 11,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 4,
                    title: "Show S2".to_owned(),
                    series_title: "Show".to_owned(),
                    season_label: Some("S2".to_owned()),
                    watched_summary: String::new(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: SyncOutcome::Failed {
                            target_title: "Show".to_owned(),
                            reason: "请求超时".to_owned(),
                            url: None,
                            open_mapping: false,
                            mapping_hint: None,
                            search_url: None,
                        },
                    }],
                },
                SyncRecord {
                    id: 12,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 4,
                    title: "Show S3".to_owned(),
                    series_title: "Show".to_owned(),
                    season_label: Some("S3".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: SyncOutcome::AlreadyWatched {
                            target_title: "Show".to_owned(),
                            current_summary: "E1".to_owned(),
                            episodes_summary: "E1".to_owned(),
                            url: None,
                        },
                    }],
                },
            ],
        };
        let mixed =
            format_notification(&mixed_batch, SyncNotifyMode::All, true)
                .expect("expected mixed notification");
        let values: Vec<&str> =
            mixed.rows.iter().map(|row| row.value.as_str()).collect();
        assert_eq!(
            values,
            vec!["S2 · 请求超时", "Show S1 E1", "Show S3 E1 · 已看过"]
        );

        let no_season_batch = SyncBatchSummary {
            timestamp_ms: 5,
            items: vec![SyncRecord {
                id: 13,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 5,
                title: "无季剧".to_owned(),
                series_title: "无季剧".to_owned(),
                season_label: None,
                watched_summary: "E6".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded("无季剧", &[6], &[], false, None),
                }],
            }],
        };
        let no_season =
            format_notification(&no_season_batch, SyncNotifyMode::All, true)
                .expect("expected no-season notification");
        assert_eq!(no_season.body, "Trakt ✓ E6");
        assert_eq!(
            no_season.rows.first().map(|row| row.value.as_str()),
            Some("无季剧 E6")
        );

        let fallback_batch = SyncBatchSummary {
            timestamp_ms: 6,
            items: vec![
                SyncRecord {
                    id: 14,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 6,
                    title: "ShowA S1".to_owned(),
                    series_title: "ShowA".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E6".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("", &[6], &[], false, None),
                    }],
                },
                SyncRecord {
                    id: 15,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 6,
                    title: "ShowB S2".to_owned(),
                    series_title: "ShowB".to_owned(),
                    season_label: Some("S2".to_owned()),
                    watched_summary: "E7".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("", &[7], &[], false, None),
                    }],
                },
            ],
        };
        let fallback =
            format_notification(&fallback_batch, SyncNotifyMode::All, true)
                .expect("expected fallback notification");
        let fallback_values: Vec<&str> =
            fallback.rows.iter().map(|row| row.value.as_str()).collect();
        assert_eq!(fallback_values, vec!["ShowA S1 E6", "ShowB S2 E7"]);
    }

    #[test]
    fn trakt_clean_rows_preserve_fullwidth_punctuation_and_parenthesized_seasons()
     {
        let fullwidth_title = "铁旅！邂逅铁道少女";
        let single_batch = SyncBatchSummary {
            timestamp_ms: 7,
            items: vec![SyncRecord {
                id: 16,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 7,
                title: "铁旅！邂逅铁道少女 S1".to_owned(),
                series_title: fullwidth_title.to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E1".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded(
                        "铁旅！邂逅铁道少女 S1",
                        &[1],
                        &[],
                        false,
                        None,
                    ),
                }],
            }],
        };
        let single =
            format_notification(&single_batch, SyncNotifyMode::All, true)
                .expect("expected single notification");
        assert_eq!(single.body, "Trakt ✓ S1 E1");
        assert_eq!(
            single.rows.first().map(|row| row.value.as_str()),
            Some("铁旅！邂逅铁道少女 S1 E1")
        );

        let multi_batch = SyncBatchSummary {
            timestamp_ms: 8,
            items: vec![
                SyncRecord {
                    id: 17,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 8,
                    title: "铁旅！邂逅铁道少女 S1".to_owned(),
                    series_title: fullwidth_title.to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded(
                            "铁旅！邂逅铁道少女 S1",
                            &[1],
                            &[],
                            false,
                            None,
                        ),
                    }],
                },
                SyncRecord {
                    id: 18,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 8,
                    title: "Another S1".to_owned(),
                    series_title: "Another".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded(
                            "Another",
                            &[1],
                            &[],
                            false,
                            None,
                        ),
                    }],
                },
            ],
        };
        let multi =
            format_notification(&multi_batch, SyncNotifyMode::All, true)
                .expect("expected multi notification");
        assert_eq!(
            multi.body,
            "Trakt ✓ 铁旅！邂逅铁道少女 S1 E1\nTrakt ✓ Another S1 E1"
        );
        let multi_values: Vec<&str> =
            multi.rows.iter().map(|row| row.value.as_str()).collect();
        assert_eq!(
            multi_values,
            vec!["铁旅！邂逅铁道少女 S1 E1", "Another S1 E1"]
        );

        for variant in [
            "Show (S1)",
            "Show（S1）",
            "Show(S1)",
            "Show [S1]",
            "Show【S1】",
            "Show (Season 1)",
            "Show(Season 1)",
            "Show（Season 1）",
            "Show( S1 )",
        ] {
            let batch = SyncBatchSummary {
                timestamp_ms: 9,
                items: vec![
                    SyncRecord {
                        id: 19,
                        bangumi_diagnostic: None,
                        playback: None,
                        timestamp_ms: 9,
                        title: "Show S1".to_owned(),
                        series_title: "Show".to_owned(),
                        season_label: Some("S1".to_owned()),
                        watched_summary: "E1".to_owned(),
                        backfill_count: 0,
                        is_movie: false,
                        results: vec![SyncPlatformResult {
                            platform: SyncPlatform::Trakt,
                            outcome: mk_succeeded(
                                variant,
                                &[1],
                                &[],
                                false,
                                None,
                            ),
                        }],
                    },
                    SyncRecord {
                        id: 20,
                        bangumi_diagnostic: None,
                        playback: None,
                        timestamp_ms: 9,
                        title: "Other S1".to_owned(),
                        series_title: "Other".to_owned(),
                        season_label: Some("S1".to_owned()),
                        watched_summary: "E1".to_owned(),
                        backfill_count: 0,
                        is_movie: false,
                        results: vec![SyncPlatformResult {
                            platform: SyncPlatform::Trakt,
                            outcome: mk_succeeded(
                                "Other",
                                &[1],
                                &[],
                                false,
                                None,
                            ),
                        }],
                    },
                ],
            };
            let notif = format_notification(&batch, SyncNotifyMode::All, true)
                .expect("expected parenthesized-season notification");
            assert_eq!(
                notif.body,
                format!("Trakt ✓ {variant} E1\nTrakt ✓ Other S1 E1"),
                "body for variant {variant}"
            );
            let values: Vec<&str> =
                notif.rows.iter().map(|row| row.value.as_str()).collect();
            assert_eq!(
                values,
                vec!["Show S1 E1", "Other S1 E1"],
                "clean rows for variant {variant}"
            );
        }
    }

    #[test]
    fn trakt_single_show_episode_title_not_eaten() {
        let succeeded_batch = SyncBatchSummary {
            timestamp_ms: 15,
            items: vec![SyncRecord {
                id: 28,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 15,
                title: "E1 S1".to_owned(),
                series_title: "E1".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E1".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("E1", &[1], &[], false, None),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: SyncOutcome::Failed {
                            target_title: "E1".to_owned(),
                            reason: "请求超时".to_owned(),
                            url: None,
                            open_mapping: false,
                            mapping_hint: None,
                            search_url: None,
                        },
                    },
                ],
            }],
        };
        let succeeded =
            format_notification(&succeeded_batch, SyncNotifyMode::All, true)
                .expect("expected mixed E1 notification");
        assert!(succeeded.body.contains("Trakt ✓ S1 E1"));
        let succeeded_values: Vec<&str> = succeeded
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect();
        assert_eq!(succeeded_values, vec!["S1 · 请求超时", "E1 S1 E1"]);

        let already_batch = SyncBatchSummary {
            timestamp_ms: 16,
            items: vec![SyncRecord {
                id: 29,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 16,
                title: "E1 S1".to_owned(),
                series_title: "E1".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E1".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("E1", &[1], &[], false, None),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: SyncOutcome::AlreadyWatched {
                            target_title: "E1".to_owned(),
                            current_summary: "E1".to_owned(),
                            episodes_summary: "E1".to_owned(),
                            url: None,
                        },
                    },
                ],
            }],
        };
        let already =
            format_notification(&already_batch, SyncNotifyMode::All, true)
                .expect("expected E1 already-watched notification");
        assert!(already.body.contains("Trakt ✓ S1 E1"));
        assert!(already.body.contains("Trakt ✓ S1 E1 · 已看过"));
        let already_values: Vec<&str> =
            already.rows.iter().map(|row| row.value.as_str()).collect();
        assert_eq!(already_values, vec!["E1 S1 E1", "E1 S1 E1 · 已看过"]);
    }

    #[test]
    fn trakt_movie_titles_starting_with_movie_token_are_not_stripped() {
        let movie_batch = SyncBatchSummary {
            timestamp_ms: 10,
            items: vec![SyncRecord {
                id: 21,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 10,
                title: "Movie 43".to_owned(),
                series_title: "Movie 43".to_owned(),
                season_label: None,
                watched_summary: "电影".to_owned(),
                backfill_count: 0,
                is_movie: true,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded("Movie 43", &[], &[], true, None),
                }],
            }],
        };
        let movie_en =
            format_notification(&movie_batch, SyncNotifyMode::All, false)
                .expect("expected movie notification");
        assert_eq!(movie_en.body, "Trakt ✓ Movie");
        assert_eq!(
            movie_en.rows.first().map(|row| row.value.as_str()),
            Some("Movie 43")
        );
        let movie_zh =
            format_notification(&movie_batch, SyncNotifyMode::All, true)
                .expect("expected Chinese movie notification");
        assert_eq!(movie_zh.body, "Trakt ✓ 电影");
        assert_eq!(
            movie_zh.rows.first().map(|row| row.value.as_str()),
            Some("Movie 43")
        );

        let chinese_title_batch = SyncBatchSummary {
            timestamp_ms: 11,
            items: vec![SyncRecord {
                id: 22,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 11,
                title: "电影 43".to_owned(),
                series_title: "电影 43".to_owned(),
                season_label: None,
                watched_summary: "电影".to_owned(),
                backfill_count: 0,
                is_movie: true,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded("电影 43", &[], &[], true, None),
                }],
            }],
        };
        let chinese_title_zh = format_notification(
            &chinese_title_batch,
            SyncNotifyMode::All,
            true,
        )
        .expect("expected Chinese-title movie notification");
        assert_eq!(chinese_title_zh.body, "Trakt ✓ 电影");
        assert_eq!(
            chinese_title_zh.rows.first().map(|row| row.value.as_str()),
            Some("电影 43")
        );

        let mixed_en = SyncBatchSummary {
            timestamp_ms: 12,
            items: vec![
                SyncRecord {
                    id: 23,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 12,
                    title: "Movie 43".to_owned(),
                    series_title: "Movie 43".to_owned(),
                    season_label: None,
                    watched_summary: "电影".to_owned(),
                    backfill_count: 0,
                    is_movie: true,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("Movie 43", &[], &[], true, None),
                    }],
                },
                SyncRecord {
                    id: 24,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 12,
                    title: "Other S1".to_owned(),
                    series_title: "Other".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("Other", &[1], &[], false, None),
                    }],
                },
            ],
        };
        let mixed_en_notif =
            format_notification(&mixed_en, SyncNotifyMode::All, false)
                .expect("expected mixed movie notification");
        assert!(
            mixed_en_notif.body.contains("Trakt ✓ Movie 43 Movie"),
            "unexpected mixed English body: {}",
            mixed_en_notif.body
        );
        let mixed_en_values: Vec<&str> = mixed_en_notif
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect();
        assert_eq!(mixed_en_values, vec!["Movie 43", "Other S1 E1"]);

        let mixed_zh = SyncBatchSummary {
            timestamp_ms: 13,
            items: vec![
                SyncRecord {
                    id: 25,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 13,
                    title: "电影 43".to_owned(),
                    series_title: "电影 43".to_owned(),
                    season_label: None,
                    watched_summary: "电影".to_owned(),
                    backfill_count: 0,
                    is_movie: true,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("电影 43", &[], &[], true, None),
                    }],
                },
                SyncRecord {
                    id: 26,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 13,
                    title: "Other S1".to_owned(),
                    series_title: "Other".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded("Other", &[1], &[], false, None),
                    }],
                },
            ],
        };
        let mixed_zh_notif =
            format_notification(&mixed_zh, SyncNotifyMode::All, true)
                .expect("expected mixed Chinese movie notification");
        assert!(
            mixed_zh_notif.body.contains("Trakt ✓ 电影 43 电影"),
            "unexpected mixed Chinese body: {}",
            mixed_zh_notif.body
        );
        let mixed_zh_values: Vec<&str> = mixed_zh_notif
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect();
        assert_eq!(mixed_zh_values, vec!["电影 43", "Other S1 E1"]);

        let already_movie_record = SyncRecord {
            id: 27,
            bangumi_diagnostic: None,
            playback: None,
            timestamp_ms: 14,
            title: "疯狂动物城2".to_owned(),
            series_title: "疯狂动物城2".to_owned(),
            season_label: None,
            watched_summary: String::new(),
            backfill_count: 0,
            is_movie: true,
            results: Vec::new(),
        };
        let already_movie_outcome = SyncOutcome::AlreadyWatched {
            target_title: "疯狂动物城2".to_owned(),
            current_summary: String::new(),
            episodes_summary: String::new(),
            url: None,
        };
        assert_eq!(
            format_trakt_toast_entry(
                &already_movie_record,
                &already_movie_outcome,
                true,
                NotifyLang::ZhHans,
            )
            .map(|(_, clean)| clean)
            .as_deref(),
            Some("疯狂动物城2 · 已看过")
        );
        assert_eq!(
            format_trakt_toast_entry(
                &already_movie_record,
                &already_movie_outcome,
                true,
                NotifyLang::En,
            )
            .map(|(_, clean)| clean)
            .as_deref(),
            Some("疯狂动物城2 · Already watched")
        );
        let already_movie_generic = SyncOutcome::AlreadyWatched {
            target_title: "疯狂动物城2".to_owned(),
            current_summary: "电影".to_owned(),
            episodes_summary: "电影".to_owned(),
            url: None,
        };
        assert_eq!(
            format_trakt_toast_entry(
                &already_movie_record,
                &already_movie_generic,
                true,
                NotifyLang::ZhHans,
            )
            .map(|(_, clean)| clean)
            .as_deref(),
            Some("疯狂动物城2 · 已看过")
        );

        let empty_movie_batch = SyncBatchSummary {
            timestamp_ms: 15,
            items: vec![SyncRecord {
                id: 25,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 15,
                title: "Movie 43".to_owned(),
                series_title: "Movie 43".to_owned(),
                season_label: None,
                watched_summary: String::new(),
                backfill_count: 0,
                is_movie: true,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: SyncOutcome::Succeeded {
                        target_title: "Movie 43".to_owned(),
                        current_summary: String::new(),
                        backfill_summary: String::new(),
                        backfill_count: 0,
                        backfill_single_segment: false,
                        episodes_summary: String::new(),
                        url: None,
                    },
                }],
            }],
        };
        let empty_movie_en =
            format_notification(&empty_movie_batch, SyncNotifyMode::All, false)
                .expect("expected empty-summary movie notification");
        assert_eq!(
            empty_movie_en.rows.first().map(|row| row.value.as_str()),
            Some("Movie 43")
        );

        let bf_movie_batch = SyncBatchSummary {
            timestamp_ms: 16,
            items: vec![SyncRecord {
                id: 26,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 16,
                title: "Inception".to_owned(),
                series_title: "Inception".to_owned(),
                season_label: None,
                watched_summary: String::new(),
                backfill_count: 1,
                is_movie: true,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: SyncOutcome::Succeeded {
                        target_title: "Inception".to_owned(),
                        current_summary: String::new(),
                        backfill_summary: String::new(),
                        backfill_count: 1,
                        backfill_single_segment: false,
                        episodes_summary: String::new(),
                        url: None,
                    },
                }],
            }],
        };
        let bf_movie_zh =
            format_notification(&bf_movie_batch, SyncNotifyMode::All, true)
                .expect("expected backfill-only movie notification");
        assert_eq!(
            bf_movie_zh.rows.first().map(|row| row.value.as_str()),
            Some("Inception · 回补 1 集")
        );

        let multi_already_movie = SyncBatchSummary {
            timestamp_ms: 17,
            items: vec![
                SyncRecord {
                    id: 27,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 17,
                    title: "Movie 43".to_owned(),
                    series_title: "Movie 43".to_owned(),
                    season_label: None,
                    watched_summary: "电影".to_owned(),
                    backfill_count: 0,
                    is_movie: true,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: SyncOutcome::AlreadyWatched {
                            target_title: "Movie 43".to_owned(),
                            current_summary: "电影".to_owned(),
                            episodes_summary: "电影".to_owned(),
                            url: None,
                        },
                    }],
                },
                SyncRecord {
                    id: 28,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 17,
                    title: "Other Show".to_owned(),
                    series_title: "Other Show".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded(
                            "Other Show",
                            &[1],
                            &[],
                            false,
                            None,
                        ),
                    }],
                },
            ],
        };
        let multi_already_en = format_notification(
            &multi_already_movie,
            SyncNotifyMode::All,
            false,
        )
        .expect("expected multi already-watched movie notification");
        let multi_already_values: Vec<&str> = multi_already_en
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect();
        assert!(
            multi_already_values.contains(&"Movie 43 · Already watched"),
            "unexpected rows: {multi_already_values:?}"
        );
    }

    #[test]
    fn notification_filtering_honours_all_modes_and_noop() {
        let ok = mk_succeeded(
            "药屋少女的呢喃",
            &[5],
            &[2, 4],
            false,
            Some("https://bgm.tv/subject/1"),
        );
        let fail = SyncOutcome::Failed {
            target_title: "药屋少女的呢喃 S1".to_owned(),
            reason: "请求超时".to_owned(),
            url: None,
            open_mapping: false,
            mapping_hint: None,
            search_url: None,
        };

        let mixed = sample_batch(ok.clone(), fail.clone());
        assert_eq!(
            format_notification(&mixed, SyncNotifyMode::Off, true),
            None
        );
        let fo = format_notification(&mixed, SyncNotifyMode::FailureOnly, true);
        assert_eq!(
            fo.map(|x| (x.title, x.body)),
            Some((
                "同步异常 · 药屋少女的呢喃 S1 E5".to_owned(),
                "Trakt ✗ S1 · 请求超时".to_owned(),
            ))
        );
        let all = format_notification(&mixed, SyncNotifyMode::All, true);
        assert_eq!(
            all.map(|x| (x.title, x.body)),
            Some((
                "同步异常 · 药屋少女的呢喃 S1 E5".to_owned(),
                "BGM ✓ 药屋少女的呢喃 E5 · 回补 2 集\nTrakt ✗ S1 · 请求超时"
                    .to_owned(),
            ))
        );

        let all_ok = sample_batch(ok, SyncOutcome::NoOp);
        assert_eq!(
            format_notification(&all_ok, SyncNotifyMode::FailureOnly, true),
            None
        );
        assert!(
            format_notification(&all_ok, SyncNotifyMode::All, true).is_some()
        );

        let noop_only = sample_batch(SyncOutcome::NoOp, SyncOutcome::NoOp);
        assert_eq!(
            format_notification(&noop_only, SyncNotifyMode::All, true),
            None
        );
        assert!(noop_only.is_empty());
    }

    #[test]
    fn notification_4_line_budget_keeps_current_bgm_and_trakt_over_large_backfill()
     {
        let mut results = Vec::new();
        for i in 1..=7 {
            let eps: Vec<i64> = (1..=25).collect();
            results.push(SyncPlatformResult {
                platform: SyncPlatform::Bangumi,
                outcome: mk_succeeded(
                    &format!("凡人修仙传 第{i}部"),
                    &[],
                    &eps,
                    false,
                    Some(&format!("https://bgm.tv/subject/{i}")),
                ),
            });
        }
        results.push(SyncPlatformResult {
            platform: SyncPlatform::Bangumi,
            outcome: mk_succeeded(
                "凡人修仙传 第五季",
                &[204, 205],
                &[],
                false,
                Some("https://bgm.tv/subject/999"),
            ),
        });
        results.push(SyncPlatformResult {
            platform: SyncPlatform::Trakt,
            outcome: mk_succeeded(
                "凡人修仙传 S1",
                &[204, 205],
                &(1..=175).collect::<Vec<_>>(),
                false,
                Some("https://trakt.tv/shows/fanren"),
            ),
        });
        let batch = SyncBatchSummary {
            timestamp_ms: 0,
            items: vec![SyncRecord {
                id: 1,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 0,
                title: "凡人修仙传 S1".to_owned(),
                series_title: "凡人修仙传".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E204–E205".to_owned(),
                backfill_count: 175,
                is_movie: false,
                results,
            }],
        };

        let zh = format_notification(&batch, SyncNotifyMode::All, true);
        assert_eq!(
            zh.as_ref().map(|n| n.body.as_str()),
            Some(concat!(
                "BGM ✓ 凡人修仙传 第五季 E204–E205\n",
                "BGM ✓ 凡人修仙传 第1部 · 回补 25 集\n",
                "BGM ✓ 另有 6 个条目 · 回补 150 集\n",
                "Trakt ✓ S1 E204–E205 · 回补 175 集"
            ))
        );

        let en = format_notification(&batch, SyncNotifyMode::All, false);
        assert_eq!(
            en.as_ref().map(|n| n.body.as_str()),
            Some(concat!(
                "BGM ✓ 凡人修仙传 第五季 E204–E205\n",
                "BGM ✓ 凡人修仙传 第1部 · Backfill 25 eps\n",
                "BGM ✓ 6 more subjects · Backfill 150 eps\n",
                "Trakt ✓ S1 E204–E205 · Backfill 175 eps"
            ))
        );
    }

    #[test]
    fn notification_4_line_budget_handles_bgm_only_errors_and_multi_trakt() {
        let results = vec![
            SyncPlatformResult {
                platform: SyncPlatform::Bangumi,
                outcome: mk_succeeded("剧A S1", &[], &[1, 2], false, None),
            },
            SyncPlatformResult {
                platform: SyncPlatform::Bangumi,
                outcome: SyncOutcome::Failed {
                    target_title: "剧A S2".to_owned(),
                    reason: "网络异常".to_owned(),
                    url: None,
                    open_mapping: false,
                    mapping_hint: None,
                    search_url: None,
                },
            },
            SyncPlatformResult {
                platform: SyncPlatform::Bangumi,
                outcome: mk_succeeded("剧A S3", &[3], &[], false, None),
            },
            SyncPlatformResult {
                platform: SyncPlatform::Bangumi,
                outcome: SyncOutcome::Failed {
                    target_title: "剧A S4".to_owned(),
                    reason: "请求超时".to_owned(),
                    url: None,
                    open_mapping: false,
                    mapping_hint: None,
                    search_url: None,
                },
            },
            SyncPlatformResult {
                platform: SyncPlatform::Bangumi,
                outcome: SyncOutcome::Failed {
                    target_title: "剧A S5".to_owned(),
                    reason: "请求超时".to_owned(),
                    url: None,
                    open_mapping: false,
                    mapping_hint: None,
                    search_url: None,
                },
            },
            SyncPlatformResult {
                platform: SyncPlatform::Bangumi,
                outcome: SyncOutcome::Failed {
                    target_title: "剧A S6".to_owned(),
                    reason: "认证失败".to_owned(),
                    url: None,
                    open_mapping: false,
                    mapping_hint: None,
                    search_url: None,
                },
            },
        ];
        let bgm_err_batch = SyncBatchSummary {
            timestamp_ms: 0,
            items: vec![SyncRecord {
                id: 1,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 0,
                title: "剧A".to_owned(),
                series_title: "剧A".to_owned(),
                season_label: None,
                watched_summary: "E3".to_owned(),
                backfill_count: 2,
                is_movie: false,
                results,
            }],
        };
        let n = format_notification(&bgm_err_batch, SyncNotifyMode::All, true);
        let lines: Vec<&str> = n
            .as_ref()
            .map(|f| f.body.lines().collect())
            .unwrap_or_default();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines.get(3).copied(),
            Some("BGM ⚠ 另有 3 个条目（含异常）")
        );

        let multi_items: Vec<SyncRecord> = (1..=5)
            .map(|i| {
                let mut res = vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: mk_succeeded(
                        &format!("剧{i} S1"),
                        &[i],
                        &[],
                        false,
                        None,
                    ),
                }];
                if i <= 2 {
                    res.push(SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: mk_succeeded(
                            &format!("剧{i}"),
                            &[i],
                            &[],
                            false,
                            None,
                        ),
                    });
                }
                SyncRecord {
                    id: u64::try_from(i).unwrap_or(0),
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 0,
                    title: format!("剧{i} S1"),
                    series_title: format!("剧{i}"),
                    season_label: Some("S1".to_owned()),
                    watched_summary: format!("E{i}"),
                    backfill_count: 0,
                    is_movie: false,
                    results: res,
                }
            })
            .collect();
        let multi_batch = SyncBatchSummary {
            timestamp_ms: 0,
            items: multi_items,
        };
        let m = format_notification(&multi_batch, SyncNotifyMode::All, true);
        let m_lines: Vec<&str> = m
            .as_ref()
            .map(|f| f.body.lines().collect())
            .unwrap_or_default();
        assert_eq!(m_lines.len(), 4);
        assert_eq!(m_lines.get(3).copied(), Some("Trakt ✓ 另有 4 项"));

        // Cross-record priority: backfill-only record 1 vs current-watched record 2 (5 BGM total).
        let cross_batch = SyncBatchSummary {
            timestamp_ms: 0,
            items: vec![
                SyncRecord {
                    id: 1,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 0,
                    title: "旧剧 S1".to_owned(),
                    series_title: "旧剧".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: String::new(),
                    backfill_count: 40,
                    is_movie: false,
                    results: (1..=4)
                        .map(|i| SyncPlatformResult {
                            platform: SyncPlatform::Bangumi,
                            outcome: mk_succeeded(
                                &format!("旧剧 第{i}部"),
                                &[],
                                &(1..=10).collect::<Vec<_>>(),
                                false,
                                None,
                            ),
                        })
                        .collect(),
                },
                SyncRecord {
                    id: 2,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 0,
                    title: "新剧 S1".to_owned(),
                    series_title: "新剧".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E12".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: mk_succeeded("新剧", &[12], &[], false, None),
                    }],
                },
            ],
        };
        let cross =
            format_notification(&cross_batch, SyncNotifyMode::All, true);
        let cross_lines: Vec<&str> = cross
            .as_ref()
            .map(|f| f.body.lines().collect())
            .unwrap_or_default();
        assert_eq!(cross_lines.len(), 4);
        assert_eq!(cross_lines.first().copied(), Some("BGM ✓ 新剧 E12"));
    }

    #[test]
    fn movie_only_failure_omits_movie_token_and_trakt_merge_uses_episodes_fallback()
     {
        let failed_movie = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 1,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 1,
                title: "某电影".to_owned(),
                series_title: "某电影".to_owned(),
                season_label: None,
                watched_summary: String::new(),
                backfill_count: 0,
                is_movie: true,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Bangumi,
                    outcome: SyncOutcome::Failed {
                        target_title: "某电影".to_owned(),
                        reason: "请求超时".to_owned(),
                        url: None,
                        open_mapping: false,
                        mapping_hint: None,
                        search_url: None,
                    },
                }],
            }],
        };
        let n = format_notification(
            &failed_movie,
            SyncNotifyMode::FailureOnly,
            true,
        )
        .unwrap();
        assert_eq!(n.title, "同步异常 · 某电影");

        let trakt_fallback = SyncBatchSummary {
            timestamp_ms: 2,
            items: vec![SyncRecord {
                id: 2,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 2,
                title: "剧集 S1".to_owned(),
                series_title: "剧集".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E3".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: SyncOutcome::Succeeded {
                        target_title: "剧集 S1".to_owned(),
                        current_summary: String::new(),
                        backfill_summary: String::new(),
                        backfill_count: 0,
                        backfill_single_segment: false,
                        episodes_summary: "E3".to_owned(),
                        url: None,
                    },
                }],
            }],
        };
        let n2 =
            format_notification(&trakt_fallback, SyncNotifyMode::All, true)
                .unwrap();
        assert_eq!(n2.body, "Trakt ✓ S1 E3");
    }

    #[test]
    fn bangumi_search_url_encodes_safely_and_rejects_traversal() {
        assert_eq!(bangumi_search_url(""), None);
        assert_eq!(bangumi_search_url("   "), None);
        assert_eq!(bangumi_search_url("."), None);
        assert_eq!(bangumi_search_url(".."), None);
        assert_eq!(
            bangumi_search_url("铁旅！邂逅铁道少女").as_deref(),
            Some(
                "https://bgm.tv/subject_search/%E9%93%81%E6%97%85%EF%BC%81%E9%82%82%E9%80%85%E9%93%81%E9%81%93%E5%B0%91%E5%A5%B3?cat=2"
            )
        );
        assert_eq!(
            bangumi_search_url("Fate/Zero #1?a=1%20+b").as_deref(),
            Some(
                "https://bgm.tv/subject_search/Fate%2FZero%20%231%3Fa=1%2520+b?cat=2"
            )
        );
        assert_eq!(
            bangumi_search_url(".hidden").as_deref(),
            Some("https://bgm.tv/subject_search/.hidden?cat=2")
        );
    }

    #[test]
    fn failed_search_url_serde_is_backward_compatible() {
        let legacy_json = r#"{"kind":"failed","target_title":"Show","reason":"未匹配到条目（可加 ID 映射）","url":null,"open_mapping":true}"#;
        let parsed: SyncOutcome = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(
            parsed,
            SyncOutcome::Failed {
                target_title: "Show".to_owned(),
                reason: REASON_UNMATCHED.to_owned(),
                url: None,
                open_mapping: true,
                mapping_hint: None,
                search_url: None,
            }
        );
        let serialized = serde_json::to_string(&parsed).unwrap();
        assert!(!serialized.contains("search_url"));

        let with_search = SyncOutcome::Failed {
            target_title: "Show".to_owned(),
            reason: REASON_UNMATCHED.to_owned(),
            url: None,
            open_mapping: true,
            mapping_hint: None,
            search_url: Some(
                "https://bgm.tv/subject_search/Show?cat=2".to_owned(),
            ),
        };
        let serialized_with = serde_json::to_string(&with_search).unwrap();
        assert!(serialized_with.contains("search_url"));
        assert_eq!(
            serde_json::from_str::<SyncOutcome>(&serialized_with).unwrap(),
            with_search
        );
    }

    #[test]
    fn media_base_title_strips_pipe_when_series_name_missing() {
        assert_eq!(media_base_title("  MyShow  ", "ignored|noise"), "MyShow");
        assert_eq!(
            media_base_title("   ", " Show Name | Show.S01E01.mkv "),
            "Show Name"
        );
        assert_eq!(
            media_base_title("", "|Show.S01E01.mkv"),
            "|Show.S01E01.mkv"
        );
    }

    #[test]
    fn trakt_clean_target_title_keeps_season_in_multi_show_toast() {
        let rec = SyncRecord {
            id: 1,
            bangumi_diagnostic: None,
            playback: None,
            timestamp_ms: 1,
            title: "Show S1".to_owned(),
            series_title: "Show".to_owned(),
            season_label: Some("S1".to_owned()),
            watched_summary: "E1".to_owned(),
            backfill_count: 0,
            is_movie: false,
            results: Vec::new(),
        };
        let ok = mk_succeeded("Show", &[1], &[], false, None);
        assert_eq!(
            format_trakt_toast_line(&rec, &ok, false, true).as_deref(),
            Some("Trakt ✓ Show S1 E1")
        );
        let failed = SyncOutcome::Failed {
            target_title: "Show".to_owned(),
            reason: "请求超时".to_owned(),
            url: None,
            open_mapping: false,
            mapping_hint: None,
            search_url: None,
        };
        assert_eq!(
            format_trakt_toast_line(&rec, &failed, false, true).as_deref(),
            Some("Trakt ✗ Show S1 · 请求超时")
        );
    }

    #[test]
    fn toast_failure_uses_middle_dot_and_preserves_multi_show_seasons() {
        let single_locked = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 1,
                bangumi_diagnostic: None,
                playback: None,
                timestamp_ms: 1,
                title: "铁旅！邂逅铁道少女 S1".to_owned(),
                series_title: "铁旅！邂逅铁道少女".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: String::new(),
                backfill_count: 0,
                is_movie: false,
                results: vec![SyncPlatformResult {
                    platform: SyncPlatform::Bangumi,
                    outcome: SyncOutcome::Failed {
                        target_title: "铁旅！meet with 铁道少女".to_owned(),
                        reason: "请求超时".to_owned(),
                        url: Some("https://bgm.tv/subject/590553".to_owned()),
                        open_mapping: false,
                        mapping_hint: None,
                        search_url: None,
                    },
                }],
            }],
        };
        let n1 = format_notification(
            &single_locked,
            SyncNotifyMode::FailureOnly,
            true,
        )
        .unwrap();
        assert_eq!(n1.body, "BGM ✗ 铁旅！meet with 铁道少女 · 请求超时");

        let multi_show = SyncBatchSummary {
            timestamp_ms: 2,
            items: vec![
                SyncRecord {
                    id: 1,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 2,
                    title: "ShowA S1".to_owned(),
                    series_title: "ShowA".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: String::new(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: SyncOutcome::Failed {
                            target_title: "ShowA".to_owned(),
                            reason: "请求超时".to_owned(),
                            url: None,
                            open_mapping: false,
                            mapping_hint: None,
                            search_url: None,
                        },
                    }],
                },
                SyncRecord {
                    id: 2,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 2,
                    title: "ShowA S2".to_owned(),
                    series_title: "ShowA".to_owned(),
                    season_label: Some("S2".to_owned()),
                    watched_summary: String::new(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: SyncOutcome::Failed {
                            target_title: "ShowA".to_owned(),
                            reason: "请求超时".to_owned(),
                            url: None,
                            open_mapping: false,
                            mapping_hint: None,
                            search_url: None,
                        },
                    }],
                },
                SyncRecord {
                    id: 3,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 2,
                    title: "ShowB S1".to_owned(),
                    series_title: "ShowB".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: SyncOutcome::Partial {
                            target_title: "ShowB S1".to_owned(),
                            current_summary: "E1".to_owned(),
                            backfill_summary: String::new(),
                            backfill_count: 0,
                            backfill_single_segment: false,
                            episodes_summary: "E1".to_owned(),
                            url: None,
                            reason: "请求超时".to_owned(),
                        },
                    }],
                },
            ],
        };
        let n2 =
            format_notification(&multi_show, SyncNotifyMode::FailureOnly, true)
                .unwrap();
        assert!(n2.body.contains("BGM ✗ ShowA S1 · 请求超时"));
        assert!(n2.body.contains("BGM ✗ ShowA S2 · 请求超时"));
        assert!(n2.body.contains("Trakt ⚠ ShowB S1 E1 · 请求超时"));
        assert!(!n2.body.contains('：'));

        // Same-show multi-season batch (single_show=true) preserves distinct seasons.
        let single_show_multi_season = SyncBatchSummary {
            timestamp_ms: 3,
            items: vec![
                SyncRecord {
                    id: 1,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 3,
                    title: "ShowA S1".to_owned(),
                    series_title: "ShowA".to_owned(),
                    season_label: Some("S1".to_owned()),
                    watched_summary: String::new(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: SyncOutcome::Failed {
                            target_title: "ShowA".to_owned(),
                            reason: "请求超时".to_owned(),
                            url: None,
                            open_mapping: false,
                            mapping_hint: None,
                            search_url: None,
                        },
                    }],
                },
                SyncRecord {
                    id: 2,
                    bangumi_diagnostic: None,
                    playback: None,
                    timestamp_ms: 3,
                    title: "ShowA S2".to_owned(),
                    series_title: "ShowA".to_owned(),
                    season_label: Some("S2".to_owned()),
                    watched_summary: String::new(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: SyncOutcome::Failed {
                            target_title: "ShowA".to_owned(),
                            reason: "请求超时".to_owned(),
                            url: None,
                            open_mapping: false,
                            mapping_hint: None,
                            search_url: None,
                        },
                    }],
                },
            ],
        };
        let n3 = format_notification(
            &single_show_multi_season,
            SyncNotifyMode::FailureOnly,
            true,
        )
        .unwrap();
        assert_eq!(n3.body, "BGM ✗ S1 · 请求超时\nBGM ✗ S2 · 请求超时");

        // Same-show multi-season sharing a locked root Bangumi title still
        // distinguishes seasons in both single-show and multi-show batches.
        let mut shared_root_single = single_show_multi_season.clone();
        for item in &mut shared_root_single.items {
            if let Some(res) = item.results.first_mut()
                && let SyncOutcome::Failed { target_title, .. } =
                    &mut res.outcome
            {
                *target_title = "ShowA JP".to_owned();
            }
        }
        let n4 = format_notification(
            &shared_root_single,
            SyncNotifyMode::FailureOnly,
            true,
        )
        .unwrap();
        assert_eq!(
            n4.body,
            "BGM ✗ ShowA JP S1 · 请求超时\nBGM ✗ ShowA JP S2 · 请求超时"
        );

        let mut shared_root_multi = multi_show;
        for item in shared_root_multi.items.iter_mut().take(2) {
            if let Some(res) = item.results.first_mut()
                && let SyncOutcome::Failed { target_title, .. } =
                    &mut res.outcome
            {
                *target_title = "ShowA JP".to_owned();
            }
        }
        let n5 = format_notification(
            &shared_root_multi,
            SyncNotifyMode::FailureOnly,
            true,
        )
        .unwrap();
        assert!(n5.body.contains("BGM ✗ ShowA JP S1 · 请求超时"));
        assert!(n5.body.contains("BGM ✗ ShowA JP S2 · 请求超时"));
    }

    // ── seed_next_record_id ──────────────────────────────────────────────────

    #[test]
    fn seed_next_record_id_only_moves_the_counter_forward() {
        // Seed far in the future, then confirm the next allocation lands past
        // it (no collision with restored history ids).
        super::seed_next_record_id(9_000_000);
        let first = super::next_record_id();
        assert!(first >= 9_000_000);
        let second = super::next_record_id();
        assert!(second > first);

        // A lower seed must never rewind the counter.
        let before = super::next_record_id();
        super::seed_next_record_id(1);
        let after = super::next_record_id();
        assert!(after > before);
    }

    // ── BangumiSyncDiagnostic ────────────────────────────────────────────────

    fn sample_diagnostic() -> super::BangumiSyncDiagnostic {
        super::BangumiSyncDiagnostic {
            series_name: "药屋少女的呢喃".to_owned(),
            original_title: Some("薬屋のひとりごと".to_owned()),
            media_type: "episode".to_owned(),
            season_number: Some(1),
            episodes: vec![5, 6],
            tmdb_id: Some("211089".to_owned()),
            emby_series_premiere: Some("2023-10-22".to_owned()),
            emby_episode_air_date: Some("2023-11-19".to_owned()),
            tmdb_series_premiere: Some("2023-10-21".to_owned()),
            tmdb_episode_air_date: Some("2023-11-18".to_owned()),
            date_preference: "emby".to_owned(),
            genres: "动画|anime".to_owned(),
            title_search_fallback: true,
            history_follow_media_server: false,
            subject_map_hit: true,
            reason: "未匹配到条目（可加 ID 映射）".to_owned(),
            timestamp_ms: 1_700_000_000_000,
        }
    }

    fn record_with_diagnostic(
        diag: Option<super::BangumiSyncDiagnostic>,
    ) -> super::SyncRecord {
        super::SyncRecord {
            id: 7,
            bangumi_diagnostic: diag,
            playback: None,
            timestamp_ms: 1_700_000_000_000,
            title: "药屋少女的呢喃 S1".to_owned(),
            series_title: "药屋少女的呢喃".to_owned(),
            season_label: Some("S1".to_owned()),
            watched_summary: String::new(),
            backfill_count: 0,
            is_movie: false,
            results: vec![super::SyncPlatformResult {
                platform: super::SyncPlatform::Bangumi,
                outcome: super::SyncOutcome::Failed {
                    target_title: "药屋少女的呢喃".to_owned(),
                    reason: "未匹配到条目（可加 ID 映射）".to_owned(),
                    url: None,
                    open_mapping: true,
                    mapping_hint: Some(
                        "tmdb:211089|type:tv|S1 -> bgm:".to_owned(),
                    ),
                    search_url: None,
                },
            }],
        }
    }

    #[test]
    fn diagnostic_round_trips_through_json()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let record = record_with_diagnostic(Some(sample_diagnostic()));
        let json = serde_json::to_string(&record)?;
        let back: super::SyncRecord = serde_json::from_str(&json)?;
        assert_eq!(back, record);
        assert_eq!(back.bangumi_diagnostic, Some(sample_diagnostic()));
        // Optional fields are omitted from the wire format when absent.
        let lean = super::BangumiSyncDiagnostic {
            series_name: "OnlyName".to_owned(),
            media_type: "movie".to_owned(),
            timestamp_ms: 1,
            ..Default::default()
        };
        let lean_json = serde_json::to_string(&lean)?;
        assert!(!lean_json.contains("original_title"));
        assert!(!lean_json.contains("tmdb_id"));
        assert!(!lean_json.contains("emby_episode_air_date"));
        Ok(())
    }

    #[test]
    fn diagnostic_is_omitted_when_none()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let record = record_with_diagnostic(None);
        let json = serde_json::to_string(&record)?;
        assert!(!json.contains("bangumi_diagnostic"));
        Ok(())
    }

    #[test]
    fn legacy_record_json_without_diagnostic_still_deserializes()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // Exactly what an older build wrote: no `bangumi_diagnostic` key.
        let legacy = serde_json::json!({
            "id": 3,
            "timestamp_ms": 1_700_000_000_000u64,
            "title": "进击的巨人 S1",
            "series_title": "进击的巨人",
            "season_label": "S1",
            "watched_summary": "E25",
            "backfill_count": 4,
            "is_movie": false,
            "results": [{
                "platform": "bangumi",
                "outcome": {
                    "kind": "succeeded",
                    "target_title": "进击的巨人",
                    "episodes_summary": "E25"
                }
            }]
        });
        let record: super::SyncRecord = serde_json::from_value(legacy)?;
        assert_eq!(record.id, 3);
        assert_eq!(record.bangumi_diagnostic, None);
        assert_eq!(record.results.len(), 1);

        // Unknown future fields are ignored rather than fatal.
        let with_extra = serde_json::json!({
            "id": 4,
            "timestamp_ms": 1,
            "title": "t",
            "results": [],
            "some_future_field": { "nested": true }
        });
        let record: super::SyncRecord = serde_json::from_value(with_extra)?;
        assert_eq!(record.bangumi_diagnostic, None);
        Ok(())
    }

    #[test]
    fn diagnostic_defaults_fill_missing_fields()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // A partially populated diagnostic (older/newer schema) still parses.
        let partial = serde_json::json!({
            "series_name": "Show",
            "media_type": "episode",
            "reason": "未匹配到条目（可加 ID 映射）"
        });
        let diag: super::BangumiSyncDiagnostic =
            serde_json::from_value(partial)?;
        assert_eq!(diag.series_name, "Show");
        assert_eq!(diag.media_type, "episode");
        assert!(diag.episodes.is_empty());
        assert!(!diag.subject_map_hit);
        assert!(!diag.title_search_fallback);
        assert_eq!(diag.timestamp_ms, 0);
        Ok(())
    }

    #[test]
    fn known_chinese_reasons_translate_only_when_english_requested() {
        for (zh, hant, en) in super::REASON_TRANSLATIONS {
            let english = super::display_reason(zh, NotifyLang::En);
            assert_eq!(english, *en);
            assert!(!english.contains(*zh));
            assert_eq!(super::display_reason(zh, NotifyLang::ZhHant), *hant);
            assert_eq!(super::display_reason(zh, NotifyLang::ZhHans), *zh);
        }
        assert_eq!(
            super::display_reason("请求超时 / 认证已过期", NotifyLang::En),
            "Request timed out / Authentication expired"
        );
        assert_eq!(
            super::display_reason("请求超时 / 认证已过期", NotifyLang::ZhHant),
            "請求逾時 / 驗證已過期"
        );
        assert_eq!(
            super::display_reason("unknown reason", NotifyLang::En),
            "unknown reason"
        );
        assert_eq!(
            super::display_reason("请求超时 / 认证已过期", NotifyLang::ZhHans),
            "请求超时 / 认证已过期"
        );
    }

    #[test]
    fn english_notification_translates_failed_reasons_without_changing_record()
    {
        let record = super::SyncRecord {
            id: 1,
            bangumi_diagnostic: None,
            playback: None,
            timestamp_ms: 0,
            title: "Show S1".to_owned(),
            series_title: "Show".to_owned(),
            season_label: Some("S1".to_owned()),
            watched_summary: "E1".to_owned(),
            backfill_count: 0,
            is_movie: false,
            results: vec![
                super::SyncPlatformResult {
                    platform: super::SyncPlatform::Bangumi,
                    outcome: super::SyncOutcome::Failed {
                        target_title: "Show".to_owned(),
                        reason: "未匹配到条目（可加 ID 映射）".to_owned(),
                        url: None,
                        open_mapping: true,
                        mapping_hint: None,
                        search_url: None,
                    },
                },
                super::SyncPlatformResult {
                    platform: super::SyncPlatform::Trakt,
                    outcome: super::SyncOutcome::Failed {
                        target_title: "Show".to_owned(),
                        reason: "请求超时 / 认证已过期".to_owned(),
                        url: None,
                        open_mapping: false,
                        mapping_hint: None,
                        search_url: None,
                    },
                },
            ],
        };
        let batch = super::SyncBatchSummary {
            timestamp_ms: 0,
            items: vec![record],
        };

        let en =
            format_notification(&batch, SyncNotifyMode::FailureOnly, false)
                .unwrap();
        assert!(
            en.body.contains("No matching item (add an ID mapping)"),
            "body was: {}",
            en.body
        );
        assert_eq!(
            en.rows.first().map(|r| r.value.as_str()),
            Some("No matching item"),
            "clean English Toast row should drop the mapping hint suffix"
        );
        assert!(
            en.body
                .contains("Request timed out / Authentication expired"),
            "body was: {}",
            en.body
        );
        for zh in ["未匹配到条目", "请求超时", "认证已过期"] {
            assert!(!en.body.contains(zh), "body was: {}", en.body);
        }

        // The stored record keeps its original Chinese reason, and the Chinese
        // notification wording is unchanged.
        let stored_reason = batch
            .items
            .first()
            .and_then(|r| r.results.first())
            .and_then(|r| match &r.outcome {
                super::SyncOutcome::Failed { reason, .. } => {
                    Some(reason.as_str())
                }
                _ => None,
            });
        assert_eq!(stored_reason, Some("未匹配到条目（可加 ID 映射）"));
        let zh = format_notification(&batch, SyncNotifyMode::FailureOnly, true)
            .unwrap();
        assert!(zh.body.contains("未匹配到条目（可加 ID 映射）"));
        assert!(zh.body.contains("请求超时 / 认证已过期"));
    }

    #[test]
    fn playback_web_url_and_host_label_strip_secrets_and_validate_scheme() {
        assert_eq!(
            super::sanitize_host_label("user:secret@emby.home:8096/extra?k=1"),
            Some("emby.home:8096".to_owned())
        );
        assert_eq!(
            super::sanitize_host_label("emby.home:8096/emby?user=a@evil.com"),
            Some("emby.home:8096".to_owned())
        );
        assert_eq!(
            super::sanitize_host_label("emby.home:8096/path@attacker.com"),
            Some("emby.home:8096".to_owned())
        );
        assert_eq!(super::sanitize_host_label(r"emby.home\evil.com"), None);
        assert_eq!(
            super::build_playback_web_url(
                "emby",
                "https",
                "user:pass@emby.home:8096",
                "48219"
            ),
            Some(
                "https://emby.home:8096/web/index.html#!/item?id=48219"
                    .to_owned()
            )
        );
        assert_eq!(
            super::build_playback_web_url(
                "jellyfin",
                "https",
                "media.example.com/jellyfin",
                "abc"
            ),
            Some(
                "https://media.example.com/jellyfin/web/index.html#!/details?id=abc"
                    .to_owned()
            )
        );
        assert_eq!(
            super::build_playback_web_url(
                "emby",
                "https",
                "user:pass@media.example.com:8096/emby/",
                "48219"
            ),
            Some(
                "https://media.example.com:8096/emby/web/index.html#!/item?id=48219"
                    .to_owned()
            )
        );
        assert_eq!(
            super::build_playback_web_url(
                "jellyfin",
                "https",
                "media.example.com//jellyfin/",
                "abc"
            ),
            Some(
                "https://media.example.com/jellyfin/web/index.html#!/details?id=abc"
                    .to_owned()
            )
        );
        assert_eq!(
            super::build_playback_web_url(
                "jellyfin",
                "https",
                "media.example.com/jellyfin%20base",
                "abc"
            ),
            Some(
                "https://media.example.com/jellyfin%20base/web/index.html#!/details?id=abc"
                    .to_owned()
            )
        );
        for bad in [
            "media.example.com/jellyfin/../escape",
            "media.example.com/jellyfin/%2e%2e/escape",
            "media.example.com/jellyfin/.%2e/x",
            "media.example.com/jellyfin/%2e./x",
            "media.example.com/jellyfin/%2E%2E/x",
            r"media.example.com\jellyfin",
            "media.example.com/jelly fin",
            "media.example.com/jellyfin?x=1",
            "media.example.com/jellyfin#frag",
        ] {
            assert_eq!(
                super::build_playback_web_url("jellyfin", "https", bad, "1"),
                None,
                "unsafe base path should be rejected: {bad}"
            );
        }
        assert_eq!(
            super::build_playback_web_url(
                "jellyfin",
                "http",
                "jf.local:8096",
                "abc/123"
            ),
            Some(
                "http://jf.local:8096/web/index.html#!/details?id=abc%2F123"
                    .to_owned()
            )
        );
        assert_eq!(
            super::build_playback_web_url(
                "plex",
                "https",
                "plex.home:32400",
                "99"
            ),
            None
        );
        assert_eq!(
            super::build_playback_web_url(
                "emby",
                "file",
                "localhost",
                "C:\\secret.mkv"
            ),
            None
        );
    }

    #[test]
    fn local_only_record_is_actionable_but_never_emits_sync_toast() {
        let rec = SyncRecord {
            id: 901,
            timestamp_ms: 1_700_000_000_000,
            title: "葬送的芙莉莲 S1".to_owned(),
            series_title: "葬送的芙莉莲".to_owned(),
            season_label: Some("S1".to_owned()),
            watched_summary: "E10".to_owned(),
            backfill_count: 0,
            is_movie: false,
            results: vec![],
            bangumi_diagnostic: None,
            playback: Some(super::PlaybackMeta {
                server: "emby".to_owned(),
                item_id: Some("48219".to_owned()),
                series_id: Some("100".to_owned()),
                season_number: Some(1),
                index: Some(10),
                item_type: Some("Episode".to_owned()),
                host_label: Some("emby.home:8096".to_owned()),
                web_url: Some(
                    "http://emby.home:8096/web/index.html#!/item?id=48219"
                        .to_owned(),
                ),
                media_source_id: None,
                session_fingerprint: None,
            }),
        };
        assert!(rec.is_actionable());
        assert!(!rec.has_progress_or_failure());

        let batch = SyncBatchSummary {
            timestamp_ms: 1_700_000_000_000,
            items: vec![rec],
        };
        let retained = batch.retain_actionable();
        assert_eq!(retained.items.len(), 1);
        assert!(
            format_notification(&retained, SyncNotifyMode::All, true).is_none()
        );
    }

    #[test]
    fn n3_toast_rows_omit_rough_symbols_dedup_bgm_labels_and_cap_four_rows()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let batch = SyncBatchSummary {
            timestamp_ms: 1_700_000_000_000,
            items: vec![SyncRecord {
                id: 902,
                timestamp_ms: 1_700_000_000_000,
                title: "葬送的芙莉莲 S1".to_owned(),
                series_title: "葬送的芙莉莲".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E10".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![
                    SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: mk_succeeded(
                            "葬送的芙莉莲",
                            &[10],
                            &[],
                            false,
                            None,
                        ),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: mk_succeeded(
                            "葬送的芙莉莲 第二季",
                            &[],
                            &[1],
                            false,
                            None,
                        ),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome: mk_succeeded(
                            "葬送的芙莉莲 特别篇",
                            &[],
                            &[1],
                            false,
                            None,
                        ),
                    },
                    SyncPlatformResult {
                        platform: SyncPlatform::Trakt,
                        outcome: mk_succeeded(
                            "Frieren",
                            &[10],
                            &[],
                            false,
                            None,
                        ),
                    },
                ],
                bangumi_diagnostic: None,
                playback: None,
            }],
        };

        let notif = format_notification(&batch, SyncNotifyMode::All, true)
            .ok_or("expected notification")?;
        let labels: Vec<&str> =
            notif.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, vec!["Bangumi", "", "", "Trakt"]);
        assert_eq!(
            notif.rows.get(3).map(|r| r.value.as_str()),
            Some("Frieren S1 E10")
        );
        assert_eq!(notif.dedup_group, "kiseki-sync");
        assert!(notif.dedup_tag.len() <= 16);
        for row in &notif.rows {
            for sym in ['✓', '✗', '✕', '⚠'] {
                assert!(
                    !row.value.contains(sym),
                    "rough symbol {sym} leaked into N3 row: {}",
                    row.value
                );
            }
        }
        Ok(())
    }

    #[test]
    fn n3_unmatched_failure_has_no_cross_symbol_or_mapping_suffix()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // Real-world unmatched failure uses the record's own `series_title`
        // (`药屋少女的呢喃` in `sample_batch`), so N3 renders only the clean
        // reason without repeating the show title or adding `✕`/`✗`.
        let batch = sample_batch(
            SyncOutcome::Failed {
                target_title: "药屋少女的呢喃".to_owned(),
                reason: "未匹配到条目（可加 ID 映射）".to_owned(),
                url: None,
                open_mapping: true,
                mapping_hint: None,
                search_url: None,
            },
            mk_succeeded("药屋少女的呢喃", &[5], &[], false, None),
        );
        let notif = format_notification(&batch, SyncNotifyMode::All, true)
            .ok_or("expected notification")?;
        assert_eq!(notif.rows.len(), 2);
        let first = notif.rows.first().ok_or("missing first row")?;
        assert_eq!(first.label, "Bangumi");
        assert_eq!(first.value, "未匹配到条目");
        assert!(first.is_failure);
        assert!(notif.attribution.contains("点击查看轨迹"));
        for sym in ['✓', '✗', '✕', '⚠'] {
            assert!(!first.value.contains(sym));
        }
        Ok(())
    }

    #[test]
    fn notify_lang_from_locale_tag_resolves_three_tiers() {
        assert_eq!(NotifyLang::from_locale_tag("zh-CN"), NotifyLang::ZhHans);
        assert_eq!(
            NotifyLang::from_locale_tag("zh_SG.UTF-8"),
            NotifyLang::ZhHans
        );
        assert_eq!(NotifyLang::from_locale_tag("zh-TW"), NotifyLang::ZhHant);
        assert_eq!(NotifyLang::from_locale_tag("zh-HK"), NotifyLang::ZhHant);
        assert_eq!(NotifyLang::from_locale_tag("zh-Hant"), NotifyLang::ZhHant);
        assert_eq!(
            NotifyLang::from_locale_tag("zh_CN:zh_TW"),
            NotifyLang::ZhHans
        );
        assert_eq!(NotifyLang::from_locale_tag("en-US"), NotifyLang::En);
        assert_eq!(NotifyLang::from_locale_tag("ja"), NotifyLang::En);
        assert_eq!(NotifyLang::from_locale_tag(""), NotifyLang::En);
    }

    #[test]
    fn format_notification_with_lang_renders_traditional_chinese_and_strips_mapping_suffix()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let batch = sample_batch(
            SyncOutcome::Failed {
                target_title: "药屋少女的呢喃".to_owned(),
                reason: "未匹配到条目（可加 ID 映射）".to_owned(),
                url: None,
                open_mapping: true,
                mapping_hint: None,
                search_url: None,
            },
            mk_succeeded("药屋少女的呢喃", &[5], &[3, 4], false, None),
        );
        let hant = format_notification_with_lang(
            &batch,
            SyncNotifyMode::All,
            NotifyLang::ZhHant,
        )
        .ok_or("expected ZhHant notification")?;
        assert!(hant.title.starts_with("同步異常"));
        assert!(hant.body.contains("未符合任何條目（可新增 ID 對應）"));
        assert!(hant.body.contains("回補 2 集"));
        assert_eq!(hant.attribution, "部分異常 · 點擊檢視軌跡");
        let first = hant.rows.first().ok_or("missing first row")?;
        assert_eq!(first.value, "未符合任何條目");
        Ok(())
    }
}
