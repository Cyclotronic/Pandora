//! **PPA Datalogger & Analysis** workspace (modeled on `Pandora-3458A`'s multi-meter datalogger).
//!
//! Supports:
//! - Any combination of Pandora DMMs (HP 3458A, Fluke 8508A, Datron 1281/1271/4950,
//!   Keithley 2001/2002/2182A/182/DMM6500, HP 34420A, Fluke 5790A, Generic SCPI) AND SMUs
//!   acting as detectors without sweeping parameters.
//! - Zero-SMU setups where the excitation source is manual or not remotely controlled.
//! - Coherent parallel synchronization with `Thermal Control A` and `Thermal Control B`.
//! - Live Combined Summary Time-Series Chart (ppm or absolute), Per-Channel Detail Chart,
//!   GUM Type A Distribution Histogram, live KPI statistics, and CSV export.

use crate::characterization::multi_vi::compute_auto_bounds;
use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{Bar, BarChart, HLine, Legend, Line, LineStyle, PlotPoints};
use pandora_core::datalogger::{compute_datalog_stats, DatalogSample};
use pandora_core::ppa_datalogger::{
    export_ppa_datalog_csv, spawn_ppa_datalogger_worker, PpaDatalogChannelSpec, PpaDatalogChannels,
    PpaDatalogCommand, PpaDatalogConfig, PpaDatalogEvent, PpaDatalogPoint, SharedThermalSync,
};
use pandora_core::vi_tracer::{PpaHardwareParamConfig, ViTracerConfig};
use pandora_transport::resolve_app_path;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

const CHAN_COLORS: [Color32; 8] = [
    Color32::from_rgb(56, 189, 248),  // Sky Blue
    Color32::from_rgb(248, 113, 113), // Coral Red
    Color32::from_rgb(74, 222, 128),  // Emerald
    Color32::from_rgb(251, 191, 36),  // Amber
    Color32::from_rgb(192, 132, 252), // Violet
    Color32::from_rgb(45, 212, 191),  // Teal
    Color32::from_rgb(244, 114, 182), // Pink
    Color32::from_rgb(148, 163, 184), // Slate
];

/// Interactive UI state for the `Datalogger` workspace inside `Pandora-PPA`.
pub struct PpaDataloggerUiState {
    pub running: bool,
    pub sample_interval_secs: f64,
    pub plot_ppm_mode: bool,
    pub selected_slot_idx: usize,
    pub status: String,
    pub last_error: Option<String>,
    pub last_export_msg: Option<String>,
    pub samples_by_slot: BTreeMap<String, Vec<PpaDatalogPoint>>,
    pub channel_labels: BTreeMap<String, String>,
    pub thermal_sync: SharedThermalSync,
    channels: PpaDatalogChannels,
}

impl PpaDataloggerUiState {
    pub fn new(thermal_sync: SharedThermalSync) -> Self {
        let channels = spawn_ppa_datalogger_worker(thermal_sync.clone());
        Self {
            running: false,
            sample_interval_secs: 1.0,
            plot_ppm_mode: true,
            selected_slot_idx: 0,
            status:
                "IDLE — Activate Datalogger, select detector channels, then click main header Run."
                    .to_string(),
            last_error: None,
            last_export_msg: None,
            samples_by_slot: BTreeMap::new(),
            channel_labels: BTreeMap::new(),
            thermal_sync,
            channels,
        }
    }

    pub fn start_logging(&mut self, cfg: &ViTracerConfig) {
        if self.running {
            return;
        }
        self.last_error = None;
        self.last_export_msg = None;
        self.channel_labels.clear();
        let specs: Vec<PpaDatalogChannelSpec> = cfg
            .instruments
            .iter()
            .map(|inst| {
                let sp = PpaDatalogChannelSpec::from_instance(inst);
                self.channel_labels
                    .insert(sp.slot_id.clone(), sp.label.clone());
                sp
            })
            .collect();
        let dcfg = PpaDatalogConfig {
            channels: specs,
            sample_interval_secs: self.sample_interval_secs,
            max_samples: None,
            session_note: "PPA Datalogger".to_string(),
        };
        self.running = true;
        let _ = self
            .channels
            .cmd_tx
            .send(PpaDatalogCommand::Start(Box::new(dcfg)));
    }

    pub fn stop(&mut self) {
        self.channels.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.channels.cmd_tx.send(PpaDatalogCommand::Stop);
        self.running = false;
    }

