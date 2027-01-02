//! Multi-version playlist filtering helpers.
//!
//! When several files back the same episode (e.g. `S01E01.mkv` and
//! `S01E01 - VCB.mkv`), the playlist must collapse them to one entry per
//! episode. This module ports the two *pure* building blocks used by the larger
//! `version_filter` heuristic:
//!
//! * [`shortest_episode`] — `multi_ver_find_sortest_ep`: among files for one
//!   episode, the one with the shortest basename, plus whether every sibling
//!   name starts with that file's stem (i.e. they are real derivations of it);
//! * [`filter_by_raw_name`] — `version_filter_by_raw_name`: keep one file per
//!   episode by that rule, stopping at the first episode that is not a clean
//!   derivation.
//!
//! The full `version_filter` orchestration (official-rule / clean-path /
//! filter-regex passes) is ported separately.

use etlp_config::PlaylistVersionSelection;
use regex::RegexBuilder;
use tracing::debug;

use crate::dto::Item;
use crate::prefer::{
    group_by_key, paths_equal_case_insensitive, version_prefer_for_playlist,
};
use crate::version::has_effective_version_prefer;

/// The playlist key `"{ParentIndexNumber}-{IndexNumber}"`, or `None` when either
/// index is missing (the Python `ep_to_key` would `KeyError`).
#[must_use]
pub fn episode_key(item: &Item) -> Option<String> {
    let parent = item.parent_index_number?;
    let index = item.index_number?;
    Some(format!("{parent}-{index}"))
}

/// The basename (final path component) of a path, splitting on both separators.
fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The stem (basename without its final extension) of a path.
pub(crate) fn stem(path: &str) -> &str {
    let name = basename(path);
    match name.rsplit_once('.') {
        // A leading dot (dotfile) is part of the name, not an extension.
        Some((head, _)) if !head.is_empty() => head,
        _ => name,
    }
}

/// Among files for one episode, find the one with the shortest basename and
/// report whether every file's name starts with that file's stem.
///
/// Returns `None` only for an empty slice. Mirrors `multi_ver_find_sortest_ep`.
#[must_use]
pub fn shortest_episode(same_episode: &[Item]) -> Option<(&Item, bool)> {
    let shortest = same_episode.iter().min_by_key(|item| {
        basename(item.path.as_deref().unwrap_or("")).chars().count()
    })?;
    let shortest_stem = stem(shortest.path.as_deref().unwrap_or(""));
    let is_real_raw = same_episode.iter().all(|item| {
        basename(item.path.as_deref().unwrap_or("")).starts_with(shortest_stem)
    });
    Some((shortest, is_real_raw))
}

/// Keep one file per episode by the shortest-stem rule, stopping at the first
/// episode whose files are not all derivations of the shortest one.
///
/// Episodes are grouped by [`episode_key`] in first-seen order. Mirrors
/// `version_filter_by_raw_name`; an episode whose key cannot be built is
/// treated as its own singleton group (kept as-is).
#[must_use]
pub fn filter_by_raw_name(episodes: &[Item]) -> Vec<Item> {
    let mut groups: Vec<(Option<String>, Vec<&Item>)> = Vec::new();
    for ep in episodes {
        let key = episode_key(ep);
        match groups.iter_mut().find(|(k, _)| *k == key && key.is_some()) {
            Some((_, items)) => items.push(ep),
            None => groups.push((key, vec![ep])),
        }
    }

    let mut success = Vec::new();
    for (_, eps) in groups {
        if eps.len() == 1 {
            if let Some(first) = eps.first() {
                success.push((*first).clone());
            }
            continue;
        }
        let owned: Vec<Item> = eps.iter().map(|e| (*e).clone()).collect();
        match shortest_episode(&owned) {
            Some((ep, true)) => success.push(ep.clone()),
            _ => break,
        }
    }
    success
}

/// Inputs for [`version_filter`], gathered from config and the played item.
#[derive(Debug, Clone)]
pub struct VersionFilterInput<'a> {
    /// The played file's path (`data['file_path']`).
    pub file_path: &'a str,
    /// Whether this is a shuffle playlist (`playlist_info`); skips filtering.
    pub playlist: bool,
    /// The `[playlist] version_filter` regex (already read from config).
    pub version_filter_re: &'a str,
    /// The played item's media source id (fallback to locate the current ep).
    pub media_source_id: &'a str,
    /// `dev.version_prefer` keywords.
    pub version_prefer: &'a [String],
    /// `[playlist].version_selection` strategy.
    pub version_selection: PlaylistVersionSelection,
}

/// Whether an item's path contains `rule`.
fn path_contains(item: &Item, rule: &str) -> bool {
    item.path.as_deref().is_some_and(|p| p.contains(rule))
}

/// Path comparison tolerant of platform separator differences.
///
/// Emby on Windows may use backslashes while the userscript sends the same
/// path with forward slashes. Normalising before comparing avoids a silent
/// miss that would cause `version_filter` to return all episodes unfiltered.
pub fn paths_equal(a: &str, b: &str) -> bool {
    a == b || a.replace('\\', "/") == b.replace('\\', "/")
}

/// Locate the currently playing episode by media source id, slash-normalized
/// file path, or case-insensitive normalized path fallback.
fn find_current<'a>(
    episodes: &'a [Item],
    file_path: &str,
    media_source_id: &str,
) -> Option<&'a Item> {
    if !media_source_id.is_empty()
        && let Some(found) = episodes.iter().find(|ep| {
            ep.media_sources
                .first()
                .is_some_and(|s| s.id == media_source_id)
        })
    {
        debug!(
            "find_current: matched by media_source_id={:?} id={:?}",
            media_source_id, found.id
        );
        return Some(found);
    }
    if !file_path.is_empty() {
        let by_path = episodes.iter().find(|ep| {
            ep.path
                .as_deref()
                .is_some_and(|p| paths_equal(p, file_path))
                || ep
                    .media_sources
                    .first()
                    .is_some_and(|s| paths_equal(&s.path, file_path))
        });
        if let Some(found) = by_path {
            debug!(
                "find_current: matched by path id={:?} path={:?}",
                found.id,
                found.path.as_deref().unwrap_or("<none>")
            );
            return Some(found);
        }
        let by_ci_path = episodes.iter().find(|ep| {
            ep.path
                .as_deref()
                .is_some_and(|p| paths_equal_case_insensitive(p, file_path))
                || ep.media_sources.first().is_some_and(|s| {
                    paths_equal_case_insensitive(&s.path, file_path)
                })
        });
        if let Some(found) = by_ci_path {
            debug!(
                "find_current: matched by case-insensitive path id={:?} path={:?}",
                found.id,
                found.path.as_deref().unwrap_or("<none>")
            );
            return Some(found);
        }
    }
    let sample: Vec<&str> = episodes
        .iter()
        .take(6)
        .map(|e| e.path.as_deref().unwrap_or("<none>"))
        .collect();
    debug!(
        "find_current: no match file_path={:?} \
         media_source_id={:?} ep_count={} \
         first_paths={:?}",
        file_path,
        media_source_id,
        episodes.len(),
        sample
    );
    None
}

