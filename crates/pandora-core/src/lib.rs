//! Calibration sequencer, live point statistics, backup/diff/restore vault, and reporting.

pub mod bench_coordinator;
pub mod cal72_monitor;
pub mod cal_history_store;
pub use pandora_records::{cal_report, log_migration, record_upgrade};
pub mod datalogger;
pub mod diagnostics;
pub mod divider;
pub mod engine;
pub mod gateway;
pub mod live_eval;
pub mod manual_specs;
pub use pandora_cal_specs::{datron_specs, fluke57xx_specs};
pub mod mcp;
pub mod netlist;
#[cfg(feature = "smu")]
pub mod ppa_datalogger;
pub mod pps;
pub mod pps_v2;
pub mod primary_dmm;
pub mod protocol;
pub mod raw_data;
pub mod record_journal;
pub mod report;
pub mod resolved_plan;
pub mod service_scheduler;
pub mod settling;
#[cfg(feature = "smu")]
pub mod thermal_sweep;
pub mod time_axis;
pub mod uncertainty_budget;
pub mod vault;
#[cfg(feature = "smu")]
pub mod vi_tracer;

pub use bench_coordinator::*;
pub use cal72_monitor::*;
pub use cal_history_store::*;
pub use cal_report::*;
pub use datalogger::*;
pub use diagnostics::*;
pub use divider::*;
pub use engine::{describe_wiring_group, help_anchor_for_wiring_group};
pub use live_eval::*;
pub use netlist::*;
pub use pps::{export_pps_spell, parse_pps_spell, ParsedPpsSpell};
pub use pps_v2::*;
pub use primary_dmm::{
    active_dmm_nplc, active_dmm_resolution_short_label, apply_resolution_label_to_config,
    dmm_integration_column_header, dmm_integration_kind, dmm_max_direct_amps, dmm_nplc_bounds,
    dmm_ranges_for_function, optimal_dmm_range_for_point, DmmBackupOutcome, DmmIntegrationKind,
    GenericDmmBackup, PrimaryDmmDriver, PrimaryDmmReadError, PrimaryDmmSession,
    MIL6010B_REVERSAL_MAX_SECS, MIL6010B_REVERSAL_MIN_SECS, MIL6010B_REVERSAL_PRESETS,
};
pub use protocol::*;
pub use raw_data::*;
pub use report::{
    flatness_diverging_rgb_f32, flatness_diverging_rgb_u8, flatness_ppm_to_ramp_u,
    flatness_ramp_u_to_ppm, flatness_symmetric_bound_ppm,
};
pub use resolved_plan::*;
pub use service_scheduler::*;
pub use settling::*;
pub use time_axis::*;

pub use engine::MAX_IN_MEMORY_CAL72_SAMPLES;

/// Spawns the background calibration/GPIB engine worker thread and returns its UI channel handle.
pub fn spawn_engine() -> EngineChannels {
    engine::spawn_engine()
}

use chrono::{DateTime, Utc};
pub use pandora_instruments::CalibratorModel;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Canonical ordered phases for calibrating and verifying a 5700-series calibrator
/// per Fluke 5700A/5720A Service Manual Rev 2 Chapter 3.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalibrationPhase {
    /// Step 0: Identity, warm-up check, fault drain, 3458A `TEMP?` / `ACAL`, pre-run constant backup.
    PreflightAndBackup,
    /// Step 1: Zero calibration (`CAL_ZERO`) — required every 30 days and prior to verification/range cal.
    ZeroCalibration,
    /// Step 2: External Artifact Adjustment for 57xx (`CAL_TEMP`, `+10V`, `-10V`, `10kOhm`, `1Ohm`, `CAL_ADJ`, `CAL_RPT? CHECK`, `CAL_STORE`).
    ExternalArtifactCal,
    /// Step 3: Optional Wideband (`CAL_WBGAIN` / `CAL_WBFLAT`) and 5725A Amplifier (`BOOST`) checks.
    WidebandAndBoostCal,
    /// Step 4: Per-range adjustment for 57xx (`TW1..TW60` via `CAL_RNG ... STORE`) against HP 3458A.
    RangeAdjustment,
    /// Step 5: Performance verification (Basic 3458A standard or Extended 752A / 5790A / Shunt standards).
    PerformanceVerification,
    /// Dedicated HP / Agilent / Keysight 3458A external artifact adjustment (`CAL 0`, `CAL 10`, `CAL 10E3`, `CALSTR`).
    Meter3458AArtifactCal,
}

/// Transfer acquisition methodology used in [`OperationMode::DisciplinedCalibration`].
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DisciplinedTransferMode {
    /// A-B-A drift-bracketed transfer (`REF_PRE -> DUT -> REF_POST`), linearly interpolating
    /// true source output and recording transfer stability `|REF_POST - REF_PRE|`.
    #[default]
    Aba,
    /// Simpler single-pass A-B transfer (`REF -> DUT`) when short-term calibrator drift over the
    /// measurement window is negligible.
    Ab,
    /// Synchronous/parallel capture where Reference and DUT meters are wired in parallel for
    /// voltage/current transfer points.
    SynchronousParallel,
}

impl DisciplinedTransferMode {
    pub const ALL: [Self; 3] = [Self::Aba, Self::Ab, Self::SynchronousParallel];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Aba => "A-B-A (Drift Bracketed)",
            Self::Ab => "A-B (Single Pass)",
            Self::SynchronousParallel => "Synchronous / Parallel (V & I)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Aba => "A-B-A",
            Self::Ab => "A-B",
            Self::SynchronousParallel => "Sync/Parallel",
        }
    }
}

/// Role assignment for the A-B-A / A-B / Synchronous Parallel topology in
/// [`OperationMode::DisciplinedCalibration`].
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DisciplinedRoleAssignment {
    /// Standard topology: Instrument B (Reference DMM) is `A`, DUT DMM is `B`.
    #[default]
    RefAToDutB,
    /// Reversed topology: DUT DMM is `A`, Instrument B (Reference DMM) is `B`.
    DutAToRefB,
}

impl DisciplinedRoleAssignment {
    pub const ALL: [Self; 2] = [Self::RefAToDutB, Self::DutAToRefB];

    pub const fn label(self) -> &'static str {
        match self {
            Self::RefAToDutB => "A = Reference DMM  ->  B = DUT DMM",
            Self::DutAToRefB => "A = DUT DMM  ->  B = Reference DMM",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::RefAToDutB => "A: Ref  |  B: DUT",
            Self::DutAToRefB => "A: DUT  |  B: Ref",
        }
    }

    pub const fn dut_slot_letter(self) -> &'static str {
        match self {
            Self::RefAToDutB => "B",
            Self::DutAToRefB => "A",
        }
    }

    pub const fn ref_slot_letter(self) -> &'static str {
        match self {
            Self::RefAToDutB => "A",
            Self::DutAToRefB => "B",
        }
    }
}

/// Per-point DMM hardware Zero NULL (`MATH NULL` / `REL` / `SUB_C`) action for low-level signals.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ZeroNullAction {
    /// Leave the instrument's current Zero NULL / REL state unchanged (persisting any active null).
    #[default]
    None,
    /// Acquire a fresh zero reference reading and enable instrument math NULL / REL, keeping it
    /// active for subsequent points until explicitly disabled.
    Enable,
    /// Disable and clear instrument math NULL / REL.
    Disable,
}

impl ZeroNullAction {
    pub const ALL: [Self; 3] = [Self::None, Self::Enable, Self::Disable];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "Keep",
            Self::Enable => "Enable NULL",
            Self::Disable => "Disable NULL",
        }
    }
}

/// Primary metrology operation mode in `57xxCal`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationMode {
    /// Verification of 5700A/5720A/5730A directly against a characterized golden 3458A as standard.
    #[default]
    BasicCalibration,
    /// Verification using external primary/transfer standards (`752A` divider + null-meter / 3458A,
    /// `5790A` for ACV up to 1000 V, fixed standard resistors / shunts for current & `5725A`).
    ExtendedCalibration,
    /// Disciplined transfer calibration: multifunction calibrator serves as transfer source,
    /// reference multimeter characterizes true source output (A-B-A, A-B, or Synchronous/Parallel),
    /// and DUT multimeter is measured with source error cancelled out and full REF+DUT audit trail.
    DisciplinedCalibration,
    /// Fast functional verification of all steps, instruments, and connections (same workflow as
    /// Basic Calibration with reduced integration, settling, and sample counts for rapid checkouts).
    QuickCheck,
    /// Fluke 5700A/5720A/5730A external `10 V`, `10 kΩ`, `1 Ω` artifact adjustment (with pre-cal report readout).
    ArtifactAdjustment57xx,
    /// Full per-range adjustment of 5700A/5720A/5730A range constants (`CAL_RNG ... STORE`).
    FullRangeAdjustment57xx,
    /// External artifact adjustment of the HP / Agilent / Keysight 3458A (`CAL 0`, `10 V`, `10 kΩ`).
    ArtifactAdjustment3458A,
}

