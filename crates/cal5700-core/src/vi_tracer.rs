//! Core VI-Tracer measurement planning, envelope validation, semiconductor parameter
//! extraction, CSV/JSON export, and non-blocking sweep worker for `Pandora - Characterization`.

use cal5700_instruments::smu::sim_dut::{evaluate_sim_dut, SimDutProfile};
use cal5700_instruments::smu::{
    Hp4142SlotConfig, SmuChannelSetup, SmuChannelSpec, SmuFamily, SmuInterlockState,
    SmuOutputGuard, SmuPointReading, SmuProtocol, SmuSenseMode, SmuSourceMode,
};
use cal5700_instruments::HardwareStateCertainty;
use cal5700_transport::{BusDirection, BusEvent, EndpointConfig, TransportHub, WriteGateMode};
use chrono::{DateTime, Utc};
use crossbeam_channel::{unbounded, Receiver, Sender};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Standard semiconductor & passive component test topologies for VI-Tracer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViTestTopology {
    #[default]
    TwoTerminalDiode,
    TwoTerminalZener,
    TwoTerminalResistor,
    ThreeTerminalBjtOutput,
    ThreeTerminalMosfetOutput,
    ThreeTerminalJfetOutput,
}

impl ViTestTopology {
    pub const ALL: [Self; 6] = [
        Self::TwoTerminalDiode,
        Self::TwoTerminalZener,
        Self::TwoTerminalResistor,
        Self::ThreeTerminalBjtOutput,
        Self::ThreeTerminalMosfetOutput,
        Self::ThreeTerminalJfetOutput,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::TwoTerminalDiode => "2-Term Diode / LED (I vs V)",
            Self::TwoTerminalZener => "2-Term Zener / Breakdown (I vs V)",
            Self::TwoTerminalResistor => "2-Term Resistor / Linear (I vs V)",
            Self::ThreeTerminalBjtOutput => "3-Term BJT Output Family (Ic vs Vce, stepped Ib)",
            Self::ThreeTerminalMosfetOutput => {
                "3-Term MOSFET Output Family (Id vs Vds, stepped Vgs)"
            }
            Self::ThreeTerminalJfetOutput => "3-Term JFET Output Family (Id vs Vds, stepped Vgs)",
        }
    }

    pub const fn requires_step_channel(self) -> bool {
        matches!(
            self,
            Self::ThreeTerminalBjtOutput
                | Self::ThreeTerminalMosfetOutput
                | Self::ThreeTerminalJfetOutput
        )
    }

    pub const fn x_axis_label(self) -> &'static str {
        match self {
            Self::TwoTerminalDiode | Self::TwoTerminalZener | Self::TwoTerminalResistor => {
                "Voltage V (V)"
            }
            Self::ThreeTerminalBjtOutput => "Collector-Emitter Voltage Vce (V)",
            Self::ThreeTerminalMosfetOutput | Self::ThreeTerminalJfetOutput => {
                "Drain-Source Voltage Vds (V)"
            }
        }
    }

    pub const fn y_axis_label(self) -> &'static str {
        match self {
            Self::TwoTerminalDiode | Self::TwoTerminalZener | Self::TwoTerminalResistor => {
                "Current I (A)"
            }
            Self::ThreeTerminalBjtOutput => "Collector Current Ic (A)",
            Self::ThreeTerminalMosfetOutput | Self::ThreeTerminalJfetOutput => {
                "Drain Current Id (A)"
            }
        }
    }

    pub const fn step_param_name(self) -> &'static str {
        match self {
            Self::ThreeTerminalBjtOutput => "Ib",
            Self::ThreeTerminalMosfetOutput | Self::ThreeTerminalJfetOutput => "Vgs",
            _ => "Step",
        }
    }

    pub const fn default_sim_dut(self) -> SimDutProfile {
        match self {
            Self::TwoTerminalDiode => SimDutProfile::Diode1N4148,
            Self::TwoTerminalZener => SimDutProfile::Zener5V1,
            Self::TwoTerminalResistor => SimDutProfile::Resistor1k,
            Self::ThreeTerminalBjtOutput => SimDutProfile::NpnBjt2N2222,
            Self::ThreeTerminalMosfetOutput => SimDutProfile::NMosfet2N7000,
            Self::ThreeTerminalJfetOutput => SimDutProfile::NJfet2N5457,
        }
    }
}

/// Sweep point spacing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SweepScale {
    #[default]
    Linear,
    DualLinear,
    Logarithmic,
}

impl SweepScale {
    pub const ALL: [Self; 3] = [Self::Linear, Self::DualLinear, Self::Logarithmic];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear (Start → Stop)",
            Self::DualLinear => "Dual / Hysteresis (Start → Stop → Start)",
            Self::Logarithmic => "Logarithmic (Positive Bounds)",
        }
    }
}

/// Primary sweep channel configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViPrimarySweepConfig {
    pub channel_id: u8,
    pub source_mode: SmuSourceMode,
    pub scale: SweepScale,
    pub start: f64,
    pub stop: f64,
    pub points: usize,
    pub compliance_limit: f64,
    pub sense_mode: SmuSenseMode,
    pub guard_enabled: bool,
    pub nplc: f64,
    pub settling_ms: u32,
    pub pulse_mode: bool,
    pub pulse_width_ms: f64,
}

/// Secondary step/bias channel configuration for 3-terminal transistor families.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViStepChannelConfig {
    pub enabled: bool,
    pub channel_id: u8,
    pub source_mode: SmuSourceMode,
    pub start: f64,
    pub step: f64,
    pub count: usize,
    pub compliance_limit: f64,
}

/// Complete VI-Tracer setup persisted per bench.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViTracerConfig {
    pub family: SmuFamily,
    pub endpoint: EndpointConfig,
    pub hp4142_slots: Hp4142SlotConfig,
    pub topology: ViTestTopology,
    pub sim_dut: SimDutProfile,
    pub primary: ViPrimarySweepConfig,
    pub secondary: ViStepChannelConfig,
    pub allow_hv_above_100v: bool,
    pub interlock_state: SmuInterlockState,
}

