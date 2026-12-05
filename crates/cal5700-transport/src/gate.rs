use crate::{TransportError, WriteGateMode};

/// Enforces the transport-level safety gate on every semicolon-delimited subcommand
/// before any byte is written to a physical or simulated bus.
pub fn check_gate(cmd: &str, mode: WriteGateMode) -> Result<(), TransportError> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    for sub in trimmed.split(';') {
        let part = sub.trim();
        if part.is_empty() {
            continue;
        }
        check_single_subcommand(part, cmd, mode)?;
    }
    Ok(())
}

fn check_single_subcommand(
    sub: &str,
    full_cmd: &str,
    mode: WriteGateMode,
) -> Result<(), TransportError> {
    let uc = sub.to_uppercase();
    let tokens: Vec<&str> = uc
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .collect();
    let base = tokens.first().copied().unwrap_or("");

    // Destructive full-EEPROM format commands are unconditionally prohibited in every mode.
    if base == "FORMAT" && matches!(tokens.get(1).copied(), Some("ALL" | "EVERYTHING")) {
        return Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason: "FORMAT ALL / FORMAT EVERYTHING is unconditionally prohibited".into(),
        });
    }

    // Never allow bare `CAL` or `CAL?` without a constant index on HP 3458A (or SCPI `CAL:ALL?`).
    if base == "CAL" || base == "CAL?" || uc.starts_with("CAL:ALL") || uc.starts_with("CALIBRATION")
    {
        if base == "CAL?" && tokens.len() >= 2 && tokens[1] != "ALL" {
            return Ok(());
        }
        return Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason: "Unindexed CAL / CAL? / CAL ALL is blocked by the safety gate".into(),
        });
    }

    // Pure `STBY` (with no other tokens) is always permitted as an emergency safe-state action.
    if uc == "STBY" {
        return Ok(());
    }

    // Unconditional HP 3458A hardware protection envelope (Datasheet 5965-4971E / User's Guide
    // 03458-90014): enforced in EVERY mode, even when `allow_hv_above_100v` is unlocked!
    // - Never allow `MULT`, `OFFSET`, or `BOOST` (`5725A` 1100 V / 11 A boost) commands that can
    //   silently scale output voltage or current past 3458A ratings.
    if matches!(base, "MULT" | "DIV" | "OFFSET" | "SCALE" | "BOOST") {
        return Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason: format!("`{base}` is blocked to protect HP 3458A input limits"),
        });
    }
    check_3458a_input_envelope(&uc, &tokens, full_cmd, mode)?;

    match mode {
        WriteGateMode::ReadOnly => {
            let exact_allowed = [
                "*IDN?",
                "*OPT?",
                "*ESR?",
                "*ESE?",
                "*STB?",
                "*OPC?",
                "ISR?",
                "OUT?",
                "RANGE?",
                "STATE?",
                "UNCERT?",
                "FAULT?",
                "CAL_INTV?",
                "CAL_CONF?",
                "CAL_TEMP? CAL",
                "CAL_TEMP? WB",
                "CAL_TEMP? BOOST",
                "CALDONE?",
                "CUR_POST?",
                "RPT_STR?",
                "LIMIT?",
                "FATALITY?",
                "SP_SET?",
                "ID?",
                "REV?",
                "TEMP?",
                "CALNUM?",
                "CALSTR?",
                "ERR?",
                "ERRSTR?",
                "FUNC?",
                "OPT?",
                "TARM HOLD",
                "TARM AUTO",
                "TRIG HOLD",
                "TRIG AUTO",
                "TRIG SYN",
                "OFORMAT ASCII",
                "QFORMAT NORM",
                "END ALWAYS",
                "INBUF ON",
                "INBUF OFF",
                "MEM OFF",
            ];
            let prefix_allowed = [
                "EXPLAIN?",
                "CAL_DATE? ",
                "CAL_DAYS? ",
                "CAL_CLST? ",
                "CAL_SLST? ",
                "CAL_RPT?",
                "CAL_SHIFT?",
                "MREAD ",
            ];
            let ok = exact_allowed.contains(&uc.as_str())
                || prefix_allowed.iter().any(|p| uc.starts_with(p));
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("subcommand `{sub}` is not in the ReadOnly allowlist"),
                });
            }
        }
        WriteGateMode::VerificationOutput {
            allow_hv_above_100v,
        } => {
            let cal_mutating = [
                "CAL_STORE",
                "CAL_RNG",
                "INCR",
                "CAL_ZERO",
                "CAL_REF",
                "CAL_ADJ",
                "CAL_CHK",
                "CAL_WBGAIN",
                "CAL_WBFLAT",
                "BOOST",
                "BCALSTORE",
                "CAL_SECURE",
                "FORMAT",
                "SETCCO",
                "GETCCO",
                "SETCALD",
                "SETRP",
                "SERNUM",
                "WIZARD",
                "GRECV",
                "SETMEM",
                "TRAP",
            ];
            if cal_mutating.contains(&base) {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`{base}` is blocked in VerificationOutput mode"),
                });
            }
            if !allow_hv_above_100v && commands_high_voltage(&uc, &tokens) {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Voltage > 100 V requires explicit high-voltage unlock".into(),
                });
            }
        }
        WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v,
            allow_wizard_cco,
        } => {
            let service_only = ["SERNUM", "SETRP", "SETMEM", "TRAP"];
            if service_only.contains(&base) {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("service command `{base}` is prohibited"),
                });
            }
            let wizard_cmds = ["WIZARD", "GETCCO", "SETCCO", "SETCALD", "GRECV"];
            if !allow_wizard_cco && wizard_cmds.contains(&base) {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`{base}` requires explicit Wizard/CCO restore unlock"),
                });
            }
            if base == "FORMAT" && tokens.get(1).copied() != Some("RNG") {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Only `FORMAT RNG` is permitted when unlocked".into(),
                });
            }
            if !allow_hv_above_100v && commands_high_voltage(&uc, &tokens) {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Voltage > 100 V requires explicit high-voltage unlock".into(),
                });
            }
        }
    }

    Ok(())
}

