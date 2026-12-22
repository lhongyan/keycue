use crate::keys::{normalize_shortcut, strip_mnemonic};
use crate::model::{ExecAction, ShortcutItem, WindowContext};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, Proxy};

const CALL_TIMEOUT: Duration = Duration::from_millis(150);
const TOTAL_BUDGET: Duration = Duration::from_millis(650);
const ENABLED_STATE_VALUE: u32 = 8;

const CONTAINER_ROLES: &[&str] = &[
    "application",
    "frame",
    "window",
    "dialog",
    "panel",
    "filler",
    "root-pane",
    "scroll-pane",
    "viewport",
];

const MENU_ROLES: &[&str] = &[
    "menu-bar",
    "menu",
    "popup-menu",
    "menu-item",
    "check-menu-item",
    "radio-menu-item",
];

const ITEM_ROLES: &[&str] = &["menu-item", "check-menu-item", "radio-menu-item"];


fn state_enabled_from_states(states: &[u32]) -> bool {
    if states.is_empty() {
        return true;
    }
    let word0 = states[0];
    (word0 & (1u32 << ENABLED_STATE_VALUE)) != 0
}

pub fn norm_role(r: &str) -> String {
    r.trim().to_ascii_lowercase().replace(' ', "-")
}

async fn timed<F, T>(fut: F) -> Option<T>
where
    F: std::future::Future<Output = zbus::Result<T>>,
{
    match tokio::time::timeout(CALL_TIMEOUT, fut).await {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => {
            tracing::warn!("atspi call error: {e}");
            None
        }
        Err(_) => {
            tracing::warn!("atspi call timeout (150ms)");
            None
        }
    }
}

async fn make_proxy(conn: &Connection, bus: &str, path: &str, iface: &str) -> Option<Proxy<'static>> {
    match zbus::proxy::Builder::new(conn)
        .destination(bus.to_string())
        .ok()?
        .path(path.to_string())
        .ok()?
        .interface(iface.to_string())
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
    {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!("proxy build failed for {bus} {path}: {e}");
            None
        }
    }
}

pub struct AtspiClient {
    conn: Connection,
}

impl AtspiClient {
    pub async fn connect() -> Result<Self, String> {
        if let Ok(env_addr) = std::env::var("AT_SPI_BUS_ADDRESS") {
            if !env_addr.trim().is_empty() {
                let conn = Self::connect_addr(&env_addr).await?;
                return Ok(Self { conn });
            }
        }

        let session = Connection::session()
            .await
            .map_err(|e| format!("session bus error: {e}"))?;
        let mut addr_result = Self::get_a11y_address(&session).await;
        if addr_result.is_err() {
            tokio::time::sleep(Duration::from_millis(120)).await;
            addr_result = Self::get_a11y_address(&session).await;
        }
        let addr = addr_result?;
        drop(session);
        let conn = Self::connect_addr(&addr).await?;
        Ok(Self { conn })
    }

    async fn connect_addr(addr: &str) -> Result<Connection, String> {
        let builder = zbus::connection::Builder::address(addr)
            .map_err(|e| format!("bad a11y address {addr}: {e}"))?;
        builder
            .build()
            .await
            .map_err(|e| format!("cannot connect to a11y bus: {e}"))
    }

    async fn get_a11y_address(session: &Connection) -> Result<String, String> {
        let proxy = Proxy::new(
            session,
            "org.a11y.Bus",
            "/org/a11y/bus",
            "org.a11y.Bus",
        )
        .await
        .map_err(|e| e.to_string())?;
        tokio::time::timeout(Duration::from_millis(1500), proxy.call("GetAddress", &()))
            .await
            .map_err(|_| "GetAddress timeout".to_string())?
            .map_err(|e| e.to_string())
    }

