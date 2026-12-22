use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkey: String,
    pub columns: usize,
    pub window_width: f32,
    pub window_height: f32,
    pub show_unbound_items: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "Alt+Shift+Space".to_string(),
            columns: 3,
            window_width: 1100.0,
            window_height: 700.0,
            show_unbound_items: false,
        }
    }
}

impl Config {
    pub fn hotkey_enabled(&self) -> bool {
        let h = self.hotkey.trim();
        !h.is_empty() && !h.eq_ignore_ascii_case("none")
    }

    pub fn config_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home).join(".config/keycue/config.toml")
    }

    pub fn load_or_default() -> Self {
        let path = Self::config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                eprintln!("config parse error: {e}, using defaults");
                Self::default()
            }),
            Err(_) => {
                let cfg = Self::default();
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(text) = toml::to_string_pretty(&cfg) {
                    let _ = std::fs::write(&path, text);
                }
                cfg
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn hotkey_none_or_empty_disables_grab() {
        let mut cfg = Config::default();
        assert!(cfg.hotkey_enabled());
        for v in ["", "  ", "None", "none", "NONE"] {
            cfg.hotkey = v.to_string();
            assert!(!cfg.hotkey_enabled(), "expected disabled for '{v}'");
        }
    }

    #[test]
    fn default_config_roundtrips_toml() {
        let cfg = Config::default();
        assert_eq!(cfg.columns, 3);
        assert_eq!(cfg.hotkey, "Alt+Shift+Space");
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(cfg, back);
        let partial: Config = toml::from_str("columns = 4\n").unwrap();
        assert_eq!(partial.columns, 4);
        assert_eq!(partial.hotkey, "Alt+Shift+Space");
    }
}
