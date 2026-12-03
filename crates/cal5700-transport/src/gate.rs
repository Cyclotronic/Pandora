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
}
