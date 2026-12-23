//! Utility route handlers: miss-runtime start-sec, Trakt OAuth callback,
//! folder-open, and local media-file playback.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Json;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::info;

use crate::platform::{open_folder, open_media_file, warn_if_not_exists};
use crate::state::SharedState;

// ── /miss_runtime_start_sec ────────────────────────────────────────────────────

/// Query parameters for `GET /miss_runtime_start_sec`.
#[derive(Debug, Deserialize)]
pub struct MissRuntimeQuery {
    /// Media server hostname (part of the cache key).
    #[serde(default)]
    pub netloc: String,
    /// Item identifier.
    #[serde(default)]
    pub item_id: String,
    /// If present, **store** this value; if absent, **retrieve** it.
    #[serde(default)]
    pub stop_sec: Option<String>,
}

/// Response for a start-sec retrieval.
#[derive(Debug, Serialize)]
pub struct StartSecResponse {
    pub start_sec: i64,
}

/// `GET /miss_runtime_start_sec`
///
/// - With `?stop_sec=N`: stores `N` as the resume position for
///   `"{netloc}-{item_id}"`. Returns `{"msg": "ok"}`.
/// - Without `stop_sec`: returns `{"start_sec": N}` (0 when not set).
pub async fn miss_runtime_start_sec(
    State(state): State<SharedState>,
    Query(q): Query<MissRuntimeQuery>,
) -> (StatusCode, Json<Value>) {
    let key = format!("{}-{}", q.netloc, q.item_id);

    if let Some(sec_str) = q.stop_sec {
        let parsed: i64 =
            sec_str.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0);
        match state.miss_runtime.write() {
            Ok(mut map) => {
                map.insert(key.clone(), parsed);
                info!("miss_runtime: stored {key}={parsed}");
            }
            Err(e) => {
                tracing::warn!("miss_runtime write lock poisoned: {e}");
            }
        }
        (StatusCode::OK, Json(json!({"msg": "ok"})))
    } else {
        let start_sec = state
            .miss_runtime
            .read()
            .ok()
            .and_then(|m| m.get(&key).copied())
            .unwrap_or(0);
        info!("miss_runtime: get {key}={start_sec}");
        (StatusCode::OK, Json(json!({"start_sec": start_sec})))
    }
}

// ── /trakt_auth ────────────────────────────────────────────────────────────────

/// Query parameters for `GET /trakt_auth`.
#[derive(Debug, Deserialize)]
pub struct TraktAuthQuery {
    /// OAuth authorisation code returned by Trakt after user approval.
    #[serde(default)]
    pub code: Option<String>,
}

/// `GET /trakt_auth` – OAuth redirect callback for Trakt.
///
/// Exchanges the `?code=…` parameter for a bearer token via the Trakt
/// Authorization Code Flow, then persists the token. Always returns 200 so
/// the browser page loads successfully regardless of outcome.
pub async fn trakt_auth(
    State(state): State<SharedState>,
    Query(q): Query<TraktAuthQuery>,
) -> (StatusCode, String) {
    let Some(code) = q.code else {
        return (StatusCode::OK, "etlp: trakt auth – no code".to_owned());
    };
    info!("trakt_auth: exchanging code");

    let (client_id, client_secret, redirect_uri, token_path, trakt_proxy) = {
        let cfg = match state.config.read() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("trakt_auth: config lock poisoned: {e}");
                return (
                    StatusCode::OK,
                    "etlp: trakt auth – config error".to_owned(),
                );
            }
        };
        let id = cfg.trakt.client_id.clone();
        let secret = cfg.trakt.client_secret.clone();
        let uri = etlp_config::trakt_redirect_uri(cfg.server.listen_port);
        let path = state.working_dir.join(etlp_sync::TraktApi::TOKEN_FILE_NAME);
        let proxy = etlp_sync::SyncProxy::new(
            cfg.dev.proxy_http.clone(),
            cfg.dev.proxy_https.clone(),
            cfg.dev.proxy_enabled,
        );
        (id, secret, uri, path, proxy)
    };

    if client_id.is_empty() || client_secret.is_empty() {
        tracing::warn!(
            "trakt_auth: [trakt] client_id or client_secret missing"
        );
        return (
            StatusCode::OK,
            "etlp: trakt auth – credentials not configured".to_owned(),
        );
    }

    match etlp_sync::TraktApi::new(
        &client_id,
        &client_secret,
        "",
        &token_path,
        etlp_sync::TraktApi::DEFAULT_BASE_URL,
        trakt_proxy,
    ) {
        Ok(mut api) => match api.exchange_code(&code, &redirect_uri).await {
            Ok(_) => {
                info!("trakt_auth: token saved");
                (StatusCode::OK, "etlp: trakt auth success".to_owned())
            }
            Err(e) => {
                tracing::warn!("trakt_auth: exchange_code failed: {e}");
                (
                    StatusCode::OK,
                    "etlp: trakt auth – exchange failed".to_owned(),
                )
            }
        },
        Err(e) => {
            tracing::warn!("trakt_auth: TraktApi::new failed: {e}");
            (StatusCode::OK, "etlp: trakt auth – init failed".to_owned())
        }
    }
}

