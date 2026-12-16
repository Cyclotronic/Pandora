use crate::{CalFunction, Meter3458ALiveState, MeterOcompMode};
use chrono::Utc;
use pandora_transport::{EndpointConfig, GpibSession, TransportError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;
use thiserror::Error;

/// Offline reference text for this family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "HP / Agilent / Keysight 3458A",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum MeterError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected HP/Agilent/Keysight 3458A)")]
    UnexpectedIdentity(String),
    #[error("3458A HPL error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("3458A input overload (±1.0E+38) persisted across retries")]
    Overload,
    #[error("Range {0} A exceeds HP 3458A 1.05 A direct input limit (use external shunt)")]
    CurrentExceedsDirectLimit(f64),
    #[error("HP 3458A input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("HP 3458A mode/range readback mismatch: expected {expected}, got `{actual}`")]
    ConfigurationMismatch { expected: String, actual: String },
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

pub const HP3458A_ACAL_ALL_TIMEOUT_SECS: u64 = 1500;
pub const HP3458A_ACAL_OHMS_TIMEOUT_SECS: u64 = 900;
pub const HP3458A_ACAL_PARTIAL_TIMEOUT_SECS: u64 = 360;
pub const HP3458A_CAL_ZERO_TIMEOUT_SECS: u64 = 430;
pub const HP3458A_CAL_10V_TIMEOUT_SECS: u64 = 180;
pub const HP3458A_CAL_10K_TIMEOUT_SECS: u64 = 680;
pub const HP3458A_SCAL_TIMEOUT_SECS: u64 = 180;
pub const HP3458A_CALSTR_MAX_LEN: usize = 75;

/// Validates an HP 3458A `CALSTR` stamp against the Calibration Manual (`03458-90017` p. 74):
/// - Non-empty after trimming
/// - At most 75 characters (enclosing quotes do not count toward the 75-character limit)
/// - Printable ASCII only (`0x20..=0x7E`), excluding single/double quotes and `;` command separators
pub fn validate_3458a_calstr(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("CALSTR stamp cannot be empty.".to_string());
    }
    let char_count = trimmed.chars().count();
    if char_count > HP3458A_CALSTR_MAX_LEN {
        return Err(format!(
            "CALSTR exceeds HP 3458A 75-character manual limit ({char_count}/{HP3458A_CALSTR_MAX_LEN})."
        ));
    }
    for ch in trimmed.chars() {
        if !ch.is_ascii() || ch.is_ascii_control() {
            return Err(format!(
                "CALSTR contains non-ASCII or control character `{ch:?}` (printable ASCII only)."
            ));
        }
        if matches!(ch, '\'' | '"' | ';') {
            return Err(format!(
                "CALSTR cannot contain `{ch}` (reserved by HP 3458A HPL string/command syntax)."
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// Full HP 3458A DC current (`DCI`) full-scale ranges (`100 nA` through `1 A`, `03458-90014`).
pub const HP3458A_DCI_RANGES_A: &[(f64, &str)] = &[
    (1e-7, "100 nA"),
    (1e-6, "1 µA"),
    (1e-5, "10 µA"),
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
];

/// Full HP 3458A AC current (`ACI`) full-scale ranges (`100 µA` through `1 A`, `03458-90014`).
pub const HP3458A_ACI_RANGES_A: &[(f64, &str)] = &[
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
];

/// Full HP 3458A DC voltage (`DCV`) full-scale ranges (`100 mV` through `1000 V`, `03458-90014`).
pub const HP3458A_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Full HP 3458A AC voltage (`ACV`) full-scale ranges (`10 mV` through `1000 V`, `03458-90014`).
pub const HP3458A_ACV_RANGES_V: &[(f64, &str)] = &[
    (0.01, "10 mV"),
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Full HP 3458A 2-wire / 4-wire resistance (`OHM` / `OHMF`) ranges (`10 Ω` through `1 GΩ`).
pub const HP3458A_OHM_RANGES: &[(f64, &str)] = &[
    (10.0, "10 Ω"),
    (100.0, "100 Ω"),
    (1e3, "1 kΩ"),
    (10e3, "10 kΩ"),
    (100e3, "100 kΩ"),
    (1e6, "1 MΩ"),
    (10e6, "10 MΩ"),
    (100e6, "100 MΩ"),
    (1e9, "1 GΩ"),
];

/// Snaps a nominal or overridden quantity to the covering canonical HP 3458A range.
pub fn covering_3458a_range(func: CalFunction, val: f64) -> f64 {
    let abs_v = val.abs();
    let table: &[(f64, &str)] = match func {
        CalFunction::DcVolts => HP3458A_DCV_RANGES_V,
        CalFunction::AcVolts | CalFunction::WidebandAc => HP3458A_ACV_RANGES_V,
        CalFunction::DcCurrent => HP3458A_DCI_RANGES_A,
        CalFunction::AcCurrent => HP3458A_ACI_RANGES_A,
        CalFunction::Resistance2W | CalFunction::Resistance4W => HP3458A_OHM_RANGES,
    };
    for &(fs, _) in table {
        if abs_v <= fs * 1.05 {
            return fs;
        }
    }
    table.last().map(|(fs, _)| *fs).unwrap_or(10.0)
}

/// Formats an HP 3458A range value into clean metrology notation (`"100 nA"`, `"10 V"`, `"10 kΩ"`).
pub fn format_3458a_range_label(func: CalFunction, range_val: f64) -> String {
    let abs_r = range_val.abs();
    let table: &[(f64, &str)] = match func {
        CalFunction::DcVolts => HP3458A_DCV_RANGES_V,
        CalFunction::AcVolts | CalFunction::WidebandAc => HP3458A_ACV_RANGES_V,
        CalFunction::DcCurrent => HP3458A_DCI_RANGES_A,
        CalFunction::AcCurrent => HP3458A_ACI_RANGES_A,
        CalFunction::Resistance2W | CalFunction::Resistance4W => HP3458A_OHM_RANGES,
    };
    for &(fs, lbl) in table {
        if (abs_r - fs).abs() <= fs * 0.05 {
            return lbl.to_string();
        }
    }
    format!("{abs_r:E}")
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AcalKind {
    DcVolts,
    Ohms,
    Ac,
    All,
}

impl AcalKind {
    pub const fn timeout_secs(self) -> u64 {
        match self {
            Self::DcVolts | Self::Ac => HP3458A_ACAL_PARTIAL_TIMEOUT_SECS,
            Self::Ohms => HP3458A_ACAL_OHMS_TIMEOUT_SECS,
            Self::All => HP3458A_ACAL_ALL_TIMEOUT_SECS,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meter3458ABackup {
    pub captured_at_utc: String,
    pub id_string: String,
    pub firmware_rev: String,
    pub calnum: u32,
    pub calstr: String,
    pub temp_c: f64,
    pub constants: BTreeMap<u16, f64>,
    pub nvram_u132_sha256: Option<String>,
}

/// Result of a short-term DCV noise, Allan deviation, and `U180` NPLC aperture-ratio probe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DcvStabilityProbe {
    pub range_v: f64,
    pub primary_nplc: f64,
    pub sample_count: usize,
    pub mean_v: f64,
    pub rms_noise_v: f64,
    pub rms_noise_ppm: f64,
    pub pp_noise_ppm: f64,
    pub allan_dev_ppm: f64,
    /// `allan_dev_ppm` is the two-sample (`tau = 1 reading`) first-difference Allan deviation.
    /// `nplc1_vs_100_offset_ppm` is a sequential 1-vs-100 NPLC difference that includes source drift unless measured on an independent reference.
    pub nplc1_vs_100_offset_ppm: Option<f64>,
    pub hardware_errors: Vec<(i32, String)>,
}

pub struct Hp3458ADriver {
    session: Box<dyn GpibSession>,
    live_state: Meter3458ALiveState,
    bus_prepared: bool,
    io_timeout: Duration,
    ocomp_mode: MeterOcompMode,
    ocomp_delay_secs: f64,
    ocomp_active_now: bool,
}

impl Hp3458ADriver {
    pub fn mark_state_unknown(&mut self, err: impl Into<String>) {
        self.live_state.state_certainty =
            crate::HardwareStateCertainty::Unknown { reason: err.into() };
        self.live_state.latest_reading = None;
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(15));
        let _ = self.session.write(
            "INBUF OFF; END ALWAYS; DISP ON; TARM HOLD; TRIG HOLD; OCOMP OFF; DELAY -1; DCV 1000",
            t,
        );
        for _ in 0..32 {
            let Ok(msg) = self.session.query("ERRSTR?", t) else {
                break;
            };
            let cleaned = msg.trim().strip_prefix("ERRSTR ").unwrap_or(msg.trim());
            if cleaned.starts_with("0,") || cleaned == "0" {
                break;
            }
        }
        self.ocomp_active_now = false;
        self.live_state.active_function = "DCV".to_string();
        self.live_state.meter_range = 1000.0;
        self.live_state.ocomp_on = false;
        self.live_state.delay_secs = None;
        self.live_state.latest_reading = None;
        self.live_state.display_state = Some(crate::Hp3458ADisplayState::On);
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }
    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session,
            live_state: Meter3458ALiveState {
                updated_at: Utc::now(),
                acv_mode: "SETACV SYNC".to_string(),
                lfilter_on: false,
                acband_hz: None,
                ocomp_on: false,
                delay_secs: None,
                state_certainty: crate::HardwareStateCertainty::Unknown {
                    reason: "Init".to_string(),
                },
                display_state: None,
                id_string: String::new(),
                active_function: "DCV".to_string(),
                meter_range: 10.0,
                nplc: 10.0,
                target_reads: 0,
                current_read_index: 0,
                latest_reading: None,
                rolling_mean: None,
                rolling_stdev: None,
                spread_ppm: None,
                rolling_median: None,
                rolling_min: None,
                rolling_max: None,
                measured_sample_ms: None,
                internal_temp_c: None,
                last_acal_temp_c: None,
            },
            bus_prepared: false,
            io_timeout: Duration::from_secs(10),
            ocomp_mode: MeterOcompMode::On,
            ocomp_delay_secs: 0.2,
            ocomp_active_now: false,
        }
    }

    pub fn set_ocomp_policy(&mut self, mode: MeterOcompMode, delay_secs: f64) {
        self.ocomp_mode = mode;
        self.ocomp_delay_secs = if delay_secs.is_finite() {
            delay_secs.clamp(0.0, 10.0)
        } else {
            0.2
        };
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(2));
        self
    }

    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_secs(2));
    }

    pub fn live_state(&self) -> &Meter3458ALiveState {
        &self.live_state
    }

    pub fn set_last_acal_temp_c(&mut self, temp_c: f64) {
        self.live_state.last_acal_temp_c = Some(temp_c);
    }

    /// Queries the live hardware configuration of the HP 3458A (`FUNC?`, `NPLC?`, `OCOMP?`,
    /// `TEMP?`, and `CAL? 175` last ACAL DCV temperature) in `ReadOnly` mode and marks
    /// `live_state.state_certainty = Verified` once `FUNC?` and `NPLC?` confirm communication.
    pub fn snapshot_live_state(&mut self) -> Result<&Meter3458ALiveState, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(15));

        let raw_func = self.session.query("FUNC?", t)?;
        let cleaned_func = raw_func
            .trim()
            .strip_prefix("FUNC ")
            .or_else(|| raw_func.trim().strip_prefix("FUNC"))
            .unwrap_or(raw_func.trim())
            .trim();
        if let Some((f_part, r_part)) = cleaned_func.split_once(',') {
            let mode = match f_part.trim().to_ascii_uppercase().as_str() {
                "1" | "DCV" => Some("DCV"),
                "2" | "ACV" => Some("ACV"),
                "3" | "ACDCV" => Some("ACDCV"),
                "4" | "OHM" => Some("OHM"),
                "5" | "OHMF" => Some("OHMF"),
                "6" | "DCI" => Some("DCI"),
                "7" | "ACI" => Some("ACI"),
                "8" | "ACDCI" => Some("ACDCI"),
                _ => None,
            };
            if let Some(m) = mode {
                self.live_state.active_function = m.to_string();
            }
            if let Ok(rng) = r_part.trim().parse::<f64>() {
                if rng.is_finite() && rng > 0.0 {
                    self.live_state.meter_range = rng;
                }
            }
        }

        let raw_nplc = self.session.query("NPLC?", t)?;
        let cleaned_nplc = raw_nplc
            .trim()
            .strip_prefix("NPLC ")
            .or_else(|| raw_nplc.trim().strip_prefix("NPLC"))
            .unwrap_or(raw_nplc.trim())
            .trim();
        if let Ok(nplc_val) = cleaned_nplc.parse::<f64>() {
            if nplc_val.is_finite() && nplc_val > 0.0 {
                self.live_state.nplc = nplc_val;
            }
        }

        if let Ok(raw_ocomp) = self.session.query("OCOMP?", t) {
            let cleaned_oc = raw_ocomp
                .trim()
                .strip_prefix("OCOMP ")
                .or_else(|| raw_ocomp.trim().strip_prefix("OCOMP"))
                .unwrap_or(raw_ocomp.trim())
                .trim();
            self.live_state.ocomp_on = cleaned_oc == "1" || cleaned_oc.eq_ignore_ascii_case("ON");
        }

        let _ = self.query_temp_c();
        let _ = self.query_display_state();

        if let Ok(raw_c175) = self.session.query("CAL? 175", t) {
            let cleaned_c175 = raw_c175
                .trim()
                .strip_prefix("CAL ")
                .or_else(|| raw_c175.trim().strip_prefix("CAL"))
                .unwrap_or(raw_c175.trim())
                .trim();
            if let Ok(acal_t) = cleaned_c175.parse::<f64>() {
                if acal_t.is_finite() && (5.0..=80.0).contains(&acal_t) {
                    self.live_state.last_acal_temp_c = Some(acal_t);
                }
            }
        }

        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(&self.live_state)
    }

    pub fn session(&self) -> &dyn GpibSession {
        &*self.session
    }

    pub fn session_mut(&mut self) -> &mut (dyn GpibSession + 'static) {
        &mut *self.session
    }

    /// Prepares a physical or simulated HP 3458A for deterministic query/response framing
    /// without altering measurement function or range:
    /// 1. Issues IEEE-488 Selected Device Clear (`clear()`) to flush queued readings from the
    ///    output buffer and clear any interrupted parser state.
    /// 2. Sends `END ALWAYS` so the 3458A asserts hardware `EOI` on every response (power-on
    ///    and `RESET` default to `END OFF`, which omits `EOI` on `\r\n` replies).
    /// 3. Sends `TARM HOLD` so free-running `TARM AUTO` conversions stop filling the output
    ///    buffer ahead of query replies, plus `OFORMAT ASCII` and `QFORMAT NORM`.
    pub fn prepare_for_queries(&mut self) -> Result<(), MeterError> {
        self.prepare_for_queries_with_timeout(self.io_timeout)
    }

    pub fn prepare_for_queries_with_timeout(
        &mut self,
        io_timeout: Duration,
    ) -> Result<(), MeterError> {
        if self.bus_prepared && !self.session.is_desync_suspected() {
            return Ok(());
        }
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        let _ = self.session.clear();
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }
        let t = io_timeout.max(Duration::from_secs(2));
        self.session.write("END ALWAYS", t)?;
        self.session.write("TARM HOLD", t)?;
        self.session.write("OFORMAT ASCII", t)?;
        self.session.write("QFORMAT NORM", t)?;
        if !is_sim {
            // Allow any conversion already mid-integration in the A/D when `TARM HOLD` arrived
            // to settle once at session open rather than racing subsequent queries.
            std::thread::sleep(Duration::from_millis(250));
        }
        self.bus_prepared = true;
        Ok(())
    }

    /// Blanks (`DISP OFF,' '`) or restores (`DISP ON`) the HP 3458A front-panel VFD display.
    /// Passing a single space with `DISP OFF,' '` suppresses the default `----` dashes and disables
    /// all annunciators except `ERR` (HP 3458A User's Guide 03458-90014, pp. 171-172).
    /// Ensures bus framing (`prepare_for_queries`) runs *before* the `DISP` command so a subsequent
    /// `DISP?` verification never triggers IEEE-488 Selected Device Clear on top of the write.
    pub fn set_display_blank(
        &mut self,
        blank: bool,
    ) -> Result<crate::Hp3458ADisplayState, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(10));
        let (cmd, state) = if blank {
            ("DISP OFF,' '", crate::Hp3458ADisplayState::Off)
        } else {
            ("DISP ON", crate::Hp3458ADisplayState::On)
        };
        self.session.write(cmd, t)?;
        self.live_state.display_state = Some(state);
        self.live_state.updated_at = Utc::now();
        Ok(state)
    }

    /// Best-effort restoration of the HP 3458A front-panel VFD (`DISP ON`) when the link is healthy.
    pub fn restore_display_on(&mut self) {
        if !self.session.is_desync_suspected()
            && self
                .session
                .write("DISP ON", self.io_timeout.max(Duration::from_secs(10)))
                .is_ok()
        {
            self.live_state.display_state = Some(crate::Hp3458ADisplayState::On);
            self.live_state.updated_at = Utc::now();
        }
    }

    /// Queries the current HP 3458A front-panel display control state (`DISP?`: `0`=OFF, `1`=ON, `2`=MSG, `3`=CLR).
    pub fn query_display_state(&mut self) -> Result<crate::Hp3458ADisplayState, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(10));
        let raw = self.session.query("DISP?", t)?;
        let token = raw
            .trim()
            .strip_prefix("DISP")
            .unwrap_or(raw.trim())
            .trim()
            .split([',', ' ', '\t'])
            .next()
            .unwrap_or("");
        let code = token
            .parse::<f64>()
            .ok()
            .map(|v| v.round() as i32)
            .ok_or_else(|| {
                MeterError::Parse(format!("Unexpected DISP? response `{}`", raw.trim()))
            })?;
        let state = crate::Hp3458ADisplayState::from_disp_code(code).ok_or_else(|| {
            MeterError::Parse(format!(
                "Out-of-range DISP? code `{code}` from `{}`",
                raw.trim()
            ))
        })?;
        self.live_state.display_state = Some(state);
        self.live_state.updated_at = Utc::now();
        Ok(state)
    }

    /// Leaves the HP 3458A with its VFD restored (`DISP ON`) and free-running (`TARM AUTO`) for
    /// normal front-panel observation when a session finishes cleanly; skipped if the link is
    /// desynchronized or unresponsive.
    pub fn release_to_free_run(&mut self) {
        if !self.session.is_desync_suspected() {
            let t = self.io_timeout.max(Duration::from_secs(15));
            if self.session.write("DISP ON", t).is_ok() {
                self.live_state.display_state = Some(crate::Hp3458ADisplayState::On);
                self.live_state.updated_at = Utc::now();
            }
            let _ = self.session.write("TARM AUTO", t);
        }
        self.bus_prepared = false;
    }

    /// Leaves the HP 3458A free-running (`TARM AUTO`) between unattended monitoring cycles without
    /// altering its front-panel VFD blanking state (`DISP OFF,' '`).
    pub fn release_to_free_run_keeping_display(&mut self) {
        if !self.session.is_desync_suspected() {
            let _ = self
                .session
                .write("TARM AUTO", self.io_timeout.max(Duration::from_secs(15)));
        }
        self.bus_prepared = false;
    }

    /// Restores free-running front-panel trigger arm (`TARM AUTO`) and issues IEEE-488 Go-To-Local
    /// (`GTL`) so the 3458A exits `REM` and unlocks local keypad control.
    pub fn disconnect_local(&mut self) -> Result<(), MeterError> {
        self.release_to_free_run();
        self.session.go_local()?;
        Ok(())
    }

    /// Queries `ID?` after preparing bus framing, boundedly skipping up to 3 in-flight numeric
    /// readings that completed between `clear()` and `TARM HOLD` (e.g. during an `NPLC 100`
    /// integration), and rejecting non-3458A instruments immediately.
    pub fn query_id_only(&mut self) -> Result<String, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(15));
        self.session.write("ID?", t)?;
        for _ in 0..4 {
            let raw = self.session.read_to_eoi(t)?;
            let trimmed = raw.trim();
            if trimmed.to_ascii_uppercase().contains("3458") {
                let id = trimmed.to_string();
                self.live_state.id_string = id.clone();
                self.live_state.updated_at = Utc::now();
                return Ok(id);
            }
            if trimmed.parse::<f64>().is_ok() {
                // Skip one conversion reading that completed ahead of `ID?`.
                continue;
            }
            return Err(MeterError::UnexpectedIdentity(trimmed.to_string()));
        }
        Err(MeterError::UnexpectedIdentity(
            "no 3458A response to ID? after skipping 4 queued readings".to_string(),
        ))
    }

    /// Queries `ID?` and `REV?` using authentic HP 3458A HPL commands (never `*IDN?`!).
    pub fn identify(&mut self) -> Result<(String, String), MeterError> {
        self.identify_with_timeout(self.io_timeout.max(Duration::from_secs(15)))
    }

    pub fn identify_with_timeout(
        &mut self,
        io_timeout: Duration,
    ) -> Result<(String, String), MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        // Always send `clear()` first on connect (`identify`) before `END ALWAYS` so any
        // interrupted query or queued readings on the 3458A are flushed immediately.
        self.bus_prepared = false;
        self.prepare_for_queries_with_timeout(t)?;
        let id = self.query_id_only()?;
        let rev = self.session.query("REV?", t)?.trim().to_string();
        let rev = rev
            .strip_prefix("REV ")
            .or_else(|| rev.strip_prefix("REV"))
            .unwrap_or(&rev)
            .trim()
            .to_string();
        self.live_state.updated_at = Utc::now();
        Ok((id, rev))
    }

    pub fn query_calstr_with_timeout(
        &mut self,
        io_timeout: Duration,
    ) -> Result<String, MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let raw = self.session.query("CALSTR?", t)?;
        let cleaned = raw
            .trim()
            .strip_prefix("CALSTR ")
            .or_else(|| raw.trim().strip_prefix("CALSTR"))
            .unwrap_or(raw.trim())
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .trim()
            .to_string();
        Ok(cleaned)
    }

    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, MeterError> {
        self.prepare_for_queries()?;
        let mut errors = Vec::new();
        for _ in 0..32 {
            let errstr = self
                .session
                .query("ERRSTR?", self.io_timeout.max(Duration::from_secs(15)))?;
            let cleaned = errstr
                .trim()
                .strip_prefix("ERRSTR ")
                .unwrap_or(errstr.trim());
            let Some((code_part, msg_part)) = cleaned.split_once(',') else {
                break;
            };
            let Ok(code) = code_part.trim().parse::<i32>() else {
                break;
            };
            if code == 0 {
                break;
            }
            errors.push((code, msg_part.trim().trim_matches('"').to_string()));
        }
        Ok(errors)
    }

    pub fn initialize_for_metrology(&mut self, nplc: f64) -> Result<(), MeterError> {
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        self.session.clear()?;
        if !is_sim {
            std::thread::sleep(Duration::from_millis(50));
        }
        let t = self.io_timeout.max(Duration::from_secs(15));
        self.session.write("PRESET NORM", t)?;
        if !is_sim {
            std::thread::sleep(Duration::from_millis(100));
        }
        // `PRESET NORM` resets EOI framing and arms `TARM AUTO` + `TRIG SYN`. Set `END ALWAYS`
        // and `TARM HOLD` immediately before switching `TRIG AUTO` so no autonomous conversion
        // starts while configuring measurement parameters.
        self.session.write("END ALWAYS", t)?;
        self.session.write("TARM HOLD", t)?;
        self.session.write("OFORMAT ASCII", t)?;
        self.session.write("QFORMAT NORM", t)?;
        self.session.write("MEM OFF", t)?;
        self.session.write("AZERO ON", t)?;
        self.session.write("FIXEDZ OFF", t)?;
        self.session.write("TRIG AUTO", t)?;
        self.session.write("NRDGS 1,AUTO", t)?;
        self.session.write("DCV 10", t)?;
        self.session.write(&format!("NPLC {nplc}"), t)?;
        self.session.write("NDIG 9", t)?;
        self.bus_prepared = true;
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.nplc = nplc;
        self.live_state.active_function = "DCV".to_string();
        self.live_state.meter_range = 10.0;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    pub fn query_temp_c(&mut self) -> Result<f64, MeterError> {
        self.prepare_for_queries()?;
        let raw = self
            .session
            .query("TEMP?", self.io_timeout.max(Duration::from_secs(15)))?;
        let cleaned = raw
            .trim()
            .strip_prefix("TEMP ")
            .or_else(|| raw.trim().strip_prefix("TEMP"))
            .unwrap_or(raw.trim())
            .trim();
        let temp = cleaned
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("TEMP? parse error ({raw:?}): {e}")))?;
        self.live_state.internal_temp_c = Some(temp);
        self.live_state.updated_at = Utc::now();
        Ok(temp)
    }

    pub fn query_terminals_front(&mut self) -> Result<bool, MeterError> {
        self.prepare_for_queries()?;
        let raw = self
            .session
            .query("TERM?", self.io_timeout.max(Duration::from_secs(15)))?;
        let cleaned = raw
            .trim()
            .strip_prefix("TERM ")
            .or_else(|| raw.trim().strip_prefix("TERM"))
            .unwrap_or(raw.trim())
            .trim();
        match cleaned {
            "1" => Ok(true),
            "2" => Ok(false),
            "0" => Err(MeterError::Parse("Terminals are Open (0)".to_string())),
            _ => Err(MeterError::Parse(format!(
                "TERM? returned unknown value: {}",
                cleaned
            ))),
        }
    }

    pub fn query_opt(&mut self) -> Result<String, MeterError> {
        self.prepare_for_queries()?;
        let raw = self
            .session
            .query("OPT?", self.io_timeout.max(Duration::from_secs(15)))?;
        Ok(raw
            .trim()
            .strip_prefix("OPT ")
            .unwrap_or(raw.trim())
            .trim()
            .to_string())
    }

    pub fn query_calnum(&mut self) -> Result<u32, MeterError> {
        self.prepare_for_queries()?;
        let raw = self
            .session
            .query("CALNUM?", self.io_timeout.max(Duration::from_secs(15)))?;
        let cleaned = raw
            .trim()
            .strip_prefix("CALNUM ")
            .unwrap_or(raw.trim())
            .trim();
        cleaned
            .parse::<u32>()
            .map_err(|e| MeterError::Parse(format!("CALNUM? parse error ({raw:?}): {e}")))
    }

    /// Queries an indexed calibration constant in `U132` (`CAL? <item>` or `CAL? <item>,<sub_sel>`),
    /// e.g. `query_cal_constant(72, None)` for the DCV 10 V A3 gain constant, `query_cal_constant(1, Some(1))`
    /// for the 40 kOhm internal standard, or `query_cal_constant(2, Some(1))` for the 7 V LTZ1000 standard.
    pub fn query_cal_constant(
        &mut self,
        item: u16,
        sub_sel: Option<u8>,
    ) -> Result<f64, MeterError> {
        self.query_cal_constant_with_timeout(
            item,
            sub_sel,
            self.io_timeout.max(Duration::from_secs(15)),
        )
    }

    pub fn query_cal_constant_with_timeout(
        &mut self,
        item: u16,
        sub_sel: Option<u8>,
        io_timeout: Duration,
    ) -> Result<f64, MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let cmd = match sub_sel {
            Some(s) => format!("CAL? {item},{s}"),
            None => format!("CAL? {item}"),
        };
        let reply = self.session.query(&cmd, t)?;
        let cleaned = reply
            .trim()
            .strip_prefix("CAL ")
            .unwrap_or(reply.trim())
            .trim();
        cleaned
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("{cmd} parse error ({reply:?}): {e}")))
    }

    /// Measures short-term DCV noise (RMS, peak-to-peak, 1-step Allan deviation) and optional
    /// `NPLC 1` vs `NPLC 100` aperture charge-injection offset on `range_v` (typically `10.0 V`
    /// with a low-thermal 4-wire short or stable DC reference attached).
    pub fn measure_dcv_noise_and_aperture_linearity(
        &mut self,
        range_v: f64,
        primary_nplc: f64,
        samples: usize,
        check_aperture_linearity: bool,
    ) -> Result<DcvStabilityProbe, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(15));
        let abs_r = range_v.abs().max(0.1);
        let n = samples.clamp(3, 200);
        let nplc = primary_nplc.clamp(0.1, 1000.0);

        self.session.write("MEM OFF", t)?;
        self.session.write("AZERO ON", t)?;
        self.session.write("FIXEDZ OFF", t)?;
        self.session.write("TRIG AUTO", t)?;
        self.session.write("NRDGS 1,AUTO", t)?;
        self.session.write(&format!("DCV {abs_r}"), t)?;
        self.session.write("TARM HOLD", t)?;

        self.session.write("NDIG 9", t)?;
        self.live_state.active_function = "DCV".to_string();
        self.live_state.meter_range = abs_r;

        let rdgs = self.read_burst_streaming(n, nplc, |_, _, _| {})?;
        let cnt = rdgs.len() as f64;
        let mean_v = rdgs.iter().sum::<f64>() / cnt;
        let var_v = if rdgs.len() >= 2 {
            rdgs.iter().map(|v| (v - mean_v).powi(2)).sum::<f64>() / (cnt - 1.0)
        } else {
            0.0
        };
        let rms_noise_v = var_v.sqrt();
        let rms_noise_ppm = (rms_noise_v / abs_r) * 1e6;
        let min_v = rdgs.iter().copied().fold(f64::INFINITY, f64::min);
        let max_v = rdgs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let pp_noise_ppm = ((max_v - min_v) / abs_r) * 1e6;

        let allan_dev_ppm = if rdgs.len() >= 2 {
            let pair_sum: f64 = rdgs
                .windows(2)
                .map(|w| {
                    let dy_ppm = ((w[1] - w[0]) / abs_r) * 1e6;
                    dy_ppm * dy_ppm
                })
                .sum();
            (pair_sum / (2.0 * ((rdgs.len() - 1) as f64))).sqrt()
        } else {
            0.0
        };

        let nplc1_vs_100_offset_ppm = if check_aperture_linearity {
            let ref_100_mean = if (nplc - 100.0).abs() <= 1.0 {
                mean_v
            } else {
                let r100 = self.read_burst_streaming(3, 100.0, |_, _, _| {})?;
                r100.iter().sum::<f64>() / (r100.len() as f64)
            };
            let r1 = self.read_burst_streaming(4, 1.0, |_, _, _| {})?;
            let mean_1 = r1.iter().sum::<f64>() / (r1.len() as f64);
            // Restore primary NPLC after probe
            let _ = self.session.write(&format!("NPLC {nplc}"), t);
            Some(((mean_1 - ref_100_mean) / abs_r) * 1e6)
        } else {
            None
        };

        let hardware_errors = self.drain_errors().unwrap_or_default();

        Ok(DcvStabilityProbe {
            range_v: abs_r,
            primary_nplc: nplc,
            sample_count: rdgs.len(),
            mean_v,
            rms_noise_v,
            rms_noise_ppm,
            pp_noise_ppm,
            allan_dev_ppm,
            nplc1_vs_100_offset_ppm,
            hardware_errors,
        })
    }

    pub fn run_acal(&mut self, kind: AcalKind) -> Result<f64, MeterError> {
        self.run_acal_cancellable(kind, || false)
    }

    pub fn run_acal_cancellable<S>(
        &mut self,
        kind: AcalKind,
        mut should_abort: S,
    ) -> Result<f64, MeterError>
    where
        S: FnMut() -> bool,
    {
        let timeout_secs = kind.timeout_secs();
        self.start_acal_nonblocking(kind, self.io_timeout.max(Duration::from_secs(15)))?;

        let start = std::time::Instant::now();
        let timeout = Duration::from_secs(timeout_secs);

        while start.elapsed() < timeout {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }
            if self.is_ready_for_instructions()? {
                let errs = self.drain_errors()?;
                if !errs.is_empty() {
                    return Err(MeterError::Errors(errs));
                }
                let temp = self.query_temp_c()?;
                self.live_state.last_acal_temp_c = Some(temp);
                return Ok(temp);
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        Err(MeterError::Transport(
            pandora_transport::TransportError::Timeout(timeout),
        ))
    }

    fn format_3458a_cal_cmd(value_str: &str, security_code: Option<&str>) -> String {
        match security_code
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")
        {
            Some(code) => format!("CAL {value_str},{code}"),
            None => format!("CAL {value_str}"),
        }
    }

    fn format_3458a_scal_cmd(value_str: &str, security_code: Option<&str>) -> String {
        match security_code
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")
        {
            Some(code) => format!("SCAL {value_str},{code}"),
            None => format!("SCAL {value_str}"),
        }
    }

    fn format_delay_cmd(delay_secs: f64) -> String {
        let clamped = if delay_secs.is_finite() {
            delay_secs.clamp(0.0, 6000.0)
        } else {
            0.2
        };
        // Format cleanly (e.g., `0.2`, `1.5`, `0`) without redundant trailing zeros
        let s = format!("{clamped:.4}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        format!("DELAY {}", if trimmed.is_empty() { "0" } else { trimmed })
    }

    /// Executes HP 3458A external zero offset adjustment (`CAL 0[,<security_code>]`, Calibration
    /// Manual `03458-90017`) with a 4-terminal low-thermal short connected to the active terminals.
    /// Timeout: `HP3458A_CAL_ZERO_TIMEOUT_SECS` (430 s).
    pub fn run_artifact_cal_zero(&mut self, security_code: Option<&str>) -> Result<(), MeterError> {
        self.prepare_for_queries()?;
        let _ = self.session.write("INBUF OFF", self.io_timeout);
        let cmd = Self::format_3458a_cal_cmd("0", security_code);
        let cal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_CAL_ZERO_TIMEOUT_SECS));
        self.session.write(&cmd, cal_t)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Executes HP 3458A external 10 V DC artifact gain adjustment (`CAL <exact_10v>[,<security_code>]`,
    /// Calibration Manual `03458-90017`) against a certified 10 V standard (e.g. Fluke 732B/C).
    /// Timeout: `HP3458A_CAL_10V_TIMEOUT_SECS` (180 s).
    pub fn run_artifact_cal_10v(
        &mut self,
        exact_volts: f64,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        if !exact_volts.is_finite() || !(9.5..=10.5).contains(&exact_volts) {
            return Err(MeterError::InputLimitExceeded(format!(
                "3458A 10 V artifact value {exact_volts} V must lie within 9.5..=10.5 V"
            )));
        }
        self.prepare_for_queries()?;
        let _ = self.session.write("INBUF OFF", self.io_timeout);
        let cmd = Self::format_3458a_cal_cmd(&format!("{exact_volts:.8}"), security_code);
        let cal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_CAL_10V_TIMEOUT_SECS));
        self.session.write(&cmd, cal_t)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Executes HP 3458A external 10 kOhm 4-wire resistance adjustment (`CAL <exact_10k>[,<security_code>]`,
    /// Calibration Manual `03458-90017`) with default `OCOMP ON` and `DELAY 0.2`.
    pub fn run_artifact_cal_10k(
        &mut self,
        exact_ohms: f64,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        self.run_artifact_cal_10k_with_options(exact_ohms, true, 0.2, security_code)
    }

    /// Executes HP 3458A external 10 kOhm 4-wire resistance adjustment (`03458-90017`), ALWAYS
    /// sending `OCOMP ON|OFF` and `DELAY <x.x>` immediately before `CAL <exact_ohms>[,<code>]`
    /// to reset any prior meter state. Timeout: `HP3458A_CAL_10K_TIMEOUT_SECS` (680 s).
    pub fn run_artifact_cal_10k_with_options(
        &mut self,
        exact_ohms: f64,
        ocomp_on: bool,
        delay_secs: f64,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        if !exact_ohms.is_finite() || !(9_500.0..=10_500.0).contains(&exact_ohms) {
            return Err(MeterError::InputLimitExceeded(format!(
                "3458A 10 kOhm artifact value {exact_ohms} Ohm must lie within 9500..=10500 Ohm"
            )));
        }
        if !delay_secs.is_finite() || !(0.0..=6000.0).contains(&delay_secs) {
            return Err(MeterError::InputLimitExceeded(format!(
                "3458A DELAY value {delay_secs} s must lie within 0.0..=6000.0 s"
            )));
        }
        self.prepare_for_queries()?;
        let _ = self.session.write("INBUF OFF", self.io_timeout);
        let ocomp_cmd = if ocomp_on { "OCOMP ON" } else { "OCOMP OFF" };
        let delay_cmd = Self::format_delay_cmd(delay_secs);
        self.session.write(ocomp_cmd, self.io_timeout)?;
        self.session.write(&delay_cmd, self.io_timeout)?;
        self.ocomp_active_now = ocomp_on;
        self.live_state.ocomp_on = ocomp_on;
        self.live_state.delay_secs = Some(delay_secs);

        let cmd = Self::format_3458a_cal_cmd(&format!("{exact_ohms:.5}"), security_code);
        let cal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_CAL_10K_TIMEOUT_SECS));
        self.session.write(&cmd, cal_t)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Executes an HP 3458A High-Frequency AC Service Calibration step (`SCAL <val>[,<security_code>]`,
    /// Calibration Manual `03458-90017` p. 32 & p. 76). Valid `value_token`: `"1E5"`, `"10"`, `"1"`, `".1"`, `"0.1"`.
    pub fn run_artifact_scal(
        &mut self,
        value_token: &str,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        let tok = value_token.trim().to_ascii_uppercase();
        let canonical = match tok.as_str() {
            "1E5" | "100000" => "1E5",
            "10" => "10",
            "1" => "1",
            ".1" | "0.1" => ".1",
            _ => {
                return Err(MeterError::InputLimitExceeded(format!(
                    "Invalid 3458A SCAL parameter `{value_token}` (expected 1E5, 10, 1, or .1)"
                )));
            }
        };
        self.prepare_for_queries()?;
        let _ = self.session.write("INBUF OFF", self.io_timeout);
        let cmd = Self::format_3458a_scal_cmd(canonical, security_code);
        let scal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_SCAL_TIMEOUT_SECS));
        self.session.write(&cmd, scal_t)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Writes a validated alphanumeric calibration stamp (up to 75 printable ASCII chars,
    /// `03458-90017` p. 74) into 3458A CalRAM via `CALSTR`.
    pub fn write_calstr(
        &mut self,
        message: &str,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        let validated = validate_3458a_calstr(message).map_err(MeterError::InputLimitExceeded)?;
        self.prepare_for_queries()?;
        let cmd = match security_code
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")
        {
            Some(code) => format!("CALSTR '{validated}',{code}"),
            None => format!("CALSTR '{validated}'"),
        };
        self.session.write(&cmd, self.io_timeout)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Starts `ACAL` asynchronously via `INBUF ON` (`03458-90014`) so the 3458A immediately
    /// releases the GPIB handshake and multiple 3458As on the same gateway can run `ACAL` in
    /// parallel without tying up the bus or holding a 14-minute VXI-11 RPC call open.
    pub fn start_acal_nonblocking(
        &mut self,
        kind: AcalKind,
        io_timeout: Duration,
    ) -> Result<(), MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let cmd = match kind {
            AcalKind::DcVolts => "ACAL DCV",
            AcalKind::Ohms => "ACAL OHMS",
            AcalKind::Ac => "ACAL AC",
            AcalKind::All => "ACAL ALL",
        };
        self.session.write("INBUF ON", t)?;
        self.session.write(cmd, t)?;
        Ok(())
    }

    /// Configures the HP 3458A once for timed parallel datalogger sampling (`END ALWAYS`,
    /// `TARM HOLD`, `OFORMAT ASCII`, `QFORMAT NORM`, `MEM OFF`, `AZERO ON`, `TRIG AUTO`,
    /// `NRDGS 1,AUTO`, `NDIG 9`, `FIXEDZ`, `OCOMP`, `DELAY`, optional `SETACV` + `ACBAND`,
    /// `<FUNC> <RANGE|AUTO>`, and `APER` or `NPLC`).
    #[allow(clippy::too_many_arguments)]
    pub fn configure_for_datalogger(
        &mut self,
        func_cmd: &str,
        range: Option<f64>,
        nplc: f64,
        ocomp_on: bool,
        delay_on: bool,
        delay_secs: f64,
        fixedz_10m: bool,
        acv_mode_cmd: &str,
        aperture_secs: f64,
        acband_low_hz: f64,
        acband_high_hz: f64,
    ) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.session.write("END ALWAYS", t)?;
        self.session.write("TARM HOLD", t)?;
        self.session.write("OFORMAT ASCII", t)?;
        self.session.write("QFORMAT NORM", t)?;
        self.session.write("MEM OFF", t)?;
        self.session.write("AZERO ON", t)?;
        self.session.write("TRIG AUTO", t)?;
        self.session.write("NRDGS 1,AUTO", t)?;
        self.session.write("NDIG 9", t)?;

        let func_up = func_cmd.trim().to_ascii_uppercase();
        let range_cmd = match range {
            Some(r) if r.is_finite() && r > 0.0 && func_up != "FREQ" => format!("{func_up} {r}"),
            _ => format!("{func_up} AUTO"),
        };
        self.session.write(&range_cmd, t)?;
        self.session.write(
            if fixedz_10m {
                "FIXEDZ ON"
            } else {
                "FIXEDZ OFF"
            },
            t,
        )?;
        self.session
            .write(if ocomp_on { "OCOMP ON" } else { "OCOMP OFF" }, t)?;
        let delay_cmd = if delay_on {
            Self::format_delay_cmd(delay_secs)
        } else {
            "DELAY 0".to_string()
        };
        self.session.write(&delay_cmd, t)?;

        if matches!(func_up.as_str(), "ACV" | "ACI") {
            let acv_cmd = match acv_mode_cmd.trim().to_ascii_uppercase().as_str() {
                "RNDM" | "RANDOM" => "SETACV RNDM",
                "ANA" | "ANALOG" => "SETACV ANA",
                _ => "SETACV SYNC",
            };
            self.session.write(acv_cmd, t)?;
            let lo = acband_low_hz.clamp(1.0, 10_000_000.0);
            let hi = acband_high_hz.clamp(lo, 10_000_000.0);
            self.session.write(&format!("ACBAND {lo:.1},{hi:.1}"), t)?;
            self.live_state.acv_mode = acv_cmd.to_string();
            self.live_state.acband_hz = Some((lo, hi));
        }

        if aperture_secs.is_finite() && aperture_secs > 0.0 {
            let ap = aperture_secs.clamp(5e-7, 1.0);
            self.session.write(&format!("APER {ap:.6}"), t)?;
        } else {
            let np = if nplc.is_finite() {
                nplc.clamp(0.0001, 1000.0)
            } else {
                10.0
            };
            self.session.write(&format!("NPLC {np}"), t)?;
            self.live_state.nplc = np;
        }

        self.bus_prepared = true;
        self.ocomp_active_now = ocomp_on;
        self.live_state.active_function = func_up;
        self.live_state.meter_range = range.unwrap_or(0.0);
        self.live_state.ocomp_on = ocomp_on;
        self.live_state.delay_secs = delay_on.then_some(delay_secs);
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Arms a single non-blocking integration (`INBUF ON` + `TARM SGL`) so multiple 3458A meters
    /// can integrate in parallel before readback.
    pub fn arm_datalogger_trigger(&mut self) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.session.write("INBUF ON", t)?;
        self.session.write("TARM SGL", t)?;
        Ok(())
    }

    /// Returns `true` when the 3458A IEEE-488 Status Byte indicates either Data Available (`0x80`)
    /// or Ready for Instructions (`0x10`).
    pub fn is_datalogger_reading_ready(&mut self) -> Result<bool, MeterError> {
        let stb = self.session.read_stb()?;
        Ok((stb & 0x80) != 0 || (stb & 0x10) != 0)
    }

    /// Reads back the ASCII floating-point value from a previously triggered datalogger sample.
    pub fn fetch_datalogger_reading(&mut self, read_timeout: Duration) -> Result<f64, MeterError> {
        let t = read_timeout.max(self.io_timeout);
        let raw = self.session.read_to_eoi(t)?;
        let val = raw
            .trim()
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("Datalogger reading parse ({raw:?}): {e}")))?;
        if !val.is_finite() || val.abs() >= 9.9e37 {
            return Err(MeterError::Overload);
        }
        self.live_state.latest_reading = Some(val);
        self.live_state.updated_at = Utc::now();
        Ok(val)
    }

    /// Checks IEEE-488 Status Byte bit 4 (`0x10` = Ready for Instructions on HP 3458A).
    pub fn is_ready_for_instructions(&mut self) -> Result<bool, MeterError> {
        let stb = self.session.read_stb()?;
        Ok((stb & 0x10) != 0)
    }

    /// Reads the standard multi-domain 3458A `CAL?` constant suite after `ACAL` completes,
    /// returning `(temp_c, cal72, cal73, cal_40k, cal_7v, calnum, extra_constants, errors)`.
    #[allow(clippy::type_complexity)]
    pub fn read_post_acal_suite(
        &mut self,
        io_timeout: Duration,
    ) -> Result<
        (
            f64,
            f64,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<u32>,
            BTreeMap<String, f64>,
            Vec<(i32, String)>,
        ),
        MeterError,
    > {
        let t = io_timeout.max(Duration::from_secs(2));
        self.bus_prepared = true;
        let _ = self.session.write("INBUF OFF", t);
        let mut errs = self.drain_errors()?;
        let temp_c = self.query_temp_c()?;
        self.live_state.last_acal_temp_c = Some(temp_c);

        let cal72 = self.query_cal_constant_with_timeout(72, None, t)?;
        let cal73 = self.query_cal_constant_with_timeout(73, None, t).ok();
        let cal_40k = self.query_cal_constant_with_timeout(1, Some(1), t).ok();
        let cal_7v = self.query_cal_constant_with_timeout(2, Some(1), t).ok();
        let calnum = self.query_calnum().ok();

        let mut extra = BTreeMap::new();
        // Standard 3458A multi-domain health constants (`03458-90014` / `03458-90017`):
        // 70 = DCV 100 mV gain, 71 = DCV 1 V gain, 78 = OHM 10 kOhm gain, 79 = OHM 100 kOhm gain,
        // 87 = 10 kOhm OCOMP gain, 97 = DCI 1 mA gain,
        // 175 = ACAL DCV Temp, 176 = ACAL Ohms Temp, 177 = ACAL ACV Temp, 59 = Ext 10V Cal Temp.
        for &(key, idx) in &[
            ("CAL70_DCV100mV", 70u16),
            ("CAL71_DCV1V", 71),
            ("CAL78_R10k", 78),
            ("CAL79_R100k", 79),
            ("CAL87_R10kO", 87),
            ("CAL97_DCI1mA", 97),
            ("CAL175_ACAL_DCV_TEMP", 175),
            ("CAL176_ACAL_OHMS_TEMP", 176),
            ("CAL177_ACAL_AC_TEMP", 177),
            ("CAL59_CAL10V_TEMP", 59),
        ] {
            if let Ok(val) = self.query_cal_constant_with_timeout(idx, None, t) {
                if val.is_finite() {
                    extra.insert(key.to_string(), val);
                }
            }
        }
        // Drain any non-fatal constant query error (106 = parameter out of range, 105 = undefined param)
        // on older firmware revisions so the error register stays clean.
        if let Ok(post_errs) = self.drain_errors() {
            for (code, msg) in post_errs {
                if code != 105 && code != 106 {
                    errs.push((code, msg));
                }
            }
        }

        Ok((temp_c, cal72, cal73, cal_40k, cal_7v, calnum, extra, errs))
    }

    pub fn configure_measurement(
        &mut self,
        func: CalFunction,
        range_val: f64,
    ) -> Result<(), MeterError> {
        self.configure_measurement_with_freq(func, range_val, Some(1000.0))
    }

    /// Configures measurement mode, optional explicit HP 3458A range override (including all
    /// `100 nA`..`1 A` `DCI` ranges), and AC frequency band, verifying `FUNC?` readback.
    pub fn configure_measurement_with_range(
        &mut self,
        func: CalFunction,
        nominal_val: f64,
        range_override: Option<f64>,
        freq_hz: Option<f64>,
    ) -> Result<f64, MeterError> {
        if !nominal_val.is_finite() {
            return Err(MeterError::InputLimitExceeded(format!(
                "non-finite nominal measurement value {nominal_val}"
            )));
        }
        if let Some(ovr) = range_override.filter(|r| r.is_finite() && *r > 0.0) {
            let snapped = covering_3458a_range(func, ovr.abs());
            let max_cap = match func {
                CalFunction::DcVolts if snapped >= 999.0 => {
                    pandora_transport::HP3458A_MAX_DCV_VOLTS
                }
                CalFunction::AcVolts | CalFunction::WidebandAc if snapped >= 999.0 => {
                    pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS
                }
                CalFunction::DcCurrent | CalFunction::AcCurrent if snapped >= 0.99 => {
                    pandora_transport::HP3458A_MAX_DIRECT_AMPS
                }
                _ => snapped * 1.2,
            };
            if nominal_val.abs() > max_cap * (1.0 + 1e-6) {
                return Err(MeterError::InputLimitExceeded(format!(
                    "nominal input {nominal_val} exceeds overridden 3458A {} range capacity ({max_cap})",
                    format_3458a_range_label(func, snapped)
                )));
            }
            // Enforce terminal ceilings on both nominal_val and ovr (e.g. > 1.05 A -> CurrentExceedsDirectLimit)
            if matches!(func, CalFunction::DcCurrent | CalFunction::AcCurrent)
                && ovr.abs() > pandora_transport::HP3458A_MAX_DIRECT_AMPS
            {
                return Err(MeterError::CurrentExceedsDirectLimit(ovr.abs()));
            }
            self.configure_measurement_with_freq(func, snapped, freq_hz)?;
            let actual = self.live_state.meter_range;
            if (actual - snapped).abs() > snapped * 0.05 {
                return Err(MeterError::ConfigurationMismatch {
                    expected: format!(
                        "{} {}",
                        self.live_state.active_function,
                        format_3458a_range_label(func, snapped)
                    ),
                    actual: format!("{} {actual:E}", self.live_state.active_function),
                });
            }
            Ok(actual)
        } else {
            self.configure_measurement_with_freq(func, nominal_val, freq_hz)?;
            Ok(self.live_state.meter_range)
        }
    }

    pub fn configure_measurement_with_freq(
        &mut self,
        func: CalFunction,
        range_val: f64,
        freq_hz: Option<f64>,
    ) -> Result<(), MeterError> {
        if !range_val.is_finite() {
            return Err(MeterError::InputLimitExceeded(format!(
                "non-finite measurement range {range_val}"
            )));
        }
        let abs_r = range_val.abs();
        let f_hz = freq_hz
            .filter(|&f| f.is_finite() && f > 0.0)
            .unwrap_or(1000.0);

        // Enforce HP 3458A terminal limits BEFORE touching the GPIB bus so `CurrentExceedsDirectLimit`
        // and `InputLimitExceeded` trigger immediately without side effects.
        match func {
            CalFunction::DcVolts => {
                if abs_r > pandora_transport::HP3458A_MAX_DCV_VOLTS {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V DC exceeds HP 3458A ±{} V maximum rated input",
                        pandora_transport::HP3458A_MAX_DCV_VOLTS
                    )));
                }
            }
            CalFunction::AcVolts | CalFunction::WidebandAc => {
                let v_pk = abs_r * std::f64::consts::SQRT_2;
                let v_hz = abs_r * f_hz;
                if abs_r > pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS
                    || v_pk > pandora_transport::HP3458A_MAX_PEAK_VOLTS
                {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V RMS ({v_pk:.1} V pk) exceeds HP 3458A {} V RMS / {} V peak rating",
                        pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                        pandora_transport::HP3458A_MAX_PEAK_VOLTS
                    )));
                }
                if v_hz > pandora_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        pandora_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if abs_r > 120.0 && f_hz > pandora_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
            CalFunction::DcCurrent | CalFunction::AcCurrent => {
                if abs_r > pandora_transport::HP3458A_MAX_DIRECT_AMPS {
                    return Err(MeterError::CurrentExceedsDirectLimit(abs_r));
                }
            }
            CalFunction::Resistance2W | CalFunction::Resistance4W => {
                if abs_r > 1.2e9 {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} Ohm exceeds HP 3458A 1 GOhm resistance ceiling"
                    )));
                }
            }
        }

        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(15));
        let lfilter_cmd = if f_hz <= 50_000.0 {
            "LFILTER ON"
        } else {
            "LFILTER OFF"
        };
        let acband_cmd = if (f_hz - 1000.0).abs() < 1.0 {
            "ACBAND 900,1100".to_string()
        } else {
            let lo = (f_hz * 0.8).max(1.0).floor();
            let hi = (f_hz * 1.2).max(lo + 2.0).ceil();
            format!("ACBAND {lo:.0},{hi:.0}")
        };
        let expected_mode = match func {
            CalFunction::DcVolts => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("DCV {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                "DCV"
            }
            CalFunction::AcVolts | CalFunction::WidebandAc => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("ACV {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                self.session.write(lfilter_cmd, t)?;
                self.session.write(&acband_cmd, t)?;
                self.session.write("SETACV SYNC", t)?;
                "ACV"
            }
            CalFunction::DcCurrent => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("DCI {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                "DCI"
            }
            CalFunction::AcCurrent => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("ACI {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                self.session.write(lfilter_cmd, t)?;
                self.session.write(&acband_cmd, t)?;
                self.session.write("SETACV SYNC", t)?;
                "ACI"
            }
            CalFunction::Resistance2W | CalFunction::Resistance4W => {
                // HP 3458A Users Guide (`03458-90014`, Chapter 3 p. 62 & Appendix A p. 285):
                // Offset compensation (`OCOMP ON`) is supported on both 2-wire (`OHM`) and
                // 4-wire (`OHMF`) resistance, strictly on the `10 Ω` through `100 kΩ` ranges.
                let snapped_ohm_rng = covering_3458a_range(func, abs_r);
                let use_ocomp = matches!(self.ocomp_mode, MeterOcompMode::On)
                    && snapped_ohm_rng <= 100.0e3 * 1.05;
                let hpl_fn = if abs_r >= 1e7 || matches!(func, CalFunction::Resistance2W) {
                    "OHM"
                } else {
                    "OHMF"
                };

                if !use_ocomp {
                    self.session.write("OCOMP OFF", t)?;
                    if self.ocomp_active_now {
                        self.session.write("DELAY -1", t)?;
                        self.ocomp_active_now = false;
                    }
                }

                self.session.write(&format!("{hpl_fn} {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                if use_ocomp {
                    self.session.write("OCOMP ON", t)?;
                    let d = self.ocomp_delay_secs.clamp(0.0, 10.0);
                    self.session.write(&format!("DELAY {d:.3}"), t)?;
                    self.ocomp_active_now = true;
                }
                hpl_fn
            }
        };

        // Drain HPL error queue AND verify `FUNC?` readback before returning Ok so the Fluke
        // calibrator can never assert `OPER` against a 3458A stuck on a lower range or wrong mode!
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        let verified_range = self.verify_func_and_range(expected_mode, abs_r, t)?;
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.active_function = expected_mode.to_string();
        self.live_state.meter_range = verified_range;
        self.live_state.ocomp_on = self.ocomp_active_now;
        self.live_state.delay_secs = if self.ocomp_active_now {
            Some(self.ocomp_delay_secs)
        } else {
            None
        };
        if matches!(
            func,
            CalFunction::AcVolts | CalFunction::WidebandAc | CalFunction::AcCurrent
        ) {
            self.live_state.acv_mode = "SETACV SYNC".to_string();
            self.live_state.lfilter_on = f_hz <= 50_000.0;
            let (lo, hi) = if (f_hz - 1000.0).abs() < 1.0 {
                (900.0, 1100.0)
            } else {
                let lo = (f_hz * 0.8).max(1.0).floor();
                let hi = (f_hz * 1.2).max(lo + 2.0).ceil();
                (lo, hi)
            };
            self.live_state.acband_hz = Some((lo, hi));
        }
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    fn verify_func_and_range(
        &mut self,
        expected_mode: &str,
        required_input: f64,
        timeout: Duration,
    ) -> Result<f64, MeterError> {
        let raw = self.session.query("FUNC?", timeout)?;
        let cleaned = raw
            .trim()
            .strip_prefix("FUNC ")
            .or_else(|| raw.trim().strip_prefix("FUNC"))
            .unwrap_or(raw.trim())
            .trim();
        let Some((f_part, r_part)) = cleaned.split_once(',') else {
            return Err(MeterError::ConfigurationMismatch {
                expected: format!("{expected_mode} >= {required_input}"),
                actual: raw.trim().to_string(),
            });
        };
        let actual_mode = match f_part.trim().to_ascii_uppercase().as_str() {
            "1" | "DCV" => "DCV",
            "2" | "ACV" => "ACV",
            "3" | "ACDCV" => "ACDCV",
            "4" | "OHM" => "OHM",
            "5" | "OHMF" => "OHMF",
            "6" | "DCI" => "DCI",
            "7" | "ACI" => "ACI",
            "8" | "ACDCI" => "ACDCI",
            other => {
                return Err(MeterError::ConfigurationMismatch {
                    expected: format!("{expected_mode} >= {required_input}"),
                    actual: other.to_string(),
                });
            }
        };
        if actual_mode != expected_mode {
            return Err(MeterError::ConfigurationMismatch {
                expected: expected_mode.to_string(),
                actual: cleaned.to_string(),
            });
        }
        let active_range =
            r_part
                .trim()
                .parse::<f64>()
                .map_err(|_| MeterError::ConfigurationMismatch {
                    expected: format!("{expected_mode} >= {required_input}"),
                    actual: cleaned.to_string(),
                })?;
        if !active_range.is_finite() || active_range <= 0.0 {
            return Err(MeterError::ConfigurationMismatch {
                expected: format!("{expected_mode} >= {required_input}"),
                actual: cleaned.to_string(),
            });
        }
        let max_capacity = match expected_mode {
            "DCV" if active_range >= 999.0 => 1000.0,
            "ACV" if active_range >= 999.0 => 700.0,
            "DCI" | "ACI" if active_range >= 0.99 => 1.05,
            _ => active_range * 1.2,
        };
        if required_input > max_capacity * (1.0 + 1e-6) {
            return Err(MeterError::ConfigurationMismatch {
                expected: format!("{expected_mode} capacity >= {required_input}"),
                actual: format!("{actual_mode} range {active_range} (max {max_capacity})"),
            });
        }
        Ok(active_range)
    }

    /// Acquires `nreads` samples via `TARM SGL`, updating `live_state` and invoking
    /// `on_sample(idx, value, live_state)` immediately after every single reading arrives.
    pub fn read_burst_streaming<F>(
        &mut self,
        nreads: usize,
        nplc: f64,
        mut on_sample: F,
    ) -> Result<Vec<f64>, MeterError>
    where
        F: FnMut(usize, f64, &Meter3458ALiveState),
    {
        self.read_burst_streaming_cancellable(
            nreads,
            nplc,
            || false,
            |idx, val, st| {
                on_sample(idx, val, st);
                std::ops::ControlFlow::Continue(())
            },
        )
    }

    /// Acquires `nreads` samples via `TARM SGL`, updating `live_state` and invoking
    /// `on_sample(idx, value, live_state)` immediately after every single reading arrives.
    pub fn read_burst_streaming_cancellable<S, F>(
        &mut self,
        nreads: usize,
        nplc: f64,
        mut should_abort: S,
        mut on_sample: F,
    ) -> Result<Vec<f64>, MeterError>
    where
        S: FnMut() -> bool,
        F: FnMut(usize, f64, &Meter3458ALiveState) -> std::ops::ControlFlow<()>,
    {
        let t_cmd = self.io_timeout.max(Duration::from_secs(15));
        self.session.write(&format!("NPLC {nplc}"), t_cmd)?;
        self.session.write("NDIG 9", t_cmd)?;
        self.live_state.nplc = nplc;
        self.live_state.target_reads = nreads;
        self.live_state.current_read_index = 0;

        let ocomp_extra_ms = if self.ocomp_active_now {
            (self.ocomp_delay_secs * 2_500.0 + nplc * 50.0) as u64
        } else {
            0
        };
        let per_read_timeout = Duration::from_millis((nplc * 50.0 + 25_000.0) as u64)
            .saturating_add(Duration::from_millis(ocomp_extra_ms))
            .max(self.io_timeout);
        let mut readings = Vec::with_capacity(nreads);

        for i in 0..nreads {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }

            let mut valid_sample = None;
            let sample_start = std::time::Instant::now();
            for _attempt in 0..3 {
                self.session.write("TARM SGL", t_cmd)?;
                let raw = self.session.read_to_eoi(per_read_timeout)?;
                let parsed = raw.trim().parse::<f64>().map_err(|e| {
                    MeterError::Parse(format!("reading parse failed ({raw:?}): {e}"))
                })?;
                if parsed.abs() <= 1e30 {
                    valid_sample = Some(parsed);
                    break;
                }
            }
            let sample_ms = sample_start.elapsed().as_secs_f64() * 1000.0;
            let val = valid_sample.ok_or(MeterError::Overload)?;
            readings.push(val);

            let count = readings.len() as f64;
            let mean = readings.iter().sum::<f64>() / count;
            let (stdev, spread_ppm) = if readings.len() >= 2 {
                let var = readings.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1.0);
                let max = readings.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let min = readings.iter().copied().fold(f64::INFINITY, f64::min);
                let spread = if mean.abs() > 0.0 {
                    Some(((max - min) / mean.abs()) * 1e6)
                } else {
                    None
                };
                (Some(var.sqrt()), spread)
            } else {
                (None, None)
            };

            let mut sorted = readings.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let median = if sorted.is_empty() {
                0.0
            } else if sorted.len() % 2 == 0 {
                (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2.0
            } else {
                sorted[sorted.len() / 2]
            };

            self.live_state.current_read_index = i + 1;
            self.live_state.latest_reading = Some(val);
            self.live_state.rolling_mean = Some(mean);
            self.live_state.rolling_stdev = stdev;
            self.live_state.spread_ppm = spread_ppm;
            self.live_state.rolling_median = Some(median);
            self.live_state.rolling_min = Some(sorted.first().copied().unwrap_or(val));
            self.live_state.rolling_max = Some(sorted.last().copied().unwrap_or(val));
            self.live_state.measured_sample_ms = Some(sample_ms);
            self.live_state.updated_at = Utc::now();

            if on_sample(i, val, &self.live_state).is_break() {
                break;
            }
        }

        Ok(readings)
    }

    pub fn backup_cal_metadata_and_constants(
        &mut self,
        indices: &[u16],
    ) -> Result<Meter3458ABackup, MeterError> {
        let (id_string, firmware_rev) = self.identify()?;
        let t = self.io_timeout.max(Duration::from_secs(15));
        let calnum_raw = self.session.query("CALNUM?", t)?;
        let calnum = calnum_raw
            .trim()
            .strip_prefix("CALNUM ")
            .unwrap_or(calnum_raw.trim())
            .trim()
            .parse::<u32>()
            .map_err(|e| {
                MeterError::Parse(format!("Unreadable CALNUM? reply ({calnum_raw:?}): {e}"))
            })?;
        let calstr_raw = self.session.query("CALSTR?", t)?;
        let calstr = calstr_raw
            .trim()
            .strip_prefix("CALSTR ")
            .unwrap_or(calstr_raw.trim())
            .trim()
            .trim_matches('"')
            .to_string();
        let temp_c = self.query_temp_c()?;

        let mut constants = BTreeMap::new();
        for &idx in indices {
            let reply = self.session.query(&format!("CAL? {idx}"), t)?;
            let cleaned = reply
                .trim()
                .strip_prefix("CAL ")
                .unwrap_or(reply.trim())
                .trim();
            let v = cleaned.parse::<f64>().map_err(|e| {
                MeterError::Parse(format!("Unreadable CAL? {idx} reply ({reply:?}): {e}"))
            })?;
            if !v.is_finite() {
                return Err(MeterError::Parse(format!(
                    "Non-finite CAL? {idx} reply ({reply:?})"
                )));
            }
            constants.insert(idx, v);
        }

        Ok(Meter3458ABackup {
            captured_at_utc: Utc::now().to_rfc3339(),
            id_string,
            firmware_rev,
            calnum,
            calstr,
            temp_c,
            constants,
            nvram_u132_sha256: None,
        })
    }

    /// Performs a read-only GPIB `MREAD` dump of the 2 KB `U132` (`DS1220Y`) calibration NVRAM
    /// (`0x60000..0x60FFF` step 2 on the 3458A 68000 upper data bus `D8..D15`).
    /// Each `MREAD` returns a signed 16-bit big-endian word whose high byte holds the `U132` byte.
    pub fn dump_cal_nvram_u132<P>(&mut self, mut on_progress: P) -> Result<Vec<u8>, MeterError>
    where
        P: FnMut(usize, usize),
    {
        self.prepare_for_queries()?;
        let total = 2048usize;
        let mut image = Vec::with_capacity(total);
        let t = self.io_timeout.max(Duration::from_secs(15));

        for i in 0..total {
            let addr = 0x60000 + (i * 2);
            let resp = self.session.query(&format!("MREAD {addr}"), t)?;
            let cleaned = resp
                .trim()
                .strip_prefix("MREAD ")
                .unwrap_or(resp.trim())
                .trim();
            let word = cleaned.parse::<i32>().map_err(|e| {
                MeterError::Parse(format!("MREAD {addr:#X} parse error ({resp:?}): {e}"))
            })?;
            image.push(((word >> 8) & 0xFF) as u8);
            on_progress(i + 1, total);
        }
        Ok(image)
    }

    /// Reads all 253 HP 3458A calibration constants (`CAL? 1,1` .. `CAL? 253,1`) after preparing
    /// deterministic HPL query framing (`END ALWAYS`, `TARM HOLD`, `OFORMAT ASCII`, `QFORMAT NORM`).
    /// Sleeps `2 ms` between queries on physical buses (`0 ms` in simulation). If a particular
    /// index is unimplemented or times out on a given firmware revision, drains `ERRSTR?` and
    /// continues cleanly so every supported constant in `1..=253` is captured.
    pub fn dump_all_cal_constants_1_to_253(&mut self) -> Result<BTreeMap<u16, String>, MeterError> {
        self.dump_all_cal_constants_1_to_253_cancellable(|| false)
    }

    pub fn dump_all_cal_constants_1_to_253_cancellable<S>(
        &mut self,
        mut should_abort: S,
    ) -> Result<BTreeMap<u16, String>, MeterError>
    where
        S: FnMut() -> bool,
    {
        let t = self.io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let _ = self.session.write("INBUF OFF", t);
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        let mut constants = BTreeMap::new();

        for idx in 1u16..=253u16 {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }
            let cmd = format!("CAL? {idx},1");
            match self.session.query(&cmd, t) {
                Ok(reply) => {
                    let cleaned = reply
                        .trim()
                        .strip_prefix("CAL ")
                        .unwrap_or(reply.trim())
                        .trim()
                        .to_string();
                    if !cleaned.is_empty() {
                        constants.insert(idx, cleaned);
                    }
                }
                Err(_) => {
                    let _ = self.session.clear();
                    let _ = self.session.write("END ALWAYS", t);
                    let _ = self.session.write("TARM HOLD", t);
                    let _ = self.session.write("OFORMAT ASCII", t);
                    let _ = self.session.write("QFORMAT NORM", t);
                    let _ = self.drain_errors();
                }
            }
            if !is_sim {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let _ = self.drain_errors();
        Ok(constants)
    }

    /// Associated helper forwarding to [`save_all_cal_constants_dsv`] so callers holding only
    /// `Hp3458ADriver` can persist both the per-ACAL snapshot `.dsv` and rolling history `.dsv`.
    pub fn save_all_cal_constants_dsv(
        dir: &std::path::Path,
        slot_label: &str,
        id_str: &str,
        rev: &str,
        temp_c: Option<f64>,
        constants: &BTreeMap<u16, String>,
    ) -> std::io::Result<std::path::PathBuf> {
        save_all_cal_constants_dsv(dir, slot_label, id_str, rev, temp_c, constants)
    }

    /// Convenience wrapper that dumps `CAL? 1,1` .. `CAL? 253,1`, writes both the timestamped
    /// snapshot `.dsv` and rolling `<slot>_cal_constants_history.dsv`, and returns `(snapshot_path, constants)`.
    pub fn dump_and_save_all_cal_constants_dsv<S>(
        &mut self,
        dir: &std::path::Path,
        slot_label: &str,
        id_str: &str,
        rev: &str,
        temp_c: Option<f64>,
        should_abort: S,
    ) -> Result<(std::path::PathBuf, BTreeMap<u16, String>), MeterError>
    where
        S: FnMut() -> bool,
    {
        let constants = self.dump_all_cal_constants_1_to_253_cancellable(should_abort)?;
        let snapshot_path =
            save_all_cal_constants_dsv(dir, slot_label, id_str, rev, temp_c, &constants)
                .map_err(|e| MeterError::Parse(format!("253-constant DSV I/O error: {e}")))?;
        Ok((snapshot_path, constants))
    }

    /// Queries the HP 3458A `AUXERR?` auxiliary hardware error register and decodes all active bits.
    pub fn query_auxerr(&mut self) -> Result<(u16, Vec<&'static str>), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.prepare_for_queries_with_timeout(t)?;
        let raw = self.session.query("AUXERR?", t)?;
        let cleaned = raw
            .trim()
            .strip_prefix("AUXERR ")
            .or_else(|| raw.trim().strip_prefix("AUXERR"))
            .unwrap_or(raw.trim())
            .trim();
        let bits = cleaned
            .parse::<u16>()
            .map_err(|e| MeterError::Parse(format!("Unreadable AUXERR? reply ({raw:?}): {e}")))?;
        Ok((bits, decode_auxerr_bits(bits)))
    }

    /// Hard Reset All sequence for HP / Agilent / Keysight 3458A (HPL, non-SCPI):
    /// `clear()` -> `RESET` (never `*RST`).
    pub fn emergency_reset_all(&mut self) -> Result<(), MeterError> {
        let t = Duration::from_secs(5);
        let mut first_err: Option<MeterError> = None;
        if let Err(e) = self.session.clear() {
            first_err = Some(MeterError::Transport(e));
        }
        if let Err(e) = self.session.write("RESET", t) {
            if first_err.is_none() {
                first_err = Some(MeterError::Transport(e));
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Reads a complete HP 3458A service footprint & condition snapshot (`ID?`, `REV?`, `OPT?`,
    /// `TEMP?`, `CALSTR?`, `CALNUM?`, `AUXERR?`, `ERRSTR?`, `CAL? 2941` overloads, `CAL? 2,1`,
    /// `CAL? 1,1`, `CAL? 72`).
    pub fn read_service_footprint(&mut self) -> Result<Hp3458AFootprint, MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        let (id_str, rev_str) = self.identify_with_timeout(t)?;
        let opt_raw = self.session.query("OPT?", t).unwrap_or_default();
        let opt_str = opt_raw
            .trim()
            .strip_prefix("OPT ")
            .unwrap_or(opt_raw.trim())
            .trim()
            .to_string();
        let temp_c = self.query_temp_c().ok();
        let calstr = self.query_calstr_with_timeout(t).unwrap_or_default();
        let calnum = self.session.query("CALNUM?", t).ok().and_then(|s| {
            s.trim()
                .strip_prefix("CALNUM ")
                .unwrap_or(s.trim())
                .trim()
                .parse::<u32>()
                .ok()
        });
        let parse_cal_f64 = |sess: &mut dyn GpibSession, q: &str| -> Option<f64> {
            sess.query(q, t).ok().and_then(|s| {
                s.trim()
                    .strip_prefix("CAL ")
                    .unwrap_or(s.trim())
                    .trim()
                    .parse::<f64>()
                    .ok()
            })
        };
        let overloads_2941 = parse_cal_f64(&mut *self.session, "CAL? 2941");
        let cal_7v_ref = parse_cal_f64(&mut *self.session, "CAL? 2,1");
        let cal_40k_ohm = parse_cal_f64(&mut *self.session, "CAL? 1,1");
        let cal_72 = parse_cal_f64(&mut *self.session, "CAL? 72");
        let (auxerr_raw, auxerr_decoded) = self.query_auxerr().unwrap_or((0, Vec::new()));
        let errors = self.drain_errors().unwrap_or_default();

        Ok(Hp3458AFootprint {
            captured_at_utc: Utc::now().to_rfc3339(),
            id_str,
            rev_str,
            opt_str,
            temp_c,
            calstr,
            calnum,
            overloads_2941,
            cal_7v_ref,
            cal_40k_ohm,
            cal_72,
            auxerr_raw,
            auxerr_decoded: auxerr_decoded.into_iter().map(str::to_string).collect(),
            errors,
        })
    }

    /// Executes the HP 3458A built-in `TEST` self-test (~80 s on hardware), waits for completion
    /// via IEEE-488 STB Ready (`0x10`), and returns `(auxerr_bits, auxerr_decoded, errstr_queue)`.
    #[allow(clippy::type_complexity)]
    pub fn run_self_test_cancellable<S, P>(
        &mut self,
        mut should_abort: S,
        mut on_progress: P,
    ) -> Result<(u16, Vec<&'static str>, Vec<(i32, String)>), MeterError>
    where
        S: FnMut() -> bool,
        P: FnMut(f32, &str),
    {
        let t = self.io_timeout.max(Duration::from_secs(10));
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        self.prepare_for_queries_with_timeout(t)?;
        let _ = self.drain_errors();
        let _ = self.query_auxerr();
        on_progress(0.05, "Sending TEST command to HP 3458A...");
        self.session.write("TEST", t)?;

        if !is_sim {
            let total_wait_secs = 85u64;
            let start = std::time::Instant::now();
            loop {
                if should_abort() {
                    return Err(MeterError::Cancelled);
                }
                let elapsed = start.elapsed().as_secs();
                let frac = ((elapsed as f32) / (total_wait_secs as f32)).clamp(0.05, 0.92);
                on_progress(
                    frac,
                    &format!(
                        "Running HP 3458A Self-Test (TEST)... {elapsed}s / ~{total_wait_secs}s"
                    ),
                );
                if elapsed >= 5 {
                    if let Ok(true) = self.is_ready_for_instructions() {
                        break;
                    }
                }
                if elapsed >= 150 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }

        on_progress(0.95, "Reading AUXERR? and draining ERRSTR? fault queue...");
        let (aux_bits, aux_decoded) = self.query_auxerr().unwrap_or((0, Vec::new()));
        let errors = self.drain_errors()?;
        on_progress(1.0, "Self-Test complete.");
        Ok((aux_bits, aux_decoded, errors))
    }

    /// Configures HP 3458A into Synchronous ACV diagnostic mode (`SETACV SYNC`, `ACV`, `NPLC 10`)
    /// useful for verifying A2 AC converter PCBA operation per service diagnostics.
    pub fn set_acv_sync_diagnostic(&mut self) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.prepare_for_queries_with_timeout(t)?;
        self.session.write("SETACV SYNC", t)?;
        self.session.write("FUNC ACV,AUTO", t)?;
        self.session.write("NPLC 10", t)?;
        Ok(())
    }

    fn mread_u16_word(&mut self, addr: u32) -> Result<u16, MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        let resp = self.session.query(&format!("MREAD {addr}"), t)?;
        let cleaned = resp
            .trim()
            .strip_prefix("MREAD ")
            .unwrap_or(resp.trim())
            .trim();
        let signed = cleaned.parse::<i32>().map_err(|e| {
            MeterError::Parse(format!("MREAD {addr:#X} parse error ({resp:?}): {e}"))
        })?;
        if !(-32768..=32767).contains(&signed) {
            return Err(MeterError::Parse(format!(
                "MREAD {addr:#X} out of signed 16-bit range: {signed}"
            )));
        }
        Ok(signed as u16)
    }

    fn mwrite_u16_word(&mut self, addr: u32, word: u16) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        let signed = word as i16;
        self.session.write(&format!("MWRITE {addr},{signed}"), t)?;
        if !matches!(self.session.endpoint(), EndpointConfig::Simulated { .. }) {
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    fn mwrite_u16_words(&mut self, start_addr: u32, words: &[u16]) -> Result<(), MeterError> {
        let mut addr = start_addr;
        for &w in words {
            self.mwrite_u16_word(addr, w)?;
            addr += 2;
        }
        Ok(())
    }

    fn set_calram_nmi_magic(&mut self, cfg: CalRamFirmwareConfig) -> Result<(), MeterError> {
        self.mwrite_u16_word(cfg.magic_deaf_addr, 0xDEAF)?;
        self.mwrite_u16_word(cfg.magic_bad1_addr, 0xBAD1)?;
        self.mwrite_u16_word(cfg.magic_deaf_addr + 2, 0x0ACE)?;
        self.mwrite_u16_word(cfg.magic_bad1_addr + 2, 0xBEAD)?;
        Ok(())
    }

    fn install_calram_single_word_callback(&mut self) -> Result<(), MeterError> {
        // 68000 callback at 0x12A100: MOVEP.W D2,0(A0); RTS
        self.mwrite_u16_words(CALRAM_CALLBACK_BASE, &[0x0588, 0x0000, 0x4E75])
    }

    fn run_calram_jsr(&mut self, addr: u32, wait_ms: u64) -> Result<bool, MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(15));
        self.session.write(&format!("JSR {addr}"), t)?;
        if !matches!(self.session.endpoint(), EndpointConfig::Simulated { .. }) {
            std::thread::sleep(Duration::from_millis(wait_ms));
        }
        let err = self.session.query("ERRSTR?", t)?;
        Ok(err.to_ascii_uppercase().contains("NO ERROR"))
    }

    /// Non-destructive CalRAM write mechanism verification: reads the first 2 bytes of `U132`
    /// (`0x60000` & `0x60002`), writes that exact same word back via the firmware-specific
    /// Level-7 NMI callback, and verifies `ERRSTR?` is clean and the bytes are unchanged.
    pub fn test_write_calram_u132(&mut self) -> Result<(u8, u16), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        let (id_str, rev_str) = self.identify_with_timeout(t)?;
        if !id_str.to_ascii_uppercase().contains("3458") {
            return Err(MeterError::Parse(format!(
                "Connected instrument did not identify as HP 3458A: {id_str}"
            )));
        }
        let fw_major = parse_3458a_firmware_major(&rev_str).map_err(MeterError::Parse)?;
        let cfg = CalRamFirmwareConfig::for_firmware_major(fw_major).map_err(MeterError::Parse)?;

        let b0 = (self.mread_u16_word(CALRAM_BASE_ADDR)? >> 8) as u8;
        let b1 = (self.mread_u16_word(CALRAM_BASE_ADDR + 2)? >> 8) as u8;
        let orig_word = ((u16::from(b0)) << 8) | u16::from(b1);

        let _ = self.drain_errors();
        self.set_calram_nmi_magic(cfg)?;
        self.install_calram_single_word_callback()?;

        let mut code = Vec::with_capacity(32);
        code.push(0x4E45); // TRAP #5
        code.push(0x343C); // MOVE.W #orig_word,D2
        code.push(orig_word);
        code.push(0x207C); // MOVEA.L #0x60000,A0
        code.push((CALRAM_BASE_ADDR >> 16) as u16);
        code.push((CALRAM_BASE_ADDR & 0xFFFF) as u16);
        cfg.append_callback_setup(&mut code);
        cfg.append_nmi_trigger(&mut code);
        code.push(0x4E75); // RTS

        self.mwrite_u16_words(CALRAM_CODE_BASE, &code)?;
        let ok = self.run_calram_jsr(CALRAM_CODE_BASE, 1500)?;
        if !ok {
            return Err(MeterError::Parse(
                "HP 3458A reported an error during CalRAM Test Write JSR".to_string(),
            ));
        }

        let vb0 = (self.mread_u16_word(CALRAM_BASE_ADDR)? >> 8) as u8;
        let vb1 = (self.mread_u16_word(CALRAM_BASE_ADDR + 2)? >> 8) as u8;
        let after_word = ((u16::from(vb0)) << 8) | u16::from(vb1);
        if after_word != orig_word {
            return Err(MeterError::Parse(format!(
                "CalRAM Test Write readback mismatch: expected {orig_word:#06X}, got {after_word:#06X}"
            )));
        }
        Ok((fw_major, orig_word))
    }

    /// Writes a validated 2048-byte `U132` CalRAM image to the HP 3458A using the safe 4-phase
    /// staged Settings-RAM + Level-7 NMI block procedure (checksum words written last).
    /// Requires `WriteGateMode::Meter3458ACalRamWriteUnlocked`.
    pub fn write_calram_u132_cancellable<S, P>(
        &mut self,
        image: &[u8],
        mut should_abort: S,
        mut on_progress: P,
    ) -> Result<(), MeterError>
    where
        S: FnMut() -> bool,
        P: FnMut(f32, &str),
    {
        validate_calram_image(image).map_err(MeterError::Parse)?;
        let t = self.io_timeout.max(Duration::from_secs(10));
        let (id_str, rev_str) = self.identify_with_timeout(t)?;
        if !id_str.to_ascii_uppercase().contains("3458") {
            return Err(MeterError::Parse(format!(
                "Connected instrument did not identify as HP 3458A: {id_str}"
            )));
        }
        let fw_major = parse_3458a_firmware_major(&rev_str).map_err(MeterError::Parse)?;
        let cfg = CalRamFirmwareConfig::for_firmware_major(fw_major).map_err(MeterError::Parse)?;

        // Phase 1: Stage all 1024 words in Settings RAM (0x127200..0x1279FE).
        for word_idx in 0..1024usize {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }
            let w = ((u16::from(image[word_idx * 2])) << 8) | u16::from(image[word_idx * 2 + 1]);
            self.mwrite_u16_word(CALRAM_DATA_BASE + (word_idx as u32) * 2, w)?;
            if word_idx % 16 == 0 {
                on_progress(
                    (word_idx as f32 / 1024.0) * 0.50,
                    &format!("Phase 1/4: Staging CalRAM in Settings RAM ({word_idx}/1024 words)"),
                );
            }
        }

        // Phase 2: Re-write the 3 staging words known to be disturbed by a 3458A background task
        // during long staging transfers, and install the 68000 single-word callback.
        on_progress(
            0.50,
            "Phase 2/4: Refreshing disturbed staging words & installing callback...",
        );
        for &word_idx in &[473usize, 509, 511] {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }
            let w = ((u16::from(image[word_idx * 2])) << 8) | u16::from(image[word_idx * 2 + 1]);
            self.mwrite_u16_word(CALRAM_DATA_BASE + (word_idx as u32) * 2, w)?;
        }
        self.install_calram_single_word_callback()?;

        // Checksum word indexes written last so a partial write never leaves valid checksums.
        let checksum_words: [usize; 4] = [0x1BC / 2, 0x59C / 2, 0x5C8 / 2, 0x624 / 2];
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut start = 0usize;
        for &cs in &checksum_words {
            if start < cs {
                ranges.push((start, cs - start));
            }
            start = cs + 1;
        }
        if start < 1024 {
            ranges.push((start, 1024 - start));
        }

        // Phase 3: Write all non-checksum CalRAM words in blocks of up to 128 words.
        let mut completed = 0usize;
        let mut block_num = 0usize;
        for (r_start, r_len) in ranges {
            let mut pos = r_start;
            let mut rem = r_len;
            while rem > 0 {
                if should_abort() {
                    return Err(MeterError::Cancelled);
                }
                let count = rem.min(CALRAM_BLOCK_WORDS);
                block_num += 1;
                on_progress(
                    0.50 + (completed as f32 / 1024.0) * 0.45,
                    &format!("Phase 3/4: Writing CalRAM block {block_num} ({count} words)..."),
                );
                self.write_calram_block(cfg, pos, count)?;
                pos += count;
                rem -= count;
                completed += count;
            }
        }

        // Phase 4: Write the 4 checksum words individually last.
        for (i, &cs_idx) in checksum_words.iter().enumerate() {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }
            on_progress(
                0.96 + (i as f32) * 0.01,
                &format!("Phase 4/4: Writing CalRAM checksum word {}/4...", i + 1),
            );
            self.write_calram_block(cfg, cs_idx, 1)?;
        }

        on_progress(
            1.0,
            "CalRAM write complete — run Verify to confirm all 2048 bytes.",
        );
        Ok(())
    }

    fn write_calram_block(
        &mut self,
        cfg: CalRamFirmwareConfig,
        start_word: usize,
        word_count: usize,
    ) -> Result<(), MeterError> {
        let staging_addr = CALRAM_DATA_BASE + (start_word as u32) * 2;
        let cal_addr = CALRAM_BASE_ADDR + (start_word as u32) * 4;
        self.set_calram_nmi_magic(cfg)?;

        let mut code = Vec::with_capacity(48);
        code.push(0x4E45); // TRAP #5
        code.push(0x267C); // MOVEA.L #staging_addr,A3
        code.push((staging_addr >> 16) as u16);
        code.push((staging_addr & 0xFFFF) as u16);
        code.push(0x207C); // MOVEA.L #cal_addr,A0
        code.push((cal_addr >> 16) as u16);
        code.push((cal_addr & 0xFFFF) as u16);
        cfg.append_callback_setup(&mut code);
        code.push(0x303C); // MOVE.W #(word_count-1),D0
        code.push((word_count - 1) as u16);

        let loop_start = code.len();
        code.push(0x341B); // MOVE.W (A3)+,D2
        cfg.append_nmi_trigger(&mut code);
        code.push(0x5888); // ADDQ.L #4,A0

        let dbra_pos = code.len();
        let disp = (loop_start as i32 * 2) - (dbra_pos as i32 * 2 + 2);
        code.push(0x51C8); // DBRA D0,loop
        code.push((disp as i16) as u16);
        code.push(0x4E75); // RTS

        self.mwrite_u16_words(CALRAM_CODE_BASE, &code)?;
        let _ = self.drain_errors();
        let ok = self.run_calram_jsr(CALRAM_CODE_BASE, 1500)?;
        if !ok {
            return Err(MeterError::Parse(format!(
                "HP 3458A reported an error writing CalRAM block at word {start_word} ({word_count} words)"
            )));
        }
        Ok(())
    }

    /// Reads back all 2048 bytes of `U132` CalRAM via `MREAD` and compares against `expected`.
    /// Returns a list of `(byte_offset, expected_byte, actual_byte)` mismatches (empty = exact match).
    pub fn verify_calram_u132_cancellable<S, P>(
        &mut self,
        expected: &[u8],
        mut should_abort: S,
        mut on_progress: P,
    ) -> Result<Vec<(usize, u8, u8)>, MeterError>
    where
        S: FnMut() -> bool,
        P: FnMut(f32, &str),
    {
        if expected.len() != 2048 {
            return Err(MeterError::Parse(format!(
                "Expected 2048-byte CalRAM image, got {} bytes",
                expected.len()
            )));
        }
        self.prepare_for_queries()?;
        let mut diffs = Vec::new();
        for (i, &exp) in expected.iter().enumerate() {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }
            let addr = CALRAM_BASE_ADDR + (i as u32) * 2;
            let actual = (self.mread_u16_word(addr)? >> 8) as u8;
            if actual != exp {
                diffs.push((i, exp, actual));
            }
            if i % 32 == 0 || i == 2047 {
                on_progress(
                    (i + 1) as f32 / 2048.0,
                    &format!("Verifying CalRAM byte {}/2048...", i + 1),
                );
            }
        }
        Ok(diffs)
    }
}

