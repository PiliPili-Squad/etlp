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
}

impl SyncRecord {
    /// Whether any platform result in this record failed or partially failed.
    #[must_use]
    pub fn has_failure(&self) -> bool {
        self.results.iter().any(|r| r.outcome.is_failure_like())
    }

    /// Whether this record contains at least one actionable (non-NoOp) result.
    #[must_use]
    pub fn is_actionable(&self) -> bool {
        self.results.iter().any(|r| r.outcome.is_actionable())
    }

    /// Whether this record contains at least one newly marked or failed result.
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
    /// Remove any `NoOp` platform results and empty records.
    #[must_use]
    pub fn retain_actionable(mut self) -> Self {
        for item in &mut self.items {
            item.results.retain(|r| r.outcome.is_actionable());
        }
        self.items.retain(|item| !item.results.is_empty());
        self
    }

    /// Whether this batch contains at least one failure or partial failure.
    #[must_use]
    pub fn has_failure(&self) -> bool {
        self.items.iter().any(SyncRecord::has_failure)
    }

    /// Whether this batch has any actionable result at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.items.iter().any(SyncRecord::is_actionable)
    }

    /// Whether this batch has at least one newly marked progress or failure
    /// result (batches with only `AlreadyWatched` / `NoOp` return `false`).
    #[must_use]
    pub fn has_progress_or_failure(&self) -> bool {
        self.items.iter().any(SyncRecord::has_progress_or_failure)
    }
}

/// Rendered plain-text desktop notification (title + body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedNotification {
    pub title: String,
    pub body: String,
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

/// Return the standard concise reason when a media-server series lookup
/// returns HTTP 404 (distinct from [`REASON_UNMATCHED`] because adding a
/// Bangumi ID mapping cannot fix a missing media-server item).
pub const REASON_MEDIA_SERVER_NOT_FOUND: &str = "媒体服务器条目不存在";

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

/// Format the backfill segment list for Overview details, truncating only when
/// there are more than 3 segments AND the truncated form is strictly shorter.
fn format_backfill_part(backfilled: &[i64]) -> (String, usize, bool) {
    let (segments, total) = episode_range_segments(backfilled);
    if segments.is_empty() {
        return (String::new(), 0, false);
    }
    let single_segment = segments.len() == 1;
    let full = segments.join(", ");
    if segments.len() > 3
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
    backfill_summary: &str,
    backfill_count: usize,
    backfill_single_segment: bool,
    chinese: bool,
) -> Option<String> {
    if backfill_count == 0 && backfill_summary.is_empty() {
        return None;
    }
    if backfill_single_segment && !backfill_summary.is_empty() {
        return Some(format!("+{backfill_summary}"));
    }
    if backfill_count > 0 {
        return Some(if chinese {
            format!("+{backfill_count}集")
        } else {
            format!("+{backfill_count} eps")
        });
    }
    Some(format!("+{backfill_summary}"))
}

fn format_display_current(current_summary: &str, chinese: bool) -> String {
    if !chinese && current_summary == "电影" {
        "Movie".to_owned()
    } else {
        current_summary.to_owned()
    }
}

