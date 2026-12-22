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
    let next = (current as isize + delta).clamp(0, len as isize - 1);
    next as usize
}

#[cfg(test)]
mod tests {
    use super::{filter_items, move_index, ItemMeta};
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
    fn grid_move_clamps_within_bounds() {
        assert_eq!(move_index(0, 10, -3), 0);
        assert_eq!(move_index(2, 10, 3), 5);
        assert_eq!(move_index(9, 10, 3), 9);
        assert_eq!(move_index(0, 0, 1), 0);
        assert_eq!(move_index(8, 10, 3), 9);
    }
}
