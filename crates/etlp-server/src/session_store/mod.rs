//! Isolated, concurrency-safe persistent store for Emby and Jellyfin sessions.
//!
//! Credentials are stored completely outside `config.toml`, `recent_syncs.json`,
//! logs, WebView IPC DTOs, diagnostic Markdown exports, and config backups:
//! - Windows: encrypted with current-user DPAPI (`CryptProtectData`); no
//!   plaintext JSON token is written to disk.
//! - Unix: written with owner-only `0600` permissions (matching `trakt_token.json`).
//! - Multi-process safe: every write, 401 compare-and-delete, and clear
//!   acquires an in-process mutex + OS file lock, reloads the latest disk
//!   state, merges, and atomically replaces the target file.

#[cfg(target_os = "windows")]
mod dpapi;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use etlp_core::{PlaybackData, Server};
use etlp_media_server::extract_whitelisted_jellyfin_auth_header;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::warn;
use url::Url;

use crate::sync_notify::PlaybackMeta;

/// Filename inside the platform data directory (`working_dir`).
pub const SESSION_STORE_FILE_NAME: &str = "media_sessions.dat";
const SESSION_STORE_LOCK_NAME: &str = "media_sessions.lock";
const SESSION_STORE_CORRUPT_NAME: &str = "media_sessions.dat.corrupt";
const STORE_SCHEMA_VERSION: u32 = 1;

/// Normalize a media-server origin URL (scheme + host + non-default port +
/// optional reverse-proxy base path) identically on capture and lookup paths.
///
/// Rules:
/// - only accepts `http` / `https` schemes (lowercased);
/// - lowercases hostnames and strips any `userinfo@`;
/// - omits default ports (`:80` for `http`, `:443` for `https`);
/// - trims trailing slashes from reverse-proxy base paths and rejects `..`
///   traversal segments.
#[must_use]
pub fn canonicalize_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = parsed.host_str()?.trim();
    if host.is_empty() {
        return None;
    }
    // `url::Url` already lowercases hostnames and normalizes default ports
    // (`port()` returns `None` for :80 on http and :443 on https).
    let mut out = format!("{scheme}://{host}");
    if let Some(port) = parsed.port() {
        use std::fmt::Write as _;
        let _ = write!(out, ":{port}");
    }
    let path = parsed.path().trim_end_matches('/');
    if !path.is_empty() {
        if path.split('/').any(is_double_dot_segment) {
            return None;
        }
        out.push_str(path);
    }
    Some(out)
}

fn is_double_dot_segment(seg: &str) -> bool {
    seg.to_ascii_lowercase().replace("%2e", ".") == ".."
}

/// Derive the canonical server origin from a stored `PlaybackMeta::web_url` by
/// stripping `/web/index.html` (and any subsequent fragment/query) before
/// applying [`canonicalize_origin`].
#[must_use]
pub fn origin_from_web_url(web_url: &str) -> Option<String> {
    let trimmed = web_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip fragment and query first so `/web/index.html#!/item?id=...` leaves
    // just the path portion, then strip `/web/index.html` case-insensitively.
    let before_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let before_query = before_frag.split('?').next().unwrap_or(before_frag);
    let lower = before_query.to_ascii_lowercase();
    let stripped = if let Some(idx) = lower.find("/web/index.html") {
        before_query.get(..idx).unwrap_or(before_query)
    } else if let Some(idx) = lower.find("/web/") {
        before_query.get(..idx).unwrap_or(before_query)
    } else {
        before_query
    };
    canonicalize_origin(stripped)
}

/// Derive the canonical origin from a `PlaybackData` (`scheme` + `netloc`).
#[must_use]
pub fn origin_from_playback_data(data: &PlaybackData) -> Option<String> {
    let scheme = data.scheme.trim();
    let netloc = data.netloc.trim();
    if scheme.is_empty() || netloc.is_empty() {
        return None;
    }
    canonicalize_origin(&format!("{scheme}://{netloc}"))
}

/// Derive the canonical origin from `ApiClient._serverAddress`, falling back to
/// `playbackUrl` (stripping `/emby/Items/...` or `/Items/...`).
#[must_use]
pub fn origin_from_capture(
    server_address: &str,
    playback_url: &str,
) -> Option<String> {
    if let Some(origin) = canonicalize_origin(server_address) {
        return Some(origin);
    }
    let parsed = Url::parse(playback_url.trim()).ok()?;
    let path = parsed.path();
    let lower = path.to_ascii_lowercase();
    let base_path = if let Some(idx) = lower.find("/emby/items/") {
        path.get(..idx).unwrap_or("")
    } else if let Some(idx) = lower.find("/items/") {
        path.get(..idx).unwrap_or("")
    } else {
        ""
    };
    let mut base = format!("{}://{}", parsed.scheme(), parsed.host_str()?);
    if let Some(port) = parsed.port() {
        use std::fmt::Write as _;
        let _ = write!(base, ":{port}");
    }
    base.push_str(base_path);
    canonicalize_origin(&base)
}

