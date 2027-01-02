//! Shared library for the three standalone Pandora metrology executables:
//! - `Pandora-57xx`: Pandora - 5700A / 5720A / 5730A Metrology
//! - `Pandora-Datron`: Pandora - Datron 4708 / 4808 Metrology
//! - `Pandora-3458A`: Pandora - 3458A Stability Lab

pub mod app;
#[cfg(feature = "app-ppa")]
pub mod characterization;
pub mod cli;
#[cfg(feature = "app-gateway")]
pub mod gateway;
pub use pandora_ui_common::{
    branding, file_dialog, formatting, grid, linked_plot, screenshot, theme,
};
pub use pandora_web::{limits, AppFlavor};
pub mod panels;
pub mod presets;
pub mod service_manager;
pub mod tui_runner;
pub mod updater;
pub mod web_server;

pub use pandora_tui;

use crate::app::{Cal5700App, DriftLabSubView, ScreenshotTour, WorkspaceTab};
use crate::service_manager::{
    control_os_service, install_os_service, query_os_service_status, run_os_service_dispatcher,
    write_systemd_unit_file, ServiceInstallSpec,
};
use crate::theme::{DisplayTheme, ThemeMode};
use eframe::egui;
use pandora_core::{EngineChannels, DEFAULT_WEB_PORT};

pub fn run_headless_smoke(flavor: AppFlavor) {
    let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
    let mut app = Cal5700App::new_for_flavor(flavor, channels, true);

    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
    if flavor == AppFlavor::Study3458a {
        // Verify Clean Day-0 startup (0 samples) STILL renders both Stacked Monitor graphs & controls!
        app.drift_subview = DriftLabSubView::StackedMonitor;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                app.update_ui(ctx);
            },
        );
        let (d_h, t_h) = ctx
            .data(|d| d.get_temp::<(f32, f32)>(egui::Id::new("cal72_stacked_plots_rendered")))
            .expect("StackedMonitor must render both drift and temp graphs even at 0 samples");
        assert!(
            d_h >= 160.0 && t_h >= 150.0,
            "StackedMonitor plots collapsed at 0 samples: drift_h={d_h}, temp_h={t_h}"
        );
        let empty_note = ctx
            .data(|d| d.get_temp::<bool>(egui::Id::new("cal72_empty_plot_note_rendered")))
            .expect("StackedMonitor must record empty-plot waiting note state");
        assert!(
            empty_note,
            "StackedMonitor must display waiting-for-data note when 0 samples exist"
        );
        let (chev_open, chev_limit, chev_shown) = ctx
            .data(|d| {
                d.get_temp::<(bool, usize, usize)>(egui::Id::new("cal72_recent_chevron_rendered"))
            })
            .expect("StackedMonitor must render Recent Readings chevron");
        assert!(
            chev_open && chev_limit == 5 && chev_shown == 0,
            "Default Recent Readings chevron state unexpected at 0 samples: ({chev_open}, {chev_limit}, {chev_shown})"
        );
    }

    app.seed_demo_data();
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        app.theme_mode = mode;
        app.style_dirty = true;
        match flavor {
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                for disp_theme in DisplayTheme::ALL {
                    app.display_theme = disp_theme;
                    let raw = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw, |ctx| {
                        app.update_ui(ctx);
                    });
                    let (cal_h, ref_h) = app
                        .last_bezel_heights
                        .expect("top VFD bezel heights must be recorded");
                    assert!(
                        (cal_h - ref_h).abs() < 0.05,
                        "Top header bezel height mismatch on {flavor:?} {mode:?} {disp_theme:?}: cal={cal_h:.2} vs ref={ref_h:.2}"
                    );
                }
                // Also verify equal bezel height + dedicated fault isolation when 5790A bezel & fault are active!
                let prev_cal_fault = app
                    .calibrator_state
                    .as_ref()
                    .and_then(|c| c.last_fault.clone());
                app.handle_event(pandora_core::EngineEvent::Detector5790AFault {
                    message: "Simulated 5790A timeout -> parked RANGE 1000".to_string(),
                });
                assert_eq!(
                    app.calibrator_state
                        .as_ref()
                        .and_then(|c| c.last_fault.clone()),
                    prev_cal_fault,
                    "5790A fault must NEVER pollute Calibrator bezel last_fault"
                );
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        app.update_ui(ctx);
                    },
                );
                let (cal_h_f, ref_h_f) = app
                    .last_bezel_heights
                    .expect("top VFD bezel heights under 5790A fault");
                assert!(
                    (cal_h_f - ref_h_f).abs() < 0.05,
                    "Top header bezel height mismatch under 5790A fault on {flavor:?}: cal={cal_h_f:.2} vs ref={ref_h_f:.2}"
                );
                app.detector_5790a_last_fault = None;
                app.active_meter_bezel_5790a = false;
                app.display_theme = DisplayTheme::ClassicTealVfd;
                for ws in WorkspaceTab::ALL_CALIBRATOR {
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
                app.drift_subview = DriftLabSubView::StackedMonitor;
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        app.update_ui(ctx);
                    },
                );
                let empty_after_seed = ctx
                    .data(|d| d.get_temp::<bool>(egui::Id::new("cal72_empty_plot_note_rendered")))
                    .unwrap_or(true);
                assert!(
                    !empty_after_seed,
                    "Empty-plot waiting note must clear once samples are populated"
                );
                let (_, def_lim, def_shown) = ctx
                    .data(|d| {
                        d.get_temp::<(bool, usize, usize)>(egui::Id::new(
                            "cal72_recent_chevron_rendered",
                        ))
                    })
                    .expect("Recent Readings chevron with seeded data");
                assert_eq!(def_lim, 5);
                assert_eq!(def_shown, 5);

                // Verify hideable left panel + slide-out Global Options drawer across 12 frames (0.00 px drift)
                app.service_status_queried_once = true;
                for &(collapse_left, open_opts) in
                    &[(false, true), (true, false), (true, true), (false, false)]
                {
                    app.left_panel_collapsed = collapse_left;
                    app.options_drawer_open = open_opts;
                    let mut base_rect: Option<egui::Rect> = None;
                    for f_idx in 0..12 {
                        let _ = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            },
                            |ctx| {
                                app.update_ui(ctx);
                            },
                        );
                        if f_idx == 2 {
                            base_rect = app.last_central_panel_rect;
                        } else if f_idx >= 3 {
                            let b = base_rect.expect("CentralPanel rect");
                            let c = app.last_central_panel_rect.expect("CentralPanel rect");
                            assert!(
                                (c.min.x - b.min.x).abs() < 0.05
                                    && (c.max.x - b.max.x).abs() < 0.05
                                    && (c.min.y - b.min.y).abs() < 0.05
                                    && (c.max.y - b.max.y).abs() < 0.05,
                                "Multi-frame drift on Study3458a (left_collapsed={collapse_left}, opts={open_opts}): {b:?} -> {c:?}"
                            );
                        }
                    }
                }

                for d_sub in [
                    DriftLabSubView::StackedMonitor,
                    DriftLabSubView::SetupAndSchedule,
                    DriftLabSubView::Datalogger,
                    DriftLabSubView::TempcoAndTables,
                    DriftLabSubView::GpibBusMonitor,
                    DriftLabSubView::SessionAndImport,
                    DriftLabSubView::Adjustment,
                    DriftLabSubView::Service,
                    DriftLabSubView::UnitAnalyzer(2),
                ] {
                    app.drift_subview = d_sub;
                    for sub in 0..4 {
                        app.cal72_table_subtab = sub % 3;
                        app.cal72_noise_submode = sub % 3;
                        app.cal72_analyzer_subtab = sub;
                        let _ = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            },
                            |ctx| {
                                app.update_ui(ctx);
                            },
                        );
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

    if flavor == AppFlavor::Calibration {
        // 1. Switching MUST be blocked while a run is active (`seed_demo_data` sets `phase_status.3 = true`).
        app.phase_status.3 = true;
        assert!(!app.switch_calibrator_family(pandora_core::CalibratorFamily::Datron4808));
        // 2. Once idle, switching Fluke 5720A <-> Datron 4808 disarms safety gates
        //    and preserves per-model sub-profiles without issuing hardware probes.
        app.phase_status.3 = false;
        app.config.allow_hv_above_100v = true;
        app.confirm_reset_tw_armed = true;
        assert!(app.switch_calibrator_family(pandora_core::CalibratorFamily::Datron4808));
        assert!(app.is_datron_active());
        assert!(!app.config.allow_hv_above_100v);
        assert!(!app.confirm_reset_tw_armed);
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                app.update_ui(ctx);
            },
        );
        assert!(app.switch_calibrator_family(pandora_core::CalibratorFamily::Fluke5720A));
        assert!(app.is_fluke_active());
    }

    assert!(!app.bus_events.is_empty());
    println!(
        "{} --smoke: headless Dark/Light UI, scientific plots, Fresh Session & Config/PIN modals verified OK",
        flavor.bin_name()
    );
}

