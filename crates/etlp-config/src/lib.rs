//! TOML configuration loading and string-match rules for etlp.
//!
//! Wraps the on-disk `config.toml` file and exposes typed section structs.
//! Every field carries a sensible default so a minimal config file only needs
//! to specify the keys that differ from the defaults.

pub mod matching;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use etlp_core::ChaptersPriority;
use serde::Deserialize;
use thiserror::Error;

/// Errors raised while locating or parsing the configuration file.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// No `config.toml` existed in the search directory.
    #[error("no config file found in {0}")]
    NotFound(PathBuf),

    /// The file could not be read.
    #[error("failed to read config {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The file was not valid TOML.
    #[error("failed to parse config {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
}

/// Convenience alias for config results.
pub type Result<T> = std::result::Result<T, ConfigError>;

// ── Section structs ───────────────────────────────────────────────────────────

/// `[emby]` section — player selection and launch options.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EmbySection {
    /// Player to launch (`mpv` / `vlc` / `mpc` / `potplayer` / `iina` / …).
    pub player: String,
    /// Launch the player in full-screen mode.
    pub fullscreen: bool,
    /// Mute audio on launch (mpv `--mute=yes`).
    pub disable_audio: bool,
}

impl Default for EmbySection {
    fn default() -> Self {
        Self {
            player: "mpv".to_owned(),
            fullscreen: false,
            disable_audio: false,
        }
    }
}

/// Bounds for `[dev] log_max_size_mb` (in mebibytes). These mirror the clamps
/// `etlp-logging`'s `LogRotation::from_mb` applies at consumption; keep the two
/// in sync. Enforced again at load time so a hand-edited config can never push
/// an out-of-range value into the app state or the GUI.
pub const LOG_MAX_SIZE_MB_MIN: u64 = 20;
pub const LOG_MAX_SIZE_MB_MAX: u64 = 200;

/// Bounds for `[dev] log_max_files` (the active file included). Mirror
/// `etlp-logging`'s `MAX_MAX_FILES`; see [`LOG_MAX_SIZE_MB_MIN`].
pub const LOG_MAX_FILES_MIN: usize = 1;
pub const LOG_MAX_FILES_MAX: usize = 14;

/// Default completion threshold percentage.
pub const DEFAULT_COMPLETION_PERCENT: u32 = 90;

/// Smallest valid completion threshold percentage.
pub const COMPLETION_PERCENT_MIN: u32 = 1;

/// Largest valid completion threshold percentage.
pub const COMPLETION_PERCENT_MAX: u32 = 100;

/// Default seconds to rewind when saving resume progress (`0` = exact position).
pub const DEFAULT_RESUME_REWIND_SEC: u32 = 0;

/// Largest valid resume rewind offset in seconds.
pub const RESUME_REWIND_SEC_MAX: u32 = 60;

/// Default local HTTP listen port. Kept at the historical value so existing
/// userscripts and installations continue to work after migration.
pub const DEFAULT_LISTEN_PORT: u32 = 58_000;

/// Smallest valid TCP port accepted for the local HTTP server.
pub const LISTEN_PORT_MIN: u32 = 1;

/// Largest valid TCP port accepted for the local HTTP server.
pub const LISTEN_PORT_MAX: u32 = u16::MAX as u32;

/// `[server]` section — local HTTP service options.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerSection {
    /// Local HTTP listen port for the browser userscript and callbacks.
    pub listen_port: u32,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            listen_port: DEFAULT_LISTEN_PORT,
        }
    }
}

/// `[dev]` section — developer / advanced options.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DevSection {
    /// Absolute path to the player binary; overrides `emby.player` for lookup.
    pub player_path: Option<String>,
    /// mpv `--input-ipc-server` socket path; enables IPC control.
    pub mpv_input_ipc_server: Option<String>,
    /// Enable log masking (mix sensitive tokens into placeholder text).
    pub mix_log: bool,
    /// Minimum log level: `trace` / `debug` / `info` / `warn` / `error`.
    pub log_level: String,
    /// Optional path to a log file; absent means stderr only.
    pub log_file: Option<PathBuf>,
    /// Maximum size of a single log file, in megabytes, before it rotates.
    pub log_max_size_mb: u64,
    /// Maximum number of log files to keep (the active file included).
    pub log_max_files: usize,
    /// Kill leftover player processes on startup.
    pub kill_process_at_start: bool,
    /// Proxy for HTTP traffic (`http://host:port`).  Also forwarded to the
    /// player via `--http-proxy` when it speaks HTTP/HTTPS.
    pub proxy_http: Option<String>,
    /// Proxy for HTTPS traffic.  Usually an HTTP proxy server that speaks
    /// CONNECT tunnelling (`http://host:port`), but can also be `https://`.
    pub proxy_https: Option<String>,
    /// When `false`, all proxy URLs are retained but every connection is made
    /// directly.  Private IP ranges (RFC 1918) are always bypassed.
    pub proxy_enabled: bool,
    /// Disable TLS certificate verification (insecure; for local dev only).
    pub skip_certificate_verify: bool,
    /// Hosts whose `.strm` files are played in-place without redirect.
    pub strm_direct_host: Vec<String>,
    /// `[from, to, …]` pairs used to rewrite the resolved stream URL.
    pub stream_redirect: Vec<String>,
    /// Hosts probed for a 30x redirect before handing the URL to the player.
    pub redirect_check_host: Vec<String>,
    /// Literal prefix prepended to the stream URL.
    pub stream_prefix: Vec<String>,
    /// Path prefixes that force read-from-disk mode.
    pub force_disk_mode_path: Vec<String>,
    /// Ordered keywords for multi-version preference (first wins).
    pub version_prefer: Vec<String>,
    /// Ordered keywords for subtitle selection.
    pub subtitle_priority: Vec<String>,
    /// Prepend the server title to the player window title.
    pub pretty_title: bool,
    /// Fill remaining playlist slots using `version_prefer` order.
    pub version_prefer_for_playlist: bool,
    /// Bearer token required by `GET /send_media_file`; absent or empty makes
    /// the endpoint reject requests.
    pub http_server_token: Option<String>,
    /// Optional base URL of a remote `etlp` server (e.g. `http://192.168.1.2:58000`)
    /// used by `POST /playMediaFile` to fall back to `/send_media_file` when the
    /// translated local file does not exist on disk.
    pub server_side_href: Option<String>,
    /// Extra hostnames accepted in the local HTTP server's `Host` header
    /// (loopback names and IP literals are always accepted). Useful when the
    /// server is accessed through a LAN / mDNS / Tailscale hostname.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Ordered keywords for cross-version subtitle fallback extraction.
    ///
    /// When the selected media version has no subtitle, etlp scans other
    /// available versions and picks the first subtitle track whose
    /// `"{title},{display_title}"` matches one of these keywords.
    pub sub_extract_priority: Vec<String>,
    /// Character-translation pairs for `media_title`, in full-width-comma
    /// (`，`) separated format: `src1，dst1，src2，dst2，…`
    ///
    /// Example: `'，＇，"，＂` maps ASCII quotes to their full-width equivalents.
    /// Empty string disables translation.
    pub media_title_translate: String,
    /// Custom `User-Agent` for normal HTTP requests.
    ///
    /// Absent or empty falls back to the built-in default (`"etlp"`).
    /// Download and prefetch clients always use their own fixed User-Agents
    /// regardless of this setting.
    pub user_agent: Option<String>,
    /// When true, skip realtime playback progress heartbeats to Emby/Jellyfin.
    /// On player exit the final stop position is still reported (or the item
    /// is marked played once the completion threshold is reached). Plex is
    /// unaffected.
    pub disable_progress_report: bool,
    /// Playback completion threshold percentage (1–100, default 90).
    pub completion_percent: u32,
    /// Optional seconds to pull back when saving incomplete resume progress
    /// (`0–60`, default `0` = exact stop position).
    pub resume_rewind_sec: u32,
    /// Strategy for injecting Emby/Jellyfin chapter markers into mpv
    /// (`fallback` / `override` / `off`, default `fallback`).
    pub chapters_priority: ChaptersPriority,
}

impl Default for DevSection {
    fn default() -> Self {
        Self {
            player_path: None,
            mpv_input_ipc_server: None,
            mix_log: true,
            log_level: "info".to_owned(),
            log_file: None,
            log_max_size_mb: 50,
            log_max_files: 7,
            kill_process_at_start: false,
            proxy_http: None,
            proxy_https: None,
            proxy_enabled: false,
            skip_certificate_verify: false,
            strm_direct_host: Vec::new(),
            stream_redirect: Vec::new(),
            redirect_check_host: Vec::new(),
            stream_prefix: Vec::new(),
            force_disk_mode_path: Vec::new(),
            version_prefer: Vec::new(),
            subtitle_priority: Vec::new(),
            pretty_title: true,
            version_prefer_for_playlist: true,
            http_server_token: None,
            server_side_href: None,
            allowed_hosts: Vec::new(),
            sub_extract_priority: Vec::new(),
            media_title_translate: String::new(),
            user_agent: None,
            disable_progress_report: false,
            completion_percent: DEFAULT_COMPLETION_PERCENT,
            resume_rewind_sec: DEFAULT_RESUME_REWIND_SEC,
            chapters_priority: ChaptersPriority::Fallback,
        }
    }
}