const CALRAM_BASE_ADDR: u32 = 0x60000;
const CALRAM_DATA_BASE: u32 = 0x127200;
const CALRAM_CODE_BASE: u32 = 0x12A000;
const CALRAM_CALLBACK_BASE: u32 = 0x12A100;
const CALRAM_NMI_TRIGGER_PORT: u32 = 0x0C0001;
const CALRAM_BLOCK_WORDS: usize = 128;

#[derive(Debug, Clone, Copy)]
struct CalRamFirmwareConfig {
    callback_ptr_addr: u32,
    magic_deaf_addr: u32,
    magic_bad1_addr: u32,
}

impl CalRamFirmwareConfig {
    fn for_firmware_major(major: u8) -> Result<Self, String> {
        match major {
            7..=9 => Ok(Self {
                callback_ptr_addr: 0x121852,
                magic_deaf_addr: 0x121780,
                magic_bad1_addr: 0x120C90,
            }),
            5..=6 => Ok(Self {
                callback_ptr_addr: 0x121A4E,
                magic_deaf_addr: 0x12197C,
                magic_bad1_addr: 0x120C62,
            }),
            4 => Ok(Self {
                callback_ptr_addr: 0x121A38,
                magic_deaf_addr: 0x12196E,
                magic_bad1_addr: 0x120C62,
            }),
            2..=3 => Ok(Self {
                callback_ptr_addr: 0x1211E8,
                magic_deaf_addr: 0x120AFE,
                magic_bad1_addr: 0x1211FC,
            }),
            _ => Err(format!(
                "Unsupported HP 3458A firmware major revision {major} (supported: Rev 2..=9)"
            )),
        }
    }

