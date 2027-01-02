//! Thin Emby/Jellyfin API client.
//!
//! Covers the endpoints used during playback, sync backfill, prefetch, and
//! timeline direct replay. Distinguishes Emby (`/emby/...` + `X-Emby-Token` /
//! optional client identity query params) from Jellyfin (no `/emby` prefix +
//! whitelisted `MediaBrowser ` `X-Emby-Authorization` header + token).

use std::fmt;

use etlp_core::{PlaybackData, Server};
use etlp_net::{HttpClient, NetError};

use crate::dto::{Item, ItemList, PlaybackInfo};
use crate::parse::{
    build_jellyfin_auth_header, extract_whitelisted_jellyfin_auth_header,
};

/// A lightweight Emby / Jellyfin client bound to one server + credentials.
#[derive(Clone)]
pub struct EmbyClient {
    http: HttpClient,
    server: Server,
    host: String,
    api_key: String,
    user_id: String,
    device_id: String,
    client_name: Option<String>,
    device_name: Option<String>,
    client_version: Option<String>,
    auth_header: Option<String>,
}

impl fmt::Debug for EmbyClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbyClient")
            .field("server", &self.server)
            .field("host", &self.host)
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
            .finish()
    }
}

impl EmbyClient {
    /// Create an Emby client. `host` should be the server origin (the Python
    /// code strips any trailing `/web/index...`); a trailing slash is trimmed.
    #[must_use]
    pub fn new(
        http: HttpClient,
        host: impl Into<String>,
        api_key: impl Into<String>,
        user_id: impl Into<String>,
    ) -> Self {
        Self::for_server(http, Server::Emby, host, api_key, user_id)
    }

    /// Create a client bound to an explicit server kind (`Server::Emby` or
    /// `Server::Jellyfin`).
    #[must_use]
    pub fn for_server(
        http: HttpClient,
        server: Server,
        host: impl Into<String>,
        api_key: impl Into<String>,
        user_id: impl Into<String>,
    ) -> Self {
        let host = host.into().trim_end_matches('/').to_owned();
        Self {
            http,
            server,
            host,
            api_key: api_key.into(),
            user_id: user_id.into(),
            device_id: String::new(),
            client_name: None,
            device_name: None,
            client_version: None,
            auth_header: None,
        }
    }

    /// Build a client from an active [`PlaybackData`] context, preserving
    /// server kind (Emby vs Jellyfin), device/client identity, and whitelisted
    /// Jellyfin `MediaBrowser ` authorization header.
    #[must_use]
    pub fn from_playback_data(http: HttpClient, data: &PlaybackData) -> Self {
        let host = format!("{}://{}", data.scheme, data.netloc);
        let auth_header = if data.server == Server::Jellyfin {
            extract_whitelisted_jellyfin_auth_header(
                &data.headers,
                Some(&data.api_key),
            )
        } else {
            None
        };
        Self::for_server(http, data.server, host, &data.api_key, &data.user_id)
            .with_device_id(&data.device_id)
            .with_client_identity(
                data.client_name.clone(),
                data.device_name.clone(),
                data.client_version.clone(),
            )
            .with_auth_header(auth_header)
    }

    /// Attach the device identifier (`X-Emby-Device-Id` / `DeviceId`).
    #[must_use]
    pub fn with_device_id(mut self, device_id: impl Into<String>) -> Self {
        self.device_id = device_id.into().trim().to_owned();
        self
    }

    /// Attach optional client identity fields captured from the originating
    /// browser/bridge request (absent on plain userscript Emby requests).
    #[must_use]
    pub fn with_client_identity(
        mut self,
        client_name: Option<String>,
        device_name: Option<String>,
        client_version: Option<String>,
    ) -> Self {
        self.client_name = client_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.device_name = device_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.client_version = client_version
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self
    }

    /// Attach a pre-sanitized Jellyfin `MediaBrowser ` authorization header.
    #[must_use]
    pub fn with_auth_header(mut self, auth_header: Option<String>) -> Self {
        self.auth_header = auth_header
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self
    }

    fn url(&self, path: &str) -> String {
        match self.server {
            Server::Jellyfin => format!("{}/{path}", self.host),
            _ => format!("{}/emby/{path}", self.host),
        }
    }

    fn resolved_jellyfin_auth(&self) -> Option<String> {
        if self.server != Server::Jellyfin {
            return None;
        }
        if let Some(hdr) = &self.auth_header {
            return Some(hdr.clone());
        }
        if self.api_key.is_empty() {
            return None;
        }
        Some(build_jellyfin_auth_header(
            self.client_name.as_deref(),
            self.device_name.as_deref(),
            &self.device_id,
            self.client_version.as_deref(),
            &self.api_key,
        ))
    }

