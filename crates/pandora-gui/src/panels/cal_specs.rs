//! Dynamic per-instrument `Calibration Specifications` panel for Pandora 0.8.x (Phase 4).
//!
//! Renders one specification selector row per active/enabled non-interconnect instrument in the
//! active `BenchSetup` (`<Tag> — <Type> — <Family> — <Model>`), exposing strictly the intervals
//! and driver-specific options supported by that instrument's IAL driver (plus attached
//! `DigitalCalReport` certificates). Any selection change immediately invokes global live
//! post-capture recalculation (`recalculate_all_results`) across Main Results, Plots,
//! AC Flatness, Linearity, and WBV Test while preserving per-point operator overrides.

use crate::app::Cal5700App;
use crate::file_dialog::{pick_open_dataset_json, DialogOutcome};
use crate::theme::{card_frame, draw_pill, Palette};
use eframe::egui::{self, Color32, RichText};
use pandora_core::fluke57xx_specs::SpecConfidence;
use pandora_core::live_eval::{FootprintSpecProfile, FootprintSpecSelection};
use pandora_core::manual_specs::{CalInterval, Meter3458ARefTier};
use pandora_core::DigitalCalReport;
use pandora_instruments::ial::{
    BenchSetup, DriverSpecInterval, InstrumentDriver, InstrumentFamily, InstrumentType,
};

/// Maps an IAL [`DriverSpecInterval`] code to a [`CalInterval`].
pub fn driver_interval_code_to_cal_interval(code: &str) -> Option<CalInterval> {
    match code.trim().to_ascii_lowercase().as_str() {
        "24h" => Some(CalInterval::Hours24),
        "90d" => Some(CalInterval::Days90),
        "180d" => Some(CalInterval::Days180),
        "1y" => Some(CalInterval::Year1),
        "2y" => Some(CalInterval::Years2),
        _ => None,
    }
}

/// Returns the supported [`CalInterval`] list for an IAL `driver_id` from the driver registry,
/// falling back to the standard `(24h, 90d, 1y)` set if a custom driver has no mapped intervals.
pub fn supported_intervals_for_driver(
    registry: &pandora_instruments::ial::DriverRegistry,
    driver_id: &str,
) -> Vec<(CalInterval, String)> {
    let from_driver: Vec<(CalInterval, String)> = registry
        .get(driver_id)
        .map(|drv| {
            drv.metadata()
                .spec_intervals
                .iter()
                .filter_map(|si: &DriverSpecInterval| {
                    driver_interval_code_to_cal_interval(&si.code).map(|ci| (ci, si.label.clone()))
                })
                .collect()
        })
        .unwrap_or_default();

    if !from_driver.is_empty() {
        return from_driver;
    }

    vec![
        (CalInterval::Hours24, "24 Hours".to_string()),
        (CalInterval::Days90, "90 Days".to_string()),
        (CalInterval::Year1, "1 Year".to_string()),
    ]
}

fn selection_display_label(sel: &FootprintSpecSelection) -> String {
    match sel {
        FootprintSpecSelection::PublishedInterval(iv) => iv.as_str().to_string(),
        FootprintSpecSelection::AsCalibratedReport => "Cal Certificate".to_string(),
        FootprintSpecSelection::CustomFixedPpm(ppm) => format!("Custom ({ppm:.2} ppm)"),
    }
}

fn is_fluke_57xx_driver(driver_id: &str) -> bool {
    matches!(
        driver_id,
        "fluke_5700a" | "fluke_5700aep" | "fluke_5720a" | "fluke_5730a"
    )
}

fn is_datron_calibrator_driver(driver_id: &str) -> bool {
    matches!(driver_id, "datron_4708" | "datron_4808")
}

pub struct CalibrationSpecsPanel;

impl CalibrationSpecsPanel {
    /// Renders the dynamic `Calibration Specifications` card section inside `Calibration Parameters`.
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        // Keep BenchSetup, FootprintInventory, and EvaluationProfile synchronized with active bench.
        app.sync_block_diagram(false);
        app.sync_evaluation_profile_from_bench();

