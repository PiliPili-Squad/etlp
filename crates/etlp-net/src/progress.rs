//! Playback progress write-back.
//!
//! Reports the stop position back to Emby / Jellyfin / Plex, including the
//! `> 10h` sanity guard, the small-offset trim, and the skip for
//! `.iso` / `.m3u8` media.

use etlp_core::{PlaybackData, Server};
use serde_json::json;

use crate::DEVICE_NAME;
use crate::client::{HttpClient, Result};

/// Realtime playback event kind for `Sessions/Playing/Progress` heartbeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackEvent {
    /// Playback session started; maps to `Sessions/Playing`.
    Start,
    /// Periodic heartbeat or pause-state update; maps to `Sessions/Playing/Progress`.
    Playing,
    /// Playback session ended; maps to `Sessions/Playing/Stopped`.
    End,
}

/// Send a realtime playback event to the originating server.
///
/// Plex and STRM media (`total_sec == 86400`) are silently skipped; the caller
/// must check `data.runtime_missing()` if it wants to skip early.
///
/// On network error the result is silently discarded — the loop continues.
pub async fn realtime_progress(
    client: &HttpClient,
    data: &PlaybackData,
    pos_sec: i64,
    event: PlaybackEvent,
) -> Result<()> {
    match data.server {
        Server::Plex => Ok(()), // Plex does not use Sessions/Playing
        Server::Emby => emby_realtime(client, data, pos_sec, event).await,
        Server::Jellyfin => {
            jellyfin_realtime(client, data, pos_sec, event).await
        }
    }
}

fn emby_auth_params(data: &PlaybackData) -> Vec<(&str, &str)> {
    let client_name = data
        .client_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEVICE_NAME);
    let device_name = data
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEVICE_NAME);
    let mut params = vec![
        ("X-Emby-Token", data.api_key.as_str()),
        ("X-Emby-Device-Id", data.device_id.as_str()),
        ("X-Emby-Client", client_name),
        ("X-Emby-Device-Name", device_name),
    ];
    if let Some(version) = data
        .client_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.push(("X-Emby-Client-Version", version));
    }
    params
}

fn sanitize_mb_field(value: &str) -> String {
    value
        .chars()
        .filter(|c| !matches!(c, '"' | '\r' | '\n'))
        .collect()
}

fn jellyfin_auth_header_value(data: &PlaybackData) -> Option<String> {
    // Only honor a whitelisted `MediaBrowser ` header if present.
    let existing = data.headers.iter().find_map(|(k, v)| {
        if (k.eq_ignore_ascii_case("x-emby-authorization")
            || k.eq_ignore_ascii_case("authorization"))
            && v.trim().len() >= "MediaBrowser ".len()
            && v.trim()
                .get(.."MediaBrowser ".len())
                .is_some_and(|p| p.eq_ignore_ascii_case("MediaBrowser "))
        {
            let clean: String = v
                .trim()
                .chars()
                .filter(|c| !matches!(c, '\r' | '\n'))
                .collect();
            Some(clean)
        } else {
            None
        }
    });
    if existing.is_some() {
        return existing;
    }
    if data.api_key.is_empty() {
        return None;
    }
    let client_name = sanitize_mb_field(
        data.client_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEVICE_NAME),
    );
    let device_name = sanitize_mb_field(
        data.device_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEVICE_NAME),
    );
    let device_id = sanitize_mb_field(data.device_id.trim());
    let version = sanitize_mb_field(
        data.client_version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(env!("CARGO_PKG_VERSION")),
    );
    let token = sanitize_mb_field(data.api_key.trim());
    Some(format!(
        "MediaBrowser Client=\"{client_name}\", Device=\"{device_name}\", \
         DeviceId=\"{device_id}\", Version=\"{version}\", Token=\"{token}\""
    ))
}

fn jellyfin_token_params(data: &PlaybackData) -> Vec<(&str, &str)> {
    if data.api_key.is_empty() {
        Vec::new()
    } else {
        vec![("X-Emby-Token", data.api_key.as_str())]
    }
}