/// Strategy for selecting sibling episode versions in an Emby / Jellyfin
/// season playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaylistVersionSelection {
    /// Follow the currently playing episode's version without falling back to
    /// `dev.version_prefer`.
    FollowOnly,
    /// Follow the currently playing episode's version, falling back to
    /// `dev.version_prefer` when a sibling lacks the matching version.
    #[default]
    FollowWithPrefer,
    /// Keep the currently playing episode anchored and pick every sibling
    /// episode directly by `dev.version_prefer` priority.
    PreferOnly,
}

impl PlaylistVersionSelection {
    /// Stable TOML / DTO string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FollowOnly => "follow_only",
            Self::FollowWithPrefer => "follow_with_prefer",
            Self::PreferOnly => "prefer_only",
        }
    }

    /// Equivalent legacy `[dev].version_prefer_for_playlist` boolean value
    /// written alongside `version_selection` for rollback compatibility.
    #[must_use]
    pub const fn legacy_prefer_enabled(self) -> bool {
        !matches!(self, Self::FollowOnly)
    }
}

/// `[playlist]` section — playlist assembly options.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PlaylistSection {
    /// Maximum episodes in the player playlist (`0` = no limit).
    pub item_limit: u32,
    /// Regex that selects one version per episode (empty = no filter).
    pub version_filter: String,
    /// Multi-version selection strategy for season playlists.
    pub version_selection: PlaylistVersionSelection,
}

/// Internal deserialisation target for `[playlist]` that distinguishes an
/// omitted `version_selection` key (derived from legacy
/// `dev.version_prefer_for_playlist`) from an explicit value (which always
/// takes precedence).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RawPlaylistSection {
    item_limit: u32,
    version_filter: String,
    version_selection: Option<PlaylistVersionSelection>,
}

/// `[dandan]` section — local DanDanPlay integration.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DanDanSection {
    /// Local DanDanPlay API port.
    pub port: u16,
    /// Optional API key for DanDanPlay.
    pub api_key: Option<String>,
}

impl Default for DanDanSection {
    fn default() -> Self {
        Self {
            port: 8080,
            api_key: None,
        }
    }
}

/// Update release channel checked by the GUI updater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// Upstream official releases (`PiliPili-Team/etlp`).
    #[default]
    Stable,
    /// Nightly pre-release builds (`PiliPili-Squad/etlp`, `nightly` tag),
    /// while still surfacing newer upstream stable releases.
    Nightly,
}

/// Controls when desktop notifications are emitted for Bangumi / Trakt sync
/// outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncNotifyMode {
    /// Never emit desktop notifications for sync outcomes.
    Off,
    /// Emit desktop notifications only on failures or partial failures.
    #[default]
    FailureOnly,
    /// Emit desktop notifications on both successful progress updates and failures.
    All,
}

impl SyncNotifyMode {
    /// Stable TOML/DTO string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::FailureOnly => "failure_only",
            Self::All => "all",
        }
    }
}

/// Primary action triggered when clicking an Emby / Jellyfin node in the Home
/// Overview timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineNodeAction {
    /// Open the media server item page in the external browser (default).
    #[default]
    OpenWeb,
    /// Resolve live stream info and launch the local player directly.
    DirectPlay,
}

impl TimelineNodeAction {
    /// Stable TOML/DTO string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenWeb => "open_web",
            Self::DirectPlay => "direct_play",
        }
    }

    /// Whether direct local playback from timeline nodes is enabled.
    #[must_use]
    pub const fn is_direct_play(self) -> bool {
        matches!(self, Self::DirectPlay)
    }
}

/// Episode targeting strategy used when direct-playing a series episode node
/// from the Home Overview timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineEpisodeTarget {
    /// Strictly play the episode recorded on the clicked timeline node (default).
    #[default]
    ExactRecorded,
    /// Advance to the next unwatched episode in the same season when the
    /// recorded episode is already marked watched on the media server.
    NextUnwatched,
}

impl TimelineEpisodeTarget {
    /// Stable TOML/DTO string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExactRecorded => "exact_recorded",
            Self::NextUnwatched => "next_unwatched",
        }
    }
}

/// Default number of recent sync records kept when local persistence is on.
///
/// `0` in the config means "unlimited", so this is only the fallback used when
/// the key is absent.
pub const DEFAULT_RECENT_SYNC_LIMIT: usize = 100;

fn default_recent_sync_limit() -> usize {
    DEFAULT_RECENT_SYNC_LIMIT
}

/// `[gui]` section — download and cache options.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GuiSection {
    /// Download speed cap in MiB/s (0 = unlimited).
    pub speed_limit_mb: u64,
    /// Directory for the download cache; defaults to `{working_dir}/cache`.
    pub server_cache_path: Option<PathBuf>,
    /// Directory for saving downloaded media files.
    ///
    /// When absent etlp uses the platform default (`~/Downloads` on macOS/Linux,
    /// `%USERPROFILE%\Downloads` on Windows).
    pub download_dir: Option<PathBuf>,
    /// Launch hidden to the tray instead of showing the main window. Pairs with
    /// OS autostart so the app starts quietly on login.
    pub silent_start: bool,
    /// Periodically check GitHub for a newer release and surface an update hint.
    pub check_update: bool,
    /// Release channel used when checking for and installing updates.
    ///
    /// `None` means the user has not explicitly pinned a channel, so the GUI
    /// follows the running build's channel (nightly builds default to `Nightly`,
    /// release builds default to `Stable`).
    pub update_channel: Option<UpdateChannel>,
    /// Legacy launch-at-login flag. The OS registration (LaunchAgent) is now the
    /// source of truth; this field is read only once, to carry an old AppleScript
    /// preference forward, after which the migration strips it from the config.
    pub autostart: bool,
    /// Controls desktop notification emission for Bangumi / Trakt sync results.
    pub sync_notify_mode: SyncNotifyMode,
    /// Whether the first-run onboarding flow has been completed (or skipped).
    /// Defaults to `false` so brand-new installs see the onboarding once; users
    /// upgrading from an older version already have `player.exe` configured and
    /// are never interrupted, because the onboarding gate also requires an empty
    /// `player.exe`.
    #[serde(default)]
    pub onboarding_completed: bool,
    /// Persist recent sync records to the local data directory so the Overview
    /// list survives restarts and upgrades. Defaults to enabled.
    #[serde(default = "default_true")]
    pub persist_recent_syncs: bool,
    /// Maximum number of persisted recent sync records. `0` means unlimited —
    /// no artificial upper bound is applied.
    #[serde(default = "default_recent_sync_limit")]
    pub recent_sync_limit: usize,
    /// Primary click behavior for Emby / Jellyfin timeline nodes.
    #[serde(default)]
    pub timeline_node_action: TimelineNodeAction,
    /// Episode targeting strategy when `timeline_node_action = "direct_play"`.
    #[serde(default)]
    pub timeline_episode_target: TimelineEpisodeTarget,
}

impl Default for GuiSection {
    fn default() -> Self {
        Self {
            speed_limit_mb: 0,
            server_cache_path: None,
            download_dir: None,
            silent_start: true,
            check_update: true,
            update_channel: None,
            autostart: false,
            sync_notify_mode: SyncNotifyMode::default(),
            onboarding_completed: false,
            persist_recent_syncs: true,
            recent_sync_limit: DEFAULT_RECENT_SYNC_LIMIT,
            timeline_node_action: TimelineNodeAction::default(),
            timeline_episode_target: TimelineEpisodeTarget::default(),
        }
    }
}

fn default_redirect_uri() -> String {
    trakt_redirect_uri(DEFAULT_LISTEN_PORT)
}

/// Return the local Trakt OAuth callback URI for the given server port.
#[must_use]
pub fn trakt_redirect_uri(listen_port: u32) -> String {
    format!("http://localhost:{listen_port}/trakt_auth")
}

/// Lower bound (seconds) for the repeated-mark throttle window.
pub const MIN_DUPLICATE_THROTTLE_SECS: u64 = 0;

/// Upper bound (seconds) for the repeated-mark throttle window (30 days).
pub const MAX_DUPLICATE_THROTTLE_SECS: u64 = 2_592_000;

/// Throttle window (seconds) used when the key is absent, e.g. a config written
/// before the field existed (older versions hard-coded 600s; migrated installs
/// adopt this shorter, configurable default).
pub const DEFAULT_DUPLICATE_THROTTLE_SECS: u64 = 300;

fn default_duplicate_throttle_secs() -> u64 {
    DEFAULT_DUPLICATE_THROTTLE_SECS
}

