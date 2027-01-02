//! Live timeline direct replay resolution pipeline for Emby and Jellyfin.
//!
//! Resolves fresh item metadata, per-user `UserData`, `POST PlaybackInfo`, and
//! (for series) season episodes on demand using persisted credentials from
//! [`crate::session_store::MediaSessionStore`], then hands off to the existing
//! local playback chain (`run_player_chain`).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;
use std::time::Duration;

use etlp_config::TimelineEpisodeTarget;
use etlp_core::{PlaybackData, Server};
use etlp_media_server::received::{
    ApiClient, ExtraData, PlaybackPayload, RequestData,
};
use etlp_media_server::{
    EmbyClient, EmbyParseConfig, Item, ListContext, MediaSource, ParseError,
    ReceivedData, UserData, assemble_episodes, assemble_episodes_alt,
    looks_like_legacy_shape, parse_received_data_emby,
    select_replay_initial_source,
};
use etlp_metrics::{PlayMetrics, Span};
use etlp_net::NetError;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::routes::play::{
    PendingPlaylist, SESSION_COUNTER, playback_launch_error, reload_config,
    run_player_chain,
};
use crate::session_store::{MediaSessionStore, StoredMediaSession};
use crate::state::SharedState;
use crate::sync_notify::PlaybackMeta;

/// Upper bound for the entire live resolution phase before handing off to the
/// player launch chain.
pub const DIRECT_REPLAY_TIMEOUT: Duration = Duration::from_secs(10);

/// Ticks per second in Emby / Jellyfin (100ns units).
const TICKS_PER_SEC: i64 = 10_000_000;

/// Why a direct replay fell back to opening `web_url` in the external browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectReplayFallbackReason {
    /// No unique stored session exists for this timeline entry (missing,
    /// fingerprint miss, or multi-account ambiguity on a legacy record).
    NoSession,
    /// Media server returned `401 Unauthorized` (session invalidated via
    /// Compare-And-Delete when token still matched).
    #[serde(rename = "auth_expired_401")]
    AuthExpired401,
    /// Media server returned `403 Forbidden` (session preserved).
    #[serde(rename = "forbidden_403")]
    Forbidden403,
}

/// Classified non-fallback error categories returned to the UI for in-app Toast
/// reporting (stored sessions are NEVER deleted on these errors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectReplayErrorCode {
    PlayerMissing,
    ServiceOffline,
    #[serde(rename = "not_found_404")]
    NotFound404,
    NoMediaSources,
    RedirectFailed,
    #[serde(rename = "rate_limited_429")]
    RateLimited429,
    #[serde(rename = "server_error_5xx")]
    ServerError5xx,
    Timeout,
    Network,
    Cancelled,
    Unsupported,
}

/// Result returned synchronously by [`trigger_timeline_direct_replay`] to the
/// GUI command / caller. Contains zero credentials or raw user IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DirectReplayOutcome {
    /// Resolution succeeded and local playback handoff was accepted.
    Accepted {
        title: String,
        episode_index: Option<i64>,
        season_number: Option<i64>,
        is_movie: bool,
    },
    /// Another direct replay resolution is currently in flight; overlapping
    /// trigger should be silently ignored.
    Busy,
    /// Degrade cleanly to external browser `web_url` (when available).
    FallbackOpenWeb {
        reason: DirectReplayFallbackReason,
        web_url: Option<String>,
        session_cleared: bool,
    },
    /// Hard error without opening browser and without deleting stored session.
    Failed {
        code: DirectReplayErrorCode,
        message: String,
    },
}

/// Compute the start second from media-server `UserData` using the unified
/// valid resume-point contract:
/// `Played == false && PlaybackPositionTicks > 0 && (RunTimeTicks <= 0 || PlaybackPositionTicks < RunTimeTicks)`.
#[must_use]
pub fn compute_resume_start_sec(
    user_data: Option<&UserData>,
    run_time_ticks: Option<i64>,
) -> i64 {
    let Some(ud) = user_data else {
        return 0;
    };
    if ud.played || ud.playback_position_ticks <= 0 {
        return 0;
    }
    if let Some(rt) = run_time_ticks
        && rt > 0
        && ud.playback_position_ticks >= rt
    {
        return 0;
    }
    ud.playback_position_ticks / TICKS_PER_SEC
}

/// Resolve and launch local playback directly from a timeline node's
/// [`PlaybackMeta`].
///
/// Guarantees:
/// - checks for a unique session first (returning `FallbackOpenWeb::NoSession`
///   without hitting the media server or failing preflight);
/// - enforces single-flight concurrency (`Busy` on overlap, RAII release on all
///   exit paths);
/// - runs player executable preflight on the blocking pool BEFORE any media
///   server HTTP request;
/// - enforces [`DIRECT_REPLAY_TIMEOUT`] (10s) and honors `cancel` immediately
///   so app exit never blocks or leaves orphan players;
/// - never writes back to `session_store` on reuse;
/// - only removes a session on `401` via Compare-And-Delete.
pub async fn trigger_timeline_direct_replay(
    state: SharedState,
    meta: PlaybackMeta,
    cancel: CancellationToken,
) -> DirectReplayOutcome {
    trigger_timeline_direct_replay_with_launcher(
        state,
        meta,
        cancel,
        DIRECT_REPLAY_TIMEOUT,
        spawn_default_player_chain,
    )
    .await
}

type SpawnLauncher =
    fn(SharedState, PlaybackData, PendingPlaylist, usize, PlayMetrics);

fn spawn_default_player_chain(
    state: SharedState,
    data: PlaybackData,
    pending_playlist: PendingPlaylist,
    session_id: usize,
    metrics: PlayMetrics,
) {
    tokio::spawn(async move {
        run_player_chain(state, data, pending_playlist, session_id, metrics)
            .await;
    });
}

async fn trigger_timeline_direct_replay_with_launcher(
    state: SharedState,
    meta: PlaybackMeta,
    cancel: CancellationToken,
    timeout: Duration,
    launcher: SpawnLauncher,
) -> DirectReplayOutcome {
    let is_emby_like = meta.server.eq_ignore_ascii_case("emby")
        || meta.server.eq_ignore_ascii_case("jellyfin");
    let recorded_item_id = meta
        .item_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (true, Some(recorded_item_id)) = (is_emby_like, recorded_item_id)
    else {
        return DirectReplayOutcome::Failed {
            code: DirectReplayErrorCode::Unsupported,
            message: "unsupported timeline record for direct replay".to_owned(),
        };
    };

    // 1. Unique session lookup (exact fingerprint or single-session legacy fallback).
    let Some(session) = state.session_store.resolve_unique_session(&meta)
    else {
        return DirectReplayOutcome::FallbackOpenWeb {
            reason: DirectReplayFallbackReason::NoSession,
            web_url: meta.web_url,
            session_cleared: false,
        };
    };

    // 2. Single-flight guard (RAII Drop releases on every return/cancel).
    let Some(_guard) = state.try_acquire_direct_replay_guard() else {
        return DirectReplayOutcome::Busy;
    };

    // 3. Player executable preflight BEFORE hitting the media server.
    let preflight_state = state.clone();
    let preflight_err = tokio::task::spawn_blocking(move || {
        reload_config(&preflight_state);
        playback_launch_error(&preflight_state)
    })
    .await
    .unwrap_or(None);
    if preflight_err.is_some() {
        return DirectReplayOutcome::Failed {
            code: DirectReplayErrorCode::PlayerMissing,
            message:
                "player executable not found; check player path in settings"
                    .to_owned(),
        };
    }

    // 4. Bounded 10-second live resolution with immediate shutdown cancellation.
    let resolved = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            return DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::Cancelled,
                message: "direct replay cancelled".to_owned(),
            };
        }
        () = tokio::time::sleep(timeout) => {
            return DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::Timeout,
                message: "direct replay resolution timed out".to_owned(),
            };
        }
        res = resolve_live_replay(&state, &meta, &session, recorded_item_id) => res,
    };

    // Guard against cancellation racing right as resolution completed.
    if cancel.is_cancelled() {
        return DirectReplayOutcome::Failed {
            code: DirectReplayErrorCode::Cancelled,
            message: "direct replay cancelled".to_owned(),
        };
    }

    let prepared = match resolved {
        Ok(p) => p,
        Err(outcome) => return outcome,
    };

    // 5. Hand off to existing player launch chain (never writes back to session_store).
    let session_id = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let metrics = PlayMetrics::new(session_id);
    let accepted = DirectReplayOutcome::Accepted {
        title: prepared.display_title,
        episode_index: prepared.data.index,
        season_number: prepared.data.season_number,
        is_movie: prepared.is_movie,
    };

    state.active_players.fetch_add(1, Ordering::AcqRel);
    info!(
        session_id,
        server = %prepared.data.server.as_str(),
        item_id = %prepared.data.item_id,
        start_sec = prepared.data.start_sec,
        playlist_len = prepared.playlist.len(),
        "timeline direct replay accepted"
    );

    launcher(
        state,
        prepared.data,
        PendingPlaylist::Ready(prepared.playlist),
        session_id,
        metrics,
    );

    accepted
}

