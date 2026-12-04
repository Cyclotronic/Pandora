//! Workspace 5: Multi-Unit HP/Agilent/Keysight 3458A `CAL? 72` & `U180` Long-Term Stability,
//! Tempco Projection, Short-Term Noise, and NPLC Aperture-Linearity Monitor.
//! Runs continuously in the background on a dedicated worker thread before, during, and after
//! calibration campaigns, with crash/reboot-resilient CSV logging and external log ingestion.

use crate::app::{Cal5700App, Cal72SlotUiState, DriftLabSubView, EndpointFormState};
use crate::panels::cal72_analyzer_ui::Cal72AnalyzerPanel;
use crate::theme::{card_frame, decimate_minmax_pts, draw_pill, Palette};
use cal5700_core::{
    Cal72PollMode, Cal72SlotAnalysis, EngineCommand, ExternalLogFormat, U180HealthVerdict,
    APERTURE_OFFSET_WATCH_PPM, NOISE_WATCH_NPLC100_PPM, SN18A_MAX_DRIFT_PPM_PER_DAY,
};
use cal5700_transport::{DiscoveredResource, EndpointConfig};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{HLine, Line, LineStyle, MarkerShape, Plot, PlotPoints, Points, Polygon};
use std::path::PathBuf;

pub struct Cal72MonitorPanel;

const SIM_PROFILES: [(&str, &str); 4] = [
    (
        "hp3458a_ref",
        "Ref Grade Opt 002 (+0.015 ppm/d, -0.11 ppm/°C)",
    ),
    (
        "hp3458a_good",
        "Healthy Standard (-0.042 ppm/d, -0.24 ppm/°C)",
    ),
    (
        "hp3458a_sn18a",
        "SN18A U180 Drift (+0.68 ppm/d > 0.43 limit)",
    ),
    (
        "hp3458a_tempco",
        "Elevated Tempco (-0.15 ppm/d, -0.62 ppm/°C)",
    ),
];

impl Cal72MonitorPanel {
    pub fn slot_color(idx: usize, is_dark: bool) -> Color32 {
        // Okabe-Ito color-vision-deficiency-safe 6-unit palette
        let light_cols = [
            Color32::from_rgb(0, 114, 178),  // Okabe Blue
            Color32::from_rgb(0, 148, 108),  // Okabe Bluish-Green
            Color32::from_rgb(198, 93, 0),   // Okabe Orange / Amber
            Color32::from_rgb(162, 59, 128), // Okabe Reddish-Purple
            Color32::from_rgb(3, 105, 161),  // Deep Cyan-Blue
            Color32::from_rgb(185, 56, 12),  // Okabe Vermilion
        ];
        let dark_cols = [
            Color32::from_rgb(86, 180, 233),  // Okabe Sky Blue (#56B4E9)
            Color32::from_rgb(0, 196, 143),   // Okabe Bluish-Green (#00C48F)
            Color32::from_rgb(230, 159, 0),   // Okabe Orange (#E69F00)
            Color32::from_rgb(204, 121, 167), // Okabe Reddish-Purple (#CC79A7)
            Color32::from_rgb(56, 189, 248),  // Bright Cyan
            Color32::from_rgb(240, 110, 52),  // Okabe Vermilion
        ];
        if is_dark {
            dark_cols[idx % dark_cols.len()]
        } else {
            light_cols[idx % light_cols.len()]
        }
    }

    pub fn verdict_colors(verdict: U180HealthVerdict, pal: &Palette) -> (Color32, Color32) {
        match verdict {
            U180HealthVerdict::CollectingBaseline | U180HealthVerdict::WarmingUpNominal => {
                (pal.accent_fg(), pal.accent_soft_bg)
            }
            U180HealthVerdict::ReferenceGrade => (Color32::WHITE, pal.good),
            U180HealthVerdict::HealthyPass => (Color32::WHITE, pal.pass),
            U180HealthVerdict::MarginalWatch => (Color32::from_rgb(20, 20, 20), pal.weak),
            U180HealthVerdict::Sn18aDriftFail | U180HealthVerdict::CriticalHardwareFault => {
                (Color32::WHITE, pal.bad)
            }
        }
    }

    fn verdict_severity_rank(verdict: U180HealthVerdict) -> u8 {
        match verdict {
            U180HealthVerdict::CriticalHardwareFault => 6,
            U180HealthVerdict::Sn18aDriftFail => 5,
            U180HealthVerdict::MarginalWatch => 4,
            U180HealthVerdict::HealthyPass => 3,
            U180HealthVerdict::ReferenceGrade => 2,
            U180HealthVerdict::WarmingUpNominal => 1,
            U180HealthVerdict::CollectingBaseline => 0,
        }
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        if let DriftLabSubView::UnitAnalyzer(open_idx) = app.drift_subview {
            Cal72AnalyzerPanel::show(app, ui, pal, open_idx);
            return;
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match app.drift_subview {
                DriftLabSubView::StackedMonitor => {
                    Self::show_stacked_graphs_card(app, ui, pal);
                    if app.cal72_slots.iter().any(|slot| !slot.samples.is_empty()) {
                        ui.add_space(10.0);
                        Self::show_tables_and_projections_card(app, ui, pal);
                    }
                }
                DriftLabSubView::SetupAndSchedule => {
                    Self::show_top_control_bar(app, ui, pal);
                    ui.add_space(10.0);
                    Self::show_setup_and_import_drawer(app, ui, pal);
                }
                DriftLabSubView::TempcoAndTables => {
                    Self::show_tables_and_projections_card(app, ui, pal);
                }
                DriftLabSubView::GpibBusMonitor => {}
                DriftLabSubView::UnitAnalyzer(idx) => {
                    Cal72AnalyzerPanel::show(app, ui, pal, idx);
                }
            });

        Cal72AnalyzerPanel::show_file_browser_modal(app, ui.ctx(), pal);
    }