    async fn accessible_proxy(&self, bus: &str, path: &str) -> Option<Proxy<'static>> {
        make_proxy(&self.conn, bus, path, "org.a11y.atspi.Accessible").await
    }

    async fn action_proxy(&self, bus: &str, path: &str) -> Option<Proxy<'static>> {
        make_proxy(&self.conn, bus, path, "org.a11y.atspi.Action").await
    }

    async fn role_name_of(&self, bus: &str, path: &str) -> Option<String> {
        let proxy = self.accessible_proxy(bus, path).await?;
        timed(proxy.call("GetRoleName", &())).await
    }

    async fn children_of(&self, bus: &str, proxy: &Proxy<'static>) -> Vec<(String, String)> {
        let raw: Option<Vec<(String, OwnedObjectPath)>> = timed(proxy.call("GetChildren", &())).await;
        raw.unwrap_or_default()
            .into_iter()
            .map(|(b, p)| {
                let bus_name = if b.trim().is_empty() { bus.to_string() } else { b };
                (bus_name, p.to_string())
            })
            .collect()
    }

    async fn pid_of_bus(&self, bus_name: &str) -> Option<u32> {
        if bus_name.is_empty() {
            return None;
        }
        let proxy = make_proxy(&self.conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus").await?;
        timed(proxy.call("GetConnectionUnixProcessID", &(bus_name,))).await
    }

    async fn has_menu_child(&self, children: &[(String, String)]) -> bool {
        for (b, p) in children.iter().take(4) {
            if let Some(r) = self.role_name_of(b, p).await {
                let rn = norm_role(&r);
                if rn == "menu" || rn == "popup-menu" {
                    return true;
                }
            }
        }
        false
    }

    pub async fn fetch_menu_items(&self, ctx: &WindowContext) -> Vec<ShortcutItem> {
        match tokio::time::timeout(Duration::from_millis(800), self.fetch_inner(ctx)).await {
            Ok(items) => items,
            Err(_) => Vec::new(),
        }
    }

    async fn fetch_inner(&self, ctx: &WindowContext) -> Vec<ShortcutItem> {
        let deadline = Instant::now() + TOTAL_BUDGET;
        let root_proxy = match self.accessible_proxy("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root").await {
            Some(p) => p,
            None => return Vec::new(),
        };
        let apps = self.children_of("org.a11y.atspi.Registry", &root_proxy).await;

        // Safety: pid_of_bus only talks to the a11y bus daemon (org.freedesktop.DBus),
        // never sends messages to non-target applications.
        // Only applications whose PID matches the target window PID are ever contacted.
        let mut matched_apps: Vec<(String, String)> = Vec::new();
        for (bus, path) in &apps {
            if Instant::now() > deadline {
                break;
            }
            let pid = self.pid_of_bus(bus).await.unwrap_or(0);
            if pid != 0 && pid == ctx.pid {
                matched_apps.push((bus.clone(), path.clone()));
            }
        }

        let target_apps = matched_apps;

        let mut out: Vec<ShortcutItem> = Vec::new();
        let mut scanned_bars: HashSet<String> = HashSet::new();

        for (bus, path) in target_apps.into_iter().take(4) {
            if Instant::now() > deadline {
                break;
            }
            let bars = self.find_menu_bars(&bus, &path, deadline).await;
            for (bar_bus, bar_path) in bars {
                let key = format!("{bar_bus}{bar_path}");
                if !scanned_bars.insert(key) {
                    continue;
                }
                self.scan_menu_bar(&bar_bus, &bar_path, deadline, &mut out).await;
            }
        }
        dedup_shortcuts(out)
    }

    async fn find_menu_bars(&self, bus: &str, path: &str, deadline: Instant) -> Vec<(String, String)> {
        let mut stack = vec![(bus.to_string(), path.to_string(), 0u32)];
        let mut visited = HashSet::new();
        let mut bars = Vec::new();
        while let Some((b, p, depth)) = stack.pop() {
            if Instant::now() > deadline || depth > 10 {
                break;
            }
            if !visited.insert(format!("{b}{p}")) {
                continue;
            }
            let Some(raw_role) = self.role_name_of(&b, &p).await else {
                continue;
            };
            let role = norm_role(&raw_role);
            if role == "menu-bar" {
                bars.push((b, p));
                continue;
            }
            if depth < 8 && CONTAINER_ROLES.contains(&role.as_str()) {
                if let Some(proxy) = self.accessible_proxy(&b, &p).await {
                    let mut children = self.children_of(&b, &proxy).await;
                    if children.len() > 80 {
                        children.truncate(80);
                    }
                    for (cb, cp) in children.into_iter().rev() {
                        stack.push((cb, cp, depth + 1));
                    }
                }
            }
        }
        bars
    }

    async fn scan_menu_bar(
        &self,
        bar_bus: &str,
        bar_path: &str,
        deadline: Instant,
        out: &mut Vec<ShortcutItem>,
    ) {
        let mut stack: Vec<(String, String, Vec<String>, bool)> = Vec::new();
        let mut visited = HashSet::new();
        if let Some(proxy) = self.accessible_proxy(bar_bus, bar_path).await {
            let children = self.children_of(bar_bus, &proxy).await;
            for (cb, cp) in children.into_iter().rev() {
                stack.push((cb, cp, Vec::new(), true));
            }
        }

        let mut budget_count = 0usize;
        while let Some((bus, path, path_titles, is_top_level)) = stack.pop() {
            if Instant::now() > deadline {
                break;
            }
            budget_count += 1;
            if budget_count > 1600 {
                break;
            }
            if !visited.insert(format!("{bus}{path}")) {
                continue;
            }
            let Some(raw_role) = self.role_name_of(&bus, &path).await else {
                continue;
            };
            let role = norm_role(&raw_role);
            if !MENU_ROLES.contains(&role.as_str()) {
                continue;
            }
            let Some(proxy) = self.accessible_proxy(&bus, &path).await else {
                continue;
            };
            let raw_name: String = timed(proxy.get_property("Name")).await.unwrap_or_default();
            let clean_name = strip_mnemonic(&raw_name);
            let children = self.children_of(&bus, &proxy).await;

            if role == "menu" || role == "popup-menu" {
                let next_titles = if path_titles.is_empty() && !clean_name.is_empty() {
                    vec![clean_name.clone()]
                } else {
                    path_titles.clone()
                };
                for (cb, cp) in children.into_iter().rev() {
                    stack.push((cb, cp, next_titles.clone(), false));
                }
                continue;
            }

            if ITEM_ROLES.contains(&role.as_str()) {
                let is_submenu = is_top_level || (!children.is_empty() && self.has_menu_child(&children).await);
                if is_submenu {
                    let mut next_titles = path_titles.clone();
                    if !clean_name.is_empty() {
                        next_titles.push(clean_name.clone());
                    }
                    for (cb, cp) in children.into_iter().rev() {
                        stack.push((cb, cp, next_titles.clone(), false));
                    }
                    continue;
                }
            }

            let states: Vec<u32> = timed(proxy.call("GetState", &())).await.unwrap_or_default();
            let enabled = state_enabled_from_states(&states);

            let mut has_action = false;
            let mut shortcut = String::new();
            let mut action_index: i32 = 0;
            if let Some(act_proxy) = self.action_proxy(&bus, &path).await {
                let n_opt: Option<i32> = timed(act_proxy.get_property("NActions")).await;
                if let Some(n_actions) = n_opt {
                    has_action = n_actions > 0;
                    for idx in 0..n_actions.min(8) {
                        let kb: String =
                            timed(act_proxy.call("GetKeyBinding", &(idx,))).await.unwrap_or_default();
                        if !kb.trim().is_empty() {
                            shortcut = kb.trim().to_string();
                            action_index = idx;
                            break;
                        }
                    }
                } else {
                    let actions: Option<Vec<(String, String, String)>> =
                        timed(act_proxy.call("GetActions", &())).await;
                    if let Some(actions) = actions {
                        has_action = !actions.is_empty();
                        for (idx, (_, _, kb)) in actions.iter().enumerate() {
                            if !kb.trim().is_empty() {
                                shortcut = kb.trim().to_string();
                                action_index = idx as i32;
                                break;
                            }
                        }
                    }
                }
            }

            let group = if path_titles.is_empty() {
                "菜单".to_string()
            } else {
                path_titles.join(" > ")
            };
            let title = if clean_name.is_empty() {
                raw_name.trim().to_string()
            } else {
                clean_name
            };
            if title.is_empty() {
                continue;
            }
            let exec_action = if has_action {
                ExecAction::MenuAction {
                    bus: bus.clone(),
                    path: path.clone(),
                    action_index,
                    fallback_key: shortcut.clone(),
                }
            } else {
                ExecAction::Key(shortcut.clone())
            };
            out.push(ShortcutItem {
                group,
                title: title.clone(),
                search_name: raw_name,
                shortcut: normalize_shortcut(&shortcut),
                enabled,
                action: exec_action,
            });
        }
    }

    pub async fn do_action(&self, bus: &str, path: &str, index: i32) -> Result<bool, String> {
        let proxy = self
            .action_proxy(bus, path)
            .await
            .ok_or_else(|| "cannot create Action proxy".to_string())?;
        tokio::time::timeout(Duration::from_millis(800), proxy.call("DoAction", &(index)))
            .await
            .map_err(|_| "DoAction timeout".to_string())?
            .map_err(|e| e.to_string())
    }
}

