//! Alternate-shape (`AlternateMediaSources`) episode assembly.
//!
//! Newer Emby servers, when asked for the `AlternateMediaSources` field, return
//! one item per episode whose `MediaSources` array lists *every* version, each
//! carrying its own `ItemId`. This is a different shape from the legacy list
//! (one item per version) handled by [`crate::list_episodes`]; the two are kept
//! deliberately separate so a change to one cannot silently break the other.
//!
//! Assembly here is a per-episode *source selection* — pick the active version
//! for the current episode and a consistent version elsewhere — after which the
//! one-version-per-episode items flow through the shared
//! [`finalize_playlist`](crate::list_episodes::finalize_playlist) tail.

use etlp_config::PlaylistVersionSelection;
use etlp_core::PlaybackData;
use regex::{Regex, RegexBuilder};
use tracing::debug;

use crate::dto::{Item, MediaSource};
use crate::list_episodes::{ListContext, finalize_playlist};
use crate::prefer::paths_equal_case_insensitive;
use crate::version::{find_preferred_index, has_effective_version_prefer};
use crate::version_filter::{
    build_episode_template_regex, extract_filter_tokens, paths_equal, stem,
};

/// The final path component, splitting on both separators.
fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The version-discriminating label of a source, lowercased for matching.
///
/// Prefers the source `Name` (the release label, e.g. `"WEB-DL.LINETV"`) and
/// falls back to the file basename when the server sends no name.
fn version_label(source: &MediaSource) -> String {
    if source.name.is_empty() {
        basename(&source.path).to_lowercase()
    } else {
        source.name.to_lowercase()
    }
}

/// Build a season/episode-parameterized regex from the currently playing source
/// (trying its file stem first, then its release label) so sibling episodes can
/// follow the exact version the user selected even when names include `SxxExx`.
fn build_alt_template_regex(
    parent_index: Option<i64>,
    index: Option<i64>,
    source_path: &str,
    source_name: &str,
) -> Option<Regex> {
    let path_stem = stem(source_path);
    let candidates: [&str; 2] = [path_stem, source_name];
    for text in candidates {
        if text.is_empty() {
            continue;
        }
        if let Some(pattern) =
            build_episode_template_regex(text, parent_index, index)
            && let Ok(re) =
                RegexBuilder::new(&pattern).case_insensitive(true).build()
            && re.is_match(text)
        {
            return Some(re);
        }
    }
    None
}

/// Whether `source` matches the episode template regex by its file stem or name.
fn source_matches_template(source: &MediaSource, re: &Regex) -> bool {
    let path_stem = stem(&source.path);
    (!path_stem.is_empty() && re.is_match(path_stem))
        || (!source.name.is_empty() && re.is_match(&source.name))
}

/// Whether `source` matches all fingerprint tokens (checking its path first,
/// then its release label).
fn source_matches_tokens(source: &MediaSource, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    let path_lower = source.path.to_lowercase();
    if !path_lower.is_empty()
        && tokens.iter().all(|t| path_lower.contains(t.as_str()))
    {
        return true;
    }
    let name_lower = source.name.to_lowercase();
    !name_lower.is_empty()
        && tokens.iter().all(|t| name_lower.contains(t.as_str()))
}

