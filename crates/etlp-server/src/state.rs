//! Shared application state threaded through axum route handlers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;
use tracing::debug;

use etlp_config::Config;
use etlp_download::DownloadManager;
use etlp_net::{HttpClient, RedirectCache};

#[derive(Clone, Copy)]
struct RecentSyncEntry {
    at: Instant,
    window: Duration,
    /// True while the corresponding `SyncGuard` is still in flight. Pending
    /// entries are never pruned by the throttle window so a slow sync cannot
    /// be duplicated by a concurrent request.
    pending: bool,
}

type RecentSyncMap = Arc<RwLock<HashMap<String, RecentSyncEntry>>>;

/// How long a deterministic Bangumi `Unmatched` result is negatively cached
/// per item/episode so permanent misses do not re-run the full resolution chain
/// or repeat failure notifications on every playback.
const BANGUMI_UNMATCHED_TTL: Duration = Duration::from_secs(30 * 60);
/// Upper bound on the in-memory Bangumi unmatched negative cache.
const BANGUMI_UNMATCHED_CAP: usize = 1024;

type TraktShowIdsCache =
    RwLock<HashMap<(String, String, String), (etlp_sync::TraktIds, Instant)>>;

/// Lifetime of a pending Trakt PKCE (`S256`) authorization session.
const TRAKT_PKCE_TTL: Duration = Duration::from_secs(600);

/// Maximum number of concurrent pending Trakt PKCE sessions kept in memory.
const TRAKT_PKCE_MAX_ENTRIES: usize = 8;

/// Single-use in-memory Trakt PKCE (`S256`) session awaiting `/trakt_auth`.
#[derive(Clone)]
pub struct PendingTraktPkce {
    pub code_verifier: String,
    pub redirect_uri: String,
    pub created_at: Instant,
}

impl std::fmt::Debug for PendingTraktPkce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingTraktPkce")
            .field("code_verifier", &"[REDACTED]")
            .field("redirect_uri", &self.redirect_uri)
            .field("created_at", &self.created_at)
            .finish()
    }
}

/// RAII guard for an in-flight watch-history sync slot.
///
/// Acquiring a guard atomically reserves `key` in `AppState::recent_syncs` so
/// concurrent requests for the same item are throttled immediately. Call
/// [`SyncGuard::commit`] once the sync succeeds; if the guard is dropped
/// without committing (e.g. network error or early return), the reservation
/// is rolled back as long as it has not been superseded by a newer token.
pub struct SyncGuard {
    recent_syncs: Option<RecentSyncMap>,
    key: String,
    token: Instant,
    committed: bool,
}

impl SyncGuard {
    fn noop() -> Self {
        Self {
            recent_syncs: None,
            key: String::new(),
            token: Instant::now(),
            committed: true,
        }
    }

    /// Mark the sync as succeeded so its throttle timestamp is retained on drop.
    ///
    /// The throttle window is measured from completion, not reservation, so a
    /// long-running sync still protects the full configured window afterwards.
    pub fn commit(self) {
        self.commit_at(Instant::now());
    }

    fn commit_at(mut self, now: Instant) {
        if let Some(recent_syncs) = &self.recent_syncs
            && let Ok(mut map) = recent_syncs.write()
            && let Some(entry) = map.get_mut(&self.key)
            && entry.pending
            && entry.at == self.token
        {
            entry.at = now;
            entry.pending = false;
        }
        self.committed = true;
    }
}

impl Drop for SyncGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let Some(recent_syncs) = &self.recent_syncs else {
            return;
        };
        if let Ok(mut map) = recent_syncs.write()
            && map
                .get(&self.key)
                .is_some_and(|e| e.pending && e.at == self.token)
        {
            map.remove(&self.key);
        }
    }
}

