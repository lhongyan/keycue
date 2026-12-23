use crate::atspi::AtspiClient;
use crate::config::Config;
use crate::exec;
use crate::model::{ShortcutItem, WindowContext};
use crate::packs::{self, merge_items};
use crate::fav::{self, FavStore};
use crate::search::{filter_items, move_index, ItemMeta};
use crate::theme;
use crate::x11;
use eframe::egui;
use egui::{
    Align, Color32, FontId, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind,
    TextEdit, ViewportCommand,
};
use raw_window_handle::HasWindowHandle;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use x11rb::wrapper::ConnectionExt as _;

#[derive(Debug)]
pub enum UiMsg {
    Toggle {
        target: Option<WindowContext>,
        ts: u32,
    },
    Results {
        gen: u64,
        items: Vec<ShortcutItem>,
    },
    ExecFailed {
        title: String,
        error: String,
    },
}

#[derive(Debug)]
pub enum WorkMsg {
    Scan {
        gen: u64,
        ctx: WindowContext,
    },
    Execute {
        item: ShortcutItem,
        ctx: WindowContext,
    },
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

pub fn run_worker(
    work_rx: mpsc::Receiver<WorkMsg>,
    ui_tx: mpsc::Sender<UiMsg>,
    egui_ctx: egui::Context,
) {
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

    while let Ok(msg) = work_rx.recv() {
        match msg {
            WorkMsg::Scan { gen, ctx: wctx } => {
                let mut all_packs = builtin_packs.clone();
                all_packs.extend(packs::load_user_packs(&packs::user_packs_dir()));
                if atspi.is_none() {
                    atspi = rt.block_on(connect_atspi_with_timeout());
                }
                let pack_items = packs::collect_effective_pack_items(&all_packs, &wctx);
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
                if let Err(error) = rt.block_on(exec::execute_item(atspi.as_ref(), &item, &wctx)) {
                    eprintln!("execute failed for '{}': {error}", item.title);
                    let title = item.title.clone();
                    if ui_tx.send(UiMsg::ExecFailed { title, error }).is_err() {
                        return;
                    }
                    egui_ctx.request_repaint();
                }
            }
        }
    }
}

pub fn run_hotkey_thread(
    config: Config,
    ui_tx: mpsc::Sender<UiMsg>,
    egui_ctx: egui::Context,
    self_pid: u32,
) {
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

fn hotkey_loop_once(
    config: &Config,
    ui_tx: &mpsc::Sender<UiMsg>,
    egui_ctx: &egui::Context,
    self_pid: u32,
) -> Result<(), String> {
    let (conn, screen_num) = x11::open_x11()?;
    let root = x11::root_window(&conn, screen_num);
    let (keysym, mods) =
        x11::parse_hotkey_spec(&config.hotkey).map_err(|e| format!("hotkey parse: {e}"))?;
    let keycode = x11::keysym_to_keycode(&conn, keysym)
        .ok_or_else(|| "cannot map hotkey keysym to keycode".to_string())?;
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
    search_mode: bool,
    completion_move_cursor_end: bool,
    selected: usize,
    scanning: bool,
    last_scrolled_sel: Option<usize>,
    prev_sel_index: usize,
    trail_from_rect: Option<egui::Rect>,
    last_sel_rect: Option<egui::Rect>,
    trail_started: Instant,
    last_query_snapshot: String,
    error_notice: Option<(String, Instant)>,
    error_reopened_popup: bool,
    store: FavStore,
    show_excluded: bool,
}

impl KeyCueApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: Config,
        ui_rx: mpsc::Receiver<UiMsg>,
        work_tx: mpsc::Sender<WorkMsg>,
    ) -> Self {
        theme::load_fonts(&cc.egui_ctx);
        // Match Qt/KDE 1:1 physical pixel sizing instead of winit's physical-DPI-derived scale.
        cc.egui_ctx.set_pixels_per_point(1.0);
        // Solid cursor avoids waking up the GPU/compositor twice a second while overlay is idle.
        cc.egui_ctx.global_style_mut(|style| {
            style.visuals.text_cursor.blink = false;
            style.visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(249, 115, 62, 90);
            style.visuals.selection.stroke = Stroke::new(1.0, theme::ACCENT);
            style.visuals.extreme_bg_color = theme::BG_SEARCH;
            style.visuals.panel_fill = Color32::TRANSPARENT;
            style.visuals.window_fill = Color32::TRANSPARENT;
        });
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
            search_mode: false,
            completion_move_cursor_end: false,
            selected: 0,
            scanning: false,
            last_scrolled_sel: None,
            prev_sel_index: 0,
            trail_from_rect: None,
            last_sel_rect: None,
            trail_started: Instant::now(),
            last_query_snapshot: String::new(),
            error_notice: None,
            error_reopened_popup: false,
            store: FavStore::load(),
            show_excluded: false,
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
        self.last_query_snapshot.clear();
        self.search_mode = false;
        self.completion_move_cursor_end = false;
        self.error_reopened_popup = false;
        self.show_excluded = false;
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
        self.last_query_snapshot.clear();
        self.error_notice = None;
        self.error_reopened_popup = false;
        self.show_excluded = false;
        self.store = FavStore::load();
        self.search_mode = false;
        self.completion_move_cursor_end = false;
        self.selected = 0;
        self.last_scrolled_sel = None;
        self.prev_sel_index = 0;
        self.trail_from_rect = None;
        self.last_sel_rect = None;
        self.trail_started = Instant::now();
        self.gen = self.gen.wrapping_add(1).max(1);

        let mut all_packs = self.builtin_packs.clone();
        all_packs.extend(packs::load_user_packs(&packs::user_packs_dir()));
        let pack_items = packs::collect_effective_pack_items(&all_packs, &target_ctx);
        self.items = merge_items(Vec::new(), pack_items);
        self.rebuild_metas();
        self.scanning = true;

        let _ = self.work_tx.send(WorkMsg::Scan {
            gen: self.gen,
            ctx: target_ctx,
        });

        self.apply_window_geometry(ctx);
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

    fn logical_geometry(&self, ctx: &egui::Context) -> (egui::Pos2, egui::Vec2) {
        ctx.set_pixels_per_point(1.0);
        let ppp = ctx.pixels_per_point().max(0.25);
        let w = self.config.window_width.max(320.0);
        let h = self.config.window_height.max(240.0);
        let (px, py) = self
            .x11_conn
            .as_ref()
            .and_then(|conn| x11::cursor_monitor_rect(conn, self.x11_root))
            .map(|(mx, my, mw, mh)| {
                let p = theme::center_in_monitor(mx as f32, my as f32, mw as f32, mh as f32, w, h);
                (p.x, p.y)
            })
            .unwrap_or_else(|| {
                let mon = ctx
                    .input(|i| i.viewport().monitor_size)
                    .filter(|s| s.x > 0.0 && s.y > 0.0)
                    .unwrap_or(egui::vec2(1920.0, 1080.0));
                let p = theme::center_in_monitor(0.0, 0.0, mon.x, mon.y, w, h);
                (p.x, p.y)
            });

        (egui::pos2(px / ppp, py / ppp), egui::vec2(w / ppp, h / ppp))
    }

    fn apply_window_geometry(&self, ctx: &egui::Context) {
        let (pos, size) = self.logical_geometry(ctx);
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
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
                UiMsg::ExecFailed { title, error } => {
                    self.error_notice =
                        Some((format!("执行「{title}」失败：{error}"), Instant::now()));
                    if !self.visible {
                        self.apply_window_geometry(ctx);
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                        self.visible = true;
                        self.opened_at = Instant::now();
                        self.error_reopened_popup = true;
                        if let (Some(conn), Some(xid)) = (&self.x11_conn, self.own_xid) {
                            let _ = x11::raise_and_focus(conn, self.x11_root, xid, 1);
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }
    }

    fn current_scope(&self) -> String {
        fav::scope_of(self.ctx_win.as_ref())
    }

    fn filtered_items(&self, show_unbound: bool) -> Vec<usize> {
        let scope = self.current_scope();
        let base = filter_items(
            &self.items,
            &self.metas,
            &self.query,
            show_unbound || self.show_excluded,
        );
        base.into_iter()
            .filter(|&i| self.store.is_excluded(&scope, &self.items[i]) == self.show_excluded)
            .collect()
    }

    fn visual_order_for(&self, filtered: &[usize]) -> Vec<usize> {
        let base = theme::visual_order(&self.items, filtered);
        if self.query.trim().is_empty() && !self.show_excluded {
            fav::default_order(&self.items, &base, &self.current_scope(), &self.store)
        } else {
            base
        }
    }

    fn handle_keys(
        &mut self,
        ctx: &egui::Context,
        filtered: &[usize],
    ) -> Option<(ShortcutItem, WindowContext)> {
        if !self.visible {
            return None;
        }
        let cols = self.config.columns.max(1);
        let len = filtered.len();
        let mut delta: Option<isize> = None;
        let mut enter = false;

        if self.search_mode {
            // Search mode: let normal characters flow into the prompt, intercept only
            // navigation keys (Up/Down, Ctrl+B/F), Tab completion, Enter and Esc.
            let mut exit_search = false;
            let mut tab_complete = false;
            ctx.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    exit_search = true;
                    return;
                }
                if i.consume_key(Modifiers::NONE, Key::Tab) {
                    tab_complete = true;
                    return;
                }
                if i.consume_key(Modifiers::SHIFT, Key::Tab) {
                    // Consume Shift+Tab too so focus never leaves the command prompt.
                    return;
                }
                let up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
                let dn = i.consume_key(Modifiers::NONE, Key::ArrowDown);
                let p_up = i.consume_key(Modifiers::CTRL, Key::B);
                let p_dn = i.consume_key(Modifiers::CTRL, Key::F);
                if up {
                    delta = Some(-(cols as isize));
                } else if dn {
                    delta = Some(cols as isize);
                } else if p_up {
                    delta = Some(-page_step(cols));
                } else if p_dn {
                    delta = Some(page_step(cols));
                }
                enter = i.consume_key(Modifiers::NONE, Key::Enter);
            });
            if exit_search {
                self.search_mode = false;
                self.query.clear();
                self.completion_move_cursor_end = false;
                self.selected = 0;
                ctx.request_repaint();
                return None;
            }
            if tab_complete {
                let ranked = self.filtered_items(self.config.show_unbound_items);
                let cands =
                    crate::search::completion_candidates(&self.items, &ranked, &self.query, 8);
                if let Some(first) = cands.first() {
                    self.query = first.clone();
                    self.last_query_snapshot = self.query.clone();
                    self.selected = 0;
                    self.completion_move_cursor_end = true;
                    ctx.request_repaint();
                }
                return None;
            }
        } else {
            // Normal mode: no text input widget exists, so hjkl and / are pure navigation.
            let mut close_popup = false;
            let mut open_search = false;
            let mut toggle_fav = false;
            let mut toggle_exclude = false;
            let mut toggle_excluded_view = false;
            ctx.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    close_popup = true;
                    return;
                }
                if i.consume_key(Modifiers::SHIFT, Key::X) {
                    toggle_excluded_view = true;
                    return;
                }
                if i.consume_key(Modifiers::NONE, Key::X) {
                    toggle_exclude = true;
                    return;
                }
                if i.consume_key(Modifiers::NONE, Key::F) {
                    toggle_fav = true;
                    return;
                }
                let p_up = i.consume_key(Modifiers::CTRL, Key::B)
                    | i.consume_key(Modifiers::NONE, Key::PageUp);
                let p_dn = i.consume_key(Modifiers::CTRL, Key::F)
                    | i.consume_key(Modifiers::NONE, Key::PageDown);
                if p_up {
                    delta = Some(-page_step(cols));
                } else if p_dn {
                    delta = Some(page_step(cols));
                } else if i.consume_key(Modifiers::NONE, Key::H)
                    | i.consume_key(Modifiers::NONE, Key::ArrowLeft)
                {
                    delta = Some(-1);
                } else if i.consume_key(Modifiers::NONE, Key::L)
                    | i.consume_key(Modifiers::NONE, Key::ArrowRight)
                {
                    delta = Some(1);
                } else if i.consume_key(Modifiers::NONE, Key::K)
                    | i.consume_key(Modifiers::NONE, Key::ArrowUp)
                {
                    delta = Some(-(cols as isize));
                } else if i.consume_key(Modifiers::NONE, Key::J)
                    | i.consume_key(Modifiers::NONE, Key::ArrowDown)
                {
                    delta = Some(cols as isize);
                } else if i.consume_key(Modifiers::SHIFT, Key::Tab) {
                    delta = Some(-1);
                } else if i.consume_key(Modifiers::NONE, Key::Tab) {
                    delta = Some(1);
                }
                let colon_key = i.consume_key(Modifiers::SHIFT, Key::Semicolon)
                    | i.consume_key(Modifiers::SHIFT, Key::Colon)
                    | i.consume_key(Modifiers::NONE, Key::Colon)
                    | i.consume_key(Modifiers::NONE, Key::Slash);
                if colon_key {
                    open_search = true;
                }
                let has_colon_text = i
                    .events
                    .iter()
                    .any(|ev| matches!(ev, egui::Event::Text(t) if t == ":" || t == "："));
                if has_colon_text {
                    i.events
                        .retain(|ev| !matches!(ev, egui::Event::Text(t) if t == ":" || t == "："));
                    open_search = true;
                }
                enter = i.consume_key(Modifiers::NONE, Key::Enter);
            });
            if close_popup {
                self.hide_popup(ctx);
                return None;
            }
            if open_search {
                self.search_mode = true;
                self.query.clear();
                self.selected = 0;
                self.completion_move_cursor_end = false;
                ctx.request_repaint();
                return None;
            }
            if toggle_excluded_view {
                self.show_excluded = !self.show_excluded;
                self.query.clear();
                self.last_query_snapshot.clear();
                self.selected = 0;
                self.last_scrolled_sel = None;
                self.trail_from_rect = None;
                ctx.request_repaint();
                return None;
            }
            if toggle_fav || toggle_exclude {
                if let Some(&item_idx) = filtered.get(self.selected) {
                    let item = self.items[item_idx].clone();
                    let scope = self.current_scope();
                    if toggle_fav {
                        self.store.toggle_fav(&scope, &item);
                    } else {
                        self.store.toggle_excluded(&scope, &item);
                    }
                    self.store.save();
                    self.trail_from_rect = None;
                    self.last_scrolled_sel = None;
                    if toggle_fav {
                        let show_unbound = self.config.show_unbound_items;
                        let f_now = self.filtered_items(show_unbound);
                        let o_now = self.visual_order_for(&f_now);
                        if let Some(pos) = o_now.iter().position(|&i| i == item_idx) {
                            self.selected = pos;
                        }
                    }
                    ctx.request_repaint();
                }
                return None;
            }
        }

        if let Some(d) = delta {
            if len > 0 {
                self.selected = move_index(self.selected, len, d);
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

    fn request_execute(&mut self, item: ShortcutItem, wctx: WindowContext) {
        self.store.record_use(&self.current_scope(), &item, fav::now_secs());
        self.store.save();
        let _ = self.work_tx.send(WorkMsg::Execute { item, ctx: wctx });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_grid_rows(
        &mut self,
        ui: &mut egui::Ui,
        section: &[usize],
        start_v_idx: usize,
        cols: usize,
        cell_w: f32,
        row_h: f32,
        gap_x: f32,
        gap_y: f32,
        content_w: f32,
        trail_raw_t: f32,
        trail_eased_t: f32,
        trail_animating: bool,
        clicked_exec: &mut Option<(ShortcutItem, WindowContext)>,
    ) {
        let ctx = ui.ctx().clone();
        for (local_row, row) in section.chunks(cols).enumerate() {
            let row_v_start = start_v_idx + local_row * cols;
            let row_rect = Rect::from_min_size(ui.cursor().min, egui::vec2(content_w, row_h + gap_y));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap_x;
                for (col_no, &item_idx) in row.iter().enumerate() {
                    let v_idx = row_v_start + col_no;
                    let item = self.items[item_idx].clone();
                    let is_sel = v_idx == self.selected;
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(cell_w, row_h), Sense::click());
                    if is_sel {
                        let draw_rect = match self.trail_from_rect.filter(|_| trail_animating) {
                            Some(from) => Rect::from_min_max(
                                egui::pos2(
                                    from.min.x + (rect.min.x - from.min.x) * trail_eased_t,
                                    from.min.y + (rect.min.y - from.min.y) * trail_eased_t,
                                ),
                                egui::pos2(
                                    from.max.x + (rect.max.x - from.max.x) * trail_eased_t,
                                    from.max.y + (rect.max.y - from.max.y) * trail_eased_t,
                                ),
                            ),
                            None => rect,
                        };
                        if trail_animating {
                            if let Some(from) = self.trail_from_rect {
                                let band = Rect::from_min_max(
                                    egui::pos2(
                                        draw_rect.min.x.min(from.min.x),
                                        draw_rect.min.y.min(from.min.y),
                                    ),
                                    egui::pos2(
                                        draw_rect.max.x.max(from.max.x),
                                        draw_rect.max.y.max(from.max.y),
                                    ),
                                )
                                .shrink2(egui::vec2(1.5, 3.0));
                                if band.is_positive() {
                                    let alpha = (32.0 * (1.0 - trail_raw_t)) as u8;
                                    ui.painter().rect(
                                        band,
                                        egui::CornerRadius::same(8),
                                        Color32::from_rgba_unmultiplied(249, 115, 62, alpha),
                                        Stroke::NONE,
                                        StrokeKind::Inside,
                                    );
                                }
                            }
                        }
                        ui.painter().rect(
                            draw_rect,
                            egui::CornerRadius::same(8),
                            theme::BG_ROW_SEL,
                            Stroke::new(1.0, theme::ACCENT_SOFT),
                            StrokeKind::Inside,
                        );
                        let bar = Rect::from_min_max(
                            draw_rect.min + egui::vec2(2.5, 6.0),
                            egui::pos2(draw_rect.min.x + 5.0, draw_rect.max.y - 6.0),
                        );
                        ui.painter().rect(
                            bar,
                            egui::CornerRadius::same(2),
                            theme::ACCENT,
                            Stroke::NONE,
                            StrokeKind::Inside,
                        );
                        self.last_sel_rect = Some(draw_rect);
                    } else if resp.hovered() {
                        ui.painter().rect(
                            rect,
                            egui::CornerRadius::same(8),
                            theme::BG_ROW,
                            Stroke::new(1.0, theme::BORDER_PANEL),
                            StrokeKind::Inside,
                        );
                    }
                    if resp.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }

                    let keycaps_w = if item.shortcut.is_empty() {
                        0.0
                    } else {
                        measure_keycaps(ui, &item.shortcut)
                    };
                    let left_pad = 10.0;
                    let title_max_w = (cell_w
                        - left_pad
                        - 10.0
                        - if keycaps_w > 0.0 { keycaps_w + 10.0 } else { 0.0 })
                        .max(20.0);
                    let font = theme::font_regular(14.0);
                    let title_color = if !item.enabled {
                        theme::TEXT_DISABLED
                    } else if is_sel {
                        Color32::WHITE
                    } else {
                        theme::TEXT_PRIMARY
                    };
                    let title_str = theme::ellipsize_with(&item.title, title_max_w, |s| {
                        ui.painter()
                            .layout_no_wrap(s.to_string(), font.clone(), theme::TEXT_PRIMARY)
                            .size()
                            .x
                    });
                    let searching = !self.query.trim().is_empty();
                    let (hl_indices, sc_hit) = if searching {
                        crate::search::match_highlights(&title_str, &item.shortcut, &self.query)
                    } else {
                        (Vec::new(), false)
                    };
                    if keycaps_w > 0.0 {
                        paint_keycaps_right(
                            ui,
                            rect.max.x - 11.0,
                            rect.center().y,
                            &item.shortcut,
                            is_sel,
                            sc_hit,
                        );
                    }
                    let hl_color = theme::ACCENT;
                    let galley = if hl_indices.is_empty() {
                        ui.painter().layout_no_wrap(title_str, font, title_color)
                    } else {
                        let job = title_layout_job(&title_str, font, title_color, hl_color, &hl_indices);
                        ui.painter().layout_job(job)
                    };
                    ui.painter().galley(
                        egui::pos2(
                            rect.min.x + left_pad,
                            rect.center().y - galley.size().y / 2.0,
                        ),
                        galley,
                        title_color,
                    );

                    if resp.clicked() {
                        if let Some(wctx) = self.ctx_win.clone() {
                            *clicked_exec = Some((item.clone(), wctx));
                        }
                    }
                }
            });
            if row_v_start <= self.selected
                && self.selected < row_v_start + cols
                && self.last_scrolled_sel != Some(self.selected)
            {
                ui.scroll_to_rect_animation(
                    row_rect,
                    None,
                    egui::style::ScrollAnimation::none(),
                );
                self.last_scrolled_sel = Some(self.selected);
            }
        }
    }
}

