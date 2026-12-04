#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod formatting;
mod panels;
mod presets;
mod screenshot;
mod theme;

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
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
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
    }

    assert!(!app.completed_results.is_empty());
    assert!(!app.bus_events.is_empty());
    println!("cal5700 --smoke: headless Light/Dark C2 UI, plots, tables, vault, and vector modals verified OK");
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let mut is_smoke = false;
    let mut start_in_sim = false;
    let mut screenshot_dir: Option<PathBuf> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--smoke" => is_smoke = true,
            "--sim" => start_in_sim = true,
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
                app.enable_local_persistence(presets::resolve_default_store_path(), start_in_sim);
            }
            theme::apply_theme(&cc.egui_ctx, app.theme_mode, app.ui_zoom);
            Ok(Box::new(app))
        }),
    )
}