async fn emby_realtime(
    client: &HttpClient,
    data: &PlaybackData,
    pos_sec: i64,
    event: PlaybackEvent,
) -> Result<()> {
    // When sending Playing heartbeats (Sessions/Playing/Progress), clamp ticks to at most 85% of total runtime
    // so Emby's server-side auto-completion threshold (usually >= 90%) is never prematurely triggered by in-flight seeking.
    // Full completion and watched status are explicitly controlled by PlaybackEvent::End and mark_as_played.
    let reported_sec = if event == PlaybackEvent::Playing && data.total_sec > 0
    {
        let max_heartbeat_sec = (data.total_sec as f64 * 0.85) as i64;
        pos_sec.min(max_heartbeat_sec)
    } else {
        pos_sec
    };
    let ticks = reported_sec * EMBY_TICKS_PER_SEC;
    let base = format!("{}://{}/emby", data.scheme, data.netloc);
    let params = emby_auth_params(data);
    let event_name = match event {
        PlaybackEvent::Start => "playing",
        PlaybackEvent::Playing => "timeupdate",
        PlaybackEvent::End => "stopped",
    };
    let mut body = json!({
        "PositionTicks": ticks,
        "ItemId": data.item_id,
        "PlaySessionId": data.play_session_id,
        "PlayMethod": "DirectStream",
        "CanSeek": true,
        "IsPaused": false,
        "IsMuted": false,
        "PlaybackRate": 1.0,
        "QueueableMediaTypes": ["Video"],
        "RepeatMode": "RepeatNone",
        "EventName": event_name,
    });
    if !data.media_source_id.is_empty()
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert("MediaSourceId".to_owned(), json!(data.media_source_id));
    }
    let path = match event {
        PlaybackEvent::Start => "Sessions/Playing",
        PlaybackEvent::Playing => "Sessions/Playing/Progress",
        PlaybackEvent::End => "Sessions/Playing/Stopped",
    };
    client
        .post_json(&format!("{base}/{path}"), &params, &body)
        .await
}

async fn jellyfin_realtime(
    client: &HttpClient,
    data: &PlaybackData,
    pos_sec: i64,
    event: PlaybackEvent,
) -> Result<()> {
    let reported_sec = if event == PlaybackEvent::Playing && data.total_sec > 0
    {
        let max_heartbeat_sec = (data.total_sec as f64 * 0.85) as i64;
        pos_sec.min(max_heartbeat_sec)
    } else {
        pos_sec
    };
    let ticks = reported_sec * EMBY_TICKS_PER_SEC;
    let base = format!("{}://{}", data.scheme, data.netloc);
    let event_name = match event {
        PlaybackEvent::Start => "playing",
        PlaybackEvent::Playing => "timeupdate",
        PlaybackEvent::End => "stopped",
    };
    let body = json!({
        "PositionTicks": ticks,
        "ItemId": data.item_id,
        "PlaySessionId": data.play_session_id,
        "IsPaused": false,
        "EventName": event_name,
    });
    let path = match event {
        PlaybackEvent::Start => "Sessions/Playing",
        PlaybackEvent::Playing => "Sessions/Playing/Progress",
        PlaybackEvent::End => "Sessions/Playing/Stopped",
    };
    let auth = jellyfin_auth_header_value(data);
    let headers: Vec<(&str, &str)> = auth
        .as_deref()
        .map(|v| vec![("X-Emby-Authorization", v)])
        .unwrap_or_default();
    let params = jellyfin_token_params(data);
    client
        .post_json_with_headers(
            &format!("{base}/{path}"),
            &params,
            &headers,
            &body,
        )
        .await
}

/// Seconds in 10 hours; a larger stop second is treated as corrupt and ignored.
const MAX_STOP_SEC: i64 = 10 * 60 * 60;

/// Emby ticks are 100-nanosecond units (1s = 10^7).
const EMBY_TICKS_PER_SEC: i64 = 10_000_000;

/// Plex timeline is in milliseconds.
const PLEX_MS_PER_SEC: i64 = 1000;

/// Compute the effective stop position reported to the media server after
/// applying `data.resume_rewind_sec` for incomplete playback.
pub fn apply_resume_rewind(data: &PlaybackData, stop_sec: i64) -> i64 {
    let rewind = data.resume_rewind_sec.max(0);
    if !data.is_complete_at(stop_sec) && rewind > 0 {
        stop_sec.saturating_sub(rewind).max(0)
    } else {
        stop_sec
    }
}

/// Compute the effective stop position that [`update_progress`] will write to
/// the media server, or `None` if progress reporting is skipped (`.iso`/`.m3u8`
/// or exceeding [`MAX_STOP_SEC`]).
pub fn effective_written_stop_sec(
    data: &PlaybackData,
    stop_sec: i64,
) -> Option<i64> {
    let ext = extension_lower(&data.file_path);
    if ext == "iso" || ext == "m3u8" {
        return None;
    }
    let stop_sec = apply_resume_rewind(data, stop_sec);
    if stop_sec > MAX_STOP_SEC {
        return None;
    }
    Some(stop_sec.max(0))
}

