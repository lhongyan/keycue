use crate::atspi::AtspiClient;
use crate::config::Config;
use crate::exec;
use crate::model::{ShortcutItem, WindowContext};
use crate::packs::{self, merge_items};
use crate::search::{filter_items, move_index, ItemMeta};
use crate::x11;
use eframe::egui;
use egui::{Align, Color32, FontFamily, FontId, Key, Layout, Modifiers, RichText, Sense, Stroke, TextEdit, ViewportCommand};
use raw_window_handle::HasWindowHandle;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::wrapper::ConnectionExt as _;

#[derive(Debug)]
pub enum UiMsg {
    Toggle { target: Option<WindowContext>, ts: u32 },
    Results { gen: u64, items: Vec<ShortcutItem> },
}

#[derive(Debug)]
pub enum WorkMsg {
    Scan { gen: u64, ctx: WindowContext },
    Execute { item: ShortcutItem, ctx: WindowContext },
}

async fn connect_atspi_with_timeout() -> Option<AtspiClient> {
    match tokio::time::timeout(Duration::from_secs(4), AtspiClient::connect()).await {
        Ok(Ok(c)) => {
            eprintln!("AT-SPI connected OK");
            Some(c)
        }
        Ok(Err(e)) => {
            eprintln!("AT-SPI connect failed: {e}");
            None
        }
        Err(_) => {
            eprintln!("AT-SPI connect timeout");
            None
        }
    }
}

pub fn run_worker(work_rx: mpsc::Receiver<WorkMsg>, ui_tx: mpsc::Sender<UiMsg>, egui_ctx: egui::Context) {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("tokio runtime build failed: {e}");
            return;
        }
    };
    let mut atspi: Option<AtspiClient> = rt.block_on(connect_atspi_with_timeout());

    let builtin_packs = packs::load_builtin_packs();
    let mut all_packs = builtin_packs.clone();
    all_packs.extend(packs::load_user_packs(&packs::user_packs_dir()));

    while let Ok(msg) = work_rx.recv() {
        match msg {
            WorkMsg::Scan { gen, ctx: wctx } => {
                if atspi.is_none() {
                    atspi = rt.block_on(connect_atspi_with_timeout());
                }
                let pack_items = packs::collect_pack_items(&all_packs, &wctx);
                let atspi_items = match &atspi {
                    Some(client) => rt.block_on(client.fetch_menu_items(&wctx)),
                    None => Vec::new(),
                };
                let merged = merge_items(atspi_items, pack_items);
                if ui_tx.send(UiMsg::Results { gen, items: merged }).is_err() {
                    return;
                }
                egui_ctx.request_repaint();
            }
            WorkMsg::Execute { item, ctx: wctx } => {
                rt.block_on(exec::execute_item(atspi.as_ref(), &item, &wctx));
            }
        }
    }
}

