#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod formatting;
mod panels;
mod presets;
mod screenshot;
mod theme;
mod web_server;

use crate::app::{Cal5700App, DriftLabSubView, ScreenshotTour, TopFunctionalArea, WorkspaceTab};
use crate::theme::ThemeMode;
use cal5700_core::EngineChannels;
use eframe::egui;
use std::path::PathBuf;

fn run_headless_smoke() {
    let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
    let mut app = Cal5700App::new(channels, true);
    app.seed_demo_data();

    let ctx = egui::Context::default();
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        app.theme_mode = mode;
        app.style_dirty = true;
        app.top_area = TopFunctionalArea::Calibration;
        for ws in [
            WorkspaceTab::Connect,
            WorkspaceTab::Workflow,
            WorkspaceTab::GraphAndResults,
            WorkspaceTab::Vault,
            WorkspaceTab::GpibMonitor,
        ] {
            app.active_workspace = ws;
            for p_tab in 0..3 {
                app.plot_tab = p_tab;
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    app.update_ui(ctx);
                });
            }
        }
        app.top_area = TopFunctionalArea::DriftLab;
        for d_sub in [
            DriftLabSubView::StackedMonitor,
            DriftLabSubView::SetupAndSchedule,
            DriftLabSubView::TempcoAndTables,
            DriftLabSubView::UnitAnalyzer(2),
        ] {
            app.drift_subview = d_sub;
            for sub in 0..4 {
                app.cal72_table_subtab = sub % 3;
                app.cal72_noise_submode = sub % 3;
                app.cal72_analyzer_subtab = sub;
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    app.update_ui(ctx);
                });
            }
        }
        // Also exercise System/Web/PIN Configuration and Export/Import modals
        app.config_modal_open = true;
        app.config_bundle_modal_open = true;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            app.update_ui(ctx);
        });
        app.config_modal_open = false;
        app.config_bundle_modal_open = false;
    }

    assert!(!app.completed_results.is_empty());
    assert!(!app.bus_events.is_empty());
    println!(
        "cal5700 --smoke: headless Dark/Light C2 UI, plots, Drift Lab, Config/PIN modals verified OK"
    );
}

fn print_help() {
    println!("Cal5700 — Fluke 5700 / 5720 / 5730A & HP 3458A Metrology Suite");
    println!();
    println!("USAGE:");
    println!("  cal5700 [OPTIONS]");
    println!();
    println!("OPTIONS:");
    println!("  --sim                      Start with simulated 5720A + 4x 3458A instruments");
    println!(
        "  --web [ADDR:PORT]          Enable embedded HTTP/JSON Web UI (default 127.0.0.1:8750)"
    );
    println!("  --headless                 Run without desktop GUI/OpenGL (ideal for Raspberry Pi / Linux SBC)");
    println!("  --config <PATH>            Use custom JSON profile/config file path");
    println!(
        "  --set-pin <PIN>            Configure salted SHA-256 Web Control PIN in config store"
    );
    println!("  --clear-pin                Clear Web Control PIN in config store");
    println!("  --smoke                    Run headless UI & analyzer verification self-test");
    println!("  --capture-screenshots <D>  Render full Dark/Light visual QA tour to directory <D>");
    println!("  -h, --help                 Print this help summary");
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let mut is_smoke = false;
    let mut start_in_sim = false;
    let mut headless_daemon = false;
    let mut cli_web_enabled = false;
    let mut cli_web_bind: Option<String> = None;
    let mut custom_config_path: Option<PathBuf> = None;
    let mut cli_set_pin: Option<String> = None;
    let mut cli_clear_pin = false;
    let mut screenshot_dir: Option<PathBuf> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "--smoke" => is_smoke = true,
            "--sim" => start_in_sim = true,
            "--headless" => {
                headless_daemon = true;
                cli_web_enabled = true;
            }
            "--web" => {
                cli_web_enabled = true;
                if let Some(next) = args.get(i + 1) {
                    if !next.starts_with('-') {
                        cli_web_bind = Some(next.clone());
                        i += 1;
                    }
                }
            }
            "--config" => {
                if let Some(p) = args.get(i + 1) {
                    custom_config_path = Some(PathBuf::from(p));
                    i += 1;
                }
            }
            "--set-pin" => {
                if let Some(p) = args.get(i + 1) {
                    cli_set_pin = Some(p.clone());
                    i += 1;
                }
            }
            "--clear-pin" => {
                cli_clear_pin = true;
            }
            "--capture-screenshots" => {
                if let Some(dir) = args.get(i + 1) {
                    screenshot_dir = Some(PathBuf::from(dir));
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    if is_smoke {
        run_headless_smoke();
        return Ok(());
    }

    let store_path = custom_config_path.unwrap_or_else(presets::resolve_default_store_path);

    // Apply optional CLI PIN updates before launching GUI or headless daemon
    if cli_set_pin.is_some() || cli_clear_pin {
        let mut store = presets::UserProfilesStore::load_from(&store_path);
        let snap = store.last_session.get_or_insert_with(|| {
            let mut app = Cal5700App::new(EngineChannels::dummy().0, start_in_sim);
            app.build_snapshot_for_store()
        });
        if cli_clear_pin {
            snap.web_security.clear_pin();
        }
        if let Some(ref p) = cli_set_pin {
            snap.web_security.set_pin(p);
        }
        if let Some(ref b) = cli_web_bind {
            snap.web_security.bind_addr = b.clone();
        }
        let _ = store.save_to(&store_path);
    }

    if headless_daemon {
        if let Err(e) = web_server::run_headless_web_daemon(cli_web_bind, start_in_sim, store_path)
        {
            eprintln!("cal5700 headless daemon error: {e}");
        }
        return Ok(());
    }

    let channels = if screenshot_dir.is_some() {
        EngineChannels::dummy().0
    } else {
        cal5700_core::spawn_engine()
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cal5700 — Fluke 5700 / 5720 / 5730A & HP 3458A Metrology")
            .with_inner_size([1600.0, 960.0])
            .with_min_inner_size([1240.0, 760.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Cal5700 Metrology",
        options,
        Box::new(move |cc| {
            let mut app = Cal5700App::new(channels, start_in_sim || screenshot_dir.is_some());
            if let Some(out_dir) = screenshot_dir {
                app.seed_demo_data();
                app.screenshot_tour = Some(ScreenshotTour {
                    out_dir,
                    step: 0,
                    frames_waited: 0,
                    requested_this_step: false,
                });
            } else {
                app.enable_local_persistence(store_path, start_in_sim);
                if let Some(bind) = cli_web_bind {
                    app.web_security.bind_addr = bind;
                }
                if cli_web_enabled {
                    app.web_security.enabled = true;
                    app.start_or_restart_web_server();
                }
            }
            theme::apply_theme(&cc.egui_ctx, app.theme_mode, app.ui_zoom);
            Ok(Box::new(app))
        }),
    )
}