// ── /openFolder ───────────────────────────────────────────────────────────────

/// Subset of a qBittorrent `/api/v2/torrents/info` entry used by
/// `/openFolder` (`content_path`) and `/playMediaFile` (`save_path`).
#[derive(Debug, Default, Deserialize)]
pub struct QbTorrentInfo {
    #[serde(default)]
    pub content_path: String,
    #[serde(default)]
    pub save_path: String,
}

/// Subset of a qBittorrent `/api/v2/torrents/files` entry used by
/// `/playMediaFile` to pick the largest media file in a torrent.
#[derive(Debug, Default, Deserialize)]
pub struct QbTorrentFile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
}

/// JSON body for `POST /openFolder`.
#[derive(Debug, Deserialize)]
pub struct OpenFolderBody {
    /// Absolute path to the directory (or file inside it) to open.
    #[serde(default, alias = "full_path")]
    pub file_path: String,
    /// Optional qBittorrent torrent info array (`info[0].content_path`).
    #[serde(default)]
    pub info: Vec<QbTorrentInfo>,
}

const EXECUTABLE_BUNDLE_EXT: &[&str] =
    &["app", "workflow", "action", "scptd", "pkg", "mpkg"];

fn is_executable_bundle_dir(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            let lower = ext.to_ascii_lowercase();
            EXECUTABLE_BUNDLE_EXT.contains(&lower.as_str())
        })
}

