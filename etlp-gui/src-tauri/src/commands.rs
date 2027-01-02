//! Tauri command handlers exposed to the frontend.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering,
};

use tauri::State;
use tower::Layer;
use tower_http::normalize_path::NormalizePathLayer;
use tracing::{debug, error, info, warn};

use etlp_config::Config;

pub const APP_LOG_FILE: &str = "kiseki.log";
pub const MPV_LOG_FILE: &str = "mpv.log";
use etlp_download::{
    DEFAULT_MAX_CONCURRENT, DEFAULT_MAX_PER_DOMAIN, DownloadManager,
};
use etlp_net::{HttpClient, HttpClientBuilder, build_media_download_client};
use etlp_server::{AppState, SharedState, build_router, platform};

use crate::config_patch::{
    patch_field, patch_fields, patch_fields_prevalidated, restore_raw_bytes,
};

// ── Localized error helpers ───────────────────────────────────────────────────

fn err_no_config_dir() -> String {
    crate::current_app_lang()
        .pick(
            "无法确定配置目录路径",
            "無法確定設定目錄路徑",
            "cannot determine config directory",
        )
        .to_owned()
}

fn err_no_data_dir() -> String {
    crate::current_app_lang()
        .pick(
            "无法确定数据目录路径",
            "無法確定資料目錄路徑",
            "cannot determine data directory",
        )
        .to_owned()
}

fn err_create_config_dir(e: impl std::fmt::Display) -> String {
    match crate::current_app_lang() {
        etlp_server::NotifyLang::ZhHans => format!("无法创建配置目录：{e}"),
        etlp_server::NotifyLang::ZhHant => format!("無法建立設定目錄：{e}"),
        etlp_server::NotifyLang::En => format!("create config dir: {e}"),
    }
}

fn err_create_data_dir(e: impl std::fmt::Display) -> String {
    match crate::current_app_lang() {
        etlp_server::NotifyLang::ZhHans => format!("无法创建数据目录：{e}"),
        etlp_server::NotifyLang::ZhHant => format!("無法建立資料目錄：{e}"),
        etlp_server::NotifyLang::En => format!("create data dir: {e}"),
    }
}

fn err_icon_too_small(width: u32, height: u32) -> String {
    format!("ICON_TOO_SMALL:{width}x{height}")
}

#[cfg(any(target_os = "windows", test))]
fn is_key_down_bits(state: i16) -> bool {
    (state as u16 & 0x8000) != 0
}

#[cfg(any(target_os = "windows", test))]
fn resolve_primary_mouse_vk(swapped: bool, left_vk: i32, right_vk: i32) -> i32 {
    if swapped { right_vk } else { left_vk }
}

#[cfg(any(target_os = "windows", test))]
fn pack_cursor_lparam(x: i32, y: i32) -> isize {
    let lo = (x as u16) as u32;
    let hi = (y as u16) as u32;
    (lo | (hi << 16)) as isize
}

/// Start a native window move from a JS drag gesture.
///
/// On Windows, Tauri/tao's `startDragging()` bounces across async message queues
/// before entering Win32's move loop, so a quick release can leave the window
/// latched to the cursor (tao #1470/#1472). We schedule directly onto the UI
/// thread without blocking the IPC handler, re-check the live physical primary
/// mouse button (respecting left/right button swap) immediately before and
/// after `ReleaseCapture()`, and queue `WM_NCLBUTTONDOWN` via `PostMessageW`
/// with packed screen coordinates.
///
/// Using `PostMessageW` instead of `SendMessageW` is essential: `run_on_main_thread`
/// executes inside tao's `EventLoopRunner::call_event_handler`, where
/// `should_buffer()` stays `true` until the closure returns. A synchronous
/// `SendMessageW(WM_NCLBUTTONDOWN)` traps Win32's modal drag loop inside
/// `call_event_handler`, buffering `ScaleFactorChanged`, `Resized`, `Moved`,
/// and `UserEvent` (and deferring `RedrawWindow`) until mouse-up.
#[tauri::command]
pub fn start_window_drag(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let hwnd_raw = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
        window
            .run_on_main_thread(move || {
                use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
                use windows::Win32::UI::Input::KeyboardAndMouse::{
                    GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
                };
                use windows::Win32::UI::WindowsAndMessaging::{
                    GetCursorPos, GetSystemMetrics, HTCAPTION, IsWindow,
                    PostMessageW, SM_SWAPBUTTON, WM_NCLBUTTONDOWN,
                };

                // SAFETY: pure Win32 metric/key-state/cursor queries on the
                // window's owning UI thread.
                let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
                let vk = resolve_primary_mouse_vk(
                    swapped,
                    i32::from(VK_LBUTTON.0),
                    i32::from(VK_RBUTTON.0),
                );
                if !is_key_down_bits(unsafe { GetAsyncKeyState(vk) }) {
                    return;
                }

                let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
                if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                    return;
                }

                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                let lparam = LPARAM(pack_cursor_lparam(pt.x, pt.y));

                let _ = unsafe { ReleaseCapture() };
                if !is_key_down_bits(unsafe { GetAsyncKeyState(vk) }) {
                    return;
                }
                let _ = unsafe {
                    PostMessageW(
                        Some(hwnd),
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        lparam,
                    )
                };
            })
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        window.start_dragging().map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CustomIconInfo {
    pub data_url: String,
}

fn custom_icon_path() -> Result<PathBuf, String> {
    let data_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    crate::elevated_fs::create_dir_all(&data_dir)
        .map_err(err_create_data_dir)?;
    Ok(data_dir.join(crate::CUSTOM_APP_ICON_FILE))
}

fn custom_icon_info_from_bytes(bytes: &[u8]) -> CustomIconInfo {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    CustomIconInfo {
        data_url: format!("data:image/png;base64,{encoded}"),
    }
}

fn validate_custom_icon(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let (rgba, width, height) = crate::decode_png_icon(bytes)
        .map_err(|e| format!("ICON_INVALID:{e}"))?;
    if width < 512 || height < 512 {
        return Err(err_icon_too_small(width, height));
    }
    Ok((rgba, width, height))
}

fn io_error_kind(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "not_found",
        std::io::ErrorKind::PermissionDenied => "permission_denied",
        std::io::ErrorKind::WouldBlock => "would_block",
        std::io::ErrorKind::AlreadyExists => "already_exists",
        std::io::ErrorKind::InvalidInput => "invalid_input",
        std::io::ErrorKind::InvalidData => "invalid_data",
        std::io::ErrorKind::TimedOut => "timed_out",
        std::io::ErrorKind::Interrupted => "interrupted",
        std::io::ErrorKind::Unsupported => "unsupported",
        std::io::ErrorKind::UnexpectedEof => "unexpected_eof",
        std::io::ErrorKind::OutOfMemory => "out_of_memory",
        _ => "other",
    }
}

fn log_file_diagnostic(path: &std::path::Path) -> serde_json::Value {
    let metadata = std::fs::metadata(path);
    let parent = path.parent();
    serde_json::json!({
        "path": path.to_string_lossy(),
        "exists": path.exists(),
        "parent": parent.map(|p| p.to_string_lossy().into_owned()),
        "parent_exists": parent.is_some_and(|p| p.exists()),
        "metadata_readable": metadata.is_ok(),
        "readonly": metadata.as_ref().map(|m| m.permissions().readonly()).unwrap_or(false),
        "len": metadata.as_ref().map(|m| m.len()).unwrap_or(0),
    })
}

fn log_clear_error(
    path: &std::path::Path,
    stage: &str,
    error: &std::io::Error,
) -> String {
    let diagnostic = log_file_diagnostic(path);
    tracing::warn!(
        path = %path.display(),
        stage,
        kind = io_error_kind(error),
        error = %error,
        diagnostic = %diagnostic,
        "clear log file failed"
    );
    serde_json::json!({
        "code": "LOG_CLEAR_FAILED",
        "stage": stage,
        "kind": io_error_kind(error),
        "message": error.to_string(),
        "diagnostic": diagnostic,
    })
    .to_string()
}

fn log_clear_elevation_error(
    path: &std::path::Path,
    stage: &str,
    error: &std::io::Error,
    elevated_error: &str,
) -> String {
    let diagnostic = log_file_diagnostic(path);
    tracing::warn!(
        path = %path.display(),
        stage,
        kind = io_error_kind(error),
        error = %error,
        elevated_error,
        diagnostic = %diagnostic,
        "clear log file elevation failed"
    );
    serde_json::json!({
        "code": "LOG_CLEAR_FAILED",
        "stage": stage,
        "kind": io_error_kind(error),
        "message": error.to_string(),
        "elevated_error": elevated_error,
        "diagnostic": diagnostic,
    })
    .to_string()
}

fn truncate_log_file_with_diagnostics(
    path: &std::path::Path,
    open_stage: &str,
    truncate_stage: &str,
) -> Result<(), String> {
    match std::fs::OpenOptions::new().write(true).open(path) {
        Ok(file) => match file.set_len(0) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                crate::elevated_fs::truncate_file(path).map_err(|elevated| {
                    log_clear_elevation_error(
                        path,
                        truncate_stage,
                        &e,
                        &elevated,
                    )
                })
            }
            Err(e) => Err(log_clear_error(path, truncate_stage, &e)),
        },
        // Nothing written yet -> nothing to clear.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            crate::elevated_fs::truncate_file(path).map_err(|elevated| {
                log_clear_elevation_error(path, open_stage, &e, &elevated)
            })
        }
        Err(e) => Err(log_clear_error(path, open_stage, &e)),
    }
}

// ── Managed state ─────────────────────────────────────────────────────────────

// ── Recent sync history persistence ───────────────────────────────────────────

/// File name of the persisted recent-sync history inside the data directory.
pub(crate) const SYNC_HISTORY_FILE: &str = "sync-history.json";

/// On-disk envelope version for `sync-history.json`.
const SYNC_HISTORY_SCHEMA: u32 = 1;

/// Versioned envelope persisted to `sync-history.json`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SyncHistoryFile {
    schema: u32,
    #[serde(default)]
    records: Vec<etlp_server::SyncRecord>,
}

/// Borrowing twin of [`SyncHistoryFile`] used for writing, so persisting a
/// snapshot never clones every record a second time.
#[derive(Debug, serde::Serialize)]
struct SyncHistoryFileRef<'a> {
    schema: u32,
    records: &'a [etlp_server::SyncRecord],
}

/// Resolve `data_dir()/sync-history.json`, or `None` when the data directory
/// cannot be determined.
fn sync_history_path() -> Option<PathBuf> {
    platform::data_dir().map(|dir| dir.join(SYNC_HISTORY_FILE))
}

/// Incrementally maintained count of buffered records at/after the caller's
/// local-midnight cutoff. The cutoff changes at most once per day; until the
/// first query seeds it (`cutoff == None`) the next query recomputes once.
#[derive(Debug, Default)]
pub(crate) struct TodayCountCache {
    cutoff: Option<u64>,
    total: usize,
}

impl TodayCountCache {
    fn on_push(&mut self, rec: &etlp_server::SyncRecord) {
        if self.cutoff.is_some_and(|cutoff| rec.timestamp_ms >= cutoff) {
            self.total += 1;
        }
    }

    fn on_pop(&mut self, rec: &etlp_server::SyncRecord) {
        if self.cutoff.is_some_and(|cutoff| rec.timestamp_ms >= cutoff) {
            self.total = self.total.saturating_sub(1);
        }
    }

    fn on_clear(&mut self) {
        self.total = 0;
    }

    fn reset(&mut self) {
        self.cutoff = None;
        self.total = 0;
    }

    /// Return the count for `cutoff`, recomputing the cache once when the
    /// cutoff differs from the tracked one.
    fn count_for(
        &mut self,
        buf: &VecDeque<etlp_server::SyncRecord>,
        cutoff: u64,
    ) -> usize {
        if self.cutoff == Some(cutoff) {
            return self.total;
        }
        let total = buf.iter().filter(|rec| rec.timestamp_ms >= cutoff).count();
        self.cutoff = Some(cutoff);
        self.total = total;
        total
    }
}

/// Drop the oldest records until at most `limit` remain (`0` = unlimited).
///
/// The buffer is newest-first, so the tail holds the oldest entries. The
/// today-count cache (when present) is decremented for each dropped record so
/// it stays in lock-step with the buffer.
fn truncate_recent_history(
    buf: &mut VecDeque<etlp_server::SyncRecord>,
    mut cache: Option<&mut TodayCountCache>,
    limit: usize,
) {
    if limit == 0 {
        return;
    }
    while buf.len() > limit {
        let Some(rec) = buf.pop_back() else {
            break;
        };
        if let Some(cache) = cache.as_deref_mut() {
            cache.on_pop(&rec);
        }
    }
}

/// Append records into an already-locked buffer and apply the retention limit,
/// updating the today-count cache on every push/pop.
fn append_recent_syncs_core(
    buf: &mut VecDeque<etlp_server::SyncRecord>,
    mut cache: Option<&mut TodayCountCache>,
    limit: usize,
    batch: &etlp_server::SyncBatchSummary,
) {
    for item in batch.items.iter().rev() {
        buf.push_front(item.clone());
        if let Some(cache) = cache.as_deref_mut() {
            cache.on_push(item);
        }
    }
    truncate_recent_history(buf, cache, limit);
}

/// Append actionable records from `batch` into `history` (newest first) and
/// apply the retention `limit` (`0` = unlimited).
///
/// Deliberately returns nothing: callers that need the resulting list snapshot
/// it themselves, so appending never clones the whole buffer.
#[cfg(test)]
pub(crate) fn append_recent_syncs(
    history: &Mutex<VecDeque<etlp_server::SyncRecord>>,
    limit: usize,
    batch: &etlp_server::SyncBatchSummary,
) {
    let Ok(mut buf) = history.lock() else {
        return;
    };
    append_recent_syncs_core(&mut buf, None, limit, batch);
}

/// Write `body` to `path` through a sibling `.tmp` file + `sync_all` + rename so
/// a crash can never leave a half-written file behind.
pub(crate) fn write_file_atomic(path: &Path, body: &str) -> Result<(), String> {
    use std::io::Write as _;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }

    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);

    {
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| format!("create {}: {e}", tmp.display()))?;
        if let Err(e) = file
            .write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
        {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("write {}: {e}", tmp.display()));
        }
    }

    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows can refuse to replace a file another process (antivirus,
            // indexer) still holds open; drop the old file and retry once so the
            // write still lands instead of silently losing the record.
            if path.exists() {
                let _ = std::fs::remove_file(path);
                if std::fs::rename(&tmp, path).is_ok() {
                    return Ok(());
                }
            }
            let _ = std::fs::remove_file(&tmp);
            Err(format!("replace {}: {first}", path.display()))
        }
    }
}

/// Serialize `records` into the versioned envelope and write it atomically.
fn write_sync_history_file(
    path: &Path,
    records: &[etlp_server::SyncRecord],
) -> Result<(), String> {
    let envelope = SyncHistoryFileRef {
        schema: SYNC_HISTORY_SCHEMA,
        records,
    };
    let body = serde_json::to_string_pretty(&envelope)
        .map_err(|e| format!("serialize sync history: {e}"))?;
    write_file_atomic(path, &body)
}

/// Load persisted recent sync records from `path`, capped to `limit`
/// (`0` = unlimited).
///
/// A missing, corrupt or version-mismatched file logs a warning and yields an
/// empty list so it can never block startup.
pub(crate) fn load_sync_history_file(
    path: &Path,
    limit: usize,
) -> Vec<etlp_server::SyncRecord> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Vec::new();
        }
        Err(e) => {
            warn!(path = %path.display(), "cannot read sync history: {e}");
            return Vec::new();
        }
    };
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let envelope: SyncHistoryFile = match serde_json::from_str(raw) {
        Ok(envelope) => envelope,
        Err(e) => {
            warn!(
                path = %path.display(),
                "ignoring unreadable sync history: {e}"
            );
            return Vec::new();
        }
    };
    if envelope.schema != SYNC_HISTORY_SCHEMA {
        warn!(
            path = %path.display(),
            schema = envelope.schema,
            "ignoring sync history with unsupported schema"
        );
        return Vec::new();
    }
    let mut records = envelope.records;
    if limit > 0 && records.len() > limit {
        records.truncate(limit);
    }
    records
}

/// Remove the persisted history file. `Ok(true)` when a file was removed and
/// `Ok(false)` when none existed.
fn remove_sync_history_file(path: &Path) -> Result<bool, String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e)
            if e.kind() == std::io::ErrorKind::IsADirectory
                || e.kind() == std::io::ErrorKind::PermissionDenied =>
        {
            // A directory or locked file can block deletion forever. Move it
            // aside instead so the active path is clear; leave the backup for
            // manual recovery rather than deleting unrelated contents.
            let backup = path.with_extension(format!(
                "deleted-{}-{}",
                std::process::id(),
                now_epoch_ms()
            ));
            match std::fs::rename(path, &backup) {
                Ok(()) => {
                    warn!(
                        path = %path.display(),
                        backup = %backup.display(),
                        "sync history moved aside instead of deleted"
                    );
                    Ok(true)
                }
                Err(rename_err) => Err(format!(
                    "remove {}: {e}; move aside failed: {rename_err}",
                    path.display()
                )),
            }
        }
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}

/// Persist the current in-memory history to `path`, serialized by the state's
/// disk lock so concurrent writers, clears, and persistence toggles can never
/// interleave or resurrect cleared records.
fn persist_sync_history_current(
    state: &GuiState,
    path: &Path,
) -> Result<(), String> {
    let Ok(_guard) = state.sync_history_disk_lock.lock() else {
        return Err("lock sync_history_disk_lock".to_owned());
    };
    if !state.persist_recent_syncs.load(Ordering::Acquire) {
        return Ok(());
    }
    let limit = state.recent_sync_limit.load(Ordering::Acquire);
    let snapshot = snapshot_recent_syncs(state, limit);
    write_sync_history_file(path, &snapshot)
}

/// Snapshot the in-memory history (newest first), trimmed to `limit`.
fn snapshot_recent_syncs(
    state: &GuiState,
    limit: usize,
) -> Vec<etlp_server::SyncRecord> {
    state
        .sync_history
        .lock()
        .map(|buf| {
            buf.iter()
                .take(if limit == 0 { usize::MAX } else { limit })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// Append actionable records from `batch` into the state's history, applying the
/// live retention limit and persisting atomically when enabled.
///
/// The history mutex is released before touching disk, and `persist_sync_history_current`
/// re-checks the persistence flag and snapshots under `sync_history_disk_lock`.
pub(crate) fn push_recent_syncs(
    state: &GuiState,
    batch: &etlp_server::SyncBatchSummary,
) {
    let limit = state.recent_sync_limit.load(Ordering::Acquire);
    if let Ok(mut buf) = state.sync_history.lock() {
        let mut cache = state.sync_today_cache.lock().ok();
        append_recent_syncs_core(&mut buf, cache.as_deref_mut(), limit, batch);
    }
    if !state.persist_recent_syncs.load(Ordering::Acquire) {
        return;
    }
    let Some(path) = sync_history_path() else {
        warn!("cannot resolve data dir; sync history not persisted");
        return;
    };
    if let Err(e) = persist_sync_history_current(state, &path) {
        warn!(path = %path.display(), "persist sync history failed: {e}");
    }
}

/// Apply the live `persist_recent_syncs` setting.
///
/// Turning it off removes the on-disk file while keeping the in-memory list;
/// turning it on immediately writes the current in-memory list.
pub(crate) fn set_persist_recent_syncs(
    state: &GuiState,
    enabled: bool,
    path: &Path,
) -> Result<(), String> {
    let Ok(_guard) = state.sync_history_disk_lock.lock() else {
        return Err("lock sync_history_disk_lock".to_owned());
    };
    state.persist_recent_syncs.store(enabled, Ordering::Release);
    if enabled {
        let limit = state.recent_sync_limit.load(Ordering::Acquire);
        let snapshot = snapshot_recent_syncs(state, limit);
        return write_sync_history_file(path, &snapshot);
    }
    let removed = remove_sync_history_file(path)?;
    debug!(removed, path = %path.display(), "sync history persistence off");
    Ok(())
}

/// Apply the live `recent_sync_limit` (`0` = unlimited): trim the in-memory
/// history immediately and re-persist when persistence is enabled.
pub(crate) fn set_recent_sync_limit(
    state: &GuiState,
    limit: usize,
    path: &Path,
) -> Result<(), String> {
    let Ok(_guard) = state.sync_history_disk_lock.lock() else {
        return Err("lock sync_history_disk_lock".to_owned());
    };
    state.recent_sync_limit.store(limit, Ordering::Release);
    let Ok(mut buf) = state.sync_history.lock() else {
        return Err("lock sync_history".to_owned());
    };
    let mut cache = state.sync_today_cache.lock().ok();
    truncate_recent_history(&mut buf, cache.as_deref_mut(), limit);
    drop(cache);
    let snapshot: Vec<etlp_server::SyncRecord> = buf.iter().cloned().collect();
    drop(buf);
    if state.persist_recent_syncs.load(Ordering::Acquire) {
        write_sync_history_file(path, &snapshot)?;
    }
    Ok(())
}

/// Apply a `[gui].persist_recent_syncs` edit to the live state, degrading to an
/// in-memory-only flag when the data directory is unavailable.
fn apply_persist_recent_syncs_live(state: &GuiState, enabled: bool) {
    match sync_history_path() {
        Some(path) => {
            if let Err(e) = set_persist_recent_syncs(state, enabled, &path) {
                warn!("apply persist_recent_syncs failed: {e}");
            }
        }
        None => {
            state.persist_recent_syncs.store(enabled, Ordering::Release);
            warn!(
                "cannot resolve data dir; persistence toggled in memory only"
            );
        }
    }
}

/// Apply a `[gui].recent_sync_limit` edit to the live state, degrading to an
/// in-memory-only limit when the data directory is unavailable.
fn apply_recent_sync_limit_live(state: &GuiState, limit: usize) {
    match sync_history_path() {
        Some(path) => {
            if let Err(e) = set_recent_sync_limit(state, limit, &path) {
                warn!("apply recent_sync_limit failed: {e}");
            }
        }
        None => {
            state.recent_sync_limit.store(limit, Ordering::Release);
            warn!("cannot resolve data dir; limit updated in memory only");
        }
    }
}

/// Restore the persisted recent-sync history at startup and seed the record-id
/// counter so freshly minted ids can never collide with restored ones.
///
/// Returns the number of restored records.
pub(crate) fn load_recent_syncs_on_startup(state: &GuiState) -> usize {
    if !state.persist_recent_syncs.load(Ordering::Acquire) {
        return 0;
    }
    let Some(path) = sync_history_path() else {
        return 0;
    };
    let limit = state.recent_sync_limit.load(Ordering::Acquire);
    let records = load_sync_history_file(&path, limit);
    let count = records.len();
    if count == 0 {
        return 0;
    }
    let max_id = records.iter().map(|r| r.id).max().unwrap_or(0);
    if let Ok(mut buf) = state.sync_history.lock() {
        buf.clear();
        for record in records {
            buf.push_back(record);
        }
        if let Ok(mut cache) = state.sync_today_cache.lock() {
            cache.reset();
        }
    }
    etlp_server::seed_next_record_id(max_id.saturating_add(1));
    info!(count, max_id, "restored recent sync history");
    count
}

/// Overview-navigation handshake state shared between native notification
/// activation and the main WebView mount lifecycle.
const OVERVIEW_NAV_NOT_READY: u8 = 0;
const OVERVIEW_NAV_PENDING: u8 = 1;
const OVERVIEW_NAV_READY: u8 = 2;

/// One recent playback failure shown in Overview.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PlaybackErrorDto {
    pub id: u64,
    pub item_title: String,
    pub episode: Option<i64>,
    pub code: String,
    pub reason: String,
    pub timestamp_ms: u64,
    /// Backend dedupe key (`session|episode|title`, or a caller-supplied key).
    pub dedupe_key: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PlaybackErrorRecord {
    pub dto: PlaybackErrorDto,
    pub dedupe_key: String,
}

pub struct GuiState {
    pub running: AtomicBool,
    pub app_state: Mutex<Option<SharedState>>,
    pub shutdown_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub lifecycle_lock: tokio::sync::Mutex<()>,
    /// Serializes `update_config_field` and `reload_config` so concurrent UI
    /// edits (e.g. proxy input blur + proxy toggle click) cannot apply stale
    /// config snapshots out of order.
    pub config_lock: tokio::sync::Mutex<()>,
    pub port: AtomicU16,
    /// Monotonic instant the service last started, or `None` while stopped.
    /// Lives in the backend so uptime survives window reloads but resets on a
    /// process restart (the in-process server dies with the app), keeping the
    /// reported uptime tied to the service's real lifecycle rather than a
    /// client-persisted timestamp.
    pub started_at: Mutex<Option<std::time::Instant>>,
    pub log_file: Mutex<PathBuf>,
    pub log_read_pos: Mutex<u64>,
    pub log_handle: Mutex<Option<etlp_logging::LogHandle>>,
    /// Single-flight flag preventing concurrent `download_and_apply_update`
    /// calls from racing on the update staging directory.
    pub update_in_progress: AtomicBool,
    /// Monotonic generation counter bumped on every hide/show transition so a
    /// pending delayed-destroy task can tell whether the window was reopened
    /// before the idle grace period elapsed.
    pub window_hide_epoch: AtomicU64,
    /// Set when the user triggers "About" from the tray while the main window
    /// does not exist yet; consumed once by the frontend on mount.
    pub pending_about: AtomicBool,
    /// Atomic 3-state handshake (`OVERVIEW_NAV_NOT_READY` / `_PENDING` /
    /// `_READY`) coordinating notification-click Overview navigation with
    /// frontend `"navigate-overview"` listener readiness without TOCTOU races.
    pub overview_nav_state: std::sync::atomic::AtomicU8,
    /// In-memory ring buffer of recent actionable sync outcomes (newest first).
    /// Lives on `GuiState` so restarting/reloading the embedded server does not
    /// wipe history.
    pub sync_history: Arc<Mutex<VecDeque<etlp_server::SyncRecord>>>,
    /// Incremental cache for `RecentSyncsPage::today_total`, kept in sync with
    /// every mutation of `sync_history` (lock order: history, then cache).
    pub(crate) sync_today_cache: Mutex<TodayCountCache>,
    /// Reusable channel sender attached to each newly created `AppState`.
    pub sync_notify_tx: Mutex<Option<etlp_server::SyncNotifySender>>,
    /// Reusable playback-failure channel sender, attached to each AppState.
    pub playback_notify_tx: Mutex<Option<etlp_server::PlaybackNotifySender>>,
    /// Session-scoped recent playback failures (newest first, bounded).
    pub(crate) playback_errors: Arc<Mutex<VecDeque<PlaybackErrorRecord>>>,
    pub playback_error_seq: AtomicU64,
    /// Live mirror of `[gui].persist_recent_syncs`.
    pub persist_recent_syncs: AtomicBool,
    /// Live mirror of `[gui].recent_sync_limit` (`0` = unlimited).
    pub recent_sync_limit: AtomicUsize,
    /// Serializes atomic rewrites of `sync-history.json` so concurrent
    /// `push_recent_syncs` calls never interleave temp-file/rename pairs.
    pub sync_history_disk_lock: Mutex<()>,
    /// Generation counter for the single active Trakt device-auth poll.
    pub trakt_auth_epoch: AtomicU64,
    /// Cancellation handle for the active Trakt device-auth poll.
    pub trakt_auth_cancel: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// Active Trakt device-code authorization session paired with its epoch.
    pub trakt_pending_auth: Mutex<Option<(u64, TraktPendingAuth)>>,
    /// Last effective Trakt `Client ID` reconciled by this process. A change
    /// cancels any active device-auth poll, even when no token file exists.
    pub trakt_effective_client_id: Mutex<Option<String>>,
    /// Set once the one-shot startup session recovery has been launched, so
    /// stop/start and reload cycles never recover/track the same session twice.
    pub session_recovery_started: AtomicBool,
    /// Set once the one-shot `dev.kill_process_at_start` cleanup has run.
    pub kill_player_done: AtomicBool,
    /// Latest background startup update-check result, readable by the WebView
    /// whenever it mounts (including after a silent start).
    pub startup_update: Mutex<Option<UpdateInfo>>,
    /// Set right before programmatic application exit (tray quit, updater exit)
    /// so `CloseRequested` does not hide to tray or send the close-to-tray notice.
    /// Must never be set by idle WebView destruction (`RunEvent::ExitRequested`
    /// with `code: None`).
    pub app_exiting: AtomicBool,
    /// In-memory once-gate ensuring `CloseRequested` dispatches the background
    /// close-to-tray notice check at most once per process without synchronous
    /// disk I/O on the UI thread.
    pub close_tray_notice_dispatched: AtomicBool,
    /// Shared isolated persistent store for Emby / Jellyfin direct-replay
    /// sessions. Owned at the host layer so cold-start OFFLINE, running, and
    /// paused states all observe the exact same source of truth.
    pub session_store: etlp_server::MediaSessionStore,
    /// Cancellation token cancelled during programmatic app exit so any
    /// in-flight timeline direct-replay resolution aborts immediately without
    /// blocking shutdown or spawning orphan player processes.
    pub direct_replay_cancel: etlp_server::CancellationToken,
}

/// RAII guard that resets [`GuiState::update_in_progress`] when dropped.
pub struct UpdateInProgressGuard<'a>(&'a AtomicBool);

impl Drop for UpdateInProgressGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Default for GuiState {
    fn default() -> Self {
        let data = platform::data_dir().unwrap_or_else(|| PathBuf::from("."));
        let initial_config = platform::config_dir()
            .and_then(|d| etlp_config::Config::load_from_dir(&d).ok());
        Self::from_initial_config(initial_config, data)
    }
}

impl GuiState {
    fn from_initial_config(
        initial_config: Option<etlp_config::Config>,
        data: PathBuf,
    ) -> Self {
        let initial_port = initial_config
            .as_ref()
            .and_then(|c| u16::try_from(c.server.listen_port).ok())
            .unwrap_or(etlp_config::DEFAULT_LISTEN_PORT as u16);
        let initial_persist = initial_config
            .as_ref()
            .map(|c| c.gui.persist_recent_syncs)
            .unwrap_or(true);
        let initial_limit = initial_config
            .as_ref()
            .map(|c| c.gui.recent_sync_limit)
            .unwrap_or(etlp_config::DEFAULT_RECENT_SYNC_LIMIT);
        let initial_trakt_client_id =
            initial_config.as_ref().map(effective_trakt_client_id);
        Self {
            running: AtomicBool::new(false),
            app_state: Mutex::new(None),
            shutdown_tx: Mutex::new(None),
            lifecycle_lock: tokio::sync::Mutex::new(()),
            config_lock: tokio::sync::Mutex::new(()),
            port: AtomicU16::new(initial_port),
            started_at: Mutex::new(None),
            log_file: Mutex::new(
                platform::log_dir_in(&data).join(APP_LOG_FILE),
            ),
            log_read_pos: Mutex::new(0),
            log_handle: Mutex::new(None),
            update_in_progress: AtomicBool::new(false),
            window_hide_epoch: AtomicU64::new(0),
            pending_about: AtomicBool::new(false),
            overview_nav_state: std::sync::atomic::AtomicU8::new(
                OVERVIEW_NAV_NOT_READY,
            ),
            sync_history: Arc::new(Mutex::new(VecDeque::new())),
            sync_today_cache: Mutex::new(TodayCountCache::default()),
            sync_notify_tx: Mutex::new(None),
            playback_notify_tx: Mutex::new(None),
            playback_errors: Arc::new(Mutex::new(VecDeque::new())),
            playback_error_seq: AtomicU64::new(0),
            persist_recent_syncs: AtomicBool::new(initial_persist),
            recent_sync_limit: AtomicUsize::new(initial_limit),
            sync_history_disk_lock: Mutex::new(()),
            trakt_auth_epoch: AtomicU64::new(0),
            trakt_auth_cancel: Mutex::new(None),
            trakt_pending_auth: Mutex::new(None),
            trakt_effective_client_id: Mutex::new(initial_trakt_client_id),
            session_recovery_started: AtomicBool::new(false),
            kill_player_done: AtomicBool::new(false),
            startup_update: Mutex::new(None),
            app_exiting: AtomicBool::new(false),
            close_tray_notice_dispatched: AtomicBool::new(false),
            session_store: etlp_server::MediaSessionStore::open(&data),
            direct_replay_cancel: etlp_server::CancellationToken::new(),
        }
    }

    /// State for tests: never reads the host's config dir or data dir.
    #[cfg(test)]
    pub(crate) fn new_for_test() -> Self {
        Self::from_initial_config(None, PathBuf::from("."))
    }
    /// Return the count of currently active player sessions, or 0 when idle/stopped.
    #[must_use]
    pub fn active_players(&self) -> usize {
        if !self.running.load(Ordering::Acquire) {
            return 0;
        }
        self.app_state
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref().map(|s| s.active_players.load(Ordering::Acquire))
            })
            .unwrap_or(0)
    }

    /// Claim the one-shot startup session recovery. Returns `true` only for
    /// the first caller in this process.
    pub fn claim_session_recovery(&self) -> bool {
        !self.session_recovery_started.swap(true, Ordering::AcqRel)
    }

    /// Claim the one-shot `kill_process_at_start` cleanup. Returns `true` only
    /// for the first caller in this process.
    pub fn claim_kill_players_once(&self) -> bool {
        !self.kill_player_done.swap(true, Ordering::AcqRel)
    }

    /// Record that the application is performing an intentional programmatic
    /// exit (tray quit or update installer handoff).
    pub fn mark_app_exiting(&self) {
        self.app_exiting.store(true, Ordering::Release);
    }

    /// Return `true` once an intentional programmatic exit has started.
    #[must_use]
    pub fn is_app_exiting(&self) -> bool {
        self.app_exiting.load(Ordering::Acquire)
    }

    /// Atomically claim the one-shot close-to-tray notice dispatch for this
    /// process. Returns `false` if the app is exiting or a dispatch was already
    /// claimed (even if rapid close/reopen/close races ahead of disk persistence).
    pub fn try_claim_close_tray_notice(&self) -> bool {
        if self.is_app_exiting() {
            return false;
        }
        !self
            .close_tray_notice_dispatched
            .swap(true, Ordering::AcqRel)
    }

    /// Claim the single-flight update lock, returning a guard that releases it
    /// automatically on drop. Returns `None` if an update is already running.
    pub fn try_begin_update(&self) -> Option<UpdateInProgressGuard<'_>> {
        self.update_in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| UpdateInProgressGuard(&self.update_in_progress))
    }

    /// Return `true` while an in-app update is actively running.
    #[must_use]
    pub fn is_update_in_progress(&self) -> bool {
        self.update_in_progress.load(Ordering::Acquire)
    }

    /// Advance and return the monotonic window hide/show generation counter.
    pub fn bump_window_hide_epoch(&self) -> u64 {
        self.window_hide_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    /// Read the current window hide/show generation counter.
    #[must_use]
    pub fn current_window_hide_epoch(&self) -> u64 {
        self.window_hide_epoch.load(Ordering::Acquire)
    }

    /// Mark that the About modal should open once the freshly created frontend
    /// finishes mounting.
    pub fn set_pending_about(&self) {
        self.pending_about.store(true, Ordering::Release);
    }

    /// Atomically consume and clear the pending About modal flag.
    pub fn take_pending_about_flag(&self) -> bool {
        self.pending_about.swap(false, Ordering::AcqRel)
    }

    /// Coordinate an Overview navigation request with frontend readiness.
    ///
    /// Returns `true` when the main window exists and its frontend listener is
    /// already ready (caller should emit `"navigate-overview"`). Otherwise
    /// atomically records `OVERVIEW_NAV_PENDING` so the upcoming frontend mount
    /// consumes it via [`Self::mark_main_window_ready_and_take_pending_overview`]
    /// without any TOCTOU window.
    #[cfg(target_os = "windows")]
    pub fn request_overview_navigation(&self, window_exists: bool) -> bool {
        if !window_exists {
            self.overview_nav_state
                .store(OVERVIEW_NAV_PENDING, Ordering::Release);
            return false;
        }
        let mut cur = self.overview_nav_state.load(Ordering::Acquire);
        loop {
            if cur == OVERVIEW_NAV_READY {
                return true;
            }
            match self.overview_nav_state.compare_exchange_weak(
                cur,
                OVERVIEW_NAV_PENDING,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return false,
                Err(next) => cur = next,
            }
        }
    }

    /// Clear `OVERVIEW_NAV_READY` when the main window is being created or
    /// destroyed, while preserving any already-queued `OVERVIEW_NAV_PENDING`.
    pub fn mark_main_window_not_ready(&self) {
        let _ = self.overview_nav_state.compare_exchange(
            OVERVIEW_NAV_READY,
            OVERVIEW_NAV_NOT_READY,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Atomically mark the main frontend ready for live navigation events and
    /// return whether an Overview navigation request was queued before mount.
    pub fn mark_main_window_ready_and_take_pending_overview(&self) -> bool {
        self.overview_nav_state
            .swap(OVERVIEW_NAV_READY, Ordering::AcqRel)
            == OVERVIEW_NAV_PENDING
    }
}

/// One page of recent actionable sync records plus the unfiltered total.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RecentSyncsPage {
    pub total: usize,
    pub records: Vec<etlp_server::SyncRecord>,
    /// Number of records in the in-memory history at/after `day_cutoff`.
    pub today_total: usize,
}

/// Build a page of recent sync records (newest first) from the in-memory
/// buffer. `limit == 0` yields an empty page. `today_total` counts every
/// buffered record with `timestamp_ms >= day_cutoff`, independent of the
/// requested page window, so the home digest can show a truthful total even
/// when the first page only loads the newest records.
fn recent_syncs_page_from(
    history: &Mutex<VecDeque<etlp_server::SyncRecord>>,
    today_cache: &Mutex<TodayCountCache>,
    offset: usize,
    limit: usize,
    cutoff: u64,
) -> RecentSyncsPage {
    let Ok(buf) = history.lock() else {
        return RecentSyncsPage {
            total: 0,
            records: Vec::new(),
            today_total: 0,
        };
    };
    let total = buf.len();
    let today_total = match today_cache.lock() {
        Ok(mut cache) => cache.count_for(&buf, cutoff),
        Err(_) => buf.iter().filter(|rec| rec.timestamp_ms >= cutoff).count(),
    };
    let records = if limit == 0 {
        Vec::new()
    } else {
        buf.iter().skip(offset).take(limit).cloned().collect()
    };
    RecentSyncsPage {
        total,
        records,
        today_total,
    }
}

/// Return a page of recent actionable sync records (newest first) from
/// in-memory state without cloning unlimited history on every poll.
/// `cutoff` is the caller's local midnight in Unix milliseconds.
#[tauri::command]
pub fn get_recent_syncs_page(
    state: State<'_, GuiState>,
    offset: usize,
    limit: usize,
    cutoff: u64,
) -> RecentSyncsPage {
    recent_syncs_page_from(
        &state.sync_history,
        &state.sync_today_cache,
        offset,
        limit,
        cutoff,
    )
}

/// Clear all in-memory recent sync records and remove the persisted file.
///
/// The disk file is removed before the in-memory list is cleared: if deletion
/// fails, the caller gets an error and the still-visible history is not
/// silently wiped only to reappear after a restart.
fn clear_recent_syncs_at(
    state: &GuiState,
    path: Option<&Path>,
) -> Result<(), String> {
    let _disk_guard = state
        .sync_history_disk_lock
        .lock()
        .map_err(|e| format!("lock sync_history_disk_lock: {e}"))?;
    if let Some(path) = path {
        match remove_sync_history_file(path) {
            Ok(removed) => {
                debug!(removed, path = %path.display(), "recent syncs file cleared");
            }
            Err(e) => {
                warn!(
                    path = %path.display(),
                    "cannot remove persisted sync history: {e}"
                );
                return Err(e);
            }
        }
    } else {
        warn!("cannot resolve data dir; persisted sync history not removed");
    }
    let mut buf = state
        .sync_history
        .lock()
        .map_err(|e| format!("lock sync_history: {e}"))?;
    buf.clear();
    if let Ok(mut cache) = state.sync_today_cache.lock() {
        cache.on_clear();
    }
    Ok(())
}

#[tauri::command]
pub fn clear_recent_syncs(state: State<'_, GuiState>) -> Result<(), String> {
    let path = sync_history_path();
    clear_recent_syncs_at(&state, path.as_deref())
}

/// Strict whitelist DTO returned to WebView for timeline session availability.
/// Never carries tokens, authorization headers, or raw user IDs.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TimelineSessionAvailabilityDto {
    /// Map of `record_id -> has_unique_available_session`.
    pub by_record_id: std::collections::HashMap<u64, bool>,
    /// Total number of locally saved Emby / Jellyfin sessions.
    pub saved_session_count: usize,
}

fn compute_availability_from(
    store: &etlp_server::MediaSessionStore,
    history: &Mutex<VecDeque<etlp_server::SyncRecord>>,
    record_ids: &[u64],
) -> TimelineSessionAvailabilityDto {
    let wanted: std::collections::HashSet<u64> =
        record_ids.iter().copied().collect();
    let pairs: Vec<(u64, Option<etlp_server::PlaybackMeta>)> = history
        .lock()
        .map(|buf| {
            buf.iter()
                .filter(|r| wanted.contains(&r.id))
                .map(|r| (r.id, r.playback.clone()))
                .collect()
        })
        .unwrap_or_default();
    let refs: Vec<(u64, Option<&etlp_server::PlaybackMeta>)> = pairs
        .iter()
        .map(|(id, meta)| (*id, meta.as_ref()))
        .collect();
    let (by_record_id, saved_session_count) =
        store.evaluate_availability(&refs);
    TimelineSessionAvailabilityDto {
        by_record_id,
        saved_session_count,
    }
}

#[cfg(test)]
pub(crate) fn compute_timeline_session_availability(
    state: &GuiState,
    record_ids: &[u64],
) -> TimelineSessionAvailabilityDto {
    compute_availability_from(
        &state.session_store,
        &state.sync_history,
        record_ids,
    )
}

/// Compute per-record unique session availability and total saved session count
/// on the backend using the exact same matching logic as direct replay.
/// Works identically in cold-start OFFLINE, running, and paused states.
#[tauri::command]
pub async fn query_timeline_session_availability(
    state: State<'_, GuiState>,
    record_ids: Vec<u64>,
) -> Result<TimelineSessionAvailabilityDto, String> {
    let store = state.session_store.clone();
    let history = state.sync_history.clone();
    tauri::async_runtime::spawn_blocking(move || {
        compute_availability_from(&store, &history, &record_ids)
    })
    .await
    .map_err(|e| format!("session availability task failed: {e}"))
}

/// Clear all locally saved Emby / Jellyfin direct-replay sessions from both
/// memory and disk. Works even during cold-start or paused OFFLINE states.
#[tauri::command]
pub async fn clear_media_server_sessions(
    state: State<'_, GuiState>,
) -> Result<usize, String> {
    let store = state.session_store.clone();
    tauri::async_runtime::spawn_blocking(move || store.clear_all())
        .await
        .map_err(|e| format!("clear sessions task failed: {e}"))?
}

pub(crate) async fn trigger_timeline_direct_replay_in_state(
    state: &GuiState,
    record_id: u64,
) -> etlp_server::DirectReplayOutcome {
    let meta = state.sync_history.lock().ok().and_then(|buf| {
        buf.iter()
            .find(|r| r.id == record_id)
            .and_then(|r| r.playback.clone())
    });
    let Some(meta) = meta else {
        return etlp_server::DirectReplayOutcome::Failed {
            code: etlp_server::DirectReplayErrorCode::Unsupported,
            message: "timeline record has no playback metadata".to_owned(),
        };
    };

    let is_emby_like = meta.server.eq_ignore_ascii_case("emby")
        || meta.server.eq_ignore_ascii_case("jellyfin");
    let has_item_id = meta
        .item_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if !is_emby_like || !has_item_id {
        return etlp_server::DirectReplayOutcome::Failed {
            code: etlp_server::DirectReplayErrorCode::Unsupported,
            message: "record is not a direct-playable Emby/Jellyfin item"
                .to_owned(),
        };
    }

    // Check unique session availability BEFORE checking OFFLINE so records
    // without a unique session still cleanly fall back to opening `web_url`
    // even when the local service is stopped.
    let store = state.session_store.clone();
    let meta_check = meta.clone();
    let has_session = tauri::async_runtime::spawn_blocking(move || {
        store.resolve_unique_session(&meta_check).is_some()
    })
    .await
    .unwrap_or(false);
    if !has_session {
        return etlp_server::DirectReplayOutcome::FallbackOpenWeb {
            reason: etlp_server::DirectReplayFallbackReason::NoSession,
            web_url: meta.web_url,
            session_cleared: false,
        };
    }

    // CRITICAL: Check `GuiState::running` rather than `app_state.is_none()`,
    // because `stop_server_locked` preserves `Some(app_state)` while paused.
    if !state.running.load(Ordering::Acquire) {
        return etlp_server::DirectReplayOutcome::Failed {
            code: etlp_server::DirectReplayErrorCode::ServiceOffline,
            message: "local service is not running".to_owned(),
        };
    }

    let app_state = state
        .app_state
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().cloned());
    let Some(app_state) = app_state else {
        return etlp_server::DirectReplayOutcome::Failed {
            code: etlp_server::DirectReplayErrorCode::ServiceOffline,
            message: "local service is not running".to_owned(),
        };
    };

    etlp_server::trigger_timeline_direct_replay(
        app_state,
        meta,
        state.direct_replay_cancel.clone(),
    )
    .await
}

/// Trigger live direct playback for an Emby / Jellyfin timeline node.
#[tauri::command]
pub async fn trigger_timeline_direct_replay(
    state: State<'_, GuiState>,
    record_id: u64,
) -> Result<etlp_server::DirectReplayOutcome, String> {
    Ok(trigger_timeline_direct_replay_in_state(&state, record_id).await)
}

/// Push a playback failure into the bounded session-scoped Overview list.
/// Returns the DTO that should be emitted to the frontend.
pub(crate) fn push_playback_error(
    state: &GuiState,
    failure: etlp_server::PlaybackFailure,
) -> PlaybackErrorDto {
    let id = state.playback_error_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let dto = PlaybackErrorDto {
        id,
        item_title: failure.item_title,
        episode: failure.episode,
        code: failure.code,
        reason: failure.reason,
        timestamp_ms: failure.timestamp_ms,
        dedupe_key: failure.dedupe_key.clone(),
    };
    let mut errors = state
        .playback_errors
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(pos) = errors
        .iter()
        .position(|record| record.dedupe_key == failure.dedupe_key)
    {
        errors.remove(pos);
    }
    errors.push_front(PlaybackErrorRecord {
        dto: dto.clone(),
        dedupe_key: failure.dedupe_key,
    });
    errors.truncate(50);
    dto
}

#[tauri::command]
pub fn get_recent_playback_errors(
    state: State<'_, GuiState>,
) -> Vec<PlaybackErrorDto> {
    state
        .playback_errors
        .lock()
        .map(|errors| errors.iter().map(|record| record.dto.clone()).collect())
        .unwrap_or_default()
}

#[tauri::command]
pub fn clear_recent_playback_errors(state: State<'_, GuiState>) {
    if let Ok(mut errors) = state.playback_errors.lock() {
        errors.clear();
    }
}

/// Consume whether the tray "About" action was triggered before the frontend
/// finished mounting.
#[tauri::command]
pub fn take_pending_about(state: State<'_, GuiState>) -> bool {
    state.take_pending_about_flag()
}

/// Mark the main frontend as ready for live navigation events and return
/// whether a desktop notification click requested opening Overview before mount.
#[tauri::command]
pub fn take_pending_overview(state: State<'_, GuiState>) -> bool {
    state.mark_main_window_ready_and_take_pending_overview()
}

// ── Config DTO ─────────────────────────────────────────────────────────────────

/// Flat, serialisable representation of all user-visible config fields.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConfigDto {
    // [server]
    pub listen_port: u32,
    // [emby]
    pub player: String,
    pub fullscreen: bool,
    pub disable_audio: bool,
    // [dev] – player
    pub player_path: String,
    // [dev] – version/subtitle
    pub version_prefer: Vec<String>,
    pub subtitle_priority: Vec<String>,
    pub sub_extract_priority: Vec<String>,
    // [dev] – behaviour
    pub pretty_title: bool,
    pub kill_process_at_start: bool,
    pub version_prefer_for_playlist: bool,
    // [dev] – network
    pub proxy_http: String,
    pub proxy_https: String,
    pub proxy_enabled: bool,
    pub redirect_check_host: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub http_server_token: String,
    pub skip_certificate_verify: bool,
    // [dev] – misc
    pub log_level: String,
    pub log_max_size_mb: u64,
    pub log_max_files: usize,
    pub user_agent: String,
    pub mix_log: bool,
    pub disable_progress_report: bool,
    pub completion_percent: u32,
    pub resume_rewind_sec: u32,
    pub chapters_priority: String,
    // [playlist]
    pub item_limit: u32,
    pub version_filter: String,
    pub playlist_version_selection: String,
    // [gui]
    pub speed_limit_mb: u64,
    pub download_dir: String,
    pub silent_start: bool,
    pub check_update: bool,
    pub update_channel: String,
    pub sync_notify_mode: String,
    pub onboarding_completed: bool,
    pub persist_recent_syncs: bool,
    pub recent_sync_limit: usize,
    pub timeline_node_action: String,
    pub timeline_episode_target: String,
    // [trakt]
    pub trakt_client_id: String,
    pub trakt_client_secret: String,
    pub trakt_user_name: String,
    pub trakt_enabled: bool,
    pub trakt_enable_host: String,
    pub trakt_allow_duplicate: bool,
    pub trakt_duplicate_throttle_secs: u64,
    /// Whether a Trakt token file is already cached on disk. Pure `is_file()`
    /// check: lets the UI show Trakt readiness without a network refresh.
    pub trakt_token_present: bool,
    /// Local tri-state (plus not-connected): `not_connected`, `connected`,
    /// `refresh_pending`, or `reauth_required`.
    pub trakt_status: String,
    // [bangumi]
    pub bangumi_access_token: String,
    pub bangumi_enabled: bool,
    pub bangumi_enable_host: String,
    pub bangumi_username: String,
    pub bangumi_private: bool,
    pub bangumi_genres: String,
    pub bangumi_subject_map: Vec<String>,
    pub bangumi_mark_watching: bool,
    pub bangumi_auto_mark_subject_watched: bool,
    pub bangumi_history_follow_media_server: bool,
    pub bangumi_allow_duplicate: bool,
    pub bangumi_duplicate_throttle_secs: u64,
    pub bangumi_date_preference: String,
    // [tmdb]
    pub tmdb_api_key: String,
    // runtime (not from config file)
    pub config_path: String,
}

impl From<&Config> for ConfigDto {
    fn from(c: &Config) -> Self {
        Self {
            listen_port: c.server.listen_port,
            player: c.emby.player.clone(),
            fullscreen: c.emby.fullscreen,
            disable_audio: c.emby.disable_audio,
            player_path: c.dev.player_path.clone().unwrap_or_default(),
            version_prefer: c.dev.version_prefer.clone(),
            subtitle_priority: c.dev.subtitle_priority.clone(),
            sub_extract_priority: c.dev.sub_extract_priority.clone(),
            pretty_title: c.dev.pretty_title,
            kill_process_at_start: c.dev.kill_process_at_start,
            version_prefer_for_playlist: c.dev.version_prefer_for_playlist,
            proxy_http: c.dev.proxy_http.clone().unwrap_or_default(),
            proxy_https: c.dev.proxy_https.clone().unwrap_or_default(),
            proxy_enabled: c.dev.proxy_enabled,
            redirect_check_host: c.dev.redirect_check_host.clone(),
            allowed_hosts: c.dev.allowed_hosts.clone(),
            http_server_token: c
                .dev
                .http_server_token
                .clone()
                .unwrap_or_default(),
            skip_certificate_verify: c.dev.skip_certificate_verify,
            log_level: c.dev.log_level.clone(),
            log_max_size_mb: c.dev.log_max_size_mb,
            log_max_files: c.dev.log_max_files,
            user_agent: c.dev.user_agent.clone().unwrap_or_default(),
            mix_log: c.dev.mix_log,
            disable_progress_report: c.dev.disable_progress_report,
            completion_percent: c.dev.completion_percent,
            resume_rewind_sec: c.dev.resume_rewind_sec,
            chapters_priority: match c.dev.chapters_priority {
                etlp_config::ChaptersPriority::Fallback => {
                    "fallback".to_string()
                }
                etlp_config::ChaptersPriority::Override => {
                    "override".to_string()
                }
                etlp_config::ChaptersPriority::Off => "off".to_string(),
            },
            item_limit: c.playlist.item_limit,
            version_filter: c.playlist.version_filter.clone(),
            playlist_version_selection: c
                .playlist
                .version_selection
                .as_str()
                .to_string(),
            speed_limit_mb: c.gui.speed_limit_mb,
            download_dir: c
                .gui
                .download_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            silent_start: c.gui.silent_start,
            check_update: c.gui.check_update,
            update_channel: match effective_update_channel(
                c.gui.update_channel,
                BUILD_CHANNEL,
            ) {
                etlp_config::UpdateChannel::Stable => "stable".to_string(),
                etlp_config::UpdateChannel::Nightly => "nightly".to_string(),
            },
            sync_notify_mode: c.gui.sync_notify_mode.as_str().to_string(),
            onboarding_completed: c.gui.onboarding_completed,
            persist_recent_syncs: c.gui.persist_recent_syncs,
            recent_sync_limit: c.gui.recent_sync_limit,
            timeline_node_action: c
                .gui
                .timeline_node_action
                .as_str()
                .to_string(),
            timeline_episode_target: c
                .gui
                .timeline_episode_target
                .as_str()
                .to_string(),
            trakt_client_id: c.trakt.client_id.clone(),
            trakt_client_secret: c.trakt.client_secret.clone(),
            trakt_user_name: c.trakt.user_name.clone(),
            trakt_enabled: c.trakt.enabled,
            trakt_enable_host: c.trakt.enable_host.clone(),
            trakt_allow_duplicate: c.trakt.allow_duplicate,
            trakt_duplicate_throttle_secs: c.trakt.duplicate_throttle_secs,
            trakt_token_present: trakt_token_file_present(),
            trakt_status: trakt_status_for_config(c),
            bangumi_access_token: c.bangumi.access_token.clone(),
            bangumi_enabled: c.bangumi.enabled,
            bangumi_enable_host: c.bangumi.enable_host.clone(),
            bangumi_username: c.bangumi.username.clone(),
            bangumi_private: c.bangumi.private,
            bangumi_genres: c.bangumi.genres.clone(),
            bangumi_subject_map: c.bangumi.subject_map.clone(),
            bangumi_mark_watching: c.bangumi.mark_watching,
            bangumi_auto_mark_subject_watched: c
                .bangumi
                .auto_mark_subject_watched,
            bangumi_history_follow_media_server: c
                .bangumi
                .history_follow_media_server,
            bangumi_allow_duplicate: c.bangumi.allow_duplicate,
            bangumi_duplicate_throttle_secs: c.bangumi.duplicate_throttle_secs,
            bangumi_date_preference: match c.bangumi.date_preference {
                etlp_config::DatePreference::Emby => "emby".to_string(),
                etlp_config::DatePreference::Tmdb => "tmdb".to_string(),
            },
            tmdb_api_key: c.tmdb.api_key.clone().unwrap_or_default(),
            config_path: c.path().to_string_lossy().into_owned(),
        }
    }
}

// ── Server lifecycle ───────────────────────────────────────────────────────────

#[tauri::command]
pub async fn start_server(
    app: tauri::AppHandle,
    state: State<'_, GuiState>,
) -> Result<u16, String> {
    let _guard = state.lifecycle_lock.lock().await;
    let port = start_server_locked(&state).await?;
    crate::write_server_state(&app, true);
    Ok(port)
}

struct ServerClients {
    http: HttpClient,
    download: reqwest::Client,
}

/// Build the upstream HTTP client and media download client from `config`,
/// honouring the saved proxy settings and certificate-verification flag.
fn build_server_clients(config: &Config) -> Result<ServerClients, String> {
    let cert_verify = !config.dev.skip_certificate_verify;
    let http = HttpClientBuilder::new()
        .proxy_http(config.dev.proxy_http.clone())
        .proxy_https(config.dev.proxy_https.clone())
        .proxy_enabled(config.dev.proxy_enabled)
        .cert_verify(cert_verify)
        .user_agent(config.dev.user_agent.clone())
        .build()
        .map_err(|e| format!("build http client: {e}"))?;
    let download = etlp_net::build_media_download_client(
        config.dev.proxy_http.clone(),
        config.dev.proxy_https.clone(),
        config.dev.proxy_enabled,
        cert_verify,
    )
    .map_err(|e| format!("build dl client: {e}"))?;
    Ok(ServerClients { http, download })
}

/// Push the logging-related fields from `config` to the live log handle.
fn apply_live_log_settings(
    state: &GuiState,
    config: &Config,
) -> Result<(), String> {
    let guard = state
        .log_handle
        .lock()
        .map_err(|e| format!("lock log_handle: {e}"))?;
    if let Some(handle) = guard.as_ref() {
        handle.set_level(&config.dev.log_level);
        handle.set_rotation(etlp_logging::LogRotation::from_mb(
            config.dev.log_max_size_mb,
            config.dev.log_max_files,
        ));
        handle.set_mix_log(config.dev.mix_log);
        handle.set_mask_users(&[
            &config.bangumi.username,
            &config.trakt.user_name,
            config.dev.http_server_token.as_deref().unwrap_or("").trim(),
        ]);
    }
    Ok(())
}

/// Construct a fresh `AppState` and download manager for the first server
/// start in this process.
fn build_new_app_state(
    config: Config,
    clients: ServerClients,
    data_dir: &std::path::Path,
    state: &GuiState,
) -> SharedState {
    let speed_limit: u64 =
        config.gui.speed_limit_mb.saturating_mul(1024 * 1024);
    let cache_path = config
        .gui
        .server_cache_path
        .clone()
        .unwrap_or_else(|| data_dir.join("cache"));
    let dl_manager = DownloadManager::new(
        cache_path,
        speed_limit,
        DEFAULT_MAX_CONCURRENT,
        DEFAULT_MAX_PER_DOMAIN,
        clients.download,
    );
    dl_manager.start_update_db_loop(30);
    let app_state = Arc::new(AppState::new_with_session_store(
        config,
        dl_manager,
        clients.http,
        data_dir.to_path_buf(),
        state.session_store.clone(),
    ));
    if let Ok(tx_guard) = state.sync_notify_tx.lock() {
        app_state.set_sync_notify_sender(tx_guard.clone());
    }
    if let Ok(tx_guard) = state.playback_notify_tx.lock() {
        app_state.set_playback_notify_sender(tx_guard.clone());
    }
    app_state
}

/// Apply a reloaded config and freshly built clients to a live `AppState`,
/// keeping player session tracking and caches intact.
async fn apply_config_to_app_state(
    app_state: &SharedState,
    new_config: Config,
    clients: ServerClients,
) -> Result<(), String> {
    let new_speed_limit =
        new_config.gui.speed_limit_mb.saturating_mul(1024 * 1024);
    let new_cache_path = new_config
        .gui
        .server_cache_path
        .clone()
        .unwrap_or_else(|| app_state.working_dir.join("cache"));
    let (bangumi_or_tmdb_changed, old_bgm_cache) = {
        let mut cfg = app_state
            .config
            .write()
            .map_err(|e| format!("lock config: {e}"))?;
        let changed =
            cfg.bangumi != new_config.bangumi || cfg.tmdb != new_config.tmdb;
        let auth_changed = cfg.bangumi.username != new_config.bangumi.username
            || cfg.bangumi.access_token != new_config.bangumi.access_token;
        *cfg = new_config;
        let old_cache = if auth_changed {
            Some(app_state.replace_bgm_read_cache())
        } else {
            None
        };
        (changed, old_cache)
    };
    // Clear cached Bangumi Unmatched entries only when Bangumi/TMDB config
    // changed so unrelated reloads keep the negative cache intact.
    if bangumi_or_tmdb_changed {
        app_state.clear_bangumi_unmatched();
    }
    if let Some(old) = old_bgm_cache {
        old.invalidate_all();
    }
    {
        let mut http = app_state
            .http_client
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *http = clients.http;
    }
    let mut dl_mgr = app_state.dl_manager.lock().await;
    dl_mgr.set_client(clients.download);
    dl_mgr.set_speed_limit(new_speed_limit);
    dl_mgr.set_cache_path(new_cache_path);
    Ok(())
}

/// Publish `app_state` as the live server state and serve `router` on the
/// already-bound `listener`.
fn install_and_spawn_server(
    state: &GuiState,
    app_state: SharedState,
    port: u16,
    listener: tokio::net::TcpListener,
) -> Result<(), String> {
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let router = build_router(Arc::clone(&app_state));

    {
        let mut st = state
            .app_state
            .lock()
            .map_err(|e| format!("lock app_state: {e}"))?;
        *st = Some(app_state);

        let mut tx = state
            .shutdown_tx
            .lock()
            .map_err(|e| format!("lock shutdown_tx: {e}"))?;
        *tx = Some(shutdown_tx);
    }

    state.port.store(port, Ordering::Release);
    if let Ok(mut started) = state.started_at.lock() {
        *started = Some(std::time::Instant::now());
    }
    state.running.store(true, Ordering::Release);

    // NormalizePathLayer strips trailing slashes before routing, so
    // /embyToLocalPlayer/ and /embyToLocalPlayer both resolve correctly.
    let app = NormalizePathLayer::trim_trailing_slash().layer(router);

    tauri::async_runtime::spawn(async move {
        let serve = axum::serve(listener, tower::make::Shared::new(app))
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
        if let Err(e) = serve.await {
            warn!("axum server exited: {e}");
        }
    });
    Ok(())
}

async fn start_server_locked(state: &GuiState) -> Result<u16, String> {
    if state.running.load(Ordering::Acquire) {
        return Ok(state.port.load(Ordering::Acquire));
    }

    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    std::fs::create_dir_all(&cfg_dir).map_err(err_create_config_dir)?;

    let data_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    std::fs::create_dir_all(&data_dir).map_err(err_create_data_dir)?;
    // Relocate any legacy flat-layout files and ensure the log/ dir exists.
    platform::migrate_layout(&data_dir);
    std::fs::create_dir_all(platform::log_dir_in(&data_dir)).ok();

    // External config edits can change the effective Trakt Client ID while the
    // app was idle, and materializing a missing config must cancel any active
    // device-auth poll. Cleanup/marker failure is non-fatal so a locked token
    // file cannot block server startup; the token is preserved on failure.
    let config = match load_or_create_config_with_state(state, &cfg_dir).await {
        Ok((config, cleanup)) => {
            if let Some(e) = cleanup {
                warn!("trakt credential reconciliation failed at startup: {e}");
            }
            config
        }
        Err(e) if etlp_config::existing_config_path(&cfg_dir).is_none() => {
            warn!(
                "cannot persist default config ({e}); running with in-memory defaults"
            );
            let defaults = Config::with_defaults(cfg_dir.join("config.toml"));
            let next = effective_trakt_client_id(&defaults);
            let _ = sync_trakt_effective_client_id(state, &next);
            defaults
        }
        Err(e) => return Err(e),
    };

    // Apply the configured log level now that we have a running config.
    apply_live_log_settings(state, &config)?;

    // One-shot desktop equivalent of the CLI's `kill_process_at_start`: run at
    // most once per app process, never on every server restart/reload.
    if config.dev.kill_process_at_start && state.claim_kill_players_once() {
        let _ = tauri::async_runtime::spawn_blocking(
            etlp_server::platform::kill::kill_player_processes,
        )
        .await;
    }

    let clients = build_server_clients(&config)?;
    let port = config_listen_port(&config)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("bind {addr}: {e}"))?;

    let existing_state = state
        .app_state
        .lock()
        .map_err(|e| format!("lock app_state: {e}"))?
        .clone();
    let (app_state, is_fresh) = match existing_state {
        Some(app_state) => {
            // Reuse the existing AppState across stop/start and reload cycles:
            // running player sessions stay tracked by exactly one state and no
            // stale session list is re-loaded from disk.
            apply_config_to_app_state(&app_state, config, clients).await?;
            (app_state, false)
        }
        None => {
            let app_state =
                build_new_app_state(config, clients, &data_dir, state);
            (app_state, true)
        }
    };

    install_and_spawn_server(state, Arc::clone(&app_state), port, listener)?;

    // Reconnect orphaned mpv sessions from a previous process at most once per
    // app process; this is the GUI's only recovery trigger.
    if is_fresh && state.claim_session_recovery() {
        let recovery_state = Arc::clone(&app_state);
        tauri::async_runtime::spawn(async move {
            etlp_server::routes::play::recover_active_sessions(recovery_state)
                .await;
        });
    }

    Ok(port)
}

#[tauri::command]
pub async fn stop_server(
    app: tauri::AppHandle,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let _guard = state.lifecycle_lock.lock().await;
    stop_server_locked(&state).await?;
    crate::write_server_state(&app, false);
    Ok(())
}

async fn stop_server_locked(state: &GuiState) -> Result<(), String> {
    if !state.running.load(Ordering::Acquire) {
        return Ok(());
    }

    let tx = {
        let mut guard = state
            .shutdown_tx
            .lock()
            .map_err(|e| format!("lock shutdown_tx: {e}"))?;
        guard.take()
    };
    if let Some(tx) = tx {
        let _ = tx.send(());
    }

    // Keep `app_state` alive so the next start reuses the same tracking state
    // (including active player sessions) instead of loading a stale copy from
    // disk and re-tracking/re-syncing the same sessions.
    state.running.store(false, Ordering::Release);
    if let Ok(mut started) = state.started_at.lock() {
        *started = None;
    }
    Ok(())
}

#[tauri::command]
pub fn get_server_status(state: State<'_, GuiState>) -> serde_json::Value {
    let running = state.running.load(Ordering::Acquire);
    // Authoritative uptime: elapsed since the service started, or null while
    // stopped. Computed from a monotonic clock so it is correct across window
    // reloads and immune to wall-clock adjustments.
    let uptime_secs = running
        .then(|| {
            state
                .started_at
                .lock()
                .ok()
                .and_then(|g| g.map(|t| t.elapsed().as_secs()))
        })
        .flatten();
    let active_players = state.active_players();
    serde_json::json!({
        "running":        running,
        "port":           state.port.load(Ordering::Acquire),
        "uptime_secs":    uptime_secs,
        "active_players": active_players,
    })
}

// ── Config ─────────────────────────────────────────────────────────────────────

/// Return all user-visible config fields, loading from disk.
///
/// If no config file exists, writes a default one first (with the
/// unknown-baseline sentinel) and reconciles Trakt credentials so the UI always
/// has something to show and subsequent `update_config_field` calls have a file
/// to patch into.
#[tauri::command]
pub async fn get_config(
    state: State<'_, GuiState>,
) -> Result<ConfigDto, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    std::fs::create_dir_all(&cfg_dir).map_err(err_create_config_dir)?;

    let config = load_config_for_read(&state, &cfg_dir).await?;
    Ok(ConfigDto::from(&config))
}

/// Re-read the log-rotation settings from disk and push them to the live
/// writer so a size/count change takes effect without a restart.
///
/// Both fields are read together because [`LogHandle::set_rotation`] needs the
/// full policy, while a field patch only carries the one key that changed.
fn apply_log_rotation(state: &GuiState, config: &Config) {
    let rotation = etlp_logging::LogRotation::from_mb(
        config.dev.log_max_size_mb,
        config.dev.log_max_files,
    );
    if let Ok(guard) = state.log_handle.lock()
        && let Some(handle) = guard.as_ref()
    {
        handle.set_rotation(rotation);
        info!(
            max_size_mb = config.dev.log_max_size_mb,
            max_files = config.dev.log_max_files,
            "log rotation applied live"
        );
    }
}

fn is_listen_port_field(section: &str, key: &str) -> bool {
    section == "server" && key == "listen_port"
}

/// Fields whose runtime objects (`HttpClient`, `DownloadManager`) are built
/// from config and therefore require [`reload_config`] to take effect live.
fn needs_server_reload(section: &str, key: &str) -> bool {
    matches!(
        (section, key),
        (
            "dev",
            "proxy_http"
                | "proxy_https"
                | "proxy_enabled"
                | "skip_certificate_verify"
                | "user_agent"
        ) | ("gui", "speed_limit_mb" | "server_cache_path")
    )
}

/// Config fields that affect live log masking (either toggling masking itself
/// or updating one of the secret/username strings registered with `Masker`).
fn should_refresh_log_masker(section: &str, key: &str) -> bool {
    matches!(
        (section, key),
        ("dev", "mix_log" | "http_server_token")
            | ("bangumi", "username")
            | ("trakt", "user_name")
    )
}

fn config_listen_port(config: &Config) -> Result<u16, String> {
    u16::try_from(config.server.listen_port)
        .map_err(|e| format!("invalid listen port: {e}"))
}

#[cfg(test)]
fn configured_listen_port(cfg_dir: &std::path::Path) -> Result<u16, String> {
    let config = load_or_default_config(cfg_dir)?;
    config_listen_port(&config)
}

fn listen_port_changed(previous: u16, next: u16) -> bool {
    previous != next
}

/// Normalise a `server.listen_port` patch value the same way `Config` loading
/// does: `Null` removes the key (default port), integers clamp to the valid
/// range, and any other JSON type or out-of-range integer is rejected.
fn requested_listen_port(value: &serde_json::Value) -> Result<u16, String> {
    let raw = match value {
        serde_json::Value::Null => etlp_config::DEFAULT_LISTEN_PORT,
        serde_json::Value::Number(n) => {
            let i = n
                .as_i64()
                .ok_or_else(|| format!("invalid listen port: {n}"))?;
            u32::try_from(i).map_err(|_| format!("invalid listen port: {i}"))?
        }
        other => return Err(format!("invalid listen port: {other}")),
    };
    let clamped =
        raw.clamp(etlp_config::LISTEN_PORT_MIN, etlp_config::LISTEN_PORT_MAX);
    u16::try_from(clamped).map_err(|e| format!("invalid listen port: {e}"))
}

/// Switch a running server to `next_port`: bind the new port while the old
/// server is still serving, stop the old server only after the bind succeeds,
/// swap to the pre-bound listener, and finally persist the config patch. On a
/// persist failure the previous port is restored from the untouched file.
///
/// Caller holds both `config_lock` and `lifecycle_lock`.
async fn apply_running_port_change_locked(
    state: &GuiState,
    path: &Path,
    _value: &serde_json::Value,
    previous_port: u16,
    next_port: u16,
    old_config: Config,
) -> Result<(), String> {
    let mut new_config = old_config.clone();
    new_config.server.listen_port = u32::from(next_port);

    let clients = build_server_clients(&new_config)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], next_port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("bind {addr}: {e}"))?;

    let app_state = state
        .app_state
        .lock()
        .map_err(|e| format!("lock app_state: {e}"))?
        .clone()
        .ok_or_else(|| "server state unavailable".to_owned())?;

    stop_server_locked(state).await?;
    if let Err(e) =
        apply_config_to_app_state(&app_state, new_config, clients).await
    {
        if let Err(rb) = rollback_running_port_change(
            state,
            &app_state,
            old_config.clone(),
            previous_port,
        )
        .await
        {
            warn!(error = %rb, "listen port rollback failed");
        }
        return Err(e);
    }
    if let Err(e) = install_and_spawn_server(
        state,
        Arc::clone(&app_state),
        next_port,
        listener,
    ) {
        if let Err(rb) = rollback_running_port_change(
            state,
            &app_state,
            old_config.clone(),
            previous_port,
        )
        .await
        {
            warn!(error = %rb, "listen port rollback failed");
        }
        return Err(e);
    }

    let patch_path = path.to_path_buf();
    let patch_value = serde_json::json!(next_port);
    let persist_result = match tokio::task::spawn_blocking(move || {
        patch_fields_prevalidated(
            &patch_path,
            &[("server", "listen_port", &patch_value)],
        )
    })
    .await
    {
        Ok(result) => result,
        Err(e) => Err(format!("config patch task failed: {e}")),
    };
    if let Err(e) = persist_result {
        error!(
            path = %path.display(),
            previous_port,
            next_port,
            "listen port persist failed after switch; rolling back: {e}"
        );
        if let Err(rb) = rollback_running_port_change(
            state,
            &app_state,
            old_config,
            previous_port,
        )
        .await
        {
            warn!(error = %rb, "listen port rollback failed");
        }
        return Err(e);
    }

    Ok(())
}

/// Best-effort restore of the previous port after a post-switch persist error.
async fn rollback_running_port_change(
    state: &GuiState,
    app_state: &SharedState,
    old_config: Config,
    previous_port: u16,
) -> Result<(), String> {
    let clients = build_server_clients(&old_config)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], previous_port));
    // Bind the old port while the current server still serves on the new
    // port. If the old port was stolen, the current server stays online
    // instead of leaving the app with no listener.
    let listener = bind_listener_with_retry(addr).await?;
    stop_server_locked(state).await?;
    apply_config_to_app_state(app_state, old_config, clients).await?;
    install_and_spawn_server(
        state,
        Arc::clone(app_state),
        previous_port,
        listener,
    )
}

/// Bind a loopback listener after stopping a server. The old axum task may
/// take a short moment to drop its listener; retry briefly before failing the
/// rollback.
async fn bind_listener_with_retry(
    addr: SocketAddr,
) -> Result<tokio::net::TcpListener, String> {
    let mut last = None;
    for attempt in 0..20 {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => return Ok(listener),
            Err(e) => {
                last = Some(e);
                if attempt < 19 {
                    tokio::time::sleep(std::time::Duration::from_millis(50))
                        .await;
                }
            }
        }
    }
    Err(match last {
        Some(e) => format!("bind {addr}: {e}"),
        None => format!("bind {addr}: unknown error"),
    })
}

/// Atomically persist the unified proxy address to both `dev.proxy_http` and
/// `dev.proxy_https` in a single config write, then reload/reconcile.
///
/// Passing `None` or an empty/whitespace string clears both keys. If the config
/// file does not exist yet, the full default template is materialized first.
/// Any post-write reload or parse failure rolls back the config file verbatim
/// from the pre-write byte snapshot.
#[tauri::command]
pub async fn update_proxy_url(
    state: State<'_, GuiState>,
    proxy_url: Option<String>,
) -> Result<(), String> {
    let _cfg_guard = state.config_lock.lock().await;
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let data_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    let state_ref = state.inner();
    let reload_dir = cfg_dir.clone();
    update_proxy_url_in_dir(state_ref, &cfg_dir, &data_dir, proxy_url, || async move {
        reload_config_in_dir_locked(state_ref, &reload_dir).await
    })
    .await
}

async fn update_proxy_url_in_dir<FReload, Fut>(
    state: &GuiState,
    cfg_dir: &Path,
    data_dir: &Path,
    proxy_url: Option<String>,
    reload_fn: FReload,
) -> Result<(), String>
where
    FReload: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let path = etlp_config::existing_config_path(cfg_dir)
        .unwrap_or_else(|| cfg_dir.join("config.toml"));
    let config_existed = path.exists();
    if !config_existed {
        let (_config, cleanup) =
            load_or_create_config_with_state_at(state, cfg_dir, data_dir)
                .await?;
        if let Some(e) = cleanup {
            return Err(e);
        }
    }

    // Refuse to patch an unparseable config file.
    load_or_default_config(cfg_dir)?;

    let pre_write_snapshot = std::fs::read(&path)
        .map_err(|e| format!("read config snapshot {}: {e}", path.display()))?;

    let normalized = proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let val = match normalized {
        Some(url) => serde_json::Value::String(url.to_owned()),
        None => serde_json::Value::Null,
    };

    patch_fields(
        &path,
        &[("dev", "proxy_http", &val), ("dev", "proxy_https", &val)],
    )?;

    let new_config = match load_or_default_config(cfg_dir) {
        Ok(cfg) => cfg,
        Err(e) => {
            warn!(
                path = %path.display(),
                "config parse failed after unified proxy patch; rolling back: {e}"
            );
            if let Err(rb_err) = restore_raw_bytes(&path, &pre_write_snapshot) {
                error!(
                    path = %path.display(),
                    error = %rb_err,
                    "unified proxy rollback failed"
                );
            }
            return Err(format!("load config after proxy patch: {e}"));
        }
    };

    if let Err(e) = reload_fn().await {
        warn!(
            path = %path.display(),
            "config reload failed after unified proxy patch; rolling back: {e}"
        );
        if let Err(rb_err) = restore_raw_bytes(&path, &pre_write_snapshot) {
            error!(
                path = %path.display(),
                error = %rb_err,
                "unified proxy rollback failed"
            );
        }
        return Err(e);
    }

    let mut cleanup_errors: Vec<String> = Vec::new();
    match trakt_post_save_action(
        None,
        &new_config.trakt.client_id,
        config_existed,
    ) {
        TraktPostSaveAction::ExplicitChange => {}
        TraktPostSaveAction::Reconcile => {
            let token_path =
                data_dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
            if let Err(e) = reconcile_trakt_token_at_with_baseline(
                state,
                &new_config,
                &token_path,
                Some(cfg_dir),
            )
            .await
            {
                warn!("trakt credential reconciliation failed: {e}");
                cleanup_errors.push(e);
            }
        }
        TraktPostSaveAction::RecordUnknownBaseline => {
            let next = effective_trakt_client_id(&new_config);
            if let Err(e) = record_trakt_unknown_baseline(cfg_dir, &next) {
                warn!("{e}");
                cleanup_errors.push(e);
            }
            let _ = sync_trakt_effective_client_id(state, &next);
            debug!("config was missing; preserving cached Trakt token");
        }
    }

    if cleanup_errors.is_empty() {
        Ok(())
    } else {
        Err(cleanup_errors.join("; "))
    }
}

/// Load the config on the blocking pool so file IO and TOML parsing never stall
/// the async runtime.
async fn load_config_blocking(cfg_dir: &Path) -> Result<Config, String> {
    let dir = cfg_dir.to_path_buf();
    match tokio::task::spawn_blocking(move || load_or_default_config(&dir))
        .await
    {
        Ok(result) => result,
        Err(e) => Err(format!("config load task failed: {e}")),
    }
}

/// Expand a single config field update into the atomic list of `(section, key, value)`
/// patches to write in one `config.toml` transaction.
///
/// Switching `[playlist].version_selection` validates the tri-state enum and
/// synchronously writes `[dev].version_prefer_for_playlist` in the same atomic
/// patch so rolling back to an older build preserves the closest matching mode
/// without partial-write races.
fn expand_config_patches(
    section: &str,
    key: &str,
    value: &serde_json::Value,
) -> Result<Vec<(String, String, serde_json::Value)>, String> {
    if section == "playlist" && key == "version_selection" {
        let raw = value.as_str().ok_or_else(|| {
            "playlist.version_selection must be a string".to_owned()
        })?;
        let legacy_bool = match raw {
            "follow_only" => false,
            "follow_with_prefer" | "prefer_only" => true,
            other => {
                return Err(format!(
                    "invalid playlist.version_selection: {other}"
                ));
            }
        };
        return Ok(vec![
            (section.to_owned(), key.to_owned(), value.clone()),
            (
                "dev".to_owned(),
                "version_prefer_for_playlist".to_owned(),
                serde_json::Value::Bool(legacy_bool),
            ),
        ]);
    }
    if section == "gui" && key == "timeline_node_action" {
        let raw = value.as_str().ok_or_else(|| {
            "gui.timeline_node_action must be a string".to_owned()
        })?;
        if !matches!(raw, "open_web" | "direct_play") {
            return Err(format!("invalid gui.timeline_node_action: {raw}"));
        }
    }
    if section == "gui" && key == "timeline_episode_target" {
        let raw = value.as_str().ok_or_else(|| {
            "gui.timeline_episode_target must be a string".to_owned()
        })?;
        if !matches!(raw, "exact_recorded" | "next_unwatched") {
            return Err(format!("invalid gui.timeline_episode_target: {raw}"));
        }
    }
    Ok(vec![(section.to_owned(), key.to_owned(), value.clone())])
}

/// Patch exactly one field in the config file without rewriting the rest.
///
/// `section` is the TOML table name (e.g. `"emby"`, `"dev"`, `"playlist"`).
/// `key` is the key within that table.
/// `value` is a JSON value that is converted to the appropriate TOML type.
#[tauri::command]
pub async fn update_config_field(
    state: State<'_, GuiState>,
    section: String,
    key: String,
    value: serde_json::Value,
) -> Result<(), String> {
    let _cfg_guard = state.config_lock.lock().await;
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    // The app reads and writes the same single `config.toml`, so the path we
    // patch always matches the one that was loaded.
    let path = etlp_config::existing_config_path(&cfg_dir)
        .unwrap_or_else(|| cfg_dir.join("config.toml"));

    let config_existed = path.exists();
    // One pre-patch load covers both validation and the previous-value reads
    // (`listen_port`, `trakt.client_id`) instead of re-reading the file for
    // each. If the file does not exist yet, write the default template so
    // toml_edit has a valid document to patch into. Going through the
    // state-aware helper records the unknown-baseline sentinel before
    // publishing, cancels any active device-auth poll for the new effective
    // Client ID, and reconciles cached credentials even if a later validation
    // returns early.
    let pre_config = if !config_existed {
        let (config, cleanup) =
            load_or_create_config_with_state(&state, &cfg_dir).await?;
        if let Some(e) = cleanup {
            return Err(e);
        }
        config
    } else {
        // Refuse to patch a config file that cannot be parsed: a typo
        // elsewhere in the file must be reported to the user rather than
        // silently rewritten.
        load_config_blocking(&cfg_dir).await?
    };

    let is_port_field = is_listen_port_field(&section, &key);
    let next_listen_port = if is_port_field {
        Some(requested_listen_port(&value)?)
    } else {
        None
    };

    let previous_listen_port = if is_port_field {
        Some(config_listen_port(&pre_config)?)
    } else {
        None
    };

    // A live port change is applied atomically: bind the new port first, only
    // then stop the old server, swap to the pre-bound listener, and persist the
    // config only after the new server is serving. Failures leave the old
    // server running and the old port on disk.
    if let (Some(previous), Some(next)) =
        (previous_listen_port, next_listen_port)
        && listen_port_changed(previous, next)
    {
        let _lifecycle_guard = state.lifecycle_lock.lock().await;
        if state.running.load(Ordering::Acquire)
            && state.port.load(Ordering::Acquire) == previous
        {
            return apply_running_port_change_locked(
                &state, &path, &value, previous, next, pre_config,
            )
            .await;
        }
    }

    // Capture the outgoing Trakt custom Client ID before patching so an
    // explicit edit/clear can cancel the active poll and drop the old token.
    let previous_custom_trakt_client_id =
        if section == "trakt" && key == "client_id" {
            Some(pre_config.trakt.client_id.trim().to_owned())
        } else {
            None
        };

    let expanded_patches = expand_config_patches(&section, &key, &value)?;

    let patch_path = path.clone();
    let patch_result = match tokio::task::spawn_blocking(move || {
        let refs: Vec<(&str, &str, &serde_json::Value)> = expanded_patches
            .iter()
            .map(|(sec, k, v)| (sec.as_str(), k.as_str(), v))
            .collect();
        patch_fields_prevalidated(&patch_path, &refs)
    })
    .await
    {
        Ok(result) => result,
        Err(e) => Err(format!("config patch task failed: {e}")),
    };
    match patch_result {
        Ok(()) => {
            debug!(
                path = %path.display(),
                section = %section,
                key = %key,
                "config field saved"
            );
            // Re-read the persisted config once after the successful patch and
            // reuse it for every live-apply / post-save path below.
            let post_config = load_config_blocking(&cfg_dir).await;
            // A log-level change takes effect immediately — the logging
            // subscriber uses a reload handle, so no restart is needed.
            if section == "dev"
                && key == "log_level"
                && let Some(level) = value.as_str()
                && let Ok(guard) = state.log_handle.lock()
                && let Some(handle) = guard.as_ref()
            {
                handle.set_level(level);
                info!(level, "log level applied live");
            }
            // Log-rotation changes apply live too: the writer reads its budget
            // from a shared handle, so push both fields down from the config
            // already reloaded above.
            if section == "dev"
                && (key == "log_max_size_mb" || key == "log_max_files")
                && let Ok(config) = &post_config
            {
                apply_log_rotation(&state, config);
            }
            if should_refresh_log_masker(&section, &key)
                && let Ok(new_config) = &post_config
                && let Ok(guard) = state.log_handle.lock()
                && let Some(handle) = guard.as_ref()
            {
                handle.set_mix_log(new_config.dev.mix_log);
                handle.set_mask_users(&[
                    &new_config.bangumi.username,
                    &new_config.trakt.user_name,
                    new_config
                        .dev
                        .http_server_token
                        .as_deref()
                        .unwrap_or("")
                        .trim(),
                ]);
                info!(
                    enabled = new_config.dev.mix_log,
                    "log masking rules applied live"
                );
            }
            // [gui] recent-sync persistence controls take effect immediately.
            // The reloaded config is authoritative (it also covers a key
            // removal that falls back to the default).
            if section == "gui" && key == "persist_recent_syncs" {
                let enabled = post_config
                    .as_ref()
                    .map(|cfg| cfg.gui.persist_recent_syncs)
                    .unwrap_or_else(|_| value.as_bool().unwrap_or(false));
                apply_persist_recent_syncs_live(&state, enabled);
            }
            if section == "gui" && key == "recent_sync_limit" {
                let fallback = value
                    .as_u64()
                    .and_then(|raw| usize::try_from(raw).ok())
                    .unwrap_or(usize::MAX);
                let limit = post_config
                    .as_ref()
                    .map(|cfg| cfg.gui.recent_sync_limit)
                    .unwrap_or(fallback);
                apply_recent_sync_limit_live(&state, limit);
            }
            // The reloaded config above is authoritative for every post-save
            // step (Trakt reconciliation, live reload decisions, app-state
            // refresh), so the file is parsed only once per side of the write.
            let mut cleanup_errors: Vec<String> = Vec::new();
            match &post_config {
                Ok(new_config) => {
                    match trakt_post_save_action(
                        previous_custom_trakt_client_id.as_deref(),
                        &new_config.trakt.client_id,
                        config_existed,
                    ) {
                        TraktPostSaveAction::ExplicitChange => {
                            // Explicitly editing/clearing client_id always stops
                            // the old poll, whether or not a token binding exists,
                            // and drops the token minted under the old app.
                            let token_path = platform::data_dir().map(|dir| {
                                dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME)
                            });
                            cleanup_errors.extend(
                                apply_explicit_trakt_client_id_change(
                                    &state,
                                    &cfg_dir,
                                    &path,
                                    new_config,
                                    token_path.as_deref(),
                                )
                                .await,
                            );
                        }
                        TraktPostSaveAction::Reconcile => {
                            if let Err(e) =
                                reconcile_trakt_client_id(&state, new_config)
                                    .await
                            {
                                warn!(
                                    "trakt credential reconciliation failed: {e}"
                                );
                                cleanup_errors.push(e);
                            }
                        }
                        TraktPostSaveAction::RecordUnknownBaseline => {
                            // The default config was just materialized: remember
                            // its effective ID so unrelated saves/restarts keep
                            // preserving the pre-existing token until the ID
                            // actually changes.
                            let next = effective_trakt_client_id(new_config);
                            if let Err(e) =
                                record_trakt_unknown_baseline(&cfg_dir, &next)
                            {
                                warn!("{e}");
                                cleanup_errors.push(e);
                            }
                            let _ =
                                sync_trakt_effective_client_id(&state, &next);
                            debug!(
                                "config was missing; preserving cached Trakt token"
                            );
                        }
                    }
                }
                Err(e) => {
                    warn!("load config after patch failed: {e}");
                    cleanup_errors
                        .push(format!("load config after patch: {e}"));
                }
            }
            let should_reload = if let Some(previous) = previous_listen_port {
                let next = match &post_config {
                    Ok(cfg) => config_listen_port(cfg)?,
                    Err(e) => return Err(e.clone()),
                };
                if listen_port_changed(previous, next) {
                    true
                } else {
                    debug!(
                        port = next,
                        "listen port unchanged; skipping server reload"
                    );
                    false
                }
            } else {
                needs_server_reload(&section, &key)
            };
            if should_reload {
                reload_config_locked(&state).await?;
            } else {
                // Keep the running server's in-memory config in sync for fields
                // that don't require rebuilding HTTP/download clients.
                let app_state = state
                    .app_state
                    .lock()
                    .ok()
                    .and_then(|guard| guard.as_ref().cloned());
                if let Some(app_state) = app_state {
                    let new_config = match &post_config {
                        Ok(cfg) => cfg.clone(),
                        Err(_) => match Config::load_file(&path) {
                            Ok(cfg) => cfg,
                            Err(e) => {
                                warn!(
                                    path = %path.display(),
                                    "config reload failed; keeping existing in-memory config: {e}"
                                );
                                return Err(format!(
                                    "reload config {}: {e}",
                                    path.display()
                                ));
                            }
                        },
                    };
                    let (bangumi_or_tmdb_changed, old_bgm_cache) = {
                        let mut cfg = app_state
                            .config
                            .write()
                            .map_err(|e| format!("lock config: {e}"))?;
                        let changed = cfg.bangumi != new_config.bangumi
                            || cfg.tmdb != new_config.tmdb;
                        let auth_changed = cfg.bangumi.username
                            != new_config.bangumi.username
                            || cfg.bangumi.access_token
                                != new_config.bangumi.access_token;
                        *cfg = new_config;
                        let old_cache = if auth_changed {
                            Some(app_state.replace_bgm_read_cache())
                        } else {
                            None
                        };
                        (changed, old_cache)
                    };
                    if bangumi_or_tmdb_changed {
                        app_state.clear_bangumi_unmatched();
                    }
                    if let Some(old) = old_bgm_cache {
                        old.invalidate_all();
                    }
                }
            }
            if !cleanup_errors.is_empty() {
                warn!(
                    errors = %cleanup_errors.join("; "),
                    "config saved with post-save cleanup warnings"
                );
            }
            Ok(())
        }
        Err(e) => {
            error!(
                path = %path.display(),
                section = %section,
                key = %key,
                "config field save failed: {e}"
            );
            Err(e)
        }
    }
}

/// Validate one Bangumi subject-mapping line and return its canonical form.
///
/// On success returns the normalised single-line DSL (ready to append to the
/// list). On failure returns a stable i18n key (e.g. `map_err_provider`) the
/// frontend localises, including `map_err_duplicate` when the entry's key
/// collides with one already in `existing`.
#[tauri::command]
pub fn validate_bangumi_mapping(
    line: String,
    existing: Vec<String>,
) -> Result<String, String> {
    let parsed =
        etlp_sync::parse_mapping(&line).map_err(|e| e.code().to_owned())?;

    // Reject a duplicate key (same provider + id + kind + season + ep_range).
    let collides = etlp_sync::parse_mappings(&existing).iter().any(|m| {
        m.provider == parsed.provider
            && m.provider_id == parsed.provider_id
            && m.is_movie == parsed.is_movie
            && m.season == parsed.season
            && m.ep_range == parsed.ep_range
    });
    if collides {
        return Err("map_err_duplicate".to_owned());
    }
    Ok(parsed.to_canonical())
}

// ── Bangumi ID mapping export / import ────────────────────────────────────────

/// Merge an imported mapping list into the existing one.
///
/// Returns `(merged_list, added, replaced)`.
/// When `prefer_imported` is `false` (default), local entries win on conflict.
/// When `prefer_imported` is `true`, the imported entry overwrites the local one.
///
/// Two entries conflict when they share the same (provider, id, is_movie,
/// season, ep_range) key — that is, when `validate_bangumi_mapping` would
/// return `map_err_duplicate` for the second one.
fn merge_bangumi_maps(
    existing: &[String],
    imported: &[String],
    prefer_imported: bool,
) -> (Vec<String>, usize, usize) {
    use etlp_sync::{SubjectMapping, parse_mapping, strip_group_prefix};

    // Build a mutable working list.  Each slot stores the raw stored string
    // (with optional group prefix) and its parsed key for comparison. Existing
    // lines that fail to parse are preserved verbatim (key `None`) so an
    // import can never silently drop hand-edited or legacy entries.
    let mut slots: Vec<(String, Option<SubjectMapping>)> = existing
        .iter()
        .map(|raw| {
            let stripped = strip_group_prefix(raw);
            (raw.clone(), parse_mapping(stripped).ok())
        })
        .collect();

    let mut added: usize = 0;
    let mut replaced: usize = 0;

    for raw_import in imported {
        let stripped = strip_group_prefix(raw_import);
        let Ok(imp) = parse_mapping(stripped) else {
            continue; // drop invalid
        };
        let pos = slots.iter().position(|(_, m)| {
            m.as_ref().is_some_and(|m| {
                m.provider == imp.provider
                    && m.provider_id == imp.provider_id
                    && m.is_movie == imp.is_movie
                    && m.season == imp.season
                    && m.ep_range == imp.ep_range
            })
        });
        match pos {
            Some(idx) => {
                if prefer_imported {
                    slots[idx] = (raw_import.clone(), Some(imp));
                    replaced += 1;
                }
                // else: local wins; do nothing
            }
            None => {
                slots.push((raw_import.clone(), Some(imp)));
                added += 1;
            }
        }
    }

    let merged = slots.into_iter().map(|(raw, _)| raw).collect();
    (merged, added, replaced)
}

/// Export the current `bangumi_subject_map` to a minified JSON file chosen by
/// the user via a save dialog.
///
/// Returns `true` if the file was saved, `false` if the user cancelled the
/// dialog.
#[tauri::command]
pub async fn export_bangumi_map(app: tauri::AppHandle) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt as _;

    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = crate::commands::load_or_default_config(&cfg_dir)?;
    let subject_map = config.bangumi.subject_map.clone();

    let json = serde_json::to_string(&subject_map)
        .map_err(|e| format!("JSON serialisation error: {e}"))?;

    let Some(dest) = app
        .dialog()
        .file()
        .set_title("导出 Bangumi ID 映射")
        .add_filter("JSON", &["json"])
        .set_file_name("bangumi_map.json")
        .blocking_save_file()
    else {
        return Ok(false);
    };

    let path_str = dest.to_string();
    // Ensure .json extension.
    let path = if path_str.to_lowercase().ends_with(".json") {
        std::path::PathBuf::from(&path_str)
    } else {
        std::path::PathBuf::from(format!("{path_str}.json"))
    };

    std::fs::write(&path, json).map_err(|e| format!("write error: {e}"))?;
    debug!(path = %path.display(), "bangumi map exported");
    Ok(true)
}

/// Import `bangumi_subject_map` entries from a JSON file chosen by the user.
///
/// On success returns `{ subject_map, added, replaced }` so the frontend can
/// update its in-memory state and show a summary toast.  Returns `null` when
/// the user cancels the dialog.
#[tauri::command]
pub async fn import_bangumi_map(
    app: tauri::AppHandle,
    prefer_imported: bool,
) -> Result<Option<serde_json::Value>, String> {
    use tauri_plugin_dialog::DialogExt as _;

    let Some(src) = app
        .dialog()
        .file()
        .set_title("导入 Bangumi ID 映射")
        .add_filter("JSON", &["json"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };

    let path_str = src.to_string();
    let content = std::fs::read_to_string(&path_str)
        .map_err(|e| format!("read error: {e}"))?;
    let imported: Vec<String> = serde_json::from_str(&content)
        .map_err(|e| format!("JSON parse error: {e}"))?;

    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = crate::commands::load_or_default_config(&cfg_dir)?;
    let existing = config.bangumi.subject_map.clone();

    let (merged, added, replaced) =
        merge_bangumi_maps(&existing, &imported, prefer_imported);

    debug!(
        added,
        replaced,
        total = merged.len(),
        "bangumi map import merged"
    );

    Ok(Some(serde_json::json!({
        "subject_map": merged,
        "added": added,
        "replaced": replaced,
    })))
}

/// Import `bangumi_subject_map` entries from a remote JSON URL.
///
/// Fetches `url`, parses it as `Vec<String>`, and merges it into the current
/// config using the same logic as [`import_bangumi_map`].  On success returns
/// `{ subject_map, added, replaced }`.
#[tauri::command]
pub async fn import_bangumi_map_url(
    url: String,
    prefer_imported: bool,
) -> Result<serde_json::Value, String> {
    let content = build_proxied_http_client()?
        .get_text(&url, &[])
        .await
        .map_err(|e| format!("fetch error: {e}"))?;
    let imported: Vec<String> = serde_json::from_str(&content)
        .map_err(|e| format!("JSON parse error: {e}"))?;

    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = crate::commands::load_or_default_config(&cfg_dir)?;
    let existing = config.bangumi.subject_map.clone();

    let (merged, added, replaced) =
        merge_bangumi_maps(&existing, &imported, prefer_imported);

    debug!(
        added,
        replaced,
        total = merged.len(),
        "bangumi map url import merged"
    );

    Ok(serde_json::json!({
        "subject_map": merged,
        "added": added,
        "replaced": replaced,
    }))
}

/// Return the persisted custom app icon, if the user has configured one.
#[tauri::command]
pub fn get_custom_app_icon() -> Result<Option<CustomIconInfo>, String> {
    let path = custom_icon_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("ICON_READ:{e}"))?;
    validate_custom_icon(&bytes)?;
    Ok(Some(custom_icon_info_from_bytes(&bytes)))
}

/// Pick, validate, persist, and apply a custom PNG app icon.
///
/// The bundled app executable and tray/menu-bar icons stay fixed. The selected
/// PNG is persisted for the in-window brand header only.
#[tauri::command]
pub async fn pick_custom_app_icon(
    app: tauri::AppHandle,
) -> Result<Option<CustomIconInfo>, String> {
    use tauri_plugin_dialog::DialogExt as _;

    let Some(src) = app
        .dialog()
        .file()
        .set_title("Choose App Icon")
        .add_filter("PNG", &["png"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };

    let src_path = PathBuf::from(src.to_string());
    let bytes =
        std::fs::read(&src_path).map_err(|e| format!("ICON_READ:{e}"))?;
    validate_custom_icon(&bytes)?;
    let dest = custom_icon_path()?;
    crate::elevated_fs::write_file(&dest, &bytes)
        .map_err(|e| format!("ICON_WRITE:{e}"))?;
    Ok(Some(custom_icon_info_from_bytes(&bytes)))
}

/// Remove the custom brand icon. The tray/menu-bar icon is always fixed.
#[tauri::command]
pub fn reset_custom_app_icon() -> Result<(), String> {
    let path = custom_icon_path()?;
    crate::elevated_fs::remove_file_if_exists(&path)
        .map_err(|e| format!("ICON_REMOVE:{e}"))?;
    Ok(())
}

/// Validate a `version_filter` regular expression against the same engine the
/// server uses (the Rust `regex` crate, which—unlike JS—has no lookaround or
/// backreferences). Newlines are stripped first to mirror `version_filter`'s
/// own preprocessing. Returns `Ok(())` when valid, or the engine's error detail.
#[tauri::command]
pub fn validate_regex(pattern: String) -> Result<(), String> {
    let single_line: String = pattern.split('\n').collect();
    regex::Regex::new(&single_line)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Reload the in-memory config from disk and push to a running server.
///
/// Also applies any log-level change immediately so the new level takes
/// effect without requiring a full server restart.
#[tauri::command]
pub async fn reload_config(state: State<'_, GuiState>) -> Result<(), String> {
    let _cfg_guard = state.config_lock.lock().await;
    reload_config_locked(&state).await
}

async fn reload_config_locked(state: &GuiState) -> Result<(), String> {
    let working_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    reload_config_in_dir_locked(state, &working_dir).await
}

async fn reload_config_in_dir_locked(
    state: &GuiState,
    working_dir: &Path,
) -> Result<(), String> {
    let path = etlp_config::existing_config_path(working_dir)
        .unwrap_or_else(|| working_dir.join("config.toml"));
    let new_config = match Config::load_file(&path) {
        Ok(cfg) => cfg,
        Err(e) => {
            warn!(
                path = %path.display(),
                "config reload failed; keeping existing in-memory config: {e}"
            );
            return Err(format!("reload config {}: {e}", path.display()));
        }
    };
    let new_port = config_listen_port(&new_config)?;

    // External config edits can change the effective Trakt Client ID; a token
    // minted under the old application must not be reused for the new one.
    // Cleanup failure is logged without blocking the reload itself.
    if let Err(e) = reconcile_trakt_client_id(state, &new_config).await {
        warn!("trakt credential reconciliation failed during reload: {e}");
    }

    // Apply log level before writing the new config so the level change is
    // visible in the logs that follow.
    apply_live_log_settings(state, &new_config)?;

    // Apply the reloaded recent-sync controls live (trim memory and sync/remove
    // the on-disk file) — including before the early return below.
    apply_recent_sync_limit_live(state, new_config.gui.recent_sync_limit);
    apply_persist_recent_syncs_live(state, new_config.gui.persist_recent_syncs);

    if state.running.load(Ordering::Acquire)
        && state.port.load(Ordering::Acquire) != new_port
    {
        let _guard = state.lifecycle_lock.lock().await;
        if state.running.load(Ordering::Acquire)
            && state.port.load(Ordering::Acquire) != new_port
        {
            // Bind the new port before stopping the old server; a bind failure
            // leaves the running server untouched on its previous port.
            return switch_running_server_port_locked(
                state, new_config, new_port,
            )
            .await;
        }
        return Ok(());
    }
    state.port.store(new_port, Ordering::Release);

    // Rebuild the upstream and download clients from the new proxy/cert config
    // so toggling the proxy switch applies without restarting the server.
    let app_state = state
        .app_state
        .lock()
        .map_err(|e| format!("lock app_state: {e}"))?
        .clone();
    if let Some(app_state) = app_state {
        let clients = build_server_clients(&new_config)?;
        apply_config_to_app_state(&app_state, new_config, clients).await?;
    }

    Ok(())
}

/// Move a running server to `new_port` while keeping its existing `AppState`
/// (and therefore its active player sessions) intact.
///
/// Caller holds `lifecycle_lock`. The new listener is bound before the old
/// server is stopped, so a failed bind leaves the old server running.
async fn switch_running_server_port_locked(
    state: &GuiState,
    new_config: Config,
    new_port: u16,
) -> Result<(), String> {
    let clients = build_server_clients(&new_config)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], new_port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("bind {addr}: {e}"))?;
    let app_state = state
        .app_state
        .lock()
        .map_err(|e| format!("lock app_state: {e}"))?
        .clone()
        .ok_or_else(|| "server state unavailable".to_owned())?;

    stop_server_locked(state).await?;
    apply_config_to_app_state(&app_state, new_config, clients).await?;
    install_and_spawn_server(state, app_state, new_port, listener)
}

/// Stop, wait briefly, then restart the server to pick up config changes.
#[tauri::command]
pub async fn restart_server(
    app: tauri::AppHandle,
    state: State<'_, GuiState>,
) -> Result<u16, String> {
    let _guard = state.lifecycle_lock.lock().await;
    if state.running.load(Ordering::Acquire) {
        stop_server_locked(&state).await?;
        tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
    }
    let port = start_server_locked(&state).await?;
    crate::write_server_state(&app, true);
    Ok(port)
}

/// Open the configuration directory in the system file manager.
#[tauri::command]
pub async fn open_config_folder(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt as _;
    let dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    std::fs::create_dir_all(&dir).map_err(err_create_config_dir)?;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("open folder: {e}"))
}

/// Launch the editor the user has associated with `.toml` files on Windows.
///
/// Uses the shell "open" verb, exactly as double-clicking the file in Explorer
/// would, so a user-configured association is honoured. Returns `false` when no
/// application is associated with the extension (`SE_ERR_NOASSOC`), letting the
/// caller fall back to a built-in editor.
#[cfg(target_os = "windows")]
fn open_with_association(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    // SAFETY: `wide` is a valid null-terminated UTF-16 buffer that lives for
    // the duration of the call; the verb literal and null params are constant.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW returns a value greater than 32 on success; values <= 32
    // are error codes such as SE_ERR_NOASSOC (no associated application).
    result.0.addr() > 32
}

/// Open the config file in the user's editor of choice.
///
/// On Windows we first honour the file association via the shell "open" verb
/// and only fall back to `notepad.exe` when `.toml` has no associated app, so a
/// user who set their own editor gets it instead of always landing in Notepad.
#[tauri::command]
pub async fn edit_config(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager as _;
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let path = config_file_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(err_create_config_dir)?;
    }
    if !path.exists() {
        let state = app.state::<GuiState>();
        let (_config, cleanup) =
            load_or_create_config_with_state(&state, &cfg_dir).await?;
        if let Some(e) = cleanup {
            // Opening the config is a repair path: never block the editor on
            // a non-fatal credential cleanup failure.
            warn!(
                "trakt credential cleanup failed (opening config anyway): {e}"
            );
        }
    }
    #[cfg(target_os = "windows")]
    {
        // `app` drives the opener on other platforms; the shell verb and the
        // Notepad fallback need no handle.
        let _ = &app;
        if open_with_association(&path) {
            return Ok(());
        }
        std::process::Command::new("notepad.exe")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("open notepad: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        use tauri_plugin_opener::OpenerExt as _;
        app.opener()
            .open_path(path.to_string_lossy(), None::<&str>)
            .map_err(|e| format!("open config file: {e}"))
    }
}

// ── Third-party authorization ───────────────────────────────────────────────────

/// Sentinel returned when the provider has no credentials configured yet. The
/// frontend maps it to a localized "not configured" message.
pub const ERR_NOT_CONFIGURED: &str = "NOT_CONFIGURED";

/// Refresh-result sentinel: existing credentials are already valid.
pub const AUTH_VALID: &str = "AUTH_VALID";

/// Refresh-result sentinel: an authorization page was opened for the user to
/// complete the flow in a browser.
pub const AUTH_OPENED: &str = "AUTH_OPENED";

/// Build a [`TraktApi`] from the saved config, pointing at the data-dir token.
///
/// Returns `Ok(None)` when no effective `Client ID` is available (neither a
/// user-configured one nor the compile-time built-in one).
fn build_trakt_api() -> Result<Option<etlp_sync::TraktApi>, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    let Some(client_id) = config.trakt.effective_client_id() else {
        return Ok(None);
    };
    let token_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    let _ = std::fs::create_dir_all(&token_dir);
    let token_path = token_dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
    let api = etlp_sync::TraktApi::new(
        client_id,
        config.trakt.effective_client_secret(),
        &config.trakt.user_name,
        &token_path,
        etlp_sync::TraktApi::DEFAULT_BASE_URL,
        etlp_sync::SyncProxy::new(
            config.dev.proxy_http.clone(),
            config.dev.proxy_https.clone(),
            config.dev.proxy_enabled,
        ),
    )
    .map_err(|e| format!("init trakt client: {e}"))?;
    Ok(Some(api))
}

/// Build a [`BangumiApi`] from the saved config.
///
/// Returns `Ok(None)` when Bangumi is not configured (empty `access_token`).
fn build_bangumi_api() -> Result<Option<etlp_sync::BangumiApi>, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    build_bangumi_api_with_credentials(
        &config,
        &config.bangumi.username,
        &config.bangumi.access_token,
    )
}

/// Build a [`BangumiApi`] for explicit form credentials using the proxy/network
/// settings from `config`. Used to validate onboarding input before saving it.
fn build_bangumi_api_with_credentials(
    config: &Config,
    username: &str,
    access_token: &str,
) -> Result<Option<etlp_sync::BangumiApi>, String> {
    let token = access_token.trim();
    if token.is_empty() {
        return Ok(None);
    }
    let api = etlp_sync::BangumiApi::new(
        username.trim(),
        token,
        config.bangumi.private,
        etlp_sync::BangumiApi::DEFAULT_BASE_URL,
        etlp_sync::new_bgm_read_cache(),
        etlp_sync::SyncProxy::new(
            config.dev.proxy_http.clone(),
            config.dev.proxy_https.clone(),
            config.dev.proxy_enabled,
        ),
    )
    .map_err(|e| format!("init bangumi client: {e}"))?;
    Ok(Some(api))
}

fn trakt_device_activation_url(
    verification_url: &str,
    user_code: &str,
) -> String {
    let base = verification_url.trim().trim_end_matches('/');
    if base.is_empty() {
        format!("{}/{user_code}", etlp_sync::TraktApi::DEFAULT_ACTIVATE_URL)
    } else {
        format!("{base}/{user_code}")
    }
}

// ── Trakt device-code authorization (GUI) ─────────────────────────────────────

/// Tauri event carrying the outcome of the background device-code poll.
pub const TRAKT_DEVICE_AUTH_STATUS_EVENT: &str = "trakt-device-auth-status";

/// Descriptor returned by [`start_trakt_device_auth`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct TraktDeviceAuthStart {
    pub user_code: String,
    pub verification_url: String,
    pub activation_url: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// Payload emitted on [`TRAKT_DEVICE_AUTH_STATUS_EVENT`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct TraktDeviceAuthStatusEvent {
    pub status: String,
    pub username: Option<String>,
    pub error: Option<String>,
    pub invalid_client: bool,
}

/// Active Trakt device-code authorization details cached until completion,
/// cancellation, superseding, or expiration.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TraktPendingAuth {
    pub user_code: String,
    pub verification_url: String,
    pub activation_url: String,
    pub expires_at_ms: u64,
}

/// Aggregate Trakt connection state rendered by Settings.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TraktAccountStatus {
    pub has_builtin_client_id: bool,
    pub using_custom_client_id: bool,
    pub has_effective_client_id: bool,
    pub authorized: bool,
    /// `not_connected` | `connected` | `refresh_pending` | `reauth_required`
    pub status: String,
    pub username: Option<String>,
    pub pending_auth: Option<TraktPendingAuth>,
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn set_trakt_pending_auth(
    state: &GuiState,
    epoch: u64,
    pending: TraktPendingAuth,
) {
    let mut slot = state
        .trakt_pending_auth
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = Some((epoch, pending));
}

fn clear_trakt_pending_auth_if_epoch(state: &GuiState, epoch: u64) -> bool {
    let mut slot = state
        .trakt_pending_auth
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot
        .as_ref()
        .is_some_and(|(stored_epoch, _)| *stored_epoch == epoch)
    {
        *slot = None;
        true
    } else {
        false
    }
}

fn clear_trakt_pending_auth(state: &GuiState) {
    let mut slot = state
        .trakt_pending_auth
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = None;
}

fn active_trakt_pending_auth_at(
    state: &GuiState,
    now_ms: u64,
) -> Option<TraktPendingAuth> {
    let mut slot = state
        .trakt_pending_auth
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match slot.as_ref() {
        Some((_, info)) if now_ms < info.expires_at_ms => Some(info.clone()),
        Some(_) => {
            *slot = None;
            None
        }
        None => None,
    }
}

/// Whether `message` reports a Trakt `invalid_client` rejection (custom
/// `Client ID` no longer accepted).
fn trakt_error_is_invalid_client(message: &str) -> bool {
    message.to_ascii_lowercase().contains("invalid_client")
}

/// Terminal-status string for a failed device-code poll.
fn trakt_device_failure_status(error: &etlp_sync::SyncError) -> &'static str {
    match error {
        etlp_sync::SyncError::DeviceFlowTimeout => "expired",
        etlp_sync::SyncError::Api { body, .. } => {
            let lower = body.to_ascii_lowercase();
            if lower.contains("access_denied") || lower.contains("denied") {
                "denied"
            } else if lower.contains("expired") {
                "expired"
            } else {
                "error"
            }
        }
        _ => "error",
    }
}

/// Bump the device-auth generation and signal any in-flight poll to abort.
///
/// Returns the new generation so the caller's poll can tell whether it was
/// superseded before emitting its result.
pub(crate) fn cancel_trakt_device_auth_task(state: &GuiState) -> u64 {
    let mut slot = state
        .trakt_auth_cancel
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let epoch = state
        .trakt_auth_epoch
        .fetch_add(1, Ordering::AcqRel)
        .wrapping_add(1);
    if let Some(tx) = slot.take() {
        let _ = tx.send(());
    }
    clear_trakt_pending_auth(state);
    epoch
}

/// Effective trimmed Trakt `Client ID` for the current config (`""` when
/// neither a custom nor a compile-time built-in ID is available).
fn effective_trakt_client_id(config: &Config) -> String {
    config
        .trakt
        .effective_client_id()
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// Check the persisted token's recorded `Client ID` against the currently
/// effective one and drop mismatched credentials.
///
/// Binding is stored inside the token file by `TraktApi::save_token`, so this
/// works after offline config edits and restarts without trusting a mutable
/// in-memory baseline. Legacy tokens without a binding are adopted for the
/// current effective `Client ID` instead of forcing a re-login. Cleanup failure
/// is returned so explicit callers can surface it to the user.
async fn reconcile_trakt_client_id(
    state: &GuiState,
    config: &Config,
) -> Result<(), String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let data_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    let token_path = data_dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
    reconcile_trakt_token_at_with_baseline(
        state,
        config,
        &token_path,
        Some(&cfg_dir),
    )
    .await
}

/// Cancel any old poll, record the new effective ID, clear a now-meaningless
/// `client_secret`, remove the old token, and only then clear the unknown
/// baseline marker after an explicit `client_id` edit. Returns cleanup errors
/// instead of aborting so the config itself remains applied. The marker is
/// retained when token removal fails so a later reconcile cannot adopt an
/// unbound legacy token for the new Client ID.
async fn apply_explicit_trakt_client_id_change(
    state: &GuiState,
    cfg_dir: &Path,
    config_path: &Path,
    new_config: &Config,
    token_path: Option<&Path>,
) -> Vec<String> {
    let mut errors: Vec<String> = Vec::new();
    let _ = cancel_trakt_device_auth_task(state);
    let _ = note_trakt_effective_client_id(
        state,
        &effective_trakt_client_id(new_config),
    );
    if should_clear_trakt_client_secret(
        &new_config.trakt.client_id,
        etlp_config::TraktSection::has_builtin_client_id(),
    ) {
        // Clearing a personal Client ID while this build ships the built-in
        // public one makes leftover `client_secret` meaningless: drop it, but
        // keep going with token removal if this patch fails.
        let empty = serde_json::Value::String(String::new());
        if let Err(e) =
            patch_field(config_path, "trakt", "client_secret", &empty)
        {
            warn!("clear trakt.client_secret failed: {e}");
            errors.push(format!("clear trakt.client_secret: {e}"));
        }
    }
    let token_error = match token_path {
        Some(path) => match delete_trakt_token_file_at(path).await {
            Ok(true) => {
                info!("trakt token file removed after client_id edit");
                None
            }
            Ok(false) => None,
            Err(e) => {
                warn!("cannot remove trakt token file: {e}");
                Some(format!("remove cached trakt token: {e}"))
            }
        },
        None => {
            warn!("cannot resolve data directory for trakt token cleanup");
            Some(
                "remove cached trakt token: data directory unavailable"
                    .to_owned(),
            )
        }
    };
    if let Some(e) = token_error {
        errors.push(e);
    } else if let Err(e) = clear_trakt_unknown_baseline(cfg_dir) {
        warn!("{e}");
        errors.push(e);
    } else {
        debug!("unknown Trakt baseline marker cleared after client_id edit");
    }
    errors
}

const TRAKT_UNKNOWN_BASELINE_FILE: &str = ".trakt-baseline-unknown";
const TRAKT_UNKNOWN_BASELINE_SENTINEL: &str = "?";
const TRAKT_UNKNOWN_BASELINE_PREFIX: &str = "id:";

fn trakt_unknown_baseline_path(cfg_dir: &Path) -> PathBuf {
    cfg_dir.join(TRAKT_UNKNOWN_BASELINE_FILE)
}

fn write_trakt_baseline_marker(
    cfg_dir: &Path,
    content: &str,
) -> Result<(), String> {
    let path = trakt_unknown_baseline_path(cfg_dir);
    match etlp_config::write_config_str(&path, content) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            static NEXT_MARKER_TMP: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(1);
            let tmp = std::env::temp_dir().join(format!(
                "etlp-trakt-baseline-{}-{}.toml",
                std::process::id(),
                NEXT_MARKER_TMP
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed,)
            ));
            etlp_config::write_config_str(&tmp, content).map_err(|e| {
                format!("write temporary Trakt baseline marker: {e}")
            })?;
            crate::config_patch::copy_elevated_and_cleanup(&tmp, &path)
        }
        Err(e) => Err(format!(
            "record unknown Trakt credential baseline {}: {e}",
            path.display()
        )),
    }
}

/// Mark the baseline as unknown before the default config file is published.
fn record_trakt_unknown_baseline_sentinel(
    cfg_dir: &Path,
) -> Result<(), String> {
    write_trakt_baseline_marker(cfg_dir, TRAKT_UNKNOWN_BASELINE_SENTINEL)
}

fn record_trakt_unknown_baseline(
    cfg_dir: &Path,
    effective_id: &str,
) -> Result<(), String> {
    let encoded = format!("{TRAKT_UNKNOWN_BASELINE_PREFIX}{effective_id}");
    write_trakt_baseline_marker(cfg_dir, &encoded)
}

fn clear_trakt_unknown_baseline(cfg_dir: &Path) -> Result<(), String> {
    let path = trakt_unknown_baseline_path(cfg_dir);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            crate::elevated_fs::remove_file_if_exists(&path).map_err(|e| {
                format!(
                    "clear unknown Trakt credential baseline {} with elevation: {e}",
                    path.display()
                )
            })
        }
        Err(e) => Err(format!(
            "clear unknown Trakt credential baseline {}: {e}",
            path.display()
        )),
    }
}

/// Outcome of checking the unknown-baseline marker against the effective
/// `Client ID`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TraktBaselineOutcome {
    /// No unknown-baseline marker: normal known-baseline reconciliation.
    Known,
    /// Preserve the cached token. When `bind_to` is `Some`, an unbound legacy
    /// token must be bound to that recorded baseline Client ID so a later ID
    /// change can recognize it as conflicting instead of adopting it.
    Preserve { bind_to: Option<String> },
    /// The unknown baseline was superseded by a different effective Client ID.
    /// The marker stays on disk until the caller has invalidated conflicting
    /// or unbound tokens, so a failed cleanup retry still rejects them.
    ChangedFromUnknown,
}

/// Inspect the unknown-baseline marker. Missing marker means known baseline.
/// Any readable-but-unrecognized marker, read error, or failure to promote the
/// sentinel to a concrete baseline fails safe by preserving the token and
/// reporting the marker error.
fn trakt_unknown_baseline_state(
    cfg_dir: &Path,
    next: &str,
) -> Result<TraktBaselineOutcome, String> {
    let path = trakt_unknown_baseline_path(cfg_dir);
    match std::fs::read_to_string(&path) {
        Ok(raw) => {
            let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw).trim();
            if content.is_empty() || content == TRAKT_UNKNOWN_BASELINE_SENTINEL
            {
                record_trakt_unknown_baseline(cfg_dir, next)?;
                return Ok(TraktBaselineOutcome::Preserve {
                    bind_to: Some(next.to_owned()),
                });
            }
            let Some(baseline) =
                content.strip_prefix(TRAKT_UNKNOWN_BASELINE_PREFIX)
            else {
                warn!(
                    path = %path.display(),
                    "unrecognized unknown Trakt baseline marker; preserving token"
                );
                return Ok(TraktBaselineOutcome::Preserve { bind_to: None });
            };
            let baseline = baseline.trim();
            if !trakt_client_id_changed(baseline, next) {
                return Ok(TraktBaselineOutcome::Preserve {
                    bind_to: Some(baseline.to_owned()),
                });
            }
            Ok(TraktBaselineOutcome::ChangedFromUnknown)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(TraktBaselineOutcome::Known)
        }
        Err(e) => {
            warn!(
                path = %path.display(),
                "cannot read unknown Trakt credential baseline; preserving token: {e}"
            );
            Ok(TraktBaselineOutcome::Preserve { bind_to: None })
        }
    }
}

/// Update the in-memory effective Trakt `Client ID` tracker and return whether
/// it actually changed from a previously known value.
fn note_trakt_effective_client_id(state: &GuiState, next: &str) -> bool {
    let mut slot = state
        .trakt_effective_client_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let changed = slot
        .as_deref()
        .is_none_or(|previous| trakt_client_id_changed(previous, next));
    *slot = Some(next.to_owned());
    changed
}

/// Note the new effective Client ID and cancel any active device-auth poll
/// when it changed, regardless of whether a token file exists yet.
fn sync_trakt_effective_client_id(state: &GuiState, next: &str) -> bool {
    let changed = note_trakt_effective_client_id(state, next);
    if changed {
        let _ = cancel_trakt_device_auth_task(state);
    }
    changed
}

/// Testable core of [`reconcile_trakt_client_id`] operating on an explicit
/// token path (without an unknown-baseline marker directory).
#[cfg(test)]
async fn reconcile_trakt_token_at(
    state: &GuiState,
    config: &Config,
    token_path: &Path,
) -> Result<(), String> {
    reconcile_trakt_token_at_with_baseline(state, config, token_path, None)
        .await
}

/// Testable core of [`reconcile_trakt_client_id`] operating on explicit token
/// and optional unknown-baseline marker paths.
async fn reconcile_trakt_token_at_with_baseline(
    state: &GuiState,
    config: &Config,
    token_path: &Path,
    baseline_dir: Option<&Path>,
) -> Result<(), String> {
    let next = effective_trakt_client_id(config);
    let _ = sync_trakt_effective_client_id(state, &next);
    let mut unknown_baseline_changed = false;
    if let Some(dir) = baseline_dir {
        match trakt_unknown_baseline_state(dir, &next) {
            Ok(TraktBaselineOutcome::Known) => {}
            Ok(TraktBaselineOutcome::Preserve { bind_to }) => {
                debug!("trakt baseline unknown; preserving cached token");
                // An unbound legacy token has unknown provenance, but the
                // recorded baseline ID is the one it was used with. Bind it so
                // a later effective-ID change recognizes a conflict instead
                // of adopting it for the new application.
                if let Some(bind_to) = bind_to
                    && !bind_to.is_empty()
                    && token_path.is_file()
                    && etlp_sync::trakt::token_client_id_at(token_path)
                        .is_none()
                {
                    match etlp_sync::trakt::bind_token_client_id(
                        token_path, &bind_to,
                    )
                    .await
                    {
                        Ok(true) => info!(
                            client_id = %bind_to,
                            "trakt legacy token bound to unknown baseline client_id"
                        ),
                        Ok(false) => {}
                        Err(e) => warn!(
                            "cannot bind legacy trakt token to unknown baseline client_id: {e}"
                        ),
                    }
                }
                return Ok(());
            }
            Ok(TraktBaselineOutcome::ChangedFromUnknown) => {
                // The config was materialized from an unknown baseline and
                // the effective ID has since changed. Any unbound token left
                // behind has unknown provenance and must not be adopted. The
                // marker is only cleared after token invalidation succeeds so
                // a failed delete cannot let the next reconcile adopt it.
                unknown_baseline_changed = true;
            }
            Err(e) => {
                warn!("{e}");
                return Err(e);
            }
        }
    }
    let result = if !token_path.is_file() {
        Ok(())
    } else {
        match etlp_sync::trakt::token_client_id_at(token_path) {
            Some(bound) if !trakt_client_id_changed(&bound, &next) => Ok(()),
            Some(bound) => {
                debug!(
                    bound = %bound,
                    next = %next,
                    "trakt token bound to different client_id; invalidating credentials"
                );
                invalidate_trakt_credentials(state, token_path).await
            }
            None if unknown_baseline_changed => {
                debug!(
                    "trakt token provenance unknown after baseline change; invalidating credentials"
                );
                invalidate_trakt_credentials(state, token_path).await
            }
            None => {
                if next.is_empty() {
                    debug!(
                        "trakt token has no client_id binding and no effective Client ID is configured; leaving untouched"
                    );
                    return Ok(());
                }
                // Legacy token written before client-id binding existed: adopt
                // it for the current effective Client ID without re-login.
                match etlp_sync::trakt::bind_token_client_id(token_path, &next)
                    .await
                {
                    Ok(true) => info!(
                        client_id = %next,
                        "trakt legacy token bound to effective client_id"
                    ),
                    Ok(false) => {
                        // A concurrent writer may have bound the token between
                        // the lock-free read above and the locked bind attempt.
                        // Re-read under our flow and invalidate if it conflicts.
                        if legacy_bind_left_conflict(token_path, &next) {
                            debug!(
                                "trakt legacy token became bound to a different client_id; invalidating"
                            );
                            return invalidate_trakt_credentials(
                                state, token_path,
                            )
                            .await;
                        }
                        debug!(
                            "trakt legacy token could not be bound (missing or invalid)"
                        );
                    }
                    Err(e) => {
                        warn!(
                            "cannot bind legacy trakt token to client_id: {e}"
                        )
                    }
                }
                Ok(())
            }
        }
    };
    if unknown_baseline_changed
        && result.is_ok()
        && let Some(dir) = baseline_dir
    {
        let marker_error = clear_trakt_unknown_baseline(dir).err();
        return combine_cleanup_error(marker_error, result);
    }
    result
}

/// Whether the effective Trakt `Client ID` changed between two values.
fn trakt_client_id_changed(previous: &str, next: &str) -> bool {
    previous.trim() != next.trim()
}

/// Combine an optional marker-clear error with a reconciliation result,
/// preserving both messages when both fail.
fn combine_cleanup_error(
    marker_error: Option<String>,
    reconcile: Result<(), String>,
) -> Result<(), String> {
    match (marker_error, reconcile) {
        (None, result) => result,
        (Some(marker), Ok(())) => Err(marker),
        (Some(marker), Err(reconcile)) => Err(format!("{marker}; {reconcile}")),
    }
}

/// Whether clearing a personal Client ID should also blank the persisted
/// `client_secret` (only when this build can fall back to the built-in ID).
fn should_clear_trakt_client_secret(
    new_custom_id: &str,
    has_builtin_client_id: bool,
) -> bool {
    new_custom_id.trim().is_empty() && has_builtin_client_id
}

/// Decision for credential reconciliation after a config patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraktPostSaveAction {
    ExplicitChange,
    Reconcile,
    RecordUnknownBaseline,
}

fn trakt_post_save_action(
    previous_custom_client_id: Option<&str>,
    new_custom_client_id: &str,
    config_existed: bool,
) -> TraktPostSaveAction {
    if previous_custom_client_id.is_some_and(|previous| {
        trakt_client_id_changed(previous, new_custom_client_id)
    }) {
        return TraktPostSaveAction::ExplicitChange;
    }
    if config_existed {
        TraktPostSaveAction::Reconcile
    } else {
        TraktPostSaveAction::RecordUnknownBaseline
    }
}

/// Whether a failed legacy-token bind left behind a token bound to a Client ID
/// that conflicts with `next`.
fn legacy_bind_left_conflict(token_path: &Path, next: &str) -> bool {
    etlp_sync::trakt::token_client_id_at(token_path)
        .is_some_and(|bound| trakt_client_id_changed(&bound, next))
}

/// Delete a token file, treating an absent file as success (test helper).
#[cfg(test)]
fn delete_token_file_at(path: &Path) -> Result<bool, String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}

/// Whether a cached Trakt token file exists on disk.
///
/// Pure `is_file()` probe: no network round-trip, so the UI can render Trakt
/// readiness from `get_config` without triggering a token refresh.
fn trakt_token_file_present() -> bool {
    platform::data_dir()
        .map(|dir| dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME).is_file())
        .unwrap_or(false)
}

/// Locally knowable Trakt connection state.
///
/// This never performs a network request. A revoked refresh token cannot be
/// detected locally; it surfaces as a sync failure instead.
fn trakt_status_for_config(config: &Config) -> String {
    let Some(dir) = platform::data_dir() else {
        return "not_connected".to_owned();
    };
    let Some(effective) = config.trakt.effective_client_id() else {
        return "not_connected".to_owned();
    };
    let path = dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
    etlp_sync::trakt::token_connection_state_at(&path, effective)
        .as_str()
        .to_owned()
}

/// Delete the cached Trakt token at `path`.
///
/// Uses the sync crate's token lock so an in-flight refresh/authorization
/// cannot rewrite a stale token after invalidation.
async fn delete_trakt_token_file_at(path: &Path) -> Result<bool, String> {
    etlp_sync::trakt::remove_token_file(path)
        .await
        .map_err(|e| format!("remove {}: {e}", path.display()))
}

/// Delete the cached Trakt token.
async fn delete_trakt_token_file() -> Result<bool, String> {
    let data_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    let path = data_dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
    delete_trakt_token_file_at(&path).await
}

/// Abort any in-flight device-auth poll and drop the cached token so it can
/// never be refreshed against a different `Client ID`.
async fn invalidate_trakt_credentials(
    state: &GuiState,
    token_path: &Path,
) -> Result<(), String> {
    let _ = cancel_trakt_device_auth_task(state);
    match delete_trakt_token_file_at(token_path).await {
        Ok(true) => {
            info!("trakt token file removed after client_id change");
            Ok(())
        }
        Ok(false) => Ok(()),
        Err(e) => {
            warn!("cannot remove trakt token file: {e}");
            Err(format!("remove cached trakt token: {e}"))
        }
    }
}

/// Start the Trakt Device Code flow: request a code, open the pre-filled
/// activation page, and poll in the background until authorized, cancelled or
/// expired.
///
/// Progress is reported on [`TRAKT_DEVICE_AUTH_STATUS_EVENT`] so the UI can
/// react without polling the command again.
#[tauri::command]
pub async fn start_trakt_device_auth(
    app: tauri::AppHandle,
    state: State<'_, GuiState>,
) -> Result<TraktDeviceAuthStart, String> {
    use tauri::Emitter as _;
    use tauri_plugin_opener::OpenerExt as _;

    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let token_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    let _ = std::fs::create_dir_all(&token_dir);
    let token_path = token_dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);

    // Serialize only the config read + effective-ID/epoch registration with
    // `update_config_field` / `switch_trakt_to_builtin`; never hold
    // `config_lock` across the device-code network request.
    let (mut api, epoch) = {
        let _cfg_guard = state.config_lock.lock().await;
        let config = load_or_default_config(&cfg_dir)?;
        let Some(client_id) = config.trakt.effective_client_id() else {
            return Err("trakt_not_configured".to_owned());
        };
        let api = etlp_sync::TraktApi::new(
            client_id,
            config.trakt.effective_client_secret(),
            &config.trakt.user_name,
            &token_path,
            etlp_sync::TraktApi::DEFAULT_BASE_URL,
            etlp_sync::SyncProxy::new(
                config.dev.proxy_http.clone(),
                config.dev.proxy_https.clone(),
                config.dev.proxy_enabled,
            ),
        )
        .map_err(|e| format!("init trakt client: {e}"))?;
        // Remember which effective Client ID this poll belongs to so any
        // later config reconciliation can cancel it even without a token.
        let _ = note_trakt_effective_client_id(
            &state,
            &effective_trakt_client_id(&config),
        );
        // Only one poll may be live at a time: bump the epoch and abort any
        // previous session before releasing the config lock.
        let epoch = cancel_trakt_device_auth_task(&state);
        (api, epoch)
    };

    let code_resp = match api.request_device_code().await {
        Ok(resp) => resp,
        Err(e) => {
            // The Trakt response body rides along in the message, so an
            // `invalid_client` rejection stays detectable by the UI.
            let message = format!("request trakt device code: {e}");
            warn!(%message, "start_trakt_device_auth failed");
            return Err(message);
        }
    };

    let activation_url = trakt_device_activation_url(
        &code_resp.verification_url,
        &code_resp.user_code,
    );

    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    let expires_at_ms = now_epoch_ms()
        .saturating_add(code_resp.expires_in.saturating_mul(1000));
    {
        // Re-acquire config_lock so a concurrent client_id save cannot land
        // between the epoch check and pending-slot registration.
        let _cfg_guard = state.config_lock.lock().await;
        let mut slot = state
            .trakt_auth_cancel
            .lock()
            .map_err(|e| format!("lock trakt_auth_cancel: {e}"))?;
        if state.trakt_auth_epoch.load(Ordering::Acquire) != epoch {
            info!(
                "start_trakt_device_auth: superseded or cancelled while requesting device code"
            );
            return Err("trakt_auth_cancelled".to_owned());
        }
        *slot = Some(cancel_tx);
        set_trakt_pending_auth(
            &state,
            epoch,
            TraktPendingAuth {
                user_code: code_resp.user_code.clone(),
                verification_url: code_resp.verification_url.clone(),
                activation_url: activation_url.clone(),
                expires_at_ms,
            },
        );
    }

    info!(
        user_code = %code_resp.user_code,
        activation_url = %activation_url,
        "start_trakt_device_auth: opening activation page"
    );
    if let Err(e) = app.opener().open_url(&activation_url, None::<&str>) {
        // A missing browser must not kill the flow: the user code is still
        // returned so the UI can offer it as a copyable fallback.
        warn!("start_trakt_device_auth: cannot open browser: {e}");
    }

    let device_code = code_resp.device_code.clone();
    let interval = code_resp.interval;
    let expires_in = code_resp.expires_in;
    let app_handle = app.clone();
    let token_path_for_task = token_path.clone();
    tauri::async_runtime::spawn(async move {
        use tauri::Manager as _;

        struct PendingAuthGuard {
            app: tauri::AppHandle,
            epoch: u64,
        }
        impl Drop for PendingAuthGuard {
            fn drop(&mut self) {
                clear_trakt_pending_auth_if_epoch(
                    &self.app.state::<GuiState>(),
                    self.epoch,
                );
            }
        }
        let pending_guard = PendingAuthGuard {
            app: app_handle.clone(),
            epoch,
        };

        let epoch_now = |app: &tauri::AppHandle| {
            app.state::<GuiState>()
                .trakt_auth_epoch
                .load(Ordering::Acquire)
        };

        let poll = tokio::select! {
            biased;
            _ = cancel_rx => None,
            outcome = api.poll_device_token(
                &device_code,
                interval,
                expires_in,
            ) => Some(outcome),
        };
        // A newer session (or an explicit cancel) bumped the epoch: stay quiet.
        if epoch_now(&app_handle) != epoch {
            info!("start_trakt_device_auth: poll cancelled");
            return;
        }
        let payload = match poll {
            None => return,
            Some(Ok(token)) => {
                // Fetch the display profile before persisting: a cancel or a
                // newer login during this round-trip must not leave a token
                // from the abandoned session on disk.
                let username =
                    api.get_user_settings().await.ok().map(|p| p.username);
                if epoch_now(&app_handle) != epoch {
                    info!(
                        "start_trakt_device_auth: poll superseded before save"
                    );
                    return;
                }
                match api.save_token(&token).await {
                    Ok(()) => {
                        // Cancellation can land between the epoch check and
                        // the write; remove only the token this session wrote
                        // so a newer session's token is never clobbered.
                        if epoch_now(&app_handle) != epoch {
                            match etlp_sync::trakt::remove_token_if_matches(
                                &token_path_for_task,
                                &token.access_token,
                            )
                            .await
                            {
                                Ok(true) => info!(
                                    "start_trakt_device_auth: removed token written by cancelled session"
                                ),
                                Ok(false) => {}
                                Err(e) => warn!(
                                    "start_trakt_device_auth: cannot remove cancelled token: {e}"
                                ),
                            }
                            info!(
                                "start_trakt_device_auth: cancelled during token save"
                            );
                            return;
                        }
                        info!(
                            connected = username.is_some(),
                            "trakt device authorization completed"
                        );
                        TraktDeviceAuthStatusEvent {
                            status: "authorized".to_owned(),
                            username,
                            error: None,
                            invalid_client: false,
                        }
                    }
                    Err(e) => {
                        let message = format!("save trakt token: {e}");
                        warn!(%message, "trakt device authorization failed");
                        TraktDeviceAuthStatusEvent {
                            status: "error".to_owned(),
                            username: None,
                            error: Some(message),
                            invalid_client: false,
                        }
                    }
                }
            }
            Some(Err(e)) => {
                let message = e.to_string();
                let invalid_client = trakt_error_is_invalid_client(&message);
                let status = trakt_device_failure_status(&e);
                warn!(
                    %status,
                    %message,
                    invalid_client,
                    "trakt device authorization failed"
                );
                TraktDeviceAuthStatusEvent {
                    status: status.to_owned(),
                    username: None,
                    error: Some(message),
                    invalid_client,
                }
            }
        };
        drop(pending_guard);
        if let Err(e) = app_handle.emit(TRAKT_DEVICE_AUTH_STATUS_EVENT, payload)
        {
            warn!("cannot emit trakt device auth status: {e}");
        }
    });

    Ok(TraktDeviceAuthStart {
        user_code: code_resp.user_code,
        verification_url: code_resp.verification_url,
        activation_url,
        expires_in: code_resp.expires_in,
        interval: code_resp.interval,
    })
}

/// Abort an in-flight Trakt device-code poll immediately.
#[tauri::command]
pub fn cancel_trakt_device_auth(
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let _ = cancel_trakt_device_auth_task(&state);
    Ok(())
}

/// Report the locally-known Trakt connection state: built-in vs. custom
/// `Client ID`, whether a locally saved token matches the effective ID, and
/// any active device-code authorization.
///
/// This command never touches the network so the Settings page can render the
/// credential row and login state on the first frame. Account-name lookup is a
/// separate asynchronous command [`fetch_trakt_username`].
#[tauri::command]
pub async fn get_trakt_account_status(
    state: State<'_, GuiState>,
) -> Result<TraktAccountStatus, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    let has_builtin_client_id =
        etlp_config::TraktSection::has_builtin_client_id();
    let using_custom_client_id = config.trakt.using_custom_client_id();
    let has_effective_client_id = config.trakt.effective_client_id().is_some();

    let status = trakt_status_for_config(&config);
    let authorized = matches!(status.as_str(), "connected" | "refresh_pending");

    let pending_auth = active_trakt_pending_auth_at(&state, now_epoch_ms());

    Ok(TraktAccountStatus {
        has_builtin_client_id,
        using_custom_client_id,
        has_effective_client_id,
        authorized,
        status,
        username: None,
        pending_auth,
    })
}

/// Fetch the connected Trakt account name without blocking the initial local
/// status probe. Returns `None` when unauthorized or offline.
#[tauri::command]
pub async fn fetch_trakt_username() -> Result<Option<String>, String> {
    let Some(mut api) = build_trakt_api()? else {
        return Ok(None);
    };
    let has_token = match api.load_token() {
        Ok(has_token) => has_token,
        Err(e) => return Err(format!("{e}")),
    };
    if !has_token {
        return Ok(None);
    }
    match api.ensure_auth().await {
        Ok(true) => Ok(api.get_user_settings().await.ok().map(|p| p.username)),
        Ok(false) => Ok(None),
        Err(e) => {
            debug!("fetch_trakt_username: auth probe failed: {e}");
            Ok(None)
        }
    }
}

/// Switch Trakt to the built-in Kiseki `Client ID`: cancel any active device
/// auth, clear the custom credentials, drop the token minted under the old
/// `Client ID`, and reload the running server config.
#[tauri::command]
pub async fn switch_trakt_to_builtin(
    state: State<'_, GuiState>,
) -> Result<(), String> {
    if !etlp_config::TraktSection::has_builtin_client_id() {
        return Err("trakt_no_builtin_client_id".to_owned());
    }
    let _cfg_guard = state.config_lock.lock().await;
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let path = etlp_config::existing_config_path(&cfg_dir)
        .unwrap_or_else(|| cfg_dir.join("config.toml"));
    if !path.exists() {
        write_default_config(&path)?;
    }

    let _ = cancel_trakt_device_auth_task(&state);
    let empty = serde_json::Value::String(String::new());
    let mut errors: Vec<String> = Vec::new();
    let mut client_id_cleared = false;
    match patch_field(&path, "trakt", "client_id", &empty) {
        Ok(()) => client_id_cleared = true,
        Err(e) => errors.push(format!("clear trakt.client_id: {e}")),
    }
    if let Err(e) = patch_field(&path, "trakt", "client_secret", &empty) {
        errors.push(format!("clear trakt.client_secret: {e}"));
    }
    // The effective Client ID changed whenever client_id was cleared: drop the
    // old token even if clearing client_secret failed and surface any cleanup
    // failure to the caller. Keep the unknown-baseline marker until the token
    // is actually gone, otherwise a later reconcile could adopt an unbound
    // legacy token for the new Client ID.
    if client_id_cleared {
        let token_removed = match delete_trakt_token_file().await {
            Ok(true) => {
                info!("trakt token file removed after switch to built-in");
                true
            }
            Ok(false) => true,
            Err(e) => {
                warn!("cannot remove trakt token file: {e}");
                errors.push(format!("remove cached trakt token: {e}"));
                false
            }
        };
        if token_removed {
            if let Err(e) = clear_trakt_unknown_baseline(&cfg_dir) {
                warn!("{e}");
                errors.push(e);
            }
        } else {
            debug!(
                "unknown Trakt baseline marker retained until old token is removed"
            );
        }
    }
    // Even if one field patch failed, reload the persisted config so the
    // running server, disk config, and cached token stay consistent.
    if let Err(e) = reload_config_locked(&state).await {
        errors.push(format!("reload config: {e}"));
    }
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(())
}

/// Refresh the Bangumi authorization.
///
/// bgm.tv uses a long-lived personal token, so "refresh" means re-validating
/// it; when invalid, the token page is opened. Returns [`AUTH_VALID`] or
/// [`AUTH_OPENED`].
#[tauri::command]
pub async fn refresh_bangumi_auth(
    app: tauri::AppHandle,
) -> Result<String, String> {
    use tauri_plugin_opener::OpenerExt as _;

    let Some(api) = build_bangumi_api()? else {
        return Err(ERR_NOT_CONFIGURED.to_owned());
    };

    match api.verify_token().await {
        Ok(()) => {
            info!("refresh_bangumi_auth: authorization valid");
            Ok(AUTH_VALID.to_owned())
        }
        Err(etlp_sync::SyncError::Unauthorized) => {
            info!("refresh_bangumi_auth: token invalid, opening token page");
            app.opener()
                .open_url(etlp_sync::BangumiApi::TOKEN_PAGE_URL, None::<&str>)
                .map_err(|e| format!("open bangumi token page: {e}"))?;
            Ok(AUTH_OPENED.to_owned())
        }
        Err(e) => Err(format!("bangumi auth check failed: {e}")),
    }
}

/// Test whether the Trakt authorization currently works.
///
/// Returns `true` when a valid (or refreshable) token is present, `false` when
/// interactive re-authorization is required.
#[tauri::command]
pub async fn test_trakt_auth() -> Result<bool, String> {
    let Some(mut api) = build_trakt_api()? else {
        return Err(ERR_NOT_CONFIGURED.to_owned());
    };
    let has_token = match api.load_token() {
        Ok(has_token) => has_token,
        Err(e) => return Err(format!("{e}")),
    };
    if !has_token {
        info!(ok = false, "test_trakt_auth");
        return Ok(false);
    }
    let ok = match api.ensure_auth().await {
        Ok(ok) => ok,
        Err(
            e @ (etlp_sync::SyncError::Io(_) | etlp_sync::SyncError::Json(_)),
        ) => return Err(format!("{e}")),
        Err(e) => {
            warn!(
                "test_trakt_auth: token refresh failed, treating as unauthorized: {e}"
            );
            false
        }
    };
    info!(ok, "test_trakt_auth");
    Ok(ok)
}

/// Test whether the Bangumi access token currently works.
#[tauri::command]
pub async fn test_bangumi_auth() -> Result<bool, String> {
    let Some(api) = build_bangumi_api()? else {
        return Err(ERR_NOT_CONFIGURED.to_owned());
    };
    match api.verify_token().await {
        Ok(()) => {
            info!("test_bangumi_auth: ok");
            Ok(true)
        }
        Err(etlp_sync::SyncError::Unauthorized) => {
            info!("test_bangumi_auth: unauthorized");
            Ok(false)
        }
        Err(e) => Err(format!("bangumi auth check failed: {e}")),
    }
}

/// Outcome of validating explicit Bangumi onboarding credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BangumiCredentialStatus {
    Ok,
    Unauthorized,
    UsernameMismatch,
}

/// Test explicit Bangumi credentials from the onboarding form before saving.
///
/// Uses the current proxy/network settings but never reads or writes the
/// stored username/token. Returns `ok` only when the token is accepted and its
/// `/me` account matches the submitted username/UID; `unauthorized` when the
/// token is rejected, `username_mismatch` when the token belongs to another
/// account.
#[tauri::command]
pub async fn test_bangumi_credentials(
    username: String,
    token: String,
) -> Result<BangumiCredentialStatus, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    let Some(api) =
        build_bangumi_api_with_credentials(&config, &username, &token)?
    else {
        return Ok(BangumiCredentialStatus::Unauthorized);
    };
    match api.verify_token_for_user(&username).await {
        Ok(true) => {
            info!("test_bangumi_credentials: ok");
            Ok(BangumiCredentialStatus::Ok)
        }
        Ok(false) => {
            info!("test_bangumi_credentials: username mismatch");
            Ok(BangumiCredentialStatus::UsernameMismatch)
        }
        Err(etlp_sync::SyncError::Unauthorized) => {
            info!("test_bangumi_credentials: unauthorized");
            Ok(BangumiCredentialStatus::Unauthorized)
        }
        Err(e) => Err(format!("bangumi auth check failed: {e}")),
    }
}

// ── Sync diagnostics ──────────────────────────────────────────────────────────

/// Maximum number of `bangumi:` log lines embedded in a diagnostic report.
const DIAGNOSTIC_LOG_MAX_LINES: usize = 40;

/// Fallback number of `bangumi:` lines used when the log carries no parseable
/// timestamps at all (so no time window can be applied).
const DIAGNOSTIC_LOG_FALLBACK_LINES: usize = 20;

/// Tail of the app log scanned when assembling a diagnostic report.
const DIAGNOSTIC_LOG_TAIL_LINES: usize = 2_000;

/// Milliseconds before the diagnostic timestamp kept in the log excerpt.
const DIAGNOSTIC_LOG_WINDOW_BEFORE_MS: i64 = 30_000;

/// Milliseconds after the diagnostic timestamp kept in the log excerpt.
const DIAGNOSTIC_LOG_WINDOW_AFTER_MS: i64 = 15_000;

/// Placeholder rendered when the media server reported no TMDB id.
const DIAGNOSTIC_MISSING_TMDB_ID: &str = "缺失";

/// Extract the Unix-millisecond timestamp from the leading timestamp of a
/// `kiseki.log` line, or `None` when the line has no parseable timestamp.
fn parse_log_timestamp_ms(line: &str) -> Option<i64> {
    const FORMATS: &[&str] = &[
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%d %H:%M:%S%:z",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
    ];
    let trimmed = line.trim_start();
    // A timestamp spans at most the first two whitespace-delimited tokens
    // (date + time); probe every prefix boundary, longest first.
    let mut boundaries: Vec<usize> = trimmed
        .char_indices()
        .filter(|(_, ch)| ch.is_whitespace())
        .map(|(idx, _)| idx)
        .take(3)
        .collect();
    boundaries.push(trimmed.len());
    for end in boundaries.into_iter().rev() {
        let Some(prefix) = trimmed.get(..end) else {
            continue;
        };
        for format in FORMATS {
            if let Ok(parsed) = chrono::DateTime::parse_from_str(prefix, format)
            {
                return Some(parsed.timestamp_millis());
            }
        }
    }
    None
}

/// Extract `host[:port]` from the configured proxy URLs so the masker can
/// redact it wherever it appears.
fn proxy_netloc(config: &Config) -> String {
    for candidate in [
        config.dev.proxy_http.as_deref(),
        config.dev.proxy_https.as_deref(),
    ] {
        let Some(raw) = candidate else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let without_scheme = trimmed
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(trimmed);
        let authority = without_scheme
            .split(['/', '?', '#'])
            .next()
            .unwrap_or(without_scheme);
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, host)| host)
            .unwrap_or(authority);
        if !host_port.is_empty() {
            return host_port.to_owned();
        }
    }
    String::new()
}

/// Extract a complete host literal from an `enable_host` keyword (stripping a
/// numeric port or IPv6 brackets). Partial keywords (`emby`, `192.168.1`) and
/// arbitrary single labels return `None` so they are applied only after the
/// structured host/IP rules.
fn complete_host_keyword(token: &str) -> Option<&str> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        if !tail.is_empty() && !tail.starts_with(':') {
            return None;
        }
        return host.parse::<std::net::Ipv6Addr>().ok().map(|_| host);
    }
    let host = if trimmed.matches(':').count() == 1 {
        if let Some((h, p)) = trimmed.split_once(':')
            && !h.is_empty()
            && !p.is_empty()
            && p.chars().all(|c| c.is_ascii_digit())
        {
            h
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    if host.parse::<std::net::Ipv4Addr>().is_ok()
        || host.parse::<std::net::Ipv6Addr>().is_ok()
    {
        return Some(host);
    }
    let labels: Vec<&str> = host.split('.').collect();
    let hostname_like = labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        && labels
            .iter()
            .any(|label| label.chars().any(|c| !c.is_ascii_digit()));
    if hostname_like { Some(host) } else { None }
}

/// Build the masking pipeline applied to every diagnostic excerpt.
///
/// Masking is **forced on**: the report is meant to be pasted into a public
/// issue, so `dev.mix_log = false` must never weaken the redaction.
fn diagnostic_masker(config: &Config) -> etlp_logging::Masker {
    let tmdb_key = config.tmdb.api_key.as_deref().unwrap_or("").trim();
    let masker = etlp_logging::Masker::new(true);
    masker.set_request(tmdb_key, &proxy_netloc(config));
    masker.set_users(&[
        config.bangumi.username.trim(),
        config.trakt.user_name.trim(),
    ]);
    for secret in [
        config.bangumi.access_token.trim(),
        config.trakt.client_id.trim(),
        config.trakt.client_secret.trim(),
        config.trakt.effective_client_id().unwrap_or("").trim(),
        tmdb_key,
        config.dev.proxy_http.as_deref().unwrap_or("").trim(),
        config.dev.proxy_https.as_deref().unwrap_or("").trim(),
        config.dev.http_server_token.as_deref().unwrap_or("").trim(),
    ] {
        masker.add_user(secret);
    }
    // `enable_host` keywords name the user's private media-server hosts. `.`
    // is the "every host" wildcard and must stay readable, and 1-2 character
    // fragments would redact harmless text, so only real host tokens register.
    for raw in [
        config.bangumi.enable_host.as_str(),
        config.trakt.enable_host.as_str(),
    ] {
        for token in raw.split([',', ' ', '\t', '\n', '\r']) {
            let token = token.trim();
            if token.is_empty() || token == "." {
                continue;
            }
            if token.len() < 3 && !token.contains('.') && !token.contains(':') {
                continue;
            }
            // Loopback keywords identify no private host and stay readable.
            let lowered = token.to_ascii_lowercase();
            if matches!(
                lowered.as_str(),
                "localhost" | "127.0.0.1" | "::1" | "[::1]"
            ) {
                continue;
            }
            if let Some(host) = complete_host_keyword(token) {
                // Full hosts are replaced before structured rules so the host
                // is hidden entirely (no half-masked prefix left behind).
                masker.add_host(host);
            } else {
                // Partial keywords and single labels run after structured
                // rules so they cannot mask a prefix of a longer host/IP.
                masker.add_user(token);
            }
        }
    }
    masker
}

/// Select the `bangumi:` log lines around `diag.timestamp_ms`.
///
/// Returns `(lines, used_fallback)`. When the record has a timestamp and the
/// available logs carry parseable timestamps but none fall inside the record's
/// time window, the excerpt stays empty instead of pasting the newest
/// `bangumi:` lines — those would describe an unrelated anime and mislead the
/// bug report. A missing record timestamp (`timestamp_ms == 0`) or logs with
/// no parseable timestamps at all falls back to the most recent `bangumi:`
/// lines, and the caller labels that case explicitly.
#[cfg(test)]
fn select_diagnostic_log_lines(
    diag: &etlp_server::BangumiSyncDiagnostic,
    lines: &[String],
) -> (Vec<String>, bool) {
    let bangumi_lines: Vec<&String> = lines
        .iter()
        .filter(|line| line.to_ascii_lowercase().contains("bangumi:"))
        .collect();
    if bangumi_lines.is_empty() {
        return (Vec::new(), false);
    }

    let windowed: Vec<&String> = if diag.timestamp_ms == 0 {
        Vec::new()
    } else {
        let anchor = i64::try_from(diag.timestamp_ms).unwrap_or(i64::MAX);
        let low = anchor.saturating_sub(DIAGNOSTIC_LOG_WINDOW_BEFORE_MS);
        let high = anchor.saturating_add(DIAGNOSTIC_LOG_WINDOW_AFTER_MS);
        bangumi_lines
            .iter()
            .copied()
            .filter(|line| {
                parse_log_timestamp_ms(line)
                    .is_some_and(|ts| ts >= low && ts <= high)
            })
            .collect()
    };

    if !windowed.is_empty() {
        let start = windowed.len().saturating_sub(DIAGNOSTIC_LOG_MAX_LINES);
        let selected = windowed.get(start..).unwrap_or(&[]);
        return (selected.iter().map(|line| (*line).clone()).collect(), false);
    }

    // No line matched the window. With a real record timestamp and timestamped
    // logs the record simply has no matching excerpt, so return nothing.
    let has_timestamps = bangumi_lines
        .iter()
        .any(|line| parse_log_timestamp_ms(line).is_some());
    if diag.timestamp_ms != 0 && has_timestamps {
        return (Vec::new(), false);
    }

    let start = bangumi_lines
        .len()
        .saturating_sub(DIAGNOSTIC_LOG_FALLBACK_LINES);
    let selected = bangumi_lines.get(start..).unwrap_or(&[]);
    (selected.iter().map(|line| (*line).clone()).collect(), true)
}

/// Path of the `index`-th rotated log file (same naming scheme as
/// `etlp_logging`'s rotating writer: `.1`, `.2`, …; index 0 is the base file).
fn rotated_log_path(base: &Path, index: usize) -> PathBuf {
    if index == 0 {
        return base.to_path_buf();
    }
    let mut name = base.as_os_str().to_owned();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

/// Existing log files newest-first (`kiseki.log`, `kiseki.log.1`, …), capped
/// by the configured rotation count.
fn diagnostic_log_files(base: &Path, max_files: usize) -> Vec<PathBuf> {
    let max_files = etlp_logging::LogRotation::from_mb(
        etlp_logging::DEFAULT_MAX_SIZE_MB,
        max_files,
    )
    .max_files;
    (0..max_files)
        .map(|index| rotated_log_path(base, index))
        .filter(|path| path.is_file())
        .collect()
}

/// Best-effort first/last timestamp of a log file for skipping files whose
/// entire range lies outside the diagnostic window.
fn log_file_timestamp_bounds(path: &Path) -> (Option<i64>, Option<i64>) {
    let Ok(file) = std::fs::File::open(path) else {
        return (None, None);
    };
    let mut reader = std::io::BufReader::new(file);
    let mut first_line = String::new();
    let first =
        if std::io::BufRead::read_line(&mut reader, &mut first_line).is_ok() {
            parse_log_timestamp_ms(first_line.trim_end())
        } else {
            None
        };
    let last = std::fs::metadata(path)
        .ok()
        .and_then(|m| read_lines_before(path, m.len(), 1).ok())
        .and_then(|(_, lines, _)| lines.last().cloned())
        .and_then(|line| parse_log_timestamp_ms(&line));
    (first, last)
}

/// Collect the newest `max_lines` `bangumi:` lines across rotated files
/// (newest-first input), returned in chronological order.
fn collect_recent_bangumi_lines(
    files_newest_first: &[PathBuf],
    max_lines: usize,
) -> Vec<String> {
    let mut picked_newest_first: Vec<String> = Vec::new();
    for path in files_newest_first {
        let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else {
            continue;
        };
        let Ok((_, lines, _)) =
            read_lines_before(path, len, DIAGNOSTIC_LOG_TAIL_LINES)
        else {
            continue;
        };
        for line in lines.iter().rev() {
            if line.to_ascii_lowercase().contains("bangumi:") {
                picked_newest_first.push(line.clone());
                if picked_newest_first.len() >= max_lines {
                    break;
                }
            }
        }
        if picked_newest_first.len() >= max_lines {
            break;
        }
    }
    picked_newest_first.reverse();
    picked_newest_first
}

/// Streaming twin of [`select_diagnostic_log_lines`] over the active log plus
/// its rotated siblings. Files are scanned oldest→newest so the time window
/// can span a rotation boundary; timestamp-less logs fall back to the newest
/// `bangumi:` lines with the fallback flag set.
fn select_diagnostic_log_files(
    diag: &etlp_server::BangumiSyncDiagnostic,
    files_newest_first: &[PathBuf],
) -> (Vec<String>, bool) {
    if files_newest_first.is_empty() {
        return (Vec::new(), false);
    }
    if diag.timestamp_ms == 0 {
        let picked = collect_recent_bangumi_lines(
            files_newest_first,
            DIAGNOSTIC_LOG_FALLBACK_LINES,
        );
        let used_fallback = !picked.is_empty();
        return (picked, used_fallback);
    }

    let anchor = i64::try_from(diag.timestamp_ms).unwrap_or(i64::MAX);
    let low = anchor.saturating_sub(DIAGNOSTIC_LOG_WINDOW_BEFORE_MS);
    let high = anchor.saturating_add(DIAGNOSTIC_LOG_WINDOW_AFTER_MS);
    let mut windowed: VecDeque<String> = VecDeque::new();
    let mut has_timestamped_log = false;

    // Scan newest→oldest from each file's tail so a recent record only touches
    // the last few chunks instead of linear-scanning a 50–200 MB active log.
    for path in files_newest_first {
        let (first_ts, last_ts) = log_file_timestamp_bounds(path);
        if first_ts.is_some() || last_ts.is_some() {
            has_timestamped_log = true;
        }
        if first_ts.is_some_and(|ts| ts > high) {
            continue;
        }
        if last_ts.is_some_and(|ts| ts < low) {
            break;
        }
        if scan_log_file_window_backwards(
            path,
            low,
            high,
            &mut windowed,
            &mut has_timestamped_log,
        ) {
            break;
        }
    }

    if !windowed.is_empty() {
        return (windowed.into_iter().collect(), false);
    }
    if has_timestamped_log {
        return (Vec::new(), false);
    }
    let picked = collect_recent_bangumi_lines(
        files_newest_first,
        DIAGNOSTIC_LOG_FALLBACK_LINES,
    );
    let used_fallback = !picked.is_empty();
    (picked, used_fallback)
}

/// Scan one log file backwards in `read_lines_before` chunks, pushing matched
/// `bangumi:` lines in the window to the front of `windowed` (chronological
/// order, capped to the newest `DIAGNOSTIC_LOG_MAX_LINES`). Returns `true`
/// once a timestamp older than `low` is observed so callers can stop scanning
/// even older files.
fn scan_log_file_window_backwards(
    path: &Path,
    low: i64,
    high: i64,
    windowed: &mut VecDeque<String>,
    has_timestamped_log: &mut bool,
) -> bool {
    let Ok(mut end) = std::fs::metadata(path).map(|m| m.len()) else {
        return false;
    };
    let mut reached_before_window = false;
    while end > 0 {
        let Ok((start, lines, _)) =
            read_lines_before(path, end, DIAGNOSTIC_LOG_TAIL_LINES)
        else {
            break;
        };
        if lines.is_empty() {
            break;
        }
        for line in lines.iter().rev() {
            let Some(ts) = parse_log_timestamp_ms(line) else {
                continue;
            };
            *has_timestamped_log = true;
            if ts > high {
                continue;
            }
            if ts < low {
                reached_before_window = true;
                break;
            }
            if line.to_ascii_lowercase().contains("bangumi:")
                && windowed.len() < DIAGNOSTIC_LOG_MAX_LINES
            {
                windowed.push_front(line.clone());
            }
        }
        if reached_before_window || start == 0 {
            break;
        }
        end = start;
    }
    reached_before_window
}

/// Normalize an optional diagnostic value to a trimmed, non-empty string.
fn diagnostic_value(value: Option<&str>) -> &str {
    value.map(str::trim).unwrap_or("")
}

/// Escape Markdown inline punctuation in diagnostic values so user-controlled
/// media titles cannot inject links, emphasis, or raw HTML into a report
/// pasted into a public issue. Newlines collapse to spaces for single-line
/// fields.
fn escape_markdown_inline(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for ch in value.chars() {
        match ch {
            '\r' | '\n' => out.push(' '),
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Escape free-form multi-line diagnostic text while preventing lines from
/// becoming blockquotes, headings, or list markers.
fn escape_markdown_block(value: &str) -> String {
    value
        .split('\n')
        .map(|raw_line| {
            let line = raw_line.trim_end_matches('\r');
            let leading = line.len() - line.trim_start().len();
            let trimmed = line.trim_start();
            let ordered_marker = {
                let digits =
                    trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
                digits > 0
                    && matches!(
                        trimmed.chars().nth(digits),
                        Some('.') | Some(')')
                    )
            };
            // CommonMark setext headings / thematic breaks (`---`, `===`) and
            // plain rule lines must not inject block structure into the report.
            let setext_or_rule = !trimmed.is_empty()
                && (trimmed.chars().all(|c| c == '-')
                    || trimmed.chars().all(|c| c == '='));
            let mut escaped = escape_markdown_inline(line);
            if trimmed.starts_with('#')
                || trimmed.starts_with("- ")
                || trimmed.starts_with("+ ")
                || ordered_marker
                || setext_or_rule
            {
                escaped.insert(leading, '\\');
            }
            escaped
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Choose a backtick fence longer than any backtick run in `content`, so a
/// log line containing triple backticks cannot close the code block early.
fn markdown_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut current = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            max_run = max_run.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(max_run.saturating_add(1).max(3))
}

/// Source of `bangumi:` log lines for
/// [`build_diagnostic_markdown_with_source`].
enum DiagnosticLogSource<'a> {
    #[cfg(test)]
    Lines(&'a [String]),
    Files(&'a [PathBuf]),
}

/// Render the diagnostic Markdown for the record selected by `record_id`, or
/// the newest record carrying a diagnostic when `None`.
///
/// Every log line and free-form reason passes through the forced masking
/// pipeline, independent of `dev.mix_log`.
fn build_diagnostic_markdown_with_source(
    config: &Config,
    records: &[etlp_server::SyncRecord],
    record_id: Option<u64>,
    log_source: DiagnosticLogSource<'_>,
) -> Result<String, String> {
    let record = match record_id {
        Some(id) => {
            let Some(found) = records.iter().find(|r| r.id == id) else {
                return Err(format!("record_not_found:{id}"));
            };
            if found.bangumi_diagnostic.is_none() {
                return Err("record_has_no_diagnostic".to_owned());
            }
            found
        }
        None => records
            .iter()
            .find(|r| r.bangumi_diagnostic.is_some())
            .ok_or_else(|| "no_diagnostic_record".to_owned())?,
    };
    let Some(diag) = record.bangumi_diagnostic.as_ref() else {
        return Err("no_diagnostic_record".to_owned());
    };

    let masker = diagnostic_masker(config);
    let media_type = if diag.media_type.trim().is_empty() {
        if record.is_movie { "movie" } else { "episode" }
    } else {
        diag.media_type.trim()
    };
    let media_type = escape_markdown_inline(media_type);
    let episodes = if diag.episodes.is_empty() {
        "-".to_owned()
    } else {
        diag.episodes
            .iter()
            .map(|ep| format!("E{ep}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let season = diag
        .season_number
        .map(|s| s.to_string())
        .unwrap_or_else(|| "-".to_owned());
    let tmdb_id =
        escape_markdown_inline(diagnostic_value(diag.tmdb_id.as_deref()));
    let series_name = escape_markdown_inline(diag.series_name.trim());
    let original_title = diag
        .original_title
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(escape_markdown_inline);

    let mut lines: Vec<String> = Vec::new();
    lines.push("### Kiseki 同步诊断 / Sync Diagnostic".to_owned());
    lines.push(String::new());
    lines.push(format!("- 媒体名称 / Series: {series_name}"));
    if let Some(original) = original_title {
        lines.push(format!("- 原始标题 / Original title: {original}"));
    }
    lines.push(format!("- 媒体类型 / Media type: {media_type}"));
    lines.push(format!("- 季 / Season: {season}"));
    lines.push(format!("- 集 / Episodes: {episodes}"));
    if tmdb_id.is_empty() {
        lines.push(format!("- Emby TMDB ID: {DIAGNOSTIC_MISSING_TMDB_ID}"));
    } else {
        lines.push(format!("- Emby TMDB ID: {tmdb_id}"));
    }
    lines.push(format!(
        "- Emby 剧集首播日 / Series premiere: {}",
        escape_markdown_inline(or_placeholder(diagnostic_value(
            diag.emby_series_premiere.as_deref()
        )))
    ));
    lines.push(format!(
        "- Emby 本集播出日 / Episode air date: {}",
        escape_markdown_inline(or_placeholder(diagnostic_value(
            diag.emby_episode_air_date.as_deref()
        )))
    ));
    if let Some(value) = diag
        .tmdb_series_premiere
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        lines.push(format!(
            "- TMDB 剧集首播日 / Series premiere: {}",
            escape_markdown_inline(value)
        ));
    }
    if let Some(value) = diag
        .tmdb_episode_air_date
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        lines.push(format!(
            "- TMDB 本集播出日 / Episode air date: {}",
            escape_markdown_inline(value)
        ));
    }
    if diag.timestamp_ms > 0
        && let Ok(ms) = i64::try_from(diag.timestamp_ms)
        && let Some(dt) = chrono::DateTime::from_timestamp_millis(ms)
    {
        lines.push(format!(
            "- 记录时间 / Recorded at: {}",
            dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S")
        ));
    }

    lines.push(String::new());
    lines.push("#### [bangumi] 配置上下文".to_owned());
    lines.push(format!(
        "- date_preference: {}",
        escape_markdown_inline(or_placeholder(diag.date_preference.trim()))
    ));
    lines.push(format!(
        "- genres: {}",
        escape_markdown_inline(or_placeholder(diag.genres.trim()))
    ));
    lines.push(format!(
        "- title_search_fallback: {}",
        diag.title_search_fallback
    ));
    lines.push(format!(
        "- history_follow_media_server: {}",
        diag.history_follow_media_server
    ));
    lines.push(format!("- subject_map_hit: {}", diag.subject_map_hit));

    lines.push(String::new());
    lines.push("#### 失败 / 未命中原因".to_owned());
    let reason = masker.mask(diag.reason.trim());
    if reason.is_empty() {
        lines.push("- (未记录原因 / no reason recorded)".to_owned());
    } else {
        lines.push(escape_markdown_block(reason.trim()));
    }

    lines.push(String::new());
    lines.push("#### kiseki.log 日志片段 (`bangumi:`)".to_owned());
    let (excerpt, used_fallback) = match log_source {
        #[cfg(test)]
        DiagnosticLogSource::Lines(lines) => {
            select_diagnostic_log_lines(diag, lines)
        }
        DiagnosticLogSource::Files(files) => {
            select_diagnostic_log_files(diag, files)
        }
    };
    let mut log_body: Vec<String> = Vec::new();
    if excerpt.is_empty() {
        log_body.push(
            "(未找到匹配时间窗的 bangumi: 日志 / no bangumi: log lines in the record window)"
                .to_owned(),
        );
    } else {
        if used_fallback {
            log_body.push(
                "(记录或日志缺少可用时间戳，以下为最近的 bangumi: 日志，可能包含与本次同步无关的内容 / record or log timestamps unavailable: showing the most recent bangumi: lines, which may be unrelated to this record)"
                    .to_owned(),
            );
        }
        for line in excerpt {
            log_body.push(masker.mask(&line));
        }
    }
    let log_content = log_body.join("\n");
    let fence = markdown_fence(&log_content);
    lines.push(format!("{fence}text"));
    lines.push(log_content);
    lines.push(fence);

    Ok(lines.join("\n"))
}

/// Test-facing wrapper that feeds in-memory log lines through the same Markdown
/// renderer used by the Tauri command's streaming rotated-file source.
#[cfg(test)]
fn build_diagnostic_markdown(
    config: &Config,
    records: &[etlp_server::SyncRecord],
    record_id: Option<u64>,
    log_lines: &[String],
) -> Result<String, String> {
    build_diagnostic_markdown_with_source(
        config,
        records,
        record_id,
        DiagnosticLogSource::Lines(log_lines),
    )
}

/// Render `value` or an em dash placeholder when it is empty.
fn or_placeholder(value: &str) -> &str {
    if value.is_empty() { "-" } else { value }
}

/// Build a sanitized Markdown diagnostic report for one recent sync record.
///
/// With `record_id = None` the newest record carrying a Bangumi diagnostic is
/// used (the Logs-page "copy latest failure" entry point).
#[tauri::command]
pub async fn build_sync_diagnostic_markdown(
    state: State<'_, GuiState>,
    record_id: Option<u64>,
) -> Result<String, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    let records: Vec<etlp_server::SyncRecord> = state
        .sync_history
        .lock()
        .map(|buf| buf.iter().cloned().collect())
        .unwrap_or_default();
    let log_files = resolve_log_path(&state, None)
        .map(|base| diagnostic_log_files(&base, config.dev.log_max_files))
        .unwrap_or_default();
    build_diagnostic_markdown_with_source(
        &config,
        &records,
        record_id,
        DiagnosticLogSource::Files(&log_files),
    )
}

// ── First-run onboarding & player detection ───────────────────────────────────

/// Onboarding gate consumed by the frontend on mount.
#[derive(Debug, Clone, serde::Serialize)]
pub struct OnboardingState {
    pub should_show: bool,
    pub onboarding_completed: bool,
    pub has_player_configured: bool,
}

/// A locally detected media player executable.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct DetectedPlayer {
    pub player_type: String,
    pub name: String,
    pub path: String,
    pub recommended: bool,
}

/// Derive the onboarding gate from a loaded config.
///
/// Users upgrading from a previous version already have `player.exe` configured,
/// so `should_show` is naturally `false` for them even though their
/// `onboarding_completed` flag is absent.
fn onboarding_state_from_config(config: &Config) -> OnboardingState {
    let has_player_configured = !config
        .dev
        .player_path
        .as_deref()
        .unwrap_or("")
        .trim()
        .is_empty();
    let onboarding_completed = config.gui.onboarding_completed;
    OnboardingState {
        should_show: !onboarding_completed && !has_player_configured,
        onboarding_completed,
        has_player_configured,
    }
}

/// Whether the config file on disk explicitly declares `[gui].onboarding_completed`.
///
/// Older releases never wrote this key, so an existing `config.toml` that lacks
/// it belongs to an upgrading user (even when `player_path` is empty because
/// `mpv` is resolved from `PATH`) and must never trigger first-run onboarding.
fn config_has_explicit_onboarding_key(path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let Ok(doc) = content.parse::<toml_edit::DocumentMut>() else {
        return false;
    };
    doc.get("gui")
        .and_then(|gui| gui.get("onboarding_completed"))
        .is_some()
}

/// Derive the onboarding gate from a config directory and its loaded config.
fn resolve_onboarding_state(
    existing_config: Option<&Path>,
    config: &Config,
) -> OnboardingState {
    let mut state = onboarding_state_from_config(config);
    if let Some(path) = existing_config
        && !config_has_explicit_onboarding_key(path)
    {
        state.should_show = false;
    }
    state
}

/// Report whether the first-run onboarding should be shown.
#[tauri::command]
pub async fn get_onboarding_state(
    state: State<'_, GuiState>,
) -> Result<OnboardingState, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let existing = etlp_config::existing_config_path(&cfg_dir);
    let config = load_config_for_read(&state, &cfg_dir).await?;
    Ok(resolve_onboarding_state(existing.as_deref(), &config))
}

/// Mark the first-run onboarding as completed (or skipped).
#[tauri::command]
pub async fn complete_onboarding(
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let _cfg_guard = state.config_lock.lock().await;
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let path = etlp_config::existing_config_path(&cfg_dir)
        .unwrap_or_else(|| cfg_dir.join("config.toml"));
    if !path.exists() {
        let (_config, cleanup) =
            load_or_create_config_with_state(&state, &cfg_dir).await?;
        if let Some(e) = cleanup {
            return Err(e);
        }
    }
    patch_field(
        &path,
        "gui",
        "onboarding_completed",
        &serde_json::Value::Bool(true),
    )
}

/// Detection spec for one player: canonical `player_type`, display name,
/// whether it is recommended on this platform, the bare executable names looked
/// up on `PATH`, and the absolute install locations probed on disk.
#[derive(Debug, Clone)]
struct PlayerCandidateSpec {
    player_type: &'static str,
    name: &'static str,
    recommended: bool,
    exe_names: &'static [&'static str],
    paths: Vec<PathBuf>,
}

/// Candidate install locations for mpv (Scoop / Chocolatey / Program Files /
/// Homebrew / distro packages). No external process is ever spawned.
fn mpv_install_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(home) = dirs::home_dir() {
            out.push(
                home.join("scoop")
                    .join("apps")
                    .join("mpv")
                    .join("current")
                    .join("mpv.exe"),
            );
            out.push(home.join("scoop").join("shims").join("mpv.exe"));
        }
        out.push(PathBuf::from(r"D:\Scoop\apps\mpv\current\mpv.exe"));
        out.push(PathBuf::from(r"D:\Scoop\shims\mpv.exe"));
        out.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\mpv.exe"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            out.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("mpv")
                    .join("mpv.exe"),
            );
        }
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                let base = PathBuf::from(dir);
                out.push(base.join("mpv").join("mpv.exe"));
                out.push(base.join("mpv.net").join("mpvnet.exe"));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        out.push(PathBuf::from("/Applications/mpv.app/Contents/MacOS/mpv"));
        out.push(PathBuf::from("/opt/homebrew/bin/mpv"));
        out.push(PathBuf::from("/usr/local/bin/mpv"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        out.push(PathBuf::from("/usr/bin/mpv"));
        out.push(PathBuf::from("/usr/local/bin/mpv"));
        out.push(PathBuf::from("/snap/bin/mpv"));
        out.push(PathBuf::from("/var/lib/flatpak/exports/bin/io.mpv.Mpv"));
    }
    out
}

/// Candidate install locations for IINA (macOS only).
fn iina_install_paths() -> Vec<PathBuf> {
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
    #[cfg(target_os = "macos")]
    {
        let mut out = Vec::new();
        out.push(PathBuf::from(
            "/Applications/IINA.app/Contents/MacOS/iina-cli",
        ));
        out.push(PathBuf::from("/Applications/IINA.app/Contents/MacOS/IINA"));
        if let Some(home) = dirs::home_dir() {
            out.push(
                home.join("Applications")
                    .join("IINA.app")
                    .join("Contents")
                    .join("MacOS")
                    .join("iina-cli"),
            );
        }
        out
    }
}

/// Candidate install locations for VLC.
fn vlc_install_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                out.push(
                    PathBuf::from(dir)
                        .join("VideoLAN")
                        .join("VLC")
                        .join("vlc.exe"),
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        out.push(PathBuf::from("/Applications/VLC.app/Contents/MacOS/VLC"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        out.push(PathBuf::from("/usr/bin/vlc"));
        out.push(PathBuf::from("/usr/local/bin/vlc"));
        out.push(PathBuf::from("/snap/bin/vlc"));
    }
    out
}

/// Candidate install locations for PotPlayer (Windows only).
fn potplayer_install_paths() -> Vec<PathBuf> {
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
    #[cfg(target_os = "windows")]
    {
        let mut out = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                let base = PathBuf::from(dir).join("PotPlayer");
                out.push(base.join("PotPlayerMini64.exe"));
                out.push(base.join("PotPlayerMini.exe"));
            }
        }
        out
    }
}

/// Candidate install locations for MPC-HC (Windows only).
fn mpc_install_paths() -> Vec<PathBuf> {
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
    #[cfg(target_os = "windows")]
    {
        let mut out = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                let base = PathBuf::from(dir).join("MPC-HC");
                out.push(base.join("mpc-hc64.exe"));
                out.push(base.join("mpc-hc.exe"));
            }
        }
        out
    }
}

/// Candidate install locations for 弹弹Play (DandanPlay, Windows only).
fn dandanplay_install_paths() -> Vec<PathBuf> {
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
    #[cfg(target_os = "windows")]
    {
        let mut out = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                let base = PathBuf::from(dir);
                out.push(base.join("DandanPlay").join("dandanplay.exe"));
                out.push(base.join("ddplay").join("ddplay.exe"));
            }
        }
        out
    }
}

/// Build the ordered detection specs: `mpv` first (recommended everywhere),
/// then macOS `IINA` (also recommended there), then the fallback players.
fn player_candidate_specs() -> Vec<PlayerCandidateSpec> {
    let windows = cfg!(target_os = "windows");
    let macos = cfg!(target_os = "macos");
    vec![
        PlayerCandidateSpec {
            player_type: "mpv",
            name: "mpv",
            recommended: true,
            exe_names: if windows {
                &["mpv.exe", "mpv", "mpvnet.exe", "mpvnet"]
            } else {
                &["mpv"]
            },
            paths: mpv_install_paths(),
        },
        PlayerCandidateSpec {
            player_type: "iina",
            name: "IINA",
            recommended: macos,
            exe_names: &["iina-cli", "iina"],
            paths: iina_install_paths(),
        },
        PlayerCandidateSpec {
            player_type: "vlc",
            name: "VLC",
            recommended: false,
            exe_names: if windows {
                &["vlc.exe", "vlc"]
            } else {
                &["vlc"]
            },
            paths: vlc_install_paths(),
        },
        PlayerCandidateSpec {
            player_type: "potplayer",
            name: "PotPlayer",
            recommended: false,
            exe_names: &["PotPlayerMini64.exe", "PotPlayerMini.exe"],
            paths: potplayer_install_paths(),
        },
        PlayerCandidateSpec {
            // Matches the `[emby].player` option value the Settings page offers.
            player_type: "mpc-hc",
            name: "MPC-HC",
            recommended: false,
            exe_names: &["mpc-hc64.exe", "mpc-hc.exe"],
            paths: mpc_install_paths(),
        },
        PlayerCandidateSpec {
            player_type: "dandanplay",
            name: "弹弹Play",
            recommended: false,
            exe_names: &["dandanplay.exe", "ddplay.exe"],
            paths: dandanplay_install_paths(),
        },
    ]
}

/// Normalize a player path for de-duplication: resolve symlinks when possible,
/// unify separators, and case-fold on Windows.
fn normalize_player_path(path: &Path) -> String {
    let resolved =
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let unified = resolved.to_string_lossy().replace('\\', "/");
    if cfg!(target_os = "windows") {
        unified.to_lowercase()
    } else {
        unified
    }
}

/// First existing executable for `spec`: `PATH` lookups first, then the
/// platform install locations.
fn first_existing_player_path(
    spec: &PlayerCandidateSpec,
    path_dirs: &[PathBuf],
) -> Option<PathBuf> {
    for name in spec.exe_names {
        for dir in path_dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    spec.paths.iter().find(|path| path.is_file()).cloned()
}

/// Scan `path_dirs` for bare executable names and probe each spec's absolute
/// install locations, returning matches de-duplicated by normalized path with
/// recommended players first.
fn scan_player_candidates(
    path_dirs: &[PathBuf],
    specs: &[PlayerCandidateSpec],
) -> Vec<DetectedPlayer> {
    let mut seen: Vec<String> = Vec::new();
    let mut found: Vec<DetectedPlayer> = Vec::new();
    for spec in specs {
        let Some(path) = first_existing_player_path(spec, path_dirs) else {
            continue;
        };
        let key = normalize_player_path(&path);
        if seen.iter().any(|entry| entry == &key) {
            continue;
        }
        seen.push(key);
        found.push(DetectedPlayer {
            player_type: spec.player_type.to_owned(),
            name: spec.name.to_owned(),
            path: path.to_string_lossy().into_owned(),
            recommended: spec.recommended,
        });
    }
    found.sort_by_key(|player| std::cmp::Reverse(player.recommended));
    found
}

/// Detect locally installed media players.
///
/// Read-only filesystem and `PATH` probes only — no external process is ever
/// spawned, so the scan stays in the millisecond range.
#[tauri::command]
pub fn detect_players() -> Vec<DetectedPlayer> {
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|raw| std::env::split_paths(&raw).collect())
        .unwrap_or_default();
    scan_player_candidates(&path_dirs, &player_candidate_specs())
}

// ── Logs ───────────────────────────────────────────────────────────────────────

/// Resolve the log path to read: an explicit `path`, else the default app log.
fn resolve_log_path(
    state: &GuiState,
    path: Option<String>,
) -> Result<PathBuf, String> {
    match path {
        Some(p) if !p.is_empty() => Ok(PathBuf::from(p)),
        _ => Ok(state
            .log_file
            .lock()
            .map_err(|e| format!("lock log_file: {e}"))?
            .clone()),
    }
}

/// Read up to `max_lines` whole lines ending at byte offset `end`, scanning the
/// file backwards in fixed chunks so a multi-hundred-MB log is never fully
/// loaded. Returns `(start_offset, lines, offsets)` where bytes
/// `[start_offset, end)` exactly cover the returned lines (each line excludes
/// its trailing `\n`) and `offsets[i]` is the absolute byte offset in the file
/// where `lines[i]` starts. `start_offset == 0` means the file head was reached
/// (no older lines remain).
fn read_lines_before(
    path: &std::path::Path,
    end: u64,
    max_lines: usize,
) -> std::io::Result<(u64, Vec<String>, Vec<u64>)> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    const CHUNK: u64 = 64 * 1024;
    let mut file = std::fs::File::open(path)?;
    let mut start = end;
    let mut buf: Vec<u8> = Vec::new();

    // Grow `buf` backwards until it holds more than `max_lines` newlines (so the
    // last `max_lines` lines are fully contained) or the file head is reached.
    while start > 0 {
        let read = CHUNK.min(start);
        start -= read;
        file.seek(SeekFrom::Start(start))?;
        let mut chunk = vec![0u8; read as usize];
        file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&buf);
        buf = chunk;
        if buf.iter().filter(|&&b| b == b'\n').count() > max_lines {
            break;
        }
    }

    // Split `buf` (covering [start, end)) into lines, tracking absolute offsets.
    let mut lines: Vec<(u64, &[u8])> = Vec::new();
    let mut line_start = 0usize;
    for (i, &b) in buf.iter().enumerate() {
        if b == b'\n' {
            lines.push((start + line_start as u64, &buf[line_start..i]));
            line_start = i + 1;
        }
    }
    if line_start < buf.len() {
        lines.push((start + line_start as u64, &buf[line_start..]));
    }

    let keep_from = lines.len().saturating_sub(max_lines);
    let kept = lines.get(keep_from..).unwrap_or(&[]);
    let start_offset = kept.first().map(|&(o, _)| o).unwrap_or(end);
    let out: Vec<String> = kept
        .iter()
        .map(|&(_, s)| {
            String::from_utf8_lossy(s.strip_suffix(b"\r").unwrap_or(s))
                .into_owned()
        })
        .collect();
    let offsets: Vec<u64> = kept.iter().map(|&(o, _)| o).collect();
    Ok((start_offset, out, offsets))
}

/// Return the newest `max_lines` lines of the log (the initial page).
///
/// `path` selects the file (default app log when absent). Returns
/// `{ lines, start_bytes, next_bytes }`:
/// - `next_bytes`: current file length — pass to [`get_log_lines`] to live-tail.
/// - `start_bytes`: byte offset where the returned block begins — pass to
///   [`read_log_before`] to page in older lines (`0` ⇒ no older lines).
#[tauri::command]
pub async fn tail_log(
    state: State<'_, GuiState>,
    max_lines: usize,
    path: Option<String>,
) -> Result<serde_json::Value, String> {
    let log_path = resolve_log_path(&state, path)?;
    if !log_path.exists() {
        return Ok(serde_json::json!({
            "lines": [],
            "offsets": [],
            "start_bytes": 0u64,
            "next_bytes": 0u64,
        }));
    }
    let len = std::fs::metadata(&log_path)
        .map_err(|e| format!("stat log file: {e}"))?
        .len();
    let (start_bytes, lines, offsets) =
        read_lines_before(&log_path, len, max_lines)
            .map_err(|e| format!("read log file: {e}"))?;
    Ok(serde_json::json!({
        "lines": lines,
        "offsets": offsets,
        "start_bytes": start_bytes,
        "next_bytes": len,
    }))
}

/// Page in up to `max_lines` older lines ending just before `before_bytes`.
///
/// Returns `{ lines, start_bytes }` where `start_bytes` is the new oldest
/// offset (`0` ⇒ the file head was reached).
#[tauri::command]
pub async fn read_log_before(
    state: State<'_, GuiState>,
    before_bytes: u64,
    max_lines: usize,
    path: Option<String>,
) -> Result<serde_json::Value, String> {
    let log_path = resolve_log_path(&state, path)?;
    if !log_path.exists() || before_bytes == 0 {
        return Ok(serde_json::json!({
            "lines": [],
            "offsets": [],
            "start_bytes": 0u64,
        }));
    }
    let (start_bytes, lines, offsets) =
        read_lines_before(&log_path, before_bytes, max_lines)
            .map_err(|e| format!("read log file: {e}"))?;
    Ok(serde_json::json!({
        "lines": lines,
        "offsets": offsets,
        "start_bytes": start_bytes,
    }))
}

/// Upper bound (bytes) for one incremental log read. A single poll, a large
/// backlog after the window was hidden, or a rotation wrap must never pull an
/// entire large log file into memory and ship it over IPC.
const LOG_INCREMENTAL_READ_CAP_BYTES: u64 = 256 * 1024;

/// Read newly appended lines starting at `since_bytes` using a single
/// metadata call on the idle / missing-file fast paths (zero `File::open`
/// handles when the file does not exist or has not grown).
fn read_log_lines_since(
    log_path: &Path,
    since_bytes: u64,
) -> Result<(Vec<String>, Vec<u64>, u64), String> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let len = match std::fs::metadata(log_path) {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new(), 0));
        }
        Err(e) => return Err(format!("stat log file: {e}")),
    };

    // Truncation/rotation guard: if the file shrank below our cursor, restart.
    let from = if since_bytes > len { 0 } else { since_bytes };
    if from >= len {
        return Ok((Vec::new(), Vec::new(), len));
    }

    let mut file = match std::fs::File::open(log_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new(), 0));
        }
        Err(e) => return Err(format!("open log file: {e}")),
    };
    let actual_len = file
        .metadata()
        .map_err(|e| format!("stat log file: {e}"))?
        .len();
    let cursor = if since_bytes > actual_len {
        0
    } else {
        since_bytes
    };
    if cursor >= actual_len {
        return Ok((Vec::new(), Vec::new(), actual_len));
    }
    // Bound the read window: on rotation wrap (cursor restarted at 0) or a
    // large backlog while hidden, only read the newest LOG_INCREMENTAL_READ_CAP_BYTES.
    let start =
        if actual_len.saturating_sub(cursor) > LOG_INCREMENTAL_READ_CAP_BYTES {
            actual_len - LOG_INCREMENTAL_READ_CAP_BYTES
        } else {
            cursor
        };

    let read_limit = actual_len - start;
    file.seek(SeekFrom::Start(start))
        .map_err(|e| format!("seek log file: {e}"))?;
    let mut buf = Vec::with_capacity(read_limit as usize);
    (&file)
        .take(read_limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read log file: {e}"))?;
    let read_len = buf.len() as u64;
    let next_bytes = if read_len == 0 {
        // The file shrank to or below `start` between metadata and read;
        // reset to 0 so the next poll detects the new file from its head.
        0
    } else {
        start + read_len
    };

    // When the window was advanced past the cursor the first chunk may be a
    // partial line; drop through the first newline so every returned line is
    // whole and its offset is exact.
    let mut base = start;
    if start > cursor {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            buf.drain(..=pos);
            base = start + pos as u64 + 1;
        } else {
            return Ok((Vec::new(), Vec::new(), next_bytes));
        }
    }

    // Split raw bytes (not the lossy-decoded string) so offsets stay exact even
    // with CRLF endings or multi-byte UTF-8 sequences.
    let mut lines = Vec::new();
    let mut offsets = Vec::new();
    let mut line_start = 0usize;
    for (i, &b) in buf.iter().enumerate() {
        if b == b'\n' {
            let seg = &buf[line_start..i];
            let seg = seg.strip_suffix(b"\r").unwrap_or(seg);
            lines.push(String::from_utf8_lossy(seg).into_owned());
            offsets.push(base + line_start as u64);
            line_start = i + 1;
        }
    }
    if line_start < buf.len() {
        let seg = &buf[line_start..];
        let seg = seg.strip_suffix(b"\r").unwrap_or(seg);
        lines.push(String::from_utf8_lossy(seg).into_owned());
        offsets.push(base + line_start as u64);
    }
    Ok((lines, offsets, next_bytes))
}

/// Live-tail: return only the bytes appended since `since_bytes`.
///
/// Seeks straight to `since_bytes` so only the new tail is read, not the whole
/// file. Returns `{ lines: [...], next_bytes: u64 }`.
#[tauri::command]
pub async fn get_log_lines(
    state: State<'_, GuiState>,
    since_bytes: u64,
    path: Option<String>,
) -> Result<serde_json::Value, String> {
    let log_path = resolve_log_path(&state, path)?;
    let (lines, offsets, next_bytes) =
        read_log_lines_since(&log_path, since_bytes)?;

    Ok(serde_json::json!({
        "lines": lines,
        "offsets": offsets,
        "next_bytes": next_bytes,
    }))
}

/// Clear the log position counter so the next `get_log_lines(0)` re-reads all.
#[tauri::command]
pub async fn clear_log_position(
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let mut pos = state
        .log_read_pos
        .lock()
        .map_err(|e| format!("lock log_read_pos: {e}"))?;
    *pos = 0;
    Ok(())
}

/// Empty a log file in place (the "Clear" button in the Logs tab).
///
/// `path` selects the file, matching [`tail_log`]'s resolution: absent/empty
/// means the app log. The app log is held open by this process's logger, so it
/// is truncated through the shared [`LogHandle`] — that takes the writer's lock
/// and rewinds the cursor, avoiding a torn write or a sparse hole. Other files
/// (e.g. the mpv log, written by an external process) are truncated directly.
#[tauri::command]
pub async fn clear_log_file(
    state: State<'_, GuiState>,
    path: Option<String>,
) -> Result<(), String> {
    let target = resolve_log_path(&state, path)?;
    let app_log = state
        .log_file
        .lock()
        .map_err(|e| format!("lock log_file: {e}"))?
        .clone();

    // The app log: clear it through the logger so the in-process write cursor is
    // reset in lock-step with the truncation.
    if target == app_log
        && let Some(handle) = state
            .log_handle
            .lock()
            .map_err(|e| format!("lock log_handle: {e}"))?
            .as_ref()
    {
        match handle.clear_log_file() {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                crate::elevated_fs::truncate_file(&target).map_err(
                    |elevated| {
                        log_clear_elevation_error(
                            &target,
                            "clear_app_log_handle",
                            &e,
                            &elevated,
                        )
                    },
                )?;
                return Ok(());
            }
            Err(e) => {
                return Err(log_clear_error(
                    &target,
                    "clear_app_log_handle",
                    &e,
                ));
            }
        }
    }

    // Any other file (or a missing logger handle): a plain truncate is enough,
    // since no in-process handle holds a stale cursor into it.
    truncate_log_file_with_diagnostics(
        &target,
        "open_log_file",
        "truncate_log_file",
    )
}

/// Open the directory containing the application log file.
#[tauri::command]
pub async fn open_log_folder(
    app: tauri::AppHandle,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt as _;
    let log_path = state
        .log_file
        .lock()
        .map_err(|e| format!("lock log_file: {e}"))?
        .clone();
    let dir = log_path
        .parent()
        .ok_or_else(|| "log file has no parent directory".to_owned())?;
    crate::elevated_fs::create_dir_all(dir)
        .map_err(|e| format!("create log dir: {e}"))?;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("open folder: {e}"))
}

// ── File picker ────────────────────────────────────────────────────────────────

/// Open a native file-picker and return the selected path as a string.
///
/// Returns `None` when the user cancels.
#[tauri::command]
pub async fn pick_player_path(
    app: tauri::AppHandle,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt as _;

    let path = app
        .dialog()
        .file()
        .set_title("选择播放器可执行文件")
        .blocking_pick_file();

    Ok(path.map(|p| p.to_string()))
}

/// Open a native folder-picker dialog and return the chosen directory path.
#[tauri::command]
pub async fn pick_folder(
    app: tauri::AppHandle,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt as _;

    let path = app
        .dialog()
        .file()
        .set_title("选择下载目录")
        .blocking_pick_folder();

    Ok(path.map(|p| p.to_string()))
}

/// Return the system default downloads directory path, or an empty string if
/// the platform cannot determine one. Used as a placeholder in the GUI.
#[tauri::command]
pub fn default_download_dir() -> String {
    dirs::download_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Return the log file paths the GUI knows about.
///
/// Returns `{ app_log: String|null, mpv_log: String|null }`.
#[tauri::command]
pub async fn get_log_paths(
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    let app_log = state
        .log_file
        .lock()
        .map_err(|e| format!("lock log_file: {e}"))?
        .to_string_lossy()
        .into_owned();

    let mpv_log = platform::log_dir().map(|d| d.join(MPV_LOG_FILE));

    Ok(serde_json::json!({
        "app_log": app_log,
        "mpv_log": mpv_log.map(|p| p.to_string_lossy().into_owned()),
    }))
}

/// Check whether a file path exists on disk.
#[tauri::command]
pub fn path_exists(path: String) -> bool {
    std::path::Path::new(&path).exists()
}

// ── Cache ──────────────────────────────────────────────────────────────────────

/// Sentinel error returned by [`clear_cache`] when the service is still running.
/// The frontend maps this to a localized "stop the service first" message.
pub const ERR_SERVICE_RUNNING: &str = "SERVICE_RUNNING";

/// Log files that count as clearable cache: the app log (`kiseki.log`) and the
/// mpv log (`mpv.log`), both written under the `log/` sub-directory.
fn cache_log_paths(state: &GuiState) -> Result<Vec<PathBuf>, String> {
    let app_log = state
        .log_file
        .lock()
        .map_err(|e| format!("lock log_file: {e}"))?
        .clone();
    let mut paths = vec![app_log];
    if let Some(log) = platform::log_dir() {
        paths.push(log.join(MPV_LOG_FILE));
    }
    Ok(paths)
}

/// Recursively sum the byte size of every regular file under `dir`, skipping
/// `exclude` (and anything beneath it).
///
/// Missing directories contribute zero so a fresh install reports no cache.
/// `exclude` keeps config backups out of the cache total even if they were ever
/// nested inside the cache tree.
fn dir_size(dir: &std::path::Path, exclude: Option<&std::path::Path>) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if exclude.is_some_and(|ex| path == ex) {
            continue;
        }
        match entry.file_type() {
            Ok(ft) if is_reparse_entry(&path, &ft) => continue,
            Ok(ft) if ft.is_dir() => total += dir_size(&path, exclude),
            Ok(ft) if ft.is_file() => {
                total += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
            _ => {}
        }
    }
    total
}

/// Total clearable cache size: the log files plus everything under `cache/`.
#[tauri::command]
pub async fn get_cache_size(state: State<'_, GuiState>) -> Result<u64, String> {
    let logs = cache_log_paths(&state)?;
    let cache = platform::cache_dir();
    let backup = platform::backup_dir();
    tokio::task::spawn_blocking(move || {
        let mut total: u64 = logs
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .sum();
        if let Some(cache) = cache {
            // Config backups are not cache — never count them.
            total += dir_size(&cache, backup.as_deref());
        }
        total
    })
    .await
    .map_err(|e| format!("cache size task failed: {e}"))
}

fn is_reparse_entry(path: &Path, file_type: &std::fs::FileType) -> bool {
    if file_type.is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        std::fs::symlink_metadata(path)
            .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        false
    }
}

fn remove_reparse_entry(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
        // Directory symlinks and NTFS junctions require `remove_dir`; calling
        // `remove_file` first returns ERROR_ACCESS_DENIED (PermissionDenied).
        let meta = std::fs::symlink_metadata(path)?;
        if (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0 {
            std::fs::remove_dir(path)
        } else {
            std::fs::remove_file(path)
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::fs::remove_file(path)
    }
}

/// Returns `true` when `dir` contains any reparse point/symlink or `backup`.
/// Used to refuse `elevated_fs::remove_dir_all` (PowerShell 5.1 `-Recurse`
/// can traverse directory links and delete their targets).
fn dir_has_protected_entry(dir: &Path, backup: Option<&Path>) -> bool {
    if backup.is_some_and(|ex| ex.starts_with(dir)) {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if backup.is_some_and(|ex| path == ex) {
            return true;
        }
        let Ok(file_type) = entry.file_type() else {
            return true;
        };
        if is_reparse_entry(&path, &file_type) {
            return true;
        }
        if file_type.is_dir() && dir_has_protected_entry(&path, backup) {
            return true;
        }
    }
    false
}

/// Delete every entry under `cache` (preserving `backup`) while summing the
/// bytes freed in the same pass. Returns `(freed, errors)`.
fn clear_cache_tree(cache: &Path, backup: Option<&Path>) -> (u64, Vec<String>) {
    let mut freed = 0u64;
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(cache) else {
        return (0, errors);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if backup.is_some_and(|ex| path == ex) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            errors.push(format!("{}: read entry type failed", path.display()));
            continue;
        };
        if is_reparse_entry(&path, &file_type) {
            if let Err(e) = remove_reparse_entry(&path) {
                errors.push(format!("{}: {e}", path.display()));
            }
            continue;
        }
        if file_type.is_dir() {
            let mut dir_freed = 0u64;
            match remove_dir_tree(&path, backup, &mut dir_freed) {
                Ok(true) => {
                    // A nested backup directory was preserved inside `path`.
                    freed += dir_freed;
                }
                Ok(false) => match std::fs::remove_dir(&path) {
                    Ok(()) => freed += dir_freed,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::PermissionDenied
                            && !dir_has_protected_entry(&path, backup) =>
                    {
                        freed += dir_freed;
                        if let Err(elevated_err) =
                            crate::elevated_fs::remove_dir_all(&path)
                        {
                            errors.push(format!(
                                "{}: {e}; elevated: {elevated_err}",
                                path.display()
                            ));
                        }
                    }
                    Err(e) => {
                        freed += dir_freed;
                        errors.push(format!("{}: {e}", path.display()));
                    }
                },
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::PermissionDenied
                        && !dir_has_protected_entry(&path, backup)
                    {
                        let remaining = dir_size(&path, backup);
                        match crate::elevated_fs::remove_dir_all(&path) {
                            Ok(()) => freed += dir_freed + remaining,
                            Err(elevated_err) => {
                                freed += dir_freed;
                                errors.push(format!(
                                    "{}: {e}; elevated: {elevated_err}",
                                    path.display()
                                ));
                            }
                        }
                    } else {
                        freed += dir_freed;
                        errors.push(format!("{}: {e}", path.display()));
                    }
                }
            }
        } else {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            match std::fs::remove_file(&path) {
                Ok(()) => freed += size,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    match crate::elevated_fs::remove_file(&path) {
                        Ok(()) => freed += size,
                        Err(elevated_err) => errors.push(format!(
                            "{}: {e}; elevated: {elevated_err}",
                            path.display()
                        )),
                    }
                }
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
    }
    (freed, errors)
}

/// Recursively delete the contents of `dir`, summing deleted file bytes as it
/// goes. Returns `Ok(true)` when a nested `backup` directory was preserved so
/// callers leave its ancestor directories intact.
fn remove_dir_tree(
    dir: &Path,
    backup: Option<&Path>,
    freed: &mut u64,
) -> std::io::Result<bool> {
    let mut preserved_backup = false;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if backup.is_some_and(|ex| path == ex) {
            preserved_backup = true;
            continue;
        }
        let file_type = entry.file_type()?;
        if is_reparse_entry(&path, &file_type) {
            remove_reparse_entry(&path)?;
        } else if file_type.is_dir() {
            let child_preserved = remove_dir_tree(&path, backup, freed)?;
            if child_preserved {
                preserved_backup = true;
            } else {
                std::fs::remove_dir(&path)?;
            }
        } else {
            let size = if file_type.is_file() {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            } else {
                0
            };
            std::fs::remove_file(&path)?;
            *freed += size;
        }
    }
    Ok(preserved_backup)
}

/// Clear the cache: truncate the log files and delete everything under `cache/`.
///
/// Refuses while the service is running (returns [`ERR_SERVICE_RUNNING`]).
/// Logs are truncated rather than deleted — that is race-safe against a logger
/// that still holds the file open. The `cache/` tree (download cache, bangumi
/// subject cache, future per-feature caches) is removed entirely and recreated
/// empty, since the service is stopped and holds no handles into it.
/// Returns the number of bytes freed.
#[tauri::command]
pub async fn clear_cache(state: State<'_, GuiState>) -> Result<u64, String> {
    if state.running.load(Ordering::Acquire) {
        return Err(ERR_SERVICE_RUNNING.to_owned());
    }
    let mut freed = 0u64;
    let mut errors: Vec<String> = Vec::new();
    let app_log = state
        .log_file
        .lock()
        .map_err(|e| format!("lock log_file: {e}"))?
        .clone();
    for path in cache_log_paths(&state)? {
        let size = match std::fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(_) => continue, // missing file → nothing to clear
        };
        if path == app_log {
            match clear_log_file(state.clone(), None).await {
                Ok(()) => freed += size,
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
            continue;
        }
        match truncate_log_file_with_diagnostics(
            &path,
            "open_cache_log_file",
            "truncate_cache_log_file",
        ) {
            Ok(()) => freed += size,
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    if let Some(cache) = platform::cache_dir()
        && cache.is_dir()
    {
        // Clear the cache tree entry-by-entry, preserving config backups: they
        // are not cache and must survive a cache clear (they live under
        // `backup/`, but skip the dir explicitly so the guarantee holds even if
        // that ever moves under `cache/`). Size is accumulated during the
        // single removal pass instead of a separate pre-delete scan.
        let backup = platform::backup_dir();
        match tokio::task::spawn_blocking(move || {
            clear_cache_tree(&cache, backup.as_deref())
        })
        .await
        {
            Ok((delta, tree_errors)) => {
                freed += delta;
                errors.extend(tree_errors);
            }
            Err(e) => errors.push(format!("clear cache task failed: {e}")),
        }
    }
    if errors.is_empty() {
        info!(freed, "cache cleared");
        Ok(freed)
    } else {
        Err(errors.join("; "))
    }
}

// ── Config backup / restore / reset ──────────────────────────────────────────────

/// List existing config backups, newest first.
#[tauri::command]
pub async fn list_config_backups()
-> Result<Vec<crate::backup::BackupEntry>, String> {
    crate::backup::list_backups()
}

/// Create a timestamped backup of the current config; returns the new entry.
///
/// The underlying I/O is synchronous (zip + write); `spawn_blocking` keeps
/// it off the async executor thread so the Tokio runtime stays responsive.
#[tauri::command]
pub async fn backup_config(
    state: State<'_, GuiState>,
) -> Result<crate::backup::BackupEntry, String> {
    let _cfg_guard = state.config_lock.lock().await;
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    // Never parse the existing config here: backup is a recovery path for
    // corrupt files and must archive the raw bytes. Only a missing config is
    // materialized statefully so its sentinel/poll reconciliation still runs.
    if etlp_config::existing_config_path(&cfg_dir).is_none() {
        match load_or_create_config_with_state(&state, &cfg_dir).await {
            Ok((_config, cleanup)) => {
                if let Some(e) = cleanup {
                    warn!(
                        "trakt credential cleanup failed (continuing with backup): {e}"
                    );
                }
            }
            Err(e) => {
                warn!(
                    "stateful config materialization before backup failed: {e}"
                );
                // The stateful helper can fail before publishing defaults
                // (e.g. data dir unavailable). Materialize the default here
                // while still syncing the effective Client ID so any active
                // device-auth poll for the previous ID is cancelled.
                if etlp_config::existing_config_path(&cfg_dir).is_none() {
                    let path = cfg_dir.join("config.toml");
                    write_default_config(&path)?;
                    // Read the file that was actually published instead of
                    // assuming built-in defaults; fall back only if that
                    // read/parse fails.
                    let defaults = load_or_default_config(&cfg_dir)
                        .unwrap_or_else(|_| Config::with_defaults(path));
                    let next = effective_trakt_client_id(&defaults);
                    let _ = sync_trakt_effective_client_id(&state, &next);
                }
            }
        }
    }
    let entry =
        tauri::async_runtime::spawn_blocking(crate::backup::create_backup)
            .await
            .map_err(|e| format!("backup task panicked: {e}"))??;
    debug!(name = %entry.name, "config backed up");
    Ok(entry)
}

/// Restore the config from a backup archive at `path`, then reload the server.
///
/// Same rationale as `backup_config`: sync zip + write wrapped in
/// `spawn_blocking`.
#[tauri::command]
pub async fn restore_config(
    state: State<'_, GuiState>,
    path: String,
) -> Result<(), String> {
    // Serialize the backup restore + marker/token reconciliation + reload with
    // every other config writer and Trakt device-auth entry point.
    let _cfg_guard = state.config_lock.lock().await;
    let path_clone = path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::backup::restore_backup(&path_clone)
    })
    .await
    .map_err(|e| format!("restore task panicked: {e}"))??;
    debug!(path = %path, "config restored from backup");
    // A restored config may carry a different Trakt Client ID, which makes
    // the cached token unusable. Reconcile before reloading the server, and
    // surface a cleanup failure instead of leaving a stale token behind. The
    // unknown-baseline marker is intentionally left to reconciliation: it is
    // only cleared after token invalidation succeeds, and only when the
    // effective Client ID actually differs from the recorded baseline.
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let restored = load_or_default_config(&cfg_dir)?;
    let reconcile_result = reconcile_trakt_client_id(&state, &restored).await;
    if let Err(e) = &reconcile_result {
        warn!("trakt credential reconciliation failed after restore: {e}");
    }
    // Push the restored config into a running server, if any. The config lock
    // is already held, so use the locked helper.
    let apply_result = reload_config_locked(&state)
        .await
        .map_err(|e| format!("apply restored config: {e}"));
    match (reconcile_result, apply_result) {
        (Err(reconcile), Ok(())) => Err(reconcile),
        (Err(reconcile), Err(apply)) => Err(format!("{reconcile}; {apply}")),
        (Ok(()), Err(apply)) => Err(apply),
        (Ok(()), Ok(())) => Ok(()),
    }
}

/// Delete a backup archive at `path`.
#[tauri::command]
pub async fn delete_config_backup(path: String) -> Result<(), String> {
    crate::backup::delete_backup(&path)?;
    debug!(path = %path, "config backup deleted");
    Ok(())
}

/// Reveal a backup archive in the system file manager (selects the file).
#[tauri::command]
pub async fn reveal_config_backup(
    app: tauri::AppHandle,
    path: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt as _;
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| format!("reveal backup: {e}"))
}

/// Reset the config to the bundled default, then reload the server.
#[tauri::command]
pub async fn reset_config(state: State<'_, GuiState>) -> Result<(), String> {
    // Serialize the default-config write + marker/token reconciliation +
    // reload with every other config writer and Trakt device-auth entry point.
    let _cfg_guard = state.config_lock.lock().await;
    crate::backup::reset_config()?;
    debug!("config reset to default");
    // Resetting drops any personal Trakt Client ID; drop its cached token too
    // and surface cleanup failures before refreshing the running server. The
    // unknown-baseline marker is cleared by reconciliation only after token
    // invalidation succeeds.
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let fresh = load_or_default_config(&cfg_dir)?;
    let reconcile_result = reconcile_trakt_client_id(&state, &fresh).await;
    if let Err(e) = &reconcile_result {
        warn!("trakt credential reconciliation failed after reset: {e}");
    }
    let _ = reload_config_locked(&state).await;
    reconcile_result
}

// ── App info ───────────────────────────────────────────────────────────────────

/// Return the running application version string: `nightly-<short_sha>` for
/// nightly builds (when a build SHA is embedded), or `CARGO_PKG_VERSION` for
/// stable builds.
#[tauri::command]
pub fn get_app_version() -> String {
    if BUILD_CHANNEL.eq_ignore_ascii_case("nightly") && !BUILD_SHA.is_empty() {
        format!("nightly-{}", short_sha(BUILD_SHA))
    } else {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

/// GitHub repository stable releases are checked against, in `owner/repo` form.
const GITHUB_REPO: &str = "PiliPili-Squad/Kiseki";
/// GitHub repository nightly pre-releases are checked against, in `owner/repo` form.
const NIGHTLY_GITHUB_REPO: &str = "PiliPili-Squad/Kiseki";
const NIGHTLY_TAG: &str = "nightly";
const BUILD_CHANNEL: &str = env!("ETLP_BUILD_CHANNEL");
const BUILD_SHA: &str = env!("ETLP_BUILD_SHA");
const GITHUB_WEB_BASE: &str = "https://github.com";
const GITHUB_API_BASE: &str = "https://api.github.com";
const GITHUB_LATEST_RELEASE_PAGE: &str =
    "https://github.com/%s/releases/latest";
const GITHUB_TAGGED_RELEASE_PAGE: &str =
    "https://github.com/%s/releases/tag/%s";
const GITHUB_API_RETRY_LIMIT: usize = 3;
const GITHUB_RETRY_BASE_DELAY_MS: u64 = 300;
const ERR_UPDATE_RATE_LIMITED: &str = "github rate limited";
const ERR_UPDATE_CHECKSUM_MISMATCH: &str = "update checksum mismatch";

/// Result of an update check surfaced to the frontend.
#[derive(Debug, Clone, serde::Serialize)]
pub struct UpdateInfo {
    /// The running version.
    pub current: String,
    /// The latest release tag (without a leading `v`); empty when unknown.
    pub latest: String,
    /// Whether `latest` is newer than `current`.
    pub has_update: bool,
    /// The release page to open when the user chooses to update.
    pub url: String,
    /// Channel providing this update (`"stable"` or `"nightly"`).
    pub channel: String,
}

/// Live progress of the update pipeline, broadcast on the `update-progress`
/// event so the frontend can render a download bar and an "installing" toast.
#[derive(Debug, Clone, serde::Serialize)]
pub struct UpdateProgress {
    /// Pipeline stage: `"download"`, `"extract"`, or `"install"`.
    pub phase: &'static str,
    /// Units processed so far (bytes while downloading, entries while
    /// extracting).
    pub received: u64,
    /// Total units; `0` when the size is unknown (renders as indeterminate).
    pub total: u64,
}

/// Minimum gap between progress event frames for the download and extract
/// phases, so a fast transfer/archive cannot flood the event channel.
const UPDATE_PROGRESS_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(120);

/// Broadcast a single [`UpdateProgress`] frame; emit failures are non-fatal.
fn emit_update_progress(
    app: &tauri::AppHandle,
    phase: &'static str,
    received: u64,
    total: u64,
) {
    use tauri::Emitter as _;
    let _ = app.emit(
        "update-progress",
        UpdateProgress {
            phase,
            received,
            total,
        },
    );
}

/// Whether dotted-numeric version `a` is strictly newer than `b`.
///
/// Compares component by component (`0.0.3` > `0.0.2`); non-numeric suffixes on
/// a component are ignored. Missing trailing components count as zero.
fn version_gt(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| {
                p.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (av, bv) = (parse(a), parse(b));
    for i in 0..av.len().max(bv.len()) {
        let x = av.get(i).copied().unwrap_or(0);
        let y = bv.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// Build a HTTP client for outbound GUI requests that honours the saved
/// proxy settings and certificate-verification flag.
///
/// The config is read on every call, so toggling the proxy switch takes effect
/// immediately without restarting the app. The standard [`etlp_core::UA_KISEKI`]
/// user agent is always used — callers must not hand-craft one.
fn build_proxied_http_client() -> Result<HttpClient, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    build_gui_http_client(&config, !config.dev.skip_certificate_verify)
}

fn build_gui_http_client(
    config: &Config,
    cert_verify: bool,
) -> Result<HttpClient, String> {
    HttpClientBuilder::new()
        .proxy_http(config.dev.proxy_http.clone())
        .proxy_https(config.dev.proxy_https.clone())
        .proxy_enabled(config.dev.proxy_enabled)
        .cert_verify(cert_verify)
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("build http client: {e}"))
}

/// HTTP client for update metadata/checks/install resolution.
///
/// Always enforces TLS certificate verification, regardless of
/// `dev.skip_certificate_verify` (which exists for self-signed media servers
/// only and must never weaken update downloads).
fn build_updater_http_client() -> Result<HttpClient, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    build_gui_http_client(&config, true)
}

/// Download client for update assets; always enforces TLS verification.
fn build_updater_download_client() -> Result<reqwest::Client, String> {
    let cfg_dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    let config = load_or_default_config(&cfg_dir)?;
    build_media_download_client(
        config.dev.proxy_http.clone(),
        config.dev.proxy_https.clone(),
        config.dev.proxy_enabled,
        true,
    )
    .map_err(|e| format!("build download client: {e}"))
}

#[derive(Debug, serde::Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    target_commitish: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Debug, serde::Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    label: Option<String>,
}

fn latest_release_page_url_for(repo: &str) -> String {
    GITHUB_LATEST_RELEASE_PAGE.replace("%s", repo)
}

fn tagged_release_page_url_for(repo: &str, tag: &str) -> String {
    GITHUB_TAGGED_RELEASE_PAGE
        .replacen("%s", repo, 1)
        .replacen("%s", tag, 1)
}

fn is_hex_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn short_sha(s: &str) -> String {
    s.chars().take(7).collect::<String>().to_ascii_lowercase()
}

fn extract_nightly_sha(release: &GithubRelease) -> Option<String> {
    if let Some(name) = release.name.as_deref() {
        for segment in name.split('(').skip(1) {
            if let Some(candidate) = segment.split(')').next() {
                let trimmed = candidate.trim();
                if is_hex_sha(trimmed) {
                    return Some(short_sha(trimmed));
                }
            }
        }
    }

    if let Some(commitish) = release.target_commitish.as_deref() {
        let trimmed = commitish.trim();
        if is_hex_sha(trimmed) {
            return Some(short_sha(trimmed));
        }
    }

    None
}

fn current_version_label(
    pkg_ver: &str,
    build_channel: &str,
    build_sha: &str,
) -> String {
    if build_channel.eq_ignore_ascii_case("nightly") {
        let sha = build_sha.trim();
        if sha.is_empty() {
            format!("{pkg_ver}-nightly")
        } else {
            format!("{pkg_ver}-nightly+{}", short_sha(sha))
        }
    } else {
        pkg_ver.to_owned()
    }
}

fn extract_sha_from_label(label: &str) -> Option<String> {
    let trimmed = label.trim();
    for segment in trimmed.split('(').skip(1) {
        if let Some(candidate) = segment.split(')').next() {
            let candidate = candidate.trim();
            if is_hex_sha(candidate) {
                return Some(short_sha(candidate));
            }
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    let candidate = lower
        .strip_prefix("nightly-")
        .or_else(|| lower.strip_prefix("nightly:"))
        .or_else(|| lower.strip_prefix("sha-"))
        .or_else(|| lower.strip_prefix("sha:"))
        .unwrap_or(lower.as_str())
        .trim();
    if is_hex_sha(candidate) {
        Some(short_sha(candidate))
    } else {
        None
    }
}

fn extract_nightly_sha_for_asset(
    release: &GithubRelease,
    asset: Option<&GithubReleaseAsset>,
) -> Option<String> {
    if let Some(sha) = asset
        .and_then(|a| a.label.as_deref())
        .and_then(extract_sha_from_label)
    {
        return Some(sha);
    }
    extract_nightly_sha(release)
}

fn is_platform_asset_ready(
    release: &GithubRelease,
    asset_version: &str,
) -> bool {
    let expected = platform_asset_filename(asset_version);
    if expected.is_empty() {
        return true;
    }
    find_release_asset(release, &expected).is_some()
}

fn resolve_stable_update(
    pkg_ver: &str,
    build_channel: &str,
    build_sha: &str,
    release: GithubRelease,
) -> UpdateInfo {
    let current = current_version_label(pkg_ver, build_channel, build_sha);
    let url = release
        .html_url
        .clone()
        .unwrap_or_else(|| latest_release_page_url_for(GITHUB_REPO));
    let latest = release.tag_name.trim_start_matches(['v', 'V']).to_owned();
    let is_running_nightly = build_channel.eq_ignore_ascii_case("nightly");
    let asset_ready =
        !latest.is_empty() && is_platform_asset_ready(&release, &latest);
    let has_update =
        asset_ready && (is_running_nightly || version_gt(&latest, pkg_ver));
    UpdateInfo {
        current,
        latest,
        has_update,
        url,
        channel: "stable".to_owned(),
    }
}

fn resolve_nightly_update(
    pkg_ver: &str,
    build_channel: &str,
    build_sha: &str,
    nightly: Option<GithubRelease>,
    stable: Option<GithubRelease>,
) -> Option<UpdateInfo> {
    if let Some(ref stable_release) = stable {
        let stable_latest = stable_release
            .tag_name
            .trim_start_matches(['v', 'V'])
            .to_owned();
        if !stable_latest.is_empty()
            && version_gt(&stable_latest, pkg_ver)
            && is_platform_asset_ready(stable_release, &stable_latest)
        {
            let url = stable_release
                .html_url
                .clone()
                .unwrap_or_else(|| latest_release_page_url_for(GITHUB_REPO));
            return Some(UpdateInfo {
                current: current_version_label(
                    pkg_ver,
                    build_channel,
                    build_sha,
                ),
                latest: stable_latest,
                has_update: true,
                url,
                channel: "stable".to_owned(),
            });
        }
    }

    if let Some(nightly_release) = nightly {
        let current = current_version_label(pkg_ver, build_channel, build_sha);
        let expected_asset = platform_asset_filename("nightly");
        let matched_asset = if expected_asset.is_empty() {
            None
        } else {
            find_release_asset(&nightly_release, &expected_asset)
        };
        let asset_ready = expected_asset.is_empty() || matched_asset.is_some();
        let remote_sha =
            extract_nightly_sha_for_asset(&nightly_release, matched_asset);
        let latest = match &remote_sha {
            Some(sha) => format!("nightly-{sha}"),
            None => NIGHTLY_TAG.to_owned(),
        };
        let is_running_nightly = build_channel.eq_ignore_ascii_case("nightly");
        let local_sha = short_sha(build_sha.trim());
        let has_update = asset_ready
            && match &remote_sha {
                Some(sha) => !is_running_nightly || local_sha != *sha,
                None => !is_running_nightly,
            };
        let url = nightly_release.html_url.unwrap_or_else(|| {
            tagged_release_page_url_for(NIGHTLY_GITHUB_REPO, NIGHTLY_TAG)
        });
        return Some(UpdateInfo {
            current,
            latest,
            has_update,
            url,
            channel: "nightly".to_owned(),
        });
    }

    None
}

fn default_update_channel_for(
    build_channel: &str,
) -> etlp_config::UpdateChannel {
    if build_channel.eq_ignore_ascii_case("nightly") {
        etlp_config::UpdateChannel::Nightly
    } else {
        etlp_config::UpdateChannel::Stable
    }
}

fn effective_update_channel(
    configured: Option<etlp_config::UpdateChannel>,
    build_channel: &str,
) -> etlp_config::UpdateChannel {
    configured.unwrap_or_else(|| default_update_channel_for(build_channel))
}

fn configured_update_channel() -> etlp_config::UpdateChannel {
    let configured = platform::config_dir()
        .and_then(|dir| load_or_default_config(&dir).ok())
        .and_then(|cfg| cfg.gui.update_channel);
    effective_update_channel(configured, BUILD_CHANNEL)
}

fn portable_asset_version(filename: &str) -> Option<&str> {
    const SUFFIX: &str = ".zip";

    filename
        .strip_prefix("Kiseki-portable-x64-")
        .or_else(|| filename.strip_prefix("Genshin-portable-x64-"))?
        .strip_suffix(SUFFIX)
}

fn compatible_asset_names(filename: &str) -> Vec<String> {
    let mut names = Vec::new();
    let is_legacy_genshin = filename.starts_with("Genshin");

    if let Some(rest) = filename.strip_prefix("Genshin") {
        names.push(format!("Kiseki{rest}"));
    }
    names.push(filename.to_owned());

    if let Some(version) = portable_asset_version(filename)
        && !version.eq_ignore_ascii_case("nightly")
    {
        let alt_version = version
            .strip_prefix('v')
            .or_else(|| version.strip_prefix('V'))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("v{version}"));
        names.push(format!("Kiseki-portable-x64-{alt_version}.zip"));
        if is_legacy_genshin {
            names.push(format!("Genshin-portable-x64-{alt_version}.zip"));
        }
    }

    let mut deduped = Vec::with_capacity(names.len());
    for name in names {
        if !deduped.contains(&name) {
            deduped.push(name);
        }
    }
    deduped
}

fn find_release_asset<'a>(
    release: &'a GithubRelease,
    filename: &str,
) -> Option<&'a GithubReleaseAsset> {
    if let Some(asset) =
        release.assets.iter().find(|asset| asset.name == filename)
    {
        return Some(asset);
    }

    let compatible_names = compatible_asset_names(filename)
        .into_iter()
        .map(|name| name.to_ascii_lowercase())
        .collect::<Vec<_>>();

    release.assets.iter().find(|asset| {
        compatible_names.contains(&asset.name.to_ascii_lowercase())
    })
}

fn available_asset_summary(release: &GithubRelease) -> String {
    const MAX_NAMES: usize = 6;

    let mut names = release
        .assets
        .iter()
        .map(|asset| asset.name.as_str())
        .collect::<Vec<_>>();
    names.sort();

    let shown = names
        .iter()
        .take(MAX_NAMES)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    let remaining = names.len().saturating_sub(MAX_NAMES);
    if remaining == 0 {
        shown
    } else {
        format!("{shown}, ... (+{remaining} more)")
    }
}

#[derive(Debug, Clone)]
struct UpdateEndpoints {
    web_base: String,
    api_base: String,
}

impl UpdateEndpoints {
    fn github() -> Self {
        Self {
            web_base: GITHUB_WEB_BASE.to_owned(),
            api_base: GITHUB_API_BASE.to_owned(),
        }
    }

    fn latest_release_page(&self, repo: &str) -> String {
        format!("{}/{repo}/releases/latest", self.web_base)
    }

    fn tagged_release_page(&self, repo: &str, tag: &str) -> String {
        format!("{}/{repo}/releases/tag/{tag}", self.web_base)
    }

    fn release_download(
        &self,
        repo: &str,
        tag: &str,
        filename: &str,
    ) -> String {
        format!(
            "{}/{repo}/releases/download/{tag}/{filename}",
            self.web_base
        )
    }

    fn latest_release_api(&self, repo: &str) -> String {
        format!("{}/repos/{repo}/releases/latest", self.api_base)
    }

    fn tagged_release_api(&self, repo: &str, tag: &str) -> String {
        format!("{}/repos/{repo}/releases/tags/{tag}", self.api_base)
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
struct UpdateMeta {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    channel: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    sha: Option<String>,
    filename: String,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Debug, serde::Deserialize)]
struct GithubLatestWebJson {
    tag_name: String,
}

#[derive(Debug, Clone)]
enum UpdateFetchError {
    RateLimited { status: u16, url: String },
    Other(String),
}

impl UpdateFetchError {
    fn is_rate_limited(&self) -> bool {
        matches!(self, Self::RateLimited { .. })
    }

    fn into_message(self) -> String {
        match self {
            Self::RateLimited { status, url } => {
                format!("{ERR_UPDATE_RATE_LIMITED} (HTTP {status}): {url}")
            }
            Self::Other(msg) => msg,
        }
    }
}

fn is_rate_limited_status(status: u16) -> bool {
    status == 403 || status == 429
}

fn should_retry_net_error(err: &etlp_net::NetError) -> bool {
    match err {
        etlp_net::NetError::Status { status, .. } => *status >= 500,
        etlp_net::NetError::Request { .. } => true,
        etlp_net::NetError::Build(_) | etlp_net::NetError::Decode { .. } => {
            false
        }
    }
}

fn update_meta_filename(target_id: &str) -> String {
    format!("update-meta-{target_id}.json")
}

fn is_safe_asset_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.chars().any(char::is_control)
}

fn normalize_sha256(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

fn tag_from_redirect_location(location: &str) -> Option<String> {
    let (_, after) = location.split_once("/releases/tag/")?;
    let trimmed = after
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/')
        .trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

async fn fetch_json_with_policy<T: serde::de::DeserializeOwned>(
    client: &HttpClient,
    url: &str,
    treat_404_as_none: bool,
) -> Result<Option<T>, UpdateFetchError> {
    let mut last_error = String::new();
    for attempt in 1..=GITHUB_API_RETRY_LIMIT {
        match client.get_json::<T>(url, &[]).await {
            Ok(val) => return Ok(Some(val)),
            Err(etlp_net::NetError::Status { status, url })
                if is_rate_limited_status(status) =>
            {
                warn!(status, url = %url, "github update request rate-limited; stopping retries");
                return Err(UpdateFetchError::RateLimited { status, url });
            }
            Err(etlp_net::NetError::Status { status: 404, .. })
                if treat_404_as_none =>
            {
                return Ok(None);
            }
            Err(e) => {
                let retryable = should_retry_net_error(&e);
                last_error = e.to_string();
                debug!(
                    attempt,
                    max_attempts = GITHUB_API_RETRY_LIMIT,
                    url,
                    retryable,
                    error = %last_error,
                    "github update request failed"
                );
                if !retryable || attempt == GITHUB_API_RETRY_LIMIT {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(
                    GITHUB_RETRY_BASE_DELAY_MS * attempt as u64,
                ))
                .await;
            }
        }
    }
    warn!(
        attempts = GITHUB_API_RETRY_LIMIT,
        url,
        error = %last_error,
        "github update request failed"
    );
    Err(UpdateFetchError::Other(format!(
        "github release request failed: {last_error}"
    )))
}

async fn github_release_with_client(
    client: &HttpClient,
    api: &str,
) -> Result<GithubRelease, UpdateFetchError> {
    fetch_json_with_policy::<GithubRelease>(client, api, false)
        .await?
        .ok_or_else(|| {
            UpdateFetchError::Other("empty github release response".to_owned())
        })
}

async fn github_release_optional_with_client(
    client: &HttpClient,
    api: &str,
) -> Result<Option<GithubRelease>, UpdateFetchError> {
    fetch_json_with_policy::<GithubRelease>(client, api, true).await
}

async fn fetch_update_meta(
    client: &HttpClient,
    url: &str,
) -> Result<Option<UpdateMeta>, UpdateFetchError> {
    let Some(meta) =
        fetch_json_with_policy::<UpdateMeta>(client, url, true).await?
    else {
        return Ok(None);
    };
    if !is_safe_asset_filename(meta.filename.trim()) {
        warn!(url, filename = %meta.filename, "ignoring update metadata with unsafe filename");
        return Ok(None);
    }
    Ok(Some(meta))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LatestTagProbe {
    Found(String),
    NotFound,
    Fallback,
}

async fn probe_latest_stable_tag(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    repo: &str,
) -> Result<LatestTagProbe, UpdateFetchError> {
    let latest_url = endpoints.latest_release_page(repo);
    let mut head_not_found = false;
    match client.head_probe(&latest_url).await {
        Ok((status, Some(loc))) if (300..400).contains(&status) => {
            if let Some(tag) = tag_from_redirect_location(&loc) {
                return Ok(LatestTagProbe::Found(tag));
            }
        }
        Ok((status, _)) if is_rate_limited_status(status) => {
            warn!(status, url = %latest_url, "github release page probe rate-limited");
            return Err(UpdateFetchError::RateLimited {
                status,
                url: latest_url,
            });
        }
        Ok((404, _)) => {
            head_not_found = true;
            debug!(
                url = %latest_url,
                "HEAD /releases/latest returned 404; verifying with web JSON"
            );
        }
        Ok((status, _)) => {
            debug!(
                status,
                url = %latest_url,
                "HEAD /releases/latest did not yield redirect tag; trying web JSON"
            );
        }
        Err(e) => {
            debug!(
                url = %latest_url,
                error = %e,
                "HEAD /releases/latest failed; trying web JSON"
            );
        }
    }

    match fetch_json_with_policy::<GithubLatestWebJson>(
        client,
        &latest_url,
        true,
    )
    .await
    {
        Ok(Some(web)) => {
            let tag = web.tag_name.trim();
            if tag.is_empty() {
                Ok(LatestTagProbe::Fallback)
            } else {
                Ok(LatestTagProbe::Found(tag.to_owned()))
            }
        }
        Ok(None) if head_not_found => Ok(LatestTagProbe::NotFound),
        Ok(None) => Ok(LatestTagProbe::Fallback),
        Err(err) if err.is_rate_limited() => Err(err),
        Err(err) => {
            debug!(
                url = %latest_url,
                error = %err.into_message(),
                "web JSON /releases/latest failed; falling back to API"
            );
            Ok(LatestTagProbe::Fallback)
        }
    }
}

async fn probe_asset_direct_ready(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    repo: &str,
    tag: &str,
    expected_filename: &str,
) -> Result<Option<String>, UpdateFetchError> {
    for candidate in compatible_asset_names(expected_filename) {
        let url = endpoints.release_download(repo, tag, &candidate);
        match client.head_probe(&url).await {
            Ok((status, _)) if (200..400).contains(&status) => {
                return Ok(Some(candidate));
            }
            Ok((status, _)) if is_rate_limited_status(status) => {
                return Err(UpdateFetchError::RateLimited { status, url });
            }
            Ok((404, _)) => continue,
            Ok((status, _)) => {
                debug!(status, url = %url, "unexpected status probing release asset");
            }
            Err(e) => {
                debug!(url = %url, error = %e, "error probing release asset");
                return Err(UpdateFetchError::Other(e.to_string()));
            }
        }
    }
    Ok(None)
}

fn resolve_nightly_from_meta(
    pkg_ver: &str,
    build_channel: &str,
    build_sha: &str,
    meta: &UpdateMeta,
    page_url: String,
) -> UpdateInfo {
    let current = current_version_label(pkg_ver, build_channel, build_sha);
    let remote_sha = meta
        .sha
        .as_deref()
        .map(str::trim)
        .filter(|s| is_hex_sha(s))
        .map(short_sha);
    let latest = match &remote_sha {
        Some(sha) => format!("nightly-{sha}"),
        None => NIGHTLY_TAG.to_owned(),
    };
    let is_running_nightly = build_channel.eq_ignore_ascii_case("nightly");
    let local_sha = short_sha(build_sha.trim());
    let has_update = match &remote_sha {
        Some(sha) => !is_running_nightly || local_sha != *sha,
        None => !is_running_nightly,
    };
    UpdateInfo {
        current,
        latest,
        has_update,
        url: page_url,
        channel: "nightly".to_owned(),
    }
}

#[derive(Debug, Clone, Copy)]
struct BuildIdentity<'a> {
    pkg_ver: &'a str,
    channel: &'a str,
    sha: &'a str,
}

async fn check_stable_update_with(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    build: BuildIdentity<'_>,
    target_id: Option<&str>,
    expected_asset_for_ver: &impl Fn(&str) -> String,
    allow_equal_from_nightly: bool,
) -> Result<UpdateInfo, UpdateFetchError> {
    let current =
        current_version_label(build.pkg_ver, build.channel, build.sha);
    let is_running_nightly = build.channel.eq_ignore_ascii_case("nightly");

    match probe_latest_stable_tag(client, endpoints, GITHUB_REPO).await? {
        LatestTagProbe::Found(tag) => {
            let latest = tag.trim_start_matches(['v', 'V']).to_owned();
            let page_url = endpoints.tagged_release_page(GITHUB_REPO, &tag);
            let version_qualifies = !latest.is_empty()
                && (version_gt(&latest, build.pkg_ver)
                    || (allow_equal_from_nightly && is_running_nightly));
            if !version_qualifies {
                return Ok(UpdateInfo {
                    current,
                    latest,
                    has_update: false,
                    url: page_url,
                    channel: "stable".to_owned(),
                });
            }

            let asset_ready = match target_id {
                None => true,
                Some(tid) => {
                    let meta_url = endpoints.release_download(
                        GITHUB_REPO,
                        &tag,
                        &update_meta_filename(tid),
                    );
                    if fetch_update_meta(client, &meta_url).await?.is_some() {
                        true
                    } else {
                        let expected = expected_asset_for_ver(&latest);
                        if expected.is_empty() {
                            true
                        } else {
                            probe_asset_direct_ready(
                                client,
                                endpoints,
                                GITHUB_REPO,
                                &tag,
                                &expected,
                            )
                            .await?
                            .is_some()
                        }
                    }
                }
            };

            return Ok(UpdateInfo {
                current,
                latest,
                has_update: asset_ready,
                url: page_url,
                channel: "stable".to_owned(),
            });
        }
        LatestTagProbe::NotFound => {
            debug!(
                repo = GITHUB_REPO,
                "stable release probe returned 404; treating as no update available"
            );
            return Ok(UpdateInfo {
                latest: current.clone(),
                current,
                has_update: false,
                url: endpoints.latest_release_page(GITHUB_REPO),
                channel: "stable".to_owned(),
            });
        }
        LatestTagProbe::Fallback => {}
    }

    let api = endpoints.latest_release_api(GITHUB_REPO);
    let Some(release) =
        github_release_optional_with_client(client, &api).await?
    else {
        debug!(
            repo = GITHUB_REPO,
            "stable release API returned 404; treating as no update available"
        );
        return Ok(UpdateInfo {
            latest: current.clone(),
            current,
            has_update: false,
            url: endpoints.latest_release_page(GITHUB_REPO),
            channel: "stable".to_owned(),
        });
    };
    let mut info =
        resolve_stable_update(build.pkg_ver, build.channel, build.sha, release);
    if !allow_equal_from_nightly
        && is_running_nightly
        && !version_gt(&info.latest, build.pkg_ver)
    {
        info.has_update = false;
    }
    Ok(info)
}

async fn check_nightly_only_with(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    build: BuildIdentity<'_>,
    target_id: Option<&str>,
) -> Result<UpdateInfo, UpdateFetchError> {
    let page_url =
        endpoints.tagged_release_page(NIGHTLY_GITHUB_REPO, NIGHTLY_TAG);
    if let Some(tid) = target_id {
        let meta_url = endpoints.release_download(
            NIGHTLY_GITHUB_REPO,
            NIGHTLY_TAG,
            &update_meta_filename(tid),
        );
        if let Some(meta) = fetch_update_meta(client, &meta_url).await? {
            return Ok(resolve_nightly_from_meta(
                build.pkg_ver,
                build.channel,
                build.sha,
                &meta,
                page_url,
            ));
        }
    }

    let api = endpoints.tagged_release_api(NIGHTLY_GITHUB_REPO, NIGHTLY_TAG);
    let Some(release) =
        github_release_optional_with_client(client, &api).await?
    else {
        debug!(
            repo = NIGHTLY_GITHUB_REPO,
            "nightly release API returned 404; treating as no update available"
        );
        let current =
            current_version_label(build.pkg_ver, build.channel, build.sha);
        return Ok(UpdateInfo {
            latest: current.clone(),
            current,
            has_update: false,
            url: page_url,
            channel: "nightly".to_owned(),
        });
    };
    resolve_nightly_update(
        build.pkg_ver,
        build.channel,
        build.sha,
        Some(release),
        None,
    )
    .ok_or_else(|| {
        UpdateFetchError::Other("failed to resolve nightly release".to_owned())
    })
}

async fn check_nightly_update_with(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    build: BuildIdentity<'_>,
    target_id: Option<&str>,
    expected_asset_for_ver: &impl Fn(&str) -> String,
) -> Result<UpdateInfo, UpdateFetchError> {
    let (nightly_res, stable_res) = tokio::join!(
        check_nightly_only_with(client, endpoints, build, target_id),
        check_stable_update_with(
            client,
            endpoints,
            build,
            target_id,
            expected_asset_for_ver,
            false,
        ),
    );

    if let Ok(stable) = stable_res
        && stable.has_update
    {
        return Ok(stable);
    }

    match nightly_res {
        Ok(info) => Ok(info),
        Err(nightly_err) => Err(nightly_err),
    }
}

struct DownloadTarget {
    filename: String,
    url: String,
    expected_sha256: Option<String>,
}

async fn resolve_download_target_with(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    is_nightly: bool,
    version: &str,
    fallback_filename: &str,
    target_id: Option<&str>,
) -> Result<DownloadTarget, UpdateFetchError> {
    let (repo, tag) = if is_nightly {
        (NIGHTLY_GITHUB_REPO, NIGHTLY_TAG.to_owned())
    } else {
        (
            GITHUB_REPO,
            format!("v{}", version.trim_start_matches(['v', 'V'])),
        )
    };

    if let Some(tid) = target_id {
        let meta_url =
            endpoints.release_download(repo, &tag, &update_meta_filename(tid));
        match fetch_update_meta(client, &meta_url).await {
            Ok(Some(meta)) => {
                let filename = meta.filename.trim().to_owned();
                let url = endpoints.release_download(repo, &tag, &filename);
                let expected_sha256 =
                    meta.sha256.as_deref().and_then(normalize_sha256);
                return Ok(DownloadTarget {
                    filename,
                    url,
                    expected_sha256,
                });
            }
            Ok(None) => {
                if let Some(matched) = probe_asset_direct_ready(
                    client,
                    endpoints,
                    repo,
                    &tag,
                    fallback_filename,
                )
                .await?
                {
                    let url = endpoints.release_download(repo, &tag, &matched);
                    return Ok(DownloadTarget {
                        filename: matched,
                        url,
                        expected_sha256: None,
                    });
                }
            }
            Err(err) if err.is_rate_limited() => return Err(err),
            Err(err) => {
                debug!(
                    url = %meta_url,
                    error = %err.into_message(),
                    "failed to fetch update metadata before download; falling back to API"
                );
            }
        }
    }

    let api = endpoints.tagged_release_api(repo, &tag);
    let release = github_release_with_client(client, &api).await?;
    let asset = find_release_asset(&release, fallback_filename).ok_or_else(
        || {
            let available = available_asset_summary(&release);
            let msg = if available.is_empty() {
                format!("release asset not found: {fallback_filename}")
            } else {
                format!(
                    "release asset not found: {fallback_filename}; available: {available}"
                )
            };
            UpdateFetchError::Other(msg)
        },
    )?;
    let resolved_name = if is_safe_asset_filename(asset.name.trim()) {
        asset.name.trim().to_owned()
    } else {
        fallback_filename.to_owned()
    };
    Ok(DownloadTarget {
        filename: resolved_name,
        url: asset.browser_download_url.clone(),
        expected_sha256: None,
    })
}

#[cfg(test)]
fn release_asset_url(
    release: &GithubRelease,
    filename: &str,
) -> Result<String, String> {
    find_release_asset(release, filename)
        .map(|asset| asset.browser_download_url.clone())
        .ok_or_else(|| {
            let available = available_asset_summary(release);
            if available.is_empty() {
                format!("release asset not found: {filename}")
            } else {
                format!("release asset not found: {filename}; available: {available}")
            }
        })
}

/// Reset the update staging directory before downloading a fresh asset.
///
/// A previous interrupted download can leave a partial archive with the same
/// filename. Removing the whole staging tree first guarantees the following
/// extraction sees only files from the current update attempt.
fn reset_update_staging_dir(dir: &std::path::Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)
            .map_err(|e| format!("cleanup update directory: {e}"))?;
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("create download directory: {e}"))
}

/// Check GitHub for the latest release and compare it to the running version.
///
/// Prefers `github.com` redirect probes and per-platform static metadata assets
/// so routine checks consume zero unauthenticated `api.github.com` quota, only
/// falling back to the REST API for legacy releases without static metadata.
#[tauri::command]
pub async fn check_update() -> Result<UpdateInfo, String> {
    fetch_update_info().await
}

async fn fetch_update_info() -> Result<UpdateInfo, String> {
    let pkg_ver = env!("CARGO_PKG_VERSION");
    let channel = configured_update_channel();
    let client = build_updater_http_client()?;
    let endpoints = UpdateEndpoints::github();
    let target_id = platform_target_id();

    let build = BuildIdentity {
        pkg_ver,
        channel: BUILD_CHANNEL,
        sha: BUILD_SHA,
    };

    let info = match channel {
        etlp_config::UpdateChannel::Stable => check_stable_update_with(
            &client,
            &endpoints,
            build,
            target_id,
            &platform_asset_filename,
            true,
        )
        .await
        .map_err(|e| {
            let msg = e.into_message();
            debug!(error = %msg, "update check failed");
            format!("check update: {msg}")
        })?,
        etlp_config::UpdateChannel::Nightly => check_nightly_update_with(
            &client,
            &endpoints,
            build,
            target_id,
            &platform_asset_filename,
        )
        .await
        .map_err(|e| {
            let msg = e.into_message();
            debug!(error = %msg, "nightly update check failed");
            format!("check update: {msg}")
        })?,
    };

    info!(
        current = %info.current,
        latest = %info.latest,
        channel = %info.channel,
        has_update = info.has_update,
        "update check"
    );
    Ok(info)
}

// ── Background startup update check ───────────────────────────────────────────

/// Delay before the background startup update check runs (matches the original
/// frontend 120s quiet period after launch).
const STARTUP_UPDATE_CHECK_DELAY_SECS: u64 = 120;
/// Minimum interval between successful automatic update checks (6 hours).
const STARTUP_UPDATE_COOLDOWN_MS: u64 = 6 * 60 * 60 * 1000;
/// File under the data directory storing the last automatic check timestamp.
const STARTUP_UPDATE_STAMP_FILE: &str = "update-last-auto-check";

fn startup_update_cooldown_path() -> Option<PathBuf> {
    platform::data_dir().map(|dir| dir.join(STARTUP_UPDATE_STAMP_FILE))
}

/// Whether a previous automatic check recorded at `last_ms` still suppresses a
/// new one at `now_ms`.
fn auto_update_cooldown_active(last_ms: u64, now_ms: u64) -> bool {
    last_ms > 0
        && now_ms >= last_ms
        && now_ms.saturating_sub(last_ms) < STARTUP_UPDATE_COOLDOWN_MS
}

fn read_auto_update_stamp(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Return the latest background startup update-check result, if one has
/// completed in this app process. Non-consuming so a recreated window can show
/// the banner again (frontend dismiss/version filtering still applies).
#[tauri::command]
pub fn get_startup_update(state: State<'_, GuiState>) -> Option<UpdateInfo> {
    state
        .startup_update
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
}

/// Background startup update check, independent of WebView lifetime.
///
/// Runs once 120s after app start (including silent tray starts and after the
/// window has been destroyed), respects `gui.check_update`, the configured
/// update channel, and the 6-hour cooldown persisted in the data directory.
/// The result is stored in [`GuiState`] and broadcast as `update-available`
/// when it finds a newer release.
pub(crate) async fn run_startup_update_check(app: tauri::AppHandle) {
    tokio::time::sleep(std::time::Duration::from_secs(
        STARTUP_UPDATE_CHECK_DELAY_SECS,
    ))
    .await;

    let Some(cfg_dir) = platform::config_dir() else {
        return;
    };
    let config = match load_or_default_config(&cfg_dir) {
        Ok(c) => c,
        Err(e) => {
            debug!(error = %e, "startup update check skipped: unreadable config");
            return;
        }
    };
    if !config.gui.check_update {
        debug!("startup update check disabled by config");
        return;
    }

    let stamp_path = startup_update_cooldown_path();
    let now = now_unix_ms();
    if let Some(last) = stamp_path.as_deref().and_then(read_auto_update_stamp)
        && auto_update_cooldown_active(last, now)
    {
        debug!(last, "startup update check skipped: cooldown active");
        return;
    }

    match fetch_update_info().await {
        Ok(info) => {
            if let Some(path) = stamp_path.as_deref()
                && let Err(e) =
                    write_file_atomic(path, &now_unix_ms().to_string())
            {
                warn!(
                    path = %path.display(),
                    "cannot persist update check timestamp: {e}"
                );
            }
            {
                use tauri::Manager as _;
                let state = app.state::<GuiState>();
                if let Ok(mut slot) = state.startup_update.lock() {
                    *slot = Some(info.clone());
                }
            }
            if info.has_update {
                use tauri::Emitter as _;
                if let Err(e) = app.emit("update-available", &info) {
                    debug!(error = %e, "emit update-available failed");
                }
            }
        }
        Err(e) => {
            debug!(error = %e, "startup update check failed");
        }
    }
}

// ── Update download / install ─────────────────────────────────────────────────

/// Stable target identifier used for per-platform `update-meta-<target>.json`.
fn platform_target_id() -> Option<&'static str> {
    inner_target_id()
}

#[cfg(target_os = "macos")]
fn inner_target_id() -> Option<&'static str> {
    if cfg!(target_arch = "aarch64") {
        Some("macos-aarch64")
    } else {
        Some("macos-x64")
    }
}

#[cfg(target_os = "windows")]
fn inner_target_id() -> Option<&'static str> {
    if etlp_server::platform::is_portable() {
        Some("windows-portable")
    } else {
        Some("windows-setup-x64")
    }
}

#[cfg(target_os = "linux")]
fn inner_target_id() -> Option<&'static str> {
    Some("linux-amd64")
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
)))]
fn inner_target_id() -> Option<&'static str> {
    None
}

/// Asset filename for the current platform and installation mode.
fn platform_asset_filename(version: &str) -> String {
    inner_asset_name(version)
}

#[cfg(target_os = "macos")]
fn inner_asset_name(version: &str) -> String {
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x64"
    };
    format!("Kiseki_{version}_{arch}.dmg")
}

#[cfg(target_os = "windows")]
fn inner_asset_name(version: &str) -> String {
    if etlp_server::platform::is_portable() {
        format!("Kiseki-portable-x64-{version}.zip")
    } else {
        format!("Kiseki_{version}_x64-setup.exe")
    }
}

#[cfg(target_os = "linux")]
fn inner_asset_name(version: &str) -> String {
    format!("Kiseki_{version}_amd64.AppImage")
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
)))]
fn inner_asset_name(_version: &str) -> String {
    String::new()
}

/// Stream `url` into `dest` while computing SHA-256 in a single pass.
///
/// When `expected_sha256` is provided and does not match the downloaded bytes,
/// `dest` is closed and removed before returning an error so corrupt or
/// tampered archives never reach extraction/installation.
async fn download_to_path_with_sha256<F>(
    client: &reqwest::Client,
    url: &str,
    dest: &std::path::Path,
    expected_sha256: Option<&str>,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, u64),
{
    use sha2::{Digest as _, Sha256};
    use tokio::io::AsyncWriteExt as _;

    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("download request failed: {e}"))?;

    let status = resp.status().as_u16();
    if is_rate_limited_status(status) {
        return Err(format!(
            "{ERR_UPDATE_RATE_LIMITED} (HTTP {status}): {url}"
        ));
    }
    if !resp.status().is_success() {
        return Err(format!("download failed: HTTP {status}"));
    }

    // `Content-Length` is absent for chunked responses; `0` then renders as an
    // indeterminate bar on the frontend instead of a misleading percentage.
    let total = resp.content_length().unwrap_or(0);

    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("create download dir: {e}"))?;
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("create downloaded file: {e}"))?;

    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut last_emit = std::time::Instant::now();
    on_progress(0, total);

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("read response chunk: {e}"))?
    {
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("write downloaded file: {e}"))?;
        hasher.update(&chunk);
        received += chunk.len() as u64;
        if last_emit.elapsed() >= UPDATE_PROGRESS_INTERVAL {
            on_progress(received, total);
            last_emit = std::time::Instant::now();
        }
    }

    file.flush()
        .await
        .map_err(|e| format!("flush downloaded file: {e}"))?;
    // Close the file handle before any potential Windows `remove_file`.
    drop(file);

    if let Some(expected) = expected_sha256 {
        let actual = sha256_hex(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = tokio::fs::remove_file(dest).await;
            warn!(
                expected,
                actual,
                dest = %dest.display(),
                "downloaded update SHA-256 mismatch; removed corrupt file"
            );
            return Err(format!(
                "{ERR_UPDATE_CHECKSUM_MISMATCH}: expected {expected}, got {actual}"
            ));
        }
    }

    // Final frame: when the size was unknown, report `received` as the total so
    // the bar still settles at 100%.
    on_progress(received, received.max(total));
    Ok(())
}

/// Download `url` to `dest`, creating parent directories as needed.
///
/// Streams the body chunk by chunk so large assets are written incrementally
/// and `update-progress` events can report live download progress. Emits are
/// throttled to at most one per `PROGRESS_INTERVAL` to avoid flooding the
/// event channel on fast connections; the final 100% frame is always sent.
async fn download_file(
    app: &tauri::AppHandle,
    url: &str,
    dest: &std::path::Path,
    expected_sha256: Option<&str>,
) -> Result<(), String> {
    let client = build_updater_download_client()?;
    download_to_path_with_sha256(
        &client,
        url,
        dest,
        expected_sha256,
        |received, total| {
            emit_update_progress(app, "download", received, total)
        },
    )
    .await
}

/// Extract a zip archive to `output_dir`.
///
/// Path components containing `..` are rejected to prevent zip-slip attacks.
#[cfg(target_os = "windows")]
fn extract_zip(
    app: &tauri::AppHandle,
    zip_path: &std::path::Path,
    output_dir: &std::path::Path,
) -> Result<(), String> {
    use std::io::Read as _;

    let file = std::fs::File::open(zip_path)
        .map_err(|e| format!("open zip archive: {e}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("parse zip archive: {e}"))?;

    std::fs::create_dir_all(output_dir)
        .map_err(|e| format!("create extraction dir: {e}"))?;

    let entry_count = archive.len();
    emit_update_progress(app, "extract", 0, entry_count as u64);
    let mut last_emit = std::time::Instant::now();
    for i in 0..entry_count {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("read zip entry {i}: {e}"))?;

        let raw_name = entry.name().to_owned();
        let safe_rel: std::path::PathBuf = raw_name
            .trim_start_matches(['/', '\\'])
            .split(['/', '\\'])
            .filter(|seg| !seg.is_empty() && *seg != "..")
            .collect();
        let entry_path = output_dir.join(&safe_rel);

        if entry.is_dir() {
            std::fs::create_dir_all(&entry_path)
                .map_err(|e| format!("mkdir {}: {e}", entry_path.display()))?;
        } else {
            if let Some(parent) = entry_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("mkdir parent: {e}"))?;
            }
            let mut out = std::fs::File::create(&entry_path)
                .map_err(|e| format!("create {}: {e}", entry_path.display()))?;
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("read zip entry: {e}"))?;
            std::io::Write::write_all(&mut out, &buf)
                .map_err(|e| format!("write {}: {e}", entry_path.display()))?;
        }
        // Throttle per-entry progress like the download phase, while always
        // emitting the final frame so the bar settles at 100%.
        let done = (i + 1) as u64;
        if i + 1 == entry_count
            || last_emit.elapsed() >= UPDATE_PROGRESS_INTERVAL
        {
            emit_update_progress(app, "extract", done, entry_count as u64);
            last_emit = std::time::Instant::now();
        }
    }
    Ok(())
}

/// Launch the downloaded installer on the current platform.
///
/// Returns `Ok(true)` when the app is exiting to hand off to an installer or
/// helper script, or `Ok(false)` when a manual fallback (e.g. opening a DMG)
/// was launched while keeping the current app running.
fn apply_update_installer(
    app: &tauri::AppHandle,
    dest: &std::path::Path,
) -> Result<bool, String> {
    apply_installer_inner(app, dest)
}

#[cfg(any(target_os = "macos", test))]
const MACOS_UPDATE_SCRIPT: &str = r#"#!/bin/sh
# ETLP macOS auto-update: wait for the app to quit, atomically replace the
# installed bundle from the downloaded DMG (supporting cross-name rebrands such
# as Genshin.app -> Kiseki.app), then relaunch the new version.
set -e
PID="$1"
DMG="$2"
TARGET="${3%/}"
UPDATED=0
NEW=""
OLD=""
FINAL_TARGET="$TARGET"

# Wait for the running app to exit so its bundle can be replaced safely.
while kill -0 "$PID" 2>/dev/null; do sleep 0.3; done

MOUNT=$(mktemp -d /tmp/kiseki-update.XXXXXX)
cleanup() {
    rc=$?
    hdiutil detach "$MOUNT" >/dev/null 2>&1 || true
    rmdir "$MOUNT" 2>/dev/null || true
    if [ -n "$NEW" ]; then
        rm -rf "$NEW" 2>/dev/null || true
    fi
    if [ "$rc" -ne 0 ] && [ "$UPDATED" -eq 0 ]; then
        open "$DMG" >/dev/null 2>&1 || open -a "$TARGET" >/dev/null 2>&1 || true
    fi
    rm -f "$0"
}
trap cleanup EXIT

if ! hdiutil attach "$DMG" -nobrowse -noautoopen -mountpoint "$MOUNT" \
        >/dev/null 2>&1; then
    open "$DMG"
    UPDATED=1
    exit 0
fi

SRC=""
for candidate in "$MOUNT"/*.app; do
    if [ -d "$candidate" ]; then
        SRC="$candidate"
        break
    fi
done

if [ -z "$SRC" ]; then
    exit 1
fi

TARGET_DIR=$(dirname "$TARGET")
SRC_NAME=$(basename "$SRC")
FINAL_TARGET="${TARGET_DIR}/${SRC_NAME}"
NEW="${FINAL_TARGET}.new"
OLD="${FINAL_TARGET}.old"

rm -rf "$NEW" "$OLD"
ditto "$SRC" "$NEW"
xattr -dr com.apple.quarantine "$NEW" 2>/dev/null || true

TARGET_LOWER=$(printf '%s' "$TARGET" | tr '[:upper:]' '[:lower:]')
FINAL_LOWER=$(printf '%s' "$FINAL_TARGET" | tr '[:upper:]' '[:lower:]')

if [ "$FINAL_TARGET" = "$TARGET" ] || [ "$FINAL_LOWER" = "$TARGET_LOWER" ]; then
    mv "$TARGET" "$OLD"
    if mv "$NEW" "$FINAL_TARGET"; then
        rm -rf "$OLD"
        UPDATED=1
    else
        mv "$OLD" "$TARGET" || true
        exit 1
    fi
else
    HAD_EXISTING_FINAL=0
    if [ -e "$FINAL_TARGET" ] || [ -L "$FINAL_TARGET" ]; then
        mv "$FINAL_TARGET" "$OLD"
        HAD_EXISTING_FINAL=1
    fi
    if mv "$NEW" "$FINAL_TARGET"; then
        rm -rf "$OLD"
        UPDATED=1
        rm -rf "$TARGET" 2>/dev/null || true
    else
        if [ "$HAD_EXISTING_FINAL" -eq 1 ]; then
            mv "$OLD" "$FINAL_TARGET" || true
        fi
        exit 1
    fi
fi

open -a "$FINAL_TARGET"
"#;

#[cfg(target_os = "macos")]
fn apply_installer_inner(
    app: &tauri::AppHandle,
    dest: &std::path::Path,
) -> Result<bool, String> {
    // Resolve the running `.app` bundle from the executable path:
    // `<Bundle>.app/Contents/MacOS/<bin>` → the bundle is three levels up.
    let exe = std::env::current_exe()
        .map_err(|e| format!("resolve current exe: {e}"))?;
    let bundle = exe.ancestors().nth(3).filter(|p| {
        p.extension()
            .map(|e| e.eq_ignore_ascii_case("app"))
            .unwrap_or(false)
    });

    // Without a resolvable bundle (e.g. a `cargo run` dev build), fall back to
    // opening the DMG for a manual drag-install.
    let Some(bundle) = bundle else {
        open_dmg_fallback(dest)?;
        return Ok(false);
    };

    let pid = std::process::id();
    let script_path =
        std::env::temp_dir().join(format!("kiseki-update-{pid}.sh"));
    std::fs::write(&script_path, MACOS_UPDATE_SCRIPT)
        .map_err(|e| format!("write install script: {e}"))?;

    // Spawn detached via `/bin/sh` with positional arguments so arbitrary paths
    // (including `$`, backticks, quotes, or spaces) are never shell-expanded.
    std::process::Command::new("/bin/sh")
        .arg(&script_path)
        .arg(pid.to_string())
        .arg(dest)
        .arg(bundle)
        .spawn()
        .map_err(|e| format!("launch install script: {e}"))?;
    info!("macOS update helper launched; exiting to allow bundle swap");
    crate::request_app_exit(app);
    Ok(true)
}

/// Open the DMG in Finder so the user can drag-install manually. Used as the
/// macOS fallback whenever the silent in-place swap cannot be performed.
#[cfg(target_os = "macos")]
fn open_dmg_fallback(dest: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(dest)
        .spawn()
        .map_err(|e| format!("open DMG: {e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn quote_windows_arg(arg: &str) -> String {
    if arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_ascii_whitespace() || matches!(c, '"' | '\\'))
    {
        let mut quoted = String::from("\"");
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                    quoted.push('"');
                    backslashes = 0;
                }
                _ => {
                    quoted.push_str(&"\\".repeat(backslashes));
                    quoted.push(ch);
                    backslashes = 0;
                }
            }
        }
        quoted.push_str(&"\\".repeat(backslashes * 2));
        quoted.push('"');
        quoted
    } else {
        arg.to_owned()
    }
}

#[cfg(target_os = "windows")]
fn shell_execute_runas(
    exe: &std::path::Path,
    args: &[String],
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};

    let mut exe_wide: Vec<u16> = exe.as_os_str().encode_wide().collect();
    exe_wide.push(0);

    let arg_line = args
        .iter()
        .map(|arg| quote_windows_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let mut arg_wide: Vec<u16> = arg_line.encode_utf16().collect();
    arg_wide.push(0);

    // SAFETY: all UTF-16 buffers are null-terminated and outlive the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe_wide.as_ptr()),
            if args.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(arg_wide.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0.addr() > 32 {
        Ok(())
    } else {
        Err(format!(
            "runas failed with ShellExecuteW code {}",
            result.0.addr()
        ))
    }
}

#[cfg(target_os = "windows")]
fn should_retry_with_elevation(error: &std::io::Error) -> bool {
    const ERROR_ELEVATION_REQUIRED: i32 = 740;
    error.kind() == std::io::ErrorKind::PermissionDenied
        || error.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED)
}

#[cfg(target_os = "windows")]
fn windows_silent_install_args() -> Vec<String> {
    vec![String::from("/S"), String::from("/R")]
}

#[cfg(target_os = "windows")]
fn apply_installer_inner(
    app: &tauri::AppHandle,
    dest: &std::path::Path,
) -> Result<bool, String> {
    // Silent NSIS install with `/R` so Tauri's `.onInstSuccess` relaunches
    // the updated app as the desktop user once file replacement finishes.
    // Exit immediately so the installer can replace the locked executable
    // without a file-lock conflict.
    shell_execute_runas(dest, &windows_silent_install_args())?;

    crate::request_app_exit(app);
    Ok(true)
}

#[cfg(target_os = "windows")]
fn launch_portable_updater(
    updater_exe: &std::path::Path,
    pid: u32,
    tmp_dir: &std::path::Path,
    install_dir: &std::path::Path,
    current_exe: &std::path::Path,
) -> Result<(), String> {
    let args = vec![
        "--pid".to_owned(),
        pid.to_string(),
        "--update-dir".to_owned(),
        tmp_dir
            .to_str()
            .ok_or("update tmp dir contains non-UTF-8 path")?
            .to_owned(),
        "--install-dir".to_owned(),
        install_dir
            .to_str()
            .ok_or("install dir contains non-UTF-8 path")?
            .to_owned(),
        "--exe".to_owned(),
        current_exe
            .to_str()
            .ok_or("exe path contains non-UTF-8 path")?
            .to_owned(),
    ];

    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    match std::process::Command::new(updater_exe)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(_) => Ok(()),
        Err(e) if should_retry_with_elevation(&e) => {
            shell_execute_runas(updater_exe, &args)
        }
        Err(e) => Err(format!("launch updater.exe: {e}")),
    }
}

#[cfg(target_os = "linux")]
fn apply_installer_inner(
    app: &tauri::AppHandle,
    dest: &std::path::Path,
) -> Result<bool, String> {
    use std::os::unix::fs::PermissionsExt as _;

    let mut perms = std::fs::metadata(dest)
        .map_err(|e| format!("stat AppImage: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(dest, perms)
        .map_err(|e| format!("chmod AppImage: {e}"))?;

    let pid = std::process::id();

    // Wait for the running process to exit before launching the downloaded
    // AppImage so the single-instance lock is released first.
    let launch_downloaded = || -> Result<bool, String> {
        let script = r#"#!/bin/sh
set -e
PID="$1"
NEW="$2"
trap 'rm -f "$0"' EXIT
while kill -0 "$PID" 2>/dev/null; do sleep 0.3; done
"$NEW" &
"#;
        let script_path =
            std::env::temp_dir().join(format!("kiseki-update-launch-{pid}.sh"));
        std::fs::write(&script_path, script)
            .map_err(|e| format!("write launch script: {e}"))?;
        std::process::Command::new("/bin/sh")
            .arg(&script_path)
            .arg(pid.to_string())
            .arg(dest)
            .spawn()
            .map_err(|e| format!("launch AppImage helper: {e}"))?;
        crate::request_app_exit(app);
        Ok(true)
    };

    // The `APPIMAGE` env var holds the path of the running `.AppImage` file
    // (`current_exe()` instead points into the temporary squashfs mount). When
    // present, overwrite that file atomically via a detached helper.
    let Some(target) = std::env::var_os("APPIMAGE") else {
        return launch_downloaded();
    };

    let script = r#"#!/bin/sh
# ETLP Linux auto-update: wait for the app to quit, atomically overwrite the
# installed AppImage with the downloaded one, then relaunch it.
set -e
PID="$1"
NEW="$2"
TARGET="$3"
STAGED="${TARGET}.new"
UPDATED=0

cleanup() {
    rc=$?
    rm -f "$0" "$STAGED"
    if [ "$rc" -ne 0 ] && [ "$UPDATED" -eq 0 ]; then
        "$TARGET" >/dev/null 2>&1 &
    fi
}
trap cleanup EXIT

while kill -0 "$PID" 2>/dev/null; do sleep 0.3; done

cp -f "$NEW" "$STAGED"
chmod 0755 "$STAGED"
mv -f "$STAGED" "$TARGET"
UPDATED=1
"$TARGET" &
"#;

    let script_path =
        std::env::temp_dir().join(format!("kiseki-update-{pid}.sh"));
    std::fs::write(&script_path, script)
        .map_err(|e| format!("write install script: {e}"))?;
    std::process::Command::new("/bin/sh")
        .arg(&script_path)
        .arg(pid.to_string())
        .arg(dest)
        .arg(&target)
        .spawn()
        .map_err(|e| format!("launch install script: {e}"))?;
    info!("Linux update helper launched; exiting to allow AppImage swap");
    crate::request_app_exit(app);
    Ok(true)
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
)))]
fn apply_installer_inner(
    _app: &tauri::AppHandle,
    _dest: &std::path::Path,
) -> Result<bool, String> {
    Err("automatic update is not supported on this platform".to_owned())
}

/// Download the platform-appropriate release asset and launch the installer.
///
/// **Windows Portable**: downloads the portable zip, extracts it to
/// `update/tmp/`, launches `updater.exe` to perform the in-place swap while
/// the app exits, then quits.
///
/// **Installer builds** (NSIS / DMG / AppImage): downloads and launches the
/// platform installer. On Windows the app exits immediately so NSIS can
/// replace the locked executable.
#[tauri::command]
pub async fn download_and_apply_update(
    app: tauri::AppHandle,
    state: State<'_, GuiState>,
    version: String,
    channel: Option<String>,
) -> Result<bool, String> {
    let _update_guard = state
        .try_begin_update()
        .ok_or_else(|| "update already in progress".to_owned())?;

    let active_players = state.active_players();
    if active_players > 0 {
        warn!(
            active_players,
            "download_and_apply_update proceeding while player session is active"
        );
    }

    let is_nightly = channel
        .as_deref()
        .is_some_and(|c| c.eq_ignore_ascii_case("nightly"))
        || version.eq_ignore_ascii_case(NIGHTLY_TAG)
        || version.starts_with("nightly-");

    let asset_version = if is_nightly {
        NIGHTLY_TAG
    } else {
        version.as_str()
    };
    let filename = platform_asset_filename(asset_version);
    if filename.is_empty() {
        return Err(
            "automatic update is not supported on this platform".to_owned()
        );
    }

    let client = build_updater_http_client()?;
    let endpoints = UpdateEndpoints::github();
    let target = resolve_download_target_with(
        &client,
        &endpoints,
        is_nightly,
        &version,
        &filename,
        platform_target_id(),
    )
    .await
    .map_err(UpdateFetchError::into_message)?;

    // Portable installations stage updates inside the exe directory;
    // installer builds use the system temp directory (auto-cleaned on reboot).
    let dl_dir = etlp_server::platform::portable_update_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("kiseki-update"));

    let dl_dir_c = dl_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        reset_update_staging_dir(&dl_dir_c)
    })
    .await
    .map_err(|e| format!("cleanup update directory task panicked: {e}"))??;

    let dest = dl_dir.join(&target.filename);
    info!(
        url = %target.url,
        dest = %dest.display(),
        has_sha256 = target.expected_sha256.is_some(),
        "downloading update asset"
    );
    download_file(&app, &target.url, &dest, target.expected_sha256.as_deref())
        .await?;
    info!(dest = %dest.display(), "update asset downloaded");

    // Windows Portable: extract zip and delegate file-swap to updater.exe.
    #[cfg(target_os = "windows")]
    if etlp_server::platform::is_portable() {
        let tmp_dir = dl_dir.join("tmp");
        let dest_c = dest.clone();
        let tmp_c = tmp_dir.clone();
        let app_c = app.clone();
        tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
            if tmp_c.exists() {
                std::fs::remove_dir_all(&tmp_c)
                    .map_err(|e| format!("cleanup tmp dir: {e}"))?;
            }
            extract_zip(&app_c, &dest_c, &tmp_c)
        })
        .await
        .map_err(|e| format!("extract task panicked: {e}"))?
        .map_err(|e| format!("extract update zip: {e}"))?;

        // Signal the install stage so the frontend shows the "installing" toast
        // before the app exits to hand control to updater.exe.
        emit_update_progress(&app, "install", 0, 0);

        let current_exe = std::env::current_exe()
            .map_err(|e| format!("resolve current exe: {e}"))?;
        let install_dir = current_exe
            .parent()
            .ok_or("executable has no parent directory")?;
        let updater_exe = install_dir.join("updater.exe");

        if !updater_exe.exists() {
            return Err("updater.exe not found in the portable directory. \
                 Please re-download the portable package to get a version \
                 that includes the built-in updater."
                .to_owned());
        }

        // Run a staged copy of updater.exe from `update/` so the installed
        // `<install_dir>/updater.exe` is unlocked and can be overwritten by the
        // new release package without hitting a Windows sharing violation.
        let runner_exe = dl_dir.join("updater-runner.exe");
        std::fs::copy(&updater_exe, &runner_exe)
            .map_err(|e| format!("stage updater runner: {e}"))?;

        let pid = std::process::id();
        launch_portable_updater(
            &runner_exe,
            pid,
            &tmp_dir,
            install_dir,
            &current_exe,
        )?;

        info!("updater-runner.exe launched; exiting to allow file swap");
        crate::request_app_exit(&app);
        return Ok(true);
    }

    // Installer builds (DMG / NSIS / AppImage): announce the install stage, then
    // hand off to the platform installer (which relaunches the new version).
    emit_update_progress(&app, "install", 0, 0);
    apply_update_installer(&app, &dest)
}

/// Returns `true` when the process is running as a Windows Portable
/// installation (all paths are relative to the exe directory).
///
/// Always returns `false` on non-Windows platforms.
#[tauri::command]
pub fn check_is_portable() -> bool {
    etlp_server::platform::is_portable()
}

/// Font directories to scan, covering both system-wide and per-user locations.
///
/// User locations matter: fonts a user installs themselves (e.g. via Font Book
/// on macOS or the "Install for me" option on Windows) land under the home
/// directory and would otherwise be missed.
fn font_directories() -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    // Only macOS/Linux derive per-user font paths from the home directory;
    // Windows uses %LOCALAPPDATA% instead, so binding it there is unused.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let home = dirs::home_dir();

    #[cfg(target_os = "macos")]
    {
        dirs.push("/System/Library/Fonts".into());
        dirs.push("/System/Library/Fonts/Supplemental".into());
        dirs.push("/Library/Fonts".into());
        if let Some(h) = &home {
            dirs.push(h.join("Library/Fonts"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        dirs.push(r"C:\Windows\Fonts".into());
        // Per-user fonts (Windows 10 1809+): %LOCALAPPDATA%\Microsoft\Windows\Fonts.
        if let Some(local) = dirs::data_local_dir() {
            dirs.push(local.join("Microsoft").join("Windows").join("Fonts"));
        }
    }
    #[cfg(target_os = "linux")]
    {
        dirs.push("/usr/share/fonts".into());
        dirs.push("/usr/local/share/fonts".into());
        if let Some(h) = &home {
            dirs.push(h.join(".fonts"));
            dirs.push(h.join(".local/share/fonts"));
        }
    }

    dirs
}

/// Collect font files under `dir` recursively, up to `depth` levels deep.
///
/// Font directories (notably on Linux) nest by foundry/family, so a flat scan
/// would miss most files; the depth bound keeps the walk cheap and avoids
/// pathological recursion.
fn collect_font_files(
    dir: &std::path::Path,
    depth: u8,
    out: &mut Vec<std::path::PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                collect_font_files(&path, depth - 1, out);
            }
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "dfont") {
            out.push(path);
        }
    }
}

/// Read a font file and return its family name(s), preferring the typographic
/// family and a Latin-script name so the value matches what CSS `font-family`
/// expects. Falls back to nothing on parse failure (the caller keeps the stem).
fn font_family_names(path: &std::path::Path) -> Vec<String> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let face_count = ttf_parser::fonts_in_collection(&data).unwrap_or(1).max(1);
    let mut names: Vec<String> = Vec::new();
    for index in 0..face_count {
        if let Ok(face) = ttf_parser::Face::parse(&data, index)
            && let Some(name) = best_family_name(&face)
        {
            names.push(name);
        }
    }
    names
}

/// Pick the best family name from a parsed face: the typographic family (name
/// id 16) wins over the legacy family (id 1), and a Latin-script entry wins over
/// a localized one so the picker shows the Latin family name (e.g. "LXGW WenKai")
/// rather than its native-script name.
fn best_family_name(face: &ttf_parser::Face) -> Option<String> {
    use ttf_parser::name_id;
    let mut best: Option<(u8, bool, String)> = None;
    for name in face.names() {
        let priority = match name.name_id {
            name_id::TYPOGRAPHIC_FAMILY => 0u8,
            name_id::FAMILY => 1,
            _ => continue,
        };
        let Some(text) = name.to_string() else {
            continue;
        };
        let text = text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let is_latin = text.is_ascii();
        // Lower priority value and Latin script are preferred.
        let better = match &best {
            None => true,
            Some((bp, bl, _)) => {
                priority < *bp || (priority == *bp && is_latin && !*bl)
            }
        };
        if better {
            best = Some((priority, is_latin, text));
        }
    }
    best.map(|(_, _, text)| text)
}

/// Scan the system and per-user font directories for available family names.
///
/// Reads each file's real family name from its `name` table (so a font appears
/// under the name CSS expects, not its filename). Common cross-platform fonts
/// are prepended so they appear at the top of any picker.
///
/// This is CPU- and I/O-bound (it parses every font file), so it must never run
/// on the UI thread — see [`list_system_fonts`], which offloads it.
fn scan_system_fonts() -> Vec<String> {
    let mut fonts: Vec<String> = Vec::new();

    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for dir in font_directories() {
        collect_font_files(&dir, 4, &mut files);
    }
    for file in &files {
        let parsed = font_family_names(file);
        if parsed.is_empty() {
            // Parse failed (e.g. a .dfont resource fork): fall back to the stem.
            if let Some(stem) = file.file_stem().and_then(|s| s.to_str()) {
                fonts.push(stem.to_owned());
            }
        } else {
            fonts.extend(parsed);
        }
    }

    // Always include safe cross-platform presets at the top
    let presets = [
        "system-ui",
        "-apple-system",
        "SF Pro Text",
        "Helvetica Neue",
        "Arial",
        "Segoe UI",
        "Roboto",
        "Noto Sans CJK SC",
        "PingFang SC",
        "Microsoft YaHei",
        "Source Han Sans SC",
    ];
    for p in presets.iter().rev() {
        let s = p.to_string();
        if !fonts.contains(&s) {
            fonts.insert(0, s);
        }
    }

    fonts.sort();
    fonts.dedup();
    fonts
}

/// List the available font families on the current system.
///
/// The scan ([`scan_system_fonts`]) parses every installed font file, which can
/// take hundreds of milliseconds. As a synchronous Tauri command it would run on
/// the main thread and freeze the UI (notably when opening the System tab), so
/// it is offloaded to the blocking pool and the result is cached for the process
/// lifetime — repeat calls (e.g. revisiting the tab) return instantly.
#[tauri::command]
pub async fn list_system_fonts() -> Vec<String> {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    if let Some(cached) = CACHE.get() {
        return cached.clone();
    }
    let fonts = tauri::async_runtime::spawn_blocking(scan_system_fonts)
        .await
        .unwrap_or_default();
    CACHE.get_or_init(|| fonts).clone()
}

// ── System ─────────────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn set_autostart(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<(), String> {
    if enabled {
        crate::enable_autostart(&app)?;
    } else {
        crate::disable_autostart(&app)?;
    }
    // The OS registration is the single source of truth — nothing to persist.
    Ok(())
}

#[tauri::command]
pub async fn get_autostart(app: tauri::AppHandle) -> Result<bool, String> {
    // Query the OS directly so the reported state always matches the real
    // registration (including the quoted Windows Run value).
    crate::is_autostart_enabled(&app)
}

// ── Helpers ────────────────────────────────────────────────────────────────────

fn config_file_path() -> Result<PathBuf, String> {
    let dir = platform::config_dir().ok_or_else(err_no_config_dir)?;
    // Resolve to the config the app loaded so "edit config" opens the file the
    // user is actually using, not an empty shadow `config.toml`.
    Ok(etlp_config::existing_config_path(&dir)
        .unwrap_or_else(|| dir.join("config.toml")))
}

/// Load config, falling back to in-memory defaults when no file exists.
///
/// This function never creates or writes config files. Materializing a missing
/// config must go through [`load_or_create_config_with_state`] so the
/// unknown-baseline sentinel is recorded, active Trakt device-auth polls are
/// cancelled when the effective Client ID changes, and cached tokens are
/// reconciled through [`reconcile_trakt_client_id`].
///
/// IO and parse errors are returned to the caller with the file path and the
/// underlying reason, and the existing file on disk is left untouched so a
/// later save can never overwrite a recoverable hand-edited config with
/// defaults.
pub(crate) fn load_or_default_config(
    cfg_dir: &std::path::Path,
) -> Result<Config, String> {
    use etlp_config::ConfigError;
    match Config::load_from_dir(cfg_dir) {
        Ok(c) => Ok(c),
        Err(ConfigError::NotFound(_)) => {
            let path = cfg_dir.join("config.toml");
            debug!(
                path = %path.display(),
                "config missing; using in-memory defaults"
            );
            Ok(Config::with_defaults(path))
        }
        Err(ConfigError::Io { path, source }) => {
            error!(
                path = %path.display(),
                "config IO error: {source}"
            );
            Err(format!("read config {}: {source}", path.display()))
        }
        Err(ConfigError::Parse { path, source }) => {
            error!(
                path = %path.display(),
                "config parse error: {source}"
            );
            Err(format!("parse config {}: {source}", path.display()))
        }
    }
}

/// Materialize a missing config (with the unknown-baseline sentinel written
/// first), then reconcile the effective Trakt Client ID: cancel any active
/// device-auth poll on change and invalidate tokens bound to a different app.
///
/// Returns an error when the config cannot be published (including a failure to
/// record the unknown-baseline sentinel); the default config is never published
/// without the sentinel. Token-cleanup errors are returned as `Some(error)` so
/// callers can decide whether they are fatal.
async fn load_or_create_config_with_state(
    state: &GuiState,
    cfg_dir: &std::path::Path,
) -> Result<(Config, Option<String>), String> {
    let data_dir = platform::data_dir().ok_or_else(err_no_data_dir)?;
    load_or_create_config_with_state_at(state, cfg_dir, &data_dir).await
}

/// Testable core of [`load_or_create_config_with_state`] with explicit config
/// and data directories.
async fn load_or_create_config_with_state_at(
    state: &GuiState,
    cfg_dir: &std::path::Path,
    data_dir: &std::path::Path,
) -> Result<(Config, Option<String>), String> {
    if etlp_config::existing_config_path(cfg_dir).is_none() {
        let path = cfg_dir.join("config.toml");
        write_default_config(&path)?;
    }
    let config = load_or_default_config(cfg_dir)?;
    let next = effective_trakt_client_id(&config);
    let _ = sync_trakt_effective_client_id(state, &next);
    let token_path = data_dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
    let cleanup = match reconcile_trakt_token_at_with_baseline(
        state,
        &config,
        &token_path,
        Some(cfg_dir),
    )
    .await
    {
        Ok(()) => None,
        Err(e) => {
            warn!("trakt credential reconciliation failed: {e}");
            Some(e)
        }
    };
    Ok((config, cleanup))
}

/// Read wrapper used by UI startup: log and continue after non-fatal
/// credential cleanup errors, and when a missing config cannot be published,
/// run with in-memory defaults while still cancelling any active poll for the
/// resulting effective Client ID. No token is deleted because no
/// unknown-baseline marker exists on this fallback path.
async fn load_config_for_read(
    state: &GuiState,
    cfg_dir: &std::path::Path,
) -> Result<Config, String> {
    match load_or_create_config_with_state(state, cfg_dir).await {
        Ok((config, None)) => Ok(config),
        Ok((config, Some(e))) => {
            warn!(
                "trakt credential cleanup failed (continuing with loaded config): {e}"
            );
            Ok(config)
        }
        Err(e) if etlp_config::existing_config_path(cfg_dir).is_none() => {
            warn!(
                "cannot persist default config ({e}); running with in-memory defaults"
            );
            let defaults = Config::with_defaults(cfg_dir.join("config.toml"));
            let next = effective_trakt_client_id(&defaults);
            let _ = sync_trakt_effective_client_id(state, &next);
            Ok(defaults)
        }
        Err(e) => Err(e),
    }
}

pub(crate) fn write_default_config(
    path: &std::path::Path,
) -> Result<(), String> {
    let template = default_config_template();
    write_default_config_with_template(path, &template)
}

/// Write a default config, first establishing the unknown-baseline sentinel
/// when the file does not exist yet. If the sentinel cannot be written, the
/// config file is not published.
fn write_default_config_with_template(
    path: &std::path::Path,
    template: &str,
) -> Result<(), String> {
    if !path.exists() {
        let cfg_dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        record_trakt_unknown_baseline_sentinel(cfg_dir)?;
    }
    match etlp_config::write_config_str(path, template) {
        Ok(()) => {
            debug!(path = %path.display(), "default config written");
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let tmp = std::env::temp_dir().join(format!(
                "etlp-default-config-{}.toml",
                std::process::id()
            ));
            etlp_config::write_config_str(&tmp, template)
                .map_err(|e| format!("write temp default config: {e}"))?;
            crate::config_patch::copy_elevated_and_cleanup(&tmp, path)
        }
        Err(e) => {
            error!(path = %path.display(), "write default config failed: {e}");
            Err(format!("write default config: {e}"))
        }
    }
}

/// Template used to seed a brand-new config; always the embedded default so a
/// fresh install is deterministic and never adopts unrelated files.
fn default_config_template() -> String {
    include_str!("../default_config.toml").to_owned()
}

#[cfg(test)]
mod tests {
    use super::{
        GithubRelease, GithubReleaseAsset, GuiState, configured_listen_port,
        effective_update_channel, is_listen_port_field, listen_port_changed,
        needs_server_reload, platform_asset_filename, read_lines_before,
        release_asset_url, resolve_nightly_update, resolve_stable_update,
        scan_system_fonts, should_refresh_log_masker, version_gt,
    };
    use std::io::Write as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn embedded_default_config_template_parses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        etlp_config::write_config_str(&path, &super::default_config_template())
            .expect("write default template");
        let cfg = etlp_config::Config::load_file(&path).expect("load template");
        assert_eq!(cfg.dev.log_level, "info");
        assert!(!cfg.dev.kill_process_at_start);
        assert!(cfg.dev.log_file.is_none());
        assert_eq!(cfg.server.listen_port, 58_000);
        assert!(!cfg.gui.onboarding_completed);
        assert!(!cfg.dev.proxy_enabled);
    }

    #[test]
    fn listen_port_field_is_detected_exactly() {
        assert!(is_listen_port_field("server", "listen_port"));
        assert!(!is_listen_port_field("server", "other"));
        assert!(!is_listen_port_field("dev", "listen_port"));
    }

    #[test]
    fn server_reload_fields_cover_network_and_download_settings() {
        for (sec, key) in [
            ("dev", "proxy_http"),
            ("dev", "proxy_https"),
            ("dev", "proxy_enabled"),
            ("dev", "skip_certificate_verify"),
            ("dev", "user_agent"),
            ("gui", "speed_limit_mb"),
            ("gui", "server_cache_path"),
        ] {
            assert!(
                needs_server_reload(sec, key),
                "expected {sec}.{key} to trigger reload"
            );
        }
        assert!(!needs_server_reload("emby", "fullscreen"));
        assert!(!needs_server_reload("dev", "log_level"));
    }

    #[test]
    fn log_masker_refresh_covers_toggle_users_and_media_token() {
        for (sec, key) in [
            ("dev", "mix_log"),
            ("dev", "http_server_token"),
            ("bangumi", "username"),
            ("trakt", "user_name"),
        ] {
            assert!(
                should_refresh_log_masker(sec, key),
                "expected {sec}.{key} to refresh live log masker"
            );
        }
        assert!(!should_refresh_log_masker("dev", "log_level"));
        assert!(!should_refresh_log_masker("emby", "player"));
    }

    #[test]
    fn listen_port_change_detector_ignores_equal_ports() {
        assert!(!listen_port_changed(58_000, 58_000));
        assert!(listen_port_changed(58_000, 58_001));
    }

    #[test]
    fn configured_listen_port_reads_normalized_value() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[server]\nlisten_port = 70000\n")
            .expect("write config");

        let port = configured_listen_port(dir.path()).expect("port");
        assert_eq!(port, u16::MAX);
    }

    #[tokio::test]
    async fn lifecycle_lock_serializes_concurrent_port_work() {
        let state = Arc::new(GuiState::new_for_test());
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();

        for _ in 0..8 {
            let state = Arc::clone(&state);
            let active = Arc::clone(&active);
            let max_active = Arc::clone(&max_active);
            tasks.push(tokio::spawn(async move {
                let _guard = state.lifecycle_lock.lock().await;
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }

        for task in tasks {
            task.await.expect("task");
        }

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn scan_always_includes_cross_platform_presets() {
        // Presets are prepended regardless of what is installed, so the picker
        // is never empty even on a machine with no scannable font files.
        let fonts = scan_system_fonts();
        for preset in ["system-ui", "Arial", "PingFang SC"] {
            assert!(
                fonts.iter().any(|f| f == preset),
                "missing preset: {preset}"
            );
        }
        // Output must be sorted and de-duplicated.
        let mut sorted = fonts.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(fonts, sorted);
    }

    #[test]
    fn version_gt_compares_numeric_components() {
        assert!(version_gt("0.0.3", "0.0.2"));
        assert!(version_gt("0.1.0", "0.0.9"));
        assert!(version_gt("1.0.0", "0.9.9"));
        assert!(!version_gt("0.0.2", "0.0.2"));
        assert!(!version_gt("0.0.2", "0.0.3"));
        // Missing trailing components count as zero.
        assert!(version_gt("1.2", "1.1.9"));
        assert!(!version_gt("1.2", "1.2.0"));
    }

    #[test]
    fn release_asset_url_uses_github_asset_metadata() {
        let release = GithubRelease {
            tag_name: "v0.4.0".to_owned(),
            name: None,
            target_commitish: None,
            html_url: None,
            assets: vec![
                GithubReleaseAsset {
                    name: "Kiseki_0.4.0_x64-setup.exe".to_owned(),
                    browser_download_url: "https://download/setup".to_owned(),
                    label: None,
                },
                GithubReleaseAsset {
                    name: "Kiseki_0.4.0_aarch64.dmg".to_owned(),
                    browser_download_url: "https://download/dmg".to_owned(),
                    label: None,
                },
                GithubReleaseAsset {
                    name: "Kiseki-portable-x64-v0.4.0.zip".to_owned(),
                    browser_download_url: "https://download/portable"
                        .to_owned(),
                    label: None,
                },
            ],
        };

        assert_eq!(
            release_asset_url(&release, "Kiseki_0.4.0_aarch64.dmg")
                .expect("asset"),
            "https://download/dmg"
        );
        assert_eq!(
            release_asset_url(&release, "Kiseki-portable-x64-0.4.0.zip")
                .expect("portable asset"),
            "https://download/portable"
        );
        assert!(release_asset_url(&release, "missing.AppImage").is_err());
    }

    fn current_platform_asset(
        version: &str,
        label: Option<&str>,
    ) -> Vec<GithubReleaseAsset> {
        let name = platform_asset_filename(version);
        if name.is_empty() {
            Vec::new()
        } else {
            vec![GithubReleaseAsset {
                name,
                browser_download_url: "https://download/current".to_owned(),
                label: label.map(ToOwned::to_owned),
            }]
        }
    }

    #[test]
    fn dual_channel_update_resolution() {
        let nightly = GithubRelease {
            tag_name: "nightly".to_owned(),
            name: Some("Nightly (abcdef1)".to_owned()),
            target_commitish: Some("main".to_owned()),
            html_url: Some("https://nightly/release".to_owned()),
            assets: current_platform_asset("nightly", None),
        };
        let stable_same = GithubRelease {
            tag_name: "v0.1.7".to_owned(),
            name: None,
            target_commitish: None,
            html_url: Some("https://stable/0.1.7".to_owned()),
            assets: current_platform_asset("0.1.7", None),
        };
        let stable_newer = GithubRelease {
            tag_name: "v0.1.8".to_owned(),
            name: None,
            target_commitish: None,
            html_url: Some("https://stable/0.1.8".to_owned()),
            assets: current_platform_asset("0.1.8", None),
        };

        // Stable build on Nightly channel picks up nightly when stable is not newer.
        let info = resolve_nightly_update(
            "0.1.7",
            "stable",
            "1111111",
            Some(nightly),
            Some(stable_same),
        )
        .expect("update info");
        assert!(info.has_update);
        assert_eq!(info.channel, "nightly");
        assert_eq!(info.latest, "nightly-abcdef1");

        // Nightly build with matching SHA is up to date.
        let nightly_same = GithubRelease {
            tag_name: "nightly".to_owned(),
            name: Some("Nightly (abcdef1)".to_owned()),
            target_commitish: None,
            html_url: None,
            assets: current_platform_asset("nightly", Some("nightly-abcdef1")),
        };
        let info = resolve_nightly_update(
            "0.1.7",
            "nightly",
            "abcdef1",
            Some(nightly_same),
            None,
        )
        .expect("update info");
        assert!(!info.has_update);
        assert_eq!(info.current, "0.1.7-nightly+abcdef1");
        assert_eq!(info.latest, "nightly-abcdef1");

        // Upstream newer stable takes priority even on Nightly channel once its
        // asset for the current platform is available.
        let nightly_old = GithubRelease {
            tag_name: "nightly".to_owned(),
            name: Some("Nightly (abcdef1)".to_owned()),
            target_commitish: None,
            html_url: None,
            assets: current_platform_asset("nightly", Some("nightly-abcdef1")),
        };
        let info = resolve_nightly_update(
            "0.1.7",
            "nightly",
            "abcdef1",
            Some(nightly_old),
            Some(stable_newer),
        )
        .expect("update info");
        assert!(info.has_update);
        assert_eq!(info.channel, "stable");
        assert_eq!(info.latest, "0.1.8");

        // Nightly build switched to Stable channel offers the latest stable
        // release even when the numeric version matches (so users can switch
        // back to Stable at any time).
        let stable_same_version = GithubRelease {
            tag_name: "v0.1.7".to_owned(),
            name: None,
            target_commitish: None,
            html_url: None,
            assets: current_platform_asset("0.1.7", None),
        };
        let info = resolve_stable_update(
            "0.1.7",
            "nightly",
            "abcdef1",
            stable_same_version,
        );
        assert!(info.has_update);
        assert_eq!(info.channel, "stable");
        assert_eq!(info.latest, "0.1.7");

        // Stable build on Stable channel with the same version is up to date.
        let stable_already_current = GithubRelease {
            tag_name: "v0.1.7".to_owned(),
            name: None,
            target_commitish: None,
            html_url: None,
            assets: current_platform_asset("0.1.7", None),
        };
        let info = resolve_stable_update(
            "0.1.7",
            "stable",
            "abcdef1",
            stable_already_current,
        );
        assert!(!info.has_update);
        assert_eq!(info.channel, "stable");
        assert_eq!(info.latest, "0.1.7");

        let stable_newer_version = GithubRelease {
            tag_name: "v0.1.8".to_owned(),
            name: None,
            target_commitish: None,
            html_url: None,
            assets: current_platform_asset("0.1.8", None),
        };
        let info = resolve_stable_update(
            "0.1.7",
            "nightly",
            "abcdef1",
            stable_newer_version,
        );
        assert!(info.has_update);
        assert_eq!(info.channel, "stable");
        assert_eq!(info.latest, "0.1.8");

        // Unconfigured channel follows the running build's channel; explicit
        // user configuration always wins.
        assert_eq!(
            effective_update_channel(None, "nightly"),
            etlp_config::UpdateChannel::Nightly
        );
        assert_eq!(
            effective_update_channel(None, "stable"),
            etlp_config::UpdateChannel::Stable
        );
        assert_eq!(
            effective_update_channel(
                Some(etlp_config::UpdateChannel::Stable),
                "nightly"
            ),
            etlp_config::UpdateChannel::Stable
        );
        assert_eq!(
            effective_update_channel(
                Some(etlp_config::UpdateChannel::Nightly),
                "stable"
            ),
            etlp_config::UpdateChannel::Nightly
        );

        // When nightly fetch fails and upstream has no newer stable, do not
        // falsely offer a same-version stable downgrade.
        let stable_same_fallback = GithubRelease {
            tag_name: "v0.1.7".to_owned(),
            name: None,
            target_commitish: None,
            html_url: None,
            assets: current_platform_asset("0.1.7", None),
        };
        assert!(
            resolve_nightly_update(
                "0.1.7",
                "nightly",
                "abcdef1",
                None,
                Some(stable_same_fallback),
            )
            .is_none()
        );
    }

    #[test]
    fn update_resolution_gates_on_platform_asset_and_per_asset_sha() {
        // Stable release without the current platform's asset must not offer
        // an update yet (prevents 404 while slower runners are still building).
        let stable_pending = GithubRelease {
            tag_name: "v0.1.9".to_owned(),
            name: None,
            target_commitish: None,
            html_url: Some("https://stable/0.1.9".to_owned()),
            assets: vec![],
        };
        let info =
            resolve_stable_update("0.1.7", "stable", "abcdef1", stable_pending);
        assert!(!info.has_update);

        // Nightly release title moved to new commit `2222222`, but the current
        // platform's asset still carries `nightly-1111111` (e.g. macOS queued):
        // must not prompt a reinstall loop.
        let nightly_partial = GithubRelease {
            tag_name: "nightly".to_owned(),
            name: Some("Nightly (2222222)".to_owned()),
            target_commitish: Some("2222222".to_owned()),
            html_url: Some("https://nightly/release".to_owned()),
            assets: current_platform_asset("nightly", Some("nightly-1111111")),
        };
        let stable_pending_for_nightly = GithubRelease {
            tag_name: "v0.1.9".to_owned(),
            name: None,
            target_commitish: None,
            html_url: Some("https://stable/0.1.9".to_owned()),
            assets: vec![],
        };
        let info = resolve_nightly_update(
            "0.1.7",
            "nightly",
            "1111111",
            Some(nightly_partial),
            Some(stable_pending_for_nightly),
        )
        .expect("update info");
        assert!(!info.has_update);
        assert_eq!(info.channel, "nightly");
        assert_eq!(info.latest, "nightly-1111111");

        // Once the current platform's asset label updates to include the new
        // commit SHA (e.g. `<filename> (2222222)`), the client detects the
        // update.
        let nightly_updated = GithubRelease {
            tag_name: "nightly".to_owned(),
            name: Some("Nightly (2222222)".to_owned()),
            target_commitish: Some("2222222".to_owned()),
            html_url: Some("https://nightly/release".to_owned()),
            assets: current_platform_asset(
                "nightly",
                Some("Kiseki-portable-x64-nightly.zip (2222222)"),
            ),
        };
        let info = resolve_nightly_update(
            "0.1.7",
            "nightly",
            "1111111",
            Some(nightly_updated),
            None,
        )
        .expect("update info");
        assert!(info.has_update);
        assert_eq!(info.latest, "nightly-2222222");

        // Nightly release missing the current platform's asset must not offer
        // an update.
        let nightly_missing_asset = GithubRelease {
            tag_name: "nightly".to_owned(),
            name: Some("Nightly (2222222)".to_owned()),
            target_commitish: Some("2222222".to_owned()),
            html_url: None,
            assets: vec![],
        };
        let info = resolve_nightly_update(
            "0.1.7",
            "nightly",
            "1111111",
            Some(nightly_missing_asset),
            None,
        )
        .expect("update info");
        assert!(!info.has_update);
    }

    fn write_tmp(content: &str) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new().expect("tempfile");
        f.write_all(content.as_bytes()).expect("write");
        f.flush().expect("flush");
        f
    }

    #[test]
    fn tail_returns_last_n_lines() {
        let f = write_tmp("a\nb\nc\nd\ne\n");
        let len = f.path().metadata().unwrap().len();
        let (start, lines, offsets) =
            read_lines_before(f.path(), len, 2).unwrap();
        assert_eq!(lines, vec!["d".to_owned(), "e".to_owned()]);
        // "d\n" begins at byte 6 ("a\nb\nc\n" == 6 bytes).
        assert_eq!(start, 6);
        assert_eq!(offsets, vec![6, 8]);
    }

    #[test]
    fn tail_clamps_to_available_lines() {
        let f = write_tmp("only\ntwo\n");
        let len = f.path().metadata().unwrap().len();
        let (start, lines, offsets) =
            read_lines_before(f.path(), len, 10).unwrap();
        assert_eq!(lines, vec!["only".to_owned(), "two".to_owned()]);
        assert_eq!(start, 0); // file head reached
        assert_eq!(offsets, vec![0, 5]);
    }

    #[test]
    fn paging_before_offset_returns_older_lines() {
        let f = write_tmp("a\nb\nc\nd\ne\n");
        let len = f.path().metadata().unwrap().len();
        // First page: last 2 lines, starting at byte 6.
        let (start, _, _) = read_lines_before(f.path(), len, 2).unwrap();
        // Older page ending just before byte 6.
        let (older_start, older, older_offsets) =
            read_lines_before(f.path(), start, 2).unwrap();
        assert_eq!(older, vec!["b".to_owned(), "c".to_owned()]);
        assert_eq!(older_start, 2); // "b\n" begins at byte 2
        assert_eq!(older_offsets, vec![2, 4]);
    }

    #[test]
    fn crlf_endings_are_trimmed() {
        let f = write_tmp("x\r\ny\r\n");
        let len = f.path().metadata().unwrap().len();
        let (_, lines, offsets) = read_lines_before(f.path(), len, 5).unwrap();
        assert_eq!(lines, vec!["x".to_owned(), "y".to_owned()]);
        assert_eq!(offsets, vec![0, 3]);
    }

    #[test]
    fn multibyte_utf8_offsets_are_exact() {
        let f = write_tmp("中文\n日本語\n");
        let len = f.path().metadata().unwrap().len();
        let (start, lines, offsets) =
            read_lines_before(f.path(), len, 5).unwrap();
        assert_eq!(lines, vec!["中文".to_owned(), "日本語".to_owned()]);
        assert_eq!(start, 0);
        // "中文" = 6 bytes + '\n' = 7; "日本語" = 9 bytes.
        assert_eq!(offsets, vec![0, 7]);
    }

    #[test]
    fn read_log_lines_since_handles_missing_idle_append_and_truncate() {
        use crate::commands::read_log_lines_since;
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.log");
        assert_eq!(
            read_log_lines_since(&missing, 42).unwrap(),
            (vec![], vec![], 0)
        );

        let path = dir.path().join("app.log");
        std::fs::write(&path, "line1\nline2\n").unwrap();
        let len1 = std::fs::metadata(&path).unwrap().len();
        // Idle: same offset returns empty and preserves offset.
        assert_eq!(
            read_log_lines_since(&path, len1).unwrap(),
            (vec![], vec![], len1)
        );

        // Append: reads only the newly appended bytes.
        std::fs::write(&path, "line1\nline2\nline3\n").unwrap();
        let len2 = std::fs::metadata(&path).unwrap().len();
        assert_eq!(
            read_log_lines_since(&path, len1).unwrap(),
            (vec!["line3".to_owned()], vec![len1], len2)
        );

        // Truncated to zero: wraps cursor back to 0.
        std::fs::write(&path, "").unwrap();
        assert_eq!(
            read_log_lines_since(&path, len2).unwrap(),
            (vec![], vec![], 0)
        );

        // Rotated / shrunk to smaller non-empty file: reads from head.
        std::fs::write(&path, "new\n").unwrap();
        let len3 = std::fs::metadata(&path).unwrap().len();
        assert_eq!(
            read_log_lines_since(&path, len2).unwrap(),
            (vec!["new".to_owned()], vec![0], len3)
        );
    }

    #[test]
    fn read_log_lines_since_caps_backlog_and_rotation_wrap_reads() {
        use crate::commands::{
            LOG_INCREMENTAL_READ_CAP_BYTES, read_log_lines_since,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        let line = format!("{}\n", "a".repeat(599));
        let count = 700usize;
        let content: String =
            std::iter::repeat_n(line.as_str(), count).collect();
        std::fs::write(&path, &content).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(len > LOG_INCREMENTAL_READ_CAP_BYTES);

        // Rotation wrap (cursor now beyond the new file length) and a plain
        // backlog read (cursor at 0) must both return only the bounded tail.
        for since in [len + 1, 0] {
            let (lines, offsets, next_bytes) =
                read_log_lines_since(&path, since).unwrap();
            assert_eq!(next_bytes, len);
            assert!(!lines.is_empty());
            assert!(lines.len() < count, "entire file must not be returned");
            let total_bytes: usize = lines.iter().map(|l| l.len() + 1).sum();
            assert!(total_bytes <= LOG_INCREMENTAL_READ_CAP_BYTES as usize);
            // Offsets stay absolute and point at whole lines in the file.
            let raw = std::fs::read(&path).unwrap();
            assert_eq!(offsets.len(), lines.len());
            for (line_text, off) in lines.iter().zip(offsets.iter()) {
                let start = *off as usize;
                assert!(start > 0 || since == 0);
                let end = start + line_text.len();
                assert_eq!(&raw[start..end], line_text.as_bytes());
                assert_eq!(raw[end], b'\n');
            }
            assert!(
                matches!(offsets.windows(2), _ if offsets.windows(2).all(|w| w[0] < w[1]))
            );
        }
    }

    #[test]
    fn clear_cache_tree_preserves_nested_backup_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let nested = cache.join("sub");
        let backup = nested.join("backup");
        std::fs::create_dir_all(&backup).unwrap();
        let keep = backup.join("config.toml.bak");
        let drop_nested = nested.join("temp.bin");
        let drop_root = cache.join("other.bin");
        std::fs::write(&keep, b"backup").unwrap();
        std::fs::write(&drop_nested, b"1234").unwrap();
        std::fs::write(&drop_root, b"56789").unwrap();

        let (freed, errors) =
            crate::commands::clear_cache_tree(&cache, Some(&backup));
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(freed, 9);
        assert!(keep.exists());
        assert!(!drop_nested.exists());
        assert!(!drop_root.exists());
        assert!(nested.exists());
        assert!(backup.exists());
    }

    #[test]
    fn windows_drag_helpers_respect_swap_and_bitmask() {
        use crate::commands::{
            is_key_down_bits, pack_cursor_lparam, resolve_primary_mouse_vk,
        };
        assert_eq!(resolve_primary_mouse_vk(false, 0x01, 0x02), 0x01);
        assert_eq!(resolve_primary_mouse_vk(true, 0x01, 0x02), 0x02);
        assert!(is_key_down_bits(i16::MIN));
        assert!(is_key_down_bits(-32767));
        assert!(!is_key_down_bits(0));
        assert!(!is_key_down_bits(1));
        assert_eq!(pack_cursor_lparam(10, 20), (10 | (20 << 16)) as isize);
        let neg = pack_cursor_lparam(-5, -10);
        assert_eq!((neg as u32 & 0xFFFF) as u16 as i16, -5);
        assert_eq!(((neg as u32 >> 16) & 0xFFFF) as u16 as i16, -10);
    }

    #[test]
    fn update_in_progress_guard_prevents_reentry_and_releases_on_drop() {
        let state = GuiState::new_for_test();
        let guard = state.try_begin_update();
        assert!(guard.is_some());
        assert!(state.is_update_in_progress());
        assert!(state.try_begin_update().is_none());
        drop(guard);
        assert!(!state.is_update_in_progress());
        assert!(state.try_begin_update().is_some());
    }

    #[test]
    fn window_hide_epoch_is_monotonic() {
        let state = GuiState::new_for_test();
        assert_eq!(state.current_window_hide_epoch(), 0);
        assert_eq!(state.bump_window_hide_epoch(), 1);
        assert_eq!(state.current_window_hide_epoch(), 1);
        assert_eq!(state.bump_window_hide_epoch(), 2);
        assert_eq!(state.current_window_hide_epoch(), 2);
    }

    #[test]
    fn pending_about_flag_is_consumed_once() {
        let state = GuiState::new_for_test();
        assert!(!state.take_pending_about_flag());
        state.set_pending_about();
        assert!(state.take_pending_about_flag());
        assert!(!state.take_pending_about_flag());
    }

    #[test]
    fn push_recent_syncs_caps_buffer_at_max_newest_first() {
        const LIMIT: usize = 20;
        let history = std::sync::Mutex::new(std::collections::VecDeque::new());
        for i in 1..=(LIMIT as u64 + 5) {
            let batch = etlp_server::SyncBatchSummary {
                timestamp_ms: i,
                items: vec![etlp_server::SyncRecord {
                    id: i,
                    timestamp_ms: i,
                    title: format!("Show {i}"),
                    series_title: format!("Show {i}"),
                    season_label: Some("S1".to_owned()),
                    watched_summary: "E1".to_owned(),
                    backfill_count: 0,
                    is_movie: false,
                    results: vec![etlp_server::SyncPlatformResult {
                        platform: etlp_server::SyncPlatform::Bangumi,
                        outcome: etlp_server::SyncOutcome::Succeeded {
                            target_title: format!("Show {i}"),
                            current_summary: "E1".to_owned(),
                            backfill_summary: String::new(),
                            backfill_count: 0,
                            backfill_single_segment: false,
                            episodes_summary: "E1".to_owned(),
                            url: None,
                        },
                    }],
                    bangumi_diagnostic: None,
                    playback: None,
                }],
            };
            super::append_recent_syncs(&history, LIMIT, &batch);
        }
        let buf = history.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(buf.len(), LIMIT);
        assert_eq!(buf.front().map(|r| r.id), Some(LIMIT as u64 + 5));
        assert_eq!(buf.back().map(|r| r.id), Some(6));
    }

    #[test]
    fn push_recent_syncs_preserves_intra_batch_order_and_keeps_primary_first() {
        let make_record = |id: u64| etlp_server::SyncRecord {
            id,
            timestamp_ms: id,
            title: format!("Show {id}"),
            series_title: format!("Show {id}"),
            season_label: Some("S1".to_owned()),
            watched_summary: "E1".to_owned(),
            backfill_count: 0,
            is_movie: false,
            results: vec![etlp_server::SyncPlatformResult {
                platform: etlp_server::SyncPlatform::Bangumi,
                outcome: etlp_server::SyncOutcome::Succeeded {
                    target_title: format!("Show {id}"),
                    current_summary: "E1".to_owned(),
                    backfill_summary: String::new(),
                    backfill_count: 0,
                    backfill_single_segment: false,
                    episodes_summary: "E1".to_owned(),
                    url: None,
                },
            }],
            bangumi_diagnostic: None,
            playback: None,
        };

        // An unlimited retention window (`0`).
        const LIMIT: usize = 0;
        let history = std::sync::Mutex::new(std::collections::VecDeque::new());

        // First batch with 3 items: order within the batch must be preserved.
        super::append_recent_syncs(
            &history,
            LIMIT,
            &etlp_server::SyncBatchSummary {
                timestamp_ms: 100,
                items: vec![make_record(10), make_record(11), make_record(12)],
            },
        );
        // Second batch: newer batch precedes older batch, each keeping its own order.
        super::append_recent_syncs(
            &history,
            LIMIT,
            &etlp_server::SyncBatchSummary {
                timestamp_ms: 200,
                items: vec![make_record(20), make_record(21)],
            },
        );
        {
            let buf = history.lock().unwrap_or_else(|e| e.into_inner());
            let ids: Vec<u64> = buf.iter().map(|r| r.id).collect();
            assert_eq!(ids, vec![20, 21, 10, 11, 12]);
        }

        // Oversized single batch under a positive retention limit: the primary
        // item (first in batch) stays at front and the trailing items beyond
        // the limit are dropped instead.
        const CAP: usize = 25;
        let large_items: Vec<_> =
            (1..=(CAP as u64 + 5)).map(make_record).collect();
        super::append_recent_syncs(
            &history,
            CAP,
            &etlp_server::SyncBatchSummary {
                timestamp_ms: 300,
                items: large_items,
            },
        );
        let buf = history.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(buf.len(), CAP);
        assert_eq!(buf.front().map(|r| r.id), Some(1));
        assert_eq!(buf.back().map(|r| r.id), Some(CAP as u64));
    }

    #[test]
    fn trakt_device_activation_url_falls_back_to_auth_trakt_tv() {
        assert_eq!(
            super::trakt_device_activation_url("", "ABCD-1234"),
            "https://auth.trakt.tv/activate/ABCD-1234"
        );
        assert_eq!(
            super::trakt_device_activation_url("   ", "ABCD-1234"),
            "https://auth.trakt.tv/activate/ABCD-1234"
        );
        assert_eq!(
            super::trakt_device_activation_url(
                "https://auth.trakt.tv/activate/",
                "ABCD-1234"
            ),
            "https://auth.trakt.tv/activate/ABCD-1234"
        );
    }

    async fn spawn_mock_http(router: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock listener");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        format!("http://{addr}")
    }

    #[test]
    fn tag_from_redirect_and_sha256_helpers_validate_inputs() {
        assert_eq!(
            super::tag_from_redirect_location(
                "https://github.com/PiliPili-Team/etlp/releases/tag/v0.4.0?foo=1"
            )
            .as_deref(),
            Some("v0.4.0")
        );
        assert_eq!(
            super::tag_from_redirect_location(
                "/PiliPili-Team/etlp/releases/tag/v1.2.3/"
            )
            .as_deref(),
            Some("v1.2.3")
        );
        assert!(
            super::tag_from_redirect_location("https://github.com/releases")
                .is_none()
        );

        let valid = "A".repeat(64);
        assert_eq!(
            super::normalize_sha256(&valid).as_deref(),
            Some("a".repeat(64).as_str())
        );
        assert!(super::normalize_sha256("short").is_none());
        assert!(super::normalize_sha256(&"g".repeat(64)).is_none());

        assert!(super::is_safe_asset_filename(
            "Kiseki-portable-x64-0.4.0.zip"
        ));
        assert!(!super::is_safe_asset_filename("../evil.zip"));
        assert!(!super::is_safe_asset_filename("dir/file.zip"));
        assert!(!super::is_safe_asset_filename(""));
    }

    #[tokio::test]
    async fn stable_check_uses_head_redirect_without_hitting_api() {
        let api_hits = Arc::new(AtomicUsize::new(0));
        let api_hits_c = Arc::clone(&api_hits);
        let base = spawn_mock_http(
            axum::Router::new()
                .route(
                    "/PiliPili-Squad/Kiseki/releases/latest",
                    axum::routing::head(|| async {
                        (
                            axum::http::StatusCode::FOUND,
                            [(
                                axum::http::header::LOCATION,
                                "https://github.com/PiliPili-Squad/Kiseki/releases/tag/v0.3.1",
                            )],
                        )
                    }),
                )
                .route(
                    "/repos/PiliPili-Squad/Kiseki/releases/latest",
                    axum::routing::get(move || {
                        let hits = Arc::clone(&api_hits_c);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR
                        }
                    }),
                ),
        )
        .await;

        let client = etlp_net::HttpClientBuilder::new()
            .proxy_enabled(false)
            .build()
            .expect("http client");
        let endpoints = super::UpdateEndpoints {
            web_base: base.clone(),
            api_base: base,
        };

        let info = super::check_stable_update_with(
            &client,
            &endpoints,
            super::BuildIdentity {
                pkg_ver: "0.3.1",
                channel: "stable",
                sha: "",
            },
            Some("windows-portable"),
            &|v| format!("Kiseki-portable-x64-{v}.zip"),
            true,
        )
        .await
        .expect("stable check");
        assert!(!info.has_update);
        assert_eq!(info.latest, "0.3.1");
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn nightly_check_isolates_per_platform_sha_without_api() {
        let api_hits = Arc::new(AtomicUsize::new(0));
        let api_hits_c = Arc::clone(&api_hits);
        let win_meta = serde_json::json!({
            "schema": 1,
            "channel": "nightly",
            "version": "0.4.0",
            "tag": "nightly",
            "sha": "bbbbbbb",
            "filename": "Kiseki-portable-x64-nightly.zip",
            "sha256": "a".repeat(64),
            "size": 1024
        })
        .to_string();
        let mac_meta = serde_json::json!({
            "schema": 1,
            "channel": "nightly",
            "version": "0.4.0",
            "tag": "nightly",
            "sha": "aaaaaaa",
            "filename": "Kiseki_nightly_aarch64.dmg",
            "sha256": "b".repeat(64),
            "size": 2048
        })
        .to_string();

        let base = spawn_mock_http(
            axum::Router::new()
                .route(
                    "/PiliPili-Squad/Kiseki/releases/latest",
                    axum::routing::head(|| async {
                        (
                            axum::http::StatusCode::FOUND,
                            [(
                                axum::http::header::LOCATION,
                                "https://github.com/PiliPili-Squad/Kiseki/releases/tag/v0.3.1",
                            )],
                        )
                    }),
                )
                .route(
                    "/PiliPili-Squad/Kiseki/releases/download/nightly/update-meta-windows-portable.json",
                    axum::routing::get(move || {
                        let body = win_meta.clone();
                        async move { body }
                    }),
                )
                .route(
                    "/PiliPili-Squad/Kiseki/releases/download/nightly/update-meta-macos-aarch64.json",
                    axum::routing::get(move || {
                        let body = mac_meta.clone();
                        async move { body }
                    }),
                )
                .route(
                    "/repos/PiliPili-Squad/Kiseki/releases/tags/nightly",
                    axum::routing::get(move || {
                        let hits = Arc::clone(&api_hits_c);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            axum::http::StatusCode::FORBIDDEN
                        }
                    }),
                ),
        )
        .await;

        let client = etlp_net::HttpClientBuilder::new()
            .proxy_enabled(false)
            .build()
            .expect("http client");
        let endpoints = super::UpdateEndpoints {
            web_base: base.clone(),
            api_base: base,
        };

        // Windows sees new commit bbbbbbb immediately.
        let win_info = super::check_nightly_update_with(
            &client,
            &endpoints,
            super::BuildIdentity {
                pkg_ver: "0.3.1",
                channel: "nightly",
                sha: "aaaaaaa",
            },
            Some("windows-portable"),
            &|v| format!("Kiseki-portable-x64-{v}.zip"),
        )
        .await
        .expect("win nightly check");
        assert!(win_info.has_update);
        assert_eq!(win_info.latest, "nightly-bbbbbbb");

        // macOS still sees aaaaaaa matching its local build => no false update loop.
        let mac_info = super::check_nightly_update_with(
            &client,
            &endpoints,
            super::BuildIdentity {
                pkg_ver: "0.3.1",
                channel: "nightly",
                sha: "aaaaaaa",
            },
            Some("macos-aarch64"),
            &|v| format!("Kiseki_{v}_aarch64.dmg"),
        )
        .await
        .expect("mac nightly check");
        assert!(!mac_info.has_update);
        assert_eq!(mac_info.latest, "nightly-aaaaaaa");
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn update_checks_treat_404_as_no_update_during_migration_window() {
        // Case 1: target repo does not exist yet (all endpoints return 404).
        let stable_api_hits = Arc::new(AtomicUsize::new(0));
        let stable_api_hits_c = Arc::clone(&stable_api_hits);
        let base_404 = spawn_mock_http(
            axum::Router::new()
                .route(
                    "/PiliPili-Squad/Kiseki/releases/latest",
                    axum::routing::head(|| async {
                        axum::http::StatusCode::NOT_FOUND
                    })
                    .get(|| async { axum::http::StatusCode::NOT_FOUND }),
                )
                .route(
                    "/repos/PiliPili-Squad/Kiseki/releases/latest",
                    axum::routing::get(move || {
                        let hits = Arc::clone(&stable_api_hits_c);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            axum::http::StatusCode::NOT_FOUND
                        }
                    }),
                )
                .route(
                    "/PiliPili-Squad/Kiseki/releases/download/nightly/update-meta-windows-portable.json",
                    axum::routing::get(|| async {
                        axum::http::StatusCode::NOT_FOUND
                    }),
                )
                .route(
                    "/repos/PiliPili-Squad/Kiseki/releases/tags/nightly",
                    axum::routing::get(|| async {
                        axum::http::StatusCode::NOT_FOUND
                    }),
                ),
        )
        .await;

        let client = etlp_net::HttpClientBuilder::new()
            .proxy_enabled(false)
            .build()
            .expect("http client");
        let endpoints_404 = super::UpdateEndpoints {
            web_base: base_404.clone(),
            api_base: base_404,
        };

        let stable_info = super::check_stable_update_with(
            &client,
            &endpoints_404,
            super::BuildIdentity {
                pkg_ver: "0.3.1",
                channel: "stable",
                sha: "",
            },
            Some("windows-portable"),
            &|v| format!("Kiseki-portable-x64-{v}.zip"),
            true,
        )
        .await
        .expect("stable 404 must not error");
        assert!(!stable_info.has_update);
        assert_eq!(stable_info.latest, "0.3.1");
        assert_eq!(stable_info.channel, "stable");
        assert_eq!(
            stable_api_hits.load(Ordering::SeqCst),
            0,
            "double-404 web probe should skip API fallback"
        );

        let nightly_info = super::check_nightly_update_with(
            &client,
            &endpoints_404,
            super::BuildIdentity {
                pkg_ver: "0.3.1",
                channel: "nightly",
                sha: "1234567",
            },
            Some("windows-portable"),
            &|v| format!("Kiseki-portable-x64-{v}.zip"),
        )
        .await
        .expect("nightly 404 must not error");
        assert!(!nightly_info.has_update);
        assert_eq!(nightly_info.latest, "0.3.1-nightly+1234567");
        assert_eq!(nightly_info.channel, "nightly");

        // Case 2: repo exists but has no releases yet (web redirects to
        // /releases without /tag/, API returns 404).
        let base_empty_repo = spawn_mock_http(
            axum::Router::new()
                .route(
                    "/PiliPili-Squad/Kiseki/releases/latest",
                    axum::routing::head(|| async {
                        (
                            axum::http::StatusCode::FOUND,
                            [(
                                axum::http::header::LOCATION,
                                "https://github.com/PiliPili-Squad/Kiseki/releases",
                            )],
                        )
                    })
                    .get(|| async { "<html>no releases</html>" }),
                )
                .route(
                    "/repos/PiliPili-Squad/Kiseki/releases/latest",
                    axum::routing::get(|| async {
                        axum::http::StatusCode::NOT_FOUND
                    }),
                ),
        )
        .await;
        let endpoints_empty = super::UpdateEndpoints {
            web_base: base_empty_repo.clone(),
            api_base: base_empty_repo,
        };
        let empty_info = super::check_stable_update_with(
            &client,
            &endpoints_empty,
            super::BuildIdentity {
                pkg_ver: "0.3.1",
                channel: "stable",
                sha: "",
            },
            Some("windows-portable"),
            &|v| format!("Kiseki-portable-x64-{v}.zip"),
            true,
        )
        .await
        .expect("empty repo 404 must not error");
        assert!(!empty_info.has_update);
        assert_eq!(empty_info.latest, "0.3.1");
    }

    #[tokio::test]
    async fn transitional_resolver_accepts_kiseki_assets_via_meta_and_fallback()
    {
        let meta = serde_json::json!({
            "schema": 1,
            "channel": "stable",
            "version": "0.4.0",
            "tag": "v0.4.0",
            "filename": "Kiseki-portable-x64-0.4.0.zip",
            "sha256": "c".repeat(64),
            "size": 4096
        })
        .to_string();

        let base = spawn_mock_http(
            axum::Router::new()
                .route(
                    "/PiliPili-Squad/Kiseki/releases/download/v0.4.0/update-meta-windows-portable.json",
                    axum::routing::get(move || {
                        let body = meta.clone();
                        async move { body }
                    }),
                )
                .route(
                    "/PiliPili-Squad/Kiseki/releases/download/v0.4.0/update-meta-macos-aarch64.json",
                    axum::routing::get(|| async {
                        axum::http::StatusCode::NOT_FOUND
                    }),
                )
                .route(
                    "/PiliPili-Squad/Kiseki/releases/download/v0.4.0/Kiseki_0.4.0_aarch64.dmg",
                    axum::routing::head(|| async { axum::http::StatusCode::OK }),
                ),
        )
        .await;

        let client = etlp_net::HttpClientBuilder::new()
            .proxy_enabled(false)
            .build()
            .expect("http client");
        let endpoints = super::UpdateEndpoints {
            web_base: base.clone(),
            api_base: base,
        };

        let win_target = super::resolve_download_target_with(
            &client,
            &endpoints,
            false,
            "0.4.0",
            "Genshin-portable-x64-0.4.0.zip",
            Some("windows-portable"),
        )
        .await
        .expect("resolve via meta");
        assert_eq!(win_target.filename, "Kiseki-portable-x64-0.4.0.zip");
        assert_eq!(
            win_target.expected_sha256.as_deref(),
            Some("c".repeat(64).as_str())
        );

        let mac_target = super::resolve_download_target_with(
            &client,
            &endpoints,
            false,
            "0.4.0",
            "Genshin_0.4.0_aarch64.dmg",
            Some("macos-aarch64"),
        )
        .await
        .expect("resolve via direct Kiseki asset fallback");
        assert_eq!(mac_target.filename, "Kiseki_0.4.0_aarch64.dmg");

        let nightly_names =
            super::compatible_asset_names("Genshin-portable-x64-nightly.zip");
        assert_eq!(
            nightly_names,
            vec![
                "Kiseki-portable-x64-nightly.zip".to_owned(),
                "Genshin-portable-x64-nightly.zip".to_owned(),
            ]
        );
    }

    #[test]
    fn macos_update_script_handles_cross_name_bundle_replacement() {
        let script = super::MACOS_UPDATE_SCRIPT;
        assert!(script.contains("TARGET_DIR=$(dirname \"$TARGET\")"));
        assert!(script.contains("SRC_NAME=$(basename \"$SRC\")"));
        assert!(script.contains("FINAL_TARGET=\"${TARGET_DIR}/${SRC_NAME}\""));
        assert!(script.contains("rm -rf \"$TARGET\" 2>/dev/null || true"));
        assert!(script.contains("open -a \"$FINAL_TARGET\""));
        assert!(
            script.contains(
                "open \"$DMG\" >/dev/null 2>&1 || open -a \"$TARGET\""
            )
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_silent_install_args_include_relaunch_flag() {
        let args = super::windows_silent_install_args();
        assert_eq!(args, vec![String::from("/S"), String::from("/R")]);
    }

    #[tokio::test]
    async fn rate_limited_403_and_429_stop_retrying_immediately() {
        for status_code in [
            axum::http::StatusCode::FORBIDDEN,
            axum::http::StatusCode::TOO_MANY_REQUESTS,
        ] {
            let hits = Arc::new(AtomicUsize::new(0));
            let hits_c = Arc::clone(&hits);
            let base = spawn_mock_http(axum::Router::new().route(
                "/limited",
                axum::routing::get(move || {
                    let h = Arc::clone(&hits_c);
                    async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        status_code
                    }
                }),
            ))
            .await;

            let client = etlp_net::HttpClientBuilder::new()
                .proxy_enabled(false)
                .build()
                .expect("http client");
            let err = super::fetch_json_with_policy::<serde_json::Value>(
                &client,
                &format!("{base}/limited"),
                false,
            )
            .await
            .expect_err("rate limit must fail");
            assert!(err.is_rate_limited());
            assert!(
                err.into_message().contains(super::ERR_UPDATE_RATE_LIMITED)
            );
            assert_eq!(
                hits.load(Ordering::SeqCst),
                1,
                "must not retry HTTP {}",
                status_code.as_u16()
            );
        }
    }

    #[tokio::test]
    async fn download_verifies_sha256_and_deletes_corrupt_file_on_mismatch() {
        use sha2::{Digest as _, Sha256};

        let payload = b"etlp-verified-release-bytes";
        let expected = super::sha256_hex(&Sha256::digest(payload));
        let wrong = "0".repeat(64);

        let base = spawn_mock_http(axum::Router::new().route(
            "/asset.zip",
            axum::routing::get(|| async { payload.as_slice() }),
        ))
        .await;

        let dir = tempfile::tempdir().expect("tempdir");
        let client = reqwest::Client::builder().build().expect("reqwest");

        let ok_path = dir.path().join("ok.zip");
        super::download_to_path_with_sha256(
            &client,
            &format!("{base}/asset.zip"),
            &ok_path,
            Some(&expected),
            |_, _| {},
        )
        .await
        .expect("valid sha256 should pass");
        assert_eq!(std::fs::read(&ok_path).expect("read ok"), payload);

        let bad_path = dir.path().join("bad.zip");
        let err = super::download_to_path_with_sha256(
            &client,
            &format!("{base}/asset.zip"),
            &bad_path,
            Some(&wrong),
            |_, _| {},
        )
        .await
        .expect_err("mismatched sha256 must fail");
        assert!(err.contains(super::ERR_UPDATE_CHECKSUM_MISMATCH));
        assert!(
            !bad_path.exists(),
            "corrupt downloaded file must be deleted"
        );
    }

    // ── Recent sync history persistence ──────────────────────────────────────

    /// Minimal persisted-sync record with a stable id and title.
    fn simple_record(id: u64) -> etlp_server::SyncRecord {
        etlp_server::SyncRecord {
            id,
            timestamp_ms: 1_700_000_000_000 + id,
            title: format!("Show {id}"),
            series_title: format!("Show {id}"),
            season_label: Some("S1".to_owned()),
            watched_summary: "E1".to_owned(),
            backfill_count: 0,
            is_movie: false,
            results: vec![etlp_server::SyncPlatformResult {
                platform: etlp_server::SyncPlatform::Bangumi,
                outcome: etlp_server::SyncOutcome::Failed {
                    target_title: format!("Show {id}"),
                    reason: "unmatched".to_owned(),
                    url: None,
                    open_mapping: false,
                    mapping_hint: None,
                    search_url: None,
                },
            }],
            bangumi_diagnostic: None,
            playback: None,
        }
    }

    /// Record carrying an optional Bangumi diagnostic snapshot.
    fn record_with_diagnostic(
        id: u64,
        diag: Option<etlp_server::BangumiSyncDiagnostic>,
    ) -> etlp_server::SyncRecord {
        let mut record = simple_record(id);
        record.bangumi_diagnostic = diag;
        record
    }

    #[test]
    fn sync_history_round_trip_is_atomic_and_newest_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(super::SYNC_HISTORY_FILE);
        let tmp = dir.path().join("sync-history.json.tmp");

        let first = vec![simple_record(3), simple_record(2), simple_record(1)];
        assert!(super::write_sync_history_file(&path, &first).is_ok());
        assert!(path.is_file(), "history file must be created");
        assert!(!tmp.exists(), "temp file must not be left behind");
        let loaded = super::load_sync_history_file(&path, 0);
        let ids: Vec<u64> = loaded.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![3, 2, 1], "order must be preserved");

        // The payload is a versioned envelope.
        let raw = std::fs::read_to_string(&path).expect("read");
        assert!(raw.contains("\"schema\": 1"), "envelope schema missing");
        assert!(raw.contains("\"records\""));

        // Rewriting must replace the existing file atomically.
        let second = vec![simple_record(9), simple_record(8)];
        assert!(super::write_sync_history_file(&path, &second).is_ok());
        let loaded = super::load_sync_history_file(&path, 0);
        let ids: Vec<u64> = loaded.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![9, 8], "rewrite must replace old records");
        assert!(!tmp.exists());
    }

    #[test]
    fn sync_history_load_degrades_safely_on_bad_input() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("sync-history.json");
        assert!(super::load_sync_history_file(&missing, 0).is_empty());

        let corrupt = dir.path().join("corrupt.json");
        std::fs::write(&corrupt, "{not json at all").expect("write corrupt");
        assert!(
            super::load_sync_history_file(&corrupt, 0).is_empty(),
            "corrupt JSON must degrade to an empty history"
        );

        let foreign = dir.path().join("foreign.json");
        std::fs::write(&foreign, "{\"schema\": 99, \"records\": []}")
            .expect("write foreign");
        assert!(
            super::load_sync_history_file(&foreign, 0).is_empty(),
            "unknown schema must be ignored"
        );
    }

    #[test]
    fn sync_history_limit_applies_on_load_and_zero_is_unlimited() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(super::SYNC_HISTORY_FILE);
        let records: Vec<etlp_server::SyncRecord> =
            (1..=5).rev().map(simple_record).collect();
        assert!(super::write_sync_history_file(&path, &records).is_ok());

        let trimmed = super::load_sync_history_file(&path, 2);
        let ids: Vec<u64> = trimmed.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![5, 4], "limit must keep the newest records");

        let unlimited = super::load_sync_history_file(&path, 0);
        assert_eq!(unlimited.len(), 5, "0 must mean unlimited");
    }

    #[test]
    fn disabling_persistence_removes_file_but_keeps_memory() {
        let state = super::GuiState::new_for_test();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(super::SYNC_HISTORY_FILE);
        state.persist_recent_syncs.store(true, Ordering::Release);
        state.recent_sync_limit.store(0, Ordering::Release);
        let records = vec![simple_record(2), simple_record(1)];
        if let Ok(mut buf) = state.sync_history.lock() {
            for record in records.clone() {
                buf.push_back(record);
            }
        }
        assert!(super::write_sync_history_file(&path, &records).is_ok());
        assert!(path.is_file());

        // Turning persistence off deletes the file but keeps the in-memory list.
        assert!(super::set_persist_recent_syncs(&state, false, &path).is_ok());
        assert!(
            !path.exists(),
            "disabling persistence must delete sync-history.json"
        );
        assert!(!state.persist_recent_syncs.load(Ordering::Acquire));
        let in_memory =
            state.sync_history.lock().map(|buf| buf.len()).unwrap_or(0);
        assert_eq!(in_memory, 2, "in-memory history must survive");

        // Turning it back on immediately persists the current in-memory list.
        assert!(super::set_persist_recent_syncs(&state, true, &path).is_ok());
        assert!(path.is_file());
        let loaded = super::load_sync_history_file(&path, 0);
        let ids: Vec<u64> = loaded.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![2, 1]);
    }

    #[test]
    fn lowering_recent_sync_limit_trims_memory_and_repersists() {
        let state = super::GuiState::new_for_test();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(super::SYNC_HISTORY_FILE);
        state.persist_recent_syncs.store(true, Ordering::Release);
        state.recent_sync_limit.store(0, Ordering::Release);
        if let Ok(mut buf) = state.sync_history.lock() {
            for id in (1..=5).rev() {
                buf.push_back(simple_record(id));
            }
        }

        assert!(super::set_recent_sync_limit(&state, 3, &path).is_ok());
        assert_eq!(state.recent_sync_limit.load(Ordering::Acquire), 3);
        let in_memory: Vec<u64> = state
            .sync_history
            .lock()
            .map(|buf| buf.iter().map(|r| r.id).collect())
            .unwrap_or_default();
        assert_eq!(in_memory, vec![5, 4, 3]);
        let persisted: Vec<u64> = super::load_sync_history_file(&path, 0)
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(persisted, vec![5, 4, 3]);

        // Raising it back to unlimited keeps what is already stored.
        assert!(super::set_recent_sync_limit(&state, 0, &path).is_ok());
        let in_memory: Vec<u64> = state
            .sync_history
            .lock()
            .map(|buf| buf.iter().map(|r| r.id).collect())
            .unwrap_or_default();
        assert_eq!(in_memory, vec![5, 4, 3]);
    }

    #[test]
    fn remove_sync_history_file_ignores_missing_and_reports_removal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(super::SYNC_HISTORY_FILE);
        assert_eq!(super::remove_sync_history_file(&path), Ok(false));
        std::fs::write(&path, "{}").expect("write");
        assert_eq!(super::remove_sync_history_file(&path), Ok(true));
        assert!(!path.exists());
        assert_eq!(super::remove_sync_history_file(&path), Ok(false));
    }

    #[test]
    fn restored_history_seeds_record_id_counter_past_the_highest_id() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(super::SYNC_HISTORY_FILE);
        let records = vec![simple_record(4_242), simple_record(17)];
        assert!(super::write_sync_history_file(&path, &records).is_ok());

        let restored = super::load_sync_history_file(&path, 0);
        let max_id = restored.iter().map(|r| r.id).max().unwrap_or(0);
        assert_eq!(max_id, 4_242);

        etlp_server::seed_next_record_id(max_id.saturating_add(1));
        let minted = etlp_server::sync_notify::next_record_id();
        assert!(
            minted > max_id,
            "minted id {minted} must never collide with restored {max_id}"
        );
    }

    // ── Sanitized diagnostic Markdown ────────────────────────────────────────

    /// Config carrying a full set of secrets, with global log masking disabled.
    fn diagnostic_test_config() -> etlp_config::Config {
        let mut cfg = etlp_config::Config::with_defaults(
            std::path::PathBuf::from("config.toml"),
        );
        cfg.dev.mix_log = false;
        cfg.bangumi.username = "bgmuser".to_owned();
        cfg.bangumi.access_token = "BGMSECRETTOKEN123".to_owned();
        cfg.bangumi.genres = "动画|anime".to_owned();
        cfg.trakt.user_name = "traktuser".to_owned();
        cfg.trakt.client_id = "TRAKTCUSTOMCLIENTID".to_owned();
        cfg.trakt.client_secret = "TRAKTSECRETVALUE".to_owned();
        cfg.tmdb.api_key = Some("TMDBKEY987654321".to_owned());
        cfg.dev.proxy_http = Some("http://10.20.30.40:8080".to_owned());
        cfg
    }

    /// Parse `2025-01-02 03:04:05.678+08:00` into Unix milliseconds.
    fn sample_log_timestamp_ms() -> i64 {
        chrono::DateTime::parse_from_str(
            "2025-01-02 03:04:05.678+08:00",
            "%Y-%m-%d %H:%M:%S%.3f%:z",
        )
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
    }

    #[test]
    fn diagnostic_markdown_lists_required_fields_and_masks_secrets() {
        let cfg = diagnostic_test_config();
        let ts = sample_log_timestamp_ms();
        assert!(ts > 0, "sample log timestamp must parse");

        let diag = etlp_server::BangumiSyncDiagnostic {
            series_name: "葬送的芙莉莲".to_owned(),
            original_title: Some("葬送のフリーレン".to_owned()),
            media_type: "episode".to_owned(),
            season_number: Some(2),
            episodes: vec![1, 2],
            tmdb_id: None,
            emby_series_premiere: Some("2023-09-29".to_owned()),
            emby_episode_air_date: Some("2024-01-05".to_owned()),
            tmdb_series_premiere: Some("2023-09-29".to_owned()),
            tmdb_episode_air_date: Some("2024-01-05".to_owned()),
            date_preference: "emby".to_owned(),
            genres: "动画|anime".to_owned(),
            title_search_fallback: true,
            history_follow_media_server: false,
            subject_map_hit: false,
            reason: "unmatched: no candidate; token=BGMSECRETTOKEN123"
                .to_owned(),
            timestamp_ms: u64::try_from(ts).unwrap_or(0),
        };
        let records = vec![
            record_with_diagnostic(2, Some(diag)),
            record_with_diagnostic(1, None),
        ];
        let logs = vec![
            "2025-01-02 03:04:05.678+08:00 INFO bangumi: GET \
             https://media.private-host.example/Items?api_key=TMDBKEY987654321 \
             token=BGMSECRETTOKEN123 proxy=http://10.20.30.40:8080 user=bgmuser"
                .to_owned(),
            "2025-01-02 03:50:00.000+08:00 INFO bangumi: far away line"
                .to_owned(),
        ];

        // `None` selects the newest record that carries a diagnostic.
        let md = super::build_diagnostic_markdown(&cfg, &records, None, &logs)
            .unwrap_or_default();
        assert!(!md.is_empty(), "diagnostic markdown must assemble");

        assert!(md.contains("葬送的芙莉莲"));
        assert!(md.contains("葬送のフリーレン"));
        assert!(md.contains("Media type: episode"));
        assert!(md.contains("Season: 2"));
        assert!(md.contains("E1, E2"));
        assert!(
            md.contains("Emby TMDB ID: 缺失"),
            "missing TMDB id must be called out"
        );
        assert!(md.contains("2023-09-29"));
        assert!(md.contains("2024-01-05"));
        assert!(md.contains("date_preference: emby"));
        assert!(md.contains("genres: 动画\\|anime"));
        assert!(md.contains("title_search_fallback: true"));
        assert!(md.contains("history_follow_media_server: false"));
        assert!(md.contains("subject_map_hit: false"));
        assert!(md.contains("unmatched: no candidate"));
        assert!(md.contains("```text"));

        // Only in-window `bangumi:` lines are embedded.
        assert!(md.contains("bangumi: GET"));
        assert!(!md.contains("far away line"));

        // Forced sanitization: secrets are gone even with `mix_log = false`.
        for secret in [
            "BGMSECRETTOKEN123",
            "TRAKTCUSTOMCLIENTID",
            "TRAKTSECRETVALUE",
            "TMDBKEY987654321",
            "bgmuser",
            "traktuser",
            "media.private-host.example",
            "10.20.30.40",
        ] {
            assert!(
                !md.contains(secret),
                "diagnostic leaked sensitive value `{secret}`"
            );
        }
        assert!(
            md.contains("_hide_api_key_"),
            "masked api key placeholder missing"
        );
    }

    #[test]
    fn diagnostic_markdown_masks_enable_host_keywords() {
        let mut cfg = diagnostic_test_config();
        // `.` is the "every host" wildcard and must never be registered as a
        // redaction token; localhost identifies no private host either.
        cfg.bangumi.enable_host =
            "emby.example.com:8096, ., localhost".to_owned();
        cfg.trakt.enable_host = "trakt-host.example.com".to_owned();
        let ts = sample_log_timestamp_ms();
        assert!(ts > 0, "sample log timestamp must parse");

        let diag = etlp_server::BangumiSyncDiagnostic {
            series_name: "Host Leak Show".to_owned(),
            media_type: "episode".to_owned(),
            // The free-form reason mentions the Trakt host verbatim.
            reason: "unmatched while reading trakt-host.example.com history"
                .to_owned(),
            timestamp_ms: u64::try_from(ts).unwrap_or(0),
            ..Default::default()
        };
        let records = vec![record_with_diagnostic(1, Some(diag))];
        let logs = vec![
            "2025-01-02 03:04:05.678+08:00 DEBUG bangumi: sync start \
             enable_host=emby.example.com:8096 username=bgmuser"
                .to_owned(),
            "2025-01-02 03:04:05.700+08:00 WARN bangumi: media server \
             emby.example.com rejected the request"
                .to_owned(),
        ];

        let md = super::build_diagnostic_markdown(&cfg, &records, None, &logs)
            .expect("diagnostic markdown must assemble");
        for leaked in ["emby.example.com", "trakt-host.example.com", "bgmuser"]
        {
            assert!(
                !md.contains(leaked),
                "diagnostic leaked `{leaked}`:\n{md}"
            );
        }
        assert!(
            !md.contains("emby.exa") && !md.contains("trakt-host."),
            "complete registered host must not leave a half-masked prefix:\n{md}"
        );
        assert!(
            md.contains("enable_host="),
            "the log line must survive with its host masked:\n{md}"
        );
        assert!(
            md.contains("Kiseki 同步诊断 / Sync Diagnostic"),
            "the wildcard `.` keyword must not blank the report:\n{md}"
        );
    }

    #[test]
    fn diagnostic_markdown_reports_missing_diagnostics_and_keeps_tmdb_id() {
        let cfg = diagnostic_test_config();
        let ts = sample_log_timestamp_ms();
        let records = vec![
            record_with_diagnostic(7, Some(Default::default())),
            record_with_diagnostic(5, None),
        ];

        // Explicit record without a snapshot is rejected with a clear reason.
        assert_eq!(
            super::build_diagnostic_markdown(&cfg, &records, Some(5), &[]),
            Err("record_has_no_diagnostic".to_owned())
        );
        // Unknown record ids are reported verbatim.
        let err =
            super::build_diagnostic_markdown(&cfg, &records, Some(99), &[])
                .err()
                .unwrap_or_default();
        assert!(err.contains("record_not_found"), "unexpected error: {err}");

        // No diagnostic anywhere → the Logs-page entry point says so.
        let none = vec![record_with_diagnostic(5, None)];
        assert_eq!(
            super::build_diagnostic_markdown(&cfg, &none, None, &[]),
            Err("no_diagnostic_record".to_owned())
        );

        // A present TMDB id and the fallback excerpt placeholder both render.
        let mut diag = etlp_server::BangumiSyncDiagnostic {
            series_name: "Some Movie".to_owned(),
            media_type: "movie".to_owned(),
            tmdb_id: Some("123456".to_owned()),
            timestamp_ms: u64::try_from(ts).unwrap_or(0),
            ..Default::default()
        };
        diag.reason = "skip: movie".to_owned();
        let with_id = vec![record_with_diagnostic(9, Some(diag))];
        let md = super::build_diagnostic_markdown(&cfg, &with_id, Some(9), &[])
            .unwrap_or_default();
        assert!(md.contains("Emby TMDB ID: 123456"));
        assert!(!md.contains("Emby TMDB ID: 缺失"));
        assert!(md.contains("no bangumi: log lines"));
    }

    #[test]
    fn diagnostic_log_window_filters_caps_and_falls_back() {
        let ts = sample_log_timestamp_ms();
        let anchor = u64::try_from(ts).unwrap_or(0);
        let base = "2025-01-02 03:04:05.678+08:00";
        let diag = etlp_server::BangumiSyncDiagnostic {
            timestamp_ms: anchor,
            ..Default::default()
        };

        let mut logs: Vec<String> = (0..60)
            .map(|i| format!("{base} INFO bangumi: line {i}"))
            .collect();
        logs.push(
            "2020-01-01 00:00:00.000+08:00 INFO bangumi: outside window"
                .to_owned(),
        );
        logs.push(
            "2025-01-02 03:04:05.700+08:00 INFO other: not bangumi".to_owned(),
        );

        let (selected, used_fallback) =
            super::select_diagnostic_log_lines(&diag, &logs);
        assert!(!used_fallback, "in-window lines are not a fallback");
        assert_eq!(selected.len(), super::DIAGNOSTIC_LOG_MAX_LINES);
        assert!(
            !selected.iter().any(|line| line.contains("outside window")),
            "lines outside the time window must be dropped"
        );
        assert!(
            !selected.iter().any(|line| line.contains("not bangumi")),
            "non-bangumi lines must be dropped"
        );

        // Timestamped log lines that simply fall outside the window yield an
        // empty excerpt: never paste lines from another anime.
        let far: Vec<String> = vec![
            "2020-01-01 00:00:00.000+08:00 INFO bangumi: long ago".to_owned(),
        ];
        let (outside, outside_fallback) =
            super::select_diagnostic_log_lines(&diag, &far);
        assert!(
            outside.is_empty(),
            "a timestamped log with no in-window line must not fall back"
        );
        assert!(!outside_fallback);

        // A single in-window line is returned verbatim, unflagged.
        let (single, single_fallback) =
            super::select_diagnostic_log_lines(&diag, &logs[..1]);
        assert_eq!(single, vec![format!("{base} INFO bangumi: line 0")]);
        assert!(!single_fallback);

        // Lines without parseable timestamps fall back to the newest 20 and
        // are flagged as a fallback.
        let bare: Vec<String> =
            (0..30).map(|i| format!("bangumi: bare line {i}")).collect();
        let (fallback, fallback_used) = super::select_diagnostic_log_lines(
            &etlp_server::BangumiSyncDiagnostic::default(),
            &bare,
        );
        assert!(fallback_used, "timestamp-less logs must be flagged");
        assert_eq!(
            fallback.len(),
            super::DIAGNOSTIC_LOG_FALLBACK_LINES,
            "fallback must cap at 20 lines"
        );
        assert!(
            fallback
                .first()
                .map(|line| line.contains("bare line 10"))
                .unwrap_or(false),
            "fallback must keep the newest lines"
        );

        assert!(
            super::parse_log_timestamp_ms("bangumi: no timestamp").is_none()
        );
        assert_eq!(super::parse_log_timestamp_ms(base), Some(ts));
    }

    // ── First-run onboarding & player detection ──────────────────────────────

    #[test]
    fn onboarding_gate_protects_existing_users_and_tracks_completion() {
        let mut cfg = etlp_config::Config::with_defaults(
            std::path::PathBuf::from("config.toml"),
        );
        cfg.gui.onboarding_completed = false;
        cfg.dev.player_path = None;

        // Brand-new install: no player configured, onboarding not completed.
        let fresh = super::onboarding_state_from_config(&cfg);
        assert!(fresh.should_show);
        assert!(!fresh.onboarding_completed);
        assert!(!fresh.has_player_configured);

        // Existing user that already configured a player is never interrupted.
        cfg.dev.player_path = Some(r"C:\Program Files\mpv\mpv.exe".to_owned());
        let existing = super::onboarding_state_from_config(&cfg);
        assert!(!existing.should_show);
        assert!(existing.has_player_configured);

        // A whitespace-only path does not count as configured.
        cfg.dev.player_path = Some("   ".to_owned());
        assert!(super::onboarding_state_from_config(&cfg).should_show);

        // Completed onboarding stays hidden even without a player path.
        cfg.dev.player_path = None;
        cfg.gui.onboarding_completed = true;
        let completed = super::onboarding_state_from_config(&cfg);
        assert!(!completed.should_show);
        assert!(completed.onboarding_completed);
    }

    #[test]
    fn detect_players_scan_dedupes_and_orders_recommended_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path_dir = dir.path().join("bin");
        let apps_dir = dir.path().join("apps");
        std::fs::create_dir_all(&path_dir).expect("create bin dir");
        std::fs::create_dir_all(&apps_dir).expect("create apps dir");
        let mpv_on_path = path_dir.join("mpv");
        let vlc_on_disk = apps_dir.join("vlc.exe");
        let pot_on_disk = apps_dir.join("PotPlayerMini64.exe");
        for candidate in [&mpv_on_path, &vlc_on_disk, &pot_on_disk] {
            std::fs::write(candidate, b"stub").expect("write stub");
        }

        let specs = vec![
            super::PlayerCandidateSpec {
                player_type: "mpv",
                name: "mpv",
                recommended: true,
                exe_names: &["mpv"],
                paths: vec![apps_dir.join("mpv.exe")],
            },
            super::PlayerCandidateSpec {
                player_type: "iina",
                name: "IINA",
                recommended: true,
                exe_names: &["iina-cli"],
                paths: vec![apps_dir.join("iina-cli")],
            },
            super::PlayerCandidateSpec {
                player_type: "vlc",
                name: "VLC",
                recommended: false,
                exe_names: &["vlc"],
                paths: vec![vlc_on_disk.clone()],
            },
            super::PlayerCandidateSpec {
                player_type: "potplayer",
                name: "PotPlayer",
                recommended: false,
                exe_names: &["PotPlayerMini64.exe"],
                paths: vec![pot_on_disk.clone()],
            },
            super::PlayerCandidateSpec {
                player_type: "dandanplay",
                name: "弹弹Play",
                recommended: false,
                exe_names: &["dandanplay.exe"],
                paths: Vec::new(),
            },
        ];

        let found = super::scan_player_candidates(
            std::slice::from_ref(&path_dir),
            &specs,
        );
        let types: Vec<&str> =
            found.iter().map(|p| p.player_type.as_str()).collect();
        assert_eq!(
            types,
            vec!["mpv", "vlc", "potplayer"],
            "missing players are skipped and recommended ones come first"
        );
        assert_eq!(found.first().map(|p| p.recommended), Some(true));
        assert_eq!(found.get(1).map(|p| p.recommended), Some(false));
        assert!(
            found
                .iter()
                .all(|p| std::path::Path::new(&p.path).is_file()),
            "every detected path must exist on disk"
        );
        assert_eq!(
            found.first().map(|p| p.name.clone()).unwrap_or_default(),
            "mpv"
        );

        // The same player found twice (PATH and install dir) is reported once.
        let mut dup_specs = specs.clone();
        dup_specs.push(super::PlayerCandidateSpec {
            player_type: "mpv",
            name: "mpv",
            recommended: true,
            exe_names: &["mpv"],
            paths: vec![mpv_on_path.clone()],
        });
        let deduped = super::scan_player_candidates(&[path_dir], &dup_specs);
        assert_eq!(deduped.len(), 3, "duplicate player paths must collapse");
        let mpv_entries =
            deduped.iter().filter(|p| p.player_type == "mpv").count();
        assert_eq!(mpv_entries, 1);
    }

    // ── Trakt device-auth helpers ────────────────────────────────────────────

    #[test]
    fn trakt_client_id_change_is_detected_after_trimming() {
        assert!(!super::trakt_client_id_changed("abc", "  abc  "));
        assert!(!super::trakt_client_id_changed("", "   "));
        assert!(super::trakt_client_id_changed("abc", "def"));
        assert!(super::trakt_client_id_changed("abc", ""));
        assert!(super::trakt_client_id_changed("", "abc"));
    }

    #[test]
    fn delete_token_file_removes_owned_token_and_ignores_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        assert_eq!(super::delete_token_file_at(&path), Ok(false));
        std::fs::write(&path, "{}").expect("write token stub");
        assert_eq!(super::delete_token_file_at(&path), Ok(true));
        assert!(!path.exists(), "token file must be deleted");
        assert_eq!(super::delete_token_file_at(&path), Ok(false));
    }

    #[test]
    fn trakt_device_errors_classify_status_and_invalid_client() {
        assert!(super::trakt_error_is_invalid_client(
            "API error HTTP 400: {\"error\":\"invalid_client\"}"
        ));
        assert!(!super::trakt_error_is_invalid_client(
            "API error HTTP 400: {}"
        ));
        assert_eq!(
            super::trakt_device_failure_status(
                &etlp_sync::SyncError::DeviceFlowTimeout
            ),
            "expired"
        );
        assert_eq!(
            super::trakt_device_failure_status(&etlp_sync::SyncError::Api {
                status: 400,
                body: "{\"error\":\"access_denied\"}".to_owned(),
            }),
            "denied"
        );
        assert_eq!(
            super::trakt_device_failure_status(&etlp_sync::SyncError::Api {
                status: 400,
                body: "{\"error\":\"invalid_client\"}".to_owned(),
            }),
            "error"
        );
    }

    #[tokio::test]
    async fn cancel_trakt_device_auth_signals_poll_and_bumps_epoch() {
        let state = super::GuiState::new_for_test();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        if let Ok(mut slot) = state.trakt_auth_cancel.lock() {
            *slot = Some(tx);
        }
        let epoch = super::cancel_trakt_device_auth_task(&state);
        assert_eq!(epoch, 1);
        assert_eq!(state.trakt_auth_epoch.load(Ordering::Acquire), 1);
        assert!(
            rx.await.is_ok(),
            "cancel must signal the in-flight poll to stop"
        );
        // The slot is drained, so a repeated cancel is a harmless bump.
        assert_eq!(super::cancel_trakt_device_auth_task(&state), 2);
        assert_eq!(state.trakt_auth_epoch.load(Ordering::Acquire), 2);
    }

    #[test]
    fn trakt_unknown_baseline_preserves_until_effective_id_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), "client-a")
                .expect("missing marker is known"),
            super::TraktBaselineOutcome::Known
        );
        super::record_trakt_unknown_baseline(dir.path(), "client-a")
            .expect("record baseline");
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), "client-a")
                .expect("preserve opaque baseline"),
            super::TraktBaselineOutcome::Preserve {
                bind_to: Some("client-a".to_owned()),
            }
        );
        assert!(super::trakt_unknown_baseline_path(dir.path()).is_file());
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), "client-b")
                .expect("retire stale baseline"),
            super::TraktBaselineOutcome::ChangedFromUnknown
        );
        assert!(
            super::trakt_unknown_baseline_path(dir.path()).is_file(),
            "state probe must leave marker cleanup to a successful reconcile"
        );
    }

    #[test]
    fn trakt_unknown_baseline_sentinel_and_unreadable_marker_fail_safe() {
        let dir = tempfile::tempdir().expect("tempdir");
        super::record_trakt_unknown_baseline_sentinel(dir.path())
            .expect("record sentinel");
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), "client-a")
                .expect("promote sentinel"),
            super::TraktBaselineOutcome::Preserve {
                bind_to: Some("client-a".to_owned()),
            }
        );
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), "client-a")
                .expect("preserve recorded id"),
            super::TraktBaselineOutcome::Preserve {
                bind_to: Some("client-a".to_owned()),
            }
        );
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), "client-b")
                .expect("retire on change"),
            super::TraktBaselineOutcome::ChangedFromUnknown
        );
        // An unreadable marker must fail safe and preserve the token without
        // binding it to a guessed ID.
        std::fs::remove_file(super::trakt_unknown_baseline_path(dir.path()))
            .expect("remove recorded marker");
        std::fs::create_dir(super::trakt_unknown_baseline_path(dir.path()))
            .expect("marker dir");
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), "client-b")
                .expect("unreadable marker preserves"),
            super::TraktBaselineOutcome::Preserve { bind_to: None }
        );
    }

    #[test]
    fn materialized_default_config_records_sentinel_and_blocks_publish_on_marker_failure()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let template = "[server]\nlisten_port = 58000\n";
        super::write_default_config_with_template(&path, template)
            .expect("write default config");
        assert!(path.is_file());
        let cfg = etlp_config::Config::load_file(&path).expect("load config");
        let next = super::effective_trakt_client_id(&cfg);
        assert_eq!(
            super::trakt_unknown_baseline_state(dir.path(), &next)
                .expect("promote sentinel"),
            super::TraktBaselineOutcome::Preserve {
                bind_to: Some(next),
            }
        );

        // A marker that cannot be written must prevent publishing the default
        // config so a later reconcile cannot mistake it for a known baseline
        // and delete a pre-existing token. `write_config_str` creates parent
        // directories, so place a regular file where the config directory
        // should be: `create_dir_all` then fails with AlreadyExists (never the
        // PermissionDenied elevation fallback).
        let blocked = tempfile::tempdir().expect("blocked dir");
        let blocked_dir = blocked.path().join("missing");
        std::fs::write(&blocked_dir, b"not a directory")
            .expect("blocking file");
        let blocked_cfg = blocked_dir.join("config.toml");
        assert!(
            super::write_default_config_with_template(&blocked_cfg, template)
                .is_err()
        );
        assert!(
            !blocked_cfg.exists(),
            "config must not be published without the unknown-baseline marker"
        );
        assert!(blocked_dir.is_file(), "blocking file must remain untouched");
    }

    #[test]
    fn load_or_default_config_does_not_materialize_missing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        super::load_or_default_config(dir.path()).expect("defaults");
        assert!(!dir.path().join("config.toml").exists());
        assert!(!super::trakt_unknown_baseline_path(dir.path()).exists());
    }

    #[tokio::test]
    async fn config_materialization_helper_reconciles_legacy_token_without_host_dirs()
     {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        std::fs::write(
            cfg_dir.path().join("config.toml"),
            "[trakt]\nclient_id = \"client-a\"\n",
        )
        .expect("write config");
        let token_path =
            data_dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let legacy = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1
        });
        std::fs::write(
            &token_path,
            serde_json::to_string(&legacy).expect("json"),
        )
        .expect("write token");
        let state = super::GuiState::new_for_test();
        let (config, cleanup) = super::load_or_create_config_with_state_at(
            &state,
            cfg_dir.path(),
            data_dir.path(),
        )
        .await
        .expect("materialize + reconcile");
        assert!(cleanup.is_none());
        assert_eq!(config.trakt.client_id, "client-a");
        assert_eq!(
            etlp_sync::trakt::token_client_id_at(&token_path).as_deref(),
            Some("client-a")
        );
    }

    #[test]
    fn sync_trakt_effective_client_id_cancels_active_poll_even_without_token() {
        let state = super::GuiState::new_for_test();
        {
            let mut slot = state
                .trakt_effective_client_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *slot = Some("client-a".to_owned());
        }
        let pending = super::TraktPendingAuth {
            user_code: "ABCD-1234".to_owned(),
            verification_url: "https://trakt.tv/activate".to_owned(),
            activation_url: "https://trakt.tv/activate?code=ABCD-1234"
                .to_owned(),
            expires_at_ms: 10_000,
        };
        super::set_trakt_pending_auth(&state, 7, pending);
        assert!(super::sync_trakt_effective_client_id(&state, "client-b"));
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_none());
        let epoch = state.trakt_auth_epoch.load(Ordering::Acquire);
        assert!(epoch >= 1);
        // Repeating the same effective ID must not bump the epoch again.
        assert!(!super::sync_trakt_effective_client_id(&state, "client-b"));
        assert_eq!(state.trakt_auth_epoch.load(Ordering::Acquire), epoch);
    }

    #[test]
    fn legacy_bind_conflict_detects_concurrently_bound_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        assert!(!super::legacy_bind_left_conflict(&path, "client-b"));
        let legacy = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1
        });
        std::fs::write(&path, serde_json::to_string(&legacy).expect("json"))
            .expect("write legacy");
        assert!(!super::legacy_bind_left_conflict(&path, "client-b"));
        let bound = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1,
            "client_id": "client-a"
        });
        std::fs::write(&path, serde_json::to_string(&bound).expect("json"))
            .expect("write bound");
        assert!(super::legacy_bind_left_conflict(&path, "client-b"));
        assert!(!super::legacy_bind_left_conflict(&path, "client-a"));
    }

    #[tokio::test]
    async fn reconcile_with_baseline_preserves_unknown_token_until_effective_id_changes()
     {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        let token_path =
            data_dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let bound_other = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1,
            "client_id": "client-old"
        });
        std::fs::write(
            &token_path,
            serde_json::to_string(&bound_other).expect("json"),
        )
        .expect("write token");
        super::record_trakt_unknown_baseline(cfg_dir.path(), "client-a")
            .expect("record baseline");
        let state = super::GuiState::new_for_test();
        let mut config = etlp_config::Config::with_defaults(
            cfg_dir.path().join("config.toml"),
        );
        config.trakt.client_id = "client-a".to_owned();
        super::reconcile_trakt_token_at_with_baseline(
            &state,
            &config,
            &token_path,
            Some(cfg_dir.path()),
        )
        .await
        .expect("baseline preserves token");
        assert!(token_path.is_file());
        assert_eq!(
            etlp_sync::trakt::token_client_id_at(&token_path).as_deref(),
            Some("client-old")
        );

        config.trakt.client_id = "client-b".to_owned();
        super::reconcile_trakt_token_at_with_baseline(
            &state,
            &config,
            &token_path,
            Some(cfg_dir.path()),
        )
        .await
        .expect("changed effective id invalidates token");
        assert!(!token_path.exists());
        assert!(!super::trakt_unknown_baseline_path(cfg_dir.path()).exists());
    }

    #[tokio::test]
    async fn unknown_baseline_binds_legacy_token_to_baseline_id() {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        let token_path =
            data_dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let legacy = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1
        });
        std::fs::write(
            &token_path,
            serde_json::to_string(&legacy).expect("json"),
        )
        .expect("write token");
        super::record_trakt_unknown_baseline(cfg_dir.path(), "client-a")
            .expect("record baseline");
        let state = super::GuiState::new_for_test();
        let mut config = etlp_config::Config::with_defaults(
            cfg_dir.path().join("config.toml"),
        );
        config.trakt.client_id = "client-a".to_owned();
        super::reconcile_trakt_token_at_with_baseline(
            &state,
            &config,
            &token_path,
            Some(cfg_dir.path()),
        )
        .await
        .expect("preserve and bind legacy token");
        assert!(token_path.is_file());
        assert_eq!(
            etlp_sync::trakt::token_client_id_at(&token_path).as_deref(),
            Some("client-a")
        );

        config.trakt.client_id = "client-b".to_owned();
        super::reconcile_trakt_token_at_with_baseline(
            &state,
            &config,
            &token_path,
            Some(cfg_dir.path()),
        )
        .await
        .expect("changed effective id invalidates bound legacy token");
        assert!(!token_path.exists());
        assert!(!super::trakt_unknown_baseline_path(cfg_dir.path()).exists());
    }

    #[tokio::test]
    async fn changed_unknown_baseline_keeps_marker_when_token_invalidation_fails()
     {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        let token_path =
            data_dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let legacy = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1
        });
        std::fs::write(
            &token_path,
            serde_json::to_string(&legacy).expect("json"),
        )
        .expect("write token");
        super::record_trakt_unknown_baseline(cfg_dir.path(), "client-a")
            .expect("record baseline");
        let state = super::GuiState::new_for_test();
        let mut config = etlp_config::Config::with_defaults(
            cfg_dir.path().join("config.toml"),
        );
        config.trakt.client_id = "client-b".to_owned();

        {
            let Some(_lock_guard) = TokenFileLock::lock(&token_path) else {
                eprintln!(
                    "skipping changed_unknown_baseline test: directory permissions are not enforced (root/CAP_DAC_OVERRIDE)"
                );
                return;
            };
            let err = super::reconcile_trakt_token_at_with_baseline(
                &state,
                &config,
                &token_path,
                Some(cfg_dir.path()),
            )
            .await
            .expect_err("failed token removal must surface an error");
            assert!(!err.is_empty());
            assert!(token_path.is_file(), "failed cleanup must keep the token");
            assert!(
                super::trakt_unknown_baseline_path(cfg_dir.path()).is_file(),
                "marker must remain until token invalidation succeeds"
            );
        }

        super::reconcile_trakt_token_at_with_baseline(
            &state,
            &config,
            &token_path,
            Some(cfg_dir.path()),
        )
        .await
        .expect("retry must invalidate the unbound token");
        assert!(
            !token_path.exists(),
            "retry must delete the unbound token instead of binding it to client-b"
        );
        assert!(!super::trakt_unknown_baseline_path(cfg_dir.path()).exists());
    }

    /// Restores token deletion permissions/handles on drop so a failed
    /// assertion never leaves the tempdir locked or read-only.
    struct TokenFileLock {
        #[cfg(windows)]
        file: Option<std::fs::File>,
        #[cfg(unix)]
        dir: std::path::PathBuf,
        #[cfg(unix)]
        mode: u32,
    }

    impl TokenFileLock {
        #[cfg(windows)]
        fn lock(path: &std::path::Path) -> Option<Self> {
            use std::os::windows::fs::OpenOptionsExt as _;
            // Rust 1.86+ deletes read-only files on Windows via
            // FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, so the readonly
            // attribute no longer blocks `remove_file`. Hold an exclusive
            // handle instead: `remove_file` fails with a sharing violation
            // until the guard drops and releases it.
            let file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(path)
                .expect("open token file without sharing");
            Some(Self { file: Some(file) })
        }

        #[cfg(unix)]
        fn lock(path: &std::path::Path) -> Option<Self> {
            use std::os::unix::fs::PermissionsExt;
            let dir = path.parent().expect("token parent");
            let metadata = std::fs::metadata(dir).expect("dir metadata");
            let original_mode = metadata.permissions().mode() & 0o7777;
            let locked_mode = original_mode & !0o222;
            std::fs::set_permissions(
                dir,
                std::fs::Permissions::from_mode(locked_mode),
            )
            .expect("set dir permissions");
            let guard = Self {
                dir: dir.to_path_buf(),
                mode: original_mode,
            };
            // root / CAP_DAC_OVERRIDE (and some filesystems) ignore directory
            // write bits; probe first and skip instead of relying on a delete
            // failure that cannot happen there.
            let probe = dir.join(".kiseki-write-probe");
            if std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&probe)
                .is_ok()
            {
                let _ = std::fs::remove_file(&probe);
                drop(guard);
                return None;
            }
            Some(guard)
        }
    }

    impl Drop for TokenFileLock {
        fn drop(&mut self) {
            #[cfg(windows)]
            {
                drop(self.file.take());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &self.dir,
                    std::fs::Permissions::from_mode(self.mode),
                );
            }
        }
    }

    #[tokio::test]
    async fn explicit_client_id_change_cleanup_cancels_poll_and_reports_failure()
     {
        let cfg_dir = tempfile::tempdir().expect("cfg dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        let config_path = cfg_dir.path().join("config.toml");
        // Use a controlled fixture instead of the embedded default template.
        std::fs::write(
            &config_path,
            "[trakt]\nclient_id = \"\"\nclient_secret = \"secret\"\n",
        )
        .expect("write config");
        let mut config =
            etlp_config::Config::load_file(&config_path).expect("load config");
        config.trakt.client_id = String::new();
        let token_path =
            data_dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let token = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1,
            "client_id": "old"
        });
        std::fs::write(
            &token_path,
            serde_json::to_string(&token).expect("json"),
        )
        .expect("write token");
        super::record_trakt_unknown_baseline(cfg_dir.path(), "old")
            .expect("record baseline");
        let state = super::GuiState::new_for_test();
        let pending = super::TraktPendingAuth {
            user_code: "ABCD-1234".to_owned(),
            verification_url: "https://trakt.tv/activate".to_owned(),
            activation_url: "https://trakt.tv/activate?code=ABCD-1234"
                .to_owned(),
            expires_at_ms: 10_000,
        };
        super::set_trakt_pending_auth(&state, 11, pending);
        let before_epoch = state.trakt_auth_epoch.load(Ordering::Acquire);
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
        if let Ok(mut slot) = state.trakt_auth_cancel.lock() {
            *slot = Some(cancel_tx);
        }

        let errors = super::apply_explicit_trakt_client_id_change(
            &state,
            cfg_dir.path(),
            &config_path,
            &config,
            Some(&token_path),
        )
        .await;
        assert!(errors.is_empty(), "cleanup failed: {errors:?}");
        assert!(!token_path.exists());
        assert!(!super::trakt_unknown_baseline_path(cfg_dir.path()).exists());
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_none());
        assert!(state.trakt_auth_epoch.load(Ordering::Acquire) > before_epoch);
        assert!(
            cancel_rx.await.is_ok(),
            "active poll must receive the cancel signal"
        );

        // A token path that cannot be removed must return an error, cancel the
        // poll, and retain the unknown-baseline marker until token removal
        // succeeds on a retry.
        let blocked_path = data_dir.path().join("blocked-token");
        std::fs::create_dir(&blocked_path).expect("blocked dir");
        super::record_trakt_unknown_baseline(cfg_dir.path(), "old")
            .expect("record baseline");
        let pending2 = super::TraktPendingAuth {
            user_code: "EFGH-5678".to_owned(),
            verification_url: "https://trakt.tv/activate".to_owned(),
            activation_url: "https://trakt.tv/activate?code=EFGH-5678"
                .to_owned(),
            expires_at_ms: 10_000,
        };
        super::set_trakt_pending_auth(&state, 12, pending2);
        let before_second = state.trakt_auth_epoch.load(Ordering::Acquire);
        let (cancel_tx2, cancel_rx2) = tokio::sync::oneshot::channel::<()>();
        if let Ok(mut slot) = state.trakt_auth_cancel.lock() {
            *slot = Some(cancel_tx2);
        }
        let errors = super::apply_explicit_trakt_client_id_change(
            &state,
            cfg_dir.path(),
            &config_path,
            &config,
            Some(&blocked_path),
        )
        .await;
        assert!(
            !errors.is_empty(),
            "remove failure must be surfaced to the caller"
        );
        assert!(
            super::trakt_unknown_baseline_path(cfg_dir.path()).is_file(),
            "failed token removal must retain the unknown-baseline marker"
        );
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_none());
        assert!(state.trakt_auth_epoch.load(Ordering::Acquire) > before_second);
        assert!(
            cancel_rx2.await.is_ok(),
            "poll cancellation must still fire when token removal fails"
        );

        // Retrying once the token can be removed clears the marker.
        std::fs::remove_dir(&blocked_path).expect("remove blocked dir");
        let legacy = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1
        });
        std::fs::write(
            &token_path,
            serde_json::to_string(&legacy).expect("json"),
        )
        .expect("write legacy token");
        let errors = super::apply_explicit_trakt_client_id_change(
            &state,
            cfg_dir.path(),
            &config_path,
            &config,
            Some(&token_path),
        )
        .await;
        assert!(errors.is_empty(), "retry cleanup failed: {errors:?}");
        assert!(!token_path.exists());
        assert!(!super::trakt_unknown_baseline_path(cfg_dir.path()).exists());
    }

    #[test]
    fn trakt_post_save_action_selects_expected_branch() {
        use super::TraktPostSaveAction as Action;
        assert_eq!(
            super::trakt_post_save_action(Some("a"), "b", true),
            Action::ExplicitChange
        );
        assert_eq!(
            super::trakt_post_save_action(Some(""), "a", false),
            Action::ExplicitChange
        );
        assert_eq!(
            super::trakt_post_save_action(Some("a"), "a", true),
            Action::Reconcile
        );
        assert_eq!(
            super::trakt_post_save_action(None, "a", true),
            Action::Reconcile
        );
        assert_eq!(
            super::trakt_post_save_action(None, "a", false),
            Action::RecordUnknownBaseline
        );
    }

    #[test]
    fn clear_client_secret_only_with_builtin_and_empty_custom_id() {
        assert!(super::should_clear_trakt_client_secret("", true));
        assert!(super::should_clear_trakt_client_secret("   ", true));
        assert!(!super::should_clear_trakt_client_secret("abc", true));
        assert!(!super::should_clear_trakt_client_secret("", false));
    }

    #[test]
    fn bangumi_credentials_builder_requires_non_blank_token() {
        let cfg = etlp_config::Config::with_defaults(std::path::PathBuf::from(
            "config.toml",
        ));
        assert!(matches!(
            super::build_bangumi_api_with_credentials(&cfg, "user", "   "),
            Ok(None)
        ));
        assert!(matches!(
            super::build_bangumi_api_with_credentials(&cfg, "user", "token"),
            Ok(Some(_))
        ));
    }

    #[tokio::test]
    async fn reconcile_trakt_token_at_binds_legacy_and_invalidates_changed_client_id()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let state = super::GuiState::new_for_test();
        let legacy = serde_json::json!({
            "access_token": "acc",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "ref",
            "created_at": 1
        });
        std::fs::write(
            &token_path,
            serde_json::to_string(&legacy).expect("json"),
        )
        .expect("write token");

        let mut config =
            etlp_config::Config::with_defaults(dir.path().join("config.toml"));
        config.trakt.client_id = "client-a".to_owned();
        super::reconcile_trakt_token_at(&state, &config, &token_path)
            .await
            .expect("bind legacy token");
        assert_eq!(
            etlp_sync::trakt::token_client_id_at(&token_path).as_deref(),
            Some("client-a")
        );
        assert!(token_path.is_file());

        let pending = super::TraktPendingAuth {
            user_code: "ABCD-1234".to_owned(),
            verification_url: "https://trakt.tv/activate".to_owned(),
            activation_url: "https://trakt.tv/activate?code=ABCD-1234"
                .to_owned(),
            expires_at_ms: 10_000,
        };
        super::set_trakt_pending_auth(&state, 9, pending);
        config.trakt.client_id = "client-b".to_owned();
        super::reconcile_trakt_token_at(&state, &config, &token_path)
            .await
            .expect("invalidate mismatched token");
        assert!(!token_path.exists());
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_none());
    }

    #[test]
    fn trakt_pending_auth_is_guarded_by_epoch_expiry_and_cancel() {
        let state = super::GuiState::new_for_test();
        let info = super::TraktPendingAuth {
            user_code: "ABCD-1234".to_owned(),
            verification_url: "https://trakt.tv/activate".to_owned(),
            activation_url: "https://trakt.tv/activate?code=ABCD-1234"
                .to_owned(),
            expires_at_ms: 10_000,
        };

        super::set_trakt_pending_auth(&state, 3, info.clone());
        let active = super::active_trakt_pending_auth_at(&state, 9_999);
        assert_eq!(
            active.as_ref().map(|p| p.user_code.as_str()),
            Some("ABCD-1234")
        );

        // Clearing with a stale epoch must leave the current session intact.
        assert!(!super::clear_trakt_pending_auth_if_epoch(&state, 2));
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_some());

        // Clearing with the matching epoch removes it.
        assert!(super::clear_trakt_pending_auth_if_epoch(&state, 3));
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_none());

        // Cancel clears active pending auth immediately.
        super::set_trakt_pending_auth(&state, 4, info.clone());
        let _ = super::cancel_trakt_device_auth_task(&state);
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_none());

        // Expired pending auth returns None and cleans up the stored entry.
        super::set_trakt_pending_auth(&state, 5, info);
        assert!(super::active_trakt_pending_auth_at(&state, 10_000).is_none());
        assert!(super::active_trakt_pending_auth_at(&state, 9_999).is_none());
    }

    #[test]
    fn config_dto_exposes_gui_onboarding_and_persistence_fields() {
        let mut cfg = etlp_config::Config::with_defaults(
            std::path::PathBuf::from("config.toml"),
        );
        cfg.gui.onboarding_completed = true;
        cfg.gui.persist_recent_syncs = false;
        cfg.gui.recent_sync_limit = 42;

        let dto = super::ConfigDto::from(&cfg);
        assert!(dto.onboarding_completed);
        assert!(!dto.persist_recent_syncs);
        assert_eq!(dto.recent_sync_limit, 42);
    }

    #[test]
    fn onboarding_skips_legacy_config_with_empty_player_path_but_shows_fresh_install()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        // Legacy existing config from an older release: `player = "mpv"` via PATH,
        // `player_path = ""`, and no `[gui].onboarding_completed` key at all.
        let legacy_path = dir.path().join("config.toml");
        std::fs::write(
            &legacy_path,
            "[emby]\nplayer = \"mpv\"\n[dev]\nplayer_path = \"\"\n[gui]\nsilent_start = false\n",
        )
        .expect("write legacy config");
        let legacy_cfg = etlp_config::Config::load_file(&legacy_path)
            .expect("load legacy config");
        let legacy_state =
            super::resolve_onboarding_state(Some(&legacy_path), &legacy_cfg);
        assert!(
            !legacy_state.should_show,
            "upgrading user with legacy config.toml must never see onboarding"
        );

        // Fresh install: no config existed before boot -> template writes
        // explicit `onboarding_completed = false`.
        let fresh_dir = tempfile::tempdir().expect("tempdir");
        let fresh_path = fresh_dir.path().join("config.toml");
        std::fs::write(
            &fresh_path,
            "[emby]\nplayer = \"mpv\"\n[dev]\nplayer_path = \"\"\n[gui]\nonboarding_completed = false\n",
        )
        .expect("write fresh config");
        let fresh_cfg = etlp_config::Config::load_file(&fresh_path)
            .expect("load fresh config");
        let fresh_state =
            super::resolve_onboarding_state(Some(&fresh_path), &fresh_cfg);
        assert!(
            fresh_state.should_show,
            "fresh install with explicit onboarding_completed = false must show onboarding"
        );
    }

    #[test]
    fn config_dto_preserves_blank_bangumi_enable_host() {
        let mut cfg = etlp_config::Config::with_defaults(
            std::path::PathBuf::from("config.toml"),
        );
        cfg.bangumi.enable_host = String::new();
        assert_eq!(super::ConfigDto::from(&cfg).bangumi_enable_host, "");

        cfg.bangumi.enable_host = "localhost, 192.168.".to_owned();
        assert_eq!(
            super::ConfigDto::from(&cfg).bangumi_enable_host,
            "localhost, 192.168."
        );
    }

    #[test]
    fn load_or_default_config_rejects_parse_error_and_preserves_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let broken = "[server]\nlisten_port = = 123\n";
        std::fs::write(&path, broken).expect("write broken config");

        let err = super::load_or_default_config(dir.path())
            .expect_err("parse error must be returned to caller");
        assert!(
            err.contains("config.toml"),
            "error should name the file: {err}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read config"),
            broken,
            "unparseable config file must be preserved verbatim"
        );
    }

    #[test]
    fn merge_bangumi_maps_preserves_invalid_existing_lines() {
        let existing = vec![
            "garbage-not-a-mapping".to_owned(),
            "tmdb:100|type:tv|S1 -> bgm:500".to_owned(),
        ];
        let imported = vec![
            "tmdb:200|type:tv|S1 -> bgm:600".to_owned(),
            "also invalid".to_owned(),
        ];

        let (merged, added, replaced) =
            super::merge_bangumi_maps(&existing, &imported, false);

        assert_eq!(added, 1);
        assert_eq!(replaced, 0);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0], "garbage-not-a-mapping");
        assert_eq!(merged[1], "tmdb:100|type:tv|S1 -> bgm:500");
        assert_eq!(merged[2], "tmdb:200|type:tv|S1 -> bgm:600");
    }

    #[test]
    fn requested_listen_port_normalizes_and_rejects_invalid_values() {
        assert_eq!(
            super::requested_listen_port(&serde_json::json!(58_001))
                .expect("port"),
            58_001
        );
        assert_eq!(
            super::requested_listen_port(&serde_json::json!(70_000))
                .expect("clamped"),
            u16::MAX
        );
        assert_eq!(
            super::requested_listen_port(&serde_json::json!(0)).expect("min"),
            1
        );
        assert_eq!(
            super::requested_listen_port(&serde_json::Value::Null)
                .expect("default"),
            etlp_config::DEFAULT_LISTEN_PORT as u16
        );
        assert!(
            super::requested_listen_port(&serde_json::json!("58000")).is_err()
        );
        assert!(super::requested_listen_port(&serde_json::json!(-1)).is_err());
        assert!(
            super::requested_listen_port(&serde_json::json!(4_294_967_296_i64))
                .is_err()
        );
    }

    #[test]
    fn recovery_and_kill_cleanup_are_one_shot() {
        let state = super::GuiState::new_for_test();
        assert!(state.claim_session_recovery());
        assert!(!state.claim_session_recovery());
        assert!(state.claim_kill_players_once());
        assert!(!state.claim_kill_players_once());
    }

    #[tokio::test]
    async fn stop_server_locked_preserves_app_state_for_reuse() {
        let state = super::GuiState::new_for_test();
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg =
            etlp_config::Config::with_defaults(dir.path().join("config.toml"));
        let reqwest_client =
            reqwest::Client::builder().build().expect("client");
        let dl = etlp_download::DownloadManager::new(
            dir.path().to_path_buf(),
            0,
            etlp_download::DEFAULT_MAX_CONCURRENT,
            etlp_download::DEFAULT_MAX_PER_DOMAIN,
            reqwest_client,
        );
        let http = etlp_net::HttpClientBuilder::new()
            .build()
            .expect("http client");
        let app_state = std::sync::Arc::new(etlp_server::AppState::new(
            cfg,
            dl,
            http,
            dir.path().to_path_buf(),
        ));
        *state.app_state.lock().expect("lock") = Some(app_state);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        *state.shutdown_tx.lock().expect("lock") = Some(tx);
        state.running.store(true, Ordering::Release);
        state.port.store(58_123, Ordering::Release);

        super::stop_server_locked(&state).await.expect("stop");

        assert!(!state.running.load(Ordering::Acquire));
        assert!(
            state.app_state.lock().expect("lock").is_some(),
            "AppState must survive stop so the next start reuses session tracking"
        );
        assert!(state.shutdown_tx.lock().expect("lock").is_none());
        assert!(rx.await.is_ok());
    }

    #[test]
    fn startup_update_cooldown_respects_window() {
        assert!(!super::auto_update_cooldown_active(0, 1_000));
        assert!(super::auto_update_cooldown_active(1_000, 1_005));
        assert!(super::auto_update_cooldown_active(
            1_000,
            1_000 + super::STARTUP_UPDATE_COOLDOWN_MS - 1
        ));
        assert!(!super::auto_update_cooldown_active(
            1_000,
            1_000 + super::STARTUP_UPDATE_COOLDOWN_MS
        ));
        assert!(!super::auto_update_cooldown_active(1_000, 999));
    }

    #[test]
    fn diagnostic_markdown_escapes_metadata_reason_and_log_fence() {
        let cfg = diagnostic_test_config();
        let ts = sample_log_timestamp_ms();
        let diag = etlp_server::BangumiSyncDiagnostic {
            series_name: "Bad *Show* [x](https://evil.example) <b>".to_owned(),
            original_title: Some("Orig _Title_".to_owned()),
            media_type: "episode".to_owned(),
            reason: "- fake list\n1) ordered\n# heading\n---\n===\ntoken=BGMSECRETTOKEN123"
                .to_owned(),
            timestamp_ms: u64::try_from(ts).unwrap_or(0),
            ..Default::default()
        };
        let records = vec![record_with_diagnostic(1, Some(diag))];
        let logs = vec![
            "2025-01-02 03:04:05.678+08:00 INFO bangumi: ```injected```"
                .to_owned(),
        ];
        let md =
            super::build_diagnostic_markdown(&cfg, &records, Some(1), &logs)
                .expect("diagnostic markdown must assemble");

        assert!(md.contains(r"Bad \*Show\* \[x\](https://evil.example) \<b\>"));
        assert!(md.contains(r"Orig \_Title\_"));
        assert!(md.contains(r"\- fake list"));
        assert!(md.contains(r"\1) ordered"));
        assert!(md.contains(r"\# heading"));
        assert!(md.contains(r"\---"));
        assert!(md.contains(r"\==="));
        assert!(!md.contains("BGMSECRETTOKEN123"));
        assert!(
            md.contains("````text"),
            "fence must be longer than the backtick run:\n{md}"
        );
        assert!(md.trim_end().ends_with("````"));
    }

    #[test]
    fn diagnostic_log_files_scan_rotated_files_and_timestamp_zero_falls_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let base = dir.path().join("kiseki.log");
        let rotated_1 = super::rotated_log_path(&base, 1);
        let rotated_2 = super::rotated_log_path(&base, 2);
        std::fs::write(
            &rotated_2,
            "2025-01-02 03:03:50.000+08:00 INFO bangumi: old rotated line\n",
        )
        .expect("write .2");
        std::fs::write(
            &rotated_1,
            "2025-01-02 03:04:10.000+08:00 INFO bangumi: newer rotated line\n",
        )
        .expect("write .1");
        std::fs::write(
            &base,
            "2025-01-02 03:50:00.000+08:00 INFO bangumi: far away line\n",
        )
        .expect("write base");

        let files = super::diagnostic_log_files(&base, 7);
        assert_eq!(files.len(), 3);
        let ts = u64::try_from(sample_log_timestamp_ms()).unwrap_or(0);
        let diag = etlp_server::BangumiSyncDiagnostic {
            timestamp_ms: ts,
            ..Default::default()
        };
        let (lines, used_fallback) =
            super::select_diagnostic_log_files(&diag, &files);
        assert!(!used_fallback);
        assert_eq!(lines.len(), 2, "both rotated matches must be kept");
        assert!(lines[0].contains("old rotated line"));
        assert!(lines[1].contains("newer rotated line"));
        assert!(
            !lines.iter().any(|line| line.contains("far away line")),
            "active file line outside the window must be skipped"
        );

        // Missing record timestamp (legacy records) falls back to the newest
        // bangumi lines across rotated files and is flagged.
        let legacy = etlp_server::BangumiSyncDiagnostic::default();
        let (fallback, flag) =
            super::select_diagnostic_log_files(&legacy, &files);
        assert!(flag);
        assert_eq!(fallback.len(), 3);
        assert!(fallback[0].contains("old rotated line"));
        assert!(fallback[1].contains("newer rotated line"));
        assert!(fallback[2].contains("far away line"));

        // A timestamped record whose window falls entirely outside the retained
        // logs must stay empty (never fall back to unrelated current lines).
        let future = etlp_server::BangumiSyncDiagnostic {
            // 3 hours later: all retained log lines fall before the window.
            timestamp_ms: ts + 10_800_000,
            ..Default::default()
        };
        let (outside, outside_fallback) =
            super::select_diagnostic_log_files(&future, &files);
        assert!(
            outside.is_empty(),
            "window outside rotated logs must not fall back: {outside:?}"
        );
        assert!(!outside_fallback);
    }

    #[test]
    fn complete_host_keyword_distinguishes_hosts_from_partial_globs() {
        assert_eq!(
            super::complete_host_keyword("emby.example.com:8096"),
            Some("emby.example.com")
        );
        assert_eq!(
            super::complete_host_keyword("[2001:db8::1]:8096"),
            Some("2001:db8::1")
        );
        assert_eq!(
            super::complete_host_keyword("192.168.1.50"),
            Some("192.168.1.50")
        );
        assert_eq!(super::complete_host_keyword("192.168.1"), None);
        assert_eq!(super::complete_host_keyword("emby"), None);
    }

    #[test]
    fn recent_syncs_page_slices_without_full_clone_and_clear_keeps_memory_on_failure()
     {
        let history = std::sync::Mutex::new(std::collections::VecDeque::new());
        if let Ok(mut buf) = history.lock() {
            for id in [3u64, 2, 1] {
                buf.push_back(simple_record(id));
            }
        }
        let cache = std::sync::Mutex::new(super::TodayCountCache::default());
        let page = super::recent_syncs_page_from(
            &history,
            &cache,
            1,
            1,
            1_700_000_000_002,
        );
        assert_eq!(page.total, 3);
        assert_eq!(page.today_total, 2);
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records.first().map(|r| r.id), Some(2));
        let empty = super::recent_syncs_page_from(
            &history,
            &cache,
            0,
            0,
            1_700_000_000_000,
        );
        assert_eq!(empty.total, 3);
        assert_eq!(empty.today_total, 3);
        assert!(empty.records.is_empty());

        let state = super::GuiState::new_for_test();
        if let Ok(mut buf) = state.sync_history.lock() {
            buf.push_back(simple_record(1));
        }
        let dir = tempfile::tempdir().expect("tempdir");
        // A directory at the target path is moved aside so the active path is
        // clear; deletion must not fail forever.
        let bad_path = dir.path().join("sync-history.json");
        std::fs::create_dir(&bad_path).expect("create blocking dir");
        assert!(super::clear_recent_syncs_at(&state, Some(&bad_path)).is_ok());
        assert!(!bad_path.exists());
        assert_eq!(state.sync_history.lock().map(|b| b.len()).unwrap_or(0), 0);

        // Normal file removal clears both disk and memory.
        let good_dir = tempfile::tempdir().expect("tempdir");
        let good_path = good_dir.path().join("sync-history.json");
        std::fs::write(&good_path, "{}").expect("write history stub");
        assert!(super::clear_recent_syncs_at(&state, Some(&good_path)).is_ok());
        assert!(!good_path.exists());
        assert_eq!(state.sync_history.lock().map(|b| b.len()).unwrap_or(0), 0);
    }

    #[tokio::test]
    async fn unified_proxy_save_materializes_template_sets_and_clears_both_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let cfg_dir = tempfile::tempdir()?;
        let data_dir = tempfile::tempdir()?;
        let state = super::GuiState::new_for_test();

        // Missing config.toml must materialize the full default template before
        // patching proxy_http and proxy_https together.
        super::update_proxy_url_in_dir(
            &state,
            cfg_dir.path(),
            data_dir.path(),
            Some("http://127.0.0.1:7890".to_owned()),
            || async { Ok(()) },
        )
        .await?;

        let cfg_path = cfg_dir.path().join("config.toml");
        let raw = std::fs::read_to_string(&cfg_path)?;
        assert!(
            raw.contains("[emby]") && raw.contains("[gui]"),
            "full default template must be materialized, got:\n{raw}"
        );
        let cfg = etlp_config::Config::load_file(&cfg_path)?;
        assert_eq!(
            cfg.dev.proxy_http.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            cfg.dev.proxy_https.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert!(!cfg.dev.proxy_enabled);

        // Clearing removes both keys in one write.
        super::update_proxy_url_in_dir(
            &state,
            cfg_dir.path(),
            data_dir.path(),
            None,
            || async { Ok(()) },
        )
        .await?;
        let cleared = etlp_config::Config::load_file(&cfg_path)?;
        assert_eq!(cleared.dev.proxy_http, None);
        assert_eq!(cleared.dev.proxy_https, None);
        Ok(())
    }

    #[tokio::test]
    async fn unified_proxy_save_rolls_back_verbatim_on_reload_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        let cfg_dir = tempfile::tempdir()?;
        let data_dir = tempfile::tempdir()?;
        let cfg_path = cfg_dir.path().join("config.toml");
        let original = concat!(
            "# keep my comment\n",
            "[dev]\n",
            "proxy_http = \"\" # explicit empty\n",
            "proxy_https = \"http://legacy.local:8443\"\n",
        );
        std::fs::write(&cfg_path, original)?;
        let original_bytes = std::fs::read(&cfg_path)?;

        let state = super::GuiState::new_for_test();
        let err = super::update_proxy_url_in_dir(
            &state,
            cfg_dir.path(),
            data_dir.path(),
            Some("http://127.0.0.1:7890".to_owned()),
            || async { Err("simulated client rebuild failure".to_owned()) },
        )
        .await;
        assert!(err.is_err());

        // Exact byte snapshot (comments + empty string + legacy split value)
        // must be restored verbatim.
        let after_bytes = std::fs::read(&cfg_path)?;
        assert_eq!(after_bytes, original_bytes);
        Ok(())
    }

    #[test]
    fn config_dto_exposes_playlist_version_selection()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");

        std::fs::write(&path, "[dev]\nversion_prefer_for_playlist = false\n")?;
        let dto =
            super::ConfigDto::from(&etlp_config::Config::load_file(&path)?);
        assert_eq!(dto.playlist_version_selection, "follow_only");

        std::fs::write(
            &path,
            "[dev]\nversion_prefer_for_playlist = false\n\
             [playlist]\nversion_selection = \"prefer_only\"\n",
        )?;
        let dto =
            super::ConfigDto::from(&etlp_config::Config::load_file(&path)?);
        assert_eq!(dto.playlist_version_selection, "prefer_only");
        Ok(())
    }

    #[test]
    fn playlist_version_selection_atomic_dual_key_patch_syncs_legacy_bool()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        std::fs::write(&path, include_str!("../default_config.toml"))?;

        for (mode, expected_legacy) in [
            ("follow_only", false),
            ("prefer_only", true),
            ("follow_with_prefer", true),
        ] {
            let patches = super::expand_config_patches(
                "playlist",
                "version_selection",
                &serde_json::Value::String(mode.to_owned()),
            )?;
            assert_eq!(patches.len(), 2);
            let refs: Vec<(&str, &str, &serde_json::Value)> = patches
                .iter()
                .map(|(s, k, v)| (s.as_str(), k.as_str(), v))
                .collect();
            crate::config_patch::patch_fields(&path, &refs)?;

            let cfg = etlp_config::Config::load_file(&path)?;
            assert_eq!(cfg.playlist.version_selection.as_str(), mode);
            assert_eq!(cfg.dev.version_prefer_for_playlist, expected_legacy);
        }

        // Invalid enum value is rejected before touching disk.
        let before = std::fs::read(&path)?;
        assert!(
            super::expand_config_patches(
                "playlist",
                "version_selection",
                &serde_json::Value::String("bogus".to_owned()),
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path)?, before);
        Ok(())
    }

    #[tokio::test]
    async fn timeline_replay_offline_checks_running_flag_and_no_session_falls_back()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let state = super::GuiState::from_initial_config(
            None,
            dir.path().to_path_buf(),
        );
        let origin = "https://emby.example.com";
        let fp = etlp_server::session_fingerprint(
            etlp_core::Server::Emby,
            origin,
            "user-1",
        )
        .expect("fp");
        let sess = etlp_server::StoredMediaSession {
            fingerprint: fp.clone(),
            server: etlp_core::Server::Emby,
            origin: origin.to_owned(),
            api_key: "SECRET_KEY".to_owned(),
            user_id: "user-1".to_owned(),
            device_id: "dev-1".to_owned(),
            client_name: None,
            device_name: None,
            client_version: None,
            auth_header: None,
            server_version: "4.9.0".to_owned(),
            mount_disk_mode: false,
            captured_at_ms: 1000,
        };
        state.session_store.upsert(sess)?;

        // Seed two records: id=1 WITH matching session, id=2 WITHOUT session.
        {
            let mut hist = state.sync_history.lock().expect("hist");
            hist.push_back(etlp_server::SyncRecord {
                id: 1,
                timestamp_ms: 1000,
                title: "Show A".to_owned(),
                series_title: "Show A".to_owned(),
                season_label: Some("S1".to_owned()),
                watched_summary: "E1".to_owned(),
                backfill_count: 0,
                is_movie: false,
                results: vec![],
                bangumi_diagnostic: None,
                playback: Some(etlp_server::PlaybackMeta {
                    server: "emby".to_owned(),
                    item_id: Some("101".to_owned()),
                    series_id: Some("10".to_owned()),
                    season_number: Some(1),
                    index: Some(1),
                    item_type: Some("Episode".to_owned()),
                    host_label: Some("emby.example.com".to_owned()),
                    web_url: Some(
                        "https://emby.example.com/web/index.html#!/item?id=101"
                            .to_owned(),
                    ),
                    media_source_id: Some("ms_101".to_owned()),
                    session_fingerprint: Some(fp.clone()),
                }),
            });
            hist.push_back(etlp_server::SyncRecord {
                id: 2,
                timestamp_ms: 1001,
                title: "Show B".to_owned(),
                series_title: "Show B".to_owned(),
                season_label: None,
                watched_summary: String::new(),
                backfill_count: 0,
                is_movie: true,
                results: vec![],
                bangumi_diagnostic: None,
                playback: Some(etlp_server::PlaybackMeta {
                    server: "emby".to_owned(),
                    item_id: Some("202".to_owned()),
                    series_id: None,
                    season_number: None,
                    index: None,
                    item_type: Some("Movie".to_owned()),
                    host_label: Some("other.example.com".to_owned()),
                    web_url: Some(
                        "https://other.example.com/web/index.html#!/item?id=202"
                            .to_owned(),
                    ),
                    media_source_id: None,
                    session_fingerprint: None,
                }),
            });
        }

        // Availability works in cold-start OFFLINE (app_state is None).
        let avail =
            super::compute_timeline_session_availability(&state, &[1, 2]);
        assert_eq!(avail.saved_session_count, 1);
        assert_eq!(avail.by_record_id.get(&1), Some(&true));
        assert_eq!(avail.by_record_id.get(&2), Some(&false));

        // Simulate paused state: app_state is Some(...), running is false!
        let cfg = etlp_config::Config::with_defaults(dir.path().join("c.toml"));
        let http = etlp_net::HttpClient::new()?;
        let dl = etlp_download::DownloadManager::new(
            dir.path().to_path_buf(),
            0,
            2,
            2,
            reqwest::Client::new(),
        );
        let app_state =
            std::sync::Arc::new(etlp_server::AppState::new_with_session_store(
                cfg,
                dl,
                http,
                dir.path().to_path_buf(),
                state.session_store.clone(),
            ));
        *state.app_state.lock().expect("app_state") = Some(app_state);
        state
            .running
            .store(false, std::sync::atomic::Ordering::Release);

        // Record 1 HAS a unique session, so paused service MUST report ServiceOffline
        // (checking `running`, NOT `app_state.is_none()`).
        let res1 =
            super::trigger_timeline_direct_replay_in_state(&state, 1).await;
        assert!(matches!(
            res1,
            etlp_server::DirectReplayOutcome::Failed {
                code: etlp_server::DirectReplayErrorCode::ServiceOffline,
                ..
            }
        ));

        // Record 2 has NO unique session -> MUST still fall back to web_url even when OFFLINE!
        let res2 =
            super::trigger_timeline_direct_replay_in_state(&state, 2).await;
        assert!(matches!(
            res2,
            etlp_server::DirectReplayOutcome::FallbackOpenWeb {
                reason: etlp_server::DirectReplayFallbackReason::NoSession,
                web_url: Some(_),
                session_cleared: false,
            }
        ));

        // Clearing sessions works while OFFLINE.
        assert_eq!(state.session_store.clear_all()?, 1);
        assert_eq!(state.session_store.count(), 0);
        Ok(())
    }

    #[test]
    fn diagnostic_markdown_excludes_playback_anchors_and_os_notify_suppression_is_strict()
     {
        let cfg = diagnostic_test_config();
        let mut rec = record_with_diagnostic(
            77,
            Some(etlp_server::BangumiSyncDiagnostic {
                series_name: "Show X".to_owned(),
                media_type: "tv".to_owned(),
                episodes: vec![1],
                season_number: Some(1),
                original_title: None,
                emby_series_premiere: None,
                emby_episode_air_date: None,
                tmdb_id: None,
                tmdb_series_premiere: None,
                tmdb_episode_air_date: None,
                date_preference: "emby".to_owned(),
                genres: "Anime".to_owned(),
                title_search_fallback: false,
                history_follow_media_server: false,
                subject_map_hit: false,
                reason: "unmatched".to_owned(),
                timestamp_ms: sample_log_timestamp_ms() as u64,
            }),
        );
        rec.playback = Some(etlp_server::PlaybackMeta {
            server: "emby".to_owned(),
            item_id: Some("999".to_owned()),
            series_id: None,
            season_number: Some(1),
            index: Some(1),
            item_type: Some("Episode".to_owned()),
            host_label: Some("emby.local".to_owned()),
            web_url: None,
            media_source_id: Some("ANCHOR_SOURCE_ID_SECRET".to_owned()),
            session_fingerprint: Some("FP_HASH_SHOULD_NOT_EXPORT".to_owned()),
        });
        let md = super::build_diagnostic_markdown(&cfg, &[rec], Some(77), &[])
            .expect("markdown");
        assert!(!md.contains("ANCHOR_SOURCE_ID_SECRET"));
        assert!(!md.contains("FP_HASH_SHOULD_NOT_EXPORT"));

        // OS notification suppression: ONLY true when window exists, visible,
        // NOT minimized, AND foreground focused.
        assert!(crate::should_suppress_playback_os_notification(
            true, true, false, true
        ));
        assert!(!crate::should_suppress_playback_os_notification(
            false, true, false, true
        ));
        assert!(!crate::should_suppress_playback_os_notification(
            true, false, false, true
        ));
        assert!(!crate::should_suppress_playback_os_notification(
            true, true, true, true
        ));
        assert!(!crate::should_suppress_playback_os_notification(
            true, true, false, false
        ));
    }
}