pub fn export_headless_qa_pack(flavor: AppFlavor, out_dir: &std::path::Path) -> Result<(), String> {
    run_headless_smoke(flavor);
    std::fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed creating {}: {e}", out_dir.display()))?;

    let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
    let mut app = Cal5700App::new_for_flavor(flavor, channels, true);
    app.seed_demo_data();

    if flavor.is_calibrator_suite() {
        app.config.user_tags.calibrator = format!("{}-QA", flavor.bin_name());
        app.config.user_tags.meter_3458a = "REF-3458A-QA".to_string();
        app.config.user_tags.meter_5790a = "REF-5790A-QA".to_string();
        app.config.user_tags.thp_sensor = "LAB-THP-QA".to_string();

        // Add edge-case rows to exercise zero-point SI units, negative mV, >500 ppm %, and SKIP:
        let next_idx = app.completed_results.len();
        let zero_stats = pandora_core::SampleBurstStats::compute_with_discard_and_scale(
            0.0,
            Some(0.22),
            vec![0.35e-6, 0.41e-6, 0.38e-6, 0.39e-6],
            0,
            Some(2.0),
        );
        app.completed_results.push(pandora_core::RangePointResult {
            index: next_idx,
            completed_at: chrono::Utc::now(),
            phase: pandora_core::CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: if flavor == AppFlavor::Datron4708 {
                "R4".to_string()
            } else {
                "DC220MV".to_string()
            },
            point_label: "0 V".to_string(),
            nominal_setpoint: Some(0.0),
            nominal: 0.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_freq_hz: None,
            spec_ppm: 15.909,
            ref_uncert_ppm: Some(2.0),
            tur: Some(4.2),
            pre_stats: zero_stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: pandora_core::SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 11.2,
            pct_of_spec_post: None,
            notes: "Locked zero offset check".to_string(),
            spec_source: "90d".to_string(),
            skipped_reason: None,
            env_temp_c: Some(23.12),
            env_rh_pct: Some(44.5),
            env_pressure_hpa: Some(1013.2),
            env_temp_std_c: Some(0.03),
            env_rh_std_pct: Some(0.2),
            env_pressure_std_hpa: Some(0.08),
            env_sample_count: 4,
            env_temp_samples_c: vec![23.10, 23.14, 23.11, 23.13],
            env_rh_samples_pct: vec![44.3, 44.7, 44.4, 44.6],
            env_pressure_samples_hpa: vec![1013.1, 1013.3, 1013.2, 1013.2],
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        });

        let neg_stats = pandora_core::SampleBurstStats::compute_with_discard(
            -0.019,
            vec![-0.019_000_04, -0.019_000_02, -0.019_000_05, -0.019_000_03],
            0,
            Some(4.5),
        );
        app.completed_results.push(pandora_core::RangePointResult {
            index: next_idx + 1,
            completed_at: chrono::Utc::now(),
            phase: pandora_core::CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: if flavor == AppFlavor::Datron4708 {
                "R4".to_string()
            } else {
                "DC220MV".to_string()
            },
            point_label: "-19 mV".to_string(),
            nominal_setpoint: Some(-0.019),
            nominal: -0.019,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_freq_hz: None,
            spec_ppm: 25.0,
            ref_uncert_ppm: Some(4.5),
            tur: Some(3.8),
            pre_stats: neg_stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: pandora_core::SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 7.4,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "90d".to_string(),
            skipped_reason: None,
            env_temp_c: Some(23.15),
            env_rh_pct: Some(44.6),
            env_pressure_hpa: Some(1013.1),
            env_temp_std_c: Some(0.04),
            env_rh_std_pct: Some(0.2),
            env_pressure_std_hpa: Some(0.06),
            env_sample_count: 4,
            env_temp_samples_c: vec![23.11, 23.18, 23.14, 23.17],
            env_rh_samples_pct: vec![44.4, 44.8, 44.5, 44.7],
            env_pressure_samples_hpa: vec![1013.0, 1013.2, 1013.1, 1013.1],
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        });

        let hf_stats = pandora_core::SampleBurstStats::compute_with_discard(
            0.0022,
            vec![0.002_201_6, 0.002_201_8, 0.002_201_5, 0.002_201_7],
            0,
            Some(120.0),
        );
        app.completed_results.push(pandora_core::RangePointResult {
            index: next_idx + 2,
            completed_at: chrono::Utc::now(),
            phase: pandora_core::CalibrationPhase::PerformanceVerification,
            function: "ACV".to_string(),
            range_token: if flavor == AppFlavor::Datron4708 {
                "R2".to_string()
            } else {
                "AC2_2MV".to_string()
            },
            point_label: "2.2 mV @ 1 MHz".to_string(),
            nominal_setpoint: Some(0.0022),
            nominal: 0.0022,
            unit: "V".to_string(),
            freq_hz: 1_000_000.0,
            measured_freq_hz: Some(1_000_000.0),
            spec_ppm: 14_300.0,
            ref_uncert_ppm: Some(620.0),
            tur: Some(23.0),
            pre_stats: hf_stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: pandora_core::SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 5.2,
            pct_of_spec_post: None,
            notes: "5790A WBV check".to_string(),
            spec_source: "90d".to_string(),
            skipped_reason: None,
            env_temp_c: Some(23.16),
            env_rh_pct: Some(44.5),
            env_pressure_hpa: Some(1013.1),
            env_temp_std_c: Some(0.02),
            env_rh_std_pct: Some(0.1),
            env_pressure_std_hpa: Some(0.05),
            env_sample_count: 4,
            env_temp_samples_c: vec![23.15, 23.17, 23.16, 23.16],
            env_rh_samples_pct: vec![44.4, 44.6, 44.5, 44.5],
            env_pressure_samples_hpa: vec![1013.1, 1013.1, 1013.1, 1013.1],
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        });

        let cert_pdf = out_dir.join(format!("{}_certificate.pdf", flavor.bin_name()));
        let written_certs = pandora_reporting::generate_pdf_reports_for_session(
            &app.completed_results,
            &app.config,
            flavor.display_name(),
            "HP 3458A Opt 002 / Fluke 5790A",
            &cert_pdf,
        )
        .map_err(|e| format!("certificate PDF failed: {e}"))?;
        for p in &written_certs {
            println!("  wrote {}", p.display());
        }

        let flat_cfg = pandora_core::AcFlatnessSweepConfig::default();
        let mut flat_recs = Vec::new();
        for (ai, &amp) in [1.0_f64, 3.0, 10.0].iter().enumerate() {
            for (fi, &freq) in [100.0_f64, 1_000.0, 10_000.0, 100_000.0].iter().enumerate() {
                let err_ppm = (fi as f64 - 1.0) * 8.5 + (ai as f64) * 1.2;
                let meas = amp * (1.0 + err_ppm * 1e-6);
                flat_recs.push(pandora_core::AcFlatnessPointRecord {
                    point_index: flat_recs.len(),
                    amp_index: ai,
                    freq_index: fi,
                    completed_at: chrono::Utc::now(),
                    function: "ACV".to_string(),
                    range_token: if flavor == AppFlavor::Datron4708 {
                        "R6".to_string()
                    } else {
                        "AC22V".to_string()
                    },
                    programmed_amplitude: amp,
                    unit: "V".to_string(),
                    programmed_freq_hz: freq,
                    measured_freq_hz: Some(freq),
                    measured_mean: meas,
                    measured_median: meas,
                    abs_error: meas - amp,
                    error_ppm: err_ppm,
                    error_pct: err_ppm * 1e-4,
                    error_db: 20.0 * (meas / amp).log10(),
                    flatness_vs_ref_ppm: None,
                    stdev_ppm: 1.4,
                    ref_uncert_ppm: Some(18.0),
                    uut_spec_ppm: Some(85.0),
                    pct_of_spec: Some((err_ppm.abs() / 85.0) * 100.0),
                    kept_samples: 8,
                    discarded_samples: 2,
                    meter_temp_c: Some(32.0),
                    env_temp_c: Some(23.1),
                    env_rh_pct: Some(44.5),
                    env_pressure_hpa: Some(1013.1),
                    raw_readings: vec![meas; 8],
                    discarded_readings: Vec::new(),
                    is_reference_point: false,
                    annotation: None,
                    tur: None,
                    grade: None,
                    spec_source: None,
                    capture_context: None,
                });
            }
        }
        pandora_core::recompute_ac_flatness_relative_metrics(&mut flat_recs, flat_cfg.ref_freq_hz);
        let flat_pdf = out_dir.join(format!("{}_ac_flatness.pdf", flavor.bin_name()));
        pandora_reporting::write_ac_flatness_pdf_report(
            &flat_cfg,
            &flat_recs,
            flavor.display_name(),
            "Fluke 5790A",
            &flat_pdf,
        )
        .map_err(|e| format!("AC flatness PDF failed: {e}"))?;
        println!("  wrote {}", flat_pdf.display());

        let neg_pt = &app.completed_results[next_idx + 1];
        let suncal_yaml = out_dir.join(format!("{}_suncal_neg19mv.yaml", flavor.bin_name()));
        pandora_analysis::gum_mc::export_suncal_yaml_stage(neg_pt, Some(false), &suncal_yaml)
            .map_err(|e| format!("SunCAL YAML export failed: {e}"))?;
        println!("  wrote {}", suncal_yaml.display());
    }

    Ok(())
}

