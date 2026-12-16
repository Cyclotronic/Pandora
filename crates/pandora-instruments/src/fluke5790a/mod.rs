//! Verified IEEE-488.2 / SCPI driver for the Fluke 5790A AC Measurement Standard.
//!
//! Strictly implements verified syntax from the Fluke 5790A Remote Programmer's Guide (`PN 893375`)
//! and Operator's Manual (`PN 893284`):
//! - `*IDN?` (5 fields: `FLUKE,5790A,<serial>,<main_fw>,<inguard_fw>`, `IAD` — must be last in message)
//! - `*OPT?` (`WBND` or `0`, `IAD` — must be last in message)
//! - `INPUT <INPUT1|INPUT2|SHUNT|WBND>`
//! - `RANGE <value> V` (locks covering range among 13 ranges `2.2 mV..1000 V`) / `RANGE AUTO`
//! - `DFILT <OFF|FAST|MEDIUM|SLOW>`, `HIRES <ON|OFF>`, `EXTRIG <ON|OFF>`
//! - `EXTGUARD <ON|OFF>` (with mandatory `EXTGUARD OFF; EXTGUARD ON` refresh after switching into
//!   `700 V` or `1000 V` ranges per Operator's Manual p. 4-11)
//! - `MEAS?` / `TRIG; *WAI; VAL?` -> `<volts>,<freq_hz>,<status_0_to_7>` (`0` = valid settled)
//! - `UNCERT?` -> `<uncert_ppm>,PPM,<cal_intv_days>`
//! - `ERR?` -> `<code>,"<message>"` (`0,"No Error"` when empty)

use crate::{HardwareStateCertainty, TransportError};
use chrono::{DateTime, Utc};
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use thiserror::Error;

/// Offline reference text for this family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Fluke 5790A",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Fluke5790AError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Fluke 5790A error {code}: {msg}")]
    Fault { code: u16, msg: String },
    #[error("Fluke 5790A value underrange (status 5, LLLLLLLL) at {volts:.3e} V on {range_label} range: input is below the 5790A 600 µV thermal RMS range floor")]
    Underrange {
        volts: f64,
        range_v: f64,
        range_label: String,
    },
    #[error("Fluke 5790A parse/measurement error: {0}")]
    Parse(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ALiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub model: String,
    pub serial: String,
    pub main_fw: String,
    pub inguard_fw: String,
    pub has_wbnd: bool,
    pub active_input: String,
    pub active_range_v: f64,
    pub range_locked: bool,
    pub ext_guard: bool,
    pub filter_mode: String,
    pub hires: bool,
    pub extrig: bool,
    pub isr: u16,
    pub latest_volts: f64,
    pub latest_freq_hz: f64,
    pub status_code: u8,
    #[serde(default)]
    pub live_uncert_ppm: Option<f64>,
}

impl Fluke5790ALiveState {
    /// Formats main + inguard firmware cleanly (`"1.7+1.2"` when both are present, or `"1.7"`),
    /// handling both 4-field (`1.7+1.2`) and 5-field (`1.7,1.2`) `*IDN?` instrument replies.
    pub fn firmware_display(&self) -> String {
        let m = self.main_fw.trim();
        let i = self.inguard_fw.trim();
        if i.is_empty() {
            m.to_string()
        } else if m.is_empty() {
            i.to_string()
        } else {
            format!("{m}+{i}")
        }
    }
}

/// Supported Fluke 5790 AC Measurement Standard hardware models.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5790Model {
    #[default]
    Fluke5790A,
    Fluke5790B,
}

impl Fluke5790Model {
    pub const ALL: [Self; 2] = [Self::Fluke5790A, Self::Fluke5790B];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fluke5790A => "5790A",
            Self::Fluke5790B => "5790B",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Fluke5790A => "Fluke 5790A",
            Self::Fluke5790B => "Fluke 5790B",
        }
    }

    pub fn from_idn_model(model: &str) -> Self {
        if model.to_ascii_uppercase().contains("5790B") {
            Self::Fluke5790B
        } else {
            Self::Fluke5790A
        }
    }
}

