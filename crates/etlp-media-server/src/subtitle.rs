//! Subtitle track selection.
//!
//! Given all media streams and the subtitle index requested by the player
//! (`>0` selected, `-1` unspecified, `-3` playlist external-only probe),
//! decide the embedded subtitle index to force (`sub_inner_idx`, mpv `--sid`)
//! and/or the external subtitle stream to load.

use etlp_config::matching::cmp_priority_orders;
use etlp_core::ExternalSubtitle;

use crate::dto::MediaStream;

/// The resolved subtitle selection.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubtitleSelection {
    /// The (possibly updated) subtitle index.
    pub sub_index: i64,
    /// 1-based index of the embedded subtitle to force, or 0 for none.
    pub sub_inner_idx: i64,
    /// The chosen external subtitle stream, if any.
    pub selected: Option<MediaStream>,
}

/// Collect 1-based indices of every non-empty rule in `priority` matching
/// `lower_key` (case-insensitive against the already-lowercased key).
pub(crate) fn priority_orders_for_key(
    lower_key: &str,
    priority: &[String],
) -> Vec<usize> {
    priority
        .iter()
        .enumerate()
        .filter_map(|(i, tok)| {
            if tok.is_empty() {
                return None;
            }
            let lower_tok = tok.to_lowercase();
            lower_key.contains(lower_tok.as_str()).then_some(i + 1)
        })
        .collect()
}

/// Priority match sequence (1-based ascending, empty = no match) of a subtitle
/// by config rules.
fn orders_of(stream: &MediaStream, priority: &[String]) -> Vec<usize> {
    priority_orders_for_key(&stream.priority_key(), priority)
}

/// Pick the global index of the highest-priority stream among `candidates`
/// (each is `(global_index, stream)`), or `None` if none match a rule.
///
/// Ties on the highest-priority matched keyword are broken by comparing
/// subsequent matched keywords in `priority` order; a track with additional
/// matches beats one without, and exact ties preserve original stream order.
fn best_by_priority(
    candidates: &[(usize, &MediaStream)],
    priority: &[String],
) -> Option<usize> {
    candidates
        .iter()
        .filter_map(|(gi, s)| {
            let orders = orders_of(s, priority);
            if orders.is_empty() {
                None
            } else {
                Some((orders, *gi))
            }
        })
        .min_by(|(a, _), (b, _)| cmp_priority_orders(a, b))
        .map(|(_, gi)| gi)
}

/// Select subtitles. `sub_index` is the player-provided index, `priority` the
/// `dev.subtitle_priority` rule list.
#[must_use]
pub fn subtitle_checker(
    streams: &[MediaStream],
    sub_index: i64,
    mount_disk_mode: bool,
    priority: &[String],
) -> SubtitleSelection {
    let mut result = SubtitleSelection {
        sub_index,
        sub_inner_idx: 0,
        selected: None,
    };

    let subs: Vec<(usize, &MediaStream)> = streams
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_subtitle())
        .collect();
    let inner: Vec<(usize, &MediaStream)> = subs
        .iter()
        .filter(|(_, s)| !s.is_external)
        .copied()
        .collect();
    let external: Vec<(usize, &MediaStream)> = subs
        .iter()
        .filter(|(_, s)| s.is_external)
        .copied()
        .collect();

    // -1 with no external but some embedded: pick embedded by priority.
    if sub_index == -1
        && external.is_empty()
        && !inner.is_empty()
        && let Some(global) = best_by_priority(&inner, priority)
        && let Some(pos) = inner.iter().position(|(gi, _)| *gi == global)
    {
        result.sub_inner_idx = (pos + 1) as i64;
    }

    // Explicit selection.
    if sub_index > 0
        && let Ok(idx) = usize::try_from(sub_index)
        && let Some(stream) = streams.get(idx)
    {
        if stream.is_external {
            result.selected = if mount_disk_mode {
                None
            } else {
                Some(stream.clone())
            };
        } else if let Some(pos) = inner.iter().position(|(gi, _)| *gi == idx) {
            result.sub_inner_idx = (pos + 1) as i64;
        }
    }

    // -1 / -3 without disk mode: pick an external subtitle by priority.
    // For sibling-episode playlist probing (-3) on videos without embedded
    // subtitles, fall back to the first external subtitle when no priority
    // rule matches (e.g. default empty `subtitle_priority`).
    if (sub_index == -1 || sub_index == -3) && !mount_disk_mode {
        let picked = best_by_priority(&external, priority).or_else(|| {
            if sub_index == -3 && inner.is_empty() {
                external.first().map(|(gi, _)| *gi)
            } else {
                None
            }
        });
        if let Some(global) = picked {
            if let Some(stream) = streams.get(global) {
                result.selected = Some(stream.clone());
                result.sub_index = stream.index.unwrap_or(sub_index);
            }
        } else {
            result.selected = None;
        }
    }

    result
}