/// All cross-request shared state.
///
/// Always accessed as `Arc<AppState>` via axum's `State<SharedState>`
/// extractor. Each field uses the minimal synchronisation primitive
/// required for its access pattern.
pub struct AppState {
    /// Counts currently active player subprocesses; zero means idle.
    pub active_players: AtomicUsize,
    /// Redirect URL cache (internally `Arc<RwLock<…>>`—cheap to clone).
    pub redirect_cache: RedirectCache,
    /// Maps `"{netloc}-{item_id}"` → override start-second.
    pub miss_runtime: RwLock<HashMap<String, i64>>,
    /// Download manager shared across all routes.
    pub dl_manager: Mutex<DownloadManager>,
    /// HTTP client for upstream media-server calls. Behind an `RwLock` so a
    /// proxy-config reload can swap it without restarting the server.
    pub http_client: RwLock<HttpClient>,
    /// Live configuration; reloaded on each incoming request.
    pub config: RwLock<Config>,
    /// Platform data directory — runtime files (logs, device_id, cache) live here.
    /// Follows XDG_DATA_HOME on Linux, ~/Library/… on macOS, %LOCALAPPDATA% on Windows.
    pub working_dir: PathBuf,
    /// Persistent device identifier; used as fallback when the request
    /// does not carry a DeviceId query parameter.
    pub device_id: String,
    /// Timestamps of recent third-party watch-history syncs, keyed by
    /// `"{provider}:{netloc}:{item_id}"`. Used to throttle repeated marks of the
    /// same item when it is finished several times in quick succession.
    recent_syncs: RecentSyncMap,
    /// Successful per-series Trakt ID lookups from the media server, keyed by
    /// `(scheme, netloc, series_id)`, paired with the fetch time. Shared across
    /// settlement batches so Trakt link enrichment and backfill do not issue a
    /// fresh Emby/Jellyfin series lookup for every playback. Failures are not
    /// stored here, so a transient media-server error can recover immediately.
    pub trakt_show_ids: TraktShowIdsCache,
    /// Active player sessions persisted to disk so the service can recover
    /// tracking across restarts (e.g. updater or crash).
    pub active_sessions:
        std::sync::Mutex<HashMap<usize, etlp_core::ActiveSession>>,
    /// Per-server (`netloc`) cache of whether the Emby `Shows/{id}/Episodes`
    /// endpoint supports `Fields=AlternateMediaSources` (collapsed shape),
    /// paired with the timestamp when recorded so negative entries can expire.
    pub alt_media_sources_support: RwLock<HashMap<String, (bool, Instant)>>,
    /// Deterministic Bangumi `Unmatched` results cached with a short TTL so
    /// permanently unresolvable items do not re-run the full search/chain
    /// traversal or spam failure notifications on every playback. Cleared when
    /// Bangumi mapping/matching settings change; transient errors are never
    /// inserted here.
    bangumi_unmatched: RwLock<HashMap<String, Instant>>,
    /// Shared read-only Bangumi API cache (10-minute TTL) swapped atomically
    /// when `bangumi.username` or `bangumi.access_token` changes so in-flight
    /// requests from a previous account cannot backfill the new account's
    /// cache. Holds no `/users/` private collection data, only subject,
    /// episode, relation, and search responses.
    bgm_read_cache: RwLock<etlp_sync::BgmReadCache>,
    /// Optional host channel receiving aggregated Bangumi / Trakt sync batch
    /// outcomes. `None` in headless CLI mode.
    pub sync_notify_tx: RwLock<Option<crate::sync_notify::SyncNotifySender>>,
    /// Optional host channel receiving post-`200` playback failures so the GUI
    /// can raise an OS notification and record the failure in Overview.
    /// `None` in headless CLI mode, where failures are only logged.
    pub playback_notify_tx:
        RwLock<Option<crate::playback_notify::PlaybackNotifySender>>,
    /// Bounded, TTL-scoped map of pending single-use Trakt PKCE (`S256`)
    /// sessions keyed by CSRF `state`.
    trakt_pkce_pending: std::sync::Mutex<HashMap<String, PendingTraktPkce>>,
    /// Isolated persistent store for Emby / Jellyfin direct-replay sessions.
    /// Shared with the GUI host layer (`GuiState`) when running embedded so
    /// cold-start OFFLINE, running, and paused states observe the exact same
    /// source of truth.
    pub session_store: crate::session_store::MediaSessionStore,
    /// Single-flight lock preventing overlapping timeline direct-replay
    /// resolutions from launching duplicate player processes.
    direct_replay_in_flight: Arc<AtomicBool>,
}

/// RAII guard that clears `direct_replay_in_flight` on every exit path.
pub(crate) struct DirectReplayGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for DirectReplayGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

/// The shared handle used by every route handler.
pub type SharedState = Arc<AppState>;