pub fn dedup_shortcuts(items: Vec<ShortcutItem>) -> Vec<ShortcutItem> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|it| {
            seen.insert((it.group.clone(), it.title.clone(), it.shortcut.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{dedup_shortcuts, norm_role, state_enabled_from_states};
    use crate::model::{ExecAction, ShortcutItem};

    #[test]
    fn state_mask_word0_bit8_means_enabled() {
        assert!(state_enabled_from_states(&[16777472, 0]));
        assert!(!state_enabled_from_states(&[0, 0]));
        assert!(state_enabled_from_states(&[]));
    }

    #[test]
    fn normalizes_qt_space_roles_to_kebab_case() {
        assert_eq!(norm_role("menu bar"), "menu-bar");
        assert_eq!(norm_role("menu item"), "menu-item");
        assert_eq!(norm_role("check menu item"), "check-menu-item");
        assert_eq!(norm_role("popup menu"), "popup-menu");
        assert_eq!(norm_role("menu-bar"), "menu-bar");
    }

    #[test]
    fn dedups_by_group_title_shortcut() {
        let a = ShortcutItem {
            group: "文件".into(),
            title: "新建".into(),
            search_name: "新建(N)".into(),
            shortcut: "Ctrl+N".into(),
            enabled: true,
            action: ExecAction::Key("Ctrl+N".into()),
        };
        let mut b = a.clone();
        b.search_name = "不同的搜索名".into();
        assert_eq!(dedup_shortcuts(vec![a.clone(), b]).len(), 1);
    }
}