/// The Jellyfin subtitle path infix (`{uuid}/`) or empty for Emby.
pub(crate) fn jellyfin_sub_prefix(item_id: &str, is_emby: bool) -> String {
    if is_emby {
        return String::new();
    }
    let g = |r| item_id.get(r).unwrap_or("");
    format!(
        "{}-{}-{}-{}-{}/",
        g(0..8),
        g(8..12),
        g(12..16),
        g(16..20),
        item_id.get(20..).unwrap_or(""),
    )
}

/// Extract subtitle extension without leading dot from a file path when
/// `MediaStream.codec` is omitted by the server.
fn path_extension(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((head, ext)) if !head.is_empty() => ext,
        _ => "",
    }
}

/// Extract the file stem (basename without the final extension).
fn file_stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((head, _)) if !head.is_empty() => head,
        _ => name,
    }
}

/// Preferred human-readable subtitle title: non-empty Emby `Title` first
/// (preserving custom suffixes like `[简日]喵萌奶茶屋`), falling back to
/// non-empty `DisplayTitle`.
fn stream_display_title(stream: &MediaStream) -> Option<String> {
    stream
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let display = stream.display_title.trim();
            (!display.is_empty()).then_some(display)
        })
        .map(ToOwned::to_owned)
}

/// Non-empty subtitle language code from `MediaStream.language`.
fn stream_language(stream: &MediaStream) -> Option<String> {
    stream
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Extract a normalized suffix tag from a subtitle file path relative to its
/// video file stem (stripping leading `.`/`_`/`-`/spaces and lowercasing),
/// used to disambiguate identically named external subtitles across episodes.
pub(crate) fn extract_sub_file_tag(
    video_file_path: &str,
    sub_path: &str,
) -> Option<String> {
    let sub_stem = file_stem(sub_path);
    if sub_stem.is_empty() {
        return None;
    }
    let video_stem = file_stem(video_file_path);
    if !video_stem.is_empty() {
        let sub_lower = sub_stem.to_lowercase();
        let video_lower = video_stem.to_lowercase();
        if let Some(rest) = sub_lower.strip_prefix(&video_lower) {
            let trimmed = rest.trim_start_matches(['.', '_', '-', ' ']).trim();
            return (!trimmed.is_empty()).then(|| trimmed.to_owned());
        }
    }
    let (_, tail) = sub_stem.rsplit_once('.')?;
    let trimmed = tail.trim_start_matches(['.', '_', '-', ' ']).trim();
    (!trimmed.is_empty()).then(|| trimmed.to_lowercase())
}

/// Fingerprint of the initial episode's selected external subtitle, used to
/// follow the same subtitle track/fansub across sibling episodes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalSubAnchor {
    pub title: Option<String>,
    pub language: Option<String>,
    pub file_tag: Option<String>,
    pub relative_idx: usize,
}

impl ExternalSubAnchor {
    /// Extract an anchor from the `selected == true` entry of `externals`.
    #[must_use]
    pub fn from_externals(externals: &[ExternalSubtitle]) -> Option<Self> {
        externals
            .iter()
            .enumerate()
            .find(|(_, sub)| sub.selected)
            .map(|(idx, sub)| Self {
                title: sub.title.clone(),
                language: sub.language.clone(),
                file_tag: sub.file_tag.clone(),
                relative_idx: idx,
            })
    }
}

/// URL and path context needed to materialize [`ExternalSubtitle`] entries.
pub(crate) struct ExternalSubUrlContext<'a> {
    pub scheme: &'a str,
    pub netloc: &'a str,
    pub item_id: &'a str,
    pub media_source_id: &'a str,
    pub api_key: &'a str,
    pub is_emby: bool,
    pub video_file_path: &'a str,
}