/// The episodes from `ep_current` onward whose keys stay in lock-step with
/// `cut_keys` — the Python `check_ep_cur_is_sequence`.
fn sequence_from_current(
    ep_data: &[Item],
    ep_current: &Item,
    cut_keys: &[String],
) -> Vec<Item> {
    if cut_keys.len() == 1 {
        return vec![ep_current.clone()];
    }
    let Some(start) = ep_data.iter().position(|e| e == ep_current) else {
        debug!(
            "sequence_from_current: ep_current id={:?} not found \
             in ep_data ({} items) — returning empty",
            ep_current.id,
            ep_data.len()
        );
        return Vec::new();
    };
    let tail = ep_data.get(start..).unwrap_or(&[]);
    tail.iter()
        .zip(cut_keys.iter())
        .filter(|(ep, key)| episode_key(ep).as_deref() == Some(key.as_str()))
        .map(|(ep, _)| ep.clone())
        .collect()
}

/// The `official_rule` (text after the last `" - "`) and `clean_path` (text
/// after the first `E\d\d?`, dropped when too short) used by the builtin pass.
fn name_rules(file_path: &str) -> (Option<&str>, Option<String>) {
    let official = file_path.rsplit_once(" - ").map(|(_, tail)| tail);
    let clean = RegexBuilder::new(r"E\d\d?")
        .case_insensitive(true)
        .build()
        .ok()
        .and_then(|re| {
            let rest = re.splitn(file_path, 2).last().unwrap_or("").trim();
            if rest.chars().count() <= 5 {
                None
            } else {
                Some(rest.to_owned())
            }
        });
    (official, clean)
}

/// Construct a regex pattern from `cur_name` (typically a file stem or release label)
/// where season and episode markers are parameterized.
pub(crate) fn build_episode_template_regex(
    cur_name: &str,
    _parent_index: Option<i64>,
    index: Option<i64>,
) -> Option<String> {
    let mut s = cur_name.to_owned();

    // Placeholders that cannot appear in normal filenames:
    const SEASON_EP_PH: &str = "\x01SEASON_EP\x01";
    const EP_PH: &str = "\x01EP\x01";

    // 1. S02E06 / S2E6 style patterns:
    if let Ok(re_se) = RegexBuilder::new(r"s\d+[-_ ]*e\d+")
        .case_insensitive(true)
        .build()
    {
        s = re_se.replace_all(&s, SEASON_EP_PH).into_owned();
    }

    // 2. E06 / EP06 style patterns:
    if let Ok(re_e) =
        RegexBuilder::new(r"ep?\d+").case_insensitive(true).build()
    {
        s = re_e.replace_all(&s, EP_PH).into_owned();
    }

    // 3. Chinese episode notations like 第06话 / 第6集:
    if let Ok(re_zh) = RegexBuilder::new(r"第?\s*\d+\s*[话話集期]").build()
    {
        s = re_zh.replace_all(&s, EP_PH).into_owned();
    }

    // 4. Standalone episode number surrounded by delimiters (e.g. " - 06 " or "[06]"):
    // Rust regex crate does not support lookaround, so we use capture groups $1 and $2.
    if let Some(idx) = index {
        let num_pat = format!(r"([\s\-_.\[(]|^)0*{idx}([\s\-_.\])]|$)");
        if let Ok(re_num) =
            RegexBuilder::new(&num_pat).case_insensitive(true).build()
        {
            let repl = format!("${{1}}{EP_PH}${{2}}");
            s = re_num.replace_all(&s, repl.as_str()).into_owned();
        }
    }

    // If no placeholders were inserted, we cannot generalize a template.
    if !s.contains(SEASON_EP_PH) && !s.contains(EP_PH) {
        return None;
    }

    // Escape regex special chars in the template skeleton:
    let escaped = regex::escape(&s);

    // Substitute the placeholders with regex patterns:
    let escaped_se_ph = regex::escape(SEASON_EP_PH);
    let escaped_ep_ph = regex::escape(EP_PH);

    let pattern = escaped
        .replace(&escaped_se_ph, r"[sS]\d+[-_ ]*[eE]\d+")
        .replace(
            &escaped_ep_ph,
            r"(?:\d{1,4}|[eE][pP]?\d+|第?\s*\d+\s*[话話集期]?)",
        );

    Some(format!("^{pattern}$"))
}

/// Outcome of [`template_match`].
enum TemplateMatch {
    /// Every unique episode key in the season matched exactly one candidate.
    Full(Vec<Item>),
    /// A proper subset of episode keys (at least 2, including the current
    /// episode) matched uniquely.
    Partial(Vec<Item>),
}

/// Try to match the playlist using a template derived from the current episode's file stem.
///
/// Abstract the season and episode number into a regex pattern (ignoring file
/// extensions so `.mkv` / `.mp4` differences do not break matching) and collect
/// every episode in `seq_keys` that has exactly one candidate matching the
/// template. Returns [`TemplateMatch::Full`] when every key matches, or
/// [`TemplateMatch::Partial`] when at least two keys (including the current
/// episode) match uniquely.
fn template_match(
    episodes: &[Item],
    ep_current: &Item,
    seq_keys: &[String],
    file_path: &str,
) -> Option<TemplateMatch> {
    let cur_stem = stem(file_path);
    if cur_stem.is_empty() {
        return None;
    }

    let pattern = build_episode_template_regex(
        cur_stem,
        ep_current.parent_index_number,
        ep_current.index_number,
    )?;
    let re = RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()
        .ok()?;

    // Sanity check: the current episode itself must match the generated regex.
    if !re.is_match(cur_stem) {
        debug!(cur_stem = ?cur_stem, "version_filter: template_match self match failed");
        return None;
    }

    // For every key in seq_keys, find candidates matching the template.
    let mut matched = Vec::with_capacity(seq_keys.len());
    for key in seq_keys {
        let candidates: Vec<&Item> = episodes
            .iter()
            .filter(|i| episode_key(i).as_deref() == Some(key.as_str()))
            .filter(|i| {
                let candidate_stem = i.path.as_deref().map(stem).unwrap_or("");
                re.is_match(candidate_stem)
            })
            .collect();

        // Only accept unambiguous single-candidate matches per episode key.
        if candidates.len() == 1
            && let Some(first) = candidates.first()
        {
            matched.push((*first).clone());
        }
    }

    // Sanity check: must contain the current episode or an item with equal path.
    if !matched.iter().any(|i| {
        paths_equal(i.path.as_deref().unwrap_or(""), file_path)
            || i == ep_current
    }) {
        return None;
    }

    if matched.len() == seq_keys.len() {
        Some(TemplateMatch::Full(matched))
    } else if matched.len() >= 2 {
        Some(TemplateMatch::Partial(matched))
    } else {
        None
    }
}

/// The builtin substring pass over `official_rule` / `clean_path`.
///
/// Returns `Ok(full_match)` when a rule selects exactly one file per key (the
/// Python early `return`), or `Err(seq_match)` carrying the best sequence
/// match found (possibly empty) for the caller to weigh against the filter pass.
fn builtin_pass(
    episodes: &[Item],
    eps_after: &[Item],
    ep_current: &Item,
    seq_keys: &[String],
    cut_keys: &[String],
    rules: (Option<&str>, Option<String>),
) -> Result<Vec<Item>, Vec<Item>> {
    let (official, clean) = rules;
    for (scope, data, keys) in
        [("full", episodes, seq_keys), ("tail", eps_after, cut_keys)]
    {
        for (rule_name, rule) in
            [("official", official), ("clean_path", clean.as_deref())]
                .into_iter()
                .filter_map(|(n, r)| r.map(|v| (n, v)))
        {
            let matched: Vec<Item> = data
                .iter()
                .filter(|i| path_contains(i, rule))
                .cloned()
                .collect();
            debug!(
                "builtin_pass: scope={} rule_name={} rule={:?} matched={}/{}",
                scope,
                rule_name,
                rule,
                matched.len(),
                keys.len()
            );
            if matched.len() == keys.len() && keys.len() > 1 {
                debug!(
                    "builtin_pass: exact full match via {} rule={:?} ({} episodes): {:?}",
                    rule_name,
                    rule,
                    matched.len(),
                    matched
                        .iter()
                        .map(|e| e.path.as_deref().unwrap_or("?"))
                        .collect::<Vec<_>>()
                );
                return Ok(matched);
            }
            let seq = sequence_from_current(&matched, ep_current, cut_keys);
            if seq.len() >= 2 {
                debug!(
                    "builtin_pass: partial sequence via {} rule={:?} ({} episodes from current)",
                    rule_name,
                    rule,
                    seq.len()
                );
                return Err(seq);
            }
        }
    }
    debug!("builtin_pass: no rule produced a usable match, returning empty");
    Err(Vec::new())
}