/// Write back the stop position to the originating server.
///
/// `update_success` indicates the realtime reporter already opened a session,
/// in which case the extra `Sessions/Playing` start call is skipped. Media that
/// is `.iso` / `.m3u8` is skipped (it would be wrongly marked watched).
pub async fn update_progress(
    client: &HttpClient,
    data: &PlaybackData,
    stop_sec: i64,
    update_success: bool,
) -> Result<()> {
    let ext = extension_lower(&data.file_path);
    if ext == "iso" || ext == "m3u8" {
        tracing::info!("skip update progress because media is .{ext}");
        return Ok(());
    }
    // Pull back a configurable number of seconds for resume so the user does
    // not miss the last sentence, while keeping the full position when
    // completed. Default is 0 (exact stop position).
    let stop_sec = apply_resume_rewind(data, stop_sec);
    if stop_sec > MAX_STOP_SEC {
        tracing::error!("stop_sec {stop_sec} too large, skip update");
        return Ok(());
    }

    match data.server {
        Server::Emby => {
            emby_stopped(client, data, stop_sec, update_success).await
        }
        Server::Jellyfin => {
            jellyfin_stopped(client, data, stop_sec, update_success).await
        }
        Server::Plex => plex_stopped(client, data, stop_sec).await,
    }
}

/// Mark an item as fully played on the originating server.
///
/// Called when `disable_progress_report = true` but the completion threshold
/// of the runtime, so the item should still be recorded as seen.  Only Emby
/// and Jellyfin support this endpoint; Plex is skipped silently.
pub async fn mark_as_played(
    client: &HttpClient,
    data: &PlaybackData,
) -> Result<()> {
    match data.server {
        Server::Emby => emby_mark_played(client, data).await,
        Server::Jellyfin => jellyfin_mark_played(client, data).await,
        Server::Plex => Ok(()),
    }
}

async fn emby_mark_played(
    client: &HttpClient,
    data: &PlaybackData,
) -> Result<()> {
    if data.user_id.is_empty() {
        tracing::warn!("emby_mark_played: user_id is empty, skipping");
        return Ok(());
    }
    let url = format!(
        "{}://{}/emby/Users/{}/PlayedItems/{}",
        data.scheme, data.netloc, data.user_id, data.item_id
    );
    let params = emby_auth_params(data);
    client
        .post_json(&url, &params, &serde_json::json!({}))
        .await
}

async fn jellyfin_mark_played(
    client: &HttpClient,
    data: &PlaybackData,
) -> Result<()> {
    if data.user_id.is_empty() {
        tracing::warn!("jellyfin_mark_played: user_id is empty, skipping");
        return Ok(());
    }
    let url = format!(
        "{}://{}/Users/{}/PlayedItems/{}",
        data.scheme, data.netloc, data.user_id, data.item_id
    );
    let auth = jellyfin_auth_header_value(data);
    let headers: Vec<(&str, &str)> = auth
        .as_deref()
        .map(|v| vec![("X-Emby-Authorization", v)])
        .unwrap_or_default();
    let params = jellyfin_token_params(data);
    client
        .post_json_with_headers(&url, &params, &headers, &serde_json::json!({}))
        .await
}

fn extension_lower(file_path: &str) -> String {
    file_path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_lowercase())
        .unwrap_or_default()
}

async fn emby_stopped(
    client: &HttpClient,
    data: &PlaybackData,
    stop_sec: i64,
    update_success: bool,
) -> Result<()> {
    let ticks = stop_sec * EMBY_TICKS_PER_SEC;
    let params = emby_auth_params(data);
    let base = format!("{}://{}/emby", data.scheme, data.netloc);
    if !update_success {
        client
            .post_json(
                &format!("{base}/Sessions/Playing"),
                &params,
                &json!({
                    "ItemId": data.item_id,
                    "PlaySessionId": data.play_session_id,
                }),
            )
            .await?;
    }
    let mut body = json!({
        "PositionTicks": ticks,
        "ItemId": data.item_id,
        "PlaySessionId": data.play_session_id,
        "PlayMethod": "DirectStream",
        "CanSeek": true,
        "IsPaused": false,
        "IsMuted": false,
        "PlaybackRate": 1.0,
        "QueueableMediaTypes": ["Video"],
        "RepeatMode": "RepeatNone",
    });
    if !data.media_source_id.is_empty()
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert("MediaSourceId".to_owned(), json!(data.media_source_id));
    }
    client
        .post_json(&format!("{base}/Sessions/Playing/Stopped"), &params, &body)
        .await
}

