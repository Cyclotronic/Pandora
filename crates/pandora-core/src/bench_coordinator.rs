//! Multi-instrument (1..8+) bench coordination for `EngineWorker` (Pandora 0.8.x Phase 5).
//!
//! Validates active [`BenchSetup`] configurations against [`FootprintInventory`] and
//! [`DriverRegistry`], computes intersected downstream [`InputProtectionEnvelope`] safety
//! ceilings, enforces output limits against active downstream instruments, and stamps
//! immutable [`CaptureHardwareContext`] (plus optional live [`EvaluationProfile`] evaluation)
//! onto every captured [`RangePointResult`].

use crate::live_eval::{
    recalculate_range_point, CaptureHardwareContext, CaptureModeFlags, EvaluationProfile,
};
use crate::protocol::{CalibratorFamily, RangePointResult, ReadbackSource, RunConfiguration};
use pandora_instruments::ial::{
    BenchSetup, DriverRegistry, FootprintId, FootprintInventory, InputProtectionEnvelope,
    InstrumentFamily, InstrumentType,
};
use pandora_instruments::CalFunction;
use std::collections::BTreeSet;

/// Coordinates 1..8+ active instruments during a calibration or verification campaign.
#[derive(Debug, Clone)]
pub struct BenchCoordinator {
    registry: DriverRegistry,
    setup: Option<BenchSetup>,
    inventory: Option<FootprintInventory>,
    evaluation_profile: Option<EvaluationProfile>,
    protection_envelope: InputProtectionEnvelope,
}

impl Default for BenchCoordinator {
    fn default() -> Self {
        Self {
            registry: DriverRegistry::with_builtin_drivers(),
            setup: None,
            inventory: None,
            evaluation_profile: None,
            protection_envelope: InputProtectionEnvelope::default(),
        }
    }
}

impl BenchCoordinator {
    /// Builds and validates a [`BenchCoordinator`] from a [`RunConfiguration`].
    ///
    /// When `config.bench_setup` and `config.footprint_inventory` are present, validates:
    /// * At least 1 active instrument (supports 1-instrument standalone self-tests through 8+ setups).
    /// * No duplicate active [`FootprintId`] entries.
    /// * Every active footprint exists in `footprint_inventory`.
    /// * Every active footprint's `driver_id` is registered in [`DriverRegistry`].
    pub fn from_config(config: &RunConfiguration) -> Result<Self, String> {
        let registry = DriverRegistry::with_builtin_drivers();
        let evaluation_profile = config.evaluation_profile.clone();

        let (setup, inventory, protection_envelope) = match (
            &config.bench_setup,
            &config.footprint_inventory,
        ) {
            (Some(setup), Some(inventory)) => {
                validate_bench_setup(setup, inventory, &registry)?;
                let env = setup.active_protection_envelope(inventory, &registry);
                (Some(setup.clone()), Some(inventory.clone()), env)
            }
            (Some(setup), None) => {
                if setup.active_instances().is_empty() {
                    return Err(
                            "Bench setup has no enabled instruments; enable at least one instrument before starting."
                                .to_string(),
                        );
                }
                (
                    Some(setup.clone()),
                    None,
                    InputProtectionEnvelope::default(),
                )
            }
            (None, inv) => (None, inv.clone(), InputProtectionEnvelope::default()),
        };

        Ok(Self {
            registry,
            setup,
            inventory,
            evaluation_profile,
            protection_envelope,
        })
    }

    pub fn setup(&self) -> Option<&BenchSetup> {
        self.setup.as_ref()
    }

    pub fn inventory(&self) -> Option<&FootprintInventory> {
        self.inventory.as_ref()
    }

    pub fn evaluation_profile(&self) -> Option<&EvaluationProfile> {
        self.evaluation_profile.as_ref()
    }

    pub fn protection_envelope(&self) -> InputProtectionEnvelope {
        self.protection_envelope
    }

    pub fn driver_registry(&self) -> &DriverRegistry {
        &self.registry
    }