/// Derive a stable, token-independent, irreversible account fingerprint from
/// `(server, canonical_origin, user_id)`.
///
/// Returns `None` for Plex or when `user_id` or `canonical_origin` is empty.
#[must_use]
pub fn session_fingerprint(
    server: Server,
    canonical_origin: &str,
    user_id: &str,
) -> Option<String> {
    if !server.is_emby_like() {
        return None;
    }
    let origin = canonicalize_origin(canonical_origin)?;
    let uid = user_id.trim();
    if uid.is_empty() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"kiseki-session-v1\0");
    hasher.update(server.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(origin.as_bytes());
    hasher.update(b"\0");
    hasher.update(uid.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Some(hex)
}

/// One persisted Emby or Jellyfin session.
///
/// Implements a redacted [`fmt::Debug`] so tokens, user IDs, and auth headers
/// can never leak into logs or panic messages.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMediaSession {
    pub fingerprint: String,
    pub server: Server,
    pub origin: String,
    pub api_key: String,
    pub user_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    /// Strictly whitelisted rebuilt `MediaBrowser ` header (Jellyfin only;
    /// always `None` for Emby).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub server_version: String,
    #[serde(default)]
    pub mount_disk_mode: bool,
    #[serde(default)]
    pub captured_at_ms: u64,
}

impl fmt::Debug for StoredMediaSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredMediaSession")
            .field("fingerprint", &self.fingerprint)
            .field("server", &self.server)
            .field("origin", &self.origin)
            .field("api_key", &"<redacted>")
            .field("user_id", &"<redacted>")
            .field("device_id", &self.device_id)
            .field("client_name", &self.client_name)
            .field("device_name", &self.device_name)
            .field("client_version", &self.client_version)
            .field(
                "auth_header",
                &self.auth_header.as_ref().map(|_| "<redacted>"),
            )
            .field("server_version", &self.server_version)
            .field("mount_disk_mode", &self.mount_disk_mode)
            .field("captured_at_ms", &self.captured_at_ms)
            .finish()
    }
}

impl StoredMediaSession {
    /// Construct a validated session from a browser playback payload and its
    /// parsed [`PlaybackData`]. Returns `None` if the request is not Emby/Jellyfin
    /// or lacks a valid `http`/`https` origin, non-empty token, or non-empty
    /// `user_id`.
    #[must_use]
    pub fn from_browser_playback(
        data: &PlaybackData,
        server_address: &str,
        playback_url: &str,
        request_headers: &BTreeMap<String, String>,
    ) -> Option<Self> {
        if !data.server.is_emby_like() {
            return None;
        }
        let origin = origin_from_capture(server_address, playback_url)
            .or_else(|| origin_from_playback_data(data))?;
        let api_key = data.api_key.trim();
        let user_id = data.user_id.trim();
        if api_key.is_empty() || user_id.is_empty() {
            return None;
        }
        let fingerprint = session_fingerprint(data.server, &origin, user_id)?;
        let auth_header = if data.server == Server::Jellyfin {
            extract_whitelisted_jellyfin_auth_header(
                request_headers,
                Some(api_key),
            )
        } else {
            None
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        Some(Self {
            fingerprint,
            server: data.server,
            origin,
            api_key: api_key.to_owned(),
            user_id: user_id.to_owned(),
            device_id: data.device_id.trim().to_owned(),
            client_name: data
                .client_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            device_name: data
                .device_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            client_version: data
                .client_version
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            auth_header,
            server_version: data.server_version.trim().to_owned(),
            mount_disk_mode: data.mount_disk_mode,
            captured_at_ms: now_ms,
        })
    }

    fn normalized(mut self) -> Option<Self> {
        if !self.server.is_emby_like() {
            return None;
        }
        let origin = canonicalize_origin(&self.origin)?;
        let api_key = self.api_key.trim().to_owned();
        let user_id = self.user_id.trim().to_owned();
        if api_key.is_empty() || user_id.is_empty() {
            return None;
        }
        let expected_fp = session_fingerprint(self.server, &origin, &user_id)?;
        if !self.fingerprint.is_empty() && self.fingerprint != expected_fp {
            return None;
        }
        let auth_header = if self.server == Server::Jellyfin {
            self.auth_header.and_then(|raw| {
                let mut hdrs = BTreeMap::new();
                hdrs.insert("X-Emby-Authorization".to_owned(), raw);
                extract_whitelisted_jellyfin_auth_header(&hdrs, Some(&api_key))
            })
        } else {
            None
        };
        self.fingerprint = expected_fp;
        self.origin = origin;
        self.api_key = api_key;
        self.user_id = user_id;
        self.device_id = self.device_id.trim().to_owned();
        self.client_name = self
            .client_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.device_name = self
            .device_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.client_version = self
            .client_version
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.auth_header = auth_header;
        Some(self)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct StoreEnvelope {
    version: u32,
    #[serde(default)]
    entries: Vec<serde_json::Value>,
}

struct StoreInner {
    path: PathBuf,
    lock_path: PathBuf,
    op_lock: Mutex<()>,
}

/// Shared, thread-safe, multi-process-safe handle to the persisted media server
/// session store.
#[derive(Clone)]
pub struct MediaSessionStore {
    inner: Arc<StoreInner>,
}

impl fmt::Debug for MediaSessionStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaSessionStore")
            .field("path", &self.inner.path)
            .finish()
    }
}

impl MediaSessionStore {
    /// Open (and validate, if present) the session store under `data_dir`.
    /// Never panics; degrades safely on missing/corrupt files or DPAPI
    /// decryption failure without retaining plaintext copies in memory.
    #[must_use]
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(SESSION_STORE_FILE_NAME);
        let lock_path = data_dir.join(SESSION_STORE_LOCK_NAME);
        // Probe once at startup so corrupt/unreadable files log a warning early.
        let _ = load_from_disk_unlocked(&path);
        // Best-effort sweep of any leftover `.corrupt` backup from a prior run
        // (e.g. transiently locked by AV during `clear_all` or a failed write).
        cleanup_corrupt_backup_best_effort(&path);
        Self {
            inner: Arc::new(StoreInner {
                path,
                lock_path,
                op_lock: Mutex::new(()),
            }),
        }
    }

