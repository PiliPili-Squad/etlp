//! Structured sync-result events, episode range formatting, and notification
//! filtering helpers shared between `etlp-server` and GUI hosts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use etlp_config::SyncNotifyMode;
use serde::{Deserialize, Serialize};

/// Channel sender used by `etlp-server` to emit aggregated sync batch events
/// to an optional host (e.g. `etlp-gui`). CLI mode leaves this unset (`None`).
pub type SyncNotifySender =
    tokio::sync::mpsc::UnboundedSender<SyncBatchSummary>;

static NEXT_RECORD_ID: AtomicU64 = AtomicU64::new(1);

/// Next monotonic record ID within the current process.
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

/// External sync platform reported in a notification or Overview record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPlatform {
    Bangumi,
    Trakt,
}

impl SyncPlatform {
    /// Display name used in notifications.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Bangumi => "Bangumi",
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
        episodes_summary: String,
        url: Option<String>,
    },
    /// Some items succeeded while others failed or remained unmatched.
    Partial {
        target_title: String,
        episodes_summary: String,
        url: Option<String>,
        reason: String,
    },
    /// Sync failed for this entry.
    Failed {
        target_title: String,
        reason: String,
        url: Option<String>,
    },
    /// Intentional no-op (disabled, unconfigured, skipped, or already watched).
    NoOp,
}

impl SyncOutcome {
    /// Whether this outcome represents a failure or partial failure.
    #[must_use]
    pub const fn is_failure_like(&self) -> bool {
        matches!(self, Self::Partial { .. } | Self::Failed { .. })
    }

    /// Whether this outcome is worth storing in Overview or considering for
    /// notifications.
    #[must_use]
    pub const fn is_actionable(&self) -> bool {
        !matches!(self, Self::NoOp)
    }
}

/// Per-platform result attached to a [`SyncRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPlatformResult {
    pub platform: SyncPlatform,
    pub outcome: SyncOutcome,
}

/// One media/subject entry shown in the Overview recent-sync list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRecord {
    pub id: u64,
    pub timestamp_ms: u64,
    pub title: String,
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
}

/// Aggregated results from a single playback settlement batch (regular stop or
/// orphan session recovery). May contain multiple [`SyncRecord`] items when a
/// session spans multiple shows, seasons, or Bangumi split-arc subjects.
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
}

/// Build the Bangumi web page URL for a subject ID.
#[must_use]
pub fn bangumi_subject_url(subject_id: u64) -> String {
    format!("https://bgm.tv/subject/{subject_id}")
}