    fn success_flag_addr(self) -> u32 {
        self.callback_ptr_addr + 4
    }

    fn we_close_val_addr(self) -> u32 {
        self.callback_ptr_addr + 8
    }

    fn append_callback_setup(self, out: &mut Vec<u16>) {
        out.push(0x287C);
        out.push((CALRAM_CALLBACK_BASE >> 16) as u16);
        out.push((CALRAM_CALLBACK_BASE & 0xFFFF) as u16);
        out.push(0x23CC);
        out.push((self.callback_ptr_addr >> 16) as u16);
        out.push((self.callback_ptr_addr & 0xFFFF) as u16);
        let sf = self.success_flag_addr();
        out.push(0x33FC);
        out.push(0x0000);
        out.push((sf >> 16) as u16);
        out.push((sf & 0xFFFF) as u16);
    }

    fn append_nmi_trigger(self, out: &mut Vec<u16>) {
        let wc = self.we_close_val_addr();
        out.push(0x1C39);
        out.push((wc >> 16) as u16);
        out.push((wc & 0xFFFF) as u16);
        out.push(0x0046);
        out.push(0x0080);
        out.push(0x13C6);
        out.push((CALRAM_NMI_TRIGGER_PORT >> 16) as u16);
        out.push((CALRAM_NMI_TRIGGER_PORT & 0xFFFF) as u16);
        out.push(0x3C3C);
        out.push(0x0009);
        out.push(0x57CE);
        out.push(0xFFFE);
    }
}

