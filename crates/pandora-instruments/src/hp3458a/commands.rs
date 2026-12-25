//! Complete HP / Agilent / Keysight 3458A User's Guide (`03458-90014`, Chapter 6)
//! command-set support for the instrument library.
//!
//! Every command implemented here routes through the session's `GpibSession` transport
//! and remains strictly governed by the active `WriteGateMode` safety guard.

use super::{Hp3458ADriver, MeterError};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// `BEEP` mode for HP 3458A (`03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458ABeepMode {
    On,
    Off,
    Once,
}

impl Hp3458ABeepMode {
    pub const fn as_hpl(self) -> &'static str {
        match self {
            Self::On => "ON",
            Self::Off => "OFF",
            Self::Once => "ONCE",
        }
    }
}

/// Rear-panel `EXTOUT` BNC event source (`03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458AExtOutEvent {
    Off,
    /// Input complete (`ICOMP`)
    Icomp,
    /// Single pulse (`ONCE`)
    Once,
    /// Aperture active (`APER`)
    Aper,
    /// Burst complete (`BCOMP`)
    Bcomp,
    /// Reading complete (`RCOMP`)
    Rcomp,
    /// Service request (`SRQ`)
    Srq,
}

impl Hp3458AExtOutEvent {
    pub const fn as_hpl(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Icomp => "ICOMP",
            Self::Once => "ONCE",
            Self::Aper => "APER",
            Self::Bcomp => "BCOMP",
            Self::Rcomp => "RCOMP",
            Self::Srq => "SRQ",
        }
    }
}

/// Signal polarity for `EXTOUT` and `SLOPE` (`03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458APolarity {
    Pos,
    Neg,
}

impl Hp3458APolarity {
    pub const fn as_hpl(self) -> &'static str {
        match self {
            Self::Pos => "POS",
            Self::Neg => "NEG",
        }
    }
}

/// Input coupling for `LEVEL` trigger threshold (`03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458ALevelCoupling {
    Ac,
    Dc,
}

impl Hp3458ALevelCoupling {
    pub const fn as_hpl(self) -> &'static str {
        match self {
            Self::Ac => "AC",
            Self::Dc => "DC",
        }
    }
}

/// Front-panel `MENU` display mode (`03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458AMenuMode {
    Full,
    Short,
}

impl Hp3458AMenuMode {
    pub const fn as_hpl(self) -> &'static str {
        match self {
            Self::Full => "FULL",
            Self::Short => "SHORT",
        }
    }
}

/// Reading memory storage format for `MFORMAT` (`03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458AMemFormat {
    Ascii,
    Sint,
    Dint,
    Sreal,
    Dreal,
}

impl Hp3458AMemFormat {
    pub const fn as_hpl(self) -> &'static str {
        match self {
            Self::Ascii => "ASCII",
            Self::Sint => "SINT",
            Self::Dint => "DINT",
            Self::Sreal => "SREAL",
            Self::Dreal => "DREAL",
        }
    }
}

/// Synchronization source for `SSRC` (`SETACV SYNC`, `SSAC`, `SSDC`; `03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458ASyncSource {
    Auto,
    Ext,
    Hold,
    Level,
    Line,
    Sgl,
    Syn,
}

impl Hp3458ASyncSource {
    pub const fn as_hpl(self) -> &'static str {
        match self {
            Self::Auto => "AUTO",
            Self::Ext => "EXT",
            Self::Hold => "HOLD",
            Self::Level => "LEVEL",
            Self::Line => "LINE",
            Self::Sgl => "SGL",
            Self::Syn => "SYN",
        }
    }
}

/// Power-line frequency setting for `LFREQ` (`03458-90014` Chapter 6).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Hp3458ALineFreq {
    Auto,
    Line,
    Hz(f64),
}

/// Validates an HP 3458A subprogram name (`1..=10` ASCII alphanumeric characters, starting with
/// an ASCII letter) per HP 3458A User's Guide (`03458-90014`, Chapter 6: `SUB`/`CALL`/`DELSUB`).
pub fn validate_3458a_sub_name(name: &str) -> Result<String, MeterError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 10 {
        return Err(MeterError::Parse(format!(
            "3458A subprogram name `{trimmed}` must be 1..=10 characters"
        )));
    }
    let mut chars = trimmed.chars();
    let first = chars.next().unwrap_or('\0');
    if !first.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric()) {
        return Err(MeterError::Parse(format!(
            "3458A subprogram name `{trimmed}` must start with a letter and be ASCII alphanumeric"
        )));
    }
    Ok(trimmed.to_ascii_uppercase())
}