struct PreparedReplay {
    data: PlaybackData,
    playlist: Vec<PlaybackData>,
    display_title: String,
    is_movie: bool,
}

struct AbortOnDrop<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    fn take(&mut self) -> Option<tokio::task::JoinHandle<T>> {
        self.0.take()
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

const PUBLIC_VERSION_PROBE_TIMEOUT: Duration = Duration::from_millis(800);
const PUBLIC_VERSION_JOIN_GRACE: Duration = Duration::from_millis(150);

async fn resolve_live_replay(
    state: &SharedState,
    meta: &PlaybackMeta,
    session: &StoredMediaSession,
    recorded_item_id: &str,
) -> Result<PreparedReplay, DirectReplayOutcome> {
    let (parse_cfg, episode_target, redirect_cache) =
        {
            let cfg = state.config.read().map_err(|_| {
                DirectReplayOutcome::Failed {
                    code: DirectReplayErrorCode::Network,
                    message: "config read lock poisoned".to_owned(),
                }
            })?;
            (
                EmbyParseConfig::from_config(&cfg),
                cfg.gui.timeline_episode_target,
                state.redirect_cache.clone(),
            )
        };

    let effective_device_id = if session.device_id.is_empty() {
        state.device_id.clone()
    } else {
        session.device_id.clone()
    };

    let http = state.http_client();
    let emby = EmbyClient::for_server(
        http.clone(),
        session.server,
        &session.origin,
        &session.api_key,
        &session.user_id,
    )
    .with_device_id(&effective_device_id)
    .with_client_identity(
        session.client_name.clone(),
        session.device_name.clone(),
        session.client_version.clone(),
    )
    .with_auth_header(session.auth_header.clone());

    // Best-effort live server version probe for Emby so static stream naming
    // (`original.<ext>` vs `stream.<ext>` across 4.8.0.40) survives server
    // upgrades. Spawned early alongside `item_full`/`PlaybackInfo` and strictly
    // bounded so a blackholed `/System/Info/Public` endpoint can never consume
    // the 10s replay budget or stall launch.
    let mut version_probe = AbortOnDrop(if session.server == Server::Emby {
        let probe_client = EmbyClient::for_server(
            http.clone(),
            session.server,
            &session.origin,
            &session.api_key,
            &session.user_id,
        );
        Some(tokio::spawn(async move {
            tokio::time::timeout(
                PUBLIC_VERSION_PROBE_TIMEOUT,
                probe_client.public_server_version(),
            )
            .await
            .ok()
            .and_then(|res| res.ok().flatten())
        }))
    } else {
        None
    });

    // 1. Live full item metadata for the recorded timeline node.
    let recorded_item =
        emby.item_full(recorded_item_id).await.map_err(|e| {
            classify_net_error(
                &state.session_store,
                session,
                &e,
                meta.web_url.as_deref(),
            )
        })?;

    let is_movie = recorded_item
        .item_type
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case("movie"))
        || recorded_item
            .series_id
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty);

    // 2. For series episodes, fetch the live season episodes with UserData.
    let season_fetch = if is_movie {
        None
    } else if let Some(series_id) = recorded_item
        .series_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let season_id = recorded_item
            .season_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let fetched = fetch_season_episodes_for_replay(
            state,
            &emby,
            &session.origin,
            series_id,
            season_id,
        )
        .await
        .map_err(|e| {
            classify_net_error(
                &state.session_store,
                session,
                &e,
                meta.web_url.as_deref(),
            )
        })?;
        Some(fetched)
    } else {
        None
    };

    // 3. Decide target episode item & start_sec strictly from live UserData.
    let recorded_anchor_source = find_recorded_anchor_source(
        &recorded_item,
        meta.media_source_id.as_deref(),
    );

    let (mut target_item, _initial_start_sec, force_restart_zero) = if is_movie
    {
        let start = compute_resume_start_sec(
            recorded_item.user_data.as_ref(),
            recorded_item.run_time_ticks,
        );
        (recorded_item.clone(), start, false)
    } else {
        let fetched_items = season_fetch
            .as_ref()
            .map(|(items, _)| items.as_slice())
            .unwrap_or(&[]);
        choose_series_target(
            &recorded_item,
            recorded_anchor_source.as_ref(),
            fetched_items,
            episode_target,
            &parse_cfg,
        )
    };

    // Preserve series-level metadata for post-playback sync if `/Episodes`
    // omits genres or series_name on an advanced episode.
    if target_item.id != recorded_item.id {
        if target_item.genres.is_empty() && !recorded_item.genres.is_empty() {
            target_item.genres = recorded_item.genres.clone();
        }
        if target_item.series_name.is_none() {
            target_item.series_name = recorded_item.series_name.clone();
        }
    }

    let same_as_recorded = target_item.id == recorded_item.id
        || (target_item.parent_index_number
            == recorded_item.parent_index_number
            && target_item.index_number.is_some()
            && target_item.index_number == recorded_item.index_number);

    // 4. Live POST /Items/{target_id}/PlaybackInfo with valid JSON body.
    let playback_info = emby
        .post_playback_info(&target_item.id)
        .await
        .map_err(|e| {
            classify_net_error(
                &state.session_store,
                session,
                &e,
                meta.web_url.as_deref(),
            )
        })?;
    let live_server_version = if let Some(mut handle) = version_probe.take() {
        match tokio::time::timeout(PUBLIC_VERSION_JOIN_GRACE, &mut handle).await
        {
            Ok(Ok(ver)) => ver,
            _ => {
                handle.abort();
                None
            }
        }
    } else {
        None
    };
    let effective_server_version = live_server_version
        .as_deref()
        .unwrap_or(session.server_version.as_str());

    if playback_info.media_sources.is_empty() {
        return Err(DirectReplayOutcome::Failed {
            code: DirectReplayErrorCode::NoMediaSources,
            message: "media server returned empty MediaSources".to_owned(),
        });
    }

    // 5. Select initial version aligned with playlist-version-selection.
    let target_with_sources = Item {
        media_sources: playback_info.media_sources.clone(),
        ..target_item.clone()
    };
    let anchor_pair = recorded_anchor_source
        .as_ref()
        .map(|src| (&recorded_item, src));
    let chosen_source = select_replay_initial_source(
        &target_with_sources,
        same_as_recorded,
        meta.media_source_id.as_deref(),
        anchor_pair,
        &parse_cfg.version_filter,
        &parse_cfg.version_prefer,
        parse_cfg.playlist_version_selection,
    )
    .or_else(|| playback_info.media_sources.first());
    let chosen_source_id = chosen_source.map(|s| s.id.as_str()).unwrap_or("");

    // Re-evaluate start_sec with the chosen source's runtime so upper-bound
    // validation (`PlaybackPositionTicks < RunTimeTicks`) always runs when the
    // item DTO omitted `RunTimeTicks`.
    let effective_start_sec = if force_restart_zero {
        0
    } else {
        let rt = target_item
            .run_time_ticks
            .filter(|&r| r > 0)
            .or_else(|| chosen_source.and_then(|s| s.run_time_ticks));
        compute_resume_start_sec(target_item.user_data.as_ref(), rt)
    };

    // 6. Synthesize `ReceivedData` and run existing `parse_received_data_emby`
    //    (handles stream URL, mount_disk_mode, 302 redirect, subtitles, chapters).
    let received = build_synthetic_received_data(
        session,
        effective_server_version,
        &effective_device_id,
        &target_item,
        &playback_info,
        chosen_source_id,
        effective_start_sec,
        season_fetch
            .as_ref()
            .map(|(items, _)| items.as_slice())
            .unwrap_or(&[]),
    );

    let parse_span = Span::new("direct_replay_parse");
    let mut data = match parse_received_data_emby(
        &received,
        &parse_cfg,
        &http,
        &redirect_cache,
    )
    .await
    {
        Ok(d) => d,
        Err(ParseError::Net(net_err)) => {
            let _ = parse_span.finish();
            warn!("direct_replay: redirect/http error during parse: {net_err}");
            return Err(DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::RedirectFailed,
                message: format!(
                    "failed to resolve stream redirect: {net_err}"
                ),
            });
        }
        Err(ParseError::NoMediaSource) => {
            let _ = parse_span.finish();
            return Err(DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::NoMediaSources,
                message: "no playable media source found".to_owned(),
            });
        }
        Err(e) => {
            let _ = parse_span.finish();
            return Err(DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::Network,
                message: format!("parse playback data failed: {e}"),
            });
        }
    };
    let _ = parse_span.finish();

    if data.device_id.is_empty() {
        data.device_id = effective_device_id;
    }
    if data.client_name.is_none() {
        data.client_name = session.client_name.clone();
    }
    if data.device_name.is_none() {
        data.device_name = session.device_name.clone();
    }
    if data.client_version.is_none() {
        data.client_version = session.client_version.clone();
    }

    // 7. Assemble full season playlist (reusing already-fetched season items!).
    let playlist = if let Some((ref items, is_alt)) = season_fetch {
        let season_id = target_item
            .season_id
            .as_deref()
            .or(recorded_item.season_id.as_deref())
            .unwrap_or("");
        let ctx = ListContext {
            base: &data,
            episodes_info: items,
            season_id,
            playlist: false,
            config: &parse_cfg,
        };
        let assembled = if is_alt {
            assemble_episodes_alt(&ctx, items)
        } else {
            assemble_episodes(&ctx, items)
        };
        if assembled.is_empty() {
            vec![data.clone()]
        } else {
            assembled
        }
    } else {
        vec![data.clone()]
    };

    let display_title = if is_movie {
        target_item
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&data.media_title)
            .to_owned()
    } else {
        target_item
            .series_name
            .as_deref()
            .or(recorded_item.series_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                target_item
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(&data.media_title)
            .to_owned()
    };

    Ok(PreparedReplay {
        data,
        playlist,
        display_title,
        is_movie,
    })
}