/// Pick the one source to play for a single episode.
///
/// Selection order:
/// 1. Currently playing source (matched by id or path).
/// 2. Season/episode template derived from the active source (unique match).
/// 3. `[playlist] version_filter` fingerprint tokens derived from the active
///    source (unique match).
/// 4. Active version's label (unique match against candidate version label /
///    file basename so a generic label like `"1080p"` shared by multiple
///    candidates does not shadow `version_prefer`).
/// 5. `preference` keywords (`dev.version_prefer`), falling back to index 0.
///
/// Returns `None` only for an episode with no source.
#[allow(clippy::too_many_arguments)]
fn pick_alt_source<'a>(
    item: &'a Item,
    current_source_id: &str,
    current_path: &str,
    template_re: Option<&Regex>,
    filter_tokens: &[String],
    current_label: Option<&str>,
    preference: &[String],
) -> Option<&'a MediaSource> {
    if !current_source_id.is_empty()
        && let Some(found) = item
            .media_sources
            .iter()
            .find(|s| s.id == current_source_id)
    {
        return Some(found);
    }
    if !current_path.is_empty()
        && let Some(found) = item
            .media_sources
            .iter()
            .find(|s| paths_equal(&s.path, current_path))
            .or_else(|| {
                item.media_sources.iter().find(|s| {
                    paths_equal_case_insensitive(&s.path, current_path)
                })
            })
    {
        return Some(found);
    }
    if item.media_sources.is_empty() {
        return None;
    }
    if let Some(re) = template_re {
        let mut matched = item
            .media_sources
            .iter()
            .filter(|s| source_matches_template(s, re));
        if let Some(first) = matched.next()
            && matched.next().is_none()
        {
            return Some(first);
        }
    }
    if !filter_tokens.is_empty() {
        let mut matched = item
            .media_sources
            .iter()
            .filter(|s| source_matches_tokens(s, filter_tokens));
        if let Some(first) = matched.next()
            && matched.next().is_none()
        {
            return Some(first);
        }
    }
    let candidate_targets: Vec<[String; 2]> = item
        .media_sources
        .iter()
        .map(|s| [s.name.to_lowercase(), basename(&s.path).to_lowercase()])
        .collect();
    if let Some(label) = current_label.map(str::trim).filter(|l| !l.is_empty())
    {
        let needle = label.to_lowercase();
        let mut matched =
            candidate_targets.iter().enumerate().filter(|(_, targets)| {
                targets.iter().any(|t| !t.is_empty() && t.contains(&needle))
            });
        if let Some((idx, _)) = matched.next()
            && matched.next().is_none()
        {
            return item.media_sources.get(idx);
        }
    }
    let index =
        find_preferred_index(&candidate_targets, preference).unwrap_or(0);
    item.media_sources.get(index)
}

/// Project the chosen source onto a single-version item.
///
/// The shared per-episode builder expects one item to mean one version, so the
/// chosen source's own `ItemId` becomes the item id (addressing the right Emby
/// item — the played version stays in sync with the selection) and its media
/// path becomes the item path, while episode metadata (indices, name, provider
/// ids, series) is inherited from the parent item.
fn version_item(parent: &Item, source: &MediaSource) -> Item {
    let id = source
        .item_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&parent.id)
        .to_owned();
    Item {
        id,
        path: Some(source.path.clone()),
        media_sources: vec![source.clone()],
        ..parent.clone()
    }
}

/// Whether `items` carry the legacy one-item-per-version shape instead of the
/// collapsed alternate shape — detected when some episode (keyed by parent and
/// index number) appears more than once. A server that ignored the
/// `AlternateMediaSources` request returns this legacy shape, which the caller
/// must route to [`crate::list_episodes::assemble_episodes`] instead.
#[must_use]
pub fn looks_like_legacy_shape(items: &[Item]) -> bool {
    let mut seen: Vec<(Option<i64>, i64)> = Vec::new();
    for item in items {
        let Some(index) = item.index_number else {
            // Items with no index cannot be keyed; skip them for this signal.
            continue;
        };
        let key = (item.parent_index_number, index);
        if seen.contains(&key) {
            return true;
        }
        seen.push(key);
    }
    false
}

