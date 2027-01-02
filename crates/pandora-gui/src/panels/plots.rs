//! Workspace 3 (Top Half): Scientific Graphing & Tolerance Inspection Card (`57xxCal`):
//! - `Overview`: Cleveland dot-and-interval tolerance gauge with nested `±30%` / `±60%` / `±100%`
//!   specification bands and `±U(k=2)` Student-`t` uncertainty whiskers on Before & After means.
//! - `Sample detail`: Multi-reading burst inspection with `Pre / Post / Both` toggle, shaded `±1σ`
//!   band, Hampel/MAD outlier rings, and Student-`t` settling trend line.
//! - `Burst analysis`: Live streaming / selected-point strip chart with optional `3458A ΔT` overlay.
//! - `% of spec`: Grouped Pre- vs Post-Trim bar chart against `±30%` / `±60%` / `±100%` spec bands.
//! - `Constant shifts`: EEPROM calibration constant shift (`ppm Δ`) bar chart.

use crate::app::Cal5700App;
use crate::panels::results::verdict_color;
use crate::panels::stage::{stage_label, stage_stats};
use crate::theme::{
    apply_plot_zoom_and_preset_bounds, apply_time_plot_zoom_and_bounds,
    bounded_dynamic_y_axis_formatter, bounded_dynamic_y_grid_spacer, card_frame, draw_pill,
    draw_plot_reset_zoom_button, interactive_plot, update_and_draw_ab_delta_cursors,
    with_subtle_plot_grid, Palette,
};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{
    Bar, BarChart, HLine, Line, LineStyle, MarkerShape, PlotPoints, Points, Polygon, VLine,
};

/// Infers the full-scale physical SI range denominator for a zero-amplitude test point
/// from a Fluke token (`DC220MV`, `OHM10K`, `DC220UA`), Datron token (`R1..R9`), or point label.
pub(crate) fn infer_zero_range_full_scale_si(
    function: &str,
    range_token_or_label: &str,
    unit: &str,
) -> f64 {
    let fn_up = function.trim().to_ascii_uppercase();
    let u_up = unit.trim().to_ascii_uppercase();
    let is_ohm = fn_up.contains("OHM") || fn_up.contains("RES") || u_up == "OHM" || u_up == "Ω";
    let is_amp = fn_up == "DCI" || fn_up == "ACI" || u_up == "A";

    let tok = range_token_or_label.trim();
    let tok_up = tok.to_ascii_uppercase();

    // Datron R1..R9 range codes
    let r_code = if let Some(rest) = tok_up.strip_prefix('R') {
        rest.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u8>()
            .ok()
    } else if tok_up.contains("(R") {
        tok_up
            .split("(R")
            .nth(1)
            .and_then(|s| s.chars().next())
            .and_then(|c| c.to_digit(10))
            .map(|d| d as u8)
    } else {
        None
    };
    if let Some(rc) = r_code {
        return if is_ohm {
            match rc {
                1 => 1.0,
                2 => 10.0,
                3 => 100.0,
                4 => 1.0e3,
                5 => 1.0e4,
                6 => 1.0e5,
                7 => 1.0e6,
                8 => 1.0e7,
                9 => 1.0e8,
                _ => 10.0,
            }
        } else if is_amp {
            match rc {
                1 => 100.0e-6,
                2 => 1.0e-3,
                3 => 10.0e-3,
                4 => 100.0e-3,
                5 => 1.0,
                6 => 10.0,
                _ => 1.0e-3,
            }
        } else {
            match rc {
                1 => 100.0e-6,
                2 => 1.0e-3,
                3 => 10.0e-3,
                4 => 100.0e-3,
                5 => 1.0,
                6 => 10.0,
                7 => 100.0,
                8 => 1000.0,
                _ => 0.22,
            }
        };
    }

    // Parse numeric + SI suffix from Fluke range tokens (`DC220MV`, `DC2_2V`, `OHM1.9K`, `OHM19M`, `DC220UA`)
    // or human point labels (`"0 V (Locked DC220MV)"`, `"0 V (220 mV)"`).
    let normalized = tok_up.replace('_', ".");
    let search_slice = if let Some(idx) = normalized.find('(') {
        &normalized[idx + 1..]
    } else {
        normalized.as_str()
    };
    let mut num_str = String::new();
    let mut suffix_start = 0usize;
    let mut started = false;
    for (i, ch) in search_slice.char_indices() {
        if ch.is_ascii_digit() || (started && ch == '.') {
            if !started && ch == '0' && num_str.is_empty() && search_slice[i..].starts_with("0 ") {
                continue;
            }
            started = true;
            num_str.push(ch);
            suffix_start = i + ch.len_utf8();
        } else if started {
            break;
        }
    }
    if let Ok(val) = num_str.parse::<f64>() {
        if val > 0.0 {
            let tail = search_slice[suffix_start..].trim_start();
            let mult = if is_ohm {
                if tail.starts_with("MOHM") || tail.starts_with("MΩ") {
                    if tok.contains("mΩ") || tok.contains("mOhm") {
                        1.0e-3
                    } else {
                        1.0e6
                    }
                } else if tail.starts_with('M') {
                    1.0e6
                } else if tail.starts_with('K') {
                    1.0e3
                } else {
                    1.0
                }
            } else if tail.starts_with("UV")
                || tail.starts_with("µV")
                || tail.starts_with("UA")
                || tail.starts_with("µA")
            {
                1.0e-6
            } else if tail.starts_with("NV") || tail.starts_with("NA") {
                1.0e-9
            } else if tail.starts_with("MV") || tail.starts_with("MA") {
                1.0e-3
            } else if tail.starts_with("KV") {
                1.0e3
            } else {
                1.0
            };
            return val * mult;
        }
    }

    if is_ohm {
        10.0
    } else if is_amp {
        220.0e-6
    } else {
        0.22
    }
}

/// Computes physical SI zero-point metadata `(zero_fs_si, spec_abs_si, si_scale, si_unit, si_decimals)`.
/// Guarantees `spec_abs_si > 0.0` ALWAYS (falling back to `3.5 µV` / `50 mΩ` / `2 nA` if `spec_ppm <= 0.0`).
pub(crate) fn zero_point_si_meta(
    function: &str,
    range_token_or_label: &str,
    unit: &str,
    spec_ppm: f64,
    zero_ref_scale: Option<f64>,
    sample_mag_si: f64,
) -> (f64, f64, f64, String, usize) {
    let fn_up = function.trim().to_ascii_uppercase();
    let u_up = unit.trim().to_ascii_uppercase();
    let is_ohm = fn_up.contains("OHM") || fn_up.contains("RES") || u_up == "OHM" || u_up == "Ω";
    let is_amp = fn_up == "DCI" || fn_up == "ACI" || u_up == "A";

    let zero_fs_si = zero_ref_scale
        .filter(|v| v.is_finite() && v.abs() > 1e-15)
        .map(f64::abs)
        .unwrap_or_else(|| infer_zero_range_full_scale_si(function, range_token_or_label, unit));

    let default_floor_si = if is_ohm {
        50.0e-3 // 50 mΩ
    } else if is_amp {
        2.0e-9 // 2 nA
    } else {
        3.5e-6 // 3.5 µV
    };

    let raw_spec_si = if spec_ppm.is_finite() && spec_ppm.abs() > 0.0 {
        zero_fs_si * spec_ppm.abs() * 1e-6
    } else {
        0.0
    };
    let spec_abs_si = if raw_spec_si.is_finite() && raw_spec_si > 1e-18 {
        raw_spec_si
    } else {
        default_floor_si
    };

    let ref_mag = spec_abs_si.max(sample_mag_si.abs());
    let (si_scale, si_unit, si_dec) = if is_ohm {
        if ref_mag > 0.0 && ref_mag < 1.0e-3 {
            (1.0e-6, "µΩ".to_string(), 2)
        } else if ref_mag < 1.0 {
            (1.0e-3, "mΩ".to_string(), 3)
        } else {
            (1.0, "Ω".to_string(), 4)
        }
    } else if is_amp {
        if ref_mag > 0.0 && ref_mag < 1.0e-9 {
            (1.0e-12, "pA".to_string(), 2)
        } else if ref_mag < 1.0e-6 {
            (1.0e-9, "nA".to_string(), 2)
        } else if ref_mag < 1.0e-3 {
            (1.0e-6, "µA".to_string(), 3)
        } else {
            (1.0e-3, "mA".to_string(), 4)
        }
    } else if ref_mag > 0.0 && ref_mag < 1.0e-7 {
        (1.0e-9, "nV".to_string(), 2)
    } else if ref_mag < 1.0e-3 {
        (1.0e-6, "µV".to_string(), 2)
    } else if ref_mag < 1.0 {
        (1.0e-3, "mV".to_string(), 3)
    } else {
        (1.0, "V".to_string(), 4)
    };

    (zero_fs_si, spec_abs_si, si_scale, si_unit, si_dec)
}

pub struct PlotsPanel;

impl PlotsPanel {
    pub const OVERVIEW: usize = 3;
    pub const SAMPLES: usize = 4;
    pub const THP_ENV: usize = 5;

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            let uncert_bar_id = egui::Id::new("cal5700_show_total_uncert_bars");
            let mut show_uncert_bars = ui
                .ctx()
                .data(|d| d.get_temp::<bool>(uncert_bar_id).unwrap_or(true));

            let active_point_is_zero = app
                .focused_result_idx()
                .and_then(|i| app.completed_results.get(i))
                .map(|r| r.is_zero_point() || r.nominal.abs() <= 1e-15)
                .or_else(|| {
                    app.live_pre_samples
                        .first()
                        .or_else(|| app.live_post_samples.first())
                        .map(|s| s.nominal.abs() <= 1e-15)
                })
                .unwrap_or(false);

            if app.novice_mode {
                if app.plot_tab == 2 {
                    app.plot_tab = Self::OVERVIEW;
                }
                app.gum_view_mode = 0;
            }