/// Public Trakt `Client ID` baked in at build time.
///
/// Official release builds inject `KISEKI_TRAKT_CLIENT_ID` so users can
/// authorize Kiseki against Trakt without registering their own API
/// application. Builds without the environment variable resolve to `None` and
/// keep working as long as the user supplies a personal `client_id`.
pub const TRAKT_BUILTIN_CLIENT_ID: Option<&str> =
    option_env!("KISEKI_TRAKT_CLIENT_ID");

/// `[trakt]` section — Trakt.tv scrobble integration.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct TraktSection {
    /// Master switch for Trakt synchronization. Defaults to enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub client_id: String,
    pub client_secret: String,
    /// Trakt username (not the display nickname) used for history lookups.
    pub user_name: String,
    /// OAuth redirect URI registered with Trakt.
    #[serde(default = "default_redirect_uri")]
    pub redirect_uri: String,
    /// Comma-separated host keywords that trigger the Trakt scrobble.
    pub enable_host: String,
    /// Allow re-marking the same episode/movie within a single process run.
    /// When `false` (default), each item is marked at most once per run in
    /// memory (restarting the app allows re-watching later). When `true`,
    /// re-watching records another play subject to `duplicate_throttle_secs`.
    /// Backfill of earlier episodes is always de-duplicated against the
    /// existing history regardless of this flag.
    pub allow_duplicate: bool,
    /// Throttle window, in seconds, applied when `allow_duplicate` is `true`:
    /// finishing the same item again within this window is recorded only once
    /// (`0` disables throttling). Ignored when `allow_duplicate` is `false`.
    /// Configs predating this field migrate to [`DEFAULT_DUPLICATE_THROTTLE_SECS`].
    #[serde(default = "default_duplicate_throttle_secs")]
    pub duplicate_throttle_secs: u64,
}

impl TraktSection {
    /// Effective repeated-mark throttle window.
    #[must_use]
    pub fn duplicate_throttle(&self) -> Duration {
        Duration::from_secs(
            self.duplicate_throttle_secs.clamp(
                MIN_DUPLICATE_THROTTLE_SECS,
                MAX_DUPLICATE_THROTTLE_SECS,
            ),
        )
    }

    /// Effective Trakt `Client ID`: the user-configured value when non-empty,
    /// otherwise the compile-time built-in [`TRAKT_BUILTIN_CLIENT_ID`].
    ///
    /// Returns `None` when neither source is available, which lets callers skip
    /// Trakt work instead of issuing requests with an empty API key.
    #[must_use]
    pub fn effective_client_id(&self) -> Option<&str> {
        let configured = self.client_id.trim();
        if !configured.is_empty() {
            return Some(configured);
        }
        TRAKT_BUILTIN_CLIENT_ID
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Whether this build carries a usable built-in Trakt `Client ID`.
    #[must_use]
    pub fn has_builtin_client_id() -> bool {
        TRAKT_BUILTIN_CLIENT_ID
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
    }

    /// Whether the user configured a personal `Client ID` (legacy/app-owner
    /// setup) rather than relying on the built-in one.
    #[must_use]
    pub fn using_custom_client_id(&self) -> bool {
        !self.client_id.trim().is_empty()
    }

    /// Effective Trakt `Client Secret`: the trimmed user-configured value while
    /// a personal `Client ID` is in use, otherwise an empty string.
    ///
    /// The built-in Kiseki `Client ID` is a public device-flow application that
    /// has no secret. Forwarding a leftover `client_secret` from an earlier
    /// personal app would send credentials that do not belong to that Client
    /// ID, so it is always dropped in that case.
    #[must_use]
    pub fn effective_client_secret(&self) -> &str {
        if self.using_custom_client_id() {
            self.client_secret.trim()
        } else {
            ""
        }
    }
}

impl Default for TraktSection {
    fn default() -> Self {
        Self {
            enabled: true,
            client_id: String::new(),
            client_secret: String::new(),
            user_name: String::new(),
            redirect_uri: default_redirect_uri(),
            enable_host: ".".to_owned(),
            allow_duplicate: false,
            duplicate_throttle_secs: DEFAULT_DUPLICATE_THROTTLE_SECS,
        }
    }
}

fn default_bangumi_genres() -> String {
    "动画|anime".to_owned()
}

fn default_true() -> bool {
    true
}

/// Emby's built-in public TMDB API key, used as a fallback when the user has
/// not configured a personal key. This is the key shipped with Emby server
/// itself and is safe to use as a read-only fallback.
pub const TMDB_BUILTIN_API_KEY: &str = "f6bd687ffa63cd282b6ff2c6877f2669";

/// `[tmdb]` section — TMDB API key for air-date lookups.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Default)]
#[serde(default)]
pub struct TmdbSection {
    /// Personal TMDB API key. When absent or empty, [`TMDB_BUILTIN_API_KEY`]
    /// is used as a fallback so air-date lookups work out of the box.
    pub api_key: Option<String>,
}

impl TmdbSection {
    /// Returns the effective API key: the user-configured value when present
    /// and non-empty, otherwise [`TMDB_BUILTIN_API_KEY`].
    #[must_use]
    pub fn effective_api_key(&self) -> &str {
        self.api_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .unwrap_or(TMDB_BUILTIN_API_KEY)
    }
}

/// Lower bound (seconds) for the Bangumi repeated-mark throttle window.
/// Mirrors [`MIN_DUPLICATE_THROTTLE_SECS`] used for Trakt.
pub const MIN_BANGUMI_THROTTLE_SECS: u64 = 0;

/// Upper bound (seconds) for the Bangumi repeated-mark throttle window
/// (30 days). Mirrors [`MAX_DUPLICATE_THROTTLE_SECS`] used for Trakt.
pub const MAX_BANGUMI_THROTTLE_SECS: u64 = MAX_DUPLICATE_THROTTLE_SECS;

/// Default Bangumi throttle window when the key is absent from the config.
pub const DEFAULT_BANGUMI_THROTTLE_SECS: u64 = 300;

fn default_bangumi_throttle_secs() -> u64 {
    DEFAULT_BANGUMI_THROTTLE_SECS
}

/// Source preference for an episode or movie's air date during Bangumi synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatePreference {
    /// Prefer the locally-reported premiere date from the media server (Emby / Jellyfin);
    /// fall back to TMDB when absent.
    #[default]
    Emby,
    /// Prefer the canonical air date from TMDB; fall back to the media server
    /// when absent or when the item has no TMDB ID.
    Tmdb,
}

impl DatePreference {
    /// Stable TOML/diagnostic string representation (`"emby"` / `"tmdb"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Emby => "emby",
            Self::Tmdb => "tmdb",
        }
    }
}

/// `[bangumi]` section — bgm.tv integration.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BangumiSection {
    /// Master switch for Bangumi synchronization. Defaults to enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Comma-separated host keywords that enable the sync. Defaults to `.`
    /// (all hosts); an explicit empty string disables the sync.
    pub enable_host: String,
    /// bgm.tv username or UID used to read the user's own collection.
    pub username: String,
    /// Personal access token for the bgm.tv API.
    pub access_token: String,
    /// Whether new collection entries are marked private. Defaults to `true`.
    #[serde(default = "default_true")]
    pub private: bool,
    /// Regex matched against the series genres; only matching series sync.
    #[serde(default = "default_bangumi_genres")]
    pub genres: String,
    /// When an item lacks a `ProviderIds.Bangumi`, resolve the subject by
    /// searching bgm by title (native title / series name) and walking the
    /// sequel chain to the right season. Defaults to enabled.
    #[serde(default = "default_true")]
    pub title_search_fallback: bool,
    /// User-defined provider→Bangumi subject mappings, one DSL line each, e.g.
    /// `tmdb:10000|type:tv|S4 -> bgm:20000|E+59`. Parsed and applied as the
    /// highest-priority subject resolver (see `etlp-sync::bangumi_map`).
    #[serde(default)]
    pub subject_map: Vec<String>,
    /// When enabled (default), a partial view below the shared completion
    /// threshold still registers the subject as "watching" so it appears in
    /// the user's collection. When disabled, the "watching" mark is skipped
    /// for partial views; the subject is only collected once an episode
    /// crosses the completion threshold.
    #[serde(default = "default_true")]
    pub mark_watching: bool,
    /// When enabled, automatically upgrade a subject's collection state from
    /// Watching (3) to Watched (2) once every main episode (type=0) has been
    /// marked.  Only fires after a successful episode sync; never fires mid-series
    /// because unreleased episodes occupy the slot.  Defaults to `false` so users
    /// who prefer to manage their completion status manually are not surprised.
    #[serde(default)]
    pub auto_mark_subject_watched: bool,
    /// History-backfill scope when a media-server season maps to several
    /// Bangumi collections (split arcs). When `false` (default), only the
    /// collection that contains the currently-watched episode has its earlier
    /// episodes marked. When `true`, every earlier collection the media server
    /// reports as played is also backfilled, so the whole media-server season
    /// is mirrored across all of its Bangumi collections.
    #[serde(default)]
    pub history_follow_media_server: bool,
    /// Allow re-marking the same episode/movie within a single process run.
    /// When `false` (default), each item is marked at most once per run in
    /// memory. When `true`, finishing the same item again re-marks it subject
    /// to `duplicate_throttle_secs`.
    #[serde(default)]
    pub allow_duplicate: bool,
    /// Throttle window, in seconds, applied when `allow_duplicate` is `true`:
    /// finishing the same item again within this window is marked only once
    /// (`0` disables throttling). Ignored when `allow_duplicate` is `false`.
    #[serde(default = "default_bangumi_throttle_secs")]
    pub duplicate_throttle_secs: u64,
    /// Source preference for an episode/movie's air date during Bangumi synchronization.
    /// - `"emby"` (default): Prefer the locally-reported premiere date from Emby / Jellyfin;
    ///   fall back to TMDB when absent.
    /// - `"tmdb"`: Prefer the canonical air date from TMDB; fall back to the media server
    ///   when absent or when the item has no TMDB ID.
    #[serde(default)]
    pub date_preference: DatePreference,
}