/// Detects whether an `OUT` or `CAL_RNG` command programs > 100 V magnitude (including `-1000 V`,
/// `1000V`, `0.2 KV`, `0.001 MAV`, unitless `OUT 1000` / `OUT 1000, 0 HZ`, or `DC220V` / `DC1100V`
/// / `AC220V` / `AC1100V` range tokens).
fn commands_high_voltage(uc: &str, tokens: &[&str]) -> bool {
    let base = tokens.first().copied().unwrap_or("");
    if base != "OUT" && base != "CAL_RNG" {
        return false;
    }
    if uc.contains("220V") || uc.contains("1100V") || uc.contains("750V") {
        return true;
    }
    for (idx, tok) in tokens.iter().enumerate().skip(1) {
        if let Some(num_str) = tok.strip_suffix("MAV") {
            if let Ok(v) = num_str.parse::<f64>() {
                if (v.abs() * 1e6) > 100.0 {
                    return true;
                }
            }
        } else if let Some(num_str) = tok.strip_suffix("KV") {
            if let Ok(v) = num_str.parse::<f64>() {
                if (v.abs() * 1000.0) > 100.0 {
                    return true;
                }
            }
        } else if let Some(num_str) = tok.strip_suffix('V') {
            // Exclude MV and UV
            if !num_str.ends_with('M') && !num_str.ends_with('U') {
                if let Ok(v) = num_str.parse::<f64>() {
                    if v.abs() > 100.0 {
                        return true;
                    }
                }
            }
        } else if let Ok(v) = tok.parse::<f64>() {
            let next_unit = tokens.get(idx + 1).copied().unwrap_or("");
            if next_unit == "V" && v.abs() > 100.0 {
                return true;
            }
            if next_unit == "KV" && (v.abs() * 1000.0) > 100.0 {
                return true;
            }
            if next_unit == "MAV" && (v.abs() * 1e6) > 100.0 {
                return true;
            }
            // Unitless primary `OUT <val>` (e.g. `OUT 1000` or `OUT 1000, 0 HZ`) defaults to
            // the calibrator's active unit (which may be Volts), so > 100 must be gated.
            if base == "OUT" && idx == 1 && v.abs() > 100.0 {
                let known_non_hv_unit = matches!(
                    next_unit,
                    "MV" | "UV"
                        | "OHM"
                        | "KOHM"
                        | "MOHM"
                        | "UOHM"
                        | "MMOHM"
                        | "MAOHM"
                        | "KMOHM"
                        | "MAMOHM"
                        | "A"
                        | "MA"
                        | "UA"
                        | "KA"
                        | "MAA"
                        | "DBM"
                        | "MDBM"
                        | "UDBM"
                        | "HZ"
                        | "KHZ"
                        | "MHZ"
                );
                if !known_non_hv_unit {
                    return true;
                }
            }
        }
    }
    false
}