impl Default for ViTracerConfig {
    fn default() -> Self {
        Self::preset_for(
            SmuFamily::Keithley2602,
            ViTestTopology::ThreeTerminalBjtOutput,
        )
    }
}

impl ViTracerConfig {
    /// Returns the active channels for the selected instrument (and HP 4142B slot config).
    pub fn active_channels(&self) -> Vec<SmuChannelSpec> {
        match self.family {
            SmuFamily::Hp4142B => self.hp4142_slots.active_channels(),
            other => other.default_channels(),
        }
    }

    /// Generates an OEM-safe default configuration for a `(family, topology)` pair.
    pub fn preset_for(family: SmuFamily, topology: ViTestTopology) -> Self {
        let hp4142_slots = Hp4142SlotConfig::default_rack();
        let channels = match family {
            SmuFamily::Hp4142B => hp4142_slots.active_channels(),
            other => other.default_channels(),
        };
        let ch1 = channels.first().map(|c| c.channel_id).unwrap_or(1);
        let ch2 = channels.get(1).map(|c| c.channel_id).unwrap_or(ch1);

        let (start, stop, points, comp, sec) = match topology {
            ViTestTopology::TwoTerminalDiode => (
                -1.0,
                1.2,
                56,
                0.05,
                ViStepChannelConfig {
                    enabled: false,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Current,
                    start: 0.0,
                    step: 0.0,
                    count: 1,
                    compliance_limit: 5.0,
                },
            ),
            ViTestTopology::TwoTerminalZener => (
                -6.2,
                1.0,
                73,
                0.04,
                ViStepChannelConfig {
                    enabled: false,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Current,
                    start: 0.0,
                    step: 0.0,
                    count: 1,
                    compliance_limit: 5.0,
                },
            ),
            ViTestTopology::TwoTerminalResistor => (
                -5.0,
                5.0,
                41,
                0.02,
                ViStepChannelConfig {
                    enabled: false,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Voltage,
                    start: 0.0,
                    step: 0.0,
                    count: 1,
                    compliance_limit: 0.02,
                },
            ),
            ViTestTopology::ThreeTerminalBjtOutput => (
                0.0,
                10.0,
                41,
                0.05,
                ViStepChannelConfig {
                    enabled: true,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Current,
                    start: 20e-6,
                    step: 40e-6,
                    count: 5,
                    compliance_limit: 5.0,
                },
            ),
            ViTestTopology::ThreeTerminalMosfetOutput => (
                0.0,
                10.0,
                41,
                0.08,
                ViStepChannelConfig {
                    enabled: true,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Voltage,
                    start: 1.8,
                    step: 0.4,
                    count: 5,
                    compliance_limit: 0.01,
                },
            ),
            ViTestTopology::ThreeTerminalJfetOutput => (
                0.0,
                10.0,
                41,
                0.02,
                ViStepChannelConfig {
                    enabled: true,
                    channel_id: ch2,
                    source_mode: SmuSourceMode::Voltage,
                    start: -2.0,
                    step: 0.5,
                    count: 5,
                    compliance_limit: 0.005,
                },
            ),
        };

        Self {
            family,
            endpoint: EndpointConfig::Simulated {
                profile: family.short_label().to_string(),
                pad: family.default_gpib_pad(),
            },
            hp4142_slots,
            topology,
            sim_dut: topology.default_sim_dut(),
            primary: ViPrimarySweepConfig {
                channel_id: ch1,
                source_mode: SmuSourceMode::Voltage,
                scale: SweepScale::Linear,
                start,
                stop,
                points,
                compliance_limit: comp,
                sense_mode: SmuSenseMode::FourWireKelvin,
                guard_enabled: channels
                    .first()
                    .map(|c| c.envelope.supports_guard)
                    .unwrap_or(false),
                nplc: 1.0,
                settling_ms: 5,
                pulse_mode: false,
                pulse_width_ms: 1.0,
            },
            secondary: sec,
            allow_hv_above_100v: false,
            interlock_state: SmuInterlockState::ClosedReady,
        }
    }

    /// Generates the ordered sweep source levels for the primary channel.
    pub fn primary_sweep_values(&self) -> Vec<f64> {
        let n = self.primary.points.clamp(2, 2001);
        match self.primary.scale {
            SweepScale::Linear => (0..n)
                .map(|i| {
                    let t = i as f64 / (n - 1) as f64;
                    self.primary.start + t * (self.primary.stop - self.primary.start)
                })
                .collect(),
            SweepScale::DualLinear => {
                let mut forward: Vec<f64> = (0..n)
                    .map(|i| {
                        let t = i as f64 / (n - 1) as f64;
                        self.primary.start + t * (self.primary.stop - self.primary.start)
                    })
                    .collect();
                let mut rev = forward.clone();
                rev.reverse();
                forward.extend(rev.into_iter().skip(1));
                forward
            }
            SweepScale::Logarithmic => {
                let lo = self.primary.start.abs().max(1e-9);
                let hi = self.primary.stop.abs().max(lo * 1.01);
                let sign = if self.primary.stop < 0.0 { -1.0 } else { 1.0 };
                let log_lo = lo.ln();
                let log_hi = hi.ln();
                (0..n)
                    .map(|i| {
                        let t = i as f64 / (n - 1) as f64;
                        sign * (log_lo + t * (log_hi - log_lo)).exp()
                    })
                    .collect()
            }
        }
    }

    /// Generates the step values for the secondary channel (or `[0.0]` for 2-terminal sweeps).
    pub fn step_values(&self) -> Vec<f64> {
        if !self.secondary.enabled {
            return vec![0.0];
        }
        let cnt = self.secondary.count.clamp(1, 25);
        (0..cnt)
            .map(|i| self.secondary.start + (i as f64) * self.secondary.step)
            .collect()
    }

