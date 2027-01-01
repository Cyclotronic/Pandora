//! Datron 4708 / 4808 status decoding, identification, value formatting and reply parsing.

use super::{
    datron_range_lsb_exp10, Datron4708Driver, DatronError, DatronFunction, DatronModel,
    DatronResistanceRangeBase,
};
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Decoded IEEE-488 Serial Poll Status Byte (`STB`) from a Datron 4708 / 4808.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatronStbDecoded {
    pub raw: u8,
    /// `bit 7` (`0x80`): Syntax or unimplemented option error (`1` = command string ignored).
    pub syntax_or_option_error: bool,
    /// `bit 6` (`0x40`): Request Service (`RQS`).
    pub rqs: bool,
    /// `bit 5` (`0x20`): When `true`, `bits 0..4` encode an Error / Overload / Fail code.
    pub error_mode: bool,
    pub error_code: Option<u8>,
    /// `bit 0` when `bit 5 == 0`: Output ON (`O1`).
    pub operate_on: bool,
    /// `bit 1` when `bit 5 == 0`: Main regulator at compliance/limit.
    pub main_reg_at_limit: bool,
    /// `bit 2` when `bit 5 == 0`: Auxiliary regulator at limit.
    pub aux_reg_at_limit: bool,
    /// `bit 3` when `bit 5 == 0`: High Voltage active at binding posts.
    pub high_voltage_active: bool,
}

impl DatronStbDecoded {
    pub const fn decode(raw: u8) -> Self {
        let syntax_or_option_error = (raw & 0x80) != 0;
        let rqs = (raw & 0x40) != 0;
        let error_mode = (raw & 0x20) != 0;
        if error_mode {
            Self {
                raw,
                syntax_or_option_error,
                rqs,
                error_mode: true,
                error_code: Some(raw & 0x1F),
                operate_on: false,
                main_reg_at_limit: false,
                aux_reg_at_limit: false,
                high_voltage_active: false,
            }
        } else {
            Self {
                raw,
                syntax_or_option_error,
                rqs,
                error_mode: false,
                error_code: None,
                operate_on: (raw & 0x01) != 0,
                main_reg_at_limit: (raw & 0x02) != 0,
                aux_reg_at_limit: (raw & 0x04) != 0,
                high_voltage_active: (raw & 0x08) != 0,
            }
        }
    }

    pub const fn has_fault(&self) -> bool {
        self.syntax_or_option_error
            || self.error_mode
            || self.main_reg_at_limit
            || self.aux_reg_at_limit
    }
}

/// Parsed `V2=` status word (e.g. `" R6F0O0G0S0W0Q2D0L0K0"`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatronStatusWord {
    pub autorange: bool,
    pub range_code: u8,
    pub function: DatronFunction,
    pub operate: bool,
    pub remote_guard: bool,
    pub remote_sense: bool,
    pub cal_enabled_w1: bool,
    pub srq_mask_q: u8,
    pub delay_override_d1: bool,
    pub notation_l: u8,
    pub terminator_k: u8,
    pub raw: String,
}

impl DatronStatusWord {
    pub fn parse(reply: &str) -> Result<Self, DatronError> {
        let s = reply.trim();
        let bytes = s.as_bytes();
        if bytes.len() < 18 {
            return Err(DatronError::Protocol(format!(
                "short Datron V2 status word: {s:?}"
            )));
        }

        let mut autorange = false;
        let mut range_code = None;
        let mut func = None;
        let mut operate = None;
        let mut remote_guard = false;
        let mut remote_sense = false;
        let mut cal_enabled_w1 = false;
        let mut srq_mask_q = 0u8;
        let mut delay_override_d1 = false;
        let mut notation_l = 0u8;
        let mut terminator_k = 0u8;

        let mut i = 0usize;
        while i + 1 < bytes.len() {
            let c = bytes[i] as char;
            let d_ch = bytes[i + 1];
            if !d_ch.is_ascii_digit() {
                i += 1;
                continue;
            }
            let d = d_ch - b'0';
            match c {
                'r' => {
                    autorange = true;
                    range_code = Some(d);
                }
                'R' => {
                    autorange = false;
                    range_code = Some(d);
                }
                'F' | 'f' => {
                    func = DatronFunction::from_code(d)
                        .or((d == 5).then_some(DatronFunction::AcVolts));
                }
                'O' | 'o' => operate = Some(d != 0),
                'G' | 'g' => remote_guard = d != 0,
                'S' | 's' => remote_sense = d != 0,
                'W' | 'w' => cal_enabled_w1 = d != 0,
                'Q' | 'q' => srq_mask_q = d,
                'D' | 'd' => delay_override_d1 = d != 0,
                'L' | 'l' => notation_l = d,
                'K' | 'k' => terminator_k = d,
                _ => {}
            }
            i += 2;
        }

        let Some(range_code) = range_code else {
            return Err(DatronError::Protocol(format!(
                "missing R<code> in Datron V2 status word: {s:?}"
            )));
        };
        let Some(function) = func else {
            return Err(DatronError::Protocol(format!(
                "missing F<code> in Datron V2 status word: {s:?}"
            )));
        };
        let Some(operate) = operate else {
            return Err(DatronError::Protocol(format!(
                "missing O<code> in Datron V2 status word: {s:?}"
            )));
        };

        Ok(Self {
            autorange,
            range_code,
            function,
            operate,
            remote_guard,
            remote_sense,
            cal_enabled_w1,
            srq_mask_q,
            delay_override_d1,
            notation_l,
            terminator_k,
            raw: s.to_string(),
        })
    }
}

