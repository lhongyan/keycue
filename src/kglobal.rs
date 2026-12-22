use crate::keys::normalize_shortcut;
use crate::model::{ExecAction, ShortcutItem};
use std::collections::HashSet;
use std::path::PathBuf;

struct SectionRaw {
    id: String,
    friendly: Option<String>,
    entries: Vec<(String, String)>,
}

pub fn parse_kglobalshortcuts(text: &str) -> Vec<ShortcutItem> {
    let mut sections: Vec<SectionRaw> = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let id = line[1..line.len() - 1].trim().to_string();
            sections.push(SectionRaw {
                id,
                friendly: None,
                entries: Vec::new(),
            });
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let Some(sec) = sections.last_mut() else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if k == "_k_friendly_name" {
            if !v.is_empty() {
                sec.friendly = Some(v.to_string());
            }
            continue;
        }
        sec.entries.push((k.to_string(), v.to_string()));
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for sec in sections {
        let group = sec.friendly.unwrap_or_else(|| sec.id.clone());
        if group.trim().is_empty() {
            continue;
        }
        for (action_key, value) in sec.entries {
            let mut parts = value.splitn(3, ',');
            let keys_part = parts.next().unwrap_or("").trim();
            let _default_part = parts.next();
            let label_part = parts.next().map(|s| s.trim()).filter(|s| !s.is_empty());
            let title = label_part.unwrap_or(action_key.as_str()).to_string();
            if title.is_empty() {
                continue;
            }

            for seg in keys_part.split("\\t") {
                let seg = seg.trim();
                if seg.is_empty() || seg.eq_ignore_ascii_case("none") || seg.contains(' ') {
                    continue;
                }
                let shortcut = normalize_shortcut(seg);
                if shortcut.is_empty() {
                    continue;
                }
                let exec_key = match seg {
                    "Display" => "XF86Display".to_string(),
                    "Screensaver" => "XF86ScreenSaver".to_string(),
                    "Sleep" => "XF86Sleep".to_string(),
                    "Hibernate" => "XF86Hibernate".to_string(),
                    _ => shortcut.clone(),
                };
                let dedup_key = (group.clone(), title.clone(), shortcut.clone());
                if !seen.insert(dedup_key) {
                    continue;
                }
                out.push(ShortcutItem {
                    group: group.clone(),
                    title: title.clone(),
                    search_name: format!("{title} {action_key} {group}"),
                    shortcut: shortcut.clone(),
                    enabled: true,
                    action: ExecAction::Key(exec_key),
                });
            }
        }
    }
    out
}

pub fn load_kde_global_shortcuts() -> Vec<ShortcutItem> {
    let home = std::env::var("HOME").unwrap_or_default();
    let xdg = std::env::var("XDG_CONFIG_HOME").unwrap_or_default();
    let path: PathBuf = if !xdg.trim().is_empty() {
        PathBuf::from(xdg).join("kglobalshortcutsrc")
    } else {
        PathBuf::from(home).join(".config/kglobalshortcutsrc")
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_kglobalshortcuts(&text)
}

#[cfg(test)]
mod tests {
    use super::parse_kglobalshortcuts;

    #[test]
    fn parses_friendly_groups_keys_and_filters_non_keys() {
        let text = "\
[kwin]
Switch Window=Alt+Tab,Alt+Tab,切换窗口
_k_friendly_name=KWin 窗口管理
ExposeAll=Ctrl+F10\\tLaunch (C)\\tMeta+P,Ctrl+F10,显示平铺,全部桌面
Empty=none,none,未绑定项
Touch=Touchpad Off,Touchpad Off,触摸板关闭

[custom.service]
Launch=Ctrl+Alt+R,Ctrl+Alt+R,运行自定义命令
";
        let items = parse_kglobalshortcuts(text);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].group, "KWin 窗口管理");
        assert_eq!(items[0].title, "切换窗口");
        assert_eq!(items[0].shortcut, "Alt+Tab");
        assert_eq!(items[1].shortcut, "Ctrl+F10");
        assert_eq!(items[1].title, "显示平铺,全部桌面");
        assert_eq!(items[2].shortcut, "Super+P");
        assert_eq!(items[2].title, "显示平铺,全部桌面");
        assert_eq!(items[3].group, "custom.service");
        assert_eq!(items[3].shortcut, "Ctrl+Alt+R");
        assert!(items.iter().all(|i| i.shortcut != "Touchpad Off"));
    }

    #[test]
    fn maps_kde_special_keys_to_xf86_for_execution_only() {
        let items = parse_kglobalshortcuts("[kded5]\ndisplay=Display,Display,切换显示器\n");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].shortcut, "Display");
        assert_eq!(items[0].action, crate::model::ExecAction::Key("XF86Display".to_string()));
    }
}
