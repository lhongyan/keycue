use eframe::egui;
use keycue::atspi::AtspiClient;
use keycue::config::Config;
use keycue::exec;
use keycue::ipc;
use keycue::packs::{self, merge_items};
use keycue::ui::{run_hotkey_thread, run_worker, KeyCueApp, UiMsg, WorkMsg};
use keycue::x11;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn get_target_context(wid_override: Option<u32>) -> Option<keycue::WindowContext> {
    let (conn, screen_num) = x11::open_x11().ok()?;
    let root = x11::root_window(&conn, screen_num);
    let wid = wid_override
        .map(|w| w as u64)
        .map(|w| w as u32)
        .or_else(|| x11::get_active_window(&conn, root))?;
    x11::get_window_context(&conn, root, wid)
}

fn run_cli_scan(args: &[String]) -> bool {
    let mut wid_override: Option<u32> = None;
    let mut print_flag = false;
    let mut exec_title: Option<String> = None;
    let mut limit = 120usize;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--print-active" => {
                print_flag = true;
                i += 1;
            }
            "--window-id" => {
                if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<u32>().ok()) {
                    wid_override = Some(val);
                    print_flag = true;
                    i += 2;
                } else {
                    eprintln!("--window-id requires a numeric X11 window id");
                    std::process::exit(2);
                }
            }
            "--exec-title" => {
                if let Some(val) = args.get(i + 1) {
                    exec_title = Some(val.clone());
                    i += 2;
                } else {
                    return false;
                }
            }
            "--limit" => {
                if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                    limit = val;
                    i += 2;
                } else {
                    return false;
                }
            }
            _ => i += 1,
        }
    }

    if !print_flag && exec_title.is_none() {
        return false;
    }

    let Some(wctx) = get_target_context(wid_override) else {
        eprintln!("no target window context found");
        std::process::exit(2);
    };

    println!(
        "target: wid={} pid={} class='{}' inst='{}' title='{}'",
        wctx.window_id, wctx.pid, wctx.wm_class, wctx.wm_instance, wctx.title
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    rt.block_on(async {
        let t0 = Instant::now();
        let atspi_client =
            match tokio::time::timeout(Duration::from_secs(5), AtspiClient::connect()).await {
                Ok(Ok(c)) => Some(c),
                Ok(Err(e)) => {
                    eprintln!("AT-SPI connect failed: {e}");
                    None
                }
                Err(_) => {
                    eprintln!("AT-SPI connect timeout");
                    None
                }
            };
        let connect_ms = t0.elapsed().as_millis();

        let t1 = Instant::now();
        let mut atspi_items = Vec::new();
        if let Some(client) = &atspi_client {
            atspi_items = client.fetch_menu_items(&wctx).await;
        }
        let scan_ms = t1.elapsed().as_millis();

        let mut all_packs = packs::load_builtin_packs();
        all_packs.extend(packs::load_user_packs(&packs::user_packs_dir()));
        let pack_items = packs::collect_effective_pack_items(&all_packs, &wctx);
        let pack_count = pack_items.len();
        let atspi_count = atspi_items.len();
        let merged = merge_items(atspi_items, pack_items);

        println!(
            "a11y_connect={}ms, menu_scan={}ms, atspi_items={}, pack_items={}, merged={}",
            connect_ms,
            scan_ms,
            atspi_count,
            pack_count,
            merged.len()
        );
        for (idx, it) in merged.iter().take(limit).enumerate() {
            println!(
                "{:3} [{}] {}    [{}]",
                idx + 1,
                it.group,
                it.title,
                it.shortcut
            );
        }

        if let Some(needle) = exec_title {
            let lower = needle.to_ascii_lowercase();
            let found = merged
                .iter()
                .find(|it| {
                    it.enabled
                        && it.title.to_ascii_lowercase().contains(&lower)
                        && !it.shortcut.is_empty()
                })
                .or_else(|| {
                    merged
                        .iter()
                        .find(|it| it.enabled && it.title.to_ascii_lowercase().contains(&lower))
                });
            match found {
                Some(item) => {
                    println!(
                        "EXECUTING: [{}] {} [{}]",
                        item.group, item.title, item.shortcut
                    );
                    match exec::execute_item(atspi_client.as_ref(), item, &wctx).await {
                        Ok(()) => println!("EXEC OK"),
                        Err(e) => {
                            eprintln!("EXEC FAILED: {e}");
                            std::process::exit(4);
                        }
                    }
                }
                None => {
                    println!("EXEC NOT FOUND for '{}'", needle);
                    std::process::exit(3);
                }
            }
        }
    });
    true
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--toggle") {
        match ipc::run_toggle_client(true) {
            Ok(()) => return,
            Err(e) => {
                eprintln!("keycue --toggle failed: {e}");
                std::process::exit(1);
            }
        }
    }

    if run_cli_scan(&args) {
        return;
    }

    if ipc::try_send_toggle().is_ok() {
        println!("keycue is already running; sent toggle to existing instance");
        return;
    }

    let config = Config::load_or_default();
    let self_pid = std::process::id();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("keycue")
            .with_app_id("keycue")
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_taskbar(false)
            .with_window_type(egui::X11WindowType::Utility)
            .with_visible(false)
            .with_inner_size([config.window_width, config.window_height]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let result = eframe::run_native(
        "keycue",
        native_options,
        Box::new(move |cc| {
            let (ui_tx, ui_rx) = mpsc::channel::<UiMsg>();
            let (work_tx, work_rx) = mpsc::channel::<WorkMsg>();

            let worker_ctx = cc.egui_ctx.clone();
            let worker_ui_tx = ui_tx.clone();
            std::thread::Builder::new()
                .name("keycue-worker".into())
                .spawn(move || run_worker(work_rx, worker_ui_tx, worker_ctx))
                .expect("spawn worker thread");

            if config.hotkey_enabled() {
                let hk_tx = ui_tx.clone();
                let hk_ctx = cc.egui_ctx.clone();
                let hk_cfg = config.clone();
                std::thread::Builder::new()
                    .name("keycue-hotkey".into())
                    .spawn(move || run_hotkey_thread(hk_cfg, hk_tx, hk_ctx, self_pid))
                    .expect("spawn hotkey thread");
            }
            ipc::start_server(ui_tx.clone(), cc.egui_ctx.clone());

            Ok(Box::new(KeyCueApp::new(cc, config, ui_rx, work_tx)))
        }),
    );

    if let Err(e) = result {
        eprintln!("eframe error: {e}");
        std::process::exit(1);
    }
}
