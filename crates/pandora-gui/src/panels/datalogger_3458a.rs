//! HP/Agilent/Keysight 3458A Parallel Multi-Meter Datalogger Workspace (`Pandora-3458A`):
//! - Per-meter unique configuration (Function, human-readable Range/AUTO, NPLC, OCOMP, Delay,
//!   Input Impedance 10M/HiZ, ACV Mode SYNC/Random/Analog, Aperture, and ACBAND start/stop Hz).
//! - Parallel timed sampling (`START Datalog` / `STOP Datalog`) with automatic pause/resume &
//!   reconfiguration whenever a scheduled `ACAL` cycle is due.
//! - Live Time-Series + GUM Type A Distribution charts matching `Pandora-57xx` / `Pandora-Datron`.
//! - Individual per-meter + combined summary PDF, Sandia Suncal, and CSV report exports.

use crate::app::Cal5700App;
use crate::theme::{
    bounded_dynamic_y_axis_formatter, bounded_dynamic_y_grid_spacer, card_frame,
    configure_time_axis_plot, draw_pill, draw_plot_reset_zoom_button, interactive_plot,
    with_subtle_plot_grid, Palette,
};
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{
    AxisHints, Bar, BarChart, HLine, HPlacement, Legend, Line, LineStyle, MarkerShape, PlotBounds,
    PlotPoints, Points, Polygon, VLine,
};
use pandora_analysis::export_datalog_suncal_reports;
use pandora_core::{
    compute_datalog_stats, compute_datalog_tempco, datalog_line_segments, datalog_ppm_deviation,
    effective_datalog_range, export_datalog_csv, signal_supports_relative_ppm, DatalogAcvMode,
    DatalogFunction, DatalogInputImpedance, DatalogMeterConfig, DatalogSample,
    DatalogSessionConfig, DatalogSummaryChartBounds, EngineCommand,
};
use pandora_reporting::export_datalog_pdf_reports_with_bounds;
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};

const METER_COLORS: [Color32; 8] = [
    Color32::from_rgb(56, 189, 248),  // Sky Blue
    Color32::from_rgb(248, 113, 113), // Coral Red
    Color32::from_rgb(74, 222, 128),  // Emerald
    Color32::from_rgb(251, 191, 36),  // Amber
    Color32::from_rgb(192, 132, 252), // Violet
    Color32::from_rgb(45, 212, 191),  // Teal
    Color32::from_rgb(244, 114, 182), // Pink
    Color32::from_rgb(148, 163, 184), // Slate
];

fn fmt_ppm_bracket_ui(ppm: Option<f64>) -> String {
    match ppm {
        Some(p) => format!("[{p:.3} ppm]"),
        None => "[—]".to_string(),
    }
}

fn fmt_signed_ppm_bracket_ui(ppm: Option<f64>) -> String {
    match ppm {
        Some(p) => format!("[{p:+.3} ppm]"),
        None => "[—]".to_string(),
    }
}

/// Draws a draggable bottom resize bar for a chart pane so the user can smoothly enlarge or shrink it.
fn chart_resize_handle(
    ui: &mut egui::Ui,
    id_salt: &str,
    height: &mut f32,
    min_h: f32,
    max_h: f32,
    pal: &Palette,
) {
    crate::theme::chart_resize_handle(ui, id_salt, height, min_h, max_h, pal);
}

/// Persistent UI state for the `Pandora-3458A` Datalogger workspace.
pub struct Datalogger3458aState {
    pub running: bool,
    pub paused_for_acal: bool,
    pub status: String,
    pub sample_interval_secs: f64,
    pub samples_to_settle: pandora_core::SamplesToSettleConfig,
    pub meter_configs: Vec<DatalogMeterConfig>,
    pub samples_by_slot: BTreeMap<String, Vec<DatalogSample>>,
    pub selected_chart_slot: usize,
    /// Collapsible state of the Per-Meter Datalogger Configuration pane.
    pub config_pane_expanded: bool,
    /// Resizable chart pane heights (pixels).
    pub summary_chart_height: f32,
    pub detail_chart_height: f32,
    pub env_chart_height: f32,
    /// Manual axis scale controls for the Combined All-Meters Summary Chart.
    pub summary_force_y: bool,
    pub summary_y_min: f64,
    pub summary_y_max: f64,
    pub summary_force_x: bool,
    pub summary_x_min: f64,
    pub summary_x_max: f64,
    pub export_busy: bool,
    pub export_status: Option<(bool, String)>,
    pub export_tx: Sender<(bool, String)>,
    pub export_rx: Receiver<(bool, String)>,
}

impl Default for Datalogger3458aState {
    fn default() -> Self {
        let (export_tx, export_rx) = channel();
        Self {
            running: false,
            paused_for_acal: false,
            status: "Idle — configure meters and click START Datalog".to_string(),
            sample_interval_secs: 2.0,
            samples_to_settle: pandora_core::SamplesToSettleConfig::default(),
            meter_configs: Vec::new(),
            samples_by_slot: BTreeMap::new(),
            selected_chart_slot: 0,
            config_pane_expanded: true,
            summary_chart_height: 300.0,
            detail_chart_height: 300.0,
            env_chart_height: 240.0,
            summary_force_y: false,
            summary_y_min: 0.0,
            summary_y_max: 10.0,
            summary_force_x: false,
            summary_x_min: 0.0,
            summary_x_max: 60.0,
            export_busy: false,
            export_status: None,
            export_tx,
            export_rx,
        }
    }
}

impl Datalogger3458aState {
    pub fn summary_bounds_override(
        &self,
        time_axis_mode: pandora_core::GraphTimeAxisMode,
        origin_unix_secs: f64,
    ) -> Option<DatalogSummaryChartBounds> {
        let (x_min, x_max) = if self.summary_force_x {
            match time_axis_mode {
                pandora_core::GraphTimeAxisMode::Timestamp => (
                    Some(origin_unix_secs + self.summary_x_min),
                    Some(origin_unix_secs + self.summary_x_max),
                ),
                pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                    (Some(self.summary_x_min), Some(self.summary_x_max))
                }
            }
        } else {
            (None, None)
        };
        Some(DatalogSummaryChartBounds {
            x_min,
            x_max,
            y_min: self.summary_force_y.then_some(self.summary_y_min),
            y_max: self.summary_force_y.then_some(self.summary_y_max),
            time_axis_mode,
        })
    }
}

pub struct Datalogger3458aPanel;

impl Datalogger3458aPanel {
    /// Synchronizes `app.datalogger_3458a.meter_configs` with `app.cal72_slots` while preserving
    /// every per-meter parameter the operator has already configured.
    pub fn sync_slots(app: &mut Cal5700App) {
        let mut existing: BTreeMap<String, DatalogMeterConfig> = app
            .datalogger_3458a
            .meter_configs
            .drain(..)
            .map(|c| (c.slot_id.clone(), c))
            .collect();

        let mut synced = Vec::with_capacity(app.cal72_slots.len());
        for s in &app.cal72_slots {
            let ep = s.ep_form.to_endpoint();
            let mut cfg = existing.remove(&s.slot_id).unwrap_or_else(|| {
                DatalogMeterConfig::default_for_slot(&s.slot_id, &s.label, ep.clone(), s.enabled)
            });
            cfg.label = s.label.clone();
            cfg.endpoint = ep;
            synced.push(cfg);
        }
        app.datalogger_3458a.meter_configs = synced;
        if app.datalogger_3458a.selected_chart_slot >= app.datalogger_3458a.meter_configs.len() {
            app.datalogger_3458a.selected_chart_slot = 0;
        }
    }