/// Assemble the playlist from the alternate (`AlternateMediaSources`) shape.
///
/// Each fetched item is already one episode whose `MediaSources` lists every
/// version. One source is selected per episode — the active version for the
/// current episode, the preferred version elsewhere — and the resulting
/// one-version-per-episode items are handed to the shared
/// [`finalize_playlist`] tail.
#[must_use]
pub fn assemble_episodes_alt(
    ctx: &ListContext,
    fetched: &[Item],
) -> Vec<PlaybackData> {
    let current_id = ctx.base.media_source_id.as_str();
    let current_path = ctx.base.file_path.as_str();
    let current_match: Option<(&Item, &MediaSource)> =
        fetched.iter().find_map(|item| {
            item.media_sources
                .iter()
                .find(|s| {
                    (!current_id.is_empty() && s.id == current_id)
                        || (!current_path.is_empty()
                            && (paths_equal(&s.path, current_path)
                                || paths_equal_case_insensitive(
                                    &s.path,
                                    current_path,
                                )))
                })
                .map(|s| (item, s))
        });

    let has_effective_prefer =
        has_effective_version_prefer(&ctx.config.version_prefer);
    let effective_mode = match ctx.config.playlist_version_selection {
        PlaylistVersionSelection::PreferOnly if !has_effective_prefer => {
            PlaylistVersionSelection::FollowWithPrefer
        }
        other => other,
    };

    let (template_re, filter_tokens, current_label, preference) =
        if effective_mode == PlaylistVersionSelection::PreferOnly {
            // PreferOnly anchors only the currently playing episode (handled by
            // `pick_alt_source` step 1) and selects every sibling episode
            // directly by `version_prefer`, skipping all current-episode
            // locking passes.
            (None, Vec::new(), None, ctx.config.version_prefer.clone())
        } else {
            let template_re = match current_match {
                Some((parent, src)) => build_alt_template_regex(
                    parent.parent_index_number,
                    parent.index_number,
                    &src.path,
                    &src.name,
                ),
                None if !current_path.is_empty() => build_alt_template_regex(
                    ctx.base.season_number,
                    ctx.base.index,
                    current_path,
                    "",
                ),
                None => None,
            };

            let filter_tokens: Vec<String> = match current_match {
                Some((_, src)) => {
                    let from_path = extract_filter_tokens(
                        &ctx.config.version_filter,
                        &src.path,
                    )
                    .unwrap_or_default();
                    if !from_path.is_empty() {
                        from_path
                    } else {
                        extract_filter_tokens(
                            &ctx.config.version_filter,
                            &src.name,
                        )
                        .unwrap_or_default()
                    }
                }
                None => extract_filter_tokens(
                    &ctx.config.version_filter,
                    current_path,
                )
                .unwrap_or_default(),
            };

            // The label of the version the user is watching takes priority when
            // it uniquely identifies a sibling source. In `FollowOnly`, keep
            // this current-version label and omit `version_prefer` fallback.
            let current_label =
                current_match.map(|(_, src)| version_label(src));
            let preference = if effective_mode
                == PlaylistVersionSelection::FollowWithPrefer
            {
                ctx.config.version_prefer.clone()
            } else {
                Vec::new()
            };
            (template_re, filter_tokens, current_label, preference)
        };

    let mut episodes: Vec<Item> = fetched
        .iter()
        .filter_map(|item| {
            let source = pick_alt_source(
                item,
                current_id,
                current_path,
                template_re.as_ref(),
                &filter_tokens,
                current_label.as_deref(),
                &preference,
            )?;
            Some(version_item(item, source))
        })
        .collect();
    if !ctx.playlist {
        episodes
            .sort_by_key(|item| (item.parent_index_number, item.index_number));
    }

    debug!(
        "assemble_episodes_alt: selected {} of {} fetched episodes \
         (mode={}, current_id={:?}, template_active={}, filter_tokens={:?}, preference={:?})",
        episodes.len(),
        fetched.len(),
        effective_mode.as_str(),
        current_id,
        template_re.is_some(),
        filter_tokens,
        preference
    );

    finalize_playlist(ctx, &episodes)
}

/// Pick the initial media source for `target_item` during timeline direct
/// replay, aligned with the active [`PlaylistVersionSelection`] strategy and
/// optional anchor from the recorded episode.
#[must_use]
pub fn select_replay_initial_source<'a>(
    target_item: &'a Item,
    same_as_recorded: bool,
    recorded_source_id: Option<&str>,
    recorded_anchor: Option<(&Item, &MediaSource)>,
    version_filter: &str,
    version_prefer: &[String],
    mode: PlaylistVersionSelection,
) -> Option<&'a MediaSource> {
    if target_item.media_sources.is_empty() {
        return None;
    }
    if same_as_recorded
        && let Some(anchor_id) =
            recorded_source_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(found) =
            target_item.media_sources.iter().find(|s| s.id == anchor_id)
    {
        return Some(found);
    }

    let has_effective_prefer = has_effective_version_prefer(version_prefer);
    let effective_mode = match mode {
        PlaylistVersionSelection::PreferOnly if !has_effective_prefer => {
            PlaylistVersionSelection::FollowWithPrefer
        }
        other => other,
    };

    if effective_mode == PlaylistVersionSelection::PreferOnly {
        return pick_alt_source(
            target_item,
            "",
            "",
            None,
            &[],
            None,
            version_prefer,
        );
    }

    let preference: &[String] =
        if effective_mode == PlaylistVersionSelection::FollowWithPrefer {
            version_prefer
        } else {
            &[]
        };

    if let Some((rec_item, rec_src)) = recorded_anchor {
        let template_re = build_alt_template_regex(
            rec_item.parent_index_number,
            rec_item.index_number,
            &rec_src.path,
            &rec_src.name,
        );
        let from_path = extract_filter_tokens(version_filter, &rec_src.path)
            .unwrap_or_default();
        let filter_tokens = if !from_path.is_empty() {
            from_path
        } else {
            extract_filter_tokens(version_filter, &rec_src.name)
                .unwrap_or_default()
        };
        let label = version_label(rec_src);
        pick_alt_source(
            target_item,
            "",
            "",
            template_re.as_ref(),
            &filter_tokens,
            Some(label.as_str()),
            preference,
        )
    } else if !preference.is_empty() {
        pick_alt_source(target_item, "", "", None, &[], None, preference)
    } else {
        target_item.media_sources.first()
    }
}