fn measure_keycaps(ui: &egui::Ui, shortcut: &str) -> f32 {
    let font = theme::font_key(12.0);
    let h = 22.0;
    let p = ui.painter().clone();
    let mut total_w = 0.0;
    for (ci, keys) in theme::split_keycaps(shortcut).iter().enumerate() {
        if ci > 0 {
            total_w += 11.0;
        }
        for (ki, k) in keys.iter().enumerate() {
            if ki > 0 {
                total_w += 3.5;
            }
            let label = theme::key_label(k);
            let tw = p
                .layout_no_wrap(label.to_string(), font.clone(), theme::KEY_TEXT)
                .size()
                .x;
            total_w += (tw + 14.0).max(h * 0.95);
        }
    }
    total_w
}

fn title_layout_job(
    text: &str,
    font: FontId,
    base_color: Color32,
    hl_color: Color32,
    indices: &[usize],
) -> egui::text::LayoutJob {
    let hl: std::collections::HashSet<usize> = indices.iter().copied().collect();
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut cur = String::new();
    let mut cur_hl: Option<bool> = None;
    for (i, ch) in text.chars().enumerate() {
        let is_hl = hl.contains(&i);
        if cur_hl != Some(is_hl) {
            if let Some(prev) = cur_hl {
                let col = if prev { hl_color } else { base_color };
                job.append(
                    &cur,
                    0.0,
                    egui::TextFormat {
                        font_id: font.clone(),
                        color: col,
                        ..Default::default()
                    },
                );
                cur.clear();
            }
            cur_hl = Some(is_hl);
        }
        cur.push(ch);
    }
    if let Some(prev) = cur_hl {
        let col = if prev { hl_color } else { base_color };
        job.append(
            &cur,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: col,
                ..Default::default()
            },
        );
    }
    job
}