/// Safe non-SCPI identification snapshot returned by `Datron4708Driver::identify()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronIdentity {
    pub model: DatronModel,
    /// `true` only when `V3=` matched a known 4708 or 4808 firmware identifier.
    #[serde(default)]
    pub model_verified: bool,
    pub firmware_v3: String,
    pub cal_message_x8: String,
    pub status_v2: DatronStatusWord,
    pub stb: DatronStbDecoded,
}

impl<'a, S: GpibSession + ?Sized> Datron4708Driver<'a, S> {
    /// Reads and decodes the IEEE-488 Serial Poll Status Byte (`STB`).
    pub fn serial_poll(&mut self) -> Result<DatronStbDecoded, DatronError> {
        let raw = self.session.read_stb()?;
        Ok(DatronStbDecoded::decode(raw))
    }

    pub(super) fn verify_stb_clean(
        &mut self,
        context: &str,
    ) -> Result<DatronStbDecoded, DatronError> {
        let mut stb = self.serial_poll()?;
        // After an IEEE-488 DCL/Clear, a 4708/4808 reverts to `Q0` (SRQ enabled) and may return
        // `STB=0x60` (`RQS | bit5`, error code `0` = no hardware fault). Re-assert `Q2=` once
        // and re-poll before treating bit 5 with code 0 as a fault.
        if !stb.syntax_or_option_error && stb.error_mode && stb.error_code == Some(0) {
            let _ = self.write_single_r2d2("Q2=");
            stb = self.serial_poll()?;
        }
        if stb.syntax_or_option_error {
            return Err(DatronError::SyntaxOrOptionRejected {
                context: context.to_string(),
                stb: stb.raw,
            });
        }
        let has_nonzero_error = stb.error_mode && stb.error_code.is_some_and(|c| c != 0);
        if has_nonzero_error || stb.main_reg_at_limit || stb.aux_reg_at_limit {
            return Err(DatronError::HardwareFaultOrOverload {
                context: context.to_string(),
                stb,
            });
        }
        Ok(stb)
    }

    /// Queries `V2=` and parses the instrument status word.
    pub fn query_status_v2(&mut self) -> Result<DatronStatusWord, DatronError> {
        let raw = self.session.query("V2=", self.timeout)?;
        DatronStatusWord::parse(&raw)
    }

    /// Queries `V0=` and parses `(numeric_value, unit_legend)`.
    pub fn query_output_v0(&mut self) -> Result<(f64, String), DatronError> {
        let raw = self.session.query("V0=", self.timeout)?;
        parse_datron_value_and_legend(&raw)
    }