#[cfg(test)]
mod tests {
    use etlp_core::Server;

    use super::*;
    use crate::parse::EmbyParseConfig;

    /// One source in the alternate shape: id `mediasource_<item>` plus the
    /// matching `ItemId`, a release label and a media path carrying that label.
    fn source(item: &str, label: &str) -> MediaSource {
        MediaSource {
            id: format!("mediasource_{item}"),
            item_id: Some(item.to_owned()),
            name: label.to_owned(),
            path: format!("/mnt/media/S01E0x {label}.mkv"),
            run_time_ticks: Some(12_000_000_000),
            ..MediaSource::default()
        }
    }

    /// One collapsed episode with all its versions, ordered Baha/LINETV/CR.
    fn alt_episode(primary_item: &str, index: i64) -> Item {
        Item {
            id: primary_item.to_owned(),
            path: Some(format!("/mnt/strm/S01E0{index}.strm")),
            parent_index_number: Some(1),
            index_number: Some(index),
            media_sources: vec![
                source(&format!("{primary_item}0"), "WEB-DL.Baha"),
                source(&format!("{primary_item}1"), "WEB-DL.LINETV"),
                source(&format!("{primary_item}2"), "WEB-DL.CR"),
            ],
            ..Item::default()
        }
    }

    #[test]
    fn pick_alt_source_falls_back_to_path_when_id_mismatches() {
        let ep = alt_episode("29", 1);
        // ID doesn't match, but path matches with alternate separators
        let chosen = pick_alt_source(
            &ep,
            "mismatched_id",
            r"\mnt\media\S01E0x WEB-DL.LINETV.mkv",
            None,
            &[],
            None,
            &[],
        )
        .expect("a source");
        assert_eq!(chosen.id, "mediasource_291");
        assert_eq!(chosen.name, "WEB-DL.LINETV");
    }

    #[test]
    fn pick_alt_source_prefers_current_id() {
        let ep = alt_episode("29", 1);
        // Current selection is the LINETV source -> it wins over preference.
        let chosen =
            pick_alt_source(&ep, "mediasource_291", "", None, &[], None, &[])
                .expect("a source");
        assert_eq!(chosen.id, "mediasource_291");
        assert_eq!(chosen.name, "WEB-DL.LINETV");
    }

    #[test]
    fn pick_alt_source_falls_back_to_preference_label() {
        let ep = alt_episode("30", 2);
        // Not the current episode (no id match); preference points to LINETV.
        let preference = vec!["web-dl.linetv".to_owned()];
        let chosen = pick_alt_source(
            &ep,
            "mediasource_291",
            "",
            None,
            &[],
            None,
            &preference,
        )
        .expect("a source");
        assert_eq!(chosen.name, "WEB-DL.LINETV");
    }

    #[test]
    fn pick_alt_source_defaults_to_first_without_preference() {
        let ep = alt_episode("31", 3);
        let chosen = pick_alt_source(&ep, "absent", "", None, &[], None, &[])
            .expect("a source");
        assert_eq!(chosen.name, "WEB-DL.Baha");
    }

    #[test]
    fn version_item_addresses_the_versions_own_item() {
        let ep = alt_episode("29", 1);
        let src = ep.media_sources.get(1).expect("LINETV source, ItemId 291");
        let item = version_item(&ep, src);
        assert_eq!(item.id, "291", "must address the version's own item id");
        assert_eq!(item.path.as_deref(), Some(src.path.as_str()));
        assert_eq!(item.media_sources.len(), 1);
        // Episode metadata is inherited from the parent.
        assert_eq!(item.index_number, Some(1));
        assert_eq!(item.parent_index_number, Some(1));
    }

    fn base_playing(current_source_id: &str) -> PlaybackData {
        PlaybackData {
            server: Server::Emby,
            scheme: "https".into(),
            netloc: "h:8096".into(),
            api_key: "KEY".into(),
            device_id: "DEV".into(),
            play_session_id: "ps".into(),
            server_version: "4.9.5.0".into(),
            media_source_id: current_source_id.into(),
            ..PlaybackData::default()
        }
    }

