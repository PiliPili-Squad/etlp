//! Player orchestration layer.
//!
//! [`PlayerHandle`] is a type-erased enum over all supported player handles.
//! [`PlayerManager`] wraps a running player and coordinates:
//!   1. Waiting for the player to exit and collecting per-episode stop times.
//!   2. Writing progress back to the originating media server.
//!
//! Background loops ([`realtime_playing_feedback_loop`],
//! [`redirect_next_ep_loop`]) are spawned by [`PlayerManager::start_loops`]
//! immediately after playback begins. They are mpv-only; non-mpv players skip
//! them silently.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use etlp_core::{
    ChaptersPriority, ExternalSubtitle, MediaChapter, PlaybackData, Server,
};
use etlp_net::{
    HttpClient, PlaybackEvent, effective_written_stop_sec, mark_as_played,
    realtime_progress, update_progress,
};
use tokio::sync::broadcast;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, info, warn};

use crate::dandan::DanDanHandle;
use crate::mpc::MpcHandle;
use crate::mpv::{Chapter, MpvHandle};
use crate::pot::{PotHandle, stop_sec_pot};
use crate::protocol::Event;
use crate::transport::{ClientError, MpvClient};
use crate::vlc::VlcHandle;

// ── PlayerHandle ──────────────────────────────────────────────────────────────

/// A running player process, wrapping all supported player handle types.
///
/// Call [`PlayerHandle::stop_sec`] to block until the player exits and return
/// the last observed playback position in whole seconds.
pub enum PlayerHandle {
    Mpv(MpvHandle),
    Vlc(VlcHandle),
    Mpc(MpcHandle),
    Pot(PotHandle),
    DanDan(DanDanHandle),
    /// Test-only stub that returns `None` immediately without blocking.
    #[cfg(test)]
    Stub,
}

impl PlayerHandle {
    /// OS process id of the underlying player, when one is tracked.
    ///
    /// Used by the server layer to raise the player window to the foreground
    /// after launch. Returns `None` for players launched via a detached
    /// protocol handler (e.g. DandanPlay over HTTP on Windows) and for the
    /// test stub.
    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        match self {
            PlayerHandle::Mpv(h) => h.pid(),
            PlayerHandle::Vlc(h) => h.pid(),
            PlayerHandle::Mpc(h) => h.pid(),
            PlayerHandle::Pot(h) => Some(h.pid),
            PlayerHandle::DanDan(h) => h.pid(),
            #[cfg(test)]
            PlayerHandle::Stub => None,
        }
    }

    /// Block asynchronously until the player exits; return the last observed
    /// position in whole seconds, or `None` when it could not be determined.
    pub async fn stop_sec(&self) -> Option<i64> {
        match self {
            PlayerHandle::Mpv(h) => mpv_stop_sec(h).await,
            PlayerHandle::Vlc(h) => h.stop_sec().await,
            PlayerHandle::Mpc(h) => h.stop_sec().await,
            PlayerHandle::Pot(h) => stop_sec_pot(h.pid).await,
            PlayerHandle::DanDan(h) => h.stop_sec().await,
            #[cfg(test)]
            PlayerHandle::Stub => None,
        }
    }
}

/// Poll mpv's `time-pos` property until IPC disconnects (player closed).
async fn mpv_stop_sec(handle: &MpvHandle) -> Option<i64> {
    mpv_stop_sec_and_duration(&handle.client).await.0
}