    pub(super) fn write_single_r2d2(&mut self, token_eq: &str) -> Result<(), DatronError> {
        if token_eq == "O1=" {
            // Recorded before the write: a failed or partial write may still have engaged the output.
            self.output_engaged = true;
        }
        self.session.write(token_eq, self.timeout)?;
        if !self.is_simulated() {
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }

    pub(super) fn init_framing_single_tokens(&mut self) -> Result<DatronStbDecoded, DatronError> {
        self.write_single_r2d2("K0=")?;
        self.write_single_r2d2("L0=")?;
        self.write_single_r2d2("Q2=")?;
        self.verify_stb_clean("K0=/L0=/Q2= framing init")
    }

    /// Safe non-SCPI identification: configures `K0=`, `L0=`, `Q2=` individually (`CR+LF+EOI`,
    /// scientific + legend, SRQ off) and queries `V3=` (firmware part/issue), `V2=` (status word),
    /// and `X8=` (16-char cal stamp). Never sends `*IDN?` or chained R2D2 writes!
    pub fn identify(&mut self) -> Result<DatronIdentity, DatronError> {
        let is_sim = self.is_simulated();
        let _ = self.session.clear();
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }
        let stb = self.init_framing_single_tokens()?;

        let v3_raw = self.session.query("V3=", self.timeout)?;
        let firmware_v3 = v3_raw.trim().to_string();
        let verified_opt = DatronModel::try_from_firmware_v3(&firmware_v3);
        let model = verified_opt.unwrap_or(DatronModel::Datron4808);
        self.detected_model = verified_opt;

        let status_v2 = self.query_status_v2()?;
        let x8_raw = self.session.query("X8=", self.timeout)?;
        let cal_message_x8 = strip_cr_lf(&x8_raw)
            .strip_prefix(' ')
            .unwrap_or_else(|| strip_cr_lf(&x8_raw))
            .to_string();

        Ok(DatronIdentity {
            model,
            model_verified: verified_opt.is_some(),
            firmware_v3,
            cal_message_x8,
            status_v2,
            stb,
        })
    }

    /// Safely in `O0` standby, selects `F4R2=` and queries `V0=` to detect whether
    /// `10 Ω..100 MΩ` map to `R2..R9` (`R2` ≈ `10 Ω`) or `R1..R8` (`R2` ≈ `100 Ω`).
    /// Never probes `R1` when `R2` already resolves the decade (avoiding timeouts on `R2..R9` 4808 units!).
    pub fn detect_resistance_range_base(
        &mut self,
    ) -> Result<DatronResistanceRangeBase, DatronError> {
        self.standby()?;

        self.write_single_r2d2("F4R2=")?;
        let stb_r2 = self.serial_poll()?;
        let base = if !stb_r2.syntax_or_option_error && !stb_r2.error_mode {
            match self.session.query("V0=", self.timeout) {
                Ok(v0_str) => match parse_datron_value_and_legend(&v0_str) {
                    Ok((val, _)) if (50.0..=200.0).contains(&val.abs()) => {
                        DatronResistanceRangeBase::R1ToR8
                    }
                    Ok(_) => DatronResistanceRangeBase::R2ToR9,
                    Err(_) => DatronResistanceRangeBase::R2ToR9,
                },
                Err(_) => {
                    self.session.clear()?;
                    let _ = self.init_framing_single_tokens();
                    DatronResistanceRangeBase::R2ToR9
                }
            }
        } else {
            self.session.clear()?;
            let _ = self.init_framing_single_tokens();
            DatronResistanceRangeBase::R2ToR9
        };

        // Restore clean `O0` DCV `10 V` standby state using combined `F0R6=`.
        self.write_single_r2d2("O0=")?;
        self.write_single_r2d2("F0R6=")?;
        let _ = self.verify_stb_clean("restore O0=/F0R6= after F4 probe")?;
        self.resistance_base = Some(base);
        Ok(base)
    }
}

pub(super) fn strip_cr_lf(s: &str) -> &str {
    s.trim_end_matches(['\r', '\n'])
}

