use crate::keys::normalize_shortcut;
use crate::model::{ExecAction, ShortcutItem, WindowContext};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize)]
pub struct PackItem {
    pub title: String,
    pub shortcut: String,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PackGroup {
    pub name: String,
    pub items: Vec<PackItem>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PackFile {
    #[serde(rename = "match")]
    pub match_patterns: Vec<String>,
    pub title: String,
    pub groups: Vec<PackGroup>,
}

const BUILTIN_JSONS: &[&str] = &[
    include_str!("../assets/packs/chrome.json"),
    include_str!("../assets/packs/firefox.json"),
    include_str!("../assets/packs/vscode.json"),
    include_str!("../assets/packs/jetbrains.json"),
    include_str!("../assets/packs/dbeaver.json"),
    include_str!("../assets/packs/yakuake.json"),
    include_str!("../assets/packs/system.json"),
    include_str!("../assets/packs/wechat.json"),
    include_str!("../assets/packs/lark.json"),
    include_str!("../assets/packs/utools.json"),
];

pub fn load_builtin_packs() -> Vec<PackFile> {
    BUILTIN_JSONS
        .iter()
        .filter_map(|raw| serde_json::from_str(raw).ok())
        .collect()
}

pub fn user_packs_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config/keycue/packs")
}

pub fn load_user_packs(dir: &Path) -> Vec<PackFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<PackFile>(&text) {
                Ok(pack) => out.push(pack),
                Err(e) => eprintln!("skip invalid pack {}: {e}", path.display()),
            }
        }
    }
    out
}

fn pack_matches(pack: &PackFile, ctx: &WindowContext, proc_name: &str) -> bool {
    let inst = ctx.wm_instance.to_ascii_lowercase();
    let class = ctx.wm_class.to_ascii_lowercase();
    let proc = proc_name.to_ascii_lowercase();
    pack.match_patterns.iter().any(|p| {
        let p = p.to_ascii_lowercase();
        if p == "*" {
            return true;
        }
        [&inst, &class, &proc].iter().any(|c| {
            !c.is_empty()
                && (**c == p
                    || c.starts_with(&format!("{p}-"))
                    || (p.len() >= 5 && c.contains(&p)))
        })
    })
}

pub fn read_proc_comm(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn collect_pack_items(packs: &[PackFile], ctx: &WindowContext) -> Vec<ShortcutItem> {
    let proc_name = read_proc_comm(ctx.pid);
    let mut out = Vec::new();
    for pack in packs {
        if !pack_matches(pack, ctx, &proc_name) {
            continue;
        }
        for g in &pack.groups {
            for it in &g.items {
                let shortcut = normalize_shortcut(&it.shortcut);
                let key_for_exec = it
                    .key
                    .clone()
                    .unwrap_or_else(|| it.shortcut.trim().to_string());
                out.push(ShortcutItem {
                    group: g.name.clone(),
                    title: it.title.clone(),
                    search_name: format!("{} {}", it.title, g.name),
                    shortcut: shortcut.clone(),
                    enabled: true,
                    action: ExecAction::Key(if key_for_exec.is_empty() {
                        shortcut
                    } else {
                        key_for_exec
                    }),
                });
            }
        }
    }
    out
}

pub fn merge_items(
    atspi_items: Vec<ShortcutItem>,
    pack_items: Vec<ShortcutItem>,
) -> Vec<ShortcutItem> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for it in atspi_items.into_iter().chain(pack_items) {
        let key = (
            it.group.clone(),
            it.title.clone(),
            it.shortcut.clone(),
        );
        if seen.insert(key) {
            out.push(it);
        }
    }
    out
}