async fn jellyfin_stopped(
    client: &HttpClient,
    data: &PlaybackData,
    stop_sec: i64,
    update_success: bool,
) -> Result<()> {
    let ticks = stop_sec * EMBY_TICKS_PER_SEC;
    let base = format!("{}://{}", data.scheme, data.netloc);
    let auth = jellyfin_auth_header_value(data);
    let headers: Vec<(&str, &str)> = auth
        .as_deref()
        .map(|v| vec![("X-Emby-Authorization", v)])
        .unwrap_or_default();
    let params = jellyfin_token_params(data);
    if !update_success {
        client
            .post_json_with_headers(
                &format!("{base}/Sessions/Playing"),
                &params,
                &headers,
                &json!({
                    "ItemId": data.item_id,
                    "PlaySessionId": data.play_session_id,
                }),
            )
            .await?;
    }
    client
        .post_json_with_headers(
            &format!("{base}/Sessions/Playing/Stopped"),
            &params,
            &headers,
            &json!({
                "PositionTicks": ticks,
                "ItemId": data.item_id,
                "PlaySessionId": data.play_session_id,
            }),
        )
        .await
}

async fn plex_stopped(
    client: &HttpClient,
    data: &PlaybackData,
    stop_sec: i64,
) -> Result<()> {
    let ticks = stop_sec * PLEX_MS_PER_SEC;
    let duration = (data.total_sec * PLEX_MS_PER_SEC).to_string();
    let ticks_s = ticks.to_string();
    let rating_key = data.rating_key.clone().unwrap_or_default();
    let client_id = data.client_id.clone().unwrap_or_default();
    let base = format!("{}://{}", data.scheme, data.netloc);

    client
        .get_text(
            &format!("{base}/:/timeline"),
            &[
                ("ratingKey", rating_key.as_str()),
                ("state", "stopped"),
                ("time", ticks_s.as_str()),
                ("duration", duration.as_str()),
                ("X-Plex-Client-Identifier", client_id.as_str()),
                ("X-Plex-Token", data.api_key.as_str()),
            ],
        )
        .await?;

    if stop_sec > 30 {
        return Ok(());
    }
    // Early stop: unscrobble so it is not marked watched.
    client
        .get_text(
            &format!("{base}/:/unscrobble"),
            &[
                ("key", rating_key.as_str()),
                ("X-Plex-Client-Identifier", client_id.as_str()),
                ("X-Plex-Token", data.api_key.as_str()),
                ("identifier", "com.plexapp.plugins.library"),
            ],
        )
        .await
        .map(|_| ())
}

/// Probed runtime information returned by [`fetch_playback_runtime`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlaybackRuntimeInfo {
    pub total_sec: i64,
    pub item_id: Option<String>,
    pub media_source_id: Option<String>,
}

