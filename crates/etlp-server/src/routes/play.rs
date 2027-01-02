//! Main ToLocalPlayer route handlers.
//!
//! `POST /embyToLocalPlayer` and `POST /plexToLocalPlayer` are the primary
//! entry points called by the Tampermonkey userscript. Both respond with
//! HTTP 200 immediately and then drive the full play chain in a spawned task.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::Json;
use serde_json::{Value, json};
use tracing::{debug, info, warn};

use etlp_core::{PlaybackData, PlayerKind};
use etlp_media_server::{
    EmbyClient, EmbyParseConfig, ListContext, PlexParseConfig,
    PlexReceivedData, ReceivedData, assemble_episodes, assemble_episodes_alt,
    looks_like_legacy_shape, parse_received_data_emby,
    parse_received_data_plex, paths_equal,
};
use etlp_metrics::{PlayMetrics, Span};
use etlp_player::{
    DanDanConfig, DanDanHandle, LaunchArgs, LoadMode, LoadOptions, MpcHandle,
    MpvHandle, PlayerHandle, PlayerManager, PotHandle, SyncEntry, VlcHandle,
    resolve_player_executable,
};

use crate::state::SharedState;

/// Monotonically increasing session counter; each `run_player_chain` call gets
/// a unique ID so concurrent sessions write to distinct M3U8 files.
pub(crate) static SESSION_COUNTER: AtomicUsize = AtomicUsize::new(0);

// ── Public route handlers ─────────────────────────────────────────────────────

/// `POST /embyToLocalPlayer` – Emby and Jellyfin userscript entry point.
///
/// Responds 200 immediately; parsing and player launch run in a background
/// task so the browser is not left waiting.
pub async fn emby_to_local_player(
    State(state): State<SharedState>,
    payload: Result<Json<ReceivedData>, JsonRejection>,
) -> (StatusCode, Json<Value>) {
    let Json(received) = match payload {
        Ok(j) => j,
        Err(e) => {
            warn!("POST /embyToLocalPlayer: JSON parse failed — {e}");
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error": e.to_string()})),
            );
        }
    };
    info!("POST /embyToLocalPlayer received");
    if received.show_task_manager {
        info!("show_task_manager requested (GUI not available)");
        return (
            StatusCode::OK,
            Json(json!({"msg": "task manager not available"})),
        );
    }

    // Offload config reload and PATH preflight onto the blocking pool so
    // filesystem I/O (including slow PATH entries) never stalls an async
    // worker thread before answering 200.
    let preflight_state = state.clone();
    let preflight_err = tokio::task::spawn_blocking(move || {
        reload_config(&preflight_state);
        playback_launch_error(&preflight_state)
    })
    .await
    .ok()
    .flatten();
    if let Some(err) = preflight_err {
        return err;
    }

    let state2 = state.clone();
    tokio::spawn(async move {
        start_emby_play(state2, received).await;
    });

    (StatusCode::OK, Json(json!({"msg": "ok"})))
}

/// `POST /plexToLocalPlayer` – Plex userscript entry point.
pub async fn plex_to_local_player(
    State(state): State<SharedState>,
    Json(received): Json<PlexReceivedData>,
) -> (StatusCode, Json<Value>) {
    info!("POST /plexToLocalPlayer received");
    let preflight_state = state.clone();
    let preflight_err = tokio::task::spawn_blocking(move || {
        reload_config(&preflight_state);
        playback_launch_error(&preflight_state)
    })
    .await
    .ok()
    .flatten();
    if let Some(err) = preflight_err {
        return err;
    }

    let state2 = state.clone();
    tokio::spawn(async move {
        start_plex_play(state2, received).await;
    });

    (StatusCode::OK, Json(json!({"msg": "ok"})))
}

// ── Config reload ─────────────────────────────────────────────────────────────

pub(crate) fn reload_config(state: &SharedState) {
    let (bangumi_or_tmdb_changed, old_bgm_cache) = match state.config.write() {
        Ok(mut cfg) => {
            let path = cfg.path().to_path_buf();
            match etlp_config::Config::load_file(&path) {
                Ok(new_cfg) => {
                    let changed = cfg.bangumi != new_cfg.bangumi
                        || cfg.tmdb != new_cfg.tmdb;
                    let auth_changed = cfg.bangumi.username
                        != new_cfg.bangumi.username
                        || cfg.bangumi.access_token
                            != new_cfg.bangumi.access_token;
                    *cfg = new_cfg;
                    let old_cache = if auth_changed {
                        Some(state.replace_bgm_read_cache())
                    } else {
                        None
                    };
                    debug!("config reloaded from {}", path.display());
                    (changed, old_cache)
                }
                Err(e) => {
                    warn!("config reload failed: {e}");
                    (false, None)
                }
            }
        }
        Err(e) => {
            warn!("config write lock poisoned: {e}");
            (false, None)
        }
    };
    if bangumi_or_tmdb_changed {
        state.clear_bangumi_unmatched();
    }
    if let Some(old) = old_bgm_cache {
        old.invalidate_all();
    }
}

// ── Player launch config ──────────────────────────────────────────────────────

struct LaunchCfg {
    player_exe: String,
    /// `[emby].player` as configured, used only to infer the player *kind* when
    /// the resolved executable name carries no known alias (e.g. a renamed
    /// binary). The executable path itself always comes from
    /// `[dev].player_path` ([emby].player), preserving B14 path priority.
    configured_player: String,
    fullscreen: bool,
    disable_audio: bool,
    http_proxy: Option<String>,
    static_ipc: Option<String>,
    dandan: DanDanConfig,
    playlist_limit: usize,
    disable_progress_report: bool,
    completion_percent: f64,
    resume_rewind_sec: i64,
    chapters_priority: etlp_core::ChaptersPriority,
}

fn read_launch_cfg(state: &SharedState) -> Option<LaunchCfg> {
    let cfg = state.config.read().ok()?;
    let player = cfg.emby.player.clone();
    let player_exe = cfg
        .dev
        .player_path
        .clone()
        .unwrap_or_else(|| player.clone());
    let fullscreen = cfg.emby.fullscreen;
    let disable_audio = cfg.emby.disable_audio;
    // mpv only supports --http-proxy; use proxy_http.
    let http_proxy = if cfg.dev.proxy_enabled {
        cfg.dev.proxy_http.clone()
    } else {
        None
    };
    let static_ipc = cfg.dev.mpv_input_ipc_server.clone();
    let dandan = DanDanConfig {
        port: cfg.dandan.port,
        api_key: cfg.dandan.api_key.clone(),
    };
    let playlist_limit = match cfg.playlist.item_limit {
        0 => usize::MAX,
        n => n as usize,
    };
    let disable_progress_report = cfg.dev.disable_progress_report;
    let completion_percent = cfg.dev.completion_percent as f64;
    let resume_rewind_sec = cfg.dev.resume_rewind_sec as i64;
    let chapters_priority = cfg.dev.chapters_priority;
    Some(LaunchCfg {
        player_exe,
        configured_player: player,
        fullscreen,
        disable_audio,
        http_proxy,
        static_ipc,
        dandan,
        playlist_limit,
        disable_progress_report,
        completion_percent,
        resume_rewind_sec,
        chapters_priority,
    })
}

// ── Playback launch preflight ─────────────────────────────────────────────────

/// Stable error code returned when the configured player cannot be launched.
pub(crate) const ERR_PLAYER_MISSING: &str = "player_missing";

/// Build the fixed `{"error":{"code":…,"message":…}}` JSON body returned by the
/// play entry points on a preflight rejection. The userscript matches on
/// `code` and shows its own localized text, so `message` stays English for
/// logs and direct HTTP callers.
pub(crate) fn playback_error_response(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error": {"code": code, "message": message.into()}})),
    )
}

/// Infer the player kind from the resolved executable, falling back to the
/// configured `[emby].player` kind when the file name carries no known alias
/// (e.g. a renamed player binary). Only the *kind* inference falls back: the
/// executable that is actually spawned is always the one resolved from
/// `[dev].player_path` / `[emby].player`, so B14 path priority is unchanged.
pub(crate) fn detect_player_kind(
    exe: &str,
    configured_player: &str,
) -> PlayerKind {
    if let Some(kind) = PlayerKind::detect_from_path(exe) {
        return kind;
    }
    if let Some(kind) = PlayerKind::detect_from_path(configured_player) {
        debug!(
            exe = %exe,
            configured = %configured_player,
            kind = kind.as_str(),
            "player kind inferred from [emby].player"
        );
        return kind;
    }
    warn!(
        exe = %exe,
        configured = %configured_player,
        "player kind could not be inferred from the executable or [emby].player; assuming mpv"
    );
    PlayerKind::Mpv
}

/// Best-effort launchability preflight shared by `/kiseki`, `/etlp`,
/// `/embyToLocalPlayer`, and `/plexToLocalPlayer`.
///
/// Returns `Some(4xx)` only when the configured player is definitively
/// unlaunchable. Uncertain cases (and players launched through a URI/shell,
/// i.e. DandanPlay) fall through to the spawn stage so a false negative can
/// never block a playback that would have worked.
pub(crate) fn playback_launch_error(
    state: &SharedState,
) -> Option<(StatusCode, Json<Value>)> {
    let raw = {
        let Ok(cfg) = state.config.read() else {
            // A poisoned config lock is an internal error; do not mask it as a
            // missing-player rejection.
            return None;
        };
        cfg.dev
            .player_path
            .clone()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| cfg.emby.player.clone())
    };
    let exe = resolve_player_executable(raw.trim());
    let configured = {
        let Ok(cfg) = state.config.read() else {
            return None;
        };
        cfg.emby.player.clone()
    };
    let kind = detect_player_kind(&exe, &configured);
    // DandanPlay receives a `ddplay:` URI (or is resolved by its own launcher),
    // so a non-runnable configured exe must not reject the request.
    if kind == PlayerKind::DandanPlay {
        return None;
    }
    if etlp_player::preview_player_launch(&exe)
        != etlp_player::LaunchPreview::Missing
    {
        return None;
    }
    let shown = exe.trim();
    let shown = if shown.is_empty() { raw.trim() } else { shown };
    warn!(player = %shown, "playback preflight: player executable not found");
    Some(playback_error_response(
        StatusCode::BAD_REQUEST,
        ERR_PLAYER_MISSING,
        "player executable not found; check the player path in Kiseki settings or PATH",
    ))
}

/// Publish an accepted playback's failure to the host (OS notification +
/// Overview record) and to the log.
pub(crate) fn emit_playback_failure(
    state: &SharedState,
    session_id: usize,
    item_title: impl Into<String>,
    episode: Option<i64>,
    code: &str,
    reason: impl Into<String>,
) {
    state.emit_playback_failure(crate::playback_notify::PlaybackFailure::new(
        u64::try_from(session_id).unwrap_or(u64::MAX),
        item_title,
        episode,
        code,
        reason,
    ));
}

/// Like [`emit_playback_failure`], but with an explicit dedupe key. Used by
/// `/playMediaFile`, where the same basename in different directories must not
/// collapse into one Overview row.
pub(crate) fn emit_playback_failure_with_key(
    state: &SharedState,
    session_id: usize,
    item_title: impl Into<String>,
    episode: Option<i64>,
    code: &str,
    reason: impl Into<String>,
    dedupe_key: impl Into<String>,
) {
    let mut failure = crate::playback_notify::PlaybackFailure::new(
        u64::try_from(session_id).unwrap_or(u64::MAX),
        item_title,
        episode,
        code,
        reason,
    );
    failure.dedupe_key = dedupe_key.into();
    state.emit_playback_failure(failure);
}

/// Whether an early exit observed during background playlist fetching should be
/// surfaced as a `player_exited` failure. Once the player has rendered its
/// first frame (or moved to another playlist item), closing it is a normal user
/// exit rather than a launch failure.
fn should_report_early_exit(
    player_exited_early: bool,
    playback_ready: bool,
) -> bool {
    player_exited_early && !playback_ready
}

/// Map a spawn error message to a stable failure code.
fn launch_failure_code(reason: &str) -> &'static str {
    if reason.contains("endpoint is already in use") {
        "player_endpoint_in_use"
    } else if reason.contains("PID mismatch") {
        "player_endpoint_owner_mismatch"
    } else {
        "player_spawn_failed"
    }
}

// ── Core play chain ───────────────────────────────────────────────────────────

/// Episode list passed into [`run_player_chain`]: either already materialized
/// (Plex or non-mpv players) or still fetching concurrently in the background
/// (Emby + mpv family).
pub(crate) enum PendingPlaylist {
    Ready(Vec<PlaybackData>),
    InFlight(tokio::task::JoinHandle<(Option<Vec<PlaybackData>>, u128)>),
}

impl PendingPlaylist {
    fn abort(self) {
        if let Self::InFlight(handle) = self {
            handle.abort();
        }
    }

    async fn resolve(
        self,
        fallback: &PlaybackData,
        metrics: &mut PlayMetrics,
    ) -> Vec<PlaybackData> {
        let resolved = match self {
            Self::Ready(list) => Some(list),
            Self::InFlight(handle) => match handle.await {
                Ok((list, fetch_ms)) => {
                    metrics.episode_fetch_ms = Some(fetch_ms);
                    list
                }
                Err(e) => {
                    warn!("background episode_fetch task failed: {e}");
                    None
                }
            },
        };
        match resolved {
            Some(list) if !list.is_empty() => list,
            _ => vec![fallback.clone()],
        }
    }
}

/// Windowed view of an episode list around the currently playing episode.
struct PlaylistWindow<'a> {
    before: &'a [PlaybackData],
    after: &'a [PlaybackData],
    windowed: &'a [PlaybackData],
    cur_in_window: usize,
}

fn episode_matches_data(ep: &PlaybackData, data: &PlaybackData) -> bool {
    ep.item_id == data.item_id
        || (!data.media_source_id.is_empty()
            && ep.media_source_id == data.media_source_id)
        || (data.index.is_some() && ep.index == data.index)
        || (!data.file_path.is_empty()
            && paths_equal(&ep.file_path, &data.file_path))
}

fn find_current_episode_index(
    episode_list: &[PlaybackData],
    data: &PlaybackData,
) -> usize {
    episode_list
        .iter()
        .position(|e| episode_matches_data(e, data))
        .unwrap_or_else(|| {
            warn!(
                item_id = %data.item_id,
                media_source_id = %data.media_source_id,
                "current episode not found; defaulting cur_idx=0"
            );
            0
        })
}

/// Window the episode list around `cur_idx`: fill forward first, then backfill
/// with earlier episodes up to `playlist_limit`.
fn compute_playlist_window<'a>(
    episode_list: &'a [PlaybackData],
    cur_idx: usize,
    playlist_limit: usize,
) -> PlaylistWindow<'a> {
    if episode_list.is_empty() {
        return PlaylistWindow {
            before: &[],
            after: &[],
            windowed: &[],
            cur_in_window: 0,
        };
    }
    let safe_cur = cur_idx.min(episode_list.len().saturating_sub(1));
    let (window_start, cur_in_window) = if playlist_limit >= episode_list.len()
    {
        (0, safe_cur)
    } else {
        let limit = playlist_limit;
        let forward =
            (episode_list.len() - safe_cur - 1).min(limit.saturating_sub(1));
        let backward = safe_cur.min(limit.saturating_sub(1) - forward);
        (safe_cur - backward, backward)
    };
    let window_end = window_start
        .saturating_add(playlist_limit)
        .min(episode_list.len());
    let windowed = episode_list
        .get(window_start..window_end)
        .unwrap_or(episode_list);
    let before = windowed.get(..cur_in_window).unwrap_or(&[]);
    let after = windowed
        .get(cur_in_window.saturating_add(1)..)
        .unwrap_or(&[]);
    PlaylistWindow {
        before,
        after,
        windowed,
        cur_in_window,
    }
}

fn align_current_episode_entry(
    episode_list: &mut [PlaybackData],
    cur_idx: usize,
    data: &PlaybackData,
) {
    let Some(cur_ep) = episode_list.get_mut(cur_idx) else {
        return;
    };
    let mut merged = data.clone();
    merged.order = cur_ep.order;
    merged.is_start_file = true;
    // Only backfill missing metadata when `cur_ep` actually represents the same
    // episode; when `find_current_episode_index` fell back to index 0 for an
    // unmatched item (e.g. an unindexed special), copying slot 0's sync
    // metadata would contaminate Trakt/Bangumi sync.
    if episode_matches_data(cur_ep, data) {
        if merged.index.is_none() {
            merged.index = cur_ep.index;
        }
        if merged.season_number.is_none() {
            merged.season_number = cur_ep.season_number;
        }
        if merged.premiere_date.is_none() {
            merged.premiere_date = cur_ep.premiere_date.clone();
        }
        if merged.provider_ids.is_empty() {
            merged.provider_ids = cur_ep.provider_ids.clone();
        }
        if merged.total_sec <= 0 {
            merged.total_sec = cur_ep.total_sec;
        }
        if merged.chapters.is_empty() && !cur_ep.chapters.is_empty() {
            merged.chapters = cur_ep.chapters.clone();
        }
    }
    *cur_ep = merged;
}

fn is_same_initial_path(
    cur_path: &str,
    initial_media_path: &str,
    mount_disk_mode: bool,
) -> bool {
    cur_path == initial_media_path
        || (mount_disk_mode && paths_equal(cur_path, initial_media_path))
}

fn build_m3u8_content(episodes: &[PlaybackData]) -> String {
    let mut m3u8 = String::from("#EXTM3U\n");
    for ep in episodes {
        let title = ep.media_title.replace(['\n', '\r'], " ");
        m3u8.push_str(&format!("#EXTINF:-1,{title}\n{}\n", ep.media_path));
    }
    m3u8
}

/// Write `episodes` to `m3u8_path` and inject them into a running mpv instance
/// via `loadlist`. Returns `true` when injection succeeded (or was a no-op).
async fn inject_mpv_m3u8(
    client: &etlp_player::MpvClient,
    m3u8_path: &std::path::Path,
    episodes: &[PlaybackData],
    load_args: &[Value],
) -> bool {
    if episodes.is_empty() {
        return true;
    }
    let m3u8 = build_m3u8_content(episodes);
    if let Err(e) = std::fs::write(m3u8_path, &m3u8) {
        warn!(path = %m3u8_path.display(), "M3U8 write failed ({e})");
        return false;
    }
    let mut args = Vec::with_capacity(1 + load_args.len());
    args.push(json!(m3u8_path.display().to_string()));
    args.extend(load_args.iter().cloned());
    match client.command("loadlist", &args).await {
        Ok(_) => {
            debug!(
                path = %m3u8_path.display(),
                entries = episodes.len(),
                "M3U8 playlist injected via loadlist"
            );
            true
        }
        Err(e) => {
            warn!(path = %m3u8_path.display(), "loadlist failed ({e})");
            let _ = std::fs::remove_file(m3u8_path);
            false
        }
    }
}

/// Wait until mpv has started loading the initial playlist entry
/// (`playlist-playing-pos >= 0`, falling back to `playlist-pos` on older mpv)
/// before inserting preceding entries at index 0.
///
/// Without this wait, `loadlist <before.m3u8> insert-at 0` can land before mpv
/// consumes `--playlist-start=0`, shifting the clicked episode to index `N`
/// while mpv starts playing the newly inserted episode 1 at index `0`.
async fn wait_mpv_initial_entry_started(
    client: &etlp_player::MpvClient,
    timeout: std::time::Duration,
    poll_interval: std::time::Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut use_playlist_pos_fallback = false;
    loop {
        let prop = if use_playlist_pos_fallback {
            "playlist-pos"
        } else {
            "playlist-playing-pos"
        };
        match client.command("get_property", &[json!(prop)]).await {
            Ok(Some(v)) if v.as_i64().is_some_and(|pos| pos >= 0) => {
                return true;
            }
            Ok(_) => {}
            Err(etlp_player::ClientError::Mpv(_))
                if !use_playlist_pos_fallback =>
            {
                use_playlist_pos_fallback = true;
                continue;
            }
            Err(etlp_player::ClientError::Mpv(_)) => {}
            Err(_) => return false,
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(poll_interval).await;
    }
}

async fn clear_mpv_start_props(
    client: &etlp_player::MpvClient,
    clear_osd_msg: bool,
) {
    let _ = client
        .command("set_property", &[json!("options/start"), json!("none")])
        .await;
    let _ = client
        .command("set_property", &[json!("start"), json!("none")])
        .await;
    let _ = client
        .command("set_property", &[json!("options/sub-files"), json!([])])
        .await;
    let _ = client
        .command("set_property", &[json!("sub-files"), json!([])])
        .await;
    if clear_osd_msg {
        let _ = client
            .command(
                "set_property",
                &[json!("options/osd-playing-msg"), json!("")],
            )
            .await;
        let _ = client
            .command("set_property", &[json!("osd-playing-msg"), json!("")])
            .await;
    }
}

/// Spawn the player, manage the playlist, run progress loops, and write
/// stop-time back to the media server.
///
/// `active_players` must be incremented by the caller before invoking; this
/// function always decrements it before returning.
/// `session_id` is generated by the caller and used for metrics correlation
/// and per-session M3U8 file naming.
pub(crate) async fn run_player_chain(
    state: SharedState,
    mut data: PlaybackData,
    pending_playlist: PendingPlaylist,
    session_id: usize,
    mut metrics: PlayMetrics,
) {
    let chain_start = std::time::Instant::now();
    let mut temp_m3u8_paths: Vec<std::path::PathBuf> = Vec::new();

    let mut cfg = match read_launch_cfg(&state) {
        Some(c) => c,
        None => {
            warn!("run_player_chain: config lock poisoned");
            metrics.total_ms = Some(chain_start.elapsed().as_millis());
            metrics.report();
            state.active_players.fetch_sub(1, Ordering::Release);
            return;
        }
    };

    data.completion_percent = cfg.completion_percent;
    data.resume_rewind_sec = cfg.resume_rewind_sec;

    // A macOS `.app` is a directory; spawning it fails with "Permission denied"
    // (os error 13). Unwrap such a bundle to the executable inside it (e.g.
    // /Applications/IINA.app → …/Contents/MacOS/iina-cli) before launch.
    let resolved_exe = resolve_player_executable(&cfg.player_exe);
    if resolved_exe != cfg.player_exe {
        info!(
            from = %cfg.player_exe,
            to = %resolved_exe,
            "resolved app bundle to executable"
        );
        cfg.player_exe = resolved_exe;
    }

    let kind = detect_player_kind(&cfg.player_exe, &cfg.configured_player);

    // Non-mpv players keep their synchronous pre-spawn playlist resolution.
    // mpv-family players spawn immediately with the current episode so the
    // window appears without waiting for the remote season episode list.
    let (mut pre_resolved_episodes, mut deferred_playlist) =
        if kind.is_mpv_family() {
            (None, Some(pending_playlist))
        } else {
            let mut eps = pending_playlist.resolve(&data, &mut metrics).await;
            for ep in &mut eps {
                ep.completion_percent = cfg.completion_percent;
                ep.resume_rewind_sec = cfg.resume_rewind_sec;
            }
            (Some(eps), None)
        };

    let play_multiple_at_spawn = pre_resolved_episodes
        .as_ref()
        .is_some_and(|eps| eps.len() > 1);
    debug!(
        player_kind = ?kind,
        exe = %cfg.player_exe,
        mount_disk_mode = data.mount_disk_mode,
        mpv_async_playlist = kind.is_mpv_family(),
        "launching player",
    );

    // For mpv-family: write a 1-entry M3U8 locally (<1ms, zero network wait)
    // so the initial episode immediately carries an `#EXTINF` title in the
    // playlist panel instead of showing the raw stream URL while buffering.
    let (launch_media_path, launch_playlist_start) = if kind.is_mpv_family() {
        let init_path = std::env::temp_dir()
            .join(format!("etlp_playlist_{session_id}_init.m3u8"));
        let init_m3u8 = build_m3u8_content(std::slice::from_ref(&data));
        match std::fs::write(&init_path, &init_m3u8) {
            Ok(()) => {
                let path_str = init_path.display().to_string();
                temp_m3u8_paths.push(init_path);
                (path_str, Some(0))
            }
            Err(e) => {
                warn!(
                    "initial single-entry M3U8 write failed ({e}); \
                     falling back to direct media path"
                );
                (data.media_path.clone(), None)
            }
        }
    } else {
        (data.media_path.clone(), None)
    };

    // `media_path` is the resolved play URL (HTTP stream or translated local path).
    //
    // Windows + mpv: the taskbar only yields to a fullscreen window when it
    // enters fullscreen while already owning the foreground. Launching with
    // `--fullscreen=yes` makes mpv go fullscreen before we can activate it, so
    // the taskbar stays on top until some later window reconfigure (often the
    // first video frame) or never. Instead, fullscreen is requested over IPC
    // right after the window has been raised to the foreground.
    let defer_fullscreen = cfg!(target_os = "windows")
        && cfg.fullscreen
        && kind == PlayerKind::Mpv;
    let args = LaunchArgs {
        exe: cfg.player_exe.clone(),
        media_path: launch_media_path,
        media_title: data.media_title.clone(),
        start_sec: (data.start_sec > 0).then_some(data.start_sec as f64),
        sub: data.sub.clone(),
        // For mpv-family we launch directly into the current episode without
        // `--pause` and inject the season playlist via IPC `loadlist` after
        // spawn, so `--start` applies immediately on stream open.
        is_multiple_episodes: !kind.is_mpv_family() && play_multiple_at_spawn,
        mount_disk_mode: data.mount_disk_mode,
        intro: data.intro,
        fullscreen: cfg.fullscreen && !defer_fullscreen,
        disable_audio: cfg.disable_audio,
        http_proxy: cfg.http_proxy.clone(),
        static_ipc: cfg.static_ipc.clone(),
        event_handler: None,
        playlist_start: launch_playlist_start,
        mpv_log_file: kind.is_mpv_family().then(|| {
            crate::platform::log_dir_in(&state.working_dir).join("mpv.log")
        }),
    };

    let spawn_span = Span::new("player_spawn").with_session(session_id);
    let failure_title = data.media_title.clone();
    let failure_episode = data.index;
    let handle_result: Result<PlayerHandle, String> = match kind {
        PlayerKind::Mpv | PlayerKind::Iina => MpvHandle::spawn(args)
            .await
            .map(PlayerHandle::Mpv)
            .map_err(|e| format!("{e}")),

        PlayerKind::Vlc => VlcHandle::spawn(&args)
            .await
            .map(PlayerHandle::Vlc)
            .map_err(|e| format!("{e}")),

        PlayerKind::Mpc => MpcHandle::spawn(&args)
            .await
            .map(PlayerHandle::Mpc)
            .map_err(|e| format!("{e}")),

        PlayerKind::PotPlayer => PotHandle::spawn(&args)
            .map(PlayerHandle::Pot)
            .map_err(|e| format!("{e}")),

        PlayerKind::DandanPlay => DanDanHandle::spawn(&args, &cfg.dandan)
            .await
            .map(PlayerHandle::DanDan)
            .map_err(|e| format!("{e}")),
    };

    metrics.player_spawn_ms = Some(spawn_span.finish());
    let handle = match handle_result {
        Ok(h) => h,
        Err(e) => {
            warn!("player spawn failed ({kind:?}): {e}");
            emit_playback_failure(
                &state,
                session_id,
                failure_title,
                failure_episode,
                launch_failure_code(&e),
                e.clone(),
            );
            if let Some(pending) = deferred_playlist.take() {
                pending.abort();
            }
            for path in temp_m3u8_paths {
                let _ = std::fs::remove_file(path);
            }
            metrics.total_ms = Some(chain_start.elapsed().as_millis());
            metrics.report();
            state.active_players.fetch_sub(1, Ordering::Release);
            return;
        }
    };

    // Raise the freshly launched player window to the foreground. On Windows
    // a process spawned from a background service often lands behind the
    // caller or minimised; `activate_window_by_pid` is a no-op elsewhere.
    // Deferred fullscreen (see `defer_fullscreen`) is applied only after the
    // activation attempt so the window enters fullscreen as the foreground.
    let fullscreen_client = match &handle {
        PlayerHandle::Mpv(h) if defer_fullscreen => Some(h.client.clone()),
        _ => None,
    };
    let player_pid = handle.pid();
    if player_pid.is_some() || fullscreen_client.is_some() {
        tokio::spawn(async move {
            let activated = match player_pid {
                Some(pid) => crate::platform::activate_window_by_pid(pid).await,
                None => false,
            };
            if let Some(client) = fullscreen_client {
                match client
                    .command(
                        "set_property",
                        &[json!("fullscreen"), json!(true)],
                    )
                    .await
                {
                    Ok(_) => {
                        debug!(activated, "mpv: deferred fullscreen applied")
                    }
                    Err(e) => warn!("mpv: deferred fullscreen failed: {e}"),
                }
            }
        });
    }

    let mut mgr = PlayerManager::new(handle, data.clone());
    mgr.disable_progress_report = cfg.disable_progress_report;
    mgr.chapters_priority = cfg.chapters_priority;

    // Playback-latency metric (mpv family): measure how long after the stream
    // URL is handed to mpv (spawn + IPC connected) the media is actually loaded
    // and ready to render. `time-pos` is `null` until mpv has opened the file,
    // so its first non-null read marks playback-ready. Once the initial file is
    // open, clear `options/start` and `start` so subsequent playlist entries
    // begin from 0 without losing the initial CLI `--start` seek.
    let playback_ready = Arc::new(AtomicBool::new(false));
    if let PlayerHandle::Mpv(ref h) = mgr.handle {
        let client = h.client.clone();
        let ready_flag = Arc::clone(&playback_ready);
        let sid = session_id;
        let spawn_ms = metrics.player_spawn_ms;
        let chain_start_for_task = chain_start;
        let spawn_done = std::time::Instant::now();
        let resume_sec = data.start_sec;
        // CLI `--start` is skipped only for iina + mount_disk_mode (see mpv.rs).
        let needs_ipc_seek =
            resume_sec > 0 && h.is_iina && data.mount_disk_mode;
        let initial_media_path = data.media_path.clone();
        let mount_disk_mode = data.mount_disk_mode;
        // Only clear `osd-playing-msg` when the fallback launch path passed
        // `--osd-playing-msg` on the CLI; leave user `mpv.conf` intact otherwise.
        let clear_osd_msg = launch_playlist_start.is_none();
        tokio::spawn(async move {
            let deadline = spawn_done + std::time::Duration::from_secs(60);
            loop {
                if std::time::Instant::now() > deadline {
                    debug!(
                        session_id = sid,
                        "playback_started: timed out waiting for first frame"
                    );
                    clear_mpv_start_props(&client, clear_osd_msg).await;
                    break;
                }
                if let Ok(Some(cur_path)) =
                    client.command("get_property", &[json!("path")]).await
                    && let Some(p) = cur_path.as_str()
                    && !p.is_empty()
                    && !is_same_initial_path(
                        p,
                        &initial_media_path,
                        mount_disk_mode,
                    )
                {
                    debug!(
                        session_id = sid,
                        "playback_started: playlist switched before initial frame; clearing start props"
                    );
                    ready_flag.store(true, Ordering::Release);
                    clear_mpv_start_props(&client, clear_osd_msg).await;
                    break;
                }
                match client.command("get_property", &[json!("time-pos")]).await
                {
                    // First non-null position → media loaded and ready.
                    Ok(Some(ref v)) if !v.is_null() => {
                        ready_flag.store(true, Ordering::Release);
                        let url_to_ready_ms = spawn_done.elapsed().as_millis();
                        let click_to_play_ms =
                            chain_start_for_task.elapsed().as_millis();
                        info!(
                            session_id = sid,
                            url_to_ready_ms,
                            click_to_play_ms,
                            player_spawn_ms = ?spawn_ms,
                            "playback_started"
                        );
                        if needs_ipc_seek {
                            let still_initial = client
                                .command("get_property", &[json!("path")])
                                .await
                                .ok()
                                .flatten()
                                .and_then(|val| val.as_str().map(str::to_owned))
                                .is_none_or(|p| {
                                    p.is_empty()
                                        || is_same_initial_path(
                                            &p,
                                            &initial_media_path,
                                            mount_disk_mode,
                                        )
                                });
                            if still_initial {
                                let _ = client
                                    .command(
                                        "seek",
                                        &[json!(resume_sec), json!("absolute")],
                                    )
                                    .await;
                            }
                        }
                        clear_mpv_start_props(&client, clear_osd_msg).await;
                        break;
                    }
                    // Loaded but position not yet available — keep polling.
                    Ok(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            50,
                        ))
                        .await;
                    }
                    // IPC closed (player exited before playing).
                    Err(_) => break,
                }
            }
        });
    }

    // Resolve the deferred episode list now that mpv is already spawned and
    // loading the current episode. If mpv exits while the episode fetch is
    // still in flight, abort the fetch immediately so we can collect stop times
    // and write progress without waiting on a slow HTTP timeout.
    let mut player_exited_early = false;
    let mut episode_list: Vec<PlaybackData> = if let Some(eps) =
        pre_resolved_episodes.take()
    {
        eps
    } else if let Some(pending) = deferred_playlist.take() {
        let mut eps = match (&mgr.handle, pending) {
            (PlayerHandle::Mpv(h), PendingPlaylist::InFlight(mut handle)) => {
                let probe_client = h.client.clone();
                let exit_probe = async {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            200,
                        ))
                        .await;
                        if probe_client
                            .command("get_property", &[json!("pid")])
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                };
                tokio::select! {
                    res = &mut handle => {
                        match res {
                            Ok((Some(list), fetch_ms)) if !list.is_empty() => {
                                metrics.episode_fetch_ms = Some(fetch_ms);
                                list
                            }
                            Ok((_, fetch_ms)) => {
                                metrics.episode_fetch_ms = Some(fetch_ms);
                                vec![data.clone()]
                            }
                            Err(e) => {
                                warn!("background episode_fetch task failed: {e}");
                                vec![data.clone()]
                            }
                        }
                    }
                    () = exit_probe => {
                        handle.abort();
                        player_exited_early = true;
                        debug!(
                            session_id,
                            "mpv exited while episode_fetch was in flight; aborting fetch"
                        );
                        vec![data.clone()]
                    }
                }
            }
            (_, pending) => pending.resolve(&data, &mut metrics).await,
        };
        for ep in &mut eps {
            ep.completion_percent = cfg.completion_percent;
            ep.resume_rewind_sec = cfg.resume_rewind_sec;
        }
        eps
    } else {
        vec![data.clone()]
    };
    if should_report_early_exit(
        player_exited_early,
        playback_ready.load(Ordering::Acquire),
    ) {
        // mpv exited before the first frame: the request was already answered
        // 200, so surface it through the host failure channel.
        emit_playback_failure(
            &state,
            session_id,
            data.media_title.clone(),
            data.index,
            "player_exited",
            "the player exited before playback started",
        );
    }
    let play_multiple = !player_exited_early && episode_list.len() > 1;

    // For mpv / iina: inject surrounding episodes via temporary M3U8 + IPC
    // `loadlist` (`append` for later episodes, `insert-at 0` for earlier
    // episodes when supported) so `#EXTINF` titles and full-season order are
    // preserved without blocking launch.
    let ordered_episodes: Vec<PlaybackData> = if play_multiple
        && kind.is_mpv_family()
        && let PlayerHandle::Mpv(ref h) = mgr.handle
    {
        if let Ok(Some(ver)) = h
            .client
            .command("get_property", &[json!("mpv-version")])
            .await
        {
            debug!("mpv version: {ver}");
        }

        let cur_idx = find_current_episode_index(&episode_list, &data);
        // Align the current slot with the actually launched `data` entry so
        // `mgr.playlist`, `ordered_episodes`, and `ActiveSession` match the
        // initial 1-entry M3U8 (`#EXTINF` title and `media_path`) even when the
        // season-list endpoint produced a different title or static URL (e.g.
        // remote `.strm` with `TranscodingUrl`).
        align_current_episode_entry(&mut episode_list, cur_idx, &data);
        if data.chapters.is_empty()
            && let Some(cur_ep) = episode_list.get(cur_idx)
            && !cur_ep.chapters.is_empty()
        {
            data.chapters = cur_ep.chapters.clone();
            mgr.data.chapters = cur_ep.chapters.clone();
        }
        let win =
            compute_playlist_window(&episode_list, cur_idx, cfg.playlist_limit);
        let new_fmt = h.detect_new_loadfile_format().await;

        let m3u8_span = Span::new("m3u8_write").with_session(session_id);
        let after_path = std::env::temp_dir()
            .join(format!("etlp_playlist_{session_id}_after.m3u8"));
        if !win.after.is_empty() {
            let injected_after = inject_mpv_m3u8(
                &h.client,
                &after_path,
                win.after,
                &[json!("append")],
            )
            .await;
            if injected_after {
                temp_m3u8_paths.push(after_path);
            } else {
                for ep in win.after {
                    let opts = LoadOptions {
                        media_title: Some(ep.media_title.clone()),
                        ..LoadOptions::default()
                    };
                    if let Err(e) = h
                        .loadfile(
                            &ep.media_path,
                            LoadMode::Append,
                            &opts,
                            new_fmt,
                        )
                        .await
                    {
                        warn!("playlist append {:?}: {e}", ep.media_title);
                    }
                }
            }
        }

        let before_inserted = if win.before.is_empty() {
            true
        } else if new_fmt {
            if wait_mpv_initial_entry_started(
                &h.client,
                std::time::Duration::from_secs(5),
                std::time::Duration::from_millis(20),
            )
            .await
            {
                let before_path = std::env::temp_dir()
                    .join(format!("etlp_playlist_{session_id}_before.m3u8"));
                let ok = inject_mpv_m3u8(
                    &h.client,
                    &before_path,
                    win.before,
                    &[json!("insert-at"), json!(0)],
                )
                .await;
                if ok {
                    temp_m3u8_paths.push(before_path);
                }
                ok
            } else {
                warn!(
                    session_id,
                    before_count = win.before.len(),
                    "mpv initial entry not started before timeout/disconnect; \
                     skipping preceding playlist insert-at 0"
                );
                false
            }
        } else {
            debug!(
                before_count = win.before.len(),
                "playlist insert-at skipped (legacy mpv without index arg)"
            );
            false
        };
        metrics.m3u8_write_ms = Some(m3u8_span.finish());

        let expected_count = if before_inserted {
            win.windowed.len()
        } else {
            win.windowed.len().saturating_sub(win.cur_in_window)
        };
        if let Ok(Some(cnt)) = h
            .client
            .command("get_property", &[json!("playlist-count")])
            .await
        {
            debug!("playlist-count: {cnt} (expected {expected_count})");
        }

        if before_inserted {
            win.windowed.to_vec()
        } else {
            win.windowed
                .get(win.cur_in_window..)
                .map(<[PlaybackData]>::to_vec)
                .unwrap_or_else(|| vec![data.clone()])
        }
    } else {
        episode_list.clone()
    };

    // For VLC: the launch URL plays the current episode; enqueue every later
    // episode through the HTTP control interface so playback continues across
    // the season. VLC advances the playlist on its own and `--play-and-exit`
    // quits after the final item. Resume (`:start-time`) stays on the current
    // episode; later episodes start from the beginning.
    if play_multiple && let PlayerHandle::Vlc(ref h) = mgr.handle {
        let cur_idx = episode_list
            .iter()
            .position(|e| {
                e.item_id == data.item_id
                    || (!data.media_source_id.is_empty()
                        && e.media_source_id == data.media_source_id)
                    || (data.index.is_some() && e.index == data.index)
                    || (!data.file_path.is_empty()
                        && paths_equal(&e.file_path, &data.file_path))
            })
            .unwrap_or_else(|| {
                warn!(
                    item_id = %data.item_id,
                    "vlc: current episode not found; enqueueing from start"
                );
                0
            });
        let after: Vec<&PlaybackData> = episode_list
            .iter()
            .skip(cur_idx + 1)
            .take(cfg.playlist_limit)
            .collect();
        debug!(after_count = after.len(), "vlc: enqueueing later episodes");
        for ep in &after {
            if let Err(e) = h.playlist_add(&ep.media_path).await {
                warn!("vlc enqueue {:?}: {e}", ep.media_title);
            }
        }
    }

    // Register all episodes for progress tracking.
    mgr.set_ordered_playlist(ordered_episodes.clone());
    if !player_exited_early && let PlayerHandle::Mpv(ref h) = mgr.handle {
        let active_session = etlp_core::ActiveSession {
            session_id,
            ipc_path: h.ipc_path.clone(),
            player_kind: kind,
            data: data.clone(),
            episode_list: episode_list.clone(),
            ordered_episodes: ordered_episodes.clone(),
            disable_progress_report: mgr.disable_progress_report,
            created_at: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            ),
        };
        state.save_active_session(active_session);
    }
    for ep in &episode_list {
        mgr.register_playlist(ep.media_title.clone(), ep.clone());
    }

    let http = state.http_client();
    if !player_exited_early {
        // Cancel channel: the feedback loop sends each outgoing episode's
        // download task-id so the receiver can cancel in-progress downloads.
        let (cancel_tx, mut cancel_rx) =
            tokio::sync::mpsc::unbounded_channel::<String>();
        let state_dl = state.clone();
        tokio::spawn(async move {
            while let Some(id) = cancel_rx.recv().await {
                state_dl.dl_manager.lock().await.cancel_only(&id).await;
            }
        });
        mgr.start_loops(http.clone(), Some(cancel_tx));
    }
    mgr.collect_stop_times().await;
    mgr.write_progress(&http).await;

    let entries = mgr.completed_entries();
    sync_all(&state, &entries).await;
    state.remove_active_session(session_id);
    for path in temp_m3u8_paths {
        let _ = std::fs::remove_file(path);
    }

    metrics.total_ms = Some(chain_start.elapsed().as_millis());
    metrics.report();
    state.active_players.fetch_sub(1, Ordering::Release);
}

/// Attempt to reconnect to orphaned player sessions that were still running when
/// the previous etlp server process exited (e.g. during an application update).
pub async fn recover_active_sessions(state: SharedState) {
    let sessions: Vec<(usize, etlp_core::ActiveSession)> = {
        let Ok(map) = state.active_sessions.lock() else {
            return;
        };
        map.iter().map(|(&k, v)| (k, v.clone())).collect()
    };

    if sessions.is_empty() {
        return;
    }

    let max_id = sessions.iter().map(|(id, _)| *id).max().unwrap_or(0);
    SESSION_COUNTER.fetch_max(max_id + 1, Ordering::Relaxed);

    for (session_id, session) in sessions {
        if !session.player_kind.is_mpv_family() {
            state.remove_active_session(session_id);
            continue;
        }

        // Check if the pipe exists and connects.
        let mut connected_client = None;
        for _ in 0..3 {
            match etlp_player::MpvClient::connect(&session.ipc_path, None).await
            {
                Ok(c) => {
                    connected_client = Some(c);
                    break;
                }
                Err(_) => {
                    tokio::time::sleep(std::time::Duration::from_millis(100))
                        .await;
                }
            }
        }

        let Some(client) = connected_client else {
            debug!(
                session_id,
                path = %session.ipc_path.display(),
                "orphaned mpv session is not reachable, pruning"
            );
            state.remove_active_session(session_id);
            continue;
        };

        // Ping mpv via IPC to confirm responsiveness
        let pid_val = client
            .command("get_property", &[serde_json::json!("pid")])
            .await;
        if pid_val.is_err() {
            debug!(
                session_id,
                path = %session.ipc_path.display(),
                "orphaned mpv session did not respond to ping, pruning"
            );
            state.remove_active_session(session_id);
            continue;
        }

        info!(
            session_id,
            title = %session.data.media_title,
            ipc_path = %session.ipc_path.display(),
            "reconnected to orphaned mpv session from previous run"
        );

        state.active_players.fetch_add(1, Ordering::Release);

        let is_iina = session.player_kind == etlp_core::PlayerKind::Iina;
        let is_mpvnet = false;
        let handle = MpvHandle::from_client(
            client,
            is_iina,
            is_mpvnet,
            session.ipc_path.clone(),
        );
        let mut mgr =
            PlayerManager::new(PlayerHandle::Mpv(handle), session.data.clone());
        mgr.disable_progress_report = session.disable_progress_report;
        if let Some(cfg) = read_launch_cfg(&state) {
            mgr.chapters_priority = cfg.chapters_priority;
        }
        mgr.set_ordered_playlist(session.ordered_episodes.clone());
        for ep in &session.episode_list {
            mgr.register_playlist(ep.media_title.clone(), ep.clone());
        }

        let state_clone = state.clone();
        tokio::spawn(async move {
            let (cancel_tx, mut cancel_rx) =
                tokio::sync::mpsc::unbounded_channel::<String>();
            let state_dl = state_clone.clone();
            tokio::spawn(async move {
                while let Some(id) = cancel_rx.recv().await {
                    state_dl.dl_manager.lock().await.cancel_only(&id).await;
                }
            });

            let http = state_clone.http_client();
            mgr.start_loops(http.clone(), Some(cancel_tx));
            mgr.collect_stop_times().await;
            mgr.write_progress(&http).await;

            let entries = mgr.completed_entries();
            sync_all(&state_clone, &entries).await;

            state_clone.active_players.fetch_sub(1, Ordering::Release);
            state_clone.remove_active_session(session_id);
        });
    }
}

// ── Emby / Jellyfin play ──────────────────────────────────────────────────────

async fn start_emby_play(state: SharedState, received: ReceivedData) {
    let session_id = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    debug!(
        session_id,
        mount_disk_enable = %received.mount_disk_enable,
        playlist_info_len = received.extra_data.playlist_info.len(),
        episodes_info_len = received.extra_data.episodes_info.len(),
        "emby play chain starting",
    );
    let mut metrics = PlayMetrics::new(session_id);

    let (parse_cfg, redirect_cache, capture_session) = {
        let cfg = match state.config.read() {
            Ok(c) => c,
            Err(e) => {
                warn!("config read lock poisoned: {e}");
                return;
            }
        };
        (
            EmbyParseConfig::from_config(&cfg),
            state.redirect_cache.clone(),
            cfg.gui.timeline_node_action.is_direct_play(),
        )
    };

    let parse_span = Span::new("emby_parse").with_session(session_id);
    let http_client = state.http_client();
    let mut data = match parse_received_data_emby(
        &received,
        &parse_cfg,
        &http_client,
        &redirect_cache,
    )
    .await
    {
        Ok(d) => d,
        Err(e) => {
            warn!("parse_received_data_emby: {e}");
            let _ = parse_span.finish();
            emit_playback_failure(
                &state,
                session_id,
                received
                    .extra_data
                    .main_ep_info
                    .name
                    .clone()
                    .unwrap_or_default(),
                received.extra_data.main_ep_info.index_number,
                "playback_parse_failed",
                format!("{e}"),
            );
            return;
        }
    };
    metrics.parse_ms = Some(parse_span.finish());

    if data.device_id.is_empty() {
        data.device_id = state.device_id.clone();
    }

    if capture_session
        && let Some(sess) =
            crate::session_store::StoredMediaSession::from_browser_playback(
                &data,
                &received.api_client.server_address,
                &received.playback_url,
                &received.request.headers,
            )
    {
        let store = state.session_store.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = store.upsert(sess) {
                warn!("session_store: failed to persist session: {e}");
            }
        });
    }

    state.active_players.fetch_add(1, Ordering::AcqRel);
    info!(
        session_id,
        "starting play: server={} item_id={} file={:?}",
        data.server.as_str(),
        data.item_id,
        data.file_path,
    );

    let is_mpv_family = read_launch_cfg(&state)
        .map(|cfg| {
            let exe = resolve_player_executable(&cfg.player_exe);
            detect_player_kind(&exe, &cfg.configured_player).is_mpv_family()
        })
        .unwrap_or(true);

    let pending_playlist = if is_mpv_family {
        let state_bg = state.clone();
        let data_bg = data.clone();
        let handle = tokio::spawn(async move {
            let fetch_span =
                Span::new("episode_fetch").with_session(session_id);
            let list =
                build_emby_playlist(&state_bg, &received, &data_bg, &parse_cfg)
                    .await;
            (list, fetch_span.finish())
        });
        PendingPlaylist::InFlight(handle)
    } else {
        let fetch_span = Span::new("episode_fetch").with_session(session_id);
        let episode_list =
            build_emby_playlist(&state, &received, &data, &parse_cfg)
                .await
                .unwrap_or_else(|| vec![data.clone()]);
        metrics.episode_fetch_ms = Some(fetch_span.finish());
        PendingPlaylist::Ready(episode_list)
    };

    run_player_chain(state, data, pending_playlist, session_id, metrics).await;
}

/// Fetch the season episode list from Emby and assemble the playlist.
///
/// Returns `None` when multi-episode is not applicable or the fetch fails,
/// allowing the caller to fall back to single-episode playback.
async fn build_emby_playlist(
    state: &SharedState,
    received: &ReceivedData,
    data: &PlaybackData,
    parse_cfg: &EmbyParseConfig,
) -> Option<Vec<PlaybackData>> {
    debug!(
        is_multiple_episodes = data.is_multiple_episodes,
        "build_emby_playlist: entry",
    );
    // Always attempt to build the playlist for series episodes regardless of
    // is_multiple_episodes — the userscript may set it false for the last
    // episode, but we still want the full season visible in the playlist panel.
    let main = &received.extra_data.main_ep_info;
    debug!(
        series_id = ?main.series_id,
        season_id = ?main.season_id,
        index_number = ?main.index_number,
        "build_emby_playlist: series ids",
    );
    let show_id = match main.series_id.as_deref().filter(|s| !s.is_empty()) {
        Some(id) => id,
        None => {
            debug!("build_emby_playlist: skip (series_id missing or empty)");
            return None;
        }
    };
    let season_id = main.season_id.as_deref();
    let emby = EmbyClient::from_playback_data(state.http_client(), data);
    let ctx = ListContext {
        base: data,
        episodes_info: &received.extra_data.episodes_info,
        season_id: season_id.unwrap_or(""),
        playlist: !received.extra_data.playlist_info.is_empty(),
        config: parse_cfg,
    };
    // Probe the AlternateMediaSources interface unless this server (`netloc`)
    // is already cached as legacy-only. A server that supports it returns the
    // collapsed shape (one item per episode, every version in MediaSources).
    // A server that ignores the field returns the legacy one-item-per-version
    // shape, so we cache `false` and fall back to the plain interface.
    // Transient network errors are not cached so a temporary outage never
    // permanently disables the collapsed endpoint.
    let cached_alt = state.alt_media_sources_supported(&data.netloc);
    let episodes = if cached_alt == Some(false) {
        debug!(
            netloc = %data.netloc,
            "build_emby_playlist: skipping AlternateMediaSources probe (cached legacy)"
        );
        let fetched = match emby.episodes(show_id, season_id, false).await {
            Ok(list) => list,
            Err(e) => {
                warn!("fetch episodes for {show_id}: {e}");
                return None;
            }
        };
        debug!(
            fetched_count = fetched.items.len(),
            "build_emby_playlist: using plain (cached legacy) shape",
        );
        assemble_episodes(&ctx, &fetched.items)
    } else {
        match emby.episodes(show_id, season_id, true).await {
            Ok(list)
                if !list.items.is_empty()
                    && !looks_like_legacy_shape(&list.items) =>
            {
                state.set_alt_media_sources_supported(&data.netloc, true);
                debug!(
                    fetched_count = list.items.len(),
                    "build_emby_playlist: using AlternateMediaSources shape",
                );
                assemble_episodes_alt(&ctx, &list.items)
            }
            probe => {
                match &probe {
                    Ok(list) if looks_like_legacy_shape(&list.items) => {
                        state.set_alt_media_sources_supported(
                            &data.netloc,
                            false,
                        );
                        debug!(
                            netloc = %data.netloc,
                            "AlternateMediaSources returned legacy shape; caching false"
                        );
                    }
                    Err(e) => {
                        debug!(
                            "AlternateMediaSources probe failed ({e}); using plain"
                        );
                    }
                    _ => {}
                }
                let fetched =
                    match emby.episodes(show_id, season_id, false).await {
                        Ok(list) => list,
                        Err(e) => {
                            warn!("fetch episodes for {show_id}: {e}");
                            return None;
                        }
                    };
                debug!(
                    fetched_count = fetched.items.len(),
                    "build_emby_playlist: using plain (legacy) shape",
                );
                assemble_episodes(&ctx, &fetched.items)
            }
        }
    };
    debug!(
        assembled_count = episodes.len(),
        "build_emby_playlist: assembled playlist",
    );
    if episodes.is_empty() {
        None
    } else {
        Some(episodes)
    }
}

// ── Plex play ─────────────────────────────────────────────────────────────────

async fn start_plex_play(state: SharedState, received: PlexReceivedData) {
    let session_id = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut metrics = PlayMetrics::new(session_id);

    let plex_cfg = {
        let cfg = match state.config.read() {
            Ok(c) => c,
            Err(e) => {
                warn!("config read lock poisoned: {e}");
                return;
            }
        };
        PlexParseConfig {
            force_disk_prefixes: cfg.dev.force_disk_mode_path.clone(),
            subtitle_priority: cfg.dev.subtitle_priority.clone(),
            path_pairs: cfg.path_translation_pairs(),
        }
    };

    let parse_span = Span::new("plex_parse").with_session(session_id);
    let items = match parse_received_data_plex(&received, &plex_cfg) {
        Ok(v) => v,
        Err(e) => {
            warn!("parse_received_data_plex: {e}");
            let _ = parse_span.finish();
            emit_playback_failure(
                &state,
                session_id,
                String::new(),
                None,
                "playback_parse_failed",
                format!("{e}"),
            );
            return;
        }
    };
    metrics.parse_ms = Some(parse_span.finish());

    let mut items_iter = items.into_iter();
    let Some(data) = items_iter.next() else {
        warn!("plex payload contained no items");
        emit_playback_failure(
            &state,
            session_id,
            String::new(),
            None,
            "playback_parse_failed",
            "plex payload contained no playable items",
        );
        return;
    };
    let episode_list: Vec<PlaybackData> =
        std::iter::once(data.clone()).chain(items_iter).collect();

    state.active_players.fetch_add(1, Ordering::AcqRel);
    info!(
        session_id,
        "starting plex play: item_id={} file={:?}",
        data.item_id,
        data.file_path,
    );

    run_player_chain(
        state,
        data,
        PendingPlaylist::Ready(episode_list),
        session_id,
        metrics,
    )
    .await;
}

// ── Trakt / Bangumi sync helpers ──────────────────────────────────────────────

/// One episode of the current season that the media server reports as watched.
struct PlayedEpisode {
    /// Episode number within the season (`IndexNumber`).
    index: i64,
    /// Air date, used as the primary key for Bangumi episode matching.
    premiere_date: Option<String>,
    /// Provider IDs (TVDB, TMDB, IMDb) for the episode itself.
    provider_ids: std::collections::BTreeMap<String, String>,
}

/// Compute the 0-based same-day ordinal for each episode in a season.
///
/// Counts how many distinct episodes in the same season have a strictly smaller
/// episode index and share the same `YYYY-MM-DD` premiere-date prefix,
/// regardless of watched status.
fn compute_season_same_day_ranks(
    season_dates: &[(i64, Option<&str>)],
) -> std::collections::HashMap<i64, usize> {
    let mut by_index: std::collections::BTreeMap<i64, &str> =
        std::collections::BTreeMap::new();
    for &(idx, date) in season_dates {
        if idx <= 0 {
            continue;
        }
        if let Some(day) = date.and_then(|d| d.get(..10)) {
            by_index.entry(idx).or_insert(day);
        }
    }
    let mut day_counts: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::new();
    let mut ranks: std::collections::HashMap<i64, usize> =
        std::collections::HashMap::with_capacity(by_index.len());
    for (idx, day) in by_index {
        let count = day_counts.entry(day).or_insert(0);
        ranks.insert(idx, *count);
        *count += 1;
    }
    ranks
}

/// Episodes of `data`'s season the user already watched, up to and including the
/// current episode, for "backfill" marking.
///
/// The first time a user syncs a season, every earlier episode they had already
/// finished in the Emby/Jellyfin client should also be marked watched on the
/// third-party service — not just the episode that triggered this sync. This
/// queries the season's episodes with per-user `Played` status and returns the
/// current episode plus every earlier one Emby marks played.
///
/// Returns an empty vec for non-Emby servers, when the series/episode cannot be
/// addressed, or when the request fails; callers then fall back to syncing only
/// the just-watched entry.
async fn emby_played_backfill(
    state: &SharedState,
    data: &PlaybackData,
) -> (Vec<PlayedEpisode>, std::collections::HashMap<i64, usize>) {
    if !data.server.is_emby_like()
        || data.series_id.is_empty()
        || data.index.is_none()
    {
        return (Vec::new(), std::collections::HashMap::new());
    }
    let cur_index = data.index.unwrap_or_default();
    let emby = EmbyClient::from_playback_data(state.http_client(), data);
    let list = match emby.episodes_with_status(&data.series_id, None).await {
        Ok(l) => l,
        Err(e) => {
            debug!("backfill: fetch episodes failed: {e}");
            return (Vec::new(), std::collections::HashMap::new());
        }
    };

    let season_dates: Vec<(i64, Option<&str>)> = list
        .items
        .iter()
        .filter_map(|item| {
            let idx = item.index_number?;
            if let (Some(season), Some(parent)) =
                (data.season_number, item.parent_index_number)
                && season != parent
            {
                return None;
            }
            Some((idx, item.premiere_date.as_deref()))
        })
        .collect();
    let same_day_ranks = compute_season_same_day_ranks(&season_dates);

    let mut out: Vec<PlayedEpisode> = Vec::new();
    let mut seen: std::collections::HashSet<i64> =
        std::collections::HashSet::new();
    for item in list.items {
        let Some(idx) = item.index_number else {
            continue;
        };
        if idx > cur_index || !seen.insert(idx) {
            continue;
        }
        // Restrict to the same season when both numbers are known.
        if let (Some(season), Some(parent)) =
            (data.season_number, item.parent_index_number)
            && season != parent
        {
            seen.remove(&idx);
            continue;
        }
        // The current episode was just watched; earlier ones must be flagged
        // played by the server.
        let played = item.user_data.as_ref().map(|u| u.played).unwrap_or(false);
        if idx != cur_index && !played {
            continue;
        }
        out.push(PlayedEpisode {
            index: idx,
            premiere_date: item.premiere_date.clone(),
            provider_ids: item.provider_ids.clone(),
        });

        // Expand multi-episode files (e.g. S01E02-E05 → [2, 3, 4, 5]).
        // The premiere_date is only known for the start episode; the extras
        // carry None and will be matched by sort number in Bangumi.
        if let Some(end) = item.index_number_end.filter(|&e| e > idx) {
            for extra in (idx + 1)..=end {
                if extra > cur_index {
                    break;
                }
                if seen.insert(extra) {
                    out.push(PlayedEpisode {
                        index: extra,
                        premiere_date: None,
                        provider_ids: item.provider_ids.clone(),
                    });
                }
            }
        }
    }
    debug!(
        series_id = %data.series_id,
        cur_index,
        backfill = out.len(),
        "backfill: resolved played episodes"
    );
    // Human-readable watched-history line for the configured media server, so
    // the Trakt/Bangumi backfill can be traced against what the server reports.
    debug!(
        "{}: show \"{}\", {} watched on server: {}",
        data.server.as_str(),
        data.media_title,
        season_label(data.season_number),
        format_season_episodes(
            data.season_number,
            out.iter().map(|p| p.index).collect(),
        ),
    );
    (out, same_day_ranks)
}

/// Extract Trakt provider ids from a media-server `ProviderIds` map.
fn trakt_ids_from_provider_map(
    provider_ids: &std::collections::BTreeMap<String, String>,
) -> etlp_sync::TraktIds {
    let get_id = |name: &str| -> Option<&String> {
        provider_ids
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
            .filter(|v| !v.is_empty())
    };
    etlp_sync::TraktIds {
        imdb: get_id("Imdb").cloned(),
        tmdb: get_id("Tmdb").and_then(|v| v.parse().ok()),
        tvdb: get_id("Tvdb").and_then(|v| v.parse().ok()),
        ..etlp_sync::TraktIds::default()
    }
}

/// Whether any external id is present.
fn has_any_trakt_id(ids: &etlp_sync::TraktIds) -> bool {
    ids.imdb.is_some() || ids.tmdb.is_some() || ids.tvdb.is_some()
}

/// Render a season number as the `S{n}` prefix used in backfill logs, falling
/// back to `S?` when the season is unknown.
fn season_label(season: Option<i64>) -> String {
    match season {
        Some(s) => format!("S{s}"),
        None => "S?".to_owned(),
    }
}

/// Render a season's episode numbers as `S{season}E[1, 2, 3]` for the watch-
/// history diagnostic logs. The list is sorted and de-duplicated; an unknown
/// season collapses the prefix to `E[…]`.
fn format_season_episodes(season: Option<i64>, mut eps: Vec<i64>) -> String {
    eps.sort_unstable();
    eps.dedup();
    let list = eps
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    match season {
        Some(s) => format!("S{s}E[{list}]"),
        None => format!("E[{list}]"),
    }
}

/// Build a [`TraktHistoryItem`] from an episode/movie's external ids, or `None`
/// when no usable id is present.
fn trakt_item_from_ids(
    kind: etlp_sync::TraktItemKind,
    provider_ids: &std::collections::BTreeMap<String, String>,
) -> Option<etlp_sync::TraktHistoryItem> {
    let ids = trakt_ids_from_provider_map(provider_ids);
    if !has_any_trakt_id(&ids) {
        return None;
    }
    Some(etlp_sync::TraktHistoryItem {
        kind,
        ids,
        episode: None,
        watched_at: None,
    })
}

type ShowIdsKey = (String, String, String);

/// Per-settlement cache for series-ID lookups: successful results (including
/// "series exists but has no usable IDs") and classified lookup errors are
/// both memoized so one failing show costs at most one media-server request
/// per settlement. Only successful results are shared process-wide.
#[derive(Default)]
struct ShowIdsCache {
    values: std::collections::HashMap<ShowIdsKey, Option<etlp_sync::TraktIds>>,
    errors: std::collections::HashMap<ShowIdsKey, &'static str>,
    /// Keys whose Trakt target lookup (`/search/{provider}/{id}`) already
    /// returned `None` during this settlement, preventing repeated lookups
    /// across backfill and URL resolution within the same batch.
    resolve_failed: std::collections::HashSet<ShowIdsKey>,
}

impl ShowIdsCache {
    fn new() -> Self {
        Self::default()
    }

    fn get(&self, key: &ShowIdsKey) -> Option<&Option<etlp_sync::TraktIds>> {
        self.values.get(key)
    }

    fn insert(&mut self, key: ShowIdsKey, value: Option<etlp_sync::TraktIds>) {
        self.values.insert(key, value);
    }

    fn get_error(&self, key: &ShowIdsKey) -> Option<&'static str> {
        self.errors.get(key).copied()
    }

    fn insert_error(&mut self, key: ShowIdsKey, reason: &'static str) {
        self.errors.insert(key, reason);
    }

    fn is_resolve_failed(&self, key: &ShowIdsKey) -> bool {
        self.resolve_failed.contains(key)
    }

    fn mark_resolve_failed(&mut self, key: ShowIdsKey) {
        self.resolve_failed.insert(key);
    }
}

/// How long a successful series-ID lookup is reused across settlement batches.
const TRAKT_SHOW_IDS_TTL: Duration = Duration::from_secs(30 * 60);
/// Upper bound on the shared series-ID cache to keep memory bounded.
const TRAKT_SHOW_IDS_CACHE_CAP: usize = 1024;

fn shared_show_ids_get(
    state: &SharedState,
    key: &(String, String, String),
) -> Option<etlp_sync::TraktIds> {
    let map = state.trakt_show_ids.read().ok()?;
    let (ids, at) = map.get(key)?;
    (at.elapsed() < TRAKT_SHOW_IDS_TTL).then(|| ids.clone())
}

fn shared_show_ids_insert(
    state: &SharedState,
    key: &(String, String, String),
    ids: etlp_sync::TraktIds,
) {
    let Ok(mut map) = state.trakt_show_ids.write() else {
        return;
    };
    let now = Instant::now();
    map.retain(|_, (_, at)| {
        now.saturating_duration_since(*at) < TRAKT_SHOW_IDS_TTL
    });
    if map.len() >= TRAKT_SHOW_IDS_CACHE_CAP
        && !map.contains_key(key)
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, (_, at))| *at)
            .map(|(k, _)| k.clone())
    {
        map.remove(&oldest);
    }
    map.insert(key.clone(), (ids, now));
}

/// Build a show-ids + season/number locator for an Emby-like episode, using a
/// per-sync cache keyed by `(scheme, netloc, series_id)` to prevent cross-server
/// ID collisions and avoid redundant series lookups.
async fn build_episode_show_fallback(
    state: &SharedState,
    data: &PlaybackData,
    cache: &mut ShowIdsCache,
) -> Result<Option<etlp_sync::TraktHistoryItem>, &'static str> {
    if !data.server.is_emby_like() || data.series_id.is_empty() {
        return Ok(None);
    }
    let (Some(season), Some(number)) = (data.season_number, data.index) else {
        return Ok(None);
    };
    let (Ok(season), Ok(number)) =
        (u32::try_from(season), u32::try_from(number))
    else {
        return Ok(None);
    };
    let Some(show_ids) =
        fetch_series_trakt_ids_cached(state, data, cache).await?
    else {
        return Ok(None);
    };
    Ok(Some(etlp_sync::TraktHistoryItem {
        kind: etlp_sync::TraktItemKind::Episode,
        ids: show_ids,
        episode: Some(etlp_sync::TraktEpisode { season, number }),
        watched_at: None,
    }))
}

/// Build the best-matching Trakt item for the just-watched entry.
///
/// Prefers the item's own provider ids (movies or episodes with TVDB/TMDB/IMDb
/// ids) — this globally addresses the episode entity on Trakt and bypasses any
/// season/episode numbering mismatches between media servers (e.g. anime split
/// into seasons on Emby but listed as a single continuous season on Trakt).
///
/// Falls back to the series' ids + season/episode number for episodes where
/// per-episode ids are missing from the media server.
/// Returns `None` when no usable id can be found.
async fn build_trakt_item(
    state: &SharedState,
    kind: etlp_sync::TraktItemKind,
    data: &PlaybackData,
    cache: &mut ShowIdsCache,
) -> Result<Option<etlp_sync::TraktHistoryItem>, &'static str> {
    if let Some(item) = trakt_item_from_ids(kind, &data.provider_ids) {
        debug!(
            item = %data.media_title,
            "trakt: matched by the item's own provider ids"
        );
        return Ok(Some(item));
    }

    if kind == etlp_sync::TraktItemKind::Episode {
        match build_episode_show_fallback(state, data, cache).await {
            Ok(Some(fallback)) => {
                if let Some(ep) = fallback.episode {
                    debug!(
                        item = %data.media_title,
                        season = ep.season,
                        number = ep.number,
                        "trakt: matched episode by show ids + season/number fallback"
                    );
                }
                return Ok(Some(fallback));
            }
            Ok(None) => {}
            Err(reason) => return Err(reason),
        }
    }

    warn!(
        item = %data.media_title,
        item_type = %data.item_type,
        "trakt: no usable tmdb/imdb/tvdb id, cannot sync this item"
    );
    Ok(None)
}

/// Fetch the series' Trakt ids with a per-sync `(scheme, netloc, series_id)`
/// cache backed by a process-wide TTL cache, so repeated settlements for the
/// same show do not re-query the media server.
async fn fetch_series_trakt_ids_cached(
    state: &SharedState,
    data: &PlaybackData,
    cache: &mut ShowIdsCache,
) -> Result<Option<etlp_sync::TraktIds>, &'static str> {
    let key = (
        data.scheme.clone(),
        data.netloc.clone(),
        data.series_id.clone(),
    );
    if let Some(cached) = cache.get(&key) {
        return Ok(cached.clone());
    }
    if let Some(reason) = cache.get_error(&key) {
        return Err(reason);
    }
    if let Some(cached) = shared_show_ids_get(state, &key) {
        cache.insert(key, Some(cached.clone()));
        return Ok(Some(cached));
    }
    match fetch_series_trakt_ids(state, data).await {
        Ok(ids) => {
            if let Some(ids_ref) = &ids {
                shared_show_ids_insert(state, &key, ids_ref.clone());
            }
            cache.insert(key, ids.clone());
            Ok(ids)
        }
        Err(reason) => {
            cache.insert_error(key, reason);
            Err(reason)
        }
    }
}

/// Resolve and cache Trakt canonical identifiers (`trakt` numeric ID and web
/// `slug` when available) for a TV show. Short-circuits whenever `trakt` is
/// already known (even without `slug`) to avoid redundant `/search/*` calls,
/// reuses cached values when already populated, and memoizes failed lookups
/// within the current settlement (`cache.resolve_failed`) to avoid duplicate
/// search requests across backfill and URL resolution.
async fn resolve_and_cache_show_target(
    state: &SharedState,
    api: &etlp_sync::TraktApi,
    data: &PlaybackData,
    show_ids: &mut etlp_sync::TraktIds,
    cache: &mut ShowIdsCache,
) -> Option<etlp_sync::TraktResolvedIds> {
    if let Some(trakt) = show_ids.trakt {
        let slug = show_ids
            .slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        return Some(etlp_sync::TraktResolvedIds { trakt, slug });
    }
    let key = (!data.series_id.is_empty()).then(|| {
        (
            data.scheme.clone(),
            data.netloc.clone(),
            data.series_id.clone(),
        )
    });
    if let Some(ref k) = key
        && cache.is_resolve_failed(k)
    {
        return None;
    }
    let Some(resolved) = api.resolve_show_target(show_ids).await else {
        if let Some(k) = key {
            cache.mark_resolve_failed(k);
        }
        return None;
    };
    show_ids.trakt = Some(resolved.trakt);
    if resolved.slug.is_some() {
        show_ids.slug = resolved.slug.clone();
    }
    if let Some(k) = key {
        shared_show_ids_insert(state, &k, show_ids.clone());
        cache.insert(k, Some(show_ids.clone()));
    }
    Some(resolved)
}

/// Resolve and cache Trakt canonical identifiers (`trakt` numeric ID and web
/// `slug`) for a movie, sharing the process-wide TTL cache keyed by
/// `(scheme, netloc, "movie:<item_id>")`.
async fn resolve_and_cache_movie_url(
    state: &SharedState,
    api: &etlp_sync::TraktApi,
    data: &PlaybackData,
    item_ids: &etlp_sync::TraktIds,
    cache: &mut ShowIdsCache,
) -> Option<String> {
    if let Some(url) = crate::sync_notify::trakt_direct_url(item_ids, true) {
        return Some(url);
    }
    let cache_key = (
        data.scheme.clone(),
        data.netloc.clone(),
        format!("movie:{}", data.item_id),
    );
    if let Some(cached) = shared_show_ids_get(state, &cache_key)
        && let Some(url) = crate::sync_notify::trakt_direct_url(&cached, true)
    {
        return Some(url);
    }
    if cache.is_resolve_failed(&cache_key) {
        return None;
    }
    let Some(resolved) = api.resolve_movie_target(item_ids).await else {
        cache.mark_resolve_failed(cache_key);
        return None;
    };
    let mut enriched = item_ids.clone();
    enriched.trakt = Some(resolved.trakt);
    enriched.slug = resolved.slug;
    shared_show_ids_insert(state, &cache_key, enriched.clone());
    crate::sync_notify::trakt_direct_url(&enriched, true)
}

/// Build a direct Trakt web URL strictly from already-cached identifiers
/// without issuing any media-server or Trakt network requests. Used on error
/// and unmatched branches so upstream failures never trigger redundant lookups.
fn cached_trakt_direct_url(
    state: &SharedState,
    data: &PlaybackData,
    item: &etlp_sync::TraktHistoryItem,
    cache: &ShowIdsCache,
    is_movie: bool,
) -> Option<String> {
    if is_movie {
        if let Some(url) = crate::sync_notify::trakt_direct_url(&item.ids, true)
        {
            return Some(url);
        }
        let cache_key = (
            data.scheme.clone(),
            data.netloc.clone(),
            format!("movie:{}", data.item_id),
        );
        return shared_show_ids_get(state, &cache_key)
            .and_then(|ids| crate::sync_notify::trakt_direct_url(&ids, true));
    }
    if item.episode.is_some()
        && let Some(url) =
            crate::sync_notify::trakt_direct_url(&item.ids, false)
    {
        return Some(url);
    }
    if data.series_id.is_empty() {
        return None;
    }
    let key = (
        data.scheme.clone(),
        data.netloc.clone(),
        data.series_id.clone(),
    );
    if let Some(Some(ids)) = cache.get(&key)
        && let Some(url) = crate::sync_notify::trakt_direct_url(ids, false)
    {
        return Some(url);
    }
    shared_show_ids_get(state, &key)
        .and_then(|ids| crate::sync_notify::trakt_direct_url(&ids, false))
}

/// Build the direct Trakt web URL (`https://app.trakt.tv/{shows|movies}/{slug_or_id}`)
/// for a synced item, reusing cached canonical identifiers when available and
/// falling back to a single cached Trakt API ID lookup.
async fn trakt_item_url(
    state: &SharedState,
    api: &etlp_sync::TraktApi,
    data: &PlaybackData,
    item: &etlp_sync::TraktHistoryItem,
    cache: &mut ShowIdsCache,
    is_movie: bool,
) -> Option<String> {
    if is_movie {
        return resolve_and_cache_movie_url(state, api, data, &item.ids, cache)
            .await;
    }
    if let Ok(Some(mut show_ids)) =
        fetch_series_trakt_ids_cached(state, data, cache).await
    {
        if let Some(url) =
            crate::sync_notify::trakt_direct_url(&show_ids, false)
        {
            return Some(url);
        }
        let _ = resolve_and_cache_show_target(
            state,
            api,
            data,
            &mut show_ids,
            cache,
        )
        .await;
        return crate::sync_notify::trakt_direct_url(&show_ids, false);
    }
    if item.episode.is_some() {
        if let Some(url) =
            crate::sync_notify::trakt_direct_url(&item.ids, false)
        {
            return Some(url);
        }
        let key = (!data.series_id.is_empty()).then(|| {
            (
                data.scheme.clone(),
                data.netloc.clone(),
                data.series_id.clone(),
            )
        });
        if let Some(ref k) = key
            && cache.is_resolve_failed(k)
        {
            return None;
        }
        // Fallback path: do NOT write `item.ids` into process-wide show cache
        // so non-series IDs can never pollute shared series entries.
        let Some(resolved) = api.resolve_show_target(&item.ids).await else {
            if let Some(k) = key {
                cache.mark_resolve_failed(k);
            }
            return None;
        };
        let resolved_ids = etlp_sync::TraktIds {
            trakt: Some(resolved.trakt),
            slug: resolved.slug,
            ..Default::default()
        };
        return crate::sync_notify::trakt_direct_url(&resolved_ids, false);
    }
    None
}

/// Fetch the series' Trakt ids from the media server. Returns `Ok(None)` when
/// the series carries no usable external id, or the classified media-server
/// error reason when the lookup itself fails.
async fn fetch_series_trakt_ids(
    state: &SharedState,
    data: &PlaybackData,
) -> Result<Option<etlp_sync::TraktIds>, &'static str> {
    if !data.server.is_emby_like() || data.series_id.is_empty() {
        return Ok(None);
    }
    let emby = EmbyClient::from_playback_data(state.http_client(), data);
    let series = match emby.item(&data.series_id).await {
        Ok(series) => series,
        Err(e) => {
            return Err(crate::sync_notify::classify_media_server_error(&e));
        }
    };
    let ids = trakt_ids_from_provider_map(&series.provider_ids);
    Ok(has_any_trakt_id(&ids).then_some(ids))
}

/// A stable string key for a show's external ids, used to de-duplicate backfill
/// across entries (the same show can appear in several playlist items).
fn trakt_ids_signature(ids: &etlp_sync::TraktIds) -> String {
    format!(
        "imdb:{}|tmdb:{}|tvdb:{}",
        ids.imdb.as_deref().unwrap_or(""),
        ids.tmdb.map(|v| v.to_string()).unwrap_or_default(),
        ids.tvdb.map(|v| v.to_string()).unwrap_or_default(),
    )
}

#[derive(Clone, Debug)]
struct BackfillEntry {
    primary: etlp_sync::TraktHistoryItem,
    fallback: Option<etlp_sync::TraktHistoryItem>,
}

/// Identity of one episode within a settlement batch, used to stop backfill
/// from re-submitting an episode that is also queued as a current item.
fn episode_batch_identity(
    data: &PlaybackData,
    ep_idx: i64,
) -> (String, String, String, Option<i64>, i64) {
    (
        data.scheme.clone(),
        data.netloc.clone(),
        data.series_id.clone(),
        data.season_number,
        ep_idx,
    )
}

/// Drop backfill entries whose episode is already queued in `current_items`
/// (e.g. two completed episodes from the same season in one settlement batch:
/// the later anchor's Emby watch history also lists the earlier completed
/// episode, which is already submitted by the current-history path).
fn retain_backfill_not_in_current<'a>(
    backfill_items: &mut Vec<BackfillEntry>,
    backfill_meta: &mut Vec<(&'a PlaybackData, i64, Option<String>)>,
    current_items: &[(&'a PlaybackData, etlp_sync::TraktHistoryItem)],
) {
    debug_assert_eq!(backfill_items.len(), backfill_meta.len());
    let current: std::collections::HashSet<_> = current_items
        .iter()
        .filter_map(|(data, _)| {
            data.index.map(|idx| episode_batch_identity(data, idx))
        })
        .collect();
    if current.is_empty() {
        return;
    }
    let mut kept_items = Vec::with_capacity(backfill_items.len());
    let mut kept_meta = Vec::with_capacity(backfill_meta.len());
    for (item, meta) in backfill_items.drain(..).zip(backfill_meta.drain(..)) {
        if !current.contains(&episode_batch_identity(meta.0, meta.1)) {
            kept_items.push(item);
            kept_meta.push(meta);
        }
    }
    *backfill_items = kept_items;
    *backfill_meta = kept_meta;
}

fn build_backfill_episode_items(
    show_ids: &etlp_sync::TraktIds,
    season: u32,
    to_mark_eps: &[&PlayedEpisode],
) -> Vec<BackfillEntry> {
    let mut items = Vec::with_capacity(to_mark_eps.len());
    for ep in to_mark_eps {
        let Ok(number) = u32::try_from(ep.index) else {
            continue;
        };
        let show_fallback = etlp_sync::TraktHistoryItem {
            kind: etlp_sync::TraktItemKind::Episode,
            ids: show_ids.clone(),
            episode: Some(etlp_sync::TraktEpisode { season, number }),
            watched_at: None,
        };
        if let Some(ep_item) = trakt_item_from_ids(
            etlp_sync::TraktItemKind::Episode,
            &ep.provider_ids,
        ) {
            items.push(BackfillEntry {
                primary: ep_item,
                fallback: Some(show_fallback),
            });
        } else {
            items.push(BackfillEntry {
                primary: show_fallback,
                fallback: None,
            });
        }
    }
    items
}

fn trakt_ids_overlap(
    item_ids: &etlp_sync::TraktIds,
    nf_ids: &serde_json::Value,
) -> bool {
    let trakt_match = item_ids.trakt.is_some_and(|v| {
        nf_ids.get("trakt").and_then(|x| x.as_u64()) == Some(v)
    });
    let tvdb_match = item_ids.tvdb.is_some_and(|v| {
        nf_ids.get("tvdb").and_then(|x| x.as_u64()) == Some(v)
    });
    let tmdb_match = item_ids.tmdb.is_some_and(|v| {
        nf_ids.get("tmdb").and_then(|x| x.as_u64()) == Some(v)
    });
    let imdb_match = item_ids.imdb.as_deref().is_some_and(|v| {
        !v.is_empty() && nf_ids.get("imdb").and_then(|x| x.as_str()) == Some(v)
    });
    trakt_match || tvdb_match || tmdb_match || imdb_match
}

struct NotFoundEpisodeMatches {
    indices: Vec<usize>,
    #[cfg_attr(not(test), allow(dead_code))]
    unmatched_nf_eps: usize,
}

fn collect_not_found_episode_matches(
    items: &[etlp_sync::TraktHistoryItem],
    resp: &serde_json::Value,
) -> NotFoundEpisodeMatches {
    let Some(nf_eps) = resp
        .get("not_found")
        .and_then(|nf| nf.get("episodes"))
        .and_then(|v| v.as_array())
    else {
        return NotFoundEpisodeMatches {
            indices: Vec::new(),
            unmatched_nf_eps: 0,
        };
    };
    let mut matched = Vec::new();
    let mut unmatched_nf_eps = 0usize;
    for nf_ep in nf_eps {
        let Some(nf_ids) = nf_ep.get("ids") else {
            unmatched_nf_eps += 1;
            continue;
        };
        let mut found_any = false;
        for (idx, item) in items.iter().enumerate() {
            if item.kind == etlp_sync::TraktItemKind::Episode
                && item.episode.is_none()
                && trakt_ids_overlap(&item.ids, nf_ids)
            {
                found_any = true;
                if !matched.contains(&idx) {
                    matched.push(idx);
                }
            }
        }
        if !found_any {
            unmatched_nf_eps += 1;
        }
    }
    NotFoundEpisodeMatches {
        indices: matched,
        unmatched_nf_eps,
    }
}

fn history_added_counts(resp: &serde_json::Value) -> (u64, u64) {
    let added_eps = resp
        .get("added")
        .and_then(|a| a.get("episodes"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let added_movies = resp
        .get("added")
        .and_then(|a| a.get("movies"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    (added_eps, added_movies)
}

fn non_empty_not_found_count(resp: &serde_json::Value, key: &str) -> usize {
    resp.get("not_found")
        .and_then(|nf| nf.get(key))
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len)
}

fn has_any_not_found(resp: &serde_json::Value) -> bool {
    non_empty_not_found_count(resp, "episodes") > 0
        || non_empty_not_found_count(resp, "shows") > 0
        || non_empty_not_found_count(resp, "seasons") > 0
        || non_empty_not_found_count(resp, "movies") > 0
}

fn log_history_added(label: &str, added_eps: u64, added_movies: u64) {
    let total_added = added_eps + added_movies;
    if total_added > 0 {
        info!(
            total_added,
            episodes = added_eps,
            movies = added_movies,
            "trakt: {label} added watched item(s) to history"
        );
    }
}

fn log_history_response(
    label: &str,
    requested: usize,
    resp: &serde_json::Value,
) {
    let (added_eps, added_movies) = history_added_counts(resp);
    let total_added = added_eps + added_movies;
    log_history_added(label, added_eps, added_movies);
    if has_any_not_found(resp) || total_added == 0 {
        let not_found = resp.get("not_found");
        warn!(
            ?not_found,
            "trakt: {label} reported {total_added} items added (requested {requested})"
        );
    }
}

async fn send_primary_history(
    api: &etlp_sync::TraktApi,
    label: &str,
    primary_items: &[etlp_sync::TraktHistoryItem],
) -> Result<(serde_json::Value, u64), &'static str> {
    let resp = match api.add_to_history(primary_items).await {
        Ok(r) => r,
        Err(e) => {
            warn!("trakt {label} add error: {e}");
            return Err(crate::sync_notify::classify_sync_error(&e));
        }
    };
    let (added_eps, added_movies) = history_added_counts(&resp);
    let total_added = added_eps + added_movies;
    log_history_added(label, added_eps, added_movies);
    Ok((resp, total_added))
}

#[derive(Default)]
struct HistoryBatchOutcome {
    primary_err: Option<&'static str>,
    retry_errors: std::collections::HashMap<usize, &'static str>,
    succeeded_indices: std::collections::HashSet<usize>,
    unmatched_indices: std::collections::HashSet<usize>,
    had_global_unmatched: bool,
}

/// Whether the batch outcome should mark `idx` as unmatched in the report.
///
/// A succeeded item must never be reported as unmatched merely because another
/// item in the same batch could not be verified (`had_global_unmatched`).
fn outcome_marks_unmatched(outcome: &HistoryBatchOutcome, idx: usize) -> bool {
    !outcome.succeeded_indices.contains(&idx)
        && (outcome.unmatched_indices.contains(&idx)
            || outcome.had_global_unmatched)
}

/// Match every Trakt `not_found` bucket (`episodes`, `movies`, `shows`,
/// `seasons`) back to indices in `items`. Returns `(matched_indices, has_unattributed)`.
fn collect_all_not_found_indices(
    items: &[etlp_sync::TraktHistoryItem],
    resp: &serde_json::Value,
) -> (std::collections::HashSet<usize>, bool) {
    let mut matched = std::collections::HashSet::new();
    let mut has_unattributed = false;
    let Some(nf) = resp.get("not_found") else {
        return (matched, false);
    };

    if let Some(nf_eps) = nf.get("episodes").and_then(|v| v.as_array()) {
        for nf_ep in nf_eps {
            let Some(nf_ids) = nf_ep.get("ids") else {
                has_unattributed = true;
                continue;
            };
            let mut found = false;
            for (idx, item) in items.iter().enumerate() {
                if item.kind == etlp_sync::TraktItemKind::Episode
                    && item.episode.is_none()
                    && trakt_ids_overlap(&item.ids, nf_ids)
                {
                    found = true;
                    matched.insert(idx);
                }
            }
            if !found {
                has_unattributed = true;
            }
        }
    }

    if let Some(nf_movies) = nf.get("movies").and_then(|v| v.as_array()) {
        for nf_m in nf_movies {
            let Some(nf_ids) = nf_m.get("ids") else {
                has_unattributed = true;
                continue;
            };
            let mut found = false;
            for (idx, item) in items.iter().enumerate() {
                if item.kind == etlp_sync::TraktItemKind::Movie
                    && trakt_ids_overlap(&item.ids, nf_ids)
                {
                    found = true;
                    matched.insert(idx);
                }
            }
            if !found {
                has_unattributed = true;
            }
        }
    }

    for bucket in ["shows", "seasons"] {
        if let Some(entries) = nf.get(bucket).and_then(|v| v.as_array()) {
            for nf_s in entries {
                let Some(nf_ids) = nf_s.get("ids") else {
                    has_unattributed = true;
                    continue;
                };
                let mut found = false;
                for (idx, item) in items.iter().enumerate() {
                    if item.kind == etlp_sync::TraktItemKind::Episode
                        && item.episode.is_some()
                        && trakt_ids_overlap(&item.ids, nf_ids)
                    {
                        let ep_matches = nf_s
                            .get("seasons")
                            .and_then(|v| v.as_array())
                            .is_none_or(|seasons| {
                                seasons.iter().any(|s| {
                                    let Some(ep) = item.episode else {
                                        return false;
                                    };
                                    if s.get("number").and_then(|x| x.as_u64())
                                        != Some(u64::from(ep.season))
                                    {
                                        return false;
                                    }
                                    s.get("episodes")
                                        .and_then(|v| v.as_array())
                                        .is_none_or(|eps| {
                                            eps.iter().any(|e| {
                                                e.get("number")
                                                    .and_then(|x| x.as_u64())
                                                    == Some(u64::from(
                                                        ep.number,
                                                    ))
                                            })
                                        })
                                })
                            });
                        if ep_matches {
                            found = true;
                            matched.insert(idx);
                        }
                    }
                }
                if !found {
                    has_unattributed = true;
                }
            }
        }
    }

    (matched, has_unattributed)
}

#[derive(Hash, PartialEq, Eq)]
struct TraktHistoryItemKey<'a> {
    kind: u8,
    trakt: Option<u64>,
    tvdb: Option<u64>,
    tmdb: Option<u64>,
    imdb: Option<&'a str>,
    episode: Option<(u32, u32)>,
}

fn trakt_history_item_key(
    item: &etlp_sync::TraktHistoryItem,
) -> TraktHistoryItemKey<'_> {
    let kind = match item.kind {
        etlp_sync::TraktItemKind::Movie => 0,
        etlp_sync::TraktItemKind::Episode => 1,
    };
    TraktHistoryItemKey {
        kind,
        trakt: item.ids.trakt,
        tvdb: item.ids.tvdb,
        tmdb: item.ids.tmdb,
        imdb: item.ids.imdb.as_deref().filter(|s| !s.is_empty()),
        episode: item.episode.map(|e| (e.season, e.number)),
    }
}

#[allow(clippy::too_many_arguments)]
async fn finish_history_with_fallback(
    api: &etlp_sync::TraktApi,
    label: &str,
    retry_label: &str,
    primary_items: &[etlp_sync::TraktHistoryItem],
    resp: &serde_json::Value,
    total_added: u64,
    primary_unattributed: bool,
    unresolved_ep_count: usize,
    fallback_items: &[etlp_sync::TraktHistoryItem],
    fallback_orig_indices: &[usize],
    primary_ok_indices: Vec<usize>,
    mut outcome: HistoryBatchOutcome,
) -> HistoryBatchOutcome {
    let nf_shows = non_empty_not_found_count(resp, "shows");
    let nf_seasons = non_empty_not_found_count(resp, "seasons");
    let nf_movies = non_empty_not_found_count(resp, "movies");
    let has_top_nf = nf_shows > 0
        || nf_seasons > 0
        || nf_movies > 0
        || primary_unattributed
        || unresolved_ep_count > 0;
    if has_top_nf || (total_added == 0 && fallback_items.is_empty()) {
        let not_found = resp.get("not_found");
        warn!(
            ?not_found,
            "trakt: {label} had unmatched item(s) (added {total_added}, retrying {})",
            fallback_items.len()
        );
    }

    let unique_primary_ok = primary_ok_indices
        .iter()
        .filter_map(|&idx| primary_items.get(idx))
        .map(trakt_history_item_key)
        .collect::<std::collections::HashSet<_>>()
        .len() as u64;
    if !primary_ok_indices.is_empty() && total_added < unique_primary_ok {
        // Fewer added items than distinct remaining candidates: do not mark
        // unverified items done.
        for idx in primary_ok_indices {
            outcome.unmatched_indices.insert(idx);
        }
        outcome.had_global_unmatched = true;
    } else {
        for idx in primary_ok_indices {
            outcome.succeeded_indices.insert(idx);
        }
        if primary_unattributed {
            outcome.had_global_unmatched = true;
        }
    }

    if !fallback_items.is_empty() {
        let n = fallback_items.len();
        match api.add_to_history(fallback_items).await {
            Ok(retry_resp) => {
                log_history_response(retry_label, n, &retry_resp);
                let (re_eps, re_movies) = history_added_counts(&retry_resp);
                let retry_added = re_eps + re_movies;
                let (retry_nf_matched, retry_unattributed) =
                    collect_all_not_found_indices(fallback_items, &retry_resp);
                if retry_added == 0 {
                    for &orig in fallback_orig_indices {
                        outcome.unmatched_indices.insert(orig);
                    }
                } else if retry_added >= n as u64
                    && retry_nf_matched.is_empty()
                    && !retry_unattributed
                {
                    for &orig in fallback_orig_indices {
                        outcome.succeeded_indices.insert(orig);
                    }
                } else {
                    let mut ok_candidates = Vec::new();
                    for (local_i, &orig) in
                        fallback_orig_indices.iter().enumerate()
                    {
                        if retry_nf_matched.contains(&local_i) {
                            outcome.unmatched_indices.insert(orig);
                        } else {
                            ok_candidates.push((local_i, orig));
                        }
                    }
                    let unique_retry_ok = ok_candidates
                        .iter()
                        .filter_map(|&(local_i, _)| fallback_items.get(local_i))
                        .map(trakt_history_item_key)
                        .collect::<std::collections::HashSet<_>>()
                        .len() as u64;
                    if !ok_candidates.is_empty()
                        && retry_added < unique_retry_ok
                    {
                        for (_, orig) in ok_candidates {
                            outcome.unmatched_indices.insert(orig);
                        }
                        outcome.had_global_unmatched = true;
                    } else {
                        for (_, orig) in ok_candidates {
                            outcome.succeeded_indices.insert(orig);
                        }
                        if retry_unattributed {
                            outcome.had_global_unmatched = true;
                        }
                    }
                }
            }
            Err(e) => {
                warn!("trakt {retry_label} add error: {e}");
                let reason = crate::sync_notify::classify_sync_error(&e);
                for &orig in fallback_orig_indices {
                    outcome.retry_errors.insert(orig, reason);
                    outcome.unmatched_indices.insert(orig);
                }
            }
        }
    }
    outcome
}

async fn add_history_with_fallback_tracked(
    state: &SharedState,
    api: &etlp_sync::TraktApi,
    queued: &[(&PlaybackData, etlp_sync::TraktHistoryItem)],
    cache: &mut ShowIdsCache,
) -> HistoryBatchOutcome {
    let mut outcome = HistoryBatchOutcome::default();
    if queued.is_empty() {
        return outcome;
    }
    let primary_items: Vec<etlp_sync::TraktHistoryItem> =
        queued.iter().map(|(_, item)| item.clone()).collect();
    let (resp, total_added) =
        match send_primary_history(api, "history", &primary_items).await {
            Ok(ok) => ok,
            Err(reason) => {
                outcome.primary_err = Some(reason);
                return outcome;
            }
        };

    let matches = collect_not_found_episode_matches(&primary_items, &resp);
    let (all_nf_set, all_nf_unattributed) =
        collect_all_not_found_indices(&primary_items, &resp);
    let retry_set: std::collections::HashSet<usize> =
        matches.indices.iter().copied().collect();
    for &idx in &all_nf_set {
        if !retry_set.contains(&idx) {
            outcome.unmatched_indices.insert(idx);
        }
    }
    let primary_ok_indices: Vec<usize> = (0..queued.len())
        .filter(|i| !all_nf_set.contains(i) && !retry_set.contains(i))
        .collect();
    let mut fallback_items = Vec::new();
    let mut fallback_orig_indices = Vec::new();
    let mut unresolved_ep_count = 0usize;
    for idx in &matches.indices {
        if let Some((data, _)) = queued.get(*idx) {
            match build_episode_show_fallback(state, data, cache).await {
                Ok(Some(fallback)) => {
                    debug!(
                        item = %data.media_title,
                        "trakt: retrying not_found episode with show ids + season/number"
                    );
                    fallback_items.push(fallback);
                    fallback_orig_indices.push(*idx);
                }
                Ok(None) => {
                    unresolved_ep_count += 1;
                    outcome.unmatched_indices.insert(*idx);
                }
                Err(reason) => {
                    outcome.retry_errors.insert(*idx, reason);
                    outcome.unmatched_indices.insert(*idx);
                }
            }
        }
    }

    finish_history_with_fallback(
        api,
        "add to history",
        "history fallback",
        &primary_items,
        &resp,
        total_added,
        all_nf_unattributed,
        unresolved_ep_count,
        &fallback_items,
        &fallback_orig_indices,
        primary_ok_indices,
        outcome,
    )
    .await
}

#[cfg(test)]
async fn add_history_with_fallback(
    state: &SharedState,
    api: &etlp_sync::TraktApi,
    queued: &[(&PlaybackData, etlp_sync::TraktHistoryItem)],
    cache: &mut ShowIdsCache,
) {
    let _ = add_history_with_fallback_tracked(state, api, queued, cache).await;
}

async fn add_backfill_history_with_fallback_tracked(
    api: &etlp_sync::TraktApi,
    entries: &[BackfillEntry],
) -> HistoryBatchOutcome {
    let mut outcome = HistoryBatchOutcome::default();
    if entries.is_empty() {
        return outcome;
    }
    let primary_items: Vec<etlp_sync::TraktHistoryItem> =
        entries.iter().map(|e| e.primary.clone()).collect();
    let (resp, total_added) =
        match send_primary_history(api, "backfill", &primary_items).await {
            Ok(ok) => ok,
            Err(reason) => {
                outcome.primary_err = Some(reason);
                return outcome;
            }
        };

    let matches = collect_not_found_episode_matches(&primary_items, &resp);
    let (all_nf_set, all_nf_unattributed) =
        collect_all_not_found_indices(&primary_items, &resp);
    let retry_set: std::collections::HashSet<usize> =
        matches.indices.iter().copied().collect();
    for &idx in &all_nf_set {
        if !retry_set.contains(&idx) {
            outcome.unmatched_indices.insert(idx);
        }
    }
    let primary_ok_indices: Vec<usize> = (0..entries.len())
        .filter(|i| !all_nf_set.contains(i) && !retry_set.contains(i))
        .collect();
    let mut fallback_items = Vec::new();
    let mut fallback_orig_indices = Vec::new();
    let mut unresolved_ep_count = 0usize;
    for idx in &matches.indices {
        if let Some(fallback) =
            entries.get(*idx).and_then(|e| e.fallback.clone())
        {
            debug!(
                "trakt: retrying not_found backfill episode with show ids + season/number"
            );
            fallback_items.push(fallback);
            fallback_orig_indices.push(*idx);
        } else {
            unresolved_ep_count += 1;
            outcome.unmatched_indices.insert(*idx);
        }
    }

    finish_history_with_fallback(
        api,
        "backfill",
        "backfill fallback",
        &primary_items,
        &resp,
        total_added,
        all_nf_unattributed,
        unresolved_ep_count,
        &fallback_items,
        &fallback_orig_indices,
        primary_ok_indices,
        outcome,
    )
    .await
}

#[cfg(test)]
async fn add_backfill_history_with_fallback(
    api: &etlp_sync::TraktApi,
    entries: &[BackfillEntry],
) {
    let _ = add_backfill_history_with_fallback_tracked(api, entries).await;
}

async fn scrobble_stop_with_fallback(
    state: &SharedState,
    api: &etlp_sync::TraktApi,
    data: &PlaybackData,
    item: &etlp_sync::TraktHistoryItem,
    progress: f64,
    cache: &mut ShowIdsCache,
) -> Option<&'static str> {
    match api
        .scrobble(etlp_sync::ScrobbleAction::Stop, item, progress)
        .await
    {
        Ok(_) => {
            info!(
                item = %data.media_title,
                progress,
                "trakt: scrobbled stop (in-progress)"
            );
            None
        }
        Err(etlp_sync::SyncError::Api { status: 404, .. })
            if item.kind == etlp_sync::TraktItemKind::Episode
                && item.episode.is_none() =>
        {
            match build_episode_show_fallback(state, data, cache).await {
                Ok(Some(fallback)) => {
                    debug!(
                        item = %data.media_title,
                        progress,
                        "trakt: scrobble stop 404, retrying with show ids + season/number"
                    );
                    match api
                        .scrobble(
                            etlp_sync::ScrobbleAction::Stop,
                            &fallback,
                            progress,
                        )
                        .await
                    {
                        Ok(_) => {
                            info!(
                                item = %data.media_title,
                                progress,
                                "trakt: scrobbled stop via show+episode fallback"
                            );
                            None
                        }
                        Err(e) => {
                            warn!("trakt scrobble stop fallback error: {e}");
                            Some(crate::sync_notify::classify_sync_error(&e))
                        }
                    }
                }
                Ok(None) => {
                    warn!(
                        item = %data.media_title,
                        "trakt scrobble stop returned 404 and no show+episode fallback available"
                    );
                    Some(crate::sync_notify::REASON_TRAKT_UNMATCHED)
                }
                Err(reason) => {
                    warn!(
                        item = %data.media_title,
                        reason,
                        "trakt scrobble stop fallback lookup failed"
                    );
                    Some(reason)
                }
            }
        }
        Err(e) => {
            warn!("trakt scrobble stop error: {e}");
            Some(crate::sync_notify::classify_sync_error(&e))
        }
    }
}

/// Queue the season's backfill episodes for one just-watched episode entry.
///
/// Marks every earlier episode the media server reports watched that Trakt is
/// still missing. Each entry prefers the episode's own `provider_ids` and falls
/// back to the show's ids + season/number when episode ids are missing or
/// reported `not_found`. The already-watched set comes from a single whole-show
/// progress query; the gap is queued in ascending episode order. Both the
/// media-server and Trakt watch histories are logged.
///
/// Independent of the current item's throttle, and skipped (rather than blindly
/// marking) when the season, the show ids, or the show on Trakt cannot be
/// resolved — so a transient gap never floods Trakt with duplicates.
#[allow(clippy::too_many_arguments)]
async fn backfill_trakt_episodes<'a>(
    state: &SharedState,
    api: &etlp_sync::TraktApi,
    data: &'a PlaybackData,
    seen_seasons: &mut std::collections::HashSet<(String, i64)>,
    cache: &mut ShowIdsCache,
    out: &mut Vec<BackfillEntry>,
    out_meta: &mut Vec<(&'a PlaybackData, i64, Option<String>)>,
    report: &mut SyncBatchReport,
) {
    let cur_index = data.index.unwrap_or_default();
    let Some(season_i) = data.season_number else {
        return;
    };
    let Ok(season) = u32::try_from(season_i) else {
        return;
    };

    // Show-level ids drive both the watched lookup and the mark payload.
    let mut show_ids = match fetch_series_trakt_ids_cached(state, data, cache)
        .await
    {
        Ok(Some(ids)) => ids,
        Ok(None) => {
            debug!(item = %data.media_title, "trakt: no show ids, skip backfill");
            return;
        }
        Err(reason) => {
            warn!(
                item = %data.media_title,
                reason,
                "trakt: series lookup failed, skip backfill"
            );
            report.group_mut(data).trakt_mut().push_error(reason);
            return;
        }
    };

    // Process each (show, season) at most once across all entries.
    if !seen_seasons.insert((trakt_ids_signature(&show_ids), season_i)) {
        return;
    }

    // Episodes the media server reports watched for this season, minus the
    // current one (handled by the direct /sync/history path above). The query
    // also emits the media-server watch-history debug line.
    let (ms_episodes, _) = emby_played_backfill(state, data).await;
    let earlier_episodes: Vec<&PlayedEpisode> = ms_episodes
        .iter()
        .filter(|p| p.index != cur_index)
        .collect();

    if earlier_episodes.is_empty() {
        return;
    }

    // The show's history on Trakt (one whole-show history query). Reuses a
    // known `trakt` ID without extra `/search/*` calls; when resolving from
    // external IDs, also caches the canonical `slug` if returned.
    let Some(resolved) =
        resolve_and_cache_show_target(state, api, data, &mut show_ids, cache)
            .await
    else {
        debug!(item = %data.media_title, "trakt: show unresolved, skip backfill");
        return;
    };
    let show_id = resolved.trakt;
    let show_history = match api.show_watch_history(show_id).await {
        Ok(h) => h,
        Err(e) => {
            warn!("trakt: fetch show watch history failed, skip backfill: {e}");
            let tg = report.group_mut(data).trakt_mut();
            tg.push_error(crate::sync_notify::classify_sync_error(&e));
            if tg.url.is_none() {
                tg.url = crate::sync_notify::trakt_direct_url(&show_ids, false);
            }
            return;
        }
    };

    let mut already_watched: Vec<i64> = Vec::new();
    let mut to_mark_eps: Vec<&PlayedEpisode> = Vec::new();

    for ep in earlier_episodes {
        let Ok(ep_num) = u32::try_from(ep.index) else {
            continue;
        };
        if show_history.is_watched(&ep.provider_ids, Some(season), Some(ep_num))
        {
            already_watched.push(ep.index);
        } else {
            to_mark_eps.push(ep);
        }
    }

    debug!(
        "trakt: show \"{}\", {} already watched on Trakt: {}",
        data.media_title,
        season_label(data.season_number),
        format_season_episodes(data.season_number, already_watched),
    );

    debug!(
        "trakt: show \"{}\", {} to backfill: {}",
        data.media_title,
        season_label(data.season_number),
        format_season_episodes(
            data.season_number,
            to_mark_eps.iter().map(|p| p.index).collect(),
        ),
    );

    let url = crate::sync_notify::trakt_direct_url(&show_ids, false);
    let built = build_backfill_episode_items(&show_ids, season, &to_mark_eps);
    for ep in to_mark_eps
        .iter()
        .filter(|ep| u32::try_from(ep.index).is_ok())
    {
        out_meta.push((data, ep.index, url.clone()));
    }
    out.extend(built);
}

// ── Sync batch outcome aggregation ────────────────────────────────────────────

#[derive(Default)]
struct TraktGroupReport {
    target_title: String,
    url: Option<String>,
    current_eps: Vec<i64>,
    backfill_eps: Vec<i64>,
    movie_ok: bool,
    errors: Vec<&'static str>,
    unmatched: bool,
}

impl TraktGroupReport {
    fn has_progress(&self) -> bool {
        self.movie_ok
            || !self.current_eps.is_empty()
            || !self.backfill_eps.is_empty()
    }

    fn push_error(&mut self, reason: &'static str) {
        let reason = if reason == crate::sync_notify::REASON_UNMATCHED {
            crate::sync_notify::REASON_TRAKT_UNMATCHED
        } else {
            reason
        };
        if !self.errors.contains(&reason) {
            self.errors.push(reason);
        }
    }

    fn into_outcome(self, is_movie: bool) -> crate::sync_notify::SyncOutcome {
        use crate::sync_notify::{REASON_TRAKT_UNMATCHED, SyncOutcome};
        let has_err = self.unmatched || !self.errors.is_empty();
        let reason = if !self.errors.is_empty() {
            self.errors.join(" / ")
        } else {
            REASON_TRAKT_UNMATCHED.to_owned()
        };
        if self.has_progress() {
            let parts = crate::sync_notify::build_episode_summary_parts(
                &self.current_eps,
                &self.backfill_eps,
                is_movie,
            );
            if has_err {
                SyncOutcome::Partial {
                    target_title: self.target_title,
                    current_summary: parts.current_summary,
                    backfill_summary: parts.backfill_summary,
                    backfill_count: parts.backfill_count,
                    backfill_single_segment: parts.backfill_single_segment,
                    episodes_summary: parts.combined_summary,
                    url: self.url,
                    reason,
                }
            } else {
                SyncOutcome::Succeeded {
                    target_title: self.target_title,
                    current_summary: parts.current_summary,
                    backfill_summary: parts.backfill_summary,
                    backfill_count: parts.backfill_count,
                    backfill_single_segment: parts.backfill_single_segment,
                    episodes_summary: parts.combined_summary,
                    url: self.url,
                }
            }
        } else if has_err {
            SyncOutcome::Failed {
                target_title: self.target_title,
                reason,
                url: self.url,
                open_mapping: false,
                mapping_hint: None,
                search_url: None,
            }
        } else {
            SyncOutcome::NoOp
        }
    }
}

struct BangumiSubjectReport {
    subject_id: u64,
    target_title: String,
    current_eps: Vec<i64>,
    backfill_eps: Vec<i64>,
    already_watched_eps: Vec<i64>,
    movie_ok: bool,
    movie_already_watched: bool,
    errors: Vec<&'static str>,
}

impl BangumiSubjectReport {
    fn new(subject_id: u64, fallback_title: &str) -> Self {
        Self {
            subject_id,
            target_title: fallback_title.to_owned(),
            current_eps: Vec::new(),
            backfill_eps: Vec::new(),
            already_watched_eps: Vec::new(),
            movie_ok: false,
            movie_already_watched: false,
            errors: Vec::new(),
        }
    }

    fn has_progress(&self) -> bool {
        self.movie_ok
            || !self.current_eps.is_empty()
            || !self.backfill_eps.is_empty()
    }

    fn has_already_watched(&self) -> bool {
        self.movie_already_watched || !self.already_watched_eps.is_empty()
    }

    fn push_error(&mut self, reason: &'static str) {
        if !self.errors.contains(&reason) {
            self.errors.push(reason);
        }
    }

    fn is_actionable(&self) -> bool {
        self.has_progress()
            || !self.errors.is_empty()
            || self.has_already_watched()
    }

    fn into_outcome(self, is_movie: bool) -> crate::sync_notify::SyncOutcome {
        use crate::sync_notify::SyncOutcome;
        let url =
            Some(crate::sync_notify::bangumi_subject_url(self.subject_id));
        let has_err = !self.errors.is_empty();
        if self.has_progress() {
            let parts = crate::sync_notify::build_episode_summary_parts(
                &self.current_eps,
                &self.backfill_eps,
                is_movie,
            );
            if has_err {
                SyncOutcome::Partial {
                    target_title: self.target_title,
                    current_summary: parts.current_summary,
                    backfill_summary: parts.backfill_summary,
                    backfill_count: parts.backfill_count,
                    backfill_single_segment: parts.backfill_single_segment,
                    episodes_summary: parts.combined_summary,
                    url,
                    reason: self.errors.join(" / "),
                }
            } else {
                SyncOutcome::Succeeded {
                    target_title: self.target_title,
                    current_summary: parts.current_summary,
                    backfill_summary: parts.backfill_summary,
                    backfill_count: parts.backfill_count,
                    backfill_single_segment: parts.backfill_single_segment,
                    episodes_summary: parts.combined_summary,
                    url,
                }
            }
        } else if has_err {
            SyncOutcome::Failed {
                target_title: self.target_title,
                reason: self.errors.join(" / "),
                url,
                open_mapping: false,
                mapping_hint: None,
                search_url: None,
            }
        } else if self.has_already_watched() {
            let parts = crate::sync_notify::build_episode_summary_parts(
                &self.already_watched_eps,
                &[],
                is_movie,
            );
            SyncOutcome::AlreadyWatched {
                target_title: self.target_title,
                current_summary: parts.current_summary,
                episodes_summary: parts.combined_summary,
                url,
            }
        } else {
            SyncOutcome::NoOp
        }
    }
}

/// Build an optional Bangumi ID Mapping prefill prefix from media-server
/// provider IDs (stored under PascalCase keys `"Tmdb"`, `"Tvdb"`, `"Imdb"`).
///
/// Returns `None` when no usable provider ID is present or when a TV season is
/// `<= 0` (e.g. `S0` specials, which `bangumi_map` rejects).
fn build_bangumi_mapping_hint(
    provider_ids: &std::collections::BTreeMap<String, String>,
    season_number: Option<i64>,
    is_movie: bool,
) -> Option<String> {
    const PROVIDERS: [(&str, &str); 3] =
        [("Tmdb", "tmdb"), ("Tvdb", "tvdb"), ("Imdb", "imdb")];

    if !is_movie && matches!(season_number, Some(s) if s <= 0) {
        return None;
    }

    for &(key, dsl) in &PROVIDERS {
        let Some(raw_id) = provider_ids.get(key).map(|v| v.trim()) else {
            continue;
        };
        if raw_id.is_empty() {
            continue;
        }
        let prefix = if is_movie {
            format!("{dsl}:{raw_id}|type:movie -> bgm:")
        } else if let Some(s) = season_number {
            format!("{dsl}:{raw_id}|type:tv|S{s} -> bgm:")
        } else {
            format!("{dsl}:{raw_id}|type:tv -> bgm:")
        };
        // Validate against the authoritative `bangumi_map` parser so malformed
        // provider IDs (e.g. non-numeric TMDB or IMDb without `tt`) fall back
        // to the next valid provider or `None`.
        let probe = format!("{prefix}1");
        if etlp_sync::parse_mapping(&probe).is_ok() {
            return Some(prefix);
        }
    }
    None
}

/// Snapshot of the `[bangumi]` configuration keys that shape subject
/// resolution and are worth reporting inside a failure diagnostic.
#[derive(Clone)]
struct BangumiDiagConfig {
    date_preference: &'static str,
    genres: String,
    title_search_fallback: bool,
    history_follow_media_server: bool,
}

/// Build the sanitized diagnostic seed for one Bangumi entry from media-server
/// metadata plus the `[bangumi]` configuration snapshot.
///
/// `reason` and `timestamp_ms` are filled in when the record is finalised, so a
/// record that ends up succeeding never carries a diagnostic at all.
fn build_bangumi_diagnostic(
    data: &PlaybackData,
    diag_cfg: &BangumiDiagConfig,
) -> crate::sync_notify::BangumiSyncDiagnostic {
    let is_movie = data.item_type.eq_ignore_ascii_case("movie");
    let series_name = if is_movie {
        clean_movie_title(data)
    } else {
        crate::sync_notify::media_base_title(
            &data.series_name,
            &data.media_title,
        )
    };
    let original_title = Some(data.original_title.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let season_number = if is_movie {
        None
    } else {
        data.season_number.and_then(|s| u32::try_from(s).ok())
    };
    let episodes: Vec<u32> = data
        .index
        .filter(|i| *i > 0)
        .and_then(|i| u32::try_from(i).ok())
        .into_iter()
        .collect();
    let tmdb_id = data
        .provider_ids
        .get("Tmdb")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let emby_episode_air_date = data
        .premiere_date
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    crate::sync_notify::BangumiSyncDiagnostic {
        series_name,
        original_title,
        media_type: if is_movie {
            "movie".to_owned()
        } else {
            "episode".to_owned()
        },
        season_number,
        episodes,
        tmdb_id,
        emby_series_premiere: None,
        emby_episode_air_date,
        tmdb_series_premiere: None,
        tmdb_episode_air_date: None,
        date_preference: diag_cfg.date_preference.to_owned(),
        genres: diag_cfg.genres.clone(),
        title_search_fallback: diag_cfg.title_search_fallback,
        history_follow_media_server: diag_cfg.history_follow_media_server,
        subject_map_hit: false,
        reason: String::new(),
        timestamp_ms: 0,
    }
}

/// Join every Bangumi failure reason recorded for one sync group, or `None`
/// when nothing failed (so no diagnostic is attached to the record).
fn collect_bangumi_failure_reasons(
    group_errors: &[&'static str],
    bgm_results: &[crate::sync_notify::SyncPlatformResult],
) -> Option<String> {
    use crate::sync_notify::SyncOutcome;

    let mut reasons: Vec<String> = Vec::new();
    for err in group_errors {
        let trimmed = err.trim();
        if !trimmed.is_empty() && !reasons.iter().any(|r| r == trimmed) {
            reasons.push(trimmed.to_owned());
        }
    }
    for result in bgm_results {
        if let SyncOutcome::Failed { reason, .. }
        | SyncOutcome::Partial { reason, .. } = &result.outcome
        {
            let trimmed = reason.trim();
            if !trimmed.is_empty() && !reasons.iter().any(|r| r == trimmed) {
                reasons.push(trimmed.to_owned());
            }
        }
    }
    if reasons.is_empty() {
        None
    } else {
        Some(reasons.join(" / "))
    }
}

/// Add an episode number to a diagnostic's episode list, keeping it sorted and
/// duplicate-free. Non-positive or out-of-range numbers are ignored.
fn push_diag_episode(
    diag: &mut crate::sync_notify::BangumiSyncDiagnostic,
    index: i64,
) {
    let Ok(ep) = u32::try_from(index) else {
        return;
    };
    if ep == 0 || diag.episodes.contains(&ep) {
        return;
    }
    diag.episodes.push(ep);
    diag.episodes.sort_unstable();
}

struct SyncGroupReport {
    title: String,
    series_title: String,
    season_label: Option<String>,
    is_movie: bool,
    trakt: Option<TraktGroupReport>,
    bangumi_subjects: std::collections::BTreeMap<u64, BangumiSubjectReport>,
    bangumi_errors: Vec<&'static str>,
    allow_bangumi_search_fallback: bool,
    open_mapping: bool,
    mapping_hint: Option<String>,
    /// Sanitized Bangumi diagnostic seed for this group. Only emitted on the
    /// record when the group ends up with a failure, partial failure, or
    /// unmatched outcome.
    bangumi_diagnostic: Option<crate::sync_notify::BangumiSyncDiagnostic>,
    /// Safe media-server playback metadata for timeline jump-back and
    /// local-only history rendering.
    playback: Option<crate::sync_notify::PlaybackMeta>,
    /// Completed episode numbers observed locally in this settlement batch.
    local_watched_eps: Vec<i64>,
    /// Whether a completed movie was observed locally in this settlement batch.
    local_watched_movie: bool,
    /// Whether `record_local_playback` marked this group as a completed local
    /// playback (so local-only records are emitted even with no sync results).
    has_local_playback: bool,
}

fn build_playback_meta(
    data: &PlaybackData,
) -> Option<crate::sync_notify::PlaybackMeta> {
    let server = data.server.as_str().to_owned();
    let item_id = non_empty_trimmed(&data.item_id);
    let series_id = non_empty_trimmed(&data.series_id);
    let item_type = non_empty_trimmed(&data.item_type);
    let host_label = crate::sync_notify::sanitize_host_label(&data.netloc);
    let web_url = item_id.as_deref().and_then(|id| {
        crate::sync_notify::build_playback_web_url(
            &server,
            &data.scheme,
            &data.netloc,
            id,
        )
    });
    if item_id.is_none() && series_id.is_none() && host_label.is_none() {
        return None;
    }
    let media_source_id = if data.server.is_emby_like() {
        non_empty_trimmed(&data.media_source_id)
    } else {
        None
    };
    let session_fingerprint = crate::session_store::origin_from_playback_data(
        data,
    )
    .and_then(|origin| {
        crate::session_store::session_fingerprint(
            data.server,
            &origin,
            &data.user_id,
        )
    });
    Some(crate::sync_notify::PlaybackMeta {
        server,
        item_id,
        series_id,
        season_number: data.season_number,
        index: data.index,
        item_type,
        host_label,
        web_url,
        media_source_id,
        session_fingerprint,
    })
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}

impl SyncGroupReport {
    fn new(data: &PlaybackData) -> Self {
        let is_movie = data.item_type.eq_ignore_ascii_case("movie");
        let series_title = if is_movie {
            clean_movie_title(data)
        } else {
            crate::sync_notify::media_base_title(
                &data.series_name,
                &data.media_title,
            )
        };
        let season_label =
            crate::sync_notify::format_season_tag(data.season_number, is_movie);
        let title = if let Some(s) = &season_label {
            format!("{series_title} {s}")
        } else {
            series_title.clone()
        };
        Self {
            title,
            series_title,
            season_label,
            is_movie,
            trakt: None,
            bangumi_subjects: std::collections::BTreeMap::new(),
            bangumi_errors: Vec::new(),
            allow_bangumi_search_fallback: false,
            open_mapping: false,
            mapping_hint: None,
            bangumi_diagnostic: None,
            playback: build_playback_meta(data),
            local_watched_eps: Vec::new(),
            local_watched_movie: false,
            has_local_playback: false,
        }
    }

    /// Store (or replace) the sanitized diagnostic for this group.
    fn store_bangumi_diagnostic(
        &mut self,
        diag: &crate::sync_notify::BangumiSyncDiagnostic,
    ) {
        self.bangumi_diagnostic = Some(diag.clone());
    }

    /// Seed the diagnostic for this group only when it carries none yet.
    ///
    /// An initial seed must never clobber an already-enriched snapshot of the
    /// same group (episodes, TMDB id, series premiere) written by an earlier
    /// pass.
    fn seed_bangumi_diagnostic(
        &mut self,
        diag: &crate::sync_notify::BangumiSyncDiagnostic,
    ) {
        if self.bangumi_diagnostic.is_none() {
            self.bangumi_diagnostic = Some(diag.clone());
        }
    }

    fn trakt_mut(&mut self) -> &mut TraktGroupReport {
        self.trakt.get_or_insert_with(|| TraktGroupReport {
            // Keep the clean series/movie title; season prefixes are composed
            // separately by Overview (`S1E10`) and notification formatting.
            target_title: self.series_title.clone(),
            ..TraktGroupReport::default()
        })
    }

    fn bangumi_subject_mut(
        &mut self,
        subject_id: u64,
    ) -> &mut BangumiSubjectReport {
        let title = self.series_title.clone();
        self.bangumi_subjects
            .entry(subject_id)
            .or_insert_with(|| BangumiSubjectReport::new(subject_id, &title))
    }

    fn push_bangumi_error(&mut self, reason: &'static str) {
        if !self.bangumi_errors.contains(&reason) {
            self.bangumi_errors.push(reason);
        }
    }

    fn push_bangumi_search_error(
        &mut self,
        reason: &'static str,
        provider_ids: &std::collections::BTreeMap<String, String>,
        season_number: Option<i64>,
    ) {
        if reason == crate::sync_notify::REASON_UNMATCHED {
            self.push_bangumi_unmatched(provider_ids, season_number);
        } else {
            self.push_bangumi_error(reason);
            self.allow_bangumi_search_fallback = true;
        }
    }

    async fn record_bangumi_resolve_error(
        &mut self,
        api: &etlp_sync::BangumiApi,
        err: &etlp_sync::BangumiResolveError,
        provider_ids: &std::collections::BTreeMap<String, String>,
        season_number: Option<i64>,
    ) {
        let reason = crate::sync_notify::classify_sync_error(&err.error);
        if reason == crate::sync_notify::REASON_UNMATCHED {
            self.push_bangumi_unmatched(provider_ids, season_number);
            return;
        }
        if let Some(hint) = &err.locked_subject {
            let fallback_title = self.series_title.clone();
            let hint_title = hint.title.trim().to_owned();
            let existing_title = self
                .bangumi_subject_mut(hint.subject_id)
                .target_title
                .clone();
            let next_title = if existing_title.is_empty()
                || existing_title == fallback_title
            {
                if !hint_title.is_empty() {
                    Some(hint_title)
                } else {
                    // Pure in-memory Moka cache read (zero network requests).
                    Some(
                        fetch_bangumi_title(
                            api,
                            hint.subject_id,
                            &fallback_title,
                        )
                        .await,
                    )
                }
            } else {
                None
            };
            let sr = self.bangumi_subject_mut(hint.subject_id);
            if let Some(title) = next_title {
                sr.target_title = title;
            }
            sr.push_error(reason);
        } else {
            self.push_bangumi_search_error(reason, provider_ids, season_number);
        }
    }

    fn push_bangumi_unmatched(
        &mut self,
        provider_ids: &std::collections::BTreeMap<String, String>,
        season_number: Option<i64>,
    ) {
        self.push_bangumi_error(crate::sync_notify::REASON_UNMATCHED);
        self.open_mapping = true;
        if self.mapping_hint.is_none() {
            self.mapping_hint = build_bangumi_mapping_hint(
                provider_ids,
                season_number,
                self.is_movie,
            );
        }
    }

    async fn record_bangumi_subject_error(
        &mut self,
        api: &etlp_sync::BangumiApi,
        subject_id: u64,
        fallback_title: &str,
        reason: &'static str,
        provider_ids: &std::collections::BTreeMap<String, String>,
        season_number: Option<i64>,
    ) {
        if reason == crate::sync_notify::REASON_UNMATCHED
            && !self
                .bangumi_subjects
                .get(&subject_id)
                .is_some_and(|sr| sr.has_progress() || sr.has_already_watched())
        {
            if let Some(prev) = self.bangumi_subjects.remove(&subject_id) {
                for err in prev.errors {
                    self.push_bangumi_error(err);
                }
            }
            self.push_bangumi_unmatched(provider_ids, season_number);
            return;
        }
        let title = fetch_bangumi_title(api, subject_id, fallback_title).await;
        let sr = self.bangumi_subject_mut(subject_id);
        if sr.target_title.is_empty()
            || sr.target_title == fallback_title
            || title != fallback_title
        {
            sr.target_title = title;
        }
        sr.push_error(reason);
    }
}

#[derive(Default)]
struct SyncBatchReport {
    groups: std::collections::BTreeMap<String, SyncGroupReport>,
}

/// Decide whether `candidate` should replace `existing` playback metadata on a
/// group record. Keeps jump-back deterministic even when `completed_entries()`
/// iterates a `HashMap` in arbitrary order: prefer metadata with a `web_url`
/// and the highest episode `index`.
fn should_replace_playback(
    existing: Option<&crate::sync_notify::PlaybackMeta>,
    candidate: &crate::sync_notify::PlaybackMeta,
) -> bool {
    let Some(old) = existing else {
        return true;
    };
    match (old.web_url.is_some(), candidate.web_url.is_some()) {
        (false, true) => return true,
        (true, false) => return false,
        _ => {}
    }
    match (old.index, candidate.index) {
        (Some(old_ep), Some(new_ep)) => new_ep > old_ep,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (None, None) => false,
    }
}

impl SyncBatchReport {
    fn group_mut(&mut self, data: &PlaybackData) -> &mut SyncGroupReport {
        let key = sync_group_key(data);
        self.groups
            .entry(key)
            .or_insert_with(|| SyncGroupReport::new(data))
    }

    /// Record a completed local playback entry into the batch report so even
    /// users without Bangumi/Trakt sync configured receive a deduplicated
    /// local timeline entry with a safe jump-back URL.
    fn record_local_playback(&mut self, data: &PlaybackData) {
        let g = self.group_mut(data);
        g.has_local_playback = true;
        if let Some(meta) = build_playback_meta(data)
            && should_replace_playback(g.playback.as_ref(), &meta)
        {
            g.playback = Some(meta);
        }
        if g.is_movie {
            g.local_watched_movie = true;
        } else if let Some(ep) = data.index
            && !g.local_watched_eps.contains(&ep)
        {
            g.local_watched_eps.push(ep);
        }
    }

    fn into_summary(self) -> crate::sync_notify::SyncBatchSummary {
        use crate::sync_notify::{
            SyncBatchSummary, SyncOutcome, SyncPlatform, SyncPlatformResult,
            SyncRecord, next_record_id, now_timestamp_ms,
        };
        let timestamp_ms = now_timestamp_ms();
        let mut items = Vec::new();
        for (_, g) in self.groups {
            let is_movie = g.is_movie;
            let base_title = g.title;
            let series_title = g.series_title;
            let season_label = g.season_label;
            let playback = g.playback;
            let has_local_playback = g.has_local_playback;

            let mut watched_eps: Vec<i64> = g.local_watched_eps;
            let mut watched_movie = g.local_watched_movie;
            for sr in g.bangumi_subjects.values() {
                watched_eps.extend_from_slice(&sr.current_eps);
                watched_eps.extend_from_slice(&sr.already_watched_eps);
                if sr.movie_ok || sr.movie_already_watched {
                    watched_movie = true;
                }
            }
            if let Some(trakt) = &g.trakt {
                watched_eps.extend_from_slice(&trakt.current_eps);
                if trakt.movie_ok {
                    watched_movie = true;
                }
            }
            let watched_summary = if is_movie {
                if watched_movie {
                    "电影".to_owned()
                } else {
                    String::new()
                }
            } else {
                crate::sync_notify::format_episode_ranges(&watched_eps)
            };

            let mut bgm_results: Vec<SyncPlatformResult> = Vec::new();
            let mut bgm_backfill_total: usize = 0;

            for sr in g.bangumi_subjects.into_values() {
                if !sr.is_actionable() {
                    continue;
                }
                let outcome = sr.into_outcome(is_movie);
                if outcome.is_actionable() {
                    bgm_backfill_total = bgm_backfill_total
                        .saturating_add(outcome.backfill_count());
                    bgm_results.push(SyncPlatformResult {
                        platform: SyncPlatform::Bangumi,
                        outcome,
                    });
                }
            }
            if !g.bangumi_errors.is_empty() {
                let fallback_url =
                    if !g.open_mapping && g.allow_bangumi_search_fallback {
                        crate::sync_notify::bangumi_search_url(&series_title)
                    } else {
                        None
                    };
                let search_url = if g.open_mapping {
                    crate::sync_notify::bangumi_search_url(&series_title)
                } else {
                    None
                };
                bgm_results.push(SyncPlatformResult {
                    platform: SyncPlatform::Bangumi,
                    outcome: SyncOutcome::Failed {
                        target_title: series_title.clone(),
                        reason: g.bangumi_errors.join(" / "),
                        url: fallback_url,
                        open_mapping: g.open_mapping,
                        mapping_hint: g.mapping_hint,
                        search_url,
                    },
                });
            }
            // Prioritize failures and current-session watched subjects ahead of
            // backfill-only entries while preserving subject_id order within
            // each tier.
            bgm_results.sort_by_key(|r| r.outcome.display_priority());

            // Attach the sanitized diagnostic only when this group actually
            // failed, partially failed, or went unmatched. Successful and
            // already-watched records stay diagnostic-free.
            let bangumi_diagnostic = collect_bangumi_failure_reasons(
                &g.bangumi_errors,
                &bgm_results,
            )
            .map(|reason| {
                let mut diag = g.bangumi_diagnostic.unwrap_or_default();
                diag.reason = reason;
                diag.timestamp_ms = timestamp_ms;
                diag
            });

            let mut results = bgm_results;

            let trakt_outcome = g
                .trakt
                .map(|t| t.into_outcome(is_movie))
                .unwrap_or(SyncOutcome::NoOp);
            let trakt_backfill_total = trakt_outcome.backfill_count();
            if trakt_outcome.is_actionable() {
                results.push(SyncPlatformResult {
                    platform: SyncPlatform::Trakt,
                    outcome: trakt_outcome,
                });
            }

            if !results.is_empty() || (has_local_playback && playback.is_some())
            {
                items.push(SyncRecord {
                    id: next_record_id(),
                    timestamp_ms,
                    title: base_title,
                    series_title,
                    season_label,
                    watched_summary,
                    backfill_count: bgm_backfill_total
                        .max(trakt_backfill_total),
                    is_movie,
                    results,
                    bangumi_diagnostic,
                    playback,
                });
            }
        }
        items.sort_by_key(SyncRecord::display_priority);
        SyncBatchSummary {
            timestamp_ms,
            items,
        }
    }
}

/// Whether a Trakt episode is an intentional S0/E0 no-op when no usable IDs
/// are available.
fn is_s0_or_e0_episode(
    kind: etlp_sync::TraktItemKind,
    data: &PlaybackData,
) -> bool {
    kind == etlp_sync::TraktItemKind::Episode
        && (data.season_number == Some(0) || data.index == Some(0))
}

fn sync_group_key(data: &PlaybackData) -> String {
    if data.item_type.eq_ignore_ascii_case("movie") {
        format!("movie:{}:{}", data.netloc, data.item_id)
    } else {
        let series = if data.series_id.is_empty() {
            &data.item_id
        } else {
            &data.series_id
        };
        format!("tv:{}:{}:{:?}", data.netloc, series, data.season_number)
    }
}

/// Clean display title for Bangumi movie fallbacks: prefer the media server's
/// `item_name`; otherwise strip the filename suffix carried by `media_title`.
fn clean_movie_title(data: &PlaybackData) -> String {
    let item_name = data.item_name.trim();
    if !item_name.is_empty() {
        return item_name.to_owned();
    }
    let media = data.media_title.trim();
    let head = media.split('|').next().unwrap_or(media).trim();
    if head.is_empty() {
        media.to_owned()
    } else {
        head.to_owned()
    }
}

/// Best-effort Bangumi subject title lookup from the in-memory read cache
/// (prefers Chinese `name_cn`). Never issues extra network requests; falls
/// back to the media server title on cache miss.
async fn fetch_bangumi_title(
    api: &etlp_sync::BangumiApi,
    subject_id: u64,
    fallback: &str,
) -> String {
    api.cached_subject_title(subject_id)
        .await
        .unwrap_or_else(|| fallback.to_owned())
}

/// Run Trakt and Bangumi sync for one settlement batch and emit a single
/// aggregated [`crate::sync_notify::SyncBatchSummary`] to the host if present.
async fn sync_all(state: &SharedState, entries: &[SyncEntry<'_>]) {
    if entries.is_empty() {
        return;
    }
    let mut report = SyncBatchReport::default();
    for entry in entries {
        if entry.completed {
            report.record_local_playback(entry.data);
        }
    }
    sync_trakt(state, entries, &mut report).await;
    sync_bangumi(state, entries, &mut report).await;
    state.emit_sync_batch(report.into_summary());
}

/// Sync all completed entries to Trakt.tv when configured.
///
/// Reads `trakt.enabled`, `trakt.enable_host` and the effective Client ID
/// (`[trakt].client_id`, falling back to the built-in public ID) from the
/// config; silently skips when disabled, no Client ID is available, or no entry
/// matches `enable_host`. A configured `[trakt].user_name` is optional — watch
/// history is read from the authenticated account (`users/me/...`).
async fn sync_trakt(
    state: &SharedState,
    entries: &[SyncEntry<'_>],
    report: &mut SyncBatchReport,
) {
    use etlp_sync::{TraktApi, TraktHistoryItem, TraktItemKind};

    if entries.is_empty() {
        debug!("trakt: no watched entries to sync, skip");
        return;
    }

    let (
        client_id,
        client_secret,
        user_name,
        enable_host,
        allow_duplicate,
        trakt_throttle,
        trakt_proxy,
    ) = {
        let Ok(cfg) = state.config.read() else {
            warn!("trakt: config lock poisoned, skip");
            return;
        };
        if !cfg.trakt.enabled {
            debug!("trakt: disabled by master switch, skip");
            return;
        }
        // Prefer the user's own Client ID and fall back to the built-in public
        // one. A legacy `user_name` is no longer required: history lookups use
        // the authenticated account via `users/me/...`.
        let Some(client_id) = cfg.trakt.effective_client_id() else {
            debug!("trakt: no effective client_id (configured or built-in)");
            return;
        };
        (
            client_id.to_owned(),
            cfg.trakt.effective_client_secret().to_owned(),
            cfg.trakt.user_name.clone(),
            cfg.trakt.enable_host.clone(),
            cfg.trakt.allow_duplicate,
            cfg.trakt.duplicate_throttle(),
            etlp_sync::SyncProxy::new(
                cfg.dev.proxy_http.clone(),
                cfg.dev.proxy_https.clone(),
                cfg.dev.proxy_enabled,
            ),
        )
    };

    // Only report *whether* every host is enabled: the raw keyword list names
    // the user's private media-server hosts and must never reach the log.
    debug!(
        entries = entries.len(),
        enable_host_all = enable_host.trim() == ".",
        legacy_user_name = %user_name,
        "trakt: sync start"
    );

    // Skip early when nothing targets an enabled host.
    if !entries
        .iter()
        .any(|e| host_enabled(&e.data.netloc, &enable_host))
    {
        debug!("trakt: no entry matches enable_host, skipping");
        return;
    }

    let token_path = state.working_dir.join(TraktApi::TOKEN_FILE_NAME);
    let Ok(mut api) = TraktApi::new(
        &client_id,
        &client_secret,
        &user_name,
        &token_path,
        TraktApi::DEFAULT_BASE_URL,
        trakt_proxy,
    ) else {
        return;
    };

    match api.ensure_auth().await {
        Ok(true) => {}
        Ok(false) => {
            warn!(
                token_path = %token_path.display(),
                "trakt: no valid token, skipping sync (run `etlp trakt-auth` \
                 to authorize via device code or configure trakt_token.json)"
            );
            return;
        }
        Err(e) => {
            warn!("trakt auth failed: {e}");
            let reason = crate::sync_notify::classify_sync_error(&e);
            if let Some(first) = entries
                .iter()
                .find(|e| host_enabled(&e.data.netloc, &enable_host))
            {
                report.group_mut(first.data).trakt_mut().push_error(reason);
            }
            return;
        }
    }

    let mut current_items: Vec<(&PlaybackData, TraktHistoryItem)> = Vec::new();
    let mut current_guards: Vec<crate::state::SyncGuard> = Vec::new();
    let mut backfill_items: Vec<BackfillEntry> = Vec::new();
    let mut backfill_meta: Vec<(&PlaybackData, i64, Option<String>)> =
        Vec::new();
    let mut show_ids_cache: ShowIdsCache = ShowIdsCache::new();
    let mut backfilled_seasons: std::collections::HashSet<(String, i64)> =
        std::collections::HashSet::new();
    for entry in entries {
        let data = entry.data;
        if !host_enabled(&data.netloc, &enable_host) {
            continue;
        }
        let kind = if data.item_type.eq_ignore_ascii_case("movie") {
            TraktItemKind::Movie
        } else if data.item_type.eq_ignore_ascii_case("episode") {
            TraktItemKind::Episode
        } else {
            continue;
        };
        let is_movie = kind == TraktItemKind::Movie;

        let key = format!("trakt:{}:{}", data.netloc, data.item_id);
        let window = if allow_duplicate {
            trakt_throttle
        } else {
            std::time::Duration::MAX
        };

        if entry.completed {
            if let Some(guard) = state.try_begin_sync(&key, window) {
                match build_trakt_item(state, kind, data, &mut show_ids_cache)
                    .await
                {
                    Ok(Some(item)) => {
                        info!(
                            item = %data.media_title,
                            "trakt: queued watched item for history"
                        );
                        current_items.push((data, item));
                        current_guards.push(guard);
                    }
                    Ok(None) => {
                        if is_s0_or_e0_episode(kind, data) {
                            debug!(
                                item = %data.media_title,
                                "trakt: S0/E0 special has no usable ids, skip"
                            );
                        } else {
                            report.group_mut(data).trakt_mut().push_error(
                                crate::sync_notify::REASON_TRAKT_UNMATCHED,
                            );
                        }
                    }
                    Err(reason) => {
                        report.group_mut(data).trakt_mut().push_error(reason);
                    }
                }
            } else {
                debug!(item = %data.media_title, "trakt: throttled, current skip");
            }
        } else {
            match build_trakt_item(state, kind, data, &mut show_ids_cache).await
            {
                Ok(Some(mut item)) => {
                    if item.episode.is_none() && item.ids.trakt.is_none() {
                        item.ids.trakt =
                            api.resolve_trakt_id(kind, &item.ids).await;
                    }
                    let progress = entry.progress.max(1.0);
                    if let Some(reason) = scrobble_stop_with_fallback(
                        state,
                        &api,
                        data,
                        &item,
                        progress,
                        &mut show_ids_cache,
                    )
                    .await
                    {
                        let url = cached_trakt_direct_url(
                            state,
                            data,
                            &item,
                            &show_ids_cache,
                            is_movie,
                        );
                        let tg = report.group_mut(data).trakt_mut();
                        tg.push_error(reason);
                        if tg.url.is_none() {
                            tg.url = url;
                        }
                    }
                }
                Ok(None) => {
                    // Below the completion threshold, an item lacking usable
                    // provider IDs is an intentional no-op, not a sync failure.
                    debug!(
                        item = %data.media_title,
                        "trakt: no usable ids, skip below completion threshold"
                    );
                }
                Err(reason) => {
                    report.group_mut(data).trakt_mut().push_error(reason);
                }
            }
        }

        if kind == TraktItemKind::Episode {
            backfill_trakt_episodes(
                state,
                &api,
                data,
                &mut backfilled_seasons,
                &mut show_ids_cache,
                &mut backfill_items,
                &mut backfill_meta,
                report,
            )
            .await;
        }
    }

    retain_backfill_not_in_current(
        &mut backfill_items,
        &mut backfill_meta,
        &current_items,
    );

    debug!(
        current = current_items.len(),
        backfill = backfill_items.len(),
        "trakt: built history items"
    );

    let cur_outcome = add_history_with_fallback_tracked(
        state,
        &api,
        &current_items,
        &mut show_ids_cache,
    )
    .await;
    for (idx, ((data, item), guard)) in
        current_items.iter().zip(current_guards).enumerate()
    {
        let is_movie = data.item_type.eq_ignore_ascii_case("movie");
        let need_url = report.group_mut(data).trakt_mut().url.is_none();
        let resolved_url = if need_url {
            if cur_outcome.primary_err.is_none()
                && cur_outcome.succeeded_indices.contains(&idx)
            {
                trakt_item_url(
                    state,
                    &api,
                    data,
                    item,
                    &mut show_ids_cache,
                    is_movie,
                )
                .await
            } else {
                // Upstream request failed, timed out on retry, or item was
                // unmatched; avoid issuing extra lookups and reuse cache only.
                cached_trakt_direct_url(
                    state,
                    data,
                    item,
                    &show_ids_cache,
                    is_movie,
                )
            }
        } else {
            None
        };
        let tg = report.group_mut(data).trakt_mut();
        if tg.url.is_none() {
            tg.url = resolved_url;
        }
        if let Some(reason) = cur_outcome.primary_err {
            tg.push_error(reason);
            continue;
        }
        if cur_outcome.succeeded_indices.contains(&idx) {
            guard.commit();
            if is_movie {
                tg.movie_ok = true;
            } else if let Some(ep_idx) = data.index {
                tg.current_eps.push(ep_idx);
            }
        }
        if let Some(&reason) = cur_outcome.retry_errors.get(&idx) {
            tg.push_error(reason);
        } else if outcome_marks_unmatched(&cur_outcome, idx) {
            tg.unmatched = true;
        }
    }

    let bf_outcome = if let Some(reason) = cur_outcome.primary_err {
        HistoryBatchOutcome {
            primary_err: Some(reason),
            ..HistoryBatchOutcome::default()
        }
    } else {
        add_backfill_history_with_fallback_tracked(&api, &backfill_items).await
    };
    for (idx, (data, ep_idx, url)) in backfill_meta.into_iter().enumerate() {
        let tg = report.group_mut(data).trakt_mut();
        if tg.url.is_none() {
            tg.url = url;
        }
        if let Some(reason) = bf_outcome.primary_err {
            tg.push_error(reason);
            continue;
        }
        if bf_outcome.succeeded_indices.contains(&idx) {
            tg.backfill_eps.push(ep_idx);
        }
        if let Some(&reason) = bf_outcome.retry_errors.get(&idx) {
            tg.push_error(reason);
        } else if outcome_marks_unmatched(&bf_outcome, idx) {
            tg.unmatched = true;
        }
    }
}

/// Minimum watched percentage for the current episode to be marked watched on
/// Bangumi.
///
/// Sync all completed entries to Bangumi (bgm.tv) when configured.
///
/// Reads `[bangumi]` from the config. Silently skips when disabled,
/// `access_token` is empty, or the media-server host does not match any
/// `enable_host` keyword.
/// The subject ID comes from `provider_ids["Bangumi"]`; when that is absent and
/// `title_search_fallback` is enabled, it is resolved by searching bgm by title
/// and walking the sequel chain to the season given by `season_number`. The
/// episode is matched by air date (`premiere_date`) with `index` as fallback.
/// When the token is rejected, the bgm.tv token page is opened so the user can
/// regenerate it.
async fn sync_bangumi(
    state: &SharedState,
    entries: &[SyncEntry<'_>],
    report: &mut SyncBatchReport,
) {
    sync_bangumi_with_base_urls(
        state,
        entries,
        report,
        etlp_sync::BangumiApi::DEFAULT_BASE_URL,
        etlp_sync::TmdbClient::DEFAULT_BASE_URL,
    )
    .await;
}

async fn sync_bangumi_with_base_urls(
    state: &SharedState,
    entries: &[SyncEntry<'_>],
    report: &mut SyncBatchReport,
    bgm_base_url: &str,
    tmdb_base_url: &str,
) {
    use etlp_sync::{
        BangumiApi, MovieSyncOutcome, SubjectCache, SyncError,
        sync_movie_subject_outcome,
    };

    if entries.is_empty() {
        return;
    }

    let (
        username,
        access_token,
        private,
        enable_host,
        genres,
        title_fallback,
        subject_map,
        mark_watching,
        auto_mark_subject_watched,
        history_follow,
        bangumi_allow_dup,
        bangumi_throttle,
        date_preference,
        tmdb_api_key,
        sync_proxy,
        bgm_read_cache,
    ) = {
        let Ok(cfg) = state.config.read() else {
            return;
        };
        if !cfg.bangumi.enabled {
            debug!("bangumi: disabled by master switch, skip");
            return;
        }
        if cfg.bangumi.access_token.is_empty() {
            return;
        }
        (
            cfg.bangumi.username.clone(),
            cfg.bangumi.access_token.clone(),
            cfg.bangumi.private,
            cfg.bangumi.enable_host.clone(),
            cfg.bangumi.genres.clone(),
            cfg.bangumi.title_search_fallback,
            cfg.bangumi.subject_map.clone(),
            cfg.bangumi.mark_watching,
            cfg.bangumi.auto_mark_subject_watched,
            cfg.bangumi.history_follow_media_server,
            cfg.bangumi.allow_duplicate,
            cfg.bangumi.duplicate_throttle(),
            cfg.bangumi.date_preference,
            cfg.tmdb.effective_api_key().to_owned(),
            etlp_sync::SyncProxy::new(
                cfg.dev.proxy_http.clone(),
                cfg.dev.proxy_https.clone(),
                cfg.dev.proxy_enabled,
            ),
            // Lock order: config -> bgm_read_cache so credentials and cache
            // handle are always observed as a matching pair.
            state.bgm_read_cache(),
        )
    };
    // User-pinned subject mappings take priority over auto-resolution.
    let mappings = etlp_sync::parse_mappings(&subject_map);

    // `[bangumi]` keys reported inside failure diagnostics.
    let diag_cfg = BangumiDiagConfig {
        date_preference: date_preference.as_str(),
        genres: genres.clone(),
        title_search_fallback: title_fallback,
        history_follow_media_server: history_follow,
    };

    // Only report *whether* every host is enabled: the raw keyword list names
    // the user's private media-server hosts and must never reach the log.
    debug!(
        entries = entries.len(),
        enable_host_all = enable_host.trim() == ".",
        username = %username,
        private,
        title_fallback,
        "bangumi: sync start"
    );

    // Skip early when no completed entry targets an enabled host.
    if !entries
        .iter()
        .any(|e| host_enabled(&e.data.netloc, &enable_host))
    {
        debug!("bangumi: no entry matches enable_host, skipping");
        return;
    }

    let Ok(api) = BangumiApi::new(
        &username,
        &access_token,
        private,
        bgm_base_url,
        bgm_read_cache,
        sync_proxy.clone(),
    ) else {
        return;
    };

    // Validate the token once. On rejection, open the regeneration page so the
    // user can mint a fresh token instead of the sync silently failing.
    if let Err(e) = api.verify_token().await {
        if matches!(e, SyncError::Unauthorized) {
            warn!("bangumi: access token rejected; opening token page");
            let _ = crate::platform::open_url(BangumiApi::TOKEN_PAGE_URL);
        } else {
            warn!("bangumi: token verification failed: {e}");
        }
        let reason = crate::sync_notify::classify_sync_error(&e);
        if let Some(first) = entries
            .iter()
            .find(|e| host_enabled(&e.data.netloc, &enable_host))
        {
            let group = report.group_mut(first.data);
            let diag = build_bangumi_diagnostic(first.data, &diag_cfg);
            group.seed_bangumi_diagnostic(&diag);
            group.push_bangumi_error(reason);
        }
        return;
    }

    let bangumi_cache_dir =
        crate::platform::cache_subdir_in(&state.working_dir, "bangumi");
    let _ = std::fs::create_dir_all(&bangumi_cache_dir);
    let cache_path = bangumi_cache_dir.join(BangumiApi::SUBJECT_CACHE_FILE);
    let mut cache = SubjectCache::load(&cache_path);

    // TMDB client used to look up episode air dates when Emby does not supply
    // PremiereDate. Constructed once and shared across all entries in this pass.
    let Ok(tmdb) =
        etlp_sync::TmdbClient::new(&tmdb_api_key, tmdb_base_url, sync_proxy)
    else {
        warn!("bangumi: failed to build TMDB client, air-date lookup disabled");
        return;
    };

    // Cache for series-level provider IDs fetched from Emby (keyed by
    // series_id). Emby stores the TMDB *series* id on the series item, not on
    // individual episode items, so a direct lookup of the episode's
    // ProviderIds["Tmdb"] returns an episode-specific id that never matches a
    // user mapping written with the series TMDB id. Fetching the series item
    // once — the same approach Trakt uses — gives us the correct series ids.
    let mut series_provider_cache: std::collections::HashMap<
        String,
        std::collections::BTreeMap<String, String>,
    > = std::collections::HashMap::new();

    // Cache for the series-level `PremiereDate` read from the Emby/Jellyfin
    // series item (keyed by series_id). This is the show's first air date, used
    // as the Bangumi search floor; reading it from the series item is robust
    // even when season 1 is not in the library. Cached once per series.
    let mut series_premiere_cache: std::collections::HashMap<
        String,
        Option<String>,
    > = std::collections::HashMap::new();
    let mut series_lookup_errors: std::collections::HashMap<
        String,
        &'static str,
    > = std::collections::HashMap::new();

    // In-pass scrape cache: search results and subject details are reused
    // across all entries in this sync call to avoid redundant HTTP requests.
    let mut scrape_cache = etlp_sync::bangumi_web::ScrapeCache::default();
    let mut seen_seasons: std::collections::HashSet<String> =
        std::collections::HashSet::new();

    for entry in entries {
        let data = entry.data;
        if !host_enabled(&data.netloc, &enable_host) {
            continue;
        }

        let is_movie = data.item_type.eq_ignore_ascii_case("movie");

        // ── Movie path ─────────────────────────────────────────────────────
        // Movies have no season/episode structure on BGM: resolve the subject,
        // mark it Watching (first-screen activity wake-up), then mark all main episodes
        // Watched in one batch. No backfill needed — a movie is a single unit.
        if is_movie {
            // Seed the sanitized diagnostic for this entry. It is only emitted
            // on the resulting record when the group fails, partially fails, or
            // goes unmatched, so successful syncs carry no diagnostic at all.
            let mut diag = build_bangumi_diagnostic(data, &diag_cfg);
            report.group_mut(data).seed_bangumi_diagnostic(&diag);
            let movie_title = clean_movie_title(data);
            if !entry.completed {
                info!(
                    item = %data.media_title,
                    progress = entry.progress as i64,
                    threshold = data.completion_percent as i64,
                    "bangumi: progress below completion threshold, \
                     current episode not marked"
                );
                continue;
            }
            let key = format!("bangumi:{}:{}", data.netloc, data.item_id);
            let bangumi_window = if bangumi_allow_dup {
                bangumi_throttle
            } else {
                std::time::Duration::MAX
            };
            let Some(sync_guard) = state.try_begin_sync(&key, bangumi_window)
            else {
                debug!(item = %data.media_title, "bangumi: throttled, skip");
                continue;
            };
            let unmatched_key =
                format!("bangumi:movie:{}:{}", data.netloc, data.item_id);
            if state.is_bangumi_unmatched(&unmatched_key) {
                debug!(
                    item = %data.media_title,
                    "bangumi: movie recently unmatched, skip"
                );
                continue;
            }
            let series_provider_ids = std::collections::BTreeMap::new();
            let tmdb_errs_before = tmdb.transient_error_count();
            let movie_outcome = resolve_bangumi_subject(
                &api,
                &tmdb,
                data,
                0, // 0 dummy — not used in the movie branch
                data.premiere_date.clone(),
                None, // movie path has no S01E01 floor
                title_fallback,
                date_preference,
                &genres,
                &mappings,
                &series_provider_ids,
                &mut cache,
                &cache_path,
                &mut scrape_cache,
                &mut diag,
            )
            .await;
            report.group_mut(data).store_bangumi_diagnostic(&diag);
            let t = match movie_outcome {
                Ok(ResolveBangumiOutcome::Matched(t)) => t,
                Ok(ResolveBangumiOutcome::Unmatched) => {
                    if tmdb.transient_error_count() == tmdb_errs_before {
                        state.mark_bangumi_unmatched(&unmatched_key);
                    }
                    report
                        .group_mut(data)
                        .push_bangumi_unmatched(&data.provider_ids, None);
                    continue;
                }
                Ok(ResolveBangumiOutcome::Skipped) => continue,
                Err(e) => {
                    report
                        .group_mut(data)
                        .record_bangumi_resolve_error(
                            &api,
                            &e,
                            &data.provider_ids,
                            None,
                        )
                        .await;
                    continue;
                }
            };
            match sync_movie_subject_outcome(&api, t.subject_id).await {
                Ok(MovieSyncOutcome::Marked(ids)) => {
                    sync_guard.commit();
                    info!(
                        "bangumi: movie marked {} episode(s) for subject {}",
                        ids.len(),
                        t.subject_id
                    );
                    if !ids.is_empty() {
                        let resolved_title = fetch_bangumi_title(
                            &api,
                            t.subject_id,
                            &movie_title,
                        )
                        .await;
                        let sr = report
                            .group_mut(data)
                            .bangumi_subject_mut(t.subject_id);
                        sr.target_title = resolved_title;
                        sr.movie_ok = true;
                    }
                    if auto_mark_subject_watched
                        && let Err(e) =
                            api.maybe_mark_subject_watched(t.subject_id).await
                    {
                        warn!(
                            "bangumi: Stage7 check failed for \
                             movie subject {}: {e}",
                            t.subject_id
                        );
                        let reason =
                            crate::sync_notify::classify_sync_error(&e);
                        report
                            .group_mut(data)
                            .record_bangumi_subject_error(
                                &api,
                                t.subject_id,
                                &movie_title,
                                reason,
                                &data.provider_ids,
                                None,
                            )
                            .await;
                    }
                }
                Ok(MovieSyncOutcome::AlreadyWatched) => {
                    sync_guard.commit();
                    let resolved_title =
                        fetch_bangumi_title(&api, t.subject_id, &movie_title)
                            .await;
                    let sr = report
                        .group_mut(data)
                        .bangumi_subject_mut(t.subject_id);
                    sr.target_title = resolved_title;
                    sr.movie_already_watched = true;
                }
                Ok(MovieSyncOutcome::NoMainEpisodes) => {
                    sync_guard.commit();
                    info!(
                        "bangumi: movie subject {} has no main episodes",
                        t.subject_id
                    );
                }
                Err(e) => {
                    warn!(
                        "bangumi movie sync error for subject {}: {e}",
                        t.subject_id
                    );
                    let reason = crate::sync_notify::classify_sync_error(&e);
                    report
                        .group_mut(data)
                        .record_bangumi_subject_error(
                            &api,
                            t.subject_id,
                            &movie_title,
                            reason,
                            &data.provider_ids,
                            None,
                        )
                        .await;
                }
            }
            continue;
        }

        // ── TV episode path ────────────────────────────────────────────────
        let ep_index: i64 = {
            let Some(idx) = data.index else {
                debug!(item = %data.media_title, "bangumi: no episode index, skip");
                continue;
            };
            if u32::try_from(idx).is_err() {
                continue;
            }
            idx
        };

        // De-duplicate per (netloc, series, season) so binge playlists or
        // multi-episode sessions are pre-aggregated and marked in single PATCH calls.
        let season_key = format!(
            "{}:{}:{:?}",
            data.netloc,
            if data.series_id.is_empty() {
                &data.item_id
            } else {
                &data.series_id
            },
            data.season_number
        );
        if !seen_seasons.insert(season_key) {
            continue;
        }

        // Seed the sanitized diagnostic for this season. It is only stored once
        // the season is actually processed — a later episode of the same season
        // `continue`s above, so it can never overwrite the enriched snapshot
        // (episodes, TMDB id, series premiere) written by the first pass.
        let mut diag = build_bangumi_diagnostic(data, &diag_cfg);
        report.group_mut(data).seed_bangumi_diagnostic(&diag);

        // Collect all completed entries belonging to this season in this session.
        let season_entries: Vec<&SyncEntry<'_>> = entries
            .iter()
            .filter(|e| {
                let d = e.data;
                !d.item_type.eq_ignore_ascii_case("movie")
                    && d.netloc == data.netloc
                    && (if data.series_id.is_empty() {
                        d.item_id == data.item_id
                    } else {
                        d.series_id == data.series_id
                    })
                    && d.season_number == data.season_number
            })
            .collect();

        let mut season_completed: Vec<(&PlaybackData, i64)> = Vec::new();
        let mut season_completed_guards: std::collections::HashMap<
            i64,
            Vec<crate::state::SyncGuard>,
        > = std::collections::HashMap::new();
        for e in &season_entries {
            let d = e.data;
            let Some(idx) = d.index else {
                continue;
            };
            if idx <= 0 || u32::try_from(idx).is_err() {
                continue;
            }
            let key = format!("bangumi:{}:{}", d.netloc, d.item_id);
            let bangumi_window = if bangumi_allow_dup {
                bangumi_throttle
            } else {
                std::time::Duration::MAX
            };
            if !e.completed {
                info!(
                    item = %d.media_title,
                    progress = e.progress as i64,
                    threshold = d.completion_percent as i64,
                    "bangumi: progress below completion threshold, \
                     current episode not marked"
                );
            } else if let Some(guard) =
                state.try_begin_sync(&key, bangumi_window)
            {
                season_completed.push((d, idx));
                season_completed_guards.entry(idx).or_default().push(guard);
            } else {
                debug!(item = %d.media_title, "bangumi: throttled, skip");
            }
        }

        // Choose the highest-index completed episode as the anchor for backfill query.
        let (anchor_data, anchor_ep_index) = season_completed
            .iter()
            .max_by_key(|(_, idx)| *idx)
            .copied()
            .unwrap_or((data, ep_index));

        // Collect every episode the media server reports finished (the current
        // one plus earlier played ones). Earlier played episodes are backfilled
        // even when the current episode did not reach the completion threshold;
        // the current episode itself is only included via `season_completed`.
        let (backfill, same_day_ranks) =
            emby_played_backfill(state, anchor_data).await;

        let mut pending: std::collections::BTreeMap<i64, Option<String>> =
            backfill
                .iter()
                .filter(|p| p.index != anchor_ep_index)
                .map(|p| (p.index, p.premiere_date.clone()))
                .collect();
        for (d, idx) in &season_completed {
            let _ = pending.insert(*idx, d.premiere_date.clone());
        }

        // Nothing to mark and "mark as watching" is disabled: skip before
        // querying series metadata, TMDB, or Bangumi subject search.
        if pending.is_empty() && !mark_watching {
            info!(
                item = %data.media_title,
                progress = entry.progress as i64,
                "bangumi: skipped watching mark (disabled by config)"
            );
            continue;
        }

        // Fetch series-level provider IDs so user mappings keyed on the
        // TMDB/TVDB *series* id (e.g. `tmdb:79481`) match correctly. Episode
        // items in Emby carry episode-specific provider ids, not the series id.
        // Also needed when title_fallback is on: the TMDB series id drives
        // air-date lookups and alternate-title fetches used by the web fallback.
        // `media_server_series_premiere` is the series' first air date read from
        // the Emby/Jellyfin series item (same request as the provider ids).
        // Non-Emby servers leave it `None` and fall back to TMDB downstream.
        let (
            series_provider_ids,
            media_server_series_premiere,
            series_lookup_err,
        ) = if (!mappings.is_empty() || title_fallback)
            && !data.series_id.is_empty()
            && data.server.is_emby_like()
        {
            if let (Some(ids), Some(prem)) = (
                series_provider_cache.get(&data.series_id),
                series_premiere_cache.get(&data.series_id),
            ) {
                (
                    ids.clone(),
                    prem.clone(),
                    series_lookup_errors.get(&data.series_id).copied(),
                )
            } else {
                let emby =
                    EmbyClient::from_playback_data(state.http_client(), data);
                let (ids, prem, err_reason) = match emby
                    .item(&data.series_id)
                    .await
                {
                    Ok(item) => {
                        let prem = item.premiere_date.filter(|d| !d.is_empty());
                        (item.provider_ids, prem, None)
                    }
                    Err(e) => {
                        let reason =
                            crate::sync_notify::classify_media_server_error(&e);
                        warn!(
                            series_id = %data.series_id,
                            reason,
                            "bangumi: Emby series lookup failed: {e}"
                        );
                        (std::collections::BTreeMap::new(), None, Some(reason))
                    }
                };
                series_provider_cache
                    .insert(data.series_id.clone(), ids.clone());
                series_premiere_cache
                    .insert(data.series_id.clone(), prem.clone());
                if let Some(reason) = err_reason {
                    series_lookup_errors.insert(data.series_id.clone(), reason);
                }
                (ids, prem, err_reason)
            }
        } else {
            (std::collections::BTreeMap::new(), None, None)
        };

        // Enrich the diagnostic with the series-level metadata resolved above:
        // the series TMDB id (series ids win over episode-level ones) and the
        // media server's series premiere date.
        if let Some(tmdb_id) = series_provider_ids
            .get("Tmdb")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
        {
            diag.tmdb_id = Some(tmdb_id.to_owned());
        }
        if let Some(premiere) = media_server_series_premiere
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            diag.emby_series_premiere = Some(premiere.to_owned());
        }
        // Every episode number this group is about to mark belongs in the
        // diagnostic's episode list.
        for ep in pending.keys() {
            push_diag_episode(&mut diag, *ep);
        }
        report.group_mut(data).store_bangumi_diagnostic(&diag);

        let tv_unmatched_key = |ep: i64| {
            let series = if data.series_id.is_empty() {
                &data.item_id
            } else {
                &data.series_id
            };
            format!(
                "bangumi:tv:{}:{series}:{:?}:{ep}",
                data.netloc, data.season_number
            )
        };

        // Keep watching-only misses isolated from completed/backfill keys so a
        // silent below-threshold exit never suppresses the first completed
        // episode's `Unmatched` report and `open_mapping` badge.
        let watching_unmatched_key = |ep: i64| {
            let series = if data.series_id.is_empty() {
                &data.item_id
            } else {
                &data.series_id
            };
            format!(
                "bangumi:watching:{}:{series}:{:?}:{ep}",
                data.netloc, data.season_number
            )
        };

        // Nothing to mark: register the subject as "watching" (enabled above).
        if pending.is_empty() {
            let watching_key = watching_unmatched_key(ep_index);
            let completed_key = tv_unmatched_key(ep_index);
            if state.is_bangumi_unmatched(&watching_key)
                || state.is_bangumi_unmatched(&completed_key)
            {
                debug!(
                    item = %data.media_title,
                    "bangumi: watching-only episode recently unmatched, skip"
                );
                continue;
            }
            let tmdb_errs_before = tmdb.transient_error_count();
            let watching_outcome = resolve_bangumi_subject(
                &api,
                &tmdb,
                data,
                ep_index,
                data.premiere_date.clone(),
                media_server_series_premiere.clone(),
                title_fallback,
                date_preference,
                &genres,
                &mappings,
                &series_provider_ids,
                &mut cache,
                &cache_path,
                &mut scrape_cache,
                &mut diag,
            )
            .await;
            report.group_mut(data).store_bangumi_diagnostic(&diag);
            match watching_outcome {
                Ok(ResolveBangumiOutcome::Matched(t)) => {
                    match api.ensure_collected_watching(t.subject_id).await {
                        Ok(()) => info!(
                            "bangumi: subject {} marked watching ({}%)",
                            t.subject_id, entry.progress as i64
                        ),
                        Err(e) => {
                            warn!(
                                "bangumi watching mark failed for {}: {e}",
                                t.subject_id
                            );
                            let fallback = crate::sync_notify::media_base_title(
                                &data.series_name,
                                &data.media_title,
                            );
                            let reason =
                                crate::sync_notify::classify_sync_error(&e);
                            report
                                .group_mut(data)
                                .record_bangumi_subject_error(
                                    &api,
                                    t.subject_id,
                                    &fallback,
                                    reason,
                                    &series_provider_ids,
                                    data.season_number,
                                )
                                .await;
                        }
                    }
                }
                Ok(ResolveBangumiOutcome::Unmatched) => {
                    if let Some(reason) = series_lookup_err {
                        report.group_mut(data).push_bangumi_error(reason);
                    } else {
                        // Below watched threshold with no pending backfill:
                        // keep unmatched quiet (aligned with Trakt NoOp) and
                        // only suppress repeated watching-only probes.
                        if tmdb.transient_error_count() == tmdb_errs_before {
                            state.mark_bangumi_unmatched(&watching_key);
                        }
                        debug!(
                            item = %data.media_title,
                            "bangumi: below threshold watching-only unmatched, skip"
                        );
                    }
                }
                Ok(ResolveBangumiOutcome::Skipped) => {
                    if let Some(reason) = series_lookup_err {
                        report.group_mut(data).push_bangumi_error(reason);
                    }
                }
                Err(e) => {
                    report
                        .group_mut(data)
                        .record_bangumi_resolve_error(
                            &api,
                            &e,
                            &series_provider_ids,
                            data.season_number,
                        )
                        .await;
                }
            }
            continue;
        }

        let mut touched: std::collections::HashSet<u64> =
            std::collections::HashSet::new();
        let season_completed_indices: std::collections::HashSet<i64> =
            season_completed.iter().map(|(_, idx)| *idx).collect();
        // Safety bound: a season never splits into this many BGM collections.
        const MAX_COLLECTIONS: usize = 64;

        let s_u32 = data
            .season_number
            .and_then(|s| u32::try_from(s).ok())
            .unwrap_or(1);
        let tmdb_series_id: Option<u64> = series_provider_ids
            .get("Tmdb")
            .filter(|v| !v.is_empty())
            .and_then(|v| v.parse::<u64>().ok());

        // Phase 1 — anchor episode's collection.
        if anchor_ep_index > 0 {
            let phase1_key = tv_unmatched_key(anchor_ep_index);
            let phase1_target = if state.is_bangumi_unmatched(&phase1_key) {
                debug!(
                    item = %anchor_data.media_title,
                    ep = anchor_ep_index,
                    "bangumi: Phase 1 episode recently unmatched, skip"
                );
                None
            } else {
                let tmdb_errs_before = tmdb.transient_error_count();
                let anchor_outcome = resolve_bangumi_subject(
                    &api,
                    &tmdb,
                    anchor_data,
                    anchor_ep_index,
                    anchor_data.premiere_date.clone(),
                    media_server_series_premiere.clone(),
                    title_fallback,
                    date_preference,
                    &genres,
                    &mappings,
                    &series_provider_ids,
                    &mut cache,
                    &cache_path,
                    &mut scrape_cache,
                    &mut diag,
                )
                .await;
                report
                    .group_mut(anchor_data)
                    .store_bangumi_diagnostic(&diag);
                match anchor_outcome {
                    Ok(ResolveBangumiOutcome::Matched(t)) => Some(t),
                    Ok(ResolveBangumiOutcome::Unmatched) => {
                        if let Some(reason) = series_lookup_err {
                            report
                                .group_mut(anchor_data)
                                .push_bangumi_error(reason);
                        } else {
                            if tmdb.transient_error_count() == tmdb_errs_before
                            {
                                state.mark_bangumi_unmatched(&phase1_key);
                            }
                            report
                                .group_mut(anchor_data)
                                .push_bangumi_unmatched(
                                    &series_provider_ids,
                                    anchor_data.season_number,
                                );
                        }
                        None
                    }
                    Ok(ResolveBangumiOutcome::Skipped) => {
                        if let Some(reason) = series_lookup_err {
                            report
                                .group_mut(anchor_data)
                                .push_bangumi_error(reason);
                        }
                        None
                    }
                    Err(e) => {
                        report
                            .group_mut(anchor_data)
                            .record_bangumi_resolve_error(
                                &api,
                                &e,
                                &series_provider_ids,
                                anchor_data.season_number,
                            )
                            .await;
                        // Transient API error: abort this season instead of
                        // re-hammering the failing search endpoint in Phase 2.
                        continue;
                    }
                }
            };
            if let Some(t) = phase1_target {
                let bf_res = process_backfill_collection(
                    &api,
                    &tmdb,
                    tmdb_series_id,
                    s_u32,
                    t.subject_id,
                    t.ep_offset,
                    date_preference,
                    &same_day_ranks,
                    &mut pending,
                    &mut touched,
                )
                .await;
                for &idx in &bf_res.consumed_indices {
                    if let Some(guards) = season_completed_guards.remove(&idx) {
                        for guard in guards {
                            guard.commit();
                        }
                    }
                }
                let already_watched_current: Vec<i64> = bf_res
                    .consumed_indices
                    .iter()
                    .copied()
                    .filter(|idx| {
                        season_completed_indices.contains(idx)
                            && !bf_res.marked_indices.contains(idx)
                    })
                    .collect();
                if !bf_res.marked_indices.is_empty()
                    || !already_watched_current.is_empty()
                {
                    let fallback = crate::sync_notify::media_base_title(
                        &anchor_data.series_name,
                        &anchor_data.media_title,
                    );
                    let title =
                        fetch_bangumi_title(&api, t.subject_id, &fallback)
                            .await;
                    let sr = report
                        .group_mut(anchor_data)
                        .bangumi_subject_mut(t.subject_id);
                    sr.target_title = title;
                    for idx in bf_res.marked_indices {
                        if season_completed_indices.contains(&idx) {
                            sr.current_eps.push(idx);
                        } else {
                            sr.backfill_eps.push(idx);
                        }
                    }
                    sr.already_watched_eps.extend(already_watched_current);
                }
                if let Some(reason) = bf_res.error {
                    let fallback = crate::sync_notify::media_base_title(
                        &anchor_data.series_name,
                        &anchor_data.media_title,
                    );
                    report
                        .group_mut(anchor_data)
                        .record_bangumi_subject_error(
                            &api,
                            t.subject_id,
                            &fallback,
                            reason,
                            &series_provider_ids,
                            anchor_data.season_number,
                        )
                        .await;
                }
                // If no episode belonged to the anchor collection (e.g. only
                // earlier split-arc episodes were pending) and the current
                // episode was not completed, still register the anchor subject
                // as watching when `mark_watching` is enabled.
                if bf_res.consumed_indices.is_empty()
                    && season_completed.is_empty()
                    && mark_watching
                {
                    match api.ensure_collected_watching(t.subject_id).await {
                        Ok(()) => info!(
                            "bangumi: subject {} marked watching ({}%)",
                            t.subject_id, entry.progress as i64
                        ),
                        Err(e) => {
                            warn!(
                                "bangumi watching mark failed for {}: {e}",
                                t.subject_id
                            );
                            let fallback = crate::sync_notify::media_base_title(
                                &anchor_data.series_name,
                                &anchor_data.media_title,
                            );
                            let reason =
                                crate::sync_notify::classify_sync_error(&e);
                            report
                                .group_mut(anchor_data)
                                .record_bangumi_subject_error(
                                    &api,
                                    t.subject_id,
                                    &fallback,
                                    reason,
                                    &series_provider_ids,
                                    anchor_data.season_number,
                                )
                                .await;
                        }
                    }
                }
            }
        }

        // Phase 2 — remaining collections (for split arcs or backfilled history).
        for _ in 0..MAX_COLLECTIONS {
            let Some(rem_index) = next_phase2_anchor(
                &pending,
                history_follow,
                &season_completed_indices,
            ) else {
                break;
            };
            let phase2_key = tv_unmatched_key(rem_index);
            if state.is_bangumi_unmatched(&phase2_key) {
                debug!(
                    item = %anchor_data.media_title,
                    ep = rem_index,
                    "bangumi: Phase 2 episode recently unmatched, skip"
                );
                let _ = pending.remove(&rem_index);
                continue;
            }
            let rem_date = pending.get(&rem_index).cloned().flatten();
            let tmdb_errs_before = tmdb.transient_error_count();
            let rem_outcome = resolve_bangumi_subject(
                &api,
                &tmdb,
                anchor_data,
                rem_index,
                rem_date,
                media_server_series_premiere.clone(),
                title_fallback,
                date_preference,
                &genres,
                &mappings,
                &series_provider_ids,
                &mut cache,
                &cache_path,
                &mut scrape_cache,
                &mut diag,
            )
            .await;
            report
                .group_mut(anchor_data)
                .store_bangumi_diagnostic(&diag);
            let t = match rem_outcome {
                Ok(ResolveBangumiOutcome::Matched(t)) => t,
                Ok(ResolveBangumiOutcome::Unmatched) => {
                    if let Some(reason) = series_lookup_err {
                        report
                            .group_mut(anchor_data)
                            .push_bangumi_error(reason);
                    } else {
                        if tmdb.transient_error_count() == tmdb_errs_before {
                            state.mark_bangumi_unmatched(&phase2_key);
                        }
                        report.group_mut(anchor_data).push_bangumi_unmatched(
                            &series_provider_ids,
                            anchor_data.season_number,
                        );
                    }
                    let _ = pending.remove(&rem_index);
                    continue;
                }
                Ok(ResolveBangumiOutcome::Skipped) => {
                    if let Some(reason) = series_lookup_err {
                        report
                            .group_mut(anchor_data)
                            .push_bangumi_error(reason);
                    }
                    let _ = pending.remove(&rem_index);
                    continue;
                }
                Err(e) => {
                    report
                        .group_mut(anchor_data)
                        .record_bangumi_resolve_error(
                            &api,
                            &e,
                            &series_provider_ids,
                            anchor_data.season_number,
                        )
                        .await;
                    // Transient API error: stop Phase 2 immediately so
                    // remaining episodes do not repeat failing requests.
                    break;
                }
            };
            let bf_res = process_backfill_collection(
                &api,
                &tmdb,
                tmdb_series_id,
                s_u32,
                t.subject_id,
                t.ep_offset,
                date_preference,
                &same_day_ranks,
                &mut pending,
                &mut touched,
            )
            .await;
            for &idx in &bf_res.consumed_indices {
                if let Some(guards) = season_completed_guards.remove(&idx) {
                    for guard in guards {
                        guard.commit();
                    }
                }
            }
            let already_watched_current: Vec<i64> = bf_res
                .consumed_indices
                .iter()
                .copied()
                .filter(|idx| {
                    season_completed_indices.contains(idx)
                        && !bf_res.marked_indices.contains(idx)
                })
                .collect();
            if !bf_res.marked_indices.is_empty()
                || !already_watched_current.is_empty()
            {
                let fallback = crate::sync_notify::media_base_title(
                    &anchor_data.series_name,
                    &anchor_data.media_title,
                );
                let title =
                    fetch_bangumi_title(&api, t.subject_id, &fallback).await;
                let sr = report
                    .group_mut(anchor_data)
                    .bangumi_subject_mut(t.subject_id);
                sr.target_title = title;
                for idx in bf_res.marked_indices {
                    if season_completed_indices.contains(&idx) {
                        sr.current_eps.push(idx);
                    } else {
                        sr.backfill_eps.push(idx);
                    }
                }
                sr.already_watched_eps.extend(already_watched_current);
            }
            if let Some(reason) = bf_res.error {
                let fallback = crate::sync_notify::media_base_title(
                    &anchor_data.series_name,
                    &anchor_data.media_title,
                );
                report
                    .group_mut(anchor_data)
                    .record_bangumi_subject_error(
                        &api,
                        t.subject_id,
                        &fallback,
                        reason,
                        &series_provider_ids,
                        anchor_data.season_number,
                    )
                    .await;
            }
            if pending.contains_key(&rem_index) {
                let _ = pending.remove(&rem_index);
            }
        }

        // Stage 7: auto-upgrade each touched subject to Watched when complete.
        if auto_mark_subject_watched {
            for subject_id in &touched {
                if let Err(e) =
                    api.maybe_mark_subject_watched(*subject_id).await
                {
                    warn!(
                        "bangumi: Stage7 check failed for subject \
                         {subject_id}: {e}"
                    );
                    let fallback = crate::sync_notify::media_base_title(
                        &anchor_data.series_name,
                        &anchor_data.media_title,
                    );
                    let reason = crate::sync_notify::classify_sync_error(&e);
                    report
                        .group_mut(anchor_data)
                        .record_bangumi_subject_error(
                            &api,
                            *subject_id,
                            &fallback,
                            reason,
                            &series_provider_ids,
                            anchor_data.season_number,
                        )
                        .await;
                }
            }
        }
    }
}

/// Choose the next anchor episode index for Phase 2 backfill collection lookup.
///
/// - When `history_follow` is enabled, any remaining episode in `pending`
///   drives the next collection lookup (oldest first).
/// - When `history_follow` is disabled, only episodes completed in the current
///   player session (`season_completed_indices`) may open a new collection —
///   preserving earlier Emby-played episodes in `pending` so they are still
///   backfilled within those touched collections, while stopping before older
///   untouched collections.
fn next_phase2_anchor(
    pending: &std::collections::BTreeMap<i64, Option<String>>,
    history_follow: bool,
    season_completed_indices: &std::collections::HashSet<i64>,
) -> Option<i64> {
    if history_follow {
        pending.keys().next().copied()
    } else {
        pending
            .keys()
            .find(|idx| season_completed_indices.contains(idx))
            .copied()
    }
}

/// Mark every pending history episode that belongs to one resolved subject.
///
/// Pulls the subject's episode list and the user's watched state once, matches
/// the whole `pending` set against it by air date (with a sort fallback), marks
/// the not-yet-watched matches in a single batch, and removes the matched
/// indices from `pending`. If any candidates remain unconsumed and TMDB data
/// is available, retries them with TMDB air dates.
///
/// `touched` gains the subject id when at least one episode was freshly marked
/// (so the caller can run the Stage-7 completion check on it).
#[derive(Default)]
struct BackfillCollectionResult {
    consumed_indices: Vec<i64>,
    marked_indices: Vec<i64>,
    error: Option<&'static str>,
}

#[allow(clippy::too_many_arguments)]
async fn process_backfill_collection(
    api: &etlp_sync::BangumiApi,
    tmdb: &etlp_sync::TmdbClient,
    tmdb_series_id: Option<u64>,
    season: u32,
    subject_id: u64,
    ep_offset: i64,
    date_preference: etlp_config::DatePreference,
    same_day_ranks: &std::collections::HashMap<i64, usize>,
    pending: &mut std::collections::BTreeMap<i64, Option<String>>,
    touched: &mut std::collections::HashSet<u64>,
) -> BackfillCollectionResult {
    let mut result = BackfillCollectionResult::default();
    let candidates: Vec<etlp_sync::BackfillEpisode> =
        match (date_preference, tmdb_series_id) {
            (etlp_config::DatePreference::Tmdb, Some(tid)) => {
                let mut list = Vec::with_capacity(pending.len());
                for (&i, d) in pending.iter() {
                    let tmdb_d = if let Ok(ep_num) = u32::try_from(i) {
                        tmdb.episode_air_date(tid, season, ep_num).await
                    } else {
                        None
                    };
                    list.push(etlp_sync::BackfillEpisode {
                        index: i,
                        air_date: tmdb_d.or_else(|| d.clone()),
                        same_day_rank: same_day_ranks.get(&i).copied(),
                    });
                }
                list
            }
            _ => pending
                .iter()
                .map(|(&i, d)| etlp_sync::BackfillEpisode {
                    index: i,
                    air_date: d.clone(),
                    same_day_rank: same_day_ranks.get(&i).copied(),
                })
                .collect(),
        };
    match etlp_sync::mark_backfill_in_subject(
        api,
        subject_id,
        &candidates,
        ep_offset,
    )
    .await
    {
        Ok(outcome) => {
            for idx in &outcome.consumed {
                let _ = pending.remove(idx);
            }
            result.consumed_indices.extend(outcome.consumed);
            if !outcome.marked.is_empty() {
                info!(
                    "bangumi: backfill marked {} episode(s) for subject {}",
                    outcome.marked.len(),
                    subject_id
                );
                let _ = touched.insert(subject_id);
                result.marked_indices.extend(outcome.marked_indices);
            }
        }
        Err(e) => {
            warn!("bangumi backfill error for subject {subject_id}: {e}");
            result.error = Some(crate::sync_notify::classify_sync_error(&e));
            return result;
        }
    }

    // If any episodes remain pending in this collection, retry with the alternate date source.
    if !pending.is_empty() {
        match date_preference {
            etlp_config::DatePreference::Tmdb => {
                let mut emby_candidates: Vec<etlp_sync::BackfillEpisode> =
                    Vec::new();
                for (&idx, emby_date) in pending.iter() {
                    if emby_date.is_some() {
                        debug!(
                            subject_id,
                            episode = idx,
                            emby_date = ?emby_date,
                            "bangumi: retrying pending backfill episode with Emby air_date fallback"
                        );
                        emby_candidates.push(etlp_sync::BackfillEpisode {
                            index: idx,
                            air_date: emby_date.clone(),
                            same_day_rank: same_day_ranks.get(&idx).copied(),
                        });
                    }
                }
                if !emby_candidates.is_empty() {
                    match etlp_sync::mark_backfill_in_subject(
                        api,
                        subject_id,
                        &emby_candidates,
                        ep_offset,
                    )
                    .await
                    {
                        Ok(outcome) => {
                            for idx in &outcome.consumed {
                                let _ = pending.remove(idx);
                            }
                            result.consumed_indices.extend(outcome.consumed);
                            if !outcome.marked.is_empty() {
                                info!(
                                    "bangumi: backfill marked {} episode(s) for subject {} via Emby air_date fallback",
                                    outcome.marked.len(),
                                    subject_id
                                );
                                let _ = touched.insert(subject_id);
                                result
                                    .marked_indices
                                    .extend(outcome.marked_indices);
                            }
                        }
                        Err(e) => {
                            warn!(
                                "bangumi Emby air_date fallback backfill error for subject {subject_id}: {e}"
                            );
                            if result.error.is_none() {
                                result.error = Some(
                                    crate::sync_notify::classify_sync_error(&e),
                                );
                            }
                        }
                    }
                }
            }
            etlp_config::DatePreference::Emby => {
                if let Some(tid) = tmdb_series_id {
                    let mut tmdb_candidates: Vec<etlp_sync::BackfillEpisode> =
                        Vec::new();
                    for (&idx, emby_date) in pending.iter() {
                        if let Ok(ep_num) = u32::try_from(idx)
                            && let Some(tmdb_date) =
                                tmdb.episode_air_date(tid, season, ep_num).await
                            && emby_date.as_deref() != Some(&tmdb_date)
                        {
                            debug!(
                                subject_id,
                                episode = idx,
                                emby_date = ?emby_date,
                                tmdb_date = %tmdb_date,
                                "bangumi: retrying pending backfill episode \
                                 with TMDB air_date fallback"
                            );
                            tmdb_candidates.push(etlp_sync::BackfillEpisode {
                                index: idx,
                                air_date: Some(tmdb_date),
                                same_day_rank: same_day_ranks
                                    .get(&idx)
                                    .copied(),
                            });
                        }
                    }
                    if !tmdb_candidates.is_empty() {
                        match etlp_sync::mark_backfill_in_subject(
                            api,
                            subject_id,
                            &tmdb_candidates,
                            ep_offset,
                        )
                        .await
                        {
                            Ok(outcome) => {
                                for idx in &outcome.consumed {
                                    let _ = pending.remove(idx);
                                }
                                result
                                    .consumed_indices
                                    .extend(outcome.consumed);
                                if !outcome.marked.is_empty() {
                                    info!(
                                        "bangumi: backfill marked {} episode(s) for subject \
                                         {} via TMDB air_date fallback",
                                        outcome.marked.len(),
                                        subject_id
                                    );
                                    let _ = touched.insert(subject_id);
                                    result
                                        .marked_indices
                                        .extend(outcome.marked_indices);
                                }
                            }
                            Err(e) => {
                                warn!(
                                    "bangumi TMDB air_date fallback backfill error for subject {subject_id}: {e}"
                                );
                                if result.error.is_none() {
                                    result.error = Some(
                                        crate::sync_notify::classify_sync_error(
                                            &e,
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    result
}

enum ResolveBangumiOutcome {
    Matched(BangumiTarget),
    Skipped,
    Unmatched,
}

/// A resolved Bangumi subject plus the per-season episode offset to apply when
/// marking episodes. The offset is non-zero only for user-mapping matches.
struct BangumiTarget {
    subject_id: u64,
    ep_offset: i64,
}

impl BangumiTarget {
    /// A target resolved through auto-detection (no episode offset).
    fn auto(subject_id: u64) -> Self {
        Self {
            subject_id,
            ep_offset: 0,
        }
    }
}

/// Resolve the Bangumi subject for one entry.
///
/// Resolution order: a user-pinned `subject_map` mapping (highest priority,
/// carries an episode offset) → `provider_ids["Bangumi"]` → cache → title search
/// (gated to anime by `genres`). Returns `None` when the subject cannot be
/// determined.
///
/// `series_provider_ids` should contain the provider IDs of the *series* item
/// (fetched separately from Emby). For Emby, episode items carry episode-level
/// provider IDs (episode-specific TMDB ids), while user mappings are written
/// using the *series* TMDB/TVDB id. Merging both sets ensures the match works.
#[allow(clippy::too_many_arguments)]
async fn resolve_bangumi_subject(
    api: &etlp_sync::BangumiApi,
    tmdb: &etlp_sync::TmdbClient,
    data: &PlaybackData,
    ep_index: i64,
    ep_premiere_date: Option<String>,
    media_server_series_premiere: Option<String>,
    title_fallback: bool,
    date_preference: etlp_config::DatePreference,
    genres: &str,
    mappings: &[etlp_sync::SubjectMapping],
    series_provider_ids: &std::collections::BTreeMap<String, String>,
    cache: &mut etlp_sync::SubjectCache,
    cache_path: &std::path::Path,
    scrape_cache: &mut etlp_sync::bangumi_web::ScrapeCache,
    diag: &mut crate::sync_notify::BangumiSyncDiagnostic,
) -> Result<ResolveBangumiOutcome, etlp_sync::BangumiResolveError> {
    use etlp_sync::{MapProvider, match_mapping};

    // Highest priority: an explicit user mapping pinned to this item by its
    // tmdb/imdb/tvdb id (and season + episode for TV).
    let is_movie = data.item_type.eq_ignore_ascii_case("movie");
    let season_u32 = data.season_number.and_then(|s| u32::try_from(s).ok());
    let episode_u32 = u32::try_from(ep_index).ok();

    // Build the provider id list from both series-level and episode-level ids.
    // Series ids are checked first so a mapping keyed on the series TMDB id
    // (the common case) is matched even when the episode item carries a
    // different episode-specific TMDB id.
    let mut ids: Vec<(MapProvider, &str)> = Vec::new();
    for (key, prov) in [
        ("Tmdb", MapProvider::Tmdb),
        ("Imdb", MapProvider::Imdb),
        ("Tvdb", MapProvider::Tvdb),
    ] {
        // Prefer the series-level id; fall back to the episode-level id.
        let v = series_provider_ids
            .get(key)
            .filter(|v| !v.is_empty())
            .or_else(|| data.provider_ids.get(key).filter(|v| !v.is_empty()));
        if let Some(v) = v {
            ids.push((prov, v.as_str()));
        }
    }

    if let Some(m) =
        match_mapping(mappings, &ids, is_movie, season_u32, episode_u32)
    {
        // For TV, the offset must land the episode on a positive Bangumi sort.
        // A non-positive result means the mapping cannot serve this episode.
        if m.yields_positive_episode(Some(ep_index)) {
            info!(
                subject_id = m.subject_id,
                ep_offset = m.ep_offset,
                "bangumi: subject from user mapping"
            );
            diag.subject_map_hit = true;
            return Ok(ResolveBangumiOutcome::Matched(BangumiTarget {
                subject_id: m.subject_id,
                ep_offset: m.ep_offset,
            }));
        }
        warn!(
            subject_id = m.subject_id,
            ep_offset = m.ep_offset,
            episode = ep_index,
            "bangumi: mapping offset yields a non-positive episode; \
             skipping mapping and falling back to query"
        );
    }

    // TMDB id extracted from provider data; used for movie lookups downstream.
    // `provider_ids["Bangumi"]` is intentionally not used here — users fill it
    // with incorrect values too often to be a reliable signal.
    let tmdb_id_for_gate: Option<u64> = if is_movie {
        data.provider_ids
            .get("Tmdb")
            .filter(|v| !v.is_empty())
            .and_then(|v| v.parse().ok())
    } else {
        series_provider_ids
            .get("Tmdb")
            .filter(|v| !v.is_empty())
            .and_then(|v| v.parse().ok())
    };
    if let Some(tmdb_id) = tmdb_id_for_gate {
        diag.tmdb_id = Some(tmdb_id.to_string());
    }
    if !title_fallback {
        debug!(item = %data.media_title, "bangumi: no provider id, fallback off");
        return Ok(ResolveBangumiOutcome::Skipped);
    }
    // Only anime should reach title search; bgm's keyword index is anime-only.
    let genres_passed = if genres_match(&data.genres, genres) {
        true
    } else if let Some(tmdb_id) = tmdb_id_for_gate {
        let tmdb_genres = if is_movie {
            tmdb.movie_genres(tmdb_id).await
        } else {
            tmdb.series_genres(tmdb_id).await
        };
        if genres_match(&tmdb_genres, genres) {
            info!(
                item = %data.media_title,
                tmdb_id,
                tmdb_genres = ?tmdb_genres,
                "bangumi: genres gate passed via TMDB metadata fallback"
            );
            true
        } else {
            false
        }
    } else {
        false
    };

    if !genres_passed {
        debug!(item = %data.media_title, "bangumi: genres gate, skip fallback");
        return Ok(ResolveBangumiOutcome::Skipped);
    }

    let season = data.season_number.unwrap_or(1);

    // Season 0 in TMDB means "Specials / Extras". These do not map reliably
    // to any Bangumi subject via title search or the sequel chain.
    if season == 0 {
        info!(
            item = %data.media_title,
            series = %data.series_name,
            "bangumi: S0 specials are skipped — ID mappings cannot target \
             season 0 (bangumi_map rejects S0), so S0 needs separate handling"
        );
        return Ok(ResolveBangumiOutcome::Skipped);
    }

    // Episode 0 is typically a special/recap that doesn't align with any BGM
    // episode entry.
    if !is_movie && ep_index == 0 {
        info!(
            item = %data.media_title,
            series = %data.series_name,
            "bangumi: episode 0 cannot be auto-resolved — \
             add an explicit ID mapping in Settings → Bangumi to sync this item"
        );
        return Ok(ResolveBangumiOutcome::Skipped);
    }

    // ── Movie resolution ───────────────────────────────────────────────────────
    // Movies have no series/season concept. Resolution is anchored on the
    // release date (Emby → TMDB) and scored by TMDB alternate title similarity.
    if is_movie {
        let tmdb_movie_id = tmdb_id_for_gate.unwrap_or(0);
        let release_date: Option<String> = match date_preference {
            etlp_config::DatePreference::Tmdb => {
                let tmdb_date = if tmdb_movie_id > 0 {
                    tmdb.movie_release_date(tmdb_movie_id).await
                } else {
                    None
                };
                if diag.tmdb_episode_air_date.is_none() {
                    diag.tmdb_episode_air_date = tmdb_date.clone();
                }
                if let Some(ref d) = tmdb_date {
                    debug!(
                        title = %data.media_title,
                        release_date = %d,
                        "bangumi: movie release_date from TMDB (date_preference=tmdb)"
                    );
                    tmdb_date
                } else if ep_premiere_date.is_some() {
                    debug!(
                        title = %data.media_title,
                        release_date = ?ep_premiere_date,
                        "bangumi: movie release_date fallback from media server (date_preference=tmdb)"
                    );
                    ep_premiere_date.clone()
                } else {
                    info!(
                        title = %data.media_title,
                        "bangumi: no release date from TMDB or Emby, \
                         searching without date filter"
                    );
                    None
                }
            }
            etlp_config::DatePreference::Emby => {
                if ep_premiere_date.is_some() {
                    ep_premiere_date.clone()
                } else {
                    let date = tmdb.movie_release_date(tmdb_movie_id).await;
                    if diag.tmdb_episode_air_date.is_none() {
                        diag.tmdb_episode_air_date = date.clone();
                    }
                    if date.is_none() {
                        info!(
                            title = %data.media_title,
                            "bangumi: no release date from Emby or TMDB, \
                             searching without date filter"
                        );
                    }
                    date
                }
            }
        };

        // Primary localized title first, then native `OriginalTitle`, then
        // TMDB's `original_title` — aligned with TV resolution order.
        let mut movie_keywords: Vec<String> = Vec::new();
        for s in [data.item_name.as_str(), data.original_title.as_str()] {
            let s_trimmed = s.trim();
            if !s_trimmed.is_empty()
                && !movie_keywords
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(s_trimmed))
            {
                movie_keywords.push(s_trimmed.to_string());
            }
        }
        if tmdb_movie_id > 0
            && let Some(orig) = tmdb.movie_original_title(tmdb_movie_id).await
        {
            let orig_trimmed = orig.trim();
            if !orig_trimmed.is_empty()
                && !movie_keywords
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(orig_trimmed))
            {
                movie_keywords.push(orig_trimmed.to_string());
            }
        }
        let movie_keyword_refs: Vec<&str> =
            movie_keywords.iter().map(|s| s.as_str()).collect();
        if movie_keyword_refs.is_empty() {
            debug!("bangumi: no title keywords for movie, skip");
            return Ok(ResolveBangumiOutcome::Skipped);
        }

        // TMDB alternate titles are best-effort: added to the name group when
        // available, simply omitted otherwise.
        let alt_titles = tmdb.movie_alternative_titles(tmdb_movie_id).await;
        let req = etlp_sync::WebScrapeReq {
            series: &data.item_name,
            keywords: &movie_keyword_refs,
            alt_titles: &alt_titles,
            // Movies have no S01E01; the release date is the only anchor.
            search_floor_date: None,
            season_premiere_date: release_date.as_deref(),
            // Movies do not require episode-level date matching; the subject's
            // release date (season_premiere_date) is sufficient. Passing None
            // prevents failures when BGM movie episodes lack air dates.
            episode_air_date: None,
        };
        let mut id = match etlp_sync::resolve_by_web_scrape_with_context(
            &req,
            scrape_cache,
            api,
        )
        .await
        {
            Ok(id) => id,
            Err(e) => {
                warn!(
                    title = %data.media_title,
                    "bangumi: aborting movie resolution due to transient API error: {e}"
                );
                return Err(e);
            }
        };

        if id.is_none() && tmdb_movie_id > 0 {
            match date_preference {
                etlp_config::DatePreference::Tmdb
                    if ep_premiere_date.is_some() =>
                {
                    info!(
                        title = %data.media_title,
                        emby_date = ?ep_premiere_date,
                        "bangumi: movie resolution with TMDB release_date \
                         yielded no subject; retrying with Emby release_date \
                         fallback"
                    );
                    let retry_req = etlp_sync::WebScrapeReq {
                        season_premiere_date: ep_premiere_date.as_deref(),
                        ..req
                    };
                    id = match etlp_sync::resolve_by_web_scrape_with_context(
                        &retry_req,
                        scrape_cache,
                        api,
                    )
                    .await
                    {
                        Ok(id) => id,
                        Err(e) => {
                            warn!(
                                title = %data.media_title,
                                "bangumi: aborting movie resolution retry due to transient API error: {e}"
                            );
                            return Err(e);
                        }
                    };
                }
                etlp_config::DatePreference::Emby
                    if ep_premiere_date.is_some() =>
                {
                    let tmdb_date =
                        tmdb.movie_release_date(tmdb_movie_id).await;
                    if diag.tmdb_episode_air_date.is_none() {
                        diag.tmdb_episode_air_date = tmdb_date.clone();
                    }
                    if let Some(ref tmdb_d) = tmdb_date
                        && Some(tmdb_d.as_str()) != ep_premiere_date.as_deref()
                    {
                        info!(
                            title = %data.media_title,
                            emby_date = ?ep_premiere_date,
                            tmdb_date = %tmdb_d,
                            "bangumi: movie resolution with Emby release_date \
                             yielded no subject; retrying with TMDB release_date \
                             fallback"
                        );
                        let retry_req = etlp_sync::WebScrapeReq {
                            season_premiere_date: Some(tmdb_d),
                            ..req
                        };
                        id =
                            match etlp_sync::resolve_by_web_scrape_with_context(
                                &retry_req,
                                scrape_cache,
                                api,
                            )
                            .await
                            {
                                Ok(id) => id,
                                Err(e) => {
                                    warn!(
                                        title = %data.media_title,
                                        "bangumi: aborting movie resolution retry due to transient API error: {e}"
                                    );
                                    return Err(e);
                                }
                            };
                    }
                }
                _ => {}
            }
        }

        let Some(id) = id else {
            return Ok(ResolveBangumiOutcome::Unmatched);
        };
        info!(
            subject_id = id,
            title = %data.media_title,
            "bangumi: movie subject resolved"
        );
        return Ok(ResolveBangumiOutcome::Matched(BangumiTarget::auto(id)));
    }

    // ── TV episode resolution ──────────────────────────────────────────────────

    if !data.series_id.is_empty()
        && let Some(id) =
            cache.get(&data.netloc, &data.series_id, season, ep_index)
    {
        // Log once per subject per pass: a many-episode backfill would
        // otherwise repeat this line for every episode and flood the log.
        if scrape_cache.cache_hit_logged.insert(id) {
            debug!(id, "bangumi: subject from cache");
        }
        return Ok(ResolveBangumiOutcome::Matched(BangumiTarget::auto(id)));
    }

    let tmdb_series_id: Option<u64> = series_provider_ids
        .get("Tmdb")
        .filter(|v| !v.is_empty())
        .and_then(|v| v.parse::<u64>().ok());

    // Primary keywords: media server's series name + TMDB's original series name.
    let mut keywords: Vec<String> = Vec::new();
    let series_name = data.series_name.trim();
    if !series_name.is_empty() {
        keywords.push(series_name.to_string());
    }
    if let Some(tid) = tmdb_series_id
        && let Some(orig) = tmdb.series_original_name(tid).await
    {
        let orig_trimmed = orig.trim();
        if !orig_trimmed.is_empty()
            && !keywords
                .iter()
                .any(|k| k.eq_ignore_ascii_case(orig_trimmed))
        {
            keywords.push(orig_trimmed.to_string());
        }
    }
    let keyword_refs: Vec<&str> = keywords.iter().map(|s| s.as_str()).collect();
    if keyword_refs.is_empty() {
        debug!("bangumi: no title keywords for fallback, skip");
        return Ok(ResolveBangumiOutcome::Skipped);
    }

    let s_u32 = data.season_number.and_then(|s| u32::try_from(s).ok());
    let ep_u32 = u32::try_from(ep_index).ok();

    // Episode-level premiere date: fallback anchor when S×E1 cannot be
    // resolved. Source: Emby → TMDB specific episode → None.
    let premiere_date: Option<String> = match date_preference {
        etlp_config::DatePreference::Tmdb => {
            let tmdb_date = if let (Some(tid), Some(ep), Some(s)) =
                (tmdb_series_id, ep_u32, s_u32)
            {
                tmdb.episode_air_date(tid, s, ep).await
            } else {
                None
            };
            if diag.tmdb_episode_air_date.is_none() {
                diag.tmdb_episode_air_date = tmdb_date.clone();
            }
            if let Some(d) = tmdb_date {
                debug!(
                    series = %data.series_name,
                    season,
                    episode = ep_index,
                    air_date = %d,
                    "bangumi: episode air_date from TMDB (date_preference=tmdb)"
                );
                Some(d)
            } else if let Some(ref d) = ep_premiere_date {
                debug!(
                    series = %data.series_name,
                    season,
                    episode = ep_index,
                    air_date = %d,
                    "bangumi: episode air_date fallback from media server (date_preference=tmdb)"
                );
                Some(d.clone())
            } else {
                warn!(
                    series = %data.series_name,
                    season,
                    episode = ep_index,
                    "bangumi: no air date from TMDB or media server; \
                     falling back to title-only resolution"
                );
                None
            }
        }
        etlp_config::DatePreference::Emby => {
            if let Some(ref d) = ep_premiere_date {
                debug!(
                    series = %data.series_name,
                    season,
                    episode = ep_index,
                    air_date = %d,
                    "bangumi: episode air_date from media server"
                );
                Some(d.clone())
            } else if let (Some(tid), Some(ep), Some(s)) =
                (tmdb_series_id, ep_u32, s_u32)
            {
                let date = tmdb.episode_air_date(tid, s, ep).await;
                match &date {
                    Some(d) => debug!(
                        series = %data.series_name,
                        season,
                        episode = ep_index,
                        air_date = %d,
                        "bangumi: episode air_date from TMDB"
                    ),
                    None => warn!(
                        series = %data.series_name,
                        season,
                        episode = ep_index,
                        "bangumi: no air date from Emby or TMDB; \
                         falling back to title-only resolution"
                    ),
                }
                if diag.tmdb_episode_air_date.is_none() {
                    diag.tmdb_episode_air_date = date.clone();
                }
                date
            } else {
                warn!(
                    series = %data.series_name,
                    season,
                    episode = ep_index,
                    "bangumi: no TMDB series id or episode number available; \
                     falling back to title-only resolution"
                );
                None
            }
        }
    };

    let season_premiere_date: Option<String> =
        if let (Some(tid), Some(s)) = (tmdb_series_id, s_u32) {
            let date = tmdb.episode_air_date(tid, s, 1).await;
            date.or_else(|| premiere_date.clone())
        } else {
            premiere_date.clone()
        };

    // Search floor: the series' first air date, which widens the BGM search
    // window so later seasons still include the franchise's earlier subjects.
    // Emby/Jellyfin read it from the series item (passed in, robust even when
    // season 1 is not in the library); other servers fall back to TMDB's
    // first_air_date, then to the current season's premiere.
    let search_floor_date: Option<String> =
        if media_server_series_premiere.is_some() {
            media_server_series_premiere
        } else if let Some(tid) = tmdb_series_id {
            let series_date = tmdb.series_first_air_date(tid).await;
            if diag.tmdb_series_premiere.is_none() {
                diag.tmdb_series_premiere = series_date.clone();
            }
            series_date.or_else(|| season_premiere_date.clone())
        } else {
            season_premiere_date.clone()
        };

    // TMDB alternate titles supply the series' native (e.g. Japanese) names and
    // break ties when subjects share the same start_date distance. Best-effort:
    // an empty result simply leaves the series name as the only keyword.
    let alt_titles: Vec<String> = if let Some(tid) = tmdb_series_id {
        tmdb.series_alternative_titles(tid).await
    } else {
        Vec::new()
    };

    let req = etlp_sync::WebScrapeReq {
        series: &data.series_name,
        keywords: &keyword_refs,
        alt_titles: &alt_titles,
        search_floor_date: search_floor_date.as_deref(),
        season_premiere_date: season_premiere_date.as_deref(),
        // The current episode's own air_date is used to validate that the
        // resolved subject actually contains this episode.
        episode_air_date: premiere_date.as_deref(),
    };

    let mut id = match etlp_sync::resolve_by_web_scrape_with_context(
        &req,
        scrape_cache,
        api,
    )
    .await
    {
        Ok(id) => id,
        Err(e) => {
            warn!(
                series = %data.series_name,
                season,
                episode = ep_index,
                "bangumi: aborting TV resolution due to transient API error: {e}"
            );
            return Err(e);
        }
    };

    if id.is_none() {
        match date_preference {
            etlp_config::DatePreference::Tmdb if ep_premiere_date.is_some() => {
                info!(
                    series = %data.series_name,
                    season,
                    episode = ep_index,
                    emby_date = ?ep_premiere_date,
                    "bangumi: resolution with TMDB air_date yielded no subject; \
                     retrying with Emby air_date fallback"
                );
                let retry_req = etlp_sync::WebScrapeReq {
                    episode_air_date: ep_premiere_date.as_deref(),
                    ..req
                };
                id = match etlp_sync::resolve_by_web_scrape_with_context(
                    &retry_req,
                    scrape_cache,
                    api,
                )
                .await
                {
                    Ok(id) => id,
                    Err(e) => {
                        warn!(
                            series = %data.series_name,
                            season,
                            episode = ep_index,
                            "bangumi: aborting TV resolution retry due to transient API error: {e}"
                        );
                        return Err(e);
                    }
                };
            }
            etlp_config::DatePreference::Emby
                if ep_premiere_date.is_some()
                    && let (Some(tid), Some(ep), Some(s)) =
                        (tmdb_series_id, ep_u32, s_u32) =>
            {
                let tmdb_ep_date = tmdb.episode_air_date(tid, s, ep).await;
                if diag.tmdb_episode_air_date.is_none() {
                    diag.tmdb_episode_air_date = tmdb_ep_date.clone();
                }
                if let Some(ref tmdb_d) = tmdb_ep_date
                    && Some(tmdb_d.as_str()) != ep_premiere_date.as_deref()
                {
                    info!(
                        series = %data.series_name,
                        season,
                        episode = ep_index,
                        emby_date = ?ep_premiere_date,
                        tmdb_date = %tmdb_d,
                        "bangumi: resolution with Emby air_date yielded no subject; \
                         retrying with TMDB air_date fallback"
                    );
                    let retry_req = etlp_sync::WebScrapeReq {
                        episode_air_date: Some(tmdb_d),
                        ..req
                    };
                    id = match etlp_sync::resolve_by_web_scrape_with_context(
                        &retry_req,
                        scrape_cache,
                        api,
                    )
                    .await
                    {
                        Ok(id) => id,
                        Err(e) => {
                            warn!(
                                series = %data.series_name,
                                season,
                                episode = ep_index,
                                "bangumi: aborting TV resolution retry due to transient API error: {e}"
                            );
                            return Err(e);
                        }
                    };
                }
            }
            _ => {}
        }
    }

    let Some(id) = id else {
        return Ok(ResolveBangumiOutcome::Unmatched);
    };

    info!(
        subject_id = id,
        series = %data.series_name,
        season,
        episode = ep_index,
        "bangumi: TV subject resolved"
    );
    if !data.series_id.is_empty()
        && let Err(e) = cache.insert(
            &data.netloc,
            &data.series_id,
            season,
            ep_index,
            id,
            cache_path,
        )
    {
        warn!("bangumi: subject cache write failed: {e}");
    }
    Ok(ResolveBangumiOutcome::Matched(BangumiTarget::auto(id)))
}

/// Whether any of `item_genres` matches the `|`-separated `pattern`.
///
/// Matching is case-insensitive substring on each alternative. An empty pattern
/// allows everything; an item with no genres is allowed (the genre data is
/// simply unavailable, not a negative signal).
fn genres_match(item_genres: &[String], pattern: &str) -> bool {
    let alternatives: Vec<String> = pattern
        .split('|')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if alternatives.is_empty() || item_genres.is_empty() {
        return true;
    }
    item_genres.iter().any(|g| {
        let g = g.to_lowercase();
        alternatives.iter().any(|a| g.contains(a))
    })
}

/// Returns `true` when `netloc` matches the comma-separated `enable_host`
/// keyword list. An empty list disables the feature (returns `false`).
///
/// A standalone `.` token is a wildcard meaning "every host", checked first so
/// its presence anywhere in the list short-circuits to enabled regardless of
/// the other keywords. Otherwise each non-empty keyword is matched as a
/// substring of `netloc`.
fn host_enabled(netloc: &str, enable_host: &str) -> bool {
    let mut keywords = enable_host
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .peekable();
    // Empty list → feature disabled.
    if keywords.peek().is_none() {
        return false;
    }
    // Wildcard has priority: any standalone "." enables every host.
    let keywords: Vec<&str> = keywords.collect();
    if keywords.contains(&".") {
        return true;
    }
    keywords.iter().any(|&k| netloc.contains(k))
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use etlp_core::{PlaybackData, PlayerKind, Server};
    use tower::ServiceExt as _;

    use crate::router::{ROUTE_EMBY, ROUTE_ETLP, ROUTE_PLEX, build_router};
    use crate::state::test_helpers::{
        set_player_path_on_disk, test_state, use_local_test_player,
    };

    #[test]
    fn early_exit_only_reports_before_playback_ready() {
        assert!(super::should_report_early_exit(true, false));
        assert!(!super::should_report_early_exit(true, true));
        assert!(!super::should_report_early_exit(false, false));
        assert!(!super::should_report_early_exit(false, true));
    }

    #[test]
    fn launch_failure_code_maps_endpoint_and_owner_errors() {
        // Static IPC endpoint already owned by another player.
        assert_eq!(
            super::launch_failure_code(
                r"IPC: mpv IPC endpoint is already in use: \\.\pipe\x"
            ),
            "player_endpoint_in_use"
        );
        // Wrapper/shim whose endpoint owner PID differs from the child.
        assert_eq!(
            super::launch_failure_code(
                "IPC: mpv IPC PID mismatch: expected 1, got Some(2)"
            ),
            "player_endpoint_owner_mismatch"
        );
        // Anything else is a generic spawn failure.
        assert_eq!(
            super::launch_failure_code("IO: program not found"),
            "player_spawn_failed"
        );
    }

    #[test]
    fn player_kind_falls_back_to_configured_player() {
        // Renamed binary with no known alias -> configured kind wins.
        assert_eq!(
            super::detect_player_kind("/opt/bin/kiseki-player", "mpv"),
            PlayerKind::Mpv
        );
        assert_eq!(
            super::detect_player_kind("/opt/bin/player", "vlc.exe"),
            PlayerKind::Vlc
        );
        // A recognisable exe still wins over the configured value.
        assert_eq!(
            super::detect_player_kind("/usr/bin/vlc", "mpv"),
            PlayerKind::Vlc
        );
        // Nothing recognisable on either side -> mpv fallback.
        assert_eq!(
            super::detect_player_kind("/usr/bin/xyz", "abc"),
            PlayerKind::Mpv
        );
    }

    #[test]
    fn host_enabled_matches_keywords() {
        // Empty list disables the feature.
        assert!(!super::host_enabled("emby.example.com:8096", ""));
        assert!(!super::host_enabled("emby.example.com:8096", "  ,  "));
        // A lone dot enables everything.
        assert!(super::host_enabled("anything", "."));
        // The dot wildcard has priority even mixed with non-matching keywords.
        assert!(super::host_enabled("10.0.0.1:8096", "localhost, ., foo"));
        // A keyword that merely contains a dot is NOT the wildcard.
        assert!(!super::host_enabled("10.0.0.1:8096", "192.168."));
        // Comma-separated keywords match as substrings, ignoring whitespace.
        assert!(super::host_enabled(
            "192.168.1.10:8096",
            "localhost, 192.168."
        ));
        assert!(!super::host_enabled("10.0.0.1:8096", "localhost, 192.168."));
    }

    #[test]
    fn genres_match_gates_title_fallback() {
        let anime = vec!["动画".to_owned(), "奇幻".to_owned()];
        let live = vec!["剧情".to_owned(), "犯罪".to_owned()];
        // Default anime pattern matches an anime item.
        assert!(super::genres_match(&anime, "动画|anime"));
        // Case-insensitive substring on each alternative.
        assert!(super::genres_match(&["Anime".to_owned()], "动画|anime"));
        // Non-anime genres are rejected.
        assert!(!super::genres_match(&live, "动画|anime"));
        // Empty pattern allows everything.
        assert!(super::genres_match(&live, ""));
        // Missing genre data is not a negative signal -> allowed.
        assert!(super::genres_match(&[], "动画|anime"));
    }

    #[tokio::test]
    async fn emby_route_returns_200() {
        let (state, dir) = test_state();
        use_local_test_player(&state, &dir);
        let app = build_router(state);
        let body = serde_json::json!({
            "playbackUrl":
                "http://emby:8096/emby/Items/1/PlaybackInfo?X-Emby-Token=tok",
            "ApiClient": {
                "_serverAddress": "http://emby:8096",
                "_serverVersion": "4.9"
            },
            "request": {"headers": {}},
            "playbackData": {"PlaySessionId": "s1", "MediaSources": []},
            "extraData": {
                "mainEpInfo": {"Id": "1"},
                "episodesInfo": [],
                "playlistInfo": []
            },
            "mountDiskEnable": "false"
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri(ROUTE_EMBY)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn etlp_route_returns_200() {
        let (state, dir) = test_state();
        use_local_test_player(&state, &dir);
        let app = build_router(state);
        let body = serde_json::json!({
            "playbackUrl":
                "http://emby:8096/emby/Items/1/PlaybackInfo?X-Emby-Token=tok",
            "ApiClient": {
                "_serverAddress": "http://emby:8096",
                "_serverVersion": "4.9"
            },
            "request": {"headers": {}},
            "playbackData": {"PlaySessionId": "s1", "MediaSources": []},
            "extraData": {
                "mainEpInfo": {"Id": "1"},
                "episodesInfo": [],
                "playlistInfo": []
            },
            "mountDiskEnable": "false"
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri(ROUTE_ETLP)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn plex_route_returns_200() {
        let (state, dir) = test_state();
        use_local_test_player(&state, &dir);
        let app = build_router(state);
        let body = serde_json::json!({
            "playbackUrl":
                "http://plex:32400/library/metadata/42?X-Plex-Token=t",
            "mountDiskEnable": "false",
            "playbackData": {"MediaContainer": {"Metadata": []}}
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri(ROUTE_PLEX)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    fn emby_probe_body() -> serde_json::Value {
        serde_json::json!({
            "playbackUrl":
                "http://emby:8096/emby/Items/1/PlaybackInfo?X-Emby-Token=tok",
            "ApiClient": {
                "_serverAddress": "http://emby:8096",
                "_serverVersion": "4.9"
            },
            "request": {"headers": {}},
            "playbackData": {"PlaySessionId": "s1", "MediaSources": []},
            "extraData": {
                "mainEpInfo": {"Id": "1"},
                "episodesInfo": [],
                "playlistInfo": []
            },
            "mountDiskEnable": "false"
        })
    }

    fn missing_player_path() -> String {
        if cfg!(windows) {
            r"Z:\no\such\mpv.exe".to_owned()
        } else {
            "/no/such/dir/mpv".to_owned()
        }
    }

    #[tokio::test]
    async fn emby_route_rejects_missing_player_with_json_error() {
        let (state, dir) = test_state();
        set_player_path_on_disk(&dir, &missing_player_path());
        let app = build_router(state);
        let req = Request::builder()
            .method(Method::POST)
            .uri(ROUTE_EMBY)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&emby_probe_body()).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            val.pointer("/error/code").and_then(|v| v.as_str()),
            Some("player_missing")
        );
    }

    #[tokio::test]
    async fn emby_route_allows_dandanplay_launcher_without_exe() {
        // DandanPlay is started through a `ddplay:` URI or its own launcher,
        // so a non-runnable configured exe must not fail the preflight.
        let (state, dir) = test_state();
        set_player_path_on_disk(&dir, "/no/such/ddplay.exe");
        let app = build_router(state);
        let req = Request::builder()
            .method(Method::POST)
            .uri(ROUTE_EMBY)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&emby_probe_body()).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn plex_route_rejects_missing_player_with_json_error() {
        let (state, dir) = test_state();
        set_player_path_on_disk(&dir, &missing_player_path());
        let app = build_router(state);
        let body = serde_json::json!({
            "playbackUrl":
                "http://plex:32400/library/metadata/42?X-Plex-Token=t",
            "mountDiskEnable": "false",
            "playbackData": {"MediaContainer": {"Metadata": []}}
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri(ROUTE_PLEX)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            val.pointer("/error/code").and_then(|v| v.as_str()),
            Some("player_missing")
        );
    }

    #[tokio::test]
    async fn show_task_manager_returns_200() {
        let (state, _dir) = test_state();
        let app = build_router(state);
        let body = serde_json::json!({
            "showTaskManager": true,
            "playbackUrl": "",
            "playbackData": {"PlaySessionId": "", "MediaSources": []},
            "extraData": {},
            "mountDiskEnable": "false"
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri(ROUTE_EMBY)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[test]
    fn trakt_ids_from_provider_map_handles_case_and_parsing() {
        let mut map = std::collections::BTreeMap::new();
        map.insert("tvdb".to_string(), "12016785".to_string());
        map.insert("TMDB".to_string(), "7906158".to_string());
        map.insert("iMDb".to_string(), "tt48391161".to_string());
        map.insert("extra".to_string(), "foo".to_string());

        let ids = super::trakt_ids_from_provider_map(&map);
        assert_eq!(ids.tvdb, Some(12016785));
        assert_eq!(ids.tmdb, Some(7906158));
        assert_eq!(ids.imdb.as_deref(), Some("tt48391161"));
    }

    #[tokio::test]
    async fn build_trakt_item_prefers_episode_provider_ids() {
        let (state, _dir) = test_state();
        let mut data = PlaybackData {
            server: Server::Emby,
            series_id: "1910".into(),
            season_number: Some(2),
            index: Some(2),
            ..PlaybackData::default()
        };
        data.provider_ids
            .insert("Tvdb".to_string(), "12016785".to_string());

        let mut cache = super::ShowIdsCache::new();
        let item = super::build_trakt_item(
            &state,
            etlp_sync::TraktItemKind::Episode,
            &data,
            &mut cache,
        )
        .await
        .expect("lookup should succeed")
        .expect("should produce a trakt history item");

        assert_eq!(item.kind, etlp_sync::TraktItemKind::Episode);
        assert_eq!(item.ids.tvdb, Some(12016785));
        // Episode-level provider ids resolve without season/episode hierarchy.
        assert!(item.episode.is_none());
    }

    #[test]
    fn collect_not_found_episode_matches_filters_deduplicates_and_tracks_unmatched()
     {
        let items = vec![
            // 0: episode-id item (will match tvdb)
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tvdb: Some(12083163),
                    imdb: Some("tt53127081".into()),
                    ..Default::default()
                },
                episode: None,
                watched_at: None,
            },
            // 1: duplicate episode-id item (also matches tvdb)
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tvdb: Some(12083163),
                    ..Default::default()
                },
                episode: None,
                watched_at: None,
            },
            // 2: already show+episode (must NOT be retried even if ids overlap)
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tvdb: Some(12083163),
                    ..Default::default()
                },
                episode: Some(etlp_sync::TraktEpisode {
                    season: 1,
                    number: 25,
                }),
                watched_at: None,
            },
            // 3: movie (must NOT be retried)
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Movie,
                ids: etlp_sync::TraktIds {
                    imdb: Some("tt53127081".into()),
                    ..Default::default()
                },
                episode: None,
                watched_at: None,
            },
        ];

        let resp = serde_json::json!({
            "added": { "movies": 0, "episodes": 1 },
            "not_found": {
                "movies": [],
                "shows": [],
                "episodes": [
                    { "ids": { "tvdb": 12083163 } },
                    { "ids": { "imdb": "tt53127081" } },
                    { "ids": { "tvdb": 99999999 } }
                ]
            }
        });
        let matches = super::collect_not_found_episode_matches(&items, &resp);
        assert_eq!(matches.indices, vec![0, 1]);
        // The third not_found entry matched nothing even though 2 queued items matched the first.
        assert_eq!(matches.unmatched_nf_eps, 1);

        // Malformed / empty response must not panic.
        let empty = super::collect_not_found_episode_matches(
            &items,
            &serde_json::json!({}),
        );
        assert!(empty.indices.is_empty());
        assert_eq!(empty.unmatched_nf_eps, 0);
    }

    #[test]
    fn build_backfill_episode_items_prefers_episode_ids_with_show_fallback() {
        let show_ids = etlp_sync::TraktIds {
            tvdb: Some(459627),
            ..Default::default()
        };
        let mut ep25_ids = std::collections::BTreeMap::new();
        ep25_ids.insert("Tvdb".to_string(), "12083163".to_string());
        ep25_ids.insert("Imdb".to_string(), "tt53127081".to_string());

        let ep25 = super::PlayedEpisode {
            index: 25,
            provider_ids: ep25_ids,
            premiere_date: None,
        };
        let ep26_no_ids = super::PlayedEpisode {
            index: 26,
            provider_ids: std::collections::BTreeMap::new(),
            premiere_date: None,
        };
        let ep_invalid = super::PlayedEpisode {
            index: -1,
            provider_ids: std::collections::BTreeMap::new(),
            premiere_date: None,
        };
        let refs = vec![&ep25, &ep26_no_ids, &ep_invalid];
        let items = super::build_backfill_episode_items(&show_ids, 1, &refs);

        assert_eq!(items.len(), 2);

        let entry25 = items.first().expect("should contain ep25");
        assert_eq!(entry25.primary.ids.tvdb, Some(12083163));
        assert_eq!(entry25.primary.ids.imdb.as_deref(), Some("tt53127081"));
        assert!(entry25.primary.episode.is_none());
        let fb25 = entry25
            .fallback
            .as_ref()
            .expect("ep25 should carry show+episode fallback");
        assert_eq!(fb25.ids.tvdb, Some(459627));
        let fb25_ep = fb25.episode.expect("ep25 fallback should carry episode");
        assert_eq!((fb25_ep.season, fb25_ep.number), (1, 25));

        let entry26 = items.get(1).expect("should contain ep26");
        assert_eq!(entry26.primary.ids.tvdb, Some(459627));
        let ep26_ep = entry26
            .primary
            .episode
            .expect("ep26 should carry show+episode locator");
        assert_eq!((ep26_ep.season, ep26_ep.number), (1, 26));
        assert!(entry26.fallback.is_none());
    }

    #[test]
    fn history_response_detects_partial_batch_not_found() {
        let resp = serde_json::json!({
            "added": { "movies": 0, "episodes": 1 },
            "not_found": {
                "movies": [],
                "shows": [{ "ids": { "tvdb": 459627 } }],
                "episodes": []
            }
        });
        assert_eq!(super::history_added_counts(&resp), (1, 0));
        assert!(super::has_any_not_found(&resp));

        let clean = serde_json::json!({
            "added": { "movies": 0, "episodes": 1 },
            "not_found": {
                "movies": [],
                "shows": [],
                "seasons": [],
                "episodes": []
            }
        });
        assert!(!super::has_any_not_found(&clean));

        let seasons_nf = serde_json::json!({
            "added": { "movies": 0, "episodes": 1 },
            "not_found": {
                "movies": [],
                "shows": [],
                "seasons": [{ "ids": { "tvdb": 999 } }],
                "episodes": []
            }
        });
        assert!(super::has_any_not_found(&seasons_nf));
    }

    #[tokio::test]
    async fn add_history_with_fallback_retries_once_on_not_found_episodes()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "episodes": [{ "ids": { "tvdb": 12083163, "imdb": "tt53127081" } }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "added": { "movies": 0, "episodes": 0 },
                "not_found": {
                    "movies": [],
                    "shows": [],
                    "episodes": [{ "ids": { "tvdb": 12083163, "imdb": "tt53127081" } }]
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "shows": [{
                    "ids": { "tvdb": 459627 },
                    "seasons": [{ "number": 1, "episodes": [{ "number": 25 }] }]
                }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 0 },
                    "not_found": {
                        "movies": [],
                        "shows": [{ "ids": { "tvdb": 459627 } }],
                        "episodes": []
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;

        let data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            series_id: "99".into(),
            season_number: Some(1),
            index: Some(25),
            media_title: "Test S1E25".into(),
            ..PlaybackData::default()
        };
        let queued = vec![(
            &data,
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tvdb: Some(12083163),
                    imdb: Some("tt53127081".into()),
                    ..Default::default()
                },
                episode: None,
                watched_at: None,
            },
        )];
        let mut cache = super::ShowIdsCache::new();
        cache.insert(
            ("http".into(), "emby.test".into(), "99".into()),
            Some(etlp_sync::TraktIds {
                tvdb: Some(459627),
                ..Default::default()
            }),
        );

        super::add_history_with_fallback(&state, &api, &queued, &mut cache)
            .await;
        Ok(())
    }

    #[tokio::test]
    async fn add_backfill_history_with_fallback_retries_once_without_emby_lookup()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "episodes": [{ "ids": { "tvdb": 12083163 } }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 0 },
                    "not_found": {
                        "movies": [],
                        "shows": [],
                        "episodes": [{ "ids": { "tvdb": 12083163 } }]
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "shows": [{
                    "ids": { "tvdb": 459627 },
                    "seasons": [{ "number": 1, "episodes": [{ "number": 25 }] }]
                }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 1 },
                    "not_found": { "movies": [], "shows": [], "episodes": [] }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (_state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;

        let show_ids = etlp_sync::TraktIds {
            tvdb: Some(459627),
            ..Default::default()
        };
        let mut ep25_ids = std::collections::BTreeMap::new();
        ep25_ids.insert("Tvdb".to_string(), "12083163".to_string());
        let ep25 = super::PlayedEpisode {
            index: 25,
            provider_ids: ep25_ids,
            premiere_date: None,
        };
        let entries =
            super::build_backfill_episode_items(&show_ids, 1, &[&ep25]);

        super::add_backfill_history_with_fallback(&api, &entries).await;
        Ok(())
    }

    #[tokio::test]
    async fn add_backfill_history_partial_not_found_retries_only_unmatched_episode()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "episodes": [
                    { "ids": { "tvdb": 12071714 } },
                    { "ids": { "tvdb": 12083163 } }
                ]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 1 },
                    "not_found": {
                        "movies": [],
                        "shows": [],
                        "seasons": [],
                        "episodes": [{ "ids": { "tvdb": 12083163 } }]
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "movies": [],
                "episodes": [],
                "shows": [{
                    "ids": { "tvdb": 459627 },
                    "seasons": [{ "number": 1, "episodes": [{ "number": 25 }] }]
                }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 1 },
                    "not_found": {
                        "movies": [],
                        "shows": [],
                        "seasons": [],
                        "episodes": []
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (_state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;

        let show_ids = etlp_sync::TraktIds {
            tvdb: Some(459627),
            ..Default::default()
        };
        let mut ep24_ids = std::collections::BTreeMap::new();
        ep24_ids.insert("Tvdb".to_string(), "12071714".to_string());
        let ep24 = super::PlayedEpisode {
            index: 24,
            provider_ids: ep24_ids,
            premiere_date: None,
        };
        let mut ep25_ids = std::collections::BTreeMap::new();
        ep25_ids.insert("Tvdb".to_string(), "12083163".to_string());
        let ep25 = super::PlayedEpisode {
            index: 25,
            provider_ids: ep25_ids,
            premiere_date: None,
        };
        let entries =
            super::build_backfill_episode_items(&show_ids, 1, &[&ep24, &ep25]);

        super::add_backfill_history_with_fallback(&api, &entries).await;
        Ok(())
    }

    #[tokio::test]
    async fn scrobble_stop_with_fallback_retries_on_404_only()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/scrobble/stop"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "episode": { "ids": { "tvdb": 12083164 } }
            })))
            .respond_with(ResponseTemplate::new(404).set_body_json(
                serde_json::json!({ "error": "item_not_found" }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/scrobble/stop"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "show": { "ids": { "tvdb": 459627 } },
                "episode": { "season": 1, "number": 26 },
                "progress": 7.5
            })))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "action": "pause" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/scrobble/stop"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "episode": { "ids": { "tvdb": 99999 } }
            })))
            .respond_with(ResponseTemplate::new(422).set_body_string("bad"))
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;

        let data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            series_id: "99".into(),
            season_number: Some(1),
            index: Some(26),
            media_title: "Test S1E26".into(),
            ..PlaybackData::default()
        };
        let mut cache = super::ShowIdsCache::new();
        cache.insert(
            ("http".into(), "emby.test".into(), "99".into()),
            Some(etlp_sync::TraktIds {
                tvdb: Some(459627),
                ..Default::default()
            }),
        );

        let ep_404 = etlp_sync::TraktHistoryItem {
            kind: etlp_sync::TraktItemKind::Episode,
            ids: etlp_sync::TraktIds {
                tvdb: Some(12083164),
                ..Default::default()
            },
            episode: None,
            watched_at: None,
        };
        super::scrobble_stop_with_fallback(
            &state, &api, &data, &ep_404, 7.5, &mut cache,
        )
        .await;

        let ep_422 = etlp_sync::TraktHistoryItem {
            kind: etlp_sync::TraktItemKind::Episode,
            ids: etlp_sync::TraktIds {
                tvdb: Some(99999),
                ..Default::default()
            },
            episode: None,
            watched_at: None,
        };
        super::scrobble_stop_with_fallback(
            &state, &api, &data, &ep_422, 7.5, &mut cache,
        )
        .await;
        Ok(())
    }

    #[tokio::test]
    async fn show_ids_cache_isolates_different_servers_with_same_series_id() {
        let (state, _dir) = test_state();
        let mut cache = super::ShowIdsCache::new();
        cache.insert(
            ("http".into(), "server-a.test".into(), "1".into()),
            Some(etlp_sync::TraktIds {
                tvdb: Some(111),
                ..Default::default()
            }),
        );
        cache.insert(
            ("http".into(), "server-b.test".into(), "1".into()),
            Some(etlp_sync::TraktIds {
                tvdb: Some(222),
                ..Default::default()
            }),
        );

        let data_a = PlaybackData {
            scheme: "http".into(),
            netloc: "server-a.test".into(),
            series_id: "1".into(),
            ..PlaybackData::default()
        };
        let data_b = PlaybackData {
            scheme: "http".into(),
            netloc: "server-b.test".into(),
            series_id: "1".into(),
            ..PlaybackData::default()
        };

        assert_eq!(
            super::fetch_series_trakt_ids_cached(&state, &data_a, &mut cache)
                .await
                .expect("lookup should succeed")
                .and_then(|i| i.tvdb),
            Some(111)
        );
        assert_eq!(
            super::fetch_series_trakt_ids_cached(&state, &data_b, &mut cache)
                .await
                .expect("lookup should succeed")
                .and_then(|i| i.tvdb),
            Some(222)
        );
    }

    #[test]
    fn compute_season_same_day_ranks_counts_all_and_deduplicates() {
        let season_dates = vec![
            // Out-of-order, multi-version duplicate for E01, 3 eps on 06-01.
            (3, Some("2024-06-01T00:00:00.0000000Z")),
            (1, Some("2024-06-01T00:00:00.0000000Z")),
            (1, Some("2024-06-01T00:00:00.0000000Z")),
            (2, Some("2024-06-01T00:00:00.0000000Z")),
            (4, Some("2024-06-08T00:00:00.0000000Z")),
            (5, None),
            (0, Some("2024-06-01T00:00:00.0000000Z")),
        ];
        let ranks = super::compute_season_same_day_ranks(&season_dates);
        assert_eq!(ranks.get(&1), Some(&0));
        assert_eq!(ranks.get(&2), Some(&1));
        assert_eq!(ranks.get(&3), Some(&2));
        assert_eq!(ranks.get(&4), Some(&0));
        assert_eq!(ranks.get(&5), None);
        assert_eq!(ranks.get(&0), None);
    }

    #[test]
    fn next_phase2_anchor_respects_history_follow_and_cross_arc_sessions() {
        let mut pending: std::collections::BTreeMap<i64, Option<String>> = (1
            ..=12)
            .map(|i| (i, Some("2024-06-01".to_owned())))
            .collect();
        let completed: std::collections::HashSet<i64> =
            [12, 13].into_iter().collect();

        // history_follow = true: picks earliest remaining episode (1).
        assert_eq!(
            super::next_phase2_anchor(&pending, true, &completed),
            Some(1)
        );

        // history_follow = false: picks E12 (completed in this session) while
        // leaving E01..E11 in `pending` so E12's collection can backfill them.
        assert_eq!(
            super::next_phase2_anchor(&pending, false, &completed),
            Some(12)
        );

        // After E12's collection (E05..E12) is consumed, only untouched earlier
        // collection episodes (E01..E04) remain → stops when history_follow=false.
        for i in 5..=12 {
            pending.remove(&i);
        }
        assert_eq!(
            super::next_phase2_anchor(&pending, false, &completed),
            None
        );
        assert_eq!(
            super::next_phase2_anchor(&pending, true, &completed),
            Some(1)
        );

        // Empty season_completed with history_follow = false: never opens Phase 2.
        let empty: std::collections::HashSet<i64> =
            std::collections::HashSet::new();
        assert_eq!(super::next_phase2_anchor(&pending, false, &empty), None);
    }

    fn make_ep(id: &str, idx: i64) -> PlaybackData {
        PlaybackData {
            item_id: id.into(),
            index: Some(idx),
            media_title: format!("Ep {idx}"),
            media_path: format!("http://emby/videos/{id}/original.mkv"),
            ..PlaybackData::default()
        }
    }

    #[test]
    fn compute_playlist_window_splits_before_and_after_with_limit() {
        let eps: Vec<PlaybackData> =
            (1..=6).map(|i| make_ep(&format!("id-{i}"), i)).collect();

        // Middle episode (E03, idx=2) with limit=4: fills forward (E04..E06)
        // first, so window is [E03, E04, E05, E06].
        let w = super::compute_playlist_window(&eps, 2, 4);
        assert_eq!(w.before.len(), 0);
        assert_eq!(w.after.len(), 3);
        assert_eq!(w.cur_in_window, 0);
        assert_eq!(w.windowed.len(), 4);

        // Near-end episode (E05, idx=4) with limit=4: forward=1 (E06),
        // backfill backward=2 (E03, E04) → window [E03, E04, E05, E06].
        let w = super::compute_playlist_window(&eps, 4, 4);
        let before_ids: Vec<&str> =
            w.before.iter().map(|e| e.item_id.as_str()).collect();
        let after_ids: Vec<&str> =
            w.after.iter().map(|e| e.item_id.as_str()).collect();
        assert_eq!(before_ids, vec!["id-3", "id-4"]);
        assert_eq!(after_ids, vec!["id-6"]);
        assert_eq!(w.cur_in_window, 2);
        assert_eq!(w.windowed.len(), 4);
    }

    #[test]
    fn compute_playlist_window_handles_unlimited_and_empty() {
        let empty = super::compute_playlist_window(&[], 0, 10);
        assert!(empty.windowed.is_empty());
        assert!(empty.before.is_empty());
        assert!(empty.after.is_empty());

        let eps: Vec<PlaybackData> =
            (1..=3).map(|i| make_ep(&format!("id-{i}"), i)).collect();
        let w = super::compute_playlist_window(&eps, 1, usize::MAX);
        assert_eq!(w.before.len(), 1);
        assert_eq!(w.after.len(), 1);
        assert_eq!(w.cur_in_window, 1);
        assert_eq!(w.windowed.len(), 3);
    }

    #[test]
    fn build_m3u8_content_sanitizes_newlines() {
        let mut ep = make_ep("1", 1);
        ep.media_title = "Show\r\nEp 1".into();
        let m3u8 = super::build_m3u8_content(&[ep]);
        assert_eq!(
            m3u8,
            "#EXTM3U\n#EXTINF:-1,Show  Ep 1\nhttp://emby/videos/1/original.mkv\n"
        );
    }

    #[tokio::test]
    async fn build_emby_playlist_caches_legacy_server_and_skips_second_probe()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let alt_hits = Arc::new(AtomicUsize::new(0));
        let plain_hits = Arc::new(AtomicUsize::new(0));
        let alt_hits_c = Arc::clone(&alt_hits);
        let plain_hits_c = Arc::clone(&plain_hits);

        // Legacy Emby server: returns two items sharing the same IndexNumber
        // (one-item-per-version shape), which triggers `looks_like_legacy_shape`.
        let legacy_body = serde_json::json!({
            "Items": [
                {
                    "Id": "ep1-a",
                    "Name": "Ep 1",
                    "IndexNumber": 1,
                    "ParentIndexNumber": 1,
                    "Path": "/media/ep1-1080p.mkv",
                    "MediaSources": [{
                        "Id": "src1a",
                        "Path": "/media/ep1-1080p.mkv",
                        "Container": "mkv",
                        "MediaStreams": []
                    }]
                },
                {
                    "Id": "ep1-b",
                    "Name": "Ep 1",
                    "IndexNumber": 1,
                    "ParentIndexNumber": 1,
                    "Path": "/media/ep1-4k.mkv",
                    "MediaSources": [{
                        "Id": "src1b",
                        "Path": "/media/ep1-4k.mkv",
                        "Container": "mkv",
                        "MediaStreams": []
                    }]
                }
            ]
        });

        let mock_app = axum::Router::new().route(
            "/emby/Shows/{show_id}/Episodes",
            axum::routing::get(
                move |axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| {
                    let alt_hits = Arc::clone(&alt_hits_c);
                    let plain_hits = Arc::clone(&plain_hits_c);
                    let body = legacy_body.clone();
                    async move {
                        let is_alt = params.get("Fields").is_some_and(|f| {
                            f.contains("AlternateMediaSources")
                        });
                        if is_alt {
                            alt_hits.fetch_add(1, Ordering::SeqCst);
                        } else {
                            plain_hits.fetch_add(1, Ordering::SeqCst);
                        }
                        axum::Json(body)
                    }
                },
            ),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });

        let (state, _dir) = test_state();
        let netloc = addr.to_string();
        let data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: netloc.clone(),
            api_key: "tok".into(),
            user_id: "u1".into(),
            item_id: "ep1-a".into(),
            media_source_id: "src1a".into(),
            file_path: "/media/ep1-1080p.mkv".into(),
            ..PlaybackData::default()
        };
        let received: etlp_media_server::ReceivedData = serde_json::from_value(
            serde_json::json!({
                "playbackUrl": format!("http://{netloc}/emby/Items/ep1-a/PlaybackInfo"),
                "ApiClient": {
                    "_serverAddress": format!("http://{netloc}"),
                    "_serverVersion": "4.8.0.0"
                },
                "extraData": {
                    "mainEpInfo": {
                        "SeriesId": "show1",
                        "SeasonId": "season1",
                        "IndexNumber": 1
                    }
                }
            }),
        )?;
        let parse_cfg = etlp_media_server::EmbyParseConfig::default();

        // First call probes AlternateMediaSources (1 alt + 1 plain) and caches false.
        let first =
            super::build_emby_playlist(&state, &received, &data, &parse_cfg)
                .await;
        assert!(first.is_some());
        assert_eq!(alt_hits.load(Ordering::SeqCst), 1);
        assert_eq!(plain_hits.load(Ordering::SeqCst), 1);
        assert_eq!(state.alt_media_sources_supported(&netloc), Some(false));

        // Second call skips AlternateMediaSources probe (0 alt + 1 plain).
        let second =
            super::build_emby_playlist(&state, &received, &data, &parse_cfg)
                .await;
        assert!(second.is_some());
        assert_eq!(alt_hits.load(Ordering::SeqCst), 1);
        assert_eq!(plain_hits.load(Ordering::SeqCst), 2);

        server_task.abort();
        Ok(())
    }

    #[test]
    fn align_current_episode_entry_preserves_order_and_uses_launched_data()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut ep1 = make_ep("ep1", 1);
        ep1.order = Some(0);
        ep1.media_title = "Show - Ep 1 (static)".into();
        ep1.media_path = "http://emby/videos/ep1/original.mkv".into();
        ep1.total_sec = 1440;
        ep1.season_number = Some(1);
        ep1.premiere_date = Some("2025-01-01".into());
        ep1.provider_ids.insert("Tmdb".into(), "123".into());

        let mut ep2 = make_ep("ep2", 2);
        ep2.order = Some(1);

        let mut launched = make_ep("ep1", 1);
        launched.media_title = "Show - Ep 1 (strm transcode)".into();
        launched.media_path = "http://emby/videos/ep1/stream.m3u8".into();
        launched.start_sec = 120;
        launched.order = None;
        launched.total_sec = 0;

        let mut list = vec![ep1, ep2];
        super::align_current_episode_entry(&mut list, 0, &launched);

        let cur = list.first().ok_or("aligned current episode missing")?;
        assert_eq!(cur.media_title, "Show - Ep 1 (strm transcode)");
        assert_eq!(cur.media_path, "http://emby/videos/ep1/stream.m3u8");
        assert_eq!(cur.start_sec, 120);
        assert_eq!(cur.order, Some(0));
        assert!(cur.is_start_file);
        assert_eq!(cur.total_sec, 1440);
        assert_eq!(cur.season_number, Some(1));
        assert_eq!(cur.premiere_date.as_deref(), Some("2025-01-01"));
        assert_eq!(
            cur.provider_ids.get("Tmdb").map(String::as_str),
            Some("123")
        );
        Ok(())
    }

    #[test]
    fn align_current_episode_entry_does_not_backfill_when_unmatched()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut ep1 = make_ep("ep1", 1);
        ep1.order = Some(0);
        ep1.total_sec = 1440;
        ep1.season_number = Some(1);
        ep1.premiere_date = Some("2025-01-01".into());
        ep1.provider_ids.insert("Tmdb".into(), "123".into());

        let mut special = PlaybackData {
            item_id: "sp0".into(),
            media_title: "Show - Special".into(),
            media_path: "http://emby/videos/sp0/original.mkv".into(),
            total_sec: 0,
            ..PlaybackData::default()
        };
        special.index = None;

        let mut list = vec![ep1];
        super::align_current_episode_entry(&mut list, 0, &special);

        let cur = list.first().ok_or("aligned current episode missing")?;
        assert_eq!(cur.item_id, "sp0");
        assert_eq!(cur.order, Some(0));
        assert!(cur.is_start_file);
        assert_eq!(cur.index, None);
        assert_eq!(cur.season_number, None);
        assert_eq!(cur.premiere_date, None);
        assert!(cur.provider_ids.is_empty());
        assert_eq!(cur.total_sec, 0);
        Ok(())
    }

    #[test]
    fn is_same_initial_path_normalizes_separators_in_mount_disk_mode() {
        assert!(super::is_same_initial_path(
            "D:/Anime/S01/E01.mkv",
            r"D:\Anime\S01\E01.mkv",
            true
        ));
        assert!(!super::is_same_initial_path(
            "D:/Anime/S01/E02.mkv",
            r"D:\Anime\S01\E01.mkv",
            true
        ));
        assert!(!super::is_same_initial_path(
            "http://emby/videos/1/original.mkv",
            "http://emby/videos/2/original.mkv",
            false
        ));
    }

    fn spawn_mock_mpv_client(
        mut handler: impl FnMut(&[serde_json::Value]) -> serde_json::Value
        + Send
        + 'static,
    ) -> etlp_player::MpvClient {
        use serde_json::Value;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (client_io, server_io) = tokio::io::duplex(4096);
        let (r, w) = tokio::io::split(client_io);
        let client =
            etlp_player::MpvClient::from_halves(Box::new(r), Box::new(w), None);

        tokio::spawn(async move {
            let (sr, mut sw) = tokio::io::split(server_io);
            let mut lines = BufReader::new(sr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(req) = serde_json::from_str::<Value>(&line) else {
                    break;
                };
                let id =
                    req.get("request_id").and_then(Value::as_u64).unwrap_or(0);
                let cmd = req
                    .get("command")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut reply = handler(cmd);
                if let Some(obj) = reply.as_object_mut() {
                    obj.insert("request_id".into(), serde_json::json!(id));
                }
                let Ok(mut text) = serde_json::to_string(&reply) else {
                    break;
                };
                text.push('\n');
                if sw.write_all(text.as_bytes()).await.is_err() {
                    break;
                }
            }
        });

        client
    }

    #[tokio::test]
    async fn wait_mpv_initial_entry_started_succeeds_after_delayed_start() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let polls = Arc::new(AtomicUsize::new(0));
        let polls_c = Arc::clone(&polls);
        let client = spawn_mock_mpv_client(move |cmd| {
            let prop =
                cmd.get(1).and_then(serde_json::Value::as_str).unwrap_or("");
            assert_eq!(prop, "playlist-playing-pos");
            let n = polls_c.fetch_add(1, Ordering::SeqCst);
            if n < 2 {
                serde_json::json!({"error": "success", "data": -1})
            } else {
                serde_json::json!({"error": "success", "data": 0})
            }
        });

        let ready = super::wait_mpv_initial_entry_started(
            &client,
            std::time::Duration::from_millis(200),
            std::time::Duration::from_millis(5),
        )
        .await;
        assert!(ready);
        assert_eq!(polls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn wait_mpv_initial_entry_started_falls_back_to_playlist_pos() {
        let client = spawn_mock_mpv_client(move |cmd| {
            let prop =
                cmd.get(1).and_then(serde_json::Value::as_str).unwrap_or("");
            if prop == "playlist-playing-pos" {
                serde_json::json!({"error": "property not found"})
            } else {
                assert_eq!(prop, "playlist-pos");
                serde_json::json!({"error": "success", "data": 0})
            }
        });

        let ready = super::wait_mpv_initial_entry_started(
            &client,
            std::time::Duration::from_millis(100),
            std::time::Duration::from_millis(5),
        )
        .await;
        assert!(ready);
    }

    #[tokio::test]
    async fn wait_mpv_initial_entry_started_returns_false_on_timeout() {
        let client = spawn_mock_mpv_client(
            move |_| serde_json::json!({"error": "success", "data": -1}),
        );

        let ready = super::wait_mpv_initial_entry_started(
            &client,
            std::time::Duration::from_millis(30),
            std::time::Duration::from_millis(5),
        )
        .await;
        assert!(!ready);
    }

    #[tokio::test]
    async fn wait_mpv_initial_entry_started_returns_false_on_disconnect() {
        let (client_io, server_io) = tokio::io::duplex(64);
        drop(server_io);
        let (r, w) = tokio::io::split(client_io);
        let client =
            etlp_player::MpvClient::from_halves(Box::new(r), Box::new(w), None);

        let ready = super::wait_mpv_initial_entry_started(
            &client,
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(5),
        )
        .await;
        assert!(!ready);
    }

    #[tokio::test]
    async fn clear_mpv_start_props_clears_sub_files_and_start() {
        use std::sync::Arc;

        let seen = Arc::new(std::sync::Mutex::new(Vec::<(
            String,
            serde_json::Value,
        )>::new()));
        let seen_c = Arc::clone(&seen);
        let client = spawn_mock_mpv_client(move |cmd| {
            if cmd.first().and_then(serde_json::Value::as_str)
                == Some("set_property")
                && let (Some(prop), Some(val)) =
                    (cmd.get(1).and_then(serde_json::Value::as_str), cmd.get(2))
                && let Ok(mut guard) = seen_c.lock()
            {
                guard.push((prop.to_owned(), val.clone()));
            }
            serde_json::json!({"error": "success", "data": null})
        });

        super::clear_mpv_start_props(&client, false).await;

        let props = seen.lock().map(|g| g.clone()).unwrap_or_default();
        assert!(
            props
                .contains(&("options/start".into(), serde_json::json!("none")))
        );
        assert!(props.contains(&("start".into(), serde_json::json!("none"))));
        assert!(
            props
                .contains(&("options/sub-files".into(), serde_json::json!([])))
        );
        assert!(props.contains(&("sub-files".into(), serde_json::json!([]))));
    }

    async fn spawn_mock_http_server(
        search_status: u16,
        search_body: &'static str,
        tmdb_ep_air_date: &'static str,
    ) -> Result<
        (String, std::sync::Arc<std::sync::atomic::AtomicUsize>),
        std::io::Error,
    > {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let search_calls = Arc::new(AtomicUsize::new(0));
        let calls_bg = Arc::clone(&search_calls);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let calls_conn = Arc::clone(&calls_bg);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(
                        buf.get(..n).unwrap_or_default(),
                    );
                    let first_line = req.lines().next().unwrap_or("");
                    let (status, body) = if first_line
                        .contains("/search/subjects")
                    {
                        calls_conn.fetch_add(1, Ordering::SeqCst);
                        (search_status, search_body.to_owned())
                    } else if first_line.contains("/episode/") {
                        (200, format!(r#"{{"air_date":"{tmdb_ep_air_date}"}}"#))
                    } else if first_line.contains("/alternative_titles") {
                        (200, r#"{"results":[]}"#.to_owned())
                    } else {
                        (
                            200,
                            r#"{"original_name":"","first_air_date":"2024-05-01","genres":[]}"#.to_owned(),
                        )
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        Ok((format!("http://{addr}"), search_calls))
    }

    #[tokio::test]
    async fn resolve_bangumi_subject_propagates_transient_err_without_date_retry()
     {
        let Ok((base_url, search_calls)) = spawn_mock_http_server(
            500,
            r#"{"title":"Internal Error"}"#,
            "2024-05-01",
        )
        .await
        else {
            return;
        };
        let proxy = etlp_sync::SyncProxy::new(None, None, false);
        let Ok(api) = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            &base_url,
            etlp_sync::new_bgm_read_cache(),
            proxy.clone(),
        ) else {
            return;
        };
        let Ok(tmdb) = etlp_sync::TmdbClient::new("k", &base_url, proxy) else {
            return;
        };
        let mut data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "TestSeries".into(),
            season_number: Some(1),
            index: Some(1),
            ..Default::default()
        };
        data.genres.push("Animation".into());
        let mut series_ids = std::collections::BTreeMap::new();
        series_ids.insert("Tmdb".into(), "12345".into());
        let mut cache = etlp_sync::SubjectCache::default();
        let mut scrape_cache = etlp_sync::bangumi_web::ScrapeCache::default();
        let cache_path =
            std::path::PathBuf::from("nonexistent_test_cache.json");
        let mut diag = crate::sync_notify::BangumiSyncDiagnostic::default();

        let res = super::resolve_bangumi_subject(
            &api,
            &tmdb,
            &data,
            1,
            Some("2024-05-03".into()),
            Some("2024-05-01".into()),
            true,
            etlp_config::DatePreference::Tmdb,
            "",
            &[],
            &series_ids,
            &mut cache,
            &cache_path,
            &mut scrape_cache,
            &mut diag,
        )
        .await;

        assert!(res.is_err());
        assert_eq!(search_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        // The TMDB id known before the failing search is captured for the
        // failure diagnostic.
        assert_eq!(diag.tmdb_id.as_deref(), Some("12345"));
        assert!(!diag.subject_map_hit);
    }

    #[tokio::test]
    async fn resolve_bangumi_subject_returns_ok_none_on_empty_search() {
        let Ok((base_url, search_calls)) = spawn_mock_http_server(
            200,
            r#"{"total":0,"data":[]}"#,
            "2024-05-01",
        )
        .await
        else {
            return;
        };
        let proxy = etlp_sync::SyncProxy::new(None, None, false);
        let Ok(api) = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            &base_url,
            etlp_sync::new_bgm_read_cache(),
            proxy.clone(),
        ) else {
            return;
        };
        let Ok(tmdb) = etlp_sync::TmdbClient::new("k", &base_url, proxy) else {
            return;
        };
        let mut data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "MissingSeries".into(),
            season_number: Some(1),
            index: Some(1),
            ..Default::default()
        };
        data.genres.push("Animation".into());
        let mut series_ids = std::collections::BTreeMap::new();
        series_ids.insert("Tmdb".into(), "12345".into());
        let mut cache = etlp_sync::SubjectCache::default();
        let mut scrape_cache = etlp_sync::bangumi_web::ScrapeCache::default();
        let cache_path =
            std::path::PathBuf::from("nonexistent_test_cache.json");

        let mut diag = crate::sync_notify::BangumiSyncDiagnostic::default();

        let res = super::resolve_bangumi_subject(
            &api,
            &tmdb,
            &data,
            1,
            Some("2024-05-03".into()),
            Some("2024-05-01".into()),
            true,
            etlp_config::DatePreference::Tmdb,
            "",
            &[],
            &series_ids,
            &mut cache,
            &cache_path,
            &mut scrape_cache,
            &mut diag,
        )
        .await;

        assert!(matches!(res, Ok(super::ResolveBangumiOutcome::Unmatched)));
        assert_eq!(diag.tmdb_id.as_deref(), Some("12345"));
        // Stage 1/2/3 all ran and returned empty cleanly (3 calls; alternate
        // date retry hits scrape_cache with the same search floor window).
        assert_eq!(search_calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn resolve_bangumi_subject_subject_cache_is_scoped_by_server() {
        let Ok((base_url, search_calls)) = spawn_mock_http_server(
            200,
            r#"{"total":0,"data":[]}"#,
            "2024-05-01",
        )
        .await
        else {
            return;
        };
        let proxy = etlp_sync::SyncProxy::new(None, None, false);
        let Ok(api) = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            &base_url,
            etlp_sync::new_bgm_read_cache(),
            proxy.clone(),
        ) else {
            return;
        };
        let Ok(tmdb) = etlp_sync::TmdbClient::new("k", &base_url, proxy) else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let cache_path = dir.path().join("bgm_subjects.json");
        let mut cache = etlp_sync::SubjectCache::default();
        cache
            .insert("server-a.test", "42", 1, 1, 777, &cache_path)
            .unwrap();

        let mut data = PlaybackData {
            item_type: "Episode".into(),
            netloc: "SERVER-A.TEST".into(),
            series_name: "TestSeries".into(),
            series_id: "42".into(),
            season_number: Some(1),
            index: Some(1),
            ..Default::default()
        };
        data.genres.push("Animation".into());
        let mut series_ids = std::collections::BTreeMap::new();
        series_ids.insert("Tmdb".into(), "12345".into());
        let mut scrape_cache = etlp_sync::bangumi_web::ScrapeCache::default();
        let mut diag = crate::sync_notify::BangumiSyncDiagnostic::default();

        let hit = super::resolve_bangumi_subject(
            &api,
            &tmdb,
            &data,
            1,
            Some("2024-05-03".into()),
            Some("2024-05-01".into()),
            true,
            etlp_config::DatePreference::Tmdb,
            "",
            &[],
            &series_ids,
            &mut cache,
            &cache_path,
            &mut scrape_cache,
            &mut diag,
        )
        .await;
        assert!(matches!(
            hit,
            Ok(super::ResolveBangumiOutcome::Matched(
                super::BangumiTarget {
                    subject_id: 777,
                    ..
                }
            ))
        ));
        assert_eq!(search_calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        // The same series_id on a different server must not reuse server A's
        // cached subject.
        data.netloc = "server-b.test".into();
        let miss = super::resolve_bangumi_subject(
            &api,
            &tmdb,
            &data,
            1,
            Some("2024-05-03".into()),
            Some("2024-05-01".into()),
            true,
            etlp_config::DatePreference::Tmdb,
            "",
            &[],
            &series_ids,
            &mut cache,
            &cache_path,
            &mut scrape_cache,
            &mut diag,
        )
        .await;
        assert!(matches!(miss, Ok(super::ResolveBangumiOutcome::Unmatched)));
        assert!(search_calls.load(std::sync::atomic::Ordering::SeqCst) > 0);
    }

    #[test]
    fn collect_all_not_found_indices_maps_movies_shows_and_unattributed() {
        let items = vec![
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Movie,
                ids: etlp_sync::TraktIds {
                    tmdb: Some(111),
                    ..Default::default()
                },
                episode: None,
                watched_at: None,
            },
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tmdb: Some(222),
                    ..Default::default()
                },
                episode: Some(etlp_sync::TraktEpisode {
                    season: 1,
                    number: 3,
                }),
                watched_at: None,
            },
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tmdb: Some(222),
                    ..Default::default()
                },
                episode: Some(etlp_sync::TraktEpisode {
                    season: 1,
                    number: 4,
                }),
                watched_at: None,
            },
        ];
        let resp = serde_json::json!({
            "not_found": {
                "movies": [{ "ids": { "tmdb": 111 } }],
                "shows": [{
                    "ids": { "tmdb": 222 },
                    "seasons": [{ "number": 1, "episodes": [{ "number": 4 }] }]
                }],
                "episodes": [{ "ids": { "tvdb": 999 } }]
            }
        });
        let (matched, unattributed) =
            super::collect_all_not_found_indices(&items, &resp);
        assert!(matched.contains(&0));
        assert!(!matched.contains(&1));
        assert!(matched.contains(&2));
        assert!(unattributed);
    }

    #[test]
    fn collect_all_not_found_episodes_ignores_show_plus_episode_items() {
        let items = vec![
            // Episode-id item (episode: None) with tvdb=42.
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tvdb: Some(42),
                    ..Default::default()
                },
                episode: None,
                watched_at: None,
            },
            // Show+episode item (episode: Some) whose show also has tvdb=42.
            etlp_sync::TraktHistoryItem {
                kind: etlp_sync::TraktItemKind::Episode,
                ids: etlp_sync::TraktIds {
                    tvdb: Some(42),
                    ..Default::default()
                },
                episode: Some(etlp_sync::TraktEpisode {
                    season: 1,
                    number: 1,
                }),
                watched_at: None,
            },
        ];
        let resp = serde_json::json!({
            "not_found": {
                "episodes": [{ "ids": { "tvdb": 42 } }]
            }
        });
        let (matched, unattributed) =
            super::collect_all_not_found_indices(&items, &resp);
        assert!(matched.contains(&0));
        assert!(!matched.contains(&1));
        assert!(!unattributed);
    }

    #[tokio::test]
    async fn history_fallback_success_not_polluted_by_attributed_movie_not_found()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        // Primary batch: Ep A (idx 0) in not_found.episodes + Movie B (idx 1) in not_found.movies.
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "episodes": [{ "ids": { "tvdb": 1001 } }],
                "movies": [{ "ids": { "tmdb": 2002 } }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 0 },
                    "not_found": {
                        "movies": [{ "ids": { "tmdb": 2002 } }],
                        "shows": [],
                        "episodes": [{ "ids": { "tvdb": 1001 } }]
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        // Fallback batch: Ep A succeeds via show ids + S1E5.
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "shows": [{
                    "ids": { "tvdb": 9001 },
                    "seasons": [{ "number": 1, "episodes": [{ "number": 5 }] }]
                }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 1 },
                    "not_found": { "movies": [], "shows": [], "episodes": [] }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;

        let ep_data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            series_id: "99".into(),
            season_number: Some(1),
            index: Some(5),
            item_type: "Episode".into(),
            media_title: "Show S1E5".into(),
            ..PlaybackData::default()
        };
        let movie_data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            item_type: "Movie".into(),
            media_title: "Missing Movie".into(),
            ..PlaybackData::default()
        };
        let queued = vec![
            (
                &ep_data,
                etlp_sync::TraktHistoryItem {
                    kind: etlp_sync::TraktItemKind::Episode,
                    ids: etlp_sync::TraktIds {
                        tvdb: Some(1001),
                        ..Default::default()
                    },
                    episode: None,
                    watched_at: None,
                },
            ),
            (
                &movie_data,
                etlp_sync::TraktHistoryItem {
                    kind: etlp_sync::TraktItemKind::Movie,
                    ids: etlp_sync::TraktIds {
                        tmdb: Some(2002),
                        ..Default::default()
                    },
                    episode: None,
                    watched_at: None,
                },
            ),
        ];
        let mut cache = super::ShowIdsCache::new();
        cache.insert(
            ("http".into(), "emby.test".into(), "99".into()),
            Some(etlp_sync::TraktIds {
                tvdb: Some(9001),
                ..Default::default()
            }),
        );

        let outcome = super::add_history_with_fallback_tracked(
            &state, &api, &queued, &mut cache,
        )
        .await;
        assert!(outcome.primary_err.is_none());
        assert!(outcome.retry_errors.is_empty());
        assert!(!outcome.had_global_unmatched);
        assert!(outcome.succeeded_indices.contains(&0));
        assert!(!outcome.unmatched_indices.contains(&0));
        assert!(outcome.unmatched_indices.contains(&1));
        assert!(!outcome.succeeded_indices.contains(&1));
        Ok(())
    }

    #[tokio::test]
    async fn history_retry_error_is_scoped_to_fallback_indices_only()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        // Primary batch: Movie A (idx 0) not_found.movies + Ep B (idx 1) not_found.episodes.
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "movies": [{ "ids": { "tmdb": 3001 } }],
                "episodes": [{ "ids": { "tvdb": 3002 } }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 0 },
                    "not_found": {
                        "movies": [{ "ids": { "tmdb": 3001 } }],
                        "shows": [],
                        "episodes": [{ "ids": { "tvdb": 3002 } }]
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        // Fallback batch for Ep B fails with 400 (non-retriable HTTP error).
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "shows": [{
                    "ids": { "tvdb": 9002 },
                    "seasons": [{ "number": 2, "episodes": [{ "number": 3 }] }]
                }]
            })))
            .respond_with(ResponseTemplate::new(400))
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;

        let movie_data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            item_type: "Movie".into(),
            media_title: "Missing Movie".into(),
            ..PlaybackData::default()
        };
        let ep_data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            series_id: "88".into(),
            season_number: Some(2),
            index: Some(3),
            item_type: "Episode".into(),
            media_title: "Show S2E3".into(),
            ..PlaybackData::default()
        };
        let queued = vec![
            (
                &movie_data,
                etlp_sync::TraktHistoryItem {
                    kind: etlp_sync::TraktItemKind::Movie,
                    ids: etlp_sync::TraktIds {
                        tmdb: Some(3001),
                        ..Default::default()
                    },
                    episode: None,
                    watched_at: None,
                },
            ),
            (
                &ep_data,
                etlp_sync::TraktHistoryItem {
                    kind: etlp_sync::TraktItemKind::Episode,
                    ids: etlp_sync::TraktIds {
                        tvdb: Some(3002),
                        ..Default::default()
                    },
                    episode: None,
                    watched_at: None,
                },
            ),
        ];
        let mut cache = super::ShowIdsCache::new();
        cache.insert(
            ("http".into(), "emby.test".into(), "88".into()),
            Some(etlp_sync::TraktIds {
                tvdb: Some(9002),
                ..Default::default()
            }),
        );

        let outcome = super::add_history_with_fallback_tracked(
            &state, &api, &queued, &mut cache,
        )
        .await;
        assert!(outcome.primary_err.is_none());
        assert!(!outcome.had_global_unmatched);
        assert!(outcome.succeeded_indices.is_empty());
        // Movie A (idx 0): unmatched only, no retry_error bleed-over.
        assert!(outcome.unmatched_indices.contains(&0));
        assert!(!outcome.retry_errors.contains_key(&0));
        // Ep B (idx 1): has retry_error attributed specifically to idx 1.
        assert!(outcome.retry_errors.contains_key(&1));
        Ok(())
    }

    #[test]
    fn outcome_marks_unmatched_never_flags_succeeded_items() {
        let mut outcome = super::HistoryBatchOutcome {
            had_global_unmatched: true,
            ..Default::default()
        };
        outcome.succeeded_indices.insert(0);
        outcome.unmatched_indices.insert(1);
        assert!(!super::outcome_marks_unmatched(&outcome, 0));
        assert!(super::outcome_marks_unmatched(&outcome, 1));
        // Without the global flag, only explicitly unmatched indices count.
        outcome.had_global_unmatched = false;
        assert!(!super::outcome_marks_unmatched(&outcome, 2));
        assert!(super::outcome_marks_unmatched(&outcome, 1));
    }

    #[tokio::test]
    async fn history_successful_fallback_not_polluted_by_unattributed_items()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        // Primary batch: Ep A (tvdb 4001) not_found; Movie B is neither added
        // nor listed in not_found (unverifiable), so had_global_unmatched is
        // set while Ep A's fallback later succeeds.
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "movies": [{ "ids": { "tmdb": 4002 } }],
                "episodes": [{ "ids": { "tvdb": 4001 } }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 0 },
                    "not_found": {
                        "movies": [],
                        "shows": [],
                        "episodes": [{ "ids": { "tvdb": 4001 } }]
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "shows": [{
                    "ids": { "tvdb": 9401 },
                    "seasons": [{ "number": 1, "episodes": [{ "number": 1 }] }]
                }]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 1 },
                    "not_found": {
                        "movies": [],
                        "shows": [],
                        "episodes": []
                    }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;

        let ep_data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            series_id: "91".into(),
            season_number: Some(1),
            index: Some(1),
            item_type: "Episode".into(),
            media_title: "Show S1E1".into(),
            ..PlaybackData::default()
        };
        let movie_data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            item_type: "Movie".into(),
            media_title: "Unverifiable Movie".into(),
            ..PlaybackData::default()
        };
        let queued = vec![
            (
                &ep_data,
                etlp_sync::TraktHistoryItem {
                    kind: etlp_sync::TraktItemKind::Episode,
                    ids: etlp_sync::TraktIds {
                        tvdb: Some(4001),
                        ..Default::default()
                    },
                    episode: None,
                    watched_at: None,
                },
            ),
            (
                &movie_data,
                etlp_sync::TraktHistoryItem {
                    kind: etlp_sync::TraktItemKind::Movie,
                    ids: etlp_sync::TraktIds {
                        tmdb: Some(4002),
                        ..Default::default()
                    },
                    episode: None,
                    watched_at: None,
                },
            ),
        ];
        let mut cache = super::ShowIdsCache::new();
        cache.insert(
            ("http".into(), "emby.test".into(), "91".into()),
            Some(etlp_sync::TraktIds {
                tvdb: Some(9401),
                ..Default::default()
            }),
        );

        let outcome = super::add_history_with_fallback_tracked(
            &state, &api, &queued, &mut cache,
        )
        .await;
        assert!(outcome.primary_err.is_none());
        assert!(outcome.had_global_unmatched);
        assert!(outcome.succeeded_indices.contains(&0));
        assert!(!outcome.unmatched_indices.contains(&0));
        assert!(outcome.unmatched_indices.contains(&1));
        assert!(!outcome.succeeded_indices.contains(&1));
        assert!(!super::outcome_marks_unmatched(&outcome, 0));
        assert!(super::outcome_marks_unmatched(&outcome, 1));
        Ok(())
    }

    #[tokio::test]
    async fn shared_show_ids_cache_prevents_repeat_media_server_lookup() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emby/Users/U/Items/S1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "S1",
                    "ProviderIds": { "Tvdb": "459627", "Tmdb": "79123" }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (state, _dir) = test_state();
        let data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: server.address().to_string(),
            api_key: "tok".into(),
            user_id: "U".into(),
            series_id: "S1".into(),
            ..PlaybackData::default()
        };

        // Simulate two separate settlement batches (fresh per-sync cache each).
        let mut cache1 = super::ShowIdsCache::new();
        let ids1 =
            super::fetch_series_trakt_ids_cached(&state, &data, &mut cache1)
                .await
                .expect("lookup should succeed")
                .expect("first lookup should resolve series ids");
        let mut cache2 = super::ShowIdsCache::new();
        let ids2 =
            super::fetch_series_trakt_ids_cached(&state, &data, &mut cache2)
                .await
                .expect("lookup should succeed")
                .expect("second lookup should hit shared cache");
        assert_eq!(ids1.tvdb, Some(459627));
        assert_eq!(ids2.tvdb, Some(459627));
        assert_eq!(ids2.tmdb, Some(79123));
    }

    #[tokio::test]
    async fn shared_show_ids_cache_does_not_cache_failed_lookups() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emby/Users/U/Items/S1"))
            .respond_with(ResponseTemplate::new(404))
            .expect(2)
            .mount(&server)
            .await;

        let (state, _dir) = test_state();
        let data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: server.address().to_string(),
            api_key: "tok".into(),
            user_id: "U".into(),
            series_id: "S1".into(),
            ..PlaybackData::default()
        };

        // A failed lookup must not be negatively cached across settlements:
        // both attempts must reach the media server so recovery is immediate.
        let mut cache1 = super::ShowIdsCache::new();
        assert_eq!(
            super::fetch_series_trakt_ids_cached(&state, &data, &mut cache1)
                .await
                .err(),
            Some(crate::sync_notify::REASON_MEDIA_SERVER_NOT_FOUND)
        );
        let mut cache2 = super::ShowIdsCache::new();
        assert_eq!(
            super::fetch_series_trakt_ids_cached(&state, &data, &mut cache2)
                .await
                .err(),
            Some(crate::sync_notify::REASON_MEDIA_SERVER_NOT_FOUND)
        );
    }

    #[tokio::test]
    async fn show_ids_cache_memoizes_failed_lookup_per_sync() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emby/Users/U/Items/S1"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let (state, _dir) = test_state();
        let data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: server.address().to_string(),
            api_key: "tok".into(),
            user_id: "U".into(),
            series_id: "S1".into(),
            ..PlaybackData::default()
        };

        let mut cache = super::ShowIdsCache::new();
        assert_eq!(
            super::fetch_series_trakt_ids_cached(&state, &data, &mut cache)
                .await
                .err(),
            Some(crate::sync_notify::REASON_MEDIA_SERVER_NOT_FOUND)
        );
        // A second lookup in the same settlement must reuse the memoized
        // failure without hitting the media server again.
        assert_eq!(
            super::fetch_series_trakt_ids_cached(&state, &data, &mut cache)
                .await
                .err(),
            Some(crate::sync_notify::REASON_MEDIA_SERVER_NOT_FOUND)
        );
    }

    #[test]
    fn retain_backfill_skips_episodes_already_queued_as_current() {
        let data = PlaybackData {
            scheme: "http".into(),
            netloc: "emby.test".into(),
            series_id: "S1".into(),
            series_name: "Show".into(),
            season_number: Some(1),
            index: Some(6),
            ..PlaybackData::default()
        };
        let current_item = etlp_sync::TraktHistoryItem {
            kind: etlp_sync::TraktItemKind::Episode,
            ids: etlp_sync::TraktIds::default(),
            episode: None,
            watched_at: None,
        };
        let current_items = vec![(&data, current_item.clone())];
        let mut backfill_items = vec![
            super::BackfillEntry {
                primary: current_item.clone(),
                fallback: None,
            },
            super::BackfillEntry {
                primary: current_item,
                fallback: None,
            },
        ];
        let mut backfill_meta = vec![(&data, 5, None), (&data, 6, None)];

        super::retain_backfill_not_in_current(
            &mut backfill_items,
            &mut backfill_meta,
            &current_items,
        );

        assert_eq!(backfill_items.len(), 1);
        assert_eq!(backfill_meta.len(), 1);
        assert_eq!(backfill_meta.first().map(|m| m.1), Some(5));
    }

    #[test]
    fn clean_movie_title_prefers_item_name_and_strips_filename() {
        let with_item = PlaybackData {
            item_name: " 千与千寻 ".into(),
            media_title: "Spirited Away  |  2001.mkv".into(),
            ..PlaybackData::default()
        };
        assert_eq!(super::clean_movie_title(&with_item), "千与千寻");

        let media_only = PlaybackData {
            media_title: "Spirited Away  |  2001.mkv".into(),
            ..PlaybackData::default()
        };
        assert_eq!(super::clean_movie_title(&media_only), "Spirited Away");

        let empty = PlaybackData::default();
        assert_eq!(super::clean_movie_title(&empty), "");
    }

    #[test]
    fn s0_and_e0_episodes_without_ids_are_noop_specials() {
        let season0 = PlaybackData {
            season_number: Some(0),
            index: Some(3),
            ..PlaybackData::default()
        };
        let ep0 = PlaybackData {
            season_number: Some(1),
            index: Some(0),
            ..PlaybackData::default()
        };
        let normal = PlaybackData {
            season_number: Some(1),
            index: Some(1),
            ..PlaybackData::default()
        };
        assert!(super::is_s0_or_e0_episode(
            etlp_sync::TraktItemKind::Episode,
            &season0
        ));
        assert!(super::is_s0_or_e0_episode(
            etlp_sync::TraktItemKind::Episode,
            &ep0
        ));
        assert!(!super::is_s0_or_e0_episode(
            etlp_sync::TraktItemKind::Episode,
            &normal
        ));
        assert!(!super::is_s0_or_e0_episode(
            etlp_sync::TraktItemKind::Movie,
            &season0
        ));
    }

    #[tokio::test]
    async fn resolve_show_target_failure_is_memoized_within_settlement()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/tmdb/999999"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([])),
            )
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;
        let data = PlaybackData {
            scheme: "http".into(),
            netloc: "emby.local:8096".into(),
            series_id: "series-miss".into(),
            ..PlaybackData::default()
        };
        let mut show_ids = etlp_sync::TraktIds {
            tmdb: Some(999999),
            ..Default::default()
        };
        let mut cache = super::ShowIdsCache::new();

        let first = super::resolve_and_cache_show_target(
            &state,
            &api,
            &data,
            &mut show_ids,
            &mut cache,
        )
        .await;
        assert!(first.is_none());

        // Second lookup in the same settlement hits per-settlement negative
        // cache (`expect(1)` on the mock guarantees zero extra HTTP calls).
        let second = super::resolve_and_cache_show_target(
            &state,
            &api,
            &data,
            &mut show_ids,
            &mut cache,
        )
        .await;
        assert!(second.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn trakt_item_url_fallback_does_not_pollute_shared_show_cache()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/tmdb/55555"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!([{
                    "type": "show",
                    "show": {
                        "ids": {
                            "trakt": 8888,
                            "slug": "fallback-show",
                            "tmdb": 55555
                        }
                    }
                }]),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;
        let data = PlaybackData {
            server: Server::Plex,
            scheme: "http".into(),
            netloc: "plex.local:32400".into(),
            series_id: "series-plex".into(),
            ..PlaybackData::default()
        };
        let item = etlp_sync::TraktHistoryItem {
            kind: etlp_sync::TraktItemKind::Episode,
            ids: etlp_sync::TraktIds {
                tmdb: Some(55555),
                ..Default::default()
            },
            episode: Some(etlp_sync::TraktEpisode {
                season: 1,
                number: 1,
            }),
            watched_at: None,
        };
        let mut cache = super::ShowIdsCache::new();
        let url = super::trakt_item_url(
            &state, &api, &data, &item, &mut cache, false,
        )
        .await;
        assert_eq!(
            url.as_deref(),
            Some("https://app.trakt.tv/shows/fallback-show")
        );
        // Must NOT write fallback item IDs into the process-wide show cache.
        let shared_key = (
            data.scheme.clone(),
            data.netloc.clone(),
            data.series_id.clone(),
        );
        assert!(super::shared_show_ids_get(&state, &shared_key).is_none());
        Ok(())
    }

    #[test]
    fn build_bangumi_mapping_hint_handles_providers_seasons_and_movies() {
        let mut ids = std::collections::BTreeMap::new();
        ids.insert("Imdb".to_owned(), "tt1234567".to_owned());
        ids.insert("Tvdb".to_owned(), "98765".to_owned());
        ids.insert("Tmdb".to_owned(), "12345".to_owned());

        // Prefers Tmdb over Tvdb/Imdb for TV with season >= 1.
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(1), false).as_deref(),
            Some("tmdb:12345|type:tv|S1 -> bgm:")
        );
        // Movie uses type:movie without season suffix.
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(1), true).as_deref(),
            Some("tmdb:12345|type:movie -> bgm:")
        );
        // S0 special is rejected by bangumi_map, so no invalid hint is emitted.
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(0), false),
            None
        );
        // Missing season on TV falls back to default season syntax.
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, None, false).as_deref(),
            Some("tmdb:12345|type:tv -> bgm:")
        );
        // Falls back to Tvdb then Imdb when Tmdb is absent.
        ids.remove("Tmdb");
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(2), false).as_deref(),
            Some("tvdb:98765|type:tv|S2 -> bgm:")
        );
        ids.remove("Tvdb");
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(3), false).as_deref(),
            Some("imdb:tt1234567|type:tv|S3 -> bgm:")
        );
        // Malformed Tmdb (non-numeric) is skipped in favour of valid Tvdb.
        ids.insert("Tmdb".to_owned(), "abc?lang=zh".to_owned());
        ids.insert("Tvdb".to_owned(), "98765".to_owned());
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(2), false).as_deref(),
            Some("tvdb:98765|type:tv|S2 -> bgm:")
        );
        // Malformed Imdb (missing `tt`) yields None when no other valid ID exists.
        ids.clear();
        ids.insert("Imdb".to_owned(), "1234567".to_owned());
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(1), false),
            None
        );
        // Empty map yields None.
        ids.clear();
        assert_eq!(
            super::build_bangumi_mapping_hint(&ids, Some(1), false),
            None
        );
    }

    #[test]
    fn sync_batch_report_orders_failures_and_current_ahead_of_backfill() {
        use crate::sync_notify::{SyncOutcome, SyncPlatform};

        let mut report = super::SyncBatchReport::default();

        // Alphabetically earlier group: backfill-only.
        let backfill_only_data = PlaybackData {
            item_type: "Episode".into(),
            series_id: "series-aaa".into(),
            series_name: "AAA 旧剧".into(),
            media_title: "第1集".into(),
            season_number: Some(1),
            ..PlaybackData::default()
        };
        {
            let sr = report
                .group_mut(&backfill_only_data)
                .bangumi_subject_mut(10);
            sr.target_title = "AAA 旧剧".to_owned();
            sr.backfill_eps.extend([1, 2, 3]);
        }

        // Alphabetically later group: has backfill subject (id=100), current
        // subject (id=200), and group-level unmatched error with mapping hint.
        let current_data = PlaybackData {
            item_type: "Episode".into(),
            series_id: "series-zzz".into(),
            series_name: "ZZZ 凡人修仙传".into(),
            media_title: "第204集".into(),
            season_number: Some(1),
            ..PlaybackData::default()
        };
        {
            let g = report.group_mut(&current_data);
            let sr_old = g.bangumi_subject_mut(100);
            sr_old.target_title = "凡人修仙传 第一部".to_owned();
            sr_old.backfill_eps.extend([1, 2]);

            let sr_cur = g.bangumi_subject_mut(200);
            sr_cur.target_title = "凡人修仙传 第五季".to_owned();
            sr_cur.current_eps.push(204);

            let mut provider_ids = std::collections::BTreeMap::new();
            provider_ids.insert("Tmdb".to_owned(), "4242".to_owned());
            g.push_bangumi_unmatched(&provider_ids, Some(1));
        }

        let summary = report.into_summary();
        assert_eq!(summary.items.len(), 2);

        // Current/error record is promoted ahead of backfill-only record.
        let first = summary.items.first();
        assert_eq!(
            first.map(|r| r.series_title.as_str()),
            Some("ZZZ 凡人修仙传")
        );
        let results = first.map(|r| r.results.as_slice()).unwrap_or(&[]);
        assert_eq!(results.len(), 3);

        // Within the record: group-level Failed (priority 0) -> current subject (priority 1) -> backfill subject (priority 2).
        assert!(matches!(
            results.first(),
            Some(r) if r.platform == SyncPlatform::Bangumi
                && matches!(
                    &r.outcome,
                    SyncOutcome::Failed {
                        open_mapping: true,
                        mapping_hint: Some(hint),
                        url: None,
                        ..
                    } if hint == "tmdb:4242|type:tv|S1 -> bgm:"
                )
        ));
        assert!(matches!(
            results.get(1),
            Some(r) if matches!(
                &r.outcome,
                SyncOutcome::Succeeded { target_title, .. } if target_title == "凡人修仙传 第五季"
            )
        ));
        assert!(matches!(
            results.get(2),
            Some(r) if matches!(
                &r.outcome,
                SyncOutcome::Succeeded { target_title, .. } if target_title == "凡人修仙传 第一部"
            )
        ));
    }

    #[tokio::test]
    async fn history_dedup_counts_duplicate_entries_once_when_added_once()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sync/history"))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                serde_json::json!({
                    "added": { "movies": 0, "episodes": 1 },
                    "not_found": { "movies": [], "shows": [], "episodes": [] }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;
        let ep_data = PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "emby.test".into(),
            series_id: "77".into(),
            season_number: Some(1),
            index: Some(2),
            item_type: "Episode".into(),
            media_title: "Show S1E2".into(),
            ..PlaybackData::default()
        };
        let item = etlp_sync::TraktHistoryItem {
            kind: etlp_sync::TraktItemKind::Episode,
            ids: etlp_sync::TraktIds {
                tvdb: Some(5555),
                ..Default::default()
            },
            episode: None,
            watched_at: None,
        };
        let queued = vec![(&ep_data, item.clone()), (&ep_data, item)];
        let mut cache = super::ShowIdsCache::new();

        let outcome = super::add_history_with_fallback_tracked(
            &state, &api, &queued, &mut cache,
        )
        .await;
        assert!(outcome.primary_err.is_none());
        assert!(!outcome.had_global_unmatched);
        assert!(outcome.succeeded_indices.contains(&0));
        assert!(outcome.succeeded_indices.contains(&1));
        assert!(outcome.unmatched_indices.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn resolve_show_target_cached_short_circuits_without_slug()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/tmdb/123456"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let (state, dir) = test_state();
        let token_path = dir.path().join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let api = etlp_sync::TraktApi::new(
            "cid",
            "csec",
            "user",
            &token_path,
            server.uri(),
            etlp_sync::SyncProxy::default(),
        )?;
        let data = PlaybackData {
            scheme: "http".into(),
            netloc: "emby.local:8096".into(),
            series_id: "series-no-slug".into(),
            ..PlaybackData::default()
        };
        let mut show_ids = etlp_sync::TraktIds {
            trakt: Some(77777),
            tmdb: Some(123456),
            ..Default::default()
        };
        let mut cache = super::ShowIdsCache::new();

        let resolved = super::resolve_and_cache_show_target(
            &state,
            &api,
            &data,
            &mut show_ids,
            &mut cache,
        )
        .await;
        assert_eq!(
            resolved,
            Some(etlp_sync::TraktResolvedIds {
                trakt: 77777,
                slug: None,
            })
        );
        Ok(())
    }

    #[test]
    fn reload_config_clears_bangumi_unmatched_only_when_bangumi_or_tmdb_changes()
    -> Result<(), Box<dyn std::error::Error>> {
        let (state, dir) = test_state();
        let config_path = dir.path().join("config.toml");
        let original = std::fs::read_to_string(&config_path)?;
        let key = "bangumi:series:h:1";

        state.mark_bangumi_unmatched(key);
        super::reload_config(&state);
        assert!(
            state.is_bangumi_unmatched(key),
            "unchanged reload must preserve negative cache"
        );

        let updated = format!(
            "{original}\n[bangumi]\nsubject_map = [\"tmdb:1|type:tv -> bgm:2\"]\n"
        );
        std::fs::write(&config_path, &updated)?;
        super::reload_config(&state);
        assert!(
            !state.is_bangumi_unmatched(key),
            "changing [bangumi] must clear negative cache"
        );

        state.mark_bangumi_unmatched(key);
        let tmdb_updated =
            format!("{updated}\n[tmdb]\napi_key = \"test-key\"\n");
        std::fs::write(&config_path, &tmdb_updated)?;
        super::reload_config(&state);
        assert!(
            !state.is_bangumi_unmatched(key),
            "changing [tmdb] must clear negative cache"
        );
        Ok(())
    }

    #[tokio::test]
    async fn record_bangumi_resolve_error_preserves_richer_title_and_url()
    -> Result<(), Box<dyn std::error::Error>> {
        let proxy = etlp_sync::SyncProxy::new(None, None, false);
        let api = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            "http://127.0.0.1:9",
            etlp_sync::new_bgm_read_cache(),
            proxy,
        )?;
        let data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "铁旅！邂逅铁道少女".into(),
            season_number: Some(1),
            index: Some(9),
            ..Default::default()
        };
        let empty_ids = std::collections::BTreeMap::new();

        // New subject inherits locked hint title and direct subject URL.
        let mut r1 = super::SyncBatchReport::default();
        let err1 = etlp_sync::BangumiResolveError {
            error: etlp_sync::SyncError::Api {
                status: 408,
                body: String::new(),
            },
            locked_subject: Some(etlp_sync::LockedSubjectHint {
                subject_id: 590553,
                title: "铁旅！meet with 铁道少女".to_owned(),
            }),
        };
        r1.group_mut(&data)
            .record_bangumi_resolve_error(&api, &err1, &empty_ids, Some(1))
            .await;
        let s1 = r1.into_summary();
        assert!(matches!(
            s1.items.first().and_then(|i| i.results.first()).map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed { target_title, reason, url, .. })
                if target_title == "铁旅！meet with 铁道少女"
                    && reason == "请求超时"
                    && url.as_deref() == Some("https://bgm.tv/subject/590553")
        ));

        // Already-populated richer title for the same subject_id is NOT overwritten.
        let mut r2 = super::SyncBatchReport::default();
        {
            let sr = r2.group_mut(&data).bangumi_subject_mut(590553);
            sr.target_title = "已有中文标题".to_owned();
            sr.current_eps.push(8);
        }
        r2.group_mut(&data)
            .record_bangumi_resolve_error(&api, &err1, &empty_ids, Some(1))
            .await;
        let s2 = r2.into_summary();
        assert!(matches!(
            s2.items.first().and_then(|i| i.results.first()).map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Partial { target_title, reason, url, .. })
                if target_title == "已有中文标题"
                    && reason == "请求超时"
                    && url.as_deref() == Some("https://bgm.tv/subject/590553")
        ));

        // Blank hint title falls back to memory-only cache lookup (zero network I/O)
        // and ultimately keeps series_title alongside the direct subject URL.
        let mut r3 = super::SyncBatchReport::default();
        let err3 = etlp_sync::BangumiResolveError {
            error: etlp_sync::SyncError::Api {
                status: 408,
                body: String::new(),
            },
            locked_subject: Some(etlp_sync::LockedSubjectHint {
                subject_id: 590553,
                title: "   ".to_owned(),
            }),
        };
        r3.group_mut(&data)
            .record_bangumi_resolve_error(&api, &err3, &empty_ids, Some(1))
            .await;
        let s3 = r3.into_summary();
        assert!(matches!(
            s3.items.first().and_then(|i| i.results.first()).map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed { target_title, reason, url, open_mapping, .. })
                if target_title == "铁旅！邂逅铁道少女"
                    && reason == "请求超时"
                    && !open_mapping
                    && url.as_deref() == Some("https://bgm.tv/subject/590553")
        ));

        // HTTP 404 after locking a subject routes to open_mapping (url=None)
        // instead of emitting a "可加 ID 映射" label pointing at a dead subject link.
        let mut provider_ids = std::collections::BTreeMap::new();
        provider_ids.insert("Tmdb".to_owned(), "12345".to_owned());
        let mut r4 = super::SyncBatchReport::default();
        let err4 = etlp_sync::BangumiResolveError {
            error: etlp_sync::SyncError::Api {
                status: 404,
                body: String::new(),
            },
            locked_subject: Some(etlp_sync::LockedSubjectHint {
                subject_id: 590553,
                title: "铁旅！meet with 铁道少女".to_owned(),
            }),
        };
        r4.group_mut(&data)
            .record_bangumi_resolve_error(&api, &err4, &provider_ids, Some(1))
            .await;
        let s4 = r4.into_summary();
        assert!(matches!(
            s4.items.first().and_then(|i| i.results.first()).map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed {
                target_title,
                reason,
                url: None,
                open_mapping: true,
                ..
            }) if target_title == "铁旅！邂逅铁道少女"
                && reason == crate::sync_notify::REASON_UNMATCHED
        ));
        Ok(())
    }

    async fn spawn_sync_bangumi_mock(
        phase2_mode: bool,
    ) -> Result<
        (
            String,
            std::sync::Arc<std::sync::atomic::AtomicUsize>,
            std::sync::Arc<std::sync::atomic::AtomicUsize>,
        ),
        std::io::Error,
    > {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let search_calls = Arc::new(AtomicUsize::new(0));
        let related_calls = Arc::new(AtomicUsize::new(0));
        let search_bg = Arc::clone(&search_calls);
        let related_bg = Arc::clone(&related_calls);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let search_c = Arc::clone(&search_bg);
                let related_c = Arc::clone(&related_bg);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(
                        buf.get(..n).unwrap_or_default(),
                    );
                    let first_line = req.lines().next().unwrap_or("");
                    let (status, body) = if first_line.starts_with("GET /me") {
                        (200, r#"{"username":"u"}"#.to_owned())
                    } else if first_line.contains("/search/subjects") {
                        search_c.fetch_add(1, Ordering::SeqCst);
                        if phase2_mode {
                            (
                                200,
                                r#"{"total":1,"data":[{"id":100,"name":"Show","name_cn":"Show","date":"2024-05-01","rank":10}]}"#.to_owned(),
                            )
                        } else {
                            (400, r#"{"title":"Bad Request"}"#.to_owned())
                        }
                    } else if first_line.contains("/subjects/100/subjects") {
                        related_c.fetch_add(1, Ordering::SeqCst);
                        (400, r#"{"title":"Bad Request"}"#.to_owned())
                    } else if first_line.contains("/subjects/100") {
                        (
                            200,
                            r#"{"id":100,"name":"Show","name_cn":"Show","date":"2024-05-01"}"#.to_owned(),
                        )
                    } else if first_line.contains("/collections/100/episodes") {
                        (
                            200,
                            r#"{"total":1,"data":[{"episode":{"id":3003,"sort":3.0,"ep":3.0,"type":0},"type":2}]}"#.to_owned(),
                        )
                    } else if first_line.contains("/collections/100") {
                        (200, r#"{"type":3}"#.to_owned())
                    } else if first_line.contains("/episodes") {
                        (
                            200,
                            r#"{"total":1,"data":[{"id":3003,"sort":3.0,"ep":3.0,"name":"E3","name_cn":"","airdate":"2024-05-15"}]}"#.to_owned(),
                        )
                    } else {
                        (200, r#"{}"#.to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        Ok((format!("http://{addr}"), search_calls, related_calls))
    }

    #[tokio::test]
    async fn sync_bangumi_phase1_and_phase2_abort_on_resolve_error()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::Ordering;

        let make_ep = |idx: i64, date: &str| {
            let mut d = PlaybackData {
                server: etlp_core::Server::Plex,
                netloc: "plex.local:32400".into(),
                item_type: "Episode".into(),
                item_id: format!("ep-{idx}"),
                series_id: "series-1".into(),
                series_name: "AbortShow".into(),
                media_title: format!("AbortShow E{idx}"),
                season_number: Some(1),
                index: Some(idx),
                premiere_date: Some(date.to_owned()),
                ..Default::default()
            };
            d.genres.push("Animation".into());
            d
        };

        let configure = |state: &crate::state::SharedState| {
            if let Ok(mut cfg) = state.config.write() {
                cfg.bangumi.enabled = true;
                cfg.bangumi.username = "u".into();
                cfg.bangumi.access_token = "t".into();
                cfg.bangumi.enable_host = "plex.local:32400".into();
                cfg.bangumi.title_search_fallback = true;
                cfg.bangumi.history_follow_media_server = true;
                cfg.bangumi.mark_watching = false;
                cfg.bangumi.auto_mark_subject_watched = false;
                cfg.bangumi.genres = String::new();
            }
        };

        // Phase 1: anchor episode 3 fails on search -> `continue` skips Phase 2
        // so episodes 1 and 2 never re-hit `/search/subjects`.
        let (url1, search1, related1) = spawn_sync_bangumi_mock(false).await?;
        let (state1, _dir1) = crate::state::test_helpers::test_state();
        configure(&state1);
        let d1 = make_ep(1, "2024-05-01");
        let d2 = make_ep(2, "2024-05-08");
        let d3 = make_ep(3, "2024-05-15");
        let entries1 = [
            super::SyncEntry {
                stop_sec: 1200,
                progress: 100.0,
                completed: true,
                data: &d1,
            },
            super::SyncEntry {
                stop_sec: 1200,
                progress: 100.0,
                completed: true,
                data: &d2,
            },
            super::SyncEntry {
                stop_sec: 1200,
                progress: 100.0,
                completed: true,
                data: &d3,
            },
        ];
        let mut r1 = super::SyncBatchReport::default();
        super::sync_bangumi_with_base_urls(
            &state1, &entries1, &mut r1, &url1, &url1,
        )
        .await;
        assert_eq!(search1.load(Ordering::SeqCst), 1);
        assert_eq!(related1.load(Ordering::SeqCst), 0);
        let s1 = r1.into_summary();
        assert_eq!(
            s1.items.first().map(|i| i.results.len()),
            Some(1),
            "phase 1 abort should record one failed Bangumi result"
        );

        // Phase 2: anchor episode 3 matches subject 100; remaining episodes 1
        // and 2 miss subject 100's episode dates, episode 1 fails on related
        // probe -> `break` stops Phase 2 so episode 2 is never probed.
        let (url2, search2, related2) = spawn_sync_bangumi_mock(true).await?;
        let (state2, _dir2) = crate::state::test_helpers::test_state();
        configure(&state2);
        let mut r2 = super::SyncBatchReport::default();
        super::sync_bangumi_with_base_urls(
            &state2, &entries1, &mut r2, &url2, &url2,
        )
        .await;
        // Plex has no series-level premiere floor, so Phase 1 searches ep 3's
        // window and Phase 2 searches ep 1's window (2 total); ep 2 is skipped.
        assert_eq!(search2.load(Ordering::SeqCst), 2);
        assert_eq!(related2.load(Ordering::SeqCst), 1);
        let s2 = r2.into_summary();
        assert!(matches!(
            s2.items.first().and_then(|i| i.results.first()).map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed { url, .. })
                if url.as_deref() == Some("https://bgm.tv/subject/100")
        ));
        Ok(())
    }

    #[test]
    fn group_bangumi_error_url_boundaries_are_honest() {
        let mut provider_ids = std::collections::BTreeMap::new();
        provider_ids.insert("Tmdb".to_owned(), "12345".to_owned());
        let data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "铁旅！邂逅铁道少女".into(),
            season_number: Some(1),
            index: Some(9),
            ..Default::default()
        };

        // 1. Plain search timeout gets clean series_title (no S1) + search URL (no split search_url).
        let mut r_search = super::SyncBatchReport::default();
        r_search.group_mut(&data).push_bangumi_search_error(
            "请求超时",
            &provider_ids,
            Some(1),
        );
        let s_search = r_search.into_summary();
        assert!(matches!(
            s_search.items.first().and_then(|i| i.results.first()).map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed { target_title, url, open_mapping, search_url, .. })
                if target_title == "铁旅！邂逅铁道少女"
                    && !open_mapping
                    && search_url.is_none()
                    && url.as_deref().is_some_and(|u| u.starts_with("https://bgm.tv/subject_search/") && u.ends_with("?cat=2"))
        ));

        // 2. Real HTTP 404 (REASON_UNMATCHED) routes to open_mapping with url=None and search_url populated.
        let mut r_404 = super::SyncBatchReport::default();
        r_404.group_mut(&data).push_bangumi_search_error(
            crate::sync_notify::REASON_UNMATCHED,
            &provider_ids,
            Some(1),
        );
        let s_404 = r_404.into_summary();
        assert!(matches!(
            s_404
                .items
                .first()
                .and_then(|i| i.results.first())
                .map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed {
                url: None,
                open_mapping: true,
                search_url: Some(su),
                ..
            }) if su == "https://bgm.tv/subject_search/%E9%93%81%E6%97%85%EF%BC%81%E9%82%82%E9%80%85%E9%93%81%E9%81%93%E5%B0%91%E5%A5%B3?cat=2"
        ));

        // 3. open_mapping + search timeout keeps url=None so mapping jump wins, while exposing search_url.
        let mut r_mixed = super::SyncBatchReport::default();
        let g = r_mixed.group_mut(&data);
        g.push_bangumi_unmatched(&provider_ids, Some(1));
        g.push_bangumi_search_error("请求超时", &provider_ids, Some(1));
        let s_mixed = r_mixed.into_summary();
        assert!(matches!(
            s_mixed.items.first().and_then(|i| i.results.first()).map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed { url: None, open_mapping: true, reason, search_url: Some(su), .. })
                if reason.contains("未匹配到条目")
                    && reason.contains("请求超时")
                    && su == "https://bgm.tv/subject_search/%E9%93%81%E6%97%85%EF%BC%81%E9%82%82%E9%80%85%E9%93%81%E9%81%93%E5%B0%91%E5%A5%B3?cat=2"
        ));

        // 4. verify_token / series_lookup_err via push_bangumi_error stay non-clickable.
        let mut r_plain = super::SyncBatchReport::default();
        r_plain.group_mut(&data).push_bangumi_error("认证已过期");
        let s_plain = r_plain.into_summary();
        assert!(matches!(
            s_plain
                .items
                .first()
                .and_then(|i| i.results.first())
                .map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed {
                url: None,
                open_mapping: false,
                search_url: None,
                ..
            })
        ));

        // 5. open_mapping with empty or path-traversal series titles omits search_url.
        for bad_title in ["", "   ", ".", ".."] {
            let bad_data = PlaybackData {
                item_type: "Episode".into(),
                series_name: bad_title.into(),
                media_title: bad_title.into(),
                season_number: Some(1),
                index: Some(1),
                ..Default::default()
            };
            let mut r_bad = super::SyncBatchReport::default();
            r_bad
                .group_mut(&bad_data)
                .push_bangumi_unmatched(&provider_ids, Some(1));
            let s_bad = r_bad.into_summary();
            assert!(
                matches!(
                    s_bad
                        .items
                        .first()
                        .and_then(|i| i.results.first())
                        .map(|r| &r.outcome),
                    Some(crate::sync_notify::SyncOutcome::Failed {
                        url: None,
                        open_mapping: true,
                        search_url: None,
                        ..
                    })
                ),
                "expected search_url=None for bad title {bad_title:?}"
            );
        }
    }

    #[test]
    fn trakt_outcome_title_is_clean_series_title_without_season_suffix() {
        use crate::sync_notify::{SyncOutcome, SyncPlatform};

        let data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "Demo Show".into(),
            season_number: Some(1),
            index: Some(1),
            ..Default::default()
        };
        let mut report = super::SyncBatchReport::default();
        {
            let tg = report.group_mut(&data).trakt_mut();
            tg.current_eps.push(1);
        }
        let summary = report.into_summary();
        let record = summary.items.first().expect("record");
        assert_eq!(record.series_title, "Demo Show");
        assert_eq!(record.title, "Demo Show S1");
        assert_eq!(record.season_label.as_deref(), Some("S1"));
        let trakt = record
            .results
            .iter()
            .find(|r| r.platform == SyncPlatform::Trakt)
            .expect("trakt result");
        assert!(matches!(
            &trakt.outcome,
            SyncOutcome::Succeeded {
                target_title,
                current_summary,
                ..
            } if target_title == "Demo Show" && current_summary == "E1"
        ));
    }

    #[test]
    fn trakt_unmatched_omits_bangumi_mapping_hint() {
        let data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "Demo Show".into(),
            season_number: Some(1),
            index: Some(1),
            ..Default::default()
        };

        // 1. Trakt not_found (`unmatched = true`) uses clean Trakt reason.
        let mut r_unmatched = super::SyncBatchReport::default();
        r_unmatched.group_mut(&data).trakt_mut().unmatched = true;
        let s_unmatched = r_unmatched.into_summary();
        assert!(matches!(
            s_unmatched
                .items
                .first()
                .and_then(|i| i.results.first())
                .map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed {
                reason,
                open_mapping: false,
                search_url: None,
                ..
            }) if reason == crate::sync_notify::REASON_TRAKT_UNMATCHED
                && !reason.contains("ID 映射")
        ));

        // 2. HTTP 404 classified as Bangumi REASON_UNMATCHED is normalized on Trakt.
        let mut r_404 = super::SyncBatchReport::default();
        r_404
            .group_mut(&data)
            .trakt_mut()
            .push_error(crate::sync_notify::REASON_UNMATCHED);
        let s_404 = r_404.into_summary();
        assert!(matches!(
            s_404
                .items
                .first()
                .and_then(|i| i.results.first())
                .map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed {
                reason,
                open_mapping: false,
                ..
            }) if reason == crate::sync_notify::REASON_TRAKT_UNMATCHED
                && !reason.contains("ID 映射")
        ));
    }

    #[tokio::test]
    async fn bangumi_write_phase_404_routes_to_mapping_split_pill()
    -> Result<(), Box<dyn std::error::Error>> {
        let proxy = etlp_sync::SyncProxy::new(None, None, false);
        let api = etlp_sync::BangumiApi::new(
            "u",
            "t",
            false,
            "http://127.0.0.1:9",
            etlp_sync::new_bgm_read_cache(),
            proxy,
        )?;
        let data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "铁旅！邂逅铁道少女".into(),
            season_number: Some(1),
            index: Some(1),
            ..Default::default()
        };
        let mut provider_ids = std::collections::BTreeMap::new();
        provider_ids.insert("Tmdb".to_owned(), "12345".to_owned());

        // 1. Pure write-phase 404 routes to open_mapping + search_url (no dead subject link).
        let mut r_404 = super::SyncBatchReport::default();
        r_404
            .group_mut(&data)
            .record_bangumi_subject_error(
                &api,
                999999,
                "铁旅！邂逅铁道少女",
                crate::sync_notify::REASON_UNMATCHED,
                &provider_ids,
                Some(1),
            )
            .await;
        let s_404 = r_404.into_summary();
        assert_eq!(s_404.items.first().map(|i| i.results.len()), Some(1));
        assert!(matches!(
            s_404
                .items
                .first()
                .and_then(|i| i.results.first())
                .map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed {
                target_title,
                reason,
                url: None,
                open_mapping: true,
                mapping_hint: Some(hint),
                search_url: Some(su),
            }) if target_title == "铁旅！邂逅铁道少女"
                && reason == crate::sync_notify::REASON_UNMATCHED
                && hint == "tmdb:12345|type:tv|S1 -> bgm:"
                && su.starts_with("https://bgm.tv/subject_search/")
                && su.ends_with("?cat=2")
        ));

        // 2. Write-phase 404 after prior progress stays Partial with working subject URL.
        let mut r_partial = super::SyncBatchReport::default();
        {
            let sr = r_partial.group_mut(&data).bangumi_subject_mut(590553);
            sr.target_title = "已有中文标题".to_owned();
            sr.current_eps.push(1);
        }
        r_partial
            .group_mut(&data)
            .record_bangumi_subject_error(
                &api,
                590553,
                "铁旅！邂逅铁道少女",
                crate::sync_notify::REASON_UNMATCHED,
                &provider_ids,
                Some(1),
            )
            .await;
        let s_partial = r_partial.into_summary();
        assert!(matches!(
            s_partial
                .items
                .first()
                .and_then(|i| i.results.first())
                .map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Partial {
                target_title,
                url: Some(url),
                ..
            }) if target_title == "已有中文标题"
                && url == "https://bgm.tv/subject/590553"
        ));

        // 3. Non-404 write-phase error keeps direct subject URL (open_mapping=false).
        let mut r_timeout = super::SyncBatchReport::default();
        r_timeout
            .group_mut(&data)
            .record_bangumi_subject_error(
                &api,
                590553,
                "铁旅！邂逅铁道少女",
                "请求超时",
                &provider_ids,
                Some(1),
            )
            .await;
        let s_timeout = r_timeout.into_summary();
        assert!(matches!(
            s_timeout
                .items
                .first()
                .and_then(|i| i.results.first())
                .map(|r| &r.outcome),
            Some(crate::sync_notify::SyncOutcome::Failed {
                reason,
                url: Some(url),
                open_mapping: false,
                search_url: None,
                ..
            }) if reason == "请求超时" && url == "https://bgm.tv/subject/590553"
        ));
        Ok(())
    }

    // ── BangumiSyncDiagnostic population ─────────────────────────────────────

    #[test]
    fn bangumi_diagnostic_attached_to_unmatched_and_failed_records() {
        let mut provider_ids = std::collections::BTreeMap::new();
        provider_ids.insert("Tmdb".to_owned(), "211089".to_owned());
        let data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "药屋少女的呢喃".into(),
            original_title: "薬屋のひとりごと".into(),
            season_number: Some(1),
            index: Some(5),
            premiere_date: Some("2023-11-19".into()),
            provider_ids: provider_ids.clone(),
            ..Default::default()
        };
        let diag_cfg = super::BangumiDiagConfig {
            date_preference: "emby",
            genres: "动画|anime".into(),
            title_search_fallback: true,
            history_follow_media_server: true,
        };

        // 1. Unmatched → diagnostic carrying metadata, config, and the reason.
        let mut report = super::SyncBatchReport::default();
        let mut diag = super::build_bangumi_diagnostic(&data, &diag_cfg);
        super::push_diag_episode(&mut diag, 6);
        diag.emby_series_premiere = Some("2023-10-22".into());
        diag.tmdb_series_premiere = Some("2023-10-21".into());
        diag.tmdb_episode_air_date = Some("2023-11-18".into());
        {
            let group = report.group_mut(&data);
            group.store_bangumi_diagnostic(&diag);
            group.push_bangumi_unmatched(&provider_ids, Some(1));
        }
        let summary = report.into_summary();
        let stored = summary
            .items
            .first()
            .and_then(|i| i.bangumi_diagnostic.as_ref());
        assert!(stored.is_some(), "unmatched record must carry a diagnostic");
        if let Some(d) = stored {
            assert_eq!(d.series_name, "药屋少女的呢喃");
            assert_eq!(d.original_title.as_deref(), Some("薬屋のひとりごと"));
            assert_eq!(d.media_type, "episode");
            assert_eq!(d.season_number, Some(1));
            assert_eq!(d.episodes, vec![5, 6]);
            assert_eq!(d.tmdb_id.as_deref(), Some("211089"));
            assert_eq!(d.emby_series_premiere.as_deref(), Some("2023-10-22"));
            assert_eq!(d.emby_episode_air_date.as_deref(), Some("2023-11-19"));
            assert_eq!(d.tmdb_series_premiere.as_deref(), Some("2023-10-21"));
            assert_eq!(d.tmdb_episode_air_date.as_deref(), Some("2023-11-18"));
            assert_eq!(d.date_preference, "emby");
            assert_eq!(d.genres, "动画|anime");
            assert!(d.title_search_fallback);
            assert!(d.history_follow_media_server);
            assert!(!d.subject_map_hit);
            assert_eq!(d.reason, crate::sync_notify::REASON_UNMATCHED);
            assert!(d.timestamp_ms > 0);
            // Never any secret/host material.
            let json = serde_json::to_string(d).unwrap_or_default();
            assert!(!json.contains("http://"));
            assert!(!json.contains("https://"));
            assert!(!json.contains("token"));
            assert!(!json.contains("api_key"));
        }

        // 2. Group-level plain error (e.g. verify_token) also carries the reason.
        let mut report_err = super::SyncBatchReport::default();
        {
            let group = report_err.group_mut(&data);
            group.store_bangumi_diagnostic(&diag);
            group.push_bangumi_error("认证已过期");
        }
        let summary_err = report_err.into_summary();
        assert_eq!(
            summary_err
                .items
                .first()
                .and_then(|i| i.bangumi_diagnostic.as_ref())
                .map(|d| d.reason.as_str()),
            Some("认证已过期")
        );
    }

    #[test]
    fn bangumi_diagnostic_absent_for_success_and_already_watched_records() {
        let data = PlaybackData {
            item_type: "Episode".into(),
            series_name: "药屋少女的呢喃".into(),
            season_number: Some(1),
            index: Some(5),
            ..Default::default()
        };
        let diag_cfg = super::BangumiDiagConfig {
            date_preference: "tmdb",
            genres: "动画|anime".into(),
            title_search_fallback: false,
            history_follow_media_server: false,
        };
        let diag = super::build_bangumi_diagnostic(&data, &diag_cfg);

        // Succeeded
        let mut report = super::SyncBatchReport::default();
        {
            let group = report.group_mut(&data);
            group.store_bangumi_diagnostic(&diag);
            let sr = group.bangumi_subject_mut(100);
            sr.target_title = "药屋少女的呢喃".into();
            sr.current_eps.push(5);
        }
        let summary = report.into_summary();
        assert_eq!(summary.items.len(), 1);
        assert!(
            summary
                .items
                .first()
                .is_some_and(|i| i.bangumi_diagnostic.is_none()),
            "successful record must not carry a diagnostic"
        );

        // AlreadyWatched
        let mut report_aw = super::SyncBatchReport::default();
        {
            let group = report_aw.group_mut(&data);
            group.store_bangumi_diagnostic(&diag);
            let sr = group.bangumi_subject_mut(100);
            sr.target_title = "药屋少女的呢喃".into();
            sr.already_watched_eps.push(5);
        }
        let summary_aw = report_aw.into_summary();
        assert!(
            summary_aw
                .items
                .first()
                .is_some_and(|i| i.bangumi_diagnostic.is_none()),
            "already-watched record must not carry a diagnostic"
        );
    }

    #[test]
    fn bangumi_diagnostic_builder_skips_blank_metadata() {
        let data = PlaybackData {
            item_type: "Movie".into(),
            item_name: "  疯狂动物城2  ".into(),
            media_title: "Zootopia 2 | 1080p".into(),
            original_title: "   ".into(),
            premiere_date: Some("  ".into()),
            ..Default::default()
        };
        let diag_cfg = super::BangumiDiagConfig {
            date_preference: "emby",
            genres: String::new(),
            title_search_fallback: true,
            history_follow_media_server: false,
        };
        let diag = super::build_bangumi_diagnostic(&data, &diag_cfg);
        assert_eq!(diag.series_name, "疯狂动物城2");
        assert_eq!(diag.original_title, None);
        assert_eq!(diag.media_type, "movie");
        assert_eq!(diag.season_number, None);
        assert!(diag.episodes.is_empty());
        assert_eq!(diag.emby_episode_air_date, None);
        assert_eq!(diag.tmdb_id, None);
        assert_eq!(diag.reason, "");
        assert_eq!(diag.timestamp_ms, 0);
    }

    #[tokio::test]
    async fn sync_bangumi_unmatched_records_full_diagnostic()
    -> Result<(), Box<dyn std::error::Error>> {
        // Batch mock: every bgm search returns an empty result set, so the
        // entry ends up unmatched and must carry a full diagnostic snapshot.
        let (url, _search, _related) = spawn_sync_bangumi_mock(false).await?;
        let (state, _dir) = crate::state::test_helpers::test_state();
        if let Ok(mut cfg) = state.config.write() {
            cfg.bangumi.enabled = true;
            cfg.bangumi.username = "u".into();
            cfg.bangumi.access_token = "t".into();
            cfg.bangumi.enable_host = "plex.local:32400".into();
            cfg.bangumi.title_search_fallback = true;
            cfg.bangumi.history_follow_media_server = true;
            cfg.bangumi.mark_watching = false;
            cfg.bangumi.auto_mark_subject_watched = false;
            cfg.bangumi.genres = "动画|anime".into();
            cfg.bangumi.date_preference = etlp_config::DatePreference::Emby;
        }
        let mut data = PlaybackData {
            netloc: "plex.local:32400".into(),
            item_type: "Episode".into(),
            item_id: "ep-9".into(),
            series_id: "series-diag".into(),
            series_name: "DiagShow".into(),
            original_title: "DiagShow JP".into(),
            media_title: "DiagShow E9".into(),
            season_number: Some(2),
            index: Some(9),
            premiere_date: Some("2024-06-01".into()),
            ..Default::default()
        };
        data.provider_ids.insert("Tmdb".into(), "998877".into());
        data.genres.push("Animation".into());

        let entries = [super::SyncEntry {
            stop_sec: 1200,
            progress: 100.0,
            completed: true,
            data: &data,
        }];
        let mut report = super::SyncBatchReport::default();
        super::sync_bangumi_with_base_urls(
            &state,
            &entries,
            &mut report,
            &url,
            &url,
        )
        .await;
        let summary = report.into_summary();
        let diag = summary
            .items
            .first()
            .and_then(|i| i.bangumi_diagnostic.as_ref());
        assert!(diag.is_some(), "unmatched sync must carry a diagnostic");
        if let Some(d) = diag {
            assert_eq!(d.series_name, "DiagShow");
            assert_eq!(d.original_title.as_deref(), Some("DiagShow JP"));
            assert_eq!(d.media_type, "episode");
            assert_eq!(d.season_number, Some(2));
            assert_eq!(d.episodes, vec![9]);
            assert_eq!(d.tmdb_id.as_deref(), Some("998877"));
            assert_eq!(d.emby_episode_air_date.as_deref(), Some("2024-06-01"));
            assert_eq!(d.date_preference, "emby");
            assert_eq!(d.genres, "动画|anime");
            assert!(d.title_search_fallback);
            assert!(d.history_follow_media_server);
            assert!(!d.subject_map_hit);
            assert!(d.timestamp_ms > 0);
            // The diagnostic reason mirrors the Failed outcome recorded on the
            // same record, so a copied report always explains what went wrong.
            let outcome_reason = summary
                .items
                .first()
                .and_then(|i| i.results.first())
                .and_then(|r| match &r.outcome {
                    crate::sync_notify::SyncOutcome::Failed {
                        reason, ..
                    } => Some(reason.clone()),
                    _ => None,
                });
            assert!(!d.reason.is_empty());
            assert_eq!(Some(d.reason.clone()), outcome_reason);
        }
        Ok(())
    }

    /// Mock serving both the Emby endpoints (`Users/{id}/Items/{series}` and
    /// `Shows/{id}/Episodes`) and a failing Bangumi search, so a TV season
    /// resolves its series metadata and then fails to match a subject.
    async fn spawn_emby_and_bangumi_mock() -> Result<String, std::io::Error> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(
                        buf.get(..n).unwrap_or_default(),
                    );
                    let first_line = req.lines().next().unwrap_or("");
                    let (status, body) = if first_line.starts_with("GET /me") {
                        (200, r#"{"username":"u"}"#.to_owned())
                    } else if first_line.contains("/emby/Shows/")
                        && first_line.contains("/Episodes")
                    {
                        (200, r#"{"Items":[]}"#.to_owned())
                    } else if first_line.contains("/emby/Users/")
                        && first_line.contains("/Items/")
                    {
                        (
                            200,
                            r#"{"ProviderIds":{"Tmdb":"555111"},"PremiereDate":"2023-10-22T00:00:00.0000000Z"}"#
                                .to_owned(),
                        )
                    } else if first_line.contains("/search") {
                        (400, r#"{"title":"Bad Request"}"#.to_owned())
                    } else {
                        (200, r#"{}"#.to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        Ok(format!("http://{addr}"))
    }

    /// Two completed episodes of the same season must not let the second
    /// episode's bare diagnostic seed overwrite the enriched snapshot
    /// (multi-episode list, series TMDB id, series premiere) written when the
    /// season was processed.
    #[tokio::test]
    async fn sync_bangumi_multi_episode_season_keeps_enriched_diagnostic()
    -> Result<(), Box<dyn std::error::Error>> {
        let url = spawn_emby_and_bangumi_mock().await?;
        let netloc = url.strip_prefix("http://").unwrap_or(&url).to_owned();
        let (state, _dir) = crate::state::test_helpers::test_state();
        if let Ok(mut cfg) = state.config.write() {
            cfg.bangumi.enabled = true;
            cfg.bangumi.username = "u".into();
            cfg.bangumi.access_token = "t".into();
            cfg.bangumi.enable_host = "127.0.0.1".into();
            cfg.bangumi.title_search_fallback = true;
            cfg.bangumi.history_follow_media_server = true;
            cfg.bangumi.mark_watching = false;
            cfg.bangumi.auto_mark_subject_watched = false;
            cfg.bangumi.genres = "动画|anime".into();
            cfg.bangumi.date_preference = etlp_config::DatePreference::Emby;
        }

        let make_ep = |idx: i64, date: &str| PlaybackData {
            server: etlp_core::Server::Emby,
            scheme: "http".into(),
            netloc: netloc.clone(),
            api_key: "k".into(),
            user_id: "u1".into(),
            item_type: "Episode".into(),
            item_id: format!("ep-{idx}"),
            series_id: "series-multi".into(),
            series_name: "MultiShow".into(),
            media_title: format!("MultiShow E{idx}"),
            season_number: Some(1),
            index: Some(idx),
            premiere_date: Some(date.to_owned()),
            genres: vec!["Anime".into()],
            ..Default::default()
        };
        let ep1 = make_ep(1, "2024-05-01");
        let ep2 = make_ep(2, "2024-05-08");
        let entries = [
            super::SyncEntry {
                stop_sec: 1200,
                progress: 100.0,
                completed: true,
                data: &ep1,
            },
            super::SyncEntry {
                stop_sec: 1200,
                progress: 100.0,
                completed: true,
                data: &ep2,
            },
        ];

        let mut report = super::SyncBatchReport::default();
        super::sync_bangumi_with_base_urls(
            &state,
            &entries,
            &mut report,
            &url,
            &url,
        )
        .await;
        let summary = report.into_summary();
        assert_eq!(
            summary.items.len(),
            1,
            "both episodes belong to one season record"
        );
        let d = summary
            .items
            .first()
            .and_then(|i| i.bangumi_diagnostic.as_ref())
            .ok_or("failed season must carry a diagnostic")?;
        assert_eq!(
            d.episodes,
            vec![1, 2],
            "the second episode must not overwrite the season diagnostic"
        );
        assert_eq!(d.season_number, Some(1));
        assert_eq!(d.series_name, "MultiShow");
        assert_eq!(d.media_type, "episode");
        assert_eq!(
            d.tmdb_id.as_deref(),
            Some("555111"),
            "series-level TMDB id must survive"
        );
        assert!(
            d.emby_series_premiere
                .as_deref()
                .is_some_and(|v| v.starts_with("2023-10-22")),
            "series premiere must survive, got {:?}",
            d.emby_series_premiere
        );
        assert!(
            !d.reason.is_empty(),
            "failure reason must be recorded on the diagnostic"
        );
        Ok(())
    }

    #[test]
    fn local_playback_records_without_sync_and_coalesces_episodes()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let ep9 = PlaybackData {
            server: etlp_core::Server::Emby,
            scheme: "https".to_owned(),
            netloc: "user:pass@emby.home:8096".to_owned(),
            api_key: "super-secret-api-key".to_owned(),
            item_id: "10009".to_owned(),
            series_id: "500".to_owned(),
            item_type: "Episode".to_owned(),
            series_name: "葬送的芙莉莲".to_owned(),
            media_title: "Frieren".to_owned(),
            season_number: Some(1),
            index: Some(9),
            file_path: r"D:\Anime\Frieren\S01E09.mkv".to_owned(),
            ..PlaybackData::default()
        };
        let mut ep10 = ep9.clone();
        ep10.item_id = "10010".to_owned();
        ep10.index = Some(10);

        let mut report = super::SyncBatchReport::default();
        // Feed episodes in reverse order (E10 before E9) to ensure HashMap
        // iteration order cannot downgrade jump-back target to an earlier ep.
        report.record_local_playback(&ep10);
        report.record_local_playback(&ep9);

        let summary = report.into_summary();
        assert_eq!(summary.items.len(), 1);
        let rec = summary.items.first().ok_or("missing local record")?;
        assert!(rec.results.is_empty());
        assert_eq!(rec.watched_summary, "E9–E10");
        assert!(rec.is_actionable());
        assert!(!rec.has_progress_or_failure());
        let pb = rec.playback.as_ref().ok_or("missing playback metadata")?;
        assert_eq!(pb.server, "emby");
        assert_eq!(pb.item_id.as_deref(), Some("10010"));
        assert_eq!(pb.host_label.as_deref(), Some("emby.home:8096"));
        assert_eq!(
            pb.web_url.as_deref(),
            Some("https://emby.home:8096/web/index.html#!/item?id=10010")
        );
        let json = serde_json::to_string(rec)?;
        assert!(!json.contains("super-secret-api-key"));
        assert!(!json.contains("user:pass"));
        assert!(!json.contains("S01E09.mkv"));
        Ok(())
    }
}
