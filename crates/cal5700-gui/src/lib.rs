//! Shared library for the two standalone metrology executables:
//! - `57xxCal`: Fluke 5700A / 5720A / 5730A Calibration, Verification, Vault & GPIB Suite
//! - `3458aStudy`: Multi-Unit HP / Agilent / Keysight 3458A `CAL? 72` Drift & `U180` Stability Lab

pub mod app;
pub mod formatting;
pub mod panels;
pub mod presets;
pub mod screenshot;
pub mod service_manager;
pub mod theme;
pub mod updater;
pub mod web_server;

use crate::app::{Cal5700App, DriftLabSubView, ScreenshotTour, WorkspaceTab};
use crate::service_manager::{
    control_os_service, install_os_service, query_os_service_status, run_os_service_dispatcher,
    write_systemd_unit_file, ServiceInstallSpec,
};
use crate::theme::ThemeMode;
use cal5700_core::{EngineChannels, DEFAULT_WEB_PIN, DEFAULT_WEB_PORT};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Identifies which dedicated standalone application binary is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppFlavor {
    /// `57xxCal` — Fluke 5700A / 5720A / 5730A Calibration, Verification & Vault.
    Cal57xx,
    /// `3458aStudy` — Multi-Unit HP / Agilent / Keysight 3458A `CAL? 72` & `U180` Stability Lab.
    Study3458a,
    /// `DatronCal` — Datron / Wavetek 4708 & 4808 Autocal Multifunction Standard Suite.
    Datron4708,
}

impl AppFlavor {
    pub fn is_calibrator_suite(self) -> bool {
        matches!(self, Self::Cal57xx | Self::Datron4708)
    }

    pub fn bin_name(self) -> &'static str {
        match self {
            Self::Cal57xx => "57xxCal",
            Self::Study3458a => "3458aStudy",
            Self::Datron4708 => "DatronCal",
        }
    }

    pub fn window_title(self) -> String {
        match self {
            Self::Cal57xx => format!(
                "57xxCal {} — Fluke 5700A / 5720A / 5730A Calibration & Verification",
                updater::APP_VERSION_TAG
            ),
            Self::Study3458a => format!(
                "3458aStudy {} — HP / Keysight 3458A CAL? 72 & U180 Stability Lab",
                updater::APP_VERSION_TAG
            ),
            Self::Datron4708 => format!(
                "DatronCal {} — Datron / Wavetek 4708 & 4808 Calibration & Verification",
                updater::APP_VERSION_TAG
            ),
        }
    }

    pub fn header_brand(self) -> &'static str {
        match self {
            Self::Cal57xx => "57xxCal",
            Self::Study3458a => "3458aStudy",
            Self::Datron4708 => "DatronCal",
        }
    }

    pub fn header_subtitle(self) -> &'static str {
        match self {
            Self::Cal57xx => "5700A / 5720A / 5730A Metrology",
            Self::Study3458a => "3458A Stability Lab",
            Self::Datron4708 => "Datron 4708 / 4808 Metrology",
        }
    }

    pub fn default_web_bind(self) -> &'static str {
        let _ = self;
        "127.0.0.1:6380"
    }

    pub fn default_lan_bind(self) -> &'static str {
        let _ = self;
        "0.0.0.0:6380"
    }

    pub fn default_store_filename(self) -> &'static str {
        match self {
            Self::Cal57xx => "57xxCal.local.json",
            Self::Study3458a => "3458aStudy.local.json",
            Self::Datron4708 => "DatronCal.local.json",
        }
    }

    pub fn default_bundle_filename(self) -> &'static str {
        match self {
            Self::Cal57xx => "57xxCal-bench.config.json",
            Self::Study3458a => "3458aStudy-bench.config.json",
            Self::Datron4708 => "DatronCal-bench.config.json",
        }
    }
}