/// Strategy for selecting the primary (`selected = true`) external subtitle.
pub(crate) enum ExternalSubSelectMode<'a> {
    /// Initial episode: mark the stream matching `selected_stream_index`.
    Explicit(Option<i64>),
    /// Sibling episode: when `anchor` is present (initial episode selected an
    /// external subtitle), prefer matching `anchor` (`file_tag` → `title`)
    /// before falling back to `priority` → `language` → `relative_idx`.
    /// When `anchor` is `None` (initial episode used an embedded subtitle),
    /// keep externals unselected if `has_embedded_subs` is true; otherwise
    /// fall back to `priority` → index 0.
    Sibling {
        priority: &'a [String],
        anchor: Option<&'a ExternalSubAnchor>,
        has_embedded_subs: bool,
    },
}

/// Pick the best index among matched candidate positions, preferring the exact
/// `anchor_idx` or the closest position when multiple tracks share a key.
fn pick_among_matches(matches: &[usize], anchor_idx: usize) -> Option<usize> {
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

/// Build the external subtitle URL for a single stream.
///
/// Mirrors the `sub_delivery_url` logic: a non-`sup` `DeliveryUrl` is used
/// verbatim, otherwise a `Subtitles/{idx}/0/Stream.{codec}` fallback is built.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_sub_file_for_stream(
    stream: &MediaStream,
    fallback_index: i64,
    scheme: &str,
    netloc: &str,
    item_id: &str,
    media_source_id: &str,
    api_key: &str,
    is_emby: bool,
) -> String {
    let extra = if is_emby { "/emby" } else { "" };
    let codec = stream
        .codec
        .as_deref()
        .filter(|c| !c.is_empty())
        .or_else(|| {
            stream
                .path
                .as_deref()
                .map(path_extension)
                .filter(|ext| !ext.is_empty())
        })
        .unwrap_or("");
    let delivery = stream
        .delivery_url
        .as_deref()
        .filter(|url| codec != "sup" && !url.is_empty());
    let sub_path = match delivery {
        Some(url) => url.to_owned(),
        None => {
            let jf = jellyfin_sub_prefix(item_id, is_emby);
            let emby_part = if is_emby {
                format!("/{media_source_id}")
            } else {
                String::new()
            };
            let idx = stream.index.unwrap_or(fallback_index);
            format!(
                "{extra}/videos/{jf}{item_id}{emby_part}/Subtitles\
                 /{idx}/0/Stream.{codec}?api_key={api_key}",
            )
        }
    };
    format!("{scheme}://{netloc}{sub_path}")
}

/// Build the external subtitle URL for the selected stream, or `None`.
pub(crate) fn build_sub_file(
    selection: &SubtitleSelection,
    scheme: &str,
    netloc: &str,
    item_id: &str,
    media_source_id: &str,
    api_key: &str,
    is_emby: bool,
) -> Option<String> {
    let stream = selection.selected.as_ref()?;
    Some(build_sub_file_for_stream(
        stream,
        selection.sub_index,
        scheme,
        netloc,
        item_id,
        media_source_id,
        api_key,
        is_emby,
    ))
}