impl AppState {
    /// Construct a new `AppState` from pre-built dependencies, opening its own
    /// [`MediaSessionStore`](crate::session_store::MediaSessionStore) under
    /// `working_dir`.
    pub fn new(
        config: Config,
        dl_manager: DownloadManager,
        http_client: HttpClient,
        working_dir: PathBuf,
    ) -> Self {
        let session_store =
            crate::session_store::MediaSessionStore::open(&working_dir);
        Self::new_with_session_store(
            config,
            dl_manager,
            http_client,
            working_dir,
            session_store,
        )
    }

    /// Construct a new `AppState` injecting a host-owned shared
    /// [`MediaSessionStore`](crate::session_store::MediaSessionStore).
    pub fn new_with_session_store(
        config: Config,
        dl_manager: DownloadManager,
        http_client: HttpClient,
        working_dir: PathBuf,
        session_store: crate::session_store::MediaSessionStore,
    ) -> Self {
        let initial_sessions =
            Self::load_active_sessions_from_disk(&working_dir);
        Self {
            active_players: AtomicUsize::new(0),
            redirect_cache: RedirectCache::new(),
            miss_runtime: RwLock::new(HashMap::new()),
            dl_manager: Mutex::new(dl_manager),
            http_client: RwLock::new(http_client),
            config: RwLock::new(config),
            working_dir,
            device_id: crate::platform::device_id::load_or_create(),
            recent_syncs: Arc::new(RwLock::new(HashMap::new())),
            trakt_show_ids: RwLock::new(HashMap::new()),
            active_sessions: std::sync::Mutex::new(initial_sessions),
            alt_media_sources_support: RwLock::new(HashMap::new()),
            bangumi_unmatched: RwLock::new(HashMap::new()),
            bgm_read_cache: RwLock::new(etlp_sync::new_bgm_read_cache()),
            sync_notify_tx: RwLock::new(None),
            playback_notify_tx: RwLock::new(None),
            trakt_pkce_pending: std::sync::Mutex::new(HashMap::new()),
            session_store,
            direct_replay_in_flight: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Attempt to claim the single-flight slot for timeline direct replay.
    /// Returns `None` if another direct replay resolution is already in flight.
    pub(crate) fn try_acquire_direct_replay_guard(
        &self,
    ) -> Option<DirectReplayGuard> {
        self.direct_replay_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| DirectReplayGuard {
                flag: self.direct_replay_in_flight.clone(),
            })
    }

    /// Register a single-use Trakt PKCE session for the given CSRF `state`.
    ///
    /// Expired entries are pruned on write and total capacity is capped so
    /// abandoned browser flows cannot grow memory unboundedly.
    pub fn register_trakt_pkce(
        &self,
        state: impl Into<String>,
        code_verifier: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) {
        self.register_trakt_pkce_at(
            state.into(),
            code_verifier.into(),
            redirect_uri.into(),
            Instant::now(),
        );
    }

    fn register_trakt_pkce_at(
        &self,
        state: String,
        code_verifier: String,
        redirect_uri: String,
        now: Instant,
    ) {
        let mut map = self
            .trakt_pkce_pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, v| {
            now.saturating_duration_since(v.created_at) <= TRAKT_PKCE_TTL
        });
        if !map.contains_key(&state) {
            while map.len() >= TRAKT_PKCE_MAX_ENTRIES {
                let oldest_key = map
                    .iter()
                    .min_by_key(|(_, v)| v.created_at)
                    .map(|(k, _)| k.clone());
                let Some(key) = oldest_key else {
                    break;
                };
                let _ = map.remove(&key);
            }
        }
        let _ = map.insert(
            state,
            PendingTraktPkce {
                code_verifier,
                redirect_uri,
                created_at: now,
            },
        );
    }

    /// Atomically consume a pending unexpired Trakt PKCE session by `state`.
    ///
    /// Returns `None` if the state is unknown, expired, or already consumed.
    #[must_use]
    pub fn take_trakt_pkce(&self, state: &str) -> Option<PendingTraktPkce> {
        self.take_trakt_pkce_at(state, Instant::now())
    }

    fn take_trakt_pkce_at(
        &self,
        state: &str,
        now: Instant,
    ) -> Option<PendingTraktPkce> {
        let mut map = self
            .trakt_pkce_pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.retain(|_, v| {
            now.saturating_duration_since(v.created_at) <= TRAKT_PKCE_TTL
        });
        map.remove(state).filter(|v| {
            now.saturating_duration_since(v.created_at) <= TRAKT_PKCE_TTL
        })
    }

