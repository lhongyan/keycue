use crate::model::ShortcutItem;
use egui::{Color32, FontFamily, FontId, Pos2};
use std::sync::Arc;

pub const BG_PANEL: Color32 = Color32::from_rgb(28, 28, 33);
pub const BG_SEARCH: Color32 = Color32::from_rgb(38, 38, 45);
pub const BG_ROW: Color32 = Color32::from_rgb(35, 35, 42);
pub const BG_ROW_SEL: Color32 = Color32::from_rgb(50, 38, 36);

pub const BORDER_PANEL: Color32 = Color32::from_rgb(54, 54, 64);
pub const BORDER_SEARCH: Color32 = Color32::from_rgb(62, 62, 74);
pub const ACCENT: Color32 = Color32::from_rgb(249, 115, 62);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(150, 74, 45);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(244, 244, 247);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(158, 158, 170);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(118, 118, 130);
pub const TEXT_DISABLED: Color32 = Color32::from_rgb(96, 96, 106);

pub const KEY_BG: Color32 = Color32::from_rgb(47, 48, 56);
pub const KEY_EDGE: Color32 = Color32::from_rgb(18, 19, 23);
pub const KEY_BORDER: Color32 = Color32::from_rgb(70, 71, 82);
pub const KEY_TEXT: Color32 = Color32::from_rgb(236, 236, 240);

pub fn bold_family() -> FontFamily {
    FontFamily::Name(Arc::from("ui-bold"))
}

