//! Per-episode version preference for playlists.
//!
//! When a season exposes several versions per episode, the playlist must pick
//! one version for every episode key. The chosen version follows, in order:
//!
//! 1. a single available version — taken as-is;
//! 2. for the currently playing key, the version matching the played source
//!    (by `media_source_id`, normalized path, or case-insensitive path fallback);
//! 3. the version already selected by the ini regex / template filter
//!    (`ep_success_map`);
//! 4. otherwise the first non-blank `version_prefer` literal keyword that
//!    matches (case-insensitively) either the candidate's `media_sources[0].name`
//!    or its file basename (never the episode title `Item.Name`), falling back
//!    to the first version.

use tracing::debug;

use crate::dto::Item;
use crate::version::{find_preferred_index, has_effective_version_prefer};
use crate::version_filter::paths_equal;

/// Group `eps_data` by their parallel `cur_list` key, preserving first-seen key
/// order (the Python `defaultdict(list)` insertion order).
pub(crate) fn group_by_key<'a>(
    cur_list: &[String],
    eps_data: &'a [Item],
) -> Vec<(String, Vec<&'a Item>)> {
    let mut groups: Vec<(String, Vec<&'a Item>)> = Vec::new();
    for (key, item) in cur_list.iter().zip(eps_data.iter()) {
        match groups.iter_mut().find(|(k, _)| k == key) {
            Some((_, items)) => items.push(item),
            None => groups.push((key.clone(), vec![item])),
        }
    }
    groups
}

/// The final path component, splitting on both separators.
fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Lowercased `[media_sources[0].name, basename(Path)]` search targets for a
/// legacy candidate item. Deliberately excludes `Item.Name` (the episode title).
fn item_search_targets(item: &Item) -> [String; 2] {
    let source_name = item
        .media_sources
        .first()
        .map(|s| s.name.to_lowercase())
        .unwrap_or_default();
    let file_base = item
        .path
        .as_deref()
        .filter(|p| !p.is_empty())
        .or_else(|| item.media_sources.first().map(|s| s.path.as_str()))
        .map(|p| basename(p).to_lowercase())
        .unwrap_or_default();
    [source_name, file_base]
}

/// Case-insensitive slash-normalized path comparison used as a last-resort
/// fallback on Windows / `.strm` paths when exact `paths_equal` misses.
pub(crate) fn paths_equal_case_insensitive(a: &str, b: &str) -> bool {
    a.replace('\\', "/").to_lowercase() == b.replace('\\', "/").to_lowercase()
}

/// Locate the currently playing version among `sources` for `current_key`.
///
/// Prefers an exact `media_source_id` match when non-empty, then exact
/// slash-normalized path comparison (`paths_equal`), and finally a
/// case-insensitive normalized path comparison.
fn find_played_version<'a>(
    sources: &[&'a Item],
    file_path: &str,
    media_source_id: &str,
) -> Option<&'a Item> {
    if !media_source_id.is_empty()
        && let Some(found) = sources.iter().copied().find(|item| {
            item.media_sources
                .first()
                .is_some_and(|s| s.id == media_source_id)
        })
    {
        return Some(found);
    }
    if !file_path.is_empty() {
        if let Some(found) = sources.iter().copied().find(|item| {
            item.path
                .as_deref()
                .is_some_and(|p| paths_equal(p, file_path))
                || item
                    .media_sources
                    .first()
                    .is_some_and(|s| paths_equal(&s.path, file_path))
        }) {
            return Some(found);
        }
        if let Some(found) = sources.iter().copied().find(|item| {
            item.path
                .as_deref()
                .is_some_and(|p| paths_equal_case_insensitive(p, file_path))
                || item.media_sources.first().is_some_and(|s| {
                    paths_equal_case_insensitive(&s.path, file_path)
                })
        }) {
            return Some(found);
        }
    }
    None
}

/// Pick the preferred version among `sources` by the ordered literal keyword
/// `rules`, or `None` when no non-blank rule matches (the caller then keeps the
/// first version).
fn pick_by_rules<'a>(
    sources: &[&'a Item],
    rules: &[String],
) -> Option<&'a Item> {
    let targets: Vec<[String; 2]> =
        sources.iter().map(|s| item_search_targets(s)).collect();
    if let Some(index) = find_preferred_index(&targets, rules)
        && let Some(picked) = sources.get(index)
    {
        debug!(
            "pick_by_rules: matched index {} -> {:?}",
            index,
            picked.path.as_deref().unwrap_or("?")
        );
        return Some(picked);
    }
    debug!(
        "pick_by_rules: no rule matched {} candidates, falling back to first",
        sources.len()
    );
    None
}

