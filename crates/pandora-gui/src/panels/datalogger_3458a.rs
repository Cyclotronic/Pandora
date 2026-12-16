//! HP/Agilent/Keysight 3458A Parallel Multi-Meter Datalogger Workspace (`Pandora-3458A`):
//! - Per-meter unique configuration (Function, human-readable Range/AUTO, NPLC, OCOMP, Delay,
//!   Input Impedance 10M/HiZ, ACV Mode SYNC/Random/Analog, Aperture, and ACBAND start/stop Hz).
//! - Parallel timed sampling (`START Datalog` / `STOP Datalog`) with automatic pause/resume &
//!   reconfiguration whenever a scheduled `ACAL` cycle is due.
//! - Live Time-Series + GUM Type A Distribution charts matching `Pandora-57xx` / `Pandora-Datron`.
//! - Individual per-meter + combined summary PDF, Sandia Suncal, and CSV report exports.

use crate::app::Cal5700App;
use crate::theme::{card_frame, draw_pill, interactive_plot, with_subtle_plot_grid, Palette};
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{
    Bar, BarChart, HLine, Legend, Line, LineStyle, MarkerShape, PlotPoints, Points, Polygon, VLine,
};
use pandora_core::{
    compute_datalog_stats, datalog_line_segments, export_datalog_csv, export_datalog_pdf_reports,
    export_datalog_suncal_reports, DatalogAcvMode, DatalogFunction, DatalogInputImpedance,
    DatalogMeterConfig, DatalogSample, DatalogSessionConfig, EngineCommand,
};
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Persistent UI state for the `Pandora-3458A` Datalogger workspace.
pub struct Datalogger3458aState {
    pub running: bool,
    pub paused_for_acal: bool,
    pub status: String,
    pub sample_interval_secs: f64,
    pub meter_configs: Vec<DatalogMeterConfig>,
    pub samples_by_slot: BTreeMap<String, Vec<DatalogSample>>,
    pub selected_chart_slot: usize,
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
            meter_configs: Vec::new(),
            samples_by_slot: BTreeMap::new(),
            selected_chart_slot: 0,
            export_busy: false,
            export_status: None,
            export_tx,
            export_rx,
        }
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
                let start_btn = egui::Button::new(
                    RichText::new("START Datalog")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(if !running && any_enabled {
                    pal.good
                } else {
                    pal.border
                });
                if ui.add_enabled(!running && any_enabled, start_btn).clicked() {
                    let cfg = DatalogSessionConfig {
                        sample_interval_secs: app.datalogger_3458a.sample_interval_secs,
                        io_timeout_secs: app.cal72_io_timeout_secs.max(3),
                        thp_sensor: app.cal72_thp_sensor.clone(),
                        meters: app.datalogger_3458a.meter_configs.clone(),
                    };
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::StartDatalogger { config: cfg });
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
                let can_export = !export_busy && total_samples > 0;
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
                    let dir = std::path::PathBuf::from(app.cal72_log_dir_text.trim());
                    let tx = app.datalogger_3458a.export_tx.clone();
                    app.datalogger_3458a.export_busy = true;
                    app.datalogger_3458a.export_status =
                        Some((true, "Generating Datalogger PDF reports...".to_string()));
                    std::thread::spawn(move || {
                        let res = export_datalog_pdf_reports(&dir, &payload);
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
                        "Exports individual Sandia Suncal .yaml project per active meter + combined summary .yaml (and runs host suncalf if installed)",
                    )
                    .clicked()
                {
                    let payload = Self::collect_export_payload(app);
                    let dir = std::path::PathBuf::from(app.cal72_log_dir_text.trim());
                    let tx = app.datalogger_3458a.export_tx.clone();
                    app.datalogger_3458a.export_busy = true;
                    app.datalogger_3458a.export_status = Some((
                        true,
                        "Generating Sandia Suncal projects & reports...".to_string(),
                    ));
                    std::thread::spawn(move || {
                        let res = export_datalog_suncal_reports(&dir, &payload);
                        let msg = match res {
                            Ok(b) => (
                                true,
                                format!(
                                    "Saved {} individual Suncal YAML(s) + combined ({} host suncalf report(s)) -> {}",
                                    b.individual_yamls.len(),
                                    b.host_reports.len(),
                                    b.combined_yaml.display()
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

        // 2. Per-Meter Configuration Card
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Per-Meter Datalogger Configuration")
                    .size(14.0)
                    .strong(),
            );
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
                                    egui::ComboBox::from_id_salt(format!("dl_fn_{idx}"))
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
                                    egui::ComboBox::from_id_salt(format!("dl_rng_{idx}"))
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
                                    egui::ComboBox::from_id_salt(format!("dl_acv_{idx}"))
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

        // 3. Live Charts Card (Time Series + GUM Distribution side by side)
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Live Time-Series & GUM Uncertainty Distribution")
                        .size(14.0)
                        .strong(),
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

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "N={}  |  Mean: {:.8} {}  |  s: {:.3e} {}  |  u_A: {:.3e} {}  |  U(k=2): {:.3e} {}  |  Spread: {}",
                            stats.count,
                            stats.mean,
                            unit,
                            stats.std_dev,
                            unit,
                            stats.std_uncert_type_a,
                            unit,
                            stats.expanded_u_k2,
                            unit,
                            stats
                                .spread_ppm
                                .map(|p| format!("{p:.3} ppm"))
                                .unwrap_or_else(|| "—".into())
                        ))
                        .size(12.0)
                        .monospace()
                        .color(pal.text_secondary),
                    );
                });
                ui.add_space(6.0);

                let chart_h = 280.0;
                ui.columns(2, |cols| {
                    // Left: Time Series
                    with_subtle_plot_grid(&mut cols[0], pal, |ui| {
                        interactive_plot("datalog_ts_plot", 0)
                            .height(chart_h)
                            .x_axis_label("Elapsed Time (s)")
                            .y_axis_label(format!("{} ({})", cfg.function.short_label(), unit))
                            .legend(Legend::default())
                            .show(ui, |plot_ui| {
                                if !samples.is_empty() {
                                    let t0 = samples.first().map(|s| s.elapsed_secs).unwrap_or(0.0);
                                    let t1 = samples
                                        .last()
                                        .map(|s| s.elapsed_secs)
                                        .unwrap_or(1.0)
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
                                        samples.iter().map(|s| [s.elapsed_secs, s.value]).collect();
                                    // One line segment per gap-free run, same name and colour so the
                                    // legend shows a single entry; the line is not drawn across a gap.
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
                                                VLine::new(s.elapsed_secs)
                                                    .name("Resumed after ACAL")
                                                    .color(pal.weak)
                                                    .style(LineStyle::dashed_loose()),
                                            );
                                        }
                                    }
                                }
                            });
                    });

                    // Right: GUM Distribution & PDF
                    with_subtle_plot_grid(&mut cols[1], pal, |ui| {
                        interactive_plot("datalog_gum_plot", 0)
                            .height(chart_h)
                            .x_axis_label(format!("Measured Value ({})", unit))
                            .y_axis_label("Probability Density")
                            .legend(Legend::default())
                            .show(ui, |plot_ui| {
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
                    });
                });
            }
        });

        ui.add_space(8.0);

        // 4. Multi-Meter Summary Table
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Multi-Meter Datalogger Summary")
                    .size(13.5)
                    .strong(),
            );
            ui.add_space(4.0);
            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::auto().at_least(120.0))
                .column(Column::auto().at_least(110.0))
                .column(Column::auto().at_least(48.0))
                .column(Column::auto().at_least(120.0))
                .column(Column::auto().at_least(120.0))
                .column(Column::auto().at_least(95.0))
                .column(Column::auto().at_least(95.0))
                .column(Column::remainder().at_least(120.0))
                .header(20.0, |mut header| {
                    for h in [
                        "Meter",
                        "Func / Range",
                        "N",
                        "Latest",
                        "Mean",
                        "Std Dev s",
                        "U(k=2)",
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
                        let env_str = match (st.env_temp_mean, st.env_rh_mean, st.env_pressure_mean)
                        {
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
                                    format!("{:.7} {u}", st.mean)
                                } else {
                                    "—".into()
                                });
                            });
                            row.col(|ui| {
                                ui.monospace(if st.count >= 2 {
                                    format!("{:.3e}", st.std_dev)
                                } else {
                                    "—".into()
                                });
                            });
                            row.col(|ui| {
                                ui.monospace(if st.count >= 2 {
                                    format!("{:.3e}", st.expanded_u_k2)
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
        });
    }
}