fn find_recorded_anchor_source(
    recorded_item: &Item,
    media_source_id: Option<&str>,
) -> Option<MediaSource> {
    if let Some(id) = media_source_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(found) =
            recorded_item.media_sources.iter().find(|s| s.id == id)
    {
        return Some(found.clone());
    }
    recorded_item.media_sources.first().cloned().or_else(|| {
        recorded_item.path.as_deref().map(|p| MediaSource {
            id: media_source_id.unwrap_or("").to_owned(),
            item_id: Some(recorded_item.id.clone()),
            name: String::new(),
            path: p.to_owned(),
            run_time_ticks: recorded_item.run_time_ticks,
            ..MediaSource::default()
        })
    })
}

async fn fetch_season_episodes_for_replay(
    state: &SharedState,
    emby: &EmbyClient,
    origin: &str,
    series_id: &str,
    season_id: Option<&str>,
) -> Result<(Vec<Item>, bool), NetError> {
    let netloc_key = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    let cached_alt = state.alt_media_sources_supported(netloc_key);
    if cached_alt == Some(false) {
        let list = emby
            .episodes_for_replay(series_id, season_id, false)
            .await?;
        return Ok((list.items, false));
    }

    match emby.episodes_for_replay(series_id, season_id, true).await {
        Ok(list)
            if !list.items.is_empty()
                && !looks_like_legacy_shape(&list.items) =>
        {
            state.set_alt_media_sources_supported(netloc_key, true);
            Ok((list.items, true))
        }
        Ok(list) if looks_like_legacy_shape(&list.items) => {
            state.set_alt_media_sources_supported(netloc_key, false);
            debug!(
                netloc = %netloc_key,
                "direct_replay: AlternateMediaSources returned legacy shape; using plain"
            );
            let plain = emby
                .episodes_for_replay(series_id, season_id, false)
                .await?;
            Ok((plain.items, false))
        }
        Ok(list) => Ok((list.items, true)),
        Err(NetError::Status { status, url })
            if matches!(status, 401 | 403 | 404 | 429) =>
        {
            // Do not mask auth/policy/missing/rate-limit errors with a second probe.
            Err(NetError::Status { status, url })
        }
        Err(_) => {
            let plain = emby
                .episodes_for_replay(series_id, season_id, false)
                .await?;
            Ok((plain.items, false))
        }
    }
}