/// Complete HP 3458A Service Footprint & Condition Readout.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hp3458AFootprint {
    pub captured_at_utc: String,
    pub id_str: String,
    pub rev_str: String,
    pub opt_str: String,
    pub temp_c: Option<f64>,
    pub calstr: String,
    pub calnum: Option<u32>,
    pub overloads_2941: Option<f64>,
    pub cal_7v_ref: Option<f64>,
    pub cal_40k_ohm: Option<f64>,
    pub cal_72: Option<f64>,
    pub auxerr_raw: u16,
    pub auxerr_decoded: Vec<String>,
    pub errors: Vec<(i32, String)>,
}

/// Decodes the HP 3458A `AUXERR?` 15-bit hardware auxiliary error register per Service Manual.
pub fn decode_auxerr_bits(bits: u16) -> Vec<&'static str> {
    const MAP: &[(u16, &str)] = &[
        (1 << 0, "Bit 0 (1): Slave processor error"),
        (1 << 1, "Bit 1 (2): DTACK failure"),
        (1 << 2, "Bit 2 (4): Slave self-test failure"),
        (1 << 3, "Bit 3 (8): Isolator test failure"),
        (1 << 4, "Bit 4 (16): A/D convergence failure"),
        (1 << 5, "Bit 5 (32): Calibration value out of limits"),
        (1 << 6, "Bit 6 (64): GPIB chip error"),
        (1 << 7, "Bit 7 (128): UART error"),
        (1 << 8, "Bit 8 (256): Timer error"),
        (1 << 9, "Bit 9 (512): Internal overload"),
        (1 << 10, "Bit 10 (1024): Low ROM checksum error"),
        (1 << 11, "Bit 11 (2048): High ROM checksum error"),
        (1 << 12, "Bit 12 (4096): Nonvolatile Settings RAM error"),
        (1 << 13, "Bit 13 (8192): Option RAM error"),
        (1 << 14, "Bit 14 (16384): Calibration RAM (U132) error"),
    ];
    MAP.iter()
        .filter(|(mask, _)| (bits & mask) != 0)
        .map(|(_, desc)| *desc)
        .collect()
}

