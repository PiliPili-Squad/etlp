//! Version selection and comparison.
//!
//! * [`has_effective_version_prefer`] / [`find_preferred_index`] provide
//!   unified case-insensitive literal substring matching across candidate
//!   targets without string-concatenation index drift.
//! * [`select_version_index`] reproduces `version_prefer_emby`: given the
//!   per-source file names and the user's ordered preference keywords, pick the
//!   index of the source matching the highest-priority keyword.
//! * [`match_version_range`] reproduces `match_version_range`: whether a dotted
//!   version string falls within an inclusive `min-max` range.

/// Whether `rules` contains at least one non-whitespace preference keyword.
#[must_use]
pub fn has_effective_version_prefer(rules: &[String]) -> bool {
    rules.iter().any(|r| !r.trim().is_empty())
}

/// Pick the first candidate index matching the highest-priority non-blank rule
/// via case-insensitive literal substring matching.
///
/// Each entry in `candidate_targets` holds the pre-lowercased searchable
/// strings for one candidate (e.g. `[media_source_name, file_basename]`).
/// When multiple candidates match the same rule, the first candidate in slice
/// order wins. Returns `None` when `candidate_targets` is empty or no non-blank
/// rule matches.
#[must_use]
pub fn find_preferred_index<S, C>(
    candidate_targets: &[C],
    rules: &[String],
) -> Option<usize>
where
    S: AsRef<str>,
    C: AsRef<[S]>,
{
    if candidate_targets.is_empty() {
        return None;
    }
    for rule in rules {
        let needle = rule.trim().to_lowercase();
        if needle.is_empty() {
            continue;
        }
        if let Some(idx) = candidate_targets.iter().position(|targets| {
            targets.as_ref().iter().any(|target| {
                let text = target.as_ref();
                !text.is_empty() && text.contains(&needle)
            })
        }) {
            return Some(idx);
        }
    }
    None
}

/// Pick the source index preferred by the ordered `rules` keywords.
///
/// Each non-blank rule is trimmed and matched as a case-insensitive literal
/// substring against each candidate name in order; the highest-priority
/// matching rule wins, breaking ties by earliest candidate index. Returns `0`
/// when `rules` has no effective keywords or nothing matches.
#[must_use]
pub fn select_version_index(names: &[String], rules: &[String]) -> usize {
    if rules.is_empty() || names.is_empty() {
        return 0;
    }
    let targets: Vec<[String; 1]> =
        names.iter().map(|n| [n.to_lowercase()]).collect();
    find_preferred_index(&targets, rules).unwrap_or(0)
}

/// Parse a dotted version into numeric components, ignoring non-numeric parts.
fn parse_version(version: &str) -> Vec<i64> {
    version
        .split('.')
        .map(|part| part.trim().parse::<i64>().unwrap_or(0))
        .collect()
}

/// Compare two dotted versions component-wise (shorter is zero-padded).
fn compare_version(a: &str, b: &str) -> std::cmp::Ordering {
    let (va, vb) = (parse_version(a), parse_version(b));
    let max = va.len().max(vb.len());
    for i in 0..max {
        let x = va.get(i).copied().unwrap_or(0);
        let y = vb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

/// Whether `version` is within the inclusive `min-max` range
/// (e.g. `"4.6.7.0-4.7.14.0"`). Malformed ranges yield `false`.
#[must_use]
pub fn match_version_range(version: &str, range: &str) -> bool {
    let Some((min, max)) = range.trim().split_once('-') else {
        return false;
    };
    compare_version(version, min.trim()).is_ge()
        && compare_version(version, max.trim()).is_le()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_lowercase()).collect()
    }

    fn rules(items: &[&str]) -> Vec<String> {
        items.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn empty_rules_pick_first() {
        let n = names(&["a.vcb.mkv", "b.baha.mkv"]);
        assert_eq!(select_version_index(&n, &[]), 0);
    }

    #[test]
    fn picks_highest_priority_rule_source() {
        // Priority order: vcb before baha; baha source is index 1.
        let n = names(&["ep01.Baha.mkv", "ep01.VCB.mkv"]);
        let r = rules(&["vcb", "baha"]);
        assert_eq!(select_version_index(&n, &r), 1);
    }

    #[test]
    fn falls_back_to_first_on_no_match() {
        let n = names(&["ep01.GroupA.mkv", "ep01.GroupB.mkv"]);
        let r = rules(&["nonexistent"]);
        assert_eq!(select_version_index(&n, &r), 0);
    }

    #[test]
    fn earlier_rule_wins_over_later_even_if_later_is_index_zero() {
        // "baha" is index 0, "vcb" is index 1, but rule order prefers vcb.
        let n = names(&["ep.Baha.mkv", "ep.VCB.mkv"]);
        let r = rules(&["vcb", "baha"]);
        assert_eq!(select_version_index(&n, &r), 1);
    }

    #[test]
    fn version_range_inclusive_bounds() {
        assert!(match_version_range("4.7.0.0", "4.6.7.0-4.7.14.0"));
        assert!(match_version_range("4.6.7.0", "4.6.7.0-4.7.14.0"));
        assert!(match_version_range("4.7.14.0", "4.6.7.0-4.7.14.0"));
        assert!(!match_version_range("4.8.0.0", "4.6.7.0-4.7.14.0"));
        assert!(!match_version_range("4.6.6.9", "4.6.7.0-4.7.14.0"));
    }

    #[test]
    fn version_range_zero_pads_shorter() {
        // Shorter side is zero-padded: "4.8" == "4.8.0.0" < "4.8.0.40".
        assert!(match_version_range("4.8.0.40", "4.8-9.9.9.9"));
        assert!(!match_version_range("4.7", "4.8-9.9.9.9"));
        assert!(!match_version_range("4.8", "4.8.0.40-9.9.9.9"));
    }

    #[test]
    fn malformed_range_is_false() {
        assert!(!match_version_range("4.7", "not-a-range-x"));
        assert!(!match_version_range("4.7", "noseparator"));
    }

    #[test]
    fn literal_brackets_and_separator_in_filename_select_exact_index() {
        assert!(!has_effective_version_prefer(&[]));
        assert!(!has_effective_version_prefer(&rules(&["", "   "])));
        assert!(has_effective_version_prefer(&rules(&["  [LoliHouse]  "])));

        let candidates =
            names(&["show_|_ep01 [baha].mkv", "[lolihouse] show - 01.mkv"]);
        assert_eq!(
            select_version_index(
                &candidates,
                &rules(&["   ", " [LoliHouse] "])
            ),
            1
        );
    }
}