    fn show_top_control_bar(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.heading("3458A CAL? 72 & U180 Stability Monitor");
                if app.cal72_polling_now {
                    draw_pill(
                        ui,
                        "POLLING ACAL DCV",
                        Color32::from_rgb(20, 20, 20),
                        Color32::from_rgb(251, 191, 36),
                    );
                } else if app.cal72_active {
                    draw_pill(ui, "BACKGROUND LIVE", Color32::WHITE, pal.good);
                } else {
                    draw_pill(ui, "IDLE", pal.text_secondary, pal.card_alt_bg);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let fresh_btn = egui::Button::new(
                        RichText::new("New Fresh Session...").color(pal.accent_fg()).strong(),
                    );
                    if ui
                        .add(fresh_btn)
                        .on_hover_text(
                            "Archives existing CSV logs into archive_<UTC>/ and resets all meters to a clean Day-0 baseline",
                        )
                        .clicked()
                    {
                        app.fresh_session_modal_open = true;
                    }

                    let setup_lbl = if app.cal72_setup_open {
                        "Hide Setup & Import"
                    } else {
                        "Setup Meters & Import CSV"
                    };
                    if ui.button(RichText::new(setup_lbl).strong()).clicked() {
                        app.cal72_setup_open = !app.cal72_setup_open;
                    }

                    let one_shot_btn =
                        egui::Button::new(RichText::new("Capture Cycle Now").strong());
                    if ui
                        .add_enabled(!app.cal72_polling_now, one_shot_btn)
                        .on_hover_text(
                            "Immediately executes one ACAL/query pass across enabled 3458A units and appends to CSV",
                        )
                        .clicked()
                    {
                        let cfg = app.build_cal72_config();
                        app.persist_local_state();
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::TriggerCal72PollNow { config: cfg });
                    }

                    if app.cal72_active {
                        let stop_btn = egui::Button::new(
                            RichText::new("Stop Monitor (Local)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.fail);
                        if ui.add(stop_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
                        }
                    } else {
                        let start_btn = egui::Button::new(
                            RichText::new("Start / Resume Monitor")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good);
                        if ui
                            .add(start_btn)
                            .on_hover_text(
                                "Starts continuous background CAL? 72 logging, preserving existing CSV baselines on disk",
                            )
                            .clicked()
                        {
                            let cfg = app.build_cal72_config();
                            app.persist_local_state();
                            let _ = app.channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                                config: cfg,
                                capture_immediately: true,
                            });
                        }
                    }
                });
            });

            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                if app.cal72_active {
                    if let Some(next_due) = app.cal72_next_due_utc {
                        let rem = (next_due - Utc::now()).num_seconds().max(0);
                        let h = rem / 3600;
                        let m = (rem % 3600) / 60;
                        let s = rem % 60;
                        ui.label(
                            RichText::new(format!("Next cycle in {h:02}h {m:02}m {s:02}s  •"))
                                .monospace()
                                .size(12.5)
                                .color(pal.accent_fg()),
                        );
                    }
                }
                ui.label(
                    RichText::new(format!(
                        "{}  •  Runs continuously in background during & after calibration workflows  •  CSV dir: {}",
                        app.cal72_status_text,
                        app.cal72_log_dir_text.trim()
                    ))
                    .size(12.5)
                    .color(pal.text_secondary),
                );
            });
        });
    }

    fn show_setup_and_import_drawer(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            // 1. Schedule, Mode, Probes & Crash/Patch Auto-Resume
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Cycle Mode:").strong());
                egui::ComboBox::from_id_salt("cal72_poll_mode")
                    .selected_text(match app.cal72_poll_mode {
                        Cal72PollMode::AcalDcvAndQuery => "ACAL DCV + CAL? 72 (Recommended)",
                        Cal72PollMode::AcalAllAndQuery => "ACAL ALL + CAL? 72 (~14 min)",
                        Cal72PollMode::PassiveReadOnly => "Passive Read-Only (No ACAL)",
                    })
                    .width(245.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut app.cal72_poll_mode,
                            Cal72PollMode::AcalDcvAndQuery,
                            "ACAL DCV + CAL? 72 (Updates U132 CalRAM)",
                        );
                        ui.selectable_value(
                            &mut app.cal72_poll_mode,
                            Cal72PollMode::AcalAllAndQuery,
                            "ACAL ALL + CAL? 72 (Full DCV/OHMS/AC)",
                        );
                        ui.selectable_value(
                            &mut app.cal72_poll_mode,
                            Cal72PollMode::PassiveReadOnly,
                            "Passive Read-Only (TEMP? + CAL? 72 only)",
                        );
                    });

                ui.separator();
                ui.label(RichText::new("Interval:").strong());
                for &(mins, lbl) in &[
                    (60u32, "1h"),
                    (240, "4h"),
                    (360, "6h"),
                    (720, "12h"),
                    (1440, "24h"),
                ] {
                    let active = app.cal72_interval_minutes == mins;
                    if ui.selectable_label(active, lbl).clicked() {
                        app.cal72_interval_minutes = mins;
                    }
                }
                ui.add(
                    egui::DragValue::new(&mut app.cal72_interval_minutes)
                        .range(1..=10080)
                        .suffix(" min"),
                );

                let any_sim = app
                    .cal72_slots
                    .iter()
                    .any(|s| s.enabled && s.ep_form.backend_idx == 4);
                if any_sim {
                    ui.label("Sim Tick:");
                    ui.add(
                        egui::DragValue::new(&mut app.cal72_sim_accel_secs)
                            .range(1..=3600)
                            .suffix(" s"),
                    );
                }

                ui.separator();
                ui.label("CSV Folder:");
                ui.add(
                    egui::TextEdit::singleline(&mut app.cal72_log_dir_text).desired_width(135.0),
                );
                if ui.small_button("Reload CSVs").clicked() {
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::LoadOrResumeCal72Session {
                            log_dir: PathBuf::from(app.cal72_log_dir_text.trim()),
                            allow_auto_resume: false,
                        });
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut app.cal72_run_noise_probe,
                    "10 V DCV Short-Term Noise & Allan Dev",
                );
                if app.cal72_run_noise_probe {
                    ui.label("NPLC:");
                    for &nplc in &[10.0_f64, 100.0] {
                        if ui
                            .selectable_label((app.cal72_noise_nplc - nplc).abs() < 0.1, format!("{nplc:.0}"))
                            .clicked()
                        {
                            app.cal72_noise_nplc = nplc;
                        }
                    }
                    ui.label("Samples:");
                    ui.add(egui::DragValue::new(&mut app.cal72_noise_samples).range(3..=100));
                }
                ui.separator();
                ui.checkbox(
                    &mut app.cal72_run_aperture_probe,
                    "NPLC 1 vs 100 Aperture Linearity Probe (U180 Charge Injection)",
                );
                ui.separator();
                ui.checkbox(
                    &mut app.cal72_auto_resume_on_launch,
                    "Auto-Resume After Reboot / System Patching",
                );
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // 2. Multi-3458A Slot Cards (4 default slots, `+ Add 3458A Unit` supports any N!)
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Monitored 3458A Instruments ({} configured — select up to 4 primary or add more)",
                        app.cal72_slots.len()
                    ))
                    .strong(),
                );
                if ui.small_button("+ Add 3458A Slot").clicked() {
                    let next_num = app.cal72_slots.len() + 1;
                    let pad = (21 + next_num as u8).min(30);
                    let use_sim = app
                        .cal72_slots
                        .first()
                        .is_some_and(|s| s.ep_form.backend_idx == 4);
                    let mut ep = EndpointFormState::default_meter(use_sim);
                    ep.visa_resource = format!("GPIB0::{pad}::INSTR");
                    ep.prologix_pad = pad;
                    ep.usb_pad = pad;
                    ep.vxi11_pad = pad;
                    ep.sim_pad = pad;
                    ep.sim_profile = "hp3458a_good".into();
                    app.cal72_slots.push(Cal72SlotUiState {
                        slot_id: format!("slot_{next_num}"),
                        label: format!("3458A #{next_num}"),
                        enabled: true,
                        visible_on_plot: true,
                        ep_form: ep,
                        csv_path: None,
                        samples: Vec::new(),
                        analysis: cal5700_core::analyze_slot(&format!("slot_{next_num}"), &[]),
                        confirm_reset_armed: false,
                    });
                }
                if ui.small_button("Scan VISA").clicked() {
                    let _ = app.channels.cmd_tx.send(EngineCommand::ScanVisaResources);
                }
            });

            ui.add_space(6.0);
            let discovered = app.discovered_visa.clone();
            let mut remove_idx: Option<usize> = None;
            let mut reset_idx: Option<usize> = None;
            let mut open_deep_idx: Option<usize> = None;

            let slot_count = app.cal72_slots.len();
            let row_pairs = slot_count.div_ceil(2);
            for pair_r in 0..row_pairs {
                ui.columns(2, |cols| {
                    for (sub_c, col_ui) in cols.iter_mut().enumerate().take(2) {
                        let s_idx = pair_r * 2 + sub_c;
                        if s_idx >= app.cal72_slots.len() {
                            continue;
                        }
                        let col_swatch = Self::slot_color(s_idx, pal.is_dark);
                        let can_remove = s_idx >= 4;
                        let slot = &mut app.cal72_slots[s_idx];
                        Self::show_compact_slot_card(
                            col_ui,
                            pal,
                            s_idx,
                            col_swatch,
                            can_remove,
                            slot,
                            &discovered,
                            &mut remove_idx,
                            &mut reset_idx,
                            &mut open_deep_idx,
                        );
                    }
                });
                if pair_r + 1 < row_pairs {
                    ui.add_space(6.0);
                }
            }

            if let Some(di) = open_deep_idx {
                app.open_deep_analyzer(di);
            }

            if let Some(ri) = reset_idx {
                let cfg = app.build_cal72_config();
                let _ = app
                    .channels
                    .cmd_tx
                    .send(EngineCommand::ArchiveAndResetCal72Slot {
                        config: cfg,
                        slot_index: ri,
                    });
            }
            if let Some(rem) = remove_idx {
                if rem < app.cal72_slots.len() && app.cal72_slots.len() > 1 {
                    app.cal72_slots.remove(rem);
                    if app.cal72_selected_slot_idx >= app.cal72_slots.len() {
                        app.cal72_selected_slot_idx = 0;
                    }
                }
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // 3. External Community Log Importer (CSV / xDevs `;` DSV / TestController)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Ingest External Tool Log:").strong());
                let sel_lbl = app
                    .cal72_slots
                    .get(app.cal72_import_slot_idx)
                    .map(|s| s.label.clone())
                    .unwrap_or_else(|| "Slot 1".into());
                egui::ComboBox::from_id_salt("cal72_imp_slot")
                    .selected_text(format!("Into: {sel_lbl}"))
                    .width(175.0)
                    .show_ui(ui, |ui| {
                        for (i, s) in app.cal72_slots.iter().enumerate() {
                            ui.selectable_value(&mut app.cal72_import_slot_idx, i, &s.label);
                        }
                    });

                egui::ComboBox::from_id_salt("cal72_imp_fmt_drawer")
                    .selected_text(app.cal72_import_format.menu_label())
                    .width(235.0)
                    .show_ui(ui, |ui| {
                        for fmt in [
                            ExternalLogFormat::AutoDetect,
                            ExternalLogFormat::IanJohnstonWinGpib,
                            ExternalLogFormat::Tin3458aDiag,
                            ExternalLogFormat::XdevsX18Dsv,
                            ExternalLogFormat::TestController,
                            ExternalLogFormat::GenericDelimited,
                        ] {
                            ui.selectable_value(
                                &mut app.cal72_import_format,
                                fmt,
                                fmt.menu_label(),
                            );
                        }
                    });
                ui.add(
                    egui::TextEdit::singleline(&mut app.cal72_import_path_text)
                        .hint_text("WinGPIB / 3458a_diag / X18 / CSV path...")
                        .desired_width(210.0),
                );
                if ui
                    .button("Browse...")
                    .on_hover_text("Open file browser to pick an Ian Johnston WinGPIB or external CSV log")
                    .clicked()
                {
                    app.cal72_file_browser_open = true;
                }
                egui::ComboBox::from_id_salt("cal72_local_csv_pick")
                    .selected_text("Local CSV...")
                    .width(105.0)
                    .show_ui(ui, |ui| {
                        let candidates = Self::discover_local_csv_files();
                        if candidates.is_empty() {
                            ui.label(
                                RichText::new("No .csv/.dsv/.tsv files in ./ or ./temp")
                                    .color(pal.text_muted),
                            );
                        } else {
                            for p in candidates {
                                let disp = p.to_string_lossy().to_string();
                                if ui.selectable_label(false, &disp).clicked() {
                                    app.cal72_import_path_text = disp;
                                }
                            }
                        }
                    });
                ui.checkbox(&mut app.cal72_import_merge, "Merge");

                let can_imp = !app.cal72_import_path_text.trim().is_empty();
                if ui
                    .add_enabled(can_imp, egui::Button::new("Import Only"))
                    .on_hover_text("Imports the external log into this slot's CSV for analysis without starting live GPIB polling")
                    .clicked()
                {
                    let cfg = app.build_cal72_config();
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::ImportExternalCal72Log {
                            config: cfg,
                            slot_index: app.cal72_import_slot_idx,
                            external_path: PathBuf::from(app.cal72_import_path_text.trim()),
                            format: app.cal72_import_format,
                            merge_with_existing: app.cal72_import_merge,
                            start_session_after_import: false,
                        });
                }
                let start_imp_btn = egui::Button::new(
                    RichText::new("Import & Start Session")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.good);
                if ui
                    .add_enabled(can_imp, start_imp_btn)
                    .on_hover_text(
                        "Imports Ian Johnston WinGPIB / 3458a_diag / external CSV history into this slot, preserves Day-1 baseline, and immediately starts continuous background monitoring",
                    )
                    .clicked()
                {
                    if let Some(s) = app.cal72_slots.get_mut(app.cal72_import_slot_idx) {
                        s.enabled = true;
                    }
                    let cfg = app.build_cal72_config();
                    app.persist_local_state();
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::ImportExternalCal72Log {
                            config: cfg,
                            slot_index: app.cal72_import_slot_idx,
                            external_path: PathBuf::from(app.cal72_import_path_text.trim()),
                            format: app.cal72_import_format,
                            merge_with_existing: app.cal72_import_merge,
                            start_session_after_import: true,
                        });
                }
            });
        });
    }

    fn discover_local_csv_files() -> Vec<PathBuf> {
        let mut out = Vec::new();
        for dir in [PathBuf::from("."), PathBuf::from("temp")] {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                if matches!(ext.as_str(), "csv" | "dsv" | "tsv" | "txt") {
                    out.push(path);
                }
            }
        }
        out.sort();
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn show_compact_slot_card(
        ui: &mut egui::Ui,
        pal: &Palette,
        idx: usize,
        swatch: Color32,
        can_remove: bool,
        slot: &mut Cal72SlotUiState,
        discovered: &[DiscoveredResource],
        remove_idx: &mut Option<usize>,
        reset_idx: &mut Option<usize>,
        open_deep_idx: &mut Option<usize>,
    ) {
        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(
                if slot.enabled { 1.3_f32 } else { 1.0_f32 },
                if slot.enabled { swatch } else { pal.border },
            ))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut slot.enabled, "");
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 5.0, swatch);
                    ui.add(egui::TextEdit::singleline(&mut slot.label).desired_width(145.0));

                    let (v_fg, v_bg) = Self::verdict_colors(slot.analysis.verdict, pal);
                    draw_pill(ui, slot.analysis.verdict.badge_text(), v_fg, v_bg);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button(RichText::new("Analyze ->").strong())
                            .on_hover_text("Open per-unit Deep Stability & U180 Analyzer (windowing, same-TEMP? matching, projections, Allan dev)")
                            .clicked()
                        {
                            *open_deep_idx = Some(idx);
                        }
                        if can_remove && ui.small_button("Remove").clicked() {
                            *remove_idx = Some(idx);
                        }
                        if !slot.samples.is_empty() {
                            if slot.confirm_reset_armed {
                                if ui
                                    .small_button(RichText::new("Confirm Archive").color(pal.bad))
                                    .clicked()
                                {
                                    slot.confirm_reset_armed = false;
                                    *reset_idx = Some(idx);
                                }
                                if ui.small_button("Cancel").clicked() {
                                    slot.confirm_reset_armed = false;
                                }
                            } else if ui
                                .small_button("Archive & Reset")
                                .on_hover_text(
                                    "Renames current CSV to .bak.csv and starts a fresh baseline",
                                )
                                .clicked()
                            {
                                slot.confirm_reset_armed = true;
                            }
                        }
                    });
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let b_names = [
                        "VISA",
                        "Prologix TCP",
                        "Prologix USB",
                        "VXI-11",
                        "Simulated",
                    ];
                    let cur_b = slot.ep_form.backend_idx.min(4);
                    egui::ComboBox::from_id_salt(format!("c72_bk_{idx}"))
                        .selected_text(b_names[cur_b])
                        .width(108.0)
                        .show_ui(ui, |ui| {
                            for (bi, b_lbl) in b_names.iter().enumerate() {
                                ui.selectable_value(&mut slot.ep_form.backend_idx, bi, *b_lbl);
                            }
                        });

                    match slot.ep_form.backend_idx {
                        0 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.visa_resource)
                                    .hint_text("GPIB0::22::INSTR")
                                    .desired_width(155.0),
                            );
                            if !discovered.is_empty() {
                                egui::ComboBox::from_id_salt(format!("c72_vp_{idx}"))
                                    .selected_text("Pick...")
                                    .width(70.0)
                                    .show_ui(ui, |ui| {
                                        for d in discovered {
                                            if let EndpointConfig::Visa { ref resource } =
                                                d.endpoint
                                            {
                                                if ui.selectable_label(false, &d.label).clicked() {
                                                    slot.ep_form.visa_resource = resource.clone();
                                                }
                                            }
                                        }
                                    });
                            }
                        }
                        1 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.prologix_host)
                                    .desired_width(105.0),
                            );
                            ui.label(":");
                            ui.add(
                                egui::DragValue::new(&mut slot.ep_form.prologix_port)
                                    .range(1..=65535),
                            );
                            ui.label("PAD");
                            ui.add(
                                egui::DragValue::new(&mut slot.ep_form.prologix_pad).range(0..=30),
                            );
                        }
                        2 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.usb_port_name)
                                    .desired_width(72.0),
                            );
                            ui.label("PAD");
                            ui.add(egui::DragValue::new(&mut slot.ep_form.usb_pad).range(0..=30));
                        }
                        3 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.vxi11_host)
                                    .hint_text("host")
                                    .desired_width(105.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.vxi11_interface)
                                    .desired_width(52.0),
                            );
                            ui.label("PAD");
                            ui.add(egui::DragValue::new(&mut slot.ep_form.vxi11_pad).range(0..=30));
                        }
                        _ => {
                            let cur_prof = SIM_PROFILES
                                .iter()
                                .find(|(k, _)| slot.ep_form.sim_profile.eq_ignore_ascii_case(k))
                                .map(|(_, desc)| *desc)
                                .unwrap_or(slot.ep_form.sim_profile.as_str());
                            egui::ComboBox::from_id_salt(format!("c72_sp_{idx}"))
                                .selected_text(cur_prof)
                                .width(205.0)
                                .show_ui(ui, |ui| {
                                    for (prof_k, prof_desc) in SIM_PROFILES {
                                        if ui
                                            .selectable_label(
                                                slot.ep_form
                                                    .sim_profile
                                                    .eq_ignore_ascii_case(prof_k),
                                                prof_desc,
                                            )
                                            .clicked()
                                        {
                                            slot.ep_form.sim_profile = prof_k.to_string();
                                        }
                                    }
                                });
                            ui.label("PAD");
                            ui.add(egui::DragValue::new(&mut slot.ep_form.sim_pad).range(0..=30));
                        }
                    }
                });
            });
    }

    fn show_stacked_graphs_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            let total_samples: usize = app.cal72_slots.iter().map(|s| s.samples.len()).sum();
            let max_span_d = app
                .cal72_slots
                .iter()
                .map(|s| s.analysis.elapsed_days)
                .fold(0.0_f64, f64::max);

            // Top Header + Explicit Session Control Cluster (Resume vs New Fresh Session)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Multi-3458A U180 & CAL? 72 Stability").size(22.0).strong());
                if app.cal72_active {
                    draw_pill(ui, "SESSION LIVE", Color32::WHITE, pal.good);
                } else if total_samples > 0 {
                    draw_pill(
                        ui,
                        &format!("PAUSED • {total_samples} SAMPLES ({max_span_d:.1}d)"),
                        pal.text_primary,
                        pal.card_alt_bg,
                    );
                } else {
                    draw_pill(ui, "CLEAN DAY-0 SESSION", pal.accent_fg(), pal.accent_soft_bg);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if app.cal72_active {
                        let stop_btn = egui::Button::new(
                            RichText::new("Pause / Local")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.fail);
                        if ui.add(stop_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
                        }
                    } else {
                        let lbl = if total_samples > 0 {
                            "Resume Session"
                        } else {
                            "Start New Session"
                        };
                        let resume_btn = egui::Button::new(
                            RichText::new(lbl).strong().color(Color32::WHITE),
                        )
                        .fill(pal.good);
                        if ui.add(resume_btn).clicked() {
                            let cfg = app.build_cal72_config();
                            app.persist_local_state();
                            let _ = app.channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                                config: cfg,
                                capture_immediately: true,
                            });
                        }
                    }
                });
            });

            // Metrologically ranked Hero Triage Strip (uses temperature-decoupled U180 drift + verdict severity!)
            let attention = app
                .cal72_slots
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.samples.is_empty())
                .max_by(|(_, a), (_, b)| {
                    let ra = Self::verdict_severity_rank(a.analysis.verdict);
                    let rb = Self::verdict_severity_rank(b.analysis.verdict);
                    let da = a
                        .analysis
                        .temp_decoupled_ppm_per_day
                        .or(a.analysis.sn18a_endpoint_ppm_per_day)
                        .unwrap_or(0.0)
                        .abs();
                    let db = b
                        .analysis
                        .temp_decoupled_ppm_per_day
                        .or(b.analysis.sn18a_endpoint_ppm_per_day)
                        .unwrap_or(0.0)
                        .abs();
                    ra.cmp(&rb).then_with(|| da.total_cmp(&db))
                });

            if let Some((idx, slot)) = attention {
                let a = &slot.analysis;
                let rate_opt = a
                    .temp_decoupled_ppm_per_day
                    .or(a.sn18a_endpoint_ppm_per_day);
                let rate_txt = match (rate_opt, a.alpha_ci95_ppm_per_day) {
                    (Some(r), Some(ci)) => format!("{r:+.3} ± {ci:.3} ppm/day"),
                    (Some(r), None) => format!("{r:+.3} ppm/day"),
                    _ => "Collecting baseline".to_string(),
                };
                let rate_col = match rate_opt {
                    Some(r) if r.abs() > SN18A_MAX_DRIFT_PPM_PER_DAY => pal.bad,
                    Some(r) if r.abs() > 0.20 => pal.weak,
                    Some(_) => pal.good,
                    None => pal.text_secondary,
                };
                let (v_fg, v_bg) = Self::verdict_colors(a.verdict, pal);
                ui.add_space(4.0);
                let mut open_attn = false;
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.weak("Priority Watch (Temp-Normalized U180):");
                            ui.label(
                                RichText::new(&slot.label)
                                    .strong()
                                    .color(Self::slot_color(idx, pal.is_dark)),
                            );
                            draw_pill(ui, a.verdict.badge_text(), v_fg, v_bg);
                            ui.label(
                                RichText::new(rate_txt)
                                    .monospace()
                                    .size(16.5)
                                    .strong()
                                    .color(rate_col),
                            );
                            if let (Some(tc), Some(r2)) = (a.tempco_ppm_per_c, a.bivariate_r2) {
                                ui.weak(format!("• β = {tc:+.2} ppm/°C (R² = {r2:.2})"));
                            }
                            if ui.small_button(RichText::new("Deep Analyze ->").strong()).clicked() {
                                open_attn = true;
                            }
                        });
                    });
                if open_attn {
                    app.open_deep_analyzer(idx);
                    return;
                }
            } else {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Clean Day-0 session — click 'Start New Session' to begin polling your 3458As, or import an existing WinGPIB / 3458a_diag / X18 log.",
                    )
                    .color(pal.text_secondary),
                );
                ui.horizontal(|ui| {
                    if ui.button("Configure Meters & Schedule").clicked() {
                        app.drift_subview = DriftLabSubView::SetupAndSchedule;
                    }
                    if ui.button("Import External 3458A Log...").clicked() {
                        app.open_import_modal_for_format(ExternalLogFormat::AutoDetect);
                    }
                });
                return;
            }

            ui.add_space(7.0);
            let mut open_unit_btn: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                for (i, slot) in app.cal72_slots.iter_mut().enumerate() {
                    if slot.enabled || !slot.samples.is_empty() {
                        let sc = Self::slot_color(i, pal.is_dark);
                        ui.checkbox(
                            &mut slot.visible_on_plot,
                            RichText::new(&slot.label).strong().color(sc),
                        );
                        if ui
                            .small_button("Analyze ->")
                            .on_hover_text("Open per-unit Deep Stability & U180 Analyzer")
                            .clicked()
                        {
                            open_unit_btn = Some(i);
                        }
                    }
                }
                ui.separator();
                ui.selectable_value(
                    &mut app.cal72_stack_per_unit_cards,
                    false,
                    "Shared Overlay",
                );
                ui.selectable_value(
                    &mut app.cal72_stack_per_unit_cards,
                    true,
                    "Small Multiples",
                );
                ui.separator();
                ui.checkbox(&mut app.cal72_show_temp_decoupled, "Temp-Normalized");
                ui.checkbox(&mut app.cal72_show_sn18a_cone, "±0.43 SN18A Cone");
                ui.menu_button("More v", |ui| {
                    ui.checkbox(&mut app.cal72_plot_x_days, "X-Axis in Days");
                    ui.checkbox(
                        &mut app.cal72_show_tempco_scatter,
                        "Show Detrended Tempco Scatter",
                    );
                });
            });
            if let Some(u_idx) = open_unit_btn {
                app.open_deep_analyzer(u_idx);
                return;
            }
            if app.cal72_stack_per_unit_cards {
                ui.add_space(6.0);
                Self::show_per_unit_stacked_cards(app, ui, pal);
                return;
            }

            ui.add_space(5.0);
            let time_link = egui::Id::new("cal72_linked_time_x");
            let x_scale = if app.cal72_plot_x_days { 1.0 / 24.0 } else { 1.0 };
            let x_label = if app.cal72_plot_x_days {
                "Elapsed Time (Days)"
            } else {
                "Elapsed Time (Hours)"
            };

            let max_x = app
                .cal72_slots
                .iter()
                .filter(|s| s.visible_on_plot)
                .flat_map(|s| s.samples.iter().map(|p| p.elapsed_hours * x_scale))
                .fold(0.0_f64, f64::max);

            // --- STACK 1: CAL? 72 Secular Drift (ppm) + Temp-Compensated U180 + Shaded SN18A Cone ---
            ui.label(
                RichText::new(
                    "1. CAL? 72 Drift from Baseline (ppm)  •  Solid: Raw CAL? 72   Dashed: Temp-Normalized U180   Shaded Red Cone: ±0.43 ppm/day SN18A",
                )
                .size(12.5)
                .strong()
                .color(pal.text_secondary),
            );
            Plot::new("cal72_stack_drift")
                .height(182.0)
                .show_background(false)
                .show_grid([true, true])
                .grid_spacing(18.0..=42.0)
                .y_axis_min_width(54.0)
                .link_cursor(time_link, [true, false])
                .link_axis(time_link, [true, false])
                .y_axis_label("Δ ppm")
                .show(ui, |plot_ui| {
                    plot_ui.hline(
                        HLine::new(0.0)
                            .color(pal.border_strong)
                            .style(LineStyle::Dashed { length: 4.0 }),
                    );
                    if app.cal72_show_sn18a_cone && max_x > 0.0 {
                        let max_days = if app.cal72_plot_x_days {
                            max_x
                        } else {
                            max_x / 24.0
                        };
                        let bound = SN18A_MAX_DRIFT_PPM_PER_DAY * max_days;
                        plot_ui.polygon(
                            Polygon::new(PlotPoints::from(vec![
                                [0.0, 0.0],
                                [max_x, bound],
                                [max_x, -bound],
                            ]))
                            .name("±0.43 ppm/d SN18A Envelope")
                            .fill_color(pal.bad.gamma_multiply(if pal.is_dark { 0.09 } else { 0.07 }))
                            .stroke(egui::Stroke::NONE),
                        );
                        plot_ui.line(
                            Line::new(vec![[0.0, 0.0], [max_x, bound]])
                                .color(pal.bad)
                                .width(1.3_f32)
                                .style(LineStyle::Dotted { spacing: 5.0 }),
                        );
                        plot_ui.line(
                            Line::new(vec![[0.0, 0.0], [max_x, -bound]])
                                .color(pal.bad)
                                .width(1.3_f32)
                                .style(LineStyle::Dotted { spacing: 5.0 }),
                        );
                    }

                    for (i, slot) in app.cal72_slots.iter().enumerate() {
                        if !slot.visible_on_plot || slot.samples.is_empty() {
                            continue;
                        }
                        let col = Self::slot_color(i, pal.is_dark);
                        let raw_pts: Vec<[f64; 2]> = slot
                            .samples
                            .iter()
                            .map(|s| [s.elapsed_hours * x_scale, s.cal72_ppm])
                            .collect();
                        let dec_raw = decimate_minmax_pts(&raw_pts, 450);
                        plot_ui.line(
                            Line::new(dec_raw)
                                .name(format!("{} Raw", slot.label))
                                .color(col.gamma_multiply(if app.cal72_show_temp_decoupled {
                                    0.62
                                } else {
                                    1.0
                                }))
                                .width(1.8_f32),
                        );
                        if raw_pts.len() <= 120 {
                            plot_ui.points(
                                Points::new(raw_pts)
                                    .color(col)
                                    .radius(3.1_f32)
                                    .shape(MarkerShape::Circle),
                            );
                        }

                        if app.cal72_show_temp_decoupled
                            && slot.analysis.temp_compensated_trace.len() >= 2
                        {
                            let comp_pts: Vec<[f64; 2]> = slot
                                .analysis
                                .temp_compensated_trace
                                .iter()
                                .map(|&(eh, c_ppm)| [eh * x_scale, c_ppm])
                                .collect();
                            plot_ui.line(
                                Line::new(decimate_minmax_pts(&comp_pts, 450))
                                    .name(format!("{} Temp-Norm", slot.label))
                                    .color(col)
                                    .width(2.2_f32)
                                    .style(LineStyle::Dashed { length: 6.0 }),
                            );
                        }
                    }
                });

            ui.add_space(5.0);

            // --- STACK 2: Internal Temperature (`TEMP?` °C) ---
            ui.label(
                RichText::new(
                    "2. Internal Multimeter Temperature (TEMP? °C)  •  Dotted Line: Focus Unit Modal TEMP?",
                )
                .size(12.5)
                .strong()
                .color(pal.text_secondary),
            );
            Plot::new("cal72_stack_temp")
                .height(92.0)
                .show_background(false)
                .show_grid([true, true])
                .grid_spacing(18.0..=40.0)
                .y_axis_min_width(54.0)
                .link_cursor(time_link, [true, false])
                .link_axis(time_link, [true, false])
                .y_axis_label("°C")
                .show(ui, |plot_ui| {
                    for (i, slot) in app.cal72_slots.iter().enumerate() {
                        if !slot.visible_on_plot || slot.samples.is_empty() {
                            continue;
                        }
                        let col = Self::slot_color(i, pal.is_dark);
                        let t_pts: Vec<[f64; 2]> = slot
                            .samples
                            .iter()
                            .map(|s| [s.elapsed_hours * x_scale, s.temp_c])
                            .collect();
                        plot_ui.line(
                            Line::new(decimate_minmax_pts(&t_pts, 450))
                                .name(format!("{} TEMP?", slot.label))
                                .color(col)
                                .width(1.9_f32),
                        );
                        if let Some(modal_t) = slot.analysis.modal_temp_c {
                            if i == app.cal72_selected_slot_idx {
                                plot_ui.hline(
                                    HLine::new(modal_t)
                                        .name(format!("{} Modal ({modal_t:.1} °C)", slot.label))
                                        .color(col)
                                        .style(LineStyle::Dotted { spacing: 5.0 }),
                                );
                            }
                        }
                    }
                });

            ui.add_space(5.0);

            // --- STACK 3: 10V Short-Term RMS Noise & NPLC 1/100 Aperture Linearity ---
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(
                        "3. A3 ADC Short-Term Noise & NPLC Linearity (Dashed Amber: Watch Limit)",
                    )
                    .size(12.5)
                    .strong()
                    .color(pal.text_secondary),
                );
                ui.selectable_value(&mut app.cal72_noise_submode, 0, "10 V RMS Noise (ppm)");
                ui.selectable_value(
                    &mut app.cal72_noise_submode,
                    1,
                    "NPLC 1 vs 100 Offset (ppm)",
                );
                ui.selectable_value(&mut app.cal72_noise_submode, 2, "1-Step Allan σy (ppm)");
            });

            let y3_lbl = match app.cal72_noise_submode {
                0 => "ppm",
                1 => "Δ ppm",
                _ => "σy ppm",
            };
            Plot::new("cal72_stack_noise")
                .height(94.0)
                .show_background(false)
                .show_grid([true, true])
                .grid_spacing(18.0..=40.0)
                .y_axis_min_width(54.0)
                .link_cursor(time_link, [true, false])
                .link_axis(time_link, [true, false])
                .x_axis_label(x_label)
                .y_axis_label(y3_lbl)
                .show(ui, |plot_ui| {
                    if app.cal72_noise_submode == 0 {
                        plot_ui.hline(
                            HLine::new(NOISE_WATCH_NPLC100_PPM)
                                .name("0.025 ppm Watch (250 nV)")
                                .color(pal.weak)
                                .style(LineStyle::Dashed { length: 5.0 }),
                        );
                    } else if app.cal72_noise_submode == 1 {
                        plot_ui.hline(
                            HLine::new(APERTURE_OFFSET_WATCH_PPM)
                                .name("+0.25 ppm Linearity Watch")
                                .color(pal.weak)
                                .style(LineStyle::Dashed { length: 5.0 }),
                        );
                        plot_ui.hline(
                            HLine::new(-APERTURE_OFFSET_WATCH_PPM)
                                .name("-0.25 ppm Linearity Watch")
                                .color(pal.weak)
                                .style(LineStyle::Dashed { length: 5.0 }),
                        );
                    }

                    for (i, slot) in app.cal72_slots.iter().enumerate() {
                        if !slot.visible_on_plot || slot.samples.is_empty() {
                            continue;
                        }
                        let col = Self::slot_color(i, pal.is_dark);
                        let pts: Vec<[f64; 2]> = slot
                            .samples
                            .iter()
                            .filter_map(|s| {
                                let y = match app.cal72_noise_submode {
                                    0 => s.rms_noise_ppm?,
                                    1 => s.nplc1_vs_100_ppm?,
                                    _ => s.allan_dev_ppm?,
                                };
                                Some([s.elapsed_hours * x_scale, y])
                            })
                            .collect();
                        if !pts.is_empty() {
                            plot_ui.line(
                                Line::new(pts.clone())
                                    .name(slot.label.clone())
                                    .color(col)
                                    .width(1.9_f32),
                            );
                            plot_ui.points(
                                Points::new(pts)
                                    .color(col)
                                    .radius(3.4_f32)
                                    .shape(MarkerShape::Diamond),
                            );
                        }
                    }
                });

            // --- STACK 4: Detrended CAL? 72 vs TEMP? Scatter & Tempco Fit ---
            if app.cal72_show_tempco_scatter {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "4. Time-Detrended CAL? 72 vs Internal Temperature (TEMP?) — Isolates Pure Thermal Coefficient β (ppm/°C)",
                    )
                    .size(12.5)
                    .strong()
                    .color(pal.text_secondary),
                );
                Plot::new("cal72_stack_tempco_scatter")
                    .height(135.0)
                    .x_axis_label("Internal Temperature TEMP? (°C)")
                    .y_axis_label("Time-Detrended Δ CAL? 72 (ppm)")
                    .show(ui, |plot_ui| {
                        for (i, slot) in app.cal72_slots.iter().enumerate() {
                            if !slot.visible_on_plot || slot.samples.is_empty() {
                                continue;
                            }
                            let col = Self::slot_color(i, pal.is_dark);
                            let alpha = slot.analysis.temp_decoupled_ppm_per_day.unwrap_or(0.0);
                            let scatter: Vec<[f64; 2]> = slot
                                .samples
                                .iter()
                                .map(|s| {
                                    let detrended = s.cal72_ppm - alpha * (s.elapsed_hours / 24.0);
                                    [s.temp_c, detrended]
                                })
                                .collect();
                            plot_ui.points(
                                Points::new(scatter.clone())
                                    .name(format!("{} Detrended", slot.label))
                                    .color(col)
                                    .radius(4.2_f32),
                            );
                            if let (Some(beta), Some(min_t), Some(max_t), Some(modal_t)) = (
                                slot.analysis.tempco_ppm_per_c,
                                slot.analysis.min_temp_c,
                                slot.analysis.max_temp_c,
                                slot.analysis.modal_temp_c,
                            ) {
                                if (max_t - min_t) >= 0.15 {
                                    let mean_y = scatter.iter().map(|p| p[1]).sum::<f64>()
                                        / (scatter.len() as f64);
                                    let y_lo = mean_y + beta * (min_t - modal_t);
                                    let y_hi = mean_y + beta * (max_t - modal_t);
                                    plot_ui.line(
                                        Line::new(vec![[min_t, y_lo], [max_t, y_hi]])
                                            .name(format!("{} Fit ({beta:+.2} ppm/°C)", slot.label))
                                            .color(col)
                                            .width(1.8_f32)
                                            .style(LineStyle::Dashed { length: 5.0 }),
                                    );
                                }
                            }
                        }
                    });
            }
        });
    }

    fn show_per_unit_stacked_cards(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let time_link = egui::Id::new("cal72_per_unit_linked_x");
        let x_scale = if app.cal72_plot_x_days {
            1.0 / 24.0
        } else {
            1.0
        };
        let x_lbl = if app.cal72_plot_x_days {
            "Elapsed Time (Days)"
        } else {
            "Elapsed Time (Hours)"
        };
        let mut open_idx: Option<usize> = None;

        for i in 0..app.cal72_slots.len() {
            if !app.cal72_slots[i].visible_on_plot {
                continue;
            }
            if !app.cal72_slots[i].enabled && app.cal72_slots[i].samples.is_empty() {
                continue;
            }
            let col = Self::slot_color(i, pal.is_dark);
            let slot = &app.cal72_slots[i];
            let a = &slot.analysis;

            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.2_f32, col.gamma_multiply(0.65)))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, col);
                        ui.label(RichText::new(&slot.label).strong().color(col));
                        let (v_fg, v_bg) = Self::verdict_colors(a.verdict, pal);
                        draw_pill(ui, a.verdict.badge_text(), v_fg, v_bg);

                        let summary_txt = format!(
                            "Temp-Norm U180: {}  •  Tempco: {}  •  Modal T: {}  •  Noise: {}",
                            a.temp_decoupled_ppm_per_day
                                .map(|v| format!("{v:+.3} ppm/d"))
                                .unwrap_or_else(|| "—".into()),
                            a.tempco_ppm_per_c
                                .map(|b| format!("{b:+.2} ppm/°C"))
                                .unwrap_or_else(|| "—".into()),
                            a.modal_temp_c
                                .map(|t| format!("{t:.1} °C"))
                                .unwrap_or_else(|| "—".into()),
                            a.mean_rms_noise_ppm
                                .map(|n| format!("{n:.3} ppm"))
                                .unwrap_or_else(|| "—".into()),
                        );
                        ui.label(
                            RichText::new(summary_txt)
                                .size(12.0)
                                .color(pal.text_secondary),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button(RichText::new("Open Deep Analyzer ->").strong())
                                .clicked()
                            {
                                open_idx = Some(i);
                            }
                        });
                    });

                    let raw_pts: Vec<[f64; 2]> = slot
                        .samples
                        .iter()
                        .map(|s| [s.elapsed_hours * x_scale, s.cal72_ppm])
                        .collect();
                    let max_x = raw_pts.last().map(|p| p[0]).unwrap_or(0.0);

                    Plot::new(format!("cal72_unit_card_plot_{i}"))
                        .height(86.0)
                        .show_background(false)
                        .show_grid([true, true])
                        .grid_spacing(18.0..=38.0)
                        .y_axis_min_width(52.0)
                        .link_cursor(time_link, [true, false])
                        .link_axis(time_link, [true, false])
                        .x_axis_label(x_lbl)
                        .y_axis_label("Δ ppm")
                        .show(ui, |plot_ui| {
                            plot_ui.hline(
                                HLine::new(0.0)
                                    .color(pal.border_strong)
                                    .style(LineStyle::Dashed { length: 4.0 }),
                            );
                            let max_abs_y =
                                raw_pts.iter().map(|p| p[1].abs()).fold(0.0_f64, f64::max);
                            // Draw the SN18A cone only when unit excursion approaches >= 25% of the limit
                            // so sub-0.1 ppm reference-grade units keep full vertical resolution!
                            let max_d = if app.cal72_plot_x_days {
                                max_x
                            } else {
                                max_x / 24.0
                            };
                            let bound = SN18A_MAX_DRIFT_PPM_PER_DAY * max_d;
                            if app.cal72_show_sn18a_cone && max_x > 0.0 && max_abs_y >= 0.25 * bound
                            {
                                plot_ui.polygon(
                                    Polygon::new(PlotPoints::from(vec![
                                        [0.0, 0.0],
                                        [max_x, bound],
                                        [max_x, -bound],
                                    ]))
                                    .fill_color(pal.bad.gamma_multiply(0.07))
                                    .stroke(egui::Stroke::NONE),
                                );
                                plot_ui.line(
                                    Line::new(vec![[0.0, 0.0], [max_x, bound]])
                                        .color(pal.bad.gamma_multiply(0.75))
                                        .width(1.1_f32)
                                        .style(LineStyle::Dotted { spacing: 5.0 }),
                                );
                                plot_ui.line(
                                    Line::new(vec![[0.0, 0.0], [max_x, -bound]])
                                        .color(pal.bad.gamma_multiply(0.75))
                                        .width(1.1_f32)
                                        .style(LineStyle::Dotted { spacing: 5.0 }),
                                );
                            }
                            if !raw_pts.is_empty() {
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(&raw_pts, 300))
                                        .color(col.gamma_multiply(0.65))
                                        .width(1.6_f32),
                                );
                                if raw_pts.len() <= 100 {
                                    plot_ui.points(Points::new(raw_pts).color(col).radius(2.8_f32));
                                }
                            }
                            if app.cal72_show_temp_decoupled && a.temp_compensated_trace.len() >= 2
                            {
                                let comp_pts: Vec<[f64; 2]> = a
                                    .temp_compensated_trace
                                    .iter()
                                    .map(|&(eh, cp)| [eh * x_scale, cp])
                                    .collect();
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(&comp_pts, 300))
                                        .color(col)
                                        .width(2.0_f32)
                                        .style(LineStyle::Dashed { length: 6.0 }),
                                );
                            }
                        });
                });
            ui.add_space(5.0);
        }

        if let Some(di) = open_idx {
            app.open_deep_analyzer(di);
        }
    }

    fn show_tables_and_projections_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut app.cal72_table_subtab,
                    0,
                    "1. Unit Health & SN18A Summary",
                );
                ui.selectable_value(
                    &mut app.cal72_table_subtab,
                    1,
                    "2. Tempco Projections & Windows",
                );
                ui.selectable_value(&mut app.cal72_table_subtab, 2, "3. Findings & CSV Log");

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(RichText::new("Open Deep Analyzer ->").strong())
                        .on_hover_text(
                            "Open the per-unit Deep Stability & U180 Analyzer for the selected Focus Unit",
                        )
                        .clicked()
                    {
                        let idx = app.cal72_selected_slot_idx;
                        app.open_deep_analyzer(idx);
                    }
                    let cur_name = app
                        .cal72_slots
                        .get(app.cal72_selected_slot_idx)
                        .map(|s| s.label.clone())
                        .unwrap_or_default();
                    egui::ComboBox::from_id_salt("cal72_focus_unit")
                        .selected_text(format!("Focus: {cur_name}"))
                        .width(195.0)
                        .show_ui(ui, |ui| {
                            for (i, s) in app.cal72_slots.iter().enumerate() {
                                ui.selectable_value(&mut app.cal72_selected_slot_idx, i, &s.label);
                            }
                        });
                });
            });

            ui.add_space(8.0);
            match app.cal72_table_subtab {
                0 => Self::show_summary_matrix(app, ui, pal),
                1 => Self::show_tempco_projections(app, ui, pal),
                _ => Self::show_findings_and_raw_log(app, ui, pal),
            }
        });
    }

    fn show_summary_matrix(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.label(
            RichText::new(
                "Click any unit row to inspect its modal temperature projections, rolling window fits, and CSV log. Service Note 3458A-18A fail limit: ±0.43 ppm/day.",
            )
            .size(12.5)
            .color(pal.text_muted),
        );
        ui.add_space(4.0);

        let mut clicked_slot: Option<usize> = None;
        let mut open_deep_slot: Option<usize> = None;
        let row_cnt = app.cal72_slots.len();

        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(142.0))
            .column(Column::initial(114.0))
            .column(Column::initial(64.0))
            .column(Column::initial(96.0))
            .column(Column::initial(74.0))
            .column(Column::initial(80.0))
            .column(Column::initial(104.0))
            .column(Column::initial(100.0))
            .column(Column::initial(68.0))
            .column(Column::initial(76.0))
            .column(Column::initial(88.0))
            .column(Column::remainder().at_least(86.0))
            .header(26.0, |mut h| {
                for title in [
                    "3458A Unit",
                    "U180 Verdict",
                    "Span",
                    "Latest CAL? 72",
                    "Net Δ",
                    "SN18A Raw",
                    "Temp-Comp U180",
                    "Tempco (R²)",
                    "Modal T",
                    "10V Noise",
                    "NPLC / Errs",
                    "Deep Dive",
                ] {
                    h.col(|ui| {
                        ui.label(RichText::new(title).strong().color(pal.text_secondary));
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, row_cnt, |mut row| {
                    let i = row.index();
                    row.set_selected(app.cal72_selected_slot_idx == i);
                    let slot = &app.cal72_slots[i];
                    let a: &Cal72SlotAnalysis = &slot.analysis;
                    let swatch = Self::slot_color(i, pal.is_dark);

                    row.col(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, swatch);
                        ui.label(RichText::new(&slot.label).strong());
                    });
                    row.col(|ui| {
                        let (fg, bg) = Self::verdict_colors(a.verdict, pal);
                        draw_pill(ui, a.verdict.badge_text(), fg, bg);
                    });
                    row.col(|ui| {
                        ui.monospace(format!("{:.1}d ({})", a.elapsed_days, a.sample_count));
                    });
                    row.col(|ui| {
                        ui.monospace(
                            a.latest_cal72
                                .map(|v| format!("{v:.8}"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        ui.monospace(
                            a.net_delta_ppm
                                .map(|v| format!("{v:+.3} ppm"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        ui.monospace(
                            a.sn18a_endpoint_ppm_per_day
                                .map(|v| format!("{v:+.3}/d"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        if let Some(alpha) = a.temp_decoupled_ppm_per_day {
                            let col = if alpha.abs() > SN18A_MAX_DRIFT_PPM_PER_DAY {
                                pal.bad
                            } else if alpha.abs() > 0.20 {
                                pal.weak
                            } else {
                                pal.good
                            };
                            let txt = match a.alpha_ci95_ppm_per_day {
                                Some(ci) => format!("{alpha:+.3}±{ci:.2}"),
                                None => format!("{alpha:+.3}/d"),
                            };
                            ui.label(RichText::new(txt).monospace().strong().color(col));
                        } else {
                            ui.monospace("—");
                        }
                    });
                    row.col(|ui| {
                        if let Some(tc) = a.tempco_ppm_per_c {
                            let r2 = a.bivariate_r2.unwrap_or(0.0);
                            ui.monospace(format!("{tc:+.2}/°C ({r2:.2})"));
                        } else {
                            ui.monospace("—");
                        }
                    });
                    row.col(|ui| {
                        ui.monospace(
                            a.modal_temp_c
                                .map(|t| format!("{t:.1} °C"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        ui.monospace(
                            a.mean_rms_noise_ppm
                                .map(|n| format!("{n:.3} ppm"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        let lin = a
                            .latest_aperture_offset_ppm
                            .map(|v| format!("{v:+.2} ppm"))
                            .unwrap_or_else(|| "—".into());
                        if a.hardware_fault_count > 0 {
                            ui.label(
                                RichText::new(format!("{lin} • {} ERR!", a.hardware_fault_count))
                                    .monospace()
                                    .color(pal.bad),
                            );
                        } else {
                            ui.monospace(format!("{lin} • 0 err"));
                        }
                    });
                    row.col(|ui| {
                        if ui.small_button("Analyze ->").clicked() {
                            open_deep_slot = Some(i);
                        }
                    });

                    if row.response().clicked() {
                        clicked_slot = Some(i);
                    }
                });
            });

        if let Some(di) = open_deep_slot {
            app.open_deep_analyzer(di);
            return;
        }
        if let Some(sel) = clicked_slot {
            app.cal72_selected_slot_idx = sel;
        }

        if let Some(slot) = app.cal72_slots.get(app.cal72_selected_slot_idx) {
            if !slot.analysis.findings.is_empty() {
                ui.add_space(8.0);
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("{} — Diagnostic Summary:", slot.label)).strong(),
                        );
                        for f in &slot.analysis.findings {
                            ui.label(RichText::new(format!("• {f}")).size(13.0));
                        }
                    });
            }
        }
    }

    fn show_tempco_projections(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(slot) = app.cal72_slots.get(app.cal72_selected_slot_idx) else {
            return;
        };
        let a = &slot.analysis;

        ui.label(
            RichText::new(format!(
                "{} — Projected CAL? 72 across Most Common Operating Temperatures & Rolling Time Windows",
                slot.label
            ))
            .strong(),
        );
        ui.label(
            RichText::new(
                "Separates reversible thermal shift β·(T - T_modal) from secular U180 drift α·t_days so you know what CAL? 72 and tempco to expect at your lab's actual operating temperatures.",
            )
            .size(12.5)
            .color(pal.text_muted),
        );
        ui.add_space(6.0);

        ui.columns(2, |cols| {
            // Left Table: Projections at Most Common Temperatures in the Data + ACAL Guard Steps
            cols[0].label(RichText::new("Most Common TEMP? Values & +30-Day Projections").strong());
            cols[0].add_space(4.0);
            TableBuilder::new(&mut cols[0])
                .id_salt("cal72_proj_left")
                .striped(true)
                .resizable(true)
                .column(Column::initial(142.0))
                .column(Column::initial(72.0))
                .column(Column::initial(84.0))
                .column(Column::initial(92.0))
                .column(Column::initial(108.0))
                .column(Column::remainder())
                .header(24.0, |mut h| {
                    for col in [
                        "Operating Bin",
                        "Share",
                        "Obs. Mean",
                        "Δ vs Modal",
                        "Proj. CAL? 72",
                        "In +30 Days",
                    ] {
                        h.col(|ui| {
                            ui.label(
                                RichText::new(col)
                                    .size(12.0)
                                    .strong()
                                    .color(pal.text_secondary),
                            );
                        });
                    }
                })
                .body(|body| {
                    body.rows(24.0, a.temp_projections.len(), |mut row| {
                        let p = &a.temp_projections[row.index()];
                        row.col(|ui| {
                            ui.label(RichText::new(&p.bucket_label).size(12.5));
                        });
                        row.col(|ui| {
                            ui.monospace(
                                p.observed_share_pct
                                    .map(|s| format!("{s:.0}% ({})", p.observed_hits))
                                    .unwrap_or_else(|| "proj.".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(
                                p.empirical_mean_ppm
                                    .map(|m| format!("{m:+.2} ppm"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.2} ppm", p.thermal_offset_vs_modal_ppm));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:.8}", p.projected_cal72_now));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.2} ppm", p.projected_ppm_in_30d));
                        });
                    });
                });

            // Right Table: Tempco & Drift Evolution Over Time Windows
            cols[1]
                .label(RichText::new("Tempco & Drift Rate Evolution Over Time Windows").strong());
            cols[1].add_space(4.0);
            TableBuilder::new(&mut cols[1])
                .id_salt("cal72_proj_right")
                .striped(true)
                .resizable(true)
                .column(Column::initial(126.0))
                .column(Column::initial(64.0))
                .column(Column::initial(72.0))
                .column(Column::initial(92.0))
                .column(Column::initial(100.0))
                .column(Column::remainder())
                .header(24.0, |mut h| {
                    for col in [
                        "Time Window",
                        "Pts / ΔT",
                        "Modal T",
                        "Raw Drift",
                        "Temp-Comp α",
                        "Tempco β (R²)",
                    ] {
                        h.col(|ui| {
                            ui.label(
                                RichText::new(col)
                                    .size(12.0)
                                    .strong()
                                    .color(pal.text_secondary),
                            );
                        });
                    }
                })
                .body(|body| {
                    body.rows(24.0, a.window_summaries.len(), |mut row| {
                        let w = &a.window_summaries[row.index()];
                        row.col(|ui| {
                            ui.label(RichText::new(&w.window_label).size(12.5).strong());
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{}/{:.1}°", w.sample_count, w.temp_span_pp_c));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:.1} °C", w.modal_temp_c));
                        });
                        row.col(|ui| {
                            ui.monospace(
                                w.raw_drift_ppm_per_day
                                    .map(|v| format!("{v:+.3}/d"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(
                                w.temp_decoupled_ppm_per_day
                                    .map(|v| format!("{v:+.3}/d"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            if let Some(tc) = w.tempco_ppm_per_c {
                                ui.monospace(format!(
                                    "{tc:+.2}/°C ({:.2})",
                                    w.fit_r2.unwrap_or(0.0)
                                ));
                            } else {
                                ui.monospace("—");
                            }
                        });
                    });
                });
        });
    }

    fn show_findings_and_raw_log(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(slot) = app.cal72_slots.get(app.cal72_selected_slot_idx) else {
            return;
        };
        let csv_label = slot
            .csv_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| {
                format!(
                    "{}/{}_cal72.csv",
                    app.cal72_log_dir_text.trim(),
                    slot.slot_id
                )
            });

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} — Tracked CSV File:", slot.label)).strong());
            ui.monospace(&csv_label);
            ui.label(
                RichText::new(format!("({} rows, newest first)", slot.samples.len()))
                    .color(pal.text_muted),
            );
        });
        ui.add_space(6.0);

        let n = slot.samples.len();
        TableBuilder::new(ui)
            .id_salt("cal72_raw_csv_tbl")
            .striped(true)
            .resizable(true)
            .max_scroll_height(220.0)
            .column(Column::initial(155.0))
            .column(Column::initial(68.0))
            .column(Column::initial(84.0))
            .column(Column::initial(68.0))
            .column(Column::initial(114.0))
            .column(Column::initial(84.0))
            .column(Column::initial(104.0))
            .column(Column::initial(98.0))
            .column(Column::initial(82.0))
            .column(Column::initial(88.0))
            .column(Column::remainder())
            .header(24.0, |mut h| {
                for col in [
                    "UTC Timestamp",
                    "Hours",
                    "Event",
                    "TEMP?",
                    "CAL? 72",
                    "Δ (ppm)",
                    "CAL? 1,1 (40kΩ)",
                    "CAL? 2,1 (7V)",
                    "Noise RMS",
                    "NPLC 1-100",
                    "Errors",
                ] {
                    h.col(|ui| {
                        ui.label(
                            RichText::new(col)
                                .size(12.0)
                                .strong()
                                .color(pal.text_secondary),
                        );
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, n, |mut row| {
                    let s = &slot.samples[n - 1 - row.index()];
                    row.col(|ui| {
                        ui.monospace(s.timestamp_utc.format("%Y-%m-%d %H:%M:%S").to_string());
                    });
                    row.col(|ui| {
                        ui.monospace(format!("{:.2}", s.elapsed_hours));
                    });
                    row.col(|ui| {
                        ui.monospace(&s.event_kind);
                    });
                    row.col(|ui| {
                        ui.monospace(format!("{:.2} °C", s.temp_c));
                    });
                    row.col(|ui| {
                        ui.monospace(format!("{:.8}", s.cal72));
                    });
                    row.col(|ui| {
                        ui.monospace(format!("{:+.3}", s.cal72_ppm));
                    });
                    row.col(|ui| {
                        ui.monospace(
                            s.cal_40k_ohm
                                .map(|v| format!("{v:.4}"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        ui.monospace(
                            s.cal_7v_ref
                                .map(|v| format!("{v:.6}"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        ui.monospace(
                            s.rms_noise_ppm
                                .map(|v| format!("{v:.3}"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        ui.monospace(
                            s.nplc1_vs_100_ppm
                                .map(|v| format!("{v:+.3}"))
                                .unwrap_or_else(|| "—".into()),
                        );
                    });
                    row.col(|ui| {
                        if s.err_codes.is_empty() {
                            ui.monospace("OK");
                        } else {
                            ui.label(RichText::new(&s.err_codes).monospace().color(pal.bad));
                        }
                    });
                });
            });
    }
}