impl std::fmt::Display for Fluke5790Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.display_name())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ASelfTestResult {
    pub model: String,
    pub serial: String,
    pub tst_code: i32,
    pub diag_ran: bool,
    pub elapsed_secs: f64,
    pub faults: Vec<(u16, String)>,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ACalReport {
    pub model: String,
    pub serial: String,
    pub cal_date: String,
    pub report_text: String,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ADcZeroResult {
    pub model: String,
    pub serial: String,
    pub elapsed_secs: f64,
    pub faults: Vec<(u16, String)>,
    pub passed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fluke5790AInput {
    Input1,
    Input2,
    Shunt,
    Wbnd,
}

impl Fluke5790AInput {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Input1 => "INPUT1",
            Self::Input2 => "INPUT2",
            Self::Shunt => "SHUNT",
            Self::Wbnd => "WBND",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Fluke5790AReading {
    pub volts: f64,
    pub freq_hz: f64,
    pub status: u8,
    pub uncert_ppm: Option<f64>,
}

/// Minimum measurable input floor on the Fluke 5790A lowest `2.2 mV` thermal RMS range (`600 µV`).
/// Inputs `< 600 µV` (such as `0 V` zero checks) return `status == 5` (`LLLLLLLL` Value Underrange).
pub const FLUKE_5790A_MIN_MEASURABLE_V: f64 = 600e-6;

pub const FLUKE_5790A_RANGES_V: [f64; 13] = [
    0.0022, 0.007, 0.022, 0.07, 0.22, 0.7, 2.2, 7.0, 22.0, 70.0, 220.0, 700.0, 1000.0,
];

/// All 13 physical Fluke 5790A full-scale voltage ranges (`2.2 mV` through `1000 V`).
pub const FLUKE_5790A_VOLTAGE_RANGES_V: &[(f64, &str)] = &[
    (0.0022, "2.2 mV"),
    (0.007, "7 mV"),
    (0.022, "22 mV"),
    (0.07, "70 mV"),
    (0.22, "220 mV"),
    (0.7, "700 mV"),
    (2.2, "2.2 V"),
    (7.0, "7 V"),
    (22.0, "22 V"),
    (70.0, "70 V"),
    (220.0, "220 V"),
    (700.0, "700 V"),
    (1000.0, "1000 V"),
];

pub const FLUKE_5790A_RANGE_LABELS: &[(f64, &str)] = FLUKE_5790A_VOLTAGE_RANGES_V;

/// Snaps `|volts|` upward to the smallest covering physical Fluke 5790A range in
/// [`FLUKE_5790A_VOLTAGE_RANGES_V`] (`2.2 mV` .. `700 V`, or `1000.0` if `> 700.0`).
pub fn covering_5790a_range(volts: f64) -> f64 {
    let abs_v = volts.abs();
    for &(r, _) in FLUKE_5790A_VOLTAGE_RANGES_V {
        if abs_v <= r * (1.0 + 1e-9) {
            return r;
        }
    }
    1000.0
}

/// Formats a Fluke 5790A full-scale range voltage into clean metrology notation (`"2.2 mV"` .. `"1000 V"`).
pub fn format_5790a_range_label(range_v: f64) -> String {
    let abs_r = range_v.abs();
    for &(nom, lbl) in FLUKE_5790A_RANGE_LABELS {
        if (abs_r - nom).abs() <= nom * 0.02 {
            return lbl.to_string();
        }
    }
    if abs_r < 1.0 {
        format!(
            "{} mV",
            crate::units::format_trimmed_value(abs_r * 1000.0, 3)
        )
    } else {
        format!("{} V", crate::units::format_trimmed_value(abs_r, 3))
    }
}

/// Selects the covering Fluke 5790A range (`2.2 mV` through `1000 V`) for a nominal voltage.
pub fn covering_5790a_range_v(nominal_volts: f64, input: Fluke5790AInput) -> f64 {
    let abs_v = nominal_volts.abs();
    let max_allowed = match input {
        Fluke5790AInput::Shunt => 0.7,
        Fluke5790AInput::Wbnd => 7.0,
        Fluke5790AInput::Input1 | Fluke5790AInput::Input2 => 1000.0,
    };
    for &r in &FLUKE_5790A_RANGES_V {
        if r <= max_allowed + 1e-9 && abs_v <= r * 1.01 {
            return r;
        }
    }
    max_allowed
}

/// Canonical Fluke A40B Precision Current Shunt nominal resistances (Ohms) by full-scale current,
/// producing ~0.4 V..0.8 V nominal shunt voltage (`V = I * R`) for the 5790A `INPUT1`/`SHUNT` input.
pub fn default_a40b_shunt_ohms_for_current(amps: f64) -> f64 {
    let a = amps.abs();
    if a <= 250e-6 {
        1000.0
    } else if a <= 2.5e-3 {
        100.0
    } else if a <= 25e-3 {
        10.0
    } else if a <= 250e-3 {
        1.0
    } else if a <= 1.2 {
        0.5
    } else if a <= 2.5 {
        0.2
    } else if a <= 5.5 {
        0.1
    } else {
        0.04
    }
}

pub struct Fluke5790ADriver {
    link: Box<dyn GpibSession>,
    pub live_state: Option<Fluke5790ALiveState>,
    io_timeout: Duration,
    last_commanded_nominal_v: Option<f64>,
}

impl Fluke5790ADriver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: None,
            io_timeout: Duration::from_secs(10),
            last_commanded_nominal_v: None,
        }
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(3));
        self
    }

    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_secs(3));
    }

    fn is_simulated_endpoint(&self) -> bool {
        matches!(
            self.link.endpoint(),
            pandora_transport::EndpointConfig::Simulated { .. }
        )
    }

    pub fn mark_state_unknown(&mut self, reason: impl Into<String>) {
        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::Unknown {
                reason: reason.into(),
            };
        }
    }

    pub fn identify(&mut self) -> Result<Fluke5790ALiveState, Fluke5790AError> {
        let is_sim = self.is_simulated_endpoint();
        let _ = self.link.clear();
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }
        let t = self.io_timeout.max(Duration::from_secs(4));
        // `*IDN?` and `*OPT?` return Indefinite ASCII (`IAD`) and MUST each be sent as the sole query in a message.
        let idn = self.link.query("*IDN?", t)?;
        let mut parts = idn.split(',');
        let _mfg = parts.next().unwrap_or("").trim();
        let model = parts.next().unwrap_or("5790A").trim();
        let serial = parts.next().unwrap_or("").trim();
        let fw_field_4 = parts.next().unwrap_or("").trim();
        let fw_field_5 = parts.next().unwrap_or("").trim();
        let (fw1, fw2) = if fw_field_5.is_empty() {
            if let Some((m, ig)) = fw_field_4.split_once('+') {
                (m.trim(), ig.trim())
            } else {
                (fw_field_4, "")
            }
        } else {
            (fw_field_4, fw_field_5)
        };

        let opt = self.link.query("*OPT?", t).unwrap_or_default();
        let has_wbnd = opt.to_ascii_uppercase().contains("WBND");

        self.link.write("*CLS; EXTRIG ON", t)?;

        let mut active_inp = "INPUT2".to_string();
        if let Ok(inp) = self.link.query("INPUT?", t) {
            let trimmed = inp.trim();
            if !trimmed.is_empty() {
                active_inp = trimmed.to_string();
            }
        }
        // Protect the 5790A thermal element on connect: ensure an 1000V-capable input is selected
        // if currently on SHUNT/WBND, and lock onto RANGE 1000 before any source is energized.
        if active_inp.eq_ignore_ascii_case("SHUNT") || active_inp.eq_ignore_ascii_case("WBND") {
            let _ = self.link.write("INPUT INPUT2; RANGE 1000", t);
            active_inp = "INPUT2".to_string();
        } else {
            let _ = self.link.write("RANGE 1000", t);
        }

        let isr = self
            .link
            .query("ISR?", t)
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .unwrap_or(0);

        let mut st = Fluke5790ALiveState {
            state_certainty: HardwareStateCertainty::Verified,
            updated_at: Utc::now(),
            model: if model.is_empty() {
                "5790A".to_string()
            } else {
                model.to_string()
            },
            serial: serial.to_string(),
            main_fw: fw1.to_string(),
            inguard_fw: fw2.to_string(),
            has_wbnd,
            active_input: active_inp,
            active_range_v: 1000.0,
            range_locked: true,
            ext_guard: false,
            filter_mode: "MEDIUM".to_string(),
            hires: false,
            extrig: true,
            isr,
            latest_volts: 0.0,
            latest_freq_hz: 0.0,
            status_code: 0,
            live_uncert_ppm: None,
        };

        if let Ok(rng) = self.link.query("RANGE?", t) {
            let fields: Vec<&str> = rng.split(',').map(str::trim).collect();
            if let Some(first) = fields.first().and_then(|v| v.parse::<f64>().ok()) {
                st.active_range_v = first;
            }
            if let Some(last) = fields.last().and_then(|v| v.parse::<i32>().ok()) {
                st.range_locked = last == 0;
            }
        }
        if let Ok(eg) = self.link.query("EXTGUARD?", t) {
            st.ext_guard = eg.trim() == "1" || eg.trim().eq_ignore_ascii_case("ON");
        }
        if let Ok(df) = self.link.query("DFILT?", t) {
            if let Some(mode) = df.split(',').next() {
                let m = mode.trim();
                if !m.is_empty() {
                    st.filter_mode = m.to_string();
                }
            }
        }

        if let Ok(hr) = self.link.query("HIRES?", t) {
            st.hires = hr.trim() == "1" || hr.trim().eq_ignore_ascii_case("ON");
        }

        self.live_state = Some(st.clone());
        Ok(st)
    }

    /// Unconditionally clears the GPIB interface/device (`clear()`), clears status (`*CLS`),
    /// selects a safe `1000 V`-capable input (`INPUT1` or `INPUT2`, never `SHUNT`/`WBND`),
    /// locks `RANGE 1000` with `EXTGUARD OFF`, drains all queued FIFO errors, and verifies
    /// `RANGE?` best-effort so the thermal RMS sensor is protected even after a hung `MEAS?`.
    pub fn force_reset_and_park_1000v(
        &mut self,
        preferred_input: Fluke5790AInput,
    ) -> Result<Fluke5790ALiveState, Fluke5790AError> {
        let is_sim = self.is_simulated_endpoint();
        let _ = self.link.clear();
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }

        let safe_inp = if preferred_input == Fluke5790AInput::Input1
            || self
                .live_state
                .as_ref()
                .is_some_and(|s| s.active_input.eq_ignore_ascii_case("INPUT1"))
        {
            Fluke5790AInput::Input1
        } else {
            Fluke5790AInput::Input2
        };

        self.link.write("*CLS; EXTRIG ON", Duration::from_secs(4))?;
        self.link.write(
            &format!("INPUT {}; RANGE 1000; EXTGUARD OFF", safe_inp.as_str()),
            Duration::from_secs(5),
        )?;
        let _ = self.drain_errors();

        let mut verified_range_v = 1000.0;
        let mut verified_locked = true;
        if let Ok(rng) = self.link.query("RANGE?", Duration::from_secs(3)) {
            let fields: Vec<&str> = rng.split(',').map(str::trim).collect();
            if let Some(first) = fields.first().and_then(|v| v.parse::<f64>().ok()) {
                if first.is_finite() && (first - 1000.0).abs() <= 50.0 {
                    verified_range_v = first;
                }
            }
            if let Some(last) = fields.last().and_then(|v| v.parse::<i32>().ok()) {
                verified_locked = last == 0;
            }
        }

        let st = match self.live_state.take() {
            Some(mut prev) => {
                prev.active_input = safe_inp.as_str().to_string();
                prev.active_range_v = verified_range_v;
                prev.range_locked = verified_locked;
                prev.ext_guard = false;
                prev.extrig = true;
                prev.state_certainty = HardwareStateCertainty::Verified;
                prev.updated_at = Utc::now();
                prev
            }
            None => Fluke5790ALiveState {
                state_certainty: HardwareStateCertainty::Verified,
                updated_at: Utc::now(),
                model: "5790A".to_string(),
                serial: String::new(),
                main_fw: String::new(),
                inguard_fw: String::new(),
                has_wbnd: false,
                active_input: safe_inp.as_str().to_string(),
                active_range_v: verified_range_v,
                range_locked: verified_locked,
                ext_guard: false,
                filter_mode: "MEDIUM".to_string(),
                hires: false,
                extrig: true,
                isr: 0,
                latest_volts: 0.0,
                latest_freq_hz: 0.0,
                status_code: 0,
                live_uncert_ppm: None,
            },
        };

        self.live_state = Some(st.clone());
        Ok(st)
    }

    /// Parks the Fluke 5790A onto its locked `1000 V` range (`RANGE 1000`) to protect the
    /// thermal RMS sensor before and after automated measurement sequences.
    pub fn park_safe_1000v(
        &mut self,
        preferred_input: Fluke5790AInput,
    ) -> Result<(), Fluke5790AError> {
        self.force_reset_and_park_1000v(preferred_input).map(|_| ())
    }

    /// Configures the Fluke 5790A for either DC (`freq_hz == 0.0`) or AC (`freq_hz > 0.0`)
    /// measurement with explicit digital filter response (`OFF|FAST|MEDIUM|SLOW|AUTO`),
    /// filter restart threshold (`FINE|MEDIUM|COARSE`, 2-parameter `DFILT <mode>,<restart>` per
    /// Remote Programmer's Guide p. 19), display resolution (`HIRES ON|OFF`), and optional
    /// range override in safe hardware order.
    #[allow(clippy::too_many_arguments)]
    pub fn configure_measurement_with_options(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        freq_hz: f64,
        range_override_v: Option<f64>,
        ext_guard: bool,
        hires: bool,
        filter_mode: &str,
        filter_restart: &str,
    ) -> Result<f64, Fluke5790AError> {
        if !nominal_volts.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(Fluke5790AError::Parse(format!(
                "Invalid 5790A measurement parameters: nominal_volts={nominal_volts}, freq_hz={freq_hz}"
            )));
        }
        if input == Fluke5790AInput::Wbnd && freq_hz == 0.0 {
            return Err(Fluke5790AError::Parse(
                "Fluke 5790A WBND input is AC-only (10 Hz..30 MHz) and cannot measure DC (0 Hz)"
                    .to_string(),
            ));
        }
        let (max_allowed, max_input_ceiling) = match input {
            Fluke5790AInput::Shunt => (0.70, 0.70 * (1.0 + 1e-9)),
            Fluke5790AInput::Wbnd => (7.0, 7.0 * (1.0 + 1e-9)),
            Fluke5790AInput::Input1 | Fluke5790AInput::Input2 => (1000.0, 1000.0 * (1.0 + 1e-9)),
        };
        if nominal_volts.abs() > max_input_ceiling {
            return Err(Fluke5790AError::Parse(format!(
                "Nominal voltage {nominal_volts} V exceeds Fluke 5790A {} input limit ({max_allowed} V)",
                input.as_str()
            )));
        }

        // Anti-overload protection: NEVER allow `range_override_v` to lock a 5790A range smaller
        // than `nominal_volts.abs()`. If `ovr < nominal_volts.abs() * 0.99`, clamp upward to
        // `covering_5790a_range(nominal_volts.abs())` so the thermal RMS sensor cannot be overloaded.
        let min_safe_r = covering_5790a_range(nominal_volts.abs());
        let best_r = if let Some(ovr) = range_override_v.filter(|v| v.is_finite() && *v > 0.0) {
            if ovr.abs() > max_input_ceiling {
                return Err(Fluke5790AError::Parse(format!(
                    "Range override {ovr} V exceeds Fluke 5790A {} input limit ({max_allowed} V)",
                    input.as_str()
                )));
            }
            if ovr < nominal_volts.abs() * 0.99 {
                min_safe_r
            } else {
                let snapped = covering_5790a_range(ovr);
                if snapped < nominal_volts.abs() * 0.99 {
                    min_safe_r
                } else {
                    snapped
                }
            }
        } else {
            min_safe_r
        };

        let mode_up = filter_mode.trim().to_ascii_uppercase();
        let dfilt = match mode_up.as_str() {
            "OFF" => "OFF",
            "FAST" => "FAST",
            "MEDIUM" => "MEDIUM",
            "SLOW" => "SLOW",
            _ => {
                if freq_hz == 0.0 {
                    "MEDIUM"
                } else if freq_hz < 40.0 {
                    "SLOW"
                } else if freq_hz > 1000.0 {
                    "FAST"
                } else {
                    "MEDIUM"
                }
            }
        };

        let restart_up = filter_restart.trim().to_ascii_uppercase();
        let restart = match restart_up.as_str() {
            "FINE" => "FINE",
            "MEDIUM" | "" => "MEDIUM",
            "COARSE" => "COARSE",
            _ => "MEDIUM",
        };

        self.last_commanded_nominal_v = Some(nominal_volts.abs());

        let prev_range_v = self.live_state.as_ref().map(|s| s.active_range_v);
        let crossed_from_le_220v_into_hv =
            best_r >= 700.0 * 0.98 && prev_range_v.map(|pr| pr <= 220.0 * 1.02).unwrap_or(true);

        // Skip redundant RANGE/DFILT/EXTGUARD bus re-writes when staying on the exact same
        // verified input, range, filter, HIRES, and guard settings across adjacent frequencies.
        let already_configured = self.live_state.as_ref().is_some_and(|st| {
            matches!(st.state_certainty, HardwareStateCertainty::Verified)
                && st.range_locked
                && st.active_input.eq_ignore_ascii_case(input.as_str())
                && (st.active_range_v - best_r).abs() <= best_r * 1e-6
                && st.ext_guard == ext_guard
                && st.filter_mode.eq_ignore_ascii_case(dfilt)
                && st.hires == hires
                && st.extrig
        });
        if already_configured && !crossed_from_le_220v_into_hv {
            return Ok(best_r);
        }

        let t = self.io_timeout.max(Duration::from_secs(4));
        self.link
            .write(&format!("INPUT {}; RANGE {best_r:.6} V", input.as_str()), t)?;
        self.link.write(
            &format!(
                "DFILT {dfilt},{restart}; HIRES {}; EXTRIG ON",
                if hires { "ON" } else { "OFF" }
            ),
            t,
        )?;
        // Honor Fluke 5790A Operators Manual p. 4-11 `EXTGUARD` range-transition rule:
        // when `ext_guard` is `true` and the locked range transitions from `<= 220.0 V` up into
        // `700.0 V` or `1000.0 V`, refresh `EXTGUARD OFF` followed by `EXTGUARD ON`!
        if ext_guard {
            if crossed_from_le_220v_into_hv {
                self.link.write("EXTGUARD OFF; EXTGUARD ON", t)?;
            } else {
                self.link.write("EXTGUARD ON", t)?;
            }
        } else {
            self.link.write("EXTGUARD OFF", t)?;
        }
        self.check_errors()?;

        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::Verified;
            st.active_input = input.as_str().to_string();
            st.active_range_v = best_r;
            st.range_locked = true;
            st.ext_guard = ext_guard;
            st.filter_mode = dfilt.to_string();
            st.hires = hires;
            st.extrig = true;
            st.updated_at = Utc::now();
        }
        Ok(best_r)
    }

    /// Configures the Fluke 5790A for either DC (`freq_hz == 0.0`) or AC (`freq_hz > 0.0`)
    /// measurement with optional explicit range override, strictly in safe hardware order.
    pub fn configure_measurement_with_range(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        freq_hz: f64,
        range_override_v: Option<f64>,
        ext_guard: bool,
        hires: bool,
    ) -> Result<f64, Fluke5790AError> {
        self.configure_measurement_with_options(
            input,
            nominal_volts,
            freq_hz,
            range_override_v,
            ext_guard,
            hires,
            "AUTO",
            "MEDIUM",
        )
    }

    /// Convenience wrapper configuring the Fluke 5790A for DC voltage measurement (`freq_hz = 0.0`,
    /// `DFILT MEDIUM`, `INPUT1` or `INPUT2`) with optional explicit range override.
    pub fn configure_dc_measurement(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        range_override_v: Option<f64>,
        ext_guard: bool,
        hires: bool,
    ) -> Result<f64, Fluke5790AError> {
        self.configure_measurement_with_range(
            input,
            nominal_volts,
            0.0,
            range_override_v,
            ext_guard,
            hires,
        )
    }

    /// Configures the Fluke 5790A for AC measurement using automatic covering range selection.
    pub fn configure_ac_measurement(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        freq_hz: f64,
        ext_guard: bool,
        hires: bool,
    ) -> Result<f64, Fluke5790AError> {
        self.configure_measurement_with_range(input, nominal_volts, freq_hz, None, ext_guard, hires)
    }

    /// Triggers and reads one settled measurement via `MEAS?` (`TRIG; *WAI; VAL?`), polling if
    /// status is `3` (digital filter filling) or `4` (thermal RMS converter settling).
    pub fn measure_settled(
        &mut self,
        timeout: Duration,
    ) -> Result<Fluke5790AReading, Fluke5790AError> {
        let query_t = timeout.max(self.io_timeout).max(Duration::from_secs(10));
        let start = Instant::now();
        let mut underrange_retries: u8 = 0;
        loop {
            let reply = self.link.query("MEAS?", query_t).map_err(|e| {
                self.mark_state_unknown(format!("MEAS? transport error: {e}"));
                Fluke5790AError::Transport(e)
            })?;
            let mut parts = reply.split(',');
            let v = parts
                .next()
                .unwrap_or("")
                .trim()
                .parse::<f64>()
                .map_err(|e| Fluke5790AError::Parse(format!("MEAS? volts `{reply}`: {e}")))?;
            let f = parts
                .next()
                .unwrap_or("")
                .trim()
                .parse::<f64>()
                .unwrap_or(0.0);
            let status = parts
                .next()
                .unwrap_or("7")
                .trim()
                .parse::<u8>()
                .unwrap_or(7);

            if status == 0 || (status == 3 && start.elapsed() > Duration::from_secs(4)) {
                let mut uncert = None;
                if let Ok(u_reply) = self.link.query("UNCERT?", Duration::from_secs(3)) {
                    if let Some(ppm_tok) = u_reply.split(',').next() {
                        if let Ok(u) = ppm_tok.trim().parse::<f64>() {
                            if u > 0.0 && u.is_finite() {
                                uncert = Some(u);
                            }
                        }
                    }
                }
                let abs_v = v.abs();
                if uncert.is_none() && abs_v >= FLUKE_5790A_MIN_MEASURABLE_V {
                    let active_inp = self
                        .live_state
                        .as_ref()
                        .map(|s| s.active_input.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "INPUT2".to_string());
                    if let Ok(spec_reply) = self.link.query(
                        &format!("CAL_SPEC? {active_inp},{abs_v:.8},{f:.4}"),
                        Duration::from_secs(3),
                    ) {
                        if let Some(ppm_tok) = spec_reply.split(',').next() {
                            if let Ok(u) = ppm_tok.trim().parse::<f64>() {
                                if u > 0.0 && u.is_finite() {
                                    uncert = Some(u);
                                }
                            }
                        }
                    }
                    // Fallback to 1 kHz AC midband spec if CAL_SPEC? at 0 Hz returns 0 on DC
                    if uncert.is_none() && f == 0.0 && !active_inp.eq_ignore_ascii_case("SHUNT") {
                        if let Ok(spec_ac) = self.link.query(
                            &format!("CAL_SPEC? {active_inp},{abs_v:.8},1000.0"),
                            Duration::from_secs(3),
                        ) {
                            if let Some(ppm_tok) = spec_ac.split(',').next() {
                                if let Ok(u) = ppm_tok.trim().parse::<f64>() {
                                    if u > 0.0 && u.is_finite() {
                                        uncert = Some(u);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(st) = &mut self.live_state {
                    st.state_certainty = HardwareStateCertainty::Verified;
                    st.latest_volts = v;
                    st.latest_freq_hz = f;
                    st.status_code = status;
                    st.live_uncert_ppm = uncert;
                    st.updated_at = Utc::now();
                }
                return Ok(Fluke5790AReading {
                    volts: v,
                    freq_hz: f,
                    status,
                    uncert_ppm: uncert,
                });
            }

            if status == 3 || status == 4 {
                if start.elapsed() > query_t {
                    return Err(Fluke5790AError::Parse(format!(
                        "Timeout waiting for Fluke 5790A thermal converter to settle (status={status})"
                    )));
                }
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }

            if status == 5 {
                let nominal_above_floor = self
                    .last_commanded_nominal_v
                    .is_some_and(|nom| nom >= FLUKE_5790A_MIN_MEASURABLE_V);
                if nominal_above_floor && underrange_retries < 3 && start.elapsed() < query_t {
                    underrange_retries += 1;
                    let delay = if self.is_simulated_endpoint() {
                        Duration::from_millis(5)
                    } else {
                        Duration::from_millis(500)
                    };
                    std::thread::sleep(delay);
                    continue;
                }
                let range_v = self
                    .live_state
                    .as_ref()
                    .map(|s| s.active_range_v)
                    .unwrap_or(0.0022);
                return Err(Fluke5790AError::Underrange {
                    volts: v,
                    range_v,
                    range_label: format_5790a_range_label(range_v),
                });
            }

            let desc = match status {
                1 => "frequency underrange",
                2 => "frequency overrange",
                6 => "input overrange (HHHHHHHH)",
                _ => "invalid measurement (--------)",
            };
            return Err(Fluke5790AError::Parse(format!(
                "Fluke 5790A measurement status {status} ({desc})"
            )));
        }
    }

    /// Drains the Fluke 5790A 16-entry FIFO error queue (`ERR?` removes 1 entry per call)
    /// until `0,"No Error"`, returning all collected non-zero `(code, message)` entries.
    pub fn drain_errors(&mut self) -> Result<Vec<(u16, String)>, Fluke5790AError> {
        let t = Duration::from_secs(3);
        let mut faults = Vec::new();
        for _ in 0..16 {
            let e = self.link.query("ERR?", t)?;
            let trimmed = e.trim();
            if trimmed.starts_with("0,") || trimmed == "0" {
                break;
            }
            let mut parts = trimmed.splitn(2, ',');
            let code = parts
                .next()
                .unwrap_or("0")
                .trim()
                .parse::<u16>()
                .unwrap_or(0);
            let msg = parts
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .to_string();
            if code != 0 {
                faults.push((code, msg));
            }
        }
        Ok(faults)
    }

    /// Drains the entire 16-entry FIFO error queue and returns the first fatal fault if any occurred.
    pub fn check_errors(&mut self) -> Result<(), Fluke5790AError> {
        let faults = self.drain_errors()?;
        if let Some((code, msg)) = faults.into_iter().next() {
            return Err(Fluke5790AError::Fault { code, msg });
        }
        Ok(())
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), Fluke5790AError> {
        self.force_reset_and_park_1000v(Fluke5790AInput::Input2)
            .map(|_| ())
    }

    /// Hard Reset All sequence for Fluke 5790A / 5790B (SCPI):
    /// `clear()` -> `*RST` -> `*CLS` -> park safely on `1000 V` range.
    pub fn emergency_reset_all(&mut self) -> Result<(), Fluke5790AError> {
        let t = Duration::from_secs(5);
        let mut first_err: Option<Fluke5790AError> = None;
        if let Err(e) = self.link.clear() {
            first_err = Some(Fluke5790AError::Transport(e));
        }
        if let Err(e) = self.link.write("*RST", t) {
            if first_err.is_none() {
                first_err = Some(Fluke5790AError::Transport(e));
            }
        }
        if let Err(e) = self.link.write("*CLS", t) {
            if first_err.is_none() {
                first_err = Some(Fluke5790AError::Transport(e));
            }
        }
        if let Err(e) = self.park_safe_1000v(Fluke5790AInput::Input2) {
            if first_err.is_none() {
                first_err = Some(e);
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Runs the Fluke 5790A / 5790B internal self-test (`*TST?`) and optional analog/digital
    /// self-diagnostics (`DIAG ALL` with `DIAGFLT CONT` polling `*OPC?` / `ERR?`).
    pub fn run_self_test(
        &mut self,
        include_full_diag: bool,
        cancel: &AtomicBool,
    ) -> Result<Fluke5790ASelfTestResult, Fluke5790AError> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let (model, serial) = self
            .live_state
            .as_ref()
            .map(|s| (s.model.clone(), s.serial.clone()))
            .unwrap_or_else(|| ("5790A".to_string(), String::new()));

        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("*CLS", t)?;
        let _ = self.drain_errors();

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        // 1. IEEE-488.2 non-volatile memory / checksum self-test (`*TST?`).
        let tst_timeout = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(60)
        };
        let tst_reply = self.link.query("*TST?", tst_timeout)?;
        let tst_code = tst_reply.trim().parse::<i32>().map_err(|e| {
            Fluke5790AError::Parse(format!("Unreadable *TST? reply ({tst_reply:?}): {e}"))
        })?;

        let mut diag_ran = false;
        if include_full_diag {
            if cancel.load(Ordering::Relaxed) {
                return Err(Fluke5790AError::Cancelled);
            }
            // Best-effort `DIAGFLT CONT` so all diagnostic faults are captured.
            let _ = self.link.write("DIAGFLT CONT", t);
            let _ = self.link.write("*CLS; *ESE 1", t);
            self.link.write("DIAG ALL; *OPC", t)?;
            diag_ran = true;

            // Poll STB / *OPC? up to 180 s (or immediately in simulation).
            let max_wait = if is_sim {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(180)
            };
            let poll_start = Instant::now();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = self.link.write("DIAG ABORT", Duration::from_secs(3));
                    let _ = self.link.clear();
                    return Err(Fluke5790AError::Cancelled);
                }
                if is_sim {
                    let _ = self.link.query("*OPC?", Duration::from_secs(3));
                    break;
                }
                if let Ok(stb) = self.link.read_stb() {
                    if (stb & 0x20) != 0 || (stb & 0x10) != 0 {
                        let _ = self.link.query("*ESR?", Duration::from_secs(5));
                        break;
                    }
                }
                if poll_start.elapsed() >= max_wait {
                    let _ = self.link.write("DIAG ABORT", Duration::from_secs(3));
                    let _ = self.link.clear();
                    return Err(Fluke5790AError::Transport(
                        pandora_transport::TransportError::Timeout(max_wait),
                    ));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }

        let faults = self.drain_errors()?;
        let passed = tst_code == 0 && faults.is_empty();
        Ok(Fluke5790ASelfTestResult {
            model,
            serial,
            tst_code,
            diag_ran,
            elapsed_secs: start.elapsed().as_secs_f64(),
            faults,
            passed,
        })
    }

    /// Reads the stored calibration report (`CAL_DATE?` and `CAL_RPT?`) from the Fluke 5790A/5790B.
    /// Uses an extended I/O timeout (120 s on real hardware) because formatting and streaming
    /// the full calibration report takes extra time.
    pub fn read_calibration_report(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Fluke5790ACalReport, Fluke5790AError> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let (model, serial) = self
            .live_state
            .as_ref()
            .map(|s| (s.model.clone(), s.serial.clone()))
            .unwrap_or_else(|| ("5790A".to_string(), String::new()));

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        let t_short = self.io_timeout.max(Duration::from_secs(10));
        let cal_date = self
            .link
            .query("CAL_DATE?", t_short)
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "N/A".to_string());

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        let rpt_timeout = if is_sim {
            Duration::from_secs(10)
        } else {
            self.io_timeout.max(Duration::from_secs(120))
        };
        let report_text = self.link.query("CAL_RPT?", rpt_timeout)?;

        Ok(Fluke5790ACalReport {
            model,
            serial,
            cal_date,
            report_text: report_text.trim().to_string(),
            elapsed_secs: start.elapsed().as_secs_f64(),
        })
    }

    /// Executes the Fluke 5790A / 5790B internal DC Zero routine (`CAL_ZERO`).
    /// Polls for completion with an extended timeout (up to 180 s on real hardware) and drains `ERR?`.
    pub fn run_dc_zero(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Fluke5790ADcZeroResult, Fluke5790AError> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let (model, serial) = self
            .live_state
            .as_ref()
            .map(|s| (s.model.clone(), s.serial.clone()))
            .unwrap_or_else(|| ("5790A".to_string(), String::new()));

        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("*CLS; *ESE 1", t)?;
        let _ = self.drain_errors();

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        self.link.write("CAL_ZERO; *OPC", t)?;

        let max_wait = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(180)
        };
        let poll_start = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = self.link.clear();
                return Err(Fluke5790AError::Cancelled);
            }
            if is_sim {
                let _ = self.link.query("*OPC?", Duration::from_secs(3));
                break;
            }
            if let Ok(stb) = self.link.read_stb() {
                if (stb & 0x20) != 0 || (stb & 0x10) != 0 {
                    let _ = self.link.query("*ESR?", Duration::from_secs(5));
                    break;
                }
            }
            if poll_start.elapsed() >= max_wait {
                let _ = self.link.clear();
                return Err(Fluke5790AError::Transport(
                    pandora_transport::TransportError::Timeout(max_wait),
                ));
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        let faults = self.drain_errors()?;
        let passed = faults.is_empty();
        Ok(Fluke5790ADcZeroResult {
            model,
            serial,
            elapsed_secs: start.elapsed().as_secs_f64(),
            faults,
            passed,
        })
    }

    pub fn disconnect_local(&mut self) -> Result<(), Fluke5790AError> {
        let _ = self.park_safe_1000v(Fluke5790AInput::Input2);
        let _ = self.link.go_local();
        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::LocalControlUnknown;
            st.updated_at = Utc::now();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{EndpointConfig, SimBench, SimSession, WriteGateMode};
    use std::sync::Arc;

    #[test]
    fn format_5790a_range_labels_cover_all_13_ranges() {
        let expected = [
            (0.0022, "2.2 mV"),
            (0.007, "7 mV"),
            (0.022, "22 mV"),
            (0.07, "70 mV"),
            (0.22, "220 mV"),
            (0.7, "700 mV"),
            (2.2, "2.2 V"),
            (7.0, "7 V"),
            (22.0, "22 V"),
            (70.0, "70 V"),
            (220.0, "220 V"),
            (700.0, "700 V"),
            (1000.0, "1000 V"),
        ];
        for (r, lbl) in expected {
            assert_eq!(format_5790a_range_label(r), lbl);
        }
    }

    #[test]
    fn dcv_measurement_range_override_cal_spec_fallback_and_600uv_floor_error() {
        let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
        let gate = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_100v: true,
        };
        let mut cal = SimSession::new(
            "fluke5720a",
            EndpointConfig::Simulated {
                profile: "5720A".into(),
                pad: 9,
            },
            gate,
            bench.clone(),
            9,
        );
        let sess_5790 = SimSession::new(
            "fluke5790a",
            EndpointConfig::Simulated {
                profile: "5790A".into(),
                pad: 6,
            },
            gate,
            bench.clone(),
            6,
        );
        let mut drv = Fluke5790ADriver::new(Box::new(sess_5790));
        let id = drv.identify().unwrap();
        assert_eq!(id.model, "5790A");
        assert_eq!(id.active_range_v, 1000.0);
        assert!(!id.firmware_display().ends_with('/'));
        assert!(!id.firmware_display().ends_with('+'));

        // Verify 4-field `+` firmware normalization (`FLUKE,5790A,<sn>,1.7+1.2`)
        let mut st_plus = id.clone();
        st_plus.main_fw = "1.7".to_string();
        st_plus.inguard_fw = "1.2".to_string();
        assert_eq!(st_plus.firmware_display(), "1.7+1.2");
        st_plus.inguard_fw.clear();
        assert_eq!(st_plus.firmware_display(), "1.7");

        // WBND on DC (0 Hz) must be rejected before bus I/O
        assert!(drv
            .configure_dc_measurement(Fluke5790AInput::Wbnd, 1.0, None, false, false)
            .is_err());

        // Configure -10 V DC with explicit 70 V range override -> DFILT MEDIUM, CAL_SPEC? fallback
        let t = Duration::from_secs(2);
        cal.write("OUT -10 V, 0 HZ; OPER", t).unwrap();
        let locked_r = drv
            .configure_dc_measurement(Fluke5790AInput::Input2, -10.0, Some(70.0), true, true)
            .unwrap();
        assert!((locked_r - 70.0).abs() < 1e-9);
        assert_eq!(drv.live_state.as_ref().unwrap().filter_mode, "MEDIUM");
        assert!(drv.live_state.as_ref().unwrap().ext_guard);
        assert!(drv.live_state.as_ref().unwrap().hires);

        let rdg = drv.measure_settled(t).unwrap();
        assert!((rdg.volts - (-10.0)).abs() < 1e-2, "got {}", rdg.volts);
        assert_eq!(rdg.freq_hz, 0.0);
        assert_eq!(rdg.status, 0);
        assert!(
            rdg.uncert_ppm.is_some_and(|u| u > 0.0),
            "expected CAL_SPEC? fallback uncert on DC, got {:?}",
            rdg.uncert_ppm
        );

        // Near-zero 0 V DC (< 600 µV floor) returns structured Fluke5790AError::Underrange mentioning 600 µV
        cal.write("OUT 0 V, 0 HZ; OPER", t).unwrap();
        drv.configure_dc_measurement(Fluke5790AInput::Input2, 0.0, None, false, false)
            .unwrap();
        let err = drv.measure_settled(t).unwrap_err();
        assert!(
            matches!(err, Fluke5790AError::Underrange { .. }),
            "expected structured Underrange error, got {err:?}"
        );
        let msg = err.to_string();
        assert!(
            msg.contains("600 µV") && msg.contains("status 5"),
            "error message should mention 600 µV floor and status 5: {msg}"
        );
    }

    #[test]
    fn non_overload_range_clamping_input_ceilings_and_extguard_hv_transition_refresh() {
        use pandora_transport::{BusDirection, BusMonitor};

        assert_eq!(FLUKE_5790A_VOLTAGE_RANGES_V.len(), 13);
        assert_eq!(covering_5790a_range(0.001), 0.0022);
        assert_eq!(covering_5790a_range(0.0022), 0.0022);
        assert_eq!(covering_5790a_range(0.005), 0.007);
        assert_eq!(covering_5790a_range(0.7), 0.7);
        assert_eq!(covering_5790a_range(10.0), 22.0);
        assert_eq!(covering_5790a_range(700.0), 700.0);
        assert_eq!(covering_5790a_range(700.1), 1000.0);
        assert_eq!(covering_5790a_range(-1000.0), 1000.0);

        let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let gate = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_100v: true,
        };
        let sess_5790 = SimSession::with_monitor(
            "fluke5790a",
            EndpointConfig::Simulated {
                profile: "5790A".into(),
                pad: 6,
            },
            gate,
            bench.clone(),
            6,
            monitor,
        );
        let mut drv = Fluke5790ADriver::new(Box::new(sess_5790));
        let _ = drv.identify().unwrap();

        // 1. Input ceiling rejection: > 1000 V on INPUT1/2 (1000 V RMS/DC max), > 7.0 V on WBND, > 0.70 V on SHUNT
        assert!(drv
            .configure_ac_measurement(Fluke5790AInput::Input2, 1000.0, 1000.0, false, false)
            .is_ok());
        assert!(drv
            .configure_ac_measurement(Fluke5790AInput::Input2, 1001.0, 1000.0, false, false)
            .is_err());
        assert!(drv
            .configure_ac_measurement(Fluke5790AInput::Wbnd, 7.01, 1000.0, false, false)
            .is_err());
        assert!(drv
            .configure_ac_measurement(Fluke5790AInput::Shunt, 0.71, 1000.0, false, false)
            .is_err());

        // 2. CRITICAL ANTI-OVERLOAD ENFORCEMENT: under-sized `range_override` MUST clamp up to
        //    `covering_5790a_range(expected_volts.abs())` and NEVER send a smaller `RANGE`!
        while rx.try_recv().is_ok() {}
        let clamped_ac = drv
            .configure_measurement_with_range(
                Fluke5790AInput::Input2,
                100.0,
                1000.0,
                Some(2.2),
                true,
                false,
            )
            .expect("undersized AC range_override must clamp upward instead of overloading");
        assert!((clamped_ac - 220.0).abs() < 1e-9);

        let clamped_dc = drv
            .configure_dc_measurement(Fluke5790AInput::Input2, -10.0, Some(0.22), true, false)
            .expect("undersized DC range_override must clamp upward instead of overloading");
        assert!((clamped_dc - 22.0).abs() < 1e-9);

        let mut clamp_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                clamp_tx.push(ev.payload);
            }
        }
        assert!(
            !clamp_tx.iter().any(|c| c.contains("RANGE 2.200000"))
                && !clamp_tx.iter().any(|c| c.contains("RANGE 0.220000")),
            "driver must never emit an overloading smaller RANGE command: {clamp_tx:?}"
        );

        // 3. Operators Manual p. 4-11 EXTGUARD range-transition refresh:
        //    transitioning from <= 220 V (currently 22 V) up into 700 V with ext_guard = true
        //    MUST send `EXTGUARD OFF; EXTGUARD ON` and keep hardware EXTGUARD active!
        while rx.try_recv().is_ok() {}
        let hv_r = drv
            .configure_ac_measurement(Fluke5790AInput::Input2, 500.0, 1000.0, true, true)
            .unwrap();
        assert!((hv_r - 700.0).abs() < 1e-9);
        assert!(
            bench.lock().fluke5790a.extguard,
            "Sim5790A extguard must remain ON after <=220V -> 700V transition refresh"
        );

        let mut hv_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                hv_tx.push(ev.payload);
            }
        }
        assert!(
            hv_tx.contains(&"EXTGUARD OFF; EXTGUARD ON".to_string()),
            "expected mandatory EXTGUARD OFF; EXTGUARD ON refresh on <=220V -> 700V transition: {hv_tx:?}"
        );
    }

    #[test]
    fn force_reset_and_park_1000v_recovers_desync_drains_16_slot_fifo_and_dfilt_2arg_options() {
        use pandora_transport::{BusDirection, BusMonitor};

        let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let gate = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_100v: true,
        };
        let sess_5790 = SimSession::with_monitor(
            "fluke5790a",
            EndpointConfig::Simulated {
                profile: "5790A".into(),
                pad: 6,
            },
            gate,
            bench.clone(),
            6,
            monitor,
        );
        let max_u32_dur = Duration::from_millis(u32::MAX as u64);
        let mut drv = Fluke5790ADriver::new(Box::new(sess_5790)).with_io_timeout(max_u32_dur);

        // 1. `identify()` MUST send `clear()` as its very first operation before `*IDN?`
        let id = drv.identify().unwrap();
        assert_eq!(id.model, "5790A");
        let mut connect_events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            connect_events.push((ev.direction, ev.payload));
        }
        assert_eq!(
            connect_events.first().map(|(d, _)| *d),
            Some(BusDirection::Clear),
            "identify() must issue clear() before *IDN?: {connect_events:?}"
        );

        // 2. Test 2-parameter `DFILT SLOW,FINE` and `HIRES OFF` via `configure_measurement_with_options`
        while rx.try_recv().is_ok() {}
        let r_opt = drv
            .configure_measurement_with_options(
                Fluke5790AInput::Input1,
                10.0,
                1000.0,
                None,
                true,
                false,
                "SLOW",
                "FINE",
            )
            .unwrap();
        assert!((r_opt - 22.0).abs() < 1e-9);
        {
            let b = bench.lock();
            assert_eq!(b.fluke5790a.input, "INPUT1");
            assert_eq!(b.fluke5790a.dfilt, "SLOW");
            assert_eq!(b.fluke5790a.dfilt_restart, "FINE");
            assert!(!b.fluke5790a.hires);
        }
        let mut opt_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                opt_tx.push(ev.payload);
            }
        }
        assert!(
            opt_tx.contains(&"DFILT SLOW,FINE; HIRES OFF; EXTRIG ON".to_string()),
            "expected 2-arg DFILT SLOW,FINE; HIRES OFF; EXTRIG ON: {opt_tx:?}"
        );

        // 3. Test 16-slot FIFO `drain_errors()` popping multiple queued errors in FIFO order
        {
            let mut b = bench.lock();
            b.fluke5790a.push_error(1308, "488.2 INTERRUPTED Query");
            b.fluke5790a.push_error(1402, "Input Overrange");
            b.fluke5790a.push_error(1203, "Invalid Parameter");
        }
        let drained = drv.drain_errors().unwrap();
        assert_eq!(drained.len(), 3);
        assert_eq!(drained[0].0, 1308);
        assert_eq!(drained[1].0, 1402);
        assert_eq!(drained[2].0, 1203);
        assert!(bench.lock().fluke5790a.errors.is_empty());

        // 4. Simulate a desynced / timed-out 5790A left on a sensitive low range (`SHUNT`, `2.2 mV`)
        //    with multiple queued FIFO errors, and verify `force_reset_and_park_1000v` clears the bus,
        //    switches off SHUNT onto a 1000V-capable input, locks `RANGE 1000` with `EXTGUARD OFF`,
        //    and drains all FIFO errors!
        {
            let mut b = bench.lock();
            b.fluke5790a.input = "SHUNT".to_string();
            b.fluke5790a.range_val = 0.0022;
            b.fluke5790a.locked = true;
            b.fluke5790a.extguard = true;
            b.fluke5790a.push_error(1308, "488.2 INTERRUPTED Query");
            b.fluke5790a.push_error(1309, "488.2 UNTERMINATED");
        }
        // Trigger a real transport read timeout so `desync_suspected = true` on `SimSession`
        let _ = drv.link.read_to_eoi(Duration::from_millis(10));
        assert!(drv.link.is_desync_suspected());
        drv.mark_state_unknown("Simulated MEAS? timeout");

        let parked = drv
            .force_reset_and_park_1000v(Fluke5790AInput::Shunt)
            .expect(
                "force_reset_and_park_1000v must recover desynced session and never select SHUNT",
            );
        assert!(!drv.link.is_desync_suspected());
        // `live_state` previously had `INPUT1` from step 2, so `force_reset_and_park_1000v` preserves `INPUT1`
        assert_eq!(parked.active_input, "INPUT1");
        assert!((parked.active_range_v - 1000.0).abs() < 1e-6);
        assert!(parked.range_locked);
        assert!(!parked.ext_guard);
        assert_eq!(parked.state_certainty, HardwareStateCertainty::Verified);
        {
            let b = bench.lock();
            assert_eq!(b.fluke5790a.input, "INPUT1");
            assert!((b.fluke5790a.range_val - 1000.0).abs() < 1e-6);
            assert!(b.fluke5790a.locked);
            assert!(!b.fluke5790a.extguard);
            assert!(
                b.fluke5790a.errors.is_empty(),
                "force_reset_and_park_1000v must drain all queued FIFO errors"
            );
        }
    }
}