impl OperationMode {
    pub const ALL: [Self; 7] = [
        Self::BasicCalibration,
        Self::ExtendedCalibration,
        Self::DisciplinedCalibration,
        Self::QuickCheck,
        Self::ArtifactAdjustment57xx,
        Self::FullRangeAdjustment57xx,
        Self::ArtifactAdjustment3458A,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::BasicCalibration => "Basic",
            Self::ExtendedCalibration => "Advanced",
            Self::DisciplinedCalibration => "Disciplined",
            Self::QuickCheck => "Quick check",
            Self::ArtifactAdjustment57xx => "Artifact Adjustment for 57xx",
            Self::FullRangeAdjustment57xx => "Full range-adjustment for 57xx",
            Self::ArtifactAdjustment3458A => "Artifact adjustment for 3458A",
        }
    }

    pub const fn badge(self) -> &'static str {
        match self {
            Self::BasicCalibration => "BASIC",
            Self::ExtendedCalibration => "ADVANCED",
            Self::DisciplinedCalibration => "DISCIPLINED",
            Self::QuickCheck => "QUICK CHECK",
            Self::ArtifactAdjustment57xx => "ADJUST 57XX • 10V / 10K / 1R",
            Self::FullRangeAdjustment57xx => "ADJUST 57XX • CAL_RNG",
            Self::ArtifactAdjustment3458A => "ADJUST 3458A • CAL 0 / 10V / 10K",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::BasicCalibration => "direct verification with REF and DUT",
            Self::ExtendedCalibration => {
                "advanced verification with manual standards for best uncertainty"
            }
            Self::DisciplinedCalibration => {
                "advanced verification with reference detector for improved uncertainty"
            }
            Self::QuickCheck => "verify all steps for instruments and connections",
            Self::ArtifactAdjustment57xx => {
                "Reads out CAL_RPT? CHECK & CAL_RPT? CAL to preserve history, sends CAL_TEMP from the configured THP sensor, transfers certified +10 V, -10 V, 10 kΩ, and 1 Ω artifacts (CAL_REF -> CAL_ADJ), and reviews shifts before CAL_STORE (does not execute CAL_ZERO)."
            }
            Self::FullRangeAdjustment57xx => {
                "Runs CAL_ZERO and adjusts per-range constants (CAL_RNG / INCR / STORE) against the 3458A with As-Found & As-Left records. No automatic backup: take one in 8. Service & Backups first."
            }
            Self::ArtifactAdjustment3458A => {
                "Backs up 3458A CAL? constants, guides 4-wire zero short (CAL 0), 10 V DC standard (CAL 10), and 10 kΩ standard (CAL 10E3), then logs constant shifts."
            }
        }
    }

    pub const fn writes_nvm(self) -> bool {
        matches!(
            self,
            Self::ArtifactAdjustment57xx
                | Self::FullRangeAdjustment57xx
                | Self::ArtifactAdjustment3458A
        )
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CableHarnessMode {
    #[default]
    IndividualLeads,
    ShieldedServiceManual,
    Pentahose5Wire,
    Hexahose6WireGuard,
}

impl CableHarnessMode {
    pub const ALL: [Self; 4] = [
        Self::IndividualLeads,
        Self::ShieldedServiceManual,
        Self::Pentahose5Wire,
        Self::Hexahose6WireGuard,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::IndividualLeads => "Individual Leads (2W / 4W / AUX)",
            Self::ShieldedServiceManual => "Shielded Leads (V-GUARD / Coax)",
            Self::Pentahose5Wire => "5-Wire Harness (Output + Sense + AUX)",
            Self::Hexahose6WireGuard => "6-Wire Guarded Harness (+ Guard)",
        }
    }
}

/// Physical lead-connection group requiring an explicit operator confirmation prompt before switching.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum WiringGroup {
    /// Disconnected / open terminals (used for `CAL_ZERO` and internal `CAL_ADJ`).
    OpenTerminals,
    /// External 10 V DC artifact (`Fluke 732B` via `5440A-7003` low-thermal spade lugs, normal/reversed).
    Artifact10V { reversed_polarity: bool },
    /// External 4-wire resistance artifact (`Fluke 742A-10k` or `742A-1`).
    ArtifactResistance4W { nominal_ohms: u32 },
    /// 5700/5720A `OUTPUT HI/LO` 2-wire leads to 3458A `INPUT HI/LO` (`<= 200 V` peak).
    DmmVoltageLeads,
    /// Fluke 5440A/B front-panel `DIVIDED OUTPUT` (`DIV_HI`/`DIV_LO`) leads to reference DMM `INPUT HI/LO` (`<= 2.2 V`).
    Fluke5440DividerLeads,
    /// High-voltage (`> 200 V` peak: `220 V / 1000 V` DC or `200 V..600 V` RMS AC) 2-wire setup
    /// requiring `3458A SENSE HI/LO` (`<= 200 V` pk rated) to be physically unplugged.
    DmmHighVoltage2WireLeads,
    /// 5700/5720A `OUTPUT` + `SENSE` 4-wire low-thermal leads to 3458A `OHMF` (4W) / `OHM` (100 MOhm).
    DmmResistance4WLeads,
    /// 5700/5720A `AUX CURRENT` + `LO` to 3458A `AMPS (I)` terminal (`<= 1.05 A`) or precision shunt (`> 1.05 A`).
    DmmCurrentLeads { external_shunt_ohms: Option<f64> },
    /// 5-conductor combined harness (`OUTPUT HI/LO`, `SENSE HI/LO`, plus `MFC AUX -> 3458A AMPS I`)
    /// for hands-free `DCV <= 200 V`, `ACV <= 140 V RMS`, `OHM`, and `DCI/ACI <= 1.05 A`.
    DmmPentahose5Wire,
    /// 6-conductor guarded harness (5-wire harness plus `MFC V-GUARD / Shield -> 3458A GUARD`).
    DmmHexahose6Wire,
    /// 2-wire guarded high-resistance setup (`10 MΩ`, `19 MΩ`, `100 MΩ`: `OUTPUT HI/LO` + `V-GUARD` -> `3458A INPUT HI/LO` + `GUARD` with `SENSE` & `AUX` disconnected).
    DmmHighResistance2WGuarded,
    /// Extended Calibration: Fluke 752A Reference Divider (`10:1` at 100 V, `100:1` at 1000 V) feeding 3458A / null detector.
    Extended752ADivider { ratio_100_to_1: bool },
    /// Extended Calibration: Fluke 5790A AC Measurement Standard (`INPUT` or `HV INPUT` up to 1000 V AC).
    Extended5790AAcv { high_voltage_input: bool },
    /// HP 3458A 4-terminal low-thermal zero short (`CAL 0` on Front or Rear terminals).
    Meter3458AZeroShort { rear_terminals: bool },
    /// HP 3458A external 10 V DC standard (`732B` / `732C` -> 3458A `INPUT HI/LO` for `CAL 10`).
    Meter3458AArtifact10V,
    /// HP 3458A external 10 kΩ 4-wire resistance standard (`742A-10k` / `SR104` -> 3458A `INPUT` + `SENSE` for `CAL 10E3`).
    Meter3458AArtifact10k,
    /// HP 3458A High-Frequency AC Service Adjustment (`SCAL 1E5`, `SCAL 10`, `SCAL 1`, `SCAL .1` — `03458-90017` p. 32).
    Meter3458AAcScal,
    /// Datron 1281 4-terminal low-thermal zero short (`ZERO?` on Front `0`, Rear Ch A `1`, or Rear Ch B `2`).
    MeterDatron1281ZeroShort { channel: u8 },
    /// Datron 1281 external 10 V DC standard (`DCV 10` -> `CAL <10V>`).
    MeterDatron1281Artifact10V,
    /// Datron 1281 external 4-wire resistance standard (`OHMS <rng>,FWR` / `HI_OHMS <rng>` -> `CAL <ohms>`).
    MeterDatron1281ArtifactOhms,
    /// Datron 1281 external ACV / DCI / ACI standard source (`ACV`/`DCI`/`ACI` -> `CAL <val>`).
    MeterDatron1281ExternalSource,
}

impl WiringGroup {
    /// True when the active gate is a `<= 200 V` peak / `<= 1.05 A` DMM step where the operator
    /// can choose or switch between `IndividualLeads`, `Pentahose5Wire`, and `Hexahose6WireGuard`.
    pub fn is_selectable_dmm_harness_group(self) -> bool {
        matches!(
            self,
            Self::DmmVoltageLeads
                | Self::DmmResistance4WLeads
                | Self::DmmCurrentLeads {
                    external_shunt_ohms: None
                }
                | Self::DmmPentahose5Wire
                | Self::DmmHexahose6Wire
        )
    }

    /// Maps a selectable DMM wiring group onto the operator's chosen [`CableHarnessMode`].
    pub fn for_harness_mode(self, mode: CableHarnessMode) -> Self {
        if !self.is_selectable_dmm_harness_group() {
            return self;
        }
        match mode {
            CableHarnessMode::Pentahose5Wire => Self::DmmPentahose5Wire,
            CableHarnessMode::Hexahose6WireGuard => Self::DmmHexahose6Wire,
            CableHarnessMode::IndividualLeads | CableHarnessMode::ShieldedServiceManual => {
                match self {
                    Self::DmmPentahose5Wire | Self::DmmHexahose6Wire => Self::DmmVoltageLeads,
                    other => other,
                }
            }
        }
    }