    /// The path to the persisted session store file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Reload the latest state from disk so cross-process updates (e.g. CLI vs
    /// GUI) are observed immediately without retaining duplicate credential
    /// copies in memory.
    #[must_use]
    pub fn snapshot(&self) -> HashMap<String, StoredMediaSession> {
        let _guard = self.inner.op_lock.lock();
        match load_from_disk_unlocked(&self.inner.path) {
            DiskLoad::Loaded(disk) => disk,
            DiskLoad::Missing
            | DiskLoad::IoError(_)
            | DiskLoad::CorruptOrUndecryptable(_) => HashMap::new(),
        }
    }

    /// Number of currently stored valid sessions (freshly read from disk).
    #[must_use]
    pub fn count(&self) -> usize {
        self.snapshot().len()
    }

    /// Insert or update a validated session via reload-merge-atomic-replace
    /// under in-process mutex + OS file lock.
    ///
    /// - Transient I/O read failures (`DiskLoad::IoError`) return `Err` without
    ///   modifying the existing file.
    /// - Permanently corrupted / undecryptable / incompatible-schema files are
    ///   quarantined to `media_sessions.dat.corrupt` (preserving the raw bytes)
    ///   so future browser plays self-heal instead of trapping the user in a
    ///   permanent dead-end.
    pub fn upsert(&self, session: StoredMediaSession) -> Result<(), String> {
        let Some(clean) = session.normalized() else {
            return Err("invalid media server session".to_owned());
        };
        self.with_file_lock(CorruptPolicy::QuarantineAndReset, |map| {
            map.insert(clean.fingerprint.clone(), clean);
            (true, ())
        })
    }

    /// Compare-And-Delete for `401 Unauthorized`: remove `fingerprint` ONLY if
    /// the currently stored `api_key` still equals `failed_token`. Returns
    /// `Ok(true)` if an entry was actually removed.
    pub fn invalidate_if_token_matches(
        &self,
        fingerprint: &str,
        failed_token: &str,
    ) -> Result<bool, String> {
        self.with_file_lock(CorruptPolicy::Refuse, |map| {
            let should_remove = map
                .get(fingerprint)
                .is_some_and(|entry| entry.api_key == failed_token);
            if should_remove {
                map.remove(fingerprint);
                (true, true)
            } else {
                (false, false)
            }
        })
    }

    /// Clear all stored sessions from disk (including any quarantined
    /// `media_sessions.dat.corrupt` backup). Returns the number of live entries
    /// cleared. Even if the existing file is corrupted/undecryptable, an
    /// explicit user clear resets it cleanly.
    pub fn clear_all(&self) -> Result<usize, String> {
        self.with_file_lock(CorruptPolicy::ResetWithoutBackup, |map| {
            let removed = map.len();
            map.clear();
            let dirty = removed > 0 || self.inner.path.exists();
            (dirty, removed)
        })
    }