    fn append_auth_params<'a>(&'a self, params: &mut Vec<(&'a str, &'a str)>) {
        if !self.api_key.is_empty() {
            params.push(("X-Emby-Token", self.api_key.as_str()));
        }
        if self.server != Server::Jellyfin {
            if !self.device_id.is_empty() {
                params.push(("X-Emby-Device-Id", self.device_id.as_str()));
            }
            if let Some(client) = self.client_name.as_deref() {
                params.push(("X-Emby-Client", client));
            }
            if let Some(device) = self.device_name.as_deref() {
                params.push(("X-Emby-Device-Name", device));
            }
            if let Some(version) = self.client_version.as_deref() {
                params.push(("X-Emby-Client-Version", version));
            }
        }
    }

    /// `GET Items/{item_id}/PlaybackInfo` — fetch the (possibly backfilled)
    /// media sources for an item.
    pub async fn playback_info(
        &self,
        item_id: &str,
    ) -> Result<PlaybackInfo, NetError> {
        let url = self.url(&format!("Items/{item_id}/PlaybackInfo"));
        let mut params = Vec::new();
        self.append_auth_params(&mut params);
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        self.http
            .get_json_with_headers(&url, &params, &headers)
            .await
    }

    /// `POST Items/{item_id}/PlaybackInfo` with a valid JSON body and `UserId`
    /// — required by Jellyfin, standard Emby, and hardened portals (such as
    /// `emby-server-web` `bridge:etlp`) for live direct playback resolution.
    pub async fn post_playback_info(
        &self,
        item_id: &str,
    ) -> Result<PlaybackInfo, NetError> {
        let url = self.url(&format!("Items/{item_id}/PlaybackInfo"));
        let mut params = Vec::new();
        if !self.user_id.is_empty() {
            params.push(("UserId", self.user_id.as_str()));
        }
        self.append_auth_params(&mut params);
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        let body = serde_json::json!({
            "UserId": self.user_id,
            "AutoOpenLiveStream": false,
            "IsPlayback": true,
        });
        self.http
            .post_json_decode_with_headers(&url, &params, &headers, &body)
            .await
    }

    /// `GET System/Info/Public` — lightweight public endpoint returning the
    /// server's live version string (e.g. `"4.8.10.0"`). Used by Emby direct
    /// replay so static stream URL naming (`original.<ext>` vs `stream.<ext>`)
    /// stays accurate even after a server upgrade across `4.8.0.40`.
    pub async fn public_server_version(
        &self,
    ) -> Result<Option<String>, NetError> {
        #[derive(serde::Deserialize)]
        struct PublicSystemInfo {
            #[serde(rename = "Version", default)]
            version: Option<String>,
        }
        let url = self.url("System/Info/Public");
        let info: PublicSystemInfo = self.http.get_json(&url, &[]).await?;
        Ok(info
            .version
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty()))
    }

    /// `Shows/{show_id}/Episodes` — the episodes of a season.
    ///
    /// Mirrors `list_episodes`: `show_id` is the season id (falling back to the
    /// series id when the season is unknown), and `season_id` is passed as a
    /// query filter only when it is known.
    /// When `include_alternate` is `true` the `AlternateMediaSources` field is
    /// requested, making the server collapse every version of an episode into a
    /// single item (parse with [`crate::alternate::assemble_episodes_alt`]).
    /// When `false` the legacy shape (one item per version) is returned.
    pub async fn episodes(
        &self,
        show_id: &str,
        season_id: Option<&str>,
        include_alternate: bool,
    ) -> Result<ItemList, NetError> {
        let url = self.url(&format!("Shows/{show_id}/Episodes"));
        let fields = if include_alternate {
            "MediaSources,AlternateMediaSources,Path,ProviderIds,Chapters"
        } else {
            "MediaSources,Path,ProviderIds,Chapters"
        };
        let mut params = vec![("Fields", fields)];
        self.append_auth_params(&mut params);
        if let Some(season_id) = season_id {
            params.push(("SeasonId", season_id));
        }
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        self.http
            .get_json_with_headers(&url, &params, &headers)
            .await
    }

    /// `Shows/{show_id}/Episodes` for timeline direct replay: requests both
    /// full media-source metadata and per-user `UserData` (`Played`,
    /// `PlaybackPositionTicks`) in a single query.
    pub async fn episodes_for_replay(
        &self,
        show_id: &str,
        season_id: Option<&str>,
        include_alternate: bool,
    ) -> Result<ItemList, NetError> {
        let url = self.url(&format!("Shows/{show_id}/Episodes"));
        let fields = if include_alternate {
            "MediaSources,AlternateMediaSources,Path,OriginalTitle,Genres,ProviderIds,PremiereDate,Chapters,UserData"
        } else {
            "MediaSources,Path,OriginalTitle,Genres,ProviderIds,PremiereDate,Chapters,UserData"
        };
        let mut params = vec![("Fields", fields)];
        if !self.user_id.is_empty() {
            params.push(("UserId", self.user_id.as_str()));
        }
        self.append_auth_params(&mut params);
        if let Some(season_id) = season_id {
            params.push(("SeasonId", season_id));
        }
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        self.http
            .get_json_with_headers(&url, &params, &headers)
            .await
    }

    /// `Shows/{show_id}/Episodes` with per-user watched status.
    ///
    /// Like [`Self::episodes`] but bound to the client's `user_id` and requesting
    /// the `UserData` field, so each returned item carries its `played` flag.
    /// Used to backfill earlier episodes the user already watched in the
    /// media-server client before third-party sync was enabled.
    pub async fn episodes_with_status(
        &self,
        show_id: &str,
        season_id: Option<&str>,
    ) -> Result<ItemList, NetError> {
        let url = self.url(&format!("Shows/{show_id}/Episodes"));
        let mut params = vec![
            ("Fields", "ProviderIds,PremiereDate,UserData"),
            ("UserId", self.user_id.as_str()),
        ];
        self.append_auth_params(&mut params);
        if let Some(season_id) = season_id {
            params.push(("SeasonId", season_id));
        }
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        self.http
            .get_json_with_headers(&url, &params, &headers)
            .await
    }

    /// `Users/{user_id}/Items/{item_id}` — fetch a single item's metadata.
    pub async fn item(&self, item_id: &str) -> Result<Item, NetError> {
        let url = self.url(&format!("Users/{}/Items/{item_id}", self.user_id));
        let mut params = vec![("Fields", "ProviderIds,PremiereDate,Chapters")];
        self.append_auth_params(&mut params);
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        self.http
            .get_json_with_headers(&url, &params, &headers)
            .await
    }

    /// `Users/{user_id}/Items/{item_id}` with the full field set required for
    /// timeline direct replay (`Path,MediaSources,OriginalTitle,Genres,ProviderIds,PremiereDate,Chapters,UserData`).
    pub async fn item_full(&self, item_id: &str) -> Result<Item, NetError> {
        let url = self.url(&format!("Users/{}/Items/{item_id}", self.user_id));
        let mut params = vec![(
            "Fields",
            "Path,MediaSources,OriginalTitle,Genres,ProviderIds,PremiereDate,Chapters,UserData",
        )];
        self.append_auth_params(&mut params);
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        self.http
            .get_json_with_headers(&url, &params, &headers)
            .await
    }

    /// Build the direct-stream URL for an item.
    ///
    /// `container` defaults to `"mkv"` when absent. If `media_source_id` is
    /// provided, it is appended as `MediaSourceId=`.
    #[must_use]
    pub fn stream_url_for_item(
        &self,
        item_id: &str,
        container: Option<&str>,
        media_source_id: Option<&str>,
    ) -> String {
        let ext = container.unwrap_or("mkv");
        let prefix = match self.server {
            Server::Jellyfin => "",
            _ => "/emby",
        };
        let base = format!(
            "{}{prefix}/Videos/{item_id}/stream.{ext}?api_key={}&Static=true",
            self.host, self.api_key
        );
        match media_source_id {
            Some(id) if !id.is_empty() => format!("{base}&MediaSourceId={id}"),
            _ => base,
        }
    }

    /// `Users/{user_id}/Items/Resume` — the "continue watching" list.
    pub async fn resume_items(&self) -> Result<ItemList, NetError> {
        let url = self.url(&format!("Users/{}/Items/Resume", self.user_id));
        let mut params = vec![
            ("Fields", "MediaStreams,PremiereDate,Path"),
            ("MediaTypes", "Video"),
            ("Limit", "12"),
        ];
        self.append_auth_params(&mut params);
        let jf_auth = self.resolved_jellyfin_auth();
        let headers: Vec<(&str, &str)> = jf_auth
            .as_deref()
            .map(|v| vec![("X-Emby-Authorization", v)])
            .unwrap_or_default();
        self.http
            .get_json_with_headers(&url, &params, &headers)
            .await
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn playback_info_parses_media_sources() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emby/Items/55/PlaybackInfo"))
            .and(query_param("X-Emby-Token", "KEY"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps-1",
                    "MediaSources": [
                        {"Id": "src1", "Name": "v1", "Path": "/m/a.mkv",
                         "RunTimeTicks": 12_000_000_000_i64}
                    ]
                }),
            ))
            .mount(&server)
            .await;

        let http = HttpClient::new().expect("client");
        let client = EmbyClient::new(http, server.uri(), "KEY", "U");
        let info = client.playback_info("55").await.expect("playback_info");
        assert_eq!(info.play_session_id.as_deref(), Some("ps-1"));
        assert_eq!(info.media_sources.len(), 1);
        let src = info.media_sources.first().expect("one source");
        assert_eq!(src.id, "src1");
        assert_eq!(src.run_time_ticks, Some(12_000_000_000));
    }

    #[tokio::test]
    async fn resume_items_parses_list() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emby/Users/U/Items/Resume"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Items": [
                        {"Id": "1", "Name": "Ep1", "Path": "/m/s01e01.mkv",
                         "IndexNumber": 1, "ParentIndexNumber": 1}
                    ]
                }),
            ))
            .mount(&server)
            .await;

        let http = HttpClient::new().expect("client");
        let client = EmbyClient::new(http, server.uri(), "KEY", "U");
        let list = client.resume_items().await.expect("resume");
        assert_eq!(list.items.len(), 1);
        let item = list.items.first().expect("one item");
        assert_eq!(item.id, "1");
        assert_eq!(item.index_number, Some(1));
    }

    #[tokio::test]
    async fn item_parses_provider_ids() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emby/Users/U/Items/900"))
            .and(query_param("X-Emby-Token", "KEY"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "900",
                    "Type": "Series",
                    "PremiereDate": "2011-04-17T00:00:00.0000000Z",
                    "ProviderIds": { "Tvdb": "121361", "Tmdb": "1399" }
                }),
            ))
            .mount(&server)
            .await;

        let http = HttpClient::new().expect("client");
        let client = EmbyClient::new(http, server.uri(), "KEY", "U");
        let item = client.item("900").await.expect("item");
        assert_eq!(
            item.provider_ids.get("Tvdb").map(String::as_str),
            Some("121361")
        );
        assert_eq!(
            item.provider_ids.get("Tmdb").map(String::as_str),
            Some("1399")
        );
        assert_eq!(
            item.premiere_date.as_deref(),
            Some("2011-04-17T00:00:00.0000000Z")
        );
    }

    #[tokio::test]
    async fn episodes_and_item_request_chapters_field() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emby/Shows/S1/Episodes"))
            .and(query_param(
                "Fields",
                "MediaSources,AlternateMediaSources,Path,ProviderIds,Chapters",
            ))
            .and(query_param("X-Emby-Token", "KEY"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Items": [{
                        "Id": "E1",
                        "Chapters": [
                            { "Name": "Intro Start", "MarkerType": "IntroStart", "StartPositionTicks": 900_000_000 }
                        ]
                    }]
                }),
            ))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/emby/Shows/S2/Episodes"))
            .and(query_param(
                "Fields",
                "MediaSources,Path,ProviderIds,Chapters",
            ))
            .and(query_param("X-Emby-Token", "KEY"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "Items": [] })),
            )
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/emby/Users/U/Items/E1"))
            .and(query_param("Fields", "ProviderIds,PremiereDate,Chapters"))
            .and(query_param("X-Emby-Token", "KEY"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "E1",
                    "Chapters": [
                        { "Name": "Credits", "MarkerType": "CreditsStart", "StartPositionTicks": 12_000_000_000_i64 }
                    ]
                }),
            ))
            .mount(&server)
            .await;

        let http = HttpClient::new().expect("client");
        let client = EmbyClient::new(http, server.uri(), "KEY", "U");

        let alt = client.episodes("S1", None, true).await.expect("alt");
        assert_eq!(alt.items.len(), 1);
        assert_eq!(alt.items.first().map(|i| i.chapters.len()), Some(1));

        let plain = client.episodes("S2", None, false).await.expect("plain");
        assert!(plain.items.is_empty());

        let item = client.item("E1").await.expect("item");
        assert_eq!(item.chapters.len(), 1);
    }

    #[test]
    fn host_trailing_slash_trimmed() {
        let http = HttpClient::new().expect("client");
        let client = EmbyClient::new(http, http_host(), "K", "U");
        assert_eq!(client.url("Items/1"), "https://h/emby/Items/1");
    }

    fn http_host() -> String {
        "https://h/".to_owned()
    }

    #[tokio::test]
    async fn jellyfin_client_uses_no_emby_prefix_and_sends_mediabrowser_auth() {
        use wiremock::matchers::{body_partial_json, header_exists};

        let server = MockServer::start().await;
        let auth = "MediaBrowser Client=\"Jellyfin Web\", Device=\"Chrome\", DeviceId=\"dev-1\", Version=\"10.9\", Token=\"JF_KEY\"";

        Mock::given(method("GET"))
            .and(path("/Users/U1/Items/42"))
            .and(query_param(
                "Fields",
                "Path,MediaSources,OriginalTitle,Genres,ProviderIds,PremiereDate,Chapters,UserData",
            ))
            .and(header_exists("x-emby-authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "Id": "42",
                    "Name": "Ep 1",
                    "UserData": { "Played": false, "PlaybackPositionTicks": 600_000_000_i64 }
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/Items/42/PlaybackInfo"))
            .and(query_param("UserId", "U1"))
            .and(header_exists("x-emby-authorization"))
            .and(body_partial_json(serde_json::json!({
                "UserId": "U1",
                "AutoOpenLiveStream": false,
                "IsPlayback": true
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps-jf",
                    "MediaSources": [{ "Id": "ms1", "Path": "/media/ep1.mkv" }]
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let http = HttpClient::new().expect("client");
        let client = EmbyClient::for_server(
            http,
            Server::Jellyfin,
            server.uri(),
            "JF_KEY",
            "U1",
        )
        .with_device_id("dev-1")
        .with_auth_header(Some(auth.to_owned()));

        let dbg = format!("{client:?}");
        assert!(!dbg.contains("JF_KEY"));
        assert!(!dbg.contains("U1"));

        let item = client.item_full("42").await.expect("item_full");
        assert_eq!(
            item.user_data.as_ref().map(|u| u.playback_position_ticks),
            Some(600_000_000)
        );
        let pb = client
            .post_playback_info("42")
            .await
            .expect("post_playback_info");
        assert_eq!(pb.play_session_id.as_deref(), Some("ps-jf"));
        assert_eq!(pb.media_sources.len(), 1);

        let reqs = server.received_requests().await.expect("reqs");
        assert_eq!(reqs.len(), 2);
        for req in reqs {
            let hdr = req
                .headers
                .get("x-emby-authorization")
                .and_then(|v| v.to_str().ok());
            assert_eq!(hdr, Some(auth));
        }
    }

    #[tokio::test]
    async fn emby_companion_token_forwards_optional_client_identity_or_omits_when_absent()
     {
        use wiremock::matchers::body_partial_json;

        let server = MockServer::start().await;
        // 1. Companion portal request WITH optional client identity.
        Mock::given(method("POST"))
            .and(path("/emby/Items/10/PlaybackInfo"))
            .and(query_param("UserId", "U1"))
            .and(query_param("X-Emby-Token", "bridge:etlp:abc"))
            .and(query_param("X-Emby-Device-Id", "dev-bridge"))
            .and(query_param("X-Emby-Client", "Emby Web"))
            .and(query_param("X-Emby-Device-Name", "Chrome"))
            .and(query_param("X-Emby-Client-Version", "4.9.0"))
            .and(body_partial_json(serde_json::json!({ "UserId": "U1" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps-bridge",
                    "MediaSources": [{ "Id": "ms-b", "Path": "/m/b.mkv" }]
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let http = HttpClient::new().expect("client");
        let with_id = EmbyClient::for_server(
            http.clone(),
            Server::Emby,
            server.uri(),
            "bridge:etlp:abc",
            "U1",
        )
        .with_device_id("dev-bridge")
        .with_client_identity(
            Some("Emby Web".to_owned()),
            Some("Chrome".to_owned()),
            Some("4.9.0".to_owned()),
        );
        let pb1 = with_id.post_playback_info("10").await.expect("bridge pb");
        assert_eq!(pb1.play_session_id.as_deref(), Some("ps-bridge"));

        // 2. Standard userscript request WITHOUT optional client identity.
        Mock::given(method("POST"))
            .and(path("/emby/Items/11/PlaybackInfo"))
            .and(query_param("UserId", "U1"))
            .and(query_param("X-Emby-Token", "PLAIN_KEY"))
            .and(query_param("X-Emby-Device-Id", "dev-plain"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "PlaySessionId": "ps-plain",
                    "MediaSources": [{ "Id": "ms-p", "Path": "/m/p.mkv" }]
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let plain = EmbyClient::for_server(
            http,
            Server::Emby,
            server.uri(),
            "PLAIN_KEY",
            "U1",
        )
        .with_device_id("dev-plain");
        let pb2 = plain.post_playback_info("11").await.expect("plain pb");
        assert_eq!(pb2.play_session_id.as_deref(), Some("ps-plain"));
    }
}