/// `POST /openFolder` – open an existing local directory in the platform file manager.
///
/// Accepts `file_path` / `full_path` (Emby userscript) or `info[0].content_path`
/// (qBittorrent userscript). Translates server paths via configured `[path_map]`
/// rules first, then rejects macOS executable bundle directories (e.g. `.app`,
/// `.workflow`) so `open` can never launch an application bundle. If the
/// resolved path points to an existing regular file, its existing parent
/// directory is opened instead.
pub async fn open_folder_route(
    State(state): State<SharedState>,
    Json(body): Json<OpenFolderBody>,
) -> StatusCode {
    let trimmed = if !body.file_path.trim().is_empty() {
        body.file_path.trim()
    } else {
        body.info
            .first()
            .map(|i| i.content_path.trim())
            .unwrap_or("")
    };
    if trimmed.is_empty() {
        tracing::warn!("open_folder: rejected empty file_path");
        return StatusCode::BAD_REQUEST;
    }

    let path_pairs = match state.config.read() {
        Ok(cfg) => cfg.path_translation_pairs(),
        Err(e) => {
            tracing::warn!("open_folder: config lock poisoned: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    };
    let translated = etlp_media_server::translate_path(trimmed, &path_pairs);
    let translated = translated.trim();
    if translated.is_empty() {
        tracing::warn!(
            raw_path = ?trimmed,
            "open_folder: rejected empty translated file_path"
        );
        return StatusCode::BAD_REQUEST;
    }

    let path = std::path::Path::new(translated);
    if is_executable_bundle_dir(path) {
        tracing::warn!(
            raw_path = ?trimmed,
            translated = ?translated,
            "open_folder: rejected executable bundle directory"
        );
        return StatusCode::BAD_REQUEST;
    }

    let dir_to_open = if path.is_dir() {
        Some(path)
    } else if path.is_file() {
        path.parent()
            .filter(|p| p.is_dir() && !is_executable_bundle_dir(p))
    } else {
        None
    };

    let Some(dir) = dir_to_open else {
        tracing::warn!(
            raw_path = ?trimmed,
            translated = ?translated,
            "open_folder: rejected non-existent or non-directory path"
        );
        return StatusCode::BAD_REQUEST;
    };

    let Some(dir_str) = dir.to_str() else {
        return StatusCode::BAD_REQUEST;
    };

    if let Err(e) = open_folder(dir_str) {
        tracing::warn!("open_folder: {e}");
    }
    StatusCode::OK
}

// ── /playMediaFile ─────────────────────────────────────────────────────────────

/// JSON body for `POST /playMediaFile`.
#[derive(Debug, Deserialize)]
pub struct PlayMediaFileBody {
    /// Absolute path to the media file.
    #[serde(default)]
    pub file_path: String,
    /// Deprecated: ignored for security; the configured player from app config
    /// is always used instead of a caller-supplied executable path.
    #[serde(default)]
    pub player_path: String,
    /// Optional page URL sent by the qBittorrent userscript (accepted for
    /// schema compatibility; never trusted as a remote stream host).
    #[serde(default)]
    pub href: String,
    /// Optional qBittorrent torrent info array (`info[0].save_path`).
    #[serde(default)]
    pub info: Vec<QbTorrentInfo>,
    /// Optional qBittorrent torrent file list (`name`, `size`).
    #[serde(default)]
    pub file: Vec<QbTorrentFile>,
}

/// Join a remote qBittorrent `save_path` and relative file `name` while
/// preserving the separator style of `save_path` and rejecting `..` traversal.
fn join_remote_path(save_path: &str, rel_name: &str) -> Option<String> {
    let base = save_path.trim();
    let rel = rel_name.trim().trim_start_matches(['/', '\\']);
    if base.is_empty() || rel.is_empty() {
        return None;
    }
    if rel.split(['/', '\\']).any(|seg| seg == "..") {
        return None;
    }
    if base == "/" {
        return Some(format!("/{rel}"));
    }
    let sep = if base.contains('\\') && !base.contains('/') {
        '\\'
    } else {
        '/'
    };
    let trimmed_base = base.trim_end_matches(['/', '\\']);
    if trimmed_base.is_empty() {
        return None;
    }
    Some(format!("{trimmed_base}{sep}{rel}"))
}

/// Build a remote `/send_media_file` URL using the trusted `dev.server_side_href`
/// from local config. Returns `None` if `server_side_href` is not a valid
/// `http://` or `https://` URL.
fn build_remote_media_url(
    server_side_href: &str,
    raw_file_path: &str,
    token: &str,
) -> Option<String> {
    let base = server_side_href.trim().trim_end_matches('/');
    let mut url = url::Url::parse(base).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.pop_if_empty();
        segments.push("send_media_file");
    }
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("file_path", raw_file_path);
        if !token.is_empty() {
            pairs.append_pair("token", token);
        }
    }
    Some(url.into())
}

/// Extract the raw server-side media path from either `file_path` or a
/// qBittorrent `info[0].save_path` + largest `file[].name` payload.
fn resolve_play_media_raw_path(body: &PlayMediaFileBody) -> Option<String> {
    let direct = body.file_path.trim();
    if !direct.is_empty() {
        return Some(direct.to_owned());
    }
    let save_path = body.info.first()?.save_path.trim();
    let largest = body
        .file
        .iter()
        .filter(|f| !f.name.trim().is_empty())
        .max_by_key(|f| f.size)?;
    join_remote_path(save_path, &largest.name)
}

/// `POST /playMediaFile` – open a local media file with the configured player.
///
/// Accepts `file_path` or qBittorrent `info[0].save_path` + `file` (largest
/// file by `size`), translates server paths via configured `[path_map]` rules,
/// rejects non-video extensions and leading-`-` paths, and always ignores any
/// caller-supplied `player_path` in favor of the executable configured in
/// `state.config`. If the translated local file does not exist and
/// `dev.server_side_href` is explicitly configured, falls back to streaming via
/// `{server_side_href}/send_media_file`.
pub async fn play_media_file(
    State(state): State<SharedState>,
    Json(body): Json<PlayMediaFileBody>,
) -> StatusCode {
    let Some(raw_file) = resolve_play_media_raw_path(&body) else {
        tracing::warn!(
            "play_media_file: rejected missing or invalid file_path"
        );
        return StatusCode::BAD_REQUEST;
    };
    let trimmed_file = raw_file.trim();
    if trimmed_file.is_empty() || trimmed_file.starts_with('-') {
        tracing::warn!(
            file_path = ?trimmed_file,
            "play_media_file: rejected invalid file_path"
        );
        return StatusCode::BAD_REQUEST;
    }

    if !body.player_path.trim().is_empty() {
        tracing::warn!(
            "play_media_file: ignoring caller-supplied player_path; using configured player"
        );
    }

    let (configured_player, path_pairs, server_side_href, http_server_token) =
        match state.config.read() {
            Ok(cfg) => {
                let player = cfg
                    .dev
                    .player_path
                    .clone()
                    .filter(|p| !p.trim().is_empty())
                    .unwrap_or_else(|| cfg.emby.player.clone());
                (
                    player,
                    cfg.path_translation_pairs(),
                    cfg.dev.server_side_href.clone(),
                    cfg.dev.http_server_token.clone().unwrap_or_default(),
                )
            }
            Err(e) => {
                tracing::warn!("play_media_file: config lock poisoned: {e}");
                return StatusCode::INTERNAL_SERVER_ERROR;
            }
        };

    let translated =
        etlp_media_server::translate_path(trimmed_file, &path_pairs);
    let translated = translated.trim();
    if translated.is_empty()
        || translated.starts_with('-')
        || !crate::routes::media::has_video_extension(translated)
    {
        tracing::warn!(
            file_path = ?trimmed_file,
            translated = ?translated,
            "play_media_file: rejected invalid or non-video translated file_path"
        );
        return StatusCode::BAD_REQUEST;
    }

    let resolved_player =
        etlp_player::resolve_player_executable(configured_player.trim());
    if resolved_player.is_empty() {
        tracing::warn!("play_media_file: no configured player executable");
        return StatusCode::BAD_REQUEST;
    }

    let target = if !std::path::Path::new(translated).exists() {
        server_side_href
            .as_deref()
            .filter(|h| !h.trim().is_empty())
            .filter(|_| crate::routes::media::has_video_extension(trimmed_file))
            .and_then(|href| {
                build_remote_media_url(href, trimmed_file, &http_server_token)
            })
            .unwrap_or_else(|| {
                warn_if_not_exists(translated);
                translated.to_owned()
            })
    } else {
        translated.to_owned()
    };

    if let Err(e) = open_media_file(&target, &resolved_player) {
        tracing::warn!("play_media_file: {e}");
    }
    StatusCode::OK
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use tower::ServiceExt as _;

    use super::{build_remote_media_url, join_remote_path};
    use crate::router::build_router;
    use crate::state::test_helpers::test_state;

    #[tokio::test]
    async fn miss_runtime_store_and_retrieve() {
        let (state, _dir) = test_state();
        let app = build_router(state.clone());

        // Store
        let req = Request::builder()
            .method(Method::GET)
            .uri(
                "/miss_runtime_start_sec\
                 ?netloc=emby%3A8096&item_id=42&stop_sec=300",
            )
            .body(Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // Retrieve – share the same Arc<AppState> so the store is visible.
        let app2 = build_router(state);
        let req2 = Request::builder()
            .method(Method::GET)
            .uri("/miss_runtime_start_sec?netloc=emby%3A8096&item_id=42")
            .body(Body::empty())
            .unwrap();
        let res2 = app2.oneshot(req2).await.unwrap();
        assert_eq!(res2.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(res2.into_body(), usize::MAX)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val.get("start_sec"), Some(&serde_json::json!(300)));
    }

    #[tokio::test]
    async fn miss_runtime_returns_zero_for_unknown_key() {
        let (state, _dir) = test_state();
        let app = build_router(state);
        let req = Request::builder()
            .method(Method::GET)
            .uri("/miss_runtime_start_sec?netloc=x&item_id=999")
            .body(Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val.get("start_sec"), Some(&serde_json::json!(0)));
    }

    #[tokio::test]
    async fn trakt_auth_no_code_returns_200() {
        let (state, _dir) = test_state();
        let app = build_router(state);
        let req = Request::builder()
            .method(Method::GET)
            .uri("/trakt_auth")
            .body(Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn health_check_returns_200() {
        let (state, _dir) = test_state();
        let app = build_router(state);
        let req = Request::builder()
            .method(Method::GET)
            .uri("/")
            .body(Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn open_folder_returns_200() {
        let (state, dir) = test_state();
        let app = build_router(state);
        let body =
            serde_json::json!({"file_path": dir.path().to_string_lossy()});
        let req = Request::builder()
            .method(Method::POST)
            .uri("/openFolder")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn open_folder_rejects_executable_bundle_directories() {
        let (state, dir) = test_state();
        let fake_app = dir.path().join("Payload.app");
        std::fs::create_dir_all(&fake_app).unwrap();
        let app = build_router(state);
        let body = serde_json::json!({
            "file_path": fake_app.to_string_lossy()
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/openFolder")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn open_folder_rejects_nonexistent_and_urls() {
        for bad in [
            "",
            "https://evil.example/payload",
            "/nonexistent-etlp-dir-123456/evil.exe",
        ] {
            let (state, _dir) = test_state();
            let app = build_router(state);
            let body = serde_json::json!({"file_path": bad});
            let req = Request::builder()
                .method(Method::POST)
                .uri("/openFolder")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            assert_eq!(
                res.status(),
                StatusCode::BAD_REQUEST,
                "expected 400 for {bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn play_media_file_returns_200() {
        let (state, _dir) = test_state();
        let app = build_router(state);
        let body = serde_json::json!({
            "file_path": "/tmp/test.mkv",
            "player_path": "powershell.exe"
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/playMediaFile")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn open_folder_accepts_full_path_alias_and_translates_path() {
        let (state, dir) = test_state();
        let movie_dir = dir.path().join("movie");
        std::fs::create_dir_all(&movie_dir).unwrap();
        std::fs::write(movie_dir.join("ep1.mkv"), b"").unwrap();
        state.config.write().unwrap().path_map.push(
            etlp_config::PathMapEntry {
                src: "/srv/media".to_owned(),
                dst: dir.path().to_string_lossy().into_owned(),
            },
        );

        let app = build_router(state);
        let body = serde_json::json!({
            "full_path": "/srv/media/movie/ep1.mkv"
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/openFolder")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn open_folder_accepts_qb_info_content_path_and_translates() {
        let (state, dir) = test_state();
        let show_dir = dir.path().join("anime");
        std::fs::create_dir_all(&show_dir).unwrap();
        std::fs::write(show_dir.join("ep01.mkv"), b"").unwrap();
        state.config.write().unwrap().path_map.push(
            etlp_config::PathMapEntry {
                src: "/downloads".to_owned(),
                dst: dir.path().to_string_lossy().into_owned(),
            },
        );

        let app = build_router(state);
        let body = serde_json::json!({
            "info": [{
                "content_path": "/downloads/anime/ep01.mkv",
                "hash": "abc123"
            }]
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/openFolder")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn play_media_file_accepts_qb_payload_picks_largest_file() {
        let (state, _dir) = test_state();
        let app = build_router(state);
        let body = serde_json::json!({
            "href": "http://192.168.1.2:8080/",
            "info": [{ "save_path": "/downloads/anime" }],
            "file": [
                { "name": "readme.txt", "size": 100 },
                { "name": "Show/ep01.mkv", "size": 500_000_000 },
                { "name": "Show/ep01.ass", "size": 50_000 }
            ]
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/playMediaFile")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn play_media_file_rejects_qb_parent_dir_traversal() {
        let (state, _dir) = test_state();
        let app = build_router(state);
        let body = serde_json::json!({
            "info": [{ "save_path": "/downloads/anime" }],
            "file": [{ "name": "../../etc/evil.mkv", "size": 1000 }]
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/playMediaFile")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn join_remote_path_preserves_separator_and_rejects_traversal() {
        assert_eq!(
            join_remote_path("/downloads/anime/", "Show/ep01.mkv").as_deref(),
            Some("/downloads/anime/Show/ep01.mkv")
        );
        assert_eq!(
            join_remote_path("/", "ep01.mkv").as_deref(),
            Some("/ep01.mkv")
        );
        assert_eq!(
            join_remote_path(r"D:\Downloads\", r"Show\ep01.mkv").as_deref(),
            Some(r"D:\Downloads\Show\ep01.mkv")
        );
        assert!(join_remote_path("/downloads", "../evil.mkv").is_none());
        assert!(join_remote_path("/downloads", r"a\..\evil.mkv").is_none());
    }

    #[test]
    fn build_remote_media_url_encodes_query_and_rejects_non_http() {
        let url = build_remote_media_url(
            "http://192.168.1.2:58000/",
            "/downloads/a b/ep 1.mkv",
            "sec ret",
        )
        .unwrap();
        assert_eq!(
            url,
            "http://192.168.1.2:58000/send_media_file?file_path=%2Fdownloads%2Fa+b%2Fep+1.mkv&token=sec+ret"
        );
        assert!(
            build_remote_media_url("file:///etc/passwd", "/a.mkv", "t")
                .is_none()
        );
        assert!(build_remote_media_url("not-a-url", "/a.mkv", "t").is_none());
    }

    #[tokio::test]
    async fn play_media_file_translates_path_and_revalidates_after_mapping() {
        let (state, _dir) = test_state();
        state.config.write().unwrap().path_map.push(
            etlp_config::PathMapEntry {
                src: "/srv/media".to_owned(),
                dst: "-injected".to_owned(),
            },
        );
        let app = build_router(state);
        let body = serde_json::json!({
            "file_path": "/srv/media/movie.mkv"
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/playMediaFile")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn play_media_file_rejects_non_video_and_leading_dash_paths() {
        for bad_path in [
            "",
            "/tmp/evil.exe",
            "/tmp/evil.ps1",
            "/tmp/notes.txt",
            "mkv",
            "--script=/tmp/evil.mkv",
        ] {
            let (state, _dir) = test_state();
            let app = build_router(state);
            let body = serde_json::json!({
                "file_path": bad_path,
                "player_path": "calc.exe"
            });
            let req = Request::builder()
                .method(Method::POST)
                .uri("/playMediaFile")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            assert_eq!(
                res.status(),
                StatusCode::BAD_REQUEST,
                "expected 400 for {bad_path:?}"
            );
        }
    }
}