    /// Resolve the unique available session for a timeline `PlaybackMeta`,
    /// implementing the exact matching contract shared by replay execution and
    /// UI availability queries:
    /// - requires `server` in `{emby, jellyfin}` and non-empty `item_id`;
    /// - when `session_fingerprint` is present: exact match ONLY (never cross-account fallback);
    /// - when `session_fingerprint` is absent (legacy record): canonical origin
    ///   derived from `web_url` must match EXACTLY ONE stored session.
    #[must_use]
    pub fn resolve_unique_session(
        &self,
        meta: &PlaybackMeta,
    ) -> Option<StoredMediaSession> {
        let map = self.snapshot();
        resolve_unique_from_map(&map, meta)
    }

    /// Compute availability booleans for a batch of `(record_id, PlaybackMeta)`
    /// entries plus total stored session count using a single disk snapshot.
    #[must_use]
    pub fn evaluate_availability(
        &self,
        records: &[(u64, Option<&PlaybackMeta>)],
    ) -> (HashMap<u64, bool>, usize) {
        let map = self.snapshot();
        let total = map.len();
        let mut availability = HashMap::with_capacity(records.len());
        for (id, meta) in records {
            let ok = meta
                .is_some_and(|m| resolve_unique_from_map(&map, m).is_some());
            availability.insert(*id, ok);
        }
        (availability, total)
    }

    fn with_file_lock<T>(
        &self,
        corrupt_policy: CorruptPolicy,
        mutate: impl FnOnce(&mut HashMap<String, StoredMediaSession>) -> (bool, T),
    ) -> Result<T, String> {
        let _inproc = self
            .inner
            .op_lock
            .lock()
            .map_err(|_| "session store mutex poisoned".to_owned())?;
        if let Some(parent) = self.inner.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create session store dir: {e}"))?;
        }
        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&self.inner.lock_path)
            .map_err(|e| format!("open session store lock: {e}"))?;
        lock_file
            .lock()
            .map_err(|e| format!("lock session store: {e}"))?;

        let mut just_quarantined = false;
        let mut map = match load_from_disk_unlocked(&self.inner.path) {
            DiskLoad::Missing => HashMap::new(),
            DiskLoad::Loaded(m) => m,
            DiskLoad::IoError(reason) => {
                // Never overwrite or quarantine when an external I/O failure
                // (e.g. AV scan, OneDrive lock, permission glitch) prevented
                // reading the existing store.
                return Err(format!(
                    "refusing to overwrite unreadable session store: {reason}"
                ));
            }
            DiskLoad::CorruptOrUndecryptable(reason) => match corrupt_policy {
                CorruptPolicy::Refuse => {
                    return Err(format!(
                        "refusing to overwrite corrupt session store: {reason}"
                    ));
                }
                CorruptPolicy::QuarantineAndReset => {
                    quarantine_corrupt_file(&self.inner.path)?;
                    just_quarantined = true;
                    warn!(
                        "session_store: quarantined corrupt/undecryptable store to \
                         {SESSION_STORE_CORRUPT_NAME} and resetting ({reason})"
                    );
                    HashMap::new()
                }
                CorruptPolicy::ResetWithoutBackup => HashMap::new(),
            },
        };
        let (dirty, output) = mutate(&mut map);
        if dirty {
            write_to_disk_atomic(&self.inner.path, &map)?;
        }
        if !just_quarantined {
            cleanup_corrupt_backup_best_effort(&self.inner.path);
        }
        drop(lock_file);
        Ok(output)
    }
}

#[derive(Clone, Copy)]
enum CorruptPolicy {
    Refuse,
    QuarantineAndReset,
    ResetWithoutBackup,
}

fn corrupt_backup_path(path: &Path) -> PathBuf {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|dir| dir.join(SESSION_STORE_CORRUPT_NAME))
        .unwrap_or_else(|| PathBuf::from(SESSION_STORE_CORRUPT_NAME))
}

fn cleanup_corrupt_backup_best_effort(path: &Path) {
    let corrupt_path = corrupt_backup_path(path);
    match fs::remove_file(&corrupt_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(first_err) => {
            // Clear a stray Windows read-only attribute and retry once (on
            // Unix `unlink` ignores the file's own read-only bit and we must
            // never widen file permissions); if still locked (e.g. AV scanner),
            // warn and let the next `open()` or `with_file_lock` sweep it so
            // `clear_all` never leaves a contradictory "0 sessions + clear
            // failed" UI state.
            #[cfg(target_os = "windows")]
            if let Ok(meta) = fs::metadata(&corrupt_path) {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(&corrupt_path, perms);
                    if fs::remove_file(&corrupt_path).is_ok() {
                        return;
                    }
                }
            }
            warn!(
                "session_store: failed to remove {SESSION_STORE_CORRUPT_NAME} \
                 (will retry on next store operation): {first_err}"
            );
        }
    }
}