fn paint_keycaps_right(
    ui: &egui::Ui,
    right_x: f32,
    center_y: f32,
    shortcut: &str,
    is_sel: bool,
    accented: bool,
) -> f32 {
    let font = theme::font_key(12.0);
    let h = 22.0;
    let chords = theme::split_keycaps(shortcut);
    if chords.is_empty() {
        return 0.0;
    }

    let p = ui.painter().clone();
    let key_w = |label: &str| -> f32 {
        let tw = p
            .layout_no_wrap(label.to_string(), font.clone(), theme::KEY_TEXT)
            .size()
            .x;
        (tw + 14.0).max(h * 0.95)
    };

    let total_w = measure_keycaps(ui, shortcut);

    let mut x = right_x - total_w;
    let top = center_y - h / 2.0;
    for (ci, keys) in chords.iter().enumerate() {
        if ci > 0 {
            let sep = p.layout_no_wrap(
                "›".to_string(),
                theme::font_regular(12.0),
                theme::TEXT_MUTED,
            );
            p.galley(
                egui::pos2(
                    x + (11.0 - sep.size().x) / 2.0,
                    top + (h - sep.size().y) / 2.0 - 0.5,
                ),
                sep,
                theme::TEXT_MUTED,
            );
            x += 11.0;
        }
        for (ki, k) in keys.iter().enumerate() {
            if ki > 0 {
                x += 3.5;
            }
            let label = theme::key_label(k);
            let w = key_w(label);
            let txt_col = if accented {
                theme::ACCENT
            } else {
                theme::KEY_TEXT
            };
            let border_col = if accented {
                theme::ACCENT_SOFT
            } else if is_sel {
                Color32::from_rgb(96, 88, 90)
            } else {
                theme::KEY_BORDER
            };
            let galley = p.layout_no_wrap(label.to_string(), font.clone(), txt_col);
            let r = Rect::from_min_size(egui::pos2(x, top), egui::vec2(w, h));
            p.rect(
                r.translate(egui::vec2(0.0, 1.8)),
                egui::CornerRadius::same(5),
                theme::KEY_EDGE,
                Stroke::NONE,
                StrokeKind::Inside,
            );
            p.rect(
                r,
                egui::CornerRadius::same(5),
                theme::KEY_BG,
                Stroke::new(1.0, border_col),
                StrokeKind::Inside,
            );
            p.galley(
                egui::pos2(
                    r.center().x - galley.size().x / 2.0,
                    top + (h - galley.size().y) / 2.0 - 0.5,
                ),
                galley,
                txt_col,
            );
            x += w;
        }
    }
    total_w
}