impl BangumiSection {
    /// Effective repeated-mark throttle window.
    #[must_use]
    pub fn duplicate_throttle(&self) -> Duration {
        Duration::from_secs(
            self.duplicate_throttle_secs
                .clamp(MIN_BANGUMI_THROTTLE_SECS, MAX_BANGUMI_THROTTLE_SECS),
        )
    }
}

impl Default for BangumiSection {
    fn default() -> Self {
        Self {
            enabled: true,
            enable_host: ".".to_owned(),
            username: String::new(),
            access_token: String::new(),
            private: true,
            genres: default_bangumi_genres(),
            title_search_fallback: true,
            subject_map: Vec::new(),
            mark_watching: true,
            auto_mark_subject_watched: false,
            history_follow_media_server: false,
            allow_duplicate: false,
            duplicate_throttle_secs: DEFAULT_BANGUMI_THROTTLE_SECS,
            date_preference: DatePreference::Emby,
        }
    }
}

/// A single path-translation entry (one element of `[[path_map]]`).
#[derive(Debug, Clone, Deserialize)]
pub struct PathMapEntry {
    /// Source path prefix (as seen by the media server).
    pub src: String,
    /// Destination path prefix (as seen by the local player).
    pub dst: String,
}

// ── Internal serde target ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
struct RawConfig {
    server: ServerSection,
    emby: EmbySection,
    dev: DevSection,
    playlist: RawPlaylistSection,
    dandan: DanDanSection,
    gui: GuiSection,
    trakt: TraktSection,
    bangumi: BangumiSection,
    tmdb: TmdbSection,
    path_map: Vec<PathMapEntry>,
}

// ── Public Config ─────────────────────────────────────────────────────────────

/// Loaded configuration backed by a TOML file.
///
/// Every section has a `Default` implementation, so missing sections or keys
/// silently fall back to the documented defaults.
#[derive(Debug, Clone)]
pub struct Config {
    pub server: ServerSection,
    pub emby: EmbySection,
    pub dev: DevSection,
    pub playlist: PlaylistSection,
    pub dandan: DanDanSection,
    pub gui: GuiSection,
    pub trakt: TraktSection,
    pub bangumi: BangumiSection,
    pub tmdb: TmdbSection,
    /// Ordered src→dst path-translation pairs (`[[path_map]]` array).
    pub path_map: Vec<PathMapEntry>,
    path: PathBuf,
}

/// The single canonical config file name. The app reads and writes exactly
/// this file, so the loaded path always matches the written path.
pub const CONFIG_FILE_NAME: &str = "config.toml";

/// The path of the config file in `dir`, if it exists.
///
/// Returns `None` when no config is present yet. Because there is only one
/// canonical name, the file callers write to always matches the one the app
/// loaded — no shadow file can ever reset the user's settings.
#[must_use]
pub fn existing_config_path(dir: &Path) -> Option<PathBuf> {
    let path = dir.join(CONFIG_FILE_NAME);
    path.is_file().then_some(path)
}

/// Resolve `path` to the real file an atomic replace must target, following a
/// chain of symbolic links.
///
/// An atomic write renames a sibling temp file over the destination, which
/// would otherwise replace the link itself with a regular file. Resolving
/// first keeps the link intact and updates what it points at (e.g. a
/// `config.toml` symlinked into a dotfiles repository). A relative link target
/// is resolved against the link's own directory. A dangling link resolves to
/// the (missing) path it points at; a plain file, or a link that cannot be
/// read, resolves to `path` itself.
#[must_use]
pub fn resolve_atomic_write_target(path: &Path) -> PathBuf {
    /// Guards against symlink loops (`a -> b -> a`) without recursion.
    const MAX_HOPS: usize = 32;
    let mut current = path.to_path_buf();
    for _ in 0..MAX_HOPS {
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let Ok(link) = std::fs::read_link(&current) else {
                    break;
                };
                current = if link.is_absolute() {
                    link
                } else {
                    current
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."))
                        .join(link)
                };
            }
            _ => break,
        }
    }
    current
}

/// Like [`resolve_atomic_write_target`], but rejects cyclic or unreadable
/// symbolic links instead of allowing an atomic rename to replace the link
/// itself with a regular file.
pub fn resolve_atomic_write_target_checked(
    path: &Path,
) -> std::io::Result<PathBuf> {
    let target = resolve_atomic_write_target(path);
    if std::fs::symlink_metadata(&target)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "cannot preserve cyclic or unreadable symlink {}",
                path.display()
            ),
        ));
    }
    Ok(target)
}

/// Write TOML config text to `path` with platform-appropriate encoding,
/// creating any missing parent directories.
///
/// On Windows the content is prefixed with a UTF-8 BOM so editors that would
/// otherwise fall back to the legacy ANSI code page (e.g. Notepad on older
/// builds) render multi-byte comments correctly instead of as mojibake. On
/// other platforms any leading BOM is stripped to keep files clean. Because
/// [`Config::load_file`] tolerates a BOM, the round-trip is lossless on every
/// OS — a config saved on Windows still parses on macOS/Linux and vice versa.
pub fn write_config_str(path: &Path, content: &str) -> std::io::Result<()> {
    // Replace the real file, not a symlink pointing at it.
    let target = resolve_atomic_write_target_checked(path)?;
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;

    let body = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut bytes = Vec::with_capacity(body.len() + 3);
    #[cfg(target_os = "windows")]
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(body.as_bytes());

    // Write to a sibling temp file and atomically replace the target so a
    // crash or failed write never leaves a truncated/corrupt config behind.
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&target).map_err(|e| e.error)?;
    Ok(())
}

impl Config {
    /// Load `config.toml` from `dir`.
    pub fn load_from_dir(dir: &Path) -> Result<Self> {
        let path = dir.join(CONFIG_FILE_NAME);
        if path.is_file() {
            return Self::load_file(&path);
        }
        Err(ConfigError::NotFound(dir.to_path_buf()))
    }