        // Snapshot active non-interconnect instruments so we can mutate app.evaluation_profile cleanly.
        let active_rows: Vec<(
            pandora_instruments::ial::FootprintId,
            InstrumentType,
            String,
            String,
            String,
        )> = app
            .block_diagram
            .bench_setup
            .active_instances()
            .into_iter()
            .filter_map(|inst| {
                if inst.instrument_type == InstrumentType::Auxiliary {
                    return None;
                }
                let fp = app.block_diagram.inventory.get(&inst.footprint_id)?;
                if matches!(
                    fp.family,
                    InstrumentFamily::Interconnect | InstrumentFamily::Interface
                ) {
                    return None;
                }
                let label = BenchSetup::spec_selector_label(inst, &app.block_diagram.inventory);
                Some((
                    inst.footprint_id.clone(),
                    inst.instrument_type,
                    fp.driver_id.clone(),
                    label,
                    fp.serial_number.clone(),
                ))
            })
            .collect();

        let mut changed = false;

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("CALIBRATION SPECIFICATIONS")
                        .size(13.0)
                        .strong()
                        .color(pal.accent_fg()),
                );
                draw_pill(
                    ui,
                    &format!(
                        "{} active instrument{}",
                        active_rows.len(),
                        if active_rows.len() == 1 { "" } else { "s" }
                    ),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Recalculate All")
                        .on_hover_text(
                            "Re-evaluate all captured Main Results, Plots, AC Flatness, Linearity, and WBV datapoints using the active Calibration Specifications (preserves per-point user overrides).",
                        )
                        .clicked()
                    {
                        changed = true;
                    }
                });
            });
            ui.label(
                RichText::new(
                    "Select specification limit profiles for each active instrument. Changes propagate live recalculation across Main Results, Plots, AC Flatness, Linearity, and WBV Test.",
                )
                .size(12.0)
                .color(pal.text_muted),
            );
            ui.add_space(6.0);

            if active_rows.is_empty() {
                ui.label(
                    RichText::new(
                        "No active instruments configured. Enable at least one instrument in Bench Connection.",
                    )
                    .size(12.0)
                    .color(pal.weak),
                );
            } else {
                egui::Grid::new("cal_specs_dynamic_grid")
                    .num_columns(3)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        for (fp_id, inst_type, driver_id, row_label, serial) in &active_rows {
                            let supported =
                                supported_intervals_for_driver(&app.driver_registry, driver_id);
                            let has_report = app.evaluation_profile.cal_reports.contains_key(fp_id);
                            let report_cert = app
                                .evaluation_profile
                                .cal_reports
                                .get(fp_id)
                                .map(|r| r.cert_id.clone());

                            // Column 1: "<Tag> — <Type> — <Family> — <Model>"
                            ui.horizontal(|ui| {
                                let role_col = match inst_type {
                                    InstrumentType::Dut => pal.accent_fg(),
                                    InstrumentType::MeasurementReference => pal.good,
                                    InstrumentType::Standard => pal.weak,
                                    InstrumentType::Auxiliary => pal.text_secondary,
                                };
                                ui.label(RichText::new(row_label).strong().color(role_col))
                                    .on_hover_text(if serial.is_empty() {
                                        format!("Footprint ID: {} (driver: {})", fp_id, driver_id)
                                    } else {
                                        format!(
                                            "Footprint ID: {} | S/N: {} (driver: {})",
                                            fp_id, serial, driver_id
                                        )
                                    });
                            });

                            // Ensure profile entry exists for this footprint.
                            let profile = app
                                .evaluation_profile
                                .footprint_profiles
                                .entry(fp_id.clone())
                                .or_insert_with(|| {
                                    let default_iv = supported
                                        .iter()
                                        .find(|(iv, _)| *iv == CalInterval::Year1)
                                        .or_else(|| supported.first())
                                        .map(|(iv, _)| *iv)
                                        .unwrap_or(CalInterval::Year1);
                                    FootprintSpecProfile::published(
                                        fp_id.clone(),
                                        driver_id.clone(),
                                        default_iv,
                                    )
                                });

                            // Column 2: Supported Specification Interval / Certificate selector
                            ui.horizontal_wrapped(|ui| {
                                let cur_text = selection_display_label(&profile.selection);
                                let combo_id = format!("cal_spec_sel_{}", fp_id.as_str());
                                crate::theme::combo_box(combo_id)
                                    .selected_text(cur_text)
                                    .width(136.0)
                                    .show_ui(ui, |ui| {
                                        for (iv, iv_label) in &supported {
                                            let target =
                                                FootprintSpecSelection::PublishedInterval(*iv);
                                            if ui
                                                .selectable_value(
                                                    &mut profile.selection,
                                                    target,
                                                    iv_label,
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                        if has_report
                                            && ui
                                                .selectable_value(
                                                    &mut profile.selection,
                                                    FootprintSpecSelection::AsCalibratedReport,
                                                    "Cal Certificate",
                                                )
                                                .changed()
                                        {
                                            changed = true;
                                        }
                                        let custom_default = match profile.selection {
                                            FootprintSpecSelection::CustomFixedPpm(v) => v,
                                            _ => 10.0,
                                        };
                                        let is_custom = matches!(
                                            profile.selection,
                                            FootprintSpecSelection::CustomFixedPpm(_)
                                        );
                                        if ui
                                            .selectable_label(is_custom, "Custom Fixed (ppm)")
                                            .clicked()
                                            && !is_custom
                                        {
                                            profile.selection =
                                                FootprintSpecSelection::CustomFixedPpm(
                                                    custom_default,
                                                );
                                            changed = true;
                                        }
                                    });

                                if let FootprintSpecSelection::CustomFixedPpm(ref mut ppm) =
                                    profile.selection
                                {
                                    if ui
                                        .add(
                                            egui::DragValue::new(ppm)
                                                .speed(0.1)
                                                .range(0.01..=100_000.0)
                                                .fixed_decimals(2)
                                                .suffix(" ppm"),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }

                                // Driver-specific options (strictly zero-bleed per driver_id)
                                if driver_id == "hp_3458a" {
                                    let mut tier = profile
                                        .meter_3458a_tier
                                        .unwrap_or(app.config.meter_ref_tier);
                                    let tier_combo_id =
                                        format!("cal_spec_3458a_tier_{}", fp_id.as_str());
                                    let mut tier_changed = false;
                                    crate::theme::combo_box(tier_combo_id)
                                        .selected_text(tier.short_label())
                                        .width(178.0)
                                        .show_ui(ui, |ui| {
                                            tier_changed |= ui
                                                .selectable_value(
                                                    &mut tier,
                                                    Meter3458ARefTier::Opt002,
                                                    "3458A Opt 002 (4 ppm/yr)",
                                                )
                                                .changed();
                                            tier_changed |= ui
                                                .selectable_value(
                                                    &mut tier,
                                                    Meter3458ARefTier::Standard,
                                                    "3458A Standard (8 ppm/yr)",
                                                )
                                                .changed();
                                            tier_changed |= ui
                                                .selectable_value(
                                                    &mut tier,
                                                    Meter3458ARefTier::Hfl,
                                                    "3458A HFL (2 ppm/yr)",
                                                )
                                                .changed();
                                        });
                                    if tier_changed {
                                        profile.meter_3458a_tier = Some(tier);
                                        app.config.meter_ref_tier = tier;
                                        app.config.meter_has_opt002 =
                                            tier != Meter3458ARefTier::Standard;
                                        changed = true;
                                    }
                                } else if is_datron_calibrator_driver(driver_id) {
                                    if ui
                                        .checkbox(
                                            &mut profile.include_factory_cal_uncert,
                                            "Include Factory Cal Uncert",
                                        )
                                        .on_hover_text(
                                            "Include printed factory Calibration Uncertainty in Datron 90-day / 1-year absolute specification budgets.",
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                } else if is_fluke_57xx_driver(driver_id) {
                                    let conf_combo_id =
                                        format!("cal_spec_57xx_conf_{}", fp_id.as_str());
                                    crate::theme::combo_box(conf_combo_id)
                                        .selected_text(match profile.spec_confidence {
                                            SpecConfidence::Conf95 => "95% Conf.",
                                            SpecConfidence::Conf99 => "99% Conf.",
                                        })
                                        .width(88.0)
                                        .show_ui(ui, |ui| {
                                            if ui
                                                .selectable_value(
                                                    &mut profile.spec_confidence,
                                                    SpecConfidence::Conf95,
                                                    "95% Conf.",
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                            if ui
                                                .selectable_value(
                                                    &mut profile.spec_confidence,
                                                    SpecConfidence::Conf99,
                                                    "99% Conf.",
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        });
                                }

                                // Keep legacy RunConfiguration intervals synchronized for pre-run plans.
                                if let FootprintSpecSelection::PublishedInterval(iv) =
                                    profile.selection
                                {
                                    if *inst_type == InstrumentType::Dut {
                                        app.config.cal_spec_interval = iv;
                                    } else if *inst_type == InstrumentType::MeasurementReference
                                        && driver_id != "fluke_5790a"
                                        && driver_id != "mil_6010b"
                                    {
                                        app.config.ref_spec_interval = iv;
                                    }
                                }
                            });

                            // Column 3: Optional DigitalCalReport attach / status
                            ui.horizontal(|ui| {
                                if let Some(ref cert) = report_cert {
                                    draw_pill(
                                        ui,
                                        &format!("Cert: {cert}"),
                                        Color32::WHITE,
                                        pal.good,
                                    );
                                    if ui
                                        .button("✕")
                                        .on_hover_text("Detach calibration certificate")
                                        .clicked()
                                    {
                                        app.evaluation_profile.cal_reports.remove(fp_id);
                                        if let Some(p) =
                                            app.evaluation_profile.footprint_profiles.get_mut(fp_id)
                                        {
                                            if p.selection
                                                == FootprintSpecSelection::AsCalibratedReport
                                            {
                                                let fallback = supported
                                                    .iter()
                                                    .find(|(iv, _)| *iv == CalInterval::Year1)
                                                    .or_else(|| supported.first())
                                                    .map(|(iv, _)| *iv)
                                                    .unwrap_or(CalInterval::Year1);
                                                p.selection =
                                                    FootprintSpecSelection::PublishedInterval(
                                                        fallback,
                                                    );
                                            }
                                        }
                                        changed = true;
                                    }
                                } else if ui
                                    .button("Attach Cert JSON…")
                                    .on_hover_text(
                                        "Attach a machine-readable DigitalCalReport (.json) to enable As-Calibrated Certificate evaluation for this instrument.",
                                    )
                                    .clicked()
                                {
                                    if let DialogOutcome::Selected(path) =
                                        pick_open_dataset_json(None)
                                    {
                                        if let Ok(raw) = std::fs::read_to_string(&path) {
                                            if let Ok(report) =
                                                serde_json::from_str::<DigitalCalReport>(&raw)
                                            {
                                                app.evaluation_profile
                                                    .attach_cal_report(fp_id.clone(), report);
                                                if let Some(p) = app
                                                    .evaluation_profile
                                                    .footprint_profiles
                                                    .get_mut(fp_id)
                                                {
                                                    p.selection =
                                                        FootprintSpecSelection::AsCalibratedReport;
                                                }
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            });

                            ui.end_row();
                        }
                    });
            }

            if changed {
                app.recalculate_all_results();
            }

            if let Some(ref summary) = app.last_recalc_summary {
                let total = summary.main_points_updated
                    + summary.ac_flatness_points_updated
                    + summary.linearity_points_updated;
                if total > 0 || summary.preserved_user_overrides > 0 {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "LIVE EVAL", Color32::WHITE, pal.accent);
                        ui.label(
                            RichText::new(format!(
                                "Updated {} main, {} AC flatness/WBV, {} linearity points ({} user override{} preserved)",
                                summary.main_points_updated,
                                summary.ac_flatness_points_updated,
                                summary.linearity_points_updated,
                                summary.preserved_user_overrides,
                                if summary.preserved_user_overrides == 1 { "" } else { "s" }
                            ))
                            .size(12.0)
                            .color(pal.text_secondary),
                        );
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::sequencer::SequencerPanel;
    use crate::theme::{Palette, ThemeMode};
    use crate::AppFlavor;
    use chrono::Utc;
    use pandora_core::live_eval::{CaptureHardwareContext, UserPointOverride};
    use pandora_core::protocol::{
        AcFlatnessPointRecord, CalibratorFamily, LinearityPointRecord, PrimaryReferenceDmm,
        RangePointResult, ReadbackSource,
    };
    use pandora_core::{CalibrationPhase, EngineChannels, SampleBurstStats, SpecGrade};
    use pandora_instruments::ial::FootprintId;

    fn collect_rendered_strings(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<String>) {
        for cs in shapes {
            collect_shape_strings(&cs.shape, out);
        }
    }

    fn collect_shape_strings(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
            egui::Shape::Vec(v) => {
                for s in v {
                    collect_shape_strings(s, out);
                }
            }
            _ => {}
        }
    }

    fn datron_ctx(range_si: f64, range_tok: &str, dmm_tok: &str) -> CaptureHardwareContext {
        CaptureHardwareContext {
            source_footprint_id: Some(FootprintId::new("FP_CAL_4808_A").unwrap()),
            reference_footprint_id: Some(FootprintId::new("FP_DMM_1281_A").unwrap()),
            source_driver_id: Some("datron_4808".to_string()),
            reference_driver_id: Some("datron_1281".to_string()),
            source_range_si: Some(range_si),
            source_range_token: Some(range_tok.to_string()),
            reference_range_si: Some(range_si),
            reference_range_token: Some(dmm_tok.to_string()),
            ..Default::default()
        }
    }

    fn make_datron_range_point(point_id: &str) -> RangePointResult {
        let stats = SampleBurstStats::compute(10.0, vec![10.000_020; 4]);
        RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "10V".to_string(),
            point_label: "10 V".to_string(),
            nominal_setpoint: Some(10.0),
            nominal: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            spec_ppm: 10.0,
            ref_uncert_ppm: Some(5.0),
            tur: Some(2.0),
            pre_stats: stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 20.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: String::new(),
            skipped_reason: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: Some("10 V".to_string()),
            run_id: Some("run-phase4".to_string()),
            attempt: Some(1),
            capture_stage: None,
            units_basis: None,
            readback_source: Some(ReadbackSource::Datron1281),
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            env_age_secs: None,
            point_id: point_id.to_string(),
            readback_at: None,
            failed_attempts: Vec::new(),
            capture_context: Some(datron_ctx(10.0, "10V", "10 V")),
            disciplined_audit: None,
            zero_null_offset: None,
        }
    }

    fn make_datron_ac_point(freq_hz: f64) -> AcFlatnessPointRecord {
        AcFlatnessPointRecord {
            point_index: 0,
            amp_index: 0,
            freq_index: 0,
            completed_at: Utc::now(),
            function: "ACV".to_string(),
            range_token: "1V".to_string(),
            programmed_amplitude: 1.0,
            unit: "V".to_string(),
            programmed_freq_hz: freq_hz,
            measured_freq_hz: Some(freq_hz),
            measured_mean: 1.000_05,
            measured_median: 1.000_05,
            abs_error: 0.000_05,
            error_ppm: 50.0,
            error_pct: 0.005,
            error_db: 0.000_43,
            flatness_vs_ref_ppm: Some(0.0),
            stdev_ppm: 0.5,
            ref_uncert_ppm: None,
            uut_spec_ppm: None,
            pct_of_spec: None,
            tur: None,
            grade: None,
            spec_source: None,
            kept_samples: 5,
            discarded_samples: 0,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            raw_readings: vec![1.000_05; 5],
            discarded_readings: Vec::new(),
            is_reference_point: true,
            annotation: None,
            capture_context: Some(datron_ctx(1.0, "1V", "1 V")),
        }
    }

    fn make_datron_linearity_point() -> LinearityPointRecord {
        LinearityPointRecord {
            step_index: 0,
            sweep_order_index: 0,
            completed_at: Utc::now(),
            function: "DCV".to_string(),
            range_token: "10V".to_string(),
            pct_full_scale: 100.0,
            nominal: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_mean: 10.000_015,
            measured_median: 10.000_015,
            raw_error_ppm_fs: 1.5,
            inl_residual_ppm_fs: 0.2,
            stdev_ppm_fs: 0.1,
            kept_samples: 5,
            discarded_samples: 0,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            aux_readings: Vec::new(),
            raw_readings: vec![10.000_015; 5],
            discarded_readings: Vec::new(),
            annotation: None,
            spec_ppm: None,
            ref_uncert_ppm: None,
            tur: None,
            pct_of_spec: None,
            grade: None,
            spec_source: None,
            capture_context: Some(datron_ctx(10.0, "10V", "10 V")),
        }
    }

    #[test]
    fn single_instrument_setup_exposes_single_spec_profile_row() {
        let mut app =
            Cal5700App::new_for_flavor(AppFlavor::Calibration, EngineChannels::dummy().0, true);
        app.config.calibrator_family = CalibratorFamily::Datron4808;
        app.config.meter_3458a_enabled = false;
        app.meter_5790a_enabled = false;
        app.sync_block_diagram(true);
        app.sync_evaluation_profile_from_bench();

        let non_ic: Vec<_> = app
            .block_diagram
            .bench_setup
            .active_instances()
            .into_iter()
            .filter(|i| {
                app.block_diagram
                    .inventory
                    .get(&i.footprint_id)
                    .is_some_and(|f| {
                        !matches!(
                            f.family,
                            InstrumentFamily::Interconnect | InstrumentFamily::Interface
                        )
                    })
            })
            .collect();
        assert_eq!(non_ic.len(), 1);
        assert_eq!(non_ic[0].footprint_id.as_str(), "FP_CAL_4808_A");
        assert!(app
            .evaluation_profile
            .footprint_profiles
            .contains_key(&FootprintId::new("FP_CAL_4808_A").unwrap()));
    }

    #[test]
    fn driver_supported_intervals_respect_instrument_capabilities() {
        let reg = pandora_instruments::ial::DriverRegistry::with_builtin_drivers();
        let d1281_ivs = supported_intervals_for_driver(&reg, "datron_1281");
        assert!(d1281_ivs.iter().any(|(iv, _)| *iv == CalInterval::Hours24));
        assert!(d1281_ivs.iter().any(|(iv, _)| *iv == CalInterval::Days90));
        assert!(d1281_ivs.iter().any(|(iv, _)| *iv == CalInterval::Year1));
        assert!(!d1281_ivs.iter().any(|(iv, _)| *iv == CalInterval::Years2));

        let hp3458a_ivs = supported_intervals_for_driver(&reg, "hp_3458a");
        assert!(hp3458a_ivs.iter().any(|(iv, _)| *iv == CalInterval::Years2));
    }

    #[test]
    fn live_recalculation_propagates_to_main_ac_flatness_wbv_and_linearity_preserving_overrides() {
        let mut app =
            Cal5700App::new_for_flavor(AppFlavor::Calibration, EngineChannels::dummy().0, true);
        app.config.calibrator_family = CalibratorFamily::Datron4808;
        app.config.primary_dmm = PrimaryReferenceDmm::Datron1281;
        app.config.meter_3458a_enabled = true;
        app.sync_block_diagram(true);
        app.sync_evaluation_profile_from_bench();

        app.completed_results = vec![
            make_datron_range_point("DCV_10V_A"),
            make_datron_range_point("DCV_10V_OVR"),
        ];
        app.ac_flatness_ws.records = vec![make_datron_ac_point(1000.0)];
        app.wbv_test_ws.records = vec![make_datron_ac_point(100_000.0)];
        app.service_linearity_ws.linearity.records = vec![make_datron_linearity_point()];

        let d1281_fp = FootprintId::new("FP_DMM_1281_A").unwrap();
        app.evaluation_profile.set_user_override(
            "DCV_10V_OVR",
            &d1281_fp,
            UserPointOverride::with_note(0.75, "Lab Zener transfer"),
        );

        // Evaluate at 1 Year first.
        app.evaluation_profile
            .footprint_profiles
            .get_mut(&d1281_fp)
            .unwrap()
            .selection = FootprintSpecSelection::PublishedInterval(CalInterval::Year1);
        let sum_1y = app.recalculate_all_results();
        assert_eq!(sum_1y.main_points_updated, 2);
        assert_eq!(sum_1y.ac_flatness_points_updated, 2); // 1 AC Flatness + 1 WBV
        assert_eq!(sum_1y.linearity_points_updated, 1);
        assert_eq!(sum_1y.preserved_user_overrides, 1);
        let ref_uncert_1y = app.completed_results[0]
            .ref_uncert_ppm
            .expect("main ref_uncert_ppm populated");
        let lin_ref_1y = app.service_linearity_ws.linearity.records[0]
            .ref_uncert_ppm
            .expect("linearity ref_uncert_ppm populated");

        // Switch Datron 1281 to 24 Hours -> tighter reference uncertainty everywhere, override intact.
        app.evaluation_profile
            .footprint_profiles
            .get_mut(&d1281_fp)
            .unwrap()
            .selection = FootprintSpecSelection::PublishedInterval(CalInterval::Hours24);
        let sum_24h = app.recalculate_all_results();
        assert_eq!(sum_24h.preserved_user_overrides, 1);
        let ref_uncert_24h = app.completed_results[0]
            .ref_uncert_ppm
            .expect("main ref_uncert_ppm populated at 24h");
        assert!(
            ref_uncert_24h < ref_uncert_1y,
            "Main result ref_uncert_ppm should tighten from 1y ({ref_uncert_1y}) to 24h ({ref_uncert_24h})"
        );
        assert!(
            (app.completed_results[1].ref_uncert_ppm.unwrap() - 0.75).abs() < 1e-9,
            "User-overridden point must remain 0.75 ppm"
        );
        assert!(
            app.service_linearity_ws.linearity.records[0]
                .ref_uncert_ppm
                .unwrap()
                < lin_ref_1y,
            "Linearity ref_uncert_ppm should tighten under 24h"
        );
        assert!(app.ac_flatness_ws.records[0].tur.is_some());
        assert!(app.wbv_test_ws.records[0].tur.is_some());
    }

    #[test]
    fn headless_calibration_parameters_datron_bench_has_zero_3458a_or_5720a_bleed() {
        let mut app =
            Cal5700App::new_for_flavor(AppFlavor::Calibration, EngineChannels::dummy().0, true);
        app.config.calibrator_family = CalibratorFamily::Datron4808;
        app.config.primary_dmm = PrimaryReferenceDmm::Datron1281;
        app.config.meter_3458a_enabled = true;
        app.meter_5790a_enabled = false;
        app.sync_block_diagram(true);
        app.sync_evaluation_profile_from_bench();

        let ctx = egui::Context::default();
        let pal = Palette::for_mode(ThemeMode::Dark);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1440.0, 1200.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                SequencerPanel::show_calibration_settings(&mut app, ui, &pal);
            });
        });

        let mut texts = Vec::new();
        collect_rendered_strings(&out.shapes, &mut texts);
        let joined = texts.join("\n");

        assert!(
            joined.contains("Calibration Parameters"),
            "Expected renamed 'Calibration Parameters' heading"
        );
        assert!(
            !joined.contains("Setup and settings"),
            "Legacy 'Setup and settings' string must not appear"
        );
        assert!(
            !joined.contains("3458A") && !joined.contains("5720A"),
            "Datron 4808 + 1281 Calibration Parameters page must have zero 3458A/5720A bleed; got:\n{joined}"
        );

        // Calibration Specifications moved to a collapsible block under Calibration Results (#10).
        let out_results = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1440.0, 1200.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    crate::panels::results::ResultsPanel::show(&mut app, ui, &pal);
                });
            },
        );
        let mut results_texts = Vec::new();
        collect_rendered_strings(&out_results.shapes, &mut results_texts);
        let results_joined = results_texts.join("\n");
        assert!(
            results_joined.contains("Calibration Specifications & Live Recalculation"),
            "Expected collapsible Calibration Specifications header in Results & Plots"
        );
        assert!(
            !results_joined.contains("3458A") && !results_joined.contains("5720A"),
            "Datron 4808 + 1281 Results & Plots must have zero 3458A/5720A bleed; got:\n{results_joined}"
        );

        let out_specs = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1440.0, 1200.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    CalibrationSpecsPanel::show(&mut app, ui, &pal);
                });
            },
        );
        let mut specs_texts = Vec::new();
        collect_rendered_strings(&out_specs.shapes, &mut specs_texts);
        let specs_joined = specs_texts.join("\n");
        assert!(
            specs_joined.contains("CALIBRATION SPECIFICATIONS"),
            "Expected 'CALIBRATION SPECIFICATIONS' section"
        );
        assert!(
            !specs_joined.contains("3458A") && !specs_joined.contains("5720A"),
            "Datron 4808 + 1281 Calibration Specifications must have zero 3458A/5720A bleed; got:\n{specs_joined}"
        );
    }
}