/// Extract deduplicated lowercased fingerprint tokens from `text` using the
/// configured `[playlist] version_filter` regex (stripping CR/LF).
pub(crate) fn extract_filter_tokens(
    version_filter_re: &str,
    text: &str,
) -> Option<Vec<String>> {
    let ver_re = version_filter_re.trim().trim_matches('|');
    if ver_re.is_empty() {
        return Some(Vec::new());
    }
    let single_line: String = ver_re.split(['\n', '\r']).collect();
    let outer = RegexBuilder::new(&single_line)
        .case_insensitive(true)
        .build()
        .ok()?;
    if text.is_empty() {
        return Some(Vec::new());
    }
    let tokens = outer
        .find_iter(text)
        .map(|m| m.as_str().to_lowercase())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    Some(tokens)
}

/// Filter a season's episodes down to one file per episode for the playlist.
///
/// Ports `data_parser.version_filter`. Every branch degrades safely: when the
/// heuristics cannot confidently build a sequence it returns just the current
/// episode (disabling the forward playlist) or the unfiltered list, never
/// panicking. Returns the chosen episode list.
#[must_use]
pub fn version_filter(
    input: &VersionFilterInput,
    episodes: &[Item],
) -> Vec<Item> {
    if input.playlist {
        debug!(
            "version_filter: playlist mode, passing all {} episodes through",
            episodes.len()
        );
        return episodes.to_vec();
    }

    let ver_re = input.version_filter_re.trim().trim_matches('|');

    // Build per-episode keys early so multi-version detection works even when
    // ver_re is empty (needed to apply version_prefer without a regex).
    let Some(keys): Option<Vec<String>> =
        episodes.iter().map(episode_key).collect()
    else {
        debug!(
            "version_filter: some episodes have missing indices, \
             returning all {} episodes unchanged",
            episodes.len()
        );
        return episodes.to_vec();
    };
    let seq_keys = dedup_keys(&keys);
    let ep_num = seq_keys.len();

    if ep_num == episodes.len() {
        // No multi-version episodes — nothing to filter.
        debug!(
            "version_filter: {} episodes, no multi-version detected, \
             returning all unchanged",
            episodes.len()
        );
        return episodes.to_vec();
    }

    debug!(
        "version_filter: {} raw episodes / {} unique episode keys \
         (multi-version present); file_path={:?}",
        episodes.len(),
        ep_num,
        input.file_path
    );

    let Some(ep_current) =
        find_current(episodes, input.file_path, input.media_source_id)
    else {
        debug!(
            "version_filter: cannot locate current episode \
             (file_path={:?} media_source_id={:?}) \
             in multi-version path — returning all {} unchanged",
            input.file_path,
            input.media_source_id,
            episodes.len()
        );
        return episodes.to_vec();
    };
    let Some(current_key) = episode_key(ep_current) else {
        return episodes.to_vec();
    };
    let curr_count = keys.iter().filter(|k| **k == current_key).count();
    let curr_raw_index =
        keys.iter().position(|k| *k == current_key).unwrap_or(0);

    debug!(
        "version_filter: current_key={:?}, curr_count={}, curr_raw_index={}",
        current_key, curr_count, curr_raw_index
    );

    // Only the current episode is multi-version: collapse and we are done.
    let only_current_multi_version =
        episodes.len().saturating_sub(curr_count) + 1 == ep_num;
    if curr_count > 1 && only_current_multi_version {
        let mut trimmed = Vec::with_capacity(ep_num);
        let mut inserted_current = false;
        for (ep, key) in episodes.iter().zip(keys.iter()) {
            if key == &current_key {
                if !inserted_current {
                    trimmed.push(ep_current.clone());
                    inserted_current = true;
                }
            } else {
                trimmed.push(ep.clone());
            }
        }
        debug!(
            "version_filter: single multi-version episode collapsed, \
             returning {} episodes",
            trimmed.len()
        );
        return trimmed;
    }

    let has_effective_prefer =
        has_effective_version_prefer(input.version_prefer);
    let effective_mode = match input.version_selection {
        PlaylistVersionSelection::PreferOnly if !has_effective_prefer => {
            PlaylistVersionSelection::FollowWithPrefer
        }
        other => other,
    };

    if effective_mode == PlaylistVersionSelection::PreferOnly {
        let selected = version_prefer_for_playlist(
            &keys,
            episodes,
            &[],
            &current_key,
            input.file_path,
            input.media_source_id,
            input.version_prefer,
            true,
        )
        .unwrap_or_else(|| {
            fill_remaining_with_first(
                &keys,
                episodes,
                &[],
                &current_key,
                ep_current,
            )
        });
        debug!(
            "version_filter: [DECISION] prefer_only selected {} episodes: {}",
            selected.len(),
            summarize_paths(&selected)
        );
        return selected;
    }

    let prefer_enabled =
        effective_mode == PlaylistVersionSelection::FollowWithPrefer;

    let cut_start =
        seq_keys.iter().position(|k| *k == current_key).unwrap_or(0);
    let cut_keys: Vec<String> =
        seq_keys.get(cut_start..).unwrap_or(&[]).to_vec();
    let eps_after: Vec<Item> = episodes
        .iter()
        .filter(|i| episode_key(i).is_some_and(|k| cut_keys.contains(&k)))
        .cloned()
        .collect();

    // Files derived from a raw original (S01E01.mkv -> S01E01 - ver.mkv).
    if curr_count > 1 {
        let group: Vec<Item> = episodes
            .iter()
            .zip(keys.iter())
            .filter(|(_, key)| **key == current_key)
            .map(|(ep, _)| ep.clone())
            .collect();
        if let Some((shortest, true)) = shortest_episode(&group)
            && shortest.path.as_deref() == Some(input.file_path)
        {
            let raw = filter_by_raw_name(episodes);
            if let Some(idx) = raw.iter().position(|e| e == ep_current)
                && raw.get(idx + 1..).is_some_and(|r| !r.is_empty())
            {
                debug!(
                    "version_filter: raw-name derivation rule selected {} episodes",
                    raw.len()
                );
                return raw;
            }
        }
    }

    // 0. Template matching pass: derive a season/episode-agnostic template from
    // the played file's stem. Runs even when `version_filter` regex is empty.
    let template_partial: Vec<Item> = match template_match(
        episodes,
        ep_current,
        &seq_keys,
        input.file_path,
    ) {
        Some(TemplateMatch::Full(matched)) => {
            debug!(
                "version_filter: [DECISION] template full match selected {} episodes",
                matched.len()
            );
            return matched;
        }
        Some(TemplateMatch::Partial(partial)) => {
            debug!(
                "version_filter: template partial match found {}/{} episodes",
                partial.len(),
                seq_keys.len()
            );
            partial
        }
        None => Vec::new(),
    };

    // When no regex is configured, applying the filter pass would produce garbage
    // (an empty pattern matches everywhere). Combine any partial template match
    // with `version_prefer`, or deterministically pick each remaining episode's
    // first available version so episodes are neither dropped nor duplicated.
    if ver_re.is_empty() {
        debug!(
            "version_filter: no regex — trying version_prefer \
             (mode={}, {} rules, current_key={:?}, template_partial={})",
            effective_mode.as_str(),
            input.version_prefer.len(),
            current_key,
            template_partial.len()
        );
        let success_map: Vec<(String, Item)> = template_partial
            .iter()
            .filter_map(|i| episode_key(i).map(|k| (k, i.clone())))
            .collect();
        let prefer = version_prefer_for_playlist(
            &keys,
            episodes,
            &success_map,
            &current_key,
            input.file_path,
            input.media_source_id,
            input.version_prefer,
            prefer_enabled,
        );
        return match prefer {
            Some(ref p) if !p.is_empty() => {
                let selected = if template_partial.is_empty() {
                    p.clone()
                } else {
                    merge_by_key(p, &template_partial, &seq_keys)
                };
                debug!(
                    "version_filter: version_prefer selected {} episodes: {}",
                    selected.len(),
                    summarize_paths(&selected)
                );
                selected
            }
            _ => {
                let selected = fill_remaining_with_first(
                    &keys,
                    episodes,
                    &template_partial,
                    &current_key,
                    ep_current,
                );
                debug!(
                    "version_filter: [DECISION] no regex/prefer, filled {} episodes (template_partial={}): {}",
                    selected.len(),
                    template_partial.len(),
                    summarize_paths(&selected)
                );
                selected
            }
        };
    }

    // ── regex-based path (ver_re is non-empty) ────────────────────────────────

    let rules = name_rules(input.file_path);
    let builtin_res = match builtin_pass(
        episodes,
        &eps_after,
        ep_current,
        &seq_keys,
        &cut_keys,
        (rules.0, rules.1.clone()),
    ) {
        Ok(full) => {
            debug!(
                "version_filter: builtin pass (full match) selected {} episodes",
                full.len()
            );
            return full;
        }
        Err(seq) => seq,
    };

    debug!(
        "version_filter: builtin partial sequence len={}, \
         proceeding to filter-regex pass",
        builtin_res.len()
    );

    // filter-regex pass: derive tokens from the played path, keep episodes whose
    // path yields the same number of token matches. Strip both CR and LF so a
    // multi-line config (especially Windows CRLF) does not leave a stray \r
    // glued onto an alternative, which would silently never match.
    let Some(filter_tokens) = extract_filter_tokens(ver_re, input.file_path)
    else {
        debug!(
            "version_filter: invalid filter regex {:?}, filling remaining with first",
            ver_re
        );
        let matched = combine_matched(&template_partial, &[], &builtin_res);
        return fill_remaining_with_first(
            &keys,
            episodes,
            &matched,
            &current_key,
            ep_current,
        );
    };
    debug!(
        "version_filter: filter-regex extracted tokens {:?} from {:?}",
        filter_tokens, input.file_path
    );
    let ep_data: Vec<Item> = episodes
        .iter()
        .filter(|i| {
            let path = i.path.as_deref().unwrap_or("").to_lowercase();
            !filter_tokens.is_empty()
                && filter_tokens.iter().all(|t| path.contains(t))
        })
        .cloned()
        .collect();
    debug!(
        "version_filter: filter-regex result: {}/{} episodes matched tokens {:?} \
         (need {} unique for exact)",
        ep_data.len(),
        episodes.len(),
        filter_tokens,
        ep_num
    );
    let ep_data_unique_keys =
        ep_data.iter().filter_map(episode_key).collect::<Vec<_>>();
    if ep_data.len() == ep_num
        && dedup_keys(&ep_data_unique_keys).len() == ep_num
    {
        debug!(
            "version_filter: [DECISION] filter-regex exact match, \
             locked {} episodes via tokens {:?}",
            ep_data.len(),
            filter_tokens
        );
        return ep_data;
    }

    let unique_filter_matches = unique_per_key(&ep_data);
    let mut success_map: Vec<(String, Item)> = unique_filter_matches
        .iter()
        .filter_map(|i| episode_key(i).map(|k| (k, i.clone())))
        .collect();
    if !template_partial.is_empty() {
        for item in &template_partial {
            if let Some(k) = episode_key(item)
                && !success_map.iter().any(|(existing, _)| existing == &k)
            {
                success_map.push((k, item.clone()));
            }
        }
    }
    let prefer = version_prefer_for_playlist(
        &keys,
        episodes,
        &success_map,
        &current_key,
        input.file_path,
        input.media_source_id,
        input.version_prefer,
        prefer_enabled,
    );
    let has_prefer = prefer.as_ref().is_some_and(|p| !p.is_empty());
    debug!(
        "version_filter: version_prefer has_prefer={}, ep_data={}, builtin_res={}, template_partial={}",
        has_prefer,
        ep_data.len(),
        builtin_res.len(),
        template_partial.len()
    );

    let seq_res = if ep_data.is_empty() {
        Vec::new()
    } else {
        sequence_from_current(&ep_data, ep_current, &cut_keys)
    };

    if !has_prefer {
        let matched = combine_matched(
            &template_partial,
            &unique_filter_matches,
            &builtin_res,
        );
        let selected = fill_remaining_with_first(
            &keys,
            episodes,
            &matched,
            &current_key,
            ep_current,
        );
        debug!(
            "version_filter: [DECISION] follow_only/no-prefer filled {} episodes: {}",
            selected.len(),
            summarize_paths(&selected)
        );
        return selected;
    }

    let prefer = prefer.unwrap_or_default();
    if !template_partial.is_empty()
        && template_partial.len() >= seq_res.len()
        && template_partial.len() >= builtin_res.len()
    {
        let merged = merge_by_key(&prefer, &template_partial, &seq_keys);
        debug!(
            "version_filter: [DECISION] merged template_partial({} eps)+prefer -> {} episodes: {}",
            template_partial.len(),
            merged.len(),
            summarize_paths(&merged)
        );
        return merged;
    }
    let filter_res = if seq_res.len() > builtin_res.len() {
        seq_res
    } else {
        builtin_res
    };
    if filter_res.len() <= 1 {
        debug!(
            "version_filter: filter_res too small, returning version_prefer \
             result ({} episodes)",
            prefer.len()
        );
        return prefer;
    }
    let merged = merge_prefer(&prefer, &filter_res, &seq_keys);
    debug!(
        "version_filter: [DECISION] merged filter({} eps)+prefer -> {} episodes: {}",
        filter_res.len(),
        merged.len(),
        summarize_paths(&merged)
    );
    merged
}

