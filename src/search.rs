use crate::model::ShortcutItem;
use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use pinyin::ToPinyin;

pub struct ItemMeta {
    pub pinyin_full: String,
    pub pinyin_initials: String,
}

impl ItemMeta {
    pub fn from_item(item: &ShortcutItem) -> Self {
        let mut full = String::new();
        let mut initials = String::new();
        for ch in item.title.chars() {
            match ch.to_pinyin() {
                Some(p) => {
                    full.push_str(p.plain());
                    initials.push_str(p.first_letter());
                }
                None => {
                    for lc in ch.to_lowercase() {
                        full.push(lc);
                        initials.push(lc);
                    }
                }
            }
        }
        Self {
            pinyin_full: full,
            pinyin_initials: initials,
        }
    }
}

/// Computes character indices in `title` that explain the query match (for UI highlighting),
/// plus whether the query fuzzy-matches `shortcut`. For direct fuzzy and pinyin-initial matches,
/// the number of highlighted title characters equals the query character count.
pub fn match_highlights(title: &str, shortcut: &str, query: &str) -> (Vec<usize>, bool) {
    let q = query.trim();
    if q.is_empty() {
        return (Vec::new(), false);
    }
    let matcher = SkimMatcherV2::default();
    let q_lower = q.to_lowercase();
    let is_ascii = q.is_ascii();
    let shortcut_query = q_lower.contains('+')
        || q_lower.starts_with("ctrl")
        || q_lower.starts_with("alt")
        || q_lower.starts_with("shift");

    let mut title_indices: Vec<usize> = Vec::new();
    if let Some((_, idxs)) = matcher.fuzzy_indices(title, q) {
        title_indices = idxs;
    } else if is_ascii && q_lower.chars().count() >= 2 && !q_lower.contains('+') {
        let mut initials_str = String::new();
        let mut full_str = String::new();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for ch in title.chars() {
            let start = full_str.len();
            match ch.to_pinyin() {
                Some(p) => {
                    initials_str.push_str(p.first_letter());
                    full_str.push_str(p.plain());
                }
                None => {
                    let lc = ch.to_lowercase().next().unwrap_or(ch);
                    initials_str.push(lc);
                    full_str.push(lc);
                }
            }
            spans.push((start, full_str.len()));
        }
        if let Some((_, idxs)) = matcher.fuzzy_indices(&initials_str, &q_lower) {
            title_indices = idxs;
        } else if let Some((_, pidxs)) = matcher.fuzzy_indices(&full_str, &q_lower) {
            let mut set = std::collections::BTreeSet::new();
            for pi in pidxs {
                if let Some(ci) = spans.iter().position(|(s, e)| *s <= pi && pi < *e) {
                    set.insert(ci);
                }
            }
            title_indices = set.into_iter().collect();
        }
    }

    let shortcut_hit = !shortcut.is_empty()
        && (shortcut_query || is_ascii)
        && matcher
            .fuzzy_match(&shortcut.to_ascii_lowercase(), &q_lower)
            .is_some();

    title_indices.sort_unstable();
    title_indices.dedup();
    (title_indices, shortcut_hit)
}