    /// Standard wiring diagram presets selectable on a `GATE` row in `Test Points Editor`.
    pub const EDITOR_PRESETS: &'static [WiringGroup] = &[
        WiringGroup::DmmVoltageLeads,
        WiringGroup::Fluke5440DividerLeads,
        WiringGroup::DmmHighVoltage2WireLeads,
        WiringGroup::DmmResistance4WLeads,
        WiringGroup::DmmHighResistance2WGuarded,
        WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: None,
        },
        WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: Some(1.0),
        },
        WiringGroup::DmmPentahose5Wire,
        WiringGroup::DmmHexahose6Wire,
        WiringGroup::Extended5790AAcv {
            high_voltage_input: false,
        },
        WiringGroup::Extended5790AAcv {
            high_voltage_input: true,
        },
        WiringGroup::Extended752ADivider {
            ratio_100_to_1: false,
        },
        WiringGroup::Extended752ADivider {
            ratio_100_to_1: true,
        },
        WiringGroup::OpenTerminals,
    ];

    /// Short human-readable label for dropdown selectors in `Test Points Editor`.
    pub fn editor_label(self) -> &'static str {
        match self {
            Self::OpenTerminals => "Open Terminals (Disconnected)",
            Self::Artifact10V {
                reversed_polarity: false,
            } => "10 V Artifact (Normal)",
            Self::Artifact10V {
                reversed_polarity: true,
            } => "10 V Artifact (Reversed)",
            Self::ArtifactResistance4W { .. } => "4W Resistance Artifact",
            Self::DmmVoltageLeads => "2W Voltage Leads (<=200 V)",
            Self::Fluke5440DividerLeads => "5440A/B Divided Output (<=2.2 V)",
            Self::DmmHighVoltage2WireLeads => "2W High Voltage (>42 V)",
            Self::DmmResistance4WLeads => "4W Kelvin Resistance",
            Self::DmmHighResistance2WGuarded => "2W High Resistance (Guarded)",
            Self::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => "Direct Current (<=1.05 A)",
            Self::DmmCurrentLeads {
                external_shunt_ohms: Some(_),
            } => "Current + External Shunt",
            Self::DmmPentahose5Wire => "5-Wire Combined Harness",
            Self::DmmHexahose6Wire => "6-Wire Guarded Harness",
            Self::Extended752ADivider {
                ratio_100_to_1: false,
            } => "752A Divider (10:1)",
            Self::Extended752ADivider {
                ratio_100_to_1: true,
            } => "752A Divider (100:1)",
            Self::Extended5790AAcv {
                high_voltage_input: false,
            } => "5790A ACV (Input 1)",
            Self::Extended5790AAcv {
                high_voltage_input: true,
            } => "5790A ACV (Input 2 HV)",
            Self::Meter3458AZeroShort {
                rear_terminals: false,
            } => "3458A Front Zero Short",
            Self::Meter3458AZeroShort {
                rear_terminals: true,
            } => "3458A Rear Zero Short",
            Self::Meter3458AArtifact10V => "3458A 10 V Artifact",
            Self::Meter3458AArtifact10k => "3458A 10 kOhm Artifact",
            Self::Meter3458AAcScal => "3458A AC Service Cal",
            Self::MeterDatron1281ZeroShort { channel: 0 } => "1281 Front Zero Short",
            Self::MeterDatron1281ZeroShort { channel: 1 } => "1281 Rear Ch A Zero Short",
            Self::MeterDatron1281ZeroShort { .. } => "1281 Rear Ch B Zero Short",
            Self::MeterDatron1281Artifact10V => "1281 10 V Artifact",
            Self::MeterDatron1281ArtifactOhms => "1281 Resistance Artifact",
            Self::MeterDatron1281ExternalSource => "1281 ACV / Current Standard",
        }
    }
}

/// Quality grade relative to the active specification limit.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SpecGrade {
    /// <= 30% of spec
    Good,
    /// <= 60% of spec
    Pass,
    /// <= 100% of spec
    Weak,
    /// <= 300% of spec
    Fail,
    /// > 300% of spec
    Bad,
}

impl SpecGrade {
    pub fn from_pct_of_spec(pct: f64) -> Self {
        let p = pct.abs();
        if p <= 30.0 {
            Self::Good
        } else if p <= 60.0 {
            Self::Pass
        } else if p <= 100.0 {
            Self::Weak
        } else if p <= 300.0 {
            Self::Fail
        } else {
            Self::Bad
        }
    }
}

/// Lanczos approximation to `ln(Gamma(z))` for `z > 0` (accurate to ~1e-13).
fn ln_gamma(z: f64) -> f64 {
    const COEFFS: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let z = z - 1.0;
    let mut x = COEFFS[0];
    for (i, &c) in COEFFS.iter().enumerate().skip(1) {
        x += c / (z + i as f64);
    }
    let t = z + 7.5;
    0.5 * (2.0 * std::f64::consts::PI).ln() + (z + 0.5) * t.ln() - t + x.ln()
}

/// Continued fraction evaluation for the regularized incomplete beta function `I_x(a, b)`.
fn betacf(a: f64, b: f64, x: f64) -> f64 {
    const MAX_ITER: usize = 200;
    const EPS: f64 = 3.0e-14;
    const FPMIN: f64 = 1.0e-30;
    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;
    let mut c = 1.0_f64;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < FPMIN {
        d = FPMIN;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..=MAX_ITER {
        let mf = m as f64;
        let m2 = 2.0 * mf;
        let aa = mf * (b - mf) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < FPMIN {
            d = FPMIN;
        }
        c = 1.0 + aa / c;
        if c.abs() < FPMIN {
            c = FPMIN;
        }
        d = 1.0 / d;
        h *= d * c;
        let aa = -(a + mf) * (qab + mf) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < FPMIN {
            d = FPMIN;
        }
        c = 1.0 + aa / c;
        if c.abs() < FPMIN {
            c = FPMIN;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < EPS {
            break;
        }
    }
    h
}

/// Regularized incomplete beta function `I_x(a, b)` for `a > 0, b > 0, 0 <= x <= 1`.
fn regularized_incomplete_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bt = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        bt * betacf(a, b, x) / a
    } else {
        1.0 - bt * betacf(b, a, 1.0 - x) / b
    }
}

/// Regularized lower incomplete gamma function `P(a, x)` for `a > 0, x >= 0`.
pub fn regularized_gamma_p(a: f64, x: f64) -> f64 {
    if !a.is_finite() || !x.is_finite() || a <= 0.0 || x <= 0.0 {
        return 0.0;
    }
    const MAX_ITER: usize = 300;
    const EPS: f64 = 1.0e-14;
    const FPMIN: f64 = 1.0e-30;
    let gln = ln_gamma(a);
    if x < a + 1.0 {
        let mut ap = a;
        let mut sum = 1.0 / a;
        let mut del = sum;
        for _ in 0..MAX_ITER {
            ap += 1.0;
            del *= x / ap;
            sum += del;
            if del.abs() < sum.abs() * EPS {
                break;
            }
        }
        (sum * (-x + a * x.ln() - gln).exp()).clamp(0.0, 1.0)
    } else {
        let mut b = x + 1.0 - a;
        let mut c = 1.0 / FPMIN;
        let mut d = 1.0 / b;
        let mut h = d;
        for i in 1..=MAX_ITER {
            let fi = i as f64;
            let an = -fi * (fi - a);
            b += 2.0;
            d = an * d + b;
            if d.abs() < FPMIN {
                d = FPMIN;
            }
            c = b + an / c;
            if c.abs() < FPMIN {
                c = FPMIN;
            }
            d = 1.0 / d;
            let del = d * c;
            h *= del;
            if (del - 1.0).abs() < EPS {
                break;
            }
        }
        (1.0 - (-x + a * x.ln() - gln).exp() * h).clamp(0.0, 1.0)
    }
}