            ui.horizontal_wrapped(|ui| {
                let ov_resp = ui.selectable_value(&mut app.plot_tab, Self::OVERVIEW, "Error vs Spec");
                crate::theme::novice_datatip(
                    &ov_resp,
                    app.novice_mode,
                    "Error vs Spec",
                    "Displays the Tolerance Gauge showing how each measured calibration point compares against its specification limits.",
                );
                if app.plot_tab == Self::SAMPLES {
                    app.plot_tab = 0;
                }
                let sc_resp = ui.selectable_value(&mut app.plot_tab, 0, "Sample Chart");
                crate::theme::novice_datatip(
                    &sc_resp,
                    app.novice_mode,
                    "Sample Chart",
                    "Plots individual measurement samples over time or sample index for the active or selected calibration point.",
                );
                let pct_resp = ui.selectable_value(
                    &mut app.plot_tab,
                    1,
                    format!("% Total Uncert ({} pts)", app.completed_results.len()),
                );
                crate::theme::novice_datatip(
                    &pct_resp,
                    app.novice_mode,
                    "% Total Uncertainty Chart",
                    "Bar chart showing every completed test point's error as a percentage of total RSS uncertainty.",
                );
                if !app.novice_mode {
                    ui.selectable_value(&mut app.plot_tab, 2, "Constant Shifts");
                }
                let thp_resp = ui.selectable_value(&mut app.plot_tab, Self::THP_ENV, "Environment (THP)");
                crate::theme::novice_datatip(
                    &thp_resp,
                    app.novice_mode,
                    "Environment (THP)",
                    "Tracks ambient lab temperature, relative humidity, and barometric pressure recorded during the run.",
                );

                if app.plot_tab == Self::OVERVIEW {
                    ui.separator();
                    if !app.novice_mode {
                        ui.selectable_value(&mut app.gum_view_mode, 1, "GUM + Monte Carlo");
                    }
                    let tg_resp = ui.selectable_value(&mut app.gum_view_mode, 0, "Tolerance Gauge");
                    crate::theme::novice_datatip(
                        &tg_resp,
                        app.novice_mode,
                        "Tolerance Gauge",
                        "Visual pass/fail gauge showing the selected point's error and uncertainty relative to the instrument specification.",
                    );
                    if app.gum_view_mode == 1 {
                        ui.separator();
                        if active_point_is_zero {
                            draw_pill(
                                ui,
                                "SI Units (Zero Pt)",
                                pal.accent_fg(),
                                pal.accent_soft_bg,
                            );
                        } else {
                            ui.selectable_value(&mut app.gum_hist_in_ppm, true, "ppm");
                            ui.selectable_value(&mut app.gum_hist_in_ppm, false, "SI Units");
                        }
                        ui.checkbox(&mut app.show_spec_lines, "±Spec");
                        if app.phase_status.3
                            && app.selected_result_idx.is_some()
                            && (!app.live_pre_samples.is_empty()
                                || !app.live_post_samples.is_empty())
                            && ui.button("Follow Live Capture").clicked()
                        {
                            app.follow_live();
                        }
                        if let Some(sel_pt) = app
                            .focused_result_idx()
                            .map(|i| app.completed_results[i].clone())
                        {
                            let has_stage =
                                stage_stats(&sel_pt, app.results_stage_as_returned).is_some();
                            if ui
                                .add_enabled(
                                    has_stage,
                                    egui::Button::new("Export Suncal (.yaml)"),
                                )
                                .on_hover_text(
                                    "Exports the selected point and stage's Type A + Type B uncertainty budget to a Sandia PSL Suncal-compatible .yaml project file",
                                )
                                .clicked()
                            {
                                app.export_suncal_yaml_only_for_point(&sel_pt);
                            }
                        }
                    }
                } else if app.plot_tab == Self::SAMPLES {
                    ui.separator();
                    ui.checkbox(&mut app.overlay_both_stages, "Overlay both stages");
                    ui.separator();
                    if ui
                        .checkbox(&mut show_uncert_bars, "±Total Uncert")
                        .on_hover_text(
                            "Plot per-datapoint error bars using RSS Total Uncertainty sqrt(UUT_Spec² + DMM_Uncert²)",
                        )
                        .changed()
                    {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(uncert_bar_id, show_uncert_bars));
                    }
                } else if app.plot_tab == 0 {
                    ui.separator();
                    if app.selected_result_idx.is_some() {
                        ui.checkbox(&mut app.overlay_both_stages, "Overlay both stages");
                    }
                    let strip_is_zero = app
                        .selected_result_idx
                        .and_then(|i| app.completed_results.get(i))
                        .map(|r| {
                            let fs = infer_zero_range_full_scale_si(&r.function, &r.range_token, &r.unit);
                            r.is_zero_point()
                                || !pandora_core::datalogger::signal_supports_relative_ppm(
                                    r.nominal,
                                    Some(fs),
                                )
                        })
                        .or_else(|| {
                            app.live_pre_samples
                                .first()
                                .or_else(|| app.live_post_samples.first())
                                .map(|s| {
                                    let fs = infer_zero_range_full_scale_si(&s.function, &s.point_label, "");
                                    !pandora_core::datalogger::signal_supports_relative_ppm(
                                        s.nominal,
                                        Some(fs),
                                    )
                                })
                        })
                        .unwrap_or(false);
                    if strip_is_zero {
                        draw_pill(
                            ui,
                            "SI Units (Zero Pt)",
                            pal.accent_fg(),
                            pal.accent_soft_bg,
                        );
                    } else {
                        ui.checkbox(&mut app.plot_y_ppm, "ppm");
                    }
                    ui.label(RichText::new("X:").small().color(pal.text_secondary));
                    let is_samples = !app.plot_x_elapsed;
                    let is_elapsed = app.plot_x_elapsed
                        && app.graph_time_axis_mode
                            == pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch;
                    let is_timestamp = app.plot_x_elapsed
                        && app.graph_time_axis_mode
                            == pandora_core::GraphTimeAxisMode::Timestamp;
                    if ui.selectable_label(is_samples, "Samples").clicked() && !is_samples {
                        app.plot_x_elapsed = false;
                        app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                    }
                    if ui.selectable_label(is_elapsed, "Elapsed").clicked() && !is_elapsed {
                        app.plot_x_elapsed = true;
                        app.graph_time_axis_mode =
                            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch;
                        app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                    }
                    if ui.selectable_label(is_timestamp, "Timestamp").clicked() && !is_timestamp {
                        app.plot_x_elapsed = true;
                        app.graph_time_axis_mode = pandora_core::GraphTimeAxisMode::Timestamp;
                        app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                    }
                    if ui
                        .checkbox(&mut show_uncert_bars, "±Total Uncert")
                        .on_hover_text(
                            "Plot per-datapoint error bars using RSS Total Uncertainty sqrt(UUT_Spec² + DMM_Uncert²)",
                        )
                        .changed()
                    {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(uncert_bar_id, show_uncert_bars));
                    }
                    ui.checkbox(&mut app.show_spec_lines, "±Spec");
                    ui.checkbox(&mut app.show_sigma_band, "±1σ");
                    ui.checkbox(&mut app.show_drift_line, "Drift");
                    ui.checkbox(&mut app.show_temp_overlay, "ΔT");

                    if let Some(sel_idx) = app.selected_result_idx {
                        if let Some(r) = app.completed_results.get(sel_idx) {
                            draw_pill(
                                ui,
                                &format!(
                                    "#{}: {} {}",
                                    r.index + 1,
                                    r.human_function_name(),
                                    r.clean_test_point(false)
                                ),
                                Color32::WHITE,
                                pal.accent,
                            );
                        }
                        let fl_resp = ui.button("Follow Live Stream");
                        crate::theme::novice_datatip(
                            &fl_resp,
                            app.novice_mode,
                            "Follow Live Stream",
                            "Unpins the selected point to track incoming live readings and automatically scrolls the results table to the newest row.",
                        );
                        if fl_resp.clicked() {
                            app.follow_live();
                        }
                    }
                }
            });

            ui.add_space(4.0);
            match app.plot_tab {
                0 | Self::SAMPLES => Self::show_strip_chart(app, ui, pal),
                1 => Self::show_pct_spec_bars(app, ui, pal),
                2 => Self::show_vault_shift_plot(app, ui, pal),
                Self::THP_ENV => Self::show_thp_env_plot(app, ui, pal),
                _ => Self::show_point(app, ui, pal),
            }
        });
    }

    fn show_point(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        // Keep the live capture view consistent across all measurements whenever a run is active
        // and the operator is following live (no pinned completed row). Without this, the first
        // measurement renders the live strip chart while `completed_results` is empty, and the
        // second measurement abruptly swaps it out once `focused_result_idx()` becomes `Some(0)`.
        if app.plot_tab == Self::OVERVIEW
            && app.phase_status.3
            && app.selected_result_idx.is_none()
            && (!app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty())
        {
            if app.gum_view_mode == 1 {
                Self::show_live_gum_mc_plot(app, ui, pal);
            } else {
                Self::show_strip_chart(app, ui, pal);
            }
            return;
        }

        let Some(r) = app
            .focused_result_idx()
            .map(|i| app.completed_results[i].clone())
        else {
            if !app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty() {
                if app.plot_tab == Self::OVERVIEW && app.gum_view_mode == 1 {
                    Self::show_live_gum_mc_plot(app, ui, pal);
                } else {
                    Self::show_strip_chart(app, ui, pal);
                }
                return;
            }
            ui.heading(
                RichText::new("Error vs Specification & Point Inspection")
                    .color(pal.table_chart_title),
            );
            ui.label(
                RichText::new(
                    "Completed calibration points appear here with ±U(k=2) uncertainty bars against ±30% / ±60% / ±100% specification limits.",
                )
                .color(pal.text_muted),
            );
            return;
        };

        let detail = app.plot_tab == Self::SAMPLES;
        let as_returned = app.results_stage_as_returned;
        let before = &r.pre_stats;
        let after = r.post_stats.as_ref();
        let selected = stage_stats(&r, as_returned);

        let is_datron = app.config.calibrator_family.is_datron();
        let cal_fn = match r.function.to_ascii_uppercase().as_str() {
            "ACV" => pandora_instruments::CalFunction::AcVolts,
            "OHM" | "OHM4W" => pandora_instruments::CalFunction::Resistance4W,
            "OHM2W" => pandora_instruments::CalFunction::Resistance2W,
            "DCI" => pandora_instruments::CalFunction::DcCurrent,
            "ACI" => pandora_instruments::CalFunction::AcCurrent,
            _ => pandora_instruments::CalFunction::DcVolts,
        };
        let human_range = if is_datron {
            pandora_instruments::units::human_datron_range_label(cal_fn, &r.range_token)
        } else {
            pandora_instruments::units::human_calibrator_range_label(&r.range_token)
        };
        // Point, stage, signed error, uncertainty, applicable limit and verdict, together.
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{}  ({})",
                    r.clean_test_point(false),
                    r.human_function_name()
                ))
                .size(17.5)
                .strong(),
            );
            draw_pill(
                ui,
                &format!("Point #{} • {}", r.index + 1, human_range),
                pal.accent_fg(),
                pal.accent_soft_bg,
            );
            draw_pill(ui, stage_label(as_returned), Color32::WHITE, pal.accent);
            match selected {
                Some(st) => {
                    let verdict = r.stage_verdict(st);
                    draw_pill(
                        ui,
                        verdict.short_label(),
                        Color32::WHITE,
                        verdict_color(verdict, pal),
                    );
                }
                None => {
                    draw_pill(ui, "NO DATA", pal.text_primary, pal.card_alt_bg);
                }
            }
        });
        if r.is_skipped() {
            ui.add_space(14.0);
            let reason = r.skip_reason_text().unwrap_or("Skipped");
            ui.label(
                RichText::new(format!(
                    "Point #{} was skipped and has no measurement reading ({reason}).",
                    r.index + 1
                ))
                .size(14.0)
                .color(pal.text_secondary),
            );
            return;
        }
        let Some(selected) = selected else {
            ui.add_space(14.0);
            ui.label(
                RichText::new(format!(
                    "Point #{} has no As-Returned reading. Choose As-Found to see its measurement.",
                    r.index + 1
                ))
                .size(14.0)
                .color(pal.text_secondary),
            );
            return;
        };
        let err_disp = r.format_error_with_unit(selected, false);
        let u_meas = r.format_dmm_unc_with_unit(selected, false);
        let spec_disp = r.format_uut_spec_with_unit(selected, false);
        let tot_disp = r.format_total_unc_with_unit(selected, false);
        let tur = r
            .stage_tur(selected)
            .map(|t| format!("  •  TUR {t:.2}:1"))
            .unwrap_or_default();
        let (zero_fs_si, spec_abs_si, z_scale, z_unit, z_dec) = zero_point_si_meta(
            &r.function,
            &r.range_token,
            &r.unit,
            r.spec_ppm,
            selected.zero_ref_scale,
            selected.mean.abs(),
        );
        let is_zero = r.is_zero_point()
            || !pandora_core::datalogger::signal_supports_relative_ppm(r.nominal, Some(zero_fs_si));
        let median_disp = if is_zero {
            format!("{:+.z_dec$} {z_unit}", selected.median / z_scale)
        } else {
            format!("{:+.2} ppm", selected.median_ppm)
        };
        ui.horizontal_wrapped(|ui| {
            for (name, value) in [
                ("Error", err_disp),
                ("DMM uncert.", u_meas),
                ("Limit (UUT spec)", spec_disp),
            ] {
                ui.label(RichText::new(name).color(pal.text_muted));
                ui.label(RichText::new(value).monospace().size(15.0).strong());
                ui.add_space(10.0);
            }
            ui.label(
                RichText::new(format!(
                    "Median {median_disp}  •  Total (RSS) {tot_disp}{tur}  •  kept {}, rejected {}",
                    selected.effective_kept_count(),
                    selected.effective_discarded_count(),
                ))
                .size(12.0)
                .color(pal.text_secondary),
            );
        });

        if detail {
            ui.add_space(3.0);
            let overlay = app.overlay_both_stages;
            let before_kept: Vec<f64> = if is_zero {
                before.readings.iter().map(|&v| v / z_scale).collect()
            } else {
                before.errors_ppm.clone()
            };
            let before_rej: Vec<f64> = if is_zero {
                before
                    .discarded_readings
                    .iter()
                    .map(|&v| v / z_scale)
                    .collect()
            } else {
                before.discarded_errors_ppm.clone()
            };
            let after_kept: Vec<f64> = after
                .map(|ps| {
                    if is_zero {
                        ps.readings.iter().map(|&v| v / z_scale).collect()
                    } else {
                        ps.errors_ppm.clone()
                    }
                })
                .unwrap_or_default();
            let after_rej: Vec<f64> = after
                .map(|ps| {
                    if is_zero {
                        ps.discarded_readings.iter().map(|&v| v / z_scale).collect()
                    } else {
                        ps.discarded_errors_ppm.clone()
                    }
                })
                .unwrap_or_default();

            let show_pre = (!as_returned || overlay) && !before_kept.is_empty();
            let show_post = (as_returned || overlay) && !after_kept.is_empty();

            let show_uncert_bars = ui.ctx().data(|d| {
                d.get_temp::<bool>(egui::Id::new("cal5700_show_total_uncert_bars"))
                    .unwrap_or(true)
            });
            let spec_plot = if is_zero {
                (spec_abs_si / z_scale).max(1e-9)
            } else {
                r.spec_ppm.abs()
            };
            let pre_tot_u = if show_uncert_bars {
                if is_zero {
                    let u_si = (r.total_uncertainty_ppm(before).abs() * 1e-6)
                        * r.zero_scale(before).max(zero_fs_si);
                    (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                } else {
                    r.total_uncertainty_ppm(before).abs()
                }
            } else {
                0.0
            };
            let post_tot_u = if show_uncert_bars {
                after.map_or(0.0, |ps| {
                    if is_zero {
                        let u_si = (r.total_uncertainty_ppm(ps).abs() * 1e-6)
                            * r.zero_scale(ps).max(zero_fs_si);
                        (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                    } else {
                        r.total_uncertainty_ppm(ps).abs()
                    }
                })
            } else {
                0.0
            };
            let n_total = (before_rej.len() + before_kept.len())
                .max(after_rej.len() + after_kept.len())
                .max(4) as f64;
            let min_half = if is_zero {
                spec_plot.max(1e-6)
            } else {
                spec_plot.max(0.5)
            };
            let mut peak_abs = min_half;
            for &v in before_kept.iter().chain(before_rej.iter()) {
                if v.is_finite() {
                    peak_abs = peak_abs.max(v.abs() + pre_tot_u);
                }
            }
            if after.is_some() {
                for &v in after_kept.iter().chain(after_rej.iter()) {
                    if v.is_finite() {
                        peak_abs = peak_abs.max(v.abs() + post_tot_u);
                    }
                }
            }
            let y_std = pandora_core::RangePointResult::nice_standard_symmetric_bound_with_floor(
                peak_abs,
                if is_zero { 1e-6 } else { 0.05 },
            );
            let y_lo = -y_std;
            let y_hi = y_std;
            let detail_nonce = ((r.index as u64) << 8)
                ^ (as_returned as u64)
                ^ ((app.overlay_both_stages as u64) << 1)
                ^ ((show_uncert_bars as u64) << 20)
                ^ ((is_zero as u64) << 21)
                ^ app.cal72_plot_bounds_nonce;

            let unit_lbl = if is_zero {
                z_unit.clone()
            } else {
                "ppm".to_string()
            };
            let unit_dec = if is_zero { z_dec } else { 2 };
            let hover_unit = unit_lbl.clone();

            with_subtle_plot_grid(ui, pal, |ui| {
                let plot_h = (ui.available_height() - 38.0).max(60.0);
                let plot = interactive_plot("point_samples_detail", detail_nonce);
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    {
                        use crate::theme::LegendGlyph;
                        let mut entries: Vec<(LegendGlyph, &str)> = Vec::new();
                        if app.show_spec_lines && spec_plot > 0.0 {
                            entries.push((LegendGlyph::DashedLine(pal.bad), "±UUT Spec"));
                        }
                        entries.push((LegendGlyph::FilledCircle(pal.pass), "As-Found"));
                        if after.is_some() {
                            entries.push((LegendGlyph::FilledCircle(pal.good), "As-Returned"));
                        }
                        if !before.discarded_readings.is_empty() {
                            entries.push((
                                LegendGlyph::OpenCircle(pal.text_muted),
                                "Rejected Settling",
                            ));
                        }
                        crate::theme::draw_external_legend(ui, pal, &entries);
                    }
                    ui.add_space(2.0);
                    let y_title = if is_zero {
                    format!("Measured Zero [{unit_lbl}]")
                } else {
                    "Error [ppm]".to_string()
                };
                let spec_tick_opt = (app.show_spec_lines && spec_plot > 0.0).then_some(spec_plot);
                let detail_resp = plot
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(plot_h, spec_tick_opt))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(spec_tick_opt))
                    .y_axis_min_width(52.0)
                    .x_axis_label("Reading Index")
                    .y_axis_label(y_title)
                    .label_formatter(move |name, val| {
                        if name.is_empty() {
                            format!("Reading #{:.0}\n{:+.unit_dec$} {hover_unit}", val.x, val.y)
                        } else {
                            format!(
                                "{name}\nReading #{:.0}: {:+.unit_dec$} {hover_unit}",
                                val.x, val.y
                            )
                        }
                    })
                    .show(ui, |p| {
                        apply_time_plot_zoom_and_bounds(
                            p,
                            "point_samples_detail",
                            detail_nonce,
                            (0.0, n_total + 1.0),
                            (y_lo, y_hi),
                            None,
                            None,
                        );
                        p.hline(
                            HLine::new(0.0)
                                .color(pal.border_strong)
                                .style(LineStyle::Dashed { length: 4.0 }),
                        );
                        if app.show_spec_lines && spec_plot > 0.0 {
                            p.hline(
                                HLine::new(spec_plot)
                                    .name(format!("±UUT Spec (±{spec_plot:.unit_dec$} {unit_lbl})"))
                                    .color(pal.bad)
                                    .width(1.4_f32)
                                    .style(LineStyle::Dashed { length: 7.0 }),
                            );
                            p.hline(
                                HLine::new(-spec_plot)
                                    .color(pal.bad)
                                    .width(1.4_f32)
                                    .style(LineStyle::Dashed { length: 7.0 }),
                            );
                        }
                        if show_pre {
                            let rej = before_rej.len();
                            if rej > 0 {
                                let rej_pts: Vec<[f64; 2]> = before_rej
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &v)| [(i + 1) as f64, v])
                                    .collect();
                                p.points(
                                    Points::new(rej_pts)
                                        .name(format!("Rejected Settling (m={rej})"))
                                        .color(pal.text_muted)
                                        .radius(4.0_f32)
                                        .shape(MarkerShape::Cross),
                                );
                            }
                            let n = before_kept.len();
                            let x0 = (rej + 1) as f64;
                            let x1 = (rej + n) as f64;
                            let pre_mean = if is_zero {
                                before.mean / z_scale
                            } else {
                                before.mean_ppm
                            };
                            let pre_sigma = if is_zero {
                                before.stdev_si() / z_scale
                            } else {
                                before.stdev_ppm
                            };
                            if n >= 2 && pre_sigma > 0.0 && !show_post {
                                let poly = vec![
                                    [x0, pre_mean - pre_sigma],
                                    [x1, pre_mean - pre_sigma],
                                    [x1, pre_mean + pre_sigma],
                                    [x0, pre_mean + pre_sigma],
                                ];
                                p.polygon(
                                    Polygon::new(PlotPoints::from(poly))
                                        .name(format!("As-Found ±1σ Band [{unit_lbl}]"))
                                        .fill_color(pal.pass.gamma_multiply(0.16))
                                        .stroke(egui::Stroke::new(
                                            0.8_f32,
                                            pal.pass.gamma_multiply(0.45),
                                        )),
                                );
                                p.hline(
                                    HLine::new(pre_mean)
                                        .name(format!(
                                            "As-Found Mean ({pre_mean:+.unit_dec$} {unit_lbl})"
                                        ))
                                        .color(pal.pass)
                                        .width(1.6_f32)
                                        .style(LineStyle::Dashed { length: 5.0 }),
                                );
                            }
                            let pts: Vec<[f64; 2]> = before_kept
                                .iter()
                                .enumerate()
                                .map(|(i, &v)| [(rej + i + 1) as f64, v])
                                .collect();
                            if pre_tot_u > 0.0 {
                                Self::draw_vertical_error_bars(
                                    p,
                                    &pts,
                                    pre_tot_u,
                                    0.14,
                                    pal.pass.gamma_multiply(0.58),
                                    Some(&format!(
                                        "±Total Uncert (±{pre_tot_u:.unit_dec$} {unit_lbl})"
                                    )),
                                );
                            }
                            p.points(
                                Points::new(pts)
                                    .name(format!("As-Found Readings (n={})", before_kept.len()))
                                    .color(pal.pass)
                                    .radius(4.8_f32)
                                    .shape(MarkerShape::Diamond),
                            );
                        }
                        if show_post {
                            if let Some(ps) = after {
                                let rej = after_rej.len();
                                if rej > 0 && !show_pre {
                                    let rej_pts: Vec<[f64; 2]> = after_rej
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &v)| [(i + 1) as f64, v])
                                        .collect();
                                    p.points(
                                        Points::new(rej_pts)
                                            .name(format!("Rejected Settling (m={rej})"))
                                            .color(pal.text_muted)
                                            .radius(4.0_f32)
                                            .shape(MarkerShape::Cross),
                                    );
                                }
                                let n = after_kept.len();
                                let x0 = (rej + 1) as f64;
                                let x1 = (rej + n) as f64;
                                let post_mean = if is_zero {
                                    ps.mean / z_scale
                                } else {
                                    ps.mean_ppm
                                };
                                let post_sigma = if is_zero {
                                    ps.stdev_si() / z_scale
                                } else {
                                    ps.stdev_ppm
                                };
                                if n >= 2 && post_sigma > 0.0 {
                                    let poly = vec![
                                        [x0, post_mean - post_sigma],
                                        [x1, post_mean - post_sigma],
                                        [x1, post_mean + post_sigma],
                                        [x0, post_mean + post_sigma],
                                    ];
                                    p.polygon(
                                        Polygon::new(PlotPoints::from(poly))
                                            .name(format!("As-Returned ±1σ Band [{unit_lbl}]"))
                                            .fill_color(pal.good.gamma_multiply(0.16))
                                            .stroke(egui::Stroke::new(
                                                0.8_f32,
                                                pal.good.gamma_multiply(0.45),
                                            )),
                                    );
                                    p.hline(
                                        HLine::new(post_mean)
                                            .name(format!(
                                                "As-Returned Mean ({post_mean:+.unit_dec$} {unit_lbl})"
                                            ))
                                            .color(pal.good)
                                            .width(1.6_f32)
                                            .style(LineStyle::Dashed { length: 5.0 }),
                                    );
                                }
                                let pts: Vec<[f64; 2]> = after_kept
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &v)| [(rej + i + 1) as f64, v])
                                    .collect();
                                if post_tot_u > 0.0 {
                                    Self::draw_vertical_error_bars(
                                        p,
                                        &pts,
                                        post_tot_u,
                                        0.14,
                                        pal.good.gamma_multiply(0.58),
                                        (!show_pre)
                                            .then(|| {
                                                format!(
                                                    "±Total Uncert (±{post_tot_u:.unit_dec$} {unit_lbl})"
                                                )
                                            })
                                            .as_deref(),
                                    );
                                }
                                p.points(
                                    Points::new(pts)
                                        .name(format!("As-Returned Readings (n={n})"))
                                        .color(pal.good)
                                        .radius(5.0_f32)
                                        .shape(MarkerShape::Circle),
                                );
                            }
                        }
                    });
                draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &detail_resp.response,
                    "point_samples_detail",
                    detail_nonce,
                );
                });
            });
        } else if app.gum_view_mode == 1 {
            Self::show_gum_mc_plot(app, &r, as_returned, ui, pal);
        } else {
            // KPI Row + Cleveland Dot-and-Interval Tolerance Gauge
            ui.add_space(4.0);
            let gauge_unit = if is_zero { z_unit.as_str() } else { "ppm" };
            let gauge_dec = if is_zero { z_dec } else { 2 };
            let pre_u_ppm = r
                .measurement_uncert_ppm(before)
                .unwrap_or(before.expanded_u_k2_ppm);
            let pre_mean_g = if is_zero {
                before.mean / z_scale
            } else {
                before.mean_ppm
            };
            let pre_u_g = if is_zero {
                ((pre_u_ppm.abs() * 1e-6) * r.zero_scale(before).max(zero_fs_si)) / z_scale
            } else {
                pre_u_ppm
            };
            let tot_u_g = if is_zero {
                let u_si = (r.total_uncertainty_ppm(selected).abs() * 1e-6)
                    * r.zero_scale(selected).max(zero_fs_si);
                (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
            } else {
                r.total_uncertainty_ppm(selected)
            };
            let spec_u_g = if is_zero {
                spec_abs_si / z_scale
            } else {
                r.spec_ppm
            };

            if ui.available_height() >= 175.0 {
                ui.columns(3, |cols| {
                    cols[0].weak(if is_zero {
                        "As-Found (Zero Offset ± DMM Uncert., k=2)"
                    } else {
                        "As-Found (Rel. Dev. ± DMM Uncert., k=2)"
                    });
                    let pre_txt = if before.readings.is_empty() {
                        "—".to_string()
                    } else {
                        format!("{pre_mean_g:+.gauge_dec$} ± {pre_u_g:.gauge_dec$} {gauge_unit}")
                    };
                    cols[0].label(
                        RichText::new(pre_txt)
                            .monospace()
                            .size(20.0)
                            .strong()
                            .color(pal.pass),
                    );

                    cols[1].weak(if is_zero {
                        "As-Returned (Zero Offset ± DMM Uncert., k=2)"
                    } else {
                        "As-Returned (Rel. Dev. ± DMM Uncert., k=2)"
                    });
                    let post_txt = match after.filter(|s| !s.readings.is_empty()) {
                        Some(ps) => {
                            let post_u_ppm =
                                r.measurement_uncert_ppm(ps).unwrap_or(ps.expanded_u_k2_ppm);
                            let post_m_g = if is_zero {
                                ps.mean / z_scale
                            } else {
                                ps.mean_ppm
                            };
                            let post_u_g = if is_zero {
                                ((post_u_ppm.abs() * 1e-6) * r.zero_scale(ps).max(zero_fs_si))
                                    / z_scale
                            } else {
                                post_u_ppm
                            };
                            format!("{post_m_g:+.gauge_dec$} ± {post_u_g:.gauge_dec$} {gauge_unit}")
                        }
                        None => "No reading".to_string(),
                    };
                    cols[1].label(
                        RichText::new(post_txt)
                            .monospace()
                            .size(22.0)
                            .strong()
                            .color(pal.good),
                    );

                    cols[2].weak(format!(
                        "Total Uncertainty (RSS: UUT ±{spec_u_g:.gauge_dec$} {gauge_unit} & DMM)"
                    ));
                    cols[2].label(
                        RichText::new(format!("±{tot_u_g:.gauge_dec$} {gauge_unit}"))
                            .monospace()
                            .size(20.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                });
            }

            ui.add_space(4.0);
            let spec = tot_u_g.abs().max(1e-6);
            let mut lo = -spec * 1.18;
            let mut hi = spec * 1.18;
            for s in std::iter::once(before)
                .chain(after)
                .filter(|s| !s.readings.is_empty())
            {
                let u_ppm = r.measurement_uncert_ppm(s).unwrap_or(s.expanded_u_k2_ppm);
                let (m_g, u_g) = if is_zero {
                    (
                        s.mean / z_scale,
                        ((u_ppm.abs() * 1e-6) * r.zero_scale(s).max(zero_fs_si)) / z_scale,
                    )
                } else {
                    (s.mean_ppm, u_ppm)
                };
                lo = lo.min(m_g - u_g - 0.08 * spec);
                hi = hi.max(m_g + u_g + 0.08 * spec);
            }
            let half_sym = lo.abs().max(hi.abs());
            lo = -half_sym;
            hi = half_sym;
            let span = (hi - lo).max(1e-9);

            let gauge_h = ui.available_height().clamp(68.0, 96.0);
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), gauge_h),
                egui::Sense::hover(),
            );
            let pad_x = 46.0_f32;
            let x = |v: f64| -> f32 {
                rect.left()
                    + pad_x
                    + (((v - lo) / span).clamp(0.0, 1.0) as f32)
                        * (rect.width() - 2.0 * pad_x).max(10.0)
            };
            let y_mid = rect.center().y + 1.0;
            let band_half_h = 11.5_f32;
            let painter = ui.painter();

            // Nested Cleveland tolerance zones: ±100% Spec -> ±60% Pass -> ±30% Good
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(-spec), y_mid - band_half_h),
                    egui::pos2(x(spec), y_mid + band_half_h),
                ),
                3.0,
                pal.weak
                    .gamma_multiply(if pal.is_dark { 0.16 } else { 0.14 }),
            );
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(-0.60 * spec), y_mid - band_half_h),
                    egui::pos2(x(0.60 * spec), y_mid + band_half_h),
                ),
                2.0,
                pal.pass
                    .gamma_multiply(if pal.is_dark { 0.20 } else { 0.16 }),
            );
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(-0.30 * spec), y_mid - band_half_h),
                    egui::pos2(x(0.30 * spec), y_mid + band_half_h),
                ),
                2.0,
                pal.good
                    .gamma_multiply(if pal.is_dark { 0.26 } else { 0.22 }),
            );
            painter.rect_stroke(
                egui::Rect::from_min_max(
                    egui::pos2(x(-spec), y_mid - band_half_h),
                    egui::pos2(x(spec), y_mid + band_half_h),
                ),
                3.0,
                egui::Stroke::new(1.1_f32, pal.border_strong),
                egui::StrokeKind::Inside,
            );

            // Baseline axis + crisp ticks at `-Spec`, `0.00` (always labeled!), and `+Spec`
            painter.line_segment(
                [egui::pos2(x(lo), y_mid), egui::pos2(x(hi), y_mid)],
                egui::Stroke::new(1.0_f32, pal.border),
            );
            for (val, txt, col) in [
                (-spec, format!("-{spec:.gauge_dec$} {gauge_unit}"), pal.bad),
                (
                    0.0,
                    format!("{:.gauge_dec$} {gauge_unit}", 0.0_f64),
                    pal.text_primary,
                ),
                (spec, format!("+{spec:.gauge_dec$} {gauge_unit}"), pal.bad),
            ] {
                let px = x(val);
                painter.line_segment(
                    [
                        egui::pos2(px, y_mid - band_half_h - 3.0),
                        egui::pos2(px, y_mid + band_half_h + 3.0),
                    ],
                    egui::Stroke::new(if val == 0.0 { 1.4_f32 } else { 1.1_f32 }, col),
                );
                painter.text(
                    egui::pos2(px, rect.bottom() - 1.0),
                    egui::Align2::CENTER_BOTTOM,
                    txt,
                    egui::FontId::monospace(12.0),
                    col,
                );
            }

            // Draw As-Found & As-Left dot-and-interval markers with `±U(k=2)` whiskers
            for (lbl, stats_opt, y_row, lbl_dy, color, filled) in [
                (
                    "As-Found",
                    Some(before),
                    y_mid + 4.5,
                    13.5_f32,
                    pal.pass,
                    false,
                ),
                ("As-Returned", after, y_mid - 4.5, -17.0_f32, pal.good, true),
            ] {
                if let Some(s) = stats_opt.filter(|s| !s.readings.is_empty()) {
                    let u_ppm = r.measurement_uncert_ppm(s).unwrap_or(s.expanded_u_k2_ppm);
                    let (m_g, u_g) = if is_zero {
                        (
                            s.mean / z_scale,
                            ((u_ppm.abs() * 1e-6) * r.zero_scale(s).max(zero_fs_si)) / z_scale,
                        )
                    } else {
                        (s.mean_ppm, u_ppm)
                    };
                    let cx = x(m_g);
                    let lx = x(m_g - u_g);
                    let rx = x(m_g + u_g);
                    painter.line_segment(
                        [egui::pos2(lx, y_row), egui::pos2(rx, y_row)],
                        egui::Stroke::new(1.8_f32, color),
                    );
                    for wx in [lx, rx] {
                        painter.line_segment(
                            [egui::pos2(wx, y_row - 3.5), egui::pos2(wx, y_row + 3.5)],
                            egui::Stroke::new(1.5_f32, color),
                        );
                    }
                    if filled {
                        painter.circle_filled(egui::pos2(cx, y_row), 5.0, color);
                    } else {
                        painter.circle_filled(egui::pos2(cx, y_row), 5.0, pal.card_bg);
                        painter.circle_stroke(
                            egui::pos2(cx, y_row),
                            5.0,
                            egui::Stroke::new(2.0_f32, color),
                        );
                    }
                    painter.text(
                        egui::pos2(cx, y_row + lbl_dy),
                        egui::Align2::CENTER_CENTER,
                        lbl,
                        egui::FontId::proportional(12.0),
                        color,
                    );
                }
            }
        }
    }

    fn show_strip_chart(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let as_returned = app.results_stage_as_returned;
        let overlay = app.overlay_both_stages;
        if let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
        {
            if !overlay && stage_stats(r, as_returned).is_none() {
                ui.label(
                    RichText::new(format!(
                        "Point #{} has no {} reading.",
                        r.index + 1,
                        stage_label(as_returned)
                    ))
                    .size(14.0)
                    .color(pal.text_secondary),
                );
                return;
            }
        }

        let zero_meta_opt: Option<(f64, f64, f64, String, usize)> = if let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
        {
            let st = stage_stats(r, as_returned).unwrap_or(&r.pre_stats);
            let meta = zero_point_si_meta(
                &r.function,
                &r.range_token,
                &r.unit,
                r.spec_ppm,
                st.zero_ref_scale,
                st.mean.abs(),
            );
            if r.is_zero_point()
                || !pandora_core::datalogger::signal_supports_relative_ppm(r.nominal, Some(meta.0))
            {
                Some(meta)
            } else {
                None
            }
        } else if let Some(s0) = app
            .live_pre_samples
            .first()
            .or_else(|| app.live_post_samples.first())
        {
            let max_mag = app
                .live_pre_samples
                .iter()
                .chain(app.live_post_samples.iter())
                .map(|s| s.raw_reading.abs())
                .fold(0.0_f64, f64::max);
            let meta = zero_point_si_meta(
                &s0.function,
                &s0.point_label,
                "",
                s0.spec_ppm,
                None,
                max_mag,
            );
            if !pandora_core::datalogger::signal_supports_relative_ppm(s0.nominal, Some(meta.0)) {
                Some(meta)
            } else {
                None
            }
        } else {
            None
        };

        let is_strip_zero = zero_meta_opt.is_some();
        let use_ppm = app.plot_y_ppm && !is_strip_zero;
        let (zero_fs_si, spec_abs_si, z_scale, z_unit, z_dec) =
            zero_meta_opt
                .clone()
                .unwrap_or((1.0, 3.5e-6, 1.0, "V".to_string(), 6));

        let time_mode = app.graph_time_axis_mode;
        let use_time_x = app.plot_x_elapsed;
        let selected_dt_secs = (app.config.nplc / 60.0).max(0.25);
        let burst_origin_unix = if let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
        {
            let shown_n = stage_stats(r, as_returned)
                .map(|s| s.readings.len())
                .unwrap_or(1);
            let span = (shown_n.saturating_sub(1) as f64) * selected_dt_secs;
            pandora_core::datetime_to_unix_secs(r.completed_at) - span
        } else {
            app.live_burst_origin_utc
                .map(pandora_core::datetime_to_unix_secs)
                .unwrap_or_else(|| pandora_core::datetime_to_unix_secs(chrono::Utc::now()))
        };
        let live_x_span = if let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
        {
            let shown_n = stage_stats(r, as_returned)
                .map(|s| s.readings.len())
                .unwrap_or(2);
            ((shown_n.saturating_sub(1) as f64) * selected_dt_secs).max(5.0)
        } else {
            app.live_pre_samples
                .last()
                .or_else(|| app.live_post_samples.last())
                .map(|s| s.elapsed_secs.max(5.0))
                .unwrap_or(10.0)
        };
        let x_lbl = if use_time_x {
            pandora_core::format_time_axis_label(time_mode, live_x_span, None)
        } else {
            "Sample Number".to_string()
        };
        let y_unit_lbl = if is_strip_zero {
            z_unit.clone()
        } else if use_ppm {
            "ppm".to_string()
        } else if let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
        {
            let u = r.unit.trim();
            if u.eq_ignore_ascii_case("OHM") {
                "Ω".to_string()
            } else if u.is_empty() {
                "V".to_string()
            } else {
                u.to_string()
            }
        } else if let Some(s0) = app
            .live_pre_samples
            .first()
            .or_else(|| app.live_post_samples.first())
        {
            let fn_up = s0.function.trim().to_ascii_uppercase();
            if fn_up.contains("OHM") || fn_up.contains("RES") {
                "Ω".to_string()
            } else if fn_up == "DCI" || fn_up == "ACI" {
                "A".to_string()
            } else {
                "V".to_string()
            }
        } else {
            "unit".to_string()
        };
        let y_lbl = if is_strip_zero {
            format!("Measured Zero [{y_unit_lbl}]")
        } else if use_ppm {
            "Error [ppm]".to_string()
        } else {
            format!("Measured Value [{y_unit_lbl}]")
        };

        let show_uncert_bars = ui.ctx().data(|d| {
            d.get_temp::<bool>(egui::Id::new("cal5700_show_total_uncert_bars"))
                .unwrap_or(true)
        });
        let mut cursor_readout: Option<String> = None;
        let strip_nonce = app.cal72_plot_bounds_nonce
            ^ (app.selected_result_idx.unwrap_or(usize::MAX) as u64)
            ^ ((use_ppm as u64) << 16)
            ^ ((is_strip_zero as u64) << 17)
            ^ ((show_uncert_bars as u64) << 20)
            ^ ((as_returned as u64) << 24)
            ^ ((overlay as u64) << 25)
            ^ ((use_time_x as u64) << 26)
            ^ ((time_mode.is_elapsed() as u64) << 27);

        let strip_spec_tick = if app.show_spec_lines {
            if is_strip_zero {
                Some((spec_abs_si / z_scale).max(1e-9))
            } else if use_ppm {
                app.selected_result_idx
                    .and_then(|i| app.completed_results.get(i))
                    .map(|r| r.spec_ppm)
                    .or_else(|| {
                        app.live_pre_samples
                            .first()
                            .or_else(|| app.live_post_samples.first())
                            .map(|s| s.spec_ppm)
                    })
                    .filter(|&sp| sp > 0.0)
            } else {
                None
            }
        } else {
            None
        };

        let hover_u = y_unit_lbl.clone();
        let hover_dec = if is_strip_zero {
            z_dec
        } else if use_ppm {
            2
        } else {
            7
        };
        let hover_x_time = use_time_x;

        with_subtle_plot_grid(ui, pal, |ui| {
            let strip_h = (ui.available_height() - 38.0).max(60.0);
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                {
                    use crate::theme::LegendGlyph;
                    let mut entries: Vec<(LegendGlyph, &str)> = vec![
                        (LegendGlyph::SolidLine(pal.pass), "As-Found"),
                        (LegendGlyph::SolidLine(pal.good), "As-Returned"),
                    ];
                    if app.show_spec_lines {
                        entries.push((LegendGlyph::DashedLine(pal.bad), "±UUT Spec"));
                    }
                    crate::theme::draw_external_legend(ui, pal, &entries);
                }
                ui.add_space(2.0);
                let mut plot = interactive_plot("cal5700_strip_chart", strip_nonce)
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(strip_h, strip_spec_tick))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(strip_spec_tick))
                    .y_axis_min_width(52.0)
                    .y_axis_label(y_lbl)
                    .label_formatter(move |name, val| {
                        let x_txt = if hover_x_time {
                            let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                                time_mode,
                                val.x,
                                burst_origin_unix,
                            );
                            format!(
                                "{} (Elapsed {})",
                                pandora_core::format_utc_timestamp_full(ts_u),
                                pandora_core::format_elapsed_engineering(el_s)
                            )
                        } else {
                            format!("Sample #{:.0}", val.x)
                        };
                        if name.is_empty() {
                            format!("{x_txt}\n{:+.hover_dec$} {hover_u}", val.y)
                        } else {
                            format!("{name}\n{x_txt}: {:+.hover_dec$} {hover_u}", val.y)
                        }
                    });
                if use_time_x {
                    plot =
                        crate::theme::configure_time_axis_plot(plot, time_mode, live_x_span, None);
                } else {
                    plot = plot.x_axis_label(x_lbl);
                }

                let strip_resp = plot.show(ui, |plot_ui| {
                    let mut x_max = 10.0_f64;
                    let mut y_min = -1.0_f64;
                    let mut y_max = 1.0_f64;
                    if let Some(sel_idx) = app.selected_result_idx {
                        if let Some(r) = app.completed_results.get(sel_idx) {
                            let shown = stage_stats(r, as_returned).unwrap_or(&r.pre_stats);
                            let vals: Vec<f64> = if is_strip_zero {
                                shown.readings.iter().map(|&v| v / z_scale).collect()
                            } else if use_ppm {
                                shown.errors_ppm.clone()
                            } else {
                                shown.readings.clone()
                            };
                            x_max = if use_time_x {
                                ((vals.len().saturating_sub(1) as f64) * selected_dt_secs)
                                    .max(selected_dt_secs)
                                    * 1.05
                            } else {
                                (vals.len().max(2) as f64) + 1.0
                            };
                            let tot_bar = if show_uncert_bars {
                                let u_ppm = r.total_uncertainty_ppm(shown).abs();
                                if is_strip_zero {
                                    let u_si = (u_ppm * 1e-6) * r.zero_scale(shown).max(zero_fs_si);
                                    (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                                } else if use_ppm {
                                    u_ppm
                                } else {
                                    (u_ppm * 1e-6) * r.nominal.abs().max(1e-12)
                                }
                            } else {
                                0.0
                            };
                            if let Some(&v0) = vals.first() {
                                y_min = v0 - tot_bar;
                                y_max = v0 + tot_bar;
                                for &v in &vals {
                                    y_min = y_min.min(v - tot_bar);
                                    y_max = y_max.max(v + tot_bar);
                                }
                            }
                            if is_strip_zero && app.show_spec_lines {
                                let sp_z = (spec_abs_si / z_scale).max(1e-9);
                                y_min = y_min.min(-sp_z * 1.15);
                                y_max = y_max.max(sp_z * 1.15);
                            } else if use_ppm && r.spec_ppm > 0.0 && app.show_spec_lines {
                                y_min = y_min.min(-r.spec_ppm * 1.1);
                                y_max = y_max.max(r.spec_ppm * 1.1);
                            }
                        }
                    } else if !app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty()
                    {
                        if let Some(last) = app
                            .live_pre_samples
                            .last()
                            .or_else(|| app.live_post_samples.last())
                        {
                            let expected_n = last
                                .target_samples
                                .max(last.sample_index + 1)
                                .max(
                                    app.config
                                        .readings_per_point
                                        .saturating_add(app.config.discard_first_readings),
                                )
                                .max(4);
                            x_max = if app.plot_x_elapsed {
                                crate::panels::sequencer::SequencerPanel::quantize_live_y_half_span(
                                    last.elapsed_secs.max(5.0) * 1.15,
                                )
                            } else {
                                (expected_n + 1) as f64
                            };
                        }
                        let mut first = true;
                        let mut max_spec_ppm = 0.0_f64;
                        for s in app
                            .live_pre_samples
                            .iter()
                            .chain(app.live_post_samples.iter())
                        {
                            if s.spec_ppm.is_finite() && s.spec_ppm > 0.0 {
                                max_spec_ppm = max_spec_ppm.max(s.spec_ppm);
                            }
                            let v = if is_strip_zero {
                                s.raw_reading / z_scale
                            } else if use_ppm {
                                s.error_ppm
                            } else {
                                s.raw_reading
                            };
                            let live_tot_bar = if show_uncert_bars {
                                let ref_u = s
                                    .tur
                                    .filter(|&t| t > 0.0)
                                    .map(|t| s.spec_ppm.abs() / t)
                                    .unwrap_or(0.0);
                                let u_ppm = s.spec_ppm.abs().hypot(ref_u);
                                if is_strip_zero {
                                    let u_si = (u_ppm * 1e-6) * zero_fs_si;
                                    (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                                } else if use_ppm {
                                    u_ppm
                                } else {
                                    (u_ppm * 1e-6) * s.nominal.abs().max(1e-12)
                                }
                            } else {
                                0.0
                            };
                            if first {
                                y_min = v - live_tot_bar;
                                y_max = v + live_tot_bar;
                                first = false;
                            } else {
                                y_min = y_min.min(v - live_tot_bar);
                                y_max = y_max.max(v + live_tot_bar);
                            }
                        }
                        if is_strip_zero {
                            let sp_z = (spec_abs_si / z_scale).max(1e-9);
                            let req_half = y_min
                                .abs()
                                .max(y_max.abs())
                                .max(if app.show_spec_lines {
                                    sp_z * 1.25
                                } else {
                                    sp_z * 0.5
                                })
                                .max(1e-6);
                            let q_half =
                                crate::panels::sequencer::SequencerPanel::quantize_live_y_half_span(
                                    req_half,
                                );
                            y_min = -q_half;
                            y_max = q_half;
                        } else if use_ppm {
                            let req_half = y_min
                                .abs()
                                .max(y_max.abs())
                                .max(if app.show_spec_lines && max_spec_ppm > 0.0 {
                                    max_spec_ppm * 1.25
                                } else {
                                    0.5
                                })
                                .max(0.5);
                            let q_half =
                                crate::panels::sequencer::SequencerPanel::quantize_live_y_half_span(
                                    req_half,
                                );
                            y_min = -q_half;
                            y_max = q_half;
                        }
                    }
                    let (final_y_min, final_y_max) = if use_ppm || is_strip_zero {
                        let peak = y_min.abs().max(y_max.abs()).max(1e-6);
                        let sym =
                            pandora_core::RangePointResult::nice_standard_symmetric_bound(peak);
                        (-sym, sym)
                    } else {
                        let pad_y = ((y_max - y_min).abs() * 0.15).max(1e-6);
                        (y_min - pad_y, y_max + pad_y)
                    };
                    let strip_x_bounds = if use_time_x && time_mode.is_timestamp() {
                        (burst_origin_unix, burst_origin_unix + x_max)
                    } else {
                        (0.0, x_max)
                    };
                    crate::theme::apply_time_axis_plot_zoom_and_bounds(
                        plot_ui,
                        "cal5700_strip_chart",
                        strip_nonce,
                        if use_time_x {
                            time_mode
                        } else {
                            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch
                        },
                        strip_x_bounds,
                        (final_y_min, final_y_max),
                        None,
                        None,
                    );
                    if let Some(sel_idx) = app.selected_result_idx {
                        if let Some(r) = app.completed_results.get(sel_idx) {
                            let sample_x = |i: usize| -> f64 {
                                if use_time_x {
                                    let el = (i as f64) * selected_dt_secs;
                                    match time_mode {
                                        pandora_core::GraphTimeAxisMode::Timestamp => {
                                            burst_origin_unix + el
                                        }
                                        pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => el,
                                    }
                                } else {
                                    i as f64 + 1.0
                                }
                            };
                            if !as_returned || overlay {
                                let pre_series: Vec<[f64; 2]> = if is_strip_zero {
                                    r.pre_stats
                                        .readings
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &y)| [sample_x(i), y / z_scale])
                                        .collect()
                                } else if use_ppm {
                                    r.pre_stats
                                        .errors_ppm
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &y)| [sample_x(i), y])
                                        .collect()
                                } else {
                                    r.pre_stats
                                        .readings
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &y)| [sample_x(i), y])
                                        .collect()
                                };
                                let pre_bar = if show_uncert_bars {
                                    let u_ppm = r.total_uncertainty_ppm(&r.pre_stats).abs();
                                    if is_strip_zero {
                                        let u_si = (u_ppm * 1e-6)
                                            * r.zero_scale(&r.pre_stats).max(zero_fs_si);
                                        (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                                    } else if use_ppm {
                                        u_ppm
                                    } else {
                                        (u_ppm * 1e-6) * r.nominal.abs().max(1e-12)
                                    }
                                } else {
                                    0.0
                                };
                                if pre_bar > 0.0 {
                                    Self::draw_vertical_error_bars(
                                        plot_ui,
                                        &pre_series,
                                        pre_bar,
                                        0.14,
                                        pal.pass.gamma_multiply(0.55),
                                        Some(&format!("±Total Uncert [{y_unit_lbl}]")),
                                    );
                                }
                                plot_ui.line(
                                    Line::new(pre_series.clone())
                                        .name(format!("{} As-Found", r.point_label))
                                        .width(2.0_f32)
                                        .color(pal.pass),
                                );
                                plot_ui.points(
                                    Points::new(pre_series.clone())
                                        .name("As-Found Samples")
                                        .radius(4.4_f32)
                                        .shape(MarkerShape::Diamond)
                                        .color(pal.pass),
                                );
                                cursor_readout = update_and_draw_ab_delta_cursors(
                                    plot_ui,
                                    pal,
                                    "cal5700_strip_chart",
                                    &y_unit_lbl,
                                    "rdg",
                                    &pre_series,
                                );

                                if !r.pre_stats.outlier_indices.is_empty() {
                                    let out_pts: Vec<[f64; 2]> = r
                                        .pre_stats
                                        .outlier_indices
                                        .iter()
                                        .filter_map(|&oi| {
                                            let y = if is_strip_zero {
                                                (*r.pre_stats.readings.get(oi)?) / z_scale
                                            } else if use_ppm {
                                                *r.pre_stats.errors_ppm.get(oi)?
                                            } else {
                                                *r.pre_stats.readings.get(oi)?
                                            };
                                            Some([oi as f64 + 1.0, y])
                                        })
                                        .collect();
                                    plot_ui.points(
                                        Points::new(out_pts)
                                            .name("Hampel/MAD Outlier")
                                            .radius(7.0_f32)
                                            .color(pal.bad),
                                    );
                                }
                            }

                            if let Some(ps) =
                                r.post_stats.as_ref().filter(|_| as_returned || overlay)
                            {
                                let post_series: Vec<[f64; 2]> = if is_strip_zero {
                                    ps.readings
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &y)| [sample_x(i), y / z_scale])
                                        .collect()
                                } else if use_ppm {
                                    ps.errors_ppm
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &y)| [sample_x(i), y])
                                        .collect()
                                } else {
                                    ps.readings
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &y)| [sample_x(i), y])
                                        .collect()
                                };
                                let post_bar = if show_uncert_bars {
                                    let u_ppm = r.total_uncertainty_ppm(ps).abs();
                                    if is_strip_zero {
                                        let u_si =
                                            (u_ppm * 1e-6) * r.zero_scale(ps).max(zero_fs_si);
                                        (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                                    } else if use_ppm {
                                        u_ppm
                                    } else {
                                        (u_ppm * 1e-6) * r.nominal.abs().max(1e-12)
                                    }
                                } else {
                                    0.0
                                };
                                if post_bar > 0.0 {
                                    Self::draw_vertical_error_bars(
                                        plot_ui,
                                        &post_series,
                                        post_bar,
                                        0.14,
                                        pal.good.gamma_multiply(0.55),
                                        None,
                                    );
                                }
                                plot_ui.line(
                                    Line::new(post_series.clone())
                                        .name(format!("{} As-Returned", r.point_label))
                                        .width(2.2_f32)
                                        .color(pal.good),
                                );
                                plot_ui.points(
                                    Points::new(post_series)
                                        .name("As-Returned Samples")
                                        .radius(4.4_f32)
                                        .shape(MarkerShape::Circle)
                                        .color(pal.good),
                                );
                            }

                            let active = stage_stats(r, as_returned).unwrap_or(&r.pre_stats);
                            if is_strip_zero {
                                let mean_z = active.mean / z_scale;
                                let sigma_z = active.stdev_si() / z_scale;
                                let spec_z = (spec_abs_si / z_scale).max(1e-9);
                                plot_ui.hline(
                                    HLine::new(mean_z)
                                        .name(format!("Mean [{z_unit}]"))
                                        .color(pal.good),
                                );
                                if app.show_sigma_band
                                    && sigma_z > 0.0
                                    && active.readings.len() >= 2
                                {
                                    let n = active.readings.len() as f64;
                                    let poly = vec![
                                        [1.0, mean_z - sigma_z],
                                        [n, mean_z - sigma_z],
                                        [n, mean_z + sigma_z],
                                        [1.0, mean_z + sigma_z],
                                    ];
                                    plot_ui.polygon(
                                        Polygon::new(PlotPoints::from(poly))
                                            .name(format!("±1σ Band [{z_unit}]"))
                                            .fill_color(pal.weak.gamma_multiply(0.14))
                                            .stroke(egui::Stroke::new(
                                                0.9_f32,
                                                pal.weak.gamma_multiply(0.55),
                                            )),
                                    );
                                }
                                if app.show_spec_lines && spec_z > 0.0 {
                                    plot_ui.hline(
                                        HLine::new(spec_z)
                                            .style(LineStyle::Dashed { length: 8.0 })
                                            .color(pal.bad)
                                            .name(format!("+Spec (+{spec_z:.z_dec$} {z_unit})")),
                                    );
                                    plot_ui.hline(
                                        HLine::new(-spec_z)
                                            .style(LineStyle::Dashed { length: 8.0 })
                                            .color(pal.bad)
                                            .name(format!("-Spec (-{spec_z:.z_dec$} {z_unit})")),
                                    );
                                }
                            } else if use_ppm {
                                plot_ui.hline(
                                    HLine::new(active.mean_ppm)
                                        .name("Mean [ppm]")
                                        .color(pal.good),
                                );
                                if app.show_sigma_band
                                    && active.stdev_ppm > 0.0
                                    && active.errors_ppm.len() >= 2
                                {
                                    let n = active.errors_ppm.len() as f64;
                                    let poly = vec![
                                        [1.0, active.mean_ppm - active.stdev_ppm],
                                        [n, active.mean_ppm - active.stdev_ppm],
                                        [n, active.mean_ppm + active.stdev_ppm],
                                        [1.0, active.mean_ppm + active.stdev_ppm],
                                    ];
                                    plot_ui.polygon(
                                        Polygon::new(PlotPoints::from(poly))
                                            .name("±1σ Band")
                                            .fill_color(pal.weak.gamma_multiply(0.14))
                                            .stroke(egui::Stroke::new(
                                                0.9_f32,
                                                pal.weak.gamma_multiply(0.55),
                                            )),
                                    );
                                }
                                if app.show_spec_lines && r.spec_ppm > 0.0 {
                                    plot_ui.hline(
                                        HLine::new(r.spec_ppm)
                                            .style(LineStyle::Dashed { length: 8.0 })
                                            .color(pal.bad)
                                            .name("+Spec Limit"),
                                    );
                                    plot_ui.hline(
                                        HLine::new(-r.spec_ppm)
                                            .style(LineStyle::Dashed { length: 8.0 })
                                            .color(pal.bad)
                                            .name("-Spec Limit"),
                                    );
                                }
                                if app.show_drift_line
                                    && active.is_trending
                                    && active.errors_ppm.len() >= 2
                                {
                                    let n = active.errors_ppm.len();
                                    let xm = (n - 1) as f64 * 0.5;
                                    let y0 =
                                        active.mean_ppm + active.slope_ppm_per_read * (0.0 - xm);
                                    let y1 = active.mean_ppm
                                        + active.slope_ppm_per_read * ((n - 1) as f64 - xm);
                                    plot_ui.line(
                                        Line::new(vec![[1.0, y0], [n as f64, y1]])
                                            .name("Student-t Settling Trend")
                                            .color(pal.weak),
                                    );
                                }
                            }
                            return;
                        }
                    }

                    // Live streaming burst
                    if !app.live_pre_samples.is_empty() {
                        let pre_pts: Vec<[f64; 2]> = app
                            .live_pre_samples
                            .iter()
                            .map(|s| {
                                let x = if app.plot_x_elapsed {
                                    match time_mode {
                                        pandora_core::GraphTimeAxisMode::Timestamp => {
                                            burst_origin_unix + s.elapsed_secs
                                        }
                                        pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                                            s.elapsed_secs
                                        }
                                    }
                                } else {
                                    (s.sample_index + 1) as f64
                                };
                                let y = if is_strip_zero {
                                    s.raw_reading / z_scale
                                } else if use_ppm {
                                    s.error_ppm
                                } else {
                                    s.raw_reading
                                };
                                [x, y]
                            })
                            .collect();
                        if show_uncert_bars {
                            if let Some(s0) = app.live_pre_samples.first() {
                                let ref_u = s0
                                    .tur
                                    .filter(|&t| t > 0.0)
                                    .map(|t| s0.spec_ppm.abs() / t)
                                    .unwrap_or(0.0);
                                let u_ppm = s0.spec_ppm.abs().hypot(ref_u);
                                let live_bar = if is_strip_zero {
                                    let u_si = (u_ppm * 1e-6) * zero_fs_si;
                                    (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                                } else if use_ppm {
                                    u_ppm
                                } else {
                                    (u_ppm * 1e-6) * s0.nominal.abs().max(1e-12)
                                };
                                let cap_w = (x_max * 0.012).max(0.08);
                                if live_bar > 0.0 {
                                    Self::draw_vertical_error_bars(
                                        plot_ui,
                                        &pre_pts,
                                        live_bar,
                                        cap_w,
                                        pal.pass.gamma_multiply(0.55),
                                        Some(&format!("±Total Uncert [{y_unit_lbl}]")),
                                    );
                                }
                            }
                        }
                        plot_ui.line(
                            Line::new(pre_pts.clone())
                                .name(format!("Live Pre ({})", app.active_point_label))
                                .width(2.0_f32)
                                .color(pal.pass),
                        );
                        plot_ui
                            .points(Points::new(pre_pts.clone()).radius(4.4_f32).color(pal.pass));
                        cursor_readout = update_and_draw_ab_delta_cursors(
                            plot_ui,
                            pal,
                            "cal5700_strip_chart",
                            &y_unit_lbl,
                            if app.plot_x_elapsed { "s" } else { "rdg" },
                            &pre_pts,
                        );

                        if app.show_spec_lines && is_strip_zero {
                            let sp_z = (spec_abs_si / z_scale).max(1e-9);
                            plot_ui.hline(
                                HLine::new(sp_z)
                                    .style(LineStyle::Dashed { length: 8.0 })
                                    .color(pal.bad)
                                    .name(format!("+Spec (+{sp_z:.z_dec$} {z_unit})")),
                            );
                            plot_ui.hline(
                                HLine::new(-sp_z)
                                    .style(LineStyle::Dashed { length: 8.0 })
                                    .color(pal.bad)
                                    .name(format!("-Spec (-{sp_z:.z_dec$} {z_unit})")),
                            );
                        } else if app.show_spec_lines && use_ppm {
                            let sp = app.live_pre_samples[0].spec_ppm;
                            if sp > 0.0 {
                                plot_ui.hline(
                                    HLine::new(sp)
                                        .style(LineStyle::Dashed { length: 8.0 })
                                        .color(pal.bad)
                                        .name("+Spec Limit"),
                                );
                                plot_ui.hline(
                                    HLine::new(-sp)
                                        .style(LineStyle::Dashed { length: 8.0 })
                                        .color(pal.bad)
                                        .name("-Spec Limit"),
                                );
                            }
                        }

                        if app.show_temp_overlay {
                            if let Some(t0) =
                                app.live_pre_samples.first().and_then(|s| s.meter_temp_c)
                            {
                                let t_pts: Vec<[f64; 2]> = app
                                    .live_pre_samples
                                    .iter()
                                    .filter_map(|s| {
                                        let x = if app.plot_x_elapsed {
                                            match time_mode {
                                            pandora_core::GraphTimeAxisMode::Timestamp => {
                                                burst_origin_unix + s.elapsed_secs
                                            }
                                            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                                                s.elapsed_secs
                                            }
                                        }
                                        } else {
                                            (s.sample_index + 1) as f64
                                        };
                                        Some([x, (s.meter_temp_c? - t0) * 10.0])
                                    })
                                    .collect();
                                let dmm_temp_lbl = format!(
                                    "{} ΔT (0.1°C × 10)",
                                    app.config.primary_dmm.short_label()
                                );
                                plot_ui.line(Line::new(t_pts).name(dmm_temp_lbl).color(pal.weak));
                            }
                        }
                    }

                    if !app.live_post_samples.is_empty() {
                        let post_pts: Vec<[f64; 2]> = app
                            .live_post_samples
                            .iter()
                            .map(|s| {
                                let x = if app.plot_x_elapsed {
                                    match time_mode {
                                        pandora_core::GraphTimeAxisMode::Timestamp => {
                                            burst_origin_unix + s.elapsed_secs
                                        }
                                        pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                                            s.elapsed_secs
                                        }
                                    }
                                } else {
                                    (s.sample_index + 1) as f64
                                };
                                let y = if is_strip_zero {
                                    s.raw_reading / z_scale
                                } else if use_ppm {
                                    s.error_ppm
                                } else {
                                    s.raw_reading
                                };
                                [x, y]
                            })
                            .collect();
                        if show_uncert_bars {
                            if let Some(s0) = app.live_post_samples.first() {
                                let ref_u = s0
                                    .tur
                                    .filter(|&t| t > 0.0)
                                    .map(|t| s0.spec_ppm.abs() / t)
                                    .unwrap_or(0.0);
                                let u_ppm = s0.spec_ppm.abs().hypot(ref_u);
                                let live_bar = if is_strip_zero {
                                    let u_si = (u_ppm * 1e-6) * zero_fs_si;
                                    (if u_si > 0.0 { u_si } else { spec_abs_si }) / z_scale
                                } else if use_ppm {
                                    u_ppm
                                } else {
                                    (u_ppm * 1e-6) * s0.nominal.abs().max(1e-12)
                                };
                                let cap_w = (x_max * 0.012).max(0.08);
                                if live_bar > 0.0 {
                                    Self::draw_vertical_error_bars(
                                        plot_ui,
                                        &post_pts,
                                        live_bar,
                                        cap_w,
                                        pal.good.gamma_multiply(0.55),
                                        None,
                                    );
                                }
                            }
                        }
                        plot_ui.line(
                            Line::new(post_pts.clone())
                                .name(format!("Live Post ({})", app.active_point_label))
                                .width(2.2_f32)
                                .color(pal.good),
                        );
                        if app.live_pre_samples.is_empty() {
                            cursor_readout = update_and_draw_ab_delta_cursors(
                                plot_ui,
                                pal,
                                "cal5700_strip_chart",
                                &y_unit_lbl,
                                if app.plot_x_elapsed { "s" } else { "rdg" },
                                &post_pts,
                            );
                            if app.show_spec_lines && is_strip_zero {
                                let sp_z = (spec_abs_si / z_scale).max(1e-9);
                                plot_ui.hline(
                                    HLine::new(sp_z)
                                        .style(LineStyle::Dashed { length: 8.0 })
                                        .color(pal.bad)
                                        .name(format!("+Spec (+{sp_z:.z_dec$} {z_unit})")),
                                );
                                plot_ui.hline(
                                    HLine::new(-sp_z)
                                        .style(LineStyle::Dashed { length: 8.0 })
                                        .color(pal.bad)
                                        .name(format!("-Spec (-{sp_z:.z_dec$} {z_unit})")),
                                );
                            } else if app.show_spec_lines && use_ppm {
                                let sp = app.live_post_samples[0].spec_ppm;
                                if sp > 0.0 {
                                    plot_ui.hline(
                                        HLine::new(sp)
                                            .style(LineStyle::Dashed { length: 8.0 })
                                            .color(pal.bad)
                                            .name("+Spec Limit"),
                                    );
                                    plot_ui.hline(
                                        HLine::new(-sp)
                                            .style(LineStyle::Dashed { length: 8.0 })
                                            .color(pal.bad)
                                            .name("-Spec Limit"),
                                    );
                                }
                            }
                        }
                        plot_ui.points(Points::new(post_pts).radius(4.4_f32).color(pal.good));
                    }
                });
                draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &strip_resp.response,
                    "cal5700_strip_chart",
                    strip_nonce,
                );
            });
        });
        if let Some(delta_txt) = cursor_readout {
            ui.label(
                RichText::new(delta_txt)
                    .monospace()
                    .size(12.0)
                    .color(pal.cyan),
            );
        }
    }

    fn show_pct_spec_bars(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let mut pre_bars = Vec::new();
        let mut post_bars = Vec::new();
        // Only a pinned record is highlighted; following live draws the bars as before.
        let pinned = app.selected_result_idx;
        let pinned_stroke = egui::Stroke::new(2.2_f32, pal.accent);
        for (i, r) in app.completed_results.iter().enumerate() {
            let x = (i + 1) as f64;
            let mut pre = Bar::new(x - 0.18, r.pct_of_spec_pre.clamp(-200.0, 200.0))
                .width(0.32)
                .name(format!("{} Pre", r.point_label))
                .fill(pal.pass);
            if pinned == Some(i) {
                pre = pre.stroke(pinned_stroke);
            }
            pre_bars.push(pre);
            if let Some(post_pct) = r.pct_of_spec_post {
                let mut post = Bar::new(x + 0.18, post_pct.clamp(-200.0, 200.0))
                    .width(0.32)
                    .name(format!("{} Post", r.point_label))
                    .fill(pal.grade_color(r.effective_grade()));
                if pinned == Some(i) {
                    post = post.stroke(pinned_stroke);
                }
                post_bars.push(post);
            }
        }
        let record_count = app.completed_results.len();
        let mut clicked_record: Option<usize> = None;

        let bar_max_x = (app.completed_results.len().max(4) as f64) + 1.0;
        let peak_pct = app.completed_results.iter().fold(100.0_f64, |acc, r| {
            let mut m = acc.max(r.pct_of_spec_pre.clamp(-200.0, 200.0).abs());
            if let Some(p) = r.pct_of_spec_post {
                m = m.max(p.clamp(-200.0, 200.0).abs());
            }
            m
        });
        let pct_y_bound = pandora_core::RangePointResult::nice_standard_symmetric_bound(peak_pct);
        let overview_hover_pts: Vec<crate::theme::GenericPlotPoint> = app
            .completed_results
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let x = (i + 1) as f64;
                let y = r
                    .pct_of_spec_post
                    .unwrap_or(r.pct_of_spec_pre)
                    .clamp(-200.0, 200.0);
                let active_st = r.post_stats.as_ref().unwrap_or(&r.pre_stats);
                crate::theme::GenericPlotPoint {
                    x,
                    y,
                    color: if r.post_stats.is_some() {
                        pal.good
                    } else {
                        pal.accent
                    },
                    series_name: format!("{} {}", r.function, r.range_token),
                    title: format!("#{} | {}", i + 1, r.point_label),
                    details: format!(
                        "Nom: {:.7} {} | Meas: {:.7} {}\nErr: {:+.3} ppm ({:+.1}% Spec)\n1σ: {:.3} ppm | Samples: {} kept",
                        r.nominal,
                        r.unit,
                        active_st.mean,
                        r.unit,
                        active_st.effective_mean_ppm(),
                        y,
                        active_st.stdev_ppm,
                        active_st.effective_kept_count()
                    ),
                    raw_value: format!("{:.12e}", active_st.mean),
                    record_idx: Some(i),
                }
            })
            .collect();
        with_subtle_plot_grid(ui, pal, |ui| {
            let pct_h = (ui.available_height() - 38.0).max(60.0);
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                {
                    use crate::theme::LegendGlyph;
                    let entries = [
                        (LegendGlyph::ShadedBand(pal.pass), "As-Found (% Spec)"),
                        (LegendGlyph::ShadedBand(pal.good), "As-Left (% Spec)"),
                        (LegendGlyph::DashedLine(pal.good), "±30% Good"),
                        (LegendGlyph::DottedLine(pal.pass), "±60% Pass"),
                        (LegendGlyph::SolidLine(pal.bad), "±100% Spec Limit"),
                    ];
                    crate::theme::draw_external_legend(ui, pal, &entries);
                }
                ui.add_space(2.0);
                let plot_resp =
                    interactive_plot("cal5700_pct_spec_bars", app.cal72_plot_bounds_nonce)
                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(pct_h, Some(100.0)))
                        .y_axis_formatter(bounded_dynamic_y_axis_formatter(Some(100.0)))
                        .x_axis_label("Test Point #")
                        .y_axis_label("% Total Uncert")
                        .show(ui, |plot_ui| {
                            apply_time_plot_zoom_and_bounds(
                                plot_ui,
                                "cal5700_pct_spec_bars",
                                app.cal72_plot_bounds_nonce,
                                (0.0, bar_max_x),
                                (-pct_y_bound, pct_y_bound),
                                None,
                                None,
                            );
                            plot_ui
                                .hline(HLine::new(100.0).color(pal.bad).name("+100% Spec Limit"));
                            plot_ui
                                .hline(HLine::new(-100.0).color(pal.bad).name("-100% Spec Limit"));
                            plot_ui.hline(
                                HLine::new(60.0)
                                    .style(LineStyle::Dotted { spacing: 5.0 })
                                    .color(pal.pass)
                                    .name("±60% Pass Band"),
                            );
                            plot_ui.hline(
                                HLine::new(-60.0)
                                    .style(LineStyle::Dotted { spacing: 5.0 })
                                    .color(pal.pass),
                            );
                            plot_ui.hline(
                                HLine::new(30.0)
                                    .style(LineStyle::Dashed { length: 5.0 })
                                    .color(pal.good)
                                    .name("±30% Good Band"),
                            );
                            plot_ui.hline(
                                HLine::new(-30.0)
                                    .style(LineStyle::Dashed { length: 5.0 })
                                    .color(pal.good),
                            );
                            if !pre_bars.is_empty() {
                                plot_ui
                                    .bar_chart(BarChart::new(pre_bars).name("As-Found (% Spec)"));
                            }
                            if !post_bars.is_empty() {
                                plot_ui
                                    .bar_chart(BarChart::new(post_bars).name("As-Left (% Spec)"));
                            }
                            if crate::linked_plot::is_selecting_click(plot_ui.response()) {
                                clicked_record = plot_ui.pointer_coordinate().and_then(|p| {
                                    crate::linked_plot::bar_record_at(p.x, record_count)
                                });
                            }
                            crate::theme::snap_generic_plot_point(plot_ui, pal, &overview_hover_pts)
                        });
                draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &plot_resp.response,
                    "cal5700_pct_spec_bars",
                    app.cal72_plot_bounds_nonce,
                );
                if let Some(crate::theme::GenericPlotContextAction::ShowInTable(idx)) =
                    crate::theme::handle_generic_plot_hover_and_context_menu(
                        &plot_resp.response,
                        pal,
                        plot_resp.inner.as_ref(),
                        "cal5700_pct_spec_bars",
                    )
                {
                    clicked_record = Some(idx);
                }
            });
        });
        if let Some(i) = clicked_record {
            app.select_result_from_plot(i);
        }
    }

    fn show_vault_shift_plot(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        if let Some(ref diff) = app.vault_diff {
            let mut peak_shift = 1.0_f64;
            let bars: Vec<Bar> = diff
                .rows
                .iter()
                .filter(|r| r.changed)
                .enumerate()
                .map(|(i, r)| {
                    let y = r
                        .ppm_delta
                        .or(r.abs_delta)
                        .unwrap_or(0.0)
                        .clamp(-5000.0, 5000.0);
                    peak_shift = peak_shift.max(y.abs());
                    Bar::new((i + 1) as f64, y)
                        .width(0.6)
                        .name(&r.name)
                        .fill(pal.accent)
                })
                .collect();
            let vault_y_bound =
                pandora_core::RangePointResult::nice_standard_symmetric_bound(peak_shift);

            let n_bars = (bars.len().max(4) as f64) + 1.0;
            with_subtle_plot_grid(ui, pal, |ui| {
                let vault_h = (ui.available_height() - 38.0).max(60.0);
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    {
                        use crate::theme::LegendGlyph;
                        let lbl = format!("{} vs {} [ppm Δ]", diff.left_label, diff.right_label);
                        crate::theme::draw_external_legend(
                            ui,
                            pal,
                            &[(LegendGlyph::ShadedBand(pal.accent), lbl.as_str())],
                        );
                    }
                    ui.add_space(2.0);
                    let vault_resp =
                        interactive_plot("cal5700_vault_shift_plot", app.cal72_plot_bounds_nonce)
                            .y_grid_spacer(bounded_dynamic_y_grid_spacer(vault_h, None))
                            .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                            .x_axis_label("Changed Calibration Constant #")
                            .y_axis_label("Shift [ppm Δ]")
                            .show(ui, |plot_ui| {
                                apply_time_plot_zoom_and_bounds(
                                    plot_ui,
                                    "cal5700_vault_shift_plot",
                                    app.cal72_plot_bounds_nonce,
                                    (0.0, n_bars),
                                    (-vault_y_bound, vault_y_bound),
                                    None,
                                    None,
                                );
                                plot_ui.bar_chart(BarChart::new(bars).name(format!(
                                    "{} vs {} [ppm Δ]",
                                    diff.left_label, diff.right_label
                                )));
                            });
                    draw_plot_reset_zoom_button(
                        ui,
                        pal,
                        &vault_resp.response,
                        "cal5700_vault_shift_plot",
                        app.cal72_plot_bounds_nonce,
                    );
                });
            });
        } else {
            ui.add_space(24.0);
            ui.label(
                RichText::new(
                    "Capture an EEPROM backup in '8. Service & Backups' to plot calibration constant shifts.",
                )
                .color(pal.text_muted),
            );
        }
    }

    fn draw_vertical_error_bars(
        plot_ui: &mut egui_plot::PlotUi,
        pts: &[[f64; 2]],
        half_bar: f64,
        _cap_half_dx: f64,
        color: Color32,
        legend_name: Option<&str>,
    ) {
        if half_bar <= 0.0 || pts.is_empty() {
            return;
        }
        let b = plot_ui.plot_bounds();
        let span_x = {
            let raw = (b.max()[0] - b.min()[0]).abs();
            if raw.is_finite() && raw > 1e-12 {
                raw
            } else {
                (pts.len().max(2) as f64) + 1.0
            }
        };
        let rect_w = plot_ui.response().rect.width().max(120.0) as f64;
        // 5 linewidths total horizontal cap width (5 * 1.25 px -> ±2.5 * 1.25 px)
        let cap_half_dx = (span_x / rect_w) * (2.5 * 1.25);
        // Stride-decimate error bars when > 200 samples so dense bursts stay clean
        let stride = (pts.len() / 200).max(1);
        for (idx, &[x, y]) in pts.iter().enumerate().step_by(stride) {
            let mut stem = Line::new(vec![[x, y - half_bar], [x, y + half_bar]])
                .color(color)
                .width(1.25_f32);
            if idx == 0 {
                if let Some(lbl) = legend_name {
                    stem = stem.name(lbl);
                }
            }
            plot_ui.line(stem);
            plot_ui.line(
                Line::new(vec![
                    [x - cap_half_dx, y - half_bar],
                    [x + cap_half_dx, y - half_bar],
                ])
                .color(color)
                .width(1.15_f32),
            );
            plot_ui.line(
                Line::new(vec![
                    [x - cap_half_dx, y + half_bar],
                    [x + cap_half_dx, y + half_bar],
                ])
                .color(color)
                .width(1.15_f32),
            );
        }
    }

    /// Draws a subtle horizontally-faded out-of-tolerance zone outside `±Spec`:
    /// `fill alpha = 30` and `hatch stroke alpha = 56` right at the `-Spec` / `+Spec` dashed boundary,
    /// smoothly fading outward across 12 vertical slices to `alpha = 0` at the outer edge.
    fn draw_gradient_hatched_danger_zone(
        ui: &egui::Ui,
        zone_rect: egui::Rect,
        boundary_on_right: bool,
    ) {
        if zone_rect.width() < 1.5 || zone_rect.height() < 4.0 || !ui.is_rect_visible(zone_rect) {
            return;
        }
        const SLICES: usize = 12;
        let w = zone_rect.width();
        let h = zone_rect.height();
        let step = 16.0_f32;

        for i in 0..SLICES {
            let x0 = zone_rect.left() + w * (i as f32 / SLICES as f32);
            let x1 = zone_rect.left() + w * ((i + 1) as f32 / SLICES as f32);
            let slice_rect = egui::Rect::from_min_max(
                egui::pos2(x0, zone_rect.top()),
                egui::pos2(x1, zone_rect.bottom()),
            );
            if slice_rect.width() < 0.25 {
                continue;
            }
            // `dist_idx = 0` touches the ±Spec line; `dist_idx = SLICES - 1` is furthest outside spec.
            let dist_idx = if boundary_on_right {
                (SLICES - 1) - i
            } else {
                i
            };
            let u = dist_idx as f32 / ((SLICES - 1) as f32);
            let fade = (1.0 - u).powf(1.55);
            let fill_a = (30.0 * fade).round() as u8;
            let hatch_a = (56.0 * fade).round() as u8;
            if fill_a == 0 && hatch_a == 0 {
                continue;
            }

            let p = ui.painter().with_clip_rect(slice_rect);
            if fill_a > 0 {
                p.rect_filled(
                    slice_rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(220, 52, 52, fill_a),
                );
            }
            if hatch_a > 0 {
                let hatch_stroke = egui::Stroke::new(
                    1.0_f32,
                    Color32::from_rgba_unmultiplied(220, 52, 52, hatch_a),
                );
                let mut offset = -h;
                while offset <= w + h {
                    let seg_x0 = zone_rect.left() + offset;
                    let seg_x1 = seg_x0 + h;
                    if seg_x1 >= slice_rect.left() - 2.0 && seg_x0 <= slice_rect.right() + 2.0 {
                        p.line_segment(
                            [
                                egui::pos2(seg_x0, zone_rect.bottom()),
                                egui::pos2(seg_x1, zone_rect.top()),
                            ],
                            hatch_stroke,
                        );
                    }
                    offset += step;
                }
            }
        }
    }

    fn show_live_gum_mc_plot(app: &Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let mut combined_live =
            Vec::with_capacity(app.live_pre_samples.len() + app.live_post_samples.len());
        combined_live.extend(app.live_pre_samples.iter().cloned());
        combined_live.extend(app.live_post_samples.iter().cloned());

        let Some(last) = combined_live.last() else {
            return;
        };
        let is_zero = last.nominal.abs() <= 1e-15;
        let fn_up = last.function.trim().to_ascii_uppercase();
        let base_unit = if fn_up.contains("OHM") || fn_up.contains("RES") {
            "OHM"
        } else if fn_up == "DCI" || fn_up == "ACI" {
            "A"
        } else {
            "V"
        };
        let zero_fs_opt = is_zero
            .then(|| infer_zero_range_full_scale_si(&last.function, &last.point_label, base_unit));
        let in_ppm = app.gum_hist_in_ppm && !is_zero;
        let ref_u = last
            .tur
            .filter(|&t| t > 0.0)
            .map(|t| last.spec_ppm.abs() / t);
        let Some(dist) = pandora_analysis::gum_mc::compute_live_samples_gum_mc(
            &combined_live,
            in_ppm,
            base_unit,
            zero_fs_opt,
            ref_u,
        ) else {
            return;
        };

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "Live Capture: {} ({})",
                    last.point_label, last.function
                ))
                .size(17.0)
                .strong(),
            );
            draw_pill(
                ui,
                &format!(
                    "Streaming Sample {}/{}",
                    last.sample_index + 1,
                    last.target_samples.max(dist.sample_count)
                ),
                Color32::WHITE,
                pal.accent,
            );
        });

        let live_nonce = 0x4C49_5645_0000_0000_u64
            ^ ((dist.sample_count as u64) << 8)
            ^ ((app.show_spec_lines as u64) << 2)
            ^ ((is_zero as u64) << 3)
            ^ (in_ppm as u64)
            ^ app.cal72_plot_bounds_nonce;
        Self::render_gum_mc_distribution(
            app,
            &dist,
            last.spec_ppm,
            is_zero,
            &last.function,
            &last.point_label,
            base_unit,
            zero_fs_opt,
            live_nonce,
            ui,
            pal,
        );
    }

    fn show_gum_mc_plot(
        app: &Cal5700App,
        r: &pandora_core::RangePointResult,
        use_post: bool,
        ui: &mut egui::Ui,
        pal: &Palette,
    ) {
        type GumCacheEntry = (
            (usize, bool, bool, i64),
            pandora_analysis::gum_mc::GumMcDistribution,
        );
        let is_zero = r.is_zero_point() || r.nominal.abs() <= 1e-15;
        let in_ppm = app.gum_hist_in_ppm && !is_zero;
        let cache_id = egui::Id::new("cal5700_gum_mc_cache");
        let key = (r.index, use_post, in_ppm, r.completed_at.timestamp_millis());
        let dist = ui
            .ctx()
            .data(|d| d.get_temp::<GumCacheEntry>(cache_id))
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v)
            .unwrap_or_else(|| {
                let computed =
                    pandora_analysis::gum_mc::compute_point_gum_mc(r, use_post, in_ppm, 25_000);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(cache_id, (key, computed.clone())));
                computed
            });

        let st = stage_stats(r, use_post).unwrap_or(&r.pre_stats);
        let gum_nonce = ((r.index as u64) << 12)
            ^ ((use_post as u64) << 4)
            ^ ((app.show_spec_lines as u64) << 2)
            ^ ((is_zero as u64) << 3)
            ^ (in_ppm as u64)
            ^ app.cal72_plot_bounds_nonce;
        Self::render_gum_mc_distribution(
            app,
            &dist,
            r.spec_ppm,
            is_zero,
            &r.function,
            &r.range_token,
            &r.unit,
            st.zero_ref_scale,
            gum_nonce,
            ui,
            pal,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_gum_mc_distribution(
        app: &Cal5700App,
        dist: &pandora_analysis::gum_mc::GumMcDistribution,
        spec_ppm: f64,
        is_zero: bool,
        fn_code: &str,
        range_tok: &str,
        base_unit: &str,
        zero_ref_scale: Option<f64>,
        gum_nonce: u64,
        ui: &mut egui::Ui,
        pal: &Palette,
    ) {
        let in_ppm = app.gum_hist_in_ppm && !is_zero;
        let axis_unit_si = 10.0_f64.powi(dist.x_axis_exponent).max(1e-24);
        let (_zero_fs_si, spec_abs_si, _z_scale, _z_unit, z_dec) = if is_zero {
            zero_point_si_meta(
                fn_code,
                range_tok,
                base_unit,
                spec_ppm,
                zero_ref_scale,
                dist.mean_value.abs() * axis_unit_si,
            )
        } else {
            (1.0, 0.0, 1.0, String::new(), 3)
        };

        let (spec_lo_raw, spec_hi_raw, has_valid_spec) = if is_zero {
            // Zero points ALWAYS have non-zero symmetric physical SI tolerance limits `±spec_abs_si`!
            let spec_scaled = (spec_abs_si / axis_unit_si).max(1e-9);
            (-spec_scaled, spec_scaled, true)
        } else if spec_ppm > 0.0 && dist.uut_spec_limits.0 < dist.uut_spec_limits.1 {
            (dist.uut_spec_limits.0, dist.uut_spec_limits.1, true)
        } else {
            (dist.uut_spec_limits.0, dist.uut_spec_limits.1, false)
        };

        let prec = if is_zero {
            z_dec.clamp(2, 5)
        } else if in_ppm {
            3
        } else {
            7
        };
        let uc_dual_lbl = if is_zero {
            // Strictly physical SI units on zero-amplitude points — NEVER relative ppm!
            dist.combined_std_uncert_si_text.clone()
        } else {
            match dist.combined_std_uncert_ppm {
                Some(uc_ppm) => format!("{} ({:.3} ppm)", dist.combined_std_uncert_si_text, uc_ppm),
                None => dist.combined_std_uncert_si_text.clone(),
            }
        };
        let spec_hdr_note = if is_zero {
            format!(
                "  •  ±UUT Spec = ±{:.*} {}",
                prec,
                spec_hi_raw.abs(),
                dist.unit_label
            )
        } else {
            String::new()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "μ = {:+.*} {u}  •  u_c = {uc_dual_lbl}  •  95% GUM: [{:+.*}, {:+.*}] {u}  •  99% GUM: [{:+.*}, {:+.*}] {u}{spec_hdr_note}  •  n = {} (ν_eff = {:.0})",
                    prec,
                    dist.mean_value,
                    prec,
                    dist.interval_95.0,
                    prec,
                    dist.interval_95.1,
                    prec,
                    dist.interval_99.0,
                    prec,
                    dist.interval_99.1,
                    dist.sample_count,
                    dist.effective_dof.min(9999.0),
                    u = dist.unit_label
                ))
                .monospace()
                .size(11.8)
                .color(pal.text_secondary),
            );
            if !dist.sufficient_samples {
                draw_pill(
                    ui,
                    &format!(
                        "Collecting samples ({}/{} for stable histogram)",
                        dist.sample_count,
                        pandora_analysis::gum_mc::MIN_GUM_HISTOGRAM_SAMPLES
                    ),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            }
        });

        // Shift plotted X coordinates by `x_origin` (`nominal_value` in SI Units, `0.0` on zero points or ppm)
        // so negative/large setpoints (e.g. -5.000005 V, ±1000 V) retain full sub-ppm f64 precision
        // inside egui's f32 vertex tessellator!
        let x_origin = if in_ppm || is_zero {
            0.0
        } else {
            dist.nominal_value
        };

        let mut x_lo_raw = dist
            .bin_centers
            .first()
            .copied()
            .unwrap_or(dist.mean_value)
            .min(dist.interval_99.0)
            - dist.bin_width;
        let mut x_hi_raw = dist
            .bin_centers
            .last()
            .copied()
            .unwrap_or(dist.mean_value)
            .max(dist.interval_99.1)
            + dist.bin_width;
        if app.show_spec_lines && has_valid_spec {
            x_lo_raw = x_lo_raw.min(spec_lo_raw);
            x_hi_raw = x_hi_raw.max(spec_hi_raw);
        }
        let x_lo_rel = x_lo_raw - x_origin;
        let x_hi_rel = x_hi_raw - x_origin;
        let x_span = (x_hi_rel - x_lo_rel).abs().max(1e-12);

        let y_peak = dist
            .mc_density
            .iter()
            .copied()
            .chain(dist.gum_curve_points.iter().map(|p| p[1]))
            .fold(0.0_f64, f64::max)
            .max(1.0);

        let x_lbl = if is_zero {
            format!("Measured Zero Offset [{}]", dist.unit_label)
        } else if in_ppm {
            "Deviation from Standard [ppm]".to_string()
        } else {
            format!("Measured Value [{}]", dist.unit_label)
        };

        // Consistent, opaque (`alpha = 255`) vertical histogram bars with a crisp 1 px darker
        // stroke. Enforce a floor relative to `x_span` so bins never collapse to thin hairlines
        // when `±UUT Spec` is much wider than the sample spread.
        let raw_bar_w = if dist.bin_width.abs() > 0.0 {
            dist.bin_width.abs() * 0.88
        } else {
            (x_span * 0.02) * 0.88
        };
        let bar_w = raw_bar_w.max(x_span * 0.015);
        let bar_fill = if pal.is_dark {
            Color32::from_rgba_unmultiplied(43, 128, 188, 255)
        } else {
            Color32::from_rgba_unmultiplied(33, 113, 181, 255)
        };
        let bar_stroke_col = if pal.is_dark {
            Color32::from_rgba_unmultiplied(24, 88, 136, 255)
        } else {
            Color32::from_rgba_unmultiplied(20, 76, 126, 255)
        };
        let bars: Vec<Bar> = dist
            .bin_centers
            .iter()
            .zip(dist.mc_density.iter())
            .map(|(&cx, &cnt)| {
                Bar::new(cx - x_origin, cnt)
                    .width(bar_w)
                    .fill(bar_fill)
                    .stroke(egui::Stroke::new(1.0_f32, bar_stroke_col))
            })
            .collect();
        let shifted_curve: Vec<[f64; 2]> = dist
            .gum_curve_points
            .iter()
            .map(|&[x, y]| [x - x_origin, y])
            .collect();
        let unit_for_fmt = dist.unit_label.clone();
        let in_ppm_fmt = in_ppm;
        let is_zero_fmt = is_zero;
        let hover_prec = prec;

        let spec_legend_lbl = if is_zero {
            format!(
                "±UUT Spec (±{:.*} {})",
                prec,
                spec_hi_raw.abs(),
                dist.unit_label
            )
        } else {
            "±UUT Spec".to_string()
        };

        with_subtle_plot_grid(ui, pal, |ui| {
            let gum_h = (ui.available_height() - 38.0).max(60.0);
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                {
                    use crate::theme::LegendGlyph;
                    let mut entries: Vec<(LegendGlyph, &str)> = vec![
                        (LegendGlyph::ShadedBand(bar_fill), "Sample Distribution"),
                        (LegendGlyph::SolidLine(pal.accent), "GUM Normal PDF"),
                        (LegendGlyph::DashedLine(pal.good), "95% Coverage"),
                    ];
                    if app.show_spec_lines && has_valid_spec {
                        entries.push((LegendGlyph::DashedLine(pal.bad), spec_legend_lbl.as_str()));
                    }
                    crate::theme::draw_external_legend(ui, pal, &entries);
                }
                ui.add_space(2.0);
                let plot = interactive_plot("cal5700_gum_mc_plot", gum_nonce);
                let unit_for_ticks = dist.unit_label.clone();
                let plot_resp = plot
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(gum_h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .y_axis_min_width(48.0)
                    .x_axis_label(x_lbl)
                    .y_axis_label("Sample Count (per bin)")
                    .x_axis_formatter(move |mark, _range| {
                        let v = mark.value + x_origin;
                        if is_zero_fmt {
                            let d = if mark.step_size.abs() < 1e-3 {
                                4
                            } else if mark.step_size.abs() < 0.1 {
                                3
                            } else {
                                2
                            };
                            if v.abs() < mark.step_size.abs() * 1e-6 {
                                format!("0 {unit_for_ticks}")
                            } else {
                                format!("{v:+.d$} {unit_for_ticks}")
                            }
                        } else if in_ppm_fmt {
                            format!("{v:+.2}")
                        } else if mark.step_size.abs() < 1e-4 {
                            format!("{v:+.6}")
                        } else if mark.step_size.abs() < 1e-2 {
                            format!("{v:+.4}")
                        } else {
                            format!("{v:+.3}")
                        }
                    })
                    .label_formatter(move |name, val| {
                        let v = val.x + x_origin;
                        if name.is_empty() {
                            format!(
                                "{v:+.hover_prec$} {unit_for_fmt}\nSamples / bin: {:.2}",
                                val.y
                            )
                        } else {
                            format!(
                                "{name}\n{v:+.hover_prec$} {unit_for_fmt}\nSamples / bin: {:.2}",
                                val.y
                            )
                        }
                    })
                    .show(ui, |plot_ui| {
                        apply_plot_zoom_and_preset_bounds(
                            plot_ui,
                            "cal5700_gum_mc_plot",
                            gum_nonce,
                            (x_lo_rel - 0.14 * x_span, x_hi_rel + 0.14 * x_span),
                            (0.0, y_peak * 1.18),
                            None,
                            None,
                        );
                        if !bars.is_empty() {
                            plot_ui.bar_chart(
                                BarChart::new(bars)
                                    .name(format!("Sample Count (n={})", dist.sample_count))
                                    .color(bar_fill),
                            );
                        }
                        if !shifted_curve.is_empty() {
                            plot_ui.line(
                                Line::new(shifted_curve)
                                    .name(format!(
                                        "GUM Expected Count (ν_eff={:.0})",
                                        dist.effective_dof.min(999.0)
                                    ))
                                    .width(2.2_f32)
                                    .color(pal.cyan),
                            );
                        }
                        plot_ui.vline(
                            VLine::new(dist.interval_68.0 - x_origin)
                                .name("68% Coverage")
                                .style(LineStyle::Dashed { length: 4.0 })
                                .width(1.3_f32)
                                .color(pal.pass),
                        );
                        plot_ui.vline(
                            VLine::new(dist.interval_68.1 - x_origin)
                                .style(LineStyle::Dashed { length: 4.0 })
                                .width(1.3_f32)
                                .color(pal.pass),
                        );
                        plot_ui.vline(
                            VLine::new(dist.interval_95.0 - x_origin)
                                .name("95% Coverage")
                                .style(LineStyle::Dashed { length: 6.0 })
                                .width(1.5_f32)
                                .color(pal.good),
                        );
                        plot_ui.vline(
                            VLine::new(dist.interval_95.1 - x_origin)
                                .style(LineStyle::Dashed { length: 6.0 })
                                .width(1.5_f32)
                                .color(pal.good),
                        );
                        plot_ui.vline(
                            VLine::new(dist.interval_99.0 - x_origin)
                                .name("99% Coverage")
                                .style(LineStyle::Dotted { spacing: 4.0 })
                                .width(1.3_f32)
                                .color(pal.weak),
                        );
                        plot_ui.vline(
                            VLine::new(dist.interval_99.1 - x_origin)
                                .style(LineStyle::Dotted { spacing: 4.0 })
                                .width(1.3_f32)
                                .color(pal.weak),
                        );
                        if app.show_spec_lines && has_valid_spec {
                            plot_ui.vline(
                                VLine::new(spec_lo_raw - x_origin)
                                    .name(spec_legend_lbl.clone())
                                    .style(LineStyle::Dashed { length: 8.0 })
                                    .width(1.5_f32)
                                    .color(pal.bad),
                            );
                            plot_ui.vline(
                                VLine::new(spec_hi_raw - x_origin)
                                    .style(LineStyle::Dashed { length: 8.0 })
                                    .width(1.5_f32)
                                    .color(pal.bad),
                            );
                        }
                    });

                // Overlay horizontal-gradient diagonal red hatched out-of-tolerance zones outside ±UUT Spec
                if app.show_spec_lines && has_valid_spec && spec_lo_raw < spec_hi_raw {
                    let tf = &plot_resp.transform;
                    let frame_rect = *tf.frame();
                    let lo_px = tf
                        .position_from_point(&egui_plot::PlotPoint::new(
                            spec_lo_raw - x_origin,
                            0.0,
                        ))
                        .x
                        .clamp(frame_rect.left(), frame_rect.right());
                    let hi_px = tf
                        .position_from_point(&egui_plot::PlotPoint::new(
                            spec_hi_raw - x_origin,
                            0.0,
                        ))
                        .x
                        .clamp(frame_rect.left(), frame_rect.right());

                    let left_zone = egui::Rect::from_min_max(
                        egui::pos2(frame_rect.left(), frame_rect.top()),
                        egui::pos2(lo_px, frame_rect.bottom()),
                    );
                    let right_zone = egui::Rect::from_min_max(
                        egui::pos2(hi_px, frame_rect.top()),
                        egui::pos2(frame_rect.right(), frame_rect.bottom()),
                    );
                    Self::draw_gradient_hatched_danger_zone(ui, left_zone, true);
                    Self::draw_gradient_hatched_danger_zone(ui, right_zone, false);
                }
                draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &plot_resp.response,
                    "cal5700_gum_mc_plot",
                    gum_nonce,
                );
            });
        });
    }

    fn show_thp_env_plot(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(env) = pandora_core::LabEnvSummary::from_results(&app.completed_results) else {
            ui.add_space(18.0);
            ui.label(
                RichText::new(
                    "No ambient THP telemetry recorded in the current results. Enable the LAN THP Environmental Sensor in '1. Bench Connection' to log Temperature, Humidity, and Pressure with ±1σ spread per test point.",
                )
                .color(pal.text_muted),
            );
            return;
        };

        ui.horizontal_wrapped(|ui| {
            draw_pill(
                ui,
                &format!("Mean Temp: {:+.2} °C", env.mean_temp_c),
                pal.accent_fg(),
                pal.accent_soft_bg,
            );
            if env.mean_rh_pct.is_finite() && env.mean_rh_pct > 0.0 {
                draw_pill(
                    ui,
                    &format!("Mean RH: {:.1}%", env.mean_rh_pct),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            }
            if env.mean_pressure_hpa > 0.0 {
                draw_pill(
                    ui,
                    &format!("Mean Pressure: {:.1} hPa", env.mean_pressure_hpa),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            }
            draw_pill(
                ui,
                "Whiskers: ±1σ per point",
                pal.text_secondary,
                pal.card_alt_bg,
            );
        });
        ui.add_space(3.0);

        // (point_x, mean_val, std_val) triples for all 3 environmental channels (#1)
        let temp_pts: Vec<(f64, f64, f64)> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                Some((
                    (i + 1) as f64,
                    r.env_temp_c?,
                    r.env_temp_std_c.unwrap_or(0.0).abs(),
                ))
            })
            .collect();
        let rh_pts: Vec<(f64, f64, f64)> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                Some((
                    (i + 1) as f64,
                    r.env_rh_pct?,
                    r.env_rh_std_pct.unwrap_or(0.0).abs(),
                ))
            })
            .collect();
        let press_pts: Vec<(f64, f64, f64)> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                Some((
                    (i + 1) as f64,
                    r.env_pressure_hpa?,
                    r.env_pressure_std_hpa.unwrap_or(0.0).abs(),
                ))
            })
            .collect();

        let x_max = (app.completed_results.len().max(4) as f64) + 1.0;
        let bounds_for =
            |pts: &[(f64, f64, f64)], min_half_span: f64, fallback_mid: f64| -> (f64, f64) {
                if pts.is_empty() {
                    return (fallback_mid - min_half_span, fallback_mid + min_half_span);
                }
                let lo = pts.iter().map(|p| p.1 - p.2).fold(f64::INFINITY, f64::min);
                let hi = pts
                    .iter()
                    .map(|p| p.1 + p.2)
                    .fold(f64::NEG_INFINITY, f64::max);
                let mid = 0.5 * (lo + hi);
                let half = ((hi - lo) * 0.65).max(min_half_span);
                (mid - half, mid + half)
            };
        let t_bounds = bounds_for(&temp_pts, 0.35, env.mean_temp_c);
        let rh_bounds = bounds_for(&rh_pts, 1.5, env.mean_rh_pct);
        let pr_bounds = bounds_for(
            &press_pts,
            1.2,
            if env.mean_pressure_hpa > 0.0 {
                env.mean_pressure_hpa
            } else {
                1013.25
            },
        );
        let nonce = app.cal72_plot_bounds_nonce;
        let pinned = app.selected_result_idx;
        let clicked_record = std::cell::Cell::new(None::<usize>);

        const THP_SHARED_HEIGHT_KEY: &str = "cal5700_thp_shared_plot_h";
        const THP_DEFAULT_H: f32 = 200.0;
        let shared_h = std::cell::Cell::new(crate::theme::resizable_chart_height(
            ui,
            THP_SHARED_HEIGHT_KEY,
            THP_DEFAULT_H,
            100.0,
            700.0,
        ));
        let shared_h_changed = std::cell::Cell::new(false);

        let draw_one_thp = |ui: &mut egui::Ui,
                            id_str: &'static str,
                            title: &str,
                            y_lbl: &'static str,
                            pts: Vec<(f64, f64, f64)>,
                            yb: (f64, f64),
                            col: Color32| {
            ui.label(
                RichText::new(title)
                    .size(12.2)
                    .strong()
                    .color(pal.table_chart_title),
            );
            let h = shared_h.get();
            let pts_for_tip = pts.clone();
            with_subtle_plot_grid(ui, pal, |ui| {
                let thp_resp = interactive_plot(id_str, nonce)
                    .height(h)
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .y_axis_min_width(48.0)
                    .x_axis_label("Point #")
                    .y_axis_label(y_lbl)
                    .label_formatter(move |name, val| {
                        let nearest = pts_for_tip
                            .iter()
                            .min_by(|a, b| (a.0 - val.x).abs().total_cmp(&(b.0 - val.x).abs()));
                        if let Some(&(px, py, ps)) = nearest.filter(|p| (p.0 - val.x).abs() <= 0.45)
                        {
                            format!("Point #{:.0}\n{py:.3} ± {ps:.3} {y_lbl}", px)
                        } else if name.is_empty() {
                            format!("Pt {:.1}: {:.3} {y_lbl}", val.x, val.y)
                        } else {
                            format!("{name}\nPt {:.1}: {:.3} {y_lbl}", val.x, val.y)
                        }
                    })
                    .show(ui, |plot_ui| {
                        apply_time_plot_zoom_and_bounds(
                            plot_ui,
                            id_str,
                            nonce,
                            (0.0, x_max),
                            yb,
                            None,
                            None,
                        );
                        if !pts.is_empty() {
                            let cap_dx = (x_max / 85.0).clamp(0.08, 0.25);
                            let whisker_col = col.gamma_multiply(0.75);
                            let mut named_err = false;
                            for &(x, y, s) in &pts {
                                if s > 0.0 {
                                    let mut stem = Line::new(vec![[x, y - s], [x, y + s]])
                                        .color(whisker_col)
                                        .width(1.4_f32);
                                    if !named_err {
                                        stem = stem.name("±1σ Spread");
                                        named_err = true;
                                    }
                                    plot_ui.line(stem);
                                    plot_ui.line(
                                        Line::new(vec![[x - cap_dx, y - s], [x + cap_dx, y - s]])
                                            .color(whisker_col)
                                            .width(1.25_f32),
                                    );
                                    plot_ui.line(
                                        Line::new(vec![[x - cap_dx, y + s], [x + cap_dx, y + s]])
                                            .color(whisker_col)
                                            .width(1.25_f32),
                                    );
                                }
                            }
                            let xy: Vec<[f64; 2]> = pts.iter().map(|&(x, y, _)| [x, y]).collect();
                            plot_ui
                                .line(Line::new(xy.clone()).name(title).width(2.0_f32).color(col));
                            plot_ui.points(Points::new(xy).radius(4.2_f32).color(col));
                            // Mark x is the record position + 1.
                            let marks: Vec<(usize, [f64; 2])> = pts
                                .iter()
                                .map(|&(x, y, _)| ((x.round() as usize).saturating_sub(1), [x, y]))
                                .collect();
                            if let Some(&(_, at)) = marks.iter().find(|m| Some(m.0) == pinned) {
                                plot_ui.points(
                                    Points::new(vec![at])
                                        .radius(7.5_f32)
                                        .filled(false)
                                        .color(pal.accent),
                                );
                            }
                            if crate::linked_plot::is_selecting_click(plot_ui.response()) {
                                if let Some(ptr) = plot_ui.pointer_coordinate() {
                                    let b = plot_ui.plot_bounds();
                                    let rect = plot_ui.response().rect;
                                    if let Some(rec) = crate::linked_plot::nearest_mark_within(
                                        &marks,
                                        [ptr.x, ptr.y],
                                        b.min(),
                                        b.max(),
                                        [f64::from(rect.width()), f64::from(rect.height())],
                                        crate::linked_plot::PICK_THRESHOLD_PX,
                                    ) {
                                        clicked_record.set(Some(rec));
                                    }
                                }
                            }
                        }
                    });
                draw_plot_reset_zoom_button(ui, pal, &thp_resp.response, id_str, nonce);
            });
            let mut next_h = shared_h.get();
            let prev_h = next_h;
            let handle_id = format!("{id_str}_linked_h");
            crate::theme::chart_resize_handle_with_reset(
                ui,
                &handle_id,
                &mut next_h,
                Some(THP_DEFAULT_H),
                100.0,
                700.0,
                pal,
            );
            if (next_h - prev_h).abs() > f32::EPSILON {
                shared_h.set(next_h);
                shared_h_changed.set(true);
            }
        };

        // 1x3 horizontal layout for Temperature, Relative Humidity, and Pressure (stacks cleanly on narrow panes).
        // Wrapped in a vertical ScrollArea so user-resized heights never trigger TopBottomPanel feedback loops.
        egui::ScrollArea::vertical()
            .id_salt("cal5700_thp_env_scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if ui.available_width() >= 680.0 {
                    ui.columns(3, |cols| {
                        draw_one_thp(
                            &mut cols[0],
                            "cal5700_thp_temp_plot",
                            "Temperature [°C]",
                            "°C",
                            temp_pts,
                            t_bounds,
                            pal.cyan,
                        );
                        draw_one_thp(
                            &mut cols[1],
                            "cal5700_thp_rh_plot",
                            "Relative Humidity [%RH]",
                            "%RH",
                            rh_pts,
                            rh_bounds,
                            pal.pass,
                        );
                        draw_one_thp(
                            &mut cols[2],
                            "cal5700_thp_press_plot",
                            "Barometric Pressure [hPa]",
                            "hPa",
                            press_pts,
                            pr_bounds,
                            pal.good,
                        );
                    });
                } else {
                    draw_one_thp(
                        ui,
                        "cal5700_thp_temp_plot",
                        "Temperature [°C]",
                        "°C",
                        temp_pts,
                        t_bounds,
                        pal.cyan,
                    );
                    draw_one_thp(
                        ui,
                        "cal5700_thp_rh_plot",
                        "Relative Humidity [%RH]",
                        "%RH",
                        rh_pts,
                        rh_bounds,
                        pal.pass,
                    );
                    draw_one_thp(
                        ui,
                        "cal5700_thp_press_plot",
                        "Barometric Pressure [hPa]",
                        "hPa",
                        press_pts,
                        pr_bounds,
                        pal.good,
                    );
                }
            });
        if shared_h_changed.get() {
            let id = egui::Id::new(("pandora_resizable_chart_h", THP_SHARED_HEIGHT_KEY));
            ui.ctx().data_mut(|d| d.insert_temp(id, shared_h.get()));
        }
        if let Some(i) = clicked_record.get() {
            app.select_result_from_plot(i);
        }
    }
}