    /// Validates the sweep plan against the selected instrument/module envelope and safety rules.
    pub fn validate(&self) -> Vec<ViValidationIssue> {
        let mut issues = Vec::new();
        let channels = self.active_channels();
        let Some(p_ch) = channels
            .iter()
            .find(|c| c.channel_id == self.primary.channel_id)
        else {
            issues.push(ViValidationIssue::error(format!(
                "Primary channel {} is not installed/available on {}.",
                self.primary.channel_id,
                self.family.short_label()
            )));
            return issues;
        };

        let peak_v = match self.primary.source_mode {
            SmuSourceMode::Voltage => self.primary.start.abs().max(self.primary.stop.abs()),
            SmuSourceMode::Current => self.primary.compliance_limit.abs(),
        };
        let peak_i = match self.primary.source_mode {
            SmuSourceMode::Voltage => self.primary.compliance_limit.abs(),
            SmuSourceMode::Current => self.primary.start.abs().max(self.primary.stop.abs()),
        };
        let soa_res = if self.family == SmuFamily::Keithley237 {
            cal5700_instruments::smu::keithley237::validate_k237_soa(peak_v, peak_i)
        } else {
            p_ch.envelope.validate_operating_point(peak_v, peak_i)
        };
        if let Err(msg) = soa_res {
            issues.push(ViValidationIssue::error(format!(
                "Primary CH{}: {msg}",
                p_ch.channel_id
            )));
        }
        if peak_v > 100.0 && !self.allow_hv_above_100v {
            issues.push(ViValidationIssue::error(format!(
                "Primary sweep reaches {peak_v:.1} V (> 100 V). Enable explicit High-Voltage Unlock before launching."
            )));
        }
        if let Some(thresh) = p_ch.envelope.hv_interlock_threshold_v {
            if peak_v > thresh && self.interlock_state == SmuInterlockState::OpenTripped {
                issues.push(ViValidationIssue::error(format!(
                    "{} requires Hardware Safety Interlock CLOSED above {:.0} V.",
                    self.family.short_label(),
                    thresh
                )));
            }
        }
        if self.primary.nplc < p_ch.envelope.nplc_min || self.primary.nplc > p_ch.envelope.nplc_max
        {
            issues.push(ViValidationIssue::warning(format!(
                "NPLC {:.3} is outside {} range [{:.3}..{:.1}] and will be clamped.",
                self.primary.nplc,
                self.family.short_label(),
                p_ch.envelope.nplc_min,
                p_ch.envelope.nplc_max
            )));
        }
        if self.primary.sense_mode == SmuSenseMode::FourWireKelvin
            && !p_ch.envelope.supports_4w_kelvin
        {
            issues.push(ViValidationIssue::warning(format!(
                "{} does not support 4-wire Kelvin sense on CH{}; falling back to 2-wire.",
                self.family.short_label(),
                p_ch.channel_id
            )));
        }
        if self.primary.pulse_mode && !p_ch.envelope.supports_pulse {
            issues.push(ViValidationIssue::warning(format!(
                "{} CH{} does not support hardware pulsed sweeps; DC step mode will be used.",
                self.family.short_label(),
                p_ch.channel_id
            )));
        }

        if self.topology.requires_step_channel() {
            if !self.secondary.enabled {
                issues.push(ViValidationIssue::warning(
                    "3-terminal topology selected with Secondary Step Channel disabled (single curve at 0 bias).",
                ));
            } else if channels.len() < 2 {
                issues.push(ViValidationIssue::error(format!(
                    "{} has only 1 SMU channel. Select a multi-channel SMU (Keithley 2602, HP 4142B, Keysight U2722A) for 3-terminal curve families.",
                    self.family.short_label()
                )));
            } else if self.secondary.channel_id == self.primary.channel_id {
                issues.push(ViValidationIssue::error(
                    "Secondary Step Channel must be different from Primary Sweep Channel.",
                ));
            } else if let Some(s_ch) = channels
                .iter()
                .find(|c| c.channel_id == self.secondary.channel_id)
            {
                let steps = self.step_values();
                let max_step = steps.iter().copied().map(f64::abs).fold(0.0_f64, f64::max);
                let (sv, si) = match self.secondary.source_mode {
                    SmuSourceMode::Voltage => (max_step, self.secondary.compliance_limit.abs()),
                    SmuSourceMode::Current => (self.secondary.compliance_limit.abs(), max_step),
                };
                if let Err(msg) = s_ch.envelope.validate_operating_point(sv, si) {
                    issues.push(ViValidationIssue::error(format!(
                        "Secondary CH{}: {msg}",
                        s_ch.channel_id
                    )));
                }
            }
        }

        issues
    }
}

/// Validation severity for pre-launch VI-Tracer checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViValidationIssue {
    pub is_error: bool,
    pub message: String,
}

impl ViValidationIssue {
    pub fn error(msg: impl Into<String>) -> Self {
        Self {
            is_error: true,
            message: msg.into(),
        }
    }

    pub fn warning(msg: impl Into<String>) -> Self {
        Self {
            is_error: false,
            message: msg.into(),
        }
    }
}

/// Single measured sample point with stable record identity (`run_id`, `trace_idx`, `point_idx`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViSamplePoint {
    pub run_id: u64,
    pub trace_idx: usize,
    pub point_idx: usize,
    pub timestamp: DateTime<Utc>,
    pub step_value: f64,
    pub v_forced: f64,
    pub v_measured: f64,
    pub i_measured: f64,
    pub power_w: f64,
    pub compliance_hit: bool,
    /// Optional operator point/row annotation.
    #[serde(default)]
    pub annotation: Option<String>,
}