    #[test]
    fn legacy_shape_detected_by_duplicate_episode_keys() {
        // Two items share key (1, 1) -> legacy one-item-per-version shape.
        let legacy = vec![
            Item {
                id: "a".into(),
                parent_index_number: Some(1),
                index_number: Some(1),
                ..Item::default()
            },
            Item {
                id: "b".into(),
                parent_index_number: Some(1),
                index_number: Some(1),
                ..Item::default()
            },
        ];
        assert!(looks_like_legacy_shape(&legacy));
        // The collapsed alternate shape has one item per episode.
        let collapsed = vec![alt_episode("29", 1), alt_episode("30", 2)];
        assert!(!looks_like_legacy_shape(&collapsed));
    }

    #[test]
    fn assemble_keeps_selected_version_and_stays_consistent() {
        // Watching episode 1's LINETV version (item 291). The playlist must
        // pin episode 1 to that exact version and pick LINETV for episode 2.
        let cfg = EmbyParseConfig::default();
        let played = base_playing("mediasource_291");
        let ctx = ListContext {
            base: &played,
            episodes_info: &[],
            season_id: "s1",
            playlist: false,
            config: &cfg,
        };
        let fetched = vec![alt_episode("29", 1), alt_episode("30", 2)];
        let result = assemble_episodes_alt(&ctx, &fetched);

        assert_eq!(result.len(), 2);
        let ep1 = result.first().expect("ep1");
        assert_eq!(
            ep1.item_id, "291",
            "current episode keeps selected version"
        );
        assert_eq!(ep1.media_source_id, "mediasource_291");
        assert!(ep1.stream_url.contains("/emby/videos/291/"));

        let ep2 = result.get(1).expect("ep2");
        assert_eq!(
            ep2.item_id, "301",
            "next episode follows same LINETV release"
        );
        assert_eq!(ep2.media_source_id, "mediasource_301");
    }

    #[test]
    fn assemble_follows_selected_version_with_season_episode_names_over_prefer()
    {
        // Reproduces the exact real-world issue: MediaSource names include
        // S03Exx, user configured version_prefer for CHDWEB/MWeb, and manually
        // picked the plain WEB version on episode 3. Every episode that has the
        // plain WEB version must stay on it rather than falling back to prefer.
        let make_src = |id: &str, name: &str, ext: &str| MediaSource {
            id: format!("ms_{id}"),
            item_id: Some(id.to_owned()),
            name: name.to_owned(),
            path: format!("/Media-A/Show/Season 3/{name}.{ext}"),
            run_time_ticks: Some(12_000_000_000),
            ..MediaSource::default()
        };

        let ep1 = Item {
            id: "ep1".into(),
            parent_index_number: Some(3),
            index_number: Some(1),
            media_sources: vec![
                make_src(
                    "1_plain",
                    "魔鬼的计谋 - S03E01 - 1080p - WEB - x264",
                    "mp4",
                ),
                make_src(
                    "1_mweb",
                    "魔鬼的计谋 - S03E01 - 1080p - WEB-DL - x264 - DDP 5.1 - MWeb",
                    "mkv",
                ),
            ],
            ..Item::default()
        };
        // Episode 2 lacks the plain version -> should fall back to version_prefer.
        let ep2 = Item {
            id: "ep2".into(),
            parent_index_number: Some(3),
            index_number: Some(2),
            media_sources: vec![
                make_src(
                    "2_other",
                    "魔鬼的计谋 - S03E02 - 720p - WEB - x264",
                    "mkv",
                ),
                make_src(
                    "2_chd",
                    "魔鬼的计谋 - S03E02 - 1080p - WEB-DL - x264 - AAC 5.1 - CHDWEB",
                    "mkv",
                ),
            ],
            ..Item::default()
        };
        let ep3 = Item {
            id: "ep3".into(),
            parent_index_number: Some(3),
            index_number: Some(3),
            media_sources: vec![
                make_src(
                    "3_plain",
                    "魔鬼的计谋 - S03E03 - 1080p - WEB - x264",
                    "mkv",
                ),
                make_src(
                    "3_chd",
                    "魔鬼的计谋 - S03E03 - 1080p - WEB-DL - x264 - AAC 5.1 - CHDWEB",
                    "mkv",
                ),
            ],
            ..Item::default()
        };

        let cfg = EmbyParseConfig {
            version_prefer: vec!["CHDWEB".into(), "MWeb".into()],
            ..EmbyParseConfig::default()
        };
        let mut played = base_playing("ms_3_plain");
        played.file_path =
            "/Media-A/Show/Season 3/魔鬼的计谋 - S03E03 - 1080p - WEB - x264.mkv"
                .into();
        let ctx = ListContext {
            base: &played,
            episodes_info: &[],
            season_id: "s3",
            playlist: false,
            config: &cfg,
        };

        let result = assemble_episodes_alt(&ctx, &[ep1, ep2, ep3]);
        let ids: Vec<&str> =
            result.iter().map(|e| e.item_id.as_str()).collect();
        assert_eq!(ids, vec!["1_plain", "2_chd", "3_plain"]);
    }