/// Validates a math operation or register identifier (`MMATH`, `RMATH`, `SMATH`).
fn validate_3458a_ident(label: &str, token: &str) -> Result<String, MeterError> {
    let trimmed = token.trim();
    if trimmed.is_empty()
        || trimmed.len() > 16
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(MeterError::Parse(format!(
            "Invalid 3458A {label} identifier `{trimmed}`"
        )));
    }
    Ok(trimmed.to_ascii_uppercase())
}

fn format_optional_range_res(
    verb: &str,
    max_input: Option<f64>,
    pct_resolution: Option<f64>,
) -> Result<String, MeterError> {
    match (max_input, pct_resolution) {
        (None, None) => Ok(verb.to_string()),
        (Some(max_in), None) => {
            if !max_in.is_finite() || max_in <= 0.0 {
                return Err(MeterError::Parse(format!(
                    "{verb} max_input must be finite and positive, got {max_in}"
                )));
            }
            Ok(format!("{verb} {max_in:E}"))
        }
        (Some(max_in), Some(pct)) => {
            if !max_in.is_finite() || max_in <= 0.0 || !pct.is_finite() || pct <= 0.0 {
                return Err(MeterError::Parse(format!(
                    "{verb} parameters must be finite and positive, got ({max_in}, {pct})"
                )));
            }
            Ok(format!("{verb} {max_in:E},{pct:E}"))
        }
        (None, Some(pct)) => {
            if !pct.is_finite() || pct <= 0.0 {
                return Err(MeterError::Parse(format!(
                    "{verb} resolution must be finite and positive, got {pct}"
                )));
            }
            Ok(format!("{verb} AUTO,{pct:E}"))
        }
    }
}

impl Hp3458ADriver {
    fn cmd_timeout(&self) -> Duration {
        self.io_timeout.max(Duration::from_secs(10))
    }

    // -------------------------------------------------------------------------
    // GPIB / System / Status / Trigger / Timing / Audio Commands
    // -------------------------------------------------------------------------