/// Compact CLI attribution line printed alongside startup, help, and version banners.
pub const CLI_CREDITS_LINE: &str =
    "Made possible by the awesome team at instock901.com (http://instock901.com/) — shoutout to BCC!";

fn print_help(flavor: AppFlavor) {
    println!("{}", flavor.window_title());
    println!("{CLI_CREDITS_LINE}");
    println!();
    println!("USAGE:");
    println!("  {} [OPTIONS]", flavor.bin_name());
    println!();
    println!("OPTIONS:");
    println!(
        "  --fullscreen               Launch desktop window in Full Screen mode (tap 'Exit Full Screen' or press Esc / F11 to exit)"
    );
    println!("  --sim                      Start with simulated instruments");
    println!(
        "  --fresh-session            Archive prior session logs and start a clean Day-0 session"
    );
    println!(
        "  --upgrade-records <PATH>   Write upgraded copies (<name>.v<N>.<ext>) of older saved record files in <PATH> (file or folder); originals are not changed"
    );
    println!(
        "  --web [ADDR:PORT]          Enable embedded HTTP/JSON Web UI (default 0.0.0.0:{DEFAULT_WEB_PORT})"
    );
    println!(
        "  --no-web                   Disable embedded Web UI in Desktop / --tui modes (rejected with --headless)"
    );
    println!(
        "  --tui                      Run interactive terminal UI over SSH/console (Web UI ON by default; --no-web opts out)"
    );
    println!(
        "  --headless                 Run without desktop GUI/OpenGL with Web UI ON by default (no PIN by default)"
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
        "  --set-pin <PIN>            Configure optional salted SHA-256 Web Control PIN in config store"
    );
    println!("  --clear-pin                Clear Web Control PIN in config store");
    println!(
        "  --mcp                      Run Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio"
    );
    println!(
        "  --attach [URL]             With --mcp: bridge stdio to a live GUI/daemon HTTP /mcp (default http://127.0.0.1:{DEFAULT_WEB_PORT})"
    );
    println!(
        "  --pin <PIN>                With --mcp --attach: supply Web Control PIN for state and control MCP tools"
    );
    println!("  --smoke                    Run headless UI & statistical verification self-test");
    println!(
        "  --validate                 Non-disruptively validate configured instrument connections (ID, serial, cal date)"
    );
    println!(
        "  --identify-display         With --validate: write each instrument's User tag to supported front-panel displays"
    );
    println!(
        "  --export-qa-pack <DIR>     Run headless smoke + export sample PDFs & SunCAL QA pack"
    );
    println!("  --capture-screenshots <D>  Render Dark/Light visual QA tour to directory <D>");
    println!("  --capture-size <WxH>       Window size for the visual QA tour (default 1600x960)");
    println!("  --capture-zoom <Z>         App zoom for the visual QA tour (0.75 to 2.25)");
    println!("  -V, --version              Print application version, git commit, and platform");
    println!("  -h, --help                 Print this help summary");
}