/// Choose the target episode item, start second, and whether to force start=0
/// (e.g. season-end replay fallback) for a series timeline node.
///
/// Aggregates watched state by `(parent_index_number, index_number)` so legacy
/// multi-version servers (multiple items per episode) never misclassify another
/// version of the recorded episode as the "next unwatched" episode.
fn choose_series_target(
    recorded_item: &Item,
    recorded_anchor_source: Option<&MediaSource>,
    season_items: &[Item],
    target_mode: TimelineEpisodeTarget,
    parse_cfg: &EmbyParseConfig,
) -> (Item, i64, bool) {
    if target_mode == TimelineEpisodeTarget::ExactRecorded {
        let start = compute_resume_start_sec(
            recorded_item.user_data.as_ref(),
            recorded_item.run_time_ticks,
        );
        return (recorded_item.clone(), start, false);
    }

    // Group same-season items by `(parent_index_number, index_number)`.
    let rec_season = recorded_item.parent_index_number;
    let Some(rec_index) = recorded_item.index_number else {
        let start = compute_resume_start_sec(
            recorded_item.user_data.as_ref(),
            recorded_item.run_time_ticks,
        );
        return (recorded_item.clone(), start, false);
    };

    let mut groups: HashMap<(Option<i64>, i64), Vec<&Item>> = HashMap::new();
    for item in season_items {
        let Some(idx) = item.index_number else {
            continue;
        };
        // Never cross seasons.
        if rec_season.is_some()
            && item.parent_index_number.is_some()
            && item.parent_index_number != rec_season
        {
            continue;
        }
        groups
            .entry((item.parent_index_number, idx))
            .or_default()
            .push(item);
    }

    // Episode is watched if the recorded item itself OR ANY version in its
    // `(season, index)` group has `UserData.Played == true`.
    let rec_group_played =
        groups.get(&(rec_season, rec_index)).is_some_and(|items| {
            items
                .iter()
                .any(|i| i.user_data.as_ref().is_some_and(|u| u.played))
        });
    let recorded_played =
        recorded_item.user_data.as_ref().is_some_and(|u| u.played)
            || rec_group_played;

    if !recorded_played {
        // Recorded episode itself is still unwatched -> stay on recorded episode.
        let start = compute_resume_start_sec(
            recorded_item.user_data.as_ref(),
            recorded_item.run_time_ticks,
        );
        return (recorded_item.clone(), start, false);
    }

    // Collect distinct episodes in the same season strictly after `rec_index`,
    // sorted by episode index.
    let mut later_keys: Vec<(Option<i64>, i64)> = groups
        .keys()
        .copied()
        .filter(|(_, idx)| *idx > rec_index)
        .collect();
    later_keys.sort_by_key(|(_, idx)| *idx);

    for key in later_keys {
        let Some(candidates) = groups.get(&key) else {
            continue;
        };
        let ep_played = candidates
            .iter()
            .any(|i| i.user_data.as_ref().is_some_and(|u| u.played));
        if ep_played {
            continue;
        }
        let chosen = pick_target_item_from_candidates(
            candidates,
            recorded_item,
            recorded_anchor_source,
            parse_cfg,
        );
        let start = compute_resume_start_sec(
            chosen.user_data.as_ref(),
            chosen.run_time_ticks,
        );
        return (chosen, start, false);
    }

    // All remaining episodes in this season are watched (or recorded is last):
    // replay recorded episode from 0 with the full season playlist.
    (recorded_item.clone(), 0, true)
}

fn pick_target_item_from_candidates(
    candidates: &[&Item],
    recorded_item: &Item,
    recorded_anchor_source: Option<&MediaSource>,
    parse_cfg: &EmbyParseConfig,
) -> Item {
    if candidates.len() <= 1 {
        return candidates
            .first()
            .map(|i| (*i).clone())
            .unwrap_or_else(|| recorded_item.clone());
    }
    // Project each legacy item into a synthetic MediaSource so we reuse the
    // exact `select_replay_initial_source` policy (PreferOnly / FollowWithPrefer / FollowOnly).
    let synthetic_sources: Vec<MediaSource> = candidates
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let first_ms = item.media_sources.first();
            MediaSource {
                id: format!("__cand_{idx}"),
                item_id: Some(item.id.clone()),
                name: first_ms.map(|s| s.name.clone()).unwrap_or_default(),
                path: item
                    .path
                    .clone()
                    .filter(|p| !p.is_empty())
                    .or_else(|| first_ms.map(|s| s.path.clone()))
                    .unwrap_or_default(),
                run_time_ticks: item.run_time_ticks,
                ..MediaSource::default()
            }
        })
        .collect();
    let sample = candidates.first().copied().unwrap_or(recorded_item);
    let synthetic_item = Item {
        media_sources: synthetic_sources,
        ..sample.clone()
    };
    let anchor_pair = recorded_anchor_source.map(|src| (recorded_item, src));
    let picked = select_replay_initial_source(
        &synthetic_item,
        false,
        None,
        anchor_pair,
        &parse_cfg.version_filter,
        &parse_cfg.version_prefer,
        parse_cfg.playlist_version_selection,
    );
    if let Some(src) = picked
        && let Some(idx_str) = src.id.strip_prefix("__cand_")
        && let Ok(idx) = idx_str.parse::<usize>()
        && let Some(found) = candidates.get(idx)
    {
        return (*found).clone();
    }
    candidates
        .first()
        .map(|i| (*i).clone())
        .unwrap_or_else(|| recorded_item.clone())
}

#[allow(clippy::too_many_arguments)]
fn build_synthetic_received_data(
    session: &StoredMediaSession,
    server_version: &str,
    device_id: &str,
    target_item: &Item,
    playback_info: &etlp_media_server::PlaybackInfo,
    chosen_source_id: &str,
    start_sec: i64,
    episodes_info: &[Item],
) -> ReceivedData {
    let is_emby = session.server != Server::Jellyfin;
    let prefix = if is_emby { "/emby" } else { "" };

    let mut qp: Vec<(String, String)> = Vec::new();
    if is_emby {
        qp.push(("X-Emby-Token".to_owned(), session.api_key.clone()));
        if !device_id.is_empty() {
            qp.push(("X-Emby-Device-Id".to_owned(), device_id.to_owned()));
        }
        if let Some(c) = &session.client_name {
            qp.push(("X-Emby-Client".to_owned(), c.clone()));
        }
        if let Some(d) = &session.device_name {
            qp.push(("X-Emby-Device-Name".to_owned(), d.clone()));
        }
        if let Some(v) = &session.client_version {
            qp.push(("X-Emby-Client-Version".to_owned(), v.clone()));
        }
    }
    if !session.user_id.is_empty() {
        qp.push(("UserId".to_owned(), session.user_id.clone()));
    }
    if !chosen_source_id.is_empty() {
        qp.push(("MediaSourceId".to_owned(), chosen_source_id.to_owned()));
    }
    if start_sec > 0 {
        qp.push((
            "StartTimeTicks".to_owned(),
            (start_sec.saturating_mul(TICKS_PER_SEC)).to_string(),
        ));
    }

    let base_url = format!(
        "{}{prefix}/Items/{}/PlaybackInfo",
        session.origin, target_item.id
    );
    let playback_url = match url::Url::parse_with_params(&base_url, &qp) {
        Ok(u) => u.to_string(),
        Err(_) => base_url,
    };

    let mut headers = BTreeMap::new();
    if !is_emby {
        let auth = session.auth_header.clone().unwrap_or_else(|| {
            etlp_media_server::build_jellyfin_auth_header(
                session.client_name.as_deref(),
                session.device_name.as_deref(),
                device_id,
                session.client_version.as_deref(),
                &session.api_key,
            )
        });
        headers.insert("X-Emby-Authorization".to_owned(), auth);
    }

    let mut main_ep_info = target_item.clone();
    if main_ep_info.media_sources.is_empty() {
        main_ep_info.media_sources = playback_info.media_sources.clone();
    }

    ReceivedData {
        extra_data: ExtraData {
            main_ep_info,
            episodes_info: episodes_info.to_vec(),
            playlist_info: Vec::new(),
            user_agent: None,
        },
        api_client: ApiClient {
            server_address: session.origin.clone(),
            server_version: server_version.to_owned(),
        },
        request: RequestData { headers },
        playback_url,
        playback_data: PlaybackPayload {
            media_sources: playback_info.media_sources.clone(),
            play_session_id: playback_info
                .play_session_id
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string()),
        },
        mount_disk_enable: if session.mount_disk_mode {
            "true".to_owned()
        } else {
            "false".to_owned()
        },
        show_task_manager: false,
    }
}