    /// Install or clear the optional host channel for sync result events.
    pub fn set_sync_notify_sender(
        &self,
        tx: Option<crate::sync_notify::SyncNotifySender>,
    ) {
        if let Ok(mut slot) = self.sync_notify_tx.write() {
            *slot = tx;
        }
    }

    /// Install or clear the optional host channel for playback failure events.
    pub fn set_playback_notify_sender(
        &self,
        tx: Option<crate::playback_notify::PlaybackNotifySender>,
    ) {
        if let Ok(mut slot) = self.playback_notify_tx.write() {
            *slot = tx;
        }
    }

    /// Publish a playback failure to the host if subscribed.
    ///
    /// Non-blocking and best-effort. Without a host channel (headless CLI) the
    /// failure is not lost silently: it is logged at debug level so it still
    /// shows up in the log stream and diagnostics.
    pub fn emit_playback_failure(
        &self,
        failure: crate::playback_notify::PlaybackFailure,
    ) {
        let Ok(slot) = self.playback_notify_tx.read() else {
            debug!(
                session_id = failure.session_id,
                code = %failure.code,
                reason = %failure.reason,
                "playback failure (notify channel lock poisoned)"
            );
            return;
        };
        match slot.as_ref() {
            Some(tx) => {
                if tx.send(failure).is_err() {
                    debug!("playback failure channel closed; dropping event");
                }
            }
            None => debug!(
                session_id = failure.session_id,
                code = %failure.code,
                reason = %failure.reason,
                "playback failure (no host channel; log only)"
            ),
        }
    }

    /// Emit an actionable aggregated sync batch to the host if subscribed.
    /// Non-blocking and best-effort: failures are silently dropped.
    pub fn emit_sync_batch(&self, batch: crate::sync_notify::SyncBatchSummary) {
        let batch = batch.retain_actionable();
        if batch.is_empty() {
            return;
        }
        let Ok(slot) = self.sync_notify_tx.read() else {
            return;
        };
        if let Some(tx) = slot.as_ref() {
            let _ = tx.send(batch);
        }
    }