/// Build a Trakt web search URL, falling back `tmdb` → `tvdb` → `imdb`.
#[must_use]
pub fn trakt_search_url(
    ids: &etlp_sync::TraktIds,
    is_movie: bool,
) -> Option<String> {
    let media_type = if is_movie { "movie" } else { "show" };
    if let Some(tmdb) = ids.tmdb {
        return Some(format!(
            "https://trakt.tv/search/tmdb/{tmdb}?id_type={media_type}"
        ));
    }
    if let Some(tvdb) = ids.tvdb {
        return Some(format!(
            "https://trakt.tv/search/tvdb/{tvdb}?id_type={media_type}"
        ));
    }
    if let Some(imdb) = ids.imdb.as_deref()
        && !imdb.is_empty()
    {
        return Some(format!(
            "https://trakt.tv/search/imdb/{imdb}?id_type={media_type}"
        ));
    }
    None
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
pub fn classify_media_server_error(
    err: &etlp_net::NetError,
) -> &'static str {
    match err {
        etlp_net::NetError::Request { source, .. }
            if source.is_timeout() =>
        {
            "请求超时"
        }
        etlp_net::NetError::Request { .. } => "网络错误",
        etlp_net::NetError::Decode { source, .. }
            if source.is_timeout() =>
        {
            "请求超时"
        }
        etlp_net::NetError::Decode { .. } => "响应解析失败",
        etlp_net::NetError::Status { status, .. }
            if *status == 401 || *status == 403 =>
        {
            "认证已过期"
        }
        etlp_net::NetError::Status { status, .. } if *status == 404 => {
            REASON_UNMATCHED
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

/// Format the backfill segment list, truncating only when there are more than
/// 3 segments AND the truncated form is strictly shorter.
fn format_backfill_part(backfilled: &[i64]) -> String {
    let (segments, total) = episode_range_segments(backfilled);
    if segments.is_empty() {
        return String::new();
    }
    let full = segments.join(", ");
    if segments.len() > 3
        && let Some(first_seg) = segments.first()
    {
        let short = format!("{first_seg} 等 {total} 集");
        if short.chars().count() < full.chars().count() {
            return short;
        }
    }
    full
}

/// Format newly watched and backfilled episodes separately using range
/// compression (e.g. `E5–E6 (补标 E2, E4)`).
#[must_use]
pub fn format_episode_summary(
    current: &[i64],
    backfilled: &[i64],
    is_movie: bool,
) -> String {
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

    let cur_str = format_episode_ranges(&cur_nums);
    let bf_str = format_backfill_part(&bf_filtered);

    match (cur_str.is_empty(), bf_str.is_empty()) {
        (false, false) => format!("{cur_str} (补标 {bf_str})"),
        (false, true) => cur_str,
        (true, false) => format!("补标 {bf_str}"),
        (true, true) => {
            if is_movie {
                "电影".to_owned()
            } else {
                String::new()
            }
        }
    }
}

/// Format a concise desktop notification body for `batch` under `mode`, or
/// return `None` when no desktop notification should be emitted.
#[must_use]
pub fn format_notification_body(
    batch: &SyncBatchSummary,
    mode: SyncNotifyMode,
) -> Option<String> {
    if mode == SyncNotifyMode::Off {
        return None;
    }

    let mut lines = Vec::new();
    for item in &batch.items {
        for result in &item.results {
            let platform = result.platform.display_name();
            match (&result.outcome, mode) {
                (SyncOutcome::NoOp, _) => {}
                (
                    SyncOutcome::Succeeded {
                        target_title,
                        episodes_summary,
                        ..
                    },
                    SyncNotifyMode::All,
                ) => {
                    if episodes_summary.is_empty() {
                        lines.push(format!("{platform} ✓ {target_title}"));
                    } else {
                        lines.push(format!(
                            "{platform} ✓ {target_title} {episodes_summary}"
                        ));
                    }
                }
                (
                    SyncOutcome::Succeeded { .. },
                    SyncNotifyMode::FailureOnly,
                ) => {}
                (
                    SyncOutcome::Partial {
                        target_title,
                        episodes_summary,
                        reason,
                        ..
                    },
                    _,
                ) => {
                    if episodes_summary.is_empty() {
                        lines.push(format!(
                            "{platform} ⚠ {target_title}：{reason}"
                        ));
                    } else {
                        lines.push(format!(
                            "{platform} ⚠ {target_title} {episodes_summary}：{reason}"
                        ));
                    }
                }
                (
                    SyncOutcome::Failed {
                        target_title,
                        reason,
                        ..
                    },
                    _,
                ) => {
                    lines
                        .push(format!("{platform} ✗ {target_title}：{reason}"));
                }
                (_, SyncNotifyMode::Off) => {}
            }
        }
    }

    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Whether `batch` should emit a desktop notification under `mode`.
#[must_use]
pub fn should_notify(batch: &SyncBatchSummary, mode: SyncNotifyMode) -> bool {
    format_notification_body(batch, mode).is_some()
}

/// Build a concise display title for a series/episode entry.
#[must_use]
pub fn media_entry_title(
    series_name: &str,
    media_title: &str,
    season_number: Option<i64>,
    is_movie: bool,
) -> String {
    let base = if !series_name.trim().is_empty() {
        series_name.trim()
    } else {
        media_title.trim()
    };
    if is_movie {
        base.to_owned()
    } else if let Some(s) = season_number.filter(|&s| s >= 0) {
        format!("{base} S{s}")
    } else {
        base.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn episode_summary_separates_current_and_backfill() {
        assert_eq!(
            format_episode_summary(&[5, 6], &[2, 4, 5], false),
            "E5–E6 (补标 E2, E4)"
        );
        assert_eq!(format_episode_summary(&[5], &[], false), "E5");
        assert_eq!(format_episode_summary(&[], &[2, 4], false), "补标 E2, E4");
        assert_eq!(format_episode_summary(&[], &[], true), "电影");
    }

    #[test]
    fn episode_summary_truncates_backfill_only_over_three_segments() {
        let bf = vec![1, 2, 3, 4, 6, 8, 10];
        assert_eq!(
            format_episode_summary(&[12], &bf, false),
            "E12 (补标 E1–E4 等 7 集)"
        );
        let short_bf = vec![1, 3, 5];
        assert_eq!(
            format_episode_summary(&[6], &short_bf, false),
            "E6 (补标 E1, E3, E5)"
        );
    }

    #[test]
    fn trakt_search_url_falls_back_in_order() {
        let all = etlp_sync::TraktIds {
            trakt: None,
            slug: None,
            tmdb: Some(10),
            tvdb: Some(20),
            imdb: Some("tt123".to_owned()),
        };
        assert_eq!(
            trakt_search_url(&all, false).as_deref(),
            Some("https://trakt.tv/search/tmdb/10?id_type=show")
        );
        let tvdb_only = etlp_sync::TraktIds {
            trakt: None,
            slug: None,
            tmdb: None,
            tvdb: Some(20),
            imdb: Some("tt123".to_owned()),
        };
        assert_eq!(
            trakt_search_url(&tvdb_only, true).as_deref(),
            Some("https://trakt.tv/search/tvdb/20?id_type=movie")
        );
        let imdb_only = etlp_sync::TraktIds {
            trakt: None,
            slug: None,
            tmdb: None,
            tvdb: None,
            imdb: Some("tt123".to_owned()),
        };
        assert_eq!(
            trakt_search_url(&imdb_only, false).as_deref(),
            Some("https://trakt.tv/search/imdb/tt123?id_type=show")
        );
        let empty = etlp_sync::TraktIds::default();
        assert_eq!(trakt_search_url(&empty, false), None);
    }

    #[test]
    fn notification_filtering_honours_all_modes_and_noop() {
        let ok = SyncOutcome::Succeeded {
            target_title: "药屋少女的呢喃".to_owned(),
            episodes_summary: "E5 (补标 E2, E4)".to_owned(),
            url: Some("https://bgm.tv/subject/1".to_owned()),
        };
        let fail = SyncOutcome::Failed {
            target_title: "药屋少女的呢喃 S1".to_owned(),
            reason: "请求超时".to_owned(),
            url: None,
        };

        let mixed = sample_batch(ok.clone(), fail.clone());
        assert_eq!(format_notification_body(&mixed, SyncNotifyMode::Off), None);
        let fo_body =
            format_notification_body(&mixed, SyncNotifyMode::FailureOnly);
        assert_eq!(
            fo_body.as_deref(),
            Some("Trakt ✗ 药屋少女的呢喃 S1：请求超时")
        );
        let all_body = format_notification_body(&mixed, SyncNotifyMode::All);
        assert_eq!(
            all_body.as_deref(),
            Some(
                "Bangumi ✓ 药屋少女的呢喃 E5 (补标 E2, E4)\nTrakt ✗ 药屋少女的呢喃 S1：请求超时"
            )
        );

        let all_ok = sample_batch(ok, SyncOutcome::NoOp);
        assert_eq!(
            format_notification_body(&all_ok, SyncNotifyMode::FailureOnly),
            None
        );
        assert!(should_notify(&all_ok, SyncNotifyMode::All));

        let noop_only = sample_batch(SyncOutcome::NoOp, SyncOutcome::NoOp);
        assert_eq!(
            format_notification_body(&noop_only, SyncNotifyMode::All),
            None
        );
        assert!(noop_only.is_empty());
    }
}
