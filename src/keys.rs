pub fn strip_mnemonic(s: &str) -> String {
    let trimmed = s.trim();
    let mut out = String::with_capacity(trimmed.len());
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // Remove Qt-style "(&X)" or "(X)" mnemonic markers.
        if chars[i] == '(' {
            if i + 3 < chars.len() && chars[i + 1] == '&' && chars[i + 2].is_ascii_alphanumeric() && chars[i + 3] == ')' {
                i += 4;
                continue;
            }
            if i + 2 < chars.len() && chars[i + 1].is_ascii_alphanumeric() && chars[i + 2] == ')' {
                let after = chars[i + 3..].iter().collect::<String>();
                if after.trim().is_empty() || after.trim().starts_with("...") || after.trim().starts_with('…') {
                    i += 3;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.trim_end().to_string()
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
                let mapped = match chars[0] {
                    '+' => "plus",
                    '=' => "equal",
                    '-' => "minus",
                    '/' => "slash",
                    '.' => "period",
                    ',' => "comma",
                    '[' => "bracketleft",
                    ']' => "bracketright",
                    '\\' => "backslash",
                    ';' => "semicolon",
                    '\'' => "apostrophe",
                    '`' => "grave",
                    c if c.is_ascii_alphanumeric() => return c.to_ascii_lowercase().to_string(),
                    _ => return chars[0].to_string(),
                };
                mapped.to_string()
            } else {
                part.trim().to_string()
            }
        }
    }
}

pub fn to_xdotool_chords(s: &str) -> Vec<String> {
    const PREFIXES: &[(&str, &str)] = &[
        ("ctrl+", "ctrl"),
        ("control+", "ctrl"),
        ("shift+", "shift"),
        ("altgr+", "alt"),
        ("alt+", "alt"),
        ("super+", "super"),
        ("meta+", "super"),
        ("win+", "super"),
    ];
    s.split_whitespace()
        .filter_map(|seg| {
            let mut mods: Vec<&str> = Vec::new();
            let mut rest = seg.trim();
            loop {
                let lower = rest.to_ascii_lowercase();
                if let Some((pre, m)) = PREFIXES.iter().find(|(p, _)| lower.starts_with(p)) {
                    if !mods.contains(m) {
                        mods.push(*m);
                    }
                    rest = &rest[pre.len()..];
                } else {
                    break;
                }
            }
            if rest.is_empty() {
                return None;
            }
            let key = key_xdotool(rest);
            if mods.is_empty() {
                Some(key)
            } else {
                Some(format!("{}+{}", mods.join("+"), key))
            }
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
        assert_eq!(strip_mnemonic("另存为(&A)..."), "另存为...");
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
        assert_eq!(to_xdotool_chords("Ctrl+Shift+N")[0], "ctrl+shift+n");
        assert_eq!(to_xdotool_chords("Ctrl+Alt+K")[0], "ctrl+alt+k");
        assert_eq!(to_xdotool_chords("Del")[0], "Delete");
        assert_eq!(to_xdotool_chords("PgUp")[0], "Page_Up");
        assert_eq!(to_xdotool_chords("Esc")[0], "Escape");
        assert_eq!(to_xdotool_chords("Ctrl+=")[0], "ctrl+equal");
        assert_eq!(to_xdotool_chords("Ctrl++")[0], "ctrl+plus");
        let chords = to_xdotool_chords("Ctrl+K Ctrl+S");
        assert_eq!(chords, vec!["ctrl+k", "ctrl+s"]);
    }
}