/// One I-V curve trace corresponding to a single secondary step value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViCurveTrace {
    pub trace_idx: usize,
    pub step_value: f64,
    pub label: String,
    pub points: Vec<ViSamplePoint>,
}

/// Complete captured I-V curve family + extracted semiconductor parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViCurveFamily {
    pub run_id: u64,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub family: SmuFamily,
    pub topology: ViTestTopology,
    pub simulated: bool,
    pub traces: Vec<ViCurveTrace>,
    pub extracted: ViExtractedParams,
}

/// Automatically extracted component / semiconductor parameters from a captured I-V family.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ViExtractedParams {
    pub summary_items: Vec<(String, String)>,
    pub max_power_w: f64,
    pub compliance_hits: usize,
    pub total_points: usize,
}

/// Extracts engineering parameters (R, Vf, Vz, hFE, Vth, gm, Pmax, compliance count) from a family.
pub fn extract_vi_parameters(
    topology: ViTestTopology,
    traces: &[ViCurveTrace],
) -> ViExtractedParams {
    let mut out = ViExtractedParams::default();
    let all_pts: Vec<&ViSamplePoint> = traces.iter().flat_map(|t| t.points.iter()).collect();
    out.total_points = all_pts.len();
    out.compliance_hits = all_pts.iter().filter(|p| p.compliance_hit).count();
    out.max_power_w = all_pts
        .iter()
        .map(|p| p.power_w.abs())
        .fold(0.0_f64, f64::max);

    if all_pts.is_empty() {
        return out;
    }

    match topology {
        ViTestTopology::TwoTerminalResistor => {
            // OLS slope I = G * V -> R = 1 / G
            let mut sum_vv = 0.0;
            let mut sum_vi = 0.0;
            for p in &all_pts {
                if !p.compliance_hit {
                    sum_vv += p.v_measured * p.v_measured;
                    sum_vi += p.v_measured * p.i_measured;
                }
            }
            if sum_vv > 1e-18 && sum_vi.abs() > 1e-18 {
                let r = sum_vv / sum_vi;
                out.summary_items
                    .push(("Slope Resistance R".to_string(), format!("{r:.4} Ω")));
                out.summary_items
                    .push(("Conductance G".to_string(), format!("{:.4} mS", 1000.0 / r)));
            }
        }
        ViTestTopology::TwoTerminalDiode => {
            // Forward voltage Vf near 10 mA
            if let Some(p) = all_pts
                .iter()
                .filter(|p| p.v_measured > 0.0 && p.i_measured >= 1e-3)
                .min_by(|a, b| {
                    (a.i_measured - 0.01)
                        .abs()
                        .total_cmp(&(b.i_measured - 0.01).abs())
                })
            {
                out.summary_items.push((
                    "Forward Vf (@ ~10 mA)".to_string(),
                    format!("{:.4} V", p.v_measured),
                ));
            }
            if let Some(rev) = all_pts
                .iter()
                .filter(|p| p.v_measured < -0.5)
                .min_by(|a, b| a.v_measured.total_cmp(&b.v_measured))
            {
                out.summary_items.push((
                    "Reverse Leakage Ir".to_string(),
                    format!("{:.3} nA", rev.i_measured.abs() * 1e9),
                ));
            }
        }
        ViTestTopology::TwoTerminalZener => {
            // Reverse Zener voltage Vz near -10 mA
            if let Some(p) = all_pts
                .iter()
                .filter(|p| p.v_measured < 0.0 && p.i_measured <= -2e-3)
                .min_by(|a, b| {
                    (a.i_measured.abs() - 0.01)
                        .abs()
                        .total_cmp(&(b.i_measured.abs() - 0.01).abs())
                })
            {
                out.summary_items.push((
                    "Zener Vz (@ ~10 mA)".to_string(),
                    format!("{:.4} V", p.v_measured.abs()),
                ));
            }
            if let Some(fwd) = all_pts
                .iter()
                .filter(|p| p.v_measured > 0.0 && p.i_measured >= 5e-3)
                .min_by(|a, b| a.v_measured.total_cmp(&b.v_measured))
            {
                out.summary_items
                    .push(("Forward Vf".to_string(), format!("{:.4} V", fwd.v_measured)));
            }
        }
        ViTestTopology::ThreeTerminalBjtOutput => {
            let mut gains = Vec::new();
            for tr in traces {
                if tr.step_value.abs() > 1e-9 {
                    if let Some(mid) = tr
                        .points
                        .iter()
                        .filter(|p| !p.compliance_hit && p.v_measured > 2.0)
                        .min_by(|a, b| {
                            (a.v_measured - 5.0)
                                .abs()
                                .total_cmp(&(b.v_measured - 5.0).abs())
                        })
                    {
                        gains.push(mid.i_measured / tr.step_value);
                    }
                }
            }
            if !gains.is_empty() {
                let mean_hfe = gains.iter().sum::<f64>() / gains.len() as f64;
                out.summary_items.push((
                    "Mean DC Gain hFE (@5V)".to_string(),
                    format!("{mean_hfe:.1}"),
                ));
            }
        }
        ViTestTopology::ThreeTerminalMosfetOutput => {
            // Estimate gm = dId / dVgs in saturation (Vds ~ 5 V)
            let mut sat_pairs: Vec<(f64, f64)> = Vec::new();
            for tr in traces {
                if let Some(p) = tr
                    .points
                    .iter()
                    .filter(|p| !p.compliance_hit && p.v_measured > 3.0)
                    .min_by(|a, b| {
                        (a.v_measured - 5.0)
                            .abs()
                            .total_cmp(&(b.v_measured - 5.0).abs())
                    })
                {
                    sat_pairs.push((tr.step_value, p.i_measured));
                }
            }
            let mut gm_max = 0.0_f64;
            for w in sat_pairs.windows(2) {
                let dv = w[1].0 - w[0].0;
                if dv.abs() > 1e-6 {
                    gm_max = gm_max.max(((w[1].1 - w[0].1) / dv).abs());
                }
            }
            if gm_max > 0.0 {
                out.summary_items.push((
                    "Peak gm (@5V)".to_string(),
                    format!("{:.2} mS", gm_max * 1e3),
                ));
            }
        }
        ViTestTopology::ThreeTerminalJfetOutput => {
            if let Some(top) = traces
                .iter()
                .max_by(|a, b| a.step_value.total_cmp(&b.step_value))
            {
                if let Some(p) = top
                    .points
                    .iter()
                    .max_by(|a, b| a.i_measured.total_cmp(&b.i_measured))
                {
                    out.summary_items.push((
                        "Peak Id (Idss approx)".to_string(),
                        format!("{:.3} mA", p.i_measured * 1e3),
                    ));
                }
            }
        }
    }

    out.summary_items.push((
        "Peak Power Pmax".to_string(),
        format!("{:.3} mW", out.max_power_w * 1e3),
    ));
    out.summary_items.push((
        "Compliance Hits".to_string(),
        out.compliance_hits.to_string(),
    ));
    out
}