    pub fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(evt) = self.channels.evt_rx.try_recv() {
            match evt {
                PpaDatalogEvent::Status(msg) => self.status = msg,
                PpaDatalogEvent::Point(pt) => {
                    let pt = *pt;
                    self.samples_by_slot
                        .entry(pt.slot_id.clone())
                        .or_default()
                        .push(pt);
                }
                PpaDatalogEvent::Finished {
                    total_points,
                    aborted,
                } => {
                    self.running = false;
                    self.status = if aborted {
                        format!("Datalogger stopped ({total_points} points captured).")
                    } else {
                        format!("Datalogger finished ({total_points} points captured).")
                    };
                }
                PpaDatalogEvent::Error(err) => {
                    self.running = false;
                    self.last_error = Some(err.clone());
                    self.status = format!("ERROR: {err}");
                }
            }
        }
        if self.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, cfg: &mut ViTracerConfig, pal: &Palette) {
        theme::begin_plot_safe_scroll_area(ui).show(ui, |ui| {
            // Header + Master Active Toggle (always enabled so user can activate/deactivate)
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("PPA Multi-Detector Datalogger & Statistical Analysis")
                        .strong()
                        .size(16.0)
                        .color(pal.table_chart_title),
                );
                ui.separator();

                let is_active = cfg.datalogger_active;
                let active_color = if is_active {
                    pal.pass
                } else {
                    pal.text_muted
                };
                if ui
                    .checkbox(
                        &mut cfg.datalogger_active,
                        RichText::new(if is_active {
                            "● ACTIVE (Datalogger ON)"
                        } else {
                            "○ Inactive (Standby — Controls Grayed Out)"
                        })
                        .strong()
                        .color(active_color),
                    )
                    .on_hover_text(
                        "When activated, Datalogger starts/stops with the main header Run / Stop button. When inactive, controls are grayed out while preserving all settings.",
                    )
                    .changed()
                    && !cfg.datalogger_active
                    && self.running
                {
                    self.stop();
                }

                ui.label(
                    RichText::new("(Start / Stop via main header Run / Stop)")
                        .size(11.0)
                        .color(pal.text_muted),
                );
            });

            // All page controls below are grayed out when Datalogger is inactive (state preserved!)
            ui.add_enabled_ui(cfg.datalogger_active, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.running, egui::Button::new("🗑 Clear Data"))
                    .clicked()
                {
                    self.samples_by_slot.clear();
                    self.last_export_msg = None;
                }

                ui.separator();
                ui.label("Interval:");
                ui.add(
                    egui::DragValue::new(&mut self.sample_interval_secs)
                        .range(0.05..=3600.0)
                        .speed(0.1)
                        .suffix(" s"),
                );

                ui.separator();
                ui.checkbox(&mut self.plot_ppm_mode, "Relative ppm");

                let has_data = self.samples_by_slot.values().any(|v| !v.is_empty());
                if ui
                    .add_enabled(has_data, egui::Button::new("Export CSV"))
                    .clicked()
                {
                    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "reports/ppa_datalog_{ts}.csv"
                    )));
                    match export_ppa_datalog_csv(&self.samples_by_slot, &path) {
                        Ok(()) => {
                            self.last_export_msg = Some(format!("CSV saved: {}", path.display()));
                        }
                        Err(e) => {
                            self.last_error = Some(format!("CSV export failed: {e}"));
                        }
                    }
                }
            });

            // Status & Zero-SMU / Thermal Sync Banner
            ui.horizontal_wrapped(|ui| {
                if !cfg.has_any_smu() {
                    ui.label(
                        RichText::new("● ZERO-SMU DETECTOR MODE (Manual / External Source)")
                            .strong()
                            .size(12.0)
                            .color(pal.cyan),
                    );
                    ui.separator();
                }
                let snap_a = self.thermal_sync.snapshot_a();
                let snap_b = self.thermal_sync.snapshot_b();
                if snap_a.active {
                    ui.label(
                        RichText::new(format!(
                            "Thermal A: SV={:.3}°C PV={}",
                            snap_a.sv_temp_c.unwrap_or(0.0),
                            snap_a
                                .ref_temp_c
                                .or(snap_a.pv_temp_c)
                                .map(|v| format!("{v:.3}°C"))
                                .unwrap_or_else(|| "—".into())
                        ))
                        .monospace()
                        .size(11.5)
                        .color(pal.pass),
                    );
                    ui.separator();
                }
                if snap_b.active {
                    ui.label(
                        RichText::new(format!(
                            "Thermal B: SV={:.3}°C PV={}",
                            snap_b.sv_temp_c.unwrap_or(0.0),
                            snap_b
                                .ref_temp_c
                                .or(snap_b.pv_temp_c)
                                .map(|v| format!("{v:.3}°C"))
                                .unwrap_or_else(|| "—".into())
                        ))
                        .monospace()
                        .size(11.5)
                        .color(pal.pass),
                    );
                    ui.separator();
                }
                ui.label(RichText::new(&self.status).size(12.0).color(
                    if self.last_error.is_some() {
                        pal.fail
                    } else {
                        pal.text_secondary
                    },
                ));
            });
            if let Some(ref msg) = self.last_export_msg {
                ui.label(RichText::new(msg).size(12.0).color(pal.pass));
            }
            ui.add_space(6.0);

            // Per-Channel Detector Configuration Card (both SMUs and DMMs!)
            egui::CollapsingHeader::new(
                RichText::new("Detector Channels (DMMs & SMUs — No Sweep Required)")
                    .strong()
                    .color(pal.table_chart_title),
            )
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("ppa_datalog_chan_grid")
                    .striped(true)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Log").strong());
                        ui.label(RichText::new("Instrument").strong());
                        ui.label(RichText::new("Type").strong());
                        ui.label(RichText::new("Function").strong());
                        ui.label(RichText::new("NPLC").strong());
                        ui.label(RichText::new("Bus Endpoint").strong());
                        ui.end_row();

                        for inst in &mut cfg.instruments {
                            let supported_fns = if inst.family.is_smu() {
                                PpaHardwareParamConfig::smu_supported_functions(inst.family)
                            } else {
                                PpaHardwareParamConfig::dmm_supported_functions(inst.detector_kind)
                            };
                            if !supported_fns.contains(&inst.datalog_function) {
                                if let Some(&first_fn) = supported_fns.first() {
                                    inst.datalog_function = first_fn;
                                }
                            }
                            let nplc_steps = if inst.family.is_smu() {
                                PpaHardwareParamConfig::smu_nplc_steps(inst.family)
                            } else {
                                PpaHardwareParamConfig::dmm_nplc_steps(inst.detector_kind)
                            };
                            let caps = if inst.family.is_smu() {
                                PpaHardwareParamConfig::capabilities_for_smu(inst.family)
                            } else {
                                PpaHardwareParamConfig::capabilities_for_dmm(inst.detector_kind)
                            };
                            ui.checkbox(&mut inst.datalog_enabled, "");
                            ui.label(RichText::new(&inst.alias).strong());
                            ui.label(if inst.family.is_smu() {
                                RichText::new(inst.family.short_label()).color(pal.source_digits)
                            } else {
                                RichText::new(inst.detector_kind.short_label()).color(pal.cyan)
                            });
                            egui::ComboBox::from_id_salt(format!("ppa_dl_fn_{}", inst.id))
                                .selected_text(inst.datalog_function.short_label())
                                .show_ui(ui, |ui| {
                                    for &f in supported_fns {
                                        ui.selectable_value(
                                            &mut inst.datalog_function,
                                            f,
                                            f.label(),
                                        );
                                    }
                                });
                            if caps.has_nplc {
                                egui::ComboBox::from_id_salt(format!("ppa_dl_nplc_{}", inst.id))
                                    .selected_text(format!("{}", inst.datalog_nplc))
                                    .width(70.0)
                                    .show_ui(ui, |ui| {
                                        for &n in nplc_steps {
                                            if ui
                                                .selectable_value(
                                                    &mut inst.datalog_nplc,
                                                    n,
                                                    format!("{n}"),
                                                )
                                                .changed()
                                            {
                                                inst.hw_params.nplc = n;
                                            }
                                        }
                                    });
                            } else {
                                ui.label(RichText::new("—").color(pal.text_muted));
                            }
                            ui.label(
                                RichText::new(inst.endpoint.bus_summary())
                                    .monospace()
                                    .size(11.0)
                                    .color(pal.text_muted),
                            );
                            ui.end_row();
                        }
                    });
            });

            ui.add_space(6.0);

            // Combined All-Channels Time-Series Chart (3458A style)
            ui.group(|ui| {
                ui.label(
                    RichText::new(if self.plot_ppm_mode {
                        "Combined All-Detectors Time Series (Relative Deviation, ppm)"
                    } else {
                        "Combined All-Detectors Time Series (Absolute Reading)"
                    })
                    .strong()
                    .size(13.0)
                    .color(pal.table_chart_title),
                );
                let summary_h =
                    theme::resizable_chart_height(ui, "ppa_dl_summary_h", 260.0, 140.0, 800.0);
                let mut sum_all_pts: Vec<[f64; 2]> = Vec::new();
                let mut sum_series: Vec<(String, Color32, Vec<[f64; 2]>)> = Vec::new();
                for (idx, (slot, pts)) in self.samples_by_slot.iter().enumerate() {
                    if pts.is_empty() {
                        continue;
                    }
                    let color = CHAN_COLORS[idx % CHAN_COLORS.len()];
                    let label = self
                        .channel_labels
                        .get(slot)
                        .cloned()
                        .unwrap_or_else(|| slot.clone());
                    let mean = pts.iter().map(|p| p.sample.value).sum::<f64>() / (pts.len() as f64);
                    let line_pts: Vec<[f64; 2]> = pts
                        .iter()
                        .map(|p| {
                            let y = if self.plot_ppm_mode && mean.abs() > 1e-15 {
                                ((p.sample.value - mean) / mean.abs()) * 1e6
                            } else {
                                p.sample.value
                            };
                            let pt = [p.sample.elapsed_secs, y];
                            sum_all_pts.push(pt);
                            pt
                        })
                        .collect();
                    sum_series.push((label, color, line_pts));
                }
                let (sum_x, sum_y) = compute_auto_bounds(&sum_all_pts, (0.0, 60.0), (-5.0, 5.0));
                let sum_resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                    theme::interactive_plot("ppa_datalog_summary_plot", 0)
                        .height(summary_h)
                        .legend(Legend::default())
                        .x_axis_label("Elapsed Time (s)")
                        .y_axis_label(if self.plot_ppm_mode {
                            "Deviation from Mean (ppm)"
                        } else {
                            "Measured Value"
                        })
                        .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(summary_h, None))
                        .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(None))
                        .show(ui, |plot_ui| {
                            theme::apply_time_plot_zoom_and_bounds(
                                plot_ui,
                                "ppa_datalog_summary_plot",
                                0,
                                sum_x,
                                sum_y,
                                None,
                                None,
                            );
                            for (label, color, line_pts) in sum_series {
                                plot_ui.line(
                                    Line::new(PlotPoints::from(line_pts))
                                        .name(label)
                                        .color(color),
                                );
                            }
                        })
                });
                theme::draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &sum_resp.response,
                    "ppa_datalog_summary_plot",
                    0,
                );
                theme::resizable_chart_handle(ui, "ppa_dl_summary_h", 260.0, 140.0, 800.0, pal);
            });

            ui.add_space(6.0);

            // Per-Channel Detail + GUM Type A Statistical Distribution Histogram (3458A style)
            let slot_keys: Vec<String> = self.samples_by_slot.keys().cloned().collect();
            if !slot_keys.is_empty() {
                if self.selected_slot_idx >= slot_keys.len() {
                    self.selected_slot_idx = 0;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Detailed Analysis Channel:")
                            .strong()
                            .color(pal.table_chart_title),
                    );
                    for (idx, slot) in slot_keys.iter().enumerate() {
                        let lbl = self
                            .channel_labels
                            .get(slot)
                            .cloned()
                            .unwrap_or_else(|| slot.clone());
                        ui.selectable_value(&mut self.selected_slot_idx, idx, lbl);
                    }
                });

                let active_slot = &slot_keys[self.selected_slot_idx];
                if let Some(pts) = self.samples_by_slot.get(active_slot) {
                    let raw_samples: Vec<DatalogSample> =
                        pts.iter().map(|p| p.sample.clone()).collect();
                    let stats = compute_datalog_stats(&raw_samples);
                    if stats.count > 0 {
                        ui.group(|ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("N = {}", stats.count))
                                        .strong()
                                        .monospace(),
                                );
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "Mean = {:.8} {}",
                                        stats.mean,
                                        raw_samples.first().map(|s| s.unit.as_str()).unwrap_or("")
                                    ))
                                    .monospace()
                                    .color(pal.cyan),
                                );
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "σ = {:.4e} ({:.3} ppm)",
                                        stats.std_dev,
                                        if stats.mean.abs() > 1e-15 {
                                            (stats.std_dev / stats.mean.abs()) * 1e6
                                        } else {
                                            0.0
                                        }
                                    ))
                                    .monospace(),
                                );
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "Min = {:.8}  |  Max = {:.8}  |  Span = {:.4e}",
                                        stats.min,
                                        stats.max,
                                        stats.max - stats.min
                                    ))
                                    .monospace()
                                    .color(pal.text_muted),
                                );
                            });
                        });

                        ui.columns(2, |cols| {
                            cols[0].group(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Detail Time Series — {active_slot} (with Mean ±1σ)"
                                    ))
                                    .strong()
                                    .size(12.5)
                                    .color(pal.table_chart_title),
                                );
                                let detail_pts: Vec<[f64; 2]> = raw_samples
                                    .iter()
                                    .map(|s| [s.elapsed_secs, s.value])
                                    .collect();
                                let detail_h = theme::resizable_chart_height(
                                    ui,
                                    "ppa_dl_detail_h",
                                    240.0,
                                    140.0,
                                    750.0,
                                );
                                let (det_x, det_y) =
                                    compute_auto_bounds(&detail_pts, (0.0, 60.0), (-1.0, 1.0));
                                let det_resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                                    theme::interactive_plot("ppa_datalog_detail_plot", 0)
                                        .height(detail_h)
                                        .legend(Legend::default())
                                        .x_axis_label("Elapsed Time (s)")
                                        .y_axis_label(
                                            raw_samples
                                                .first()
                                                .map(|s| s.unit.as_str())
                                                .unwrap_or("V"),
                                        )
                                        .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(
                                            detail_h, None,
                                        ))
                                        .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(
                                            None,
                                        ))
                                        .show(ui, |plot_ui| {
                                            theme::apply_time_plot_zoom_and_bounds(
                                                plot_ui,
                                                "ppa_datalog_detail_plot",
                                                0,
                                                det_x,
                                                det_y,
                                                None,
                                                None,
                                            );
                                            plot_ui.line(
                                                Line::new(PlotPoints::from(detail_pts))
                                                    .name("Reading")
                                                    .color(CHAN_COLORS[self.selected_slot_idx % 8]),
                                            );
                                            plot_ui.hline(
                                                HLine::new(stats.mean)
                                                    .name("Mean")
                                                    .style(LineStyle::dashed_dense())
                                                    .color(Color32::from_rgb(74, 222, 128)),
                                            );
                                        })
                                });
                                theme::draw_plot_reset_zoom_button(
                                    ui,
                                    pal,
                                    &det_resp.response,
                                    "ppa_datalog_detail_plot",
                                    0,
                                );
                                theme::resizable_chart_handle(
                                    ui,
                                    "ppa_dl_detail_h",
                                    240.0,
                                    140.0,
                                    750.0,
                                    pal,
                                );
                            });

                            cols[1].group(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "GUM Type A Distribution Histogram — {active_slot}"
                                    ))
                                    .strong()
                                    .size(12.5)
                                    .color(pal.table_chart_title),
                                );
                                let bins = 15usize;
                                let span = (stats.max - stats.min).max(1e-15);
                                let bw = span / (bins as f64);
                                let mut counts = vec![0usize; bins];
                                for s in &raw_samples {
                                    let b = (((s.value - stats.min) / bw) as usize).min(bins - 1);
                                    counts[b] += 1;
                                }
                                let max_cnt = counts.iter().copied().max().unwrap_or(1) as f64;
                                let bars: Vec<Bar> = counts
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &c)| {
                                        let x = stats.min + (i as f64 + 0.5) * bw;
                                        Bar::new(x, c as f64).width(bw * 0.85)
                                    })
                                    .collect();
                                let hist_h = theme::resizable_chart_height(
                                    ui,
                                    "ppa_dl_hist_h",
                                    240.0,
                                    140.0,
                                    750.0,
                                );
                                let hist_x = (stats.min - bw * 0.5, stats.max + bw * 0.5);
                                let hist_y = (0.0, (max_cnt * 1.15).max(1.0));
                                let hist_resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                                    theme::interactive_plot("ppa_datalog_hist_plot", 0)
                                        .height(hist_h)
                                        .x_axis_label(
                                            raw_samples
                                                .first()
                                                .map(|s| s.unit.as_str())
                                                .unwrap_or("V"),
                                        )
                                        .y_axis_label("Count")
                                        .show(ui, |plot_ui| {
                                            theme::apply_plot_zoom_and_preset_bounds(
                                                plot_ui,
                                                "ppa_datalog_hist_plot",
                                                0,
                                                hist_x,
                                                hist_y,
                                                None,
                                                None,
                                            );
                                            plot_ui.bar_chart(
                                                BarChart::new(bars)
                                                    .name("Distribution")
                                                    .color(Color32::from_rgb(56, 189, 248)),
                                            );
                                        })
                                });
                                theme::draw_plot_reset_zoom_button(
                                    ui,
                                    pal,
                                    &hist_resp.response,
                                    "ppa_datalog_hist_plot",
                                    0,
                                );
                                theme::resizable_chart_handle(
                                    ui,
                                    "ppa_dl_hist_h",
                                    240.0,
                                    140.0,
                                    750.0,
                                    pal,
                                );
                            });
                        });
                    }
                }
            }
            }); // end add_enabled_ui(cfg.datalogger_active)
        });
    }
}