/// Poll mpv's `time-pos` (and probe `duration` once while live) until IPC
/// disconnects (player closed).
async fn mpv_stop_sec_and_duration(
    client: &MpvClient,
) -> (Option<i64>, Option<i64>) {
    let mut last: Option<i64> = None;
    let mut last_dur: Option<i64> = None;
    loop {
        match client
            .command("get_property", &[serde_json::json!("time-pos")])
            .await
        {
            // `>= 0`: a seek back to the very start must overwrite a stale
            // later position, otherwise the old (possibly >80%) value wins.
            Ok(Some(v)) if v.as_f64().is_some_and(|p| p >= 0.0) => {
                if let Some(pos) = v.as_f64() {
                    last = Some(pos as i64);
                }
                if last_dur.is_none()
                    && let Ok(Some(dv)) = client
                        .command(
                            "get_property",
                            &[serde_json::json!("duration")],
                        )
                        .await
                    && let Some(dur) = dv.as_f64()
                    && dur > 0.0
                {
                    last_dur = Some(dur as i64);
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Ok(_) => {
                // When time-pos is unavailable because mpv reached EOF,
                // duration represents the true end of the video.
                if let Ok(Some(ev)) = client
                    .command(
                        "get_property",
                        &[serde_json::json!("eof-reached")],
                    )
                    .await
                    && ev.as_bool() == Some(true)
                {
                    if let Ok(Some(dv)) = client
                        .command(
                            "get_property",
                            &[serde_json::json!("duration")],
                        )
                        .await
                        && let Some(dur) = dv.as_f64()
                        && dur > 0.0
                    {
                        let dur_i = dur as i64;
                        last = Some(dur_i);
                        last_dur = Some(dur_i);
                    } else if let Some(dur_i) = last_dur {
                        last = Some(dur_i);
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(_) => {
                info!("mpv IPC disconnected, last position: {last:?}s");
                return (last, last_dur);
            }
        }
    }
}

// ── PlayerManager ─────────────────────────────────────────────────────────────

/// Tracks whether the realtime feedback loop currently has an open
/// `Sessions/Playing` session on the media server, and whether
/// `write_progress` has already finalized the player exit.
#[derive(Debug, Default)]
struct RealtimeSessionState {
    /// `(episode_key, episode)` with an active `Sessions/Playing` session.
    open_episode: Option<(String, PlaybackData)>,
    /// Effective stop positions already written by `write_progress`, keyed by
    /// `(item_id, play_session_id)`, so an in-flight `Start` that finishes
    /// after finalization closes the session at the written position instead of
    /// clobbering it with `start_sec`.
    written_positions: HashMap<(String, String), i64>,
    /// Set once `write_progress` settles the final session state so an
    /// in-flight `Start` cannot leave a dangling session behind.
    finalized: bool,
}

/// Orchestrates a running player: collects stop times and writes progress back.
pub struct PlayerManager {
    /// The running player handle.
    pub handle: PlayerHandle,
    /// Primary episode data (the first file played).
    pub data: PlaybackData,
    /// Ordered playlist items passed to the player (e.g. m3u8 entries).
    pub ordered_playlist: Vec<PlaybackData>,
    /// Playlist: key (media_title) → episode data.
    ///
    /// Populated by the server layer via `register_playlist`.
    pub playlist: HashMap<String, PlaybackData>,
    /// Collected stop times after the player exits: key → seconds.
    pub stop_times: HashMap<String, i64>,
    /// Per-episode total durations reported by the player (mpv only for now).
    pub total_secs: HashMap<String, i64>,
    /// Latest playback position of every episode seen while an mpv playlist
    /// advanced, keyed by media-title. Populated live by
    /// [`playlist_completion_loop`]; merged into `stop_times` once the player
    /// exits so continuously-played later episodes are written back and synced,
    /// not only the episode the user opened.
    playlist_stops: Arc<Mutex<HashMap<String, i64>>>,
    /// Episodes that were *left* (switched away from) at or past the completion
    /// threshold during this playlist session, keyed by media-title, with the
    /// position they were left at.
    ///
    /// Populated by [`playlist_completion_loop`] at the moment the playlist
    /// moves to another entry. When the user later revisits such an episode
    /// and quits at a low position, the remembered completed position is used
    /// instead, so the episode is still written back as played and synced to
    /// Trakt/Bangumi as watched (instead of being reset / scrobbled as 1 %).
    completed_episodes: Arc<Mutex<HashMap<String, i64>>>,
    /// Durations probed live by mpv for each episode in the playlist.
    playlist_durations: Arc<Mutex<HashMap<String, i64>>>,
    /// Active episode currently playing in mpv, updated live by loops.
    active_episode: Arc<Mutex<Option<String>>>,
    /// Redirect-resolved stream URLs (`resolved_url -> episode_key`) populated
    /// live by [`redirect_next_ep_loop`] and shared with the progress/title
    /// loops so replaced playlist entries without `#EXTINF` titles remain
    /// identifiable.
    resolved_urls: Arc<Mutex<HashMap<String, String>>>,
    /// Set to `true` by the realtime feedback loop when it successfully sends
    /// the initial `Sessions/Playing` (Start) event. `write_progress` reads
    /// this to avoid sending a redundant Start when the loop already ran.
    realtime_started: Arc<AtomicBool>,
    /// Tracks the currently open realtime `Sessions/Playing` episode so
    /// `write_progress` can always close it with `Sessions/Playing/Stopped`
    /// even when progress updates are skipped (e.g. quick exit `< 20s`).
    realtime_session: Arc<Mutex<RealtimeSessionState>>,
    /// When `true`, suppress realtime progress heartbeats for Emby/Jellyfin.
    /// On exit, `write_progress` still reports the final position below the
    /// completion threshold, or marks the item as played once it reaches the
    /// threshold. Plex is unaffected.
    pub disable_progress_report: bool,
    /// Strategy for injecting Emby/Jellyfin chapters into mpv on `file-loaded`.
    pub chapters_priority: ChaptersPriority,
}

/// Whether the privacy toggle suppresses realtime progress reporting for
/// `server`.
///
/// Only Emby/Jellyfin are affected; Plex keeps its normal timeline lifecycle
/// reporting.
fn progress_report_suppressed(disable: bool, server: Server) -> bool {
    disable && matches!(server, Server::Emby | Server::Jellyfin)
}

impl PlayerManager {
    /// Create a new manager wrapping the given player handle and primary data.
    pub fn new(handle: PlayerHandle, data: PlaybackData) -> Self {
        let initial_active = Some(data.media_title.clone());
        let mut initial_resolved = HashMap::new();
        if !data.media_path.is_empty() && !data.media_title.is_empty() {
            initial_resolved
                .insert(data.media_path.clone(), data.media_title.clone());
        }
        Self {
            handle,
            data,
            ordered_playlist: Vec::new(),
            playlist: HashMap::new(),
            stop_times: HashMap::new(),
            total_secs: HashMap::new(),
            playlist_stops: Arc::new(Mutex::new(HashMap::new())),
            completed_episodes: Arc::new(Mutex::new(HashMap::new())),
            playlist_durations: Arc::new(Mutex::new(HashMap::new())),
            active_episode: Arc::new(Mutex::new(initial_active)),
            resolved_urls: Arc::new(Mutex::new(initial_resolved)),
            realtime_started: Arc::new(AtomicBool::new(false)),
            realtime_session: Arc::new(Mutex::new(
                RealtimeSessionState::default(),
            )),
            disable_progress_report: false,
            chapters_priority: ChaptersPriority::Fallback,
        }
    }

    /// Set the ordered playlist items (mirroring the order passed to the player).
    pub fn set_ordered_playlist(&mut self, list: Vec<PlaybackData>) {
        self.ordered_playlist = list;
    }

    /// Register playlist episode data for progress tracking.
    ///
    /// The key should be `media_title` (or `basename` for players that report
    /// the filename instead of the title).
    pub fn register_playlist(&mut self, key: String, ep: PlaybackData) {
        self.playlist.insert(key, ep);
    }

    /// Wait for the player to exit, then collect every watched episode's stop
    /// time.
    ///
    /// For mpv playlists, [`playlist_completion_loop`] records each episode's
    /// last position live; this method merges those: the opened (primary)
    /// episode is always included, and any *later* episode is included only when
    /// watched past [`PLAYBACK_COMPLETION_RATIO`] so skipped entries are ignored.
    /// For single-file playback (no playlist loop) it falls back to the precise
    /// final position reported by the player backend, keyed by the primary
    /// episode's `media_title`.
    pub async fn collect_stop_times(&mut self) {
        // Blocks until the player exits.
        let (final_stop, final_dur) = match &self.handle {
            PlayerHandle::Mpv(h) => mpv_stop_sec_and_duration(&h.client).await,
            _ => (self.handle.stop_sec().await, None),
        };

        let active_title =
            self.active_episode.lock().ok().and_then(|m| m.clone());

        // Merge per-episode positions captured while the playlist advanced.
        let captured: Vec<(String, i64)> = self
            .playlist_stops
            .lock()
            .map(|m| m.iter().map(|(k, &v)| (k.clone(), v)).collect())
            .unwrap_or_default();

        let have_playlist_data = !captured.is_empty();

        if let Ok(durs) = self.playlist_durations.lock() {
            for (k, &v) in durs.iter() {
                self.total_secs.insert(k.clone(), v);
            }
        }
        if !have_playlist_data
            && active_title.is_some()
            && let Some(dur) = final_dur
            && dur > 0
        {
            self.total_secs.insert(self.data.media_title.clone(), dur);
        }

        // Update active episode position with final_stop if reported so seeks
        // right before player exit are never lost to loop polling latency.
        if let (Some(title), Some(sec)) = (&active_title, final_stop) {
            if let Ok(mut stops) = self.playlist_stops.lock() {
                stops.insert(title.clone(), sec);
            }
            let dur = self.total_secs.get(title).copied().filter(|&d| d > 0);
            if let Some(ep) = self.playlist.get(title)
                && ep.is_complete_at_duration(sec, dur.unwrap_or(ep.total_sec))
                && let Ok(mut comp) = self.completed_episodes.lock()
            {
                let entry = comp.entry(title.clone()).or_insert(sec);
                *entry = (*entry).max(sec);
            }
        }

        let historically_completed = self
            .completed_episodes
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        for (title, pos) in captured {
            let ep = self.playlist.get(&title);
            // The opened episode. Matched by item id as well: for remote
            // `.strm` versions the playlist title can differ from the title
            // parsed from the click payload, and a title-only match would
            // drop the opened episode's progress entirely.
            let is_primary = title == self.data.media_title
                || ep.is_some_and(|e| e.item_id == self.data.item_id);
            let is_active_at_exit = active_title.as_deref() == Some(&title);
            let dur = self.total_secs.get(&title).copied().filter(|&d| d > 0);
            let completed = ep.is_some_and(|e| {
                e.is_complete_at_duration(pos, dur.unwrap_or(e.total_sec))
            });
            let historical = historically_completed.get(&title).copied();
            if is_primary
                || is_active_at_exit
                || completed
                || historical.is_some()
            {
                let effective = effective_stop_sec(ep, pos, historical, dur);
                self.stop_times.insert(title, effective);
            }
        }

        // Single-file playback: no playlist loop ran, so use the precise final
        // position for the opened episode. Skip when `active_title` was
        // cleared (multi-episode session exited on an external video before
        // any episode position was captured).
        if !have_playlist_data
            && active_title.is_some()
            && let Some(sec) = final_stop
        {
            self.stop_times.insert(self.data.media_title.clone(), sec);
        }
    }

    /// Write stop progress back to the originating media server for all
    /// episodes whose stop time was collected.
    pub async fn write_progress(&self, http: &HttpClient) {
        let mut stopped_keys: HashSet<String> = HashSet::new();
        let mut stopped_items: HashSet<(String, String)> = HashSet::new();
        let mut written_positions: HashMap<(String, String), i64> =
            HashMap::new();

        for (key, &stop_sec) in &self.stop_times {
            let ep = match self.playlist.get(key) {
                Some(ep) => ep,
                None => {
                    if key == &self.data.media_title {
                        &self.data
                    } else {
                        warn!(
                            "write_progress: no episode found for key {key:?}"
                        );
                        continue;
                    }
                }
            };

            let mut ep_to_write = ep.clone();
            let emby_strm_miss_runtime =
                ep.runtime_missing() || ep.total_sec <= 0;
            let mpv_total_sec = self.total_secs.get(key).copied().unwrap_or(0);
            if emby_strm_miss_runtime && mpv_total_sec > 0 {
                ep_to_write.total_sec = mpv_total_sec;
            }

            if emby_strm_miss_runtime {
                let completed_by_mpv =
                    mpv_total_sec > 0 && ep_to_write.is_complete_at(stop_sec);

                if completed_by_mpv {
                    ep_to_write.total_sec = mpv_total_sec;
                } else {
                    info!("strm: fetching playback info for {:?}", ep.basename);
                    match etlp_net::fetch_playback_runtime(http, &ep_to_write)
                        .await
                    {
                        Some(info) => {
                            let server_total_sec = info.total_sec;
                            ep_to_write.total_sec = server_total_sec;
                            if let Some(id) = info.item_id {
                                ep_to_write.item_id = id;
                            }
                            if let Some(src_id) = info.media_source_id {
                                ep_to_write.media_source_id = src_id;
                            }
                            info!(
                                "strm: total_sec ({server_total_sec}s) found by server data for {:?}",
                                ep.basename
                            );
                        }
                        None => {
                            info!(
                                "skip update progress, {:?} miss runtime data on server",
                                ep.basename
                            );
                            continue;
                        }
                    }
                }
            }

            let ep = &ep_to_write;

            if progress_report_suppressed(
                self.disable_progress_report,
                ep.server,
            ) {
                if ep.is_complete_at(stop_sec) {
                    // Watched past the completion threshold: mark as played.
                    match mark_as_played(http, ep).await {
                        Ok(()) => info!(
                            "marked as played: {:?} @ {stop_sec}s",
                            ep.basename
                        ),
                        Err(e) => warn!(
                            "mark_as_played failed for {:?}: {e}",
                            ep.basename
                        ),
                    }
                } else {
                    // Below the completion threshold: report final position.
                    let item_key =
                        (ep.item_id.clone(), ep.play_session_id.clone());
                    let effective_written =
                        effective_written_stop_sec(ep, stop_sec);
                    if effective_written.is_some() {
                        stopped_keys.insert(key.clone());
                        stopped_items.insert(item_key.clone());
                    }
                    match update_progress(http, ep, stop_sec, false).await {
                        Ok(()) => {
                            if let Some(pos) = effective_written {
                                written_positions.insert(item_key, pos);
                            }
                            info!(
                                "progress written (dpr): {:?} @ {stop_sec}s",
                                ep.basename
                            );
                        }
                        Err(e) => warn!(
                            "progress write failed for {:?}: {e}",
                            ep.basename
                        ),
                    }
                }
                continue;
            }

            let update_success = self.realtime_started.load(Ordering::Acquire);
            let item_key = (ep.item_id.clone(), ep.play_session_id.clone());
            let effective_written = effective_written_stop_sec(ep, stop_sec);
            if effective_written.is_some() {
                stopped_keys.insert(key.clone());
                stopped_items.insert(item_key.clone());
            }
            match update_progress(http, ep, stop_sec, update_success).await {
                Ok(()) => {
                    if let Some(pos) = effective_written {
                        written_positions.insert(item_key, pos);
                    }
                    info!("progress written: {:?} @ {stop_sec}s", ep.basename);
                }
                Err(e) => {
                    warn!("progress write failed for {:?}: {e}", ep.basename)
                }
            }

            if ep.is_complete_at(stop_sec) {
                match mark_as_played(http, ep).await {
                    Ok(()) => info!(
                        "marked as played: {:?} @ {stop_sec}s",
                        ep.basename
                    ),
                    Err(e) => warn!(
                        "mark_as_played failed for {:?}: {e}",
                        ep.basename
                    ),
                }
            }
        }

        // If the realtime loop opened a `Sessions/Playing` session on Emby/Jellyfin
        // and no `Stopped` was sent for it above (e.g. quick exit `< 20s` or
        // missing `stop_times`), close it at `start_sec` so the server does not
        // leave a dangling session that auto-times out (~59s) and corrupts the
        // user's resume point.
        let dangling = {
            let mut state = match self.realtime_session.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            state.written_positions = written_positions;
            state.finalized = true;
            state.open_episode.take()
        };
        if let Some((open_key, open_ep)) = dangling {
            let already_stopped = stopped_keys.contains(&open_key)
                || stopped_items.contains(&(
                    open_ep.item_id.clone(),
                    open_ep.play_session_id.clone(),
                ));
            if !already_stopped {
                let close_sec = open_ep.start_sec.max(0);
                match realtime_progress(
                    http,
                    &open_ep,
                    close_sec,
                    PlaybackEvent::End,
                )
                .await
                {
                    Ok(()) => info!(
                        "closed open realtime session without updating progress: {:?} @ {close_sec}s",
                        open_ep.basename
                    ),
                    Err(e) => warn!(
                        "failed to close open realtime session for {:?}: {e}",
                        open_ep.basename
                    ),
                }
            }
        }
    }
    /// Return a [`SyncEntry`] for every episode whose stop time was collected.
    ///
    /// Used by the Trakt/Bangumi sync layer after `write_progress`. Each entry
    /// carries the watched percentage and a `completed` flag so the
    /// sync layer can distinguish "watched" from merely "in-progress".
    #[must_use]
    pub fn completed_entries(&self) -> Vec<SyncEntry<'_>> {
        self.stop_times
            .iter()
            .map(|(key, &stop_sec)| {
                // Fall back to primary data for single-episode playback.
                let ep = self.playlist.get(key).unwrap_or(&self.data);
                let dur = self
                    .total_secs
                    .get(key)
                    .copied()
                    .filter(|&d| d > 0)
                    .unwrap_or(ep.total_sec);
                let progress = ep.progress_percent_duration(stop_sec, dur);
                let is_historical_completed = self
                    .completed_episodes
                    .lock()
                    .map(|m| m.contains_key(key))
                    .unwrap_or(false);
                SyncEntry {
                    stop_sec,
                    progress,
                    completed: ep.is_complete_percent(progress)
                        || is_historical_completed,
                    data: ep,
                }
            })
            .collect()
    }
}

/// A watched episode/movie surfaced to the third-party (Trakt/Bangumi) sync
/// layer after playback ends.
///
/// `completed` mirrors the `mark_as_played` threshold: when the viewer reached
/// the completion threshold the item is marked watched, otherwise it is
/// reported as in-progress ("watching" / "Up Next") only.
#[derive(Debug, Clone, Copy)]
pub struct SyncEntry<'a> {
    /// Final playback position in whole seconds.
    pub stop_sec: i64,
    /// Watched percentage in the range `0.0..=100.0`.
    pub progress: f64,
    /// Whether `progress` reached the completion threshold.
    pub completed: bool,
    /// The episode/movie metadata.
    pub data: &'a PlaybackData,
}

impl PlayerManager {
    /// Spawn the background feedback and redirect loops for mpv.
    ///
    /// `cancel_tx`: when provided, the feedback loop sends each outgoing
    /// episode's download task-id (= `media_source_id || item_id`) through
    /// this channel so the caller can cancel in-progress downloads.
    ///
    /// Safe to call for non-mpv players: the functions detect the wrong variant
    /// and return immediately, so the spawned tasks finish instantly.
    pub fn start_loops(
        &self,
        http: HttpClient,
        cancel_tx: Option<UnboundedSender<String>>,
    ) {
        let PlayerHandle::Mpv(ref handle) = self.handle else {
            return;
        };
        let client = handle.client.clone();
        let playlist = self.playlist.clone();
        let data = self.data.clone();
        let http2 = http.clone();
        let realtime_started = self.realtime_started.clone();
        let suppress_realtime = progress_report_suppressed(
            self.disable_progress_report,
            self.data.server,
        );
        let ordered_playlist = self.ordered_playlist.clone();
        let resolved_urls = self.resolved_urls.clone();

        if self.chapters_priority != ChaptersPriority::Off {
            let events = client.subscribe_events();
            tokio::spawn(chapter_injection_loop(
                client.clone(),
                events,
                self.chapters_priority,
                playlist.clone(),
                data.clone(),
                resolved_urls.clone(),
            ));
        }
        {
            let events = client.subscribe_events();
            tokio::spawn(subtitle_injection_loop(
                client.clone(),
                events,
                playlist.clone(),
                data.clone(),
                resolved_urls.clone(),
            ));
        }
        if !suppress_realtime {
            tokio::spawn(realtime_playing_feedback_loop_inner(
                data,
                client.clone(),
                http2,
                playlist.clone(),
                ordered_playlist.clone(),
                cancel_tx,
                realtime_started,
                self.realtime_session.clone(),
                self.playlist_stops.clone(),
                self.completed_episodes.clone(),
                resolved_urls.clone(),
            ));
        }
        tokio::spawn(force_playlist_title_loop(
            client.clone(),
            resolved_urls.clone(),
        ));
        // Always track per-episode stop positions so continuously-played later
        // episodes are written back / synced, independent of progress reporting.
        tokio::spawn(playlist_completion_loop(
            client.clone(),
            self.playlist.clone(),
            ordered_playlist,
            self.playlist_stops.clone(),
            self.completed_episodes.clone(),
            self.active_episode.clone(),
            self.playlist_durations.clone(),
            resolved_urls.clone(),
        ));
        tokio::spawn(redirect_next_ep_loop(
            client,
            playlist,
            http,
            resolved_urls,
        ));
    }
}

/// Timeout for individual chapter-list IPC commands so a stalled player
/// never blocks or interrupts playback loops.
const CHAPTER_IPC_TIMEOUT: Duration = Duration::from_secs(5);

/// Decide whether to inject Emby chapters into mpv, and build the payload.
///
/// Never merges embedded and Emby chapters: either keeps embedded chapters
/// (`None`) or replaces `chapter-list` with the Emby chapters (`Some`).
#[must_use]
pub fn decide_chapters_to_inject(
    priority: ChaptersPriority,
    existing_count: usize,
    emby_chapters: &[MediaChapter],
) -> Option<Vec<Chapter>> {
    if emby_chapters.is_empty() {
        return None;
    }
    let should_inject = match priority {
        ChaptersPriority::Off => false,
        ChaptersPriority::Fallback => existing_count == 0,
        ChaptersPriority::Override => true,
    };
    should_inject.then(|| {
        emby_chapters
            .iter()
            .map(Chapter::from_media_chapter)
            .collect()
    })
}

/// Inspect the currently loaded mpv episode and inject its Emby chapters
/// according to `priority`.
///
/// Returns `false` only when the IPC connection is closed and the caller loop
/// should terminate. Any transient IPC error or timeout is logged and ignored.
async fn inject_chapters_for_current_episode(
    client: &MpvClient,
    priority: ChaptersPriority,
    playlist: &HashMap<String, PlaybackData>,
    primary: &PlaybackData,
    resolved_urls: &Mutex<HashMap<String, String>>,
) -> bool {
    use serde_json::json;

    if priority == ChaptersPriority::Off {
        return true;
    }

    let episode = match tokio::time::timeout(
        CHAPTER_IPC_TIMEOUT,
        query_current_episode(client, playlist, Some(primary), resolved_urls),
    )
    .await
    {
        Ok(ep) => ep,
        Err(_) => {
            warn!("chapters: timed out resolving current episode");
            return true;
        }
    };

    let (title, ep) = match episode {
        PollEpisode::Matched { title, ep } => (title, ep),
        PollEpisode::Disconnected => return false,
        PollEpisode::Loading | PollEpisode::Unmatched => return true,
    };

    if ep.chapters.is_empty() {
        debug!(episode = %title, "chapters: no Emby chapters available, skipping");
        return true;
    }

    let existing_count = match priority {
        ChaptersPriority::Off => return true,
        ChaptersPriority::Override => 0,
        ChaptersPriority::Fallback => {
            match tokio::time::timeout(
                CHAPTER_IPC_TIMEOUT,
                client.command("get_property", &[json!("chapter-list")]),
            )
            .await
            {
                Ok(Ok(Some(serde_json::Value::Array(arr)))) => arr.len(),
                Ok(Ok(None)) => {
                    // File not fully loaded yet; wait for `file-loaded`.
                    debug!(
                        episode = %title,
                        "chapters: chapter-list property unavailable, deferring"
                    );
                    return true;
                }
                Ok(Ok(Some(_))) => {
                    debug!(
                        episode = %title,
                        "chapters: unexpected non-array chapter-list, skipping"
                    );
                    return true;
                }
                Ok(Err(ClientError::Disconnected)) => return false,
                Ok(Err(e)) => {
                    warn!(
                        episode = %title,
                        "chapters: failed to query chapter-list: {e}"
                    );
                    return true;
                }
                Err(_) => {
                    warn!(
                        episode = %title,
                        "chapters: timed out querying chapter-list"
                    );
                    return true;
                }
            }
        }
    };

    let Some(to_write) =
        decide_chapters_to_inject(priority, existing_count, &ep.chapters)
    else {
        debug!(
            episode = %title,
            existing_count,
            ?priority,
            "chapters: keeping embedded chapters"
        );
        return true;
    };

    let payload = match serde_json::to_value(&to_write) {
        Ok(v) => v,
        Err(e) => {
            warn!(episode = %title, "chapters: failed to serialize chapters: {e}");
            return true;
        }
    };

    match tokio::time::timeout(
        CHAPTER_IPC_TIMEOUT,
        client.command("set_property", &[json!("chapter-list"), payload]),
    )
    .await
    {
        Ok(Ok(_)) => {
            debug!(
                episode = %title,
                count = to_write.len(),
                ?priority,
                "chapters: injected Emby chapter-list into mpv"
            );
        }
        Ok(Err(ClientError::Disconnected)) => return false,
        Ok(Err(e)) => {
            warn!(
                episode = %title,
                "chapters: failed to set chapter-list: {e}"
            );
        }
        Err(_) => {
            warn!(episode = %title, "chapters: timed out setting chapter-list");
        }
    }

    true
}

/// Listen for mpv `file-loaded` events and inject Emby chapters for the loaded
/// episode according to `priority`.
///
/// Runs one immediate check on startup in case the first episode finished
/// loading before `start_loops` subscribed to IPC events.
pub async fn chapter_injection_loop(
    client: MpvClient,
    mut events: broadcast::Receiver<Event>,
    priority: ChaptersPriority,
    playlist: HashMap<String, PlaybackData>,
    primary: PlaybackData,
    resolved_urls: Arc<Mutex<HashMap<String, String>>>,
) {
    if priority == ChaptersPriority::Off {
        return;
    }

    // Catch the first episode if `file-loaded` already fired before this loop
    // subscribed.
    if !inject_chapters_for_current_episode(
        &client,
        priority,
        &playlist,
        &primary,
        &resolved_urls,
    )
    .await
    {
        return;
    }

    loop {
        match events.recv().await {
            Ok(ev) => {
                if ev.event == "file-loaded"
                    && !inject_chapters_for_current_episode(
                        &client,
                        priority,
                        &playlist,
                        &primary,
                        &resolved_urls,
                    )
                    .await
                {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                debug!(
                    skipped,
                    "chapters: event stream lagged; re-checking current episode"
                );
                if !inject_chapters_for_current_episode(
                    &client,
                    priority,
                    &playlist,
                    &primary,
                    &resolved_urls,
                )
                .await
                {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

/// Collect all external subtitle URLs (`external-filename`) currently present
/// in mpv's `track-list`.
fn loaded_external_sub_urls(tracks: &[serde_json::Value]) -> HashSet<String> {
    tracks
        .iter()
        .filter(|track| {
            track.get("type").and_then(serde_json::Value::as_str) == Some("sub")
                && track.get("external").and_then(serde_json::Value::as_bool)
                    == Some(true)
        })
        .filter_map(|track| {
            track
                .get("external-filename")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .collect()
}

/// Normalize the episode's external subtitle list and place `selected == true`
/// entries first so `auto` tracks never steal selection when mpv has no active
/// subtitle yet.
fn collect_external_subtitles(
    sub: &etlp_core::Subtitle,
) -> Vec<ExternalSubtitle> {
    let mut list: Vec<ExternalSubtitle> = sub
        .externals
        .iter()
        .filter(|s| !s.url.is_empty())
        .cloned()
        .collect();
    if let Some(url) = sub.external.as_deref().filter(|s| !s.is_empty())
        && !list.iter().any(|s| s.url == url)
    {
        let has_selected = list.iter().any(|s| s.selected);
        list.push(ExternalSubtitle {
            url: url.to_owned(),
            selected: !has_selected,
            ..ExternalSubtitle::default()
        });
    }
    list
}

/// Build mpv `sub-add` IPC arguments following:
/// `sub-add <url> [<flags> [<title> [<lang>]]]`.
fn build_sub_add_args(sub: &ExternalSubtitle) -> Vec<serde_json::Value> {
    use serde_json::json;

    let flag = if sub.selected { "select" } else { "auto" };
    let title = sub.title.as_deref().filter(|s| !s.is_empty());
    let lang = sub.language.as_deref().filter(|s| !s.is_empty());

    if let Some(lang) = lang {
        vec![
            json!(sub.url),
            json!(flag),
            json!(title.unwrap_or("")),
            json!(lang),
        ]
    } else if let Some(title) = title {
        vec![json!(sub.url), json!(flag), json!(title)]
    } else {
        vec![json!(sub.url), json!(flag)]
    }
}

/// Live subtitle preference captured when the user switches tracks inside mpv.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LiveSubPref {
    /// User selected a specific external subtitle track in mpv.
    External {
        title: Option<String>,
        language: Option<String>,
        file_tag: Option<String>,
        relative_idx: usize,
    },
    /// User switched to an embedded subtitle track in mpv.
    Embedded,
    /// User explicitly disabled subtitles (`sid = no / false`) during playback.
    Disabled,
}

/// Observation ID used for `observe_property sid` inside `subtitle_injection_loop`.
const SUBTITLE_SID_OBSERVE_ID: u64 = 701;

/// Pick the best index among matched candidate positions, preferring `anchor_idx`
/// or the closest position when multiple tracks share the same key.
fn pick_closest_index(matches: &[usize], anchor_idx: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    matches
        .iter()
        .copied()
        .find(|&idx| idx == anchor_idx)
        .or_else(|| {
            matches
                .iter()
                .copied()
                .min_by_key(|&idx| idx.abs_diff(anchor_idx))
        })
}

/// Apply the user's live in-mpv subtitle preference (if any) onto the episode's
/// external subtitle list, updating `selected` flags and sorting `selected` first.
fn apply_live_sub_pref(
    list: &mut [ExternalSubtitle],
    live_pref: Option<&LiveSubPref>,
    has_embedded_in_mpv: bool,
) {
    if let Some(pref) = live_pref {
        match pref {
            LiveSubPref::Disabled => {
                for s in list.iter_mut() {
                    s.selected = false;
                }
            }
            LiveSubPref::Embedded => {
                if has_embedded_in_mpv {
                    for s in list.iter_mut() {
                        s.selected = false;
                    }
                } else if !list.iter().any(|s| s.selected)
                    && let Some(first) = list.first_mut()
                {
                    first.selected = true;
                }
            }
            LiveSubPref::External {
                title,
                language,
                file_tag,
                relative_idx,
            } => {
                let by_tag = file_tag
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .and_then(|tag| {
                        let matches: Vec<usize> = list
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| s.file_tag.as_deref() == Some(tag))
                            .map(|(i, _)| i)
                            .collect();
                        pick_closest_index(&matches, *relative_idx)
                    });
                let by_title = || {
                    title.as_deref().filter(|t| !t.is_empty()).and_then(|t| {
                        let matches: Vec<usize> = list
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| s.title.as_deref() == Some(t))
                            .map(|(i, _)| i)
                            .collect();
                        pick_closest_index(&matches, *relative_idx)
                    })
                };
                // Keep server-computed selection (which already accounts for
                // `subtitle_priority`) as the fallback when the live fansub is
                // absent in this episode.
                let by_server_default = || list.iter().position(|s| s.selected);
                let by_lang = || {
                    language.as_deref().filter(|l| !l.is_empty()).and_then(
                        |lang| {
                            let matches: Vec<usize> = list
                                .iter()
                                .enumerate()
                                .filter(|(_, s)| {
                                    s.language.as_deref().is_some_and(|l| {
                                        l.eq_ignore_ascii_case(lang)
                                    })
                                })
                                .map(|(i, _)| i)
                                .collect();
                            pick_closest_index(&matches, *relative_idx)
                        },
                    )
                };
                let by_idx = || {
                    if *relative_idx < list.len() {
                        Some(*relative_idx)
                    } else if !list.is_empty() {
                        Some(0)
                    } else {
                        None
                    }
                };

                let chosen = by_tag
                    .or_else(by_title)
                    .or_else(by_server_default)
                    .or_else(by_lang)
                    .or_else(by_idx);
                for (i, s) in list.iter_mut().enumerate() {
                    s.selected = chosen == Some(i);
                }
            }
        }
    }
    list.sort_by_key(|s| !s.selected);
}

/// Outcome of one subtitle injection attempt.
enum SubInjectOutcome {
    /// Successfully inspected a loaded file (may have injected 0+ tracks).
    Loaded { selected_url: Option<String> },
    /// Current file is still loading or unmatched; wait for `file-loaded`.
    Deferred,
    /// IPC disconnected; terminate the loop.
    Disconnected,
}

/// Inspect the currently loaded episode in mpv and add all missing external
/// subtitles via `sub-add`, sending `selected` tracks first (`select`) and
/// fallback tracks second (`auto`).
async fn inject_subtitle_for_current_episode(
    client: &MpvClient,
    playlist: &HashMap<String, PlaybackData>,
    primary: &PlaybackData,
    resolved_urls: &Mutex<HashMap<String, String>>,
    live_pref: Option<&LiveSubPref>,
) -> SubInjectOutcome {
    use serde_json::json;

    let episode = match tokio::time::timeout(
        CHAPTER_IPC_TIMEOUT,
        query_current_episode(client, playlist, Some(primary), resolved_urls),
    )
    .await
    {
        Ok(ep) => ep,
        Err(_) => {
            warn!("subtitles: timed out resolving current episode");
            return SubInjectOutcome::Deferred;
        }
    };

    let (title, ep) = match episode {
        PollEpisode::Matched { title, ep } => (title, ep),
        PollEpisode::Disconnected => return SubInjectOutcome::Disconnected,
        PollEpisode::Loading | PollEpisode::Unmatched => {
            return SubInjectOutcome::Deferred;
        }
    };

    let mut subs = collect_external_subtitles(&ep.sub);
    if subs.is_empty() {
        return SubInjectOutcome::Loaded { selected_url: None };
    }

    let (mut loaded, has_embedded_in_mpv) = match tokio::time::timeout(
        CHAPTER_IPC_TIMEOUT,
        client.command("get_property", &[json!("track-list")]),
    )
    .await
    {
        Ok(Ok(Some(serde_json::Value::Array(tracks)))) => {
            let embedded = tracks.iter().any(|track| {
                track.get("type").and_then(serde_json::Value::as_str)
                    == Some("sub")
                    && track
                        .get("external")
                        .and_then(serde_json::Value::as_bool)
                        != Some(true)
            });
            (loaded_external_sub_urls(&tracks), embedded)
        }
        Ok(Ok(None)) => {
            debug!(
                episode = %title,
                "subtitles: track-list property unavailable, deferring"
            );
            return SubInjectOutcome::Deferred;
        }
        Ok(Ok(Some(_))) => {
            debug!(
                episode = %title,
                "subtitles: unexpected non-array track-list, skipping"
            );
            return SubInjectOutcome::Deferred;
        }
        Ok(Err(ClientError::Disconnected)) => {
            return SubInjectOutcome::Disconnected;
        }
        Ok(Err(e)) => {
            warn!(
                episode = %title,
                "subtitles: failed to query track-list: {e}"
            );
            return SubInjectOutcome::Deferred;
        }
        Err(_) => {
            warn!(
                episode = %title,
                "subtitles: timed out querying track-list"
            );
            return SubInjectOutcome::Deferred;
        }
    };

    apply_live_sub_pref(&mut subs, live_pref, has_embedded_in_mpv);
    let selected_url = subs.iter().find(|s| s.selected).map(|s| s.url.clone());

    for sub in &subs {
        if loaded.contains(&sub.url) {
            debug!(
                episode = %title,
                sub_url = %sub.url,
                "subtitles: external subtitle already loaded, skipping"
            );
            continue;
        }

        let args = build_sub_add_args(sub);
        match tokio::time::timeout(
            CHAPTER_IPC_TIMEOUT,
            client.command("sub-add", &args),
        )
        .await
        {
            Ok(Ok(_)) => {
                loaded.insert(sub.url.clone());
                debug!(
                    episode = %title,
                    sub_url = %sub.url,
                    selected = sub.selected,
                    sub_title = ?sub.title,
                    sub_lang = ?sub.language,
                    "subtitles: loaded external subtitle via sub-add"
                );
            }
            Ok(Err(ClientError::Disconnected)) => {
                return SubInjectOutcome::Disconnected;
            }
            Ok(Err(e)) => {
                warn!(
                    episode = %title,
                    sub_url = %sub.url,
                    "subtitles: sub-add failed: {e}"
                );
            }
            Err(_) => {
                warn!(
                    episode = %title,
                    sub_url = %sub.url,
                    "subtitles: timed out calling sub-add"
                );
            }
        }
    }

    SubInjectOutcome::Loaded { selected_url }
}

/// Update `live_pref` when mpv pushes a `property-change` event for `sid`
/// while a file is actively loaded.
///
/// Returns `false` when the IPC connection is closed.
async fn handle_live_sid_change(
    client: &MpvClient,
    playlist: &HashMap<String, PlaybackData>,
    primary: &PlaybackData,
    resolved_urls: &Mutex<HashMap<String, String>>,
    sid_data: Option<&serde_json::Value>,
    live_pref: &mut Option<LiveSubPref>,
    last_injected_url: &mut Option<String>,
) -> bool {
    use serde_json::json;

    let Some(data) = sid_data else {
        return true;
    };
    if data.as_bool() == Some(false) || data.as_str() == Some("no") {
        *last_injected_url = None;
        *live_pref = Some(LiveSubPref::Disabled);
        debug!("subtitles: captured live preference: disabled");
        return true;
    }
    let Some(sid_num) = data.as_i64().filter(|&n| n > 0) else {
        return true;
    };

    let tracks = match tokio::time::timeout(
        CHAPTER_IPC_TIMEOUT,
        client.command("get_property", &[json!("track-list")]),
    )
    .await
    {
        Ok(Ok(Some(serde_json::Value::Array(tracks)))) => tracks,
        Ok(Err(ClientError::Disconnected)) => return false,
        _ => return true,
    };

    let Some(track) = tracks.iter().find(|t| {
        t.get("type").and_then(serde_json::Value::as_str) == Some("sub")
            && t.get("id").and_then(serde_json::Value::as_i64) == Some(sid_num)
    }) else {
        return true;
    };

    if track.get("external").and_then(serde_json::Value::as_bool) != Some(true)
    {
        *last_injected_url = None;
        *live_pref = Some(LiveSubPref::Embedded);
        debug!(
            sid = sid_num,
            "subtitles: captured live preference: embedded"
        );
        return true;
    }

    let Some(ext_url) = track
        .get("external-filename")
        .and_then(serde_json::Value::as_str)
    else {
        return true;
    };

    // Ignore the echo produced by our own `sub-add ... select` injection.
    if last_injected_url.as_deref() == Some(ext_url) {
        return true;
    }

    let ep = match tokio::time::timeout(
        CHAPTER_IPC_TIMEOUT,
        query_current_episode(client, playlist, Some(primary), resolved_urls),
    )
    .await
    {
        Ok(PollEpisode::Matched { ep, .. }) => ep,
        Ok(PollEpisode::Disconnected) => return false,
        _ => return true,
    };

    let subs = collect_external_subtitles(&ep.sub);
    if let Some((idx, matched)) =
        subs.iter().enumerate().find(|(_, s)| s.url == ext_url)
    {
        *last_injected_url = None;
        *live_pref = Some(LiveSubPref::External {
            title: matched.title.clone(),
            language: matched.language.clone(),
            file_tag: matched.file_tag.clone(),
            relative_idx: idx,
        });
        debug!(
            sub_title = ?matched.title,
            relative_idx = idx,
            "subtitles: captured live preference: external"
        );
    }

    true
}

/// Listen for mpv `file-loaded` and `sid` property-change events: attach each
/// episode's external subtitles via IPC `sub-add`, skipping duplicates already
/// in `track-list`, and follow the user's live in-mpv subtitle switches on
/// subsequent episodes.
pub async fn subtitle_injection_loop(
    client: MpvClient,
    mut events: broadcast::Receiver<Event>,
    playlist: HashMap<String, PlaybackData>,
    primary: PlaybackData,
    resolved_urls: Arc<Mutex<HashMap<String, String>>>,
) {
    use serde_json::json;

    let has_any_external = primary.sub.has_external()
        || playlist.values().any(|ep| ep.sub.has_external());
    if !has_any_external {
        return;
    }

    let mut live_pref: Option<LiveSubPref> = None;
    let mut last_injected_url: Option<String> = None;
    let mut in_loaded_file = false;

    match inject_subtitle_for_current_episode(
        &client,
        &playlist,
        &primary,
        &resolved_urls,
        live_pref.as_ref(),
    )
    .await
    {
        SubInjectOutcome::Loaded { selected_url } => {
            last_injected_url = selected_url;
            in_loaded_file = true;
        }
        SubInjectOutcome::Deferred => {}
        SubInjectOutcome::Disconnected => return,
    }

    // Observe `sid` after initial injection so manual track switches inside mpv
    // carry over to the next episode. mpv immediately pushes an initial
    // `property-change` snapshot upon `observe_property`; skip that first
    // snapshot so an unloaded/default `sid` is never mistaken for a user action.
    let mut skip_initial_sid_snapshot = tokio::time::timeout(
        CHAPTER_IPC_TIMEOUT,
        client.command(
            "observe_property",
            &[json!(SUBTITLE_SID_OBSERVE_ID), json!("sid")],
        ),
    )
    .await
    .is_ok_and(|res| res.is_ok());

    loop {
        match events.recv().await {
            Ok(ev) => match ev.event.as_str() {
                "start-file" | "end-file" => {
                    in_loaded_file = false;
                }
                "file-loaded" => match inject_subtitle_for_current_episode(
                    &client,
                    &playlist,
                    &primary,
                    &resolved_urls,
                    live_pref.as_ref(),
                )
                .await
                {
                    SubInjectOutcome::Loaded { selected_url } => {
                        last_injected_url = selected_url;
                        in_loaded_file = true;
                    }
                    SubInjectOutcome::Deferred => {
                        in_loaded_file = false;
                    }
                    SubInjectOutcome::Disconnected => break,
                },
                "property-change"
                    if ev
                        .payload
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        == Some("sid") =>
                {
                    if skip_initial_sid_snapshot {
                        skip_initial_sid_snapshot = false;
                        continue;
                    }
                    if in_loaded_file
                        && !handle_live_sid_change(
                            &client,
                            &playlist,
                            &primary,
                            &resolved_urls,
                            ev.payload.get("data"),
                            &mut live_pref,
                            &mut last_injected_url,
                        )
                        .await
                    {
                        break;
                    }
                }
                _ => {}
            },
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                debug!(
                    skipped,
                    "subtitles: event stream lagged; re-checking current episode"
                );
                match inject_subtitle_for_current_episode(
                    &client,
                    &playlist,
                    &primary,
                    &resolved_urls,
                    live_pref.as_ref(),
                )
                .await
                {
                    SubInjectOutcome::Loaded { selected_url } => {
                        last_injected_url = selected_url;
                        in_loaded_file = true;
                    }
                    SubInjectOutcome::Deferred => {
                        in_loaded_file = false;
                    }
                    SubInjectOutcome::Disconnected => break,
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

/// Position to write back / sync for an episode whose last observed position
/// is `pos`.
///
/// When the last visit itself reached the completion threshold, `pos` is used.
/// Otherwise, if an earlier visit in this session left the episode completed
/// (`historical`), that completed position wins, so revisiting a finished
/// episode and quitting near the start neither resets the media server's
/// played state nor downgrades the Trakt/Bangumi sync to "in progress".
fn effective_stop_sec(
    ep: Option<&PlaybackData>,
    pos: i64,
    historical: Option<i64>,
    dur: Option<i64>,
) -> i64 {
    let last_visit_completed = ep.is_some_and(|e| {
        e.is_complete_at_duration(pos, dur.unwrap_or(e.total_sec))
    });
    match historical {
        Some(done) if !last_visit_completed => done.max(pos),
        _ => pos,
    }
}

/// Tracks playlist entry switches for [`playlist_completion_loop`].
///
/// Each poll records the current entry's position into `stops`. When the
/// playing entry changes, the entry being left is judged on the position it
/// was *left at*: only if that reaches the completion threshold is it added to
/// `completed`. Watching past completion threshold and then seeking back before
/// leaving therefore does not count, while leaving at threshold+ is remembered
/// even if the episode is revisited later.
struct VisitContext<'a> {
    playlist: &'a HashMap<String, PlaybackData>,
    stops: &'a Mutex<HashMap<String, i64>>,
    completed: &'a Mutex<HashMap<String, i64>>,
    durations: &'a Mutex<HashMap<String, i64>>,
}

#[derive(Debug, Default)]
struct VisitTracker {
    current: Option<String>,
}

impl VisitTracker {
    fn observe(
        &mut self,
        title: &str,
        pos_sec: Option<i64>,
        cx: &VisitContext<'_>,
    ) {
        // Ignore the brief window before mpv reports a known title.
        if !cx.playlist.contains_key(title) {
            return;
        }

        if self.current.as_deref() != Some(title) {
            if let Some(prev_title) = self.current.take() {
                Self::settle(&prev_title, cx);
            }
            self.current = Some(title.to_owned());
        }

        if let Some(pos) = pos_sec.filter(|p| *p >= 0)
            && let Ok(mut map) = cx.stops.lock()
        {
            map.insert(title.to_owned(), pos);
        }
    }

    /// Settle the currently tracked episode when mpv switches to an entry
    /// outside this session's playlist (e.g. a manually inserted video).
    fn leave_current(&mut self, cx: &VisitContext<'_>) {
        if let Some(prev_title) = self.current.take() {
            Self::settle(&prev_title, cx);
        }
    }

    /// Judge the entry that was left using its last recorded position.
    fn settle(title: &str, cx: &VisitContext<'_>) {
        let Some(left_at) =
            cx.stops.lock().ok().and_then(|m| m.get(title).copied())
        else {
            return;
        };
        let dur = cx.durations.lock().ok().and_then(|m| m.get(title).copied());
        if cx.playlist.get(title).is_some_and(|ep| {
            let total = dur.filter(|&d| d > 0).unwrap_or(ep.total_sec);
            ep.is_complete_at_duration(left_at, total)
        }) && let Ok(mut map) = cx.completed.lock()
        {
            let entry = map.entry(title.to_owned()).or_insert(left_at);
            *entry = (*entry).max(left_at);
            debug!(title, left_at, "playlist: episode left completed");
        }
    }
}

/// Compare two media paths, normalizing `/` vs `\` and ASCII case on Windows.
fn paths_match(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a == b
            || a.replace('/', "\\")
                .eq_ignore_ascii_case(&b.replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Returns `true` when mpv's `playlist/{pos}/filename` matches `ep`.
fn matches_episode_filename(ep: &PlaybackData, filename: &str) -> bool {
    if filename.is_empty() {
        return false;
    }
    if ep.media_path == filename
        || (!ep.stream_url.is_empty() && ep.stream_url == filename)
        || ep.redirect_url.as_deref() == Some(filename)
    {
        return true;
    }
    if !ep.file_path.is_empty() && paths_match(&ep.file_path, filename) {
        return true;
    }
    !ep.media_path.starts_with("http") && paths_match(&ep.media_path, filename)
}

/// Resolve the currently playing mpv entry against `playlist` (and optional
/// `primary` episode for single-file sessions).
///
/// Resolution priority (never trusts `playlist-pos` index against a static
/// list, since users can reorder, delete, or insert items in mpv's playlist):
/// 1. `playlist/{pos}/title` (exact match, then `#EXTINF` newline-normalized).
/// 2. `playlist/{pos}/filename` against `media_path` / `stream_url` /
///    `redirect_url` / `file_path`.
/// 3. `media-title` fallback **only** when neither `entry_title` nor
///    `entry_filename` is available — preventing a stale global
///    `force-media-title` from misattributing an external playlist item.
fn resolve_episode_key<'a>(
    entry_title: Option<&str>,
    entry_filename: Option<&str>,
    media_title: Option<&str>,
    playlist: &'a HashMap<String, PlaybackData>,
    primary: Option<&'a PlaybackData>,
    resolved_urls: Option<&HashMap<String, String>>,
) -> Option<(String, &'a PlaybackData)> {
    let entry_title = entry_title.filter(|s| !s.is_empty());
    let entry_filename = entry_filename.filter(|s| !s.is_empty());

    if let Some(t) = entry_title {
        if let Some(ep) = playlist.get(t) {
            return Some((t.to_owned(), ep));
        }
        if let Some(p) = primary
            && p.media_title == t
        {
            return Some((p.media_title.clone(), p));
        }
        // `#EXTINF` replaces '\n' / '\r' with spaces when building the m3u8.
        if let Some((k, ep)) = playlist
            .iter()
            .find(|(k, _)| k.replace(['\n', '\r'], " ") == t)
        {
            return Some((k.clone(), ep));
        }
        if let Some(p) = primary
            && p.media_title.replace(['\n', '\r'], " ") == t
        {
            return Some((p.media_title.clone(), p));
        }
    }

    if let Some(f) = entry_filename {
        if let Some(key) = resolved_urls.and_then(|m| m.get(f))
            && let Some(ep) = playlist.get(key)
        {
            return Some((key.clone(), ep));
        }
        if let Some((k, ep)) = playlist
            .iter()
            .find(|(_, ep)| matches_episode_filename(ep, f))
        {
            return Some((k.clone(), ep));
        }
        if let Some(p) = primary
            && matches_episode_filename(p, f)
        {
            return Some((p.media_title.clone(), p));
        }
    }

    // Only fall back to `media-title` when mpv gave us no per-entry identity.
    if entry_title.is_none()
        && entry_filename.is_none()
        && let Some(t) = media_title.filter(|s| !s.is_empty())
    {
        if let Some(ep) = playlist.get(t) {
            return Some((t.to_owned(), ep));
        }
        if let Some(p) = primary
            && p.media_title == t
        {
            return Some((p.media_title.clone(), p));
        }
    }

    None
}

enum PollEpisode<'a> {
    /// Current mpv entry matches a registered episode.
    Matched { title: String, ep: &'a PlaybackData },
    /// mpv is actively playing an entry that is not in this session's playlist
    /// (e.g. a manually inserted external video).
    Unmatched,
    /// mpv has not reported a valid playlist entry yet (still loading).
    Loading,
    /// mpv IPC disconnected.
    Disconnected,
}

/// Query mpv for the currently playing entry and resolve it to a registered
/// episode without relying on `playlist-pos` indexing into a static list.
async fn query_current_episode<'a>(
    client: &MpvClient,
    playlist: &'a HashMap<String, PlaybackData>,
    primary: Option<&'a PlaybackData>,
    resolved_urls: &Mutex<HashMap<String, String>>,
) -> PollEpisode<'a> {
    use serde_json::json;

    let playlist_pos = match client
        .command("get_property", &[json!("playlist-pos")])
        .await
    {
        Ok(Some(v)) => v.as_i64(),
        Ok(None) => None,
        Err(_) => return PollEpisode::Disconnected,
    };

    if let Some(pos) = playlist_pos {
        // Explicit negative index (e.g. `-1` when idle after deleting all
        // entries): treat as loading/idle rather than falling back to a
        // potentially stale `media-title`.
        if pos < 0 {
            return PollEpisode::Loading;
        }

        let entry_title = match client
            .command("get_property", &[json!(format!("playlist/{pos}/title"))])
            .await
        {
            Ok(Some(v)) => {
                v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
            }
            Ok(None) => None,
            Err(_) => return PollEpisode::Disconnected,
        };

        // Fast path: `#EXTINF` title matched directly (1 extra IPC call).
        if let Some((title, ep)) = resolve_episode_key(
            entry_title.as_deref(),
            None,
            None,
            playlist,
            primary,
            None,
        ) {
            return PollEpisode::Matched { title, ep };
        }

        let entry_filename = match client
            .command(
                "get_property",
                &[json!(format!("playlist/{pos}/filename"))],
            )
            .await
        {
            Ok(Some(v)) => {
                v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
            }
            Ok(None) => None,
            Err(_) => return PollEpisode::Disconnected,
        };

        let media_title = if entry_title.is_none() && entry_filename.is_none() {
            match client
                .command("get_property", &[json!("media-title")])
                .await
            {
                Ok(Some(v)) => {
                    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
                }
                Ok(None) => None,
                Err(_) => return PollEpisode::Disconnected,
            }
        } else {
            None
        };

        let resolved_guard = resolved_urls.lock().ok();
        return match resolve_episode_key(
            entry_title.as_deref(),
            entry_filename.as_deref(),
            media_title.as_deref(),
            playlist,
            primary,
            resolved_guard.as_deref(),
        ) {
            Some((title, ep)) => PollEpisode::Matched { title, ep },
            None if entry_title.is_some() || entry_filename.is_some() => {
                PollEpisode::Unmatched
            }
            None => PollEpisode::Loading,
        };
    }

    // `playlist-pos` property unavailable: fall back to `media-title`.
    let media_title = match client
        .command("get_property", &[json!("media-title")])
        .await
    {
        Ok(Some(v)) => v.as_str().filter(|s| !s.is_empty()).map(str::to_owned),
        Ok(None) => None,
        Err(_) => return PollEpisode::Disconnected,
    };
    match resolve_episode_key(
        None,
        None,
        media_title.as_deref(),
        playlist,
        primary,
        None,
    ) {
        Some((title, ep)) => PollEpisode::Matched { title, ep },
        None => PollEpisode::Loading,
    }
}

/// Record the latest playback position of every episode an mpv playlist visits,
/// keyed by media-title, into `stops`, and remember episodes that were left at
/// or past the completion threshold in `completed`.
///
/// Runs for multi-episode playlists only and polls until mpv's IPC disconnects.
/// Unlike [`realtime_playing_feedback_loop`] it sends nothing to the media
/// server, so it runs even when progress reporting is disabled. The captured
/// positions are merged into `stop_times` by [`PlayerManager::collect_stop_times`]
/// after the player exits.
#[allow(clippy::too_many_arguments)]
pub async fn playlist_completion_loop(
    client: MpvClient,
    playlist: HashMap<String, PlaybackData>,
    _ordered_playlist: Vec<PlaybackData>,
    stops: Arc<Mutex<HashMap<String, i64>>>,
    completed: Arc<Mutex<HashMap<String, i64>>>,
    active_episode: Arc<Mutex<Option<String>>>,
    durations: Arc<Mutex<HashMap<String, i64>>>,
    resolved_urls: Arc<Mutex<HashMap<String, String>>>,
) {
    use serde_json::json;

    if playlist.len() <= 1 {
        return;
    }

    let mut tracker = VisitTracker::default();
    loop {
        let title = match query_current_episode(
            &client,
            &playlist,
            None,
            &resolved_urls,
        )
        .await
        {
            PollEpisode::Matched { title, .. } => title,
            PollEpisode::Unmatched => {
                // Playing an external item outside this session's playlist:
                // settle the previous episode and clear `active_episode` so
                // player exit does not overwrite it with the external item's
                // stop position.
                let cx = VisitContext {
                    playlist: &playlist,
                    stops: &stops,
                    completed: &completed,
                    durations: &durations,
                };
                tracker.leave_current(&cx);
                if let Ok(mut act) = active_episode.lock() {
                    *act = None;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            PollEpisode::Loading => {
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            PollEpisode::Disconnected => break,
        };

        // `None` while mpv has no position yet (file still loading); a real
        // `0` (seeked back to the start) is kept so it overwrites stale values.
        let mut pos_sec: Option<i64> =
            match client.command("get_property", &[json!("time-pos")]).await {
                Ok(Some(v)) => v.as_f64().map(|p| p as i64),
                Ok(None) => None,
                Err(_) => break,
            };

        if pos_sec.is_none() {
            let eof = client
                .command("get_property", &[json!("eof-reached")])
                .await
                .ok()
                .flatten()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if eof && let Some(ep) = playlist.get(&title) {
                pos_sec = Some(ep.total_sec);
            }
        }

        if let Ok(Some(dur_val)) =
            client.command("get_property", &[json!("duration")]).await
            && let Some(dur_sec) = dur_val.as_f64().map(|d| d as i64)
            && dur_sec > 0
            && let Ok(mut durs) = durations.lock()
        {
            durs.insert(title.clone(), dur_sec);
        }

        if let Ok(mut act) = active_episode.lock() {
            *act = Some(title.clone());
        }

        let cx = VisitContext {
            playlist: &playlist,
            stops: &stops,
            completed: &completed,
            durations: &durations,
        };
        tracker.observe(&title, pos_sec, &cx);

        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    if let Some(last) = tracker.current.take() {
        let cx = VisitContext {
            playlist: &playlist,
            stops: &stops,
            completed: &completed,
            durations: &durations,
        };
        VisitTracker::settle(&last, &cx);
    }
}

/// Force the current playlist entry's title to win over the file's embedded
/// `title` metadata.
///
/// mpv resolves `media-title` as `force-media-title` → embedded metadata title →
/// playlist entry title → filename. When a stream carries its own `title` tag it
/// therefore overrides the episode name we put in the `#EXTINF` line, so the OSD
/// and window show the wrong title and the progress loop (which keys episodes by
/// `media-title`) fails to match. This loop watches the current entry's unique
/// `playlist/{pos}/id` and, on every entry change (including when the active
/// entry is deleted and the next entry slides into the same index), copies that
/// entry's playlist title into `force-media-title`, guaranteeing the playlist
/// name is what mpv displays and reports.
///
/// Exits when mpv's IPC disconnects.
pub async fn force_playlist_title_loop(
    client: MpvClient,
    resolved_urls: Arc<Mutex<HashMap<String, String>>>,
) {
    use serde_json::json;

    let mut last_entry_id: Option<i64> = None;
    let mut applied_force_title = false;
    loop {
        let pos = match client
            .command("get_property", &[json!("playlist-pos")])
            .await
        {
            Ok(Some(v)) => v.as_i64().unwrap_or(-1),
            Ok(None) => -1,
            Err(_) => break,
        };

        if pos >= 0 {
            // `playlist/{pos}/id` is unique per entry and stays stable across
            // reordering while changing when the active entry is deleted and
            // replaced at the same index. Fall back to negative index if absent.
            let entry_id = match client
                .command("get_property", &[json!(format!("playlist/{pos}/id"))])
                .await
            {
                Ok(Some(v)) => v.as_i64().or(Some(-pos - 1)),
                Ok(None) => Some(-pos - 1),
                Err(_) => break,
            };

            if entry_id != last_entry_id {
                // Read the title mpv parsed from the playlist's #EXTINF line,
                // falling back to `resolved_urls` for entries replaced by
                // `redirect_next_ep_loop` (whose `playlist/{pos}/title` is
                // read-only / unset in mpv).
                let mut title = client
                    .command(
                        "get_property",
                        &[json!(format!("playlist/{pos}/title"))],
                    )
                    .await
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .filter(|s| !s.is_empty());

                if title.is_none()
                    && let Ok(Some(fn_val)) = client
                        .command(
                            "get_property",
                            &[json!(format!("playlist/{pos}/filename"))],
                        )
                        .await
                    && let Some(filename) =
                        fn_val.as_str().filter(|s| !s.is_empty())
                {
                    title = resolved_urls
                        .lock()
                        .ok()
                        .and_then(|m| m.get(filename).cloned());
                }

                if let Some(title) = title {
                    let _ = client
                        .command(
                            "set_property",
                            &[json!("force-media-title"), json!(title)],
                        )
                        .await;
                    applied_force_title = true;
                } else if applied_force_title {
                    // Clear our previous override when switching to an external
                    // entry that has no `#EXTINF` title (without disturbing
                    // single-file `--force-media-title` CLI overrides).
                    let _ = client
                        .command(
                            "set_property",
                            &[json!("force-media-title"), json!("")],
                        )
                        .await;
                    applied_force_title = false;
                }
                last_entry_id = entry_id;
            }
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

// ── Background loops (mpv-only) ───────────────────────────────────────────────

/// Returns the download task-id for `ep`: `media_source_id` when non-empty,
/// otherwise `item_id`. Mirrors the scheme used by the `/gui` route handler.
fn dl_task_id(ep: &PlaybackData) -> &str {
    if !ep.media_source_id.is_empty() {
        &ep.media_source_id
    } else {
        &ep.item_id
    }
}

/// Interval between realtime progress heartbeats during normal playback.
const PROGRESS_INTERVAL_SECS: u64 = 10;

/// Interval between realtime progress heartbeats while the player is paused.
///
/// Emby / Jellyfin sessions time out if they receive no heartbeat; this slower
/// cadence keeps the session alive without flooding the server.
const PAUSED_INTERVAL_SECS: u64 = 30;

/// Maximum continuous pause duration before heartbeats are suppressed.
///
/// After this many seconds without resuming, the user is considered AFK and
/// the server is no longer notified until playback resumes.
const PAUSE_TIMEOUT_SECS: u64 = 10 * 60;

/// Report realtime playback position to Emby / Jellyfin.
///
/// Sends `Start` when the playing episode changes, `Playing` for periodic
/// heartbeats, and `End` when switching away from an episode.
///
/// Heartbeat cadence:
/// - Playing: every `PROGRESS_INTERVAL_SECS` (10 s).
/// - Paused:  every `PAUSED_INTERVAL_SECS` (30 s) — keeps the Emby session
///   alive without flooding the server.
/// - Pause / resume transition: one immediate report, then the cadence for
///   the new state.
/// - Long pause: after `PAUSE_TIMEOUT_SECS` (10 min) of continuous pause,
///   heartbeats are suppressed entirely. mpv is still polled at the paused
///   cadence so resume is detected promptly; reporting resumes on the next
///   play event.
///
/// Exits when mpv's IPC disconnects. Plex and STRM media are skipped.
/// Finish the outgoing episode in [`realtime_playing_feedback_loop`]: cancel
/// any in-flight download, report `PlaybackEvent::End` with the most accurate
/// position, and mark as played when the completion threshold was reached.
#[allow(clippy::too_many_arguments)]
async fn finish_realtime_episode(
    http: &HttpClient,
    prev_ep: &PlaybackData,
    prev_title: Option<&str>,
    req_sec: i64,
    cancel_tx: Option<&UnboundedSender<String>>,
    stops: &Mutex<HashMap<String, i64>>,
    completed_eps: &Mutex<HashMap<String, i64>>,
    realtime_session: &Mutex<RealtimeSessionState>,
) {
    if let Some(tx) = cancel_tx {
        let id = dl_task_id(prev_ep).to_owned();
        let _ = tx.send(id);
    }
    let mut final_req_sec = req_sec;
    if let Some(prev_title) = prev_title {
        // Prefer the 250 ms-resolution position from the completion
        // loop over the last heartbeat.
        if let Some(saved_pos) =
            stops.lock().ok().and_then(|m| m.get(prev_title).copied())
        {
            final_req_sec = saved_pos;
        }
        // Leaving a revisited episode that an earlier visit
        // finished: do not reset its played state on the server.
        let historical = completed_eps
            .lock()
            .ok()
            .and_then(|m| m.get(prev_title).copied());
        final_req_sec =
            effective_stop_sec(Some(prev_ep), final_req_sec, historical, None);
    }
    let _ = realtime_progress(http, prev_ep, final_req_sec, PlaybackEvent::End)
        .await;
    {
        let mut state = match realtime_session.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        state.open_episode = None;
    }
    if prev_ep.is_complete_at(final_req_sec) {
        let _ = mark_as_played(http, prev_ep).await;
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn realtime_playing_feedback_loop(
    data: PlaybackData,
    client: MpvClient,
    http: HttpClient,
    playlist: HashMap<String, PlaybackData>,
    ordered_playlist: Vec<PlaybackData>,
    cancel_tx: Option<UnboundedSender<String>>,
    realtime_started: Arc<AtomicBool>,
    stops: Arc<Mutex<HashMap<String, i64>>>,
    completed_eps: Arc<Mutex<HashMap<String, i64>>>,
) {
    realtime_playing_feedback_loop_inner(
        data,
        client,
        http,
        playlist,
        ordered_playlist,
        cancel_tx,
        realtime_started,
        Arc::new(Mutex::new(RealtimeSessionState::default())),
        stops,
        completed_eps,
        Arc::new(Mutex::new(HashMap::new())),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::collapsible_if)]
async fn realtime_playing_feedback_loop_inner(
    data: PlaybackData,
    client: MpvClient,
    http: HttpClient,
    playlist: HashMap<String, PlaybackData>,
    _ordered_playlist: Vec<PlaybackData>,
    cancel_tx: Option<UnboundedSender<String>>,
    realtime_started: Arc<AtomicBool>,
    realtime_session: Arc<Mutex<RealtimeSessionState>>,
    stops: Arc<Mutex<HashMap<String, i64>>>,
    completed_eps: Arc<Mutex<HashMap<String, i64>>>,
    resolved_urls: Arc<Mutex<HashMap<String, String>>>,
) {
    // STRM sentinel (total_sec == 86400) and Plex are not supported.
    if data.runtime_missing() || data.server == etlp_core::Server::Plex {
        info!("realtime_feedback: skip (STRM or Plex)");
        return;
    }

    let interval = Duration::from_secs(PROGRESS_INTERVAL_SECS);
    let paused_interval = Duration::from_secs(PAUSED_INTERVAL_SECS);
    let poll_interval = Duration::from_millis(500);
    let mut last_key: Option<String> = None;
    let mut last_ep: Option<PlaybackData> = None;
    let mut req_sec: i64 = 0;
    let mut was_paused: bool = false;
    let mut last_heartbeat = std::time::Instant::now();
    // Tracks when the current pause started; None while playing.
    let mut pause_started_at: Option<std::time::Instant> = None;

    loop {
        let (title, ep) = match query_current_episode(
            &client,
            &playlist,
            Some(&data),
            &resolved_urls,
        )
        .await
        {
            PollEpisode::Matched { title, ep } => (title, ep),
            PollEpisode::Unmatched => {
                // User switched to an external video outside this session:
                // end the outgoing episode cleanly instead of misreporting.
                if let Some(prev_ep) = last_ep.take() {
                    finish_realtime_episode(
                        &http,
                        &prev_ep,
                        last_key.as_deref(),
                        req_sec,
                        cancel_tx.as_ref(),
                        &stops,
                        &completed_eps,
                        &realtime_session,
                    )
                    .await;
                    last_key = None;
                    pause_started_at = None;
                }
                tokio::time::sleep(poll_interval).await;
                continue;
            }
            PollEpisode::Loading => {
                tokio::time::sleep(poll_interval).await;
                continue;
            }
            PollEpisode::Disconnected => break,
        };

        let pos_sec_opt: Option<i64> = match client
            .command("get_property", &[serde_json::json!("time-pos")])
            .await
        {
            Ok(Some(v)) => Some(v.as_f64().unwrap_or(0.0) as i64),
            Ok(None) => None,
            Err(_) => break,
        };
        let paused: bool = match client
            .command("get_property", &[serde_json::json!("pause")])
            .await
        {
            Ok(Some(v)) => v.as_bool().unwrap_or(false),
            Ok(None) => false,
            Err(_) => break,
        };

        let pause_changed = paused != was_paused;

        if last_key.as_deref() != Some(&title) {
            // Episode changed: cancel stale download, send End + Start.
            if let Some(prev_ep) = last_ep.take() {
                finish_realtime_episode(
                    &http,
                    &prev_ep,
                    last_key.as_deref(),
                    req_sec,
                    cancel_tx.as_ref(),
                    &stops,
                    &completed_eps,
                    &realtime_session,
                )
                .await;
            }
            let already_finalized = match realtime_session.lock() {
                Ok(g) => g.finalized,
                Err(p) => p.into_inner().finalized,
            };
            if already_finalized {
                break;
            }
            let start_pos = pos_sec_opt.unwrap_or(0);
            if realtime_progress(&http, ep, start_pos, PlaybackEvent::Start)
                .await
                .is_ok()
            {
                let close_sec_if_finalized = {
                    let mut state = match realtime_session.lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    if state.finalized {
                        let written = state
                            .written_positions
                            .get(&(
                                ep.item_id.clone(),
                                ep.play_session_id.clone(),
                            ))
                            .copied();
                        Some(written.unwrap_or_else(|| ep.start_sec.max(0)))
                    } else {
                        state.open_episode = Some((title.clone(), ep.clone()));
                        None
                    }
                };
                if let Some(close_sec) = close_sec_if_finalized {
                    let _ = realtime_progress(
                        &http,
                        ep,
                        close_sec,
                        PlaybackEvent::End,
                    )
                    .await;
                    break;
                }
                realtime_started.store(true, Ordering::Release);
            }
            last_key = Some(title.clone());
            last_ep = Some(ep.clone());
            req_sec = start_pos;
            was_paused = paused;
            last_heartbeat = std::time::Instant::now();
            tokio::time::sleep(poll_interval).await;
            continue;
        }

        // Within the same episode, do not report fake 0s while mpv is still loading/opening
        let Some(pos_sec) = pos_sec_opt else {
            tokio::time::sleep(poll_interval).await;
            continue;
        };

        // Pause/resume transition: report exactly once, then switch cadence.
        if pause_changed {
            if paused {
                pause_started_at = Some(std::time::Instant::now());
            } else {
                pause_started_at = None;
            }
            let _ =
                realtime_progress(&http, ep, pos_sec, PlaybackEvent::Playing)
                    .await;
            req_sec = pos_sec;
            was_paused = paused;
            last_heartbeat = std::time::Instant::now();
            tokio::time::sleep(poll_interval).await;
            continue;
        }
        was_paused = paused;

        // While paused: report every PAUSED_INTERVAL_SECS unless the pause
        // has lasted longer than PAUSE_TIMEOUT_SECS, in which case heartbeats
        // are suppressed until the user resumes playback.
        if paused {
            let timed_out = pause_started_at
                .map(|t| t.elapsed().as_secs() >= PAUSE_TIMEOUT_SECS)
                .unwrap_or(false);
            if !timed_out && last_heartbeat.elapsed() >= paused_interval {
                let _ = realtime_progress(
                    &http,
                    ep,
                    pos_sec,
                    PlaybackEvent::Playing,
                )
                .await;
                req_sec = pos_sec;
                last_heartbeat = std::time::Instant::now();
            }
            tokio::time::sleep(poll_interval).await;
            continue;
        }

        // Playing: detect seek (> 3s jump) or periodic heartbeat cadence.
        let seeked = (pos_sec - req_sec).abs() > 3;
        let heartbeat_due = last_heartbeat.elapsed() >= interval;
        if seeked || heartbeat_due {
            let _ =
                realtime_progress(&http, ep, pos_sec, PlaybackEvent::Playing)
                    .await;
            req_sec = pos_sec;
            last_heartbeat = std::time::Instant::now();
        }
        tokio::time::sleep(poll_interval).await;
    }

    // The final Sessions/Playing/Stopped is sent by write_progress, which
    // uses the position captured by mpv_stop_sec (polled at 500 ms) for
    // higher accuracy than the last heartbeat position here.
    let _ = last_ep;
    let _ = last_key;

    info!("realtime_feedback loop exited");
}

/// Watch the playlist for episodes that have reached 50 % completion and
/// pre-resolve their successor's redirect URL in mpv's internal playlist.
///
/// Exits when mpv's IPC disconnects or the playlist is exhausted. Only
/// handles HTTP sources (`media_path.starts_with("http")`); local files are
/// skipped. When appending the resolved URL, the episode title is included
/// so mpv shows it in the playlist UI instead of the bare URL.
pub async fn redirect_next_ep_loop(
    client: MpvClient,
    playlist: HashMap<String, PlaybackData>,
    http: HttpClient,
    shared_resolved_urls: Arc<Mutex<HashMap<String, String>>>,
) {
    if playlist.len() <= 1 {
        return;
    }

    // Sort keys by PlaybackData::order so the sequence matches the mpv
    // playlist order. HashMap iteration order is non-deterministic; using
    // it directly causes next-episode lookups to pick the wrong entry,
    // leading to a permanent "filename mismatch" on every 5-second poll.
    let mut keys: Vec<String> = playlist.keys().cloned().collect();
    keys.sort_by_key(|k| {
        playlist.get(k).and_then(|e| e.order).unwrap_or(i64::MAX)
    });
    let mut done: HashSet<String> = HashSet::new();
    let mut resolved_urls: HashMap<String, String> = HashMap::new();
    let mut new_loadfile_fmt: Option<bool> = None;

    'outer: loop {
        // Poll mpv: exit when IPC disconnects.
        let title_val = match client
            .command("get_property", &[serde_json::json!("media-title")])
            .await
        {
            Ok(v) => v,
            Err(_) => break,
        };
        let cur_title = title_val.and_then(|v| v.as_str().map(str::to_owned));
        let pos_sec: f64 = match client
            .command("get_property", &[serde_json::json!("time-pos")])
            .await
        {
            Ok(Some(v)) => v.as_f64().unwrap_or(0.0),
            _ => {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };

        for (ep_idx, key) in keys.iter().enumerate() {
            if done.contains(key) {
                continue;
            }
            let ep = match playlist.get(key) {
                Some(e) => e,
                None => continue,
            };

            // Only redirect HTTP sources.
            if !ep.media_path.starts_with("http") {
                return;
            }

            // Check if this episode's position has passed 50 %.
            let is_current = cur_title.as_deref() == Some(key.as_str());
            if is_current && ep.total_sec > 0 {
                let progress = pos_sec / ep.total_sec as f64;
                if progress < 0.5 {
                    continue;
                }
            } else if !is_current {
                continue;
            }

            // Last entry — nothing to redirect.
            let next_idx = ep_idx + 1;
            if next_idx >= keys.len() {
                break 'outer;
            }
            let next_key = match keys.get(next_idx) {
                Some(k) => k,
                None => break 'outer,
            };
            let next_ep = match playlist.get(next_key) {
                Some(e) => e,
                None => continue,
            };

            // Find the current entry's index in mpv's actual playlist.
            let mpv_playlist = match client
                .command("get_property", &[serde_json::json!("playlist")])
                .await
            {
                Ok(Some(v)) => v,
                _ => break 'outer,
            };
            let entries: Vec<serde_json::Value> =
                match serde_json::from_value(mpv_playlist) {
                    Ok(v) => v,
                    Err(_) => continue,
                };

            let cu_url = &ep.stream_url;
            let cu_re_url = resolved_urls
                .get(key)
                .map(String::as_str)
                .or(ep.redirect_url.as_deref());

            let cur_mpv_idx =
                find_current_mpv_index(&entries, cu_url, cu_re_url);

            let Some(cur_mpv_idx) = cur_mpv_idx else {
                info!(
                    "redirect_next_ep: current entry not found in mpv \
                     playlist for {:?}",
                    etlp_net::redact_sensitive_url(key)
                );
                done.insert(key.clone());
                continue;
            };
            let next_mpv_idx = cur_mpv_idx + 1;
            if next_mpv_idx >= entries.len() {
                break 'outer;
            }
            let next_filename = entries
                .get(next_mpv_idx)
                .and_then(|e| e.get("filename"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if next_filename != next_ep.stream_url {
                debug!(
                    next_key = %etlp_net::redact_sensitive_url(next_key),
                    expected = %etlp_net::redact_sensitive_url(&next_ep.stream_url),
                    got = %etlp_net::redact_sensitive_url(next_filename),
                    "redirect_next_ep: next entry filename mismatch, skip"
                );
                continue;
            }

            // Resolve the redirect URL for the next episode.
            let ne_re_url =
                match http.resolve_redirect(&next_ep.stream_url).await {
                    Ok(url) => url,
                    Err(e) => {
                        warn!("redirect_next_ep: resolve_redirect failed: {e}");
                        continue;
                    }
                };

            // Append the resolved URL with per-file title options passed as a
            // JSON object (handling mpv >= 0.38's `index` parameter via
            // `command-list` detection).
            let new_fmt = match new_loadfile_fmt {
                Some(v) => v,
                None => {
                    let v =
                        crate::mpv::detect_new_loadfile_format_client(&client)
                            .await;
                    new_loadfile_fmt = Some(v);
                    v
                }
            };
            let opts = crate::mpv::LoadOptions {
                media_title: Some(next_ep.media_title.clone()),
                ..crate::mpv::LoadOptions::default()
            };
            let total = entries.len() as i64;
            let ni = next_mpv_idx as i64;
            if crate::mpv::loadfile_client(
                &client,
                &ne_re_url,
                crate::mpv::LoadMode::Append,
                &opts,
                new_fmt,
            )
            .await
            .is_err()
            {
                break 'outer;
            }
            // Register the resolved URL before moving the entry into place so
            // `playlist_completion_loop`, `realtime_playing_feedback_loop`, and
            // `force_playlist_title_loop` can identify it even if mpv ignores
            // `set_property playlist/{idx}/title`.
            if let Ok(mut map) = shared_resolved_urls.lock() {
                map.insert(ne_re_url.clone(), next_key.clone());
            }
            // Set the playlist entry title for the just-appended item so
            // mpv's playlist UI shows the episode name instead of the URL
            // even before that entry starts playing.
            let _ = client
                .command(
                    "set_property",
                    &[
                        serde_json::json!(format!("playlist/{total}/title")),
                        serde_json::json!(next_ep.media_title),
                    ],
                )
                .await;
            // Move the newly appended entry to position ni, pushing the
            // original (unresolved) next entry to ni+1, then remove it.
            if client
                .command(
                    "playlist-move",
                    &[serde_json::json!(total), serde_json::json!(ni)],
                )
                .await
                .is_err()
            {
                break 'outer;
            }
            if client
                .command("playlist-remove", &[serde_json::json!(ni + 1)])
                .await
                .is_err()
            {
                break 'outer;
            }

            info!(
                "redirect_next_ep: resolved {:?} → {}",
                etlp_net::redact_sensitive_url(next_key),
                etlp_net::redact_sensitive_url(&ne_re_url)
            );
            resolved_urls.insert(next_key.clone(), ne_re_url);
            done.insert(key.clone());
        }

        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    info!("redirect_next_ep loop exited");
}

/// Locate the currently playing entry in mpv's `playlist` property by matching
/// against either the original `stream_url` or a previously resolved
/// `redirect_url`.
fn find_current_mpv_index(
    entries: &[serde_json::Value],
    stream_url: &str,
    redirect_url: Option<&str>,
) -> Option<usize> {
    entries.iter().position(|e| {
        let filename = e.get("filename").and_then(|v| v.as_str()).unwrap_or("");
        let is_active =
            e.get("playing").and_then(|v| v.as_bool()).unwrap_or(false)
                || e.get("current").and_then(|v| v.as_bool()).unwrap_or(false);
        is_active
            && (filename == stream_url
                || redirect_url.is_some_and(|re| filename == re))
    })
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use etlp_core::{IntroMarkers, PlaybackData, Server, Subtitle};
    use std::collections::BTreeMap;

    fn dummy_data(media_title: &str, start_sec: i64) -> PlaybackData {
        PlaybackData {
            server: Server::Emby,
            scheme: "http".into(),
            netloc: "localhost:8096".into(),
            api_key: "key".into(),
            device_id: "dev".into(),
            client_name: None,
            device_name: None,
            client_version: None,
            client_id: None,
            play_session_id: "session".into(),
            headers: BTreeMap::new(),
            user_id: "user".into(),
            server_version: "4.8.0".into(),
            item_id: format!("item-{media_title}"),
            media_source_id: "src1".into(),
            rating_key: None,
            file_path: "/mnt/video.mkv".into(),
            source_path: "/mnt/video.mkv".into(),
            basename: "video.mkv".into(),
            media_basename: "video.mkv".into(),
            stream_url: "http://localhost:8096/videos/item1/stream".into(),
            media_path: "/mnt/video.mkv".into(),
            media_title: media_title.into(),
            fake_name: String::new(),
            start_sec,
            total_sec: 3600,
            position: 0.0,
            size: 0,
            completion_percent: 0.0,
            resume_rewind_sec: 0,
            mount_disk_mode: false,
            is_multiple_episodes: false,
            is_strm: false,
            strm_direct: false,
            is_http_source: false,
            is_http_direct_strm: false,
            sub: Subtitle::default(),
            intro: IntroMarkers::default(),
            chapters: Vec::new(),
            order: None,
            index: None,
            is_start_file: true,
            redirect_url: None,
            stop_sec: None,
            item_type: String::new(),
            provider_ids: BTreeMap::new(),
            series_id: String::new(),
            series_name: String::new(),
            original_title: String::new(),
            item_name: String::new(),
            season_number: None,
            premiere_date: None,
            genres: Vec::new(),
        }
    }

    fn make_mgr(data: PlaybackData) -> PlayerManager {
        PlayerManager::new(PlayerHandle::Stub, data)
    }

    // ── collect_stop_times (unit logic, no real player) ──────────────────────

    #[test]
    fn stop_times_populated_after_collect() {
        let data = dummy_data("Anime S01E01", 0);
        let mut mgr = make_mgr(data);
        mgr.stop_times.insert("Anime S01E01".into(), 1800);
        assert_eq!(mgr.stop_times.get("Anime S01E01"), Some(&1800));
    }

    #[test]
    fn stub_handle_reports_no_pid() {
        let data = dummy_data("Anime S01E01", 0);
        let mgr = make_mgr(data);
        // The test stub tracks no OS process, so window activation is skipped.
        assert_eq!(mgr.handle.pid(), None);
    }

    #[test]
    fn register_playlist_stores_episode() {
        let data = dummy_data("Anime S01E01", 0);
        let ep2 = dummy_data("Anime S01E02", 0);
        let mut mgr = make_mgr(data);
        mgr.register_playlist("Anime S01E02".into(), ep2);
        assert!(mgr.playlist.contains_key("Anime S01E02"));
    }

    // ── collect_stop_times playlist merge ─────────────────────────────────────

    #[tokio::test]
    async fn collect_merges_completed_playlist_episodes() {
        let completion_sec =
            (3600.0 * etlp_core::PLAYBACK_COMPLETION_RATIO).round() as i64;
        let mut mgr = make_mgr(dummy_data("Anime S01E01", 0));
        mgr.register_playlist(
            "Anime S01E01".into(),
            dummy_data("Anime S01E01", 0),
        );
        mgr.register_playlist(
            "Anime S01E02".into(),
            dummy_data("Anime S01E02", 0),
        );
        mgr.register_playlist(
            "Anime S01E03".into(),
            dummy_data("Anime S01E03", 0),
        );

        {
            let mut stops = mgr.playlist_stops.lock().unwrap();
            stops.insert("Anime S01E01".into(), 1000); // primary: kept regardless
            stops.insert("Anime S01E02".into(), completion_sec);
            stops.insert("Anime S01E03".into(), completion_sec - 1);
        }

        // The Stub handle returns None from stop_sec(), so only the merged
        // playlist data drives the result.
        mgr.collect_stop_times().await;

        assert_eq!(mgr.stop_times.get("Anime S01E01"), Some(&1000));
        assert_eq!(mgr.stop_times.get("Anime S01E02"), Some(&completion_sec));
        assert!(
            !mgr.stop_times.contains_key("Anime S01E03"),
            "a later episode below the threshold must not be marked"
        );
    }

    // ── completed_entries completion flag ─────────────────────────────────────

    #[test]
    fn completed_entries_flags_watched_vs_in_progress() {
        let completion_sec =
            (3600.0 * etlp_core::PLAYBACK_COMPLETION_RATIO).round() as i64;
        let mut mgr = make_mgr(dummy_data("Anime S01E01", 0));
        mgr.register_playlist(
            "Anime S01E01".into(),
            dummy_data("Anime S01E01", 0),
        );
        mgr.register_playlist(
            "Anime S01E02".into(),
            dummy_data("Anime S01E02", 0),
        );
        mgr.stop_times.insert("Anime S01E01".into(), 1800); // 50 %: watching
        mgr.stop_times.insert("Anime S01E02".into(), completion_sec);

        let entries = mgr.completed_entries();
        let by_title = |title: &str| {
            entries
                .iter()
                .find(|e| e.data.media_title == title)
                .copied()
                .unwrap()
        };

        let e1 = by_title("Anime S01E01");
        assert!(!e1.completed, "50 % must report as in-progress");
        assert!((e1.progress - 50.0).abs() < 0.001);

        let e2 = by_title("Anime S01E02");
        assert!(e2.completed, "completion threshold must report as watched");
        assert!(
            (e2.progress - etlp_core::PLAYBACK_COMPLETION_PERCENT).abs()
                < 0.001
        );
    }

    #[test]
    fn completed_entries_respects_custom_completion_threshold() {
        let mut d1 = dummy_data("Anime S01E01", 0);
        d1.completion_percent = 80.0;
        let mut mgr = make_mgr(d1.clone());
        mgr.register_playlist("Anime S01E01".into(), d1);
        mgr.stop_times.insert("Anime S01E01".into(), 2880); // 80 % of 3600

        let entries = mgr.completed_entries();
        assert!(
            entries.first().is_some_and(|e| e.completed),
            "80 % must complete when threshold is 80 %"
        );
    }

    #[test]
    fn completed_entries_progress_zero_when_duration_unknown() {
        let mut data = dummy_data("Movie", 0);
        data.total_sec = 0; // unknown runtime
        let mut mgr = make_mgr(data);
        mgr.stop_times.insert("Movie".into(), 1200);

        let entries = mgr.completed_entries();
        let e = entries.first().unwrap();
        assert!(!e.completed);
        assert_eq!(e.progress, 0.0);
    }

    // ── multi-visit completion tracking ───────────────────────────────────────

    const EP1: &str = "Anime S01E01";
    const EP2: &str = "Anime S01E02";
    const EP3: &str = "Anime S01E03";
    /// 90 % of the 3600 s fixture runtime.
    const DONE: i64 = 3240;

    fn playlist_mgr() -> PlayerManager {
        let mut mgr = make_mgr(dummy_data(EP1, 0));
        for t in [EP1, EP2, EP3] {
            mgr.register_playlist(t.into(), dummy_data(t, 0));
        }
        mgr
    }

    /// Feed a sequence of `(title, pos)` mpv polls through the tracker.
    fn simulate(mgr: &PlayerManager, polls: &[(&str, Option<i64>)]) {
        let mut tracker = VisitTracker::default();
        let cx = VisitContext {
            playlist: &mgr.playlist,
            stops: &mgr.playlist_stops,
            completed: &mgr.completed_episodes,
            durations: &mgr.playlist_durations,
        };
        for (title, pos) in polls {
            tracker.observe(title, *pos, &cx);
        }
    }

    fn entry<'a>(entries: &'a [SyncEntry<'a>], title: &str) -> SyncEntry<'a> {
        *entries
            .iter()
            .find(|e| e.data.media_title == title)
            .unwrap_or_else(|| panic!("no entry for {title}"))
    }

    /// 漏标: EP1 finished, moved on, came back to EP1 and quit near the start.
    /// EP1 must still be written back at its completed position and synced
    /// as watched (Trakt history / Bangumi), not scrobbled as in-progress.
    #[tokio::test]
    async fn revisited_completed_episode_stays_watched() {
        let mut mgr = playlist_mgr();
        simulate(
            &mgr,
            &[
                (EP1, Some(100)),
                (EP1, Some(DONE)),
                (EP2, None), // loading
                (EP2, Some(30)),
                (EP1, Some(0)),
                (EP1, Some(5)),
            ],
        );
        mgr.collect_stop_times().await;

        assert_eq!(mgr.stop_times.get(EP1), Some(&DONE));
        let entries = mgr.completed_entries();
        assert!(entry(&entries, EP1).completed, "EP1 must sync as watched");
        // EP2 was only sampled (30 s) and is not the opened episode.
        assert!(!mgr.stop_times.contains_key(EP2));
    }

    /// 错标: seeking past threshold and back to the start *before* leaving
    /// episode must not mark it watched.
    #[tokio::test]
    async fn seek_past_threshold_then_back_is_not_completed() {
        let mut mgr = playlist_mgr();
        simulate(
            &mgr,
            &[
                (EP2, Some(10)),
                (EP2, Some(DONE)),
                (EP2, Some(0)), // dragged back to 0 s
                (EP3, Some(20)),
            ],
        );
        mgr.collect_stop_times().await;

        assert!(
            mgr.completed_episodes.lock().unwrap().is_empty(),
            "EP2 was left at 0 s"
        );
        assert!(!mgr.stop_times.contains_key(EP2));
        assert!(mgr.completed_entries().iter().all(|e| !e.completed));
    }

    /// Seeking the opened episode back to 0 s must record 0 (reset), not the
    /// stale later position.
    #[tokio::test]
    async fn seek_to_zero_overwrites_stale_position() {
        let mut mgr = playlist_mgr();
        simulate(&mgr, &[(EP1, Some(DONE)), (EP1, Some(0))]);
        mgr.collect_stop_times().await;

        assert_eq!(mgr.stop_times.get(EP1), Some(&0));
        assert!(!entry(&mgr.completed_entries(), EP1).completed);
    }

    /// Episodes played straight through (auto-advance) are all synced.
    #[tokio::test]
    async fn continuous_playback_marks_each_finished_episode() {
        let mut mgr = playlist_mgr();
        simulate(
            &mgr,
            &[
                (EP1, Some(3590)),
                (EP2, Some(0)),
                (EP2, Some(3595)),
                (EP3, Some(100)),
            ],
        );
        mgr.collect_stop_times().await;

        let entries = mgr.completed_entries();
        assert!(entry(&entries, EP1).completed);
        assert!(entry(&entries, EP2).completed);
        assert!(!mgr.stop_times.contains_key(EP3));
    }

    /// The opened episode is matched by item id when its playlist title
    /// differs from the click-payload title (remote `.strm` versions), so its
    /// progress is not silently dropped.
    #[tokio::test]
    async fn primary_matched_by_item_id_when_title_differs() {
        let mut data = dummy_data("Show S01E54.strm", 0);
        data.item_id = "item-Show S01E54.mp4".into();
        let mut mgr = make_mgr(data);
        for t in ["Show S01E54.mp4", "Show S01E55.mp4"] {
            mgr.register_playlist(t.into(), dummy_data(t, 0));
        }
        simulate(&mgr, &[("Show S01E54.mp4", Some(1050))]);
        mgr.collect_stop_times().await;

        assert_eq!(mgr.stop_times.get("Show S01E54.mp4"), Some(&1050));
        assert_eq!(mgr.completed_entries().len(), 1);
    }

    #[test]
    fn effective_stop_prefers_latest_completed_visit() {
        let ep = dummy_data(EP1, 0);
        assert_eq!(effective_stop_sec(Some(&ep), 5, None, None), 5);
        assert_eq!(effective_stop_sec(Some(&ep), 5, Some(DONE), None), DONE);
        // Latest visit itself completed: keep the real position.
        assert_eq!(effective_stop_sec(Some(&ep), 3500, Some(DONE), None), 3500);
    }

    /// Without the old 20 s guard a stop close to the start is still kept.
    #[tokio::test]
    async fn short_session_progress_is_kept() {
        let mut mgr = playlist_mgr();
        mgr.data.start_sec = 500;
        simulate(&mgr, &[(EP1, Some(500)), (EP1, Some(505))]);
        mgr.collect_stop_times().await;
        assert_eq!(mgr.stop_times.get(EP1), Some(&505));
    }

    /// Exiting on a later episode saves its progress as active-at-exit.
    #[tokio::test]
    async fn exit_on_later_episode_saves_active_progress() {
        let mut mgr = playlist_mgr();
        *mgr.active_episode.lock().unwrap() = Some(EP2.into());
        {
            let mut stops = mgr.playlist_stops.lock().unwrap();
            stops.insert(EP1.into(), DONE);
            stops.insert(EP2.into(), 500); // 500s in EP2 (< 80%)
        }
        mgr.completed_episodes
            .lock()
            .unwrap()
            .insert(EP1.into(), DONE);
        mgr.collect_stop_times().await;

        assert_eq!(mgr.stop_times.get(EP1), Some(&DONE));
        assert_eq!(mgr.stop_times.get(EP2), Some(&500));
        let entries = mgr.completed_entries();
        assert!(entry(&entries, EP1).completed);
        assert!(!entry(&entries, EP2).completed);
    }

    #[tokio::test]
    async fn mpv_stop_sec_and_duration_captures_live_duration_before_disconnect()
     {
        let (client_io, server_io) = tokio::io::duplex(4096);
        let (r, w) = tokio::io::split(client_io);
        let client = MpvClient::from_halves(Box::new(r), Box::new(w), None);

        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let polls_srv = polls.clone();
        let dur_queries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dur_queries_srv = dur_queries.clone();

        let server = spawn_mock_mpv(server_io, move |cmd| {
            let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
            match prop {
                "time-pos" => {
                    let n = polls_srv.fetch_add(1, Ordering::Relaxed);
                    match n {
                        0 => Some(serde_json::json!(12.4)),
                        1 => Some(serde_json::json!(15.8)),
                        // Returning None stops the mock server and closes IPC.
                        _ => None,
                    }
                }
                "duration" => {
                    dur_queries_srv.fetch_add(1, Ordering::Relaxed);
                    Some(serde_json::json!(1420.5))
                }
                _ => Some(serde_json::Value::Null),
            }
        });

        let (stop, dur) = mpv_stop_sec_and_duration(&client).await;
        let _ = server.await;

        assert_eq!(stop, Some(15));
        assert_eq!(dur, Some(1420));
        // Duration is probed once and cached while live.
        assert_eq!(dur_queries.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn write_progress_reports_short_delta_exact_position()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let http = HttpClient::new()?;

        // Case 1: started from 0s and closed after 1s -> sends exact 1s Stopped
        // without leaving a dangling realtime session or sending a second Start.
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(serde_json::json!({
                "ItemId": "item-EP1",
                "PositionTicks": 10_000_000_i64,
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data.clone());
        mgr.realtime_started.store(true, Ordering::Release);
        if let Ok(mut state) = mgr.realtime_session.lock() {
            state.open_episode = Some(("EP1".into(), data));
        }
        mgr.stop_times.insert("EP1".into(), 1);
        mgr.write_progress(&http).await;

        // Case 2: resumed from 258s and closed at 266s (+8s) -> reports exact
        // 266s (default resume_rewind_sec = 0) and does not discard < 20s delta.
        let mock_server2 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock_server2)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(serde_json::json!({
                "ItemId": "item-EP1",
                "PositionTicks": 2_660_000_000_i64,
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server2)
            .await;

        let host2 = mock_server2.uri().trim_start_matches("http://").to_owned();
        let mut data2 = dummy_data("EP1", 258);
        data2.netloc = host2;

        let mut mgr2 = PlayerManager::new(PlayerHandle::Stub, data2.clone());
        mgr2.realtime_started.store(true, Ordering::Release);
        if let Ok(mut state) = mgr2.realtime_session.lock() {
            state.open_episode = Some(("EP1".into(), data2));
        }
        mgr2.stop_times.insert("EP1".into(), 266);
        mgr2.write_progress(&http).await;

        Ok(())
    }

    #[tokio::test]
    async fn write_progress_closes_open_realtime_session_when_stop_times_empty()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(serde_json::json!({
                "ItemId": "item-EP1",
                "PositionTicks": 0,
                "EventName": "stopped",
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;

        let mgr = PlayerManager::new(PlayerHandle::Stub, data.clone());
        mgr.realtime_started.store(true, Ordering::Release);
        if let Ok(mut state) = mgr.realtime_session.lock() {
            state.open_episode = Some(("EP1".into(), data));
        }

        let http = HttpClient::new()?;
        mgr.write_progress(&http).await;
        Ok(())
    }

    #[tokio::test]
    async fn write_progress_records_effective_stop_for_inflight_start_race()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(serde_json::json!({
                "ItemId": "item-EP1",
                "PositionTicks": 2_610_000_000_i64,
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;
        data.resume_rewind_sec = 5;

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data.clone());
        mgr.stop_times.insert("EP1".into(), 266);

        let http = HttpClient::new()?;
        mgr.write_progress(&http).await;

        let state = mgr
            .realtime_session
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        assert!(state.finalized);
        assert_eq!(
            state
                .written_positions
                .get(&(data.item_id.clone(), data.play_session_id.clone())),
            Some(&261)
        );
        Ok(())
    }

    #[test]
    fn progress_report_suppression_only_applies_to_emby_like_servers() {
        assert!(progress_report_suppressed(true, Server::Emby));
        assert!(progress_report_suppressed(true, Server::Jellyfin));
        assert!(!progress_report_suppressed(true, Server::Plex));
        assert!(!progress_report_suppressed(false, Server::Emby));
    }

    #[tokio::test]
    async fn write_progress_dpr_incomplete_reports_final_position_once()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Progress"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(serde_json::json!({
                "ItemId": "item-EP1",
                "PositionTicks": 1_800 * 10_000_000_i64,
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Users/user/PlayedItems/item-EP1"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data);
        mgr.disable_progress_report = true;
        mgr.stop_times.insert("EP1".into(), 1800);

        let http = HttpClient::new()?;
        mgr.write_progress(&http).await;
        Ok(())
    }

    #[tokio::test]
    async fn write_progress_dpr_completed_marks_played_without_heartbeat()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Progress"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Users/user/PlayedItems/item-EP1"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data);
        mgr.disable_progress_report = true;
        // 3500s / 3600s = 97% -> completed.
        mgr.stop_times.insert("EP1".into(), 3500);

        let http = HttpClient::new()?;
        mgr.write_progress(&http).await;
        Ok(())
    }

    #[tokio::test]
    async fn write_progress_dpr_leaves_plex_timeline_reporting_intact()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            // `HttpClient` percent-encodes ':' in request paths.
            .and(path("/%3A/timeline"))
            .and(query_param("ratingKey", "rk1"))
            .and(query_param("state", "stopped"))
            .and(query_param("time", "3500000"))
            .and(query_param("duration", "3600000"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.server = Server::Plex;
        data.netloc = host;
        data.rating_key = Some("rk1".into());
        data.client_id = Some("cid".into());

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data);
        mgr.disable_progress_report = true;
        // 3500s / 3600s = 97% -> completed; Plex must still receive timeline.
        mgr.stop_times.insert("EP1".into(), 3500);

        let http = HttpClient::new()?;
        mgr.write_progress(&http).await;
        Ok(())
    }

    #[tokio::test]
    async fn write_progress_strm_short_video_completed_not_skipped()
    -> Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Users/user/PlayedItems/item-EP1"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;
        data.total_sec = 86_400; // missing runtime sentinel

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data);
        // Short video: mpv probed total duration is 15s (< 20s)
        mgr.total_secs.insert("EP1".into(), 15);
        // Watched 15s (100% completed)
        mgr.stop_times.insert("EP1".into(), 15);

        let http = HttpClient::new()?;
        mgr.write_progress(&http).await;
        Ok(())
    }

    #[tokio::test]
    async fn write_progress_strm_completed_skips_playback_info() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        // Should NOT receive PlaybackInfo
        Mock::given(method("GET"))
            .and(path("/emby/Items/item-EP1/PlaybackInfo"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Users/user/PlayedItems/item-EP1"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;
        data.total_sec = 86_400; // missing runtime sentinel

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data);
        mgr.total_secs.insert("EP1".into(), 1000);
        // 950s out of 1000s (> 90%)
        mgr.stop_times.insert("EP1".into(), 950);

        let http = HttpClient::new().unwrap();
        mgr.write_progress(&http).await;
    }

    #[tokio::test]
    async fn write_progress_strm_incomplete_fetches_playback_info() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        // Should call PlaybackInfo once
        Mock::given(method("GET"))
            .and(path("/emby/Items/item-EP1/PlaybackInfo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "MediaSources": [{
                        "Id": "src1",
                        "RunTimeTicks": 1000 * 10_000_000i64
                    }]
                }),
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().trim_start_matches("http://").to_owned();
        let mut data = dummy_data("EP1", 0);
        data.netloc = host;
        data.total_sec = 86_400; // missing runtime sentinel

        let mut mgr = PlayerManager::new(PlayerHandle::Stub, data);
        mgr.total_secs.insert("EP1".into(), 1000);
        // 200s out of 1000s (20% < 90%)
        mgr.stop_times.insert("EP1".into(), 200);

        let http = HttpClient::new().unwrap();
        mgr.write_progress(&http).await;
    }

    #[test]
    fn find_current_mpv_index_matches_stream_or_resolved_redirect_url() {
        let entries = vec![
            serde_json::json!({
                "filename": "https://emby.example/ep1",
                "playing": false,
                "current": false,
            }),
            serde_json::json!({
                "filename": "https://cdn.example/stream?sign=abc",
                "playing": true,
                "current": true,
            }),
            serde_json::json!({
                "filename": "https://emby.example/ep3",
                "playing": false,
                "current": false,
            }),
        ];
        // Without the resolved redirect URL recorded, ep2 cannot be matched.
        assert_eq!(
            find_current_mpv_index(&entries, "https://emby.example/ep2", None),
            None
        );
        // Once the redirect URL from the previous episode is recorded, ep2 matches.
        assert_eq!(
            find_current_mpv_index(
                &entries,
                "https://emby.example/ep2",
                Some("https://cdn.example/stream?sign=abc"),
            ),
            Some(1)
        );
    }

    #[test]
    fn resolve_episode_key_matches_by_entry_title_and_filename() {
        let mut ep1 = dummy_data(EP1, 0);
        ep1.media_path = "https://emby.example/stream/1".into();
        ep1.stream_url = "https://emby.example/stream/1".into();
        let mut ep2 = dummy_data(EP2, 0);
        ep2.media_path = "https://emby.example/stream/2".into();
        ep2.stream_url = "https://emby.example/stream/2".into();
        ep2.redirect_url = Some("https://cdn.example/ep2.mkv".into());

        let mut playlist = HashMap::new();
        playlist.insert(EP1.to_owned(), ep1);
        playlist.insert(EP2.to_owned(), ep2);

        // Matches by `#EXTINF` entry title regardless of playlist position.
        let matched = resolve_episode_key(
            Some(EP2),
            None,
            Some(EP1),
            &playlist,
            None,
            None,
        );
        assert_eq!(matched.map(|(k, _)| k), Some(EP2.to_owned()));

        // Falls back to entry filename (stream_url / redirect_url) when entry
        // title is absent (e.g. loadfile append fallback).
        let by_redirect = resolve_episode_key(
            None,
            Some("https://cdn.example/ep2.mkv"),
            Some(EP1),
            &playlist,
            None,
            None,
        );
        assert_eq!(by_redirect.map(|(k, _)| k), Some(EP2.to_owned()));
    }

    #[test]
    fn resolve_episode_key_matches_shared_resolved_redirect_url() {
        let mut ep2 = dummy_data(EP2, 0);
        ep2.media_path = "https://emby.example/stream/2".into();
        ep2.stream_url = "https://emby.example/stream/2".into();
        ep2.redirect_url = None;

        let mut playlist = HashMap::new();
        playlist.insert(EP2.to_owned(), ep2);

        let mut resolved_urls = HashMap::new();
        resolved_urls.insert(
            "https://cdn.example/signed-ep2.mkv".to_owned(),
            EP2.to_owned(),
        );

        // When `redirect_next_ep_loop` replaces EP2 via `loadfile`, mpv has no
        // `playlist/{pos}/title`; `shared_resolved_urls` identifies EP2.
        let matched = resolve_episode_key(
            None,
            Some("https://cdn.example/signed-ep2.mkv"),
            None,
            &playlist,
            None,
            Some(&resolved_urls),
        );
        assert_eq!(matched.map(|(k, _)| k), Some(EP2.to_owned()));
    }

    #[test]
    fn resolve_episode_key_ignores_stale_media_title_for_external_entry() {
        let mut ep1 = dummy_data(EP1, 0);
        ep1.media_path = "https://emby.example/stream/1".into();
        let mut playlist = HashMap::new();
        playlist.insert(EP1.to_owned(), ep1.clone());

        // External video inserted into mpv's playlist (e.g. another anime):
        // even if global `force-media-title` is still stale as EP1, we must
        // NOT attribute it to EP1.
        let external_with_title = resolve_episode_key(
            Some("Other Anime S04E15"),
            Some("https://other.example/ep15.mkv"),
            Some(EP1),
            &playlist,
            Some(&ep1),
            None,
        );
        assert!(external_with_title.is_none());

        let external_filename_only = resolve_episode_key(
            None,
            Some("/videos/other_show.mkv"),
            Some(EP1),
            &playlist,
            Some(&ep1),
            None,
        );
        assert!(external_filename_only.is_none());
    }

    #[test]
    fn resolve_episode_key_falls_back_to_media_title_only_without_entry_info() {
        let ep1 = dummy_data(EP1, 0);
        let playlist = HashMap::new();

        // Single-file session where mpv has not exposed playlist entry props.
        let matched = resolve_episode_key(
            None,
            None,
            Some(EP1),
            &playlist,
            Some(&ep1),
            None,
        );
        assert_eq!(matched.map(|(k, _)| k), Some(EP1.to_owned()));
    }

    #[tokio::test]
    async fn leaving_episode_for_external_video_settles_completed_state() {
        let mut mgr = playlist_mgr();
        let mut tracker = VisitTracker::default();
        let cx = VisitContext {
            playlist: &mgr.playlist,
            stops: &mgr.playlist_stops,
            completed: &mgr.completed_episodes,
            durations: &mgr.playlist_durations,
        };
        // Watch EP1 past completion, switch to an external video, then return
        // to EP1 at 5 s and quit. EP1 must remain completed.
        tracker.observe(EP1, Some(DONE), &cx);
        tracker.leave_current(&cx);
        tracker.observe(EP1, Some(5), &cx);
        mgr.collect_stop_times().await;

        assert_eq!(mgr.stop_times.get(EP1), Some(&DONE));
        let entries = mgr.completed_entries();
        assert!(entry(&entries, EP1).completed);
    }

    // ── mock MpvClient loop integration tests ─────────────────────────────────

    /// Create a mock `MpvClient` backed by an in-memory duplex stream.
    fn make_mock_mpv_client() -> (MpvClient, tokio::io::DuplexStream) {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (r, w) = tokio::io::split(client_io);
        let client = MpvClient::from_halves(Box::new(r), Box::new(w), None);
        (client, server_io)
    }

    /// Drive a mock mpv IPC server until `handler` returns `None` (disconnect).
    fn spawn_mock_mpv(
        server: tokio::io::DuplexStream,
        mut handler: impl FnMut(&[serde_json::Value]) -> Option<serde_json::Value>
        + Send
        + 'static,
    ) -> tokio::task::JoinHandle<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(server);
            let mut reader = BufReader::new(r);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                let Ok(req) = serde_json::from_str::<serde_json::Value>(
                    line.trim_end_matches('\n'),
                ) else {
                    break;
                };
                let Some(id) = req.get("request_id").and_then(|v| v.as_u64())
                else {
                    break;
                };
                let cmd = req
                    .get("command")
                    .and_then(|v| v.as_array())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let Some(data) = handler(cmd) else {
                    break;
                };
                let resp = serde_json::json!({
                    "request_id": id,
                    "error": "success",
                    "data": data,
                });
                let Ok(mut bytes) = serde_json::to_vec(&resp) else {
                    break;
                };
                bytes.push(b'\n');
                if w.write_all(&bytes).await.is_err() {
                    break;
                }
            }
        })
    }

    /// End-to-end loop test through mock mpv IPC covering:
    /// 1. Reordered playlist (EP2 moved to index 0 where `ordered_playlist[0]`
    ///    is EP1) — must attribute progress to EP2, never EP1.
    /// 2. Switching to an external video while `media-title` is still stale as
    ///    EP2 and `time-pos` is 5 s (simulating the `0469c52` race window) —
    ///    must settle EP2 as completed without overwriting it with 5 s.
    /// 3. Switching to a `redirect_next_ep_loop`-replaced EP3 whose
    ///    `playlist/{pos}/title` is null — must match via shared `resolved_urls`.
    #[tokio::test]
    async fn completion_loop_tracks_reordered_external_and_resolved_entries() {
        use serde_json::json;

        let (client, server) = make_mock_mpv_client();
        let ep1 = dummy_data(EP1, 0);
        let ep2 = dummy_data(EP2, 0);
        let ep3 = dummy_data(EP3, 0);

        let mut playlist = HashMap::new();
        playlist.insert(EP1.to_owned(), ep1.clone());
        playlist.insert(EP2.to_owned(), ep2.clone());
        playlist.insert(EP3.to_owned(), ep3.clone());
        // Static initial order: [EP1, EP2, EP3] — intentionally mismatched
        // against the reordered mpv indices below.
        let ordered_playlist = vec![ep1, ep2, ep3];

        let stops = Arc::new(Mutex::new(HashMap::new()));
        let completed = Arc::new(Mutex::new(HashMap::new()));
        let active = Arc::new(Mutex::new(Some(EP1.to_owned())));
        let durations = Arc::new(Mutex::new(HashMap::new()));
        let resolved_urls = Arc::new(Mutex::new(HashMap::from([(
            "https://cdn.example/resolved-ep3.mkv".to_owned(),
            EP3.to_owned(),
        )])));

        let mut poll = 0usize;
        let server_task = spawn_mock_mpv(server, move |cmd| {
            let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
            if prop == "playlist-pos" {
                poll += 1;
                return match poll {
                    1 => Some(json!(0)),
                    2 => Some(json!(1)),
                    3 => Some(json!(2)),
                    _ => None, // disconnect after 3 polls
                };
            }
            match (poll, prop) {
                // Poll 1: EP2 reordered to index 0, watched past threshold.
                (1, "playlist/0/title") => Some(json!(EP2)),
                (1, "time-pos") => Some(json!(3300.0)),
                (1, "duration") => Some(json!(3600.0)),

                // Poll 2: External video at index 1 with stale `media-title`
                // still showing EP2 and `time-pos = 5`.
                (2, "playlist/1/title") => Some(json!("Other Anime S04E15")),
                (2, "playlist/1/filename") => {
                    Some(json!("https://other.example/ep15.mkv"))
                }
                (2, "media-title") => Some(json!(EP2)),
                (2, "time-pos") => Some(json!(5.0)),

                // Poll 3: Redirect-resolved EP3 at index 2 with null title.
                (3, "playlist/2/title") => Some(serde_json::Value::Null),
                (3, "playlist/2/filename") => {
                    Some(json!("https://cdn.example/resolved-ep3.mkv"))
                }
                (3, "time-pos") => Some(json!(3400.0)),
                (3, "duration") => Some(json!(3600.0)),

                _ => Some(serde_json::Value::Null),
            }
        });

        playlist_completion_loop(
            client,
            playlist,
            ordered_playlist,
            stops.clone(),
            completed.clone(),
            active.clone(),
            durations,
            resolved_urls,
        )
        .await;
        let _ = server_task.await;

        let stops_map = stops.lock().unwrap();
        let comp_map = completed.lock().unwrap();
        assert!(
            !stops_map.contains_key(EP1),
            "EP1 must not be polluted by reordered index 0"
        );
        assert_eq!(stops_map.get(EP2), Some(&3300));
        assert_eq!(comp_map.get(EP2), Some(&3300));
        assert_eq!(stops_map.get(EP3), Some(&3400));
        assert_eq!(comp_map.get(EP3), Some(&3400));
        assert_eq!(*active.lock().unwrap(), Some(EP3.to_owned()));
    }

    /// Exiting while playing an external video clears `active_episode` so
    /// `collect_stop_times` does not overwrite the previous episode's stop
    /// time with the external video's exit position.
    #[tokio::test]
    async fn completion_loop_clears_active_episode_on_external_video_exit() {
        use serde_json::json;

        let (client, server) = make_mock_mpv_client();
        let ep1 = dummy_data(EP1, 0);
        let ep2 = dummy_data(EP2, 0);
        let mut playlist = HashMap::new();
        playlist.insert(EP1.to_owned(), ep1.clone());
        playlist.insert(EP2.to_owned(), ep2.clone());

        let stops = Arc::new(Mutex::new(HashMap::new()));
        let completed = Arc::new(Mutex::new(HashMap::new()));
        let active = Arc::new(Mutex::new(Some(EP1.to_owned())));
        let durations = Arc::new(Mutex::new(HashMap::new()));
        let resolved_urls = Arc::new(Mutex::new(HashMap::new()));

        let mut poll = 0usize;
        let server_task = spawn_mock_mpv(server, move |cmd| {
            let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
            if prop == "playlist-pos" {
                poll += 1;
                return match poll {
                    1 | 2 => Some(json!(0)),
                    _ => None,
                };
            }
            match (poll, prop) {
                (1, "playlist/0/title") => Some(json!(EP1)),
                (1, "time-pos") => Some(json!(1000.0)),
                (1, "duration") => Some(json!(3600.0)),
                // Poll 2: EP1 deleted and replaced at index 0 by an external file.
                (2, "playlist/0/title") => Some(serde_json::Value::Null),
                (2, "playlist/0/filename") => {
                    Some(json!("/videos/external.mkv"))
                }
                _ => Some(serde_json::Value::Null),
            }
        });

        playlist_completion_loop(
            client,
            playlist,
            vec![ep1, ep2],
            stops.clone(),
            completed,
            active.clone(),
            durations,
            resolved_urls,
        )
        .await;
        let _ = server_task.await;

        assert_eq!(stops.lock().unwrap().get(EP1), Some(&1000));
        assert_eq!(*active.lock().unwrap(), None);
    }

    /// `force_playlist_title_loop` must update `force-media-title` when:
    /// - active entry is deleted and the next entry slides into the same index
    ///   (detected via `playlist/{pos}/id`),
    /// - switching to a `redirect_next_ep_loop` entry (resolved via shared map),
    /// - switching to an unknown external entry (clears stale override to "").
    #[tokio::test]
    async fn force_playlist_title_loop_handles_delete_resolved_and_external() {
        use serde_json::json;

        let (client, server) = make_mock_mpv_client();
        let resolved_urls = Arc::new(Mutex::new(HashMap::from([(
            "https://cdn.example/resolved-ep3.mkv".to_owned(),
            EP3.to_owned(),
        )])));
        let applied_titles: Arc<Mutex<Vec<String>>> =
            Arc::new(Mutex::new(Vec::new()));
        let recorded = applied_titles.clone();

        let mut poll = 0usize;
        let server_task = spawn_mock_mpv(server, move |cmd| {
            let op = cmd.first().and_then(|v| v.as_str()).unwrap_or("");
            let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
            if op == "set_property" && prop == "force-media-title" {
                if let Some(t) = cmd.get(2).and_then(|v| v.as_str())
                    && let Ok(mut list) = recorded.lock()
                {
                    list.push(t.to_owned());
                }
                return Some(serde_json::Value::Null);
            }
            if prop == "playlist-pos" {
                poll += 1;
                return match poll {
                    1 | 2 => Some(json!(0)),
                    3 => Some(json!(1)),
                    4 => Some(json!(2)),
                    _ => None,
                };
            }
            match (poll, prop) {
                // Poll 1: EP1 at pos 0, id 10
                (1, "playlist/0/id") => Some(json!(10)),
                (1, "playlist/0/title") => Some(json!(EP1)),
                // Poll 2: EP1 deleted; EP2 slides into pos 0 with new id 11
                (2, "playlist/0/id") => Some(json!(11)),
                (2, "playlist/0/title") => Some(json!(EP2)),
                // Poll 3: redirect-resolved EP3 at pos 1 with null title
                (3, "playlist/1/id") => Some(json!(12)),
                (3, "playlist/1/title") => Some(serde_json::Value::Null),
                (3, "playlist/1/filename") => {
                    Some(json!("https://cdn.example/resolved-ep3.mkv"))
                }
                // Poll 4: unknown external file at pos 2 with null title
                (4, "playlist/2/id") => Some(json!(13)),
                (4, "playlist/2/title") => Some(serde_json::Value::Null),
                (4, "playlist/2/filename") => {
                    Some(json!("/videos/external.mkv"))
                }
                _ => Some(serde_json::Value::Null),
            }
        });

        force_playlist_title_loop(client, resolved_urls).await;
        let _ = server_task.await;

        assert_eq!(
            *applied_titles.lock().unwrap(),
            vec![
                EP1.to_owned(),
                EP2.to_owned(),
                EP3.to_owned(),
                String::new(),
            ]
        );
    }

    #[test]
    fn decide_chapters_to_inject_respects_priority_modes() {
        let emby = vec![
            MediaChapter {
                title: "Opening".into(),
                time: 90.0,
            },
            MediaChapter {
                title: "Credits".into(),
                time: 1320.5,
            },
        ];

        // Off never injects.
        assert!(
            decide_chapters_to_inject(ChaptersPriority::Off, 0, &emby)
                .is_none()
        );
        assert!(
            decide_chapters_to_inject(ChaptersPriority::Off, 3, &emby)
                .is_none()
        );

        // Fallback injects only when embedded chapter count is 0.
        let injected =
            decide_chapters_to_inject(ChaptersPriority::Fallback, 0, &emby);
        assert_eq!(injected.as_ref().map(Vec::len), Some(2));
        assert!(
            decide_chapters_to_inject(ChaptersPriority::Fallback, 2, &emby)
                .is_none()
        );

        // Override injects regardless of embedded chapter count.
        let forced =
            decide_chapters_to_inject(ChaptersPriority::Override, 4, &emby);
        assert_eq!(forced.as_ref().map(Vec::len), Some(2));

        // Empty Emby chapters never inject in any mode.
        assert!(
            decide_chapters_to_inject(ChaptersPriority::Override, 0, &[])
                .is_none()
        );
        assert!(
            decide_chapters_to_inject(ChaptersPriority::Fallback, 0, &[])
                .is_none()
        );
    }

    #[tokio::test]
    async fn chapter_injection_loop_fallback_and_switch_on_file_loaded() {
        use serde_json::json;
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (client_io, server_io) = tokio::io::duplex(8192);
        let (cr, cw) = tokio::io::split(client_io);
        let client = MpvClient::from_halves(Box::new(cr), Box::new(cw), None);
        let events = client.subscribe_events();

        let mut ep1 = dummy_data("Show S1:E1", 0);
        ep1.chapters = vec![
            MediaChapter {
                title: "Opening".into(),
                time: 90.0,
            },
            MediaChapter {
                title: "Credits".into(),
                time: 1400.0,
            },
        ];
        let mut ep2 = dummy_data("Show S1:E2", 0);
        ep2.chapters = vec![MediaChapter {
            title: "Opening".into(),
            time: 60.0,
        }];

        let mut playlist = HashMap::new();
        playlist.insert(ep1.media_title.clone(), ep1.clone());
        playlist.insert(ep2.media_title.clone(), ep2.clone());
        let resolved_urls = Arc::new(Mutex::new(HashMap::new()));

        let written_chapters: Arc<Mutex<Vec<serde_json::Value>>> =
            Arc::new(Mutex::new(Vec::new()));
        let written_clone = Arc::clone(&written_chapters);
        let stage = Arc::new(AtomicUsize::new(0));
        let stage_clone = Arc::clone(&stage);

        let server_task = tokio::spawn(async move {
            let (sr, mut sw) = tokio::io::split(server_io);
            let mut reader = BufReader::new(sr);
            let mut line = String::new();
            let mut sent_ep2_event = false;

            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                line.clear();
                let id =
                    req.get("request_id").and_then(|v| v.as_u64()).unwrap_or(0);
                let cmd = req
                    .get("command")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let verb = cmd.first().and_then(|v| v.as_str()).unwrap_or("");
                let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
                let cur_stage = stage_clone.load(Ordering::Relaxed);

                let data = match (verb, prop, cur_stage) {
                    ("get_property", "playlist-pos", 0) => json!(0),
                    ("get_property", "playlist/0/title", 0) => {
                        json!("Show S1:E1")
                    }
                    // EP1 has no embedded chapters.
                    ("get_property", "chapter-list", 0) => json!([]),
                    ("set_property", "chapter-list", _) => {
                        if let Some(val) = cmd.get(2) {
                            written_clone.lock().unwrap().push(val.clone());
                        }
                        stage_clone.store(1, Ordering::Relaxed);
                        serde_json::Value::Null
                    }
                    ("get_property", "playlist-pos", 1) => json!(1),
                    ("get_property", "playlist/1/title", 1) => {
                        json!("Show S1:E2")
                    }
                    // EP2 already has an embedded chapter -> fallback keeps it.
                    ("get_property", "chapter-list", 1) => {
                        stage_clone.store(2, Ordering::Relaxed);
                        json!([{"title": "Native Ch1", "time": 0.0}])
                    }
                    _ => serde_json::Value::Null,
                };

                let resp = format!(
                    "{}\n",
                    json!({ "request_id": id, "error": "success", "data": data })
                );
                if sw.write_all(resp.as_bytes()).await.is_err() {
                    break;
                }

                if stage_clone.load(Ordering::Relaxed) == 1 && !sent_ep2_event {
                    sent_ep2_event = true;
                    let ev = "{\"event\":\"file-loaded\"}\n";
                    if sw.write_all(ev.as_bytes()).await.is_err() {
                        break;
                    }
                } else if stage_clone.load(Ordering::Relaxed) == 2 {
                    break;
                }
            }
        });

        chapter_injection_loop(
            client,
            events,
            ChaptersPriority::Fallback,
            playlist,
            ep1,
            resolved_urls,
        )
        .await;
        let _ = server_task.await;

        let writes = written_chapters.lock().unwrap();
        // Only EP1 should be written; EP2 had embedded chapters.
        assert_eq!(writes.len(), 1);
        assert_eq!(
            writes.first(),
            Some(&json!([
                {"title": "Opening", "time": 90.0},
                {"title": "Credits", "time": 1400.0},
            ]))
        );
    }

    #[tokio::test]
    async fn chapter_injection_loop_override_replaces_without_querying() {
        use serde_json::json;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (client_io, server_io) = tokio::io::duplex(8192);
        let (cr, cw) = tokio::io::split(client_io);
        let client = MpvClient::from_halves(Box::new(cr), Box::new(cw), None);
        let events = client.subscribe_events();

        let mut ep1 = dummy_data("Show S1:E1", 0);
        ep1.chapters = vec![MediaChapter {
            title: "Credits".into(),
            time: 2466.856,
        }];
        let mut playlist = HashMap::new();
        playlist.insert(ep1.media_title.clone(), ep1.clone());
        let resolved_urls = Arc::new(Mutex::new(HashMap::new()));

        let queried_chapter_list = Arc::new(AtomicBool::new(false));
        let queried_clone = Arc::clone(&queried_chapter_list);
        let written_chapters: Arc<Mutex<Vec<serde_json::Value>>> =
            Arc::new(Mutex::new(Vec::new()));
        let written_clone = Arc::clone(&written_chapters);

        let server_task = tokio::spawn(async move {
            let (sr, mut sw) = tokio::io::split(server_io);
            let mut reader = BufReader::new(sr);
            let mut line = String::new();

            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                line.clear();
                let id =
                    req.get("request_id").and_then(|v| v.as_u64()).unwrap_or(0);
                let cmd = req
                    .get("command")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let verb = cmd.first().and_then(|v| v.as_str()).unwrap_or("");
                let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");

                let mut done = false;
                let data = match (verb, prop) {
                    ("get_property", "playlist-pos") => json!(0),
                    ("get_property", "playlist/0/title") => json!("Show S1:E1"),
                    ("get_property", "chapter-list") => {
                        queried_clone.store(true, Ordering::Relaxed);
                        json!([{"title": "Embedded", "time": 0.0}])
                    }
                    ("set_property", "chapter-list") => {
                        if let Some(val) = cmd.get(2) {
                            written_clone.lock().unwrap().push(val.clone());
                        }
                        done = true;
                        serde_json::Value::Null
                    }
                    _ => serde_json::Value::Null,
                };

                let resp = format!(
                    "{}\n",
                    json!({ "request_id": id, "error": "success", "data": data })
                );
                if sw.write_all(resp.as_bytes()).await.is_err() || done {
                    break;
                }
            }
        });

        chapter_injection_loop(
            client,
            events,
            ChaptersPriority::Override,
            playlist,
            ep1,
            resolved_urls,
        )
        .await;
        let _ = server_task.await;

        assert!(!queried_chapter_list.load(Ordering::Relaxed));
        let writes = written_chapters.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert_eq!(
            writes.first(),
            Some(&json!([{"title": "Credits", "time": 2466.856}]))
        );
    }

    #[tokio::test]
    async fn subtitle_injection_loop_skips_loaded_ep1_adds_ep2_and_ignores_ep3()
    {
        use serde_json::json;
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (client_io, server_io) = tokio::io::duplex(8192);
        let (cr, cw) = tokio::io::split(client_io);
        let client = MpvClient::from_halves(Box::new(cr), Box::new(cw), None);
        let events = client.subscribe_events();

        let sub1 =
            "https://h/emby/videos/1/ms1/Subtitles/2/0/Stream.ass?api_key=K";
        let sub2 =
            "https://h/emby/videos/2/ms2/Subtitles/2/0/Stream.ass?api_key=K";

        let mut ep1 = dummy_data("Show S1:E1", 0);
        ep1.sub.external = Some(sub1.to_owned());
        let mut ep2 = dummy_data("Show S1:E2", 0);
        ep2.sub.external = Some(sub2.to_owned());
        let ep3 = dummy_data("Show S1:E3", 0);

        let mut playlist = HashMap::new();
        playlist.insert(ep1.media_title.clone(), ep1.clone());
        playlist.insert(ep2.media_title.clone(), ep2.clone());
        playlist.insert(ep3.media_title.clone(), ep3.clone());
        let resolved_urls = Arc::new(Mutex::new(HashMap::new()));

        let added_subs: Arc<Mutex<Vec<(String, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let added_clone = Arc::clone(&added_subs);
        let stage = Arc::new(AtomicUsize::new(0));
        let stage_clone = Arc::clone(&stage);

        let server_task = tokio::spawn(async move {
            let (sr, mut sw) = tokio::io::split(server_io);
            let mut reader = BufReader::new(sr);
            let mut line = String::new();
            let mut sent_ep2_event = false;
            let mut sent_ep3_event = false;

            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                line.clear();
                let id =
                    req.get("request_id").and_then(|v| v.as_u64()).unwrap_or(0);
                let cmd = req
                    .get("command")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let verb = cmd.first().and_then(|v| v.as_str()).unwrap_or("");
                let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
                let cur_stage = stage_clone.load(Ordering::Relaxed);

                let data = match (verb, prop, cur_stage) {
                    // Stage 0: EP1 already has sub1 loaded via CLI.
                    ("get_property", "playlist-pos", 0) => json!(0),
                    ("get_property", "playlist/0/title", 0) => {
                        json!("Show S1:E1")
                    }
                    ("get_property", "track-list", 0) => {
                        stage_clone.store(1, Ordering::Relaxed);
                        json!([{
                            "type": "sub",
                            "external": true,
                            "external-filename": sub1,
                        }])
                    }
                    // Stage 1: EP2 has no external sub loaded yet -> sub-add sub2.
                    ("get_property", "playlist-pos", 1) => json!(1),
                    ("get_property", "playlist/1/title", 1) => {
                        json!("Show S1:E2")
                    }
                    ("get_property", "track-list", 1) => json!([]),
                    ("sub-add", url, _) => {
                        let flag = cmd
                            .get(2)
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_owned();
                        if let Ok(mut guard) = added_clone.lock() {
                            guard.push((url.to_owned(), flag));
                        }
                        stage_clone.store(2, Ordering::Relaxed);
                        serde_json::Value::Null
                    }
                    // Stage 2: EP3 has no external subtitle -> no track-list or sub-add.
                    ("get_property", "playlist-pos", 2) => json!(2),
                    ("get_property", "playlist/2/title", 2) => {
                        stage_clone.store(3, Ordering::Relaxed);
                        json!("Show S1:E3")
                    }
                    _ => serde_json::Value::Null,
                };

                let resp = format!(
                    "{}\n",
                    json!({ "request_id": id, "error": "success", "data": data })
                );
                if sw.write_all(resp.as_bytes()).await.is_err() {
                    break;
                }

                let next_stage = stage_clone.load(Ordering::Relaxed);
                if next_stage == 1 && !sent_ep2_event {
                    sent_ep2_event = true;
                    if sw
                        .write_all(b"{\"event\":\"file-loaded\"}\n")
                        .await
                        .is_err()
                    {
                        break;
                    }
                } else if next_stage == 2 && !sent_ep3_event {
                    sent_ep3_event = true;
                    if sw
                        .write_all(b"{\"event\":\"file-loaded\"}\n")
                        .await
                        .is_err()
                    {
                        break;
                    }
                } else if next_stage == 3 {
                    break;
                }
            }
        });

        subtitle_injection_loop(client, events, playlist, ep1, resolved_urls)
            .await;
        let _ = server_task.await;

        let added = added_subs.lock().map(|g| g.clone()).unwrap_or_default();
        assert_eq!(added, vec![(sub2.to_owned(), "select".to_owned())]);
    }

    #[tokio::test]
    async fn subtitle_injection_loop_mounts_multiple_externals_ordered_and_deduped()
     {
        use serde_json::json;
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (client_io, server_io) = tokio::io::duplex(16384);
        let (cr, cw) = tokio::io::split(client_io);
        let client = MpvClient::from_halves(Box::new(cr), Box::new(cw), None);
        let events = client.subscribe_events();

        let ep1_primary_url =
            "https://h/emby/videos/1/ms1/Subtitles/2/0/Stream.ass?api_key=K";
        let ep1_backup_url =
            "https://h/emby/videos/1/ms1/Subtitles/3/0/Stream.ass?api_key=K";
        let ep2_loaded_url =
            "https://h/emby/videos/2/ms2/Subtitles/2/0/Stream.ass?api_key=K";
        let ep2_missing_url =
            "https://h/emby/videos/2/ms2/Subtitles/3/0/Stream.ass?api_key=K";

        // Intentionally put the `selected = false` track first to verify
        // `selected = true` is always sent first.
        let mut ep1 = dummy_data("Show S1:E1", 0);
        ep1.sub.externals = vec![
            ExternalSubtitle {
                url: ep1_backup_url.to_owned(),
                title: Some("[简日]bilibili手抄".to_owned()),
                language: Some("zh-CN".to_owned()),
                file_tag: Some("bili".to_owned()),
                selected: false,
            },
            ExternalSubtitle {
                url: ep1_primary_url.to_owned(),
                title: Some("[简日]喵萌奶茶屋".to_owned()),
                language: Some("zh-CN".to_owned()),
                file_tag: Some("nekomoe".to_owned()),
                selected: true,
            },
        ];

        // EP2 has one track already present in track-list and one missing
        // (title only, no language).
        let mut ep2 = dummy_data("Show S1:E2", 0);
        ep2.sub.externals = vec![
            ExternalSubtitle {
                url: ep2_loaded_url.to_owned(),
                title: Some("[简日]喵萌奶茶屋".to_owned()),
                language: Some("zh-CN".to_owned()),
                file_tag: None,
                selected: true,
            },
            ExternalSubtitle {
                url: ep2_missing_url.to_owned(),
                title: Some("Chinese (ASS)".to_owned()),
                language: None,
                file_tag: None,
                selected: false,
            },
        ];

        // EP3 has no external subtitles.
        let ep3 = dummy_data("Show S1:E3", 0);

        let mut playlist = HashMap::new();
        playlist.insert(ep1.media_title.clone(), ep1.clone());
        playlist.insert(ep2.media_title.clone(), ep2.clone());
        playlist.insert(ep3.media_title.clone(), ep3.clone());
        let resolved_urls = Arc::new(Mutex::new(HashMap::new()));

        let recorded_cmds: Arc<Mutex<Vec<Vec<serde_json::Value>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let recorded_clone = Arc::clone(&recorded_cmds);
        let stage = Arc::new(AtomicUsize::new(0));
        let stage_clone = Arc::clone(&stage);

        let server_task = tokio::spawn(async move {
            let (sr, mut sw) = tokio::io::split(server_io);
            let mut reader = BufReader::new(sr);
            let mut line = String::new();
            let mut ep1_added = 0usize;
            let mut sent_ep2_event = false;
            let mut sent_ep3_event = false;

            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                line.clear();
                let id =
                    req.get("request_id").and_then(|v| v.as_u64()).unwrap_or(0);
                let cmd = req
                    .get("command")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let verb = cmd.first().and_then(|v| v.as_str()).unwrap_or("");
                let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
                let cur_stage = stage_clone.load(Ordering::Relaxed);

                let data = match (verb, prop, cur_stage) {
                    // Stage 0: EP1 has empty track-list -> expect 2 sub-add calls.
                    ("get_property", "playlist-pos", 0) => json!(0),
                    ("get_property", "playlist/0/title", 0) => {
                        json!("Show S1:E1")
                    }
                    ("get_property", "track-list", 0) => json!([]),
                    ("sub-add", _, 0) => {
                        if let Ok(mut guard) = recorded_clone.lock() {
                            guard.push(cmd.clone());
                        }
                        ep1_added += 1;
                        if ep1_added == 2 {
                            stage_clone.store(1, Ordering::Relaxed);
                        }
                        serde_json::Value::Null
                    }
                    // Stage 1: EP2 already has ep2_loaded_url in track-list ->
                    // expect only ep2_missing_url to be added.
                    ("get_property", "playlist-pos", 1) => json!(1),
                    ("get_property", "playlist/1/title", 1) => {
                        json!("Show S1:E2")
                    }
                    ("get_property", "track-list", 1) => json!([{
                        "type": "sub",
                        "external": true,
                        "external-filename": ep2_loaded_url,
                    }]),
                    ("sub-add", _, 1) => {
                        if let Ok(mut guard) = recorded_clone.lock() {
                            guard.push(cmd.clone());
                        }
                        stage_clone.store(2, Ordering::Relaxed);
                        serde_json::Value::Null
                    }
                    // Stage 2: EP3 has no external subtitle -> no track-list or sub-add.
                    ("get_property", "playlist-pos", 2) => json!(2),
                    ("get_property", "playlist/2/title", 2) => {
                        stage_clone.store(3, Ordering::Relaxed);
                        json!("Show S1:E3")
                    }
                    _ => serde_json::Value::Null,
                };

                let resp = format!(
                    "{}\n",
                    json!({ "request_id": id, "error": "success", "data": data })
                );
                if sw.write_all(resp.as_bytes()).await.is_err() {
                    break;
                }

                let next_stage = stage_clone.load(Ordering::Relaxed);
                if next_stage == 1 && !sent_ep2_event {
                    sent_ep2_event = true;
                    if sw
                        .write_all(b"{\"event\":\"file-loaded\"}\n")
                        .await
                        .is_err()
                    {
                        break;
                    }
                } else if next_stage == 2 && !sent_ep3_event {
                    sent_ep3_event = true;
                    if sw
                        .write_all(b"{\"event\":\"file-loaded\"}\n")
                        .await
                        .is_err()
                    {
                        break;
                    }
                } else if next_stage == 3 {
                    break;
                }
            }
        });

        subtitle_injection_loop(client, events, playlist, ep1, resolved_urls)
            .await;
        let _ = server_task.await;

        let cmds = recorded_cmds.lock().map(|g| g.clone()).unwrap_or_default();
        assert_eq!(
            cmds,
            vec![
                vec![
                    json!("sub-add"),
                    json!(ep1_primary_url),
                    json!("select"),
                    json!("[简日]喵萌奶茶屋"),
                    json!("zh-CN"),
                ],
                vec![
                    json!("sub-add"),
                    json!(ep1_backup_url),
                    json!("auto"),
                    json!("[简日]bilibili手抄"),
                    json!("zh-CN"),
                ],
                vec![
                    json!("sub-add"),
                    json!(ep2_missing_url),
                    json!("auto"),
                    json!("Chinese (ASS)"),
                ],
            ]
        );
    }

    #[tokio::test]
    async fn subtitle_injection_loop_follows_live_mpv_sid_switch_across_episodes()
     {
        use etlp_core::ExternalSubtitle;
        use serde_json::json;
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (client_io, server_io) = tokio::io::duplex(8192);
        let (cr, cw) = tokio::io::split(client_io);
        let client = MpvClient::from_halves(Box::new(cr), Box::new(cw), None);
        let events = client.subscribe_events();

        let ep1_miao =
            "https://h/emby/videos/1/ms1/Subtitles/2/0/Stream.ass?api_key=K";
        let ep1_bili =
            "https://h/emby/videos/1/ms1/Subtitles/3/0/Stream.ass?api_key=K";
        let ep2_miao =
            "https://h/emby/videos/2/ms2/Subtitles/2/0/Stream.ass?api_key=K";
        let ep2_bili =
            "https://h/emby/videos/2/ms2/Subtitles/3/0/Stream.ass?api_key=K";
        let ep3_miao =
            "https://h/emby/videos/3/ms3/Subtitles/2/0/Stream.ass?api_key=K";

        let mut ep1 = dummy_data("Show S1:E1", 0);
        ep1.sub.external = Some(ep1_miao.to_owned());
        ep1.sub.externals = vec![
            ExternalSubtitle {
                url: ep1_miao.to_owned(),
                title: Some("[简日]喵萌奶茶屋".into()),
                language: Some("zh-CN".into()),
                file_tag: Some("[简日]喵萌奶茶屋.chs".into()),
                selected: true,
            },
            ExternalSubtitle {
                url: ep1_bili.to_owned(),
                title: Some("[简日]bilibili手抄".into()),
                language: Some("zh-CN".into()),
                file_tag: Some("[简日]bilibili手抄.chs".into()),
                selected: false,
            },
        ];

        let mut ep2 = dummy_data("Show S1:E2", 0);
        ep2.sub.external = Some(ep2_miao.to_owned());
        ep2.sub.externals = vec![
            ExternalSubtitle {
                url: ep2_miao.to_owned(),
                title: Some("[简日]喵萌奶茶屋".into()),
                language: Some("zh-CN".into()),
                file_tag: Some("[简日]喵萌奶茶屋.chs".into()),
                selected: true,
            },
            ExternalSubtitle {
                url: ep2_bili.to_owned(),
                title: Some("[简日]bilibili手抄".into()),
                language: Some("zh-CN".into()),
                file_tag: Some("[简日]bilibili手抄.chs".into()),
                selected: false,
            },
        ];

        let mut ep3 = dummy_data("Show S1:E3", 0);
        ep3.sub.external = Some(ep3_miao.to_owned());
        ep3.sub.externals = vec![ExternalSubtitle {
            url: ep3_miao.to_owned(),
            title: Some("[简日]喵萌奶茶屋".into()),
            language: Some("zh-CN".into()),
            file_tag: Some("[简日]喵萌奶茶屋.chs".into()),
            selected: true,
        }];

        let mut playlist = HashMap::new();
        playlist.insert(ep1.media_title.clone(), ep1.clone());
        playlist.insert(ep2.media_title.clone(), ep2.clone());
        playlist.insert(ep3.media_title.clone(), ep3.clone());
        let resolved_urls = Arc::new(Mutex::new(HashMap::new()));

        let recorded: Arc<Mutex<Vec<Vec<serde_json::Value>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let recorded_c = Arc::clone(&recorded);
        let stage = Arc::new(AtomicUsize::new(0));
        let stage_c = Arc::clone(&stage);

        let server_task = tokio::spawn(async move {
            let (sr, mut sw) = tokio::io::split(server_io);
            let mut reader = BufReader::new(sr);
            let mut line = String::new();
            let mut ep1_adds = 0usize;
            let mut ep2_adds = 0usize;
            let mut sent_user_switch = false;
            let mut sent_ep2_loaded = false;
            let mut sent_ep3_loaded = false;

            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: serde_json::Value =
                    serde_json::from_str(line.trim()).unwrap_or_default();
                line.clear();
                let id =
                    req.get("request_id").and_then(|v| v.as_u64()).unwrap_or(0);
                let cmd = req
                    .get("command")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let verb = cmd.first().and_then(|v| v.as_str()).unwrap_or("");
                let prop = cmd.get(1).and_then(|v| v.as_str()).unwrap_or("");
                let cur_stage = stage_c.load(Ordering::Relaxed);

                let data = match (verb, prop, cur_stage) {
                    ("observe_property", _, _) => serde_json::Value::Null,
                    // Stage 0: EP1 initial load (miao select, bili auto).
                    ("get_property", "playlist-pos", 0) => json!(0),
                    ("get_property", "playlist/0/title", 0) => {
                        json!("Show S1:E1")
                    }
                    ("get_property", "track-list", 0) => json!([]),
                    ("sub-add", _, 0) => {
                        if let Ok(mut g) = recorded_c.lock() {
                            g.push(cmd.clone());
                        }
                        ep1_adds += 1;
                        if ep1_adds == 2 {
                            stage_c.store(1, Ordering::Relaxed);
                        }
                        serde_json::Value::Null
                    }
                    // Stage 1: User switches to sid=2 (ep1_bili) inside mpv.
                    ("get_property", "track-list", 1) => json!([
                        {"type": "sub", "id": 1, "external": true, "external-filename": ep1_miao},
                        {"type": "sub", "id": 2, "external": true, "external-filename": ep1_bili},
                    ]),
                    ("get_property", "playlist-pos", 1) => json!(0),
                    ("get_property", "playlist/0/title", 1) => {
                        stage_c.store(2, Ordering::Relaxed);
                        json!("Show S1:E1")
                    }
                    // Stage 2: EP2 loads -> should select ep2_bili first!
                    ("get_property", "playlist-pos", 2) => json!(1),
                    ("get_property", "playlist/1/title", 2) => {
                        json!("Show S1:E2")
                    }
                    ("get_property", "track-list", 2) => json!([]),
                    ("sub-add", _, 2) => {
                        if let Ok(mut g) = recorded_c.lock() {
                            g.push(cmd.clone());
                        }
                        ep2_adds += 1;
                        if ep2_adds == 2 {
                            stage_c.store(3, Ordering::Relaxed);
                        }
                        serde_json::Value::Null
                    }
                    // Stage 3: User switches to embedded track (sid=1, external=false).
                    ("get_property", "track-list", 3) => {
                        stage_c.store(4, Ordering::Relaxed);
                        json!([
                            {"type": "sub", "id": 1, "external": false},
                        ])
                    }
                    // Stage 4: EP3 has embedded track -> external added as `auto`, not `select`.
                    ("get_property", "playlist-pos", 4) => json!(2),
                    ("get_property", "playlist/2/title", 4) => {
                        json!("Show S1:E3")
                    }
                    ("get_property", "track-list", 4) => json!([
                        {"type": "sub", "id": 1, "external": false},
                    ]),
                    ("sub-add", _, 4) => {
                        if let Ok(mut g) = recorded_c.lock() {
                            g.push(cmd.clone());
                        }
                        stage_c.store(5, Ordering::Relaxed);
                        serde_json::Value::Null
                    }
                    _ => serde_json::Value::Null,
                };

                let resp = format!(
                    "{}\n",
                    json!({ "request_id": id, "error": "success", "data": data })
                );
                if sw.write_all(resp.as_bytes()).await.is_err() {
                    break;
                }

                let next = stage_c.load(Ordering::Relaxed);
                if verb == "observe_property" && !sent_user_switch {
                    sent_user_switch = true;
                    // Real mpv pushes an initial `sid` snapshot immediately upon
                    // `observe_property` (must be ignored), followed here by the
                    // user's manual switch to sid=2 (bili).
                    let ev = concat!(
                        "{\"event\":\"property-change\",\"id\":701,\"name\":\"sid\",\"data\":false}\n",
                        "{\"event\":\"property-change\",\"id\":701,\"name\":\"sid\",\"data\":2}\n"
                    );
                    if sw.write_all(ev.as_bytes()).await.is_err() {
                        break;
                    }
                } else if next == 2 && !sent_ep2_loaded {
                    sent_ep2_loaded = true;
                    // Simulate playlist transition: end-file + transient sid=false (must be ignored!) + file-loaded.
                    let ev = concat!(
                        "{\"event\":\"end-file\"}\n",
                        "{\"event\":\"property-change\",\"id\":701,\"name\":\"sid\",\"data\":false}\n",
                        "{\"event\":\"file-loaded\"}\n"
                    );
                    if sw.write_all(ev.as_bytes()).await.is_err() {
                        break;
                    }
                } else if next == 3 && !sent_ep3_loaded {
                    // User switches to embedded track (sid=1) on EP2.
                    let ev = "{\"event\":\"property-change\",\"id\":701,\"name\":\"sid\",\"data\":1}\n";
                    if sw.write_all(ev.as_bytes()).await.is_err() {
                        break;
                    }
                } else if next == 4 && !sent_ep3_loaded {
                    sent_ep3_loaded = true;
                    let ev = "{\"event\":\"end-file\"}\n{\"event\":\"file-loaded\"}\n";
                    if sw.write_all(ev.as_bytes()).await.is_err() {
                        break;
                    }
                } else if next == 5 {
                    break;
                }
            }
        });

        subtitle_injection_loop(client, events, playlist, ep1, resolved_urls)
            .await;
        let _ = server_task.await;

        let cmds = recorded.lock().map(|g| g.clone()).unwrap_or_default();
        assert_eq!(cmds.len(), 5);
        // EP1: miao select, bili auto.
        assert_eq!(cmds.first().and_then(|c| c.get(1)), Some(&json!(ep1_miao)));
        assert_eq!(cmds.first().and_then(|c| c.get(2)), Some(&json!("select")));
        assert_eq!(cmds.get(1).and_then(|c| c.get(1)), Some(&json!(ep1_bili)));
        assert_eq!(cmds.get(1).and_then(|c| c.get(2)), Some(&json!("auto")));
        // EP2: followed user's live switch -> bili select, miao auto.
        assert_eq!(cmds.get(2).and_then(|c| c.get(1)), Some(&json!(ep2_bili)));
        assert_eq!(cmds.get(2).and_then(|c| c.get(2)), Some(&json!("select")));
        assert_eq!(cmds.get(3).and_then(|c| c.get(1)), Some(&json!(ep2_miao)));
        assert_eq!(cmds.get(3).and_then(|c| c.get(2)), Some(&json!("auto")));
        // EP3: followed user's live switch to embedded -> external mounted as auto.
        assert_eq!(cmds.get(4).and_then(|c| c.get(1)), Some(&json!(ep3_miao)));
        assert_eq!(cmds.get(4).and_then(|c| c.get(2)), Some(&json!("auto")));
    }
}
