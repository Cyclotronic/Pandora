//! Driver-backed diagnostic classification and live telemetry projection.
//!
//! Centralizes instrument-specific fault/INFO rules and VFD telemetry projection inside
//! `pandora-instruments` so `pandora-core` and `pandora-gui` never branch on model-specific
//! fault codes or payload strings directly.

use crate::fluke5700;
use pandora_instruments_common::{
    human_calibrator_range_label, CalFunction, CalibratorLiveState, CalibratorModel,
    DiagnosticNotice, DiagnosticSeverity, InstrumentLiveTelemetry, Meter3458ALiveState,
    TelemetryAuxField,
};

/// Classifies an instrument diagnostic or fault-queue entry using driver-owned rules.
///
/// * Code `0` is always [`DiagnosticSeverity::Info`].
/// * Driver-recognized informational codes (such as Fluke 57xx code `3904`, missing
///   optional assemblies A5/A6) are classified as [`DiagnosticSeverity::Info`].
/// * All other non-zero codes default to [`DiagnosticSeverity::Fault`].
pub fn classify_instrument_diagnostic(
    code: u16,
    message: &str,
    source: Option<&str>,
) -> DiagnosticNotice {
    let severity = if code == 0 || fluke5700::is_fluke_57xx_info_fault(code, message) {
        DiagnosticSeverity::Info
    } else {
        DiagnosticSeverity::Fault
    };
    DiagnosticNotice::new(code, severity, message, source.map(str::to_string))
}

/// Classifies a single bus trace frame payload into an optional [`DiagnosticSeverity`] for
/// I/O stream highlighting.
///
/// Driver-owned informational payloads (e.g. Fluke 57xx code `3904` / `EXPLAIN? 3904`) take
/// precedence and return `Some(DiagnosticSeverity::Info)` rather than error styling.
pub fn classify_bus_payload_severity(
    direction_is_error: bool,
    payload: &str,
) -> Option<DiagnosticSeverity> {
    if fluke5700::is_fluke_57xx_info_bus_payload(payload) {
        return Some(DiagnosticSeverity::Info);
    }
    if direction_is_error {
        return Some(DiagnosticSeverity::Fault);
    }
    let up = payload.to_ascii_uppercase();
    if up.contains("FAULT") || up.contains("ERROR") || up.contains("TIMEOUT") {
        Some(DiagnosticSeverity::Fault)
    } else {
        None
    }
}

fn calibrator_model_label(model: CalibratorModel) -> &'static str {
    match model {
        CalibratorModel::Fluke5700Aep => "Fluke 5700A EP",
        CalibratorModel::Fluke5700A => "Fluke 5700A",
        CalibratorModel::Fluke5720A => "Fluke 5720A",
        CalibratorModel::Fluke5730A => "Fluke 5730A",
        CalibratorModel::Fluke5440B => "Fluke 5440B",
        CalibratorModel::Fluke5450A => "Fluke 5450A",
        CalibratorModel::Datron4808 => "Datron 4808",
        CalibratorModel::Datron4708 => "Datron 4708",
        CalibratorModel::Datron4200A => "Datron 4200A",
    }
}