/// Ensures a Windows `WINDOWS_GUI` single-binary executable has an appropriate console attached
/// when launched with CLI, `--tui`, or `--headless` flags, while keeping Desktop GUI launches
/// completely console-free and preserving redirected stdio pipes/files (CI, `--smoke`, `--mcp`).
#[cfg(windows)]
pub(crate) fn ensure_windows_console_for_args(title: &str, args: &[String]) {
    ensure_windows_console_with_policy(title, cli::windows_console_policy(args));
}

#[cfg(windows)]
pub(crate) fn ensure_windows_console_with_policy(title: &str, policy: cli::WindowsConsolePolicy) {
    if policy == cli::WindowsConsolePolicy::None {
        return;
    }

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const INVALID_HANDLE_VALUE: isize = -1;
    const FILE_TYPE_UNKNOWN: u32 = 0;
    const FILE_TYPE_DISK: u32 = 1;
    const FILE_TYPE_PIPE: u32 = 3;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const OPEN_EXISTING: u32 = 3;

    extern "system" {
        fn AllocConsole() -> i32;
        fn AttachConsole(dwProcessId: u32) -> i32;
        fn GetConsoleWindow() -> *mut core::ffi::c_void;
        fn GetStdHandle(nStdHandle: u32) -> *mut core::ffi::c_void;
        fn SetStdHandle(nStdHandle: u32, hHandle: *mut core::ffi::c_void) -> i32;
        fn GetFileType(hFile: *mut core::ffi::c_void) -> u32;
        fn CreateFileW(
            lpFileName: *const u16,
            dwDesiredAccess: u32,
            dwShareMode: u32,
            lpSecurityAttributes: *mut core::ffi::c_void,
            dwCreationDisposition: u32,
            dwFlagsAndAttributes: u32,
            hTemplateFile: *mut core::ffi::c_void,
        ) -> *mut core::ffi::c_void;
        fn SetConsoleTitleW(lpConsoleTitle: *const u16) -> i32;
    }

    unsafe fn is_handle_attached(std_id: u32) -> bool {
        let h = GetStdHandle(std_id);
        !h.is_null() && (h as isize) != INVALID_HANDLE_VALUE && GetFileType(h) != FILE_TYPE_UNKNOWN
    }

    unsafe fn is_handle_redirected(std_id: u32) -> bool {
        let h = GetStdHandle(std_id);
        !h.is_null()
            && (h as isize) != INVALID_HANDLE_VALUE
            && matches!(GetFileType(h), FILE_TYPE_DISK | FILE_TYPE_PIPE)
    }

    unsafe fn open_console_device(name: &str) -> *mut core::ffi::c_void {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            core::ptr::null_mut(),
            OPEN_EXISTING,
            0,
            core::ptr::null_mut(),
        )
    }

    unsafe fn rebind_console_std_handles(force_all: bool) {
        if force_all || !is_handle_attached(STD_INPUT_HANDLE) {
            let h_in = open_console_device("CONIN$");
            if !h_in.is_null() && (h_in as isize) != INVALID_HANDLE_VALUE {
                let _ = SetStdHandle(STD_INPUT_HANDLE, h_in);
            }
        }
        let need_out = force_all || !is_handle_attached(STD_OUTPUT_HANDLE);
        let need_err = force_all || !is_handle_attached(STD_ERROR_HANDLE);
        if need_out || need_err {
            let h_out = open_console_device("CONOUT$");
            if !h_out.is_null() && (h_out as isize) != INVALID_HANDLE_VALUE {
                if need_out {
                    let _ = SetStdHandle(STD_OUTPUT_HANDLE, h_out);
                }
                if need_err {
                    let _ = SetStdHandle(STD_ERROR_HANDLE, h_out);
                }
            }
        }
    }

    unsafe fn set_console_title(title: &str) {
        let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = SetConsoleTitleW(wide.as_ptr());
    }

    // Safety: Standard Win32 console-lifecycle calls; only unattached handles are rebound
    // unless `DedicatedConsole { is_tui: true }` allocates a fresh interactive console.
    unsafe {
        match policy {
            cli::WindowsConsolePolicy::None => {}
            cli::WindowsConsolePolicy::DedicatedConsole { is_tui } => {
                if !is_tui
                    && (is_handle_redirected(STD_OUTPUT_HANDLE)
                        || is_handle_redirected(STD_ERROR_HANDLE))
                {
                    return;
                }
                if GetConsoleWindow().is_null() && AllocConsole() != 0 {
                    rebind_console_std_handles(is_tui);
                    set_console_title(title);
                }
            }
            cli::WindowsConsolePolicy::AttachOrPreserveRedirected => {
                let out_attached = is_handle_attached(STD_OUTPUT_HANDLE);
                let err_attached = is_handle_attached(STD_ERROR_HANDLE);
                if out_attached && err_attached {
                    return;
                }
                let any_redirected = is_handle_redirected(STD_INPUT_HANDLE)
                    || is_handle_redirected(STD_OUTPUT_HANDLE)
                    || is_handle_redirected(STD_ERROR_HANDLE);
                if GetConsoleWindow().is_null() {
                    if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                        rebind_console_std_handles(false);
                    } else if !any_redirected && AllocConsole() != 0 {
                        rebind_console_std_handles(false);
                        set_console_title(title);
                    }
                }
            }
        }
    }
}