/// Exact chi-squared distribution quantile `chi^2_{p}(df)` for `df > 0` and `0 < p < 1`,
/// solved by inverting the regularized lower incomplete gamma CDF `P(df/2, x/2) = p`.
pub fn chi2_quantile(df: f64, p: f64) -> f64 {
    if !df.is_finite() || !p.is_finite() || df <= 0.0 {
        return 0.0;
    }
    let p = p.clamp(1.0e-15, 1.0 - 1.0e-15);
    let a = 0.5 * df;
    let mut lo = 0.0_f64;
    let mut hi = (df + 20.0 * df.sqrt() + 50.0).max(100.0);
    while regularized_gamma_p(a, 0.5 * hi) < p && hi < 1.0e12 {
        hi *= 2.0;
    }
    for _ in 0..90 {
        let mid = 0.5 * (lo + hi);
        if regularized_gamma_p(a, 0.5 * mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// Exact two-sided Student-`t` critical quantile `t_{(1+confidence)/2, df}` for any real `df >= 1.0`
/// and `0 < confidence < 1`, solved by inverting `I_x(df/2, 1/2) = 1 - confidence` where
/// `x = df / (df + t^2)`.
pub fn student_t_quantile_two_sided(confidence: f64, df: f64) -> f64 {
    let p = confidence.clamp(1.0e-9, 1.0 - 1.0e-12);
    let alpha = 1.0 - p;
    let nu = if !df.is_finite() || df <= 1.0 {
        1.0
    } else {
        df
    };
    if nu >= 1.0e9 {
        // Asymptotic standard normal quantile via exact chi2(1) identity: Z^2 ~ chi^2(1)
        return chi2_quantile(1.0, p).sqrt();
    }
    // Since I_x(nu/2, 1/2) is strictly increasing in x in (0, 1), bisect for I_x = alpha.
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..90 {
        let mid = 0.5 * (lo + hi);
        if regularized_incomplete_beta(0.5 * nu, 0.5, mid) < alpha {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let x = lo.max(f64::MIN_POSITIVE);
    // Using `lo` (the lower bracket on x) guarantees t = sqrt(nu * (1 - x) / x) is never below exact.
    (nu * (1.0 - x) / x).sqrt()
}

/// Exact two-sided 95% Student-`t` critical quantile `t_{0.975, df}` for any real `df >= 1.0`.
pub fn student_t_crit_95(df: f64) -> f64 {
    student_t_quantile_two_sided(0.95, df)
}

/// Exact two-sided 99% Student-`t` critical quantile `t_{0.995, df}` for any real `df >= 1.0`.
pub fn student_t_crit_99(df: f64) -> f64 {
    student_t_quantile_two_sided(0.99, df)
}

/// ILAC-G8 / ASME B89.7.3.1 guardbanded conformance verdict for a single calibration/verification point.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConformanceVerdict {
    #[default]
    Pass,
    ConditionalPass,
    IndeterminateLowTur,
    ConditionalFail,
    Fail,
    NotTested,
}

impl ConformanceVerdict {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::ConditionalPass => "PASS*",
            Self::IndeterminateLowTur => "INDET",
            Self::ConditionalFail => "FAIL*",
            Self::Fail => "FAIL",
            Self::NotTested => "SKIP",
        }
    }
}

/// Maximum number of raw sample points retained in serialized/plotted vectors per burst
/// (statistics are always computed over ALL kept samples, up to `1_000_000+`).
pub const MAX_STORED_BURST_SAMPLES: usize = 4096;

fn exact_median_slice(values: &[f64]) -> f64 {
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    let mut scratch = values.to_vec();
    let mid = n / 2;
    let (_, &mut hi_med, _) = scratch.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    if n % 2 == 1 {
        hi_med
    } else {
        let lo_med = scratch[..mid]
            .iter()
            .copied()
            .max_by(|a, b| a.total_cmp(b))
            .unwrap_or(hi_med);
        0.5 * (lo_med + hi_med)
    }
}

fn stride_decimate_slice(values: &[f64], max_points: usize) -> Vec<f64> {
    let n = values.len();
    if n <= max_points || max_points == 0 {
        return values.to_vec();
    }
    if max_points == 1 {
        return vec![values[0]];
    }
    (0..max_points)
        .map(|k| {
            let idx = (k as u128 * (n - 1) as u128 / (max_points - 1) as u128) as usize;
            values[idx]
        })
        .collect()
}

/// What the relative values of a [`SampleBurstStats`] (`errors_ppm`, `mean_ppm`, `median_ppm`,
/// `stdev_ppm` and the uncertainties derived from them) are relative to. The stored numbers are
/// always parts per million of that basis; `%` (above 500 ppm) and absolute `µV`/`mΩ`/`nA` are
/// only ways the display shows them. Derived from `nominal` and `zero_ref_scale` exactly as the
/// statistics are computed, see [`SampleBurstStats::units_basis`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitsBasis {
    /// The nominal value is not zero: each deviation is `(reading - nominal) / |nominal| * 1e6`.
    RelativeToNominal,
    /// The nominal value is zero and a zero-reference scale (the range full-scale or locked range
    /// value) was supplied: each deviation is `(reading - 0) / |scale| * 1e6`, i.e. ppm of that scale.
    RelativeToZeroReferenceScale,
    /// The nominal value is zero and no zero-reference scale was supplied: the statistics store
    /// `0.0` for every ppm value, so only the absolute `mean` and `readings` carry information.
    NotComputed,
}

/// Statistical summary of a multi-reading measurement burst (`NReads` at `NPLC`),
/// using Hampel/MAD + leave-one-out studentized outlier detection (unmasked at `N <= 8`)
/// and a two-sided Student-`t` regression test for intra-burst settling drift.
/// Supports up to `1_000_000` samples in $O(N)$ time while stride-decimating stored vectors
/// to `<= 4096` points so JSON reports and GUI plots never lag.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleBurstStats {
    pub nominal: f64,
    #[serde(default)]
    pub is_zero_nominal: bool,
    /// Full-scale reference denominator used to express zero-point (`nominal == 0.0`) deviations,
    /// repeatability, and specifications in consistent `ppm of Range FS`.
    #[serde(default)]
    pub zero_ref_scale: Option<f64>,
    #[serde(default)]
    pub total_kept_count: usize,
    #[serde(default)]
    pub total_discarded_count: usize,
    pub readings: Vec<f64>,
    pub errors_ppm: Vec<f64>,
    #[serde(default)]
    pub discarded_readings: Vec<f64>,
    #[serde(default)]
    pub discarded_errors_ppm: Vec<f64>,
    /// Complete undecimated raw kept readings when `total_kept_count > readings.len()`.
    /// When empty, `readings` already holds every captured kept sample.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub full_raw_readings: Vec<f64>,
    /// Complete undecimated raw discarded readings when `total_discarded_count > discarded_readings.len()`.
    /// When empty, `discarded_readings` already holds every captured discarded sample.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub full_discarded_readings: Vec<f64>,
    pub mean: f64,
    pub mean_ppm: f64,
    #[serde(default)]
    pub median: f64,
    #[serde(default)]
    pub median_ppm: f64,
    pub stdev_ppm: f64,
    #[serde(default)]
    pub sem_ppm: f64,
    #[serde(default)]
    pub coverage_k95: f64,
    #[serde(default)]
    pub expanded_u_k2_ppm: f64,
    /// Combined expanded ($k=2$, 95%) measurement uncertainty combining the reference DMM/standard
    /// specification uncertainty $U_{\text{ref}}$ and Type A repeatability of the mean.
    #[serde(default)]
    pub full_meas_uncert_ppm: Option<f64>,
    #[serde(default)]
    pub trimmed_mean_ppm: f64,
    pub slope_ppm_per_read: f64,
    #[serde(default)]
    pub slope_t_stat: f64,
    pub is_trending: bool,
    pub outlier_indices: Vec<usize>,
    #[serde(default)]
    pub outlier_free_mean: f64,
    #[serde(default)]
    pub outlier_free_stdev_ppm: f64,
}

impl SampleBurstStats {
    /// Names what the ppm values of these statistics are relative to. Uses the same test as the
    /// computation (`|nominal| > 1e-15`, then a finite non-zero `zero_ref_scale`), so it describes
    /// the stored numbers rather than the way they are displayed.
    pub fn units_basis(&self) -> UnitsBasis {
        if !self.is_zero_nominal && self.nominal.abs() > 1e-15 {
            UnitsBasis::RelativeToNominal
        } else if self
            .zero_ref_scale
            .is_some_and(|v| v.is_finite() && v.abs() > 1e-15)
        {
            UnitsBasis::RelativeToZeroReferenceScale
        } else {
            UnitsBasis::NotComputed
        }
    }

    /// Sample standard deviation ($1\sigma$) in physical SI units (`V`, `Ω`, or `A`).
    pub fn stdev_si(&self) -> f64 {
        let denom = if !self.is_zero_nominal && self.nominal.abs() > 1e-15 {
            Some(self.nominal.abs())
        } else {
            self.zero_ref_scale
                .filter(|v| v.is_finite() && v.abs() > 1e-15)
                .map(f64::abs)
        };
        if let Some(d) = denom {
            if self.stdev_ppm.is_finite() && self.stdev_ppm > 0.0 {
                return (self.stdev_ppm * 1e-6) * d;
            }
        }
        if self.readings.len() < 2 {
            return 0.0;
        }
        let m = self.readings.iter().sum::<f64>() / (self.readings.len() as f64);
        let ssd: f64 = self.readings.iter().map(|&v| (v - m) * (v - m)).sum();
        (ssd / ((self.readings.len() - 1) as f64)).sqrt()
    }

    /// True count of kept samples used to compute `mean`, `median`, `stdev_ppm`, and GUM uncertainty
    /// (falls back to `readings.len()` when loading legacy JSON records without `total_kept_count`).
    pub fn effective_kept_count(&self) -> usize {
        if self.total_kept_count > 0 {
            self.total_kept_count
        } else {
            self.readings.len()
        }
    }

    /// True count of rejected initial soak samples (falls back to `discarded_readings.len()` for legacy JSON).
    pub fn effective_discarded_count(&self) -> usize {
        if self.total_discarded_count > 0 {
            self.total_discarded_count
        } else {
            self.discarded_readings.len()
        }
    }