/// Keep only items whose `episode_key` appears exactly once in `items`
/// (dropping ambiguous multi-version matches for the same episode).
fn unique_per_key(items: &[Item]) -> Vec<Item> {
    let keys: Vec<Option<String>> = items.iter().map(episode_key).collect();
    items
        .iter()
        .zip(keys.iter())
        .filter(|(_, key)| {
            key.as_deref().is_some_and(|k| {
                keys.iter()
                    .filter(|other| other.as_deref() == Some(k))
                    .count()
                    == 1
            })
        })
        .map(|(item, _)| item.clone())
        .collect()
}

/// Combine partial current-version matches in priority order:
/// `template_partial` > `unique_filter_matches` > `builtin_res`.
fn combine_matched(
    template_partial: &[Item],
    unique_filter_matches: &[Item],
    builtin_res: &[Item],
) -> Vec<Item> {
    let mut combined: Vec<Item> = Vec::new();
    for list in [template_partial, unique_filter_matches, builtin_res] {
        for item in list {
            let Some(k) = episode_key(item) else {
                continue;
            };
            if !combined.iter().any(|existing| {
                episode_key(existing).as_deref() == Some(k.as_str())
            }) {
                combined.push(item.clone());
            }
        }
    }
    combined
}

/// Collapse `episodes` to exactly one version per unique episode key without
/// using `version_prefer`: keep `ep_current` for `current_key`, keep any
/// matched item from `matched`, and deterministically pick the first available
/// version for every remaining episode.
fn fill_remaining_with_first(
    keys: &[String],
    episodes: &[Item],
    matched: &[Item],
    current_key: &str,
    ep_current: &Item,
) -> Vec<Item> {
    let groups = group_by_key(keys, episodes);
    let mut result = Vec::with_capacity(groups.len());
    for (key, sources) in groups {
        let Some(first) = sources.first() else {
            continue;
        };
        if sources.len() == 1 {
            result.push((*first).clone());
            continue;
        }
        if key == current_key {
            result.push(ep_current.clone());
        } else if let Some(found) = matched
            .iter()
            .find(|item| episode_key(item).as_deref() == Some(key.as_str()))
        {
            result.push(found.clone());
        } else {
            result.push((*first).clone());
        }
    }
    result
}

