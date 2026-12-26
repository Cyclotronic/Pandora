//! HP / Agilent / Keysight 3458A calibration, backup, self-test and CAL RAM service operations.

use super::{
    parse_3458a_firmware_major, validate_3458a_calstr, Hp3458ADriver, MeterError,
    HP3458A_ACAL_ALL_TIMEOUT_SECS, HP3458A_ACAL_OHMS_TIMEOUT_SECS,
    HP3458A_ACAL_PARTIAL_TIMEOUT_SECS, HP3458A_CAL_10K_TIMEOUT_SECS, HP3458A_CAL_10V_TIMEOUT_SECS,
    HP3458A_CAL_ZERO_TIMEOUT_SECS, HP3458A_SCAL_TIMEOUT_SECS,
};
use chrono::Utc;
use pandora_transport::{EndpointConfig, GpibSession};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// Builds an HP 3458A `ACAL` command with an optional security code (`ACAL <type>[,<code>]`).
pub fn build_acal_command(
    kind: AcalKind,
    security_code: Option<&str>,
) -> Result<String, MeterError> {
    let base = match kind {
        AcalKind::DcVolts => "ACAL DCV",
        AcalKind::Ohms => "ACAL OHMS",
        AcalKind::Ac => "ACAL AC",
        AcalKind::All => "ACAL ALL",
    };
    match security_code.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(base.to_string()),
        Some(code) => {
            if !code.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(MeterError::Parse(format!(
                    "Invalid 3458A ACAL security code {code:?} (expected ASCII alphanumeric characters)"
                )));
            }
            Ok(format!("{base},{code}"))
        }
    }
}

impl Hp3458ADriver {
    pub fn run_acal(&mut self, kind: AcalKind) -> Result<f64, MeterError> {
        let code = self.acal_security_code.clone();
        self.run_acal_cancellable_with_code(kind, code.as_deref(), || false)
    }

    pub fn run_acal_with_code(
        &mut self,
        kind: AcalKind,
        security_code: Option<&str>,
    ) -> Result<f64, MeterError> {
        self.run_acal_cancellable_with_code(kind, security_code, || false)
    }

    pub fn run_acal_cancellable<S>(
        &mut self,
        kind: AcalKind,
        should_abort: S,
    ) -> Result<f64, MeterError>
    where
        S: FnMut() -> bool,
    {
        let code = self.acal_security_code.clone();
        self.run_acal_cancellable_with_code(kind, code.as_deref(), should_abort)
    }