/// Query the media server's `Items/{item_id}/PlaybackInfo` endpoint to probe
/// missing runtime ticks (common for newly imported `.strm` media).
///
/// Returns `Some(PlaybackRuntimeInfo)` when the server reports a non-zero
/// `RunTimeTicks`, or `None` if the runtime is still missing or the request
/// failed.
pub async fn fetch_playback_runtime(
    client: &HttpClient,
    data: &PlaybackData,
) -> Option<PlaybackRuntimeInfo> {
    let url = match data.server {
        Server::Emby => {
            format!(
                "{}://{}/emby/Items/{}/PlaybackInfo",
                data.scheme, data.netloc, data.item_id
            )
        }
        Server::Jellyfin => {
            format!(
                "{}://{}/Items/{}/PlaybackInfo",
                data.scheme, data.netloc, data.item_id
            )
        }
        Server::Plex => return None,
    };
    let mut params: Vec<(&str, &str)> = match data.server {
        Server::Emby => emby_auth_params(data),
        Server::Jellyfin => jellyfin_token_params(data),
        Server::Plex => return None,
    };
    if !data.user_id.is_empty() {
        params.push(("UserId", data.user_id.as_str()));
    }
    let jf_auth = if data.server == Server::Jellyfin {
        jellyfin_auth_header_value(data)
    } else {
        None
    };
    let headers: Vec<(&str, &str)> = jf_auth
        .as_deref()
        .map(|v| vec![("X-Emby-Authorization", v)])
        .unwrap_or_default();

    let resp: serde_json::Value =
        match client.get_json_with_headers(&url, &params, &headers).await {
            Ok(val) => val,
            Err(e) => {
                tracing::warn!(
                    "fetch_playback_runtime failed for {:?}: {e}",
                    data.basename
                );
                return None;
            }
        };

    let sources = resp.get("MediaSources").and_then(|v| v.as_array())?;
    // Match by media_source_id first, falling back to any source with positive RunTimeTicks
    let matched = if !data.media_source_id.is_empty() {
        sources.iter().find(|s| {
            s.get("Id").and_then(|id| id.as_str())
                == Some(&data.media_source_id)
                && s.get("RunTimeTicks").and_then(|t| t.as_i64()).unwrap_or(0)
                    > 0
        })
    } else {
        None
    };

    let target = matched.or_else(|| {
        sources.iter().find(|s| {
            s.get("RunTimeTicks").and_then(|t| t.as_i64()).unwrap_or(0) > 0
        })
    })?;

    let ticks = target.get("RunTimeTicks")?.as_i64()?;
    if ticks <= 0 {
        return None;
    }
    let total_sec = ticks / EMBY_TICKS_PER_SEC;
    let item_id = target
        .get("ItemId")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let media_source_id =
        target.get("Id").and_then(|v| v.as_str()).map(str::to_owned);
    Some(PlaybackRuntimeInfo {
        total_sec,
        item_id,
        media_source_id,
    })
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::HttpClient;

    fn emby_data(server_uri: &str) -> PlaybackData {
        let (scheme, netloc) = server_uri
            .split_once("://")
            .unwrap_or(("http", "127.0.0.1"));
        PlaybackData {
            server: Server::Emby,
            scheme: scheme.to_owned(),
            netloc: netloc.to_owned(),
            api_key: "KEY".into(),
            device_id: "DEV".into(),
            play_session_id: "PS".into(),
            item_id: "100".into(),
            total_sec: 1200,
            file_path: "/m/a.mkv".into(),
            ..PlaybackData::default()
        }
    }

    #[test]
    fn extension_lower_handles_paths() {
        assert_eq!(extension_lower("/x/y.MKV"), "mkv");
        assert_eq!(extension_lower("/x/movie.m3u8"), "m3u8");
        assert_eq!(extension_lower("/x/noext"), "");
    }

    #[tokio::test]
    async fn emby_posts_start_and_stopped() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(query_param("X-Emby-Token", "KEY"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let data = emby_data(&server.uri());
        update_progress(&client, &data, 600, false)
            .await
            .expect("update");
    }

    #[tokio::test]
    async fn iso_media_is_skipped_without_request() {
        // No mocks mounted: any HTTP call would 404/err. Skip path must not call.
        let client = HttpClient::new().expect("client");
        let mut data = emby_data("http://127.0.0.1:9");
        data.file_path = "/m/disc.iso".into();
        update_progress(&client, &data, 600, false)
            .await
            .expect("iso skip is ok");
    }

    #[tokio::test]
    async fn update_success_skips_start_call() {
        let server = MockServer::start().await;
        // Only the Stopped endpoint is mounted; if start were called it 404s.
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let data = emby_data(&server.uri());
        update_progress(&client, &data, 600, true)
            .await
            .expect("update with success flag");
    }

    #[tokio::test]
    async fn emby_mark_played_posts_user_played_items() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Users/U1/PlayedItems/100"))
            .and(query_param("X-Emby-Token", "KEY"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = HttpClient::new().expect("client");
        let mut data = emby_data(&server.uri());
        data.user_id = "U1".into();
        mark_as_played(&client, &data).await.expect("mark played");
    }

    #[tokio::test]
    async fn fetch_playback_runtime_passes_user_id_for_jellyfin()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/Items/100/PlaybackInfo"))
            .and(query_param("X-Emby-Token", "KEY"))
            .and(query_param("UserId", "JF-USER"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "MediaSources": [{
                    "Id": "src-1",
                    "ItemId": "100",
                    "RunTimeTicks": 15_000_000_000_i64
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = HttpClient::new()?;
        let mut data = emby_data(&server.uri());
        data.server = Server::Jellyfin;
        data.user_id = "JF-USER".into();
        data.media_source_id = "src-1".into();

        let info = fetch_playback_runtime(&client, &data).await;
        assert_eq!(
            info,
            Some(PlaybackRuntimeInfo {
                total_sec: 1500,
                item_id: Some("100".into()),
                media_source_id: Some("src-1".into()),
            })
        );
        Ok(())
    }

    #[tokio::test]
    async fn update_progress_respects_resume_rewind_sec()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::body_partial_json;

        let client = HttpClient::new()?;

        // Default (0): exact stop_sec reported.
        let s1 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(json!({
                "PositionTicks": 266_i64 * EMBY_TICKS_PER_SEC
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&s1)
            .await;
        let data1 = emby_data(&s1.uri());
        update_progress(&client, &data1, 266, true).await?;

        // Configured rewind (5s): incomplete stop_sec pulled back by 5s.
        let s2 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(json!({
                "PositionTicks": 261_i64 * EMBY_TICKS_PER_SEC
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&s2)
            .await;
        let mut data2 = emby_data(&s2.uri());
        data2.resume_rewind_sec = 5;
        update_progress(&client, &data2, 266, true).await?;

        // Completed item (>= 90% of 1200s): rewind is NOT applied.
        let s3 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(body_partial_json(json!({
                "PositionTicks": 1150_i64 * EMBY_TICKS_PER_SEC
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&s3)
            .await;
        let mut data3 = emby_data(&s3.uri());
        data3.resume_rewind_sec = 5;
        update_progress(&client, &data3, 1150, true).await?;

        Ok(())
    }

    #[tokio::test]
    async fn jellyfin_progress_and_mark_played_send_auth_header_and_token()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::{header_exists, query_param};

        let server = MockServer::start().await;
        let expected_auth = "MediaBrowser Client=\"Jellyfin Web\", Device=\"Chrome\", DeviceId=\"dev-jf\", Version=\"10.9\", Token=\"JF_SECRET\"";
        for endpoint in [
            "/Sessions/Playing",
            "/Sessions/Playing/Progress",
            "/Sessions/Playing/Stopped",
            "/Users/u1/PlayedItems/42",
        ] {
            Mock::given(method("POST"))
                .and(path(endpoint))
                .and(header_exists("x-emby-authorization"))
                .and(query_param("X-Emby-Token", "JF_SECRET"))
                .respond_with(ResponseTemplate::new(204))
                .expect(1)
                .mount(&server)
                .await;
        }

        let uri = server.uri();
        let (scheme, netloc) = uri.split_once("://").expect("scheme");
        let mut headers = std::collections::BTreeMap::new();
        headers.insert(
            "x-emby-authorization".to_owned(),
            expected_auth.to_owned(),
        );
        // Non-whitelisted Cookie must never be treated as auth.
        headers.insert("Cookie".to_owned(), "sid=evil".to_owned());
        let data = PlaybackData {
            server: Server::Jellyfin,
            scheme: scheme.to_owned(),
            netloc: netloc.to_owned(),
            api_key: "JF_SECRET".to_owned(),
            device_id: "dev-jf".to_owned(),
            user_id: "u1".to_owned(),
            item_id: "42".to_owned(),
            play_session_id: "ps-jf".to_owned(),
            total_sec: 1200,
            headers,
            ..PlaybackData::default()
        };

        let client = HttpClient::new()?;
        realtime_progress(&client, &data, 100, PlaybackEvent::Playing).await?;
        update_progress(&client, &data, 200, false).await?;
        mark_as_played(&client, &data).await?;
        let reqs = server.received_requests().await.expect("reqs");
        assert_eq!(reqs.len(), 4);
        for req in reqs {
            assert_eq!(
                req.headers
                    .get("x-emby-authorization")
                    .and_then(|v| v.to_str().ok()),
                Some(expected_auth)
            );
            assert!(req.headers.get("cookie").is_none());
        }
        Ok(())
    }

    #[tokio::test]
    async fn emby_progress_forwards_optional_client_and_device_names()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use wiremock::matchers::query_param;

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emby/Sessions/Playing/Stopped"))
            .and(query_param("X-Emby-Client", "Emby Web"))
            .and(query_param("X-Emby-Device-Name", "Chrome Windows"))
            .and(query_param("X-Emby-Client-Version", "4.9.1"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let mut data = emby_data(&server.uri());
        data.client_name = Some("Emby Web".to_owned());
        data.device_name = Some("Chrome Windows".to_owned());
        data.client_version = Some("4.9.1".to_owned());

        let client = HttpClient::new()?;
        update_progress(&client, &data, 300, true).await?;
        Ok(())
    }
}