pub fn run_hotkey_thread(config: Config, ui_tx: mpsc::Sender<UiMsg>, egui_ctx: egui::Context, self_pid: u32) {
    if !config.hotkey_enabled() {
        return;
    }
    loop {
        if let Err(e) = hotkey_loop_once(&config, &ui_tx, &egui_ctx, self_pid) {
            eprintln!("hotkey loop error: {e}, restarting in 2s");
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

fn hotkey_loop_once(config: &Config, ui_tx: &mpsc::Sender<UiMsg>, egui_ctx: &egui::Context, self_pid: u32) -> Result<(), String> {
    let (conn, screen_num) = x11::open_x11()?;
    let root = x11::root_window(&conn, screen_num);
    let (keysym, mods) = x11::parse_hotkey_spec(&config.hotkey).map_err(|e| format!("hotkey parse: {e}"))?;
    let keycode = x11::keysym_to_keycode(&conn, keysym).ok_or_else(|| "cannot map hotkey keysym to keycode".to_string())?;
    x11::grab_key_with_locks(&conn, root, keycode, mods)?;

    let mut last_target: Option<WindowContext> = None;
    loop {
        match x11::poll_hotkey_event(&conn, keycode, mods) {
            Ok(Some(ts)) => {
                let active_wid = x11::get_active_window(&conn, root);
                if let Some(wid) = active_wid {
                    if let Some(wctx) = x11::get_window_context(&conn, root, wid) {
                        if wctx.pid != self_pid {
                            last_target = Some(wctx);
                        }
                    }
                }
                let target = last_target.clone();
                if ui_tx.send(UiMsg::Toggle { target, ts }).is_err() {
                    return Ok(());
                }
                egui_ctx.request_repaint();
            }
            Ok(None) => continue,
            Err(e) => return Err(e),
        }
    }
}

fn load_cjk_fonts(ctx: &egui::Context) {
    let candidates = [
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2u32),
        ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0u32),
        ("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc", 0u32),
    ];
    for (path, index) in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            let mut fd = egui::FontData::from_owned(bytes);
            fd.index = index;
            fonts.font_data.insert("cjk".to_string(), std::sync::Arc::new(fd));
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("cjk".to_string());
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
}

pub struct KeyCueApp {
    config: Config,
    builtin_packs: Vec<packs::PackFile>,
    ui_rx: mpsc::Receiver<UiMsg>,
    work_tx: mpsc::Sender<WorkMsg>,
    x11_conn: Option<x11rb::rust_connection::RustConnection>,
    x11_root: u32,
    own_xid: Option<u32>,

    visible: bool,
    did_initial_hide: bool,
    gen: u64,
    ctx_win: Option<WindowContext>,
    last_ctx: Option<WindowContext>,
    opened_at: Instant,
    ts: u32,

    items: Vec<ShortcutItem>,
    metas: Vec<ItemMeta>,
    query: String,
    selected: usize,
    scanning: bool,
    last_scrolled_sel: Option<usize>,
}

impl KeyCueApp {
    pub fn new(cc: &eframe::CreationContext<'_>, config: Config, ui_rx: mpsc::Receiver<UiMsg>, work_tx: mpsc::Sender<WorkMsg>) -> Self {
        load_cjk_fonts(&cc.egui_ctx);
        // Solid cursor avoids waking up the GPU/compositor twice a second while overlay is idle.
        cc.egui_ctx.global_style_mut(|style| style.visuals.text_cursor.blink = false);
        let (x11_conn, x11_root) = match x11::open_x11() {
            Ok((c, sn)) => {
                let r = x11::root_window(&c, sn);
                (Some(c), r)
            }
            Err(_) => (None, 0),
        };
        Self {
            config,
            builtin_packs: packs::load_builtin_packs(),
            ui_rx,
            work_tx,
            x11_conn,
            x11_root,
            own_xid: None,
            visible: false,
            did_initial_hide: false,
            gen: 0,
            ctx_win: None,
            last_ctx: None,
            opened_at: Instant::now(),
            ts: 0,
            items: Vec::new(),
            metas: Vec::new(),
            query: String::new(),
            selected: 0,
            scanning: false,
            last_scrolled_sel: None,
        }
    }

    fn rebuild_metas(&mut self) {
        self.metas = self.items.iter().map(ItemMeta::from_item).collect();
        self.selected = 0;
    }

    fn hide_popup(&mut self, ctx: &egui::Context) {
        self.visible = false;
        self.scanning = false;
        self.query.clear();
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    fn open_popup(&mut self, ctx: &egui::Context, target: Option<WindowContext>, ts: u32) {
        let target_ctx = target.or_else(|| self.last_ctx.clone());
        let Some(target_ctx) = target_ctx else {
            return;
        };
        self.ctx_win = Some(target_ctx.clone());
        self.last_ctx = Some(target_ctx.clone());
        self.ts = ts;
        self.visible = true;
        self.opened_at = Instant::now();
        self.query.clear();
        self.selected = 0;
        self.last_scrolled_sel = None;
        self.gen = self.gen.wrapping_add(1).max(1);

        let mut all_packs = self.builtin_packs.clone();
        all_packs.extend(packs::load_user_packs(&packs::user_packs_dir()));
        let pack_items = packs::collect_pack_items(&all_packs, &target_ctx);
        self.items = merge_items(Vec::new(), pack_items);
        self.rebuild_metas();
        self.scanning = true;

        let _ = self.work_tx.send(WorkMsg::Scan {
            gen: self.gen,
            ctx: target_ctx,
        });

        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(self.center_pos()));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
        if let (Some(conn), Some(xid)) = (&self.x11_conn, self.own_xid) {
            let t = if ts == 0 { 1 } else { ts };
            let _ = x11::raise_and_focus(conn, self.x11_root, xid, t);
        }
    }

    fn resolve_active_target(&self) -> Option<WindowContext> {
        let conn = self.x11_conn.as_ref()?;
        let wid = x11::get_active_window(conn, self.x11_root)?;
        if Some(wid) == self.own_xid {
            return None;
        }
        let wctx = x11::get_window_context(conn, self.x11_root, wid)?;
        if wctx.pid == std::process::id() {
            return None;
        }
        Some(wctx)
    }

    fn center_pos(&self) -> egui::Pos2 {
        let mut sw = 1920.0f32;
        let mut sh = 1080.0f32;
        if let Some(conn) = &self.x11_conn {
            if let Ok(geo) = conn.get_geometry(self.x11_root) {
                if let Ok(reply) = geo.reply() {
                    sw = reply.width as f32;
                    sh = reply.height as f32;
                }
            }
        }
        let w = self.config.window_width;
        let h = self.config.window_height;
        egui::pos2(((sw - w) / 2.0).max(0.0), ((sh - h) / 2.0).max(0.0))
    }

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.ui_rx.try_recv() {
            match msg {
                UiMsg::Toggle { target, ts } => {
                    if self.visible {
                        self.hide_popup(ctx);
                    } else {
                        let resolved = target.or_else(|| self.resolve_active_target());
                        self.open_popup(ctx, resolved, ts);
                    }
                }
                UiMsg::Results { gen, items } => {
                    if gen == self.gen && self.visible {
                        self.items = items;
                        self.rebuild_metas();
                        self.scanning = false;
                        ctx.request_repaint();
                    }
                }
            }
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context, filtered: &[usize]) -> Option<(ShortcutItem, WindowContext)> {
        if !self.visible {
            return None;
        }
        let cols = self.config.columns.max(1);
        let len = filtered.len();
        let mut up = false;
        let mut down = false;
        let mut tab_fwd = false;
        let mut tab_back = false;
        let mut pg_up = false;
        let mut pg_dn = false;
        let mut enter = false;
        let mut esc = false;

        ctx.input_mut(|i| {
            up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
            down = i.consume_key(Modifiers::NONE, Key::ArrowDown);
            tab_fwd = i.consume_key(Modifiers::NONE, Key::Tab);
            tab_back = i.consume_key(Modifiers::SHIFT, Key::Tab);
            pg_up = i.consume_key(Modifiers::NONE, Key::PageUp);
            pg_dn = i.consume_key(Modifiers::NONE, Key::PageDown);
            enter = i.consume_key(Modifiers::NONE, Key::Enter);
            esc = i.consume_key(Modifiers::NONE, Key::Escape);
        });

        if esc {
            self.hide_popup(ctx);
            return None;
        }
        if len > 0 {
            if up {
                self.selected = move_index(self.selected, len, -(cols as isize));
            } else if down {
                self.selected = move_index(self.selected, len, cols as isize);
            } else if tab_fwd {
                self.selected = move_index(self.selected, len, 1);
            } else if tab_back {
                self.selected = move_index(self.selected, len, -1);
            } else if pg_up {
                self.selected = move_index(self.selected, len, -(cols as isize) * 3);
            } else if pg_dn {
                self.selected = move_index(self.selected, len, (cols as isize) * 3);
            }
        }

        if enter {
            if let Some(&idx) = filtered.get(self.selected) {
                if let (Some(item), Some(wctx)) = (self.items.get(idx), self.ctx_win.clone()) {
                    if !item.enabled {
                        return None;
                    }
                    let pair = (item.clone(), wctx);
                    self.hide_popup(ctx);
                    return Some(pair);
                }
            }
        }
        None
    }

    fn request_execute(&self, item: ShortcutItem, wctx: WindowContext) {
        let _ = self.work_tx.send(WorkMsg::Execute { item, ctx: wctx });
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

impl eframe::App for KeyCueApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.own_xid.is_none() {
            if let Ok(handle) = frame.window_handle() {
                let wid = match handle.as_raw() {
                    raw_window_handle::RawWindowHandle::Xlib(h) => h.window as u32,
                    raw_window_handle::RawWindowHandle::Xcb(h) => h.window.get() as u32,
                    _ => 0,
                };
                if wid != 0 {
                    self.own_xid = Some(wid);
                    if let Some(conn) = &self.x11_conn {
                        if let Ok(title_atom) = x11::intern_atom(conn, "_NET_WM_NAME") {
                            let _ = conn.change_property8(
                                x11rb::protocol::xproto::PropMode::REPLACE,
                                wid,
                                title_atom,
                                x11rb::protocol::xproto::AtomEnum::STRING,
                                b"keycue-overlay",
                            );
                        }
                    }
                }
            }
        }

        if !self.did_initial_hide {
            self.did_initial_hide = true;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.visible {
                self.hide_popup(ctx);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
        }

        self.handle_messages(ctx);

        if self.visible
            && self.opened_at.elapsed() > Duration::from_millis(600)
            && !ctx.input(|i| i.focused)
        {
            self.hide_popup(ctx);
        }

        if self.visible {
            let show_unbound = self.config.show_unbound_items;
            let filtered_now = filter_items(&self.items, &self.metas, &self.query, show_unbound);
            if self.selected >= filtered_now.len() {
                self.selected = filtered_now.len().saturating_sub(1);
            }
            if let Some((item, wctx)) = self.handle_keys(ctx, &filtered_now) {
                self.request_execute(item, wctx);
            }
            if self.scanning {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.visible {
            return;
        }
        let ctx = ui.ctx().clone();
        let show_unbound = self.config.show_unbound_items;
        let filtered_now = filter_items(&self.items, &self.metas, &self.query, show_unbound);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(Color32::from_rgba_unmultiplied(24, 26, 32, 250))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(70, 85, 120)))
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let app_label = self
                        .ctx_win
                        .as_ref()
                        .map(|c| {
                            let name = if !c.wm_class.is_empty() {
                                c.wm_class.clone()
                            } else {
                                c.wm_instance.clone()
                            };
                            if name.is_empty() { "当前应用".to_string() } else { name }
                        })
                        .unwrap_or_else(|| "当前应用".to_string());
                    ui.label(RichText::new(app_label).font(FontId::proportional(15.0)).color(Color32::from_rgb(170, 195, 245)).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let state_txt = if self.scanning {
                            "正在读取菜单…".to_string()
                        } else {
                            format!("匹配 {} / 共 {} 项", filtered_now.len(), self.items.len())
                        };
                        ui.label(RichText::new(state_txt).font(FontId::proportional(11.5)).color(Color32::from_rgb(145, 150, 165)));
                    });
                });

                let mut query_changed = false;
                let search_id = egui::Id::unique("keycue_search_box");
                let search_resp = ui.add(
                    TextEdit::singleline(&mut self.query)
                        .id(search_id)
                        .hint_text("输入命令名、拼音首字母或快捷键（如 xjc / Ctrl+N）…")
                        .desired_width(f32::INFINITY)
                        .font(FontId::proportional(15.0))
                        .margin(egui::Margin::symmetric(10, 7)),
                );
                if search_resp.changed() {
                    query_changed = true;
                }
                if self.opened_at.elapsed() < Duration::from_millis(300) {
                    search_resp.request_focus();
                }

                let cur_filtered = filter_items(&self.items, &self.metas, &self.query, show_unbound);
                if query_changed {
                    self.selected = 0;
                }

                ui.add_space(6.0);
                let cols = self.config.columns.max(1);
                let avail_w = ui.available_width();
                let gap = 10.0;
                let cell_w = ((avail_w - (cols as f32 - 1.0) * gap) / cols as f32).max(120.0);
                let card_h = 56.0;
                let mut clicked_exec: Option<(ShortcutItem, WindowContext)> = None;

                egui::ScrollArea::vertical()
                    .id_salt("keycue_scroll")
                    .max_height(ui.available_height() - 24.0)
                    .show(ui, |ui| {
                        if cur_filtered.is_empty() {
                            ui.add_space(20.0);
                            ui.label(
                                RichText::new("没有匹配的快捷键")
                                    .font(FontId::proportional(14.0))
                                    .color(Color32::from_rgb(150, 155, 168)),
                            );
                            return;
                        }
                        for row_start in (0..cur_filtered.len()).step_by(cols) {
                            let row_selected = self.selected >= row_start && self.selected < row_start + cols;
                            let row_rect = egui::Rect::from_min_size(
                                ui.cursor().min,
                                egui::vec2(avail_w, card_h + gap),
                            );
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for col in 0..cols {
                                    let f_idx = row_start + col;
                                    if f_idx >= cur_filtered.len() {
                                        ui.allocate_exact_size(egui::vec2(cell_w, card_h), Sense::hover());
                                        continue;
                                    }
                                    let item_idx = cur_filtered[f_idx];
                                    let is_sel = f_idx == self.selected;
                                    let bg = if is_sel {
                                        Color32::from_rgb(54, 82, 138)
                                    } else {
                                        Color32::from_rgb(38, 41, 50)
                                    };
                                    let stroke = if is_sel {
                                        Stroke::new(1.4, Color32::from_rgb(120, 170, 255))
                                    } else {
                                        Stroke::new(1.0, Color32::from_rgb(52, 56, 68))
                                    };
                                    let item = self.items[item_idx].clone();
                                    let title_color = if !item.enabled {
                                        Color32::from_rgb(125, 130, 140)
                                    } else {
                                        Color32::WHITE
                                    };
                                    let fr = egui::Frame::default()
                                        .fill(bg)
                                        .stroke(stroke)
                                        .corner_radius(egui::CornerRadius::same(8))
                                        .inner_margin(egui::Margin::symmetric(10, 5))
                                        .show(ui, |ui| {
                                          ui.vertical(|ui| {
                                            ui.set_width(cell_w - 22.0);
                                            ui.label(
                                                RichText::new(truncate_str(&item.group, 24))
                                                    .font(FontId::proportional(11.0))
                                                    .color(Color32::from_rgb(145, 158, 185)),
                                            );
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(truncate_str(&item.title, 22))
                                                        .font(FontId::proportional(14.0))
                                                        .color(title_color),
                                                );
                                                if !item.shortcut.is_empty() {
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        egui::Frame::default()
                                                            .fill(Color32::from_rgb(48, 54, 70))
                                                            .corner_radius(egui::CornerRadius::same(5))
                                                            .inner_margin(egui::Margin::symmetric(6, 1))
                                                            .show(ui, |ui| {
                                                                ui.label(
                                                                    RichText::new(&item.shortcut)
                                                                        .font(FontId::monospace(12.0))
                                                                        .color(Color32::from_rgb(165, 212, 255)),
                                                                );
                                                            });
                                                    });
                                                }
                                            });
                                          });
                                        });
                                    let resp = ui.interact(fr.response.rect, egui::Id::unique(("keycue_card", item_idx)), Sense::click());
                                    if resp.clicked() {
                                        if let Some(wctx) = self.ctx_win.clone() {
                                            clicked_exec = Some((item.clone(), wctx));
                                        }
                                    }
                                }
                            });
                            if row_selected && self.last_scrolled_sel != Some(self.selected) {
                                ui.scroll_to_rect(row_rect, Some(Align::Center));
                                self.last_scrolled_sel = Some(self.selected);
                            }
                        }
                    });

                if let Some((item, wctx)) = clicked_exec {
                    self.hide_popup(&ctx);
                    self.request_execute(item, wctx);
                }

                ui.add_space(2.0);
                let footer = "↑↓ 移动 · Tab 逐项 · Enter 执行 · Esc 关闭".to_string();
                ui.label(RichText::new(footer).font(FontId::proportional(11.0)).color(Color32::from_rgb(130, 136, 150)));
            });
    }
}