/// Detaches an auto-allocated console window when a Windows desktop GUI binary is launched
/// directly from Explorer or a desktop shortcut (where this process is the sole process
/// attached to the console), while keeping interactive consoles intact when run from `cmd.exe`
/// or PowerShell.
#[cfg(windows)]
pub(crate) fn detach_owned_console_for_gui() {
    extern "system" {
        fn GetConsoleProcessList(lpdwProcessList: *mut u32, dwProcessCount: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    // Safety: Read-only query of process IDs attached to the current console; `FreeConsole` is
    // only called when this process is the sole owner of a freshly-created console window.
    unsafe {
        let mut pids = [0u32; 2];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32);
        if count == 1 {
            let _ = FreeConsole();
        }
    }
}

/// Checks whether at least one Linux graphical display environment variable is set.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn check_linux_display_env(
    bin_name: &str,
    display: Option<&str>,
    wayland_display: Option<&str>,
    wayland_socket: Option<&str>,
) -> Result<(), String> {
    let has_any = [display, wayland_display, wayland_socket]
        .into_iter()
        .flatten()
        .any(|v| !v.trim().is_empty());
    if has_any {
        Ok(())
    } else {
        Err(format!(
            "{bin_name}: no graphical display found (DISPLAY, WAYLAND_DISPLAY, and WAYLAND_SOCKET are not set).\n\
             To run without a desktop display, start with --headless (Web UI) or --tui (interactive terminal UI)."
        ))
    }
}

/// Verifies that a graphical display is available before starting `eframe::run_native` on Linux,
/// exiting cleanly with a plain-language message instead of a raw `winit` internal error.
pub(crate) fn ensure_desktop_display_or_exit(bin_name: &str) {
    #[cfg(target_os = "linux")]
    {
        let display = std::env::var("DISPLAY").ok();
        let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
        let wayland_socket = std::env::var("WAYLAND_SOCKET").ok();
        if let Err(msg) = check_linux_display_env(
            bin_name,
            display.as_deref(),
            wayland_display.as_deref(),
            wayland_socket.as_deref(),
        ) {
            eprintln!("{msg}");
            std::process::exit(1);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = bin_name;
    }
}

/// Handles a fatal `eframe::run_native` error with a plain-language message instead of letting
/// `main()` print a raw `Debug`-formatted `winit` struct containing build-machine paths.
pub(crate) fn finish_desktop_gui_run(
    bin_name: &str,
    res: eframe::Result<()>,
) -> eframe::Result<()> {
    if let Err(err) = res {
        eprintln!("{bin_name}: failed to start desktop GUI: {err}");
        eprintln!(
            "To run without a desktop display, start with --headless (Web UI) or --tui (interactive terminal UI)."
        );
        std::process::exit(1);
    }
    Ok(())
}

fn forward_mcp_over_http(
    base_url: &str,
    pin: Option<&str>,
    req: &serde_json::Value,
) -> Option<serde_json::Value> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let endpoint = if trimmed.ends_with("/mcp") {
        trimmed.to_string()
    } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        format!("{trimmed}/mcp")
    } else {
        format!("http://{trimmed}/mcp")
    };

    let req_id = req.get("id").cloned();
    let mut http_req = ureq::post(&endpoint)
        .timeout(std::time::Duration::from_secs(45))
        .set("Content-Type", "application/json");
    if let Some(p) = pin.filter(|s| !s.is_empty()) {
        http_req = http_req.set("X-Pandora-Pin", p);
    }
    let body_str = serde_json::to_string(req).unwrap_or_else(|_| "{}".to_string());
    match http_req.send_string(&body_str) {
        Ok(resp) => {
            if resp.status() == 202 || req_id.is_none() {
                return None;
            }
            let text = resp.into_string().unwrap_or_default();
            serde_json::from_str::<serde_json::Value>(&text).ok()
        }
        Err(ureq::Error::Status(_, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
                return Some(parsed);
            }
            req_id.map(|id| {
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32001,
                        "message": if text.trim().is_empty() {
                            format!("HTTP error from Pandora MCP endpoint {endpoint}")
                        } else {
                            text
                        }
                    }
                })
            })
        }
        Err(err) => req_id.map(|id| {
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32002,
                    "message": format!("Failed reaching live Pandora MCP endpoint {endpoint}: {err}. Ensure `--web` is enabled in Pandora (or `10. Web & Service`).")
                }
            })
        }),
    }
}

/// Returns `true` only when CLI arguments request an explicit console/headless/service
/// subcommand that expects stdout/stderr output on the launching terminal. Normal desktop
/// GUI launches return `false` so Windows GUI binaries never attach to or print back into
/// a parent `cmd.exe` / PowerShell prompt or batch script.
#[cfg(any(windows, test))]
pub(crate) fn cli_args_need_console(args: &[String]) -> bool {
    cli::cli_args_need_console(args)
}

/// Handles `--upgrade-records <file-or-folder>`: writes upgraded copies of older record files next
/// to them (originals untouched) and returns the process exit code, or `None` when the flag is not
/// among `args`.
pub(crate) fn handle_upgrade_records_flag(args: &[String]) -> Option<i32> {
    let pos = args
        .iter()
        .position(|a| a == "--upgrade-records" || a.starts_with("--upgrade-records="))?;
    let path = if let Some(inline) = args[pos].strip_prefix("--upgrade-records=") {
        (!inline.trim().is_empty()).then_some(inline)
    } else {
        args.get(pos + 1)
            .filter(|a| !a.starts_with("--"))
            .map(String::as_str)
    };
    match path {
        Some(path) => Some(pandora_core::record_upgrade::run_upgrade_records_cli(
            std::path::Path::new(path),
        )),
        None => {
            eprintln!("--upgrade-records needs a file or folder to upgrade");
            Some(2)
        }
    }
}