    /// Returns concise zero-bleed summary lines describing all active footprints (1..8+) and the
    /// intersected downstream protection envelope for campaign activity logging.
    pub fn active_summary_lines(&self) -> Vec<String> {
        let (Some(setup), Some(inventory)) = (&self.setup, &self.inventory) else {
            return Vec::new();
        };
        let active = setup.active_instances();
        if active.is_empty() {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let setup_name = if setup.name.trim().is_empty() {
            "Active Bench"
        } else {
            setup.name.trim()
        };
        lines.push(format!(
            "IAL Bench `{setup_name}`: {} active footprint(s)",
            active.len()
        ));
        for inst in &active {
            lines.push(format!(
                "  • {}",
                BenchSetup::spec_selector_label(inst, inventory)
            ));
        }
        if let Some(env_line) = format_protection_envelope(&self.protection_envelope) {
            lines.push(format!("  • Downstream Protection Envelope: {env_line}"));
        }
        lines
    }

    /// Enforces the intersected downstream [`InputProtectionEnvelope`] against a commanded output.
    pub fn check_output_envelope(
        &self,
        function: &CalFunction,
        nominal: f64,
        freq_hz: f64,
    ) -> Result<(), String> {
        check_output_against_envelope(&self.protection_envelope, function, nominal, freq_hz)
    }

    /// Synthesizes an immutable [`CaptureHardwareContext`] for a captured [`RangePointResult`]
    /// from the active 1..8+ bench footprints and run configuration.
    pub fn synthesize_capture_context(
        &self,
        result: &RangePointResult,
        config: &RunConfiguration,
    ) -> CaptureHardwareContext {
        let mut source_footprint_id: Option<FootprintId> = None;
        let mut source_driver_id: Option<String> = None;
        let mut reference_footprint_id: Option<FootprintId> = None;
        let mut reference_driver_id: Option<String> = None;
        let mut interconnect_footprint_ids: Vec<FootprintId> = Vec::new();
        let mut auxiliary_footprint_ids: Vec<FootprintId> = Vec::new();

        let expected_ref_driver = readback_source_driver_id(result.readback_source);

        if let (Some(setup), Some(inventory)) = (&self.setup, &self.inventory) {
            let mut fallback_ref: Option<(FootprintId, String)> = None;
            for inst in setup.active_instances() {
                let Some(fp) = inventory.get(&inst.footprint_id) else {
                    continue;
                };
                if fp.family == InstrumentFamily::Interconnect {
                    interconnect_footprint_ids.push(fp.footprint_id.clone());
                    continue;
                }
                if fp.family == InstrumentFamily::Interface {
                    continue;
                }
                match inst.instrument_type {
                    InstrumentType::Dut => {
                        if source_footprint_id.is_none() {
                            source_footprint_id = Some(fp.footprint_id.clone());
                            source_driver_id = Some(fp.driver_id.clone());
                        }
                    }
                    InstrumentType::MeasurementReference => {
                        let matches_readback = expected_ref_driver
                            .as_deref()
                            .is_some_and(|d| d == fp.driver_id);
                        if matches_readback && reference_footprint_id.is_none() {
                            reference_footprint_id = Some(fp.footprint_id.clone());
                            reference_driver_id = Some(fp.driver_id.clone());
                        } else if fallback_ref.is_none() {
                            fallback_ref = Some((fp.footprint_id.clone(), fp.driver_id.clone()));
                        } else {
                            // Additional measurement references (e.g. 3+ meter setups) remain
                            // traceable in auxiliary_footprint_ids.
                            auxiliary_footprint_ids.push(fp.footprint_id.clone());
                        }
                    }
                    InstrumentType::Standard | InstrumentType::Auxiliary => {
                        auxiliary_footprint_ids.push(fp.footprint_id.clone());
                    }
                }
            }
            if let Some((fp_id, drv_id)) = fallback_ref {
                if reference_footprint_id.is_none() {
                    reference_footprint_id = Some(fp_id);
                    reference_driver_id = Some(drv_id);
                } else {
                    auxiliary_footprint_ids.push(fp_id);
                }
            }
        }

        if source_driver_id.is_none() {
            source_driver_id = Some(calibrator_family_driver_id(config.calibrator_family).into());
        }
        if reference_driver_id.is_none() {
            reference_driver_id = expected_ref_driver;
        }

        let is_3458a = reference_driver_id.as_deref() == Some("hp_3458a");
        let is_5790 = matches!(
            reference_driver_id.as_deref(),
            Some("fluke_5790a" | "fluke_5790b")
        );
        let is_k2001 = reference_driver_id.as_deref() == Some("keithley_2001");

        let true_ohms = match reference_driver_id.as_deref() {
            Some("datron_1281") => config.datron1281_true_ohms,
            Some("datron_1271") => config.datron1271_true_ohms,
            Some("datron_4950") => config.datron4950_true_ohms,
            Some("fluke_8508a") => config.fluke8508a_true_ohms,
            Some("keithley_2001") => config.keithley2001_ocomp,
            Some("keithley_2002") => config.keithley2002_ocomp,
            Some("hp_3458a") => config.meter_ocomp_mode != pandora_instruments::MeterOcompMode::Off,
            _ => false,
        };

        let mode_flags = CaptureModeFlags {
            true_ohms,
            use_5725a_booster: config.current_post
                == crate::protocol::CurrentPostChoice::Boost5725A,
            keithley2001_preamp_1801: is_k2001 && config.keithley2001_preamp_1801,
            meter_3458a_tier: is_3458a.then_some(config.effective_meter_ref_tier()),
            fluke_5790_input: is_5790.then_some(config.meter_5790a_input),
            fluke_5790_hires: is_5790.then_some(config.meter_5790a_hires),
            external_shunt_ohms: None,
            ac_filter_band: None,
        };

        let source_range_token =
            (!result.range_token.trim().is_empty()).then(|| result.range_token.trim().to_string());
        let reference_range_token = result
            .dmm_range_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        CaptureHardwareContext {
            source_footprint_id,
            reference_footprint_id,
            interconnect_footprint_ids,
            auxiliary_footprint_ids,
            source_driver_id,
            reference_driver_id,
            source_range_si: Some(result.nominal.abs()),
            source_range_token,
            reference_range_si: None,
            reference_range_token,
            mode_flags,
        }
    }

    /// Stamps `capture_context` onto `result` (when not already populated) and applies the active
    /// [`EvaluationProfile`] (when present and the point was not skipped) so emitted points
    /// immediately reflect per-footprint spec selections and operator overrides.
    pub fn stamp_point(&self, result: &mut RangePointResult, config: &RunConfiguration) {
        if result.capture_context.is_none() {
            result.capture_context = Some(self.synthesize_capture_context(result, config));
        }
        if !result.is_skipped() {
            if let Some(ref profile) = self.evaluation_profile {
                let _ = recalculate_range_point(result, profile);
            }
        }
    }
}

/// Validates a 1..8+ instrument [`BenchSetup`] against [`FootprintInventory`] and [`DriverRegistry`].
pub fn validate_bench_setup(
    setup: &BenchSetup,
    inventory: &FootprintInventory,
    registry: &DriverRegistry,
) -> Result<(), String> {
    let active = setup.active_instances();
    if active.is_empty() {
        return Err(
            "Bench setup has no enabled instruments; enable at least one instrument before starting."
                .to_string(),
        );
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for inst in active {
        if !seen.insert(inst.footprint_id.as_str()) {
            return Err(format!(
                "Bench setup contains duplicate active footprint `{}`.",
                inst.footprint_id
            ));
        }
        let fp = inventory.get(&inst.footprint_id).ok_or_else(|| {
            format!(
                "Bench setup references unknown footprint `{}` not present in Footprint Inventory.",
                inst.footprint_id
            )
        })?;
        if registry.get(&fp.driver_id).is_none() {
            return Err(format!(
                "Footprint `{}` references unregistered IAL driver `{}`.",
                fp.footprint_id, fp.driver_id
            ));
        }
    }
    let dup_eps = setup.duplicate_endpoint_overrides();
    if !dup_eps.is_empty() {
        let details = dup_eps
            .into_iter()
            .map(|(ep, ids)| {
                let joined = ids
                    .into_iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("endpoint `{ep}` shared by [{joined}]")
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!(
            "Bench setup has duplicate active instrument address(es): {details}. Assign distinct addresses for multiple instances."
        ));
    }
    Ok(())
}

/// Validates a commanded `(function, nominal, freq_hz)` output against an intersected
/// [`InputProtectionEnvelope`].
pub fn check_output_against_envelope(
    envelope: &InputProtectionEnvelope,
    function: &CalFunction,
    nominal: f64,
    freq_hz: f64,
) -> Result<(), String> {
    let mag = nominal.abs();
    match function {
        CalFunction::DcVolts => {
            if let Some(max_v) = envelope.max_dc_volts {
                if mag > max_v * (1.0 + 1e-6) {
                    return Err(format!(
                        "Commanded DC voltage {mag:.6} V exceeds active downstream protection ceiling ({max_v:.3} V)."
                    ));
                }
            }
        }
        CalFunction::AcVolts | CalFunction::WidebandAc => {
            if let Some(max_v) = envelope.max_ac_volts_rms {
                if mag > max_v * (1.0 + 1e-6) {
                    return Err(format!(
                        "Commanded AC voltage {mag:.6} Vrms exceeds active downstream protection ceiling ({max_v:.3} Vrms)."
                    ));
                }
            }
            if let Some(max_vhz) = envelope.max_ac_volt_hz {
                let vhz = mag * freq_hz.abs();
                if vhz > max_vhz * (1.0 + 1e-6) {
                    return Err(format!(
                        "Commanded AC Volt-Hz product {vhz:.3e} V·Hz exceeds active downstream protection ceiling ({max_vhz:.3e} V·Hz)."
                    ));
                }
            }
        }
        CalFunction::DcCurrent => {
            if let Some(max_a) = envelope.max_dc_amps {
                if mag > max_a * (1.0 + 1e-6) {
                    return Err(format!(
                        "Commanded DC current {mag:.6} A exceeds active downstream protection ceiling ({max_a:.3} A)."
                    ));
                }
            }
        }
        CalFunction::AcCurrent => {
            if let Some(max_a) = envelope.max_ac_amps_rms {
                if mag > max_a * (1.0 + 1e-6) {
                    return Err(format!(
                        "Commanded AC current {mag:.6} Arms exceeds active downstream protection ceiling ({max_a:.3} Arms)."
                    ));
                }
            }
        }
        CalFunction::Resistance2W | CalFunction::Resistance4W => {}
    }
    Ok(())
}

/// Formats non-empty ceilings of an [`InputProtectionEnvelope`] for logs and PDF headers.
pub fn format_protection_envelope(env: &InputProtectionEnvelope) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(v) = env.max_dc_volts {
        parts.push(format!("DC <= {v:.0} V"));
    }
    if let Some(v) = env.max_ac_volts_rms {
        parts.push(format!("AC <= {v:.0} Vrms"));
    }
    if let Some(a) = env.max_dc_amps {
        parts.push(format!("DCI <= {a:.2} A"));
    }
    if let Some(a) = env.max_ac_amps_rms {
        parts.push(format!("ACI <= {a:.2} Arms"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

pub fn calibrator_family_driver_id(family: CalibratorFamily) -> &'static str {
    match family {
        CalibratorFamily::Fluke5700A => "fluke_5700a",
        CalibratorFamily::Fluke5700Aep => "fluke_5700aep",
        CalibratorFamily::Fluke5720A => "fluke_5720a",
        CalibratorFamily::Fluke5730A => "fluke_5730a",
        CalibratorFamily::Datron4708 => "datron_4708",
        CalibratorFamily::Datron4808 => "datron_4808",
        CalibratorFamily::Datron4200A => "datron_4200a",
        CalibratorFamily::Fluke5440B => "fluke_5440b",
        CalibratorFamily::Fluke5450A => "fluke_5450a",
    }
}

pub fn readback_source_driver_id(source: Option<ReadbackSource>) -> Option<String> {
    let drv = match source? {
        ReadbackSource::Hp3458A | ReadbackSource::SimulatedHp3458A => "hp_3458a",
        ReadbackSource::Fluke5790A | ReadbackSource::SimulatedFluke5790A => "fluke_5790a",
        ReadbackSource::Datron1271 | ReadbackSource::SimulatedDatron1271 => "datron_1271",
        ReadbackSource::Datron1281 | ReadbackSource::SimulatedDatron1281 => "datron_1281",
        ReadbackSource::Datron4950 | ReadbackSource::SimulatedDatron4950 => "datron_4950",
        ReadbackSource::Fluke8508a | ReadbackSource::SimulatedFluke8508a => "fluke_8508a",
        ReadbackSource::Keithley2001 | ReadbackSource::SimulatedKeithley2001 => "keithley_2001",
        ReadbackSource::Keithley2002 | ReadbackSource::SimulatedKeithley2002 => "keithley_2002",
        ReadbackSource::Hp34420a | ReadbackSource::SimulatedHp34420a => "hp_34420a",
        ReadbackSource::Keithley182 | ReadbackSource::SimulatedKeithley182 => "keithley_182",
        ReadbackSource::Keithley2182 | ReadbackSource::SimulatedKeithley2182 => "keithley_2182a",
        ReadbackSource::SiglentSdm3065x | ReadbackSource::SimulatedSiglentSdm3065x => {
            "siglent_sdm3065x"
        }
    };
    Some(drv.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_eval::{FootprintSpecProfile, FootprintSpecSelection, UserPointOverride};
    use crate::manual_specs::CalInterval;
    use crate::{CalibrationPhase, SampleBurstStats, SpecGrade};
    use chrono::Utc;
    use pandora_instruments::ial::{InstrumentFootprint, InstrumentInstance, InterconnectMetadata};

    fn make_fp(
        id: &str,
        driver: &str,
        family: InstrumentFamily,
        mfg: &str,
        model: &str,
        tag: &str,
    ) -> InstrumentFootprint {
        InstrumentFootprint {
            footprint_id: FootprintId::new(id).unwrap(),
            serial_number: format!("SN-{id}"),
            family,
            driver_id: driver.to_string(),
            manufacturer: mfg.to_string(),
            model: model.to_string(),
            display_tag: tag.to_string(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: (family == InstrumentFamily::Interconnect)
                .then(InterconnectMetadata::default),
            fixed_point_standard: None,
        }
    }

    fn make_inst(id: &str, ty: InstrumentType) -> InstrumentInstance {
        InstrumentInstance {
            footprint_id: FootprintId::new(id).unwrap(),
            instrument_type: ty,
            enabled: true,
            selected_spec_interval: None,
            pre_commands: None,
            endpoint_override: None,
        }
    }

    fn sample_point(nominal: f64, readback: Option<ReadbackSource>) -> RangePointResult {
        RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "10 V".to_string(),
            point_label: format!("{nominal} V DC"),
            dmm_range_label: Some("10 V".to_string()),
            nominal,
            nominal_setpoint: Some(nominal),
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_freq_hz: None,
            spec_ppm: 10.0,
            ref_uncert_ppm: Some(2.0),
            tur: Some(5.0),
            spec_source: "Test".to_string(),
            pre_stats: SampleBurstStats::compute_with_discard(
                nominal,
                vec![nominal + 1e-6, nominal + 2e-6],
                0,
                None,
            ),
            pre_grade: SpecGrade::Pass,
            applied_adjustment: None,
            post_stats: None,
            post_grade: None,
            pct_of_spec_pre: 1.5,
            pct_of_spec_post: None,
            env_temp_c: Some(23.0),
            env_rh_pct: Some(45.0),
            env_pressure_hpa: Some(1013.25),
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 1,
            env_temp_samples_c: vec![23.0],
            env_rh_samples_pct: vec![45.0],
            env_pressure_samples_hpa: vec![1013.25],
            skipped_reason: None,
            notes: String::new(),
            annotation: None,
            readback_source: readback,
            run_id: None,
            point_id: "DCV|10|0".to_string(),
            capture_stage: None,
            attempt: Some(1),
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            instrument_roles: None,
            readback_at: None,
            env_age_secs: None,
            units_basis: None,
            failed_attempts: Vec::new(),
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        }
    }

    #[test]
    fn single_instrument_standalone_bench_validates_and_stamps_zero_bleed_context() {
        let mut inv = FootprintInventory::default();
        inv.upsert(make_fp(
            "FP_4808_A",
            "datron_4808",
            InstrumentFamily::Calibrator,
            "Datron",
            "4808",
            "Lab-4808",
        ));
        let setup = BenchSetup {
            name: "Standalone 4808 Self-Test".into(),
            description: String::new(),
            instances: vec![make_inst("FP_4808_A", InstrumentType::Dut)],
        };
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Datron4808,
            bench_setup: Some(setup),
            footprint_inventory: Some(inv),
            ..Default::default()
        };

        let coord = BenchCoordinator::from_config(&cfg).expect("standalone setup must validate");
        let lines = coord.active_summary_lines();
        let joined = lines.join("\n");
        assert!(joined.contains("Lab-4808"));
        assert!(!joined.contains("3458A"));
        assert!(!joined.contains("5720A"));

        let mut pt = sample_point(10.0, None);
        coord.stamp_point(&mut pt, &cfg);
        let ctx = pt.capture_context.expect("capture_context stamped");
        assert_eq!(
            ctx.source_footprint_id.as_ref().unwrap().as_str(),
            "FP_4808_A"
        );
        assert_eq!(ctx.source_driver_id.as_deref(), Some("datron_4808"));
        assert!(ctx.reference_footprint_id.is_none());
        assert!(ctx.interconnect_footprint_ids.is_empty());
    }

    #[test]
    fn nine_instrument_bench_coordinates_footprints_envelopes_and_live_eval() {
        let mut inv = FootprintInventory::default();
        inv.upsert(make_fp(
            "FP_DUT_4808",
            "datron_4808",
            InstrumentFamily::Calibrator,
            "Datron",
            "4808",
            "DUT-4808",
        ));
        inv.upsert(make_fp(
            "FP_REF_1281",
            "datron_1281",
            InstrumentFamily::Multimeter,
            "Datron",
            "1281",
            "Ref-1281",
        ));
        inv.upsert(make_fp(
            "FP_REF_K182",
            "keithley_182",
            InstrumentFamily::Voltmeter,
            "Keithley",
            "182",
            "NVM-182",
        ));
        inv.upsert(make_fp(
            "FP_STD_732B",
            "fluke_732b",
            InstrumentFamily::FixedPointStandard,
            "Fluke",
            "732B",
            "Std-10V",
        ));
        inv.upsert(make_fp(
            "FP_STD_742A",
            "fluke_742a",
            InstrumentFamily::FixedPointStandard,
            "Fluke",
            "742A-10k",
            "Std-10k",
        ));
        inv.upsert(make_fp(
            "FP_DIV_752A",
            "fluke_752a",
            InstrumentFamily::ManualDevice,
            "Fluke",
            "752A",
            "Div-752A",
        ));
        inv.upsert(make_fp(
            "FP_AUX_THP",
            "generic_thp_sensor",
            InstrumentFamily::ManualDevice,
            "Lab",
            "THP",
            "Lab-THP",
        ));
        inv.upsert(make_fp(
            "FP_LEAD_HI",
            "generic_interconnect",
            InstrumentFamily::Interconnect,
            "Pomona",
            "PTFE",
            "Lead-HI",
        ));
        inv.upsert(make_fp(
            "FP_LEAD_LO",
            "generic_interconnect",
            InstrumentFamily::Interconnect,
            "Pomona",
            "PTFE",
            "Lead-LO",
        ));

        let setup = BenchSetup {
            name: "9-Instrument Metrology Bench".into(),
            description: String::new(),
            instances: vec![
                make_inst("FP_DUT_4808", InstrumentType::Dut),
                make_inst("FP_REF_1281", InstrumentType::MeasurementReference),
                make_inst("FP_REF_K182", InstrumentType::MeasurementReference),
                make_inst("FP_STD_732B", InstrumentType::Standard),
                make_inst("FP_STD_742A", InstrumentType::Standard),
                make_inst("FP_DIV_752A", InstrumentType::Standard),
                make_inst("FP_AUX_THP", InstrumentType::Auxiliary),
                make_inst("FP_LEAD_HI", InstrumentType::Auxiliary),
                make_inst("FP_LEAD_LO", InstrumentType::Auxiliary),
            ],
        };

        let mut profile = EvaluationProfile::new("9-Inst Eval");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            FootprintId::new("FP_DUT_4808").unwrap(),
            "datron_4808",
            CalInterval::Days90,
        ));
        let mut ref_prof = FootprintSpecProfile::published(
            FootprintId::new("FP_REF_1281").unwrap(),
            "datron_1281",
            CalInterval::Days90,
        );
        ref_prof.selection = FootprintSpecSelection::CustomFixedPpm(1.25);
        profile.set_footprint_profile(ref_prof);
        profile.set_user_override(
            "DCV|10|0",
            &FootprintId::new("FP_DUT_4808").unwrap(),
            UserPointOverride::new(4.5),
        );

        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Datron4808,
            bench_setup: Some(setup),
            footprint_inventory: Some(inv),
            evaluation_profile: Some(profile),
            ..Default::default()
        };

        let coord = BenchCoordinator::from_config(&cfg).expect("9-instrument setup validates");
        // Intersected envelope must honor Keithley 182's 30 V DC ceiling.
        assert!(coord
            .check_output_envelope(&CalFunction::DcVolts, 10.0, 0.0)
            .is_ok());
        assert!(coord
            .check_output_envelope(&CalFunction::DcVolts, 100.0, 0.0)
            .is_err());

        let mut pt = sample_point(10.0, Some(ReadbackSource::Datron1281));
        coord.stamp_point(&mut pt, &cfg);
        let ctx = pt.capture_context.as_ref().expect("context stamped");
        assert_eq!(
            ctx.source_footprint_id.as_ref().unwrap().as_str(),
            "FP_DUT_4808"
        );
        assert_eq!(
            ctx.reference_footprint_id.as_ref().unwrap().as_str(),
            "FP_REF_1281"
        );
        assert_eq!(ctx.interconnect_footprint_ids.len(), 2);
        assert_eq!(ctx.auxiliary_footprint_ids.len(), 5);
        // EvaluationProfile override (4.5 ppm) and custom ref (1.25 ppm) were applied live!
        assert!((pt.spec_ppm - 4.5).abs() < 1e-9);
        assert!((pt.ref_uncert_ppm.unwrap() - 1.25).abs() < 1e-9);
    }

    #[test]
    fn invalid_bench_setup_rejects_unknown_footprint() {
        let setup = BenchSetup {
            name: "Broken".into(),
            description: String::new(),
            instances: vec![make_inst("FP_MISSING", InstrumentType::Dut)],
        };
        let cfg = RunConfiguration {
            bench_setup: Some(setup),
            footprint_inventory: Some(FootprintInventory::default()),
            ..Default::default()
        };
        let err = BenchCoordinator::from_config(&cfg).unwrap_err();
        assert!(err.contains("FP_MISSING"));
    }

    #[test]
    fn all_calibrator_families_are_registered_in_builtin_ial_registry() {
        let reg = DriverRegistry::with_builtin_drivers();
        for family in [
            CalibratorFamily::Fluke5700A,
            CalibratorFamily::Fluke5700Aep,
            CalibratorFamily::Fluke5720A,
            CalibratorFamily::Fluke5730A,
            CalibratorFamily::Datron4708,
            CalibratorFamily::Datron4808,
            CalibratorFamily::Datron4200A,
            CalibratorFamily::Fluke5440B,
            CalibratorFamily::Fluke5450A,
        ] {
            let driver_id = calibrator_family_driver_id(family);
            assert!(
                reg.get(driver_id).is_some(),
                "CalibratorFamily::{family:?} maps to unregistered IAL driver `{driver_id}`"
            );
        }
    }

    #[test]
    fn fluke_5440b_bench_setup_validates_and_evaluates_live_dcv_specs() {
        let mut inv = FootprintInventory::default();
        inv.upsert(make_fp(
            "FP_CAL_5440B_A",
            "fluke_5440b",
            InstrumentFamily::Calibrator,
            "Fluke",
            "5440A/B",
            "5440B-Main",
        ));
        inv.upsert(make_fp(
            "FP_DMM_3458A_A",
            "hp_3458a",
            InstrumentFamily::Multimeter,
            "HP/Agilent/Keysight",
            "3458A",
            "3458A-Ref",
        ));
        let setup = BenchSetup {
            name: "Fluke 5440B DCV Bench".into(),
            description: String::new(),
            instances: vec![
                make_inst("FP_CAL_5440B_A", InstrumentType::Dut),
                make_inst("FP_DMM_3458A_A", InstrumentType::MeasurementReference),
            ],
        };
        let mut profile = EvaluationProfile::new("Fluke 5440B Eval");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            FootprintId::new("FP_CAL_5440B_A").unwrap(),
            "fluke_5440b",
            CalInterval::Days90,
        ));
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5440B,
            bench_setup: Some(setup),
            footprint_inventory: Some(inv),
            evaluation_profile: Some(profile),
            ..Default::default()
        };
        let coord = BenchCoordinator::from_config(&cfg)
            .expect("Fluke 5440B + HP 3458A setup must validate cleanly");
        let mut pt = sample_point(10.0, Some(ReadbackSource::Hp3458A));
        coord.stamp_point(&mut pt, &cfg);
        assert!(pt.spec_ppm > 3.0 && pt.spec_ppm < 5.0);
        assert!(pt.spec_source.contains("Fluke 5440A/B"));
    }

    #[test]
    fn datron_4200a_bench_setup_validates_and_evaluates_live_acv_and_aci_specs() {
        let mut inv = FootprintInventory::default();
        inv.upsert(make_fp(
            "FP_CAL_4200A_A",
            "datron_4200a",
            InstrumentFamily::Calibrator,
            "Datron",
            "4200A",
            "4200A-AC",
        ));
        inv.upsert(make_fp(
            "FP_DMM_3458A_A",
            "hp_3458a",
            InstrumentFamily::Multimeter,
            "HP/Agilent/Keysight",
            "3458A",
            "3458A-Ref",
        ));
        let setup = BenchSetup {
            name: "Datron 4200A AC Bench".into(),
            description: String::new(),
            instances: vec![
                make_inst("FP_CAL_4200A_A", InstrumentType::Dut),
                make_inst("FP_DMM_3458A_A", InstrumentType::MeasurementReference),
            ],
        };
        let mut profile = EvaluationProfile::new("Datron 4200A Eval");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            FootprintId::new("FP_CAL_4200A_A").unwrap(),
            "datron_4200a",
            CalInterval::Days90,
        ));
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Datron4200A,
            bench_setup: Some(setup),
            footprint_inventory: Some(inv),
            evaluation_profile: Some(profile),
            ..Default::default()
        };
        let coord = BenchCoordinator::from_config(&cfg)
            .expect("Datron 4200A + HP 3458A setup must validate cleanly");
        let mut pt = sample_point(10.0, Some(ReadbackSource::Hp3458A));
        pt.function = "ACV".to_string();
        pt.freq_hz = 1000.0;
        pt.range_token = "10 V".to_string();
        coord.stamp_point(&mut pt, &cfg);
        assert!(
            pt.spec_ppm > 100.0 && pt.spec_ppm < 150.0,
            "expected ~120 ppm 90d ACV spec on 10 V @ 1 kHz, got {}",
            pt.spec_ppm
        );
        assert!(pt.spec_source.contains("Datron 4200A"));
    }

    #[test]
    fn pure_ial_capability_routing_replaces_legacy_booleans() {
        use pandora_transport::EndpointConfig;

        let mut cfg = RunConfiguration::default();
        assert!(cfg.has_reference_dmm());
        assert!(!cfg.has_ac_transfer_standard());
        assert!(!cfg.has_dcc_bridge());

        cfg.set_reference_dmm_enabled(false);
        assert!(!cfg.has_reference_dmm());
        assert!(cfg.bench_setup.is_some());
        assert!(cfg.footprint_inventory.is_some());

        cfg.set_ac_transfer_standard_enabled(
            true,
            Some(EndpointConfig::Simulated {
                profile: "Sim5790A".into(),
                pad: 6,
            }),
        );
        assert!(cfg.has_ac_transfer_standard());
        assert!(cfg.meter_5790a_endpoint.is_some());

        cfg.set_dcc_bridge_enabled(
            true,
            Some(EndpointConfig::Simulated {
                profile: "mil6010b".into(),
                pad: 15,
            }),
        );
        assert!(cfg.has_dcc_bridge());
        assert!(cfg.mil6010b_endpoint.is_some());

        cfg.set_ac_transfer_standard_enabled(false, None);
        cfg.set_dcc_bridge_enabled(false, None);
        assert!(!cfg.has_ac_transfer_standard());
        assert!(cfg.meter_5790a_endpoint.is_none());
        assert!(!cfg.has_dcc_bridge());
        assert!(cfg.mil6010b_endpoint.is_none());

        cfg.set_reference_dmm_enabled(true);
        assert!(cfg.has_reference_dmm());
    }

    #[test]
    fn multiple_instances_of_same_instrument_on_distinct_addresses_are_supported() {
        let mut inv = FootprintInventory::default();
        inv.upsert(make_fp(
            "FP_CAL_5720A_DUT",
            "fluke_5720a",
            InstrumentFamily::Calibrator,
            "Fluke",
            "5720A",
            "5720A-DUT",
        ));
        inv.upsert(make_fp(
            "FP_CAL_5720A_REF",
            "fluke_5720a",
            InstrumentFamily::Calibrator,
            "Fluke",
            "5720A",
            "5720A-REF",
        ));
        inv.upsert(make_fp(
            "FP_DMM_3458A_A",
            "hp_3458a",
            InstrumentFamily::Multimeter,
            "HP",
            "3458A",
            "3458A-A",
        ));
        inv.upsert(make_fp(
            "FP_DMM_3458A_B",
            "hp_3458a",
            InstrumentFamily::Multimeter,
            "HP",
            "3458A",
            "3458A-B",
        ));

        let mut cal_dut = make_inst("FP_CAL_5720A_DUT", InstrumentType::Dut);
        cal_dut.endpoint_override = Some("GPIB0::4::INSTR".to_string());
        let mut cal_ref = make_inst("FP_CAL_5720A_REF", InstrumentType::MeasurementReference);
        cal_ref.endpoint_override = Some("GPIB0::5::INSTR".to_string());
        let mut dmm_a = make_inst("FP_DMM_3458A_A", InstrumentType::MeasurementReference);
        dmm_a.endpoint_override = Some("GPIB0::22::INSTR".to_string());
        let mut dmm_b = make_inst("FP_DMM_3458A_B", InstrumentType::MeasurementReference);
        dmm_b.endpoint_override = Some("GPIB0::23::INSTR".to_string());

        let setup = BenchSetup {
            name: "Dual 5720A + Dual 3458A Bench".into(),
            description: String::new(),
            instances: vec![
                cal_dut.clone(),
                cal_ref.clone(),
                dmm_a.clone(),
                dmm_b.clone(),
            ],
        };
        assert_eq!(
            setup.active_instances_for_driver(&inv, "fluke_5720a").len(),
            2
        );
        assert_eq!(setup.active_instances_for_driver(&inv, "hp_3458a").len(), 2);

        let cfg = RunConfiguration {
            bench_setup: Some(setup),
            footprint_inventory: Some(inv.clone()),
            ..Default::default()
        };
        assert!(cfg.has_reference_dmm());
        let coord = BenchCoordinator::from_config(&cfg)
            .expect("two instances of the same model on distinct addresses must validate cleanly");
        assert_eq!(coord.setup().unwrap().active_instances().len(), 4);

        // Duplicate address on two active instances must be rejected.
        let mut dup_cal_ref = cal_ref;
        dup_cal_ref.endpoint_override = Some("GPIB0::4::INSTR".to_string());
        let dup_cfg = RunConfiguration {
            bench_setup: Some(BenchSetup {
                name: "Duplicate Address Bench".into(),
                description: String::new(),
                instances: vec![cal_dut, dup_cal_ref],
            }),
            footprint_inventory: Some(inv),
            ..Default::default()
        };
        let err = BenchCoordinator::from_config(&dup_cfg)
            .expect_err("duplicate active endpoint override must be rejected");
        assert!(
            err.contains("duplicate active instrument address"),
            "unexpected error: {err}"
        );
    }
}
