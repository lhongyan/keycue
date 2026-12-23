use crate::model::{ShortcutItem, WindowContext};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SEP: char = '\u{1f}';

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEntry {
    pub count: u32,
    pub last_used: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FavStore {
    #[serde(default)]
    pub favorites: BTreeSet<String>,
    #[serde(default)]
    pub excluded: BTreeSet<String>,
    #[serde(default)]
    pub usage: HashMap<String, UsageEntry>,
}

pub fn scope_of(ctx: Option<&WindowContext>) -> String {
    let Some(ctx) = ctx else {
        return "default".to_string();
    };
    let raw = if !ctx.wm_class.trim().is_empty() {
        ctx.wm_class.trim()
    } else {
        ctx.wm_instance.trim()
    };
    if raw.is_empty() {
        "default".to_string()
    } else {
        raw.to_ascii_lowercase()
    }
}

fn key(scope: &str, item: &ShortcutItem) -> String {
    format!("{scope}{SEP}{}{SEP}{}", item.title, item.shortcut)
}

pub fn store_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("keycue").join("favorites.json")
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl FavStore {
    pub fn load() -> Self {
        Self::load_from(&store_path())
    }

    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = self.save_to(&store_path());
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let data = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(&tmp, data)?;
        fs::rename(tmp, path)
    }

    pub fn is_fav(&self, scope: &str, item: &ShortcutItem) -> bool {
        self.favorites.contains(&key(scope, item))
    }

    pub fn is_excluded(&self, scope: &str, item: &ShortcutItem) -> bool {
        self.excluded.contains(&key(scope, item))
    }

    pub fn toggle_fav(&mut self, scope: &str, item: &ShortcutItem) -> bool {
        let k = key(scope, item);
        if self.favorites.remove(&k) {
            false
        } else {
            self.favorites.insert(k);
            true
        }
    }

    pub fn toggle_excluded(&mut self, scope: &str, item: &ShortcutItem) -> bool {
        let k = key(scope, item);
        if self.excluded.remove(&k) {
            false
        } else {
            self.excluded.insert(k);
            true
        }
    }

    pub fn usage_count(&self, scope: &str, item: &ShortcutItem) -> u32 {
        self.usage
            .get(&key(scope, item))
            .map(|u| u.count)
            .unwrap_or(0)
    }

    pub fn record_use(&mut self, scope: &str, item: &ShortcutItem, now: u64) {
        let entry = self.usage.entry(key(scope, item)).or_default();
        entry.count = entry.count.saturating_add(1);
        entry.last_used = now;
    }
}

/// Default (non-search) visual order:
/// 1. Favorites first, in their grouped base order.
/// 2. Remaining groups (contiguous runs from `base_order`) ordered by most-used group first
///    (by highest item usage count in that group, ties keep original group adjacency),
///    and items inside each group sorted by usage count descending (stable).
/// `base_order` must contain only non-excluded item indices.
pub fn default_order(
    items: &[ShortcutItem],
    base_order: &[usize],
    scope: &str,
    store: &FavStore,
) -> Vec<usize> {
    let mut favs = Vec::new();
    let mut rest = Vec::new();
    for &idx in base_order {
        if store.is_fav(scope, &items[idx]) {
            favs.push(idx);
        } else {
            rest.push(idx);
        }
    }

    let mut runs: Vec<Vec<usize>> = Vec::new();
    for idx in rest {
        let g = &items[idx].group;
        if let Some(last) = runs.last_mut() {
            if items[last[0]].group == *g {
                last.push(idx);
                continue;
            }
        }
        runs.push(vec![idx]);
    }

    runs.sort_by_key(|run| {
        let max_count = run
            .iter()
            .map(|&i| store.usage_count(scope, &items[i]))
            .max()
            .unwrap_or(0);
        std::cmp::Reverse(max_count)
    });

    let mut out = favs;
    for mut run in runs {
        run.sort_by_key(|&i| std::cmp::Reverse(store.usage_count(scope, &items[i])));
        out.extend(run);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ExecAction;

    fn item(group: &str, title: &str) -> ShortcutItem {
        ShortcutItem {
            group: group.to_string(),
            title: title.to_string(),
            search_name: title.to_string(),
            shortcut: format!("Ctrl+{title}"),
            enabled: true,
            action: ExecAction::Key("Ctrl+A".to_string()),
        }
    }

    #[test]
    fn fav_exclude_usage_persist_roundtrip_and_scope_isolation() {
        let path = std::env::temp_dir().join(format!(
            "keycue-fav-test-{}-{}.json",
            std::process::id(),
            now_secs()
        ));
        let a = item("文件", "新建");
        let b = item("文件", "打开");
        let mut s = FavStore::default();
        assert!(s.toggle_fav("chrome", &a));
        assert!(s.is_fav("chrome", &a));
        assert!(!s.is_fav("vscode", &a));
        assert!(s.toggle_excluded("chrome", &b));
        assert!(s.is_excluded("chrome", &b));
        s.record_use("chrome", &a, 100);
        s.record_use("chrome", &a, 120);
        s.save_to(&path).unwrap();

        let loaded = FavStore::load_from(&path);
        assert!(loaded.is_fav("chrome", &a));
        assert!(loaded.is_excluded("chrome", &b));
        assert_eq!(loaded.usage_count("chrome", &a), 2);
        assert_eq!(loaded.usage_count("vscode", &a), 0);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn default_order_favorites_then_used_groups_and_items() {
        let items = vec![
            item("A", "a1"),
            item("A", "a2"),
            item("B", "b1"),
            item("B", "b2"),
            item("C", "c1"),
        ];
        let base = vec![0, 1, 2, 3, 4];
        let mut s = FavStore::default();
        // c1 used 3 times in group C; b2 used 5 times in group B; a2 is favorite with 0 uses.
        for t in 1..=3 {
            s.record_use("app", &items[4], t);
        }
        for t in 1..=5 {
            s.record_use("app", &items[3], t + 10);
        }
        s.toggle_fav("app", &items[1]);

        let order = default_order(&items, &base, "app", &s);
        // a2 first (favorite); group B (max 5) before C (max 3) before A (max 0); inside B, b2 before b1.
        assert_eq!(order[0], 1);
        assert_eq!(order[1], 3);
        assert_eq!(order[2], 2);
        assert_eq!(order[3], 4);
        assert_eq!(order[4], 0);
    }
}