    /// Returns all captured kept raw readings without decimation.
    pub fn all_raw_kept_readings(&self) -> &[f64] {
        if !self.full_raw_readings.is_empty() {
            &self.full_raw_readings
        } else {
            &self.readings
        }
    }

    /// Returns all captured discarded settling readings without decimation.
    pub fn all_raw_discarded_readings(&self) -> &[f64] {
        if !self.full_discarded_readings.is_empty() {
            &self.full_discarded_readings
        } else {
            &self.discarded_readings
        }
    }

    /// Rejects the first `discard_first` readings (clamped so at least 1 sample remains when
    /// `all_readings` is non-empty) and computes full statistics + GUM combined uncertainty
    /// (`U_meas = sqrt(U_ref^2 + U_typeA^2)`) over ALL kept samples before stride-decimating stored vectors.
    /// Number of kept samples excluding rejected outliers (falls back to `effective_kept_count()`
    /// if no outliers were rejected or if all samples were flagged).
    pub fn effective_clean_count(&self) -> usize {
        let n_kept = self.effective_kept_count();
        let n_out = self.outlier_indices.len();
        if n_out > 0 && n_out < n_kept {
            n_kept - n_out
        } else {
            n_kept
        }
    }

    /// Representative relative error in ppm for conformance grading: uses the outlier-free mean
    /// (`trimmed_mean_ppm`) whenever outliers were rejected, otherwise `mean_ppm`.
    pub fn effective_mean_ppm(&self) -> f64 {
        let n_kept = self.effective_kept_count();
        if !self.outlier_indices.is_empty() && self.outlier_indices.len() < n_kept {
            self.trimmed_mean_ppm
        } else {
            self.mean_ppm
        }
    }

    /// Human-readable label stating which sample set was used for conformance and Type A uncertainty.
    pub fn conformance_sample_set_label(&self) -> String {
        let n_kept = self.effective_kept_count();
        let n_out = self.outlier_indices.len();
        if n_out > 0 && n_out < n_kept {
            format!(
                "outlier-free ({}/{n_kept} samples, {n_out} rejected)",
                n_kept - n_out
            )
        } else {
            format!("all kept ({n_kept} samples)")
        }
    }

    pub fn compute_with_discard(
        nominal: f64,
        all_readings: Vec<f64>,
        discard_first: usize,
        ref_uncert_ppm: Option<f64>,
    ) -> Self {
        Self::compute_with_discard_and_scale(
            nominal,
            None,
            all_readings,
            discard_first,
            ref_uncert_ppm,
        )
    }

    /// Computes burst statistics for a zero-amplitude point that may have a small non-zero
    /// characterized residual (such as a calibrator `SHORT` read back as `35 µΩ`), normalizing all
    /// deviations and repeatability to `zero_ref_scale` (the active DMM range full scale) rather
    /// than dividing by the tiny residual resistance.
    pub fn compute_zero_point_with_discard(
        characterized_nominal: f64,
        zero_ref_scale: f64,
        mut all_readings: Vec<f64>,
        discard_first: usize,
        ref_uncert_ppm: Option<f64>,
    ) -> Self {
        let eff_discard = if all_readings.len() <= 1 {
            0
        } else {
            discard_first.min(all_readings.len() - 1)
        };
        let clean_scale = (zero_ref_scale.is_finite() && zero_ref_scale.abs() > 1e-15)
            .then_some(zero_ref_scale.abs());
        let discarded_slice = &all_readings[..eff_discard];
        let full_discarded_readings = if eff_discard > MAX_STORED_BURST_SAMPLES {
            discarded_slice.to_vec()
        } else {
            Vec::new()
        };
        let discarded_readings = stride_decimate_slice(discarded_slice, MAX_STORED_BURST_SAMPLES);
        let discarded_errors_ppm: Vec<f64> = if let Some(denom) = clean_scale {
            discarded_readings
                .iter()
                .map(|&r| ((r - characterized_nominal) / denom) * 1e6)
                .collect()
        } else {
            vec![0.0; discarded_readings.len()]
        };
        let kept = if eff_discard == 0 {
            all_readings
        } else {
            all_readings.split_off(eff_discard)
        };
        // Shift kept readings by `-characterized_nominal` so `compute_with_scale(0.0, ...)`
        // normalizes all deviations & repeatability to `zero_ref_scale`, then restore raw readings
        // and characterized nominal on the returned summary.
        let shifted: Vec<f64> = kept.iter().map(|&r| r - characterized_nominal).collect();
        let mut stats = Self::compute_with_scale(0.0, clean_scale, shifted);
        stats.nominal = characterized_nominal;
        stats.is_zero_nominal = true;
        stats.mean += characterized_nominal;
        stats.median += characterized_nominal;
        stats.outlier_free_mean += characterized_nominal;
        for r in &mut stats.readings {
            *r += characterized_nominal;
        }
        for r in &mut stats.full_raw_readings {
            *r += characterized_nominal;
        }
        stats.total_discarded_count = eff_discard;
        stats.discarded_readings = discarded_readings;
        stats.discarded_errors_ppm = discarded_errors_ppm;
        stats.full_discarded_readings = full_discarded_readings;
        stats.recompute_full_meas_uncert_ppm(ref_uncert_ppm);
        stats
    }

    pub fn compute_with_discard_and_scale(
        nominal: f64,
        zero_ref_scale: Option<f64>,
        mut all_readings: Vec<f64>,
        discard_first: usize,
        ref_uncert_ppm: Option<f64>,
    ) -> Self {
        let eff_discard = if all_readings.len() <= 1 {
            0
        } else {
            discard_first.min(all_readings.len() - 1)
        };
        let eff_denom = if nominal.abs() > 1e-15 {
            Some(nominal.abs())
        } else {
            zero_ref_scale
                .filter(|v| v.is_finite() && v.abs() > 1e-15)
                .map(f64::abs)
        };
        let discarded_slice = &all_readings[..eff_discard];
        let full_discarded_readings = if eff_discard > MAX_STORED_BURST_SAMPLES {
            discarded_slice.to_vec()
        } else {
            Vec::new()
        };
        let discarded_readings = stride_decimate_slice(discarded_slice, MAX_STORED_BURST_SAMPLES);
        let discarded_errors_ppm: Vec<f64> = if let Some(denom) = eff_denom {
            discarded_readings
                .iter()
                .map(|&r| ((r - nominal) / denom) * 1e6)
                .collect()
        } else {
            vec![0.0; discarded_readings.len()]
        };
        let kept = if eff_discard == 0 {
            all_readings
        } else {
            all_readings.split_off(eff_discard)
        };
        let mut stats = Self::compute_with_scale(nominal, zero_ref_scale, kept);
        stats.total_discarded_count = eff_discard;
        stats.discarded_readings = discarded_readings;
        stats.discarded_errors_ppm = discarded_errors_ppm;
        stats.full_discarded_readings = full_discarded_readings;

        stats.recompute_full_meas_uncert_ppm(ref_uncert_ppm);
        stats
    }

    /// Recomputes `full_meas_uncert_ppm` by combining the supplied expanded ($k=2$, 95%) Type B
    /// reference uncertainty with this burst's Type A repeatability using Welch-Satterthwaite
    /// effective degrees of freedom. Used both at capture time and during live uncertainty
    /// recalculation when the reference instrument's calibration interval or spec tier changes.
    pub fn recompute_full_meas_uncert_ppm(&mut self, ref_uncert_ppm: Option<f64>) {
        if let Some(u_ref) = ref_uncert_ppm.filter(|u| u.is_finite() && *u >= 0.0) {
            // Type B reference standard limit L_ref is treated as a 95% (k=2) expanded specification -> u_B = L_ref / 2.0
            let u_b = u_ref / 2.0;
            // Type A repeatability of the mean has standard uncertainty u_A = stdev / sqrt(n_clean)
            // with df_A = n_clean - 1 over the EXACT same outlier-free sample set used for
            // `outlier_free_stdev_ppm` and `effective_mean_ppm()`.
            let n_clean = self.effective_clean_count();
            let u_a = if n_clean >= 2 {
                self.outlier_free_stdev_ppm / (n_clean as f64).sqrt()
            } else {
                0.0
            };

            // Combine standard uncertainties in quadrature
            let u_c = u_b.hypot(u_a);

            // Welch-Satterthwaite effective degrees of freedom
            let nu_eff = if u_a > 0.0 && n_clean >= 2 {
                u_c.powi(4) / (u_a.powi(4) / ((n_clean - 1) as f64))
            } else {
                1e9
            };

            let k_eff = student_t_crit_95(nu_eff).max(2.0);
            self.full_meas_uncert_ppm = Some(k_eff * u_c);
        } else {
            self.full_meas_uncert_ppm = None;
        }
    }

    pub fn compute(nominal: f64, readings: Vec<f64>) -> Self {
        Self::compute_with_scale(nominal, None, readings)
    }