fn page_step(cols: usize) -> isize {
    (cols.max(1) as isize) * 8
}

#[cfg(test)]
mod tests {
    #[test]
    fn page_step_is_eight_rows() {
        assert_eq!(super::page_step(2), 16);
        assert_eq!(super::page_step(3), 24);
        assert_eq!(super::page_step(0), 8);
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

        if let Some((_, started)) = &self.error_notice {
            let elapsed = started.elapsed();
            let ttl = Duration::from_secs(4);
            if elapsed >= ttl {
                self.error_notice = None;
                if self.error_reopened_popup && self.visible {
                    self.hide_popup(ctx);
                }
            } else {
                ctx.request_repaint_after(ttl - elapsed + Duration::from_millis(20));
            }
        }

        if self.visible {
            if self.query != self.last_query_snapshot {
                // Keep selection synced before Enter handling so same-frame type+Enter runs top match.
                self.selected = 0;
                self.last_query_snapshot = self.query.clone();
            }
            let show_unbound = self.config.show_unbound_items;
            let filtered_now = self.filtered_items(show_unbound);
            let order = self.visual_order_for(&filtered_now);
            if self.selected >= order.len() {
                self.selected = order.len().saturating_sub(1);
            }
            if let Some((item, wctx)) = self.handle_keys(ctx, &order) {
                self.request_execute(item, wctx);
            }
            if self.scanning {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.visible {
            return;
        }
        let ctx = ui.ctx().clone();
        let show_unbound = self.config.show_unbound_items;
        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(Color32::TRANSPARENT).inner_margin(egui::Margin::same(18)))
            .show(ui, |ui| {
                let avail_w = ui.available_width();
                let avail_h = ui.available_height();
                egui::Frame::default()
                    .fill(Color32::from_rgba_unmultiplied(28, 28, 33, 247))
                    .stroke(Stroke::new(1.0, theme::BORDER_PANEL))
                    .corner_radius(egui::CornerRadius::same(14))
                    .shadow(egui::Shadow {
                        offset: [0, 10],
                        blur: 24,
                        spread: 3,
                        color: Color32::from_rgba_unmultiplied(0, 0, 0, 115),
                    })
                    .inner_margin(egui::Margin::symmetric(18, 13))
                    .show(ui, |ui| {
                        ui.set_min_size(egui::vec2(avail_w - 36.0, avail_h - 26.0));

                        let cur_filtered = self.filtered_items(show_unbound);
                        let order_now = self.visual_order_for(&cur_filtered);

                        // Header row: app name + window title on the left, status on the right.
                        ui.horizontal(|ui| {
                            let (app_label, win_title) = self
                                .ctx_win
                                .as_ref()
                                .map(|c| {
                                    let name = if !c.wm_class.is_empty() {
                                        c.wm_class.clone()
                                    } else {
                                        c.wm_instance.clone()
                                    };
                                    let name = if name.is_empty() { "当前应用".to_string() } else { name };
                                    let title = if c.title.is_empty() || c.title == name { String::new() } else { c.title.clone() };
                                    (name, title)
                                })
                                .unwrap_or_else(|| ("当前应用".to_string(), String::new()));

                            ui.label(RichText::new(app_label).font(theme::font_bold(16.5)).color(theme::TEXT_PRIMARY));
                            if !win_title.is_empty() {
                                ui.add_space(6.0);
                                ui.add(egui::Label::new(
                                    RichText::new(win_title).font(theme::font_regular(12.5)).color(theme::TEXT_MUTED),
                                ).truncate());
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if self.show_excluded {
                                    ui.label(RichText::new("已排除列表 · 按 x 恢复 · Shift+X 返回").font(theme::font_regular(12.0)).color(theme::ACCENT));
                                } else if self.search_mode {
                                    ui.label(RichText::new("搜索中 · Esc 返回").font(theme::font_regular(12.0)).color(theme::ACCENT));
                                } else {
                                    let state_txt = if self.scanning {
                                        "正在读取菜单…".to_string()
                                    } else {
                                        format!("f 收藏  x 排除  : 搜索  ·  共 {} 项", cur_filtered.len())
                                    };
                                    ui.label(RichText::new(state_txt).font(theme::font_regular(12.0)).color(theme::TEXT_MUTED));
                                }
                            });
                        });


                        ui.add_space(8.0);
                        let cols = self.config.columns.max(1);
                        let content_w = ui.available_width();
                        let gap_x = 8.0;
                        let gap_y = 3.0;
                        let row_h = 34.0;
                        let cell_w = ((content_w - (cols as f32 - 1.0) * gap_x) / cols as f32).max(120.0);
                        let mut clicked_exec: Option<(ShortcutItem, WindowContext)> = None;

                        if self.selected != self.prev_sel_index {
                            self.trail_from_rect = self.last_sel_rect;
                            self.trail_started = Instant::now();
                            self.prev_sel_index = self.selected;
                        }
                        const TRAIL_DURATION: f32 = 0.14;
                        let trail_raw_t = (self.trail_started.elapsed().as_secs_f32() / TRAIL_DURATION).min(1.0);
                        let trail_eased_t = 1.0 - (1.0 - trail_raw_t).powi(3);
                        let trail_animating = trail_raw_t < 1.0 && self.trail_from_rect.is_some();
                        if trail_animating {
                            // Request repaint only during the brief movement animation (zero idle CPU afterwards).
                            ctx.request_repaint_after(Duration::from_millis(16));
                        }

                        egui::ScrollArea::vertical()
                            .id_salt("keycue_scroll")
                            .auto_shrink([false, false])
                            .max_height((ui.available_height() - 50.0).max(80.0))
                            .show(ui, |ui| {
                                ui.set_width(content_w);
                                if cur_filtered.is_empty() {
                                    ui.add_space(36.0);
                                    ui.vertical_centered(|ui| {
                                        let empty_title = if self.show_excluded {
                                            "当前没有已排除的快捷键"
                                        } else {
                                            "没有匹配的快捷键"
                                        };
                                        let empty_hint = if self.show_excluded {
                                            "在正常列表选中一项按 x 即可排除"
                                        } else {
                                            "换个关键词试试，支持拼音首字母（如 xjc）或快捷键组合"
                                        };
                                        ui.label(
                                            RichText::new(empty_title)
                                                .font(theme::font_bold(14.0))
                                                .color(theme::TEXT_SECONDARY),
                                        );
                                        ui.add_space(5.0);
                                        ui.label(
                                            RichText::new(empty_hint)
                                                .font(theme::font_regular(12.5))
                                                .color(theme::TEXT_MUTED),
                                        );
                                    });
                                    return;
                                }

                                let scope = self.current_scope();
                                let fav_prefix = if self.query.trim().is_empty() && !self.show_excluded {
                                    order_now
                                        .iter()
                                        .take_while(|&&i| self.store.is_fav(&scope, &self.items[i]))
                                        .count()
                                } else {
                                    0
                                };
                                self.render_grid_rows(
                                    ui,
                                    &order_now[..fav_prefix],
                                    0,
                                    cols,
                                    cell_w,
                                    row_h,
                                    gap_x,
                                    gap_y,
                                    content_w,
                                    trail_raw_t,
                                    trail_eased_t,
                                    trail_animating,
                                    &mut clicked_exec,
                                );
                                if fav_prefix > 0 && fav_prefix < order_now.len() {
                                    ui.add_space(5.0);
                                    let line_y = ui.cursor().top();
                                    let left = ui.cursor().left();
                                    ui.painter().rect_filled(
                                        Rect::from_min_size(
                                            egui::pos2(left, line_y.round()),
                                            egui::vec2(content_w, 1.0),
                                        ),
                                        0.0,
                                        theme::BORDER_PANEL,
                                    );
                                    ui.add_space(5.0);
                                }
                                self.render_grid_rows(
                                    ui,
                                    &order_now[fav_prefix..],
                                    fav_prefix,
                                    cols,
                                    cell_w,
                                    row_h,
                                    gap_x,
                                    gap_y,
                                    content_w,
                                    trail_raw_t,
                                    trail_eased_t,
                                    trail_animating,
                                    &mut clicked_exec,
                                );
                            });

                        if let Some((item, wctx)) = clicked_exec {
                            self.hide_popup(&ctx);
                            self.request_execute(item, wctx);
                        }

                        ui.add_space(5.0);
                        let line_y = ui.cursor().top();
                        ui.painter().line_segment(
                            [egui::pos2(ui.cursor().left(), line_y), egui::pos2(ui.cursor().right(), line_y)],
                            Stroke::new(1.0, theme::BORDER_PANEL),
                        );
                        ui.add_space(5.0);

                        if self.search_mode {
                            // Paint prompt and hint galley centered on TextEdit's exact galley line so baselines match.
                            let cands = crate::search::completion_candidates(&self.items, &cur_filtered, &self.query, 8);
                            let hint_text = cands.first().map(|cand| {
                                let short = theme::ellipsize_with(cand, 220.0, |s| {
                                    ui.painter()
                                        .layout_no_wrap(s.to_string(), theme::font_regular(12.0), theme::TEXT_MUTED)
                                        .size()
                                        .x
                                });
                                format!("[Tab → {short}]")
                            });
                            let prompt_font = theme::font_regular(14.0);
                            let hint_font = theme::font_regular(12.0);
                            let hint_galley = hint_text
                                .map(|s| ui.painter().layout_no_wrap(s, hint_font, theme::TEXT_MUTED));
                            let hint_w = hint_galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);

                            let colon_galley = ui.painter().layout_no_wrap(
                                ":".to_string(),
                                theme::font_bold(15.0),
                                theme::ACCENT,
                            );
                            let colon_w = colon_galley.size().x;
                            let colon_gap = 7.0;
                            let hint_gap = if hint_w > 0.0 { 12.0 } else { 0.0 };

                            let q_width = ui
                                .painter()
                                .layout_no_wrap(self.query.clone(), prompt_font.clone(), theme::TEXT_PRIMARY)
                                .size()
                                .x;

                            let avail_w = ui.available_width();
                            let (row_rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, 28.0), Sense::hover());
                            let edit_left = row_rect.min.x + colon_w + colon_gap;
                            let max_edit_w = (row_rect.max.x - edit_left - hint_w - hint_gap).max(28.0);
                            let edit_w = (q_width + 20.0).clamp(28.0, max_edit_w);

                            let search_id = egui::Id::unique("keycue_search_input");
                            let edit_rect = Rect::from_min_max(
                                egui::pos2(edit_left, row_rect.min.y),
                                egui::pos2(edit_left + edit_w, row_rect.max.y),
                            );
                            let r = ui.put(
                                edit_rect,
                                TextEdit::singleline(&mut self.query)
                                    .id(search_id)
                                    .desired_width(edit_w)
                                    .font(prompt_font)
                                    .text_color(theme::TEXT_PRIMARY)
                                    .align(egui::Align2::LEFT_CENTER)
                                    .frame(
                                        egui::Frame::default()
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE)
                                            .inner_margin(egui::Margin::ZERO),
                                    )
                                    .margin(egui::Margin::ZERO),
                            );
                            let line_cy = r.rect.center().y;
                            ui.painter().galley(
                                egui::pos2(row_rect.min.x, line_cy - colon_galley.size().y / 2.0),
                                colon_galley,
                                theme::ACCENT,
                            );
                            if let Some(hg) = hint_galley {
                                ui.painter().galley(
                                    egui::pos2(edit_left + edit_w + hint_gap, line_cy - hg.size().y / 2.0),
                                    hg,
                                    theme::TEXT_MUTED,
                                );
                            }

                            if r.changed() {
                                self.selected = 0;
                                ctx.request_repaint();
                            }
                            if self.completion_move_cursor_end {
                                self.completion_move_cursor_end = false;
                                if let Some(mut st) =
                                    egui::widgets::text_edit::TextEditState::load(&ctx, search_id)
                                {
                                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                                        egui::text::CCursor::end_of_str(&self.query),
                                    )));
                                    st.store(&ctx, search_id);
                                }
                            }
                            r.request_focus();
                        } else if let Some((msg, _)) = self
                            .error_notice
                            .as_ref()
                            .filter(|(_, t)| t.elapsed() < Duration::from_secs(4))
                        {
                            // Show transient execution error in the reserved command-line row (auto-clears in 4s).
                            let (slot_rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 28.0),
                                Sense::hover(),
                            );
                            let font = theme::font_regular(13.0);
                            let max_w = (slot_rect.width() - 4.0).max(20.0);
                            let text = theme::ellipsize_with(msg, max_w, |s| {
                                ui.painter()
                                    .layout_no_wrap(s.to_string(), font.clone(), theme::TEXT_PRIMARY)
                                    .size()
                                    .x
                            });
                            let g = ui.painter().layout_no_wrap(text, font, Color32::from_rgb(255, 118, 105));
                            ui.painter().galley(
                                egui::pos2(slot_rect.min.x, slot_rect.center().y - g.size().y / 2.0),
                                g,
                                Color32::from_rgb(255, 118, 105),
                            );
                        } else {
                            // Reserve the fixed command-line row slot below the separator in normal mode
                            // so the line and grid height never shift when toggling ':' input.
                            ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::hover());
                        }
                    });
            });
    }
}