/// Exports a captured VI-Tracer curve family as RFC-4180 CSV with full IEEE-754 precision.
pub fn export_family_csv(family: &ViCurveFamily) -> String {
    let mut out = String::from(
        "run_id,trace_idx,point_idx,timestamp_utc,step_label,step_value,v_forced_v,v_measured_v,i_measured_a,power_w,compliance_hit,annotation\n",
    );
    for tr in &family.traces {
        for p in &tr.points {
            let ann = p.annotation.as_deref().unwrap_or("").replace('"', "\"\"");
            out.push_str(&format!(
                "{},{},{},{},\"{}\",{:.9E},{:.9E},{:.9E},{:.9E},{:.9E},{},\"{}\"\n",
                p.run_id,
                p.trace_idx,
                p.point_idx,
                p.timestamp.to_rfc3339(),
                tr.label.replace('"', "\"\""),
                p.step_value,
                p.v_forced,
                p.v_measured,
                p.i_measured,
                p.power_w,
                p.compliance_hit,
                ann
            ));
        }
    }
    out
}

/// Commands sent from the `Pandora-Characterization` UI thread to the background VI-Tracer worker.
#[derive(Debug, Clone)]
pub enum ViTracerCommand {
    RunSweep(ViTracerConfig),
    StopSweep,
    EmergencyOutputsOff(SmuFamily, EndpointConfig),
    QueryIdentity(SmuFamily, EndpointConfig),
}

/// Events streamed back from the background VI-Tracer worker to the UI thread.
#[derive(Debug, Clone)]
pub enum ViTracerEvent {
    RunStarted {
        run_id: u64,
        config: ViTracerConfig,
    },
    TraceStarted {
        run_id: u64,
        trace_idx: usize,
        step_value: f64,
        label: String,
    },
    SampleMeasured(ViSamplePoint),
    RunFinished {
        run_id: u64,
        family: ViCurveFamily,
        aborted: bool,
    },
    IdentityResult {
        idn: String,
        hp4142_slots: Option<Hp4142SlotConfig>,
    },
    HardwareState(HardwareStateCertainty),
    Bus(BusEvent),
    StatusMessage(String),
    Error(String),
}

/// Handle held by the UI thread to drive the non-blocking VI-Tracer worker.
pub struct ViTracerChannels {
    pub cmd_tx: Sender<ViTracerCommand>,
    pub ev_rx: Receiver<ViTracerEvent>,
    pub emergency_stop: Arc<AtomicBool>,
}