    pub fn compute_with_scale(
        nominal: f64,
        zero_ref_scale: Option<f64>,
        readings: Vec<f64>,
    ) -> Self {
        let n = readings.len();
        let clean_zero_scale = zero_ref_scale
            .filter(|v| v.is_finite() && v.abs() > 1e-15)
            .map(f64::abs);
        if n == 0 {
            return Self {
                nominal,
                is_zero_nominal: nominal == 0.0,
                zero_ref_scale: clean_zero_scale,
                total_kept_count: 0,
                total_discarded_count: 0,
                readings,
                errors_ppm: Vec::new(),
                discarded_readings: Vec::new(),
                discarded_errors_ppm: Vec::new(),
                full_raw_readings: Vec::new(),
                full_discarded_readings: Vec::new(),
                mean: 0.0,
                mean_ppm: 0.0,
                median: 0.0,
                median_ppm: 0.0,
                stdev_ppm: 0.0,
                sem_ppm: 0.0,
                coverage_k95: 0.0,
                expanded_u_k2_ppm: 0.0,
                full_meas_uncert_ppm: None,
                trimmed_mean_ppm: 0.0,
                slope_ppm_per_read: 0.0,
                slope_t_stat: 0.0,
                is_trending: false,
                outlier_indices: Vec::new(),
                outlier_free_mean: 0.0,
                outlier_free_stdev_ppm: 0.0,
            };
        }
        let is_zero = nominal.abs() <= 1e-15;
        let eff_denom = if !is_zero {
            Some(nominal.abs())
        } else {
            clean_zero_scale
        };
        let has_ppm_scale = eff_denom.is_some();
        let errors_ppm: Vec<f64> = if let Some(denom) = eff_denom {
            readings
                .iter()
                .map(|&r| ((r - nominal) / denom) * 1e6)
                .collect()
        } else {
            vec![0.0; n]
        };
        let nf = n as f64;
        let mean = readings.iter().sum::<f64>() / nf;
        let mean_ppm = if has_ppm_scale {
            errors_ppm.iter().sum::<f64>() / nf
        } else {
            0.0
        };
        let median = exact_median_slice(&readings);
        let median_ppm = if let Some(denom) = eff_denom {
            ((median - nominal) / denom) * 1e6
        } else {
            0.0
        };
        let errors_ssd: f64 = if n >= 2 && has_ppm_scale {
            errors_ppm.iter().map(|&e| (e - mean_ppm).powi(2)).sum()
        } else {
            0.0
        };
        let stdev_ppm = if n >= 2 && has_ppm_scale {
            (errors_ssd / ((n - 1) as f64)).sqrt()
        } else {
            0.0
        };
        let sem_ppm = if n >= 2 { stdev_ppm / nf.sqrt() } else { 0.0 };
        let coverage_k95 = if n >= 2 {
            student_t_crit_95((n - 1) as f64)
        } else {
            0.0
        };
        let expanded_u_k2_ppm = coverage_k95 * sem_ppm;

        let (slope_ppm_per_read, slope_t_stat, is_trending) = if n >= 4 && has_ppm_scale {
            let x_mean = ((n - 1) as f64) * 0.5;
            // Closed-form sum_{i=0}^{n-1} (i - (n-1)/2)^2 = n*(n^2 - 1)/12 avoids O(N) precision loss at N=1e6
            let x_var = nf * (nf * nf - 1.0) / 12.0;
            let slope = if x_var > 0.0 {
                errors_ppm
                    .iter()
                    .enumerate()
                    .map(|(i, &e)| ((i as f64) - x_mean) * (e - mean_ppm))
                    .sum::<f64>()
                    / x_var
            } else {
                0.0
            };
            let sse = (errors_ssd - slope * slope * x_var).max(0.0);
            let s_res = (sse / ((n - 2) as f64)).sqrt();
            let se_slope = if x_var > 0.0 {
                s_res / x_var.sqrt()
            } else {
                0.0
            };
            let t_stat = if se_slope > 1e-15 {
                slope / se_slope
            } else if slope.abs() > 1e-12 {
                99.0_f64.copysign(slope)
            } else {
                0.0
            };
            let t_crit = student_t_crit_99((n - 2) as f64);
            let trending =
                t_stat.abs() > t_crit && slope.abs() * ((n - 1) as f64) > 1.5 * s_res.max(1e-9);
            (slope, t_stat, trending)
        } else {
            (0.0, 0.0, false)
        };

        let work_vals: Vec<f64> = if has_ppm_scale {
            errors_ppm.clone()
        } else {
            readings.iter().map(|&r| (r - mean) * 1e6).collect()
        };
        let work_mean = if has_ppm_scale { mean_ppm } else { 0.0 };
        let work_ssd = if has_ppm_scale {
            errors_ssd
        } else if n >= 2 {
            work_vals.iter().map(|&v| v * v).sum::<f64>()
        } else {
            0.0
        };
        let work_stdev = if has_ppm_scale {
            stdev_ppm
        } else if n >= 2 {
            (work_ssd / ((n - 1) as f64)).sqrt()
        } else {
            0.0
        };

        let raw_outlier_indices: Vec<usize> = if n >= 4 && work_stdev > 1e-12 {
            let med = if has_ppm_scale {
                median_ppm
            } else {
                exact_median_slice(&work_vals)
            };
            let abs_devs: Vec<f64> = work_vals.iter().map(|&e| (e - med).abs()).collect();
            let mad = exact_median_slice(&abs_devs);
            let sigma_mad = 1.4826 * mad;
            let total_sum = work_mean * nf;
            let loo_crit = student_t_crit_99((n - 2).max(1) as f64) * 1.25;
            let rem_n = (n - 1) as f64;
            let rem_df = (n - 2).max(1) as f64;
            work_vals
                .iter()
                .enumerate()
                .filter_map(|(i, &v)| {
                    let rem_mean = (total_sum - v) / rem_n;
                    // Exact O(1) leave-one-out SSD: SSD_{(-i)} = SSD - (n/(n-1))*(v - work_mean)^2
                    let d = v - work_mean;
                    let rem_ssd = (work_ssd - (nf / rem_n) * d * d).max(0.0);
                    let rem_var = rem_ssd / rem_df;
                    let se_del = (rem_var * (1.0 + 1.0 / rem_n)).sqrt();
                    // Require a meaningful excursion above typical sub-0.1 ppm thermal noise
                    // while still catching sub-2 ppm glitches on quiet bursts.
                    let phys_glitch = (v - rem_mean).abs() > 0.25;
                    let loo_flag = phys_glitch
                        && if se_del > 1e-12 {
                            (v - rem_mean).abs() > loo_crit * se_del
                        } else {
                            (v - rem_mean).abs() > 1e-6
                        };
                    if sigma_mad > 1e-12 {
                        let hampel_z = (v - med).abs() / sigma_mad;
                        let flagged = (hampel_z > 4.5 && loo_flag)
                            || (n >= 6
                                && phys_glitch
                                && hampel_z > 8.0
                                && (v - med).abs() > 1.8 * work_stdev);
                        flagged.then_some(i)
                    } else {
                        loo_flag.then_some(i)
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let (trimmed_mean_ppm, outlier_free_mean, outlier_free_stdev_ppm) =
            if raw_outlier_indices.is_empty() || raw_outlier_indices.len() >= n {
                (mean_ppm, mean, stdev_ppm)
            } else {
                let mut is_out = vec![false; n];
                for &oi in &raw_outlier_indices {
                    if oi < n {
                        is_out[oi] = true;
                    }
                }
                let kept_cnt = (n - raw_outlier_indices.len()) as f64;
                let sum_r: f64 = readings
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| !is_out[i])
                    .map(|(_, &r)| r)
                    .sum();
                let sum_e: f64 = errors_ppm
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| !is_out[i])
                    .map(|(_, &e)| e)
                    .sum();
                let m = sum_r / kept_cnt;
                let m_ppm = sum_e / kept_cnt;
                let s_ppm = if kept_cnt >= 2.0 {
                    let ssd_e: f64 = errors_ppm
                        .iter()
                        .enumerate()
                        .filter(|&(i, _)| !is_out[i])
                        .map(|(_, &e)| (e - m_ppm).powi(2))
                        .sum();
                    (ssd_e / (kept_cnt - 1.0)).sqrt()
                } else {
                    0.0
                };
                (m_ppm, m, s_ppm)
            };

        let (stored_readings, stored_errors_ppm, stored_outlier_indices, full_raw_readings) =
            if n > MAX_STORED_BURST_SAMPLES {
                let dec_r = stride_decimate_slice(&readings, MAX_STORED_BURST_SAMPLES);
                let dec_e = stride_decimate_slice(&errors_ppm, MAX_STORED_BURST_SAMPLES);
                let mut dec_outliers: Vec<usize> = raw_outlier_indices
                    .iter()
                    .map(|&orig_i| {
                        (orig_i as u128 * (MAX_STORED_BURST_SAMPLES - 1) as u128 / (n - 1) as u128)
                            as usize
                    })
                    .collect();
                dec_outliers.sort_unstable();
                dec_outliers.dedup();
                (dec_r, dec_e, dec_outliers, readings)
            } else {
                (readings, errors_ppm, raw_outlier_indices, Vec::new())
            };

        Self {
            nominal,
            is_zero_nominal: is_zero,
            zero_ref_scale: clean_zero_scale,
            total_kept_count: n,
            total_discarded_count: 0,
            readings: stored_readings,
            errors_ppm: stored_errors_ppm,
            discarded_readings: Vec::new(),
            discarded_errors_ppm: Vec::new(),
            full_raw_readings,
            full_discarded_readings: Vec::new(),
            mean,
            mean_ppm,
            median,
            median_ppm,
            stdev_ppm,
            sem_ppm,
            coverage_k95,
            expanded_u_k2_ppm,
            full_meas_uncert_ppm: None,
            trimmed_mean_ppm,
            slope_ppm_per_read,
            slope_t_stat,
            is_trending,
            outlier_indices: stored_outlier_indices,
            outlier_free_mean,
            outlier_free_stdev_ppm,
        }
    }
}

/// Versioned, SHA-256-verified backup bundle for a Fluke 5700/5720/5730A calibration state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratorBackupManifest {
    pub schema_version: u32,
    pub captured_at: DateTime<Utc>,
    pub model: CalibratorModel,
    pub serial: String,
    pub firmware: String,
    pub options: Vec<String>,
    pub cal_dates: BTreeMap<String, String>,
    pub cal_temps_c: BTreeMap<String, f64>,
    pub cal_interval_days: u32,
    /// Active EEPROM bank constants (`CAL_CLST? CAL`, 435–436 named constants including `TW1..TW60`).
    pub active_constants: BTreeMap<String, f64>,
    /// Alternate A/B bank constants (`CAL_CLST? PREV`).
    pub previous_constants: BTreeMap<String, f64>,
    /// Optional Setup parameters (`CAL_SLST?`).
    pub setup_parameters: BTreeMap<String, String>,
    /// Optional SHA-256 of companion 32 KB `U13` raw `28C256` EEPROM image.
    pub raw_eeprom_bin_sha256: Option<String>,
    /// Integrity digest over canonicalized payload fields.
    pub payload_sha256: String,
}

/// Default TCP port for the embedded HTTP/JSON Web UI (`http://127.0.0.1:6380`).
pub const DEFAULT_WEB_PORT: u16 = 6380;
/// Legacy/preset Control Unlock PIN (`"901"`, with `"0901"` also accepted when explicitly configured to `"901"`).
/// Not enabled by default — the web interface starts with no PIN unless configured by the operator.
pub const DEFAULT_WEB_PIN: &str = "901";

/// Optional embedded HTTP/JSON web-interface & PIN security configuration,
/// persisted inside `<app>.local.json` and portable `.config.json` bundles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebSecurityConfig {
    /// Automatically start the embedded web interface on launch.
    pub enabled: bool,
    /// Socket bind address (`"127.0.0.1:6380"` for localhost only, or `"0.0.0.0:6380"` for all interfaces).
    pub bind_addr: String,
    /// Per-config salt (`hex`) used when hashing the operator's control unlock PIN.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pin_salt_hex: String,
    /// Salted `SHA-256` digest (`hex`) of the operator's control unlock PIN (`None` = no PIN set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_sha256_hex: Option<String>,
}