/// Hard HP 3458A input-protection ceilings (Keysight Datasheet 5965-4971E / User's Guide 03458-90014):
/// - DCV maximum rated input (HI to LO): ±1000.0 V peak (±1200 V peak non-destructive).
/// - ACV maximum rated input (1000 V range): 700.0 V RMS, ±1000.0 V peak, 1.0e8 V*Hz product,
///   and 100 kHz bandwidth on the > 120 V high-voltage AC attenuator ranges.
/// - Direct current input (AMPS I to LO): 1.05 A measurement ceiling (< 1.25 A RMS / 1.5 A pk fuse).
/// - Fluke 5700/5720A mainframe current ceiling: 2.2 A (5725A 11 A boost prohibited on 3458A bench).
pub const HP3458A_MAX_DCV_VOLTS: f64 = 1000.0;
pub const HP3458A_MAX_ACV_RMS_VOLTS: f64 = 700.0;
pub const HP3458A_MAX_PEAK_VOLTS: f64 = 1000.0;
pub const HP3458A_MAX_VOLT_HZ: f64 = 1.0e8;
pub const HP3458A_HV_AC_MAX_FREQ_HZ: f64 = 100_000.0;
pub const HP3458A_MAX_DIRECT_AMPS: f64 = 1.05;
pub const FLUKE_MAINFRAME_MAX_AMPS: f64 = 2.2;
/// Maximum raw SI-unit `INCR` step permitted by stateless `WriteGate` (`0.5%` of `100 MΩ` = `500 kΩ`
/// for passive `OHM100M` characterization). `Fluke5700Driver` and `cal5700-core` additionally enforce
/// `|delta| <= 0.5%` of the active `CAL_RNG` nominal (`<= 5.0 V` on `1000 V`, `<= 0.5 mV` on `100 mV`).
pub const MAX_INCR_DELTA_ABS: f64 = 500_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
enum ParsedQty {
    Volts(f64),
    Amps(f64),
    Ohms(f64),
    Hz(f64),
    Dbm,
}

fn parse_unit_scale(num: f64, unit: &str) -> Option<ParsedQty> {
    match unit {
        "UV" => Some(ParsedQty::Volts(num * 1e-6)),
        "MV" => Some(ParsedQty::Volts(num * 1e-3)),
        "V" => Some(ParsedQty::Volts(num)),
        "KV" => Some(ParsedQty::Volts(num * 1e3)),
        "MAV" => Some(ParsedQty::Volts(num * 1e6)),
        "UA" => Some(ParsedQty::Amps(num * 1e-6)),
        "MA" => Some(ParsedQty::Amps(num * 1e-3)),
        "A" => Some(ParsedQty::Amps(num)),
        "KA" => Some(ParsedQty::Amps(num * 1e3)),
        "MAA" => Some(ParsedQty::Amps(num * 1e6)),
        "UOHM" => Some(ParsedQty::Ohms(num * 1e-6)),
        "MMOHM" | "MILLIOHM" => Some(ParsedQty::Ohms(num * 1e-3)),
        "OHM" => Some(ParsedQty::Ohms(num)),
        "KOHM" => Some(ParsedQty::Ohms(num * 1e3)),
        "MOHM" | "MAOHM" => Some(ParsedQty::Ohms(num * 1e6)),
        "GOHM" | "KMOHM" => Some(ParsedQty::Ohms(num * 1e9)),
        "HZ" => Some(ParsedQty::Hz(num)),
        "KHZ" => Some(ParsedQty::Hz(num * 1e3)),
        "MHZ" | "MAHZ" => Some(ParsedQty::Hz(num * 1e6)),
        "DBM" | "MDBM" | "UDBM" => Some(ParsedQty::Dbm),
        _ => None,
    }
}