    #[test]
    fn assemble_uses_fingerprint_when_template_misses_before_prefer() {
        // Episode 1 is `baha@adweb`, episode 2 renamed to `baha@newweb` (breaks
        // exact template match), while `CR` ranks higher in version_prefer.
        // Configured version_filter (`Baha|CR`) extracts `baha` and uniquely
        // matches `2_baha` before falling back to version_prefer.
        let make_src = |id: &str, name: &str| MediaSource {
            id: format!("ms_{id}"),
            item_id: Some(id.to_owned()),
            name: name.to_owned(),
            path: format!("/media/Show/{name}.mkv"),
            run_time_ticks: Some(12_000_000_000),
            ..MediaSource::default()
        };

        let ep1 = Item {
            id: "ep1".into(),
            parent_index_number: Some(1),
            index_number: Some(1),
            media_sources: vec![
                make_src("1_cr", "Show - S01E01 - 1080p - CR"),
                make_src("1_baha", "Show - S01E01 - 1080p - baha@adweb"),
            ],
            ..Item::default()
        };
        let ep2 = Item {
            id: "ep2".into(),
            parent_index_number: Some(1),
            index_number: Some(2),
            media_sources: vec![
                make_src("2_cr", "Show - S01E02 - 1080p - CR"),
                make_src("2_baha", "Show - S01E02 - 1080p - baha@newweb"),
            ],
            ..Item::default()
        };
        // Episode 3 has two Baha sources (ambiguous fingerprint) -> falls back to prefer.
        let ep3 = Item {
            id: "ep3".into(),
            parent_index_number: Some(1),
            index_number: Some(3),
            media_sources: vec![
                make_src("3_baha_v1", "Show - S01E03 - 1080p - baha@v1"),
                make_src("3_baha_v2", "Show - S01E03 - 1080p - baha@v2"),
                make_src("3_cr", "Show - S01E03 - 1080p - CR"),
            ],
            ..Item::default()
        };

        let cfg = EmbyParseConfig {
            version_filter: "Baha|CR".into(),
            version_prefer: vec!["CR".into()],
            ..EmbyParseConfig::default()
        };
        let mut played = base_playing("ms_1_baha");
        played.file_path =
            "/media/Show/Show - S01E01 - 1080p - baha@adweb.mkv".into();
        let ctx = ListContext {
            base: &played,
            episodes_info: &[],
            season_id: "s1",
            playlist: false,
            config: &cfg,
        };

        let result = assemble_episodes_alt(&ctx, &[ep1, ep2, ep3]);
        let ids: Vec<&str> =
            result.iter().map(|e| e.item_id.as_str()).collect();
        assert_eq!(ids, vec!["1_baha", "2_baha", "3_cr"]);
    }