    fn poll_export_worker(app: &mut Cal5700App) {
        while let Ok((ok, msg)) = app.datalogger_3458a.export_rx.try_recv() {
            app.datalogger_3458a.export_busy = false;
            app.datalogger_3458a.export_status = Some((ok, msg));
        }
    }

    fn collect_export_payload(app: &Cal5700App) -> Vec<(DatalogMeterConfig, Vec<DatalogSample>)> {
        app.datalogger_3458a
            .meter_configs
            .iter()
            .filter(|m| m.enabled)
            .filter_map(|m| {
                let samples = app
                    .datalogger_3458a
                    .samples_by_slot
                    .get(&m.slot_id)
                    .cloned()
                    .unwrap_or_default();
                (!samples.is_empty()).then_some((m.clone(), samples))
            })
            .collect()
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Self::sync_slots(app);
        Self::poll_export_worker(app);

        let running = app.datalogger_3458a.running;
        let paused_acal = app.datalogger_3458a.paused_for_acal;
        let export_busy = app.datalogger_3458a.export_busy;
        let total_samples: usize = app
            .datalogger_3458a
            .samples_by_slot
            .values()
            .map(Vec::len)
            .sum();

        // 1. Top Control & Export Card
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Datalogger — Parallel Multi-Meter HP 3458A Sampling")
                        .size(16.0)
                        .strong()
                        .color(pal.text_primary),
                );
                if paused_acal {
                    draw_pill(ui, "PAUSED FOR ACAL", Color32::WHITE, pal.weak);
                } else if running {
                    draw_pill(ui, "DATALOGGING", Color32::WHITE, pal.good);
                } else {
                    draw_pill(ui, "IDLE", Color32::from_rgb(20, 20, 20), pal.border);
                }
            });
            ui.label(
                RichText::new(
                    "Configure each active 3458A with its own function, range, NPLC/aperture, OCOMP, delay, input impedance, and ACV mode/bandwidth. Triggers all active meters in parallel, captures LAN THP environmental data (when enabled), and automatically pauses/resumes around scheduled ACAL cycles.",
                )
                .size(12.0)
                .color(pal.text_muted),
            );
            ui.add_space(8.0);

            ui.horizontal_wrapped(|ui| {
                let any_enabled = app
                    .datalogger_3458a
                    .meter_configs
                    .iter()
                    .any(|m| m.enabled);
                let preview_cfg = DatalogSessionConfig {
                    sample_interval_secs: app.datalogger_3458a.sample_interval_secs,
                    io_timeout_secs: app.cal72_io_timeout_secs.max(3),
                    thp_sensor: app.cal72_thp_sensor.clone(),
                    meters: app.datalogger_3458a.meter_configs.clone(),
                    samples_to_settle: app.datalogger_3458a.samples_to_settle,
                };
                let datalog_conflicts = preview_cfg.duplicate_endpoint_conflicts();
                let has_datalog_conflict = !datalog_conflicts.is_empty();
                let start_btn = egui::Button::new(
                    RichText::new("START Datalog")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(if !running && any_enabled && !has_datalog_conflict {
                    pal.good
                } else {
                    pal.border
                });
                if ui
                    .add_enabled(!running && any_enabled && !has_datalog_conflict, start_btn)
                    .on_disabled_hover_text(if has_datalog_conflict {
                        "Resolve duplicate 3458A meter endpoints before starting datalogging"
                    } else {
                        "Enable at least one 3458A meter to start datalogging"
                    })
                    .clicked()
                {
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::StartDatalogger { config: preview_cfg });
                }
                if has_datalog_conflict {
                    for c in &datalog_conflicts {
                        ui.label(
                            RichText::new(&c.message)
                                .size(12.0)
                                .strong()
                                .color(pal.hv_danger),
                        );
                    }
                }

                let stop_btn = egui::Button::new(
                    RichText::new("STOP Datalog")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(if running { pal.hv_danger } else { pal.border });
                if ui.add_enabled(running, stop_btn).clicked() {
                    let _ = app.channels.cmd_tx.send(EngineCommand::StopDatalogger);
                }

                if ui
                    .add_enabled(!running && total_samples > 0, egui::Button::new("Clear Data"))
                    .clicked()
                {
                    app.datalogger_3458a.samples_by_slot.clear();
                    app.datalogger_3458a.export_status = None;
                }

                ui.separator();
                ui.label("Interval:");
                ui.add_enabled(
                    !running,
                    egui::DragValue::new(&mut app.datalogger_3458a.sample_interval_secs)
                        .speed(0.1)
                        .range(0.2..=3600.0)
                        .fixed_decimals(1)
                        .suffix(" s"),
                );
                ui.separator();
                crate::theme::show_samples_to_settle_controls(
                    ui,
                    &mut app.datalogger_3458a.samples_to_settle,
                    !running,
                );

                ui.separator();
                let can_export = !export_busy && total_samples > 0;
                if ui
                    .add_enabled(
                        can_export,
                        egui::Button::new(RichText::new("Export RAW data").strong()),
                    )
                    .on_hover_text(
                        "Export ALL captured raw datalogger samples across all active meters to a portable .raw.json file",
                    )
                    .clicked()
                {
                    let all_samples: Vec<DatalogSample> = app
                        .datalogger_3458a
                        .samples_by_slot
                        .values()
                        .flat_map(|v| v.iter().cloned())
                        .collect();
                    let out_dir = pandora_transport::resolve_app_path(&app.config.output_dir);
                    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                    let def_name = format!("3458a_datalogger_raw_{ts}.raw.json");
                    let chosen = match crate::file_dialog::pick_save_dataset_json(
                        Some(&out_dir),
                        &def_name,
                    ) {
                        crate::file_dialog::DialogOutcome::Selected(p) => Some(p),
                        crate::file_dialog::DialogOutcome::FallbackModalNeeded => {
                            Some(out_dir.join(&def_name))
                        }
                        crate::file_dialog::DialogOutcome::Cancelled => None,
                    };
                    if let Some(path) = chosen {
                        let raw_file = pandora_core::PandoraRawDataFile::new(
                            "Pandora-3458A",
                            pandora_core::PandoraRawDataPayload::Datalogger3458a {
                                samples: all_samples,
                            },
                        );
                        let n_raw = raw_file.total_raw_samples;
                        match pandora_core::save_raw_data_file(&path, &raw_file) {
                            Ok(written) => {
                                app.datalogger_3458a.export_status = Some((
                                    true,
                                    format!("Exported RAW data ({n_raw} samples) -> {}", written.display()),
                                ));
                            }
                            Err(e) => {
                                app.datalogger_3458a.export_status =
                                    Some((false, format!("RAW data export failed: {e}")));
                            }
                        }
                    }
                }
                if ui
                    .add_enabled(
                        !running && !export_busy,
                        egui::Button::new(RichText::new("Import RAW data").strong()),
                    )
                    .on_hover_text(
                        "Import a Pandora-3458A Datalogger .raw.json file containing all captured raw samples",
                    )
                    .clicked()
                {
                    let out_dir = pandora_transport::resolve_app_path(&app.config.output_dir);
                    if let crate::file_dialog::DialogOutcome::Selected(path) =
                        crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                    {
                        match pandora_core::load_raw_data_file(&path) {
                            Ok(raw_file) => match raw_file.payload {
                                pandora_core::PandoraRawDataPayload::Datalogger3458a { samples } => {
                                    let n_raw = samples.len();
                                    app.datalogger_3458a.samples_by_slot.clear();
                                    for s in samples {
                                        app.datalogger_3458a
                                            .samples_by_slot
                                            .entry(s.slot_id.clone())
                                            .or_default()
                                            .push(s);
                                    }
                                    app.datalogger_3458a.export_status = Some((
                                        true,
                                        format!("Imported RAW data ({n_raw} samples) <- {}", path.display()),
                                    ));
                                }
                                _ => {
                                    app.datalogger_3458a.export_status = Some((
                                        false,
                                        "Selected RAW file is not a 3458A Datalogger dataset."
                                            .to_string(),
                                    ));
                                }
                            },
                            Err(e) => {
                                app.datalogger_3458a.export_status =
                                    Some((false, format!("RAW data import failed: {e}")));
                            }
                        }
                    }
                }
                if ui
                    .add_enabled(
                        can_export,
                        egui::Button::new(RichText::new("Export PDF (Indiv + Combined)").strong()),
                    )
                    .on_hover_text(
                        "Exports individual vector PDF report per active meter plus a combined multi-meter summary PDF",
                    )
                    .clicked()
                {
                    let payload = Self::collect_export_payload(app);
                    let origin_unix = payload
                        .iter()
                        .flat_map(|(_, s)| s.first())
                        .map(|s| {
                            pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                                - s.elapsed_secs.max(0.0)
                        })
                        .fold(f64::INFINITY, f64::min);
                    let origin_unix = if origin_unix.is_finite() {
                        origin_unix
                    } else {
                        pandora_core::datetime_to_unix_secs(chrono::Utc::now())
                    };
                    let bounds = app
                        .datalogger_3458a
                        .summary_bounds_override(app.graph_time_axis_mode, origin_unix);
                    let dir = std::path::PathBuf::from(app.cal72_log_dir_text.trim());
                    let tx = app.datalogger_3458a.export_tx.clone();
                    app.datalogger_3458a.export_busy = true;
                    app.datalogger_3458a.export_status =
                        Some((true, "Generating Datalogger PDF reports...".to_string()));
                    std::thread::spawn(move || {
                        let res = export_datalog_pdf_reports_with_bounds(&dir, &payload, bounds);
                        let msg = match res {
                            Ok(b) => (
                                true,
                                format!(
                                    "Saved {} individual PDF(s) + combined summary -> {}",
                                    b.individual_pdfs.len(),
                                    b.combined_pdf.display()
                                ),
                            ),
                            Err(e) => (false, format!("PDF export failed: {e}")),
                        };
                        let _ = tx.send(msg);
                    });
                }

                if ui
                    .add_enabled(
                        can_export,
                        egui::Button::new(
                            RichText::new("Export Suncal (Indiv + Combined)").strong(),
                        ),
                    )
                    .on_hover_text(
                        "Exports individual Sandia Suncal .yaml + .html results per active meter and combined summary (invokes host suncalf when installed)",
                    )
                    .clicked()
                {
                    let payload = Self::collect_export_payload(app);
                    let dir = std::path::PathBuf::from(app.cal72_log_dir_text.trim());
                    let tx = app.datalogger_3458a.export_tx.clone();
                    app.datalogger_3458a.export_busy = true;
                    app.datalogger_3458a.export_status = Some((
                        true,
                        "Generating Sandia Suncal YAML & HTML results...".to_string(),
                    ));
                    std::thread::spawn(move || {
                        let res = export_datalog_suncal_reports(&dir, &payload);
                        let msg = match res {
                            Ok(b) => (
                                true,
                                format!(
                                    "Saved {} YAML(s) + {} HTML result(s) ({} host suncalf) -> {}",
                                    b.individual_yamls.len() + 1,
                                    b.html_reports.len(),
                                    b.host_reports.len(),
                                    b.combined_yaml.with_extension("html").display()
                                ),
                            ),
                            Err(e) => (false, format!("Suncal export failed: {e}")),
                        };
                        let _ = tx.send(msg);
                    });
                }

                if ui
                    .add_enabled(can_export, egui::Button::new("Export CSV"))
                    .clicked()
                {
                    let payload = Self::collect_export_payload(app);
                    let dir = std::path::PathBuf::from(app.cal72_log_dir_text.trim());
                    match export_datalog_csv(&dir, &payload) {
                        Ok(paths) => {
                            app.datalogger_3458a.export_status = Some((
                                true,
                                format!(
                                    "Exported {} CSV file(s) -> {}",
                                    paths.len(),
                                    dir.display()
                                ),
                            ));
                        }
                        Err(e) => {
                            app.datalogger_3458a.export_status =
                                Some((false, format!("CSV export failed: {e}")));
                        }
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Status: {}", app.datalogger_3458a.status))
                        .size(12.0)
                        .color(pal.text_secondary),
                );
                if app.cal72_thp_sensor.enabled {
                    draw_pill(ui, "THP SENSOR ACTIVE", Color32::WHITE, pal.accent);
                }
            });
            if let Some((ok, ref msg)) = app.datalogger_3458a.export_status {
                ui.add_space(3.0);
                ui.label(
                    RichText::new(msg)
                        .size(11.8)
                        .color(if ok { pal.good } else { pal.bad })
                        .strong(),
                );
            }
        });

        ui.add_space(8.0);

        // 2. Per-Meter Configuration Card (Collapsible via Hide/Show button)
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let enabled_count = app
                .datalogger_3458a
                .meter_configs
                .iter()
                .filter(|m| m.enabled)
                .count();
            let total_count = app.datalogger_3458a.meter_configs.len();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Per-Meter Datalogger Configuration")
                        .size(14.0)
                        .strong(),
                );
                let toggle_lbl = if app.datalogger_3458a.config_pane_expanded {
                    "Hide"
                } else {
                    "Show"
                };
                if ui.button(toggle_lbl).clicked() {
                    app.datalogger_3458a.config_pane_expanded =
                        !app.datalogger_3458a.config_pane_expanded;
                }
                ui.label(
                    RichText::new(format!("({enabled_count}/{total_count} meters enabled)"))
                        .size(11.5)
                        .color(pal.text_muted),
                );
            });
            if !app.datalogger_3458a.config_pane_expanded {
                return;
            }
            if app.datalogger_3458a.meter_configs.is_empty() {
                ui.label("No 3458A meters configured in 'Meters & Schedule'.");
            } else {
                ui.add_space(6.0);
                for (idx, m) in app.datalogger_3458a.meter_configs.iter_mut().enumerate() {
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add_enabled_ui(!running, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut m.enabled, RichText::new(&m.label).strong());
                                    ui.label(
                                        RichText::new(format!("[{}]", m.endpoint.bus_summary()))
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                    ui.separator();

                                    // Function selector
                                    ui.label("Func:");
                                    let prev_fn = m.function;
                                    crate::theme::combo_box(format!("dl_fn_{idx}"))
                                        .selected_text(m.function.short_label())
                                        .width(92.0)
                                        .show_ui(ui, |ui| {
                                            for &f in DatalogFunction::ALL {
                                                ui.selectable_value(&mut m.function, f, f.label());
                                            }
                                        });
                                    if m.function != prev_fn {
                                        m.range = None;
                                    }

                                    // Human-readable Range selector (AUTO or fixed)
                                    ui.label("Range:");
                                    let cur_range_lbl = m.function.format_range(m.range);
                                    crate::theme::combo_box(format!("dl_rng_{idx}"))
                                        .selected_text(cur_range_lbl)
                                        .width(86.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut m.range, None, "AUTO");
                                            for &(fs, lbl) in m.function.available_ranges() {
                                                ui.selectable_value(
                                                    &mut m.range,
                                                    Some(fs),
                                                    lbl,
                                                );
                                            }
                                        });

                                    // NPLC (floating point)
                                    ui.label("NPLC:");
                                    ui.add(
                                        egui::DragValue::new(&mut m.nplc)
                                            .speed(0.5)
                                            .range(0.0001..=1000.0)
                                            .fixed_decimals(3),
                                    );

                                    // Aperture (floating point, 0 = use NPLC)
                                    ui.label("Aperture:");
                                    ui.add(
                                        egui::DragValue::new(&mut m.aperture_secs)
                                            .speed(0.001)
                                            .range(0.0..=1.0)
                                            .fixed_decimals(4)
                                            .suffix(" s"),
                                    )
                                    .on_hover_text(
                                        "0.0000 s uses NPLC; > 0 sends APER <seconds> instead of NPLC",
                                    );
                                });

                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    // OCOMP ON/OFF
                                    let ocomp_lbl =
                                        if m.ocomp { "OCOMP: ON" } else { "OCOMP: OFF" };
                                    if ui.button(ocomp_lbl).clicked() {
                                        m.ocomp = !m.ocomp;
                                    }

                                    // Delay ON/OFF + seconds
                                    let delay_lbl = if m.delay_on {
                                        "Delay: ON"
                                    } else {
                                        "Delay: OFF"
                                    };
                                    if ui.button(delay_lbl).clicked() {
                                        m.delay_on = !m.delay_on;
                                    }
                                    if m.delay_on {
                                        ui.add(
                                            egui::DragValue::new(&mut m.delay_secs)
                                                .speed(0.05)
                                                .range(0.0..=600.0)
                                                .fixed_decimals(2)
                                                .suffix(" s"),
                                        );
                                    }

                                    // Input Impedance (10M or HiZ)
                                    ui.label("Input Z:");
                                    let z_lbl = m.input_impedance.short_label();
                                    if ui
                                        .button(z_lbl)
                                        .on_hover_text("Toggle between HiZ (FIXEDZ OFF) and 10 MΩ (FIXEDZ ON)")
                                        .clicked()
                                    {
                                        m.input_impedance = match m.input_impedance {
                                            DatalogInputImpedance::HiZ => {
                                                DatalogInputImpedance::Fixed10M
                                            }
                                            DatalogInputImpedance::Fixed10M => {
                                                DatalogInputImpedance::HiZ
                                            }
                                        };
                                    }

                                    // ACV Mode (SYNC, Random, Analog)
                                    ui.label("ACV Mode:");
                                    crate::theme::combo_box(format!("dl_acv_{idx}"))
                                        .selected_text(m.acv_mode.hpl_arg())
                                        .width(74.0)
                                        .show_ui(ui, |ui| {
                                            for &mode in DatalogAcvMode::ALL {
                                                ui.selectable_value(
                                                    &mut m.acv_mode,
                                                    mode,
                                                    mode.label(),
                                                );
                                            }
                                        });

                                    // ACBAND start / stop frequency
                                    ui.label("ACBAND:");
                                    ui.add(
                                        egui::DragValue::new(&mut m.acband_low_hz)
                                            .speed(10.0)
                                            .range(1.0..=10_000_000.0)
                                            .fixed_decimals(0)
                                            .suffix(" Hz"),
                                    );
                                    ui.label("..");
                                    ui.add(
                                        egui::DragValue::new(&mut m.acband_high_hz)
                                            .speed(1000.0)
                                            .range(1.0..=10_000_000.0)
                                            .fixed_decimals(0)
                                            .suffix(" Hz"),
                                    );
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            }
        });

        ui.add_space(8.0);

        // 3. Combined All-Meters Summary Chart (Global Min/Max + Manual X/Y Scale Controls)
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut auto_t_min = f64::INFINITY;
            let mut auto_t_max = f64::NEG_INFINITY;
            let mut auto_y_min = f64::INFINITY;
            let mut auto_y_max = f64::NEG_INFINITY;
            let mut first_four_global = Vec::new();
            let mut active_series: Vec<(usize, DatalogMeterConfig, Vec<DatalogSample>)> =
                Vec::new();
            for (idx, cfg) in app.datalogger_3458a.meter_configs.iter().enumerate() {
                if !cfg.enabled {
                    continue;
                }
                let samples = app
                    .datalogger_3458a
                    .samples_by_slot
                    .get(&cfg.slot_id)
                    .cloned()
                    .unwrap_or_default();
                for s in &samples {
                    if s.elapsed_secs.is_finite() && s.value.is_finite() {
                        auto_t_min = auto_t_min.min(s.elapsed_secs);
                        auto_t_max = auto_t_max.max(s.elapsed_secs);
                        auto_y_min = auto_y_min.min(s.value);
                        auto_y_max = auto_y_max.max(s.value);
                    }
                }
                if first_four_global.is_empty() && !samples.is_empty() {
                    first_four_global.extend(
                        samples
                            .iter()
                            .map(|s| s.value)
                            .filter(|v| v.is_finite())
                            .take(4),
                    );
                }
                if !samples.is_empty() {
                    active_series.push((idx, cfg.clone(), samples));
                }
            }

            let has_global = auto_t_min.is_finite() && auto_y_min.is_finite();
            let global_baseline = if first_four_global.is_empty() {
                0.0
            } else {
                first_four_global.sort_by(|a, b| a.total_cmp(b));
                let n = first_four_global.len();
                if n % 2 == 1 {
                    first_four_global[n / 2]
                } else {
                    0.5 * (first_four_global[n / 2 - 1] + first_four_global[n / 2])
                }
            };

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Combined All-Meters Summary Chart")
                        .size(14.0)
                        .strong()
                        .color(pal.table_chart_title),
                );
                if has_global {
                    ui.label(
                        RichText::new(format!(
                            "({} active meter(s) | Global Min: {:.7} .. Max: {:.7})",
                            active_series.len(),
                            auto_y_min,
                            auto_y_max
                        ))
                        .size(11.5)
                        .monospace()
                        .color(pal.text_muted),
                    );
                }
                ui.separator();
                ui.label(RichText::new("Height:").size(11.5).color(pal.text_muted));
                ui.add(
                    egui::DragValue::new(&mut app.datalogger_3458a.summary_chart_height)
                        .speed(4.0)
                        .range(180.0..=900.0)
                        .fixed_decimals(0)
                        .suffix(" px"),
                );
                ui.separator();
                crate::panels::options_drawer::OptionsDrawerPanel::show_time_axis_segmented(
                    app, ui, pal,
                );
            });

            // Manual Vertical (Y) and Horizontal Time (X) Scale Controls
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let prev_fy = app.datalogger_3458a.summary_force_y;
                ui.checkbox(&mut app.datalogger_3458a.summary_force_y, "Force Y Scale");
                if !prev_fy && app.datalogger_3458a.summary_force_y && has_global {
                    let pad = ((auto_y_max - auto_y_min) * 0.08).max(1e-9);
                    app.datalogger_3458a.summary_y_min = auto_y_min - pad;
                    app.datalogger_3458a.summary_y_max = auto_y_max + pad;
                }
                ui.add_enabled_ui(app.datalogger_3458a.summary_force_y, |ui| {
                    ui.label("Y Min:");
                    ui.add(
                        egui::DragValue::new(&mut app.datalogger_3458a.summary_y_min)
                            .speed(1e-5)
                            .max_decimals(7),
                    );
                    ui.label("Y Max:");
                    ui.add(
                        egui::DragValue::new(&mut app.datalogger_3458a.summary_y_max)
                            .speed(1e-5)
                            .max_decimals(7),
                    );
                });

                ui.separator();
                let prev_fx = app.datalogger_3458a.summary_force_x;
                ui.checkbox(
                    &mut app.datalogger_3458a.summary_force_x,
                    "Force Time Scale (s)",
                );
                if !prev_fx && app.datalogger_3458a.summary_force_x && has_global {
                    app.datalogger_3458a.summary_x_min = auto_t_min;
                    app.datalogger_3458a.summary_x_max = auto_t_max.max(auto_t_min + 1.0);
                }
                ui.add_enabled_ui(app.datalogger_3458a.summary_force_x, |ui| {
                    ui.label("T Min:");
                    ui.add(
                        egui::DragValue::new(&mut app.datalogger_3458a.summary_x_min)
                            .speed(1.0)
                            .range(0.0..=1e9)
                            .fixed_decimals(1)
                            .suffix(" s"),
                    );
                    ui.label("T Max:");
                    ui.add(
                        egui::DragValue::new(&mut app.datalogger_3458a.summary_x_max)
                            .speed(1.0)
                            .range(0.1..=1e9)
                            .fixed_decimals(1)
                            .suffix(" s"),
                    );
                });

                if ui.button("Auto-Fit").clicked() {
                    app.datalogger_3458a.summary_force_y = false;
                    app.datalogger_3458a.summary_force_x = false;
                }
            });

            ui.add_space(4.0);
            let sum_span_s = if app.datalogger_3458a.summary_force_x {
                (app.datalogger_3458a.summary_x_max - app.datalogger_3458a.summary_x_min).max(1.0)
            } else if has_global {
                (auto_t_max - auto_t_min).max(1.0)
            } else {
                60.0
            };
            let summary_range = active_series
                .iter()
                .filter_map(|(_, cfg, samples)| {
                    let max_abs = samples
                        .iter()
                        .map(|s| s.value.abs())
                        .filter(|v| v.is_finite())
                        .fold(0.0_f64, f64::max);
                    effective_datalog_range(cfg.function, cfg.range, max_abs)
                })
                .reduce(f64::max);
            let mut sum_y_axes = vec![AxisHints::new_y()
                .label("Measured Value (All Active Meters)")
                .placement(HPlacement::Left)];
            if signal_supports_relative_ppm(global_baseline, summary_range) {
                let base = global_baseline;
                sum_y_axes.push(
                    AxisHints::new_y()
                        .label("Δppm (vs med first 4)")
                        .placement(HPlacement::Right)
                        .formatter(move |mark, _range| {
                            datalog_ppm_deviation(mark.value, base)
                                .map(|p| format!("{p:+.2} ppm"))
                                .unwrap_or_default()
                        }),
                );
            }

            let time_mode = app.graph_time_axis_mode;
            let dl_nonce = app.cal72_plot_bounds_nonce ^ ((time_mode.is_elapsed() as u64) << 40);
            let global_origin_unix = active_series
                .iter()
                .flat_map(|(_, _, s)| s.first())
                .map(|s| {
                    pandora_core::datetime_to_unix_secs(s.timestamp_utc) - s.elapsed_secs.max(0.0)
                })
                .fold(f64::INFINITY, f64::min);
            let global_origin_unix = if global_origin_unix.is_finite() {
                global_origin_unix
            } else {
                pandora_core::datetime_to_unix_secs(chrono::Utc::now())
            };
            let dl_sample_x = |s: &DatalogSample| -> f64 {
                match time_mode {
                    pandora_core::GraphTimeAxisMode::Timestamp => {
                        pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                    }
                    pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => s.elapsed_secs,
                }
            };
            let sum_h = app.datalogger_3458a.summary_chart_height;
            with_subtle_plot_grid(ui, pal, |ui| {
                let mut plot = configure_time_axis_plot(
                    interactive_plot("datalog_combined_summary_plot", dl_nonce)
                        .height(sum_h)
                        .custom_y_axes(sum_y_axes)
                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(sum_h, None))
                        .legend(Legend::default()),
                    time_mode,
                    sum_span_s,
                    None,
                );
                if app.datalogger_3458a.summary_force_x || app.datalogger_3458a.summary_force_y {
                    plot = plot.allow_boxed_zoom(false);
                }
                let plot_resp = plot.show(ui, |plot_ui| {
                    crate::theme::apply_standalone_axis_locks(
                        plot_ui,
                        "datalog_combined_summary_plot",
                    );
                    let mut hover_pts = Vec::new();
                    for (idx, cfg, samples) in &active_series {
                        let color = METER_COLORS[*idx % METER_COLORS.len()];
                        let pts: Vec<[f64; 2]> =
                            samples.iter().map(|s| [dl_sample_x(s), s.value]).collect();
                        for s in samples {
                            let sx = dl_sample_x(s);
                            let temp_s = s
                                .env_temp_c
                                .map(|t| format!(" | T_env: {t:.2}°C"))
                                .unwrap_or_default();
                            hover_pts.push(crate::theme::GenericPlotPoint {
                                x: sx,
                                y: s.value,
                                color,
                                series_name: cfg.label.clone(),
                                title: format!(
                                    "{} @ {}",
                                    cfg.label,
                                    s.timestamp_utc.format("%H:%M:%S UTC")
                                ),
                                details: format!(
                                    "Val: {:.9} {}\nElapsed: {:.1} s{temp_s}",
                                    s.value,
                                    cfg.function.unit(),
                                    s.elapsed_secs
                                ),
                                raw_value: format!("{:.12e}", s.value),
                                record_idx: None,
                            });
                        }
                        for seg in datalog_line_segments(samples) {
                            plot_ui.line(
                                Line::new(PlotPoints::new(pts[seg].to_vec()))
                                    .name(&cfg.label)
                                    .color(color)
                                    .width(1.8_f32),
                            );
                        }
                    }
                    if has_global
                        && (app.datalogger_3458a.summary_force_x
                            || app.datalogger_3458a.summary_force_y)
                    {
                        let cur = plot_ui.plot_bounds();
                        let pad = ((auto_y_max - auto_y_min) * 0.08).max(1e-9);
                        let (auto_x0, auto_x1) = match time_mode {
                            pandora_core::GraphTimeAxisMode::Timestamp => (
                                global_origin_unix + auto_t_min,
                                global_origin_unix + auto_t_max,
                            ),
                            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                                (auto_t_min, auto_t_max)
                            }
                        };
                        let x0 = if app.datalogger_3458a.summary_force_x {
                            match time_mode {
                                pandora_core::GraphTimeAxisMode::Timestamp => {
                                    global_origin_unix + app.datalogger_3458a.summary_x_min
                                }
                                pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                                    app.datalogger_3458a.summary_x_min
                                }
                            }
                        } else {
                            cur.min()[0].min(auto_x0)
                        };
                        let x1 = if app.datalogger_3458a.summary_force_x {
                            let raw_x1 = match time_mode {
                                pandora_core::GraphTimeAxisMode::Timestamp => {
                                    global_origin_unix + app.datalogger_3458a.summary_x_max
                                }
                                pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                                    app.datalogger_3458a.summary_x_max
                                }
                            };
                            raw_x1.max(x0 + 1e-3)
                        } else {
                            cur.max()[0].max(auto_x1)
                        };
                        let y0 = if app.datalogger_3458a.summary_force_y {
                            app.datalogger_3458a.summary_y_min
                        } else {
                            auto_y_min - pad
                        };
                        let y1 = if app.datalogger_3458a.summary_force_y {
                            app.datalogger_3458a.summary_y_max.max(y0 + 1e-12)
                        } else {
                            auto_y_max + pad
                        };
                        plot_ui.set_plot_bounds(PlotBounds::from_min_max([x0, y0], [x1, y1]));
                    }
                    crate::theme::snap_generic_plot_point(plot_ui, pal, &hover_pts)
                });
                if draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &plot_resp.response,
                    "datalog_combined_summary_plot",
                    dl_nonce,
                ) {
                    app.datalogger_3458a.summary_force_x = false;
                    app.datalogger_3458a.summary_force_y = false;
                }
                let _ = crate::theme::handle_generic_plot_hover_and_context_menu(
                    &plot_resp.response,
                    pal,
                    plot_resp.inner.as_ref(),
                    "datalog_combined_summary_plot",
                );
            });
            chart_resize_handle(
                ui,
                "dl_summary_resize",
                &mut app.datalogger_3458a.summary_chart_height,
                180.0,
                900.0,
                pal,
            );
        });

        ui.add_space(8.0);

        // 4. Live Per-Meter Charts Card (Time Series + GUM Distribution side by side)
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Live Time-Series & GUM Uncertainty Distribution")
                        .size(14.0)
                        .strong()
                        .color(pal.table_chart_title),
                );
                ui.separator();
                for (i, m) in app.datalogger_3458a.meter_configs.iter().enumerate() {
                    let n = app
                        .datalogger_3458a
                        .samples_by_slot
                        .get(&m.slot_id)
                        .map(Vec::len)
                        .unwrap_or(0);
                    let lbl = format!("{} ({n})", m.label);
                    if ui
                        .selectable_label(app.datalogger_3458a.selected_chart_slot == i, lbl)
                        .clicked()
                    {
                        app.datalogger_3458a.selected_chart_slot = i;
                    }
                }
                ui.separator();
                ui.label(RichText::new("Height:").size(11.5).color(pal.text_muted));
                ui.add(
                    egui::DragValue::new(&mut app.datalogger_3458a.detail_chart_height)
                        .speed(4.0)
                        .range(180.0..=900.0)
                        .fixed_decimals(0)
                        .suffix(" px"),
                );
            });

            if let Some(cfg) = app
                .datalogger_3458a
                .meter_configs
                .get(app.datalogger_3458a.selected_chart_slot)
                .cloned()
            {
                let samples = app
                    .datalogger_3458a
                    .samples_by_slot
                    .get(&cfg.slot_id)
                    .cloned()
                    .unwrap_or_default();
                let stats = compute_datalog_stats(&samples);
                let unit = cfg.function.unit();
                let t0_all = samples.first().map(|s| s.elapsed_secs).unwrap_or(0.0);
                let t1_all = samples
                    .last()
                    .map(|s| s.elapsed_secs)
                    .unwrap_or(60.0)
                    .max(t0_all + 1.0);

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "N={}  |  Mean: {:.8} {} {}  |  s: {:.3e} {} {}  |  u_A: {:.3e} {} {}  |  U(k=2): {:.3e} {} {}  |  Pk-Pk: {:.3e} {} {}",
                            stats.count,
                            stats.mean,
                            unit,
                            fmt_signed_ppm_bracket_ui(stats.mean_dev_ppm),
                            stats.std_dev,
                            unit,
                            fmt_ppm_bracket_ui(stats.std_dev_ppm),
                            stats.std_uncert_type_a,
                            unit,
                            fmt_ppm_bracket_ui(stats.std_uncert_type_a_ppm),
                            stats.expanded_u_k2,
                            unit,
                            fmt_ppm_bracket_ui(stats.expanded_u_k2_ppm),
                            stats.pk_pk,
                            unit,
                            fmt_ppm_bracket_ui(stats.pk_pk_ppm),
                        ))
                        .size(11.8)
                        .monospace()
                        .color(pal.text_secondary),
                    );
                });
                ui.add_space(6.0);

                let chart_h = app.datalogger_3458a.detail_chart_height;
                let base_med4 = stats.baseline_median_first4;
                let max_abs_sample = samples
                    .iter()
                    .map(|s| s.value.abs())
                    .filter(|v| v.is_finite())
                    .fold(0.0_f64, f64::max);
                let eff_range =
                    effective_datalog_range(cfg.function, cfg.range, max_abs_sample);
                let allow_rel_ppm = signal_supports_relative_ppm(base_med4, eff_range);
                let mut ts_y_axes = vec![AxisHints::new_y()
                    .label(format!("{} ({})", cfg.function.short_label(), unit))
                    .placement(HPlacement::Left)];
                if allow_rel_ppm {
                    ts_y_axes.push(
                        AxisHints::new_y()
                            .label("Δppm (vs med first 4)")
                            .placement(HPlacement::Right)
                            .formatter(move |mark, _range| {
                                datalog_ppm_deviation(mark.value, base_med4)
                                    .map(|p| format!("{p:+.2} ppm"))
                                    .unwrap_or_default()
                            }),
                    );
                }

                let time_mode = app.graph_time_axis_mode;
                let dl_nonce =
                    app.cal72_plot_bounds_nonce ^ ((time_mode.is_elapsed() as u64) << 40);
                let sample_x = |s: &DatalogSample| -> f64 {
                    match time_mode {
                        pandora_core::GraphTimeAxisMode::Timestamp => {
                            pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                        }
                        pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => s.elapsed_secs,
                    }
                };
                let t_span_all = (t1_all - t0_all).max(1.0);
                ui.columns(2, |cols| {
                    // Left: Time Series with shared Timestamp/Elapsed axis + right-side ppm axis
                    with_subtle_plot_grid(&mut cols[0], pal, |ui| {
                        let ts_resp = configure_time_axis_plot(
                            interactive_plot("datalog_ts_plot", dl_nonce)
                                .height(chart_h)
                                .custom_y_axes(ts_y_axes)
                                .y_grid_spacer(bounded_dynamic_y_grid_spacer(chart_h, None))
                                .legend(Legend::default()),
                            time_mode,
                            t_span_all,
                            None,
                        )
                        .show(ui, |plot_ui| {
                                crate::theme::apply_standalone_axis_locks(
                                    plot_ui,
                                    "datalog_ts_plot",
                                );
                                if !samples.is_empty() {
                                    let t0 = samples.first().map(sample_x).unwrap_or(0.0);
                                    let t1 = samples
                                        .last()
                                        .map(sample_x)
                                        .unwrap_or(t0 + 1.0)
                                        .max(t0 + 1.0);
                                    if stats.std_dev > 0.0 {
                                        let band = Polygon::new(PlotPoints::new(vec![
                                            [t0, stats.mean - stats.std_dev],
                                            [t1, stats.mean - stats.std_dev],
                                            [t1, stats.mean + stats.std_dev],
                                            [t0, stats.mean + stats.std_dev],
                                        ]))
                                        .name("±1σ band")
                                        .fill_color(Color32::from_rgba_unmultiplied(
                                            56, 189, 248, 28,
                                        ))
                                        .stroke(Stroke::NONE);
                                        plot_ui.polygon(band);
                                    }
                                    plot_ui.hline(
                                        HLine::new(stats.mean)
                                            .name("Mean")
                                            .color(pal.good)
                                            .style(LineStyle::dashed_dense()),
                                    );
                                    let pts: Vec<[f64; 2]> =
                                        samples.iter().map(|s| [sample_x(s), s.value]).collect();
                                    for seg in datalog_line_segments(&samples) {
                                        plot_ui.line(
                                            Line::new(PlotPoints::new(pts[seg].to_vec()))
                                                .name(&cfg.label)
                                                .color(pal.accent)
                                                .width(1.8_f32),
                                        );
                                    }
                                    plot_ui.points(
                                        Points::new(PlotPoints::new(pts))
                                            .name("Samples")
                                            .color(pal.accent)
                                            .radius(2.8_f32)
                                            .shape(MarkerShape::Circle),
                                    );
                                    for s in &samples {
                                        if s.resumed_after_acal {
                                            plot_ui.vline(
                                                VLine::new(sample_x(s))
                                                    .name("Resumed after ACAL")
                                                    .color(pal.weak)
                                                    .style(LineStyle::dashed_loose()),
                                            );
                                        }
                                    }
                                }
                            });
                        draw_plot_reset_zoom_button(
                            ui,
                            pal,
                            &ts_resp.response,
                            "datalog_ts_plot",
                            dl_nonce,
                        );
                    });

                    // Right: GUM Distribution & PDF
                    with_subtle_plot_grid(&mut cols[1], pal, |ui| {
                        let gum_resp = interactive_plot("datalog_gum_plot", 0)
                            .height(chart_h)
                            .x_axis_label(format!("Measured Value [{unit}]"))
                            .y_axis_label(format!("Probability Density [1/{unit}]"))
                            .y_grid_spacer(bounded_dynamic_y_grid_spacer(chart_h, None))
                            .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                            .legend(Legend::default())
                            .show(ui, |plot_ui| {
                                crate::theme::apply_standalone_axis_locks(
                                    plot_ui,
                                    "datalog_gum_plot",
                                );
                                if stats.count >= 2 && !stats.bin_centers.is_empty() {
                                    let bars: Vec<Bar> = stats
                                        .bin_centers
                                        .iter()
                                        .zip(stats.bin_densities.iter())
                                        .map(|(&cx, &d)| Bar::new(cx, d).width(stats.bin_width * 0.88))
                                        .collect();
                                    plot_ui.bar_chart(
                                        BarChart::new(bars)
                                            .name("Histogram")
                                            .color(Color32::from_rgba_unmultiplied(
                                                56, 189, 248, 120,
                                            )),
                                    );
                                    plot_ui.line(
                                        Line::new(PlotPoints::new(stats.gum_curve_points.clone()))
                                            .name("GUM PDF")
                                            .color(pal.hv_danger)
                                            .width(2.0_f32),
                                    );
                                    plot_ui.vline(
                                        VLine::new(stats.mean)
                                            .name("Mean")
                                            .color(pal.good)
                                            .style(LineStyle::dashed_dense()),
                                    );
                                    plot_ui.vline(
                                        VLine::new(stats.mean - stats.expanded_u_k2)
                                            .name("-U(k=2)")
                                            .color(pal.weak)
                                            .style(LineStyle::dotted_dense()),
                                    );
                                    plot_ui.vline(
                                        VLine::new(stats.mean + stats.expanded_u_k2)
                                            .name("+U(k=2)")
                                            .color(pal.weak)
                                            .style(LineStyle::dotted_dense()),
                                    );
                                }
                            });
                        draw_plot_reset_zoom_button(
                            ui,
                            pal,
                            &gum_resp.response,
                            "datalog_gum_plot",
                            0,
                        );
                    });
                });

                chart_resize_handle(
                    ui,
                    "dl_detail_resize",
                    &mut app.datalogger_3458a.detail_chart_height,
                    180.0,
                    900.0,
                    pal,
                );

                // 5. Time-Aligned Lab Environment (THP) & Tempco Analysis Card
                let has_thp_data = samples.iter().any(|s| {
                    s.env_temp_c.is_some()
                        || s.env_rh_pct.is_some()
                        || s.env_pressure_hpa.is_some()
                });
                let show_env_graphs = app.config.lab_config.inclusion.include_lab_sensors_in_graphs;
                if show_env_graphs && (has_thp_data || app.cal72_thp_sensor.enabled) {
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(4.0);
                    let tempco = compute_datalog_tempco(&samples);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Time-Aligned Environment (THP) & Tempco Analysis — {}",
                                cfg.label
                            ))
                            .size(13.5)
                            .strong()
                            .color(pal.table_chart_title),
                        );
                        if let Some(ref tc) = tempco {
                            let tc_ppm = tc
                                .slope_ppm_per_c
                                .map(|p| format!("{p:+.4} ppm/°C"))
                                .unwrap_or_else(|| "N/A".to_string());
                            ui.label(
                                RichText::new(format!(
                                    "Tempco: {tc_ppm} ({:+.3e} {unit}/°C)  |  R² = {:.4}  |  N = {}",
                                    tc.slope_si_per_c, tc.r_squared, tc.n_pairs
                                ))
                                .size(11.8)
                                .monospace()
                                .color(pal.accent),
                            );
                        } else if !has_thp_data {
                            ui.label(
                                RichText::new("(Waiting for THP sensor readings...)")
                                    .size(11.5)
                                    .color(pal.text_muted),
                            );
                        }
                        ui.separator();
                        ui.label(RichText::new("Height:").size(11.5).color(pal.text_muted));
                        ui.add(
                            egui::DragValue::new(&mut app.datalogger_3458a.env_chart_height)
                                .speed(4.0)
                                .range(150.0..=700.0)
                                .fixed_decimals(0)
                                .suffix(" px"),
                        );
                    });
                    ui.add_space(4.0);
                    let env_h = app.datalogger_3458a.env_chart_height;
                    ui.columns(2, |cols| {
                        // Left: Time-aligned THP Environment chart (T, RH, P)
                        with_subtle_plot_grid(&mut cols[0], pal, |ui| {
                            let env_resp = configure_time_axis_plot(
                                interactive_plot("datalog_env_plot", dl_nonce)
                                    .height(env_h)
                                    .y_axis_label("Temp (°C) / RH (%)")
                                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(env_h, None))
                                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                                    .legend(Legend::default()),
                                time_mode,
                                t_span_all,
                                None,
                            )
                            .show(ui, |plot_ui| {
                                    crate::theme::apply_standalone_axis_locks(
                                        plot_ui,
                                        "datalog_env_plot",
                                    );
                                    let t_pts: Vec<[f64; 2]> = samples
                                        .iter()
                                        .filter_map(|s| s.env_temp_c.map(|v| [sample_x(s), v]))
                                        .collect();
                                    let rh_pts: Vec<[f64; 2]> = samples
                                        .iter()
                                        .filter_map(|s| s.env_rh_pct.map(|v| [sample_x(s), v]))
                                        .collect();
                                    if !t_pts.is_empty() {
                                        plot_ui.line(
                                            Line::new(PlotPoints::new(t_pts))
                                                .name("Temp (°C)")
                                                .color(Color32::from_rgb(248, 113, 113))
                                                .width(1.8_f32),
                                        );
                                    }
                                    if !rh_pts.is_empty() {
                                        plot_ui.line(
                                            Line::new(PlotPoints::new(rh_pts))
                                                .name("Humidity (%RH)")
                                                .color(Color32::from_rgb(56, 189, 248))
                                                .width(1.6_f32),
                                        );
                                    }
                                });
                            draw_plot_reset_zoom_button(
                                ui,
                                pal,
                                &env_resp.response,
                                "datalog_env_plot",
                                dl_nonce,
                            );
                        });

                        // Right: Tempco Scatter + OLS Trendline Chart
                        with_subtle_plot_grid(&mut cols[1], pal, |ui| {
                            let tc_y_label = if allow_rel_ppm {
                                "Deviation vs med4 (ppm)".to_string()
                            } else {
                                format!("Deviation vs med4 ({unit})")
                            };
                            let tc_resp = interactive_plot("datalog_tempco_plot", 0)
                                .height(env_h)
                                .x_axis_label("Ambient Temperature (°C)")
                                .y_axis_label(tc_y_label)
                                .y_grid_spacer(bounded_dynamic_y_grid_spacer(env_h, None))
                                .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                                .legend(Legend::default())
                                .show(ui, |plot_ui| {
                                    crate::theme::apply_standalone_axis_locks(
                                        plot_ui,
                                        "datalog_tempco_plot",
                                    );
                                    if let Some(ref tc) = tempco {
                                        let scatter: Vec<[f64; 2]> = samples
                                            .iter()
                                            .filter_map(|s| {
                                                let t = s.env_temp_c?;
                                                let y = if allow_rel_ppm {
                                                    datalog_ppm_deviation(
                                                        s.value,
                                                        tc.baseline_median_first4,
                                                    )?
                                                } else {
                                                    s.value - tc.baseline_median_first4
                                                };
                                                Some([t, y])
                                            })
                                            .collect();
                                        if !scatter.is_empty() {
                                            plot_ui.points(
                                                Points::new(PlotPoints::new(scatter))
                                                    .name("Samples")
                                                    .color(pal.accent)
                                                    .radius(3.0_f32)
                                                    .shape(MarkerShape::Circle),
                                            );
                                        }
                                        let y0 = tc.intercept_si + tc.slope_si_per_c * tc.temp_min_c;
                                        let y1 = tc.intercept_si + tc.slope_si_per_c * tc.temp_max_c;
                                        let trend_endpoints = if allow_rel_ppm {
                                            datalog_ppm_deviation(y0, tc.baseline_median_first4)
                                                .zip(datalog_ppm_deviation(
                                                    y1,
                                                    tc.baseline_median_first4,
                                                ))
                                        } else {
                                            Some((
                                                y0 - tc.baseline_median_first4,
                                                y1 - tc.baseline_median_first4,
                                            ))
                                        };
                                        if let Some((p0, p1)) = trend_endpoints {
                                            let trend_lbl = if allow_rel_ppm {
                                                tc.slope_ppm_per_c
                                                    .map(|p| {
                                                        format!(
                                                            "OLS Trend ({p:+.4} ppm/°C, R²={:.3})",
                                                            tc.r_squared
                                                        )
                                                    })
                                                    .unwrap_or_else(|| "OLS Trend".to_string())
                                            } else {
                                                format!(
                                                    "OLS Trend ({:+.3e} {unit}/°C, R²={:.3})",
                                                    tc.slope_si_per_c, tc.r_squared
                                                )
                                            };
                                            plot_ui.line(
                                                Line::new(PlotPoints::new(vec![
                                                    [tc.temp_min_c, p0],
                                                    [tc.temp_max_c, p1],
                                                ]))
                                                .name(trend_lbl)
                                                .color(pal.hv_danger)
                                                .width(2.0_f32),
                                            );
                                        }
                                    }
                                });
                            draw_plot_reset_zoom_button(
                                ui,
                                pal,
                                &tc_resp.response,
                                "datalog_tempco_plot",
                                0,
                            );
                        });
                    });
                    chart_resize_handle(
                        ui,
                        "dl_env_resize",
                        &mut app.datalogger_3458a.env_chart_height,
                        150.0,
                        700.0,
                        pal,
                    );
                }
            }
        });

        ui.add_space(8.0);

        // 6. Multi-Meter Summary Table (with relative ppm in square brackets)
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Multi-Meter Datalogger Summary")
                    .size(13.5)
                    .strong()
                    .color(pal.table_chart_title),
            );
            ui.add_space(4.0);
            crate::theme::show_bidirectional_table(
                ui,
                "datalogger_3458a_summary_hscroll",
                36.0,
                80.0,
                Some(260.0),
                |ui, summary_tbl_h| {
                    TableBuilder::new(ui)
                        .id_salt("datalogger_3458a_summary_tbl")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(80.0)
                        .max_scroll_height(summary_tbl_h)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(Column::auto().at_least(115.0))
                        .column(Column::auto().at_least(105.0))
                        .column(Column::auto().at_least(44.0))
                        .column(Column::auto().at_least(115.0))
                        .column(Column::auto().at_least(155.0))
                        .column(Column::auto().at_least(145.0))
                        .column(Column::auto().at_least(145.0))
                        .column(Column::remainder().at_least(120.0))
                        .header(20.0, |mut header| {
                            for h in [
                                "Meter",
                                "Func / Range",
                                "N",
                                "Latest",
                                "Mean [Δppm]",
                                "Std Dev s [ppm]",
                                "U(k=2) [ppm]",
                                "Lab Env (T / RH / P)",
                            ] {
                                header.col(|ui| {
                                    ui.strong(h);
                                });
                            }
                        })
                        .body(|mut body| {
                            for cfg in &app.datalogger_3458a.meter_configs {
                                let samples = app
                                    .datalogger_3458a
                                    .samples_by_slot
                                    .get(&cfg.slot_id)
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[]);
                                let st = compute_datalog_stats(samples);
                                let u = cfg.function.unit();
                                let latest_str = samples
                                    .last()
                                    .map(|s| format!("{:.7} {u}", s.value))
                                    .unwrap_or_else(|| "—".into());
                                let env_str = match (
                                    st.env_temp_mean,
                                    st.env_rh_mean,
                                    st.env_pressure_mean,
                                ) {
                                    (Some(t), Some(rh), Some(p)) => {
                                        format!("{t:.2}°C / {rh:.1}% / {p:.1} hPa")
                                    }
                                    (Some(t), Some(rh), None) => format!("{t:.2}°C / {rh:.1}%"),
                                    _ => "—".to_string(),
                                };
                                body.row(19.0, |mut row| {
                                    row.col(|ui| {
                                        ui.label(&cfg.label);
                                    });
                                    row.col(|ui| {
                                        ui.label(format!(
                                            "{} {}",
                                            cfg.function.short_label(),
                                            cfg.function.format_range(cfg.range)
                                        ));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{}", st.count));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(latest_str);
                                    });
                                    row.col(|ui| {
                                        ui.monospace(if st.count > 0 {
                                            format!(
                                                "{:.7} {u} {}",
                                                st.mean,
                                                fmt_signed_ppm_bracket_ui(st.mean_dev_ppm)
                                            )
                                        } else {
                                            "—".into()
                                        });
                                    });
                                    row.col(|ui| {
                                        ui.monospace(if st.count >= 2 {
                                            format!(
                                                "{:.3e} {}",
                                                st.std_dev,
                                                fmt_ppm_bracket_ui(st.std_dev_ppm)
                                            )
                                        } else {
                                            "—".into()
                                        });
                                    });
                                    row.col(|ui| {
                                        ui.monospace(if st.count >= 2 {
                                            format!(
                                                "{:.3e} {}",
                                                st.expanded_u_k2,
                                                fmt_ppm_bracket_ui(st.expanded_u_k2_ppm)
                                            )
                                        } else {
                                            "—".into()
                                        });
                                    });
                                    row.col(|ui| {
                                        ui.label(env_str);
                                    });
                                });
                            }
                        });
                },
            );
        });
    }
}
