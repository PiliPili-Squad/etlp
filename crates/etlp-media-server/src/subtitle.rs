//! Subtitle track selection.
//!
//! Given all media streams and the subtitle index requested by the player
//! (`>0` selected, `-1` unspecified, `-3` playlist external-only probe),
//! decide the embedded subtitle index to force (`sub_inner_idx`, mpv `--sid`)
//! and/or the external subtitle stream to load.

use etlp_config::matching::match_order;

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

/// Priority order (1-based, 0 = no match) of a subtitle by config rules.
fn order_of(stream: &MediaStream, priority: &[String]) -> usize {
    match_order(&stream.priority_key(), priority)
}

/// Pick the global index of the highest-priority stream among `candidates`
/// (each is `(global_index, stream)`), or `None` if none match a rule.
fn best_by_priority(
    candidates: &[(usize, &MediaStream)],
    priority: &[String],
) -> Option<usize> {
    candidates
        .iter()
        .filter_map(|(gi, s)| {
            let order = order_of(s, priority);
            if order == 0 { None } else { Some((order, *gi)) }
        })
        .min_by_key(|(order, _)| *order)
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

/// Build the external subtitle URL for the selected stream, or `None`.
///
/// Mirrors the `sub_delivery_url` logic: a non-`sup` `DeliveryUrl` is used
/// verbatim, otherwise a `Subtitles/{idx}/0/Stream.{codec}` fallback is built.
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
            let idx = stream.index.unwrap_or(selection.sub_index);
            format!(
                "{extra}/videos/{jf}{item_id}{emby_part}/Subtitles\
                 /{idx}/0/Stream.{codec}?api_key={api_key}",
            )
        }
    };
    Some(format!("{scheme}://{netloc}{sub_path}"))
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
}