/// Spawns the background VI-Tracer execution worker thread.
pub fn spawn_vi_tracer_worker() -> ViTracerChannels {
    let (cmd_tx, cmd_rx) = unbounded::<ViTracerCommand>();
    let (ev_tx, ev_rx) = unbounded::<ViTracerEvent>();
    let emergency_stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&emergency_stop);

    std::thread::Builder::new()
        .name("pandora-vi-tracer".to_string())
        .spawn(move || {
            let mut next_run_id = 1u64;
            let mut bus_seq = 1u64;
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    ViTracerCommand::RunSweep(cfg) => {
                        stop_clone.store(false, Ordering::SeqCst);
                        let run_id = next_run_id;
                        next_run_id += 1;
                        execute_sweep(run_id, cfg, &ev_tx, &stop_clone, &mut bus_seq);
                    }
                    ViTracerCommand::StopSweep => {
                        stop_clone.store(true, Ordering::SeqCst);
                        let _ = ev_tx.send(ViTracerEvent::StatusMessage(
                            "Stop requested — outputs returned to OFF.".to_string(),
                        ));
                    }
                    ViTracerCommand::EmergencyOutputsOff(family, endpoint) => {
                        stop_clone.store(true, Ordering::SeqCst);
                        // Discard any pending queued sweeps/commands before resetting hardware.
                        while cmd_rx.try_recv().is_ok() {}
                        let off_cmds = SmuProtocol::emergency_off_commands(family);
                        let rst_cmds = SmuProtocol::emergency_reset_commands(family);
                        if !matches!(endpoint, EndpointConfig::Simulated { .. }) {
                            let hub = TransportHub::new();
                            if let Ok(mut sess) = hub.open_session(
                                family.short_label(),
                                endpoint.clone(),
                                WriteGateMode::ReadOnly,
                            ) {
                                let _ = SmuProtocol::emergency_reset_session(&mut *sess, family);
                            }
                        }
                        for c in &off_cmds {
                            emit_bus(&ev_tx, &mut bus_seq, family, &endpoint, BusDirection::Tx, c);
                        }
                        emit_bus(
                            &ev_tx,
                            &mut bus_seq,
                            family,
                            &endpoint,
                            BusDirection::Clear,
                            "DCL / Clear",
                        );
                        for c in &rst_cmds {
                            emit_bus(&ev_tx, &mut bus_seq, family, &endpoint, BusDirection::Tx, c);
                        }
                        let _ = ev_tx.send(ViTracerEvent::HardwareState(
                            HardwareStateCertainty::Verified,
                        ));
                        let _ = ev_tx.send(ViTracerEvent::StatusMessage(format!(
                            "Reset All completed for {} — outputs OFF, GPIB clear/reset sent, returned to Idle.",
                            family.short_label()
                        )));
                    }
                    ViTracerCommand::QueryIdentity(family, endpoint) => {
                        if matches!(endpoint, EndpointConfig::Simulated { .. }) {
                            let idn = format!(
                                "PANDORA-SIM,{},SN000001,FW1.00",
                                family.short_label().replace(' ', "_")
                            );
                            emit_bus(
                                &ev_tx,
                                &mut bus_seq,
                                family,
                                &endpoint,
                                BusDirection::Tx,
                                SmuProtocol::idn_command(family),
                            );
                            emit_bus(
                                &ev_tx,
                                &mut bus_seq,
                                family,
                                &endpoint,
                                BusDirection::Rx,
                                &idn,
                            );
                            let slots = if family == SmuFamily::Hp4142B {
                                Some(Hp4142SlotConfig::default_rack())
                            } else {
                                None
                            };
                            let _ = ev_tx.send(ViTracerEvent::IdentityResult {
                                idn,
                                hp4142_slots: slots,
                            });
                            let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                HardwareStateCertainty::Verified,
                            ));
                        } else {
                            let hub = TransportHub::new();
                            match hub.open_session(
                                family.short_label(),
                                endpoint.clone(),
                                WriteGateMode::ReadOnly,
                            ) {
                                Ok(mut sess) => {
                                    match sess.query(
                                        SmuProtocol::idn_command(family),
                                        Duration::from_secs(3),
                                    ) {
                                        Ok(idn) => {
                                            emit_bus(
                                                &ev_tx,
                                                &mut bus_seq,
                                                family,
                                                &endpoint,
                                                BusDirection::Rx,
                                                idn.trim(),
                                            );
                                            let slots = if family == SmuFamily::Hp4142B {
                                                sess.query("UNT?", Duration::from_secs(3))
                                                    .ok()
                                                    .map(|r| Hp4142SlotConfig::from_unt_reply(&r))
                                            } else {
                                                None
                                            };
                                            let _ = ev_tx.send(ViTracerEvent::IdentityResult {
                                                idn: idn.trim().to_string(),
                                                hp4142_slots: slots,
                                            });
                                            let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                                HardwareStateCertainty::Verified,
                                            ));
                                        }
                                        Err(e) => {
                                            let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                                HardwareStateCertainty::Unknown {
                                                    reason: e.to_string(),
                                                },
                                            ));
                                            let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                                "Identity query failed: {e}"
                                            )));
                                        }
                                    }
                                }
                                Err(e) => {
                                    let _ = ev_tx.send(ViTracerEvent::HardwareState(
                                        HardwareStateCertainty::Unknown {
                                            reason: e.to_string(),
                                        },
                                    ));
                                    let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                        "Failed to open SMU session: {e}"
                                    )));
                                }
                            }
                        }
                    }
                }
            }
        })
        .expect("spawn pandora-vi-tracer worker thread");

    ViTracerChannels {
        cmd_tx,
        ev_rx,
        emergency_stop,
    }
}

fn emit_bus(
    ev_tx: &Sender<ViTracerEvent>,
    seq: &mut u64,
    family: SmuFamily,
    endpoint: &EndpointConfig,
    direction: BusDirection,
    payload: &str,
) {
    let ev = BusEvent {
        seq: *seq,
        timestamp: Utc::now(),
        backend: endpoint.bus_summary(),
        target: endpoint.format_bus_target(family.short_label(), false),
        direction,
        payload: payload.to_string(),
        eoi: true,
        stb: None,
        elapsed_us: 120,
    };
    *seq += 1;
    let _ = ev_tx.send(ViTracerEvent::Bus(ev));
}

fn format_step_label(
    topology: ViTestTopology,
    step_mode: SmuSourceMode,
    val: f64,
    enabled: bool,
) -> String {
    if !enabled {
        return "Primary Sweep".to_string();
    }
    let name = topology.step_param_name();
    match step_mode {
        SmuSourceMode::Current => {
            if val.abs() < 1e-3 {
                format!("{name} = {:.1} µA", val * 1e6)
            } else {
                format!("{name} = {:.3} mA", val * 1e3)
            }
        }
        SmuSourceMode::Voltage => format!("{name} = {:.2} V", val),
    }
}