    /// Clone the current upstream HTTP client.
    ///
    /// Held behind an `RwLock` so a proxy-config reload can swap it; readers
    /// take a cheap clone (the inner reqwest clients are `Arc`-backed). A
    /// poisoned lock is recovered rather than panicking.
    #[must_use]
    pub fn http_client(&self) -> HttpClient {
        self.http_client
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Atomically reserve `key` for an in-flight watch-history sync within
    /// `window`.
    ///
    /// - When `window` is zero, throttling is disabled and a no-op guard is
    ///   returned without mutating `recent_syncs`.
    /// - Under the write lock, expired *committed* entries are pruned first.
    ///   Pending (in-flight) reservations never expire. If `key` still has a
    ///   pending entry or a committed entry within `window`, returns `None`.
    /// - Otherwise records `Instant::now()` and returns a [`SyncGuard`] that
    ///   rolls back the reservation on drop unless [`SyncGuard::commit`] is
    ///   called.
    /// - A poisoned lock fails open so a lock error never blocks legitimate
    ///   syncs.
    #[must_use]
    pub fn try_begin_sync(
        &self,
        key: &str,
        window: Duration,
    ) -> Option<SyncGuard> {
        self.try_begin_sync_at(key, window, Instant::now())
    }

    fn try_begin_sync_at(
        &self,
        key: &str,
        window: Duration,
        now: Instant,
    ) -> Option<SyncGuard> {
        if window.is_zero() {
            return Some(SyncGuard::noop());
        }
        let Ok(mut map) = self.recent_syncs.write() else {
            return Some(SyncGuard::noop());
        };
        map.retain(|_, entry| {
            entry.pending
                || now.saturating_duration_since(entry.at) < entry.window
        });
        if let Some(entry) = map.get(key)
            && (entry.pending
                || now.saturating_duration_since(entry.at) < window)
        {
            return None;
        }
        map.insert(
            key.to_owned(),
            RecentSyncEntry {
                at: now,
                window,
                pending: true,
            },
        );
        Some(SyncGuard {
            recent_syncs: Some(Arc::clone(&self.recent_syncs)),
            key: key.to_owned(),
            token: now,
            committed: false,
        })
    }

    /// Whether `key` is currently suppressed by the deterministic Bangumi
    /// `Unmatched` TTL cache.
    #[must_use]
    pub fn is_bangumi_unmatched(&self, key: &str) -> bool {
        self.is_bangumi_unmatched_at(key, Instant::now())
    }

    fn is_bangumi_unmatched_at(&self, key: &str, now: Instant) -> bool {
        let Ok(map) = self.bangumi_unmatched.read() else {
            return false;
        };
        map.get(key).is_some_and(|at| {
            now.saturating_duration_since(*at) < BANGUMI_UNMATCHED_TTL
        })
    }

    /// Record a deterministic Bangumi `Unmatched` result for `key` with TTL
    /// and bounded capacity.
    pub fn mark_bangumi_unmatched(&self, key: &str) {
        self.mark_bangumi_unmatched_at(key, Instant::now());
    }

    fn mark_bangumi_unmatched_at(&self, key: &str, now: Instant) {
        let Ok(mut map) = self.bangumi_unmatched.write() else {
            return;
        };
        map.retain(|_, at| {
            now.saturating_duration_since(*at) < BANGUMI_UNMATCHED_TTL
        });
        if map.len() >= BANGUMI_UNMATCHED_CAP
            && !map.contains_key(key)
            && let Some(oldest) =
                map.iter().min_by_key(|(_, at)| *at).map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
        map.insert(key.to_owned(), now);
    }

    /// Clear all cached Bangumi `Unmatched` entries (e.g. after editing
    /// `bangumi.subject_map`).
    pub fn clear_bangumi_unmatched(&self) {
        if let Ok(mut map) = self.bangumi_unmatched.write() {
            map.clear();
        }
    }

    /// Return a cloned handle to the current shared Bangumi API read cache.
    #[must_use]
    pub fn bgm_read_cache(&self) -> etlp_sync::BgmReadCache {
        self.bgm_read_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Replace the shared Bangumi API read cache with a fresh instance and
    /// return the previous handle so callers holding a `config` write lock
    /// can call `invalidate_all()` after releasing that lock.
    ///
    /// Lock order: acquire `config` before `bgm_read_cache` so auth updates
    /// pair credentials and cache handles atomically.
    #[must_use]
    pub fn replace_bgm_read_cache(&self) -> etlp_sync::BgmReadCache {
        let fresh = etlp_sync::new_bgm_read_cache();
        let mut guard = self
            .bgm_read_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::replace(&mut *guard, fresh)
    }

    /// Replace the shared Bangumi API read cache with a fresh instance and
    /// invalidate the previous handle immediately.
    pub fn clear_bgm_read_cache(&self) {
        self.replace_bgm_read_cache().invalidate_all();
    }

    /// Look up whether `netloc` is known to support `AlternateMediaSources`.
    ///
    /// Returns `None` if not yet probed, if a cached `false` entry has expired,
    /// or if the lock is poisoned.
    #[must_use]
    pub fn alt_media_sources_supported(&self, netloc: &str) -> Option<bool> {
        const NEGATIVE_TTL: Duration = Duration::from_secs(600);
        self.alt_media_sources_support.read().ok().and_then(|map| {
            let &(supported, recorded_at) = map.get(netloc)?;
            if supported || recorded_at.elapsed() < NEGATIVE_TTL {
                Some(supported)
            } else {
                None
            }
        })
    }

    /// Cache whether `netloc` supports `AlternateMediaSources`.
    pub fn set_alt_media_sources_supported(
        &self,
        netloc: &str,
        supported: bool,
    ) {
        if let Ok(mut map) = self.alt_media_sources_support.write() {
            map.insert(netloc.to_owned(), (supported, Instant::now()));
        }
    }

    /// Record a freshly launched player session to memory and disk.
    pub fn save_active_session(&self, session: etlp_core::ActiveSession) {
        if let Ok(mut map) = self.active_sessions.lock() {
            map.insert(session.session_id, session);
            Self::persist_sessions_to_disk(&self.working_dir, &map);
        }
    }

    /// Remove a finished player session from memory and disk.
    pub fn remove_active_session(&self, session_id: usize) {
        if let Ok(mut map) = self.active_sessions.lock() {
            map.remove(&session_id);
            Self::persist_sessions_to_disk(&self.working_dir, &map);
        }
    }

    fn persist_sessions_to_disk(
        working_dir: &std::path::Path,
        map: &HashMap<usize, etlp_core::ActiveSession>,
    ) {
        let path = working_dir.join("active_sessions.json");
        if map.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        if let Ok(json) = serde_json::to_string_pretty(map) {
            let _ = std::fs::write(&path, json);
        }
    }

    /// Load persisted active sessions from disk (used on startup).
    #[must_use]
    pub fn load_active_sessions_from_disk(
        working_dir: &std::path::Path,
    ) -> HashMap<usize, etlp_core::ActiveSession> {
        let path = working_dir.join("active_sessions.json");
        let Ok(data) = std::fs::read_to_string(&path) else {
            return HashMap::new();
        };
        serde_json::from_str(&data).unwrap_or_default()
    }
}

#[cfg(test)]
pub mod test_helpers {
    use etlp_config::Config;
    use etlp_download::{
        DEFAULT_MAX_CONCURRENT, DEFAULT_MAX_PER_DOMAIN, DownloadManager,
    };
    use etlp_net::HttpClientBuilder;
    use std::io::Write as _;
    use tempfile::TempDir;

    use super::{AppState, SharedState};
    use std::sync::Arc;

    /// Minimal TOML content sufficient for most route tests.
    pub const MINIMAL_TOML: &str = "\
[emby]\nplayer = \"mpv\"\n\
[dev]\nskip_certificate_verify = false\n\
[trakt]\nenable_host = \"\"\n\
";

    /// Build a test [`SharedState`] backed by a temp directory.
    ///
    /// Returns the state and the `TempDir` guard (dropped when test ends).
    pub fn test_state() -> (SharedState, TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        let toml_path = dir.path().join("config.toml");
        {
            let mut f = std::fs::File::create(&toml_path).expect("create toml");
            f.write_all(MINIMAL_TOML.as_bytes()).expect("write toml");
        }
        let config = Config::load_file(&toml_path).expect("load config");
        let client =
            reqwest::Client::builder().build().expect("reqwest client");
        let dl_manager = DownloadManager::new(
            dir.path().to_path_buf(),
            0,
            DEFAULT_MAX_CONCURRENT,
            DEFAULT_MAX_PER_DOMAIN,
            client,
        );
        let http_client =
            HttpClientBuilder::new().build().expect("http client");
        let state = Arc::new(AppState::new(
            config,
            dl_manager,
            http_client,
            dir.path().to_path_buf(),
        ));
        (state, dir)
    }

    /// Rewrite the test config on disk so a route handler's `reload_config`
    /// picks up `player` (play handlers reload from disk on every request).
    pub fn set_player_path_on_disk(dir: &TempDir, player: &str) {
        let toml = format!(
            "[emby]\nplayer = {player:?}\n\
             [dev]\nplayer_path = {player:?}\n\
             skip_certificate_verify = false\n\
             [trakt]\nenable_host = \"\"\n"
        );
        std::fs::write(dir.path().join("config.toml"), toml)
            .expect("write toml");
    }

    /// Point `[dev].player_path` at an existing file inside `dir` so the
    /// playback launch preflight passes regardless of which players happen to
    /// be installed on the host. The file name keeps the `mpv` alias so the
    /// detected player kind stays the mpv family, matching
    /// [`MINIMAL_TOML`]'s `[emby].player`.
    pub fn use_local_test_player(state: &SharedState, dir: &TempDir) {
        let exe = dir.path().join("test-mpv");
        std::fs::write(&exe, b"").expect("write test player");
        let exe = exe.display().to_string();
        // Play routes reload the on-disk config on every request, so updating
        // only the in-memory config would be overwritten before the preflight.
        set_player_path_on_disk(dir, &exe);
        let mut cfg = state.config.write().expect("config write");
        cfg.dev.player_path = Some(exe);
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::test_state;
    use std::time::Duration;
    use std::time::Instant;

    #[test]
    fn bangumi_unmatched_ttl_and_clear() {
        let (state, _dir) = test_state();
        let t0 = Instant::now();

        assert!(!state.is_bangumi_unmatched_at("bangumi:movie:h:1", t0));
        state.mark_bangumi_unmatched_at("bangumi:movie:h:1", t0);
        assert!(state.is_bangumi_unmatched_at(
            "bangumi:movie:h:1",
            t0 + Duration::from_secs(60)
        ));
        // Expires after 30 minutes.
        assert!(!state.is_bangumi_unmatched_at(
            "bangumi:movie:h:1",
            t0 + super::BANGUMI_UNMATCHED_TTL
        ));

        // Explicit invalidation clears active entries immediately.
        state.clear_bangumi_unmatched();
        assert!(!state.is_bangumi_unmatched_at("bangumi:movie:h:1", t0));
    }

    #[test]
    fn try_begin_sync_atomic_guard_lifecycle() {
        let (state, _dir) = test_state();

        // First reservation succeeds; concurrent second attempt is rejected.
        let guard = state.try_begin_sync("ep1", Duration::MAX);
        assert!(guard.is_some());
        assert!(state.try_begin_sync("ep1", Duration::MAX).is_none());

        // Different key is unaffected.
        let other = state.try_begin_sync("ep2", Duration::MAX);
        assert!(other.is_some());
        drop(other);

        // Dropping without commit rolls back the slot immediately.
        drop(guard);
        let guard2 = state.try_begin_sync("ep1", Duration::MAX);
        assert!(guard2.is_some());

        // Committing keeps the slot occupied within the window.
        if let Some(g) = guard2 {
            g.commit();
        }
        assert!(state.try_begin_sync("ep1", Duration::MAX).is_none());

        // Duration::ZERO bypasses throttling without evicting committed keys.
        assert!(state.try_begin_sync("ep1", Duration::ZERO).is_some());
        assert!(state.try_begin_sync("ep1", Duration::MAX).is_none());
    }

    #[test]
    fn try_begin_sync_pending_does_not_expire_and_commit_refreshes_window() {
        let (state, _dir) = test_state();
        let window = Duration::from_secs(10);
        let t0 = Instant::now();

        let guard = state
            .try_begin_sync_at("ep", window, t0)
            .expect("first reservation");
        // In-flight reservation must still block after the nominal window has
        // elapsed; otherwise a slow sync can be started twice concurrently.
        assert!(
            state
                .try_begin_sync_at("ep", window, t0 + Duration::from_secs(60))
                .is_none()
        );

        // Committing moves the throttle timestamp to completion time.
        guard.commit_at(t0 + Duration::from_secs(5));
        assert!(
            state
                .try_begin_sync_at("ep", window, t0 + Duration::from_secs(12))
                .is_none()
        );
        assert!(
            state
                .try_begin_sync_at("ep", window, t0 + Duration::from_secs(15))
                .is_some()
        );
    }

    #[test]
    fn alt_media_sources_support_caches_per_netloc() {
        let (state, _dir) = test_state();

        assert_eq!(state.alt_media_sources_supported("emby.a:8096"), None);
        assert_eq!(state.alt_media_sources_supported("emby.b:8096"), None);

        state.set_alt_media_sources_supported("emby.a:8096", false);
        state.set_alt_media_sources_supported("emby.b:8096", true);

        assert_eq!(
            state.alt_media_sources_supported("emby.a:8096"),
            Some(false)
        );
        assert_eq!(
            state.alt_media_sources_supported("emby.b:8096"),
            Some(true)
        );
        assert_eq!(state.alt_media_sources_supported("emby.c:8096"), None);
    }

    #[test]
    fn trakt_pkce_register_take_ttl_and_bound() {
        let (state, _dir) = test_state();
        let t0 = std::time::Instant::now();

        state.register_trakt_pkce_at(
            "st1".into(),
            "ver1".into(),
            "http://localhost:58000/trakt_auth".into(),
            t0,
        );
        // Debug representation must never leak code_verifier.
        let taken =
            state.take_trakt_pkce_at("st1", t0 + Duration::from_secs(5));
        let entry = taken.expect("valid state should be taken");
        assert_eq!(entry.code_verifier, "ver1");
        assert!(!format!("{entry:?}").contains("ver1"));

        // Replay must fail closed.
        assert!(
            state
                .take_trakt_pkce_at("st1", t0 + Duration::from_secs(6))
                .is_none()
        );

        // Expired entry must not be returned.
        state.register_trakt_pkce_at(
            "st_exp".into(),
            "ver_exp".into(),
            "http://localhost:58000/trakt_auth".into(),
            t0,
        );
        assert!(
            state
                .take_trakt_pkce_at(
                    "st_exp",
                    t0 + super::TRAKT_PKCE_TTL + Duration::from_secs(1),
                )
                .is_none()
        );

        // Capacity bound evicts the oldest entry.
        for i in 0..=super::TRAKT_PKCE_MAX_ENTRIES {
            state.register_trakt_pkce_at(
                format!("k{i}"),
                format!("v{i}"),
                "http://localhost:58000/trakt_auth".into(),
                t0 + Duration::from_secs(i as u64),
            );
        }
        assert!(
            state
                .take_trakt_pkce_at("k0", t0 + Duration::from_secs(20))
                .is_none(),
            "oldest entry should have been evicted"
        );
        assert!(
            state
                .take_trakt_pkce_at(
                    &format!("k{}", super::TRAKT_PKCE_MAX_ENTRIES),
                    t0 + Duration::from_secs(20),
                )
                .is_some(),
            "newest entry should be retained"
        );
    }

    #[test]
    fn playback_failure_channel_forwards_and_clears() {
        let (state, _dir) = test_state();
        let failure = |code: &str| {
            crate::playback_notify::PlaybackFailure::new(
                1,
                "Ep",
                Some(2),
                code,
                "boom",
            )
        };

        // No host channel: the event is only logged.
        state.emit_playback_failure(failure("player_spawn_failed"));

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        state.set_playback_notify_sender(Some(tx));
        state.emit_playback_failure(failure("player_spawn_failed"));
        let got = rx.try_recv().expect("event forwarded");
        assert_eq!(got.code, "player_spawn_failed");
        assert_eq!(got.session_id, 1);
        assert_eq!(got.episode, Some(2));

        // Clearing the sender stops delivery without panicking.
        state.set_playback_notify_sender(None);
        state.emit_playback_failure(failure("player_exited"));
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn bgm_read_cache_shares_entries_across_api_instances()
    -> Result<(), Box<dyn std::error::Error>> {
        let (state, _dir) = test_state();
        let (other_state, _other_dir) = test_state();
        let proxy = etlp_sync::SyncProxy::default();
        let old_cache = state.bgm_read_cache();
        let api1 = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            etlp_sync::BangumiApi::DEFAULT_BASE_URL,
            old_cache.clone(),
            proxy.clone(),
        )?;
        let api2 = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            etlp_sync::BangumiApi::DEFAULT_BASE_URL,
            state.bgm_read_cache(),
            proxy.clone(),
        )?;
        let other_api = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            etlp_sync::BangumiApi::DEFAULT_BASE_URL,
            other_state.bgm_read_cache(),
            proxy.clone(),
        )?;

        assert_eq!(api1.cached_subject_title(420628).await, None);
        old_cache
            .insert(
                std::sync::Arc::from("subject:420628"),
                serde_json::json!({
                    "id": 420628,
                    "name": "Kusuriya no Hitorigoto",
                    "name_cn": "药屋少女的呢喃",
                }),
            )
            .await;

        assert_eq!(
            api1.cached_subject_title(420628).await.as_deref(),
            Some("药屋少女的呢喃")
        );
        assert_eq!(
            api2.cached_subject_title(420628).await.as_deref(),
            Some("药屋少女的呢喃")
        );
        // Separate AppState instances must not share cache entries.
        assert_eq!(other_api.cached_subject_title(420628).await, None);

        // Swapping replaces the handle with a fresh cache instance, avoiding
        // both late backfills from old handles and moka same-tick edge cases.
        state.clear_bgm_read_cache();
        let new_cache = state.bgm_read_cache();
        let api_after = etlp_sync::BangumiApi::new(
            "u2",
            "t2",
            false,
            etlp_sync::BangumiApi::DEFAULT_BASE_URL,
            new_cache.clone(),
            proxy,
        )?;
        assert_eq!(api_after.cached_subject_title(420628).await, None);

        // A late insert into the previous handle must not appear in the new one.
        old_cache
            .insert(
                std::sync::Arc::from("subject:999999"),
                serde_json::json!({
                    "id": 999999,
                    "name": "OldAccountOnly",
                    "name_cn": "旧账号条目",
                }),
            )
            .await;
        assert_eq!(api_after.cached_subject_title(999999).await, None);

        // New entries inserted into the swapped handle are isolated from old_cache.
        new_cache
            .insert(
                std::sync::Arc::from("subject:888888"),
                serde_json::json!({
                    "id": 888888,
                    "name": "NewAccountEntry",
                    "name_cn": "新账号条目",
                }),
            )
            .await;
        assert_eq!(
            api_after.cached_subject_title(888888).await.as_deref(),
            Some("新账号条目")
        );
        assert_eq!(api1.cached_subject_title(888888).await, None);
        Ok(())
    }
}