    /// Load a specific TOML config file, tolerating a UTF-8 BOM.
    pub fn load_file(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|source| {
            ConfigError::Io {
                path: path.to_path_buf(),
                source,
            }
        })?;
        let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        let inner: RawConfig =
            toml::from_str(content).map_err(|source| ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            })?;
        let proxy_enabled_explicit = toml::from_str::<toml::Table>(content)
            .ok()
            .and_then(|table| {
                table
                    .get("dev")
                    .and_then(toml::Value::as_table)
                    .and_then(|dev| dev.get("proxy_enabled"))
                    .and_then(toml::Value::as_bool)
            });
        Ok(Self::from_raw(
            inner,
            path.to_path_buf(),
            proxy_enabled_explicit,
        ))
    }

    /// Reload from the originally loaded path.
    pub fn reload(&mut self) -> Result<()> {
        *self = Self::load_file(&self.path)?;
        Ok(())
    }

    /// The path this config was loaded from.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Src→dst translation pairs as `(src, dst)` tuples.
    ///
    /// Convenience method for callers that already use `Vec<(String, String)>`.
    #[must_use]
    pub fn path_translation_pairs(&self) -> Vec<(String, String)> {
        self.path_map
            .iter()
            .map(|e| (e.src.clone(), e.dst.clone()))
            .collect()
    }

    /// Write a minimal default config to `path`, creating parent dirs.
    ///
    /// The written file is valid TOML that loads with all defaults; callers
    /// can pass the same path immediately to [`Config::load_file`].
    pub fn write_default(path: &Path) -> std::io::Result<()> {
        write_config_str(path, DEFAULT_CONFIG_TOML)
    }

    /// Return a `Config` with all fields at their defaults, pointing at `path`.
    ///
    /// Use this when the config file exists but cannot be parsed — the caller
    /// gets a safe in-memory default without touching the user's file on disk.
    pub fn with_defaults(path: PathBuf) -> Self {
        Self::from_raw(RawConfig::default(), path, None)
    }

    fn from_raw(
        raw: RawConfig,
        path: PathBuf,
        proxy_enabled_explicit: Option<bool>,
    ) -> Self {
        // Clamp every range-bounded field at the single load boundary that all
        // entry points (file, reload, in-memory defaults) funnel through, so a
        // hand-edited config can never bypass a GUI-enforced limit: the stored
        // values the rest of the app and the GUI observe are always in range.
        let mut server = raw.server;
        server.listen_port =
            server.listen_port.clamp(LISTEN_PORT_MIN, LISTEN_PORT_MAX);

        let mut dev = raw.dev;
        if dev
            .player_path
            .as_deref()
            .is_some_and(|p| p.trim().is_empty())
        {
            dev.player_path = None;
        }
        // Legacy configs written before `proxy_enabled` defaulted to `false`
        // only persisted `proxy_http`/`proxy_https` when enabling a proxy.
        // Preserve any explicit `proxy_enabled` value; when the key is omitted,
        // treat a non-empty configured proxy URL as enabled for upgrade compat.
        dev.proxy_enabled = match proxy_enabled_explicit {
            Some(explicit) => explicit,
            None => has_configured_proxy(&dev),
        };
        dev.log_max_size_mb = dev
            .log_max_size_mb
            .clamp(LOG_MAX_SIZE_MB_MIN, LOG_MAX_SIZE_MB_MAX);
        dev.log_max_files = dev
            .log_max_files
            .clamp(LOG_MAX_FILES_MIN, LOG_MAX_FILES_MAX);
        dev.completion_percent = dev
            .completion_percent
            .clamp(COMPLETION_PERCENT_MIN, COMPLETION_PERCENT_MAX);
        dev.resume_rewind_sec =
            dev.resume_rewind_sec.min(RESUME_REWIND_SEC_MAX);

        let version_selection = raw.playlist.version_selection.unwrap_or(
            if dev.version_prefer_for_playlist {
                PlaylistVersionSelection::FollowWithPrefer
            } else {
                PlaylistVersionSelection::FollowOnly
            },
        );
        let playlist = PlaylistSection {
            item_limit: raw.playlist.item_limit,
            version_filter: raw.playlist.version_filter,
            version_selection,
        };

        let mut trakt = raw.trakt;
        trakt.duplicate_throttle_secs = trakt
            .duplicate_throttle_secs
            .clamp(MIN_DUPLICATE_THROTTLE_SECS, MAX_DUPLICATE_THROTTLE_SECS);

        let mut bangumi = raw.bangumi;
        bangumi.duplicate_throttle_secs = bangumi
            .duplicate_throttle_secs
            .clamp(MIN_BANGUMI_THROTTLE_SECS, MAX_BANGUMI_THROTTLE_SECS);

        Self {
            server,
            emby: raw.emby,
            dev,
            playlist,
            dandan: raw.dandan,
            gui: raw.gui,
            trakt,
            bangumi,
            tmdb: raw.tmdb,
            path_map: raw.path_map,
            path,
        }
    }
}

/// Returns `true` when either legacy proxy URL field contains a non-blank
/// value.
fn has_configured_proxy(dev: &DevSection) -> bool {
    let non_blank =
        |v: &Option<String>| v.as_deref().is_some_and(|s| !s.trim().is_empty());
    non_blank(&dev.proxy_http) || non_blank(&dev.proxy_https)
}

/// Minimal default configuration written on first run.
const DEFAULT_CONFIG_TOML: &str = "\
# etlp configuration — https://github.com/your-org/etlp
# All keys shown here are the built-in defaults; uncomment and edit as needed.

[emby]
# player = \"mpv\"
# fullscreen = false
# disable_audio = false

[server]
# listen_port = 58000

[dev]
# log_level = \"info\"
# log_max_size_mb = 50   # rotate once the log exceeds this size (20–200 MB)
# log_max_files = 7      # number of rotated log files to keep (1–14)
# kill_process_at_start = false
# pretty_title = true
# user_agent = \"Kiseki\" # custom User-Agent for normal requests; download/prefetch UAs are fixed
";

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::tempdir;

    use super::*;

    const SAMPLE: &str = r#"
[emby]
player = "mpv"
fullscreen = false

[playlist]
item_limit = 50