fn split_glued_number_unit(tok: &str) -> Option<(f64, &str)> {
    // Find longest trailing ASCII alphabetic suffix (`KOHM`, `MV`, `HZ`, etc.) that is NOT
    // scientific notation `E` followed by digits/sign.
    let bytes = tok.as_bytes();
    let mut split_at = bytes.len();
    while split_at > 0 && bytes[split_at - 1].is_ascii_alphabetic() {
        split_at -= 1;
    }
    if split_at == 0 || split_at == bytes.len() {
        return None;
    }
    let num_part = &tok[..split_at];
    let unit_part = &tok[split_at..];
    let v = num_part.parse::<f64>().ok()?;
    Some((v, unit_part))
}

fn check_3458a_input_envelope(
    _uc: &str,
    tokens: &[&str],
    full_cmd: &str,
    mode: WriteGateMode,
) -> Result<(), TransportError> {
    // Only validate mutating modes (`ReadOnly` has its own strict query-only allowlist, though
    // rejecting malformed/non-finite mutations early is harmless either way).
    if matches!(mode, WriteGateMode::ReadOnly) {
        return Ok(());
    }

    let base = tokens.first().copied().unwrap_or("");
    let refuse = |reason: String| -> Result<(), TransportError> {
        Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason,
        })
    };

    match base {
        "INCR" => {
            let Some(raw_d) = tokens.get(1).copied() else {
                return refuse("`INCR` missing numeric delta".into());
            };
            let d = raw_d
                .parse::<f64>()
                .or_else(|_| split_glued_number_unit(raw_d).map(|(n, _)| n).ok_or(()))
                .map_err(|_| TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`INCR` non-numeric delta `{raw_d}`"),
                })?;
            if !d.is_finite() || d.abs() > MAX_INCR_DELTA_ABS {
                return refuse(format!(
                    "`INCR {raw_d}` exceeds ±{MAX_INCR_DELTA_ABS} closed-loop trim safety ceiling"
                ));
            }
        }
        "DCI" | "ACI" | "ACDCI" => {
            if let Some(r_tok) = tokens.get(1).copied() {
                if !r_tok.eq_ignore_ascii_case("AUTO") {
                    if let Ok(r_val) = r_tok.parse::<f64>() {
                        if !r_val.is_finite() || r_val.abs() > HP3458A_MAX_DIRECT_AMPS {
                            return refuse(format!(
                                "`{base} {r_tok}` exceeds HP 3458A {HP3458A_MAX_DIRECT_AMPS} A direct input limit"
                            ));
                        }
                    }
                }
            }
        }
        "CAL_RNG" => {
            let Some(arg1) = tokens.get(1).copied() else {
                return Ok(());
            };
            if matches!(arg1, "NULL" | "STORE") {
                return Ok(());
            }
            let Some(val_tok) = tokens.get(2).copied() else {
                return refuse("`CAL_RNG` missing calibration value".into());
            };
            let parsed_qty = if let Some((num, u)) = split_glued_number_unit(val_tok) {
                if !num.is_finite() {
                    return refuse("`CAL_RNG` value must be finite".into());
                }
                parse_unit_scale(num, u)
            } else if let Ok(num) = val_tok.parse::<f64>() {
                if !num.is_finite() {
                    return refuse("`CAL_RNG` value must be finite".into());
                }
                if let Some(u_tok) = tokens.get(3).copied() {
                    parse_unit_scale(num, u_tok)
                } else if arg1.starts_with("OHM") {
                    Some(ParsedQty::Ohms(num))
                } else if arg1.ends_with('V') {
                    Some(ParsedQty::Volts(num))
                } else if arg1.ends_with('A') {
                    Some(ParsedQty::Amps(num))
                } else {
                    None
                }
            } else {
                return refuse(format!("`CAL_RNG` invalid value `{val_tok}`"));
            };

            match parsed_qty {
                Some(ParsedQty::Dbm) => {
                    return refuse("`DBM` units are prohibited by HP 3458A protection gate".into());
                }
                Some(ParsedQty::Volts(v)) => {
                    let v_abs = v.abs();
                    if arg1.starts_with("AC") {
                        let v_pk = v_abs * std::f64::consts::SQRT_2;
                        if v_abs > HP3458A_MAX_ACV_RMS_VOLTS || v_pk > HP3458A_MAX_PEAK_VOLTS {
                            return refuse(format!(
                                "`CAL_RNG {arg1}` at {v_abs} V RMS ({v_pk:.1} V pk) exceeds HP 3458A {HP3458A_MAX_ACV_RMS_VOLTS} V RMS / {HP3458A_MAX_PEAK_VOLTS} V peak input limit"
                            ));
                        }
                    } else if v_abs > HP3458A_MAX_DCV_VOLTS {
                        return refuse(format!(
                            "`CAL_RNG {arg1}` at {v_abs} V DC exceeds HP 3458A ±{HP3458A_MAX_DCV_VOLTS} V maximum rated input"
                        ));
                    }
                }
                Some(ParsedQty::Amps(a)) if a.abs() > FLUKE_MAINFRAME_MAX_AMPS => {
                    return refuse(format!(
                        "`CAL_RNG {arg1}` at {} A exceeds {FLUKE_MAINFRAME_MAX_AMPS} A mainframe limit",
                        a.abs()
                    ));
                }
                _ => {}
            }
        }
        "OUT" => {
            let mut volts_opt: Option<f64> = None;
            let mut amps_opt: Option<f64> = None;
            let mut ohms_opt: Option<f64> = None;
            let mut freq_opt: Option<f64> = None;
            let mut bare_numbers: Vec<f64> = Vec::new();

            let mut idx = 1usize;
            while idx < tokens.len() {
                let tok = tokens[idx];
                if matches!(tok, "DBM" | "MDBM" | "UDBM") {
                    return refuse("`DBM` output units are prohibited on 3458A bench".into());
                }
                if let Some((num, u)) = split_glued_number_unit(tok) {
                    if !num.is_finite() {
                        return refuse("`OUT` numeric argument must be finite".into());
                    }
                    match parse_unit_scale(num, u) {
                        Some(ParsedQty::Volts(v)) => volts_opt = Some(v),
                        Some(ParsedQty::Amps(a)) => amps_opt = Some(a),
                        Some(ParsedQty::Ohms(r)) => ohms_opt = Some(r),
                        Some(ParsedQty::Hz(f)) => freq_opt = Some(f),
                        Some(ParsedQty::Dbm) => {
                            return refuse(
                                "`DBM` output units are prohibited on 3458A bench".into(),
                            );
                        }
                        None => {
                            return refuse(format!("Unrecognized `OUT` unit in `{tok}`"));
                        }
                    }
                    idx += 1;
                } else if let Ok(num) = tok.parse::<f64>() {
                    if !num.is_finite() {
                        return refuse("`OUT` numeric argument must be finite".into());
                    }
                    if let Some(&next_u) = tokens.get(idx + 1) {
                        if let Some(q) = parse_unit_scale(num, next_u) {
                            match q {
                                ParsedQty::Volts(v) => volts_opt = Some(v),
                                ParsedQty::Amps(a) => amps_opt = Some(a),
                                ParsedQty::Ohms(r) => ohms_opt = Some(r),
                                ParsedQty::Hz(f) => freq_opt = Some(f),
                                ParsedQty::Dbm => {
                                    return refuse(
                                        "`DBM` output units are prohibited on 3458A bench".into(),
                                    );
                                }
                            }
                            idx += 2;
                            continue;
                        }
                    }
                    bare_numbers.push(num);
                    idx += 1;
                } else {
                    if tok.contains("NAN") || tok.contains("INF") {
                        return refuse("Non-finite `OUT` token refused".into());
                    }
                    idx += 1;
                }
            }

            // Block unitless primary `OUT <val>` above 22 (could inherit Volts or AC frequency).
            for &b in &bare_numbers {
                if b.abs() > 22.0 {
                    return refuse(format!(
                        "Unitless `OUT {b}` > 22 is prohibited; specify explicit unit and frequency"
                    ));
                }
            }

            // Block frequency-only `OUT <freq> HZ` (could raise V*Hz above 1e8 on an active HV output).
            if freq_opt.is_some()
                && volts_opt.is_none()
                && amps_opt.is_none()
                && ohms_opt.is_none()
                && bare_numbers.is_empty()
            {
                return refuse(
                    "Frequency-only `OUT <freq> HZ` is prohibited; always pair amplitude and frequency"
                        .into(),
                );
            }

            if let Some(volts) = volts_opt {
                let v_abs = volts.abs();
                if v_abs > HP3458A_MAX_DCV_VOLTS {
                    return refuse(format!(
                        "Output {v_abs} V exceeds HP 3458A ±{HP3458A_MAX_DCV_VOLTS} V maximum rated input"
                    ));
                }
                // On V1.4 ROM, omitting frequency retains any previously programmed AC frequency!
                // Require explicit `, 0 HZ` or `, <freq> HZ` whenever sourcing > 22 V.
                let Some(f_hz) = freq_opt else {
                    if v_abs > 22.0 {
                        return refuse(format!(
                            "`OUT {v_abs} V` above 22 V must include explicit `, 0 HZ` or `, <freq> HZ` to prevent carried-over AC frequency"
                        ));
                    }
                    return Ok(());
                };
                if f_hz < 0.0 {
                    return refuse("Negative `OUT` frequency is invalid".into());
                }
                if f_hz > 0.0 {
                    let v_pk = v_abs * std::f64::consts::SQRT_2;
                    if v_abs > HP3458A_MAX_ACV_RMS_VOLTS || v_pk > HP3458A_MAX_PEAK_VOLTS {
                        return refuse(format!(
                            "AC output {v_abs} V RMS ({v_pk:.1} V pk) exceeds HP 3458A {HP3458A_MAX_ACV_RMS_VOLTS} V RMS / {HP3458A_MAX_PEAK_VOLTS} V peak input limit"
                        ));
                    }
                    let v_hz = v_abs * f_hz;
                    if v_hz > HP3458A_MAX_VOLT_HZ {
                        return refuse(format!(
                            "AC output {v_abs} V @ {f_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {HP3458A_MAX_VOLT_HZ:.1e} V*Hz limit"
                        ));
                    }
                    if v_abs > 120.0 && f_hz > HP3458A_HV_AC_MAX_FREQ_HZ {
                        return refuse(format!(
                            "AC output {v_abs} V @ {f_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                        ));
                    }
                }
            }

            if let Some(amps) = amps_opt {
                if amps.abs() > FLUKE_MAINFRAME_MAX_AMPS {
                    return refuse(format!(
                        "Current {} A exceeds {FLUKE_MAINFRAME_MAX_AMPS} A mainframe limit",
                        amps.abs()
                    ));
                }
            }
        }
        _ => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readonly_blocks_chained_stby_bypass_and_mutations() {
        assert!(check_gate("*IDN?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("STBY", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("CAL? 1", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("MREAD 393216", WriteGateMode::ReadOnly).is_ok());

        // Must NOT allow smuggling destructive commands alongside STBY!
        assert!(matches!(
            check_gate("FORMAT ALL; STBY", WriteGateMode::ReadOnly),
            Err(TransportError::GateRefused { .. })
        ));
        assert!(matches!(
            check_gate("OUT 10 V, 0 HZ; STBY", WriteGateMode::ReadOnly),
            Err(TransportError::GateRefused { .. })
        ));
        assert!(matches!(
            check_gate("CAL?", WriteGateMode::ReadOnly),
            Err(TransportError::GateRefused { .. })
        ));
    }

    #[test]
    fn hv_interlock_catches_positive_negative_and_spaced_forms() {
        let low = WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        };
        let high = WriteGateMode::VerificationOutput {
            allow_hv_above_100v: true,
        };

        assert!(check_gate("OUT 100 V, 0 HZ; OPER", low).is_ok());
        assert!(check_gate("OUT 220 MV, 1000 HZ", low).is_ok());
        assert!(check_gate("OUT 1000 OHM", low).is_ok());
        assert!(check_gate("OUT 1000 V, 0 HZ", low).is_err());
        assert!(check_gate("OUT 1000", low).is_err());
        assert!(check_gate("OUT 1000, 0 HZ", low).is_err());
        assert!(check_gate("OUT 0.001 MAV, 0 HZ", low).is_err());
        assert!(check_gate("OUT -250 V, 0 HZ", low).is_err());
        assert!(check_gate("OUT 750V, 1000HZ", low).is_err());
        assert!(check_gate("OUT -1000 V, 0 HZ", high).is_ok());
        assert!(check_gate("CAL_TEMP? CAL", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("CAL_TEMP? ZERO", WriteGateMode::ReadOnly).is_err());
        assert!(check_gate("CAL_SLST?", WriteGateMode::ReadOnly).is_err());
        assert!(check_gate("CAL_SLST? CAL", WriteGateMode::ReadOnly).is_ok());

        let cal_no_hv = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: false,
            allow_wizard_cco: false,
        };
        assert!(check_gate("CAL_RNG DC220V, 100V; OPER", cal_no_hv).is_err());
        assert!(check_gate("CAL_RNG DC1100V, 1000V; OPER", cal_no_hv).is_err());
        assert!(check_gate("CAL_RNG DC11V, 10V; OPER", cal_no_hv).is_ok());
    }

    #[test]
    fn calibration_and_wizard_gates_enforce_format_and_cco_rules() {
        let locked_wiz = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: true,
            allow_wizard_cco: false,
        };
        let unlocked_wiz = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: true,
            allow_wizard_cco: true,
        };

        assert!(check_gate("CAL_STORE; *WAI", locked_wiz).is_ok());
        assert!(check_gate("FORMAT RNG; *WAI", locked_wiz).is_ok());
        assert!(check_gate("FORMAT CAL", unlocked_wiz).is_err());
        assert!(check_gate("FORMAT ALL", unlocked_wiz).is_err());
        assert!(check_gate("FORMAT EVERYTHING", unlocked_wiz).is_err());
        assert!(check_gate("WIZARD ELBERETH", locked_wiz).is_err());
        assert!(check_gate("WIZARD ELBERETH", unlocked_wiz).is_ok());
        assert!(check_gate("SETCCO TW1 1.000012", unlocked_wiz).is_ok());
    }

    #[test]
    fn hard_3458a_limits_enforced_even_when_fully_unlocked() {
        let unlocked = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: true,
            allow_wizard_cco: true,
        };

        assert!(check_gate("FUNC?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("OUT 1000 V, 0 HZ", unlocked).is_ok());
        assert!(check_gate("OUT -1000 V, 0 HZ", unlocked).is_ok());
        assert!(check_gate("OUT 600 V, 100000 HZ", unlocked).is_ok());
        assert!(check_gate("OUT 20 V, 1000000 HZ", unlocked).is_ok());
        assert!(check_gate("CAL_RNG DC1100V, 1000V", unlocked).is_ok());
        assert!(check_gate("CAL_RNG AC220V, 200V", unlocked).is_ok());
        assert!(check_gate("INCR -0.00035", unlocked).is_ok());
        assert!(check_gate("INCR -36.2658", unlocked).is_ok());
        assert!(check_gate("DCI 1.0", unlocked).is_ok());

        let unsafe_cmds = [
            "OUT 1001 V, 0 HZ",      // > 1000 V DC
            "OUT -1100 V, 0 HZ",     // < -1000 V DC
            "OUT 750 V, 1000 HZ",    // 750 V RMS (1060.7 V pk) > 700 V RMS / 1000 V pk AC
            "OUT 1000 V, 60 HZ",     // 1000 V RMS (1414.2 V pk) exceeds 1200 V pk breakdown
            "OUT 600 V, 200 KHZ",    // 1.2e8 V*Hz > 1e8 V*Hz and > 100 kHz HV AC limit
            "OUT 200 V, 150 KHZ",    // > 100 kHz on > 120 V range
            "OUT 800 V",             // missing explicit frequency above 22 V
            "OUT 500",               // unitless above 22
            "OUT 100 KHZ",           // frequency-only edit could raise V*Hz on armed HV
            "OUT 20 DBM",            // dBm bypassed voltage parsing
            "CAL_RNG AC1100V, 750V", // 750 V AC @ 1 kHz exceeds 3458A 700 V RMS limit
            "CAL_RNG DC1100V, 1050V",
            "BOOST ON", // 5725A HV/high-current amplifier
            "MULT 2",   // setpoint scaling mutators
            "DIV 2",
            "OFFSET 10",
            "SCALE 10",
            "INCR 1000000.0", // runaway closed-loop trim step
            "INCR NAN",
            "DCI 2.0", // > 1.05 A 3458A direct current limit
            "ACI 2.0",
        ];
        for cmd in unsafe_cmds {
            let res = check_gate(cmd, unlocked);
            assert!(
                matches!(res, Err(TransportError::GateRefused { .. })),
                "Expected WriteGate to refuse unsafe command `{cmd}`, got {res:?}"
            );
        }
    }
}
