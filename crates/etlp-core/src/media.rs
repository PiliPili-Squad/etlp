//! Normalized media description types.

use serde::{Deserialize, Serialize};

/// One external subtitle track available for a media item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSubtitle {
    /// External subtitle URL (network stream) or local path.
    pub url: String,
    /// Human-readable track title synced from the media server (e.g. Emby
    /// `Title` or fallback `DisplayTitle`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Subtitle language code (e.g. `zh-CN`, `zh-TW`, `chi`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Normalized filename suffix / fansub tag extracted from the subtitle
    /// path, used to disambiguate identically named tracks across episodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_tag: Option<String>,
    /// Whether this track is the primary selected external subtitle.
    #[serde(default)]
    pub selected: bool,
}

/// The resolved subtitle choice for a media item.
///
/// Either an external subtitle URL/path to load, or the index of an embedded
/// (internal) subtitle track to select, or neither.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subtitle {
    /// Primary external subtitle URL (network stream) or local path, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<String>,

    /// All external subtitle tracks available for this episode (with at most
    /// one marked `selected = true`). Empty in mount-disk mode or when none
    /// exist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub externals: Vec<ExternalSubtitle>,

    /// Embedded subtitle track index to select in the player (mpv `--sid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_index: Option<i64>,
}

impl Subtitle {
    /// Whether an external subtitle stream/file is present.
    #[must_use]
    pub fn has_external(&self) -> bool {
        self.external.as_ref().is_some_and(|s| !s.is_empty())
            || self.externals.iter().any(|s| !s.url.is_empty())
    }
}

/// A normalized chapter entry (title + start time in seconds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaChapter {
    pub title: String,
    /// Chapter start time in seconds.
    pub time: f64,
}

/// Strategy for injecting Emby/Jellyfin chapter markers into mpv.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ChaptersPriority {
    /// Embedded video chapters take priority; inject Emby chapters only when
    /// the video has no embedded chapters.
    #[default]
    Fallback,
    /// Emby chapters take priority; overwrite embedded chapters whenever Emby
    /// supplies a non-empty chapter list.
    Override,
    /// Disabled; never inject Emby chapters.
    Off,
}

/// Intro (opening) chapter markers, in whole seconds.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct IntroMarkers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<i64>,
}

impl IntroMarkers {
    /// Both markers are present, so an opening chapter can be built.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.start.is_some() && self.end.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitle_has_external_ignores_empty() {
        assert!(!Subtitle::default().has_external());
        let empty = Subtitle {
            external: Some(String::new()),
            ..Subtitle::default()
        };
        assert!(!empty.has_external());
        let present = Subtitle {
            external: Some("http://x/s.srt".into()),
            ..Subtitle::default()
        };
        assert!(present.has_external());
        let list_only = Subtitle {
            externals: vec![ExternalSubtitle {
                url: "http://x/s.ass".into(),
                title: Some("[简日]喵萌奶茶屋".into()),
                language: Some("zh-CN".into()),
                file_tag: Some("[简日]喵萌奶茶屋.chs".into()),
                selected: true,
            }],
            ..Subtitle::default()
        };
        assert!(list_only.has_external());
    }

    #[test]
    fn subtitle_deserializes_legacy_json_without_externals()
    -> Result<(), serde_json::Error> {
        let legacy = r#"{"external":"http://x/s.ass","inner_index":null}"#;
        let sub: Subtitle = serde_json::from_str(legacy)?;
        assert_eq!(sub.external.as_deref(), Some("http://x/s.ass"));
        assert!(sub.externals.is_empty());
        Ok(())
    }

    #[test]
    fn intro_completeness() {
        assert!(!IntroMarkers::default().is_complete());
        assert!(
            IntroMarkers {
                start: Some(0),
                end: Some(90)
            }
            .is_complete()
        );
        assert!(
            !IntroMarkers {
                start: Some(0),
                end: None
            }
            .is_complete()
        );
    }
}