/// Render episode paths for a debug log, truncating once the rendered list
/// passes `MAX_CHARS` characters of content. Remaining entries collapse into a
/// trailing `... and N more`, so a large season logs a bounded line instead of
/// dumping every path.
fn summarize_paths(items: &[Item]) -> String {
    const MAX_CHARS: usize = 1200;
    let mut out = String::from("[");
    let mut used = 0usize;
    let mut shown = 0usize;
    for (i, item) in items.iter().enumerate() {
        let path = item.path.as_deref().unwrap_or("?");
        let piece = if i == 0 {
            format!("{path:?}")
        } else {
            format!(", {path:?}")
        };
        let piece_chars = piece.chars().count();
        // Always show the first entry; stop once the budget is exceeded.
        if i > 0 && used + piece_chars > MAX_CHARS {
            break;
        }
        out.push_str(&piece);
        used += piece_chars;
        shown += 1;
    }
    let remaining = items.len() - shown;
    if remaining > 0 {
        out.push_str(&format!(", ... and {remaining} more"));
    }
    out.push(']');
    out
}

/// Splice `filter_res` into `prefer` between the prefer entries before its
/// first key and after its last key (the Python tail combination).
fn merge_prefer(
    prefer: &[Item],
    filter_res: &[Item],
    seq_keys: &[String],
) -> Vec<Item> {
    let first_key = filter_res.first().and_then(episode_key);
    let last_key = filter_res.last().and_then(episode_key);
    let first_index = first_key
        .as_deref()
        .and_then(|k| seq_keys.iter().position(|s| s.as_str() == k))
        .unwrap_or(0);
    let last_index = last_key
        .as_deref()
        .and_then(|k| seq_keys.iter().position(|s| s.as_str() == k))
        .unwrap_or(0);
    debug!(
        "merge_prefer: prefer={} filter_res={} seq_keys={} \
         first_key={:?} last_key={:?} first_index={} last_index={}",
        prefer.len(),
        filter_res.len(),
        seq_keys.len(),
        first_key,
        last_key,
        first_index,
        last_index
    );
    let head = prefer.get(..first_index).unwrap_or(&[]);
    let tail = prefer.get(last_index + 1..).unwrap_or(&[]);
    let mut res = head.to_vec();
    res.extend(filter_res.iter().cloned());
    res.extend(tail.iter().cloned());
    res
}

/// Merge per-key matched items with `prefer`, preserving `seq_keys` order.
///
/// Unlike [`merge_prefer`] (which splices a single contiguous range), this
/// handles non-contiguous partial matches without dropping intermediate keys.
fn merge_by_key(
    prefer: &[Item],
    matched: &[Item],
    seq_keys: &[String],
) -> Vec<Item> {
    let mut res = Vec::with_capacity(seq_keys.len());
    for key in seq_keys {
        if let Some(item) = matched
            .iter()
            .find(|i| episode_key(i).as_deref() == Some(key.as_str()))
        {
            res.push(item.clone());
        } else if let Some(item) = prefer
            .iter()
            .find(|i| episode_key(i).as_deref() == Some(key.as_str()))
        {
            res.push(item.clone());
        }
    }
    res
}