/// Projects a [`CalibratorLiveState`] snapshot into a driver-agnostic [`InstrumentLiveTelemetry`].
pub fn calibrator_live_telemetry(cs: &CalibratorLiveState) -> InstrumentLiveTelemetry {
    let model_lbl = calibrator_model_label(cs.model);
    let notice = cs
        .last_fault
        .as_ref()
        .map(|(code, msg)| classify_instrument_diagnostic(*code, msg, Some(model_lbl)));
    let range_label = human_calibrator_range_label(&cs.active_range);
    let freq = match cs.function {
        Some(CalFunction::AcVolts | CalFunction::AcCurrent | CalFunction::WidebandAc)
            if cs.frequency_hz > 0.0 =>
        {
            Some(cs.frequency_hz)
        }
        _ => None,
    };

    let mut aux_fields = Vec::with_capacity(3);
    aux_fields.push(TelemetryAuxField {
        key: "RANGE".to_string(),
        value: if cs.range_locked {
            format!("{range_label} [LOCK]")
        } else {
            format!("{range_label} [AUTO]")
        },
        severity: None,
        emphasized: cs.range_locked,
    });
    if let Some(u) = cs.live_uncert_ppm {
        aux_fields.push(TelemetryAuxField {
            key: "UNCERT".to_string(),
            value: format!("±{u:.2} ppm"),
            severity: None,
            emphasized: false,
        });
    }
    if let Some(ref n) = notice {
        aux_fields.push(TelemetryAuxField {
            key: n.severity.label().to_string(),
            value: n.display_summary(),
            severity: Some(n.severity),
            emphasized: true,
        });
    } else if let Some(ct) = cs.cal_temp_c {
        aux_fields.push(TelemetryAuxField {
            key: "CAL TEMP".to_string(),
            value: format!("{ct:.1} °C"),
            severity: None,
            emphasized: false,
        });
    } else {
        aux_fields.push(TelemetryAuxField {
            key: "STATE".to_string(),
            value: if cs.operate {
                "OPERATE ACTIVE".to_string()
            } else {
                "STANDBY SAFE".to_string()
            },
            severity: None,
            emphasized: cs.operate,
        });
    }

    InstrumentLiveTelemetry {
        instrument_label: model_lbl.to_string(),
        serial: cs.serial.clone(),
        updated_at: cs.updated_at,
        certainty: cs.state_certainty.clone(),
        output_energized: cs.operate,
        high_voltage_active: cs.high_voltage_active,
        primary_value: Some(cs.output_value),
        primary_unit: cs.output_unit.clone(),
        frequency_hz: freq,
        active_range_label: range_label,
        range_locked: cs.range_locked,
        uncertainty_ppm: cs.live_uncert_ppm,
        internal_temp_c: cs.cal_temp_c,
        notice,
        aux_fields,
    }
}

fn parse_meter_function(func: &str) -> CalFunction {
    let up = func.trim().to_ascii_uppercase();
    if up.contains("ACV") {
        CalFunction::AcVolts
    } else if up.contains("DCI") {
        CalFunction::DcCurrent
    } else if up.contains("ACI") {
        CalFunction::AcCurrent
    } else if up.contains("OHMF") || up.contains("4W") {
        CalFunction::Resistance4W
    } else if up.contains("OHM") {
        CalFunction::Resistance2W
    } else {
        CalFunction::DcVolts
    }
}