    pub fn run_acal_cancellable_with_code<S>(
        &mut self,
        kind: AcalKind,
        security_code: Option<&str>,
        mut should_abort: S,
    ) -> Result<f64, MeterError>
    where
        S: FnMut() -> bool,
    {
        let timeout_secs = kind.timeout_secs();
        self.start_acal_nonblocking_with_code(
            kind,
            security_code,
            self.io_timeout.max(Duration::from_secs(15)),
        )?;

        let start = std::time::Instant::now();
        let timeout = Duration::from_secs(timeout_secs);

        while start.elapsed() < timeout {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }
            if self.is_ready_for_instructions()? {
                let _ = self.session.write("INBUF OFF", self.io_timeout);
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

    /// Executes a long-running HP 3458A calibration command (`CAL 0`, `CAL 10`, `CAL 10E3`, `SCAL`)
    /// using the non-blocking `INBUF ON` + IEEE-488 STB Ready (`0x10`) polling protocol.
    ///
    /// Why this is required instead of `INBUF OFF` + blocking write + immediate `ERRSTR?`:
    /// On physical HP 3458A hardware, `CAL 0` / `CAL 10` / `CAL 10E3` / `SCAL` completes the GPIB
    /// write as soon as the command string is accepted, then executes internally for up to several
    /// minutes while clearing STB bit 4 (`0x10` Ready for Instructions). Calling `ERRSTR?`
    /// immediately afterwards with `INBUF OFF` and a 15 s query timeout causes the 3458A to hold off
    /// the bus until `ERRSTR?` times out and aborts the procedure. Using `INBUF ON` + STB polling
    /// releases the bus immediately, allows clean cancellation, and only queries `ERRSTR?` after
    /// the 3458A asserts Ready (`0x10`).
    fn execute_long_cal_command_cancellable<S>(
        &mut self,
        cmd: &str,
        timeout: Duration,
        mut should_abort: S,
    ) -> Result<(), MeterError>
    where
        S: FnMut() -> bool,
    {
        let t = self.io_timeout.max(Duration::from_secs(15));
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        self.prepare_for_queries_with_timeout(t)?;
        self.session.write("INBUF ON", t)?;
        self.session.write(cmd, t)?;

        let start = std::time::Instant::now();
        if !is_sim {
            // Give the 3458A parser a brief window to start executing CAL/SCAL and clear STB 0x10
            // before polling Ready, preventing a premature false-ready race on fast gateways.
            for _ in 0..6 {
                if should_abort() {
                    let _ = self.session.write("INBUF OFF", t);
                    return Err(MeterError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }

        while start.elapsed() < timeout {
            if should_abort() {
                let _ = self.session.write("INBUF OFF", t);
                return Err(MeterError::Cancelled);
            }
            if let Ok(true) = self.is_ready_for_instructions() {
                let _ = self.session.write("INBUF OFF", t);
                let errs = self.drain_errors()?;
                if !errs.is_empty() {
                    return Err(MeterError::Errors(errs));
                }
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        let _ = self.session.write("INBUF OFF", t);
        Err(MeterError::Transport(
            pandora_transport::TransportError::Timeout(timeout),
        ))
    }

    /// Executes HP 3458A external zero offset adjustment (`CAL 0[,<security_code>]`, Calibration
    /// Manual `03458-90017`) with a 4-terminal low-thermal short connected to the active terminals.
    /// Timeout: `HP3458A_CAL_ZERO_TIMEOUT_SECS` (600 s).
    pub fn run_artifact_cal_zero(&mut self, security_code: Option<&str>) -> Result<(), MeterError> {
        self.run_artifact_cal_zero_cancellable(security_code, || false)
    }

    pub fn run_artifact_cal_zero_cancellable<S>(
        &mut self,
        security_code: Option<&str>,
        should_abort: S,
    ) -> Result<(), MeterError>
    where
        S: FnMut() -> bool,
    {
        let cmd = Self::format_3458a_cal_cmd("0", security_code);
        let cal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_CAL_ZERO_TIMEOUT_SECS));
        self.execute_long_cal_command_cancellable(&cmd, cal_t, should_abort)
    }

    /// Executes HP 3458A external 10 V DC artifact gain adjustment (`CAL <exact_10v>[,<security_code>]`,
    /// Calibration Manual `03458-90017`) against a certified 10 V standard (e.g. Fluke 732B/C).
    /// Timeout: `HP3458A_CAL_10V_TIMEOUT_SECS` (180 s).
    pub fn run_artifact_cal_10v(
        &mut self,
        exact_volts: f64,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        self.run_artifact_cal_10v_cancellable(exact_volts, security_code, || false)
    }

    pub fn run_artifact_cal_10v_cancellable<S>(
        &mut self,
        exact_volts: f64,
        security_code: Option<&str>,
        should_abort: S,
    ) -> Result<(), MeterError>
    where
        S: FnMut() -> bool,
    {
        if !exact_volts.is_finite() || !(9.5..=10.5).contains(&exact_volts) {
            return Err(MeterError::InputLimitExceeded(format!(
                "3458A 10 V artifact value {exact_volts} V must lie within 9.5..=10.5 V"
            )));
        }
        let cmd = Self::format_3458a_cal_cmd(&format!("{exact_volts:.8}"), security_code);
        let cal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_CAL_10V_TIMEOUT_SECS));
        self.execute_long_cal_command_cancellable(&cmd, cal_t, should_abort)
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
        self.run_artifact_cal_10k_with_options_cancellable(
            exact_ohms,
            ocomp_on,
            delay_secs,
            security_code,
            || false,
        )
    }

    pub fn run_artifact_cal_10k_with_options_cancellable<S>(
        &mut self,
        exact_ohms: f64,
        ocomp_on: bool,
        delay_secs: f64,
        security_code: Option<&str>,
        should_abort: S,
    ) -> Result<(), MeterError>
    where
        S: FnMut() -> bool,
    {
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
        let t = self.io_timeout.max(Duration::from_secs(15));
        self.prepare_for_queries_with_timeout(t)?;
        let ocomp_cmd = if ocomp_on { "OCOMP ON" } else { "OCOMP OFF" };
        let delay_cmd = Self::format_delay_cmd(delay_secs);
        self.session.write(ocomp_cmd, t)?;
        self.session.write(&delay_cmd, t)?;
        self.ocomp_active_now = ocomp_on;
        self.live_state.ocomp_on = ocomp_on;
        self.live_state.delay_secs = Some(delay_secs);

        let cmd = Self::format_3458a_cal_cmd(&format!("{exact_ohms:.5}"), security_code);
        let cal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_CAL_10K_TIMEOUT_SECS));
        self.execute_long_cal_command_cancellable(&cmd, cal_t, should_abort)
    }

    /// Executes an HP 3458A High-Frequency AC Service Calibration step (`SCAL <val>[,<security_code>]`,
    /// Calibration Manual `03458-90017` p. 32 & p. 76). Valid `value_token`: `"1E5"`, `"10"`, `"1"`, `".1"`, `"0.1"`.
    pub fn run_artifact_scal(
        &mut self,
        value_token: &str,
        security_code: Option<&str>,
    ) -> Result<(), MeterError> {
        self.run_artifact_scal_cancellable(value_token, security_code, || false)
    }

    pub fn run_artifact_scal_cancellable<S>(
        &mut self,
        value_token: &str,
        security_code: Option<&str>,
        should_abort: S,
    ) -> Result<(), MeterError>
    where
        S: FnMut() -> bool,
    {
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
        let cmd = Self::format_3458a_scal_cmd(canonical, security_code);
        let scal_t = self
            .io_timeout
            .max(Duration::from_secs(HP3458A_SCAL_TIMEOUT_SECS));
        self.execute_long_cal_command_cancellable(&cmd, scal_t, should_abort)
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
    /// Uses `self.acal_security_code` when configured.
    pub fn start_acal_nonblocking(
        &mut self,
        kind: AcalKind,
        io_timeout: Duration,
    ) -> Result<(), MeterError> {
        let code = self.acal_security_code.clone();
        self.start_acal_nonblocking_with_code(kind, code.as_deref(), io_timeout)
    }

    /// Starts `ACAL <type>[,<code>]` asynchronously via `INBUF ON` and immediately reports
    /// an error if the 3458A refuses `ACAL` (e.g. missing/wrong security code setting STB bit 5).
    pub fn start_acal_nonblocking_with_code(
        &mut self,
        kind: AcalKind,
        security_code: Option<&str>,
        io_timeout: Duration,
    ) -> Result<(), MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let cmd = build_acal_command(kind, security_code)?;
        self.session.write("INBUF ON", t)?;
        self.session.write(&cmd, t)?;
        // If the 3458A immediately refused ACAL (e.g. secured without valid code), STB bit 5
        // (`0x20` Error) is asserted while STB bit 4 (`0x10` Ready) remains set; surface it now.
        if let Ok(stb) = self.session.read_stb() {
            if (stb & 0x20) != 0 {
                let _ = self.session.write("INBUF OFF", t);
                let errs = self.drain_errors()?;
                if !errs.is_empty() {
                    return Err(MeterError::Errors(errs));
                }
            }
        }
        Ok(())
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

    /// Reads a complete HP 3458A service footprint & condition snapshot (`ID?`, `REV?`, `OPT?`,
    /// `TEMP?`, `CALSTR?`, `CALNUM?`, `AUXERR?`, `ERRSTR?`, `CAL? 2,1`, `CAL? 1,1`, `CAL? 72`).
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
                    .filter(|v| v.is_finite())
            })
        };
        // HP 3458A Calibration Manual lists valid CAL? constants 1..=253 only; do not query 2941.
        let overloads_2941 = None;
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
        on_progress(0.05, "Sending INBUF ON and TEST command to HP 3458A...");
        self.session.write("INBUF ON", t)?;
        self.session.write("TEST", t.max(Duration::from_secs(90)))?;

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

        on_progress(1.0, "CalRAM write complete.");
        Ok(())
    }

    /// Safe CalRAM write: backs up the current `U132` image first, writes `image`, then reads
    /// the whole image back and compares it.
    ///
    /// 1. The current 2048-byte `U132` image is read with [`Self::dump_cal_nvram_u132`] and saved to
    ///    `backup_dir` via [`save_calram_u132_backup`]. If reading or saving fails nothing is
    ///    written to the meter.
    /// 2. The image is written with [`Self::write_calram_u132_cancellable`].
    /// 3. The image is read back with [`Self::verify_calram_u132_cancellable`]. Any difference is
    ///    returned as an error naming the first differing offset.
    ///
    /// Errors after the backup exists include the backup path. Returns the backup path on success.
    /// Requires `WriteGateMode::Meter3458ACalRamWriteUnlocked`.
    pub fn write_calram_u132_with_backup<S, P>(
        &mut self,
        image: &[u8],
        backup_dir: &Path,
        stem: &str,
        mut should_abort: S,
        mut on_progress: P,
    ) -> Result<PathBuf, MeterError>
    where
        S: FnMut() -> bool,
        P: FnMut(f32, &str),
    {
        validate_calram_image(image).map_err(MeterError::Parse)?;

        // Step 1: back up the current image. Failure here aborts before any write.
        let current = self
            .dump_cal_nvram_u132(|done, total| {
                if done % 32 == 0 || done == total {
                    on_progress(
                        0.15 * done as f32 / total as f32,
                        &format!("Backup: reading current U132 CalRAM ({done}/{total} B)..."),
                    );
                }
            })
            .map_err(|e| {
                MeterError::Parse(format!(
                    "CalRAM backup read failed, write not attempted: {e}"
                ))
            })?;
        let backup_path = save_calram_u132_backup(backup_dir, stem, "_prewrite", &current)
            .map_err(|e| {
                MeterError::Parse(format!(
                    "CalRAM backup could not be saved to {}, write not attempted: {e}",
                    backup_dir.display()
                ))
            })?;
        if should_abort() {
            return Err(MeterError::Cancelled);
        }

        // Step 2: write.
        self.write_calram_u132_cancellable(image, &mut should_abort, |frac, txt| {
            on_progress(0.15 + frac * 0.65, txt);
        })
        .map_err(|e| match e {
            MeterError::Cancelled => MeterError::Cancelled,
            other => MeterError::Parse(format!(
                "CalRAM write failed: {other}; pre-write backup: {}",
                backup_path.display()
            )),
        })?;

        // Step 3: read the whole image back and compare.
        let diffs = self
            .verify_calram_u132_cancellable(image, &mut should_abort, |frac, txt| {
                on_progress(0.80 + frac * 0.20, txt);
            })
            .map_err(|e| match e {
                MeterError::Cancelled => MeterError::Cancelled,
                other => MeterError::Parse(format!(
                    "CalRAM readback failed after write: {other}; pre-write backup: {}",
                    backup_path.display()
                )),
            })?;
        if let Some(&(off, exp, act)) = diffs.first() {
            return Err(MeterError::Parse(format!(
                "CalRAM readback mismatch: {} byte(s) differ, first at offset {off:#06X} \
                 (expected {exp:#04X}, read {act:#04X}); pre-write backup: {}",
                diffs.len(),
                backup_path.display()
            )));
        }
        on_progress(1.0, "CalRAM written and read back identically.");
        Ok(backup_path)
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

/// Saves a 2048-byte `U132` CalRAM image as `<stem>_calram_u132<tag>_<UTC timestamp>.bin` in
/// `dir` (created if missing) and returns the path. `tag` is empty for a manual backup.
pub fn save_calram_u132_backup(
    dir: &Path,
    stem: &str,
    tag: &str,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S");
    let path = dir.join(format!("{stem}_calram_u132{tag}_{ts}.bin"));
    std::fs::write(&path, bytes)?;
    Ok(path)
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

/// Schema version for `*_cal_constants_latest.dsv` and `*_cal_constants_history.dsv`.
/// Version 1 used `;` delimiters; version 2 uses pipe (`|`) delimiters with lossless escaping.
pub const CAL_CONSTANTS_DSV_SCHEMA_VERSION: u32 = 2;

fn sanitize_dsv_field(s: &str) -> String {
    pandora_transport::escape_pipe_field(s.trim())
}

/// Detects the schema version of a `*_cal_constants_latest.dsv` or `*_cal_constants_history.dsv` file.
pub fn detect_cal_constants_dsv_version(text: &str) -> Option<u32> {
    let marker = pandora_transport::parse_schema_version_header(text);
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with("timestamp_utc|temp_c|") || t == "cal_index|hpl_query|value" {
            return Some(marker.unwrap_or(CAL_CONSTANTS_DSV_SCHEMA_VERSION));
        }
        if t.starts_with("timestamp_utc;temp_c;") || t == "cal_index;hpl_query;value" {
            return Some(marker.unwrap_or(1));
        }
        return None;
    }
    marker
}

/// Upgrades a legacy v1 semicolon-delimited `*_cal_constants_*.dsv` file to schema v2
/// pipe-delimited (`|`) format. Returns `(upgraded_text, found_version)`.
pub fn upgrade_cal_constants_dsv_text(text: &str) -> Result<(String, u32), String> {
    let found = detect_cal_constants_dsv_version(text)
        .ok_or_else(|| "Not a Pandora 3458A cal constants DSV file.".to_string())?;
    if found > CAL_CONSTANTS_DSV_SCHEMA_VERSION {
        return Err(format!(
            "Cal constants DSV was written by a newer version of Pandora (schema {found}; supported up to {CAL_CONSTANTS_DSV_SCHEMA_VERSION})."
        ));
    }
    if found == CAL_CONSTANTS_DSV_SCHEMA_VERSION {
        return Ok((text.to_string(), found));
    }
    let mut out = String::with_capacity(text.len() + 64);
    out.push_str(&pandora_transport::format_schema_version_header(
        CAL_CONSTANTS_DSV_SCHEMA_VERSION,
    ));
    out.push('\n');
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with(pandora_transport::PANDORA_SCHEMA_VERSION_PREFIX) {
            continue;
        }
        if let Some(rest) = t.strip_prefix("# ") {
            if let Some((k, v)) = rest.split_once(';') {
                out.push_str("# ");
                out.push_str(&pandora_transport::escape_pipe_field(k.trim()));
                out.push('|');
                out.push_str(&pandora_transport::escape_pipe_field(v.trim()));
                out.push('\n');
                continue;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if t.starts_with('#') {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let cols: Vec<&str> = t.split(';').map(str::trim).collect();
        out.push_str(&pandora_transport::join_pipe_fields(&cols));
        out.push('\n');
    }
    Ok((out, found))
}

/// Writes BOTH:
/// 1. Atomically updates a single per-meter latest snapshot `<sanitized_slot>_cal_constants_latest.dsv`
///    (avoiding unbounded per-cycle file accumulation on long monitor runs), and
/// 2. Appends one timestamped row to `<sanitized_slot>_cal_constants_history.dsv` across columns
///    `timestamp_utc|temp_c|cal_1|cal_2|...|cal_253` so users can track any of the 253 constants over time.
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
    let temp_str = temp_c
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:.3}"))
        .unwrap_or_default();

    // 1. Update single per-meter latest snapshot DSV atomically (no per-cycle file proliferation)
    let snap_path = dir.join(format!("{stem}_cal_constants_latest.dsv"));
    let snap_tmp = dir.join(format!("{stem}_cal_constants_latest.dsv.tmp"));
    {
        let mut f = std::fs::File::create(&snap_tmp)?;
        writeln!(
            f,
            "{}",
            pandora_transport::format_schema_version_header(CAL_CONSTANTS_DSV_SCHEMA_VERSION)
        )?;
        writeln!(f, "# timestamp_utc|{}", sanitize_dsv_field(&ts_rfc))?;
        writeln!(f, "# slot_label|{}", sanitize_dsv_field(slot_label))?;
        writeln!(f, "# meter_id|{}", sanitize_dsv_field(id_str))?;
        writeln!(f, "# firmware_rev|{}", sanitize_dsv_field(rev))?;
        writeln!(f, "# temp_c|{temp_str}")?;
        writeln!(f, "cal_index|hpl_query|value")?;
        for idx in 1u16..=253u16 {
            let val = constants
                .get(&idx)
                .map(|s| sanitize_dsv_field(s))
                .unwrap_or_default();
            writeln!(f, "{idx}|CAL? {idx},1|{val}")?;
        }
        f.flush()?;
        f.sync_all()?;
    }
    std::fs::rename(&snap_tmp, &snap_path)?;

    // 2. Append one row to rolling time-series `<sanitized_slot>_cal_constants_history.dsv`
    let hist_path = dir.join(format!("{stem}_cal_constants_history.dsv"));
    // If an existing history file is still v1 semicolon-delimited, migrate it atomically first
    // (preserving a non-destructive `.pre-migration` backup) so delimiters are never mixed.
    if hist_path.is_file() {
        if let Ok(existing) = std::fs::read_to_string(&hist_path) {
            if let Some(v) = detect_cal_constants_dsv_version(&existing) {
                if v < CAL_CONSTANTS_DSV_SCHEMA_VERSION {
                    if let Ok((upgraded, _)) = upgrade_cal_constants_dsv_text(&existing) {
                        let mut backup_name =
                            hist_path.file_name().unwrap_or_default().to_os_string();
                        backup_name.push(".pre-migration");
                        let backup = hist_path.with_file_name(backup_name);
                        if !backup.is_file() {
                            if let Ok(mut bf) = std::fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&backup)
                            {
                                let _ = bf.write_all(existing.as_bytes());
                                let _ = bf.flush();
                                let _ = bf.sync_all();
                            }
                        }
                        let tmp = dir.join(format!("{stem}_cal_constants_history.dsv.tmp"));
                        if let Ok(mut tf) = std::fs::File::create(&tmp) {
                            if tf
                                .write_all(upgraded.as_bytes())
                                .and_then(|_| tf.flush())
                                .and_then(|_| tf.sync_all())
                                .is_ok()
                            {
                                let _ = std::fs::rename(&tmp, &hist_path);
                            }
                        }
                    }
                }
            }
        }
    }
    let write_header = !hist_path.exists() || std::fs::metadata(&hist_path)?.len() == 0;
    {
        let mut hf = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&hist_path)?;
        if write_header {
            writeln!(
                hf,
                "{}",
                pandora_transport::format_schema_version_header(CAL_CONSTANTS_DSV_SCHEMA_VERSION)
            )?;
            let mut hdr = String::from("timestamp_utc|temp_c");
            for idx in 1u16..=253u16 {
                hdr.push_str(&format!("|cal_{idx}"));
            }
            writeln!(hf, "{hdr}")?;
        }
        let mut row = format!("{}|{temp_str}", sanitize_dsv_field(&ts_rfc));
        for idx in 1u16..=253u16 {
            row.push('|');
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
