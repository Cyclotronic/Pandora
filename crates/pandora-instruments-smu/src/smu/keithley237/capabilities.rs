//! Keithley 237 High-Voltage SMU hardware envelope, ranges, and Safe Operating Area (SOA).

use crate::smu::{SmuChannelSpec, SmuEnvelope};

/// Keithley 237 hardware envelope:
/// - Voltage ranges: ±1.1 V, ±11 V, ±110 V, ±1100 V (`V1X` required for 1100 V range)
/// - Current ranges: ±1 nA (10 fA 5-digit resolution) through ±100 mA
/// - Bipolar SOA: ±110 V @ ±100 mA (11 W) and ±1100 V @ ±10 mA (11 W)
/// - 3-lug triax Force HI / Sense HI / Driven Guard / LO, 3-pin mini-DIN lid Interlock
pub fn envelope() -> SmuEnvelope {
    SmuEnvelope {
        max_voltage_v: 1100.0,
        max_current_a: 0.100,
        max_power_w: 11.0,
        min_current_resolution_a: 10e-15,
        four_quadrant: true,
        supports_4w_kelvin: true,
        supports_guard: true,
        supports_triax: true,
        supports_pulse: true,
        hv_interlock_threshold_v: Some(42.0),
        nplc_min: 0.025, // S0 = 416 us (~0.025 PLC at 60 Hz)
        nplc_max: 1.0,   // S2 = 16.67 ms (60 Hz) / S3 = 20 ms (50 Hz)
    }
}

/// Default single-channel specification for a Keithley 237 High-Voltage SMU.
pub fn default_channel_spec() -> SmuChannelSpec {
    SmuChannelSpec {
        channel_id: 1,
        label: "CH1 (Triax HV ±1100 V / ±100 mA + Guard)".to_string(),
        module_label: "Keithley 237 HV SMU".to_string(),
        envelope: envelope(),
    }
}

/// Keithley 236 Source-Measure Unit hardware envelope:
/// - Voltage ranges: ±1.1 V, ±11 V, ±110 V
/// - Current ranges: ±1 nA (10 fA 5-digit resolution) through ±100 mA
/// - Bipolar SOA: ±110 V @ ±100 mA (11 W)
pub fn k236_envelope() -> SmuEnvelope {
    SmuEnvelope {
        max_voltage_v: 110.0,
        max_current_a: 0.100,
        max_power_w: 11.0,
        min_current_resolution_a: 10e-15,
        four_quadrant: true,
        supports_4w_kelvin: true,
        supports_guard: true,
        supports_triax: true,
        supports_pulse: true,
        hv_interlock_threshold_v: Some(42.0),
        nplc_min: 0.025,
        nplc_max: 1.0,
    }
}

/// Default single-channel specification for a Keithley 236 Source-Measure Unit.
pub fn k236_channel_spec() -> SmuChannelSpec {
    SmuChannelSpec {
        channel_id: 1,
        label: "CH1 (Triax ±110 V / ±100 mA + Guard)".to_string(),
        module_label: "Keithley 236 SMU".to_string(),
        envelope: k236_envelope(),
    }
}

/// Keithley 238 High-Current Source-Measure Unit hardware envelope:
/// - Voltage ranges: ±1.1 V, ±11 V, ±15 V (1 A range), ±110 V (100 mA range)
/// - Current ranges: ±1 nA (10 fA 5-digit resolution) through ±1 A
/// - Bipolar SOA: ±15 V @ ±1 A (15 W) and ±110 V @ ±100 mA (11 W)
pub fn k238_envelope() -> SmuEnvelope {
    SmuEnvelope {
        max_voltage_v: 110.0,
        max_current_a: 1.000,
        max_power_w: 15.0,
        min_current_resolution_a: 10e-15,
        four_quadrant: true,
        supports_4w_kelvin: true,
        supports_guard: true,
        supports_triax: true,
        supports_pulse: true,
        hv_interlock_threshold_v: Some(42.0),
        nplc_min: 0.025,
        nplc_max: 1.0,
    }
}

/// Default single-channel specification for a Keithley 238 High-Current SMU.
pub fn k238_channel_spec() -> SmuChannelSpec {
    SmuChannelSpec {
        channel_id: 1,
        label: "CH1 (Triax HC ±110 V / ±1 A + Guard)".to_string(),
        module_label: "Keithley 238 HC SMU".to_string(),
        envelope: k238_envelope(),
    }
}

/// Validates a `(voltage_v, current_a)` operating point against the Keithley 236 boundary (±110 V / ±100 mA).
pub fn validate_k236_soa(voltage_v: f64, current_a: f64) -> Result<(), String> {
    k236_envelope().validate_operating_point(voltage_v, current_a)
}

/// Validates a `(voltage_v, current_a)` operating point against the Keithley 238 two-tier
/// hardware boundary:
/// - Up to `±15 V`: up to `±1 A` (15 W)
/// - Above `±15 V` (up to `±110 V`): strictly `±100 mA` max (11 W)
pub fn validate_k238_soa(voltage_v: f64, current_a: f64) -> Result<(), String> {
    k238_envelope().validate_operating_point(voltage_v, current_a)?;
    if voltage_v.abs() > 15.0 + 1e-9 && current_a.abs() > 0.100 + 1e-12 {
        return Err(format!(
            "Keithley 238 110 V range (>15 V) limits current compliance to ±100 mA (requested {:.3} mA at {:.1} V)",
            current_a * 1e3,
            voltage_v
        ));
    }
    Ok(())
}

/// Validates a `(voltage_v, current_a)` operating point against the Keithley 237 two-tier
/// hardware boundary:
/// - Up to `±110 V`: up to `±100 mA` (11 W)
/// - Above `±110 V` (up to `±1100 V` with `V1X`): strictly `±10 mA` max (11 W)
pub fn validate_k237_soa(voltage_v: f64, current_a: f64) -> Result<(), String> {
    envelope().validate_operating_point(voltage_v, current_a)?;
    if voltage_v.abs() > 110.0 + 1e-9 && current_a.abs() > 0.010 + 1e-12 {
        return Err(format!(
            "Keithley 237 1100 V range (>110 V) limits current compliance to ±10 mA (requested {:.3} mA at {:.1} V)",
            current_a * 1e3,
            voltage_v
        ));
    }
    Ok(())
}
