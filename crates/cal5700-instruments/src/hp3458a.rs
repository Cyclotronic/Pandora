use crate::{CalFunction, Meter3458ALiveState, MeterOcompMode};
use cal5700_transport::{EndpointConfig, GpibSession, TransportError};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;
use thiserror::Error;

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
            cal5700_transport::TransportError::Timeout(timeout),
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

    /// Executes HP 3458A external zero offset adjustment (`CAL 0[,<security_code>]`, Calibration
    /// Manual `03458-90017`) with a 4-terminal low-thermal short connected to the active terminals.
    pub fn run_artifact_cal_zero(&mut self, security_code: Option<&str>) -> Result<(), MeterError> {
        self.prepare_for_queries()?;
        let _ = self.session.write("INBUF OFF", self.io_timeout);
        let cmd = Self::format_3458a_cal_cmd("0", security_code);
        let cal_t = self.io_timeout.max(Duration::from_secs(600));
        self.session.write(&cmd, cal_t)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Executes HP 3458A external 10 V DC artifact gain adjustment (`CAL <exact_10v>[,<security_code>]`,
    /// Calibration Manual `03458-90017`) against a certified 10 V standard (e.g. Fluke 732B/C).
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
        let cal_t = self.io_timeout.max(Duration::from_secs(600));
        self.session.write(&cmd, cal_t)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Executes HP 3458A external 10 kOhm 4-wire resistance adjustment (`CAL <exact_10k>[,<security_code>]`,
    /// Calibration Manual `03458-90017`) against a certified 10 kOhm standard (e.g. Fluke 742A-10k / SR104).
    pub fn run_artifact_cal_10k(
        &mut self,
        exact_ohms: f64,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        if !exact_ohms.is_finite() || !(9_500.0..=10_500.0).contains(&exact_ohms) {
            return Err(MeterError::InputLimitExceeded(format!(
                "3458A 10 kOhm artifact value {exact_ohms} Ohm must lie within 9500..=10500 Ohm"
            )));
        }
        self.prepare_for_queries()?;
        let _ = self.session.write("INBUF OFF", self.io_timeout);
        let cmd = Self::format_3458a_cal_cmd(&format!("{exact_ohms:.5}"), security_code);
        let cal_t = self.io_timeout.max(Duration::from_secs(600));
        self.session.write(&cmd, cal_t)?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        Ok(())
    }

    /// Writes an alphanumeric calibration stamp (up to 75 chars) into 3458A CalRAM via `CALSTR`.
    pub fn write_calstr(
        &mut self,
        message: &str,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        self.prepare_for_queries()?;
        let sanitized: String = message
            .chars()
            .filter(|&c| c != '\'' && c != '"' && !c.is_control())
            .take(75)
            .collect();
        let cmd = match security_code
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")
        {
            Some(code) => format!("CALSTR '{sanitized}',{code}"),
            None => format!("CALSTR '{sanitized}'"),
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
                    cal5700_transport::HP3458A_MAX_DCV_VOLTS
                }
                CalFunction::AcVolts | CalFunction::WidebandAc if snapped >= 999.0 => {
                    cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS
                }
                CalFunction::DcCurrent | CalFunction::AcCurrent if snapped >= 0.99 => {
                    cal5700_transport::HP3458A_MAX_DIRECT_AMPS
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
                && ovr.abs() > cal5700_transport::HP3458A_MAX_DIRECT_AMPS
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
                if abs_r > cal5700_transport::HP3458A_MAX_DCV_VOLTS {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V DC exceeds HP 3458A ±{} V maximum rated input",
                        cal5700_transport::HP3458A_MAX_DCV_VOLTS
                    )));
                }
            }
            CalFunction::AcVolts | CalFunction::WidebandAc => {
                let v_pk = abs_r * std::f64::consts::SQRT_2;
                let v_hz = abs_r * f_hz;
                if abs_r > cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS
                    || v_pk > cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V RMS ({v_pk:.1} V pk) exceeds HP 3458A {} V RMS / {} V peak rating",
                        cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                        cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                    )));
                }
                if v_hz > cal5700_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        cal5700_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if abs_r > 120.0 && f_hz > cal5700_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
            CalFunction::DcCurrent | CalFunction::AcCurrent => {
                if abs_r > cal5700_transport::HP3458A_MAX_DIRECT_AMPS {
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
            .unwrap_or(0);
        let calstr_raw = self.session.query("CALSTR?", t)?;
        let calstr = calstr_raw
            .trim()
            .strip_prefix("CALSTR ")
            .unwrap_or(calstr_raw.trim())
            .trim()
            .trim_matches('"')
            .to_string();
        let temp_c = self.query_temp_c().unwrap_or(0.0);

        let mut constants = BTreeMap::new();
        for &idx in indices {
            if let Ok(reply) = self.session.query(&format!("CAL? {idx}"), t) {
                let cleaned = reply
                    .trim()
                    .strip_prefix("CAL ")
                    .unwrap_or(reply.trim())
                    .trim();
                if let Ok(v) = cleaned.parse::<f64>() {
                    constants.insert(idx, v);
                }
            }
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
    use cal5700_transport::{EndpointConfig, WriteGateMode};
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
        use cal5700_transport::{SimBench, SimSession};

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
        use cal5700_transport::{BusDirection, BusMonitor, SimBench, SimSession};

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
        use cal5700_transport::{BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession};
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
        use cal5700_transport::{BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession};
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
}