pub fn run_binary_entrypoint(flavor: AppFlavor) -> eframe::Result<()> {
    pandora_reporting::install_pdf_report_hooks();
    let args: Vec<String> = std::env::args().skip(1).collect();

    #[cfg(windows)]
    ensure_windows_console_for_args(flavor.bin_name(), &args);

    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();

    if let Some(code) = handle_upgrade_records_flag(&args) {
        std::process::exit(code);
    }

    let cli = match cli::MetrologyCliArgs::parse_from(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            #[cfg(windows)]
            ensure_windows_console_with_policy(
                flavor.bin_name(),
                cli::WindowsConsolePolicy::AttachOrPreserveRedirected,
            );
            eprintln!("{} CLI error: {err}", flavor.bin_name());
            std::process::exit(2);
        }
    };

    if cli.common.show_help {
        print_help(flavor);
        return Ok(());
    }
    if cli.common.show_version {
        println!(
            "{} [{}] {} (git {}, {})",
            flavor.display_name(),
            flavor.bin_name(),
            updater::APP_VERSION_TAG,
            updater::APP_GIT_HASH,
            updater::platform_label()
        );
        println!("{CLI_CREDITS_LINE}");
        return Ok(());
    }

    if cli.common.smoke {
        run_headless_smoke(flavor);
        return Ok(());
    }

    if cli.common.validate {
        let store_path = cli
            .common
            .config_path
            .clone()
            .unwrap_or_else(|| presets::resolve_default_store_path(flavor));
        let store = presets::UserProfilesStore::load_for_flavor(&store_path, flavor);
        let mut app = Cal5700App::new_for_flavor(flavor, EngineChannels::dummy().0, cli.common.sim);
        app.apply_loaded_store(store, cli.common.sim, false);
        let hub = pandora_transport::TransportHub::new();
        let tmo = std::time::Duration::from_secs(app.config.io_timeout_secs.clamp(2, 30));
        let mut all_ok = true;
        if flavor == AppFlavor::Study3458a {
            for slot in app.cal72_slots.iter().filter(|s| s.enabled) {
                let lbl = cli
                    .common
                    .identify_display
                    .then_some(slot.label.as_str())
                    .filter(|s| !s.trim().is_empty());
                let res = pandora_instruments::validate_instrument_endpoint(
                    &hub,
                    pandora_instruments::InstrumentProbeKind::Hp3458A,
                    &slot.ep_form.to_endpoint(),
                    lbl,
                    tmo,
                );
                println!("[{}] {}", slot.slot_id, res.summary_line());
                all_ok &= res.ok;
            }
        } else {
            let cal_kind = if app.is_datron_active() {
                pandora_instruments::InstrumentProbeKind::Datron4708
            } else {
                pandora_instruments::InstrumentProbeKind::Fluke57xx
            };
            let cal_lbl = cli
                .common
                .identify_display
                .then_some(app.config.user_tags.calibrator.as_str())
                .filter(|s| !s.trim().is_empty());
            let cal_res = pandora_instruments::validate_instrument_endpoint(
                &hub,
                cal_kind,
                &app.cal_ep_form.to_endpoint(),
                cal_lbl,
                tmo,
            );
            println!("[cal] {}", cal_res.summary_line());
            all_ok &= cal_res.ok;

            if app.config.has_reference_dmm() {
                let m_lbl = cli
                    .common
                    .identify_display
                    .then_some(app.config.user_tags.meter_3458a.as_str())
                    .filter(|s| !s.trim().is_empty());
                let m_res = pandora_instruments::validate_instrument_endpoint(
                    &hub,
                    pandora_instruments::InstrumentProbeKind::Hp3458A,
                    &app.meter_ep_form.to_endpoint(),
                    m_lbl,
                    tmo,
                );
                println!("[dmm] {}", m_res.summary_line());
                all_ok &= m_res.ok;
            }
            if app.config.has_ac_transfer_standard() {
                let m5_lbl = cli
                    .common
                    .identify_display
                    .then_some(app.config.user_tags.meter_5790a.as_str())
                    .filter(|s| !s.trim().is_empty());
                let m5_res = pandora_instruments::validate_instrument_endpoint(
                    &hub,
                    pandora_instruments::InstrumentProbeKind::Fluke5790A,
                    &app.meter_5790a_form.to_endpoint(),
                    m5_lbl,
                    tmo,
                );
                println!("[dmm_5790a] {}", m5_res.summary_line());
                all_ok &= m5_res.ok;
            }
        }
        if !all_ok {
            std::process::exit(1);
        }
        return Ok(());
    }

    if let Some(ref out_dir) = cli.export_qa_pack {
        if let Err(e) = export_headless_qa_pack(flavor, out_dir) {
            eprintln!("{} --export-qa-pack error: {e}", flavor.bin_name());
            std::process::exit(1);
        }
        return Ok(());
    }

    let launch_mode = cli.launch_mode();
    if matches!(
        launch_mode,
        cli::LaunchMode::Headless | cli::LaunchMode::Service
    ) {
        if let Err(err) = cli::resolve_web_launch_policy(
            launch_mode,
            &cli.common,
            None,
            flavor.default_web_bind(),
        ) {
            eprintln!("{} CLI error: {err}", flavor.bin_name());
            std::process::exit(2);
        }
    }

    let store_path = cli
        .common
        .config_path
        .clone()
        .unwrap_or_else(|| presets::resolve_default_store_path(flavor));

    if cli.common.set_pin.is_some() || cli.common.clear_pin {
        let mut store = presets::UserProfilesStore::load_for_flavor(&store_path, flavor);
        let snap = store.last_session.get_or_insert_with(|| {
            let mut app =
                Cal5700App::new_for_flavor(flavor, EngineChannels::dummy().0, cli.common.sim);
            app.build_snapshot_for_store()
        });
        if cli.common.clear_pin {
            snap.web_security.clear_pin();
        }
        if let Some(ref p) = cli.common.set_pin {
            snap.web_security.set_pin(p);
        }
        if let Some(ref b) = cli.common.web_bind {
            snap.web_security.bind_addr = b.clone();
        }
        let _ = store.save_to(&store_path);
    }

    if let Some(ref systemd_out) = cli.write_systemd {
        let bind_str = cli
            .common
            .web_bind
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

    if let Some(act) = cli.service_action {
        let bind_str = cli
            .common
            .web_bind
            .clone()
            .unwrap_or_else(|| flavor.default_lan_bind().to_string());
        let spec = ServiceInstallSpec::default_for(flavor, Some(&store_path), &bind_str);
        let res = match act {
            cli::ServiceCliAction::Status => {
                let (_, msg) = query_os_service_status(&spec);
                Ok(msg)
            }
            cli::ServiceCliAction::Install => install_os_service(&spec, false),
            other => control_os_service(&spec, other.as_str(), false),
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

    if cli.run_service {
        if let Err(e) = run_os_service_dispatcher(
            flavor,
            cli.common.web_bind.clone(),
            cli.common.sim,
            cli.fresh_session,
            store_path,
        ) {
            eprintln!("{} service error: {e}", flavor.bin_name());
        }
        return Ok(());
    }

    if cli.mcp {
        if let Some(ref attach_url) = cli.effective_mcp_attach_url(flavor.default_mcp_attach_addr())
        {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let pin_ref = cli.mcp_pin.as_deref();
            if let Err(e) =
                pandora_core::mcp::serve_mcp_stdio_with(stdin.lock(), stdout.lock(), |req| {
                    forward_mcp_over_http(attach_url, pin_ref, req)
                })
            {
                eprintln!("{} --mcp --attach error: {e}", flavor.bin_name());
            }
            return Ok(());
        }

        let default_fam = match flavor {
            AppFlavor::Datron4708 => pandora_core::CalibratorFamily::Datron4808,
            _ => pandora_core::CalibratorFamily::Fluke5720A,
        };
        let mcp_sess = pandora_core::mcp::McpEngineSession::spawn_standalone(
            flavor.bin_name(),
            updater::APP_VERSION,
            default_fam,
            cli.common.sim,
        );
        if !cli.common.sim && store_path.exists() {
            let mut tmp_app = Cal5700App::new_for_flavor(flavor, EngineChannels::dummy().0, false);
            let loaded = presets::UserProfilesStore::load_for_flavor(&store_path, flavor);
            tmp_app.apply_loaded_store(loaded, false, false);
            tmp_app.sync_config_from_forms();
            if let Ok(mut g) = mcp_sess.state.lock() {
                g.run_config = tmp_app.config.clone();
                g.cal72_config = tmp_app.build_cal72_config();
            }
        }
        if let Err(e) = pandora_core::mcp::run_standalone_mcp_stdio(&mcp_sess) {
            eprintln!("{} --mcp stdio error: {e}", flavor.bin_name());
        }
        return Ok(());
    }

    if launch_mode == cli::LaunchMode::Tui {
        if let Err(e) = tui_runner::run_metrology_tui(flavor, &cli, store_path) {
            eprintln!("{} TUI error: {e}", flavor.bin_name());
            std::process::exit(1);
        }
        return Ok(());
    }

    if cli.common.headless {
        if let Err(e) = web_server::run_headless_web_daemon(
            flavor,
            cli.common.web_bind.clone(),
            cli.common.sim,
            cli.fresh_session,
            store_path,
        ) {
            eprintln!("{} headless daemon error: {e}", flavor.bin_name());
        }
        return Ok(());
    }

    let screenshot_dir = cli.capture_screenshots.clone();
    let capture_size = cli.capture_size;
    let capture_zoom = cli.capture_zoom;
    let start_in_sim = cli.common.sim;
    let cli_fullscreen = cli.fullscreen;
    let cli_fresh_session = cli.fresh_session;
    let cli_common = cli.common;

    let transport_hub = pandora_transport::TransportHub::new();
    let channels = if screenshot_dir.is_some() {
        EngineChannels::dummy().0
    } else {
        pandora_core::engine::spawn_engine_with_hub(transport_hub.clone())
    };

    let saved_start_fullscreen = screenshot_dir.is_none()
        && store_path.exists()
        && presets::UserProfilesStore::load_for_flavor(&store_path, flavor)
            .last_session
            .as_ref()
            .is_some_and(|s| s.start_fullscreen);
    let initial_fullscreen = screenshot_dir.is_none() && (cli_fullscreen || saved_start_fullscreen);

    let win_title = flavor.window_title();
    let options = eframe::NativeOptions {
        viewport: branding::with_window_icon(
            egui::ViewportBuilder::default()
                .with_title(win_title)
                .with_inner_size(capture_size)
                .with_min_inner_size([960.0, 600.0])
                .with_fullscreen(initial_fullscreen),
        ),
        // A capture run must neither read nor overwrite the user's saved window state.
        persistence_path: screenshot_dir.as_ref().map(|d| d.join("capture-state.ron")),
        persist_window: screenshot_dir.is_none(),
        ..Default::default()
    };

    #[cfg(windows)]
    if !cli_args_need_console(&args) {
        detach_owned_console_for_gui();
    }
    ensure_desktop_display_or_exit(flavor.bin_name());

    let res = eframe::run_native(
        flavor.bin_name(),
        options,
        Box::new(move |cc| {
            let mut app = Cal5700App::new_for_flavor(
                flavor,
                channels,
                start_in_sim || screenshot_dir.is_some(),
            );
            app.transport_hub = transport_hub;
            app.attach_repaint_context(cc.egui_ctx.clone());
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
                if initial_fullscreen {
                    app.fullscreen_mode = true;
                    app.fullscreen_sync_frames_skip = 3;
                }
                if cli_fresh_session {
                    app.execute_start_fresh_session(false);
                }
                match cli::resolve_web_launch_policy(
                    cli::LaunchMode::Desktop,
                    &cli_common,
                    Some(&app.web_security.bind_addr),
                    flavor.default_web_bind(),
                ) {
                    Ok((web_on, resolved_bind)) => {
                        if cli_common.no_web {
                            app.web_security.enabled = false;
                            app.stop_web_server();
                        } else if web_on {
                            app.web_security.bind_addr = resolved_bind;
                            app.cli_web_ephemeral = true;
                            app.web_security.enabled = true;
                            app.web_server_user_opt_in = true;
                            app.start_or_restart_web_server();
                        }
                    }
                    Err(err) => {
                        eprintln!("{} web launch policy error: {err}", flavor.bin_name());
                    }
                }
            }
            theme::apply_theme(&cc.egui_ctx, app.theme_mode, app.ui_zoom);
            Ok(Box::new(app))
        }),
    );
    finish_desktop_gui_run(flavor.bin_name(), res)
}

#[cfg(test)]
mod entrypoint_tests {
    use super::cli_args_need_console;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn normal_gui_launches_never_attach_parent_console() {
        assert!(!cli_args_need_console(&args(&[])));
        assert!(!cli_args_need_console(&args(&["--sim"])));
        assert!(!cli_args_need_console(&args(&["--fullscreen"])));
        assert!(!cli_args_need_console(&args(&["--fresh-session"])));
        assert!(!cli_args_need_console(&args(&["--web", "127.0.0.1:6380"])));
        assert!(!cli_args_need_console(&args(&["--config", "bench.json"])));
        assert!(!cli_args_need_console(&args(&[
            "--capture-screenshots",
            "out"
        ])));
    }

    #[test]
    fn explicit_cli_modes_attach_parent_console() {
        for flag in [
            "-h",
            "--help",
            "-V",
            "--version",
            "--smoke",
            "--export-qa-pack",
            "--headless",
            "--mcp",
            "--attach",
            "--write-systemd",
            "--install-service",
            "--uninstall-service",
            "--start-service",
            "--stop-service",
            "--service-status",
        ] {
            assert!(
                cli_args_need_console(&args(&[flag])),
                "expected {flag} to request parent console attachment"
            );
        }
    }

    #[test]
    fn web_ui_includes_host_offline_header_indicator() {
        let html = include_str!("../../pandora-web/src/web_ui.html");
        assert!(html.contains("id=\"hdr-host-offline\""));
        assert!(html.contains("Offline, missing connection to the host app"));
        assert!(html.contains("updateHostOfflineBanner"));
    }

    #[test]
    fn stacked_monitor_always_wraps_in_vertical_scroll_area_on_tall_viewports() {
        let (channels, _cmd_rx, _ev_tx) = pandora_core::EngineChannels::dummy();
        let mut app =
            crate::app::Cal5700App::new_for_flavor(crate::AppFlavor::Study3458a, channels, true);
        app.seed_demo_data();
        app.drift_subview = crate::app::DriftLabSubView::StackedMonitor;
        app.cal72_stack_per_unit_cards = false;
        app.cal72_show_tempco_scatter = true;

        let ctx = eframe::egui::Context::default();
        let tall_screen = eframe::egui::Rect::from_min_size(
            eframe::egui::Pos2::ZERO,
            eframe::egui::vec2(1920.0, 1200.0),
        );
        let _ = ctx.run(
            eframe::egui::RawInput {
                screen_rect: Some(tall_screen),
                ..Default::default()
            },
            |ctx| {
                app.update_ui(ctx);
            },
        );

        let (content_h, viewport_h) = ctx
            .data(|d| d.get_temp::<(f32, f32)>(eframe::egui::Id::new("cal72_monitor_scroll_active")))
            .expect("StackedMonitor must always render inside a vertical ScrollArea even on tall viewports");
        assert!(
            content_h > 200.0 && viewport_h > 200.0,
            "Unexpected StackedMonitor ScrollArea dimensions: content_h={content_h}, viewport_h={viewport_h}"
        );
    }
}

#[cfg(test)]
mod upgrade_flag_tests {
    use super::handle_upgrade_records_flag;

    #[test]
    fn upgrade_records_flag_is_recognised_and_needs_a_path() {
        let none: Vec<String> = vec!["--sim".into()];
        assert_eq!(handle_upgrade_records_flag(&none), None);
        let missing: Vec<String> = vec!["--upgrade-records".into()];
        assert_eq!(handle_upgrade_records_flag(&missing), Some(2));
        let empty_inline: Vec<String> = vec!["--upgrade-records=".into()];
        assert_eq!(handle_upgrade_records_flag(&empty_inline), Some(2));
        let absent: Vec<String> = vec![
            "--upgrade-records".into(),
            "no-such-folder-for-this-test".into(),
        ];
        assert_eq!(handle_upgrade_records_flag(&absent), Some(2));
        let absent_inline: Vec<String> =
            vec!["--upgrade-records=no-such-folder-for-this-test".into()];
        assert_eq!(handle_upgrade_records_flag(&absent_inline), Some(2));
    }

    #[test]
    fn linux_display_check_reports_plain_language_guidance_when_missing() {
        let err = super::check_linux_display_env("Pandora-3458A", None, None, None)
            .expect_err("missing display env vars must return plain-language error");
        assert!(err.contains("no graphical display found"));
        assert!(err.contains("--headless"));
        assert!(err.contains("--tui"));
        assert!(!err.contains("WinitEventLoop"));
        assert!(!err.contains(".cargo/registry"));

        assert!(
            super::check_linux_display_env("Pandora-3458A", Some(""), Some("  "), None).is_err()
        );
        assert!(super::check_linux_display_env("Pandora-3458A", Some(":0"), None, None).is_ok());
        assert!(
            super::check_linux_display_env("Pandora-3458A", None, Some("wayland-0"), None).is_ok()
        );
        assert!(super::check_linux_display_env("Pandora-3458A", None, None, Some("3")).is_ok());
    }

    #[test]
    fn deep_analyzer_ref_allan_resid_switching_and_allan_stability() {
        use crate::app::Cal5700App;
        use crate::AppFlavor;
        use eframe::egui;
        use pandora_core::EngineChannels;

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        let ctx = egui::Context::default();
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels, true);
        app.seed_demo_data();
        app.cal72_active = false;
        app.open_deep_analyzer(0);
        app.cal72_analyzer_subtab = 0;
        app.graph_time_axis_mode = pandora_core::GraphTimeAxisMode::Timestamp;

        app.cal72_bottom_right_chart = 0;
        for _ in 0..2 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.update_ui(ctx),
            );
        }
        let nonce =
            app.cal72_plot_bounds_nonce ^ ((app.graph_time_axis_mode.is_elapsed() as u64) << 40);
        let x_link = egui::Id::new(("xdevs_2x2_time_x", 0usize, nonce));
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new(("plot_user_zoom_x", x_link, nonce)), true);
            d.insert_temp(
                egui::Id::new(("plot_user_zoom_y", "xdevs_2x2_tl_stability", nonce)),
                true,
            );
        });
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );
        let initial_linked_x = ctx
            .data(|d| {
                d.get_temp::<(f64, f64)>(egui::Id::new(("plot_linked_x_bounds", x_link, nonce)))
            })
            .expect("linked X bounds must be recorded for timestamp plot");
        assert!(
            initial_linked_x.0 > 1e9 && initial_linked_x.1 > initial_linked_x.0,
            "initial linked X bounds must be valid Unix timestamps, got {initial_linked_x:?}"
        );

        for &chart in &[1usize, 2, 0, 1, 2] {
            app.cal72_bottom_right_chart = chart;
            for f in 0..3 {
                let events = if chart == 1 && f == 0 {
                    vec![
                        egui::Event::PointerMoved(egui::pos2(1100.0, 700.0)),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, -400.0),
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]
                } else {
                    vec![]
                };
                let t0 = std::time::Instant::now();
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ctx| app.update_ui(ctx),
                );
                assert!(
                    t0.elapsed() < std::time::Duration::from_secs(5),
                    "frame took too long on chart={chart} frame={f}"
                );
                let cur_linked = ctx
                    .data(|d| {
                        d.get_temp::<(f64, f64)>(egui::Id::new((
                            "plot_linked_x_bounds",
                            x_link,
                            nonce,
                        )))
                    })
                    .expect("linked X bounds must persist across chart switches");
                assert!(
                    (cur_linked.0 - initial_linked_x.0).abs() < 1.0
                        && (cur_linked.1 - initial_linked_x.1).abs() < 1.0,
                    "linked X bounds must stay stable across Ref/Allan/Resid switches (chart={chart} frame={f}): expected {initial_linked_x:?}, got {cur_linked:?}"
                );
            }
        }
    }
}