    #[test]
    fn prefer_only_ep1_baha_switches_siblings_to_lolihouse_and_anchors_current()
    {
        let make_src = |id: &str, name: &str, file: &str| MediaSource {
            id: format!("ms_{id}"),
            item_id: Some(id.to_owned()),
            name: name.to_owned(),
            path: format!("/media/Show/{file}"),
            run_time_ticks: Some(12_000_000_000),
            ..MediaSource::default()
        };

        let ep1 = Item {
            id: "ep1".into(),
            parent_index_number: Some(1),
            index_number: Some(1),
            media_sources: vec![make_src(
                "1_baha",
                "1080p",
                "Show - S01E01 [Baha].mkv",
            )],
            ..Item::default()
        };
        let ep2 = Item {
            id: "ep2".into(),
            parent_index_number: Some(1),
            index_number: Some(2),
            media_sources: vec![
                make_src("2_baha", "1080p", "Show - S01E02 [Baha].mkv"),
                make_src("2_loli", "1080p", "[LoliHouse] Show - S01E02.mkv"),
            ],
            ..Item::default()
        };
        let ep3 = Item {
            id: "ep3".into(),
            parent_index_number: Some(1),
            index_number: Some(3),
            media_sources: vec![
                make_src("3_other", "720p", "Show - S01E03 [Other].mkv"),
                make_src("3_raw", "1080p", "Show - S01E03 [Raw].mkv"),
            ],
            ..Item::default()
        };

        let cfg = EmbyParseConfig {
            version_filter: "Baha|LoliHouse".into(),
            version_prefer: vec![" [LoliHouse] ".into(), "baha".into()],
            playlist_version_selection: PlaylistVersionSelection::PreferOnly,
            ..EmbyParseConfig::default()
        };
        let mut played = base_playing("ms_1_baha");
        played.file_path = "/media/Show/Show - S01E01 [Baha].mkv".into();
        let ctx = ListContext {
            base: &played,
            episodes_info: &[],
            season_id: "s1",
            playlist: false,
            config: &cfg,
        };

        let result = assemble_episodes_alt(&ctx, &[ep1, ep2, ep3]);
        let ids: Vec<&str> =
            result.iter().map(|e| e.item_id.as_str()).collect();
        // ep1 stays anchored on baha, ep2 picks [LoliHouse] from filename even
        // though MediaSource.Name is "1080p", ep3 has no match -> falls back to first.
        assert_eq!(ids, vec!["1_baha", "2_loli", "3_other"]);
    }

    #[test]
    fn prefer_only_middle_episode_picks_both_earlier_and_later_by_prefer() {
        let make_src = |id: &str, name: &str, file: &str| MediaSource {
            id: format!("ms_{id}"),
            item_id: Some(id.to_owned()),
            name: name.to_owned(),
            path: format!("/media/Show/{file}"),
            run_time_ticks: Some(12_000_000_000),
            ..MediaSource::default()
        };
        let ep = |idx: i64, prefix: &str| Item {
            id: format!("ep{idx}"),
            parent_index_number: Some(1),
            index_number: Some(idx),
            media_sources: vec![
                make_src(
                    &format!("{prefix}_baha"),
                    "Baha",
                    &format!("Show - S01E0{idx} [Baha].mkv"),
                ),
                make_src(
                    &format!("{prefix}_loli_1"),
                    "1080p",
                    &format!("[LoliHouse] Show - S01E0{idx} [v1].mkv"),
                ),
                make_src(
                    &format!("{prefix}_loli_2"),
                    "1080p",
                    &format!("[LoliHouse] Show - S01E0{idx} [v2].mkv"),
                ),
            ],
            ..Item::default()
        };

        let cfg = EmbyParseConfig {
            version_filter: "Baha|LoliHouse".into(),
            version_prefer: vec!["[LoliHouse]".into(), "baha".into()],
            playlist_version_selection: PlaylistVersionSelection::PreferOnly,
            ..EmbyParseConfig::default()
        };
        let mut played = base_playing("ms_2_baha");
        played.file_path = "/media/Show/Show - S01E02 [Baha].mkv".into();
        let ctx = ListContext {
            base: &played,
            episodes_info: &[],
            season_id: "s1",
            playlist: false,
            config: &cfg,
        };

        let fetched = vec![ep(1, "1"), ep(2, "2"), ep(3, "3")];
        let result = assemble_episodes_alt(&ctx, &fetched);
        let ids: Vec<&str> =
            result.iter().map(|e| e.item_id.as_str()).collect();
        // Both ep1 (earlier) and ep3 (later) pick first matching [LoliHouse] (tie-break),
        // while ep2 stays anchored on played baha.
        assert_eq!(ids, vec!["1_loli_1", "2_baha", "3_loli_1"]);
    }