/// Projects a [`Meter3458ALiveState`] snapshot into a driver-agnostic [`InstrumentLiveTelemetry`].
pub fn meter_3458a_live_telemetry(ms: &Meter3458ALiveState) -> InstrumentLiveTelemetry {
    let range_label = crate::hp3458a::format_3458a_range_label(
        parse_meter_function(&ms.active_function),
        ms.meter_range,
    );
    let mut aux_fields = Vec::with_capacity(3);
    aux_fields.push(TelemetryAuxField {
        key: "RANGE".to_string(),
        value: range_label.clone(),
        severity: None,
        emphasized: false,
    });
    if let Some(t) = ms.internal_temp_c {
        aux_fields.push(TelemetryAuxField {
            key: "TEMP".to_string(),
            value: format!("{t:.1} °C"),
            severity: if ms.acal_recommended() {
                Some(DiagnosticSeverity::Warn)
            } else {
                None
            },
            emphasized: ms.acal_recommended(),
        });
    }
    if let Some(sp) = ms.spread_ppm {
        aux_fields.push(TelemetryAuxField {
            key: "SPREAD".to_string(),
            value: format!("{sp:.2} ppm"),
            severity: None,
            emphasized: false,
        });
    }

    InstrumentLiveTelemetry {
        instrument_label: if ms.id_string.trim().is_empty() {
            "HP 3458A".to_string()
        } else {
            ms.id_string.clone()
        },
        serial: String::new(),
        updated_at: ms.updated_at,
        certainty: ms.state_certainty.clone(),
        output_energized: false,
        high_voltage_active: false,
        primary_value: ms.latest_reading.or(ms.rolling_mean),
        primary_unit: ms.active_function.clone(),
        frequency_hz: None,
        active_range_label: range_label,
        range_locked: true,
        uncertainty_ppm: ms.spread_ppm,
        internal_temp_c: ms.internal_temp_c,
        notice: None,
        aux_fields,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use pandora_instruments_common::HardwareStateCertainty;

    #[test]
    fn diagnostic_classification_separates_info_from_faults() {
        let zero = classify_instrument_diagnostic(0, "No fault", Some("Fluke 5720A"));
        assert_eq!(zero.severity, DiagnosticSeverity::Info);
        assert_eq!(zero.severity.label(), "INFO");

        let opt_missing = classify_instrument_diagnostic(
            3904,
            "Optional Assemblies A5/A6 Are Missing",
            Some("Fluke 5720A"),
        );
        assert_eq!(opt_missing.severity, DiagnosticSeverity::Info);
        assert_eq!(
            opt_missing.display_summary(),
            "3904: Optional Assemblies A5/A6 Are Missing"
        );

        let real_fault =
            classify_instrument_diagnostic(3905, "A6: Phase Lock Loop Fault", Some("Fluke 5720A"));
        assert_eq!(real_fault.severity, DiagnosticSeverity::Fault);
        assert_eq!(real_fault.severity.label(), "FAULT");
    }

    #[test]
    fn bus_payload_severity_classifies_info_before_fault_keywords() {
        assert_eq!(
            classify_bus_payload_severity(false, "3904"),
            Some(DiagnosticSeverity::Info)
        );
        assert_eq!(
            classify_bus_payload_severity(false, "EXPLAIN? 3904"),
            Some(DiagnosticSeverity::Info)
        );
        assert_eq!(
            classify_bus_payload_severity(true, "Optional Assemblies A5/A6 Are Missing"),
            Some(DiagnosticSeverity::Info)
        );
        assert_eq!(classify_bus_payload_severity(false, "EXPLAIN? 3905"), None);
        assert_eq!(
            classify_bus_payload_severity(false, "FAULT? -> 3905"),
            Some(DiagnosticSeverity::Fault)
        );
        assert_eq!(
            classify_bus_payload_severity(true, "I/O timeout"),
            Some(DiagnosticSeverity::Fault)
        );
    }

    #[test]
    fn calibrator_live_telemetry_projects_info_notice_cleanly() {
        let st = CalibratorLiveState {
            state_certainty: HardwareStateCertainty::Verified,
            live_uncert_ppm: Some(3.5),
            cur_post: String::new(),
            updated_at: Utc::now(),
            model: CalibratorModel::Fluke5720A,
            serial: "0000100".to_string(),
            firmware: "1.3".to_string(),
            operate: false,
            high_voltage_active: false,
            function: Some(CalFunction::DcVolts),
            output_value: 10.0,
            output_unit: "V".to_string(),
            frequency_hz: 0.0,
            active_range: "11V".to_string(),
            range_locked: true,
            ext_sense: false,
            ext_guard: false,
            boost_5725a: false,
            cal_switch_enabled: None,
            cal_temp_c: Some(23.4),
            last_fault: Some((3904, "Optional Assemblies A5/A6 Are Missing".to_string())),
        };
        let tel = calibrator_live_telemetry(&st);
        assert_eq!(tel.instrument_label, "Fluke 5720A");
        let notice = tel.notice.expect("notice present");
        assert_eq!(notice.severity, DiagnosticSeverity::Info);
        assert_eq!(notice.code, 3904);
    }
}