/// Choose one version per episode key for the playlist.
///
/// Returns `None` when the feature is disabled or no effective (non-blank)
/// `version_prefer` rules are configured. `ep_success_map` maps an episode key
/// to the version already chosen by the ini regex / template filter;
/// `current_key` / `file_path` / `media_source_id` identify the episode being
/// played now.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn version_prefer_for_playlist(
    cur_list: &[String],
    eps_data: &[Item],
    ep_success_map: &[(String, Item)],
    current_key: &str,
    file_path: &str,
    media_source_id: &str,
    rules: &[String],
    enabled: bool,
) -> Option<Vec<Item>> {
    if !enabled || !has_effective_version_prefer(rules) {
        return None;
    }
    let groups = group_by_key(cur_list, eps_data);
    debug!(
        "version_prefer_for_playlist: {} groups {} rules current_key={:?}",
        groups.len(),
        rules.len(),
        current_key
    );
    // Cap the per-group selection trace so a large season does not flood the
    // log; a trailing line reports how many selections were suppressed.
    const MAX_PICK_LOG: usize = 10;
    let mut result = Vec::with_capacity(groups.len());
    let mut logged = 0usize;
    for (key, sources) in groups {
        let Some(first) = sources.first() else {
            continue;
        };
        if sources.len() == 1 {
            result.push((*first).clone());
            continue;
        }
        let (picked, reason): (&Item, &str) = if key == current_key {
            let played =
                find_played_version(&sources, file_path, media_source_id)
                    .unwrap_or(*first);
            (played, "by-played-file")
        } else if let Some((_, ep)) =
            ep_success_map.iter().find(|(k, _)| *k == key)
        {
            (ep, "by-filter")
        } else {
            (
                pick_by_rules(&sources, rules).unwrap_or(*first),
                "by-prefer-rule",
            )
        };
        if logged < MAX_PICK_LOG {
            debug!(
                "    -> {}: {:?}",
                reason,
                picked.path.as_deref().unwrap_or("?")
            );
        }
        logged += 1;
        result.push(picked.clone());
    }
    if logged > MAX_PICK_LOG {
        debug!(
            "    -> … {} more selections (suppressed)",
            logged - MAX_PICK_LOG
        );
    }
    debug!(
        "version_prefer_for_playlist: selected {} episodes",
        result.len()
    );
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::MediaSource;

    fn item(id: &str, path: &str) -> Item {
        Item {
            id: id.to_owned(),
            path: Some(path.to_owned()),
            ..Item::default()
        }
    }

    #[test]
    fn disabled_or_no_rules_returns_none() {
        assert!(
            version_prefer_for_playlist(
                &[],
                &[],
                &[],
                "1-1",
                "x",
                "",
                &["vcb".to_owned()],
                false,
            )
            .is_none()
        );
        assert!(
            version_prefer_for_playlist(
                &[],
                &[],
                &[],
                "1-1",
                "x",
                "",
                &[],
                true,
            )
            .is_none()
        );
        assert!(
            version_prefer_for_playlist(
                &[],
                &[],
                &[],
                "1-1",
                "x",
                "",
                &["".to_owned(), "   ".to_owned()],
                true,
            )
            .is_none()
        );
    }

    #[test]
    fn single_version_taken_as_is() {
        let eps = vec![item("a", "/m/s01e01.mkv")];
        let keys = vec!["1-1".to_owned()];
        let res = version_prefer_for_playlist(
            &keys,
            &eps,
            &[],
            "1-1",
            "/m/s01e01.mkv",
            "",
            &["vcb".to_owned()],
            true,
        )
        .expect("some");
        assert_eq!(res.len(), 1);
        assert_eq!(res.first().expect("entry").id, "a");
    }

    #[test]
    fn current_key_uses_played_file() {
        // Two versions for the current key; the played file_path wins over the
        // version_prefer rule.
        let eps = vec![
            item("vcb", "/m/s01e01.VCB.mkv"),
            item("baha", "/m/s01e01.Baha.mkv"),
        ];
        let keys = vec!["1-1".to_owned(), "1-1".to_owned()];
        let res = version_prefer_for_playlist(
            &keys,
            &eps,
            &[],
            "1-1",
            "/m/s01e01.Baha.mkv",
            "",
            &["vcb".to_owned()],
            true,
        )
        .expect("some");
        assert_eq!(res.len(), 1);
        assert_eq!(res.first().expect("entry").id, "baha");
    }

    #[test]
    fn current_key_wins_even_if_ep_success_map_has_different_version() {
        let ep_open = item("open_6", "/m/s02e06.Open.strm");
        let ep_tg = item("tg_6", "/m/s02e06.TG.strm");
        let eps = vec![ep_open.clone(), ep_tg.clone()];
        let keys = vec!["2-6".to_owned(), "2-6".to_owned()];

        // Suppose ep_success_map chose Open version for key 2-6
        let ep_success_map = vec![("2-6".to_owned(), ep_open.clone())];

        let res = version_prefer_for_playlist(
            &keys,
            &eps,
            &ep_success_map,
            "2-6",
            "/m/s02e06.TG.strm",
            "",
            &["open".to_owned()],
            true,
        )
        .expect("some");

        assert_eq!(res.len(), 1);
        assert_eq!(
            res.first().expect("entry").id,
            "tg_6",
            "Current key MUST pick the played file version (Anchor First) despite ep_success_map"
        );
    }

    #[test]
    fn other_key_uses_literal_keyword_preference() {
        // Bracketed subgroup tags like `[LoliHouse]` must match literally
        // rather than as a regex character class.
        let eps = vec![
            item("baha", "/m/s01e02.Baha.mkv"),
            item("loli", "/m/[LoliHouse] Show - 02.mkv"),
        ];
        let keys = vec!["1-2".to_owned(), "1-2".to_owned()];
        let res = version_prefer_for_playlist(
            &keys,
            &eps,
            &[],
            "1-1",
            "/m/s01e01.x.mkv",
            "",
            &["  [LoliHouse]  ".to_owned(), "baha".to_owned()],
            true,
        )
        .expect("some");
        assert_eq!(res.len(), 1);
        assert_eq!(res.first().expect("entry").id, "loli");
    }

    #[test]
    fn matches_media_source_name_and_ignores_episode_title() {
        let mut ep_title_only = item("wrong", "/m/s01e02_plain.mkv");
        ep_title_only.name = Some("[LoliHouse] Episode Title Trap".to_owned());
        ep_title_only.media_sources = vec![MediaSource {
            id: "ms_wrong".to_owned(),
            name: "1080p".to_owned(),
            path: "/m/s01e02_plain.mkv".to_owned(),
            ..MediaSource::default()
        }];

        let mut ep_source_name = item("right", "/m/s01e02_generic.mkv");
        ep_source_name.name = Some("Episode 2".to_owned());
        ep_source_name.media_sources = vec![MediaSource {
            id: "ms_right".to_owned(),
            name: "[LoliHouse] WebRip".to_owned(),
            path: "/m/s01e02_generic.mkv".to_owned(),
            ..MediaSource::default()
        }];

        let eps = vec![ep_title_only, ep_source_name];
        let keys = vec!["1-2".to_owned(), "1-2".to_owned()];
        let res = version_prefer_for_playlist(
            &keys,
            &eps,
            &[],
            "1-1",
            "/m/s01e01.mkv",
            "",
            &["[LoliHouse]".to_owned()],
            true,
        )
        .expect("some");
        assert_eq!(res.first().expect("entry").id, "right");
    }

    #[test]
    fn ini_filter_success_wins_over_rule() {
        let eps = vec![
            item("vcb", "/m/s01e02.VCB.mkv"),
            item("baha", "/m/s01e02.Baha.mkv"),
        ];
        let keys = vec!["1-2".to_owned(), "1-2".to_owned()];
        // ep_success_map forces the baha version for key 1-2.
        let chosen =
            vec![("1-2".to_owned(), item("baha", "/m/s01e02.Baha.mkv"))];
        let res = version_prefer_for_playlist(
            &keys,
            &eps,
            &chosen,
            "1-1",
            "/m/s01e01.x.mkv",
            "",
            &["vcb".to_owned()],
            true,
        )
        .expect("some");
        assert_eq!(res.first().expect("entry").id, "baha");
    }

    #[test]
    fn matches_via_first_media_source_path_and_id_and_normalized_path() {
        let mut current = item("baha", "/other/display/path.mkv");
        current.media_sources = vec![MediaSource {
            id: "ms_baha".to_owned(),
            path: r"D:\Media\S01E01.Baha.mkv".to_owned(),
            ..MediaSource::default()
        }];
        let eps = vec![item("vcb", "/m/s01e01.VCB.mkv"), current];
        let keys = vec!["1-1".to_owned(), "1-1".to_owned()];

        // Anchored by normalized/case-insensitive path.
        let by_path = version_prefer_for_playlist(
            &keys,
            &eps,
            &[],
            "1-1",
            "d:/media/s01e01.baha.mkv",
            "",
            &["vcb".to_owned()],
            true,
        )
        .expect("some");
        assert_eq!(by_path.first().expect("entry").id, "baha");

        // Anchored by media_source_id even when file_path does not match.
        let by_id = version_prefer_for_playlist(
            &keys,
            &eps,
            &[],
            "1-1",
            "/unmatched/strm/path.strm",
            "ms_baha",
            &["vcb".to_owned()],
            true,
        )
        .expect("some");
        assert_eq!(by_id.first().expect("entry").id, "baha");
    }
}