impl Default for WebSecurityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_addr: format!("0.0.0.0:{DEFAULT_WEB_PORT}"),
            pin_salt_hex: String::new(),
            pin_sha256_hex: None,
        }
    }
}

impl WebSecurityConfig {
    pub fn redacted_for_export(&self) -> Self {
        let mut clone = self.clone();
        clone.pin_sha256_hex = None;
        clone.pin_salt_hex = String::new();
        clone
    }

    pub fn has_pin(&self) -> bool {
        self.pin_sha256_hex
            .as_ref()
            .is_some_and(|h| !h.trim().is_empty())
    }

    pub fn clear_pin(&mut self) {
        self.pin_sha256_hex = None;
    }

    pub fn reset_default_pin(&mut self) {
        self.set_pin(DEFAULT_WEB_PIN);
    }

    pub fn is_using_default_pin(&self) -> bool {
        self.has_pin() && self.matches_exact(DEFAULT_WEB_PIN)
    }

    pub fn host_and_port(&self) -> (String, u16) {
        let trimmed = self.bind_addr.trim();
        if let Some((h, p_str)) = trimmed.rsplit_once(':') {
            if let Ok(port) = p_str.trim().parse::<u16>() {
                let host = h.trim();
                return (
                    if host.is_empty() {
                        "127.0.0.1".to_string()
                    } else {
                        host.to_string()
                    },
                    port,
                );
            }
        }
        (
            if trimmed.is_empty() {
                "127.0.0.1".to_string()
            } else {
                trimmed.to_string()
            },
            DEFAULT_WEB_PORT,
        )
    }

    pub fn set_host_and_port(&mut self, host: &str, port: u16) {
        let clean_host = host.trim();
        let h = if clean_host.is_empty() {
            "127.0.0.1"
        } else {
            clean_host
        };
        self.bind_addr = format!("{h}:{}", port.max(1));
    }

    pub fn is_all_interfaces(&self) -> bool {
        let (h, _) = self.host_and_port();
        matches!(h.as_str(), "0.0.0.0" | "::" | "[::]")
    }

    pub fn is_localhost(&self) -> bool {
        let (h, _) = self.host_and_port();
        h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost") || h == "::1" || h == "[::1]"
    }

    pub fn set_pin(&mut self, plaintext_pin: &str) {
        use sha2::{Digest, Sha256};
        let trimmed = plaintext_pin.trim();
        if trimmed.is_empty() {
            self.pin_sha256_hex = None;
            return;
        }
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(42);
        let mut salt_hasher = Sha256::new();
        salt_hasher.update(b"cal5700-pin-salt:");
        salt_hasher.update(nanos.to_le_bytes());
        let salt = hex::encode(&salt_hasher.finalize()[..16]);
        self.pin_salt_hex = salt;
        self.pin_sha256_hex = Some(self.compute_digest(trimmed));
    }

    fn matches_exact(&self, candidate: &str) -> bool {
        let Some(ref expected) = self.pin_sha256_hex else {
            return true;
        };
        let actual = self.compute_digest(candidate.trim());
        if actual.len() != expected.len() {
            return false;
        }
        let mut diff = 0u8;
        for (&a, &b) in actual.as_bytes().iter().zip(expected.as_bytes().iter()) {
            diff |= a ^ b;
        }
        diff == 0
    }

    pub fn verify_pin(&self, candidate: &str) -> bool {
        if !self.has_pin() {
            return true;
        }
        let trimmed = candidate.trim();
        if self.matches_exact(trimmed) {
            return true;
        }
        // Accept leading-zero 4-digit equivalent `"0901"` when PIN is `"901"`
        if trimmed == "0901" && self.matches_exact(DEFAULT_WEB_PIN) {
            return true;
        }
        false
    }

    pub fn session_token(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"cal5700-web-session-v1:");
        h.update(self.pin_salt_hex.as_bytes());
        if let Some(ref ph) = self.pin_sha256_hex {
            h.update(b":");
            h.update(ph.as_bytes());
        }
        hex::encode(&h.finalize()[..24])
    }

    fn compute_digest(&self, pin: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"cal5700-pin-v1:");
        h.update(self.pin_salt_hex.as_bytes());
        h.update(b":");
        h.update(pin.as_bytes());
        hex::encode(h.finalize())
    }
}

/// Sanitizes and RFC-4180-escapes a text cell for CSV/DSV export:
/// - Strips ASCII control characters (except `\n` and `\r` which are preserved inside RFC-4180 quotes).
/// - Neutralizes spreadsheet formula injection by prefixing any text cell starting with
///   `=`, `+`, `-`, or `@` with a leading apostrophe (`'`).
/// - Leaves true numeric columns untouched (callers should only pass text columns here).
pub fn csv_escape_text_cell(s: &str, sep: char) -> String {
    let cleaned: String = s
        .chars()
        .filter(|&c| c == '\n' || c == '\r' || (!c.is_control() && c != '\u{FFFD}'))
        .collect();
    let defended = if cleaned.starts_with(['=', '+', '-', '@']) {
        format!("'{cleaned}")
    } else {
        cleaned
    };
    if defended.contains(sep)
        || defended.contains('"')
        || defended.contains('\n')
        || defended.contains('\r')
    {
        format!("\"{}\"", defended.replace('"', "\"\""))
    } else {
        defended
    }
}

/// Convenience wrapper for comma-delimited CSV text cells.
pub fn csv_escape_text(s: &str) -> String {
    csv_escape_text_cell(s, ',')
}

#[cfg(test)]
mod burst_stats_tests {
    use super::*;

    #[test]
    fn sample_burst_stats_detects_single_outlier_at_n_le_8_without_masking() {
        // Under classical `|x - mean| > 2.5 * s`, Cauchy-Schwarz caps max Z at `(n-1)/sqrt(n) = 2.475`
        // for `n = 8`, masking every single-sample spike regardless of amplitude. Hampel/MAD catches it.
        let readings = vec![
            10.000_000_1,
            10.000_000_0,
            9.999_999_9,
            10.000_000_1,
            10.000_000_0,
            10.000_085_0, // +8.5 ppm single-reading glitch at N = 8
            10.000_000_0,
            9.999_999_9,
        ];
        let stats = SampleBurstStats::compute(10.0, readings);
        assert_eq!(stats.outlier_indices, vec![5]);
        assert!(stats.trimmed_mean_ppm.abs() < 0.02);
        assert!(stats.mean_ppm > 1.0);
    }