pub fn completion_candidates(
    items: &[ShortcutItem],
    filtered: &[usize],
    query: &str,
    limit: usize,
) -> Vec<String> {
    let q = query.trim();
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for &idx in filtered {
        let Some(it) = items.get(idx) else { continue };
        let title = it.title.trim();
        if title.is_empty() || title == q {
            continue;
        }
        if !out.iter().any(|t| t == title) {
            out.push(title.to_string());
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

pub fn filter_items(
    items: &[ShortcutItem],
    metas: &[ItemMeta],
    query: &str,
    include_unbound: bool,
) -> Vec<usize> {
    let trimmed = query.trim();
    let allow_unbound = include_unbound || !trimmed.is_empty();
    if trimmed.is_empty() {
        return items
            .iter()
            .enumerate()
            .filter(|(_, it)| allow_unbound || !it.shortcut.is_empty())
            .map(|(i, _)| i)
            .collect();
    }

    let matcher = SkimMatcherV2::default();
    let q_lower = trimmed.to_ascii_lowercase();
    let is_ascii = trimmed.is_ascii();
    let shortcut_query = q_lower.contains('+') || q_lower.starts_with("ctrl") || q_lower.starts_with("alt") || q_lower.starts_with("shift");

    let mut scored: Vec<(usize, i64)> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if !allow_unbound && it.shortcut.is_empty() {
            continue;
        }
        let title_score = matcher.fuzzy_match(&it.title, trimmed).map(|s| s + 40);
        let combo_score = matcher.fuzzy_match(&format!("{} {}", it.group, it.title), trimmed).map(|s| s);
        let shortcut_score = if shortcut_query || is_ascii {
            matcher.fuzzy_match(&it.shortcut.to_ascii_lowercase(), &q_lower).map(|s| s - 10)
        } else {
            None
        };
        let search_name_score = matcher.fuzzy_match(&it.search_name, trimmed).map(|s| s - 5);
        let pinyin_score = if is_ascii && q_lower.len() >= 2 && !q_lower.contains('+') {
            let init_score = matcher.fuzzy_match(&metas[i].pinyin_initials, &q_lower).map(|s| s + 20);
            let full_score = matcher.fuzzy_match(&metas[i].pinyin_full, &q_lower).map(|s| s - 15);
            init_score.into_iter().chain(full_score).max()
        } else {
            None
        };
        let best = [
            title_score,
            combo_score,
            shortcut_score,
            search_name_score,
            pinyin_score,
        ]
        .into_iter()
        .flatten()
        .max();
        if let Some(score) = best {
            scored.push((i, score));
        }
    }
    scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.into_iter().map(|(i, _)| i).collect()
}

pub fn move_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    let n = len as isize;
    let cur = (current.min(len - 1)) as isize;
    ((cur + delta) % n + n) as usize % len
}

#[cfg(test)]
mod tests {
    use super::{completion_candidates, filter_items, match_highlights, move_index, ItemMeta};

    #[test]
    fn completion_candidates_dedup_skip_exact_and_cap_limit() {
        let items = vec![
            item("文件", "新建窗口", "Ctrl+N"),
            item("文件", "新建标签页", "Ctrl+T"),
            item("文件", "新建窗口", "Ctrl+Alt+N"),
            item("文件", "关闭窗口", "Ctrl+W"),
        ];
        let filtered = vec![0, 1, 2, 2];
        assert_eq!(
            completion_candidates(&items, &filtered, "新", 10),
            vec!["新建窗口".to_string(), "新建标签页".to_string()]
        );
        assert_eq!(
            completion_candidates(&items, &filtered, "新建窗口", 10),
            vec!["新建标签页".to_string()]
        );
        assert_eq!(completion_candidates(&items, &filtered, "新", 1).len(), 1);
        assert!(completion_candidates(&items, &filtered, " ", 10).is_empty());
    }

    #[test]
    fn highlights_pinyin_initials_and_direct_chars() {
        let (idxs, sc) = match_highlights("新建窗口", "Ctrl+N", "xjc");
        assert_eq!(idxs, vec![0, 1, 2]);
        assert!(!sc);

        let (idxs2, _) = match_highlights("新建窗口", "Ctrl+N", "新建");
        assert_eq!(idxs2, vec![0, 1]);

        let (idxs3, sc3) = match_highlights("保存文档", "Ctrl+S", "ctrl+s");
        assert!(idxs3.is_empty());
        assert!(sc3);

        let (empty, sc_empty) = match_highlights("新建窗口", "Ctrl+N", "  ");
        assert!(empty.is_empty() && !sc_empty);
    }
    use crate::model::{ExecAction, ShortcutItem};

    fn item(group: &str, title: &str, shortcut: &str) -> ShortcutItem {
        ShortcutItem {
            group: group.to_string(),
            title: title.to_string(),
            search_name: title.to_string(),
            shortcut: shortcut.to_string(),
            enabled: true,
            action: ExecAction::Key(shortcut.to_string()),
        }
    }

    #[test]
    fn filters_unbound_by_default_but_allows_when_searching() {
        let items = vec![
            item("文件", "新建窗口", "Ctrl+N"),
            item("文件", "关闭标签页", "Ctrl+W"),
            item("视图", "无快捷键命令", ""),
        ];
        let metas: Vec<_> = items.iter().map(ItemMeta::from_item).collect();
        let r = filter_items(&items, &metas, "", false);
        assert_eq!(r, vec![0, 1]);
        let r = filter_items(&items, &metas, "无快捷键", false);
        assert_eq!(r, vec![2]);
    }

    #[test]
    fn matches_pinyin_initials_and_shortcut_text() {
        let items = vec![
            item("文件", "新建窗口", "Ctrl+N"),
            item("文件", "关闭标签页", "Ctrl+W"),
        ];
        let metas: Vec<_> = items.iter().map(ItemMeta::from_item).collect();
        let r = filter_items(&items, &metas, "xjc", false);
        assert_eq!(r.first(), Some(&0));
        let r = filter_items(&items, &metas, "新建", false);
        assert_eq!(r, vec![0]);
        let r = filter_items(&items, &metas, "ctrl+w", false);
        assert_eq!(r.first(), Some(&1));
    }

    #[test]
    fn grid_move_wraps_around_bounds() {
        assert_eq!(move_index(0, 10, -1), 9);
        assert_eq!(move_index(9, 10, 1), 0);
        assert_eq!(move_index(0, 10, -3), 7);
        assert_eq!(move_index(2, 10, 3), 5);
        assert_eq!(move_index(9, 10, 3), 2);
        assert_eq!(move_index(0, 10, -12), 8);
        assert_eq!(move_index(0, 10, 21), 1);
        assert_eq!(move_index(0, 0, 1), 0);
    }
}