/// Deduplicate keys preserving first-seen order (Python `dict.fromkeys`).
fn dedup_keys(keys: &[String]) -> Vec<String> {
    let mut seen = Vec::new();
    for key in keys {
        if !seen.contains(key) {
            seen.push(key.clone());
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(id: &str, parent: i64, index: i64, path: &str) -> Item {
        Item {
            id: id.to_owned(),
            path: Some(path.to_owned()),
            parent_index_number: Some(parent),
            index_number: Some(index),
            ..Item::default()
        }
    }

    #[test]
    fn summarize_paths_truncates_when_over_budget() {
        let items: Vec<Item> = (0..300)
            .map(|i| {
                ep(
                    &i.to_string(),
                    5,
                    i,
                    &format!("/mnt/media/season5/episode_number_{i:04}.mkv"),
                )
            })
            .collect();
        let s = summarize_paths(&items);
        // Tail collapses into a single "... and N more" marker.
        assert!(s.contains("... and"));
        assert!(s.contains("more"));
        // Far smaller than dumping all 300 paths, with a small overhead margin.
        assert!(s.chars().count() < 1400, "len was {}", s.chars().count());
    }

    #[test]
    fn summarize_paths_shows_short_lists_in_full() {
        let items = vec![ep("1", 5, 1, "/m/a.mkv"), ep("2", 5, 2, "/m/b.mkv")];
        let s = summarize_paths(&items);
        assert!(!s.contains("... and"));
        assert!(s.contains("/m/a.mkv"));
        assert!(s.contains("/m/b.mkv"));
    }

    #[test]
    fn episode_key_requires_both_indices() {
        assert_eq!(
            episode_key(&ep("1", 1, 2, "/m/x.mkv")).as_deref(),
            Some("1-2")
        );
        let mut missing = ep("1", 1, 2, "/m/x.mkv");
        missing.index_number = None;
        assert!(episode_key(&missing).is_none());
    }

    #[test]
    fn shortest_episode_detects_real_derivations() {
        // "S01E01.mkv" is the raw; "S01E01 - VCB.mkv" derives from its stem.
        let eps = vec![
            ep("a", 1, 1, "/m/S01E01 - VCB.mkv"),
            ep("b", 1, 1, "/m/S01E01.mkv"),
        ];
        let (chosen, is_real_raw) = shortest_episode(&eps).expect("non-empty");
        assert_eq!(chosen.id, "b");
        assert!(is_real_raw);
    }

    #[test]
    fn shortest_episode_flags_unrelated_names() {
        let eps = vec![
            ep("a", 1, 1, "/m/Apple.mkv"),
            ep("b", 1, 1, "/m/Banana.mkv"),
        ];
        let (chosen, is_real_raw) = shortest_episode(&eps).expect("non-empty");
        assert_eq!(chosen.id, "a"); // shorter basename
        assert!(!is_real_raw);
    }

    #[test]
    fn filter_by_raw_name_keeps_one_per_episode() {
        let eps = vec![
            ep("a1", 1, 1, "/m/S01E01.mkv"),
            ep("a2", 1, 1, "/m/S01E01 - VCB.mkv"),
            ep("b1", 1, 2, "/m/S01E02.mkv"),
        ];
        let res = filter_by_raw_name(&eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "b1"]);
    }

    #[test]
    fn filter_by_raw_name_stops_at_unrelated_episode() {
        let eps = vec![
            ep("a1", 1, 1, "/m/S01E01.mkv"),
            ep("a2", 1, 1, "/m/S01E01 - VCB.mkv"),
            ep("b1", 1, 2, "/m/Apple.mkv"),
            ep("b2", 1, 2, "/m/Banana.mkv"),
        ];
        let res = filter_by_raw_name(&eps);
        // Episode 1 collapses; episode 2 is not a clean derivation -> stop.
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["a1"]);
    }

    fn input<'a>(
        file_path: &'a str,
        ver_re: &'a str,
    ) -> VersionFilterInput<'a> {
        VersionFilterInput {
            file_path,
            playlist: false,
            version_filter_re: ver_re,
            media_source_id: "",
            version_prefer: &[],
            version_selection: PlaylistVersionSelection::FollowOnly,
        }
    }

    #[test]
    fn no_multi_version_passes_through() {
        let eps = vec![
            ep("a", 1, 1, "/m/S01E01.mkv"),
            ep("b", 1, 2, "/m/S01E02.mkv"),
        ];
        let res = version_filter(&input("/m/S01E01.mkv", "1080p|720p"), &eps);
        assert_eq!(res.len(), 2);
    }

    #[test]
    fn official_rule_selects_one_per_episode() {
        let eps = vec![
            ep("a1", 1, 1, "/m/Show S01E01 - 1080p.mkv"),
            ep("a2", 1, 1, "/m/Show S01E01 - 720p.mkv"),
            ep("b1", 1, 2, "/m/Show S01E02 - 1080p.mkv"),
            ep("b2", 1, 2, "/m/Show S01E02 - 720p.mkv"),
        ];
        let res = version_filter(
            &input("/m/Show S01E01 - 1080p.mkv", "1080p|720p"),
            &eps,
        );
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "b1"]);
    }

    #[test]
    fn unmatched_disables_playlist_to_current_only() {
        // Under FollowOnly, unmatched sibling episodes deterministically fall
        // back to their first available version rather than truncating the
        // playlist to the current episode only (unified with alternate path).
        let eps = vec![
            ep("a1", 1, 1, "/m/x1.mkv"),
            ep("b1", 1, 2, "/m/y1.mkv"),
            ep("b2", 1, 2, "/m/y2.mkv"),
        ];
        let res = version_filter(&input("/m/x1.mkv", "1080p"), &eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "b1"]);
    }

    #[test]
    fn crlf_in_filter_regex_matches_like_single_line() {
        // A Windows CRLF (or any multi-line) filter must behave exactly like
        // the same pattern written on one line: the alternative after the line
        // break must not carry a stray \r that would never match a file path.
        let eps = vec![
            ep("a1", 1, 1, "/m/Show S01E01 - 1080p.mkv"),
            ep("a2", 1, 1, "/m/Show S01E01 - 720p.mkv"),
            ep("b1", 1, 2, "/m/Show S01E02 - 1080p.mkv"),
            ep("b2", 1, 2, "/m/Show S01E02 - 720p.mkv"),
        ];
        let ids = |res: Vec<Item>| -> Vec<String> {
            res.iter().map(|e| e.id.clone()).collect()
        };
        let crlf_ids = ids(version_filter(
            &input("/m/Show S01E01 - 720p.mkv", "1080p|\r\n720p"),
            &eps,
        ));
        let single_ids = ids(version_filter(
            &input("/m/Show S01E01 - 720p.mkv", "1080p|720p"),
            &eps,
        ));
        assert_eq!(crlf_ids, single_ids);
        assert_eq!(single_ids, vec!["a2".to_owned(), "b2".to_owned()]);
    }

    #[test]
    fn empty_filter_or_playlist_passes_through() {
        let eps = vec![ep("a", 1, 1, "/m/a.mkv")];
        assert_eq!(version_filter(&input("/m/a.mkv", ""), &eps).len(), 1);
        let mut pl = input("/m/a.mkv", "1080p");
        pl.playlist = true;
        assert_eq!(version_filter(&pl, &eps).len(), 1);
    }

    #[test]
    fn template_match_sword_isekai_double_dash_with_tg_and_open() {
        // Reproduces the exact user issue from "转生成为魔剑 (2022)":
        // Filenames contain double dashes and Chinese characters, with both Open and TG versions.
        let mut eps = Vec::new();
        for i in 1..=6 {
            let open_id = format!("open_{i}");
            let open_path = format!(
                "/root/media/emby/ANiStrmEm/Season 2/S02E0{i} - [ANi] 轉生就是劍 第二季 - 0{i} [1080P][Baha][WEB-DL][AAC AVC][CHT].mp4.strm"
            );
            eps.push(ep(&open_id, 2, i, &open_path));

            let tg_id = format!("tg_{i}");
            let tg_path = format!(
                "/root/media/emby/ANiStrmEm/Season 2/S02E0{i} - [ANi] 轉生就是劍 第二季 - 0{i} [1080P][Baha][WEB-DL][AAC AVC][CHT].mp4_TG.strm"
            );
            eps.push(ep(&tg_id, 2, i, &tg_path));
        }

        let played_tg_ep6 = "/root/media/emby/ANiStrmEm/Season 2/S02E06 - [ANi] 轉生就是劍 第二季 - 06 [1080P][Baha][WEB-DL][AAC AVC][CHT].mp4_TG.strm";

        // Even with a default filter regex that has no TG/Open keywords:
        let res = version_filter(
            &input(played_tg_ep6, "喵萌奶茶屋|爱恋字幕社|1080p"),
            &eps,
        );

        assert_eq!(res.len(), 6, "Must select all 6 episodes");
        let matched_ids: Vec<&str> =
            res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            matched_ids,
            vec!["tg_1", "tg_2", "tg_3", "tg_4", "tg_5", "tg_6"],
            "All selected episodes must be TG version, exactly matching played episode 6"
        );
    }

    #[test]
    fn template_match_cross_season_continuous_playlist() {
        let eps = vec![
            ep("s1_e1", 1, 1, "/media/Show S01E01 [1080p][TG].mkv"),
            ep("s1_e1_alt", 1, 1, "/media/Show S01E01 [720p].mkv"),
            ep("s2_e1", 2, 1, "/media/Show S02E01 [1080p][TG].mkv"),
            ep("s2_e1_alt", 2, 1, "/media/Show S02E01 [720p].mkv"),
        ];

        let played = "/media/Show S02E01 [1080p][TG].mkv";
        let res = version_filter(&input(played, "1080p"), &eps);
        assert_eq!(res.len(), 2);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["s1_e1", "s2_e1"]);
    }

    #[test]
    fn filter_regex_all_tokens_subset_match() {
        // When played file matches two tokens (Baha and WEB-DL),
        // another episode having ONLY Baha must NOT be matched.
        let eps = vec![
            ep("ep1_both", 1, 1, "/media/Show S01E01 [Baha][WEB-DL].mkv"),
            ep("ep1_baha_only", 1, 1, "/media/Show S01E01 [Baha].mkv"),
            ep("ep2_both", 1, 2, "/media/Show S01E02 [Baha][WEB-DL].mkv"),
            ep("ep2_baha_only", 1, 2, "/media/Show S01E02 [Baha].mkv"),
        ];

        let played = "/media/Show S01E01 [Baha][WEB-DL].mkv";
        let res = version_filter(&input(played, "Baha|WEB-DL"), &eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["ep1_both", "ep2_both"]);
    }

    #[test]
    fn template_match_runs_with_empty_filter_and_ignores_extension() {
        let eps = vec![
            ep(
                "e1_plain",
                3,
                1,
                "/m/Show - S03E01 - 1080p - WEB - x264.mp4",
            ),
            ep(
                "e1_chd",
                3,
                1,
                "/m/Show - S03E01 - 1080p - WEB-DL - x264 - CHDWEB.mkv",
            ),
            ep(
                "e2_plain",
                3,
                2,
                "/m/Show - S03E02 - 1080p - WEB - x264.mkv",
            ),
            ep(
                "e2_chd",
                3,
                2,
                "/m/Show - S03E02 - 1080p - WEB-DL - x264 - CHDWEB.mkv",
            ),
        ];
        let prefer = vec!["CHDWEB".to_owned()];
        let vf_in = VersionFilterInput {
            file_path: "/m/Show - S03E02 - 1080p - WEB - x264.mkv",
            playlist: false,
            version_filter_re: "",
            media_source_id: "",
            version_prefer: &prefer,
            version_selection: PlaylistVersionSelection::FollowWithPrefer,
        };
        let res = version_filter(&vf_in, &eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["e1_plain", "e2_plain"]);
    }

    #[test]
    fn template_partial_match_merges_missing_episode_from_prefer() {
        let eps = vec![
            ep(
                "e1_plain",
                3,
                1,
                "/m/Show - S03E01 - 1080p - WEB - x264.mkv",
            ),
            ep(
                "e1_chd",
                3,
                1,
                "/m/Show - S03E01 - 1080p - WEB-DL - x264 - CHDWEB.mkv",
            ),
            // Episode 2 has no plain x264 version -> filled by prefer (CHDWEB).
            ep("e2_hevc", 3, 2, "/m/Show - S03E02 - 720p - WEB - HEVC.mkv"),
            ep(
                "e2_chd",
                3,
                2,
                "/m/Show - S03E02 - 1080p - WEB-DL - x264 - CHDWEB.mkv",
            ),
            ep(
                "e3_plain",
                3,
                3,
                "/m/Show - S03E03 - 1080p - WEB - x264.mkv",
            ),
            ep(
                "e3_chd",
                3,
                3,
                "/m/Show - S03E03 - 1080p - WEB-DL - x264 - CHDWEB.mkv",
            ),
        ];
        let prefer = vec!["CHDWEB".to_owned()];
        let vf_in = VersionFilterInput {
            file_path: "/m/Show - S03E03 - 1080p - WEB - x264.mkv",
            playlist: false,
            version_filter_re: "1080p|WEB|x264",
            media_source_id: "",
            version_prefer: &prefer,
            version_selection: PlaylistVersionSelection::FollowWithPrefer,
        };
        let res = version_filter(&vf_in, &eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["e1_plain", "e2_chd", "e3_plain"]);
    }

    fn ep_with_source(
        id: &str,
        parent: i64,
        index: i64,
        source_id: &str,
        source_name: &str,
        path: &str,
    ) -> Item {
        Item {
            id: id.to_owned(),
            name: Some(format!("Episode {index}")),
            parent_index_number: Some(parent),
            index_number: Some(index),
            path: Some(path.to_owned()),
            run_time_ticks: Some(12_000_000_000),
            media_sources: vec![crate::dto::MediaSource {
                id: source_id.to_owned(),
                item_id: Some(id.to_owned()),
                name: source_name.to_owned(),
                path: path.to_owned(),
                run_time_ticks: Some(12_000_000_000),
                ..crate::dto::MediaSource::default()
            }],
            ..Item::default()
        }
    }

    #[test]
    fn prefer_only_ep1_baha_picks_lolihouse_for_later_and_skips_short_raw_lock()
    {
        // Ep1 has short name `Show - 01.mkv` (played) + derived `[LoliHouse]`,
        // Ep2 has `Show - 02.mkv` + `Show - 02 [LoliHouse].mkv` (which would
        // trigger `filter_by_raw_name` under follow modes),
        // Ep3 has only unmatched versions -> falls back to first.
        let eps = vec![
            ep_with_source(
                "1_short",
                1,
                1,
                "ms_1s",
                "Baha",
                "/m/Show - 01.mkv",
            ),
            ep_with_source(
                "1_loli",
                1,
                1,
                "ms_1l",
                "1080p",
                "/m/Show - 01 [LoliHouse].mkv",
            ),
            ep_with_source(
                "2_short",
                1,
                2,
                "ms_2s",
                "Baha",
                "/m/Show - 02.mkv",
            ),
            ep_with_source(
                "2_loli",
                1,
                2,
                "ms_2l",
                "1080p",
                "/m/Show - 02 [LoliHouse].mkv",
            ),
            ep_with_source(
                "3_first",
                1,
                3,
                "ms_3a",
                "720p",
                "/m/Show - 03 [Other].mkv",
            ),
            ep_with_source(
                "3_second",
                1,
                3,
                "ms_3b",
                "1080p",
                "/m/Show - 03 [Raw].mkv",
            ),
        ];
        let prefer = vec![" [LoliHouse] ".to_owned(), "baha".to_owned()];
        let vf_in = VersionFilterInput {
            file_path: "/m/Show - 01.mkv",
            playlist: false,
            version_filter_re: "Baha|LoliHouse",
            media_source_id: "ms_1s",
            version_prefer: &prefer,
            version_selection: PlaylistVersionSelection::PreferOnly,
        };
        let res = version_filter(&vf_in, &eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["1_short", "2_loli", "3_first"]);
    }

    #[test]
    fn prefer_only_middle_episode_picks_earlier_and_later_with_tie_break() {
        let eps = vec![
            ep_with_source(
                "1_baha",
                1,
                1,
                "ms_1b",
                "Baha",
                "/m/Show - S01E01 [Baha].mkv",
            ),
            ep_with_source(
                "1_loli_1",
                1,
                1,
                "ms_1l1",
                "1080p",
                "/m/[LoliHouse] Show - S01E01 [v1].mkv",
            ),
            ep_with_source(
                "1_loli_2",
                1,
                1,
                "ms_1l2",
                "1080p",
                "/m/[LoliHouse] Show - S01E01 [v2].mkv",
            ),
            ep_with_source(
                "2_baha",
                1,
                2,
                "ms_2b",
                "Baha",
                "/m/Show - S01E02 [Baha].mkv",
            ),
            ep_with_source(
                "2_loli_1",
                1,
                2,
                "ms_2l1",
                "1080p",
                "/m/[LoliHouse] Show - S01E02 [v1].mkv",
            ),
            ep_with_source(
                "3_baha",
                1,
                3,
                "ms_3b",
                "Baha",
                "/m/Show - S01E03 [Baha].mkv",
            ),
            ep_with_source(
                "3_loli_1",
                1,
                3,
                "ms_3l1",
                "1080p",
                "/m/[LoliHouse] Show - S01E03 [v1].mkv",
            ),
            ep_with_source(
                "3_loli_2",
                1,
                3,
                "ms_3l2",
                "1080p",
                "/m/[LoliHouse] Show - S01E03 [v2].mkv",
            ),
        ];
        let prefer = vec!["[LoliHouse]".to_owned(), "baha".to_owned()];
        let vf_in = VersionFilterInput {
            file_path: r"\m\show - s01e02 [baha].mkv",
            playlist: false,
            version_filter_re: "Baha|LoliHouse",
            media_source_id: "ms_2b",
            version_prefer: &prefer,
            version_selection: PlaylistVersionSelection::PreferOnly,
        };
        let res = version_filter(&vf_in, &eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["1_loli_1", "2_baha", "3_loli_1"]);
    }

    #[test]
    fn prefer_only_blank_rules_degrades_to_follow_current() {
        let eps = vec![
            ep("1_loli", 1, 1, "/m/Show - S01E01 - LoliHouse.mkv"),
            ep("1_baha", 1, 1, "/m/Show - S01E01 - Baha.mkv"),
            ep("2_loli", 1, 2, "/m/Show - S01E02 - LoliHouse.mkv"),
            ep("2_baha", 1, 2, "/m/Show - S01E02 - Baha.mkv"),
        ];
        for blank in [vec![], vec!["".to_owned(), "   ".to_owned()]] {
            let vf_in = VersionFilterInput {
                file_path: "/m/Show - S01E01 - Baha.mkv",
                playlist: false,
                version_filter_re: "",
                media_source_id: "",
                version_prefer: &blank,
                version_selection: PlaylistVersionSelection::PreferOnly,
            };
            let res = version_filter(&vf_in, &eps);
            let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, vec!["1_baha", "2_baha"]);
        }
    }

    #[test]
    fn follow_only_empty_filter_deduplicates_unmatched_to_first() {
        let eps = vec![
            ep("1_a", 1, 1, "/m/alpha.mkv"),
            ep("2_first", 1, 2, "/m/beta_v1.mkv"),
            ep("2_second", 1, 2, "/m/beta_v2_LoliHouse.mkv"),
        ];
        let prefer = vec!["LoliHouse".to_owned()];
        let vf_in = VersionFilterInput {
            file_path: "/m/alpha.mkv",
            playlist: false,
            version_filter_re: "",
            media_source_id: "",
            version_prefer: &prefer,
            version_selection: PlaylistVersionSelection::FollowOnly,
        };
        let res = version_filter(&vf_in, &eps);
        let ids: Vec<&str> = res.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["1_a", "2_first"]);
    }

    #[test]
    fn alternate_and_legacy_paths_match_identically_across_all_three_modes() {
        use crate::alternate::assemble_episodes_alt;
        use crate::list_episodes::{ListContext, assemble_episodes};
        use crate::parse::EmbyParseConfig;
        use etlp_core::{PlaybackData, Server};

        // Ep1 only has Baha; Ep2 has Baha + [LoliHouse] (with MediaSource.Name="1080p");
        // Ep3 has neither Baha nor [LoliHouse] -> unmatched fallback to first.
        let item_1_baha = ep_with_source(
            "1_baha",
            1,
            1,
            "ms_1_baha",
            "1080p",
            "/m/Show - S01E01 [Baha].mkv",
        );
        let item_2_baha = ep_with_source(
            "2_baha",
            1,
            2,
            "ms_2_baha",
            "1080p",
            "/m/Show - S01E02 [Baha].mkv",
        );
        let item_2_loli = ep_with_source(
            "2_loli",
            1,
            2,
            "ms_2_loli",
            "1080p",
            "/m/[LoliHouse] Show - S01E02.mkv",
        );
        let item_3_first = ep_with_source(
            "3_first",
            1,
            3,
            "ms_3_first",
            "1080p",
            "/m/Show - S01E03 [Other].mkv",
        );
        let item_3_vcb = ep_with_source(
            "3_vcb",
            1,
            3,
            "ms_3_vcb",
            "1080p",
            "/m/Show - S01E03 [VCB].mkv",
        );
        let legacy_items = vec![
            item_1_baha.clone(),
            item_2_baha.clone(),
            item_2_loli.clone(),
            item_3_first.clone(),
            item_3_vcb.clone(),
        ];

        let mut alt_ep2_sources = Vec::new();
        alt_ep2_sources.extend(item_2_baha.media_sources.iter().cloned());
        alt_ep2_sources.extend(item_2_loli.media_sources.iter().cloned());
        let mut alt_ep3_sources = Vec::new();
        alt_ep3_sources.extend(item_3_first.media_sources.iter().cloned());
        alt_ep3_sources.extend(item_3_vcb.media_sources.iter().cloned());
        let alt_items = vec![
            item_1_baha,
            Item {
                id: "ep2".into(),
                name: Some("Episode 2".to_owned()),
                parent_index_number: Some(1),
                index_number: Some(2),
                run_time_ticks: Some(12_000_000_000),
                media_sources: alt_ep2_sources,
                ..Item::default()
            },
            Item {
                id: "ep3".into(),
                name: Some("Episode 3".to_owned()),
                parent_index_number: Some(1),
                index_number: Some(3),
                run_time_ticks: Some(12_000_000_000),
                media_sources: alt_ep3_sources,
                ..Item::default()
            },
        ];

        let played = PlaybackData {
            server: Server::Emby,
            scheme: "https".into(),
            netloc: "h:8096".into(),
            api_key: "KEY".into(),
            device_id: "DEV".into(),
            play_session_id: "ps".into(),
            server_version: "4.9.5.0".into(),
            media_source_id: "ms_1_baha".into(),
            file_path: "/m/Show - S01E01 [Baha].mkv".into(),
            season_number: Some(1),
            index: Some(1),
            ..PlaybackData::default()
        };

        for (mode, expected) in [
            (
                PlaylistVersionSelection::FollowOnly,
                vec!["1_baha", "2_baha", "3_first"],
            ),
            (
                PlaylistVersionSelection::FollowWithPrefer,
                vec!["1_baha", "2_baha", "3_vcb"],
            ),
            (
                PlaylistVersionSelection::PreferOnly,
                vec!["1_baha", "2_loli", "3_vcb"],
            ),
        ] {
            let cfg = EmbyParseConfig {
                version_filter: "Baha|LoliHouse|VCB".into(),
                version_prefer: vec!["[LoliHouse]".into(), "VCB".into()],
                playlist_version_selection: mode,
                ..EmbyParseConfig::default()
            };
            let ctx = ListContext {
                base: &played,
                episodes_info: &[],
                season_id: "s1",
                playlist: false,
                config: &cfg,
            };
            let alt_ids: Vec<String> = assemble_episodes_alt(&ctx, &alt_items)
                .into_iter()
                .map(|p| p.item_id)
                .collect();
            let leg_ids: Vec<String> = assemble_episodes(&ctx, &legacy_items)
                .into_iter()
                .map(|p| p.item_id)
                .collect();
            assert_eq!(alt_ids, expected, "alternate mismatch for {mode:?}");
            assert_eq!(leg_ids, expected, "legacy mismatch for {mode:?}");
        }
    }
}