/// Build the full list of external subtitles for an episode and mark at most
/// one as `selected = true`.
///
/// Returns an empty list in `mount_disk_mode` (local disk playback relies on
/// the player scanning adjacent subtitle files).
pub(crate) fn build_external_subtitles(
    streams: &[MediaStream],
    mount_disk_mode: bool,
    url_ctx: &ExternalSubUrlContext<'_>,
    mode: ExternalSubSelectMode<'_>,
) -> Vec<ExternalSubtitle> {
    if mount_disk_mode {
        return Vec::new();
    }

    let external_streams: Vec<(usize, &MediaStream)> = streams
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_subtitle() && s.is_external)
        .collect();
    if external_streams.is_empty() {
        return Vec::new();
    }

    let mut externals: Vec<ExternalSubtitle> = external_streams
        .iter()
        .map(|(global_idx, stream)| {
            let fallback_idx = i64::try_from(*global_idx).unwrap_or(0);
            let url = build_sub_file_for_stream(
                stream,
                fallback_idx,
                url_ctx.scheme,
                url_ctx.netloc,
                url_ctx.item_id,
                url_ctx.media_source_id,
                url_ctx.api_key,
                url_ctx.is_emby,
            );
            let title = stream_display_title(stream);
            let language = stream_language(stream);
            let file_tag = stream
                .path
                .as_deref()
                .and_then(|p| extract_sub_file_tag(url_ctx.video_file_path, p));
            ExternalSubtitle {
                url,
                title,
                language,
                file_tag,
                selected: false,
            }
        })
        .collect();

    let selected_pos = match mode {
        ExternalSubSelectMode::Explicit(target_idx) => {
            target_idx.and_then(|target| {
                external_streams.iter().position(|(global_idx, stream)| {
                    let fallback = i64::try_from(*global_idx).unwrap_or(-1);
                    stream.index.unwrap_or(fallback) == target
                })
            })
        }
        ExternalSubSelectMode::Sibling {
            priority,
            anchor,
            has_embedded_subs,
        } => {
            let by_priority = || {
                best_by_priority(&external_streams, priority).and_then(
                    |global_idx| {
                        external_streams
                            .iter()
                            .position(|(gi, _)| *gi == global_idx)
                    },
                )
            };
            if let Some(anchor) = anchor {
                let by_tag = anchor
                    .file_tag
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .and_then(|tag| {
                        let matches: Vec<usize> = externals
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| s.file_tag.as_deref() == Some(tag))
                            .map(|(i, _)| i)
                            .collect();
                        pick_among_matches(&matches, anchor.relative_idx)
                    });
                let by_title = || {
                    anchor.title.as_deref().filter(|t| !t.is_empty()).and_then(
                        |title| {
                            let matches: Vec<usize> = externals
                                .iter()
                                .enumerate()
                                .filter(|(_, s)| {
                                    s.title.as_deref() == Some(title)
                                })
                                .map(|(i, _)| i)
                                .collect();
                            pick_among_matches(&matches, anchor.relative_idx)
                        },
                    )
                };
                let by_lang = || {
                    anchor
                        .language
                        .as_deref()
                        .filter(|l| !l.is_empty())
                        .and_then(|lang| {
                            let matches: Vec<usize> = externals
                                .iter()
                                .enumerate()
                                .filter(|(_, s)| {
                                    s.language.as_deref().is_some_and(|l| {
                                        l.eq_ignore_ascii_case(lang)
                                    })
                                })
                                .map(|(i, _)| i)
                                .collect();
                            pick_among_matches(&matches, anchor.relative_idx)
                        })
                };
                let by_idx = || {
                    if anchor.relative_idx < externals.len() {
                        Some(anchor.relative_idx)
                    } else {
                        Some(0)
                    }
                };
                by_tag
                    .or_else(by_title)
                    .or_else(by_priority)
                    .or_else(by_lang)
                    .or_else(by_idx)
            } else if !has_embedded_subs {
                by_priority().or(Some(0))
            } else {
                None
            }
        }
    };

    if let Some(pos) = selected_pos
        && let Some(entry) = externals.get_mut(pos)
    {
        entry.selected = true;
    }

    externals
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(
        index: i64,
        external: bool,
        title: &str,
        display: &str,
    ) -> MediaStream {
        MediaStream {
            stream_type: "Subtitle".to_owned(),
            index: Some(index),
            is_external: external,
            title: Some(title.to_owned()),
            display_title: display.to_owned(),
            ..MediaStream::default()
        }
    }

    fn video() -> MediaStream {
        MediaStream {
            stream_type: "Video".to_owned(),
            index: Some(0),
            ..MediaStream::default()
        }
    }

    fn priority() -> Vec<String> {
        ["中英", "简", "chi"]
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn unspecified_picks_embedded_by_priority() {
        // streams: video(0), sub eng(1), sub simplified-Chinese(2)
        let streams = vec![
            video(),
            sub(1, false, "", "English"),
            sub(2, false, "", "简体中文"),
        ];
        let r = subtitle_checker(&streams, -1, false, &priority());
        // Embedded simplified-Chinese subtitle matches; 2nd embedded one -> sid 2.
        assert_eq!(r.sub_inner_idx, 2);
        assert!(r.selected.is_none());
    }

    #[test]
    fn unspecified_picks_external_by_priority() {
        let streams = vec![
            video(),
            sub(1, true, "", "English"),
            sub(2, true, "", "中英双语"),
        ];
        let r = subtitle_checker(&streams, -1, false, &priority());
        // External present -> embedded branch skipped; external bilingual chosen.
        assert_eq!(r.sub_inner_idx, 0);
        assert_eq!(r.selected.map(|s| s.index), Some(Some(2)));
        assert_eq!(r.sub_index, 2);
    }

    #[test]
    fn explicit_embedded_selection_sets_sid() {
        let streams = vec![
            video(),
            sub(1, false, "", "English"),
            sub(2, false, "", "简体中文"),
        ];
        let r = subtitle_checker(&streams, 2, false, &priority());
        // Stream at global index 2 is the 2nd embedded subtitle -> sid 2.
        assert_eq!(r.sub_inner_idx, 2);
    }

    #[test]
    fn explicit_external_dropped_in_disk_mode() {
        let streams = vec![video(), sub(1, true, "", "中英")];
        let r = subtitle_checker(&streams, 1, true, &priority());
        assert!(r.selected.is_none());
        assert_eq!(r.sub_inner_idx, 0);
    }

    #[test]
    fn no_matching_priority_selects_nothing() {
        let streams = vec![video(), sub(1, true, "", "Deutsch")];
        let r = subtitle_checker(&streams, -1, false, &priority());
        assert!(r.selected.is_none());
    }

    #[test]
    fn sibling_probe_falls_back_to_first_external_when_no_embedded_sub() {
        let streams = vec![
            video(),
            sub(2, true, "", "Chinese (Simplified)"),
            sub(3, true, "", "Japanese"),
        ];
        // Empty priority (default config) still picks the first external sub.
        let r = subtitle_checker(&streams, -3, false, &[]);
        assert_eq!(r.selected.as_ref().and_then(|s| s.index), Some(2));
        assert_eq!(r.sub_index, 2);

        // Disk mode never selects a remote external subtitle.
        let disk = subtitle_checker(&streams, -3, true, &[]);
        assert!(disk.selected.is_none());
    }

    #[test]
    fn sibling_probe_does_not_force_external_when_embedded_sub_exists() {
        let streams = vec![
            video(),
            sub(1, false, "", "Chinese"),
            sub(2, true, "", "Deutsch"),
        ];
        let r = subtitle_checker(&streams, -3, false, &[]);
        assert!(r.selected.is_none());
    }

    #[test]
    fn build_sub_file_formats_emby_and_jellyfin_urls() {
        let mut s = sub(2, true, "", "CHS");
        s.codec = Some("ass".to_owned());
        let sel = SubtitleSelection {
            sub_index: 2,
            sub_inner_idx: 0,
            selected: Some(s),
        };
        assert_eq!(
            build_sub_file(
                &sel,
                "https",
                "h:8096",
                "184852",
                "ms_184852",
                "TOK",
                true
            )
            .as_deref(),
            Some(
                "https://h:8096/emby/videos/184852/ms_184852/Subtitles/2/0/Stream.ass?api_key=TOK"
            )
        );
        let jf_id = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            build_sub_file(
                &sel,
                "https",
                "jf.example",
                jf_id,
                "ms",
                "TOK",
                false
            )
            .as_deref(),
            Some(
                "https://jf.example/videos/01234567-89ab-cdef-0123-456789abcdef/0123456789abcdef0123456789abcdef/Subtitles/2/0/Stream.ass?api_key=TOK"
            )
        );
    }

    fn url_ctx(video_file_path: &str) -> ExternalSubUrlContext<'_> {
        ExternalSubUrlContext {
            scheme: "https",
            netloc: "h:8096",
            item_id: "100",
            media_source_id: "ms_100",
            api_key: "TOK",
            is_emby: true,
            video_file_path,
        }
    }

    #[test]
    fn external_sub_prefers_emby_title_over_display_title_and_falls_back() {
        let mut s1 =
            sub(2, true, "[简日]喵萌奶茶屋", "Chinese Simplified (ASS)");
        s1.language = Some("zh-CN".to_owned());
        s1.codec = Some("ass".to_owned());

        let mut s2 =
            sub(3, true, "[简日]bilibili手抄", "Chinese Simplified (ASS)");
        s2.language = Some("zh-CN".to_owned());
        s2.codec = Some("ass".to_owned());

        let mut s3 = sub(4, true, "   ", "Chinese (ASS)");
        s3.language = Some("zh-TW".to_owned());
        s3.codec = Some("ass".to_owned());

        let mut s4 = sub(5, true, "", "English (SRT)");
        s4.title = None;
        s4.codec = Some("srt".to_owned());

        let streams = vec![video(), s1, s2, s3, s4];
        let externals = build_external_subtitles(
            &streams,
            false,
            &url_ctx("/anime/ep04.mkv"),
            ExternalSubSelectMode::Explicit(Some(3)),
        );

        assert_eq!(externals.len(), 4);
        assert_eq!(
            externals.first().and_then(|s| s.title.as_deref()),
            Some("[简日]喵萌奶茶屋")
        );
        assert_eq!(
            externals.first().and_then(|s| s.language.as_deref()),
            Some("zh-CN")
        );
        assert!(!externals.first().is_some_and(|s| s.selected));

        assert_eq!(
            externals.get(1).and_then(|s| s.title.as_deref()),
            Some("[简日]bilibili手抄")
        );
        assert!(externals.get(1).is_some_and(|s| s.selected));

        assert_eq!(
            externals.get(2).and_then(|s| s.title.as_deref()),
            Some("Chinese (ASS)")
        );
        assert_eq!(
            externals.get(3).and_then(|s| s.title.as_deref()),
            Some("English (SRT)")
        );
    }

    #[test]
    fn extract_sub_file_tag_handles_prefixes_and_fallbacks() {
        assert_eq!(
            extract_sub_file_tag(
                "/anime/重启咲良田 S01E04.mkv",
                "/anime/重启咲良田 S01E04.chs.喵萌.ass"
            )
            .as_deref(),
            Some("chs.喵萌")
        );
        assert_eq!(
            extract_sub_file_tag(
                r"D:\Anime\Show S01E04.mkv",
                r"D:\Anime\Show S01E04 - [简日]Bili.ass"
            )
            .as_deref(),
            Some("[简日]bili")
        );
        assert_eq!(
            extract_sub_file_tag("/anime/ep04.mkv", "/anime/ep04.ass"),
            None
        );
        assert_eq!(
            extract_sub_file_tag("/anime/ep04.mkv", "/anime/other.cht.ass")
                .as_deref(),
            Some("cht")
        );
        assert_eq!(
            extract_sub_file_tag("/anime/ep04.mkv", "/anime/plain.ass"),
            None
        );
    }

    #[test]
    fn sibling_follows_second_external_subtitle_by_title() {
        let mut s1 = sub(2, true, "", "Chinese Simplified (ASS)");
        s1.title = None;
        s1.codec = Some("ass".to_owned());
        let mut s2 = sub(3, true, "", "Chinese (ASS)");
        s2.title = None;
        s2.codec = Some("ass".to_owned());

        let ep4 = build_external_subtitles(
            &[video(), s1.clone(), s2.clone()],
            false,
            &url_ctx("/anime/ep04.mkv"),
            ExternalSubSelectMode::Explicit(Some(3)),
        );
        let anchor = ExternalSubAnchor::from_externals(&ep4);
        assert!(anchor.is_some());

        let ep5 = build_external_subtitles(
            &[video(), s1, s2],
            false,
            &url_ctx("/anime/ep05.mkv"),
            ExternalSubSelectMode::Sibling {
                priority: &[],
                anchor: anchor.as_ref(),
                has_embedded_subs: false,
            },
        );
        assert_eq!(ep5.len(), 2);
        assert!(!ep5.first().is_some_and(|s| s.selected));
        assert!(ep5.get(1).is_some_and(|s| s.selected));
        assert_eq!(
            ep5.get(1).and_then(|s| s.title.as_deref()),
            Some("Chinese (ASS)")
        );
    }

    #[test]
    fn sibling_disambiguates_identical_titles_by_file_tag_even_when_reordered()
    {
        let mut ep4_s1 = sub(2, true, "", "Chinese (ASS)");
        ep4_s1.title = None;
        ep4_s1.codec = Some("ass".to_owned());
        ep4_s1.path = Some("/anime/Show S01E04.chs.miaomeng.ass".to_owned());

        let mut ep4_s2 = sub(3, true, "", "Chinese (ASS)");
        ep4_s2.title = None;
        ep4_s2.codec = Some("ass".to_owned());
        ep4_s2.path = Some("/anime/Show S01E04.chs.bili.ass".to_owned());

        let ep4 = build_external_subtitles(
            &[video(), ep4_s1, ep4_s2],
            false,
            &url_ctx("/anime/Show S01E04.mkv"),
            ExternalSubSelectMode::Explicit(Some(3)),
        );
        let anchor = ExternalSubAnchor::from_externals(&ep4);

        // Reverse order in episode 5: `bili` is now first, `miaomeng` second.
        let mut ep5_s1 = sub(2, true, "", "Chinese (ASS)");
        ep5_s1.title = None;
        ep5_s1.codec = Some("ass".to_owned());
        ep5_s1.path = Some("/anime/Show S01E05.chs.bili.ass".to_owned());

        let mut ep5_s2 = sub(3, true, "", "Chinese (ASS)");
        ep5_s2.title = None;
        ep5_s2.codec = Some("ass".to_owned());
        ep5_s2.path = Some("/anime/Show S01E05.chs.miaomeng.ass".to_owned());

        let ep5 = build_external_subtitles(
            &[video(), ep5_s1, ep5_s2],
            false,
            &url_ctx("/anime/Show S01E05.mkv"),
            ExternalSubSelectMode::Sibling {
                priority: &[],
                anchor: anchor.as_ref(),
                has_embedded_subs: false,
            },
        );
        assert!(ep5.first().is_some_and(|s| s.selected));
        assert_eq!(
            ep5.first().and_then(|s| s.file_tag.as_deref()),
            Some("chs.bili")
        );
        assert!(!ep5.get(1).is_some_and(|s| s.selected));
    }

    #[test]
    fn sibling_disambiguates_identical_titles_by_relative_idx_without_tags() {
        let mut s1 = sub(2, true, "", "Chinese (ASS)");
        s1.title = None;
        s1.codec = Some("ass".to_owned());

        let mut s2 = sub(3, true, "", "Chinese (ASS)");
        s2.title = None;
        s2.codec = Some("ass".to_owned());

        let ep4 = build_external_subtitles(
            &[video(), s1.clone(), s2.clone()],
            false,
            &url_ctx("/anime/ep04.mkv"),
            ExternalSubSelectMode::Explicit(Some(3)),
        );
        let anchor = ExternalSubAnchor::from_externals(&ep4);

        let ep5 = build_external_subtitles(
            &[video(), s1, s2],
            false,
            &url_ctx("/anime/ep05.mkv"),
            ExternalSubSelectMode::Sibling {
                priority: &[],
                anchor: anchor.as_ref(),
                has_embedded_subs: false,
            },
        );
        assert!(!ep5.first().is_some_and(|s| s.selected));
        assert!(ep5.get(1).is_some_and(|s| s.selected));
    }

    #[test]
    fn anchor_takes_precedence_over_priority_and_falls_back_when_missing() {
        let mut s1 =
            sub(2, true, "[简日]喵萌奶茶屋", "Chinese Simplified (ASS)");
        s1.codec = Some("ass".to_owned());
        let mut s2 =
            sub(3, true, "[简日]bilibili手抄", "Chinese Simplified (ASS)");
        s2.codec = Some("ass".to_owned());
        let mut s3 =
            sub(4, true, "[简日]其他字幕组", "Chinese Simplified (ASS)");
        s3.codec = Some("ass".to_owned());

        let anchor = ExternalSubAnchor {
            title: Some("[简日]bilibili手抄".to_owned()),
            language: None,
            file_tag: None,
            relative_idx: 1,
        };
        let prio = vec!["喵萌".to_owned()];

        // Episode 5 has the anchored fansub: keep `[简日]bilibili手抄` despite `喵萌` priority.
        let ep5 = build_external_subtitles(
            &[video(), s1.clone(), s2],
            false,
            &url_ctx("/anime/ep05.mkv"),
            ExternalSubSelectMode::Sibling {
                priority: &prio,
                anchor: Some(&anchor),
                has_embedded_subs: false,
            },
        );
        assert_eq!(ep5.len(), 2);
        assert!(!ep5.first().is_some_and(|s| s.selected));
        assert!(ep5.get(1).is_some_and(|s| s.selected));

        // Episode 6 lacks `[简日]bilibili手抄`: fall back to `subtitle_priority` (`喵萌`).
        let ep6 = build_external_subtitles(
            &[video(), s3, s1],
            false,
            &url_ctx("/anime/ep06.mkv"),
            ExternalSubSelectMode::Sibling {
                priority: &prio,
                anchor: Some(&anchor),
                has_embedded_subs: false,
            },
        );
        assert_eq!(ep6.len(), 2);
        assert!(!ep6.first().is_some_and(|s| s.selected));
        assert!(ep6.get(1).is_some_and(|s| s.selected));
        assert_eq!(
            ep6.get(1).and_then(|s| s.title.as_deref()),
            Some("[简日]喵萌奶茶屋")
        );
    }

    #[test]
    fn mount_disk_mode_returns_empty_externals() {
        let mut s1 =
            sub(2, true, "[简日]喵萌奶茶屋", "Chinese Simplified (ASS)");
        s1.codec = Some("ass".to_owned());
        let externals = build_external_subtitles(
            &[video(), s1],
            true,
            &url_ctx("/anime/ep04.mkv"),
            ExternalSubSelectMode::Explicit(Some(2)),
        );
        assert!(externals.is_empty());
    }

    #[test]
    fn sibling_with_embedded_subs_and_no_anchor_keeps_externals_unselected() {
        let embedded = sub(1, false, "", "Embedded CHS");
        let mut ext =
            sub(2, true, "[简日]喵萌奶茶屋", "Chinese Simplified (ASS)");
        ext.codec = Some("ass".to_owned());
        let prio = vec!["喵萌".to_owned(), "ass".to_owned()];

        let externals = build_external_subtitles(
            &[video(), embedded, ext],
            false,
            &url_ctx("/anime/ep05.mkv"),
            ExternalSubSelectMode::Sibling {
                priority: &prio,
                anchor: None,
                has_embedded_subs: true,
            },
        );
        assert_eq!(externals.len(), 1);
        assert!(!externals.first().is_some_and(|s| s.selected));
    }

    #[test]
    fn tie_on_fansub_breaks_by_secondary_keyword_order() {
        let streams = vec![
            video(),
            sub(2, true, "[繁日]喵萌奶茶屋", "Chinese Traditional (ASS)"),
            sub(3, true, "[简日]喵萌奶茶屋", "Chinese Simplified (ASS)"),
        ];
        let prio: Vec<String> = ["喵萌", "简日", "繁日", "简"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let sel = subtitle_checker(&streams, -1, false, &prio);
        assert_eq!(sel.sub_index, 3);
        assert_eq!(
            sel.selected.as_ref().and_then(|s| s.title.as_deref()),
            Some("[简日]喵萌奶茶屋")
        );
    }

    #[test]
    fn tie_on_fansub_prefers_track_with_secondary_hit_over_none() {
        let streams = vec![
            video(),
            sub(2, true, "[繁日]喵萌奶茶屋", "Chinese Traditional (ASS)"),
            sub(3, true, "[简日]喵萌奶茶屋", "Chinese Simplified (ASS)"),
        ];
        let prio: Vec<String> =
            ["喵萌", "简"].into_iter().map(ToOwned::to_owned).collect();
        let sel = subtitle_checker(&streams, -1, false, &prio);
        assert_eq!(sel.sub_index, 3);
    }

    #[test]
    fn higher_primary_priority_still_beats_secondary_tiebreaker() {
        let streams = vec![
            video(),
            sub(2, true, "[简日]喵萌奶茶屋", "Chinese Simplified (ASS)"),
            sub(3, true, "[繁日]千夏字幕组", "Chinese Traditional (ASS)"),
        ];
        let prio: Vec<String> = ["千夏", "喵萌", "简"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let sel = subtitle_checker(&streams, -1, false, &prio);
        assert_eq!(sel.sub_index, 3);
    }

    #[test]
    fn exact_tie_preserves_original_stream_order() {
        let streams = vec![
            video(),
            sub(2, true, "[简日]喵萌奶茶屋 v1", "Chinese Simplified (ASS)"),
            sub(3, true, "[简日]喵萌奶茶屋 v2", "Chinese Simplified (ASS)"),
        ];
        let prio: Vec<String> =
            ["喵萌", "简"].into_iter().map(ToOwned::to_owned).collect();
        let sel = subtitle_checker(&streams, -1, false, &prio);
        assert_eq!(sel.sub_index, 2);
    }

    #[test]
    fn priority_matching_is_case_insensitive() {
        let streams = vec![
            video(),
            sub(2, true, "SweetSub [zh-Hant]", "Chinese Traditional (ASS)"),
            sub(3, true, "SweetSub [zh-Hans]", "Chinese Simplified (ASS)"),
        ];
        let prio: Vec<String> = ["SweetSub", "zh-Hans"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let sel = subtitle_checker(&streams, -1, false, &prio);
        assert_eq!(sel.sub_index, 3);
    }
}