    #[test]
    fn prefer_only_with_blank_rules_degrades_to_follow_current() {
        let make_src = |id: &str, name: &str| MediaSource {
            id: format!("ms_{id}"),
            item_id: Some(id.to_owned()),
            name: name.to_owned(),
            path: format!("/media/Show/{name}.mkv"),
            run_time_ticks: Some(12_000_000_000),
            ..MediaSource::default()
        };
        let ep1 = Item {
            id: "ep1".into(),
            parent_index_number: Some(1),
            index_number: Some(1),
            media_sources: vec![
                make_src("1_loli", "Show - S01E01 - LoliHouse"),
                make_src("1_baha", "Show - S01E01 - Baha"),
            ],
            ..Item::default()
        };
        let ep2 = Item {
            id: "ep2".into(),
            parent_index_number: Some(1),
            index_number: Some(2),
            media_sources: vec![
                make_src("2_loli", "Show - S01E02 - LoliHouse"),
                make_src("2_baha", "Show - S01E02 - Baha"),
            ],
            ..Item::default()
        };

        for blank_rules in [vec![], vec!["".into(), "   ".into()]] {
            let cfg = EmbyParseConfig {
                version_prefer: blank_rules,
                playlist_version_selection:
                    PlaylistVersionSelection::PreferOnly,
                ..EmbyParseConfig::default()
            };
            let mut played = base_playing("ms_1_baha");
            played.file_path = "/media/Show/Show - S01E01 - Baha.mkv".into();
            let ctx = ListContext {
                base: &played,
                episodes_info: &[],
                season_id: "s1",
                playlist: false,
                config: &cfg,
            };
            let result =
                assemble_episodes_alt(&ctx, &[ep1.clone(), ep2.clone()]);
            let ids: Vec<&str> =
                result.iter().map(|e| e.item_id.as_str()).collect();
            assert_eq!(ids, vec!["1_baha", "2_baha"]);
        }
    }

    #[test]
    fn follow_only_keeps_current_label_lock_but_skips_version_prefer_fallback()
    {
        let make_src = |id: &str, name: &str| MediaSource {
            id: format!("ms_{id}"),
            item_id: Some(id.to_owned()),
            name: name.to_owned(),
            path: format!("/media/Show/{id}.mkv"),
            run_time_ticks: Some(12_000_000_000),
            ..MediaSource::default()
        };
        let ep1 = Item {
            id: "ep1".into(),
            parent_index_number: Some(1),
            index_number: Some(1),
            media_sources: vec![
                make_src("1_first", "Other"),
                make_src("1_linetv", "WEB-DL.LINETV"),
            ],
            ..Item::default()
        };
        // ep2 has matching current version label `WEB-DL.LINETV` -> kept via current label!
        let ep2 = Item {
            id: "ep2".into(),
            parent_index_number: Some(1),
            index_number: Some(2),
            media_sources: vec![
                make_src("2_chd", "CHDWEB"),
                make_src("2_linetv", "WEB-DL.LINETV"),
            ],
            ..Item::default()
        };
        // ep3 lacks LINETV -> must NOT use version_prefer (`CHDWEB`), picks first (`3_raw`).
        let ep3 = Item {
            id: "ep3".into(),
            parent_index_number: Some(1),
            index_number: Some(3),
            media_sources: vec![
                make_src("3_raw", "Raw"),
                make_src("3_chd", "CHDWEB"),
            ],
            ..Item::default()
        };

        let cfg = EmbyParseConfig {
            version_prefer: vec!["CHDWEB".into()],
            playlist_version_selection: PlaylistVersionSelection::FollowOnly,
            ..EmbyParseConfig::default()
        };
        let played = base_playing("ms_1_linetv");
        let ctx = ListContext {
            base: &played,
            episodes_info: &[],
            season_id: "s1",
            playlist: false,
            config: &cfg,
        };
        let result = assemble_episodes_alt(&ctx, &[ep1, ep2, ep3]);
        let ids: Vec<&str> =
            result.iter().map(|e| e.item_id.as_str()).collect();
        assert_eq!(ids, vec!["1_linetv", "2_linetv", "3_raw"]);
    }

    #[test]
    fn custom_playlist_passes_through_all_items_without_truncation() {
        let ep_a = alt_episode("10", 5);
        let ep_b = alt_episode("20", 1);
        let cfg = EmbyParseConfig {
            version_prefer: vec!["LINETV".into()],
            playlist_version_selection: PlaylistVersionSelection::PreferOnly,
            ..EmbyParseConfig::default()
        };
        let played = base_playing("mediasource_100");
        let ctx = ListContext {
            base: &played,
            episodes_info: &[],
            season_id: "s1",
            playlist: true,
            config: &cfg,
        };
        let result = assemble_episodes_alt(&ctx, &[ep_a, ep_b]);
        assert_eq!(result.len(), 2);
        assert_eq!(result.first().expect("first").item_id, "100");
    }
}