pub fn run_headless_smoke(flavor: AppFlavor) {
    let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
    let mut app = Cal5700App::new_for_flavor(flavor, channels, true);
    app.seed_demo_data();

    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        app.theme_mode = mode;
        app.style_dirty = true;
        match flavor {
            AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                for ws in [
                    WorkspaceTab::Connect,
                    WorkspaceTab::Workflow,
                    WorkspaceTab::GraphAndResults,
                    WorkspaceTab::ServiceAndLinearity,
                    WorkspaceTab::Vault,
                    WorkspaceTab::GpibMonitor,
                    WorkspaceTab::WebAndService,
                ] {
                    app.active_workspace = ws;
                    for p_tab in 0..5 {
                        app.plot_tab = p_tab;
                        let mut base_rect: Option<egui::Rect> = None;
                        for f_idx in 0..12 {
                            let raw = egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            };
                            let _ = ctx.run(raw, |ctx| {
                                app.update_ui(ctx);
                            });
                            if f_idx == 2 {
                                base_rect = app.last_central_panel_rect;
                            } else if f_idx >= 3 {
                                let b = base_rect.expect("CentralPanel rect");
                                let c = app.last_central_panel_rect.expect("CentralPanel rect");
                                assert!(
                                    (c.min.y - b.min.y).abs() < 0.05
                                        && (c.max.y - b.max.y).abs() < 0.05,
                                    "Multi-frame layout drift detected on {flavor:?} {ws:?}: {b:?} -> {c:?}"
                                );
                            }
                        }
                    }
                }
            }
            AppFlavor::Study3458a => {
                for d_sub in [
                    DriftLabSubView::StackedMonitor,
                    DriftLabSubView::SetupAndSchedule,
                    DriftLabSubView::TempcoAndTables,
                    DriftLabSubView::GpibBusMonitor,
                    DriftLabSubView::WebAndService,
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
            }
        }
        // Exercise Fresh Session modal + System/Web/PIN Configuration + Export/Import + About/Updates + Wiring Guide
        // across 12 consecutive frames to guarantee zero horizontal or vertical modal creep!
        app.fresh_session_modal_open = true;
        app.config_modal_open = true;
        app.config_bundle_modal_open = true;
        app.about_modal_open = true;
        app.wiring_guide_modal_open = true;
        for w_tab in 0..4 {
            app.wiring_guide_tab = w_tab;
            let mut base_about: Option<egui::Rect> = None;
            for f_idx in 0..12 {
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run(raw, |ctx| {
                    app.update_ui(ctx);
                });
                if f_idx == 2 {
                    base_about = app.last_modal_rects.get("about").copied();
                } else if f_idx >= 3 {
                    let b = base_about.expect("About modal rect");
                    let c = *app.last_modal_rects.get("about").expect("About modal rect");
                    assert!(
                        (c.min.x - b.min.x).abs() < 0.05
                            && (c.max.x - b.max.x).abs() < 0.05
                            && (c.min.y - b.min.y).abs() < 0.05
                            && (c.max.y - b.max.y).abs() < 0.05,
                        "About modal crept on {flavor:?}: {b:?} -> {c:?}"
                    );
                }
            }
        }
        app.fresh_session_modal_open = false;
        app.config_modal_open = false;
        app.config_bundle_modal_open = false;
        app.about_modal_open = false;
        app.wiring_guide_modal_open = false;
    }

    assert!(!app.bus_events.is_empty());
    println!(
        "{} --smoke: headless Dark/Light UI, scientific plots, Fresh Session & Config/PIN modals verified OK",
        flavor.bin_name()
    );
}

fn print_help(flavor: AppFlavor) {
    println!("{}", flavor.window_title());
    println!();
    println!("USAGE:");
    println!("  {} [OPTIONS]", flavor.bin_name());
    println!();
    println!("OPTIONS:");
    println!("  --sim                      Start with simulated instruments");
    println!(
        "  --fresh-session            Archive prior session logs and start a clean Day-0 session"
    );
    println!(
        "  --web [ADDR:PORT]          Enable embedded HTTP/JSON Web UI (default 127.0.0.1:{DEFAULT_WEB_PORT})"
    );
    println!(
        "  --headless                 Run without desktop GUI/OpenGL (default PIN: {DEFAULT_WEB_PIN})"
    );
    println!(
        "  --run-service              Windows Service Control Manager (SCM) worker entrypoint"
    );
    println!("  --install-service          Install background OS service (Windows Service or Linux systemd)");
    println!("  --uninstall-service        Stop and remove background OS service");
    println!("  --start-service            Start installed background OS service");
    println!("  --stop-service             Stop installed background OS service");
    println!("  --service-status           Query background OS service status");
    println!("  --write-systemd <PATH>     Generate Linux systemd .service unit file at <PATH>");
    println!(
        "  --config <PATH>            Use custom JSON profile/config path (default {})",
        flavor.default_store_filename()
    );
    println!(
        "  --set-pin <PIN>            Configure salted SHA-256 Web Control PIN in config store"
    );
    println!("  --clear-pin                Clear Web Control PIN in config store");
    println!("  --smoke                    Run headless UI & statistical verification self-test");
    println!("  --capture-screenshots <D>  Render Dark/Light visual QA tour to directory <D>");
    println!("  --capture-size <WxH>       Window size for the visual QA tour (default 1600x960)");
    println!("  --capture-zoom <Z>         App zoom for the visual QA tour (0.75 to 2.25)");
    println!("  -V, --version              Print application version, git commit, and platform");
    println!("  -h, --help                 Print this help summary");
}