    /// Sets the HP-IB primary address (`ADDRESS <0..=30>`).
    pub fn set_gpib_address(&mut self, addr: u8) -> Result<(), MeterError> {
        if addr > 30 {
            return Err(MeterError::Parse(format!(
                "ADDRESS must be 0..=30, got {addr}"
            )));
        }
        self.session
            .write(&format!("ADDRESS {addr}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Queries the HP-IB primary address (`ADDRESS?`).
    pub fn query_gpib_address(&mut self) -> Result<u8, MeterError> {
        let raw = self.session.query("ADDRESS?", self.cmd_timeout())?;
        let cleaned = raw
            .trim()
            .strip_prefix("ADDRESS")
            .unwrap_or(raw.trim())
            .trim();
        cleaned
            .parse::<f64>()
            .ok()
            .map(|v| v.round() as i32)
            .and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| MeterError::Parse(format!("ADDRESS? parse error ({raw:?})")))
    }

    /// Configures or sounds the internal beeper (`BEEP ON|OFF|ONCE`).
    pub fn set_beep(&mut self, mode: Hp3458ABeepMode) -> Result<(), MeterError> {
        self.session
            .write(&format!("BEEP {}", mode.as_hpl()), self.cmd_timeout())?;
        Ok(())
    }

    /// Sounds a tone on the internal speaker (`TONE [<freq_hz>[,<duration_secs>]]`).
    /// Manual ranges: frequency `100..=10000` Hz, duration `0.01..=10.0` s.
    pub fn play_tone(
        &mut self,
        freq_hz: Option<f64>,
        duration_secs: Option<f64>,
    ) -> Result<(), MeterError> {
        let cmd = match (freq_hz, duration_secs) {
            (None, None) => "TONE".to_string(),
            (Some(f), None) => {
                if !f.is_finite() || !(100.0..=10_000.0).contains(&f) {
                    return Err(MeterError::Parse(format!(
                        "TONE frequency must be 100..=10000 Hz, got {f}"
                    )));
                }
                format!("TONE {f}")
            }
            (Some(f), Some(d)) => {
                if !f.is_finite()
                    || !(100.0..=10_000.0).contains(&f)
                    || !d.is_finite()
                    || !(0.01..=10.0).contains(&d)
                {
                    return Err(MeterError::Parse(format!(
                        "TONE parameters out of range: freq={f} Hz (100..=10000), dur={d} s (0.01..=10)"
                    )));
                }
                format!("TONE {f},{d}")
            }
            (None, Some(_)) => {
                return Err(MeterError::Parse(
                    "TONE duration requires frequency to be specified".to_string(),
                ));
            }
        };
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Enables or disables input/syntax defeat mode (`DEFEAT ON|OFF`).
    pub fn set_defeat(&mut self, enable: bool) -> Result<(), MeterError> {
        let arg = if enable { "ON" } else { "OFF" };
        self.session
            .write(&format!("DEFEAT {arg}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Defines a shifted user front-panel key (`DEFKEY <0..=9>,'<command>'`).
    pub fn define_key(&mut self, key_num: u8, command: &str) -> Result<(), MeterError> {
        if key_num > 9 {
            return Err(MeterError::Parse(format!(
                "DEFKEY key_num must be 0..=9, got {key_num}"
            )));
        }
        let trimmed = command.trim();
        if trimmed.len() > 40
            || trimmed
                .chars()
                .any(|c| !c.is_ascii() || c.is_ascii_control() || c == '\'' || c == '\n')
        {
            return Err(MeterError::Parse(
                "DEFKEY command must be <= 40 printable ASCII chars without single quotes"
                    .to_string(),
            ));
        }
        self.session
            .write(&format!("DEFKEY {key_num},'{trimmed}'"), self.cmd_timeout())?;
        Ok(())
    }

    /// Runs the HP 3458A internal hardware diagnostic routine (`DIAGNOST`).
    pub fn run_diagnostics(&mut self) -> Result<(), MeterError> {
        self.session
            .write("DIAGNOST", self.io_timeout.max(Duration::from_secs(60)))?;
        Ok(())
    }

    /// Sets the Error Register mask (`EMASK <0..=65535>`).
    pub fn set_error_mask(&mut self, mask: u16) -> Result<(), MeterError> {
        self.session
            .write(&format!("EMASK {mask}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Configures the rear-panel External Output BNC pulse (`EXTOUT <event>[,<polarity>]`).
    pub fn set_extout(
        &mut self,
        event: Hp3458AExtOutEvent,
        polarity: Option<Hp3458APolarity>,
    ) -> Result<(), MeterError> {
        let cmd = match polarity {
            Some(pol) => format!("EXTOUT {},{}", event.as_hpl(), pol.as_hpl()),
            None => format!("EXTOUT {}", event.as_hpl()),
        };
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Queries the integer-format (`SINT`/`DINT`) reading scale factor (`ISCALE?`).
    pub fn query_iscale(&mut self) -> Result<f64, MeterError> {
        let raw = self.session.query("ISCALE?", self.cmd_timeout())?;
        let cleaned = raw
            .trim()
            .strip_prefix("ISCALE")
            .unwrap_or(raw.trim())
            .trim();
        cleaned
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("ISCALE? parse error ({raw:?}): {e}")))
    }

    /// Sets the analog trigger level (`LEVEL <percent -500..=500>[,<AC|DC>]`).
    pub fn set_trigger_level(
        &mut self,
        percent: f64,
        coupling: Option<Hp3458ALevelCoupling>,
    ) -> Result<(), MeterError> {
        if !percent.is_finite() || !(-500.0..=500.0).contains(&percent) {
            return Err(MeterError::Parse(format!(
                "LEVEL percent must be -500..=500, got {percent}"
            )));
        }
        let cmd = match coupling {
            Some(c) => format!("LEVEL {percent},{}", c.as_hpl()),
            None => format!("LEVEL {percent}"),
        };
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Sets the trigger slope (`SLOPE POS|NEG`).
    pub fn set_trigger_slope(&mut self, polarity: Hp3458APolarity) -> Result<(), MeterError> {
        self.session
            .write(&format!("SLOPE {}", polarity.as_hpl()), self.cmd_timeout())?;
        Ok(())
    }

    /// Sets the power-line frequency reference (`LFREQ AUTO|LINE|<freq_hz>`).
    pub fn set_line_frequency(&mut self, freq: Hp3458ALineFreq) -> Result<(), MeterError> {
        let cmd = match freq {
            Hp3458ALineFreq::Auto => "LFREQ AUTO".to_string(),
            Hp3458ALineFreq::Line => "LFREQ LINE".to_string(),
            Hp3458ALineFreq::Hz(hz) => {
                if !hz.is_finite() || !(45.0..=440.0).contains(&hz) {
                    return Err(MeterError::Parse(format!(
                        "LFREQ frequency must be 45..=440 Hz, got {hz}"
                    )));
                }
                format!("LFREQ {hz}")
            }
        };
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Measures and returns the AC power-line frequency in Hz (`LINE?`).
    pub fn query_line_frequency_hz(&mut self) -> Result<f64, MeterError> {
        let raw = self.session.query("LINE?", self.cmd_timeout())?;
        let cleaned = raw.trim().strip_prefix("LINE").unwrap_or(raw.trim()).trim();
        cleaned
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("LINE? parse error ({raw:?}): {e}")))
    }

    /// Selects the front-panel menu mode (`MENU FULL|SHORT`).
    pub fn set_menu_mode(&mut self, mode: Hp3458AMenuMode) -> Result<(), MeterError> {
        self.session
            .write(&format!("MENU {}", mode.as_hpl()), self.cmd_timeout())?;
        Ok(())
    }

    /// Sets the HP-IB Service Request enable mask (`RQS <0..=255>`).
    pub fn set_rqs_mask(&mut self, mask: u8) -> Result<(), MeterError> {
        self.session
            .write(&format!("RQS {mask}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Asserts the HP-IB SRQ line (`SRQ`).
    pub fn assert_srq(&mut self) -> Result<(), MeterError> {
        self.session.write("SRQ", self.cmd_timeout())?;
        Ok(())
    }

    /// Locks or unlocks calibration/security protection (`SECURE ON|OFF[,<code>]`).
    /// Always remains strictly governed by `WriteGateMode`.
    pub fn set_security(&mut self, secure: bool, code: Option<&str>) -> Result<(), MeterError> {
        let state = if secure { "ON" } else { "OFF" };
        let cmd = match code.map(str::trim).filter(|s| !s.is_empty()) {
            Some(c) => {
                if c.chars()
                    .any(|ch| !ch.is_ascii() || ch.is_ascii_control() || ch == ';')
                {
                    return Err(MeterError::Parse(
                        "SECURE code must be printable ASCII without `;`".to_string(),
                    ));
                }
                format!("SECURE {state},{c}")
            }
            None => format!("SECURE {state}"),
        };
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Enables or disables the external trigger buffer (`TBUFF ON|OFF`).
    pub fn set_trigger_buffer(&mut self, enable: bool) -> Result<(), MeterError> {
        let arg = if enable { "ON" } else { "OFF" };
        self.session
            .write(&format!("TBUFF {arg}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Sets the internal sample timer interval (`TIMER <1e-5..=6000>` s).
    pub fn set_timer_secs(&mut self, interval_secs: f64) -> Result<(), MeterError> {
        if !interval_secs.is_finite() || !(1.0e-5..=6000.0).contains(&interval_secs) {
            return Err(MeterError::Parse(format!(
                "TIMER interval must be 1e-5..=6000 s, got {interval_secs}"
            )));
        }
        self.session
            .write(&format!("TIMER {interval_secs:E}"), self.cmd_timeout())?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Measurement Functions: Direct Sampling, Sub-Sampling, Period, Ratio, Sweep
    // -------------------------------------------------------------------------

    /// Configures direct-sampling AC voltage (`DSAC [<max_input>[,<%_resolution>]]`).
    pub fn configure_dsac(
        &mut self,
        max_input: Option<f64>,
        pct_resolution: Option<f64>,
    ) -> Result<(), MeterError> {
        let cmd = format_optional_range_res("DSAC", max_input, pct_resolution)?;
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Configures direct-sampling DC voltage (`DSDC [<max_input>[,<%_resolution>]]`).
    pub fn configure_dsdc(
        &mut self,
        max_input: Option<f64>,
        pct_resolution: Option<f64>,
    ) -> Result<(), MeterError> {
        let cmd = format_optional_range_res("DSDC", max_input, pct_resolution)?;
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Configures sub-sampled AC voltage (`SSAC [<max_input>[,<%_resolution>]]`).
    pub fn configure_ssac(
        &mut self,
        max_input: Option<f64>,
        pct_resolution: Option<f64>,
    ) -> Result<(), MeterError> {
        let cmd = format_optional_range_res("SSAC", max_input, pct_resolution)?;
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Configures sub-sampled DC voltage (`SSDC [<max_input>[,<%_resolution>]]`).
    pub fn configure_ssdc(
        &mut self,
        max_input: Option<f64>,
        pct_resolution: Option<f64>,
    ) -> Result<(), MeterError> {
        let cmd = format_optional_range_res("SSDC", max_input, pct_resolution)?;
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Queries the active sub-sampling parameters (`SSPARM?`).
    pub fn query_subsampling_params(&mut self) -> Result<String, MeterError> {
        let raw = self.session.query("SSPARM?", self.cmd_timeout())?;
        Ok(raw
            .trim()
            .strip_prefix("SSPARM")
            .unwrap_or(raw.trim())
            .trim()
            .to_string())
    }

    /// Sets the synchronization source for `SETACV SYNC` / `SSAC` / `SSDC` (`SSRC <source>`).
    pub fn set_sync_source(&mut self, src: Hp3458ASyncSource) -> Result<(), MeterError> {
        self.session
            .write(&format!("SSRC {}", src.as_hpl()), self.cmd_timeout())?;
        Ok(())
    }

    /// Configures period measurement (`PER [<max_input>[,<%_resolution>]]`).
    pub fn configure_period(
        &mut self,
        max_input: Option<f64>,
        pct_resolution: Option<f64>,
    ) -> Result<(), MeterError> {
        let cmd = format_optional_range_res("PER", max_input, pct_resolution)?;
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Enables or disables DCV/ACV ratio measurements (`RATIO ON|OFF`).
    pub fn set_ratio(&mut self, enable: bool) -> Result<(), MeterError> {
        let arg = if enable { "ON" } else { "OFF" };
        self.session
            .write(&format!("RATIO {arg}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Configures high-speed sampled sweep (`SWEEP <interval_secs>,<count>`).
    /// Manual ranges: `interval_secs` `2e-8..=6000.0` s, `count` `1..=16_777_215`.
    pub fn configure_sweep(&mut self, interval_secs: f64, count: u32) -> Result<(), MeterError> {
        if !interval_secs.is_finite() || !(2.0e-8..=6000.0).contains(&interval_secs) {
            return Err(MeterError::Parse(format!(
                "SWEEP interval must be 2e-8..=6000 s, got {interval_secs}"
            )));
        }
        if count == 0 || count > 16_777_215 {
            return Err(MeterError::Parse(format!(
                "SWEEP count must be 1..=16777215, got {count}"
            )));
        }
        self.session.write(
            &format!("SWEEP {interval_secs:E},{count}"),
            self.cmd_timeout(),
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Reading Memory, Math, State & Subprogram Commands
    // -------------------------------------------------------------------------

    /// Queries the number of readings stored in reading memory (`MCOUNT?`).
    pub fn query_memory_count(&mut self) -> Result<u32, MeterError> {
        let raw = self.session.query("MCOUNT?", self.cmd_timeout())?;
        let cleaned = raw
            .trim()
            .strip_prefix("MCOUNT")
            .unwrap_or(raw.trim())
            .trim();
        cleaned
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v.round() as u32)
            .ok_or_else(|| MeterError::Parse(format!("MCOUNT? parse error ({raw:?})")))
    }

    /// Sets the reading memory storage format (`MFORMAT ASCII|SINT|DINT|SREAL|DREAL`).
    pub fn set_memory_format(&mut self, fmt: Hp3458AMemFormat) -> Result<(), MeterError> {
        self.session
            .write(&format!("MFORMAT {}", fmt.as_hpl()), self.cmd_timeout())?;
        Ok(())
    }

    /// Partitions internal memory (`MSIZE [<reading_bytes>[,<subprogram_bytes>]]`).
    pub fn set_memory_size(
        &mut self,
        reading_bytes: Option<u32>,
        subprogram_bytes: Option<u32>,
    ) -> Result<(), MeterError> {
        let cmd = match (reading_bytes, subprogram_bytes) {
            (None, None) => "MSIZE".to_string(),
            (Some(r), None) => format!("MSIZE {r}"),
            (Some(r), Some(s)) => format!("MSIZE {r},{s}"),
            (None, Some(_)) => {
                return Err(MeterError::Parse(
                    "MSIZE subprogram_bytes requires reading_bytes".to_string(),
                ));
            }
        };
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Recalls readings from reading memory (`RMEM <first>[,<count>[,<record>]]`).
    pub fn recall_memory(
        &mut self,
        first: u32,
        count: Option<u32>,
        record: Option<u32>,
    ) -> Result<String, MeterError> {
        if first == 0 {
            return Err(MeterError::Parse("RMEM first index must be >= 1".into()));
        }
        let cmd = match (count, record) {
            (None, None) => format!("RMEM {first}"),
            (Some(c), None) => {
                if c == 0 {
                    return Err(MeterError::Parse("RMEM count must be >= 1".into()));
                }
                format!("RMEM {first},{c}")
            }
            (Some(c), Some(r)) => {
                if c == 0 || r == 0 {
                    return Err(MeterError::Parse(
                        "RMEM count and record must be >= 1".into(),
                    ));
                }
                format!("RMEM {first},{c},{r}")
            }
            (None, Some(_)) => {
                return Err(MeterError::Parse(
                    "RMEM record requires count to be specified".into(),
                ));
            }
        };
        let raw = self.session.query(&cmd, self.cmd_timeout())?;
        Ok(raw)
    }

    /// Configures real-time math operations (`MMATH <op1>[,<op2>]`).
    pub fn set_memory_math(&mut self, op1: &str, op2: Option<&str>) -> Result<(), MeterError> {
        let p1 = validate_3458a_ident("MMATH", op1)?;
        let cmd = match op2 {
            Some(o2) => {
                let p2 = validate_3458a_ident("MMATH", o2)?;
                format!("MMATH {p1},{p2}")
            }
            None => format!("MMATH {p1}"),
        };
        self.session.write(&cmd, self.cmd_timeout())?;
        Ok(())
    }

    /// Reads a math register (`RMATH <register>`).
    pub fn read_math_register(&mut self, register: &str) -> Result<f64, MeterError> {
        let reg = validate_3458a_ident("RMATH", register)?;
        let raw = self
            .session
            .query(&format!("RMATH {reg}"), self.cmd_timeout())?;
        let cleaned = raw
            .trim()
            .strip_prefix("RMATH")
            .unwrap_or(raw.trim())
            .trim();
        cleaned
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("RMATH {reg} parse error ({raw:?}): {e}")))
    }

    /// Stores a value into a writable math register (`SMATH <register>,<value>`).
    pub fn store_math_register(&mut self, register: &str, value: f64) -> Result<(), MeterError> {
        if !value.is_finite() {
            return Err(MeterError::Parse(format!(
                "SMATH value must be finite, got {value}"
            )));
        }
        let reg = validate_3458a_ident("SMATH", register)?;
        self.session
            .write(&format!("SMATH {reg},{value:E}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Saves the current instrument state into nonvolatile register `0..=9` (`SSTATE <0..=9>`).
    pub fn save_state(&mut self, register: u8) -> Result<(), MeterError> {
        if register > 9 {
            return Err(MeterError::Parse(format!(
                "SSTATE register must be 0..=9, got {register}"
            )));
        }
        self.session
            .write(&format!("SSTATE {register}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Recalls a saved instrument state from nonvolatile register `0..=9` (`RSTATE <0..=9>`).
    pub fn recall_state(&mut self, register: u8) -> Result<(), MeterError> {
        if register > 9 {
            return Err(MeterError::Parse(format!(
                "RSTATE register must be 0..=9, got {register}"
            )));
        }
        self.session
            .write(&format!("RSTATE {register}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Begins definition of a user subprogram (`SUB <name>`).
    pub fn begin_subprogram(&mut self, name: &str) -> Result<(), MeterError> {
        let valid = validate_3458a_sub_name(name)?;
        self.session
            .write(&format!("SUB {valid}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Ends definition of the current user subprogram (`SUBEND`).
    pub fn end_subprogram(&mut self) -> Result<(), MeterError> {
        self.session.write("SUBEND", self.cmd_timeout())?;
        Ok(())
    }

    /// Executes a stored user subprogram (`CALL <name>`).
    pub fn call_subprogram(&mut self, name: &str) -> Result<(), MeterError> {
        let valid = validate_3458a_sub_name(name)?;
        self.session
            .write(&format!("CALL {valid}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Pauses execution of a running subprogram (`PAUSE`).
    pub fn pause_subprogram(&mut self) -> Result<(), MeterError> {
        self.session.write("PAUSE", self.cmd_timeout())?;
        Ok(())
    }

    /// Resumes a paused subprogram (`CONT`).
    pub fn continue_subprogram(&mut self) -> Result<(), MeterError> {
        self.session.write("CONT", self.cmd_timeout())?;
        Ok(())
    }

    /// Deletes a stored user subprogram (`DELSUB <name>`).
    pub fn delete_subprogram(&mut self, name: &str) -> Result<(), MeterError> {
        let valid = validate_3458a_sub_name(name)?;
        self.session
            .write(&format!("DELSUB {valid}"), self.cmd_timeout())?;
        Ok(())
    }

    /// Compresses subprogram memory (`COMPRESS`).
    pub fn compress_subprogram_memory(&mut self) -> Result<(), MeterError> {
        self.session.write("COMPRESS", self.cmd_timeout())?;
        Ok(())
    }

    /// Clears all stored user subprograms (`PURGE`).
    pub fn purge_subprograms(&mut self) -> Result<(), MeterError> {
        self.session.write("PURGE", self.cmd_timeout())?;
        Ok(())
    }

    /// Clears all stored subprograms and stored states (`SCRATCH`).
    pub fn scratch_memory(&mut self) -> Result<(), MeterError> {
        self.session.write("SCRATCH", self.cmd_timeout())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{
        check_gate, EndpointConfig, GpibSession, TransportError, WriteGateMode,
    };
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct RecordingSession {
        endpoint: EndpointConfig,
        gate: WriteGateMode,
        enforce_gate: bool,
        tx: Arc<Mutex<Vec<String>>>,
        rx: VecDeque<String>,
    }

    impl RecordingSession {
        fn new(
            gate: WriteGateMode,
            enforce_gate: bool,
            replies: Vec<&str>,
        ) -> (Self, Arc<Mutex<Vec<String>>>) {
            let tx = Arc::new(Mutex::new(Vec::new()));
            let sess = Self {
                endpoint: EndpointConfig::Simulated {
                    profile: "hp3458a".into(),
                    pad: 22,
                },
                gate,
                enforce_gate,
                tx: tx.clone(),
                rx: replies.into_iter().map(String::from).collect(),
            };
            (sess, tx)
        }
    }

    impl GpibSession for RecordingSession {
        fn target_name(&self) -> &str {
            "REC_3458A"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.endpoint
        }
        fn gate_mode(&self) -> WriteGateMode {
            self.gate
        }
        fn set_gate_mode(&mut self, mode: WriteGateMode) {
            self.gate = mode;
        }
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
            if self.enforce_gate {
                check_gate(cmd, self.gate)?;
            }
            self.tx.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
            Ok(self.rx.pop_front().unwrap_or_else(|| "0".to_string()))
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0x10)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
        fn go_local(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn all_46_documented_3458a_commands_format_and_dispatch() {
        let (sess, tx) = RecordingSession::new(
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_100v: false,
            },
            false,
            vec![
                "22",
                "1.5258789E-04",
                "60.001",
                "1.0E-06,100",
                "128",
                "+1.00001E+01,+1.00002E+01",
                "10.00005",
            ],
        );
        let mut drv = Hp3458ADriver::new(Box::new(sess));

        drv.set_gpib_address(22).unwrap();
        assert_eq!(drv.query_gpib_address().unwrap(), 22);
        drv.set_beep(Hp3458ABeepMode::Once).unwrap();
        drv.play_tone(Some(1000.0), Some(0.25)).unwrap();
        drv.set_defeat(false).unwrap();
        drv.define_key(1, "DCV 10").unwrap();
        drv.run_diagnostics().unwrap();
        drv.set_error_mask(65535).unwrap();
        drv.set_extout(Hp3458AExtOutEvent::Icomp, Some(Hp3458APolarity::Neg))
            .unwrap();
        assert!((drv.query_iscale().unwrap() - 1.525_878_9e-4).abs() < 1e-12);
        drv.set_trigger_level(25.0, Some(Hp3458ALevelCoupling::Dc))
            .unwrap();
        drv.set_trigger_slope(Hp3458APolarity::Pos).unwrap();
        drv.set_line_frequency(Hp3458ALineFreq::Hz(60.0)).unwrap();
        assert!((drv.query_line_frequency_hz().unwrap() - 60.001).abs() < 1e-6);
        drv.set_menu_mode(Hp3458AMenuMode::Full).unwrap();
        drv.set_rqs_mask(0x10).unwrap();
        drv.assert_srq().unwrap();
        drv.set_security(true, Some("3458")).unwrap();
        drv.set_trigger_buffer(true).unwrap();
        drv.set_timer_secs(0.01).unwrap();

        drv.configure_dsac(Some(10.0), None).unwrap();
        drv.configure_dsdc(Some(10.0), None).unwrap();
        drv.configure_ssac(Some(1.0), Some(0.01)).unwrap();
        drv.configure_ssdc(Some(1.0), None).unwrap();
        assert_eq!(drv.query_subsampling_params().unwrap(), "1.0E-06,100");
        drv.set_sync_source(Hp3458ASyncSource::Level).unwrap();
        drv.configure_period(Some(10.0), None).unwrap();
        drv.set_ratio(true).unwrap();
        drv.configure_sweep(1.0e-4, 1000).unwrap();

        assert_eq!(drv.query_memory_count().unwrap(), 128);
        drv.set_memory_format(Hp3458AMemFormat::Dint).unwrap();
        drv.set_memory_size(Some(16384), Some(4096)).unwrap();
        let mem = drv.recall_memory(1, Some(2), Some(1)).unwrap();
        assert!(mem.contains("1.00001E+01"));
        drv.set_memory_math("STAT", Some("NULL")).unwrap();
        assert!((drv.read_math_register("MEAN").unwrap() - 10.00005).abs() < 1e-9);
        drv.store_math_register("OFFSET", 0.001).unwrap();

        drv.save_state(1).unwrap();
        drv.recall_state(1).unwrap();
        drv.begin_subprogram("MYTEST").unwrap();
        drv.end_subprogram().unwrap();
        drv.call_subprogram("MYTEST").unwrap();
        drv.pause_subprogram().unwrap();
        drv.continue_subprogram().unwrap();
        drv.delete_subprogram("MYTEST").unwrap();
        drv.compress_subprogram_memory().unwrap();
        drv.purge_subprograms().unwrap();
        drv.scratch_memory().unwrap();

        let sent = tx.lock().unwrap().clone();
        let expected_headers = [
            "ADDRESS", "BEEP", "CALL", "COMPRESS", "CONT", "DEFEAT", "DEFKEY", "DELSUB",
            "DIAGNOST", "DSAC", "DSDC", "EMASK", "EXTOUT", "ISCALE?", "LEVEL", "LFREQ", "LINE?",
            "MCOUNT?", "MENU", "MFORMAT", "MMATH", "MSIZE", "PAUSE", "PER", "PURGE", "RATIO",
            "RMATH", "RMEM", "RQS", "RSTATE", "SCRATCH", "SECURE", "SLOPE", "SMATH", "SRQ", "SSAC",
            "SSDC", "SSPARM?", "SSRC", "SSTATE", "SUB", "SUBEND", "SWEEP", "TBUFF", "TIMER",
            "TONE",
        ];
        for hdr in expected_headers {
            assert!(
                sent.iter()
                    .any(|c| c == hdr || c.starts_with(&format!("{hdr} "))),
                "Expected command header `{hdr}` to be emitted; sent={sent:?}"
            );
        }
    }

    #[test]
    fn sensitive_commands_stay_blocked_in_readonly_gate() {
        let (sess, _tx) = RecordingSession::new(WriteGateMode::ReadOnly, true, vec![]);
        let mut drv = Hp3458ADriver::new(Box::new(sess));

        assert!(matches!(
            drv.set_security(false, Some("3458")),
            Err(MeterError::Transport(TransportError::GateRefused { .. }))
        ));
        assert!(matches!(
            drv.run_diagnostics(),
            Err(MeterError::Transport(TransportError::GateRefused { .. }))
        ));
        assert!(matches!(
            drv.scratch_memory(),
            Err(MeterError::Transport(TransportError::GateRefused { .. }))
        ));
        assert!(matches!(
            drv.set_gpib_address(10),
            Err(MeterError::Transport(TransportError::GateRefused { .. }))
        ));
    }

    #[test]
    fn parameter_validation_rejects_out_of_range_values() {
        let (sess, _tx) = RecordingSession::new(
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_100v: false,
            },
            false,
            vec![],
        );
        let mut drv = Hp3458ADriver::new(Box::new(sess));

        assert!(drv.set_gpib_address(31).is_err());
        assert!(drv.define_key(10, "DCV 10").is_err());
        assert!(drv.set_trigger_level(600.0, None).is_err());
        assert!(drv.set_line_frequency(Hp3458ALineFreq::Hz(10.0)).is_err());
        assert!(drv.set_timer_secs(1e-7).is_err());
        assert!(drv.configure_sweep(1e-9, 10).is_err());
        assert!(drv.configure_sweep(1e-3, 0).is_err());
        assert!(drv.save_state(10).is_err());
        assert!(drv.recall_state(10).is_err());
        assert!(drv.begin_subprogram("1INVALID").is_err());
        assert!(drv.play_tone(Some(50.0), None).is_err());
    }
}