[dev]
version_prefer = ["VCB", "Baha"]
speed_dummy = 1.5
"#;

    fn write_config(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        let mut f = std::fs::File::create(&path).expect("create temp config");
        f.write_all(body.as_bytes()).expect("write temp config");
        path
    }

    #[test]
    fn typed_fields_read_values() {
        let dir = tempdir().expect("tempdir");
        write_config(dir.path(), "config.toml", SAMPLE);
        let cfg = Config::load_from_dir(dir.path()).expect("load");

        assert_eq!(cfg.emby.player, "mpv");
        assert!(!cfg.emby.fullscreen);
        assert_eq!(cfg.playlist.item_limit, 50);
        assert_eq!(cfg.dev.version_prefer, vec!["VCB", "Baha"]);
    }

    #[test]
    fn missing_keys_use_defaults() {
        let dir = tempdir().expect("tempdir");
        write_config(dir.path(), "config.toml", "[emby]\nplayer = \"vlc\"\n");
        let cfg = Config::load_from_dir(dir.path()).expect("load");

        // explicit
        assert_eq!(cfg.emby.player, "vlc");
        // all defaulted
        assert!(!cfg.emby.disable_audio);
        assert!(cfg.dev.mix_log);
        assert_eq!(cfg.dev.log_level, "info");
        assert_eq!(cfg.dev.log_max_size_mb, 50);
        assert_eq!(cfg.dev.log_max_files, 7);
        assert!(!cfg.dev.kill_process_at_start);
        assert_eq!(cfg.playlist.item_limit, 0);
        assert_eq!(cfg.dandan.port, 8080);
        assert_eq!(cfg.server.listen_port, DEFAULT_LISTEN_PORT);
        assert_eq!(cfg.gui.speed_limit_mb, 0);
        assert!(cfg.dev.version_prefer.is_empty());
        assert_eq!(
            cfg.trakt.redirect_uri,
            trakt_redirect_uri(DEFAULT_LISTEN_PORT)
        );
        assert!(cfg.trakt.enabled);
        assert!(cfg.trakt.user_name.is_empty());
        // A config predating the field migrates to the default window.
        assert_eq!(
            cfg.trakt.duplicate_throttle_secs,
            DEFAULT_DUPLICATE_THROTTLE_SECS
        );
        // bangumi defaults
        assert!(cfg.bangumi.enabled);
        assert_eq!(cfg.bangumi.enable_host, ".");
        assert!(cfg.bangumi.access_token.is_empty());
        assert!(cfg.bangumi.private);
        assert_eq!(cfg.bangumi.genres, "动画|anime");
    }

    #[test]
    fn proxy_defaults_to_disabled() {
        let defaults = DevSection::default();
        assert!(!defaults.proxy_enabled);
        let dir = tempdir().expect("tempdir");
        write_config(dir.path(), "config.toml", "[emby]\nplayer = \"mpv\"\n");
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert!(!cfg.dev.proxy_enabled);
    }

    #[test]
    fn legacy_configured_proxy_without_flag_stays_enabled() {
        let dir = tempdir().expect("tempdir");

        // Legacy HTTP-only proxy without `proxy_enabled` migrates as enabled.
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nproxy_http = \"http://127.0.0.1:7890\"\n",
        );
        let http_only = Config::load_from_dir(dir.path()).expect("load");
        assert!(http_only.dev.proxy_enabled);

        // Legacy HTTPS-only proxy without `proxy_enabled` migrates as enabled.
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nproxy_https = \"http://127.0.0.1:7890\"\n",
        );
        let https_only = Config::load_from_dir(dir.path()).expect("load");
        assert!(https_only.dev.proxy_enabled);

        // Dotted key without `proxy_enabled` also migrates as enabled.
        write_config(
            dir.path(),
            "config.toml",
            "dev.proxy_http = \"http://127.0.0.1:7890\"\n",
        );
        let dotted = Config::load_from_dir(dir.path()).expect("load");
        assert!(dotted.dev.proxy_enabled);

        // Blank proxy URLs without `proxy_enabled` stay disabled.
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nproxy_http = \"   \"\nproxy_https = \"\"\n",
        );
        let blank = Config::load_from_dir(dir.path()).expect("load");
        assert!(!blank.dev.proxy_enabled);

        // Explicit `proxy_enabled = false` always wins even with URLs set.
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\n\
             proxy_http = \"http://127.0.0.1:7890\"\n\
             proxy_https = \"http://127.0.0.1:7890\"\n\
             proxy_enabled = false\n",
        );
        let explicit_false = Config::load_from_dir(dir.path()).expect("load");
        assert!(!explicit_false.dev.proxy_enabled);

        // Explicit `proxy_enabled = true` always wins even with no URLs set.
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nproxy_enabled = true\n",
        );
        let explicit_true = Config::load_from_dir(dir.path()).expect("load");
        assert!(explicit_true.dev.proxy_enabled);
    }

    #[test]
    fn legacy_proxy_socks5_field_is_ignored() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\n\
             proxy_http = \"http://127.0.0.1:7890\"\n\
             proxy_https = \"http://127.0.0.1:7890\"\n\
             proxy_socks5 = \"socks5://127.0.0.1:1080\"\n\
             proxy_enabled = false\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");

        assert_eq!(
            cfg.dev.proxy_http.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            cfg.dev.proxy_https.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert!(!cfg.dev.proxy_enabled);
    }

    #[test]
    fn duplicate_throttle_honoured_on_load() {
        let dir = tempdir().expect("tempdir");
        // Arbitrary throttle values — down to 0 — are preserved as-is at load
        // time so users have full flexibility without an artificial floor.
        write_config(
            dir.path(),
            "config.toml",
            "[trakt]\nduplicate_throttle_secs = 0\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.trakt.duplicate_throttle_secs, 0);
        assert_eq!(cfg.trakt.duplicate_throttle().as_secs(), 0);

        write_config(
            dir.path(),
            "config.toml",
            "[trakt]\nduplicate_throttle_secs = 30\n",
        );
        let cfg2 = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg2.trakt.duplicate_throttle_secs, 30);
        assert_eq!(cfg2.trakt.duplicate_throttle().as_secs(), 30);

        write_config(
            dir.path(),
            "config.toml",
            "[trakt]\nduplicate_throttle_secs = 900\n",
        );
        let cfg3 = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg3.trakt.duplicate_throttle_secs, 900);
        assert_eq!(cfg3.trakt.duplicate_throttle().as_secs(), 900);

        write_config(
            dir.path(),
            "config.toml",
            "[trakt]\nduplicate_throttle_secs = 99999999\n",
        );
        let cfg4 = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(
            cfg4.trakt.duplicate_throttle_secs,
            MAX_DUPLICATE_THROTTLE_SECS
        );
        assert_eq!(
            cfg4.trakt.duplicate_throttle().as_secs(),
            MAX_DUPLICATE_THROTTLE_SECS
        );
    }

    #[test]
    fn numeric_bounds_clamped_on_load() {
        let dir = tempdir().expect("tempdir");
        // Out-of-range values a user could only set by hand-editing the file are
        // pulled back into the supported range at load time, so they cannot
        // bypass the limits the GUI enforces on these same fields.
        write_config(
            dir.path(),
            "config.toml",
            "[server]\n\
             listen_port = 99999\n\
             [dev]\n\
             log_max_size_mb = 99999\n\
             log_max_files = 0\n\
             completion_percent = 0\n\
             resume_rewind_sec = 999\n\
             [playlist]\n\
             item_limit = 5000\n\
             [trakt]\n\
             duplicate_throttle_secs = 99999999\n\
             [bangumi]\n\
             duplicate_throttle_secs = 99999999\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.server.listen_port, LISTEN_PORT_MAX);
        assert_eq!(cfg.dev.log_max_size_mb, LOG_MAX_SIZE_MB_MAX);
        assert_eq!(cfg.dev.log_max_files, LOG_MAX_FILES_MIN);
        assert_eq!(cfg.dev.completion_percent, COMPLETION_PERCENT_MIN);
        assert_eq!(cfg.dev.resume_rewind_sec, RESUME_REWIND_SEC_MAX);
        assert_eq!(
            cfg.trakt.duplicate_throttle_secs,
            MAX_DUPLICATE_THROTTLE_SECS
        );
        assert_eq!(
            cfg.bangumi.duplicate_throttle_secs,
            MAX_BANGUMI_THROTTLE_SECS
        );
        // item_limit has no upper cap; value is stored as-is.
        assert_eq!(cfg.playlist.item_limit, 5000);

        // `item_limit = 0` means no limit; stored value stays 0.
        write_config(dir.path(), "config.toml", "[playlist]\nitem_limit = 0\n");
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.playlist.item_limit, 0);
    }

    #[test]
    fn listen_port_bounds_are_normalized_on_load() {
        let dir = tempdir().expect("tempdir");

        write_config(dir.path(), "config.toml", "[server]\nlisten_port = 0\n");
        let cfg = Config::load_from_dir(dir.path()).expect("load low port");
        assert_eq!(cfg.server.listen_port, LISTEN_PORT_MIN);

        write_config(
            dir.path(),
            "config.toml",
            "[server]\nlisten_port = 65535\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load max port");
        assert_eq!(cfg.server.listen_port, LISTEN_PORT_MAX);

        write_config(
            dir.path(),
            "config.toml",
            "[server]\nlisten_port = 65536\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load high port");
        assert_eq!(cfg.server.listen_port, LISTEN_PORT_MAX);
    }

    #[test]
    fn trakt_redirect_uri_follows_listen_port() {
        assert_eq!(
            trakt_redirect_uri(58_123),
            "http://localhost:58123/trakt_auth"
        );
    }

    #[test]
    fn bangumi_enable_host_empty_disables() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[bangumi]\nenable_host = \"\"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert!(cfg.bangumi.enable_host.is_empty());
    }

    #[test]
    fn trakt_enable_host_defaults_to_dot() {
        assert_eq!(TraktSection::default().enable_host, ".");
    }

    #[test]
    fn trakt_enable_host_empty_disables()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        write_config(
            dir.path(),
            "config.toml",
            "[trakt]\nenable_host = \"\"\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.trakt.enable_host, "");
        Ok(())
    }

    #[test]
    fn blank_player_path_is_normalized_to_none() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nplayer_path = \"  \\t \"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load blank");
        assert_eq!(cfg.dev.player_path, None);

        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nplayer_path = \"/opt/mpv\"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load path");
        assert_eq!(cfg.dev.player_path.as_deref(), Some("/opt/mpv"));
    }

    #[test]
    fn bangumi_section_parses_custom_values() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[bangumi]\n\
             enable_host = \"localhost, 192.168.\"\n\
             username = \"tester\"\n\
             access_token = \"tok\"\n\
             enabled = false\n\
             private = false\n\
             genres = \"动画\"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.bangumi.enable_host, "localhost, 192.168.");
        assert!(!cfg.bangumi.enabled);
        assert_eq!(cfg.bangumi.username, "tester");
        assert_eq!(cfg.bangumi.access_token, "tok");
        assert!(!cfg.bangumi.private);
        assert_eq!(cfg.bangumi.genres, "动画");
    }

    #[test]
    fn bom_is_tolerated() {
        let dir = tempdir().expect("tempdir");
        let body = "\u{feff}[emby]\nplayer = \"mpv\"\n".to_string();
        write_config(dir.path(), "config.toml", &body);
        let cfg = Config::load_from_dir(dir.path()).expect("load bom");
        assert_eq!(cfg.emby.player, "mpv");
    }

    #[test]
    fn write_config_str_replaces_existing_file() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        write_config_str(&path, "[emby]\nplayer = \"mpv\"\n")
            .expect("write initial config");
        write_config_str(&path, "[emby]\nplayer = \"vlc\"\n")
            .expect("replace config");

        let cfg = Config::load_file(&path).expect("load replaced config");
        assert_eq!(cfg.emby.player, "vlc");
        let raw = std::fs::read(&path).expect("read raw");
        assert!(!raw.starts_with(&[0xEF, 0xBB, 0xBF, 0xEF, 0xBB, 0xBF]));
        let entries = std::fs::read_dir(dir.path()).expect("read dir").count();
        assert_eq!(entries, 1, "temp file must not remain after persist");
    }

    #[test]
    fn write_config_str_roundtrips() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("config.toml");
        // Parent dir does not exist yet; the writer must create it.
        write_config_str(&path, "[emby]\nplayer = \"iina\"\n")
            .expect("write config");
        let cfg = Config::load_file(&path).expect("load written config");
        assert_eq!(cfg.emby.player, "iina");
    }

    #[test]
    fn write_config_str_strips_incoming_bom() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        // Even when the source carries a BOM, the file still parses cleanly
        // (on Windows a single BOM is re-added; load_file tolerates it).
        write_config_str(&path, "\u{feff}[emby]\nplayer = \"vlc\"\n")
            .expect("write config");
        let cfg = Config::load_file(&path).expect("load");
        assert_eq!(cfg.emby.player, "vlc");
        let raw = std::fs::read(&path).expect("read raw");
        // The body must never contain a double BOM.
        assert!(!raw.starts_with(&[0xEF, 0xBB, 0xBF, 0xEF, 0xBB, 0xBF]));
    }

    #[cfg(unix)]
    #[test]
    fn write_config_str_preserves_symlink() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempdir().expect("tempdir");
        let real = dir.path().join("dotfiles").join("config.toml");
        std::fs::create_dir_all(real.parent().expect("parent")).expect("dirs");
        std::fs::write(&real, "[emby]\nplayer = \"mpv\"\n").expect("seed");
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");

        write_config_str(&link, "[emby]\nplayer = \"vlc\"\n")
            .expect("write through symlink");

        assert!(
            std::fs::symlink_metadata(&link)
                .expect("meta")
                .file_type()
                .is_symlink(),
            "config.toml must stay a symlink"
        );
        let cfg = Config::load_file(&real).expect("load");
        assert_eq!(cfg.emby.player, "vlc");
        let mode = std::fs::metadata(&real).expect("meta").permissions().mode()
            & 0o777;
        assert_eq!(mode, 0o600, "config must stay owner-only");
    }

    #[cfg(unix)]
    #[test]
    fn write_config_str_rejects_cyclic_symlink_without_replacing_it() {
        let dir = tempdir().expect("tempdir");
        let a = dir.path().join("a.toml");
        let b = dir.path().join("b.toml");
        std::os::unix::fs::symlink(&b, &a).expect("symlink a");
        std::os::unix::fs::symlink(&a, &b).expect("symlink b");

        let err = write_config_str(&a, "[emby]\nplayer = \"mpv\"\n")
            .expect_err("cyclic symlink must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(
            std::fs::symlink_metadata(&a)
                .expect("meta")
                .file_type()
                .is_symlink(),
            "cyclic symlink must remain a symlink"
        );
    }

    #[test]
    fn resolve_atomic_write_target_handles_relative_links_and_plain_files() {
        let dir = tempdir().expect("tempdir");
        let plain = dir.path().join("plain.toml");
        std::fs::write(&plain, "").expect("seed");
        assert_eq!(resolve_atomic_write_target(&plain), plain);

        let missing = dir.path().join("absent.toml");
        assert_eq!(resolve_atomic_write_target(&missing), missing);

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../shared.toml", &missing)
                .expect("symlink");
            assert_eq!(
                resolve_atomic_write_target(&missing),
                dir.path().join("../shared.toml")
            );
        }
    }

    #[test]
    fn existing_config_path_none_when_absent() {
        let dir = tempdir().expect("tempdir");
        assert_eq!(existing_config_path(dir.path()), None);
    }

    #[test]
    fn existing_config_path_resolves_config_toml() {
        let dir = tempdir().expect("tempdir");
        assert_eq!(existing_config_path(dir.path()), None);
        write_config(dir.path(), "config.toml", "[emby]\n");
        assert_eq!(
            existing_config_path(dir.path()),
            Some(dir.path().join("config.toml")),
            "config.toml must resolve once present"
        );
    }

    #[test]
    fn missing_config_dir_errors() {
        let dir = tempdir().expect("tempdir");
        let err = Config::load_from_dir(dir.path()).unwrap_err();
        assert!(matches!(err, ConfigError::NotFound(_)));
    }

    #[test]
    fn tmdb_section_effective_key_prefers_user_key() {
        let sec = TmdbSection {
            api_key: Some("user-key".to_owned()),
        };
        assert_eq!(sec.effective_api_key(), "user-key");
    }

    #[test]
    fn tmdb_section_falls_back_to_builtin_key() {
        assert_eq!(
            TmdbSection::default().effective_api_key(),
            TMDB_BUILTIN_API_KEY
        );
        let empty = TmdbSection {
            api_key: Some(String::new()),
        };
        assert_eq!(empty.effective_api_key(), TMDB_BUILTIN_API_KEY);
    }

    #[test]
    fn bangumi_date_preference_parses_tmdb() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[bangumi]\ndate_preference = \"tmdb\"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.bangumi.date_preference, DatePreference::Tmdb);
    }

    #[test]
    fn bangumi_new_fields_default() {
        let dir = tempdir().expect("tempdir");
        write_config(dir.path(), "config.toml", "[bangumi]\n");
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert!(cfg.bangumi.enabled);
        assert!(!cfg.bangumi.allow_duplicate);
        // History backfill defaults to per-collection scope (false).
        assert!(!cfg.bangumi.history_follow_media_server);
        assert_eq!(
            cfg.bangumi.duplicate_throttle_secs,
            DEFAULT_BANGUMI_THROTTLE_SECS
        );
        assert_eq!(
            cfg.bangumi.duplicate_throttle().as_secs(),
            DEFAULT_BANGUMI_THROTTLE_SECS
        );
        assert_eq!(cfg.bangumi.date_preference, DatePreference::Emby);
    }

    #[test]
    fn sync_master_switches_default_on_and_parse_false() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[trakt]\nenabled = false\n[bangumi]\nenabled = false\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert!(!cfg.trakt.enabled);
        assert!(!cfg.bangumi.enabled);

        let dir2 = tempdir().expect("tempdir");
        write_config(dir2.path(), "config.toml", "[trakt]\n[bangumi]\n");
        let cfg2 = Config::load_from_dir(dir2.path()).expect("load");
        assert!(cfg2.trakt.enabled);
        assert!(cfg2.bangumi.enabled);
    }

    #[test]
    fn bangumi_throttle_honoured_on_load() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[bangumi]\nduplicate_throttle_secs = 0\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.bangumi.duplicate_throttle_secs, 0);
        assert_eq!(cfg.bangumi.duplicate_throttle().as_secs(), 0);

        let dir2 = tempdir().expect("tempdir");
        write_config(
            dir2.path(),
            "config.toml",
            "[bangumi]\nduplicate_throttle_secs = 10\n",
        );
        let cfg2 = Config::load_from_dir(dir2.path()).expect("load");
        assert_eq!(cfg2.bangumi.duplicate_throttle_secs, 10);
        assert_eq!(cfg2.bangumi.duplicate_throttle().as_secs(), 10);

        let dir3 = tempdir().expect("tempdir");
        write_config(
            dir3.path(),
            "config.toml",
            "[bangumi]\nduplicate_throttle_secs = 600\n",
        );
        let cfg3 = Config::load_from_dir(dir3.path()).expect("load");
        assert_eq!(cfg3.bangumi.duplicate_throttle_secs, 600);

        let dir4 = tempdir().expect("tempdir");
        write_config(
            dir4.path(),
            "config.toml",
            "[bangumi]\nduplicate_throttle_secs = 99999999\n",
        );
        let cfg4 = Config::load_from_dir(dir4.path()).expect("load");
        assert_eq!(
            cfg4.bangumi.duplicate_throttle_secs,
            MAX_BANGUMI_THROTTLE_SECS
        );
        assert_eq!(
            cfg4.bangumi.duplicate_throttle().as_secs(),
            MAX_BANGUMI_THROTTLE_SECS
        );
    }

    #[test]
    fn bangumi_allow_duplicate_parses() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[bangumi]\nallow_duplicate = true\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert!(cfg.bangumi.allow_duplicate);
    }

    #[test]
    fn bangumi_history_follow_media_server_parses() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[bangumi]\nhistory_follow_media_server = true\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert!(cfg.bangumi.history_follow_media_server);
    }

    #[test]
    fn tmdb_section_parses_from_config() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[tmdb]\napi_key = \"my-key\"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.tmdb.effective_api_key(), "my-key");
    }

    #[test]
    fn path_translation_pairs_from_path_map() {
        let body = r#"
[[path_map]]
src = "/mnt/disk1"
dst = "E:"

[[path_map]]
src = "/mnt/disk2/media"
dst = 'F:\media'
"#;
        let dir = tempdir().expect("tempdir");
        write_config(dir.path(), "config.toml", body);
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(
            cfg.path_translation_pairs(),
            vec![
                ("/mnt/disk1".to_owned(), "E:".to_owned()),
                ("/mnt/disk2/media".to_owned(), r"F:\media".to_owned()),
            ]
        );
    }

    #[test]
    fn gui_update_channel_parses_and_defaults() {
        let dir = tempdir().expect("tempdir");
        write_config(
            dir.path(),
            "config.toml",
            "[gui]\nupdate_channel = \"nightly\"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.gui.update_channel, Some(UpdateChannel::Nightly));

        write_config(
            dir.path(),
            "config.toml",
            "[gui]\nupdate_channel = \"stable\"\n",
        );
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.gui.update_channel, Some(UpdateChannel::Stable));

        write_config(dir.path(), "config.toml", "[gui]\ncheck_update = true\n");
        let cfg = Config::load_from_dir(dir.path()).expect("load");
        assert_eq!(cfg.gui.update_channel, None);
    }

    #[test]
    fn chapters_priority_defaults_and_parses_all_variants()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        // Legacy config without chapters_priority defaults to Fallback.
        write_config(dir.path(), "config.toml", "[dev]\npretty_title = true\n");
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.dev.chapters_priority, ChaptersPriority::Fallback);

        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nchapters_priority = \"fallback\"\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.dev.chapters_priority, ChaptersPriority::Fallback);

        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nchapters_priority = \"override\"\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.dev.chapters_priority, ChaptersPriority::Override);

        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nchapters_priority = \"off\"\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.dev.chapters_priority, ChaptersPriority::Off);

        Ok(())
    }

    #[test]
    fn gui_sync_notify_mode_defaults_and_parses_all_variants()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        write_config(dir.path(), "config.toml", "[gui]\ncheck_update = true\n");
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.gui.sync_notify_mode, SyncNotifyMode::FailureOnly);

        for (raw, expected) in [
            ("off", SyncNotifyMode::Off),
            ("failure_only", SyncNotifyMode::FailureOnly),
            ("all", SyncNotifyMode::All),
        ] {
            write_config(
                dir.path(),
                "config.toml",
                &format!("[gui]\nsync_notify_mode = \"{raw}\"\n"),
            );
            let cfg = Config::load_from_dir(dir.path())?;
            assert_eq!(cfg.gui.sync_notify_mode, expected);
            assert_eq!(cfg.gui.sync_notify_mode.as_str(), raw);
        }

        Ok(())
    }

    #[test]
    fn gui_persistence_and_onboarding_defaults()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        // An old config without any of the new keys must fall back to the
        // documented defaults: onboarding pending, persistence on, limit 100.
        write_config(dir.path(), "config.toml", "[gui]\ncheck_update = true\n");
        let cfg = Config::load_from_dir(dir.path())?;
        assert!(!cfg.gui.onboarding_completed);
        assert!(cfg.gui.silent_start);
        assert!(cfg.gui.persist_recent_syncs);
        assert_eq!(cfg.gui.recent_sync_limit, DEFAULT_RECENT_SYNC_LIMIT);
        assert_eq!(cfg.gui.recent_sync_limit, 100);

        let defaults = GuiSection::default();
        assert!(!defaults.onboarding_completed);
        assert!(defaults.silent_start);
        assert!(defaults.persist_recent_syncs);
        assert_eq!(defaults.recent_sync_limit, DEFAULT_RECENT_SYNC_LIMIT);

        // Explicit `silent_start = false` is preserved.
        write_config(
            dir.path(),
            "config.toml",
            "[gui]\nsilent_start = false\n",
        );
        let explicit_false = Config::load_from_dir(dir.path())?;
        assert!(!explicit_false.gui.silent_start);

        Ok(())
    }

    #[test]
    fn gui_persistence_parses_zero_limit_as_unlimited()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        write_config(
            dir.path(),
            "config.toml",
            "[gui]\n\
             onboarding_completed = true\n\
             persist_recent_syncs = false\n\
             recent_sync_limit = 0\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert!(cfg.gui.onboarding_completed);
        assert!(!cfg.gui.persist_recent_syncs);
        // `0` means unlimited and must survive the load boundary untouched.
        assert_eq!(cfg.gui.recent_sync_limit, 0);

        // No artificial upper bound: a very large positive limit is preserved.
        write_config(
            dir.path(),
            "config.toml",
            "[gui]\nrecent_sync_limit = 100000\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.gui.recent_sync_limit, 100_000);

        Ok(())
    }

    #[test]
    fn trakt_effective_client_id_prefers_configured_value() {
        let mut trakt = TraktSection::default();
        assert!(!trakt.using_custom_client_id());
        // With no configured value the built-in constant decides the outcome.
        let builtin = TRAKT_BUILTIN_CLIENT_ID
            .map(str::trim)
            .filter(|s| !s.is_empty());
        assert_eq!(trakt.effective_client_id(), builtin);
        assert_eq!(TraktSection::has_builtin_client_id(), builtin.is_some());

        trakt.client_id = "  my-app-id  ".to_owned();
        assert!(trakt.using_custom_client_id());
        assert_eq!(trakt.effective_client_id(), Some("my-app-id"));

        // Whitespace-only values are treated as unset so the built-in ID (when
        // compiled in) still applies.
        trakt.client_id = "   ".to_owned();
        assert!(!trakt.using_custom_client_id());
        assert_eq!(trakt.effective_client_id(), builtin);
    }

    #[test]
    fn trakt_effective_client_secret_only_applies_to_custom_client_id() {
        // No custom Client ID: a leftover secret must never be sent.
        let mut trakt = TraktSection {
            client_secret: "  leftover-secret  ".to_owned(),
            ..TraktSection::default()
        };
        assert_eq!(trakt.effective_client_secret(), "");

        // Custom Client ID: the trimmed secret is forwarded.
        trakt.client_id = "my-app-id".to_owned();
        assert_eq!(trakt.effective_client_secret(), "leftover-secret");

        // Whitespace-only secret resolves to the empty string.
        trakt.client_secret = "   ".to_owned();
        assert_eq!(trakt.effective_client_secret(), "");

        // Blank Client ID falls back to the built-in one: secret dropped again.
        trakt.client_secret = "leftover-secret".to_owned();
        trakt.client_id = "   ".to_owned();
        assert_eq!(trakt.effective_client_secret(), "");
    }

    #[test]
    fn trakt_section_keeps_legacy_fields_deserializable()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        write_config(
            dir.path(),
            "config.toml",
            "[trakt]\n\
             client_id = \"legacy-id\"\n\
             client_secret = \"legacy-secret\"\n\
             user_name = \"legacy-user\"\n\
             redirect_uri = \"http://localhost:58000/trakt_auth\"\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.trakt.client_id, "legacy-id");
        assert_eq!(cfg.trakt.client_secret, "legacy-secret");
        assert_eq!(cfg.trakt.user_name, "legacy-user");
        assert_eq!(cfg.trakt.redirect_uri, "http://localhost:58000/trakt_auth");
        assert!(cfg.trakt.using_custom_client_id());
        assert_eq!(cfg.trakt.effective_client_id(), Some("legacy-id"));

        Ok(())
    }

    #[test]
    fn playlist_version_selection_derives_from_legacy_bool_when_omitted()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;

        // Default config (both omitted): legacy default true -> follow_with_prefer.
        write_config(dir.path(), "config.toml", "");
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(
            cfg.playlist.version_selection,
            PlaylistVersionSelection::FollowWithPrefer
        );
        assert_eq!(
            cfg.playlist.version_selection.as_str(),
            "follow_with_prefer"
        );
        assert!(cfg.playlist.version_selection.legacy_prefer_enabled());

        // Legacy `version_prefer_for_playlist = true`, new key absent.
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nversion_prefer_for_playlist = true\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(
            cfg.playlist.version_selection,
            PlaylistVersionSelection::FollowWithPrefer
        );

        // Legacy `version_prefer_for_playlist = false`, new key absent -> follow_only.
        write_config(
            dir.path(),
            "config.toml",
            "[dev]\nversion_prefer_for_playlist = false\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(
            cfg.playlist.version_selection,
            PlaylistVersionSelection::FollowOnly
        );
        assert_eq!(cfg.playlist.version_selection.as_str(), "follow_only");
        assert!(!cfg.playlist.version_selection.legacy_prefer_enabled());

        Ok(())
    }

    #[test]
    fn playlist_version_selection_explicit_key_overrides_legacy_bool()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;

        for (legacy, explicit, expected) in [
            (
                false,
                "follow_with_prefer",
                PlaylistVersionSelection::FollowWithPrefer,
            ),
            (true, "follow_only", PlaylistVersionSelection::FollowOnly),
            (false, "prefer_only", PlaylistVersionSelection::PreferOnly),
            (true, "prefer_only", PlaylistVersionSelection::PreferOnly),
        ] {
            write_config(
                dir.path(),
                "config.toml",
                &format!(
                    "[dev]\nversion_prefer_for_playlist = {legacy}\n\
                     [playlist]\nversion_selection = \"{explicit}\"\n"
                ),
            );
            let cfg = Config::load_from_dir(dir.path())?;
            assert_eq!(cfg.playlist.version_selection, expected);
            assert_eq!(cfg.playlist.version_selection.as_str(), explicit);
        }

        // Invalid enum value fails cleanly with ConfigError::Parse.
        write_config(
            dir.path(),
            "config.toml",
            "[playlist]\nversion_selection = \"invalid_mode\"\n",
        );
        let err = Config::load_from_dir(dir.path());
        assert!(matches!(err, Err(ConfigError::Parse { .. })));

        Ok(())
    }

    #[test]
    fn gui_timeline_replay_options_default_and_parse_all_variants()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        write_config(dir.path(), "config.toml", "");
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(cfg.gui.timeline_node_action, TimelineNodeAction::OpenWeb);
        assert_eq!(cfg.gui.timeline_node_action.as_str(), "open_web");
        assert!(!cfg.gui.timeline_node_action.is_direct_play());
        assert_eq!(
            cfg.gui.timeline_episode_target,
            TimelineEpisodeTarget::ExactRecorded
        );
        assert_eq!(cfg.gui.timeline_episode_target.as_str(), "exact_recorded");

        write_config(
            dir.path(),
            "config.toml",
            "[gui]\n\
             timeline_node_action = \"direct_play\"\n\
             timeline_episode_target = \"next_unwatched\"\n",
        );
        let cfg = Config::load_from_dir(dir.path())?;
        assert_eq!(
            cfg.gui.timeline_node_action,
            TimelineNodeAction::DirectPlay
        );
        assert!(cfg.gui.timeline_node_action.is_direct_play());
        assert_eq!(
            cfg.gui.timeline_episode_target,
            TimelineEpisodeTarget::NextUnwatched
        );
        assert_eq!(cfg.gui.timeline_episode_target.as_str(), "next_unwatched");

        write_config(
            dir.path(),
            "config.toml",
            "[gui]\ntimeline_node_action = \"bogus\"\n",
        );
        assert!(matches!(
            Config::load_from_dir(dir.path()),
            Err(ConfigError::Parse { .. })
        ));
        Ok(())
    }
}