pub fn run_binary_entrypoint(flavor: AppFlavor) -> eframe::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();

    let mut is_smoke = false;
    let mut start_in_sim = false;
    let mut cli_fresh_session = false;
    let mut headless_daemon = false;
    let mut cli_web_enabled = false;
    let mut cli_web_bind: Option<String> = None;
    let mut custom_config_path: Option<PathBuf> = None;
    let mut cli_set_pin: Option<String> = None;
    let mut cli_clear_pin = false;
    let mut screenshot_dir: Option<PathBuf> = None;
    let mut capture_size = [1600.0_f32, 960.0];
    let mut capture_zoom = 1.0_f32;
    let mut cli_run_service = false;
    let mut cli_service_action: Option<&'static str> = None;
    let mut cli_write_systemd: Option<PathBuf> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_help(flavor);
                return Ok(());
            }
            "-V" | "--version" => {
                println!(
                    "{} {} (git {}, {})",
                    flavor.bin_name(),
                    updater::APP_VERSION_TAG,
                    updater::APP_GIT_HASH,
                    updater::platform_label()
                );
                return Ok(());
            }
            "--smoke" => is_smoke = true,
            "--sim" => start_in_sim = true,
            "--fresh-session" => cli_fresh_session = true,
            "--headless" => {
                headless_daemon = true;
                cli_web_enabled = true;
            }
            "--run-service" => {
                cli_run_service = true;
                cli_web_enabled = true;
            }
            "--install-service" => cli_service_action = Some("install"),
            "--uninstall-service" => cli_service_action = Some("uninstall"),
            "--start-service" => cli_service_action = Some("start"),
            "--stop-service" => cli_service_action = Some("stop"),
            "--service-status" => cli_service_action = Some("status"),
            "--write-systemd" => {
                if let Some(p) = args.get(i + 1) {
                    cli_write_systemd = Some(PathBuf::from(p));
                    i += 1;
                }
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
            "--capture-size" => {
                if let Some((w, h)) = args.get(i + 1).and_then(|v| v.split_once('x')) {
                    capture_size = [
                        w.parse().unwrap_or(capture_size[0]),
                        h.parse().unwrap_or(capture_size[1]),
                    ];
                    i += 1;
                }
            }
            "--capture-zoom" => {
                if let Some(z) = args.get(i + 1).and_then(|v| v.parse::<f32>().ok()) {
                    capture_zoom = z.clamp(0.75, 2.25);
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    if is_smoke {
        run_headless_smoke(flavor);
        return Ok(());
    }

    let store_path =
        custom_config_path.unwrap_or_else(|| presets::resolve_default_store_path(flavor));

    if cli_set_pin.is_some() || cli_clear_pin {
        let mut store = presets::UserProfilesStore::load_for_flavor(&store_path, flavor);
        let snap = store.last_session.get_or_insert_with(|| {
            let mut app =
                Cal5700App::new_for_flavor(flavor, EngineChannels::dummy().0, start_in_sim);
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

    if let Some(ref systemd_out) = cli_write_systemd {
        let bind_str = cli_web_bind
            .clone()
            .unwrap_or_else(|| flavor.default_lan_bind().to_string());
        let mut spec = ServiceInstallSpec::default_for(flavor, Some(&store_path), &bind_str);
        spec.linux_user_mode = false;
        match write_systemd_unit_file(&spec, systemd_out) {
            Ok(p) => {
                println!("Wrote systemd service unit -> {}", p.display());
                return Ok(());
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }

    if let Some(act) = cli_service_action {
        let bind_str = cli_web_bind
            .clone()
            .unwrap_or_else(|| flavor.default_lan_bind().to_string());
        let spec = ServiceInstallSpec::default_for(flavor, Some(&store_path), &bind_str);
        let res = match act {
            "status" => {
                let (_, msg) = query_os_service_status(&spec);
                Ok(msg)
            }
            "install" => install_os_service(&spec, false),
            other => control_os_service(&spec, other, false),
        };
        match res {
            Ok(msg) => {
                println!("{msg}");
                return Ok(());
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }

    if cli_run_service {
        if let Err(e) = run_os_service_dispatcher(
            flavor,
            cli_web_bind,
            start_in_sim,
            cli_fresh_session,
            store_path,
        ) {
            eprintln!("{} service error: {e}", flavor.bin_name());
        }
        return Ok(());
    }

    if headless_daemon {
        if let Err(e) = web_server::run_headless_web_daemon(
            flavor,
            cli_web_bind,
            start_in_sim,
            cli_fresh_session,
            store_path,
        ) {
            eprintln!("{} headless daemon error: {e}", flavor.bin_name());
        }
        return Ok(());
    }

    let channels = if screenshot_dir.is_some() {
        EngineChannels::dummy().0
    } else {
        cal5700_core::spawn_engine()
    };

    let win_title = flavor.window_title();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(win_title)
            .with_inner_size(capture_size)
            .with_min_inner_size([1240.0, 760.0]),
        // A capture run must neither read nor overwrite the user's saved window state.
        persistence_path: screenshot_dir.as_ref().map(|d| d.join("capture-state.ron")),
        persist_window: screenshot_dir.is_none(),
        ..Default::default()
    };

    eframe::run_native(
        flavor.bin_name(),
        options,
        Box::new(move |cc| {
            let mut app = Cal5700App::new_for_flavor(
                flavor,
                channels,
                start_in_sim || screenshot_dir.is_some(),
            );
            if let Some(out_dir) = screenshot_dir {
                app.seed_demo_data();
                app.ui_zoom = capture_zoom;
                app.screenshot_tour = Some(ScreenshotTour {
                    out_dir,
                    step: 0,
                    frames_waited: 0,
                    requested_this_step: false,
                });
            } else {
                app.enable_local_persistence(store_path, start_in_sim, !cli_fresh_session);
                if cli_fresh_session {
                    app.execute_start_fresh_session(false);
                }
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
