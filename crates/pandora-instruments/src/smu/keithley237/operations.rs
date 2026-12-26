//! High-level Keithley 237 DC step and sweep DDC command builders.

use super::protocol::IntegrationTime;
use crate::smu::{SmuChannelSetup, SmuSenseMode, SmuSourceMode};

/// Generates the OEM-accurate Keithley 237 DC configuration command sequence.
///
/// The `B<level>,0,<delay>X` bias-level command is intentionally emitted **last** so
/// point-by-point sweep runners can update only the final command on subsequent points.
pub fn build_dc_step_commands(cfg: &SmuChannelSetup) -> Vec<String> {
    let mut cmds = Vec::new();
    // Source & Function: F0,0X (V-source DC) or F1,0X (I-source DC)
    match cfg.source_mode {
        SmuSourceMode::Voltage => cmds.push("F0,0X".to_string()),
        SmuSourceMode::Current => cmds.push("F1,0X".to_string()),
    }
    // Sense mode: O0X (Local 2-wire) or O1X (Remote 4-wire Kelvin)
    if cfg.sense_mode == SmuSenseMode::FourWireKelvin {
        cmds.push("O1X".to_string());
    } else {
        cmds.push("O0X".to_string());
    }
    // Integration time (S0X..S3X, selecting S3X for 50 Hz mains and S2X for 60 Hz mains)
    cmds.push(
        IntegrationTime::from_nplc_with_line_freq(cfg.nplc, cfg.line_freq_hz)
            .command()
            .to_string(),
    );
    // Output format: G5,0,0X = Source (1) + Measure (4), ASCII with N/O prefix, 1 DC line per talk
    cmds.push("G5,0,0X".to_string());
    // 1100 V Range Control: only enable V1X when > 110 V is requested (safety gate enforces HV unlock)
    let needs_1100v = match cfg.source_mode {
        SmuSourceMode::Voltage => cfg.source_level.abs() > 110.0,
        SmuSourceMode::Current => cfg.compliance_limit.abs() > 110.0,
    };
    cmds.push(if needs_1100v {
        "V1X".to_string()
    } else {
        "V0X".to_string()
    });
    // Compliance limit with autoranged measure (range = 0)
    cmds.push(format!("L{:.6E},0X", cfg.compliance_limit.abs()));
    // Bias level with autoranged source (range = 0) and 0 ms extra user delay (default delay active)
    cmds.push(format!("B{:.6E},0,0X", cfg.source_level));
    cmds
}

/// Builds a native Keithley 237 linear stair sweep (`Q1`) command sequence.
pub fn build_linear_sweep_commands(
    source_mode: SmuSourceMode,
    start: f64,
    stop: f64,
    step: f64,
    compliance: f64,
    delay_ms: u32,
) -> Vec<String> {
    let f_cmd = match source_mode {
        SmuSourceMode::Voltage => "F0,1X",
        SmuSourceMode::Current => "F1,1X",
    };
    let needs_1100v = match source_mode {
        SmuSourceMode::Voltage => start.abs().max(stop.abs()) > 110.0,
        SmuSourceMode::Current => compliance.abs() > 110.0,
    };
    vec![
        f_cmd.to_string(),
        if needs_1100v {
            "V1X".to_string()
        } else {
            "V0X".to_string()
        },
        format!("L{:.6E},0X", compliance.abs()),
        format!(
            "Q1,{:.6E},{:.6E},{:.6E},0,{delay_ms}X",
            start,
            stop,
            step.abs().max(1e-12)
        ),
        "G5,0,2X".to_string(),
    ]
}

/// Builds a native Keithley 237 logarithmic stair sweep (`Q2`) command sequence.
pub fn build_log_sweep_commands(
    source_mode: SmuSourceMode,
    start: f64,
    stop: f64,
    points_per_decade: u8,
    compliance: f64,
    delay_ms: u32,
) -> Vec<String> {
    let f_cmd = match source_mode {
        SmuSourceMode::Voltage => "F0,1X",
        SmuSourceMode::Current => "F1,1X",
    };
    // Q2 points code: 0=5 pts/dec, 1=10 pts/dec, 2=25 pts/dec, 3=50 pts/dec
    let pts_code = match points_per_decade {
        0..=5 => 0,
        6..=10 => 1,
        11..=25 => 2,
        _ => 3,
    };
    let needs_1100v = match source_mode {
        SmuSourceMode::Voltage => start.abs().max(stop.abs()) > 110.0,
        SmuSourceMode::Current => compliance.abs() > 110.0,
    };
    vec![
        f_cmd.to_string(),
        if needs_1100v {
            "V1X".to_string()
        } else {
            "V0X".to_string()
        },
        format!("L{:.6E},0X", compliance.abs()),
        format!("Q2,{:.6E},{:.6E},{pts_code},0,{delay_ms}X", start, stop),
        "G5,0,2X".to_string(),
    ]
}