pub fn font_bold(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

pub fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn font_key(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

fn read_first(candidates: &[(String, u32)]) -> Option<(Vec<u8>, u32)> {
    for (p, index) in candidates {
        if let Ok(bytes) = std::fs::read(p) {
            return Some((bytes, *index));
        }
    }
    None
}

fn home_sub(rel: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/{rel}")
}

pub fn load_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    let cjk_regular = read_first(&[
        (
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".to_string(),
            2,
        ),
        (
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf".to_string(),
            0,
        ),
        (
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc".to_string(),
            0,
        ),
    ]);
    let cjk_bold = read_first(&[
        (
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc".to_string(),
            2,
        ),
        (
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".to_string(),
            2,
        ),
    ]);

    let mut has_cjk = false;
    if let Some((bytes, index)) = cjk_regular {
        let mut fd = egui::FontData::from_owned(bytes);
        fd.index = index;
        fonts
            .font_data
            .insert("cjk_regular".to_string(), Arc::new(fd));
        has_cjk = true;
    }
    if let Some((bytes, index)) = cjk_bold {
        let mut fd = egui::FontData::from_owned(bytes);
        fd.index = index;
        fonts.font_data.insert("cjk_bold".to_string(), Arc::new(fd));
    } else if let Some(fd) = fonts.font_data.get("cjk_regular").cloned() {
        fonts.font_data.insert("cjk_bold".to_string(), fd);
    }

    let inter_reg = read_first(&[
        (home_sub(".local/share/fonts/Inter_18pt-Regular.ttf"), 0),
        (home_sub(".local/share/fonts/Inter-Regular.ttf"), 0),
        (
            home_sub(".local/share/fonts/Inter-VariableFont_opsz,wght.ttf"),
            0,
        ),
        (
            "/usr/share/fonts/truetype/inter/Inter-Regular.ttf".to_string(),
            0,
        ),
    ]);
    let inter_semi = read_first(&[
        (home_sub(".local/share/fonts/Inter_18pt-SemiBold.ttf"), 0),
        (home_sub(".local/share/fonts/Inter-SemiBold.ttf"), 0),
        (home_sub(".local/share/fonts/Inter_18pt-Bold.ttf"), 0),
    ]);

    let mut prop_list: Vec<String> = Vec::new();
    let mut bold_list: Vec<String> = Vec::new();

    if let Some((bytes, _)) = inter_reg {
        fonts.font_data.insert(
            "inter".to_string(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        prop_list.push("inter".to_string());
    }
    if has_cjk {
        prop_list.push("cjk_regular".to_string());
    }
    if fonts.font_data.contains_key("Hack") {
        prop_list.push("Hack".to_string());
    }

    if let Some((bytes, _)) = inter_semi {
        fonts.font_data.insert(
            "inter-semibold".to_string(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        bold_list.push("inter-semibold".to_string());
    } else if !prop_list.is_empty() && prop_list[0] == "inter" {
        bold_list.push("inter".to_string());
    }
    if fonts.font_data.contains_key("cjk_bold") {
        bold_list.push("cjk_bold".to_string());
    } else if fonts.font_data.contains_key("Hack") {
        bold_list.push("Hack".to_string());
    }

    let jb_mono = read_first(&[
        (
            home_sub(".local/share/fonts/JetBrainsMono/JetBrainsMono-Medium.ttf"),
            0,
        ),
        (home_sub(".local/share/fonts/JetBrainsMono-Medium.ttf"), 0),
        (
            "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Medium.ttf".to_string(),
            0,
        ),
    ]);
    let mut mono_list: Vec<String> = Vec::new();
    if let Some((bytes, _)) = jb_mono {
        fonts.font_data.insert(
            "jetbrains-mono".to_string(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        mono_list.push("jetbrains-mono".to_string());
    } else if fonts.font_data.contains_key("Hack") {
        mono_list.push("Hack".to_string());
    }
    if has_cjk {
        mono_list.push("cjk_regular".to_string());
    }

    fonts.families.insert(FontFamily::Proportional, prop_list);
    fonts.families.insert(bold_family(), bold_list);
    fonts.families.insert(FontFamily::Monospace, mono_list);
    ctx.set_fonts(fonts);
}

pub fn split_keycaps(shortcut: &str) -> Vec<Vec<String>> {
    let mut chords = Vec::new();
    for chord in shortcut.split_whitespace() {
        let replaced = chord.replace("++", "+\u{0}");
        let keys: Vec<String> = replaced
            .split('+')
            .map(|k| k.replace('\u{0}', "+").trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        if !keys.is_empty() {
            chords.push(keys);
        }
    }
    chords
}

pub fn key_label(key: &str) -> &str {
    match key {
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        "Escape" => "Esc",
        "Return" => "Enter",
        "PageUp" => "PgUp",
        "PageDown" => "PgDn",
        "Delete" => "Del",
        "Backspace" => "Bksp",
        "Meta" | "Super_L" => "Super",
        _ => key,
    }
}

pub fn center_in_monitor(mon_x: f32, mon_y: f32, mon_w: f32, mon_h: f32, w: f32, h: f32) -> Pos2 {
    let x = mon_x + ((mon_w - w) / 2.0).max(0.0);
    let y = mon_y + ((mon_h - h) / 2.0).max(0.0);
    egui::pos2(x, y)
}

/// Reorders filtered items group-by-group (first-appearance group order, preserving
/// filtered order inside each group) into one flat sequence so related items stay
/// adjacent without rendering group headers or breaking rows per group.
pub fn visual_order(items: &[ShortcutItem], filtered: &[usize]) -> Vec<usize> {
    let mut group_names: Vec<String> = Vec::new();
    for &item_idx in filtered {
        let g = items[item_idx].group.clone();
        if !group_names.contains(&g) {
            group_names.push(g);
        }
    }

    let mut order: Vec<usize> = Vec::with_capacity(filtered.len());
    for g in group_names {
        for &item_idx in filtered {
            if items[item_idx].group == g {
                order.push(item_idx);
            }
        }
    }
    order
}

pub fn ellipsize_with(text: &str, max_w: f32, measure: impl Fn(&str) -> f32) -> String {
    if max_w <= 0.0 {
        return String::new();
    }
    if measure(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if measure(&candidate) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        "…".to_string()
    } else {
        let prefix: String = chars[..lo].iter().collect();
        format!("{prefix}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ShortcutItem;

    fn item(group: &str, title: &str) -> ShortcutItem {
        ShortcutItem {
            group: group.to_string(),
            title: title.to_string(),
            search_name: title.to_string(),
            shortcut: "Ctrl+A".to_string(),
            enabled: true,
            action: crate::model::ExecAction::Key("Ctrl+A".to_string()),
        }
    }

    #[test]
    fn split_keycaps_chords_and_symbols() {
        assert_eq!(
            split_keycaps("Ctrl+Shift+S"),
            vec![vec!["Ctrl", "Shift", "S"]]
        );
        assert_eq!(
            split_keycaps("Ctrl+K Ctrl+S"),
            vec![vec!["Ctrl", "K"], vec!["Ctrl", "S"]]
        );
        assert_eq!(split_keycaps("Ctrl+="), vec![vec!["Ctrl", "="]]);
        assert_eq!(split_keycaps("Ctrl++"), vec![vec!["Ctrl", "+"]]);
        assert_eq!(key_label("Right"), "→");
        assert_eq!(key_label("Escape"), "Esc");
    }

    #[test]
    fn center_in_monitor_centers_with_monitor_offset() {
        let p = center_in_monitor(1920.0, 0.0, 2560.0, 1600.0, 960.0, 540.0);
        assert!((p.x - 2720.0).abs() < 0.01);
        assert!((p.y - 530.0).abs() < 0.01);
        let left = center_in_monitor(0.0, 0.0, 1920.0, 1080.0, 960.0, 540.0);
        assert!((left.x - 480.0).abs() < 0.01);
        assert!((left.y - 270.0).abs() < 0.01);
    }

    #[test]
    fn ellipsize_fits_max_width() {
        let text = "切换到下一个桌面并打开窗口";
        let s = ellipsize_with(text, 50.0, |t| t.chars().count() as f32 * 10.0);
        assert!(s.ends_with('…'));
        assert!((s.chars().count() as f32) * 10.0 <= 50.0);
        assert_eq!(
            ellipsize_with("短标题", 100.0, |t| t.chars().count() as f32 * 10.0),
            "短标题"
        );
    }

    #[test]
    fn visual_order_groups_adjacently_and_keeps_top_match_first() {
        let items = vec![
            item("系统", "一"),
            item("文件", "二"),
            item("系统", "三"),
            item("文件", "四"),
        ];
        let filtered = vec![0, 1, 2, 3];
        let order = visual_order(&items, &filtered);
        assert_eq!(order, vec![0, 2, 1, 3]);

        // Top relevance item (filtered[0]) must always land at visual index 0 (default Enter target).
        let shuffled_filtered = vec![3, 0, 2, 1];
        let order2 = visual_order(&items, &shuffled_filtered);
        assert_eq!(order2[0], shuffled_filtered[0]);
    }
}