pub fn strip_jsonc(input: &str) -> String {
    #[derive(PartialEq)]
    enum State {
        Normal,
        InString,
        LineComment,
        BlockComment,
    }
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut state = State::Normal;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or('\0');
        match state {
            State::Normal => {
                if c == '"' {
                    state = State::InString;
                    out.push(c);
                    i += 1;
                } else if c == '/' && next == '/' {
                    state = State::LineComment;
                    i += 2;
                } else if c == '/' && next == '*' {
                    state = State::BlockComment;
                    out.push(' ');
                    i += 2;
                } else {
                    out.push(c);
                    i += 1;
                }
            }
            State::InString => {
                out.push(c);
                if c == '\\' && i + 1 < chars.len() {
                    out.push(chars[i + 1]);
                    i += 2;
                } else {
                    if c == '"' {
                        state = State::Normal;
                    }
                    i += 1;
                }
            }
            State::LineComment => {
                if c == '\n' {
                    out.push('\n');
                    state = State::Normal;
                }
                i += 1;
            }
            State::BlockComment => {
                if c == '*' && next == '/' {
                    state = State::Normal;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
    }

    let chars: Vec<char> = out.chars().collect();
    let mut cleaned = String::with_capacity(out.len());
    let mut in_str = false;
    let mut j = 0;
    while j < chars.len() {
        let c = chars[j];
        if in_str {
            cleaned.push(c);
            if c == '\\' && j + 1 < chars.len() {
                cleaned.push(chars[j + 1]);
                j += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            j += 1;
        } else if c == '"' {
            in_str = true;
            cleaned.push(c);
            j += 1;
        } else if c == ',' {
            let mut k = j + 1;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            if k < chars.len() && (chars[k] == '}' || chars[k] == ']') {
                j += 1;
            } else {
                cleaned.push(c);
                j += 1;
            }
        } else {
            cleaned.push(c);
            j += 1;
        }
    }
    cleaned
}

#[derive(Clone, Debug)]
pub struct VsCodeBinding {
    pub key: String,
    pub command: String,
}

#[derive(Deserialize)]
struct RawVsCodeBinding {
    #[serde(default)]
    key: String,
    #[serde(default)]
    command: String,
}

pub fn parse_vscode_keybindings(jsonc: &str) -> Vec<VsCodeBinding> {
    let cleaned = strip_jsonc(jsonc);
    let raw: Vec<RawVsCodeBinding> = serde_json::from_str(&cleaned).unwrap_or_default();
    raw.into_iter()
        .filter(|b| !b.key.trim().is_empty() && !b.command.trim().is_empty())
        .map(|b| VsCodeBinding {
            key: b.key.trim().to_string(),
            command: b.command.trim().to_string(),
        })
        .collect()
}

pub fn vscode_user_config_path(wm_class: &str) -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let lower = wm_class.to_ascii_lowercase();
    let rel = if lower.contains("cursor") {
        ".config/Cursor/User/keybindings.json"
    } else if lower.contains("code") {
        ".config/Code/User/keybindings.json"
    } else {
        return None;
    };
    Some(PathBuf::from(home).join(rel))
}

pub fn load_user_vscode_bindings(ctx: &WindowContext) -> Vec<VsCodeBinding> {
    let Some(path) = vscode_user_config_path(&ctx.wm_class).or_else(|| {
        let inst = ctx.wm_instance.to_ascii_lowercase();
        vscode_user_config_path(&inst)
    }) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_vscode_keybindings(&text)
}

pub fn merge_vscode_bindings(
    base: Vec<(String, ShortcutItem)>,
    bindings: Vec<VsCodeBinding>,
) -> Vec<ShortcutItem> {
    let mut user_front: Vec<ShortcutItem> = Vec::new();
    let mut overridden_commands: HashSet<String> = HashSet::new();
    let mut removed_commands: HashSet<String> = HashSet::new();

    for b in bindings {
        if let Some(target_cmd) = b.command.strip_prefix('-') {
            removed_commands.insert(target_cmd.to_string());
            continue;
        }
        overridden_commands.insert(b.command.clone());
        let display = normalize_shortcut(&b.key);
        if display.is_empty() {
            continue;
        }
        user_front.push(ShortcutItem {
            group: "用户键位".to_string(),
            title: b.command.clone(),
            search_name: format!("{} {}", b.command, b.key),
            shortcut: display,
            enabled: true,
            action: ExecAction::Key(b.key.clone()),
        });
    }

    let mut out = user_front;
    for (cmd, item) in base {
        if removed_commands.contains(&cmd) || overridden_commands.contains(&cmd) {
            continue;
        }
        out.push(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        collect_pack_items, load_builtin_packs, merge_vscode_bindings, parse_vscode_keybindings,
        strip_jsonc,
    };
    use crate::model::{ExecAction, ShortcutItem, WindowContext};

    fn ctx(wm_class: &str, wm_instance: &str) -> WindowContext {
        WindowContext {
            window_id: 1,
            pid: std::process::id(),
            wm_instance: wm_instance.to_string(),
            wm_class: wm_class.to_string(),
            title: String::new(),
        }
    }

    #[test]
    fn builtin_packs_parse_and_are_populated() {
        let packs = load_builtin_packs();
        assert!(packs.len() >= 6);
        for p in &packs {
            let count: usize = p.groups.iter().map(|g| g.items.len()).sum();
            assert!(count >= 8, "pack {} only has {} items", p.title, count);
            for g in &p.groups {
                for it in &g.items {
                    assert!(!it.title.trim().is_empty());
                    assert!(!it.shortcut.trim().is_empty(), "{} has empty shortcut", it.title);
                }
            }
        }
    }

    #[test]
    fn pack_matching_selects_right_apps() {
        let packs = load_builtin_packs();
        let items = collect_pack_items(&packs, &ctx("Google-chrome", "google-chrome"));
        assert!(items.len() >= 20, "chrome items should be returned");
        assert!(items.iter().any(|it| it.shortcut == "Ctrl+W"));

        let none_items = collect_pack_items(&packs, &ctx("some-unmatched-tool-xyz", "some-unmatched-tool-xyz"));
        assert!(none_items.iter().all(|i| i.group == "系统快捷键"));
    }

    #[test]
    fn jsonc_stripping_preserves_strings() {
        let src = r#"[
            // line comment
            { "key": "ctrl+p", "command": "workbench.action.quickOpen", /* block */ },
            { "key": "ctrl+u", "command": "http://example.com/a,b", }
        ]"#;
        let cleaned = strip_jsonc(src);
        let vals: Vec<serde_json::Value> = serde_json::from_str(&cleaned).expect("valid json after strip");
        assert_eq!(vals.len(), 2);
        assert_eq!(vals[1]["command"], "http://example.com/a,b");
    }

    #[test]
    fn vscode_user_keybindings_override_and_unbind() {
        let base = vec![
            (
                "workbench.action.quickOpen".to_string(),
                ShortcutItem {
                    group: "常用".into(),
                    title: "快速打开".into(),
                    search_name: "快速打开".into(),
                    shortcut: "Ctrl+P".into(),
                    enabled: true,
                    action: ExecAction::Key("Ctrl+P".into()),
                },
            ),
        ];
        let jsonc = r#"[
            { "key": "ctrl+shift+p", "command": "workbench.action.quickOpen" },
            { "key": "f4", "command": "-workbench.action.closeTab" }
        ]"#;
        let parsed = parse_vscode_keybindings(jsonc);
        assert_eq!(parsed.len(), 2);
        let merged = merge_vscode_bindings(base, parsed);
        let quick = merged.iter().find(|i| i.shortcut == "Ctrl+Shift+P");
        assert!(quick.is_some(), "user overridden keybinding should be present");
        assert_eq!(merged.iter().filter(|i| i.shortcut == "Ctrl+P").count(), 0);
    }
}