fn classify_net_error(
    store: &MediaSessionStore,
    session: &StoredMediaSession,
    err: &NetError,
    web_url: Option<&str>,
) -> DirectReplayOutcome {
    match err {
        NetError::Status { status: 401, .. } => {
            let cleared = store
                .invalidate_if_token_matches(
                    &session.fingerprint,
                    &session.api_key,
                )
                .unwrap_or(false);
            DirectReplayOutcome::FallbackOpenWeb {
                reason: DirectReplayFallbackReason::AuthExpired401,
                web_url: web_url.map(ToOwned::to_owned),
                session_cleared: cleared,
            }
        }
        NetError::Status { status: 403, .. } => {
            // Preserve session on 403 policy/concurrency denials!
            DirectReplayOutcome::FallbackOpenWeb {
                reason: DirectReplayFallbackReason::Forbidden403,
                web_url: web_url.map(ToOwned::to_owned),
                session_cleared: false,
            }
        }
        NetError::Status { status: 404, .. } => DirectReplayOutcome::Failed {
            code: DirectReplayErrorCode::NotFound404,
            message: "item not found on media server (404)".to_owned(),
        },
        NetError::Status { status: 429, .. } => DirectReplayOutcome::Failed {
            code: DirectReplayErrorCode::RateLimited429,
            message: "media server rate limited request (429)".to_owned(),
        },
        NetError::Status { status, .. } if *status >= 500 => {
            DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::ServerError5xx,
                message: format!("media server error ({status})"),
            }
        }
        other => DirectReplayOutcome::Failed {
            code: DirectReplayErrorCode::Network,
            message: format!("media server request failed: {other}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use etlp_config::{Config, PlaylistVersionSelection};
    use etlp_download::DownloadManager;
    use etlp_net::HttpClient;
    use wiremock::matchers::{
        body_partial_json, header_exists, method, path, query_param,
    };
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::session_store::{canonicalize_origin, session_fingerprint};

    static CAPTURED_LAUNCHES: std::sync::LazyLock<
        Mutex<Vec<(PlaybackData, usize)>>,
    > = std::sync::LazyLock::new(|| Mutex::new(Vec::new()));

    fn fake_launcher(
        state: SharedState,
        data: PlaybackData,
        pending: PendingPlaylist,
        _session_id: usize,
        _metrics: PlayMetrics,
    ) {
        let len = match pending {
            PendingPlaylist::Ready(list) => list.len(),
            PendingPlaylist::InFlight(_) => 0,
        };
        if let Ok(mut g) = CAPTURED_LAUNCHES.lock() {
            g.push((data, len));
        }
        state.active_players.fetch_sub(1, Ordering::Release);
    }

    fn make_state(
        dir: &std::path::Path,
        customize: impl FnOnce(&mut Config),
    ) -> SharedState {
        let cfg_path = dir.join("config.toml");
        let mut cfg = Config::with_defaults(cfg_path.clone());
        // Use dandanplay so preflight never fails on CI/machines without mpv.
        cfg.emby.player = "dandanplay".to_owned();
        cfg.gui.timeline_node_action =
            etlp_config::TimelineNodeAction::DirectPlay;
        customize(&mut cfg);
        // Write minimal config so `reload_config` keeps our test settings.
        let toml = format!(
            "[emby]\nplayer = {:?}\n[dev]\nplayer_path = {:?}\nversion_prefer = {:?}\nredirect_check_host = {:?}\n\
             [playlist]\nversion_selection = {:?}\n\
             [gui]\ntimeline_node_action = {:?}\ntimeline_episode_target = {:?}\n",
            cfg.emby.player,
            cfg.dev.player_path.as_deref().unwrap_or(""),
            cfg.dev.version_prefer,
            cfg.dev.redirect_check_host,
            cfg.playlist.version_selection.as_str(),
            cfg.gui.timeline_node_action.as_str(),
            cfg.gui.timeline_episode_target.as_str(),
        );
        let _ = std::fs::write(&cfg_path, toml);
        let loaded = Config::load_file(&cfg_path).expect("load test config");
        let http = HttpClient::new().expect("http");
        let dl = DownloadManager::new(
            dir.to_path_buf(),
            0,
            2,
            2,
            reqwest::Client::new(),
        );
        Arc::new(crate::state::AppState::new(
            loaded,
            dl,
            http,
            dir.to_path_buf(),
        ))
    }

    fn seed_session(
        state: &SharedState,
        server: Server,
        origin: &str,
        user_id: &str,
        token: &str,
    ) -> StoredMediaSession {
        let canonical = canonicalize_origin(origin).expect("origin");
        let fp = session_fingerprint(server, &canonical, user_id).expect("fp");
        let auth_header = if server == Server::Jellyfin {
            Some(etlp_media_server::build_jellyfin_auth_header(
                Some("Jellyfin Web"),
                Some("Chrome"),
                "dev-jf",
                Some("10.9"),
                token,
            ))
        } else {
            None
        };
        let sess = StoredMediaSession {
            fingerprint: fp,
            server,
            origin: canonical,
            api_key: token.to_owned(),
            user_id: user_id.to_owned(),
            device_id: "dev-1".to_owned(),
            client_name: Some("Emby Web".to_owned()),
            device_name: Some("Chrome".to_owned()),
            client_version: Some("4.9.1".to_owned()),
            auth_header,
            server_version: "4.9.5.0".to_owned(),
            mount_disk_mode: false,
            captured_at_ms: 1000,
        };
        state.session_store.upsert(sess.clone()).expect("upsert");
        sess
    }

    #[test]
    fn resume_start_sec_enforces_unified_contract() {
        let ud = |played, ticks| UserData {
            played,
            playback_position_ticks: ticks,
        };
        assert_eq!(
            compute_resume_start_sec(
                Some(&ud(false, 120 * TICKS_PER_SEC)),
                Some(1000 * TICKS_PER_SEC)
            ),
            120
        );
        // Played == true always restarts from 0 even with leftover ticks.
        assert_eq!(
            compute_resume_start_sec(
                Some(&ud(true, 120 * TICKS_PER_SEC)),
                Some(1000 * TICKS_PER_SEC)
            ),
            0
        );
        // Position >= runtime restarts from 0.
        assert_eq!(
            compute_resume_start_sec(
                Some(&ud(false, 1000 * TICKS_PER_SEC)),
                Some(1000 * TICKS_PER_SEC)
            ),
            0
        );
        // Unknown / <= 0 runtime trusts positive ticks when Played == false.
        assert_eq!(
            compute_resume_start_sec(
                Some(&ud(false, 45 * TICKS_PER_SEC)),
                Some(0)
            ),
            45
        );
        assert_eq!(
            compute_resume_start_sec(
                Some(&ud(false, 45 * TICKS_PER_SEC)),
                None
            ),
            45
        );
    }

    #[tokio::test]
    async fn emby_companion_token_next_unwatched_aggregates_legacy_multi_version()
     {
        let dir = tempfile::tempdir().expect("dir");
        let server = MockServer::start().await;
        let state = make_state(dir.path(), |cfg| {
            cfg.gui.timeline_episode_target =
                TimelineEpisodeTarget::NextUnwatched;
            cfg.playlist.version_selection =
                PlaylistVersionSelection::PreferOnly;
            cfg.dev.version_prefer = vec!["[LoliHouse]".to_owned()];
        });
        let sess = seed_session(
            &state,
            Server::Emby,
            &server.uri(),
            "U1",
            "bridge:etlp:tok1",
        );

        // Recorded ep1 is watched.
        Mock::given(method("GET"))
            .and(path("/emby/Users/U1/Items/ep1_baha"))
            .and(query_param("X-Emby-Token", "bridge:etlp:tok1"))
            .and(query_param("X-Emby-Client", "Emby Web"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "ep1_baha",
                    "Name": "Episode 1",
                    "Type": "Episode",
                    "SeriesId": "series1",
                    "SeriesName": "Frieren",
                    "SeasonId": "season1",
                    "ParentIndexNumber": 1,
                    "IndexNumber": 1,
                    "Path": "/media/Frieren - S01E01 [Baha].mkv",
                    "RunTimeTicks": 14_400_000_000_i64,
                    "UserData": { "Played": true, "PlaybackPositionTicks": 0 },
                    "MediaSources": [{
                        "Id": "ms_1_baha",
                        "Name": "Baha",
                        "Path": "/media/Frieren - S01E01 [Baha].mkv",
                        "RunTimeTicks": 14_400_000_000_i64
                    }]
                }),
            ))
            .mount(&server)
            .await;

        // Legacy multi-version season list:
        // Ep1 has TWO versions (baha=played, loli=unplayed!) -> MUST aggregate as watched!
        // Ep2 has TWO versions (baha=unplayed, loli=unplayed with 60s resume) -> PreferOnly picks loli!
        let legacy_items = serde_json::json!({
            "Items": [
                {
                    "Id": "ep1_baha", "Name": "Ep1", "Type": "Episode",
                    "SeriesId": "series1", "SeriesName": "Frieren", "SeasonId": "season1",
                    "ParentIndexNumber": 1, "IndexNumber": 1,
                    "Path": "/media/Frieren - S01E01 [Baha].mkv",
                    "RunTimeTicks": 14_400_000_000_i64,
                    "UserData": { "Played": true, "PlaybackPositionTicks": 0 },
                    "MediaSources": [{ "Id": "ms_1_baha", "Name": "Baha", "Path": "/media/Frieren - S01E01 [Baha].mkv", "RunTimeTicks": 14_400_000_000_i64 }]
                },
                {
                    "Id": "ep1_loli", "Name": "Ep1", "Type": "Episode",
                    "SeriesId": "series1", "SeriesName": "Frieren", "SeasonId": "season1",
                    "ParentIndexNumber": 1, "IndexNumber": 1,
                    "Path": "/media/[LoliHouse] Frieren - S01E01.mkv",
                    "RunTimeTicks": 14_400_000_000_i64,
                    "UserData": { "Played": false, "PlaybackPositionTicks": 0 },
                    "MediaSources": [{ "Id": "ms_1_loli", "Name": "1080p", "Path": "/media/[LoliHouse] Frieren - S01E01.mkv", "RunTimeTicks": 14_400_000_000_i64 }]
                },
                {
                    "Id": "ep2_baha", "Name": "Ep2", "Type": "Episode",
                    "SeriesId": "series1", "SeriesName": "Frieren", "SeasonId": "season1",
                    "ParentIndexNumber": 1, "IndexNumber": 2,
                    "Path": "/media/Frieren - S01E02 [Baha].mkv",
                    "RunTimeTicks": 14_400_000_000_i64,
                    "UserData": { "Played": false, "PlaybackPositionTicks": 0 },
                    "MediaSources": [{ "Id": "ms_2_baha", "Name": "Baha", "Path": "/media/Frieren - S01E02 [Baha].mkv", "RunTimeTicks": 14_400_000_000_i64 }]
                },
                {
                    "Id": "ep2_loli", "Name": "Ep2", "Type": "Episode",
                    "SeriesId": "series1", "SeriesName": "Frieren", "SeasonId": "season1",
                    "ParentIndexNumber": 1, "IndexNumber": 2,
                    "Path": "/media/[LoliHouse] Frieren - S01E02.mkv",
                    "RunTimeTicks": 14_400_000_000_i64,
                    "UserData": { "Played": false, "PlaybackPositionTicks": 600_000_000_i64 },
                    "MediaSources": [{ "Id": "ms_2_loli", "Name": "1080p", "Path": "/media/[LoliHouse] Frieren - S01E02.mkv", "RunTimeTicks": 14_400_000_000_i64 }]
                }
            ]
        });
        Mock::given(method("GET"))
            .and(path("/emby/Shows/series1/Episodes"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(legacy_items),
            )
            .mount(&server)
            .await;

        // Expect POST PlaybackInfo on ep2_loli (NOT ep1_loli!).
        Mock::given(method("POST"))
            .and(path("/emby/Items/ep2_loli/PlaybackInfo"))
            .and(query_param("UserId", "U1"))
            .and(body_partial_json(serde_json::json!({ "UserId": "U1" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps-ep2",
                    "MediaSources": [{
                        "Id": "ms_2_loli",
                        "Name": "1080p",
                        "Path": "/media/[LoliHouse] Frieren - S01E02.mkv",
                        "RunTimeTicks": 14_400_000_000_i64
                    }]
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let meta = PlaybackMeta {
            server: "emby".to_owned(),
            item_id: Some("ep1_baha".to_owned()),
            series_id: Some("series1".to_owned()),
            season_number: Some(1),
            index: Some(1),
            item_type: Some("Episode".to_owned()),
            host_label: Some("127.0.0.1".to_owned()),
            web_url: Some(format!(
                "{}/web/index.html#!/item?id=ep1_baha",
                server.uri()
            )),
            media_source_id: Some("ms_1_baha".to_owned()),
            session_fingerprint: Some(sess.fingerprint.clone()),
        };

        let outcome = trigger_timeline_direct_replay_with_launcher(
            state.clone(),
            meta,
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;

        assert_eq!(
            outcome,
            DirectReplayOutcome::Accepted {
                title: "Frieren".to_owned(),
                episode_index: Some(2),
                season_number: Some(1),
                is_movie: false,
            }
        );
        // Reuse must NOT rewrite captured_at_ms on disk.
        let reloaded = state
            .session_store
            .snapshot()
            .get(&sess.fingerprint)
            .cloned()
            .expect("session retained");
        assert_eq!(reloaded.captured_at_ms, 1000);
    }

    #[tokio::test]
    async fn jellyfin_movie_direct_replay_and_error_classification_and_preflight()
     {
        let dir = tempfile::tempdir().expect("dir");
        let server = MockServer::start().await;
        let state = make_state(dir.path(), |_| {});
        let sess = seed_session(
            &state,
            Server::Jellyfin,
            &server.uri(),
            "U_JF",
            "JF_TOK",
        );

        // Jellyfin movie: no /emby prefix, sends X-Emby-Authorization, skips episodes endpoint.
        Mock::given(method("GET"))
            .and(path("/Users/U_JF/Items/mov1"))
            .and(header_exists("x-emby-authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "mov1",
                    "Name": "Your Name",
                    "Type": "Movie",
                    "Path": "/movies/your_name.mkv",
                    "RunTimeTicks": 60_000_000_000_i64,
                    "UserData": { "Played": false, "PlaybackPositionTicks": 300_000_000_i64 }
                }),
            ))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/Items/mov1/PlaybackInfo"))
            .and(header_exists("x-emby-authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps-mov",
                    "MediaSources": [{
                        "Id": "ms_mov",
                        "Name": "1080p",
                        "Path": "/movies/your_name.mkv",
                        "RunTimeTicks": 60_000_000_000_i64
                    }]
                }),
            ))
            .mount(&server)
            .await;

        let mk_meta = |id: &str| PlaybackMeta {
            server: "jellyfin".to_owned(),
            item_id: Some(id.to_owned()),
            series_id: None,
            season_number: None,
            index: None,
            item_type: Some("Movie".to_owned()),
            host_label: Some("127.0.0.1".to_owned()),
            web_url: Some(format!(
                "{}/web/index.html#!/details?id={id}",
                server.uri()
            )),
            media_source_id: None,
            session_fingerprint: Some(sess.fingerprint.clone()),
        };

        let ok = trigger_timeline_direct_replay_with_launcher(
            state.clone(),
            mk_meta("mov1"),
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;
        assert_eq!(
            ok,
            DirectReplayOutcome::Accepted {
                title: "Your Name".to_owned(),
                episode_index: None,
                season_number: None,
                is_movie: true,
            }
        );

        // 200 with empty MediaSources -> NoMediaSources, session preserved.
        Mock::given(method("GET"))
            .and(path("/Users/U_JF/Items/empty_src"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "Id": "empty_src", "Name": "Empty", "Type": "Movie" }),
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/Items/empty_src/PlaybackInfo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "PlaySessionId": "ps-e", "MediaSources": [] }),
            ))
            .mount(&server)
            .await;
        let empty_res = trigger_timeline_direct_replay_with_launcher(
            state.clone(),
            mk_meta("empty_src"),
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;
        assert!(matches!(
            empty_res,
            DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::NoMediaSources,
                ..
            }
        ));
        assert_eq!(state.session_store.count(), 1);

        // 403 -> FallbackOpenWeb::Forbidden403, session PRESERVED!
        Mock::given(method("GET"))
            .and(path("/Users/U_JF/Items/denied"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let res_403 = trigger_timeline_direct_replay_with_launcher(
            state.clone(),
            mk_meta("denied"),
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;
        assert!(matches!(
            res_403,
            DirectReplayOutcome::FallbackOpenWeb {
                reason: DirectReplayFallbackReason::Forbidden403,
                session_cleared: false,
                ..
            }
        ));
        assert_eq!(state.session_store.count(), 1);

        // 401 -> FallbackOpenWeb::AuthExpired401 + Compare-And-Delete removes session!
        Mock::given(method("GET"))
            .and(path("/Users/U_JF/Items/unauth"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let res_401 = trigger_timeline_direct_replay_with_launcher(
            state.clone(),
            mk_meta("unauth"),
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;
        assert!(matches!(
            res_401,
            DirectReplayOutcome::FallbackOpenWeb {
                reason: DirectReplayFallbackReason::AuthExpired401,
                session_cleared: true,
                ..
            }
        ));
        assert_eq!(state.session_store.count(), 0);
    }

    #[tokio::test]
    async fn player_preflight_rejects_invalid_path_before_hitting_media_server()
    {
        let dir = tempfile::tempdir().expect("dir");
        let server = MockServer::start().await;
        let state = make_state(dir.path(), |cfg| {
            cfg.emby.player = "mpv".to_owned();
            cfg.dev.player_path = Some(
                dir.path()
                    .join("definitely_missing_mpv.exe")
                    .to_string_lossy()
                    .into_owned(),
            );
        });
        let sess =
            seed_session(&state, Server::Emby, &server.uri(), "U1", "K1");

        let meta = PlaybackMeta {
            server: "emby".to_owned(),
            item_id: Some("1".to_owned()),
            series_id: None,
            season_number: None,
            index: None,
            item_type: Some("Movie".to_owned()),
            host_label: Some("127.0.0.1".to_owned()),
            web_url: None,
            media_source_id: None,
            session_fingerprint: Some(sess.fingerprint),
        };
        let res = trigger_timeline_direct_replay_with_launcher(
            state,
            meta,
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;
        assert!(matches!(
            res,
            DirectReplayOutcome::Failed {
                code: DirectReplayErrorCode::PlayerMissing,
                ..
            }
        ));
        // Zero requests hit the media server!
        assert_eq!(server.received_requests().await.expect("reqs").len(), 0);
    }

    #[tokio::test]
    async fn next_unwatched_preserves_sync_metadata_and_validates_source_runtime_upper_bound()
     {
        let dir = tempfile::tempdir().expect("dir");
        let server = MockServer::start().await;
        let state = make_state(dir.path(), |cfg| {
            cfg.gui.timeline_episode_target =
                TimelineEpisodeTarget::NextUnwatched;
        });
        let sess =
            seed_session(&state, Server::Emby, &server.uri(), "U_META", "K_M");

        // Recorded ep 5 is played, carries series Genres.
        Mock::given(method("GET"))
            .and(path("/emby/Users/U_META/Items/ep5"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "ep5",
                    "Name": "Episode 5",
                    "Type": "Episode",
                    "SeriesId": "ser_m",
                    "SeasonId": "sea_m",
                    "SeriesName": "Anime Meta",
                    "ParentIndexNumber": 1,
                    "IndexNumber": 5,
                    "Genres": ["Animation", "Anime"],
                    "UserData": { "Played": true, "PlaybackPositionTicks": 0 },
                    "MediaSources": [{ "Id": "ms5", "Name": "1080p", "Path": "/m/e5.mkv" }]
                }),
            ))
            .mount(&server)
            .await;

        // Next unwatched ep 6: omits Item.RunTimeTicks, has PlaybackPositionTicks >= MediaSource.RunTimeTicks
        // (must reset effective_start_sec to 0!), and returns OriginalTitle & PremiereDate while omitting Genres.
        Mock::given(method("GET"))
            .and(path("/emby/Shows/ser_m/Episodes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Items": [
                        {
                            "Id": "ep5",
                            "Name": "Episode 5",
                            "Type": "Episode",
                            "SeriesId": "ser_m",
                            "SeasonId": "sea_m",
                            "SeriesName": "Anime Meta",
                            "ParentIndexNumber": 1,
                            "IndexNumber": 5,
                            "UserData": { "Played": true, "PlaybackPositionTicks": 0 },
                            "MediaSources": [{ "Id": "ms5", "Name": "1080p", "Path": "/m/e5.mkv" }]
                        },
                        {
                            "Id": "ep6",
                            "Name": "Episode 6",
                            "OriginalTitle": "第6話 原題",
                            "PremiereDate": "2024-02-09T00:00:00.0000000Z",
                            "Type": "Episode",
                            "SeriesId": "ser_m",
                            "SeasonId": "sea_m",
                            "SeriesName": "Anime Meta",
                            "ParentIndexNumber": 1,
                            "IndexNumber": 6,
                            "UserData": {
                                "Played": false,
                                "PlaybackPositionTicks": 15_000_000_000_i64
                            },
                            "MediaSources": [{ "Id": "ms6", "Name": "1080p", "Path": "/m/e6.mkv" }]
                        }
                    ]
                }),
            ))
            .mount(&server)
            .await;

        // PlaybackInfo for ep6 supplies RunTimeTicks = 14_400_000_000 (1440s < 1500s).
        Mock::given(method("POST"))
            .and(path("/emby/Items/ep6/PlaybackInfo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps_meta",
                    "MediaSources": [{
                        "Id": "ms6",
                        "Name": "1080p",
                        "Path": "/m/e6.mkv",
                        "Container": "mkv",
                        "RunTimeTicks": 14_400_000_000_i64,
                        "DirectStreamUrl": "/emby/Videos/ep6/stream.mkv?Static=true&MediaSourceId=ms6"
                    }]
                }),
            ))
            .mount(&server)
            .await;

        let meta = PlaybackMeta {
            server: "emby".to_owned(),
            item_id: Some("ep5".to_owned()),
            series_id: Some("ser_m".to_owned()),
            season_number: Some(1),
            index: Some(5),
            item_type: Some("Episode".to_owned()),
            host_label: Some("127.0.0.1".to_owned()),
            web_url: Some(format!(
                "{}/web/index.html#!/item?id=ep5",
                server.uri()
            )),
            media_source_id: Some("ms5".to_owned()),
            session_fingerprint: Some(sess.fingerprint),
        };

        let outcome = trigger_timeline_direct_replay_with_launcher(
            state,
            meta,
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;
        assert!(matches!(
            outcome,
            DirectReplayOutcome::Accepted {
                episode_index: Some(6),
                ..
            }
        ));

        // Verify /Shows/ser_m/Episodes requested OriginalTitle,Genres,PremiereDate.
        let reqs = server.received_requests().await.expect("reqs");
        let ep_req = reqs
            .iter()
            .find(|r| r.url.path() == "/emby/Shows/ser_m/Episodes")
            .expect("episodes request");
        let ep_query = ep_req.url.query().unwrap_or("");
        assert!(
            ep_query.contains("OriginalTitle")
                && ep_query.contains("Genres")
                && ep_query.contains("PremiereDate"),
            "missing sync metadata fields in episodes_for_replay query: {ep_query}"
        );

        // Verify captured PlaybackData preserved genres, original_title, premiere_date,
        // and clamped effective_start_sec to 0 against MediaSource.RunTimeTicks.
        let data = CAPTURED_LAUNCHES
            .lock()
            .expect("cap")
            .iter()
            .rev()
            .find(|(d, _)| d.item_id == "ep6")
            .map(|(d, _)| d.clone())
            .expect("launcher called with ep6");
        assert_eq!(data.item_id, "ep6");
        assert_eq!(data.start_sec, 0);
        assert_eq!(
            data.genres,
            vec!["Animation".to_owned(), "Anime".to_owned()]
        );
        assert_eq!(data.original_title, "第6話 原題");
        assert_eq!(
            data.premiere_date.as_deref(),
            Some("2024-02-09T00:00:00.0000000Z")
        );
    }

    #[tokio::test]
    async fn live_public_server_version_overrides_stale_session_version_for_emby_original_stream()
     {
        let dir = tempfile::tempdir().expect("dir");
        let server = MockServer::start().await;
        let state = make_state(dir.path(), |_| {});
        // Seed a session captured when Emby was still on 4.7.14.0 (< 4.8.0.40).
        let canonical = canonicalize_origin(&server.uri()).expect("origin");
        let fp =
            session_fingerprint(Server::Emby, &canonical, "U_VER").expect("fp");
        let stale_sess = StoredMediaSession {
            fingerprint: fp.clone(),
            server: Server::Emby,
            origin: canonical,
            api_key: "K_VER".to_owned(),
            user_id: "U_VER".to_owned(),
            device_id: "dev-ver".to_owned(),
            client_name: None,
            device_name: None,
            client_version: None,
            auth_header: None,
            server_version: "4.7.14.0".to_owned(),
            mount_disk_mode: false,
            captured_at_ms: 1000,
        };
        state.session_store.upsert(stale_sess).expect("upsert");

        Mock::given(method("GET"))
            .and(path("/emby/Users/U_VER/Items/mov_v"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "mov_v",
                    "Name": "Upgraded Server Movie",
                    "Type": "Movie",
                    "UserData": { "Played": false, "PlaybackPositionTicks": 0 },
                    "MediaSources": [{ "Id": "ms_v", "Name": "1080p", "Path": "/m/film.mkv" }]
                }),
            ))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Items/mov_v/PlaybackInfo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps_ver",
                    "MediaSources": [{
                        "Id": "ms_v",
                        "Name": "1080p",
                        "Path": "/m/film.mkv",
                        "Container": "mkv"
                    }]
                }),
            ))
            .mount(&server)
            .await;

        // Live server has upgraded to 4.8.10.0 (>= 4.8.0.40 -> `original.mkv`).
        Mock::given(method("GET"))
            .and(path("/emby/System/Info/Public"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "Version": "4.8.10.0" }),
                ),
            )
            .mount(&server)
            .await;

        let meta = PlaybackMeta {
            server: "emby".to_owned(),
            item_id: Some("mov_v".to_owned()),
            series_id: None,
            season_number: None,
            index: None,
            item_type: Some("Movie".to_owned()),
            host_label: Some("127.0.0.1".to_owned()),
            web_url: None,
            media_source_id: None,
            session_fingerprint: Some(fp),
        };
        let outcome = trigger_timeline_direct_replay_with_launcher(
            state,
            meta,
            CancellationToken::new(),
            Duration::from_secs(5),
            fake_launcher,
        )
        .await;
        assert!(matches!(outcome, DirectReplayOutcome::Accepted { .. }));

        let data = CAPTURED_LAUNCHES
            .lock()
            .expect("cap")
            .iter()
            .rev()
            .find(|(d, _)| d.item_id == "mov_v")
            .map(|(d, _)| d.clone())
            .expect("launcher called with mov_v");
        assert!(
            data.stream_url.contains("/videos/mov_v/original.mkv"),
            "expected live 4.8.10.0 to build original.mkv, got: {}",
            data.stream_url
        );
    }

    #[tokio::test]
    async fn blackholed_public_server_version_does_not_timeout_direct_replay() {
        let dir = tempfile::tempdir().expect("dir");
        let server = MockServer::start().await;
        let state = make_state(dir.path(), |_| {});
        let sess =
            seed_session(&state, Server::Emby, &server.uri(), "U_BH", "K_BH");

        Mock::given(method("GET"))
            .and(path("/emby/Users/U_BH/Items/mov_bh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "mov_bh",
                    "Name": "Fast Playback Slow Probe",
                    "Type": "Movie",
                    "UserData": { "Played": false, "PlaybackPositionTicks": 0 },
                    "MediaSources": [{ "Id": "ms_bh", "Name": "1080p", "Path": "/m/bh.mkv" }]
                }),
            ))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/emby/Items/mov_bh/PlaybackInfo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps_bh",
                    "MediaSources": [{
                        "Id": "ms_bh",
                        "Name": "1080p",
                        "Path": "/m/bh.mkv",
                        "Container": "mkv"
                    }]
                }),
            ))
            .mount(&server)
            .await;

        // Simulate a blackholed / stalled `/emby/System/Info/Public` endpoint.
        Mock::given(method("GET"))
            .and(path("/emby/System/Info/Public"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(5))
                    .set_body_json(
                        serde_json::json!({ "Version": "4.8.10.0" }),
                    ),
            )
            .mount(&server)
            .await;

        let meta = PlaybackMeta {
            server: "emby".to_owned(),
            item_id: Some("mov_bh".to_owned()),
            series_id: None,
            season_number: None,
            index: None,
            item_type: Some("Movie".to_owned()),
            host_label: Some("127.0.0.1".to_owned()),
            web_url: None,
            media_source_id: None,
            session_fingerprint: Some(sess.fingerprint),
        };
        let started = std::time::Instant::now();
        let outcome = trigger_timeline_direct_replay_with_launcher(
            state,
            meta,
            CancellationToken::new(),
            Duration::from_secs(3),
            fake_launcher,
        )
        .await;
        let elapsed = started.elapsed();
        assert!(
            matches!(outcome, DirectReplayOutcome::Accepted { .. }),
            "expected Accepted even when System/Info/Public stalls, got: {outcome:?}"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "blackholed System/Info/Public stalled replay for {elapsed:?}"
        );
    }
}