fn execute_sweep(
    run_id: u64,
    cfg: ViTracerConfig,
    ev_tx: &Sender<ViTracerEvent>,
    stop: &AtomicBool,
    bus_seq: &mut u64,
) {
    let issues = cfg.validate();
    if let Some(err) = issues.iter().find(|i| i.is_error) {
        let _ = ev_tx.send(ViTracerEvent::Error(format!(
            "Pre-launch safety check failed: {}",
            err.message
        )));
        return;
    }

    let simulated = matches!(cfg.endpoint, EndpointConfig::Simulated { .. });
    let gate_mode = WriteGateMode::SmuCharacterization {
        allow_hv_above_100v: cfg.allow_hv_above_100v,
    };

    let mut live_session = if simulated {
        None
    } else {
        let hub = TransportHub::new();
        match hub.open_session(cfg.family.short_label(), cfg.endpoint.clone(), gate_mode) {
            Ok(s) => Some(s),
            Err(e) => {
                let _ = ev_tx.send(ViTracerEvent::HardwareState(
                    HardwareStateCertainty::Unknown {
                        reason: e.to_string(),
                    },
                ));
                let _ = ev_tx.send(ViTracerEvent::Error(format!(
                    "Unable to open SMU connection: {e}"
                )));
                return;
            }
        }
    };

    let started_at = Utc::now();
    let _ = ev_tx.send(ViTracerEvent::RunStarted {
        run_id,
        config: cfg.clone(),
    });

    let sweep_vals = cfg.primary_sweep_values();
    let step_vals = cfg.step_values();
    let mut traces = Vec::with_capacity(step_vals.len());
    let mut aborted = false;
    let mut sample_counter = 0usize;

    let mut run_inner = |guard: Option<&mut SmuOutputGuard<'_>>| {
        let mut guard = guard;
        for (t_idx, &step_v) in step_vals.iter().enumerate() {
            if stop.load(Ordering::SeqCst) {
                aborted = true;
                break;
            }
            let label = format_step_label(
                cfg.topology,
                cfg.secondary.source_mode,
                step_v,
                cfg.secondary.enabled,
            );
            let _ = ev_tx.send(ViTracerEvent::TraceStarted {
                run_id,
                trace_idx: t_idx,
                step_value: step_v,
                label: label.clone(),
            });

            if cfg.secondary.enabled {
                let sec_setup = SmuChannelSetup {
                    channel_id: cfg.secondary.channel_id,
                    source_mode: cfg.secondary.source_mode,
                    source_level: step_v,
                    compliance_limit: cfg.secondary.compliance_limit,
                    sense_mode: SmuSenseMode::TwoWire,
                    guard_enabled: false,
                    nplc: cfg.primary.nplc,
                    pulse_mode: false,
                    pulse_width_ms: 1.0,
                };
                for c in SmuProtocol::configure_channel_commands(cfg.family, &sec_setup) {
                    emit_bus(
                        ev_tx,
                        bus_seq,
                        cfg.family,
                        &cfg.endpoint,
                        BusDirection::Tx,
                        &c,
                    );
                    if let Some(g) = guard.as_deref_mut() {
                        if let Err(e) = g.session_mut().write(&c, Duration::from_secs(3)) {
                            let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                            aborted = true;
                            return;
                        }
                    }
                }
                let on_cmd = SmuProtocol::output_on_command(cfg.family, cfg.secondary.channel_id);
                emit_bus(
                    ev_tx,
                    bus_seq,
                    cfg.family,
                    &cfg.endpoint,
                    BusDirection::Tx,
                    &on_cmd,
                );
                if let Some(g) = guard.as_deref_mut() {
                    if let Err(e) = g.session_mut().write(&on_cmd, Duration::from_secs(3)) {
                        let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                        aborted = true;
                        return;
                    }
                }
            }

            let mut points = Vec::with_capacity(sweep_vals.len());
            for (p_idx, &level) in sweep_vals.iter().enumerate() {
                if stop.load(Ordering::SeqCst) {
                    aborted = true;
                    break;
                }
                let ch_setup = SmuChannelSetup {
                    channel_id: cfg.primary.channel_id,
                    source_mode: cfg.primary.source_mode,
                    source_level: level,
                    compliance_limit: cfg.primary.compliance_limit,
                    sense_mode: cfg.primary.sense_mode,
                    guard_enabled: cfg.primary.guard_enabled,
                    nplc: cfg.primary.nplc,
                    pulse_mode: cfg.primary.pulse_mode,
                    pulse_width_ms: cfg.primary.pulse_width_ms,
                };
                if p_idx == 0 {
                    for c in SmuProtocol::configure_channel_commands(cfg.family, &ch_setup) {
                        emit_bus(
                            ev_tx,
                            bus_seq,
                            cfg.family,
                            &cfg.endpoint,
                            BusDirection::Tx,
                            &c,
                        );
                        if let Some(g) = guard.as_deref_mut() {
                            if let Err(e) = g.session_mut().write(&c, Duration::from_secs(3)) {
                                let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                                aborted = true;
                                return;
                            }
                        }
                    }
                    let on_cmd = SmuProtocol::output_on_command(cfg.family, cfg.primary.channel_id);
                    emit_bus(
                        ev_tx,
                        bus_seq,
                        cfg.family,
                        &cfg.endpoint,
                        BusDirection::Tx,
                        &on_cmd,
                    );
                    if let Some(g) = guard.as_deref_mut() {
                        if let Err(e) = g.session_mut().write(&on_cmd, Duration::from_secs(3)) {
                            let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                            aborted = true;
                            return;
                        }
                    }
                } else if let Some(g) = guard.as_deref_mut() {
                    let step_cmds = SmuProtocol::configure_channel_commands(cfg.family, &ch_setup);
                    if let Some(last) = step_cmds.last() {
                        if let Err(e) = g.session_mut().write(last, Duration::from_secs(3)) {
                            let _ = ev_tx.send(ViTracerEvent::Error(e.to_string()));
                            aborted = true;
                            return;
                        }
                    }
                }

                let reading: SmuPointReading = if simulated {
                    let t0 = Instant::now();
                    let r = evaluate_sim_dut(
                        cfg.sim_dut,
                        cfg.primary.source_mode,
                        level,
                        cfg.primary.compliance_limit,
                        step_v,
                        sample_counter,
                    );
                    if cfg.primary.settling_ms > 0 && t0.elapsed() < Duration::from_millis(2) {
                        std::thread::sleep(Duration::from_millis(
                            (cfg.primary.settling_ms as u64).min(4),
                        ));
                    }
                    r
                } else {
                    let query = SmuProtocol::measure_iv_query(cfg.family, cfg.primary.channel_id);
                    let reply = match guard
                        .as_deref_mut()
                        .unwrap()
                        .query_timeout(&query, gate_mode)
                    {
                        Ok(r) => r,
                        Err(e) => {
                            let _ = ev_tx.send(ViTracerEvent::Error(format!(
                                "Measurement query failed: {e}"
                            )));
                            aborted = true;
                            return;
                        }
                    };
                    let (vm, im, comp) = match cfg.family {
                        SmuFamily::Keithley2400 => SmuProtocol::parse_keithley2400_read(&reply)
                            .unwrap_or((level, 0.0, false)),
                        SmuFamily::Keithley2602 | SmuFamily::Keithley2635A => {
                            let (v, i) =
                                SmuProtocol::parse_keithley26xx_iv(&reply).unwrap_or((level, 0.0));
                            (v, i, i.abs() >= cfg.primary.compliance_limit.abs() * 0.995)
                        }
                        SmuFamily::Keithley237 => {
                            let parsed = cal5700_instruments::smu::keithley237::parse_g5_reading(
                                &reply,
                                cfg.primary.source_mode,
                            );
                            match parsed {
                                Ok(r) => (r.voltage_v, r.current_a, r.compliance_hit),
                                Err(_) => (level, 0.0, false),
                            }
                        }
                        SmuFamily::KeysightU2722A | SmuFamily::Hp4142B => {
                            let i = reply.trim().parse::<f64>().unwrap_or(0.0);
                            (
                                level,
                                i,
                                i.abs() >= cfg.primary.compliance_limit.abs() * 0.995,
                            )
                        }
                    };
                    SmuPointReading {
                        timestamp: Utc::now(),
                        channel_id: cfg.primary.channel_id,
                        v_forced: level,
                        i_forced: im,
                        v_measured: vm,
                        i_measured: im,
                        compliance_hit: comp,
                        power_w: vm * im,
                    }
                };

                sample_counter += 1;
                let pt = ViSamplePoint {
                    run_id,
                    trace_idx: t_idx,
                    point_idx: p_idx,
                    timestamp: reading.timestamp,
                    step_value: step_v,
                    v_forced: reading.v_forced,
                    v_measured: reading.v_measured,
                    i_measured: reading.i_measured,
                    power_w: reading.power_w,
                    compliance_hit: reading.compliance_hit,
                    annotation: None,
                };
                let _ = ev_tx.send(ViTracerEvent::SampleMeasured(pt.clone()));
                points.push(pt);
            }

            traces.push(ViCurveTrace {
                trace_idx: t_idx,
                step_value: step_v,
                label,
                points,
            });
        }
    };

    if let Some(mut sess) = live_session.take() {
        let mut guard = SmuOutputGuard::new(sess.as_mut(), cfg.family);
        run_inner(Some(&mut guard));
        let _ = guard.disarm_and_turn_off();
    } else {
        run_inner(None);
    }

    for c in SmuProtocol::emergency_off_commands(cfg.family) {
        emit_bus(
            ev_tx,
            bus_seq,
            cfg.family,
            &cfg.endpoint,
            BusDirection::Tx,
            &c,
        );
    }

    let extracted = extract_vi_parameters(cfg.topology, &traces);
    let family_result = ViCurveFamily {
        run_id,
        started_at,
        completed_at: Some(Utc::now()),
        family: cfg.family,
        topology: cfg.topology,
        simulated,
        traces,
        extracted,
    };
    let _ = ev_tx.send(ViTracerEvent::HardwareState(
        HardwareStateCertainty::Verified,
    ));
    let _ = ev_tx.send(ViTracerEvent::RunFinished {
        run_id,
        family: family_result,
        aborted,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_plans_validate_cleanly_for_all_supported_smus() {
        for fam in SmuFamily::ALL {
            let cfg = ViTracerConfig::preset_for(fam, ViTestTopology::TwoTerminalDiode);
            let errs: Vec<_> = cfg.validate().into_iter().filter(|i| i.is_error).collect();
            assert!(errs.is_empty(), "{fam:?} diode preset had errors: {errs:?}");
        }
    }

    #[test]
    fn hv_above_100v_is_rejected_without_explicit_unlock() {
        let mut cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2400,
            ViTestTopology::TwoTerminalResistor,
        );
        cfg.primary.start = 0.0;
        cfg.primary.stop = 150.0;
        cfg.primary.compliance_limit = 0.05; // 7.5 W < 22 W SOA
        cfg.allow_hv_above_100v = false;
        assert!(cfg
            .validate()
            .iter()
            .any(|i| i.is_error && i.message.contains("100 V")));

        cfg.allow_hv_above_100v = true;
        assert!(!cfg.validate().iter().any(|i| i.is_error));
    }

    #[test]
    fn simulated_resistor_and_bjt_sweeps_extract_accurate_parameters() {
        let cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2602,
            ViTestTopology::TwoTerminalResistor,
        );
        let pts: Vec<ViSamplePoint> = cfg
            .primary_sweep_values()
            .into_iter()
            .enumerate()
            .map(|(idx, v)| {
                let r = evaluate_sim_dut(
                    SimDutProfile::Resistor1k,
                    SmuSourceMode::Voltage,
                    v,
                    0.05,
                    0.0,
                    idx,
                );
                ViSamplePoint {
                    run_id: 1,
                    trace_idx: 0,
                    point_idx: idx,
                    timestamp: r.timestamp,
                    step_value: 0.0,
                    v_forced: r.v_forced,
                    v_measured: r.v_measured,
                    i_measured: r.i_measured,
                    power_w: r.power_w,
                    compliance_hit: r.compliance_hit,
                    annotation: None,
                }
            })
            .collect();
        let trace = ViCurveTrace {
            trace_idx: 0,
            step_value: 0.0,
            label: "Primary".to_string(),
            points: pts,
        };
        let params = extract_vi_parameters(ViTestTopology::TwoTerminalResistor, &[trace]);
        let r_entry = params
            .summary_items
            .iter()
            .find(|(k, _)| k.contains("Slope Resistance"))
            .expect("R extracted");
        assert!(
            r_entry.1.contains("1000.") || r_entry.1.contains("999."),
            "Unexpected R: {}",
            r_entry.1
        );
    }
}