fn quarantine_corrupt_file(path: &Path) -> Result<(), String> {
    let corrupt_path = corrupt_backup_path(path);
    if corrupt_path.exists() {
        let _ = fs::remove_file(&corrupt_path);
    }
    fs::rename(path, &corrupt_path)
        .map_err(|e| format!("quarantine corrupt session store: {e}"))
}

fn server_from_meta(raw: &str) -> Option<Server> {
    if raw.eq_ignore_ascii_case("emby") {
        Some(Server::Emby)
    } else if raw.eq_ignore_ascii_case("jellyfin") {
        Some(Server::Jellyfin)
    } else {
        None
    }
}

/// Pure matcher over an in-memory snapshot map.
#[must_use]
pub fn resolve_unique_from_map(
    map: &HashMap<String, StoredMediaSession>,
    meta: &PlaybackMeta,
) -> Option<StoredMediaSession> {
    let server = server_from_meta(&meta.server)?;
    let item_id = meta.item_id.as_deref().map(str::trim).unwrap_or("");
    if item_id.is_empty() {
        return None;
    }

    if let Some(fp) = meta
        .session_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        // Fingerprint present: strict exact match ONLY; never fall back across accounts.
        return map.get(fp).filter(|entry| entry.server == server).cloned();
    }

    // Legacy record without fingerprint: require canonical origin from `web_url`
    // and EXACTLY ONE matching stored session for that (server, origin).
    let origin = meta.web_url.as_deref().and_then(origin_from_web_url)?;
    let mut matches = map
        .values()
        .filter(|entry| entry.server == server && entry.origin == origin);
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first.clone())
}

enum DiskLoad {
    Missing,
    Loaded(HashMap<String, StoredMediaSession>),
    IoError(String),
    CorruptOrUndecryptable(String),
}

fn load_from_disk_unlocked(path: &Path) -> DiskLoad {
    let raw_bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return DiskLoad::Missing;
        }
        Err(e) => {
            warn!("session_store: failed to read store file: {e}");
            return DiskLoad::IoError(format!("read store file: {e}"));
        }
    };
    if raw_bytes.is_empty() {
        return DiskLoad::Missing;
    }

    #[cfg(target_os = "windows")]
    let json_bytes = match dpapi::unprotect(&raw_bytes) {
        Ok(plain) => plain,
        Err(e) => {
            warn!(
                "session_store: DPAPI decrypt failed; degrading to empty ({e})"
            );
            return DiskLoad::CorruptOrUndecryptable(format!(
                "DPAPI decrypt failed: {e}"
            ));
        }
    };
    #[cfg(not(target_os = "windows"))]
    let json_bytes = raw_bytes;

    let envelope: StoreEnvelope = match serde_json::from_slice::<StoreEnvelope>(
        &json_bytes,
    ) {
        Ok(env) if env.version == STORE_SCHEMA_VERSION => env,
        Ok(env) => {
            warn!(
                version = env.version,
                "session_store: unsupported schema version; degrading to empty"
            );
            return DiskLoad::CorruptOrUndecryptable(format!(
                "unsupported schema version {}",
                env.version
            ));
        }
        Err(e) => {
            warn!(
                "session_store: corrupt container JSON; degrading to empty ({e})"
            );
            return DiskLoad::CorruptOrUndecryptable(format!(
                "corrupt container JSON: {e}"
            ));
        }
    };

    let mut out = HashMap::new();
    for raw_entry in envelope.entries {
        match serde_json::from_value::<StoredMediaSession>(raw_entry) {
            Ok(entry) => {
                if let Some(clean) = entry.normalized() {
                    out.insert(clean.fingerprint.clone(), clean);
                } else {
                    warn!("session_store: dropping invalid session entry");
                }
            }
            Err(_) => {
                warn!("session_store: dropping corrupted session entry");
            }
        }
    }
    DiskLoad::Loaded(out)
}

