#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowContext {
    pub window_id: u64,
    pub pid: u32,
    pub wm_instance: String,
    pub wm_class: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecAction {
    MenuAction {
        bus: String,
        path: String,
        action_index: i32,
        fallback_key: String,
    },
    Key(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutItem {
    pub group: String,
    pub title: String,
    pub search_name: String,
    pub shortcut: String,
    pub enabled: bool,
    pub action: ExecAction,
}
