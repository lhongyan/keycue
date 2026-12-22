pub fn strip_mnemonic(s: &str) -> String {
    let trimmed = s.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 4 && trimmed.ends_with(')') {
        if let Some(open) = trimmed.rfind('(') {
            let inside = &trimmed[open + 1..trimmed.len() - 1];
            if open > 0 && inside.chars().count() == 1 && inside.is_ascii() {
                if inside.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return trimmed[..open].trim_end().to_string();
                }
            }
        }
    }
    let _ = bytes;
    trimmed.to_string()
}

fn display_key_name(name: &str) -> Option<String> {
    let lower = name.trim().to_ascii_lowercase();
    let canon = match lower.as_str() {
        "ctrl" | "control" => "Ctrl",
        "shift" => "Shift",
        "alt" => "Alt",
        "super" | "meta" | "win" | "winkey" => "Super",
        "altgr" => "AltGr",
        "del" | "delete" => "Del",
        "ins" | "insert" => "Ins",
        "esc" | "escape" => "Esc",
        "enter" | "return" => "Return",
        "backspace" => "Backspace",
        "tab" => "Tab",
        "space" => "Space",
        "pgup" | "pageup" | "prior" => "PgUp",
        "pgdown" | "pagedown" | "next" => "PgDown",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "home" => "Home",
        "end" => "End",
        "capslock" | "caps_lock" => "CapsLock",
        _ => {
            if lower.len() > 1 && lower.starts_with('f') && lower[1..].chars().all(|c| c.is_ascii_digit())
            {
                return Some(format!("F{}", &lower[1..]));
            }
            if lower.chars().count() == 1 {
                let ch = name.trim().chars().next().unwrap();
                if ch.is_ascii_alphanumeric() {
                    return Some(ch.to_ascii_uppercase().to_string());
                }
                return Some(ch.to_string());
            }
            return None;
        }
    };
    Some(canon.to_string())
}

pub fn normalize_shortcut(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    for seg in trimmed.split('+') {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        match display_key_name(seg) {
            Some(name) => parts.push(name),
            None => parts.push(seg.to_string()),
        }
    }
    if parts.is_empty() {
        trimmed.to_string()
    } else {
        parts.join("+")
    }
}

fn modifier_xdotool(part: &str) -> Option<&'static str> {
    match part.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some("ctrl"),
        "shift" => Some("shift"),
        "alt" => Some("alt"),
        "super" | "meta" | "win" | "winkey" => Some("super"),
        "altgr" => Some("alt"),
        _ => None,
    }
}

fn key_xdotool(part: &str) -> String {
    let lower = part.trim().to_ascii_lowercase();
    match lower.as_str() {
        "del" | "delete" => "Delete".into(),
        "ins" | "insert" => "Insert".into(),
        "esc" | "escape" => "Escape".into(),
        "enter" | "return" => "Return".into(),
        "backspace" => "BackSpace".into(),
        "tab" => "Tab".into(),
        "space" => "space".into(),
        "pgup" | "pageup" | "prior" => "Page_Up".into(),
        "pgdown" | "pagedown" | "next" => "Page_Down".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "capslock" | "caps_lock" => "Caps_Lock".into(),
        _ => {
            if lower.len() > 1
                && lower.starts_with('f')
                && lower[1..].chars().all(|c| c.is_ascii_digit())
            {
                return format!("F{}", &lower[1..]);
            }
            let chars: Vec<char> = part.trim().chars().collect();
            if chars.len() == 1 {
                chars[0].to_ascii_lowercase().to_string()
            } else {
                part.trim().to_string()
            }
        }
    }
}

pub fn to_xdotool_chords(s: &str) -> Vec<Vec<String>> {
    s.split_whitespace()
        .filter_map(|seg| {
            let mut out: Vec<String> = Vec::new();
            for part in seg.split('+') {
                if part.trim().is_empty() {
                    continue;
                }
                if let Some(m) = modifier_xdotool(part) {
                    out.push(m.to_string());
                } else {
                    out.push(key_xdotool(part));
                }
            }
            if out.is_empty() { None } else { Some(out) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{normalize_shortcut, strip_mnemonic, to_xdotool_chords};

    #[test]
    fn strips_single_letter_mnemonic_parentheses() {
        assert_eq!(strip_mnemonic("文件(F)"), "文件");
        assert_eq!(strip_mnemonic("新建窗口(W) "), "新建窗口");
        assert_eq!(strip_mnemonic("New"), "New");
        assert_eq!(strip_mnemonic("选项(AB)"), "选项(AB)");
    }

    #[test]
    fn normalizes_shortcuts_for_display() {
        assert_eq!(normalize_shortcut("ctrl+shift+n"), "Ctrl+Shift+N");
        assert_eq!(normalize_shortcut("Alt+Return"), "Alt+Return");
        assert_eq!(normalize_shortcut("meta+k"), "Super+K");
        assert_eq!(normalize_shortcut("F2"), "F2");
        assert_eq!(normalize_shortcut("ctrl+del"), "Ctrl+Del");
    }

    #[test]
    fn converts_to_xdotool_chords() {
        assert_eq!(to_xdotool_chords("Ctrl+Shift+N")[0], vec!["ctrl", "shift", "n"]);
        assert_eq!(to_xdotool_chords("Del")[0], vec!["Delete"]);
        assert_eq!(to_xdotool_chords("PgUp")[0], vec!["Page_Up"]);
        assert_eq!(to_xdotool_chords("Esc")[0], vec!["Escape"]);
        let chords = to_xdotool_chords("Ctrl+K Ctrl+S");
        assert_eq!(chords.len(), 2);
        assert_eq!(chords[0], vec!["ctrl", "k"]);
        assert_eq!(chords[1], vec!["ctrl", "s"]);
    }
}