fn write_to_disk_atomic(
    path: &Path,
    map: &HashMap<String, StoredMediaSession>,
) -> Result<(), String> {
    let mut entries: Vec<serde_json::Value> = Vec::with_capacity(map.len());
    let mut sorted: Vec<&StoredMediaSession> = map.values().collect();
    sorted.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
    for item in sorted {
        let val = serde_json::to_value(item)
            .map_err(|e| format!("serialize session entry: {e}"))?;
        entries.push(val);
    }
    let envelope = StoreEnvelope {
        version: STORE_SCHEMA_VERSION,
        entries,
    };
    let json_bytes = serde_json::to_vec(&envelope)
        .map_err(|e| format!("serialize session store: {e}"))?;

    #[cfg(target_os = "windows")]
    let disk_bytes = dpapi::protect(&json_bytes)?;
    #[cfg(not(target_os = "windows"))]
    let disk_bytes = json_bytes;

    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)
        .map_err(|e| format!("create session store dir: {e}"))?;

    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| format!("create session store temp file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let perms = fs::Permissions::from_mode(0o600);
        tmp.as_file()
            .set_permissions(perms)
            .map_err(|e| format!("chmod 0600 session store: {e}"))?;
    }
    tmp.write_all(&disk_bytes)
        .map_err(|e| format!("write session store: {e}"))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("sync session store: {e}"))?;
    tmp.persist(path)
        .map_err(|e| format!("persist session store: {}", e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_session(
        server: Server,
        origin: &str,
        user_id: &str,
        token: &str,
    ) -> StoredMediaSession {
        let canonical = canonicalize_origin(origin).expect("origin");
        let fp = session_fingerprint(server, &canonical, user_id).expect("fp");
        StoredMediaSession {
            fingerprint: fp,
            server,
            origin: canonical,
            api_key: token.to_owned(),
            user_id: user_id.to_owned(),
            device_id: "dev-1".to_owned(),
            client_name: None,
            device_name: None,
            client_version: None,
            auth_header: None,
            server_version: "4.9.0".to_owned(),
            mount_disk_mode: false,
            captured_at_ms: 1000,
        }
    }

    fn mk_meta(
        server: &str,
        web_url: Option<&str>,
        fp: Option<String>,
    ) -> PlaybackMeta {
        PlaybackMeta {
            server: server.to_owned(),
            item_id: Some("100".to_owned()),
            series_id: None,
            season_number: None,
            index: None,
            item_type: Some("Episode".to_owned()),
            host_label: Some("media.example.com".to_owned()),
            web_url: web_url.map(ToOwned::to_owned),
            media_source_id: None,
            session_fingerprint: fp,
        }
    }

    #[test]
    fn origin_canonicalization_normalizes_case_default_ports_subpath_and_strips_userinfo()
     {
        assert_eq!(
            canonicalize_origin("HTTPS://USER:PASS@Media.Example.COM:443/sub/"),
            Some("https://media.example.com/sub".to_owned())
        );
        assert_eq!(
            canonicalize_origin("http://Media.Example.COM:80/"),
            Some("http://media.example.com".to_owned())
        );
        assert_eq!(
            canonicalize_origin("https://media.example.com:8920/emby-proxy/"),
            Some("https://media.example.com:8920/emby-proxy".to_owned())
        );
        assert_eq!(
            origin_from_web_url(
                "https://Media.Example.COM:443/sub/web/index.html#!/item?id=42"
            ),
            Some("https://media.example.com/sub".to_owned())
        );
        assert_eq!(canonicalize_origin("ftp://media.example.com"), None);
    }

    #[test]
    fn empty_user_id_is_rejected_and_debug_is_redacted() {
        assert!(session_fingerprint(Server::Emby, "https://h", "").is_none());
        assert!(
            session_fingerprint(Server::Emby, "https://h", "   ").is_none()
        );

        let mut data = PlaybackData {
            server: Server::Emby,
            scheme: "https".to_owned(),
            netloc: "media.example.com".to_owned(),
            api_key: "SECRET_TOKEN".to_owned(),
            user_id: String::new(),
            ..PlaybackData::default()
        };
        assert!(
            StoredMediaSession::from_browser_playback(
                &data,
                "https://media.example.com",
                "",
                &BTreeMap::new(),
            )
            .is_none()
        );

        data.user_id = "PRIVATE_UID".to_owned();
        let sess = StoredMediaSession::from_browser_playback(
            &data,
            "https://media.example.com",
            "",
            &BTreeMap::new(),
        )
        .expect("valid session");
        let dbg = format!("{sess:?}");
        assert!(!dbg.contains("SECRET_TOKEN"));
        assert!(!dbg.contains("PRIVATE_UID"));
    }

    #[test]
    fn jellyfin_header_whitelist_strips_cookie_and_bearer_and_syncs_rotated_token()
     {
        let mut headers = BTreeMap::new();
        headers.insert("Cookie".to_owned(), "sid=abc".to_owned());
        headers.insert(
            "Authorization".to_owned(),
            "Bearer evil-jwt-token".to_owned(),
        );
        let data = PlaybackData {
            server: Server::Jellyfin,
            scheme: "https".to_owned(),
            netloc: "jf.example.com".to_owned(),
            api_key: "NEW_TOKEN".to_owned(),
            user_id: "u1".to_owned(),
            device_id: "d1".to_owned(),
            ..PlaybackData::default()
        };
        let sess = StoredMediaSession::from_browser_playback(
            &data,
            "https://jf.example.com",
            "",
            &headers,
        )
        .expect("session");
        // Non-MediaBrowser Authorization & Cookie must never be persisted.
        assert!(sess.auth_header.is_none());

        headers.insert(
            "x-emby-authorization".to_owned(),
            "MediaBrowser Client=\"Jellyfin Web\", Device=\"Chrome\", DeviceId=\"d1\", Version=\"10.9\", Token=\"OLD_TOKEN\"".to_owned(),
        );
        let sess2 = StoredMediaSession::from_browser_playback(
            &data,
            "https://jf.example.com",
            "",
            &headers,
        )
        .expect("session2");
        let hdr = sess2.auth_header.as_deref().expect("rebuilt header");
        assert!(hdr.starts_with("MediaBrowser "));
        assert!(hdr.contains("Token=\"NEW_TOKEN\""));
        assert!(!hdr.contains("OLD_TOKEN"));
        assert!(!hdr.contains("sid=abc"));
    }

    #[test]
    fn round_trip_dpapi_or_0600_and_fingerprint_matching_prevents_cross_account_fallback()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = MediaSessionStore::open(dir.path());
        let sess_a = mk_session(
            Server::Emby,
            "https://Media.Example.com:443",
            "user-a",
            "tok-a1",
        );
        let sess_b = mk_session(
            Server::Emby,
            "https://media.example.com",
            "user-b",
            "tok-b1",
        );
        store.upsert(sess_a.clone())?;
        store.upsert(sess_b.clone())?;

        // On Windows, raw file bytes must NOT contain plaintext tokens.
        #[cfg(target_os = "windows")]
        {
            let raw = fs::read(store.path())?;
            let raw_lossy = String::from_utf8_lossy(&raw);
            assert!(!raw_lossy.contains("tok-a1"));
            assert!(!raw_lossy.contains("user-a"));
        }

        // Reopen from disk: both accounts survive and match independently by fingerprint.
        let reopened = MediaSessionStore::open(dir.path());
        assert_eq!(reopened.count(), 2);

        let meta_a = mk_meta(
            "emby",
            Some("https://media.example.com/web/index.html#!/item?id=1"),
            Some(sess_a.fingerprint.clone()),
        );
        let meta_b = mk_meta(
            "emby",
            Some("https://media.example.com/web/index.html#!/item?id=2"),
            Some(sess_b.fingerprint.clone()),
        );
        let meta_legacy = mk_meta(
            "emby",
            Some("https://media.example.com/web/index.html#!/item?id=3"),
            None,
        );

        assert_eq!(
            reopened.resolve_unique_session(&meta_a).map(|s| s.api_key),
            Some("tok-a1".to_owned())
        );
        assert_eq!(
            reopened.resolve_unique_session(&meta_b).map(|s| s.api_key),
            Some("tok-b1".to_owned())
        );
        // Legacy record with 2 accounts on same origin -> ambiguous -> None.
        assert!(reopened.resolve_unique_session(&meta_legacy).is_none());

        // Compare-And-Delete: wrong/stale token does NOT remove rotated token.
        let sess_a_rotated = mk_session(
            Server::Emby,
            "https://media.example.com",
            "user-a",
            "tok-a2",
        );
        assert_eq!(sess_a_rotated.fingerprint, sess_a.fingerprint);
        reopened.upsert(sess_a_rotated)?;
        assert!(
            !reopened
                .invalidate_if_token_matches(&sess_a.fingerprint, "tok-a1")?
        );
        assert_eq!(
            reopened.resolve_unique_session(&meta_a).map(|s| s.api_key),
            Some("tok-a2".to_owned())
        );

        // Matching token deletes user-a; now ONLY user-b remains on this origin.
        assert!(
            reopened
                .invalidate_if_token_matches(&sess_a.fingerprint, "tok-a2")?
        );
        // CRITICAL: user-a's fingerprinted record MUST NOT fall back to user-b!
        assert!(reopened.resolve_unique_session(&meta_a).is_none());
        // Legacy record without fingerprint now sees unique session (user-b).
        assert_eq!(
            reopened
                .resolve_unique_session(&meta_legacy)
                .map(|s| s.api_key),
            Some("tok-b1".to_owned())
        );

        // Clear all works and leaves 0 sessions.
        assert_eq!(reopened.clear_all()?, 1);
        assert_eq!(reopened.count(), 0);
        Ok(())
    }

    #[test]
    fn concurrent_handles_do_not_resurrect_deleted_entries_and_isolate_corruption()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store1 = MediaSessionStore::open(dir.path());
        let store2 = MediaSessionStore::open(dir.path());

        let sess_a = mk_session(Server::Emby, "https://a.example", "u1", "t1");
        let sess_b = mk_session(Server::Emby, "https://b.example", "u2", "t2");
        store1.upsert(sess_a.clone())?;
        // store2 has stale cache before reload; deleting via store2 and upserting
        // sess_b via store1 must NOT resurrect sess_a.
        assert!(store2.invalidate_if_token_matches(&sess_a.fingerprint, "t1")?);
        store1.upsert(sess_b.clone())?;
        let final_map = store1.snapshot();
        assert_eq!(final_map.len(), 1);
        assert!(final_map.contains_key(&sess_b.fingerprint));

        // Corrupt single entry inside valid envelope: valid entry survives.
        let env = StoreEnvelope {
            version: STORE_SCHEMA_VERSION,
            entries: vec![
                serde_json::to_value(&sess_b)?,
                serde_json::json!({"broken": true}),
            ],
        };
        let bytes = serde_json::to_vec(&env)?;
        #[cfg(target_os = "windows")]
        let disk = dpapi::protect(&bytes)?;
        #[cfg(not(target_os = "windows"))]
        let disk = bytes;
        fs::write(store1.path(), disk)?;

        let loaded = MediaSessionStore::open(dir.path());
        assert_eq!(loaded.count(), 1);
        assert!(loaded.snapshot().contains_key(&sess_b.fingerprint));

        // Corrupt container bytes degrade safely to empty on read...
        let corrupt_bytes = b"not-valid-dpapi-or-json".to_vec();
        fs::write(store1.path(), &corrupt_bytes)?;
        let degraded = MediaSessionStore::open(dir.path());
        assert_eq!(degraded.count(), 0);

        // `invalidate_if_token_matches` refuses to touch a corrupt store file.
        assert!(
            degraded
                .invalidate_if_token_matches(&sess_b.fingerprint, "t2")
                .is_err()
        );
        assert_eq!(fs::read(store1.path())?, corrupt_bytes);

        // `upsert` quarantines the corrupt bytes to `media_sessions.dat.corrupt`
        // (preserving them) and self-heals with the new session instead of
        // dead-ending with a disabled Clear button.
        let sess_c = mk_session(Server::Emby, "https://c.example", "u3", "t3");
        degraded.upsert(sess_c.clone())?;
        assert_eq!(
            fs::read(dir.path().join(SESSION_STORE_CORRUPT_NAME))?,
            corrupt_bytes
        );
        assert_eq!(degraded.count(), 1);
        assert!(degraded.snapshot().contains_key(&sess_c.fingerprint));

        // Explicit `clear_all` removes live sessions AND any quarantined
        // `media_sessions.dat.corrupt` credential copy under the same lock.
        assert_eq!(degraded.clear_all()?, 1);
        assert_eq!(degraded.count(), 0);
        assert!(!dir.path().join(SESSION_STORE_CORRUPT_NAME).exists());

        // Leftover `.corrupt` backup (even if marked read-only) is swept on
        // next `open()` so credential remnants never linger indefinitely.
        let stale_corrupt = dir.path().join(SESSION_STORE_CORRUPT_NAME);
        fs::write(&stale_corrupt, b"leftover-secret")?;
        let mut perms = fs::metadata(&stale_corrupt)?.permissions();
        perms.set_readonly(true);
        fs::set_permissions(&stale_corrupt, perms)?;
        let _reopened = MediaSessionStore::open(dir.path());
        assert!(!stale_corrupt.exists());

        // Transient I/O read failure (simulated by a directory at the store
        // path) MUST fail `upsert` without quarantining or overwriting.
        let io_dir = tempfile::tempdir()?;
        fs::create_dir(io_dir.path().join(SESSION_STORE_FILE_NAME))?;
        let io_store = MediaSessionStore::open(io_dir.path());
        assert_eq!(io_store.count(), 0);
        assert!(io_store.upsert(sess_c).is_err());
        assert!(io_dir.path().join(SESSION_STORE_FILE_NAME).is_dir());
        assert!(!io_dir.path().join(SESSION_STORE_CORRUPT_NAME).exists());
        Ok(())
    }
}