fn record_progress_segment(rec: &SyncRecord, chinese: bool) -> String {
    let watched = format_display_current(rec.watched_summary.trim(), chinese);
    if rec.is_movie {
        return if !watched.is_empty() {
            watched
        } else if rec.has_failure() {
            String::new()
        } else if chinese {
            "电影".to_owned()
        } else {
            "Movie".to_owned()
        };
    }
    match (rec.season_label.as_deref(), watched.is_empty()) {
        (Some(season), false) => format!("{season} {watched}"),
        (Some(season), true) => {
            if rec.backfill_count > 0 && !rec.has_failure() {
                if chinese {
                    format!("{season}（历史回填）")
                } else {
                    format!("{season} (Backfill)")
                }
            } else {
                season.to_owned()
            }
        }
        (None, false) => watched,
        (None, true) => {
            if rec.backfill_count > 0 && !rec.has_failure() {
                if chinese {
                    "历史回填".to_owned()
                } else {
                    "Backfill".to_owned()
                }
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
    priority: u8,
    is_failure: bool,
    backfill_count: usize,
}

fn format_collapsed_bgm_summary(
    collapsed: &[ToastLineEntry],
    all_collapsed: bool,
    chinese: bool,
) -> String {
    let count = collapsed.len();
    let has_error = collapsed.iter().any(|e| e.is_failure);
    let total_eps: usize = collapsed
        .iter()
        .fold(0usize, |acc, e| acc.saturating_add(e.backfill_count));
    if has_error {
        if chinese {
            if all_collapsed {
                format!("BGM ⚠ {count} 个条目（含异常）")
            } else {
                format!("BGM ⚠ 另有 {count} 个条目（含异常）")
            }
        } else if all_collapsed {
            format!("BGM ⚠ {count} subjects (with errors)")
        } else {
            format!("BGM ⚠ {count} more subjects (with errors)")
        }
    } else if total_eps > 0 {
        if chinese {
            if all_collapsed {
                format!("BGM ✓ {count} 个条目 +{total_eps}集")
            } else {
                format!("BGM ✓ 另有 {count} 个条目 +{total_eps}集")
            }
        } else if all_collapsed {
            format!("BGM ✓ {count} subjects +{total_eps} eps")
        } else {
            format!("BGM ✓ {count} more subjects +{total_eps} eps")
        }
    } else if chinese {
        if all_collapsed {
            format!("BGM ✓ {count} 个条目")
        } else {
            format!("BGM ✓ 另有 {count} 个条目")
        }
    } else if all_collapsed {
        format!("BGM ✓ {count} subjects")
    } else {
        format!("BGM ✓ {count} more subjects")
    }
}

fn format_collapsed_trakt_summary(
    collapsed: &[ToastLineEntry],
    all_collapsed: bool,
    chinese: bool,
) -> String {
    let count = collapsed.len();
    let has_error = collapsed.iter().any(|e| e.is_failure);
    if has_error {
        if chinese {
            if all_collapsed {
                format!("Trakt ⚠ {count} 项（含异常）")
            } else {
                format!("Trakt ⚠ 另有 {count} 项（含异常）")
            }
        } else if all_collapsed {
            format!("Trakt ⚠ {count} items (with errors)")
        } else {
            format!("Trakt ⚠ {count} more items (with errors)")
        }
    } else if chinese {
        if all_collapsed {
            format!("Trakt ✓ {count} 项")
        } else {
            format!("Trakt ✓ 另有 {count} 项")
        }
    } else if all_collapsed {
        format!("Trakt ✓ {count} items")
    } else {
        format!("Trakt ✓ {count} more items")
    }
}

fn push_budgeted_lines(
    out: &mut Vec<String>,
    entries: &[ToastLineEntry],
    budget: usize,
    is_bgm: bool,
    chinese: bool,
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
            format_collapsed_bgm_summary(entries, true, chinese)
        } else {
            format_collapsed_trakt_summary(entries, true, chinese)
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
            format_collapsed_bgm_summary(rest, false, chinese)
        } else {
            format_collapsed_trakt_summary(rest, false, chinese)
        };
        out.push(summary);
    }
}

/// Format a concise plain-text desktop notification (title + body) for `batch`
/// under `mode`, or return `None` when no desktop notification should be emitted.
///
/// Layout rules:
/// - Batches with only `NoOp` / `AlreadyWatched` outcomes stay silent (`None`).
/// - Title highlights what was just watched (merging same-show multi-season
///   progress as `Show · S1 E25 / S2 E1`; prefixing `同步异常 · ` on errors).
/// - Body lists `BGM` lines first (always retaining subject title and current
///   episode number(s)), then `Trakt` (merging same-show multi-season success
///   into a single compact line), using `+E2–E5` / `+N集` for backfill with no
///   parenthesized "补标" labels or inline semicolons, and strictly caps total
///   body lines at `MAX_TOAST_BODY_LINES` (4) while preserving high-priority
///   BGM and Trakt results.
#[must_use]
pub fn format_notification(
    batch: &SyncBatchSummary,
    mode: SyncNotifyMode,
    chinese: bool,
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
            let seg = record_progress_segment(rec, chinese);
            if !seg.is_empty() && !progress_segments.contains(&seg) {
                progress_segments.push(seg);
            }
        }
        let progress = progress_segments.join(" / ");
        if is_error {
            let prefix = if chinese {
                "同步异常"
            } else {
                "Sync Error"
            };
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
            if chinese {
                format!("同步异常 ({count} 项)")
            } else {
                format!("Sync Error ({count} items)")
            }
        } else if chinese {
            format!("同步完成 ({count} 项)")
        } else {
            format!("Sync Complete ({count} items)")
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
                        chinese,
                    ) {
                        bgm_entries.push(ToastLineEntry {
                            line,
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
        let mut parts: Vec<String> = Vec::new();
        let mut min_prio = 3u8;
        for (rec, outcome) in &trakt_raw {
            min_prio = min_prio.min(outcome.display_priority());
            if let SyncOutcome::Succeeded {
                current_summary,
                backfill_summary,
                backfill_count,
                backfill_single_segment,
                episodes_summary,
                ..
            } = outcome
            {
                let season = rec.season_label.as_deref().unwrap_or_default();
                let mut seg = season.to_owned();
                let cur = format_display_current(current_summary, chinese);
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
                        chinese,
                    ));
                }
                if let Some(bf) = format_toast_backfill(
                    backfill_summary,
                    *backfill_count,
                    *backfill_single_segment,
                    chinese,
                ) {
                    if !seg.is_empty() {
                        seg.push(' ');
                    }
                    seg.push_str(&bf);
                }
                if !seg.is_empty() {
                    parts.push(seg);
                }
            }
        }
        if !parts.is_empty() {
            trakt_entries.push(ToastLineEntry {
                line: format!("Trakt ✓ {}", parts.join(" · ")),
                priority: min_prio,
                is_failure: false,
                backfill_count: 0,
            });
        }
    } else {
        for (rec, outcome) in trakt_raw {
            if let Some(line) =
                format_trakt_toast_line(rec, outcome, single_show, chinese)
            {
                trakt_entries.push(ToastLineEntry {
                    line,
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
    push_budgeted_lines(&mut lines, &bgm_entries, bgm_budget, true, chinese);
    push_budgeted_lines(
        &mut lines,
        &trakt_entries,
        trakt_budget,
        false,
        chinese,
    );

    if lines.is_empty() {
        None
    } else {
        Some(FormattedNotification {
            title,
            body: lines.join("\n"),
        })
    }
}

fn format_bgm_toast_line(
    rec: &SyncRecord,
    outcome: &SyncOutcome,
    single_show: bool,
    same_show_multi_season: bool,
    chinese: bool,
) -> Option<String> {
    let already_label = if chinese {
        "已看过"
    } else {
        "Already watched"
    };
    match outcome {
        SyncOutcome::NoOp => None,
        SyncOutcome::Succeeded {
            target_title,
            current_summary,
            backfill_summary,
            backfill_count,
            backfill_single_segment,
            episodes_summary,
            ..
        } => {
            let mut text = format!("BGM ✓ {target_title}");
            if !rec.is_movie {
                let cur = format_display_current(current_summary, chinese);
                if !cur.is_empty() {
                    text.push(' ');
                    text.push_str(&cur);
                } else if backfill_count == &0 && !episodes_summary.is_empty() {
                    text.push(' ');
                    text.push_str(&format_display_current(
                        episodes_summary,
                        chinese,
                    ));
                }
                if let Some(bf) = format_toast_backfill(
                    backfill_summary,
                    *backfill_count,
                    *backfill_single_segment,
                    chinese,
                ) {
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
                format_display_current(current_summary, chinese)
            } else {
                format_display_current(episodes_summary, chinese)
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
            backfill_summary,
            backfill_count,
            backfill_single_segment,
            episodes_summary,
            reason,
            ..
        } => {
            let mut text = format!("BGM ⚠ {target_title}");
            if !rec.is_movie {
                let cur = format_display_current(current_summary, chinese);
                if !cur.is_empty() {
                    text.push(' ');
                    text.push_str(&cur);
                } else if backfill_count == &0 && !episodes_summary.is_empty() {
                    text.push(' ');
                    text.push_str(&format_display_current(
                        episodes_summary,
                        chinese,
                    ));
                }
                if let Some(bf) = format_toast_backfill(
                    backfill_summary,
                    *backfill_count,
                    *backfill_single_segment,
                    chinese,
                ) {
                    text.push(' ');
                    text.push_str(&bf);
                }
            }
            text.push_str(" · ");
            text.push_str(reason);
            Some(text)
        }
        SyncOutcome::Failed {
            target_title,
            reason,
            ..
        } => {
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

fn format_trakt_toast_line(
    rec: &SyncRecord,
    outcome: &SyncOutcome,
    single_show: bool,
    chinese: bool,
) -> Option<String> {
    let scope_prefix = |target_title: &str| -> String {
        if !single_show {
            return target_title.to_owned();
        }
        if rec.is_movie {
            String::new()
        } else if let Some(season) = rec.season_label.as_deref() {
            season.to_owned()
        } else {
            String::new()
        }
    };

    match outcome {
        SyncOutcome::NoOp => None,
        SyncOutcome::Succeeded {
            target_title,
            current_summary,
            backfill_summary,
            backfill_count,
            backfill_single_segment,
            episodes_summary,
            ..
        } => {
            let mut parts: Vec<String> = Vec::new();
            let prefix = scope_prefix(target_title);
            if !prefix.is_empty() {
                parts.push(prefix);
            }
            let cur = format_display_current(current_summary, chinese);
            if !cur.is_empty() {
                parts.push(cur);
            } else if *backfill_count == 0 && !episodes_summary.is_empty() {
                parts.push(format_display_current(episodes_summary, chinese));
            }
            if let Some(bf) = format_toast_backfill(
                backfill_summary,
                *backfill_count,
                *backfill_single_segment,
                chinese,
            ) {
                parts.push(bf);
            }
            if parts.is_empty() {
                Some("Trakt ✓".to_owned())
            } else {
                Some(format!("Trakt ✓ {}", parts.join(" ")))
            }
        }
        SyncOutcome::AlreadyWatched {
            target_title,
            current_summary,
            episodes_summary,
            ..
        } => {
            let already_label = if chinese {
                "已看过"
            } else {
                "Already watched"
            };
            let prefix = scope_prefix(target_title);
            let cur = if !current_summary.is_empty() {
                format_display_current(current_summary, chinese)
            } else {
                format_display_current(episodes_summary, chinese)
            };
            let mut parts = Vec::new();
            if !prefix.is_empty() {
                parts.push(prefix);
            }
            if !cur.is_empty() {
                parts.push(cur);
            }
            if parts.is_empty() {
                Some(format!("Trakt ✓ {already_label}"))
            } else {
                Some(format!("Trakt ✓ {} · {already_label}", parts.join(" ")))
            }
        }
        SyncOutcome::Partial {
            target_title,
            current_summary,
            backfill_summary,
            backfill_count,
            backfill_single_segment,
            episodes_summary,
            reason,
            ..
        } => {
            let mut parts = Vec::new();
            let prefix = scope_prefix(target_title);
            if !prefix.is_empty() {
                parts.push(prefix);
            }
            let cur = format_display_current(current_summary, chinese);
            if !cur.is_empty() {
                parts.push(cur);
            } else if *backfill_count == 0 && !episodes_summary.is_empty() {
                parts.push(format_display_current(episodes_summary, chinese));
            }
            if let Some(bf) = format_toast_backfill(
                backfill_summary,
                *backfill_count,
                *backfill_single_segment,
                chinese,
            ) {
                parts.push(bf);
            }
            if parts.is_empty() {
                Some(format!("Trakt ⚠ {reason}"))
            } else {
                Some(format!("Trakt ⚠ {} · {reason}", parts.join(" ")))
            }
        }
        SyncOutcome::Failed {
            target_title,
            reason,
            ..
        } => {
            if !single_show && !target_title.is_empty() {
                Some(format!("Trakt ✗ {target_title} · {reason}"))
            } else if let Some(season) =
                rec.season_label.as_deref().filter(|_| !rec.is_movie)
            {
                Some(format!("Trakt ✗ {season} · {reason}"))
            } else {
                Some(format!("Trakt ✗ {reason}"))
            }
        }
    }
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
    fn episode_summary_truncates_backfill_only_over_three_segments() {
        let bf = vec![1, 2, 3, 4, 6, 8, 10];
        let parts = build_episode_summary_parts(&[12], &bf, false);
        assert_eq!(parts.current_summary, "E12");
        assert_eq!(parts.backfill_summary, "E1–E4 等 7 集");
        assert_eq!(parts.backfill_count, 7);
        assert!(!parts.backfill_single_segment);
        assert_eq!(parts.combined_summary, "E12 +E1–E4 等 7 集");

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
            n,
            Some(FormattedNotification {
                title: "铁旅！邂逅铁道少女 · S1 E1".to_owned(),
                body: "BGM ✓ 铁旅！meet with 铁道少女 E1\nTrakt ✓ S1 E1"
                    .to_owned(),
            })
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
            n2,
            Some(FormattedNotification {
                title: "药屋少女的呢喃 · S1 E7–E8".to_owned(),
                body: "BGM ✓ 药屋少女的呢喃 E7–E8 · 已看过\nTrakt ✓ S1 E7–E8"
                    .to_owned(),
            })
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
            format_notification(&movie_batch, SyncNotifyMode::All, true),
            Some(FormattedNotification {
                title: "疯狂动物城2 · 电影".to_owned(),
                body: "BGM ✓ 疯狂动物城2\nTrakt ✓ 电影".to_owned(),
            })
        );
    }

    #[test]
    fn notification_handles_multi_season_and_multi_bgm_without_semicolons() {
        let batch = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![
                SyncRecord {
                    id: 1,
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
        let n = format_notification(&batch, SyncNotifyMode::All, true);
        assert_eq!(
            n,
            Some(FormattedNotification {
                title: "进击的巨人 · S1 E25 / S2 E1 / S3 E2".to_owned(),
                body: concat!(
                    "BGM ✓ 进击的巨人 E25 +4集\n",
                    "BGM ✓ 进击的巨人 第二季 E1\n",
                    "BGM ✓ 进击的巨人 第三季 E2 +E1\n",
                    "Trakt ✓ S1 E25 +4集 · S2 E1 · S3 E2 +E1"
                )
                .to_owned(),
            })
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
        };

        let mixed = sample_batch(ok.clone(), fail.clone());
        assert_eq!(
            format_notification(&mixed, SyncNotifyMode::Off, true),
            None
        );
        let fo = format_notification(&mixed, SyncNotifyMode::FailureOnly, true);
        assert_eq!(
            fo,
            Some(FormattedNotification {
                title: "同步异常 · 药屋少女的呢喃 S1 E5".to_owned(),
                body: "Trakt ✗ S1 · 请求超时".to_owned(),
            })
        );
        let all = format_notification(&mixed, SyncNotifyMode::All, true);
        assert_eq!(
            all,
            Some(FormattedNotification {
                title: "同步异常 · 药屋少女的呢喃 S1 E5".to_owned(),
                body: "BGM ✓ 药屋少女的呢喃 E5 +2集\nTrakt ✗ S1 · 请求超时"
                    .to_owned(),
            })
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
                "BGM ✓ 凡人修仙传 第1部 +E1–E25\n",
                "BGM ✓ 另有 6 个条目 +150集\n",
                "Trakt ✓ S1 E204–E205 +E1–E175"
            ))
        );

        let en = format_notification(&batch, SyncNotifyMode::All, false);
        assert_eq!(
            en.as_ref().map(|n| n.body.as_str()),
            Some(concat!(
                "BGM ✓ 凡人修仙传 第五季 E204–E205\n",
                "BGM ✓ 凡人修仙传 第1部 +E1–E25\n",
                "BGM ✓ 6 more subjects +150 eps\n",
                "Trakt ✓ S1 E204–E205 +E1–E175"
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
                },
            },
        ];
        let bgm_err_batch = SyncBatchSummary {
            timestamp_ms: 0,
            items: vec![SyncRecord {
                id: 1,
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
    fn toast_failure_uses_middle_dot_and_preserves_multi_show_seasons() {
        let single_locked = SyncBatchSummary {
            timestamp_ms: 1,
            items: vec![SyncRecord {
                id: 1,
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
                        },
                    }],
                },
                SyncRecord {
                    id: 2,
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
                        },
                    }],
                },
                SyncRecord {
                    id: 3,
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
                        },
                    }],
                },
                SyncRecord {
                    id: 2,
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
}