    #[test]
    fn sample_burst_stats_student_t_rejects_stationary_noise_and_flags_real_settling_ramp() {
        // Stationary alternating noise (`slope ≈ 0`) must NOT trigger `is_trending`
        let stationary = vec![
            10.000_001_0,
            9.999_999_0,
            10.000_000_8,
            9.999_999_2,
            10.000_001_1,
            9.999_998_9,
            10.000_000_9,
            9.999_999_1,
        ];
        let st = SampleBurstStats::compute(10.0, stationary);
        assert!(!st.is_trending);
        assert!(st.expanded_u_k2_ppm > st.sem_ppm * 2.2);

        // Monotonic thermal settling ramp (+0.25 ppm/read across 8 reads) MUST trigger `is_trending`
        let ramping: Vec<f64> = (0..8)
            .map(|i| 10.0 * (1.0 + (i as f64) * 0.25e-6))
            .collect();
        let tr = SampleBurstStats::compute(10.0, ramping);
        assert!(tr.is_trending);
        assert!((tr.slope_ppm_per_read - 0.25).abs() < 1e-4);

        // Zero-nominal 4W short (`0.0 Ohm`) still computes micro-unit stats cleanly
        let zero_short = vec![1.0e-7, 1.1e-7, 0.9e-7, 1.0e-7, 1.0e-7, 4.5e-6];
        let zs = SampleBurstStats::compute(0.0, zero_short);
        assert_eq!(zs.outlier_indices, vec![5]);
    }

    #[test]
    fn sample_burst_stats_handles_one_million_samples_with_decimation() {
        let n_total = 1_000_000usize;
        let discard = 10_000usize;
        let mut rdgs = Vec::with_capacity(n_total);
        for i in 0..n_total {
            let ppm = if i % 2 == 0 { 1.5 } else { 2.5 };
            rdgs.push(10.0 * (1.0 + ppm * 1e-6));
        }
        let st = SampleBurstStats::compute_with_discard(10.0, rdgs, discard, Some(2.15));
        assert_eq!(st.total_kept_count, n_total - discard);
        assert_eq!(st.total_discarded_count, discard);
        assert_eq!(st.readings.len(), MAX_STORED_BURST_SAMPLES);
        assert_eq!(st.errors_ppm.len(), MAX_STORED_BURST_SAMPLES);
        assert_eq!(st.discarded_readings.len(), MAX_STORED_BURST_SAMPLES);
        assert!((st.mean_ppm - 2.0).abs() < 1e-6);
        assert!((st.median_ppm - 2.0).abs() < 1e-6);
        assert!((st.stdev_ppm - 0.5).abs() < 1e-3);
        assert!(st.sem_ppm < 0.001);
        assert!((st.full_meas_uncert_ppm.unwrap() - 2.15).abs() < 0.01);
    }

    #[test]
    fn units_basis_names_what_the_ppm_values_are_relative_to() {
        let readings = vec![10.000_01, 10.000_02, 10.000_03];

        let at_nominal = SampleBurstStats::compute_with_scale(10.0, Some(5.0), readings.clone());
        assert_eq!(at_nominal.units_basis(), UnitsBasis::RelativeToNominal);
        // A non-zero nominal ignores any zero-reference scale: deviations are relative to 10 V.
        assert!((at_nominal.errors_ppm[0] - 1.0).abs() < 1e-6);

        let at_zero = SampleBurstStats::compute_with_scale(0.0, Some(2.0), vec![1e-6, 2e-6]);
        assert_eq!(
            at_zero.units_basis(),
            UnitsBasis::RelativeToZeroReferenceScale
        );
        // 1 uV against a 2 V scale is 0.5 ppm.
        assert!((at_zero.errors_ppm[0] - 0.5).abs() < 1e-9);

        let no_scale = SampleBurstStats::compute_with_scale(0.0, None, vec![1e-6, 2e-6]);
        assert_eq!(no_scale.units_basis(), UnitsBasis::NotComputed);
        assert!(no_scale.errors_ppm.iter().all(|&e| e == 0.0));
        assert_eq!(no_scale.mean_ppm, 0.0);

        let bad_scale = SampleBurstStats::compute_with_scale(0.0, Some(f64::NAN), vec![1e-6]);
        assert_eq!(bad_scale.units_basis(), UnitsBasis::NotComputed);

        let json = serde_json::to_string(&UnitsBasis::RelativeToZeroReferenceScale).unwrap();
        assert_eq!(json, "\"relative_to_zero_reference_scale\"");
    }

    #[test]
    fn verdict_and_type_a_uncertainty_use_consistent_outlier_free_sample_set_and_catch_sub_2ppm_glitches(
    ) {
        // 7 clean readings near 0.0 ppm + 1 glitch of +1.0 ppm (below the old 2.0 ppm floor).
        let readings = vec![
            10.000_000_1,
            10.000_000_0,
            9.999_999_9,
            10.000_000_1,
            10.000_000_0,
            10.000_010_0, // +1.0 ppm glitch on a ~0.01 ppm noise floor
            10.000_000_0,
            9.999_999_9,
        ];
        let stats = SampleBurstStats::compute_with_discard(10.0, readings, 0, Some(0.5));
        assert_eq!(stats.outlier_indices, vec![5]);
        assert_eq!(stats.effective_kept_count(), 8);
        assert_eq!(stats.effective_clean_count(), 7);
        assert!((stats.effective_mean_ppm() - stats.trimmed_mean_ppm).abs() < 1e-12);
        assert!(stats.effective_mean_ppm().abs() < 0.02);
        assert!(stats.conformance_sample_set_label().contains("7/8"));

        // Verify Type A uncertainty uses n_clean = 7, not n_kept = 8:
        let u_b = 0.5_f64 / 2.0;
        let u_a = stats.outlier_free_stdev_ppm / (7.0_f64).sqrt();
        let u_c = u_b.hypot(u_a);
        let nu_eff = u_c.powi(4) / (u_a.powi(4) / 6.0);
        let expected_u = student_t_crit_95(nu_eff).max(2.0) * u_c;
        assert!((stats.full_meas_uncert_ppm.unwrap() - expected_u).abs() < 1e-9);
    }

    #[test]
    fn csv_escape_text_cell_protects_formula_prefixes_and_strips_control_chars() {
        assert_eq!(csv_escape_text("=SUM(A1:A2)"), "'=SUM(A1:A2)");
        assert_eq!(csv_escape_text("+cmd|' /C calc'!A0"), "'+cmd|' /C calc'!A0");
        assert_eq!(csv_escape_text("-1+1"), "'-1+1");
        assert_eq!(csv_escape_text("@SUM(1,2)"), "\"'@SUM(1,2)\"");
        assert_eq!(csv_escape_text("normal text"), "normal text");
        assert_eq!(csv_escape_text("HP\x003458A\x07\u{FFFD}\x7f"), "HP3458A");
        assert_eq!(csv_escape_text("line1\nline2"), "\"line1\nline2\"");
    }

    #[test]
    fn exact_student_t_and_chi2_quantiles_match_jcgm_and_fractional_dof_references() {
        // Fractional DOF references (Welch-Satterthwaite)
        let frac_95 = [(1.5, 6.016_663), (2.5, 3.574_655), (3.5, 2.940_089)];
        for (df, expected) in frac_95 {
            let got = student_t_crit_95(df);
            assert!(
                got >= expected * (1.0 - 1.0e-5) && (got - expected).abs() / expected < 5.0e-4,
                "t95({df}) = {got}, expected {expected}"
            );
        }
        let frac_99 = [(1.5, 17.820_31), (2.5, 7.163_73)];
        for (df, expected) in frac_99 {
            let got = student_t_crit_99(df);
            assert!(
                got >= expected * (1.0 - 1.0e-5) && (got - expected).abs() / expected < 5.0e-4,
                "t99({df}) = {got}, expected {expected}"
            );
        }
        // JCGM 100:2008 Table G.2 integer DOF references
        let table_g2 = [
            (1.0, 12.706_20),
            (11.0, 2.200_99),
            (12.0, 2.178_81),
            (16.0, 2.119_91),
            (26.0, 2.055_53),
            (30.0, 2.042_27),
            (51.0, 2.007_58),
            (121.0, 1.979_76),
            (500.0, 1.964_72),
        ];
        for (df, expected) in table_g2 {
            let got = student_t_crit_95(df);
            assert!(
                got >= expected * (1.0 - 1.0e-5) && (got - expected).abs() / expected < 5.0e-4,
                "t95({df}) = {got}, expected {expected}"
            );
        }
        // Exact chi-squared quantiles at small DOF
        let c1_lo = chi2_quantile(1.0, 0.025);
        let c1_hi = chi2_quantile(1.0, 0.975);
        assert!((c1_lo - 0.000_982_069).abs() < 1.0e-6, "got {c1_lo}");
        assert!((c1_hi - 5.023_886).abs() < 1.0e-4, "got {c1_hi}");
    }
}