/// Formats an `M<value>` argument quantized strictly to the Datron 4708 / 4808 hardware LSB
/// and BCD count capacity (`<= 19,999,999` counts) of `(func, range_code)` so an excess mantissa
/// digit (such as `M6.7880000e+00=` = `67,880,000` counts on `R6`) never overflows the 4808 BCD
/// register and causes `M` to be ignored.
pub fn format_datron_m_for_range(func: DatronFunction, range_code: u8, val: f64) -> String {
    if !val.is_finite() {
        return format_datron_sci(val);
    }
    if val == 0.0 {
        return "+0.0".to_string();
    }

    let lsb_exp10 = match datron_range_lsb_exp10(func, range_code) {
        Some(e) => e,
        None => {
            let abs_v = val.abs();
            let exp = abs_v.log10().floor() as i32;
            let decade = 10_f64.powi(exp);
            // Allow up to 19,999,999 counts (7.5 digits when leading digit is 1, 7 digits for 2..9)
            if func == DatronFunction::Resistance && (abs_v / decade) < 1.999_999_95 {
                exp - 7
            } else {
                exp - 6
            }
        }
    };

    let lsb = 10_f64.powi(lsb_exp10);
    let counts_signed = (val / lsb).round() as i128;
    if counts_signed == 0 {
        return "+0.0".to_string();
    }

    let sign_ch = if counts_signed < 0 { '-' } else { '+' };
    let abs_counts = counts_signed.unsigned_abs();
    let q_abs = (abs_counts as f64) * lsb;

    if (1.0e-3..1.0e4).contains(&q_abs) && lsb_exp10 <= 0 {
        let decimals = (-lsb_exp10) as usize;
        let scale = 10_u128.pow(decimals as u32);
        let int_part = abs_counts / scale;
        let frac_part = abs_counts % scale;
        if decimals == 0 {
            format!("{sign_ch}{int_part}.0")
        } else {
            let frac_str = format!("{frac_part:0>decimals$}");
            let trimmed_frac = frac_str.trim_end_matches('0');
            let final_frac = if trimmed_frac.is_empty() {
                "0"
            } else {
                trimmed_frac
            };
            format!("{sign_ch}{int_part}.{final_frac}")
        }
    } else {
        let digits = abs_counts.to_string();
        let sci_exp = lsb_exp10 + (digits.len() as i32) - 1;
        let lead = &digits[..1];
        let rest = digits[1..].trim_end_matches('0');
        let frac = if rest.is_empty() { "0" } else { rest };
        let exp_sign = if sci_exp < 0 { '-' } else { '+' };
        let abs_exp = sci_exp.unsigned_abs();
        format!("{sign_ch}{lead}.{frac}E{exp_sign}{abs_exp:02}")
    }
}

pub(super) fn format_datron_sci(val: f64) -> String {
    if !val.is_finite() {
        return format!("{val:E}");
    }
    if val == 0.0 {
        return "+0.0E+00".to_string();
    }
    let raw = format!("{val:+.6E}");
    if let Some((mant, exp_str)) = raw.split_once('E') {
        if let Ok(exp) = exp_str.parse::<i32>() {
            let trimmed_mant = if let Some((int_p, frac_p)) = mant.split_once('.') {
                let tf = frac_p.trim_end_matches('0');
                let ff = if tf.is_empty() { "0" } else { tf };
                format!("{int_p}.{ff}")
            } else {
                mant.to_string()
            };
            let sign = if exp < 0 { '-' } else { '+' };
            let abs_exp = exp.unsigned_abs();
            return format!("{trimmed_mant}E{sign}{abs_exp:02}");
        }
    }
    raw
}

/// Parses Datron `V0=` / `V1=` / `P0=` / `U0=` responses such as `" +1.0000018E+04R \r\n"`.
pub fn parse_datron_value_and_legend(raw: &str) -> Result<(f64, String), DatronError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DatronError::Protocol("empty Datron numeric reply".into()));
    }
    let bytes = trimmed.as_bytes();
    let mut p = 0usize;
    if bytes[p] == b'+' || bytes[p] == b'-' {
        p += 1;
    }
    while p < bytes.len() && (bytes[p].is_ascii_digit() || bytes[p] == b'.') {
        p += 1;
    }
    if p < bytes.len() && (bytes[p] == b'E' || bytes[p] == b'e') {
        p += 1;
        if p < bytes.len() && (bytes[p] == b'+' || bytes[p] == b'-') {
            p += 1;
        }
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            p += 1;
        }
    }
    let num_slice = &trimmed[..p];
    let unit_slice = trimmed[p..].trim();
    let val = num_slice.parse::<f64>().map_err(|_| {
        DatronError::Protocol(format!("failed to parse Datron numeric reply {trimmed:?}"))
    })?;
    if !val.is_finite() {
        return Err(DatronError::Protocol(format!(
            "non-finite Datron numeric reply {trimmed:?}"
        )));
    }
    // Reject overload sentinels (e.g. `1e+38`) and physically impossible values (`7e+300`).
    // Maximum legitimate Datron 4708/4808 numeric value is on the 100 MOhm range (~2e8).
    if val.abs() >= 1.0e12 {
        return Err(DatronError::Protocol(format!(
            "out-of-range/overload Datron numeric reply {trimmed:?} ({val:E})"
        )));
    }
    Ok((val, unit_slice.to_string()))
}