/// Parses the major firmware revision (`2..=9`) from an HP 3458A `REV?` response (e.g. `"9,2"`, `"REV 8,2"`).
pub fn parse_3458a_firmware_major(rev: &str) -> Result<u8, String> {
    let cleaned = rev.to_ascii_uppercase().replace("REV", "");
    let first = cleaned.trim().split(',').next().unwrap_or("").trim();
    let v: f64 = first
        .parse()
        .map_err(|_| format!("Cannot parse HP 3458A firmware revision from '{rev}'"))?;
    let major = v.trunc() as i32;
    if (2..=9).contains(&major) {
        Ok(major as u8)
    } else {
        Err(format!(
            "Unsupported HP 3458A firmware revision '{rev}' (major {major}; supported 2..=9)"
        ))
    }
}

/// Validated metadata extracted from a 2048-byte HP 3458A `U132` CalRAM `.bin` image.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalRamImageSummary {
    pub fnv64_hex: String,
    pub ref_40k_ohm: f64,
    pub ref_7v: f64,
    pub calstr: String,
}

/// Validates a 2048-byte HP 3458A `U132` (`DS1220Y`) CalRAM binary image before restore.
pub fn validate_calram_image(bytes: &[u8]) -> Result<CalRamImageSummary, String> {
    if bytes.len() != 2048 {
        return Err(format!(
            "Invalid CalRAM image size: {} bytes (required: exactly 2048 bytes)",
            bytes.len()
        ));
    }
    if bytes.iter().all(|&b| b == 0x00) {
        return Err("Invalid CalRAM image: all 2048 bytes are 0x00 (blank)".to_string());
    }
    if bytes.iter().all(|&b| b == 0xFF) {
        return Err("Invalid CalRAM image: all 2048 bytes are 0xFF (erased)".to_string());
    }
    let ref_40k = f64::from_be_bytes(bytes[0..8].try_into().unwrap());
    let ref_7v = f64::from_be_bytes(bytes[8..16].try_into().unwrap());
    if !ref_40k.is_finite() || !(39_921.5..=40_079.2).contains(&ref_40k) {
        return Err(format!(
            "Invalid 40 kOhm reference in CalRAM header: {ref_40k} (expected 39921.5..=40079.2)"
        ));
    }
    if !ref_7v.is_finite() || !(6.5..=7.5).contains(&ref_7v) {
        return Err(format!(
            "Invalid 7 V LTZ1000 reference in CalRAM header: {ref_7v} (expected 6.5..=7.5)"
        ));
    }
    let read_ascii = |off: usize| -> String {
        if off >= bytes.len() {
            return String::new();
        }
        let end = (off + 64).min(bytes.len());
        let slice = &bytes[off..end];
        let zero = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        slice[..zero]
            .iter()
            .filter(|&&b| (32..=126).contains(&b))
            .map(|&b| b as char)
            .collect::<String>()
            .trim()
            .to_string()
    };
    let mut calstr = read_ascii(0x5CA);
    if calstr.is_empty() {
        calstr = read_ascii(0x5C8);
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    Ok(CalRamImageSummary {
        fnv64_hex: format!("{h:016x}"),
        ref_40k_ohm: ref_40k,
        ref_7v,
        calstr,
    })
}

pub fn sanitize_slot_dsv_stem(slot_label: &str) -> String {
    let mut out = String::with_capacity(slot_label.len());
    let mut prev_underscore = false;
    for c in slot_label.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            out.push(c.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "hp3458a".to_string()
    } else {
        trimmed.to_string()
    }
}

fn sanitize_dsv_field(s: &str) -> String {
    s.chars()
        .map(|c| {
            if matches!(c, ';' | '\r' | '\n') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Writes BOTH:
/// 1. A per-ACAL semicolon-delimited snapshot `<sanitized_slot>_cal_constants_<YYYYMMDD_HHMMSS>.dsv`, and
/// 2. Appends one timestamped row to `<sanitized_slot>_cal_constants_history.dsv` across columns
///    `timestamp_utc;temp_c;cal_1;cal_2;...;cal_253` so users can track any of the 253 constants over time.
pub fn save_all_cal_constants_dsv(
    dir: &std::path::Path,
    slot_label: &str,
    id_str: &str,
    rev: &str,
    temp_c: Option<f64>,
    constants: &BTreeMap<u16, String>,
) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;

    std::fs::create_dir_all(dir)?;
    let now = Utc::now();
    let stem = sanitize_slot_dsv_stem(slot_label);
    let ts_rfc = now.to_rfc3339();
    let ts_file = now.format("%Y%m%d_%H%M%S");
    let temp_str = temp_c
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:.3}"))
        .unwrap_or_default();

    // 1. Write individual per-ACAL snapshot DSV
    let snap_path = dir.join(format!("{stem}_cal_constants_{ts_file}.dsv"));
    {
        let mut f = std::fs::File::create(&snap_path)?;
        writeln!(f, "# timestamp_utc;{}", sanitize_dsv_field(&ts_rfc))?;
        writeln!(f, "# slot_label;{}", sanitize_dsv_field(slot_label))?;
        writeln!(f, "# meter_id;{}", sanitize_dsv_field(id_str))?;
        writeln!(f, "# firmware_rev;{}", sanitize_dsv_field(rev))?;
        writeln!(f, "# temp_c;{temp_str}")?;
        writeln!(f, "cal_index;hpl_query;value")?;
        for idx in 1u16..=253u16 {
            let val = constants
                .get(&idx)
                .map(|s| sanitize_dsv_field(s))
                .unwrap_or_default();
            writeln!(f, "{idx};CAL? {idx},1;{val}")?;
        }
        f.flush()?;
        f.sync_data()?;
    }

    // 2. Append one row to rolling time-series `<sanitized_slot>_cal_constants_history.dsv`
    let hist_path = dir.join(format!("{stem}_cal_constants_history.dsv"));
    let write_header = !hist_path.exists() || std::fs::metadata(&hist_path)?.len() == 0;
    {
        let mut hf = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&hist_path)?;
        if write_header {
            let mut hdr = String::from("timestamp_utc;temp_c");
            for idx in 1u16..=253u16 {
                hdr.push_str(&format!(";cal_{idx}"));
            }
            writeln!(hf, "{hdr}")?;
        }
        let mut row = format!("{};{temp_str}", sanitize_dsv_field(&ts_rfc));
        for idx in 1u16..=253u16 {
            row.push(';');
            if let Some(v) = constants.get(&idx) {
                row.push_str(&sanitize_dsv_field(v));
            }
        }
        writeln!(hf, "{row}")?;
        hf.flush()?;
        hf.sync_data()?;
    }

    Ok(snap_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{EndpointConfig, WriteGateMode};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct Mock3458Session {
        ep: EndpointConfig,
        cmds: Arc<Mutex<Vec<String>>>,
        replies: Arc<Mutex<VecDeque<String>>>,
    }

    impl Mock3458Session {
        fn new(replies: Vec<String>) -> (Self, Arc<Mutex<Vec<String>>>) {
            let cmds = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    ep: EndpointConfig::Simulated {
                        profile: "3458A".to_string(),
                        pad: 22,
                    },
                    cmds: cmds.clone(),
                    replies: Arc::new(Mutex::new(replies.into())),
                },
                cmds,
            )
        }
    }

    impl GpibSession for Mock3458Session {
        fn target_name(&self) -> &str {
            "mock3458a"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.ep
        }
        fn gate_mode(&self) -> WriteGateMode {
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            }
        }
        fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn write(&mut self, cmd: &str, _t: Duration) -> Result<(), TransportError> {
            self.cmds.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
            Ok(self.replies.lock().unwrap().pop_front().unwrap_or_default())
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn identify_uses_hpl_id_never_scpi_idn() {
        let (mock, cmds) = Mock3458Session::new(vec!["HP3458A".into(), "9,2".into()]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        let (id, rev) = dmm.identify().unwrap();
        assert_eq!(id, "HP3458A");
        assert_eq!(rev, "9,2");
        let sent = cmds.lock().unwrap().clone();
        assert!(!sent.iter().any(|c| c.contains("*IDN?")));
    }

    #[test]
    fn burst_streaming_retries_transient_overload_and_streams_each_sample() {
        let (mock, _cmds) = Mock3458Session::new(vec![
            "+1.00000000E+38".into(), // transient overload -> retry
            "+1.00000100E+01".into(),
            "+1.00000200E+01".into(),
            "+1.00000300E+01".into(),
        ]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        let mut streamed = Vec::new();
        let rdgs = dmm
            .read_burst_streaming(3, 10.0, |idx, val, st| {
                streamed.push((idx, val, st.rolling_mean.unwrap()));
            })
            .unwrap();
        assert_eq!(rdgs.len(), 3);
        assert_eq!(streamed.len(), 3);
        assert!((dmm.live_state().rolling_mean.unwrap() - 10.00002).abs() < 1e-9);
    }

    #[test]
    fn current_above_1_05a_is_rejected_and_signed_mread_extracts_high_byte() {
        let mread_replies: Vec<String> = (0..2048)
            .map(|i| {
                if i % 2 == 0 {
                    // Signed 16-bit 0xA57F (-23169): high byte (D8..D15) = 0xA5, low byte = 0x7F
                    ((0xA57Fu16 as i16) as i32).to_string()
                } else {
                    // Signed 16-bit 0x42FF (17151): high byte (D8..D15) = 0x42, low byte = 0xFF
                    ((0x42FFu16 as i16) as i32).to_string()
                }
            })
            .collect();
        let (mock, _cmds) = Mock3458Session::new(mread_replies);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        assert!(matches!(
            dmm.configure_measurement(CalFunction::DcCurrent, 2.0),
            Err(MeterError::CurrentExceedsDirectLimit(_))
        ));
        let dump = dmm.dump_cal_nvram_u132(|_, _| {}).unwrap();
        assert_eq!(dump.len(), 2048);
        assert_eq!(dump[0], 0xA5);
        assert_eq!(dump[1], 0x42);

        // Verify ACAL OHMS timeout comfortably covers ~560-660 s hardware execution
        assert_eq!(AcalKind::DcVolts.timeout_secs(), 360);
        assert_eq!(AcalKind::Ac.timeout_secs(), 360);
        assert_eq!(AcalKind::Ohms.timeout_secs(), 900);
        assert!(AcalKind::Ohms.timeout_secs() > 559);
        assert_eq!(AcalKind::All.timeout_secs(), 1500);
    }

    #[test]
    fn identify_prepares_bus_skips_inflight_readings_and_rejects_wrong_instrument() {
        let (mock, cmds) = Mock3458Session::new(vec![
            "+1.00000120E+01".into(), // in-flight reading completed ahead of ID?
            "-0.00000015E+00".into(), // second queued reading
            "HP3458A".into(),
            "REV 9,2".into(),
            "TEMP 38.45".into(),
        ]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        let (id, rev) = dmm.identify().unwrap();
        assert_eq!(id, "HP3458A");
        assert_eq!(rev, "9,2");
        let temp = dmm.query_temp_c().unwrap();
        assert!((temp - 38.45).abs() < 1e-6);

        let sent = cmds.lock().unwrap().clone();
        let end_idx = sent.iter().position(|c| c == "END ALWAYS").unwrap();
        let hold_idx = sent.iter().position(|c| c == "TARM HOLD").unwrap();
        let id_idx = sent.iter().position(|c| c == "ID?").unwrap();
        assert!(end_idx < id_idx && hold_idx < id_idx);

        // Wrong instrument at the meter's GPIB address fails immediately without hanging
        let (wrong_mock, _) = Mock3458Session::new(vec!["FLUKE,5720A,0000100,1.4".into()]);
        let mut wrong_dmm = Hp3458ADriver::new(Box::new(wrong_mock));
        assert!(matches!(
            wrong_dmm.identify(),
            Err(MeterError::UnexpectedIdentity(_))
        ));
    }

    #[test]
    fn initialize_for_metrology_sets_end_always_and_tarm_hold_after_preset_norm() {
        let (mock, cmds) = Mock3458Session::new(vec![]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        dmm.initialize_for_metrology(10.0).unwrap();

        let sent = cmds.lock().unwrap().clone();
        let preset_idx = sent.iter().position(|c| c == "PRESET NORM").unwrap();
        let end_idx = sent.iter().position(|c| c == "END ALWAYS").unwrap();
        let hold_idx = sent.iter().position(|c| c == "TARM HOLD").unwrap();
        let trig_idx = sent.iter().position(|c| c == "TRIG AUTO").unwrap();
        assert!(preset_idx < end_idx, "END ALWAYS must follow PRESET NORM");
        assert!(preset_idx < hold_idx, "TARM HOLD must follow PRESET NORM");
        assert!(
            hold_idx < trig_idx,
            "TARM HOLD must precede TRIG AUTO to prevent unwanted autonomous readings"
        );
    }

    #[test]
    fn configure_measurement_enforces_3458a_envelopes_and_verifies_func_readback() {
        // 1. Over-spec DCV, ACV, and V*Hz are rejected before touching the bus
        let (mock, cmds) = Mock3458Session::new(vec![]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        assert!(matches!(
            dmm.configure_measurement_with_freq(CalFunction::DcVolts, 1050.0, None),
            Err(MeterError::InputLimitExceeded(_))
        ));
        assert!(matches!(
            dmm.configure_measurement_with_freq(CalFunction::AcVolts, 750.0, Some(1000.0)),
            Err(MeterError::InputLimitExceeded(_))
        ));
        assert!(matches!(
            dmm.configure_measurement_with_freq(CalFunction::AcVolts, 600.0, Some(200_000.0)),
            Err(MeterError::InputLimitExceeded(_))
        ));
        assert!(cmds.lock().unwrap().is_empty());

        // 2. FUNC? mode mismatch (e.g. stuck in OHMF = 5 when DCV = 1 requested) is caught
        let (mock_bad_mode, _) =
            Mock3458Session::new(vec!["0,\"NO ERROR\"".into(), "5,1000".into()]);
        let mut dmm_bad_mode = Hp3458ADriver::new(Box::new(mock_bad_mode));
        assert!(matches!(
            dmm_bad_mode.configure_measurement_with_freq(CalFunction::DcVolts, 100.0, None),
            Err(MeterError::ConfigurationMismatch { .. })
        ));

        // 3. FUNC? range under-capacity (stuck on 0.1 V range when 100 V requested) is caught
        let (mock_low_rng, _) = Mock3458Session::new(vec!["0,\"NO ERROR\"".into(), "1,0.1".into()]);
        let mut dmm_low_rng = Hp3458ADriver::new(Box::new(mock_low_rng));
        assert!(matches!(
            dmm_low_rng.configure_measurement_with_freq(CalFunction::DcVolts, 100.0, None),
            Err(MeterError::ConfigurationMismatch { .. })
        ));

        // 4. Valid 1000 V DCV and 600 V @ 1 kHz ACV succeed when FUNC? confirms mode & range
        let (mock_ok, _) = Mock3458Session::new(vec![
            "0,\"NO ERROR\"".into(),
            "1,1000".into(),
            "0,\"NO ERROR\"".into(),
            "ACV,1000".into(),
        ]);
        let mut dmm_ok = Hp3458ADriver::new(Box::new(mock_ok));
        dmm_ok
            .configure_measurement_with_freq(CalFunction::DcVolts, 1000.0, None)
            .unwrap();
        dmm_ok
            .configure_measurement_with_freq(CalFunction::AcVolts, 600.0, Some(1000.0))
            .unwrap();
    }

    #[test]
    fn ocomp_policy_applies_on_and_off_cleanly_and_restores_delay_outside() {
        let (mock, cmds) = Mock3458Session::new(vec![
            "0,\"NO ERROR\"".into(),
            "OHMF,100000".into(), // 19 kOhm -> 100 kOhm range (OCOMP ON)
            "0,\"NO ERROR\"".into(),
            "OHM,10000000".into(), // 10 MOhm -> 2W OHM, OCOMP OFF, DELAY -1
            "0,\"NO ERROR\"".into(),
            "OHMF,100000".into(), // 100 kOhm -> OCOMP ON, DELAY 0.2
            "0,\"NO ERROR\"".into(),
            "1,10".into(), // 10 V DC directly from 100 kOhm -> restores DELAY -1
        ]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        dmm.set_ocomp_policy(MeterOcompMode::On, 0.2);

        dmm.configure_measurement_with_freq(CalFunction::Resistance4W, 19_000.0, None)
            .unwrap();
        let sent_19k = cmds.lock().unwrap().clone();
        assert!(
            sent_19k.iter().any(|c| c == "OCOMP ON"),
            "19 kOhm with OCOMP ON must assert OCOMP ON: {sent_19k:?}"
        );
        assert!(
            sent_19k.iter().any(|c| c.starts_with("DELAY 0.2")),
            "19 kOhm with OCOMP ON must issue DELAY 0.2: {sent_19k:?}"
        );

        cmds.lock().unwrap().clear();
        dmm.configure_measurement_with_freq(CalFunction::Resistance4W, 10_000_000.0, None)
            .unwrap();
        let sent_10m = cmds.lock().unwrap().clone();
        assert!(sent_10m.iter().any(|c| c == "OCOMP OFF"));
        assert!(
            sent_10m.iter().any(|c| c == "DELAY -1"),
            "10 MOhm (2W high-ohm) must restore DELAY -1: {sent_10m:?}"
        );

        cmds.lock().unwrap().clear();
        dmm.configure_measurement_with_freq(CalFunction::Resistance4W, 100_000.0, None)
            .unwrap();
        let sent_100k = cmds.lock().unwrap().clone();
        assert!(sent_100k.iter().any(|c| c == "OCOMP ON"));
        assert!(sent_100k.iter().any(|c| c.starts_with("DELAY 0.2")));

        cmds.lock().unwrap().clear();
        dmm.configure_measurement_with_freq(CalFunction::DcVolts, 10.0, None)
            .unwrap();
        let sent_dcv = cmds.lock().unwrap().clone();
        assert!(
            sent_dcv.iter().any(|c| c == "DELAY -1"),
            "Leaving OCOMP Ohms to DCV must restore DELAY -1: {sent_dcv:?}"
        );
    }

    #[test]
    fn dump_all_253_cal_constants_and_save_snapshot_plus_history_dsv() {
        let mut replies: Vec<String> = (1..=253)
            .map(|idx| match idx {
                1 => "39999.7232".to_string(),
                2 => "7.18736439".to_string(),
                72 => "0.997711420".to_string(),
                176 => "35.24".to_string(),
                _ => format!("{idx}.0"),
            })
            .collect();
        // Final drain_errors() check after loop
        replies.push("0,\"NO ERROR\"".to_string());

        let (mock, cmds) = Mock3458Session::new(replies);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        let dumped = dmm.dump_all_cal_constants_1_to_253().unwrap();
        assert_eq!(dumped.len(), 253);
        assert_eq!(dumped.get(&1).map(String::as_str), Some("39999.7232"));
        assert_eq!(dumped.get(&2).map(String::as_str), Some("7.18736439"));
        assert_eq!(dumped.get(&72).map(String::as_str), Some("0.997711420"));
        assert_eq!(dumped.get(&253).map(String::as_str), Some("253.0"));

        let sent = cmds.lock().unwrap().clone();
        assert!(sent.iter().any(|c| c == "END ALWAYS"));
        assert!(sent.iter().any(|c| c == "TARM HOLD"));
        assert!(sent.iter().any(|c| c == "CAL? 1,1"));
        assert!(sent.iter().any(|c| c == "CAL? 72,1"));
        assert!(sent.iter().any(|c| c == "CAL? 253,1"));

        let dir = std::env::temp_dir().join(format!(
            "cal5700_253_dsv_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(2)
        ));
        let snap_path = save_all_cal_constants_dsv(
            &dir,
            "3458A #1 (Primary)",
            "HP3458A",
            "9,2",
            Some(35.25),
            &dumped,
        )
        .unwrap();
        assert!(snap_path.exists());
        let snap_txt = std::fs::read_to_string(&snap_path).unwrap();
        assert!(snap_txt.contains("72;CAL? 72,1;0.997711420"));
        assert!(snap_txt.contains("253;CAL? 253,1;253.0"));

        let hist_path = dir.join("3458a_1_primary_cal_constants_history.dsv");
        assert!(hist_path.exists());
        let hist_txt = std::fs::read_to_string(&hist_path).unwrap();
        let lines: Vec<&str> = hist_txt.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("timestamp_utc;temp_c;cal_1;cal_2;"));
        assert!(lines[0].ends_with(";cal_253"));
        assert_eq!(lines[0].split(';').count(), 255);
        assert_eq!(lines[1].split(';').count(), 255);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn configure_measurement_with_range_supports_all_dci_100na_to_1a_ranges() {
        use pandora_transport::{SimBench, SimSession};

        assert_eq!(HP3458A_DCI_RANGES_A.len(), 8);
        assert_eq!(HP3458A_ACI_RANGES_A.len(), 5);
        assert_eq!(HP3458A_DCV_RANGES_V.len(), 5);
        assert_eq!(HP3458A_ACV_RANGES_V.len(), 6);
        assert_eq!(HP3458A_OHM_RANGES.len(), 9);

        let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
        let sess = SimSession::new(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".to_string(),
                pad: 22,
            },
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: true,
            },
            bench,
            22,
        );
        let mut dmm = Hp3458ADriver::new(Box::new(sess));

        for &(fs_a, label) in HP3458A_DCI_RANGES_A {
            assert_eq!(
                format_3458a_range_label(CalFunction::DcCurrent, fs_a),
                label
            );
            let verified = dmm
                .configure_measurement_with_range(
                    CalFunction::DcCurrent,
                    fs_a * 0.5,
                    Some(fs_a),
                    Some(0.0),
                )
                .unwrap();
            assert!(
                (verified - fs_a).abs() <= fs_a * 1e-6,
                "expected DCI range {fs_a} ({label}), got {verified}"
            );
        }

        // Over-range nominal vs locked 100 nA range is caught before bus I/O
        assert!(matches!(
            dmm.configure_measurement_with_range(
                CalFunction::DcCurrent,
                1e-3,
                Some(1e-7),
                Some(0.0)
            ),
            Err(MeterError::InputLimitExceeded(_))
        ));
    }

    #[test]
    fn ocomp_ceiling_enforced_at_100kohm_on_both_2w_and_4w_ohms_against_sim3458a() {
        use pandora_transport::{BusDirection, BusMonitor, SimBench, SimSession};

        let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let gate = WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        };
        let t = Duration::from_secs(2);

        // 1. Verify Sim3458A rejects raw `OCOMP ON` on `1 MOhm` (`> 105 kOhm`) with HPL error 106
        let mut raw_dmm = SimSession::new(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".to_string(),
                pad: 22,
            },
            gate,
            bench.clone(),
            22,
        );
        raw_dmm.write("OHMF 1000000; OCOMP ON", t).unwrap();
        let err = raw_dmm.query("ERRSTR?", t).unwrap();
        assert!(
            err.starts_with("106,"),
            "expected Sim3458A HPL parameter error 106 on 1 MOhm OCOMP ON, got {err}"
        );
        assert_eq!(raw_dmm.query("OCOMP?", t).unwrap(), "0");

        // 2. Verify Hp3458ADriver enables OCOMP ON on <= 100 kOhm for BOTH 2W (OHM) and 4W (OHMF),
        //    and forces OCOMP OFF + DELAY -1 on 190 kOhm (1 MOhm range), 1 MOhm, and 10 MOhm!
        let sess = SimSession::with_monitor(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".to_string(),
                pad: 22,
            },
            gate,
            bench.clone(),
            22,
            monitor,
        );
        let mut dmm = Hp3458ADriver::new(Box::new(sess));
        dmm.set_ocomp_policy(MeterOcompMode::On, 0.2);

        for func in [CalFunction::Resistance2W, CalFunction::Resistance4W] {
            for &low_r in &[10.0, 10_000.0, 100_000.0] {
                while rx.try_recv().is_ok() {}
                dmm.configure_measurement_with_freq(func, low_r, None)
                    .unwrap_or_else(|e| panic!("{func:?} at {low_r} Ohm failed: {e}"));
                assert!(
                    dmm.live_state().ocomp_on,
                    "{func:?} at {low_r} Ohm (<= 100 kOhm) must enable OCOMP ON"
                );
                assert!(bench.lock().meter.ocomp);
            }

            for &high_r in &[190_000.0, 1_000_000.0, 10_000_000.0] {
                while rx.try_recv().is_ok() {}
                dmm.configure_measurement_with_freq(func, high_r, None)
                    .unwrap_or_else(|e| panic!("{func:?} at {high_r} Ohm failed: {e}"));
                assert!(
                    !dmm.live_state().ocomp_on,
                    "{func:?} at {high_r} Ohm (> 100 kOhm range) must force OCOMP OFF"
                );
                assert!(!bench.lock().meter.ocomp);
                let mut tx = Vec::new();
                while let Ok(ev) = rx.try_recv() {
                    if ev.direction == BusDirection::Tx {
                        tx.push(ev.payload);
                    }
                }
                assert!(
                    tx.iter().any(|c| c == "OCOMP OFF") && !tx.iter().any(|c| c == "OCOMP ON"),
                    "expected OCOMP OFF (never OCOMP ON) at {high_r} Ohm: {tx:?}"
                );
                if (high_r - 190_000.0).abs() < 1.0 {
                    assert!(
                        tx.iter().any(|c| c == "DELAY -1"),
                        "transitioning from 100 kOhm OCOMP ON to 190 kOhm (1 MOhm range) must restore DELAY -1: {tx:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_display_blank_query_and_restore_on_disconnect_local() {
        use pandora_transport::{BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession};
        use parking_lot::Mutex;
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let sess = SimSession::with_monitor(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".to_string(),
                pad: 22,
            },
            WriteGateMode::ReadOnly,
            bench.clone(),
            22,
            Some(monitor),
        );
        let mut dmm = Hp3458ADriver::new(Box::new(sess));

        // Power-on default is ON (`DISP?` -> 1)
        assert_eq!(
            dmm.query_display_state().unwrap(),
            crate::Hp3458ADisplayState::On
        );
        assert_eq!(
            dmm.live_state().display_state,
            Some(crate::Hp3458ADisplayState::On)
        );

        // Blank VFD (`DISP OFF,' '`)
        assert_eq!(
            dmm.set_display_blank(true).unwrap(),
            crate::Hp3458ADisplayState::Off
        );
        assert_eq!(bench.lock().meter.display_mode, 0);
        assert_eq!(
            dmm.query_display_state().unwrap(),
            crate::Hp3458ADisplayState::Off
        );

        // disconnect_local() must restore `DISP ON` before `TARM AUTO` + `GTL`
        dmm.disconnect_local().unwrap();
        assert_eq!(bench.lock().meter.display_mode, 1);
        assert_eq!(
            dmm.live_state().display_state,
            Some(crate::Hp3458ADisplayState::On)
        );

        let mut tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                tx.push(ev.payload);
            }
        }
        assert!(tx.iter().any(|c| c == "DISP OFF,' '"));
        assert!(tx.iter().any(|c| c == "DISP ON"));
    }

    #[test]
    fn fresh_session_display_blank_prepares_before_disp_and_releases_tarm_auto() {
        use pandora_transport::{BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession};
        use parking_lot::Mutex;
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let sess = SimSession::with_monitor(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".to_string(),
                pad: 22,
            },
            WriteGateMode::ReadOnly,
            bench.clone(),
            22,
            Some(monitor),
        );
        // Fresh driver (`bus_prepared == false`): must prepare bus BEFORE writing `DISP OFF,' '`
        // so the subsequent `DISP?` does not issue Device Clear on top of `DISP OFF,' '`.
        let mut dmm = Hp3458ADriver::new(Box::new(sess));
        assert_eq!(
            dmm.set_display_blank(true).unwrap(),
            crate::Hp3458ADisplayState::Off
        );
        assert_eq!(
            dmm.query_display_state().unwrap(),
            crate::Hp3458ADisplayState::Off
        );
        dmm.release_to_free_run_keeping_display();
        assert_eq!(bench.lock().meter.display_mode, 0);

        let mut tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                tx.push(ev.payload);
            }
        }
        let tarm_hold_pos = tx.iter().position(|c| c == "TARM HOLD").unwrap();
        let disp_off_pos = tx.iter().position(|c| c == "DISP OFF,' '").unwrap();
        let disp_q_pos = tx.iter().position(|c| c == "DISP?").unwrap();
        let tarm_auto_pos = tx.iter().position(|c| c == "TARM AUTO").unwrap();
        assert!(
            tarm_hold_pos < disp_off_pos,
            "prepare_for_queries (TARM HOLD) must precede DISP OFF,' '; tx={tx:?}"
        );
        assert!(
            disp_off_pos < disp_q_pos && disp_q_pos < tarm_auto_pos,
            "expected DISP OFF,' ' -> DISP? -> TARM AUTO; tx={tx:?}"
        );
        // No second TARM HOLD / prepare_for_queries between DISP OFF and DISP?
        assert_eq!(
            tx.iter().filter(|c| c.as_str() == "TARM HOLD").count(),
            1,
            "bus must not be re-cleared between DISP OFF and DISP?; tx={tx:?}"
        );
        assert!(
            !tx.iter().any(|c| c == "DISP ON"),
            "release_to_free_run_keeping_display must not re-enable DISP ON; tx={tx:?}"
        );
    }

    #[test]
    fn service_footprint_selftest_and_calram_write_verify_roundtrip() {
        use pandora_transport::{BusMonitor, EndpointConfig, SimBench, SimSession};
        use parking_lot::Mutex;
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let sess_ro = SimSession::with_monitor(
            "HP3458A",
            EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            bench.clone(),
            22,
            Some(monitor.clone()),
        );
        let mut dmm = Hp3458ADriver::new(Box::new(sess_ro));
        let fp = dmm.read_service_footprint().unwrap();
        assert_eq!(fp.id_str, "HP3458A");
        assert_eq!(fp.auxerr_raw, 0);
        assert!(fp.errors.is_empty());
        assert!(!fp.calstr.is_empty());

        let (aux, dec, errs) = dmm.run_self_test_cancellable(|| false, |_, _| {}).unwrap();
        assert_eq!(aux, 0);
        assert!(dec.is_empty());
        assert!(errs.is_empty());

        // Decode AUXERR? bits
        let decoded = decode_auxerr_bits((1 << 4) | (1 << 14));
        assert_eq!(decoded.len(), 2);
        assert!(decoded[0].contains("A/D convergence"));
        assert!(decoded[1].contains("Calibration RAM"));

        // Build a valid 2048-byte CalRAM image with valid 40k & 7V references and CALSTR
        let mut img = vec![0x5Au8; 2048];
        img[0..8].copy_from_slice(&40_000.123_4_f64.to_be_bytes());
        img[8..16].copy_from_slice(&7.148_250_f64.to_be_bytes());
        let stamp = b"20261215~36.2~TESTUNIT\0";
        img[0x5CA..0x5CA + stamp.len()].copy_from_slice(stamp);
        let summary = validate_calram_image(&img).unwrap();
        assert!((summary.ref_40k_ohm - 40_000.123_4).abs() < 1e-6);
        assert!((summary.ref_7v - 7.148_250).abs() < 1e-6);
        assert_eq!(summary.calstr, "20261215~36.2~TESTUNIT");

        // Invalid images rejected
        assert!(validate_calram_image(&[0u8; 1024]).is_err());
        assert!(validate_calram_image(&[0u8; 2048]).is_err());
        assert!(validate_calram_image(&[0xFFu8; 2048]).is_err());

        // Full CalRAM Test Write + 4-phase Write + Verify roundtrip under Meter3458ACalRamWriteUnlocked
        let sess_wr = SimSession::with_monitor(
            "HP3458A",
            EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            WriteGateMode::Meter3458ACalRamWriteUnlocked,
            bench,
            22,
            Some(monitor),
        );
        let mut dmm_wr = Hp3458ADriver::new(Box::new(sess_wr));
        let (fw_major, _orig_w) = dmm_wr.test_write_calram_u132().unwrap();
        assert_eq!(fw_major, 9);
        dmm_wr
            .write_calram_u132_cancellable(&img, || false, |_, _| {})
            .unwrap();
        let diffs = dmm_wr
            .verify_calram_u132_cancellable(&img, || false, |_, _| {})
            .unwrap();
        assert!(diffs.is_empty(), "expected 0 byte diffs, got {diffs:?}");
    }
}
