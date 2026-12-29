//! HP / Agilent / Keysight 3458A identification, queries, command formatting and reply decoding.

use super::{Hp3458ADriver, MeterError};
use chrono::Utc;
use pandora_transport::EndpointConfig;
use std::time::Duration;

impl Hp3458ADriver {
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
        let t = io_timeout.max(Duration::from_secs(2));
        self.session.set_io_timeout(t);
        let _ = self.session.clear();
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }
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
        self.io_timeout = t;
        self.session.set_io_timeout(t);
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

    pub(super) fn format_3458a_cal_cmd(value_str: &str, security_code: Option<&str>) -> String {
        match security_code
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")
        {
            Some(code) => format!("CAL {value_str},{code}"),
            None => format!("CAL {value_str}"),
        }
    }

    pub(super) fn format_3458a_scal_cmd(value_str: &str, security_code: Option<&str>) -> String {
        match security_code
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")
        {
            Some(code) => format!("SCAL {value_str},{code}"),
            None => format!("SCAL {value_str}"),
        }
    }

    pub(super) fn format_delay_cmd(delay_secs: f64) -> String {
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

    /// Checks IEEE-488 Status Byte bit 4 (`0x10` = Ready for Instructions on HP 3458A).
    pub fn is_ready_for_instructions(&mut self) -> Result<bool, MeterError> {
        let stb = self.session.read_stb()?;
        Ok((stb & 0x10) != 0)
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
