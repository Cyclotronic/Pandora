use crate::{TransportError, WriteGateMode};

/// Unified high-voltage interlock threshold (`±42 V` DC / RMS AC) enforced across all
/// automated transport gate modes unless explicitly unlocked by the operator.
pub const HV_PROTECTION_THRESHOLD_VOLTS: f64 = 42.0;

/// Dynamic downstream hardware input-protection envelope derived from the active
/// Instrument Abstraction Layer (IAL) bench setup.
#[derive(Debug, Clone, PartialEq)]
pub struct ProtectionEnvelope {
    pub max_dc_volts: Option<f64>,
    pub max_ac_volts_rms: Option<f64>,
    pub max_ac_volt_hz: Option<f64>,
    pub max_dc_amps: Option<f64>,
    pub max_ac_amps_rms: Option<f64>,
    pub label: String,
}

impl ProtectionEnvelope {
    /// Checks an `OUT ...` command against this dynamic envelope.
    pub fn check_out_command(&self, cmd: &str, mode: WriteGateMode) -> Result<(), TransportError> {
        let trimmed = cmd.trim();
        let uc = trimmed.to_uppercase();
        let raw_tokens: Vec<&str> = trimmed
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        let tokens: Vec<&str> = uc
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.first().copied() != Some("OUT") {
            return Ok(());
        }

        let mut volts_opt: Option<f64> = None;
        let mut amps_opt: Option<f64> = None;
        let mut freq_opt: Option<f64> = None;
        let mut idx = 1usize;
        while idx < raw_tokens.len() {
            let tok = raw_tokens[idx];
            if let Some((num, u)) = split_glued_number_unit(tok) {
                if let Some(q) = parse_unit_scale(num, u) {
                    match q {
                        ParsedQty::Volts(v) => volts_opt = Some(v),
                        ParsedQty::Amps(a) => amps_opt = Some(a),
                        ParsedQty::Hz(f) => freq_opt = Some(f),
                        _ => {}
                    }
                }
                idx += 1;
            } else if let Ok(num) = tok.parse::<f64>() {
                if let Some(&next_u) = raw_tokens.get(idx + 1) {
                    if let Some(q) = parse_unit_scale(num, next_u) {
                        match q {
                            ParsedQty::Volts(v) => volts_opt = Some(v),
                            ParsedQty::Amps(a) => amps_opt = Some(a),
                            ParsedQty::Hz(f) => freq_opt = Some(f),
                            _ => {}
                        }
                        idx += 2;
                        continue;
                    }
                }
                idx += 1;
            } else {
                idx += 1;
            }
        }

        let is_ac = freq_opt.is_some_and(|f| f.abs() > 0.0);
        if let Some(v) = volts_opt {
            let v_abs = v.abs();
            if is_ac {
                if let Some(max_acv) = self.max_ac_volts_rms {
                    if v_abs > max_acv {
                        return Err(TransportError::GateRefused {
                            cmd: cmd.to_string(),
                            mode,
                            reason: format!(
                                "`OUT` {v_abs} V RMS exceeds {} ACV limit ({max_acv} V RMS)",
                                self.label
                            ),
                        });
                    }
                }
                if let (Some(max_vhz), Some(f)) = (self.max_ac_volt_hz, freq_opt) {
                    if v_abs * f.abs() > max_vhz {
                        return Err(TransportError::GateRefused {
                            cmd: cmd.to_string(),
                            mode,
                            reason: format!(
                                "`OUT` V*Hz product ({:.2e}) exceeds {} limit ({max_vhz:.2e})",
                                v_abs * f.abs(),
                                self.label
                            ),
                        });
                    }
                }
            } else if let Some(max_dcv) = self.max_dc_volts {
                if v_abs > max_dcv {
                    return Err(TransportError::GateRefused {
                        cmd: cmd.to_string(),
                        mode,
                        reason: format!(
                            "`OUT` {v_abs} V DC exceeds {} DCV limit ({max_dcv} V)",
                            self.label
                        ),
                    });
                }
            }
        }
        if let Some(a) = amps_opt {
            let a_abs = a.abs();
            let ceiling = if is_ac {
                self.max_ac_amps_rms
            } else {
                self.max_dc_amps
            };
            if let Some(max_a) = ceiling {
                if a_abs > max_a {
                    return Err(TransportError::GateRefused {
                        cmd: cmd.to_string(),
                        mode,
                        reason: format!(
                            "`OUT` {a_abs} A exceeds {} current limit ({max_a} A)",
                            self.label
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// Checks parsed Datron 4708 / 4808 R2D2 tokens against this dynamic downstream envelope.
    pub(crate) fn check_datron_r2d2_tokens(
        &self,
        tokens: &[DatronR2d2Token],
        full_cmd: &str,
        mode: WriteGateMode,
    ) -> Result<(), TransportError> {
        if matches!(tokens, [DatronR2d2Token::O(0)]) {
            return Ok(());
        }
        let has_f0 = tokens.contains(&DatronR2d2Token::F(0));
        let has_f1 = tokens.contains(&DatronR2d2Token::F(1));
        let has_f2 = tokens.contains(&DatronR2d2Token::F(2));
        let has_f3 = tokens.contains(&DatronR2d2Token::F(3));
        if !(has_f0 || has_f1 || has_f2 || has_f3) {
            return Ok(());
        }
        let range_code = tokens.iter().rev().find_map(|t| match *t {
            DatronR2d2Token::R(r) if r > 0 => Some(r),
            _ => None,
        });
        let freq_opt = tokens.iter().rev().find_map(|t| match *t {
            DatronR2d2Token::H(f) => Some(f),
            _ => None,
        });
        let has_cardinal_fs = tokens
            .iter()
            .any(|t| matches!(t, DatronR2d2Token::A(1 | 2)));

        let refuse = |reason: String| -> Result<(), TransportError> {
            Err(TransportError::GateRefused {
                cmd: full_cmd.to_string(),
                mode,
                reason,
            })
        };

        if has_f0 {
            if let Some(max_dcv) = self.max_dc_volts {
                for tok in tokens {
                    if let DatronR2d2Token::M(v) = *tok {
                        if v.abs() > max_dcv {
                            return refuse(format!(
                                "Datron R2D2 DCV `{v} V` exceeds {} DCV limit ({max_dcv} V)",
                                self.label
                            ));
                        }
                    }
                }
                if has_cardinal_fs {
                    let cardinal_v = match range_code {
                        Some(4) => Some(0.1),
                        Some(5) => Some(1.0),
                        Some(6) => Some(10.0),
                        Some(7) => Some(100.0),
                        Some(8) => Some(1000.0),
                        _ => None,
                    };
                    if let Some(cv) = cardinal_v {
                        if cv > max_dcv {
                            return refuse(format!(
                                "Datron R2D2 DCV cardinal ({cv} V) exceeds {} DCV limit ({max_dcv} V)",
                                self.label
                            ));
                        }
                    }
                }
            }
        }

        if has_f1 {
            for tok in tokens {
                if let DatronR2d2Token::M(v) = *tok {
                    let v_abs = v.abs();
                    if let Some(max_acv) = self.max_ac_volts_rms {
                        if v_abs > max_acv {
                            return refuse(format!(
                                "Datron R2D2 ACV `{v_abs} V RMS` exceeds {} ACV limit ({max_acv} V RMS)",
                                self.label
                            ));
                        }
                    }
                    if let (Some(max_vhz), Some(f)) = (self.max_ac_volt_hz, freq_opt) {
                        if v_abs * f.abs() > max_vhz {
                            return refuse(format!(
                                "Datron R2D2 ACV V*Hz product ({:.2e}) exceeds {} limit ({max_vhz:.2e})",
                                v_abs * f.abs(),
                                self.label
                            ));
                        }
                    }
                }
            }
            if has_cardinal_fs {
                if let Some(max_acv) = self.max_ac_volts_rms {
                    let cardinal_v = match range_code {
                        Some(4) => Some(0.1),
                        Some(5) => Some(1.0),
                        Some(6) => Some(10.0),
                        Some(7) => Some(100.0),
                        Some(8) => Some(1000.0),
                        _ => None,
                    };
                    if let Some(cv) = cardinal_v {
                        if cv > max_acv {
                            return refuse(format!(
                                "Datron R2D2 ACV cardinal ({cv} V RMS) exceeds {} ACV limit ({max_acv} V RMS)",
                                self.label
                            ));
                        }
                    }
                }
            }
        }

        if has_f2 || has_f3 {
            let ceiling = if has_f3 {
                self.max_ac_amps_rms
            } else {
                self.max_dc_amps
            };
            if let Some(max_a) = ceiling {
                for tok in tokens {
                    if let DatronR2d2Token::M(a) = *tok {
                        if a.abs() > max_a {
                            let kind = if has_f3 { "ACI" } else { "DCI" };
                            return refuse(format!(
                                "Datron R2D2 {kind} `{a} A` exceeds {} current limit ({max_a} A)",
                                self.label
                            ));
                        }
                    }
                }
                if has_cardinal_fs {
                    let cardinal_a = match range_code {
                        Some(1) => Some(1.0e-4),
                        Some(2) => Some(1.0e-3),
                        Some(3) => Some(1.0e-2),
                        Some(4) => Some(0.1),
                        Some(5) => Some(1.0),
                        Some(6) => Some(10.0),
                        _ => None,
                    };
                    if let Some(ca) = cardinal_a {
                        if ca > max_a {
                            let kind = if has_f3 { "ACI" } else { "DCI" };
                            return refuse(format!(
                                "Datron R2D2 {kind} cardinal ({ca} A) exceeds {} current limit ({max_a} A)",
                                self.label
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Checks a Datron 4708 / 4808 R2D2 subcommand string against this dynamic envelope.
    pub fn check_datron_r2d2_command(
        &self,
        sub: &str,
        full_cmd: &str,
        mode: WriteGateMode,
    ) -> Result<(), TransportError> {
        let trimmed = sub.trim();
        if trimmed.is_empty() || !is_datron_r2d2_candidate(trimmed) {
            return Ok(());
        }
        let tokens =
            parse_datron_r2d2_tokens(trimmed).map_err(|reason| TransportError::GateRefused {
                cmd: full_cmd.to_string(),
                mode,
                reason,
            })?;
        self.check_datron_r2d2_tokens(&tokens, full_cmd, mode)
    }
}

/// Enforces the transport-level safety gate using an optional dynamic IAL [`ProtectionEnvelope`].
///
/// Always preserves all non-negotiable safety invariants (`WriteGateMode`, >100 V HV interlock,
/// `FORMAT ALL` ban, `CAL` guard, and emergency `STBY` pass-through).
pub fn check_gate_with_envelope(
    cmd: &str,
    mode: WriteGateMode,
    envelope: Option<&ProtectionEnvelope>,
) -> Result<(), TransportError> {
    let Some(env) = envelope else {
        return check_gate(cmd, mode);
    };
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    // Manual GPIB Command & Query Console must never block or filter operator commands.
    if matches!(mode, WriteGateMode::InteractiveConsole { .. }) {
        return Ok(());
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(TransportError::GateRefused {
            cmd: cmd.to_string(),
            mode,
            reason: "Embedded CR/LF newline inside command is blocked by the command guard".into(),
        });
    }
    // Check dynamic envelope on every subcommand first (protects sensitive instruments like 30V NVM
    // and enforces downstream DMM voltage/current ceilings on both Fluke `OUT` and Datron R2D2 commands),
    // and fall back to standard check_gate for non-OUT commands or whenever >100 V HV interlock applies.
    for sub in trimmed.split(';') {
        let part = sub.trim();
        if part.is_empty() {
            continue;
        }
        if mode != WriteGateMode::BridgeMeasurement && is_datron_r2d2_candidate(part) {
            check_datron_r2d2_command(part, cmd, mode)?;
            env.check_datron_r2d2_command(part, cmd, mode)?;
            continue;
        }
        env.check_out_command(part, mode)?;
        let uc = part.to_uppercase();
        if uc.starts_with("OUT ") || uc.starts_with("OUT\t") {
            // Preserve WriteGateMode & >100 V HV interlock on OUT even when a non-3458A downstream
            // instrument allows >700 V ACV or >1.05 A DCI.
            match mode {
                WriteGateMode::VerificationOutput { allow_hv_above_42v }
                | WriteGateMode::ExtendedStandardOutput { allow_hv_above_42v }
                | WriteGateMode::CalibrationUnlocked { allow_hv_above_42v } => {
                    let raw_tokens: Vec<&str> = part
                        .split(|c: char| c.is_whitespace() || c == ',')
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !allow_hv_above_42v && commands_high_voltage(&uc, &raw_tokens) {
                        return Err(TransportError::GateRefused {
                            cmd: cmd.to_string(),
                            mode,
                            reason: "Command exceeds ±42 V HV interlock ceiling".into(),
                        });
                    }
                }
                WriteGateMode::InteractiveConsole { .. } => {}
                _ => {
                    check_single_subcommand(part, cmd, mode)?;
                }
            }
        } else {
            check_single_subcommand(part, cmd, mode)?;
        }
    }
    Ok(())
}

/// Enforces the transport-level safety gate on every semicolon-delimited subcommand
/// before any byte is written to a physical or simulated bus.
pub fn check_gate(cmd: &str, mode: WriteGateMode) -> Result<(), TransportError> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    // Manual GPIB Command & Query Console must never block or filter operator commands.
    if matches!(mode, WriteGateMode::InteractiveConsole { .. }) {
        return Ok(());
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(TransportError::GateRefused {
            cmd: cmd.to_string(),
            mode,
            reason: "Embedded CR/LF newline inside command is blocked by the command guard".into(),
        });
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

/// Returns `true` if `cmd` is an unconditional emergency output-disable or safe-reset command
/// that must be permitted in every `WriteGateMode` (including `ReadOnly` and after desync).
pub fn is_emergency_safe_command(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return false;
    }
    let uc = trimmed.to_ascii_uppercase();
    uc == "STBY"
        || uc == "OPEN"
        || uc == "OPEN;"
        || uc == "O0="
        || uc == "O0"
        || is_smu_emergency_off(&uc)
        || is_emergency_reset_command(&uc)
}

/// Returns `true` for dialect-specific safe hardware reset commands used by Reset All.
fn is_emergency_reset_command(uc: &str) -> bool {
    matches!(uc.trim(), "*RST" | "*CLS" | "RESET" | "RESET()" | "J0X")
}

fn check_single_subcommand(
    sub: &str,
    full_cmd: &str,
    mode: WriteGateMode,
) -> Result<(), TransportError> {
    let trimmed_sub = sub.trim();
    if mode == WriteGateMode::BridgeMeasurement {
        return check_bridge_measurement_command(trimmed_sub, full_cmd, mode);
    }
    if is_datron_r2d2_candidate(trimmed_sub) {
        return check_datron_r2d2_command(trimmed_sub, full_cmd, mode);
    }

    let uc = trimmed_sub.to_uppercase();
    let raw_tokens: Vec<&str> = trimmed_sub
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .collect();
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

    // Never allow bare `CAL` or `CAL?` without a constant index on HP 3458A (or SCPI `CAL:ALL?`),
    // except validated `CAL 0` / `CAL 10` / `CAL 10E3` artifact steps in `Meter3458AArtifactCalUnlocked`.
    // Likewise, `SCAL` (HP 3458A high-frequency AC service calibration, `03458-90017` p. 32/76)
    // is permitted ONLY in `Meter3458AArtifactCalUnlocked` for the exact manual values (`1E5`, `10`, `1`, `0.1`).
    if base == "SCAL" {
        if mode == WriteGateMode::Meter3458AArtifactCalUnlocked {
            if let Some(val_tok) = tokens.get(1).copied() {
                if let Ok(v) = val_tok.parse::<f64>() {
                    let is_valid = v.is_finite()
                        && ((v - 1.0e5).abs() < 1e-6
                            || (v - 10.0).abs() < 1e-9
                            || (v - 1.0).abs() < 1e-9
                            || (v - 0.1).abs() < 1e-9);
                    if is_valid {
                        return Ok(());
                    }
                }
            }
        }
        return Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason:
                "SCAL is permitted only in Meter3458AArtifactCalUnlocked with manual values 1E5, 10, 1, or 0.1"
                    .into(),
        });
    }
    if base == "CAL" || base == "CAL?" || uc.starts_with("CAL:ALL") || uc.starts_with("CALIBRATION")
    {
        if base == "CAL?" && tokens.len() >= 2 && tokens[1] != "ALL" {
            return Ok(());
        }
        if base == "CAL" && mode == WriteGateMode::Meter3458AArtifactCalUnlocked {
            if let Some(val_tok) = tokens.get(1).copied() {
                if let Ok(v) = val_tok.parse::<f64>() {
                    let is_zero = v == 0.0;
                    let is_10v = (9.5..=10.5).contains(&v);
                    let is_10k = (9_500.0..=10_500.0).contains(&v);
                    if v.is_finite() && (is_zero || is_10v || is_10k) {
                        return Ok(());
                    }
                }
            }
        }
        if base == "CAL?" && mode == WriteGateMode::MeterDatron1281CalUnlocked {
            // Datron 1281 external calibration uses bare `CAL?` (zero / nominal) or
            // `CAL? <exact_value>` (including negative DCV/DCI polarity points).
            if tokens.len() == 1 {
                return Ok(());
            }
            if let Some(val_tok) = tokens.get(1).copied() {
                if let Ok(v) = val_tok.parse::<f64>() {
                    if v.is_finite() && (-2.0e9..=2.0e9).contains(&v) {
                        return Ok(());
                    }
                }
            }
        }
        return Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason:
                "Unindexed or out-of-envelope CAL / CAL? / CAL ALL is blocked by the command guard"
                    .into(),
        });
    }

    // Pure `STBY` / `OPEN` (with no other tokens), SMU emergency output-off commands, and dialect-specific
    // safe reset commands are always permitted as emergency safe-state actions in every gate mode.
    if uc == "STBY" || uc == "OPEN" || is_smu_emergency_off(&uc) || is_emergency_reset_command(&uc)
    {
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
    check_3458a_input_envelope(&uc, &tokens, &raw_tokens, full_cmd, mode)?;

    match mode {
        WriteGateMode::ReadOnly => {
            let exact_allowed = [
                "*IDN?",
                "*OPT?",
                "*ESR?",
                "*ESE?",
                "*STB?",
                "*OPC?",
                "*WAI",
                "*TST?",
                "CNFTST?",
                "ISR?",
                "RCOMP?",
                "ISCR0?",
                "ISCR1?",
                "OUT?",
                "RANGE?",
                "STATE?",
                "DIAGFLT?",
                "ABORT",
                "WBAND?",
                "WIDEBAND?",
                "UNCERT?",
                "FAULT?",
                "CAL_INTV?",
                "CAL_CONF?",
                "CAL_SECURE?",
                "CAL_TEMP? CAL",
                "CAL_TEMP? B5725",
                "CAL_TEMP? WBFLAT",
                "CAL_TEMP? WBGAIN",
                "CAL_TEMP? CHECK",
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
                "AUXERR?",
                "FUNC?",
                "OPT?",
                "OCOMP?",
                "DELAY?",
                "NPLC?",
                "DISP?",
                "DISP ON",
                "DISP OFF,' '",
                ":CAL:PROT:DATE?",
                ":DISP:WIND1:TEXT:STAT ON",
                ":DISP:WIND1:TEXT:STAT OFF",
                "U0X",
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
                "TERM?",
                "EXPLAIN?",
                "CMDSTR?",
                "INPUT?",
                "VAL?",
                "MEAS?",
                "CAL_SPEC?",
                "C?",
                "C LAST_RDG",
                "REF?",
                "DELTA?",
                "DFILT?",
                "HIRES?",
                ":MEAS:TEMP?",
                ":MEAS:CURR?",
                ":MEAS:VOLT?",
                ":MEAS:VOLT:DC?",
                "MEAS:VOLT:DC?",
                "UNT?",
                "MEAS:TEMP?",
                "MEAS:CURR?",
                "MEAS:VOLT?",
                "TEC:T?",
                "TEC:SET:T?",
                "TEC:ITE?",
                "TEC:V?",
                "TEC:OUT?",
                "READ?",
                "READ? 1",
                "READ? 2",
                "READ? 3",
                "READ? 4",
                "FETC? 1",
                "FETC? 2",
                "FETC? 3",
                "FETC? 4",
                "UNIT:TEMP?",
                "EXTGUARD?",
                "EXTRIG?",
                "DUNIT?",
                "SELFCORR?",
                "EXT_DUE?",
                "EXQ?",
                "DDQ?",
                "X?",
                "RDG?",
                "C?",
            ];
            let prefix_allowed = [
                "EXPLAIN?",
                "CAL_DATE? ",
                "CAL_DAYS? ",
                "CAL_CLST? ",
                "CAL_SLST? ",
                "CAL_RPT?",
                "CAL_SHIFT?",
                "CAL_SPEC? ",
                "MREAD ",
                "RMATH ",
            ];
            let ok = exact_allowed.contains(&uc.as_str())
                || prefix_allowed.iter().any(|p| uc.starts_with(p))
                || is_safe_readonly_display_text(sub)
                || is_safe_keithley_dmm_readonly(&uc)
                || is_safe_hp34420a_readonly(&uc)
                || is_safe_keithley182_readonly(&uc)
                || is_safe_keithley2182_readonly(&uc)
                || is_safe_mil6010b_readonly(&uc)
                || is_safe_fluke5440b_readonly(&uc)
                || is_safe_fluke5450a_readonly(&uc);
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("subcommand `{sub}` is not in the ReadOnly allowlist"),
                });
            }
        }
        WriteGateMode::VerificationOutput { allow_hv_above_42v } => {
            let allowed_verbs = [
                "STBY",
                "OPER",
                "OUT",
                "EXTSENSE",
                "EXTGUARD",
                "GUARD",
                "RCOMP",
                "CUR_POST",
                "RANGELCK",
                "WBAND",
                "WIDEBAND",
                "LIMIT",
                "CAL_CHK",
                "CAL_ZERO",
                "CAL_TEMP",
                "DIAG",
                "DIAGFLT",
                "*WAI",
                "*CLS",
                "PRESET",
                "RESET",
                "END",
                "TARM",
                "TRIG",
                "*TRG",
                "NPLC",
                "NDIG",
                "NRDGS",
                "AZERO",
                "FIXEDZ",
                "OCOMP",
                "DELAY",
                "APER",
                "SETACV",
                "ACBAND",
                "LFILTER",
                "TEST",
                "FSOURCE",
                "MEM",
                "INBUF",
                "OFORMAT",
                "QFORMAT",
                "FUNC",
                "DCV",
                "ACV",
                "ACDCV",
                "OHM",
                "OHMF",
                "OHMS",
                "TRUE_OHMS",
                "HI_OHMS",
                "LOI_OHMS",
                "HV_OHMS",
                "DCI",
                "ACI",
                "FREQ",
                "RANGE",
                "ARANGE",
                "TERM",
                "ACAL",
                "DISP",
                "MATH",
                "RMATH",
                "SUB_C",
                "CSB",
                "INPUT",
                "SELFCORR",
                "TRG_SRCE",
                "DFILT",
                "HIRES",
                "EXTRIG",
                "REFSET",
                "REFAVG",
                "REFCLR",
                "DUNIT",
                "X?",
                "RDG?",
                "*RST",
                "*ESE",
                "*OPC",
            ];
            let exact_ro = [
                "*IDN?",
                "*OPT?",
                "*ESR?",
                "*ESE?",
                "*STB?",
                "*OPC?",
                "*WAI",
                "*TST?",
                "CNFTST?",
                "ISR?",
                "RCOMP?",
                "ISCR0?",
                "ISCR1?",
                "OUT?",
                "RANGE?",
                "STATE?",
                "DIAGFLT?",
                "ABORT",
                "WBAND?",
                "WIDEBAND?",
                "UNCERT?",
                "FAULT?",
                "CAL_INTV?",
                "CAL_CONF?",
                "CAL_SECURE?",
                "CAL_TEMP? CAL",
                "CAL_TEMP? B5725",
                "CAL_TEMP? WBFLAT",
                "CAL_TEMP? WBGAIN",
                "CAL_TEMP? CHECK",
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
                "AUXERR?",
                "FUNC?",
                "OPT?",
                "OCOMP?",
                "DELAY?",
                "NPLC?",
                "DISP?",
                "DISP ON",
                "DISP OFF,' '",
                ":CAL:PROT:DATE?",
                ":DISP:WIND1:TEXT:STAT ON",
                ":DISP:WIND1:TEXT:STAT OFF",
                "U0X",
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
                "TERM?",
                "EXPLAIN?",
                "CMDSTR?",
                "INPUT?",
                "VAL?",
                "MEAS?",
                "CAL_SPEC?",
                "C?",
                "C LAST_RDG",
                "REF?",
                "DELTA?",
                "DFILT?",
                "HIRES?",
                ":MEAS:TEMP?",
                ":MEAS:CURR?",
                ":MEAS:VOLT?",
                ":MEAS:VOLT:DC?",
                "MEAS:VOLT:DC?",
                "UNT?",
                "MEAS:TEMP?",
                "MEAS:CURR?",
                "MEAS:VOLT?",
                "TEC:T?",
                "TEC:SET:T?",
                "TEC:ITE?",
                "TEC:V?",
                "TEC:OUT?",
                "READ?",
                "READ? 1",
                "READ? 2",
                "READ? 3",
                "READ? 4",
                "FETC? 1",
                "FETC? 2",
                "FETC? 3",
                "FETC? 4",
                "UNIT:TEMP?",
                "EXTGUARD?",
                "EXTRIG?",
                "DUNIT?",
                "SELFCORR?",
                "EXQ?",
                "DDQ?",
                "X?",
                "RDG?",
            ];
            let prefix_ro = [
                "EXPLAIN?",
                "CAL_DATE? ",
                "CAL_DAYS? ",
                "CAL_CLST? ",
                "CAL_SLST? ",
                "CAL_RPT?",
                "CAL_SHIFT?",
                "CAL_SPEC? ",
                "MREAD ",
            ];
            let ok = allowed_verbs.contains(&base)
                || exact_ro.contains(&uc.as_str())
                || prefix_ro.iter().any(|p| uc.starts_with(p))
                || is_safe_keithley_dmm_readonly(&uc)
                || is_safe_keithley_dmm_config(&uc, base)
                || is_safe_hp34420a_readonly(&uc)
                || is_safe_hp34420a_config(&uc, base)
                || is_safe_siglent_sdm3065x_config(&uc, base)
                || is_safe_keithley182_readonly(&uc)
                || is_safe_keithley182_config(&uc)
                || is_safe_keithley2182_readonly(&uc)
                || is_safe_keithley2182_config(&uc, base)
                || is_safe_mil6010b_readonly(&uc)
                || is_safe_mil6010b_config(&uc)
                || is_safe_fluke5440b_readonly(&uc)
                || is_safe_fluke5440b_output(&uc, &tokens)
                || is_safe_fluke5450a_readonly(&uc)
                || is_safe_fluke5450a_output(&uc, &tokens)
                || is_safe_smu_or_thermal_command(&uc, base);
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`{base}` is blocked in {mode} mode"),
                });
            }
            if !allow_hv_above_42v
                && (commands_high_voltage(&uc, &raw_tokens)
                    || smu_commands_high_voltage(&uc, &tokens, &raw_tokens))
            {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Voltage > ±42 V requires explicit high-voltage unlock".into(),
                });
            }
        }
        WriteGateMode::ExtendedStandardOutput { allow_hv_above_42v } => {
            let allowed_verbs = [
                "STBY",
                "OPER",
                "OUT",
                "EXTSENSE",
                "EXTGUARD",
                "GUARD",
                "RCOMP",
                "CUR_POST",
                "RANGELCK",
                "WBAND",
                "WIDEBAND",
                "LIMIT",
                "CAL_CHK",
                "CAL_ZERO",
                "CAL_TEMP",
                "DIAG",
                "DIAGFLT",
                "*WAI",
                "*CLS",
                "PRESET",
                "RESET",
                "END",
                "TARM",
                "TRIG",
                "*TRG",
                "NPLC",
                "NDIG",
                "NRDGS",
                "AZERO",
                "FIXEDZ",
                "OCOMP",
                "DELAY",
                "APER",
                "SETACV",
                "ACBAND",
                "LFILTER",
                "TEST",
                "FSOURCE",
                "MEM",
                "INBUF",
                "OFORMAT",
                "QFORMAT",
                "FUNC",
                "DCV",
                "ACV",
                "ACDCV",
                "OHM",
                "OHMF",
                "OHMS",
                "TRUE_OHMS",
                "HI_OHMS",
                "LOI_OHMS",
                "HV_OHMS",
                "DCI",
                "ACI",
                "FREQ",
                "RANGE",
                "ARANGE",
                "TERM",
                "ACAL",
                "DISP",
                "MATH",
                "RMATH",
                "SUB_C",
                "CSB",
                "INPUT",
                "SELFCORR",
                "TRG_SRCE",
                "DFILT",
                "HIRES",
                "EXTRIG",
                "REFSET",
                "REFAVG",
                "REFCLR",
                "DUNIT",
                "X?",
                "RDG?",
                "*RST",
                "*ESE",
                "*OPC",
            ];
            let exact_ro = [
                "*IDN?",
                "*OPT?",
                "*ESR?",
                "*ESE?",
                "*STB?",
                "*OPC?",
                "*WAI",
                "*TST?",
                "CNFTST?",
                "ISR?",
                "RCOMP?",
                "ISCR0?",
                "ISCR1?",
                "OUT?",
                "RANGE?",
                "STATE?",
                "DIAGFLT?",
                "ABORT",
                "WBAND?",
                "WIDEBAND?",
                "UNCERT?",
                "FAULT?",
                "CAL_INTV?",
                "CAL_CONF?",
                "CAL_SECURE?",
                "CAL_TEMP? CAL",
                "CAL_TEMP? B5725",
                "CAL_TEMP? WBFLAT",
                "CAL_TEMP? WBGAIN",
                "CAL_TEMP? CHECK",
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
                "AUXERR?",
                "FUNC?",
                "OPT?",
                "OCOMP?",
                "DELAY?",
                "NPLC?",
                "DISP?",
                "DISP ON",
                "DISP OFF,' '",
                ":CAL:PROT:DATE?",
                ":DISP:WIND1:TEXT:STAT ON",
                ":DISP:WIND1:TEXT:STAT OFF",
                "U0X",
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
                "TERM?",
                "EXPLAIN?",
                "CMDSTR?",
                "INPUT?",
                "VAL?",
                "MEAS?",
                "CAL_SPEC?",
                "C?",
                "C LAST_RDG",
                "REF?",
                "DELTA?",
                "DFILT?",
                "HIRES?",
                ":MEAS:TEMP?",
                ":MEAS:CURR?",
                ":MEAS:VOLT?",
                ":MEAS:VOLT:DC?",
                "MEAS:VOLT:DC?",
                "UNT?",
                "MEAS:TEMP?",
                "MEAS:CURR?",
                "MEAS:VOLT?",
                "TEC:T?",
                "TEC:SET:T?",
                "TEC:ITE?",
                "TEC:V?",
                "TEC:OUT?",
                "READ?",
                "READ? 1",
                "READ? 2",
                "READ? 3",
                "READ? 4",
                "FETC? 1",
                "FETC? 2",
                "FETC? 3",
                "FETC? 4",
                "UNIT:TEMP?",
                "EXTGUARD?",
                "EXTRIG?",
                "DUNIT?",
                "SELFCORR?",
                "EXQ?",
                "DDQ?",
                "X?",
                "RDG?",
            ];
            let prefix_ro = [
                "EXPLAIN?",
                "CAL_DATE? ",
                "CAL_DAYS? ",
                "CAL_CLST? ",
                "CAL_SLST? ",
                "CAL_RPT?",
                "CAL_SHIFT?",
                "CAL_SPEC? ",
                "MREAD ",
            ];
            let ok = allowed_verbs.contains(&base)
                || exact_ro.contains(&uc.as_str())
                || prefix_ro.iter().any(|p| uc.starts_with(p))
                || is_safe_keithley_dmm_readonly(&uc)
                || is_safe_keithley_dmm_config(&uc, base)
                || is_safe_hp34420a_readonly(&uc)
                || is_safe_hp34420a_config(&uc, base)
                || is_safe_siglent_sdm3065x_config(&uc, base)
                || is_safe_keithley182_readonly(&uc)
                || is_safe_keithley182_config(&uc)
                || is_safe_keithley2182_readonly(&uc)
                || is_safe_keithley2182_config(&uc, base)
                || is_safe_mil6010b_readonly(&uc)
                || is_safe_mil6010b_config(&uc)
                || is_safe_fluke5440b_readonly(&uc)
                || is_safe_fluke5440b_output(&uc, &tokens)
                || is_safe_fluke5450a_readonly(&uc)
                || is_safe_fluke5450a_output(&uc, &tokens);
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`{base}` is blocked in {mode} mode"),
                });
            }
            if !allow_hv_above_42v && commands_high_voltage(&uc, &raw_tokens) {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Voltage > ±42 V requires explicit high-voltage unlock".into(),
                });
            }
        }
        WriteGateMode::Meter3458AArtifactCalUnlocked => {
            let allowed_verbs = [
                "CALSTR", "ACAL", "INBUF", "MEM", "TARM", "TRIG", "END", "OFORMAT", "QFORMAT",
                "PRESET", "RESET", "NPLC", "NDIG", "NRDGS", "AZERO", "FIXEDZ", "OCOMP", "DELAY",
                "DCV", "ACV", "OHM", "OHMF", "DCI", "ACI", "FUNC", "TERM", "DISP", "MATH", "CSB",
                "TEST", "SETACV",
            ];
            let exact_ro = [
                "ID?", "REV?", "TEMP?", "CALNUM?", "CALSTR?", "ERR?", "ERRSTR?", "AUXERR?",
                "FUNC?", "OPT?", "OCOMP?", "DELAY?", "NPLC?", "TERM?", "*STB?", "*OPC?",
            ];
            let ok = allowed_verbs.contains(&base)
                || exact_ro.contains(&uc.as_str())
                || uc.starts_with("MREAD ");
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`{base}` is not permitted during 3458A artifact adjustment"),
                });
            }
        }
        WriteGateMode::MeterDatron1281CalUnlocked => {
            if base == "ENBCAL" {
                let scope_ok = matches!(tokens.get(1).copied(), Some("SELF" | "EXTNL" | "SPECIAL"));
                if scope_ok {
                    return Ok(());
                }
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason:
                        "ENBCAL requires explicit scope SELF, EXTNL, or SPECIAL in MeterDatron1281CalUnlocked"
                            .into(),
                });
            }
            if base == "CLRMEM" {
                if matches!(tokens.get(1).copied(), Some("SELF")) {
                    return Ok(());
                }
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Only CLRMEM SELF is permitted in MeterDatron1281CalUnlocked".into(),
                });
            }
            let allowed_verbs = [
                "*CLS",
                "*WAI",
                "INPUT",
                "GUARD",
                "SELFCORR",
                "EXITCAL",
                "DCV",
                "ACV",
                "OHMS",
                "TRUE_OHMS",
                "HI_OHMS",
                "LOI_OHMS",
                "HV_OHMS",
                "DCI",
                "ACI",
            ];
            let exact_allowed = [
                "*IDN?",
                "*OPT?",
                "*TST?",
                "CNFTST?",
                "*STB?",
                "*OPC?",
                "*ESR?",
                "*CAL?",
                "SRCE_CAL?",
                "EXT_DUE?",
                "EXQ?",
                "DDQ?",
                "ERR?",
                "SELFCORR?",
                "X?",
                "RDG?",
            ];
            let ok = allowed_verbs.contains(&base) || exact_allowed.contains(&uc.as_str());
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!(
                        "`{base}` is not permitted during Datron 1281 calibration adjustment"
                    ),
                });
            }
        }
        WriteGateMode::Meter3458ACalRamWriteUnlocked => {
            let allowed_verbs = [
                "MREAD", "MWRITE", "JSR", "INBUF", "MEM", "TARM", "TRIG", "END", "OFORMAT",
                "QFORMAT", "DISP",
            ];
            let exact_ro = ["ID?", "REV?", "ERR?", "ERRSTR?", "AUXERR?", "*STB?"];
            let ok = allowed_verbs.contains(&base) || exact_ro.contains(&uc.as_str());
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`{base}` is not permitted during 3458A CalRAM write"),
                });
            }
        }
        WriteGateMode::CalibrationUnlocked { allow_hv_above_42v } => {
            if base == "FORMAT" && tokens.get(1).copied() != Some("RNG") {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Only `FORMAT RNG` is permitted when unlocked".into(),
                });
            }
            let allowed_cal_verbs = [
                "STBY",
                "OPER",
                "OUT",
                "EXTSENSE",
                "EXTGUARD",
                "GUARD",
                "RCOMP",
                "CUR_POST",
                "RANGELCK",
                "LIMIT",
                "*WAI",
                "*CLS",
                "CAL_ZERO",
                "CAL_REF",
                "CAL_ADJ",
                "CAL_CHK",
                "CAL_STORE",
                "CAL_RNG",
                "CAL_TEMP",
                "CAL_INTV",
                "CAL_CONF",
                "CAL_SECURE",
                "INCR",
                "FORMAT",
                "RPT_STR",
                "CLOCK",
                "DATEFMT",
                "PRESET",
                "RESET",
                "END",
                "TARM",
                "TRIG",
                "*TRG",
                "NPLC",
                "NDIG",
                "NRDGS",
                "AZERO",
                "FIXEDZ",
                "OCOMP",
                "DELAY",
                "APER",
                "SETACV",
                "ACBAND",
                "LFILTER",
                "FSOURCE",
                "MEM",
                "INBUF",
                "OFORMAT",
                "QFORMAT",
                "FUNC",
                "DCV",
                "ACV",
                "ACDCV",
                "OHM",
                "OHMF",
                "OHMS",
                "TRUE_OHMS",
                "HI_OHMS",
                "DCI",
                "ACI",
                "RANGE",
                "ARANGE",
                "TERM",
                "ACAL",
                "DISP",
                "MATH",
                "RMATH",
                "SUB_C",
                "CSB",
                "INPUT",
                "SELFCORR",
                "TRG_SRCE",
                "DFILT",
                "HIRES",
                "EXTRIG",
                "REFSET",
                "REFAVG",
                "REFCLR",
                "DUNIT",
                "*RST",
                "*ESE",
                "*OPC",
                "*TST",
                "DIAG",
                "DIAGFLT",
                "WBAND",
                "WIDEBAND",
            ];
            let exact_ro = [
                "*IDN?",
                "*OPT?",
                "*ESR?",
                "*ESE?",
                "*STB?",
                "*OPC?",
                "*WAI",
                "*TST?",
                "CNFTST?",
                "ISR?",
                "RCOMP?",
                "ISCR0?",
                "ISCR1?",
                "OUT?",
                "RANGE?",
                "STATE?",
                "DIAGFLT?",
                "ABORT",
                "WBAND?",
                "WIDEBAND?",
                "UNCERT?",
                "FAULT?",
                "CAL_INTV?",
                "CAL_CONF?",
                "CAL_SECURE?",
                "CAL_TEMP? CAL",
                "CAL_TEMP? B5725",
                "CAL_TEMP? WBFLAT",
                "CAL_TEMP? WBGAIN",
                "CAL_TEMP? CHECK",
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
                "AUXERR?",
                "FUNC?",
                "OPT?",
                "OCOMP?",
                "DELAY?",
                "NPLC?",
                "TERM?",
                "EXPLAIN?",
                "CMDSTR?",
                "INPUT?",
                "VAL?",
                "MEAS?",
                "CAL_SPEC?",
                "C?",
                "C LAST_RDG",
                "REF?",
                "DELTA?",
                "DFILT?",
                "HIRES?",
                ":MEAS:TEMP?",
                ":MEAS:CURR?",
                ":MEAS:VOLT?",
                ":MEAS:VOLT:DC?",
                "MEAS:VOLT:DC?",
                "UNT?",
                "MEAS:TEMP?",
                "MEAS:CURR?",
                "MEAS:VOLT?",
                "TEC:T?",
                "TEC:SET:T?",
                "TEC:ITE?",
                "TEC:V?",
                "TEC:OUT?",
                "READ?",
                "READ? 1",
                "READ? 2",
                "READ? 3",
                "READ? 4",
                "FETC? 1",
                "FETC? 2",
                "FETC? 3",
                "FETC? 4",
                "UNIT:TEMP?",
                "EXTGUARD?",
                "EXTRIG?",
                "DUNIT?",
                "SELFCORR?",
                "EXQ?",
                "DDQ?",
                "X?",
                "RDG?",
            ];
            let prefix_ro = [
                "EXPLAIN?",
                "CAL_DATE? ",
                "CAL_DAYS? ",
                "CAL_CLST? ",
                "CAL_SLST? ",
                "CAL_RPT?",
                "CAL_SHIFT?",
                "CAL_SPEC? ",
                "MREAD ",
            ];
            let ok = allowed_cal_verbs.contains(&base)
                || exact_ro.contains(&uc.as_str())
                || prefix_ro.iter().any(|p| uc.starts_with(p))
                || is_safe_keithley_dmm_readonly(&uc)
                || is_safe_keithley_dmm_config(&uc, base)
                || is_keithley_dmm_cal_unlocked(&uc, base)
                || is_safe_hp34420a_readonly(&uc)
                || is_safe_hp34420a_config(&uc, base)
                || is_safe_siglent_sdm3065x_config(&uc, base)
                || is_hp34420a_cal_unlocked(&uc, base)
                || is_safe_keithley182_readonly(&uc)
                || is_safe_keithley182_config(&uc)
                || is_keithley182_cal_unlocked(&uc)
                || is_safe_keithley2182_readonly(&uc)
                || is_safe_keithley2182_config(&uc, base)
                || is_keithley2182_cal_unlocked(&uc, base)
                || is_safe_fluke5440b_readonly(&uc)
                || is_safe_fluke5440b_output(&uc, &tokens)
                || is_fluke5440b_cal_unlocked(&uc, &tokens)
                || is_safe_fluke5450a_readonly(&uc)
                || is_safe_fluke5450a_output(&uc, &tokens)
                || is_fluke5450a_cal_unlocked(&uc, &tokens);
            if !ok {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("`{base}` is not in the CalibrationUnlocked allowlist"),
                });
            }
            if !allow_hv_above_42v && commands_high_voltage(&uc, &raw_tokens) {
                return Err(TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: "Voltage > ±42 V requires explicit high-voltage unlock".into(),
                });
            }
        }
        WriteGateMode::InteractiveConsole { .. } => {
            return Ok(());
        }
        WriteGateMode::BridgeMeasurement => {
            return check_bridge_measurement_command(trimmed_sub, full_cmd, mode);
        }
    }

    Ok(())
}

/// Returns `true` for non-calibration SMU, thermal chamber/TEC, and SCPI DMM sourcing or
/// measurement commands permitted in `WriteGateMode::VerificationOutput` (subject to the
/// ±42 V HV interlock). Calibration / NVM write commands are strictly excluded.
fn is_safe_smu_or_thermal_command(uc: &str, base: &str) -> bool {
    // Reject any calibration/NVM write command up front
    let is_k237_cal =
        uc.starts_with('C') && uc.as_bytes().get(1).is_some_and(|b| b.is_ascii_digit());
    if is_k237_cal
        || uc.contains(".CAL.")
        || uc.starts_with(":CAL")
        || uc.starts_with("CAL:")
        || matches!(
            base,
            "CAL_STORE"
                | "CAL_RNG"
                | "FORMAT"
                | "MWRITE"
                | "ENTRY"
                | "ENTER"
                | "DELETE"
                | "PERSONALITY"
        )
    {
        return false;
    }
    // Keithley 26xx / 2450 TSP Lua commands
    if uc.starts_with("SMU.")
        || uc.starts_with("SMUA.")
        || uc.starts_with("SMUB.")
        || uc.starts_with("LOCALNODE.")
        || uc.starts_with("NODE[")
        || uc.starts_with("PRINT(")
        || uc.starts_with("ERRORQUEUE.")
        || uc.starts_with("BEEPER.")
        || uc.starts_with("DISPLAY.")
        || uc.starts_with("FORMAT.")
        || uc.starts_with("TRIGGER.")
        || uc.starts_with("STATUS.")
    {
        return true;
    }
    // SCPI SMU / thermal / DMM commands (Keithley 2400/2450/DMM6500, Keysight U2722A, TEC/chamber)
    let scpi_prefixes = [
        ":SOUR", "SOUR", ":SENS", "SENS", ":OUTP", "OUTP", ":MEAS", "MEAS", ":SYST", "SYST",
        ":TRIG", "TRIG", ":ARM", "ARM", ":ROUT", "ROUT", ":DISP", "DISP", ":STAT", "STAT", ":TRAC",
        "TRAC", ":FORM", "FORM", ":VOLT", "VOLT", ":CURR", "CURR", ":CONF", "CONF", ":INIT",
        "INIT", ":FETC", "FETC", ":READ", "READ", ":ABOR", "ABOR", ":TEC", "TEC:", "PID:", "TEMP:",
        "UNIT:", "RAMP:", "LIMIT:", "FAN:", "CH1:", "CH2:", "DATA?",
    ];
    if scpi_prefixes.iter().any(|p| base.starts_with(p)) {
        return true;
    }
    // HP 4142B native commands
    if matches!(
        base,
        "DV" | "DI"
            | "WV"
            | "WSV"
            | "WI"
            | "WSI"
            | "CN"
            | "CL"
            | "DZ"
            | "MM"
            | "FMT"
            | "CMM"
            | "XE"
            | "TI"
            | "TV"
            | "AV"
            | "BDM"
            | "BDT"
            | "BGI"
            | "BGV"
            | "FL"
            | "LOP"
            | "PA"
            | "PT"
            | "PV"
            | "RI"
            | "RV"
            | "SLI"
            | "TM"
            | "WT"
            | "WM"
            | "ERR?"
    ) {
        return true;
    }
    // Keithley 236/237/238 native IEEE-488.1 DDC commands (end with `X`, e.g. `F0,0X`, `V0X`, `B50.0,0,0X`, `Q1,0,500,10,0,0X`)
    // Exclude Keithley 182 calibration/NVM store commands (`L0X`, `L1X`, `V<cal_val>X`).
    if uc == "L0X" || uc == "L1X" {
        return false;
    }
    if uc.ends_with('X') && uc.len() >= 2 {
        let head = uc.as_bytes()[0] as char;
        if head == 'V' {
            return uc == "V0X" || uc == "V1X";
        }
        if head == 'L' {
            return uc.contains(',');
        }
        if matches!(
            head,
            'A' | 'B'
                | 'D'
                | 'F'
                | 'G'
                | 'H'
                | 'I'
                | 'J'
                | 'K'
                | 'M'
                | 'N'
                | 'O'
                | 'P'
                | 'Q'
                | 'R'
                | 'S'
                | 'T'
                | 'U'
                | 'W'
                | 'Y'
                | 'Z'
        ) {
            return true;
        }
    }
    false
}

/// Returns `true` for read-only Keithley 2001/2002 SCPI queries permitted in every mode.
fn is_safe_keithley_dmm_readonly(uc: &str) -> bool {
    matches!(
        uc,
        ":SYST:FRSW?"
            | ":SYST:LFR?"
            | ":SYST:ERR?"
            | ":OUTP?"
            | ":OUTP:STAT?"
            | ":OUTP:ENAB:TRIP?"
            | ":SENS:FUNC?"
            | ":SENS:VOLT:DC:PRE:STAT?"
            | ":CAL:PROT:SWIT?"
            | ":CAL:PROT:LLEV:SWIT?"
            | ":CAL:PROT:DATE?"
            | ":CAL:PROT:NDUE?"
            | ":CAL:PROT:COUN?"
            | ":CAL:PROT:DATA?"
            | ":READ?"
            | ":SENS:DATA:LAT?"
            | ":SENS:DATA:FRES?"
            | ":SENS:VOLT:DC:REF?"
            | ":SENS:VOLT:AC:REF?"
            | ":SENS:CURR:DC:REF?"
            | ":SENS:CURR:AC:REF?"
            | ":SENS:RES:REF?"
            | ":SENS:FRES:REF?"
    )
}

/// Returns `true` for non-destructive Keithley 2001/2002 SCPI measurement configuration commands.
fn is_safe_keithley_dmm_config(uc: &str, base: &str) -> bool {
    if matches!(
        base,
        ":INIT:CONT"
            | ":ABOR"
            | ":DISP:ENAB"
            | ":DISP:WIND1:TEXT:DATA"
            | ":DISP:WIND1:TEXT:STAT"
            | ":DISP:WIND2:TEXT:DATA"
            | ":DISP:WIND2:TEXT:STAT"
            | ":SYST:AZER:TYPE"
            | ":SYST:AZER:STAT"
            | ":SYST:LSYN:STAT"
            | ":SYST:PRES"
            | ":FORM:ELEM"
            | ":SENS:FUNC"
    ) {
        return true;
    }
    if let Some(rest) = base.strip_prefix(":SENS:") {
        let valid_prefix = rest.starts_with("VOLT:DC:")
            || rest.starts_with("VOLT:AC:")
            || rest.starts_with("CURR:DC:")
            || rest.starts_with("CURR:AC:")
            || rest.starts_with("RES:")
            || rest.starts_with("FRES:")
            || rest.starts_with("FREQ:")
            || rest.starts_with("TEMP:");
        if valid_prefix
            && (rest.contains(":RANG")
                || rest.contains(":NPLC")
                || rest.contains(":DIG")
                || rest.contains(":AVER")
                || rest.contains(":OCOM")
                || rest.contains(":DET:FUNC")
                || rest.contains(":DET:BAND")
                || rest.contains(":PRE:STAT")
                || rest.contains(":PRE:FILT")
                || rest.contains(":REF:ACQ")
                || rest.contains(":REF:STAT"))
        {
            return !uc.contains(":CAL:");
        }
    }
    false
}

/// Returns `true` for Keithley 2001 / Model 1801 adjustment commands allowed only in
/// `WriteGateMode::CalibrationUnlocked`.
fn is_keithley_dmm_cal_unlocked(_uc: &str, base: &str) -> bool {
    matches!(
        base,
        ":CAL:PROT:PRE:ZERO"
            | ":CAL:PROT:PRE:V20U"
            | ":CAL:PROT:PRE:V200U"
            | ":CAL:PROT:PRE:V2M"
            | ":CAL:PROT:SAVE"
            | ":CAL:PROT:LOCK"
            | ":CAL:UNPR:ACC"
    )
}

/// Returns `true` for read-only HP / Agilent 34420A SCPI queries permitted in every mode.
fn is_safe_hp34420a_readonly(uc: &str) -> bool {
    matches!(
        uc,
        "SYST:ERR?"
            | "SYST:VERS?"
            | "ROUT:TERM?"
            | "CAL:SEC:STAT?"
            | "CAL:COUN?"
            | "CAL:STR?"
            | "CALC:NULL:OFFS?"
            | "READ?"
            | "FETC?"
    )
}

/// Returns `true` for non-destructive HP / Agilent 34420A SCPI measurement configuration commands.
fn is_safe_hp34420a_config(uc: &str, base: &str) -> bool {
    matches!(
        base,
        "CONF:VOLT:DC"
            | ":CONF:VOLT:DC"
            | "CONF:VOLT:DC:RAT"
            | "CONF:VOLT:DC:DIFF"
            | "CONF:RES"
            | "CONF:FRES"
            | "ROUT:TERM"
            | "SENS:VOLT:DC:NPLC"
            | "SENS:RES:NPLC"
            | "SENS:FRES:NPLC"
            | "SENS:ZERO:AUTO"
            | "SENS:FRES:OCOM"
            | "SENS:FRES:OCOMP"
            | "SENS:FRES:POW:LIM:STAT"
            | "SENS:FRES:VLIM:STAT"
            | "SENS:FRES:VLIM:VAL"
            | "INP:FILT:STAT"
            | "INP:FILT:TYPE"
            | "INP:FILT:DIG:RESP"
            | "CALC:FUNC"
            | "CALC:NULL:OFFS"
            | "CALC:STAT"
            | "DISP"
            | "DISP:TEXT"
            | "DISP:TEXT:CLE"
    ) && !uc.contains("CAL:")
}

/// Returns `true` for non-destructive Siglent SDM3065X SCPI measurement configuration commands.
fn is_safe_siglent_sdm3065x_config(uc: &str, base: &str) -> bool {
    matches!(
        base,
        "CONF:VOLT:DC"
            | "CONF:VOLT:AC"
            | "CONF:CURR:DC"
            | "CONF:CURR:AC"
            | "CONF:RES"
            | "CONF:FRES"
            | "CONF:CAP"
            | "CONF:FREQ"
            | "CONF:PER"
            | "CONF:CONT"
            | "CONF:DIOD"
            | "CONF:TEMP"
            | "VOLT:DC:NPLC"
            | "CURR:DC:NPLC"
            | "RES:NPLC"
            | "FRES:NPLC"
            | "ZERO:AUTO"
            | "VOLT:DC:IMP"
            | "TRIG:SOUR"
            | "SAMP:COUN"
            | "ABOR"
            | "DISP"
            | "SYST:LOC"
    ) && !uc.contains("CAL:")
}

/// Returns `true` for HP / Agilent 34420A adjustment commands allowed ONLY in
/// `WriteGateMode::CalibrationUnlocked`.
fn is_hp34420a_cal_unlocked(_uc: &str, base: &str) -> bool {
    matches!(
        base,
        "CAL:SEC:STAT" | "CAL:OUTP" | "CAL:VAL" | "CAL:STR" | ":CAL?"
    )
}

/// Returns `true` for read-only Keithley Model 182 IEEE-488.1 DDC queries permitted in every mode.
fn is_safe_keithley182_readonly(uc: &str) -> bool {
    matches!(uc, "U0X" | "U1X" | "U2X" | "U11X" | "U14X" | "X")
}

/// Returns `true` for non-destructive Keithley Model 182 DDC measurement configuration commands.
/// Explicitly rejects calibration/adjustment tokens (`V`, `C`, `L`).
fn is_safe_keithley182_config(uc: &str) -> bool {
    if !uc.ends_with('X') || uc.len() < 2 {
        return false;
    }
    if uc.starts_with("A1,'") && uc.ends_with("'X") {
        return true;
    }
    if uc == "A0X" {
        return true;
    }
    // Reject any adjustment / NVRAM mutation letters (`V`, `C`, `L`) in non-calibration modes.
    let body = &uc[..uc.len() - 1];
    if body.contains('V') || body.contains('C') || body.contains('L') {
        return false;
    }
    body.chars().all(|c| {
        matches!(
            c,
            'B' | 'F' | 'G' | 'J' | 'O' | 'P' | 'R' | 'S' | 'T' | 'Z' | '0'..='9'
        )
    })
}

/// Returns `true` for Keithley Model 182 adjustment commands (`V<val>X`, `C1...X`, `L1X`)
/// allowed ONLY in `WriteGateMode::CalibrationUnlocked`.
fn is_keithley182_cal_unlocked(uc: &str) -> bool {
    if !uc.ends_with('X') || uc.len() < 2 {
        return false;
    }
    let body = &uc[..uc.len() - 1];
    if uc == "L0X" || uc == "L1X" {
        return true;
    }
    (body.contains('V') || body.starts_with("C1") || body.starts_with("C2"))
        && body
            .chars()
            .all(|c| matches!(c, 'C' | 'R' | 'V' | 'E' | '+' | '-' | '.' | '0'..='9'))
}

/// Returns `true` for read-only Keithley Model 2182 / 2182A SCPI queries permitted in every mode.
fn is_safe_keithley2182_readonly(uc: &str) -> bool {
    matches!(
        uc,
        ":SENS:CHAN?"
            | ":SENS:VOLT:NPLC?"
            | ":SENS:VOLT:DIG?"
            | ":SENS:VOLT:CHAN1:RANG?"
            | ":SENS:VOLT:CHAN2:RANG?"
            | ":SENS:VOLT:CHAN1:REF?"
            | ":SENS:VOLT:CHAN2:REF?"
            | ":SYST:FAZ:STAT?"
            | ":SYST:AZER:STAT?"
            | ":SYST:LSYN:STAT?"
            | ":CAL:PROT:COUNT?"
            | ":CAL:PROT:DATE?"
            | ":CAL:PROT:NDUE?"
            | ":CAL:PROT:SWIT?"
            | ":CAL:PROT:DATA?"
            | ":FETC?"
    )
}

/// Returns `true` for non-destructive Keithley Model 2182 / 2182A SCPI measurement configuration
/// commands. Explicitly rejects any `:CAL:` adjustment command.
fn is_safe_keithley2182_config(uc: &str, base: &str) -> bool {
    if uc.contains(":CAL:") {
        return false;
    }
    matches!(
        base,
        ":SENS:CHAN"
            | ":SENS:VOLT:NPLC"
            | ":SENS:VOLT:DIG"
            | ":SENS:VOLT:CHAN1:RANG"
            | ":SENS:VOLT:CHAN2:RANG"
            | ":SENS:VOLT:CHAN1:RANG:AUTO"
            | ":SENS:VOLT:CHAN2:RANG:AUTO"
            | ":SENS:VOLT:CHAN1:LPAS"
            | ":SENS:VOLT:CHAN2:LPAS"
            | ":SENS:VOLT:CHAN1:DFIL:STAT"
            | ":SENS:VOLT:CHAN2:DFIL:STAT"
            | ":SENS:VOLT:CHAN1:DFIL:COUN"
            | ":SENS:VOLT:CHAN2:DFIL:COUN"
            | ":SENS:VOLT:CHAN1:DFIL:TCON"
            | ":SENS:VOLT:CHAN2:DFIL:TCON"
            | ":SENS:VOLT:CHAN1:DFIL:WIND"
            | ":SENS:VOLT:CHAN2:DFIL:WIND"
            | ":SENS:VOLT:CHAN1:REF"
            | ":SENS:VOLT:CHAN2:REF"
            | ":SENS:VOLT:CHAN1:REF:ACQ"
            | ":SENS:VOLT:CHAN2:REF:ACQ"
            | ":SENS:VOLT:CHAN1:REF:STAT"
            | ":SENS:VOLT:CHAN2:REF:STAT"
            | ":SENS:VOLT:DC:RAT"
            | ":SENS:VOLT:DELT"
            | ":SENS:VOLT:CHAN1:MEAS:RAT"
            | ":SENS:VOLT:CHAN1:MEAS:DELT"
            | ":SYST:FAZ:STAT"
            | ":SYST:BEEP"
    )
}

/// Returns `true` for Keithley Model 2182 / 2182A adjustment commands allowed ONLY in
/// `WriteGateMode::CalibrationUnlocked`.
fn is_keithley2182_cal_unlocked(_uc: &str, base: &str) -> bool {
    matches!(
        base,
        ":CAL:PROT:CODE"
            | ":CAL:PROT:INIT"
            | ":CAL:PROT:DC:STEP1"
            | ":CAL:PROT:DC:STEP2"
            | ":CAL:PROT:DC:STEP3"
            | ":CAL:PROT:DC:STEP4"
            | ":CAL:PROT:PCAL:STEP0"
            | ":CAL:PROT:PCAL:STEP1"
            | ":CAL:PROT:PCAL:STEP2"
            | ":CAL:PROT:DATE"
            | ":CAL:PROT:NDUE"
            | ":CAL:PROT:SAVE"
            | ":CAL:PROT:LOCK"
    )
}

/// Checks whether `sub` is a strictly sanitized, non-disruptive front-panel display label
/// command (`DISP MSG,'<1..=16 ASCII>'` on HP 3458A or `:DISP:WIND1:TEXT:DATA '<1..=20 ASCII>'`
/// on Keithley SCPI instruments). Rejects quotes, semicolons, control characters, and empty text.
fn is_safe_readonly_display_text(sub: &str) -> bool {
    let trimmed = sub.trim();
    let up = trimmed.to_ascii_uppercase();
    let (inner, max_len) = if let Some(rest) = up.strip_prefix("DISP MSG,'") {
        let Some(_) = rest.strip_suffix('\'') else {
            return false;
        };
        let raw_inner = &trimmed[10..trimmed.len() - 1];
        (raw_inner, 16usize)
    } else if let Some(rest) = up.strip_prefix(":DISP:WIND1:TEXT:DATA '") {
        let Some(_) = rest.strip_suffix('\'') else {
            return false;
        };
        let raw_inner = &trimmed[23..trimmed.len() - 1];
        (raw_inner, 20usize)
    } else {
        return false;
    };
    !inner.is_empty()
        && inner.len() <= max_len
        && inner
            .chars()
            .all(|c| c.is_ascii() && !c.is_ascii_control() && c != '\'' && c != '"' && c != ';')
}

/// Returns `true` for unconditional SMU safe-state output-disable / abort commands across
/// Keithley 2400 (SCPI), HP 4142B (native), Keithley 2602/2635A (TSP Lua), and Keysight U2722A.
fn is_smu_emergency_off(uc: &str) -> bool {
    let trimmed = uc.trim();
    matches!(
        trimmed,
        ":OUTP OFF"
            | "OUTP OFF"
            | ":OUTP:STAT OFF"
            | "OUTP:STAT OFF"
            | ":OUTP 0"
            | "OUTP 0"
            | ":ABOR"
            | "ABOR"
            | "CL"
            | "DZ"
            | "SMUA.SOURCE.OUTPUT = SMUA.OUTPUT_OFF"
            | "SMUB.SOURCE.OUTPUT = SMUB.OUTPUT_OFF"
            | "SMUA.SOURCE.OUTPUT=SMUA.OUTPUT_OFF"
            | "SMUB.SOURCE.OUTPUT=SMUB.OUTPUT_OFF"
            | "SMUA.SOURCE.OUTPUT = 0"
            | "SMUB.SOURCE.OUTPUT = 0"
            | "SMUA.SOURCE.OUTPUT=0"
            | "SMUB.SOURCE.OUTPUT=0"
            | "SMU.SOURCE.OUTPUT = SMU.OFF"
            | "SMU.SOURCE.OUTPUT=SMU.OFF"
            | "SMU.SOURCE.OUTPUT = 0"
            | "SMU.SOURCE.OUTPUT=0"
            | "SMUA.ABORT()"
            | "SMUB.ABORT()"
            | "N0X"
            | "N0"
            | "TEC:OUT 0"
            | "TEC:OUT OFF"
            | ":SOUR:VOLT:STAT OFF"
            | "SOUR:VOLT:STAT OFF"
            | ":SOUR:VOLT:STAT 0"
            | "SOUR:VOLT:STAT 0"
            | ":SYST:ZCH ON"
            | "SYST:ZCH ON"
            | ":SYST:ZCH 1"
            | "SYST:ZCH 1"
            | ":SOUR:VOLT 0"
            | "SOUR:VOLT 0"
    ) || trimmed.starts_with("OUTP OFF,")
        || trimmed.starts_with(":OUTP OFF,")
        || trimmed.starts_with("CL ")
        || trimmed.starts_with("DZ ")
}

/// Detects SMU voltage force / sweep / compliance-level commands that exceed ±42 V magnitude
/// across Keithley 2400 (`:SOUR:VOLT:LEV`), HP 4142B (`DV ch,rng,val`, `WV ch,mode,rng,start,stop,...`),
/// Keithley 2602/2635A (`smua.source.levelv = val`), and Keysight U2722A (`SOUR:VOLT val`).
fn smu_commands_high_voltage(uc: &str, tokens: &[&str], raw_tokens: &[&str]) -> bool {
    let base = tokens.first().copied().unwrap_or("");
    // SCPI voltage source and voltage compliance commands (`:SOUR:VOLT:LEV 150`, `SOUR:VOLT 150`,
    // `:SOUR:VOLT:STOP 200`, `:SENS:VOLT:PROT 150`, `:SOUR:CURR:VLIM 150`, etc.)
    if base.starts_with(":SOUR:VOLT")
        || base.starts_with("SOUR:VOLT")
        || base.starts_with(":SOUR1:VOLT")
        || base.starts_with("SOUR1:VOLT")
        || base.starts_with(":SENS:VOLT:PROT")
        || base.starts_with("SENS:VOLT:PROT")
        || base.starts_with(":SENS1:VOLT:PROT")
        || base.starts_with("SENS1:VOLT:PROT")
        || base.starts_with(":VOLT:PROT")
        || base.starts_with("VOLT:PROT")
        || base.starts_with(":SOUR:CURR:VLIM")
        || base.starts_with("SOUR:CURR:VLIM")
        || base.starts_with(":SOUR1:CURR:VLIM")
        || base.starts_with("SOUR1:CURR:VLIM")
    {
        let mut idx = 1usize;
        while idx < raw_tokens.len() {
            let tok = raw_tokens[idx];
            if let Some((num, unit)) = split_glued_number_unit(tok) {
                if let Some(ParsedQty::Volts(v)) = parse_unit_scale(num, unit) {
                    if !v.is_finite() || v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                        return true;
                    }
                }
                idx += 1;
            } else if let Ok(v) = tok.parse::<f64>() {
                if let Some(&next_u) = raw_tokens.get(idx + 1) {
                    if let Some(ParsedQty::Volts(volts)) = parse_unit_scale(v, next_u) {
                        if !volts.is_finite() || volts.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                            return true;
                        }
                        idx += 2;
                        continue;
                    }
                }
                if v.is_finite() && v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                    return true;
                }
                idx += 1;
            } else {
                idx += 1;
            }
        }
    }
    // HP 4142B `DV ch,range,voltage[,icomp]` and `WV ch,mode,range,start,stop,steps[,icomp]`
    if base == "DV" {
        if let Some(v) = tokens.get(3).and_then(|t| t.parse::<f64>().ok()) {
            if v.is_finite() && v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                return true;
            }
        }
    }
    if base == "WV" || base == "WSV" {
        for idx in [4usize, 5usize] {
            if let Some(v) = tokens.get(idx).and_then(|t| t.parse::<f64>().ok()) {
                if v.is_finite() && v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                    return true;
                }
            }
        }
    }
    // Keithley 26xx TSP Lua `smua.source.levelv = 150` / `smua.source.rangev = 200` / `smua.source.limitv = 150`
    // and Keithley 2450/2460/2470 TSP Lua `smu.source.level = 150` / `smu.source.range = 200` / `smu.source.vlimit.level = 150`
    if uc.contains(".SOURCE.LEVELV")
        || uc.contains(".SOURCE.RANGEV")
        || uc.contains(".SOURCE.LIMITV")
        || uc.starts_with("SMU.SOURCE.LEVEL")
        || uc.starts_with("SMU.SOURCE.RANGE")
        || uc.starts_with("SMU.SOURCE.VLIMIT")
    {
        if let Some((_, rhs)) = uc.split_once('=') {
            if let Ok(v) = rhs.trim().parse::<f64>() {
                if v.is_finite() && v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                    return true;
                }
            }
        }
    }
    // Keithley 236/237/238 native IEEE-488.1 DDC high-voltage commands:
    // - `V1X` / `V1`: explicitly enables the 1100 V range
    // - `B<level>,<range>,<delay>X`, `A<level>,...X`, `L<level>,<range>X`, `Q<n>,<start>,<stop>,...X`
    let stripped = uc.trim_end_matches('X');
    if stripped == "V1" {
        return true;
    }
    if let Some(rest) = stripped
        .strip_prefix('B')
        .or_else(|| stripped.strip_prefix('A'))
        .or_else(|| stripped.strip_prefix('L'))
    {
        if let Some(first) = rest.split(',').next() {
            if let Ok(v) = first.trim().parse::<f64>() {
                if v.is_finite() && v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                    return true;
                }
            }
        }
    }
    if let Some(rest) = stripped.strip_prefix('Q') {
        let mut parts = rest.split(',');
        let _mode = parts.next();
        for tok in parts.take(2) {
            if let Ok(v) = tok.trim().parse::<f64>() {
                if v.is_finite() && v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                    return true;
                }
            }
        }
    }
    false
}

/// Detects whether an `OUT` or `CAL_RNG` command programs > ±42 V magnitude across all
/// voltage units (case-sensitive SI prefixes: `mV` = 1e-3 V, `MV` = 1e6 V, `uV` = 1e-6 V,
/// `nV` = 1e-9 V, `kV` = 1e3 V, `GV` = 1e9 V, `V` = 1 V, glued or spaced, positive or negative,
/// unitless `OUT 1000` / `OUT 1000, 0 HZ`, or `DC220V` / `DC1100V` / `AC220V` / `AC1100V` / `750V`
/// range tokens).
fn commands_high_voltage(uc: &str, raw_tokens: &[&str]) -> bool {
    let base = raw_tokens
        .first()
        .map(|t| t.to_ascii_uppercase())
        .unwrap_or_default();
    if base == "SOUT" {
        if let Some(val_tok) = raw_tokens.get(1) {
            if let Ok(v) = val_tok.parse::<f64>() {
                return !v.is_finite() || v.abs() > HV_PROTECTION_THRESHOLD_VOLTS;
            }
            return true;
        }
        return false;
    }
    if base != "OUT" && base != "CAL_RNG" {
        return false;
    }
    if uc.contains("220V") || uc.contains("1100V") || uc.contains("750V") {
        return true;
    }
    let mut idx = 1usize;
    while idx < raw_tokens.len() {
        let tok = raw_tokens[idx];
        if let Some((num, unit)) = split_glued_number_unit(tok) {
            if let Some(ParsedQty::Volts(v)) = parse_unit_scale(num, unit) {
                if !v.is_finite() || v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                    return true;
                }
            }
            idx += 1;
        } else if let Ok(num) = tok.parse::<f64>() {
            if let Some(&next_u) = raw_tokens.get(idx + 1) {
                if let Some(q) = parse_unit_scale(num, next_u) {
                    if let ParsedQty::Volts(v) = q {
                        if !v.is_finite() || v.abs() > HV_PROTECTION_THRESHOLD_VOLTS {
                            return true;
                        }
                    }
                    idx += 2;
                    continue;
                }
            }
            // Unitless primary `OUT <val>` (e.g. `OUT 1000` or `OUT 1000, 0 HZ`) defaults to
            // the calibrator's active unit (which may be Volts), so > 42 must be gated.
            if base == "OUT"
                && idx == 1
                && (!num.is_finite() || num.abs() > HV_PROTECTION_THRESHOLD_VOLTS)
            {
                return true;
            }
            idx += 1;
        } else {
            idx += 1;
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
/// for passive `OHM100M` characterization). `Fluke5700Driver` and `pandora-core` additionally enforce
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

/// Parses a quantity with a case-sensitive SI engineering prefix:
/// - Lowercase `m` is milli (`1e-3`): `mV`, `mA`, `mOHM`, `mHz`.
/// - Uppercase `M` is Mega (`1e6`): `MV`, `MA`, `MOHM`, `MHZ` (never silently treated as milli).
/// - `n` = nano (`1e-9`), `u`/`µ`/`μ` = micro (`1e-6`), `k`/`K` = kilo (`1e3`), `G` = giga (`1e9`).
fn parse_unit_scale(num: f64, unit: &str) -> Option<ParsedQty> {
    match unit {
        // Volts
        "nV" | "nv" | "NV" => Some(ParsedQty::Volts(num * 1e-9)),
        "uV" | "uv" | "UV" | "µV" | "μV" => Some(ParsedQty::Volts(num * 1e-6)),
        "mV" | "mv" => Some(ParsedQty::Volts(num * 1e-3)),
        "V" | "v" => Some(ParsedQty::Volts(num)),
        "kV" | "kv" | "KV" => Some(ParsedQty::Volts(num * 1e3)),
        "MV" | "MAV" | "MaV" | "mav" => Some(ParsedQty::Volts(num * 1e6)),
        "GV" | "gv" => Some(ParsedQty::Volts(num * 1e9)),
        // Amps
        "nA" | "na" | "NA" => Some(ParsedQty::Amps(num * 1e-9)),
        "uA" | "ua" | "UA" | "µA" | "μA" => Some(ParsedQty::Amps(num * 1e-6)),
        "mA" | "ma" => Some(ParsedQty::Amps(num * 1e-3)),
        "A" | "a" => Some(ParsedQty::Amps(num)),
        "kA" | "ka" | "KA" => Some(ParsedQty::Amps(num * 1e3)),
        "MA" | "MAA" | "MaA" | "maa" => Some(ParsedQty::Amps(num * 1e6)),
        // Ohms
        "uOHM" | "uohm" | "UOHM" | "µOHM" | "μOHM" => Some(ParsedQty::Ohms(num * 1e-6)),
        "mOHM" | "mohm" | "MMOHM" | "MILLIOHM" | "milliohm" => Some(ParsedQty::Ohms(num * 1e-3)),
        "OHM" | "Ohm" | "ohm" | "OHMS" | "ohms" => Some(ParsedQty::Ohms(num)),
        "kOHM" | "kOhm" | "kohm" | "KOHM" => Some(ParsedQty::Ohms(num * 1e3)),
        "MOHM" | "MOhm" | "MAOHM" | "maohm" => Some(ParsedQty::Ohms(num * 1e6)),
        "GOHM" | "GOhm" | "gohm" | "KMOHM" | "kmohm" => Some(ParsedQty::Ohms(num * 1e9)),
        // Frequency (Hz)
        "mHZ" | "mHz" | "mhz" => Some(ParsedQty::Hz(num * 1e-3)),
        "HZ" | "Hz" | "hz" => Some(ParsedQty::Hz(num)),
        "kHZ" | "kHz" | "khz" | "KHZ" => Some(ParsedQty::Hz(num * 1e3)),
        "MHZ" | "MHz" | "MAHZ" | "mahz" => Some(ParsedQty::Hz(num * 1e6)),
        "GHZ" | "GHz" | "ghz" => Some(ParsedQty::Hz(num * 1e9)),
        // Power (dBm — prohibited on 3458A bench)
        "DBM" | "dBm" | "dbm" | "MDBM" | "mDBM" | "mdbm" | "UDBM" | "uDBM" | "udbm" => {
            Some(ParsedQty::Dbm)
        }
        _ => None,
    }
}

fn split_glued_number_unit(tok: &str) -> Option<(f64, &str)> {
    // Find longest trailing alphabetic suffix (`kOHM`, `mV`, `MV`, `µV`, `HZ`, etc.) that is NOT
    // scientific notation `E` followed by digits/sign.
    let mut split_at = tok.len();
    for (idx, ch) in tok.char_indices().rev() {
        if ch.is_alphabetic() {
            split_at = idx;
        } else {
            break;
        }
    }
    if split_at == 0 || split_at == tok.len() {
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
    raw_tokens: &[&str],
    full_cmd: &str,
    mode: WriteGateMode,
) -> Result<(), TransportError> {
    if matches!(
        mode,
        WriteGateMode::ReadOnly
            | WriteGateMode::Meter3458AArtifactCalUnlocked
            | WriteGateMode::MeterDatron1281CalUnlocked
            | WriteGateMode::Meter3458ACalRamWriteUnlocked
    ) {
        return Ok(());
    }
    let is_ext_std = matches!(mode, WriteGateMode::ExtendedStandardOutput { .. });
    let max_amps = if is_ext_std {
        11.0
    } else {
        FLUKE_MAINFRAME_MAX_AMPS
    };

    let base = tokens.first().copied().unwrap_or("");
    let refuse = |reason: String| -> Result<(), TransportError> {
        Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason,
        })
    };

    match base {
        "DIAG" => {
            let is_console = matches!(mode, WriteGateMode::InteractiveConsole { .. });
            let ok = if is_console && tokens.len() == 1 {
                true
            } else {
                tokens.len() == 2
                    && matches!(
                        tokens[1],
                        "ALL" | "D5700" | "DV5725" | "DI5725" | "CONT" | "ABORT"
                    )
            };
            if !ok {
                return refuse(
                    "`DIAG` requires one of `ALL`, `D5700`, `DV5725`, `DI5725`, `CONT`, or `ABORT`"
                        .into(),
                );
            }
        }
        "DIAGFLT" => {
            if tokens.len() != 2 || !matches!(tokens[1], "HALT" | "ABORT" | "CONT") {
                return refuse("`DIAGFLT` requires one of `HALT`, `ABORT`, or `CONT`".into());
            }
        }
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
        "LIMIT" => {
            let mut num_limits = 0;
            let mut idx = 1usize;
            while idx < raw_tokens.len() {
                let tok = raw_tokens[idx];
                if let Some((num, u)) = split_glued_number_unit(tok) {
                    if !num.is_finite() {
                        return refuse("`LIMIT` value must be finite".into());
                    }
                    match parse_unit_scale(num, u) {
                        Some(ParsedQty::Volts(v)) if v.abs() > 1100.0 => {
                            return refuse(format!(
                                "LIMIT `{tok}` ({v} V) exceeds absolute hardware boundaries"
                            ));
                        }
                        Some(ParsedQty::Amps(a)) if a.abs() > 11.0 => {
                            return refuse(format!(
                                "LIMIT `{tok}` ({a} A) exceeds absolute hardware boundaries"
                            ));
                        }
                        Some(ParsedQty::Volts(_) | ParsedQty::Amps(_)) => {
                            num_limits += 1;
                        }
                        _ => {
                            return refuse(format!("Unrecognized `LIMIT` unit in `{tok}`"));
                        }
                    }
                    idx += 1;
                } else if let Ok(v) = tok.parse::<f64>() {
                    if !v.is_finite() {
                        return refuse("`LIMIT` value must be finite".into());
                    }
                    if let Some(&next_u) = raw_tokens.get(idx + 1) {
                        if let Some(q) = parse_unit_scale(v, next_u) {
                            match q {
                                ParsedQty::Volts(volts) if volts.abs() > 1100.0 => {
                                    return refuse(format!(
                                        "LIMIT `{v} {next_u}` ({volts} V) exceeds absolute hardware boundaries"
                                    ));
                                }
                                ParsedQty::Amps(amps) if amps.abs() > 11.0 => {
                                    return refuse(format!(
                                        "LIMIT `{v} {next_u}` ({amps} A) exceeds absolute hardware boundaries"
                                    ));
                                }
                                ParsedQty::Volts(_) | ParsedQty::Amps(_) => {
                                    num_limits += 1;
                                    idx += 2;
                                    continue;
                                }
                                _ => {
                                    return refuse(format!("Unsupported `LIMIT` unit `{next_u}`"));
                                }
                            }
                        }
                    }
                    if v.abs() > 1100.0 {
                        return refuse(format!("LIMIT `{v}` exceeds absolute hardware boundaries"));
                    }
                    num_limits += 1;
                    idx += 1;
                } else {
                    idx += 1;
                }
            }
            if num_limits > 2 {
                return refuse("Fluke 57xx LIMIT accepts at most 2 parameters per command (LIMIT <pos> V, <neg> V or LIMIT <pos> A, <neg> A)".into());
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
            let Some(val_tok) = raw_tokens.get(2).copied() else {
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
                if let Some(u_tok) = raw_tokens.get(3).copied() {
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
                    let (active_max_dcv, active_max_acv_rms, active_max_acv_pk) =
                        if is_ext_std && arg1.starts_with("DC") {
                            (1100.0, HP3458A_MAX_ACV_RMS_VOLTS, HP3458A_MAX_PEAK_VOLTS)
                        } else {
                            (
                                HP3458A_MAX_DCV_VOLTS,
                                HP3458A_MAX_ACV_RMS_VOLTS,
                                HP3458A_MAX_PEAK_VOLTS,
                            )
                        };
                    if arg1.starts_with("AC") {
                        let v_pk = v_abs * std::f64::consts::SQRT_2;
                        if v_abs > active_max_acv_rms || v_pk > active_max_acv_pk {
                            return refuse(format!(
                                "`CAL_RNG {arg1}` at {v_abs} V RMS ({v_pk:.1} V pk) exceeds HP 3458A {active_max_acv_rms} V RMS / {active_max_acv_pk} V peak input limit"
                            ));
                        }
                    } else if v_abs > active_max_dcv {
                        return refuse(format!(
                            "`CAL_RNG {arg1}` at {v_abs} V DC exceeds HP 3458A ±{active_max_dcv} V maximum rated input"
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
            while idx < raw_tokens.len() {
                let tok = raw_tokens[idx];
                let tok_uc = tokens[idx];
                if matches!(tok_uc, "DBM" | "MDBM" | "UDBM") {
                    return refuse("`DBM` output units are prohibited on 3458A bench".into());
                }
                if let Some((num, u)) = split_glued_number_unit(tok) {
                    if !num.is_finite() {
                        return refuse("`OUT` numeric argument must be finite".into());
                    }
                    match parse_unit_scale(num, u) {
                        Some(ParsedQty::Volts(v)) => {
                            if volts_opt.is_some() {
                                return refuse("Multiple voltage tokens in `OUT` command".into());
                            }
                            volts_opt = Some(v);
                        }
                        Some(ParsedQty::Amps(a)) => {
                            if amps_opt.is_some() {
                                return refuse("Multiple current tokens in `OUT` command".into());
                            }
                            amps_opt = Some(a);
                        }
                        Some(ParsedQty::Ohms(r)) => {
                            if ohms_opt.is_some() {
                                return refuse(
                                    "Multiple resistance tokens in `OUT` command".into(),
                                );
                            }
                            ohms_opt = Some(r);
                        }
                        Some(ParsedQty::Hz(f)) => {
                            if freq_opt.is_some() {
                                return refuse("Multiple frequency tokens in `OUT` command".into());
                            }
                            freq_opt = Some(f);
                        }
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
                    if let Some(&next_u) = raw_tokens.get(idx + 1) {
                        if let Some(q) = parse_unit_scale(num, next_u) {
                            match q {
                                ParsedQty::Volts(v) => {
                                    if volts_opt.is_some() {
                                        return refuse(
                                            "Multiple voltage tokens in `OUT` command".into(),
                                        );
                                    }
                                    volts_opt = Some(v);
                                }
                                ParsedQty::Amps(a) => {
                                    if amps_opt.is_some() {
                                        return refuse(
                                            "Multiple current tokens in `OUT` command".into(),
                                        );
                                    }
                                    amps_opt = Some(a);
                                }
                                ParsedQty::Ohms(r) => {
                                    if ohms_opt.is_some() {
                                        return refuse(
                                            "Multiple resistance tokens in `OUT` command".into(),
                                        );
                                    }
                                    ohms_opt = Some(r);
                                }
                                ParsedQty::Hz(f) => {
                                    if freq_opt.is_some() {
                                        return refuse(
                                            "Multiple frequency tokens in `OUT` command".into(),
                                        );
                                    }
                                    freq_opt = Some(f);
                                }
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
                let f_hz_val = freq_opt.unwrap_or(-1.0); // -1.0 means unspecified

                let (active_max_dcv, active_max_acv_rms, active_max_acv_pk) = if is_ext_std {
                    if f_hz_val > 0.0 {
                        (1200.0, 1200.0, 1200.0 * std::f64::consts::SQRT_2 + 1.0)
                    } else if f_hz_val == 0.0 {
                        (1100.0, HP3458A_MAX_ACV_RMS_VOLTS, HP3458A_MAX_PEAK_VOLTS)
                    } else {
                        (
                            HP3458A_MAX_DCV_VOLTS,
                            HP3458A_MAX_ACV_RMS_VOLTS,
                            HP3458A_MAX_PEAK_VOLTS,
                        )
                    }
                } else {
                    (
                        HP3458A_MAX_DCV_VOLTS,
                        HP3458A_MAX_ACV_RMS_VOLTS,
                        HP3458A_MAX_PEAK_VOLTS,
                    )
                };

                if v_abs > active_max_dcv {
                    return refuse(format!(
                        "Output {v_abs} V exceeds ±{active_max_dcv} V maximum rated input"
                    ));
                }
                // Omitting frequency retains any previously programmed AC frequency on the 5700A/5720A!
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
                    if v_abs > active_max_acv_rms || v_pk > active_max_acv_pk {
                        return refuse(format!(
                            "AC output {v_abs} V RMS ({v_pk:.1} V pk) exceeds {active_max_acv_rms} V RMS / {active_max_acv_pk} V peak input limit"
                        ));
                    }
                    let v_hz = v_abs * f_hz;
                    if !is_ext_std && v_hz > HP3458A_MAX_VOLT_HZ {
                        return refuse(format!(
                            "AC output {v_abs} V @ {f_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {HP3458A_MAX_VOLT_HZ:.1e} V*Hz limit"
                        ));
                    }
                    if !is_ext_std && v_abs > 120.0 && f_hz > HP3458A_HV_AC_MAX_FREQ_HZ {
                        return refuse(format!(
                            "AC output {v_abs} V @ {f_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                        ));
                    }
                }
            }

            if let Some(amps) = amps_opt {
                if amps.abs() > max_amps {
                    return refuse(format!(
                        "Current {} A exceeds {max_amps} A limit",
                        amps.abs()
                    ));
                }
            }
        }
        _ => {}
    }

    Ok(())
}

// ============================================================================
// Datron 4708 / 4808 IEEE-488 ("R2D2") Deterministic Parser & Safety Gate
// ============================================================================

/// Parsed single command code from a Datron 4708 / 4808 IEEE-488 program string.
#[derive(Debug, Clone, PartialEq)]
pub enum DatronR2d2Token {
    /// `B0` / `B1`: External boost / beeper control.
    B(u8),
    /// `K0..K7`: Output terminator format.
    K(u8),
    /// `L0..L3`: Scientific/engineering notation & legend format.
    L(u8),
    /// `Q0..Q2`: SRQ mask selection.
    Q(u8),
    /// `W0` (Cal Disable) / `W1` (Cal Enable).
    W(u8),
    /// `I<up to 16 chars>`: Aide-Memoire non-volatile calibration message (requires trailing `'='`).
    I(String),
    /// `O0` (Output OFF / Standby) / `O1` (Output ON / Operate).
    O(u8),
    /// `G0` (Local Guard) / `G1` (Remote Guard).
    G(u8),
    /// `D0` (3s HV delay active) / `D1` (HV delay override).
    D(u8),
    /// `F0..F5`: Function (`0`=DCV, `1`=ACV, `2`=DCI, `3`=ACI, `4`=Resistance, `5`=Wideband AC).
    F(u8),
    /// `R0..R9`: Range (`0`=Autorange, `1..9`=fixed decade ranges).
    R(u8),
    /// `M[+-]?<float>`: Programmed main output value (or non-nominal `SET` value in Cal mode).
    M(f64),
    /// `A0..A2`: Cardinal point (`0`=Zero, `1`=+Full Range, `2`=-Full Range).
    A(u8),
    /// `S0` (Local Sense 2W) / `S1` (Remote Sense 4W).
    S(u8),
    /// `H<float>`: Programmed AC frequency in Hz.
    H(f64),
    /// `T0..T5`: Spot frequency cancel (`0`) or recall (`1..5`).
    T(u8),
    /// `C0..C8`: Autocalibration NVM / RAM computation triggers (`CAL`, `SET`, `STD`, `±0`, Lin, AC/Freq cal).
    C(u8),
    /// `P0..P2`: Relative specification query (`24h`, `90d`, `1y`).
    P(u8),
    /// `U0..U5`: Lower (`0..2`) / Upper (`3..5`) absolute limit query.
    U(u8),
    /// `V0..V8`: State/output/frequency/status/firmware recall query.
    V(u8),
    /// `X0..X9`: Calibration constant store / Aide-Memoire / store-selection recall query.
    X(u8),
}

/// Returns `true` when `sub` should be evaluated by the Datron 4708/4808 R2D2 gate
/// rather than the Fluke 57xx / HP 3458A HPL verb gate:
/// - Any subcommand ending with `'='` (never valid in Fluke 57xx or 3458A HPL), OR
/// - Any whitespace-free string consisting strictly of valid Datron letter+digit/float tokens
///   (never matching `FUNC`, `OHMF`, `MREAD`, `MATH`, `MEM`, `RESET`, `RANGE`, `OFORMAT`,
///   `OCOMP`, `OPT?`, `OUT`, `OPER`, `CAL`, `ID?`, etc.).
pub fn is_datron_r2d2_candidate(sub: &str) -> bool {
    let s = sub.trim();
    if s.is_empty() {
        return false;
    }
    if s.ends_with('=') {
        return true;
    }
    if s.chars().any(char::is_whitespace) {
        return false;
    }
    parse_datron_r2d2_tokens(s).is_ok()
}

/// Strictly parses a Datron 4708/4808 R2D2 command string into typed tokens.
pub fn parse_datron_r2d2_tokens(raw: &str) -> Result<Vec<DatronR2d2Token>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty Datron R2D2 command".to_string());
    }
    let has_trailing_eq = trimmed.ends_with('=');
    let body = if let Some(stripped) = trimmed.strip_suffix('=') {
        stripped
    } else {
        trimmed
    };
    if body.contains('=') {
        return Err("unexpected `=` before end of Datron R2D2 command".to_string());
    }
    if !has_trailing_eq && body.chars().any(char::is_whitespace) {
        return Err("whitespace in untitled Datron R2D2 string without `=`".to_string());
    }

    let bytes = body.as_bytes();
    let mut idx = 0usize;
    let mut out = Vec::new();

    while idx < bytes.len() {
        if has_trailing_eq && bytes[idx].is_ascii_whitespace() {
            idx += 1;
            continue;
        }
        let code = (bytes[idx] as char).to_ascii_uppercase();
        idx += 1;

        let parse_bounded_digit =
            |idx_ref: &mut usize, max_digit: u8, label: char| -> Result<u8, String> {
                if *idx_ref >= bytes.len() || !bytes[*idx_ref].is_ascii_digit() {
                    return Err(format!("Datron `{label}` missing digit `0..{max_digit}`"));
                }
                let d = bytes[*idx_ref] - b'0';
                *idx_ref += 1;
                if d > max_digit {
                    return Err(format!(
                        "Datron `{label}{d}` out of valid range `{label}0..{label}{max_digit}`"
                    ));
                }
                // Guard against multi-digit suffixes like `F01` or `O00`.
                if *idx_ref < bytes.len()
                    && (bytes[*idx_ref].is_ascii_digit() || bytes[*idx_ref] == b'.')
                {
                    return Err(format!(
                        "Datron `{label}{d}` followed by unexpected numeric character"
                    ));
                }
                Ok(d)
            };

        match code {
            'B' => out.push(DatronR2d2Token::B(parse_bounded_digit(&mut idx, 1, 'B')?)),
            'K' => out.push(DatronR2d2Token::K(parse_bounded_digit(&mut idx, 7, 'K')?)),
            'L' => out.push(DatronR2d2Token::L(parse_bounded_digit(&mut idx, 3, 'L')?)),
            'Q' => out.push(DatronR2d2Token::Q(parse_bounded_digit(&mut idx, 2, 'Q')?)),
            'W' => out.push(DatronR2d2Token::W(parse_bounded_digit(&mut idx, 1, 'W')?)),
            'O' => out.push(DatronR2d2Token::O(parse_bounded_digit(&mut idx, 1, 'O')?)),
            'G' => out.push(DatronR2d2Token::G(parse_bounded_digit(&mut idx, 1, 'G')?)),
            'D' => out.push(DatronR2d2Token::D(parse_bounded_digit(&mut idx, 1, 'D')?)),
            'F' => out.push(DatronR2d2Token::F(parse_bounded_digit(&mut idx, 5, 'F')?)),
            'R' => out.push(DatronR2d2Token::R(parse_bounded_digit(&mut idx, 9, 'R')?)),
            'A' => out.push(DatronR2d2Token::A(parse_bounded_digit(&mut idx, 2, 'A')?)),
            'S' => out.push(DatronR2d2Token::S(parse_bounded_digit(&mut idx, 1, 'S')?)),
            'T' => out.push(DatronR2d2Token::T(parse_bounded_digit(&mut idx, 5, 'T')?)),
            'C' => out.push(DatronR2d2Token::C(parse_bounded_digit(&mut idx, 8, 'C')?)),
            'P' => out.push(DatronR2d2Token::P(parse_bounded_digit(&mut idx, 2, 'P')?)),
            'U' => out.push(DatronR2d2Token::U(parse_bounded_digit(&mut idx, 5, 'U')?)),
            'V' => out.push(DatronR2d2Token::V(parse_bounded_digit(&mut idx, 8, 'V')?)),
            'X' => out.push(DatronR2d2Token::X(parse_bounded_digit(&mut idx, 9, 'X')?)),
            'M' => {
                let val = parse_datron_float(body, &mut idx, 'M')?;
                out.push(DatronR2d2Token::M(val));
            }
            'H' => {
                let freq = parse_datron_float(body, &mut idx, 'H')?;
                if freq < 0.0 {
                    return Err("Datron `H` frequency cannot be negative".to_string());
                }
                out.push(DatronR2d2Token::H(freq));
            }
            'I' => {
                if !has_trailing_eq {
                    return Err("Datron `I<msg>=` requires explicit trailing `=`".to_string());
                }
                let msg = &body[idx..];
                if msg.len() > 16 {
                    return Err(format!(
                        "Datron `I` aide-memoire message length {} exceeds 16 chars",
                        msg.len()
                    ));
                }
                if !msg.bytes().all(|b| (0x20..=0x7E).contains(&b) && b != b';') {
                    return Err("Datron `I` message contains non-printable ASCII".to_string());
                }
                idx = bytes.len();
                out.push(DatronR2d2Token::I(msg.to_string()));
            }
            other => {
                return Err(format!("unrecognized Datron R2D2 code `{other}`"));
            }
        }
    }

    if out.is_empty() {
        return Err("Datron R2D2 command contains no tokens".to_string());
    }
    Ok(out)
}

fn parse_datron_float(body: &str, idx: &mut usize, label: char) -> Result<f64, String> {
    let bytes = body.as_bytes();
    let start = *idx;
    if start >= bytes.len() {
        return Err(format!("Datron `{label}` missing numeric argument"));
    }
    let mut p = start;
    if bytes[p] == b'+' || bytes[p] == b'-' {
        p += 1;
    }
    let mut mantissa_digits = 0usize;
    while p < bytes.len() && bytes[p].is_ascii_digit() {
        mantissa_digits += 1;
        p += 1;
    }
    if p < bytes.len() && bytes[p] == b'.' {
        p += 1;
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            mantissa_digits += 1;
            p += 1;
        }
    }
    if mantissa_digits == 0 {
        return Err(format!("Datron `{label}` missing mantissa digits"));
    }
    if p < bytes.len() && (bytes[p] == b'E' || bytes[p] == b'e') {
        p += 1;
        if p < bytes.len() && (bytes[p] == b'+' || bytes[p] == b'-') {
            p += 1;
        }
        let exp_start = p;
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            p += 1;
        }
        if p == exp_start {
            return Err(format!("Datron `{label}` exponent missing digits"));
        }
    }
    let slice = &body[start..p];
    let val = slice
        .parse::<f64>()
        .map_err(|_| format!("Datron `{label}` invalid float `{slice}`"))?;
    if !val.is_finite() {
        return Err(format!("Datron `{label}` non-finite float `{slice}`"));
    }
    *idx = p;
    Ok(val)
}

/// Per-session shadow state for stateful Datron 4708 / 4808 R2D2 safety enforcement.
///
/// Because R2D2 tokens (`F<n>`, `R<n>`, `M<val>`, `A<n>`, `H<freq>`, `O1`) can be
/// transmitted across separate GPIB writes, evaluating each write in isolation would allow
/// splitting `F0=` and `R8=` / `M1000=` (or `F1R8=` and `A1=`) across writes to bypass the
/// `> 100 V` HV interlock and HP 3458A input limits.
#[derive(Debug, Clone, Default)]
pub struct DatronSessionGateState {
    pub function: Option<u8>,
    pub range: Option<u8>,
    pub amplitude: Option<f64>,
    pub cardinal: Option<u8>,
    pub freq_hz: Option<f64>,
}

impl DatronSessionGateState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Seeds tracked `(function, range)` from a Datron 4708/4808 `V2=` status reply
    /// (packed letter+digit pairs such as `"N0R6F0O0G0S0W0Q2D0L0K0"`), so drivers that
    /// legitimately skip a redundant `FxRx=` when the instrument is already on the target
    /// function/range still have accurate stateful HV/3458A enforcement on subsequent writes.
    pub fn observe_v2_reply(&mut self, reply: &str) {
        let bytes = reply.trim().as_bytes();
        let mut i = 0usize;
        while i + 1 < bytes.len() {
            let c = (bytes[i] as char).to_ascii_uppercase();
            let d_ch = bytes[i + 1];
            if d_ch.is_ascii_digit() {
                let d = d_ch - b'0';
                match c {
                    'F' if d <= 5 => self.function = Some(d),
                    'R' if d <= 9 => self.range = Some(d),
                    _ => {}
                }
                i += 2;
            } else {
                i += 1;
            }
        }
    }
}

/// Validates a potentially multi-write Datron 4708 / 4808 R2D2 command string against the active
/// `WriteGateMode` AND the accumulated per-session R2D2 shadow state.
///
/// Non-Datron subcommands are skipped here (they are still validated by stateless `check_gate`).
/// If any subcommand is refused, `state` is left unchanged.
pub fn check_datron_r2d2_stateful(
    cmd: &str,
    mode: WriteGateMode,
    state: &mut DatronSessionGateState,
) -> Result<(), TransportError> {
    check_datron_r2d2_stateful_with_envelope(cmd, mode, state, None)
}

/// Validates a potentially multi-write Datron 4708 / 4808 R2D2 command string against the active
/// `WriteGateMode`, the accumulated per-session R2D2 shadow state, and an optional downstream
/// [`ProtectionEnvelope`].
///
/// If any subcommand is refused, `state` is left unchanged.
pub fn check_datron_r2d2_stateful_with_envelope(
    cmd: &str,
    mode: WriteGateMode,
    state: &mut DatronSessionGateState,
    envelope: Option<&ProtectionEnvelope>,
) -> Result<(), TransportError> {
    // Independent MIL 6010B bridge sessions (e.g. `M10`, `A10.000000`) and the manual
    // InteractiveConsole are never subject to Datron R2D2 calibrator state tracking.
    if matches!(
        mode,
        WriteGateMode::BridgeMeasurement | WriteGateMode::InteractiveConsole { .. }
    ) {
        return Ok(());
    }
    let mut next = state.clone();
    let mut saw_datron = false;

    for raw_sub in cmd.split(';') {
        let sub = raw_sub.trim();
        if sub.is_empty() || !is_datron_r2d2_candidate(sub) {
            continue;
        }
        saw_datron = true;
        // First run the standard single-command gate check (mode allowlist, syntax, immediate limits).
        check_datron_r2d2_command(sub, cmd, mode)?;

        let make_err = |reason: String| -> TransportError {
            TransportError::GateRefused {
                cmd: cmd.to_string(),
                mode,
                reason,
            }
        };
        let refuse = |reason: String| -> Result<(), TransportError> { Err(make_err(reason)) };

        let tokens = parse_datron_r2d2_tokens(sub).map_err(make_err)?;
        if matches!(tokens.as_slice(), [DatronR2d2Token::O(0)]) {
            next.amplitude = None;
            next.cardinal = None;
            continue;
        }

        let allow_hv_above_42v = match mode {
            WriteGateMode::VerificationOutput { allow_hv_above_42v }
            | WriteGateMode::ExtendedStandardOutput { allow_hv_above_42v }
            | WriteGateMode::CalibrationUnlocked {
                allow_hv_above_42v, ..
            } => allow_hv_above_42v,
            WriteGateMode::InteractiveConsole { .. } => return Ok(()),
            _ => continue,
        };

        let mut has_output_or_range_change = false;
        for tok in &tokens {
            match *tok {
                DatronR2d2Token::F(f) => {
                    if next.function != Some(f) {
                        next.function = Some(f);
                        next.range = None;
                        next.amplitude = None;
                        next.cardinal = None;
                        next.freq_hz = None;
                    }
                    has_output_or_range_change = true;
                }
                DatronR2d2Token::R(r) => {
                    next.range = Some(r);
                    has_output_or_range_change = true;
                }
                DatronR2d2Token::M(v) => {
                    next.amplitude = Some(v);
                    next.cardinal = None;
                    has_output_or_range_change = true;
                }
                DatronR2d2Token::A(a) => {
                    next.cardinal = Some(a);
                    next.amplitude = None;
                    has_output_or_range_change = true;
                }
                DatronR2d2Token::H(h) => {
                    next.freq_hz = Some(h);
                    has_output_or_range_change = true;
                }
                DatronR2d2Token::O(0) => {
                    next.amplitude = None;
                    next.cardinal = None;
                }
                DatronR2d2Token::O(1) => {
                    has_output_or_range_change = true;
                }
                _ => {}
            }
        }

        if has_output_or_range_change {
            let Some(f) = next.function else {
                // Without a known active function `F<n>`, we cannot distinguish Volts (`F0`/`F1`)
                // from Amps (`F2`/`F3`) or Ohms (`F4`); refuse output/magnitude/high-range writes.
                let risky = tokens.iter().any(|t| {
                    matches!(
                        t,
                        DatronR2d2Token::M(_)
                            | DatronR2d2Token::A(_)
                            | DatronR2d2Token::H(_)
                            | DatronR2d2Token::O(1)
                            | DatronR2d2Token::R(8)
                    )
                });
                if risky {
                    return refuse(
                        "Datron output/range command requires an active function (`F0`..`F4`) in session state so HV/3458A safety limits can be verified".into(),
                    );
                }
                continue;
            };

            let mut effective = Vec::with_capacity(5);
            effective.push(DatronR2d2Token::F(f));
            if let Some(r) = next.range {
                effective.push(DatronR2d2Token::R(r));
            }
            if let Some(v) = next.amplitude {
                effective.push(DatronR2d2Token::M(v));
            }
            if let Some(a) = next.cardinal {
                effective.push(DatronR2d2Token::A(a));
            }
            if let Some(h) = next.freq_hz {
                effective.push(DatronR2d2Token::H(h));
            }
            if tokens.contains(&DatronR2d2Token::O(0)) {
                effective.push(DatronR2d2Token::O(0));
            }
            if tokens.contains(&DatronR2d2Token::O(1)) {
                effective.push(DatronR2d2Token::O(1));
            }
            enforce_datron_hv_and_3458a_limits(&effective, allow_hv_above_42v, mode, &refuse)?;
            if let Some(env) = envelope {
                env.check_datron_r2d2_tokens(&effective, cmd, mode)?;
            }
        }
    }

    if saw_datron {
        *state = next;
    }
    Ok(())
}

/// Validates a Datron 4708 / 4808 R2D2 command string against the active `WriteGateMode`,
/// high-voltage interlock (`allow_hv_above_42v`), and HP 3458A input limits.
pub fn check_datron_r2d2_command(
    sub: &str,
    full_cmd: &str,
    mode: WriteGateMode,
) -> Result<(), TransportError> {
    if matches!(mode, WriteGateMode::InteractiveConsole { .. }) {
        return Ok(());
    }
    let make_err = |reason: String| -> TransportError {
        TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason,
        }
    };
    let refuse = |reason: String| -> Result<(), TransportError> { Err(make_err(reason)) };

    let tokens = parse_datron_r2d2_tokens(sub).map_err(make_err)?;

    // Emergency Output OFF / Standby (`O0=` or `O0`) is unconditionally allowed in ALL gate modes.
    if matches!(tokens.as_slice(), [DatronR2d2Token::O(0)]) {
        return Ok(());
    }

    match mode {
        WriteGateMode::Meter3458AArtifactCalUnlocked
        | WriteGateMode::MeterDatron1281CalUnlocked
        | WriteGateMode::Meter3458ACalRamWriteUnlocked => {
            return refuse(
                "Datron R2D2 commands (other than emergency `O0=`) are blocked during DMM calibration adjustment"
                    .into(),
            );
        }
        WriteGateMode::ReadOnly => {
            for tok in &tokens {
                let ok = matches!(
                    tok,
                    DatronR2d2Token::O(0)
                        | DatronR2d2Token::K(_)
                        | DatronR2d2Token::L(_)
                        | DatronR2d2Token::Q(_)
                        | DatronR2d2Token::P(_)
                        | DatronR2d2Token::U(_)
                        | DatronR2d2Token::V(_)
                        | DatronR2d2Token::X(_)
                );
                if !ok {
                    return refuse(format!(
                        "Datron token `{tok:?}` is blocked in ReadOnly mode"
                    ));
                }
            }
            return Ok(());
        }
        WriteGateMode::VerificationOutput { allow_hv_above_42v }
        | WriteGateMode::ExtendedStandardOutput { allow_hv_above_42v } => {
            for tok in &tokens {
                if matches!(
                    tok,
                    DatronR2d2Token::W(1) | DatronR2d2Token::C(_) | DatronR2d2Token::I(_)
                ) {
                    return refuse(format!(
                        "Datron calibration write/trigger `{tok:?}` is blocked in {mode:?}"
                    ));
                }
            }
            enforce_datron_hv_and_3458a_limits(&tokens, allow_hv_above_42v, mode, &refuse)?;
        }
        WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v, ..
        } => {
            enforce_datron_hv_and_3458a_limits(&tokens, allow_hv_above_42v, mode, &refuse)?;
        }
        WriteGateMode::InteractiveConsole { .. } => {
            return Ok(());
        }
        WriteGateMode::BridgeMeasurement => {
            return refuse("Datron R2D2 commands are blocked in BridgeMeasurement mode".into());
        }
    }

    Ok(())
}

/// Validates independent low-voltage DCC resistance bridge commands (MIL 6010B IEEE-488 dialect).
///
/// Bridge sessions are independent of calibrator high-voltage and reference DMM interlocks, so
/// bridge commands such as `M64` (measurement count) or `A1.000000` (Rs value) are validated
/// strictly against the bridge command set without invoking Datron R2D2 calibrator rules.
fn check_bridge_measurement_command(
    sub: &str,
    full_cmd: &str,
    mode: WriteGateMode,
) -> Result<(), TransportError> {
    let refuse = |reason: String| {
        Err(TransportError::GateRefused {
            cmd: full_cmd.to_string(),
            mode,
            reason,
        })
    };
    let s = sub.trim();
    if s.is_empty() {
        return Ok(());
    }
    if s.chars().any(char::is_whitespace) || s.ends_with('=') {
        return refuse(format!(
            "`{s}` is not a valid MIL 6010B bridge command in BridgeMeasurement mode"
        ));
    }
    let bytes = s.as_bytes();
    let head = (bytes[0] as char).to_ascii_uppercase();
    let rest = &s[1..];
    if rest.is_empty() {
        // Single-character MIL 6010B control / query commands:
        // Q (Query), S (Standby), L (Local), R (Remote), K (Local Lockout), U (Local Unlock),
        // H (Bridge Alone), E (Extender 6011), W (Stop Waiting), V (1/10 rough current),
        // Z (Ix * sqrt(2)), X (Ix / sqrt(2)), O (OK to instruction report).
        if matches!(
            head,
            'Q' | 'S' | 'L' | 'R' | 'K' | 'U' | 'H' | 'E' | 'W' | 'V' | 'Z' | 'X' | 'O'
        ) {
            return Ok(());
        }
        return refuse(format!(
            "Single-character command `{s}` is not permitted in BridgeMeasurement mode"
        ));
    }
    match head {
        // Floating-point parameters: I<mA> (test current), A<Rs>, B<Rx>
        'I' | 'A' | 'B' => {
            let val = rest
                .parse::<f64>()
                .map_err(|_| TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!("Bridge parameter `{s}` is not a valid number"),
                })?;
            if !val.is_finite() || val < 0.0 {
                return refuse(format!("Bridge parameter `{s}` must be finite and >= 0"));
            }
            Ok(())
        }
        // Positive integer parameters: T<secs>, M<meas_count>, J<stat_count>, Y<stat_count>
        'T' | 'M' | 'J' | 'Y' => {
            let val = rest
                .parse::<u64>()
                .map_err(|_| TransportError::GateRefused {
                    cmd: full_cmd.to_string(),
                    mode,
                    reason: format!(
                        "Bridge integer parameter `{s}` is not a valid unsigned integer"
                    ),
                })?;
            if val == 0 {
                return refuse(format!("Bridge integer parameter `{s}` must be >= 1"));
            }
            Ok(())
        }
        _ => refuse(format!(
            "`{s}` is not a permitted bridge command in BridgeMeasurement mode"
        )),
    }
}

fn enforce_datron_hv_and_3458a_limits<F>(
    tokens: &[DatronR2d2Token],
    allow_hv_above_42v: bool,
    mode: WriteGateMode,
    refuse: &F,
) -> Result<(), TransportError>
where
    F: Fn(String) -> Result<(), TransportError>,
{
    let has_f0 = tokens.contains(&DatronR2d2Token::F(0));
    let has_f1 = tokens.contains(&DatronR2d2Token::F(1));
    let has_f2 = tokens.contains(&DatronR2d2Token::F(2));
    let has_f3 = tokens.contains(&DatronR2d2Token::F(3));
    let has_r8 = tokens.contains(&DatronR2d2Token::R(8));
    let has_r6 = tokens.contains(&DatronR2d2Token::R(6));
    let has_o0 = tokens.contains(&DatronR2d2Token::O(0));
    let has_o1 = tokens.contains(&DatronR2d2Token::O(1));
    let has_m = tokens.iter().any(|t| matches!(t, DatronR2d2Token::M(_)));
    let has_cardinal_fs = tokens
        .iter()
        .any(|t| matches!(t, DatronR2d2Token::A(1 | 2)));
    // Explicit standby-only range selection (`O0F0R8=` / `O0F1R8=`) forcing Output OFF (`O0`)
    // without `O1`, magnitude `M`, or cardinal `A1`/`A2` is used by NVM backup and standby
    // self-diagnostics and cannot energize HV.
    let is_standby_range_probe_only = has_o0 && !has_o1 && !has_m && !has_cardinal_fs;
    let is_verification_3458a = matches!(mode, WriteGateMode::VerificationOutput { .. });
    let range_code = tokens.iter().rev().find_map(|t| match *t {
        DatronR2d2Token::R(r) if r > 0 => Some(r),
        _ => None,
    });
    let freq_opt = tokens.iter().rev().find_map(|t| match *t {
        DatronR2d2Token::H(f) => Some(f),
        _ => None,
    });

    const DATRON_MAX_VOLT_HZ: f64 = 2.0e7;
    const RANGE_TOL: f64 = 1.0 + 1e-9;

    // Note: in `F4` Resistance, `R7`/`R8`/`R9` and `M` up to `100 MΩ` represent Ohms, NOT Volts.
    if has_f0 || has_f1 {
        if has_f1 && range_code == Some(1) {
            return refuse(
                "Datron ACV (`F1`) has no `R1` range (valid ranges are `R2`..`R8`)".into(),
            );
        }
        if !allow_hv_above_42v && has_r8 && !is_standby_range_probe_only {
            return refuse(
                "Datron 1000 V range (`R8` on `F0`/`F1`) requires explicit high-voltage unlock"
                    .into(),
            );
        }
        // Unified hazardous high-voltage interlock threshold (±42 V DC / RMS AC).
        let hv_threshold_v = HV_PROTECTION_THRESHOLD_VOLTS;

        // Enforce Datron 4708/4808 per-range ACV frequency bounds in all modes.
        if has_f1 {
            if let Some(freq) = freq_opt {
                if freq <= 0.0 || !freq.is_finite() {
                    return refuse(format!(
                        "Datron ACV frequency `{freq} Hz` must be finite and > 0"
                    ));
                }
                let (f_min, f_max) = match range_code {
                    Some(7) => (10.0, 200_000.0),
                    Some(8) => (45.0, 100_000.0),
                    _ => (10.0, 1_000_000.0),
                };
                if freq < f_min || freq > f_max {
                    return refuse(format!(
                        "Datron ACV frequency `{freq} Hz` out of range [{f_min}, {f_max}] Hz for range {:?}",
                        range_code
                    ));
                }
            }
        }

        for tok in tokens {
            if let DatronR2d2Token::M(v_ref) = tok {
                let v = *v_ref;
                let v_abs = v.abs();
                if !allow_hv_above_42v && v_abs > hv_threshold_v {
                    return refuse(format!(
                        "Datron voltage `{v} V` > {hv_threshold_v} V requires explicit high-voltage unlock"
                    ));
                }
                if has_f0 {
                    let max_dcv = if is_verification_3458a {
                        1050.0
                    } else {
                        1100.0
                    };
                    if v_abs > max_dcv {
                        return refuse(format!(
                            "Datron DCV `{v} V` exceeds {max_dcv} V safety ceiling"
                        ));
                    }
                    if let Some(r) = range_code {
                        let range_max = match r {
                            1 => Some(1.9999e-4),
                            2 => Some(1.99999e-3),
                            3 => Some(1.999999e-2),
                            4 => Some(0.19999999),
                            5 => Some(1.9999999),
                            6 => Some(19.999999),
                            7 => Some(199.99999),
                            8 => Some(1100.0),
                            _ => None,
                        };
                        if let Some(rmax) = range_max {
                            if v_abs > rmax * RANGE_TOL {
                                return refuse(format!(
                                    "Datron DCV `{v} V` exceeds R{r} maximum ({rmax} V)"
                                ));
                            }
                        }
                    }
                }
                if has_f1 {
                    if v < 0.0 {
                        return refuse(format!("Datron ACV amplitude `{v} V` cannot be negative"));
                    }
                    let max_acv = if is_verification_3458a { 750.0 } else { 1100.0 };
                    if v_abs > max_acv {
                        return refuse(format!(
                            "Datron ACV `{v} V` exceeds {max_acv} V RMS safety ceiling"
                        ));
                    }
                    if let Some(r) = range_code {
                        let range_max = match r {
                            2 => Some(1.9999e-3),
                            3 => Some(1.99999e-2),
                            4 => Some(0.1999999),
                            5 => Some(1.999999),
                            6 => Some(19.99999),
                            7 => Some(199.9999),
                            8 => Some(1100.0),
                            _ => None,
                        };
                        if let Some(rmax) = range_max {
                            if v_abs > rmax * RANGE_TOL {
                                return refuse(format!(
                                    "Datron ACV `{v} V` exceeds R{r} maximum ({rmax} V)"
                                ));
                            }
                        }
                    }
                    if let Some(freq) = freq_opt {
                        if v_abs > 200.0 && freq < 45.0 {
                            return refuse(format!(
                                "Datron ACV `{v} V @ {freq} Hz` requires frequency >= 45 Hz above 200 V"
                            ));
                        }
                        let vhz_limit = if is_verification_3458a {
                            DATRON_MAX_VOLT_HZ.min(HP3458A_MAX_VOLT_HZ)
                        } else {
                            DATRON_MAX_VOLT_HZ
                        };
                        if v_abs * freq > vhz_limit * RANGE_TOL {
                            return refuse(format!(
                                "Datron ACV `{v} V @ {freq} Hz` exceeds {vhz_limit:.1e} V*Hz limit"
                            ));
                        }
                    }
                }
            }
        }
        if has_f1 && is_verification_3458a && has_r8 && has_cardinal_fs {
            return refuse(
                "Datron `F1R8A1` (1000 V AC full range) exceeds HP 3458A 750 V RMS limit".into(),
            );
        }
    }

    if has_f2 || has_f3 {
        let max_i = if is_verification_3458a {
            HP3458A_MAX_DIRECT_AMPS
        } else {
            11.0
        };
        if is_verification_3458a && has_r6 && has_cardinal_fs {
            return refuse(
                "Datron `R6A1` (10 A range) exceeds HP 3458A 1.05 A direct current input limit"
                    .into(),
            );
        }
        if has_f3 {
            if let Some(freq) = freq_opt {
                if freq <= 0.0 || !freq.is_finite() {
                    return refuse(format!(
                        "Datron ACI frequency `{freq} Hz` must be finite and > 0"
                    ));
                }
                let (f_min, f_max) = match range_code {
                    Some(1 | 2) => (10.0, 5_000.0),
                    Some(3 | 4) => (10.0, 20_000.0),
                    Some(5) => (10.0, 5_000.0),
                    Some(6) => (45.0, 5_000.0),
                    _ => (10.0, 20_000.0),
                };
                if freq < f_min || freq > f_max {
                    return refuse(format!(
                        "Datron ACI frequency `{freq} Hz` out of range [{f_min}, {f_max}] Hz for range {:?}",
                        range_code
                    ));
                }
            }
        }
        for tok in tokens {
            if let DatronR2d2Token::M(amps_ref) = tok {
                let amps = *amps_ref;
                if has_f3 && amps < 0.0 {
                    return refuse(format!(
                        "Datron ACI amplitude `{amps} A` cannot be negative"
                    ));
                }
                if amps.abs() > max_i {
                    return refuse(format!(
                        "Datron current `{amps} A` exceeds {max_i} A safety limit"
                    ));
                }
                if let Some(r) = range_code {
                    let range_max = match r {
                        1 => Some(1.999999e-4),
                        2 => Some(1.999999e-3),
                        3 => Some(1.999999e-2),
                        4 => Some(0.1999999),
                        5 => Some(2.0),
                        6 => Some(10.99999),
                        _ => None,
                    };
                    if let Some(rmax) = range_max {
                        if amps.abs() > rmax * RANGE_TOL {
                            return refuse(format!(
                                "Datron current `{amps} A` exceeds R{r} maximum ({rmax} A)"
                            ));
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

/// Read-only / safe-standby MIL 6010B DCC Resistance Bridge commands (`Q`, `S`, `L`).
fn is_safe_mil6010b_readonly(uc: &str) -> bool {
    matches!(uc, "Q" | "S" | "L")
}

/// Configuration and measurement trigger commands for the MIL 6010B DCC Resistance Bridge:
/// `I<mA>`, `T<sec>`, `A<Rs>`, `B<Rx>`, `M<cnt>`, `J<stat_cnt>`.
fn is_safe_mil6010b_config(uc: &str) -> bool {
    if uc.len() < 2 {
        return false;
    }
    let bytes = uc.as_bytes();
    let prefix = bytes[0] as char;
    let rest = &uc[1..];
    match prefix {
        'I' | 'A' | 'B' => rest.parse::<f64>().is_ok_and(|v| v.is_finite() && v > 0.0),
        'T' | 'M' | 'J' => rest.parse::<u32>().is_ok_and(|v| v > 0),
        _ => false,
    }
}

/// Read-only status, output, error, and firmware queries for the Fluke 5440A/B Direct Voltage Calibrator.
fn is_safe_fluke5440b_readonly(uc: &str) -> bool {
    matches!(
        uc,
        "GSTS"
            | "GERR"
            | "GOUT"
            | "GVRS"
            | "GDNG"
            | "GSPB"
            | "GSRQ"
            | "GVLM"
            | "GCLM"
            | "GSEP"
            | "GTRM"
            | "GBDR"
            | "GREF"
            | "GPCT"
            | "GEPF"
    )
}

/// Non-calibration DCV output and terminal configuration commands for the Fluke 5440A/B.
/// High-voltage >±42 V outputs via `SOUT` are separately enforced by `commands_high_voltage()`.
/// Explicitly excludes `CALI`, `CALE`, `CSTD`, `CNUL`, `CSKP`, `TSTA`, `TSTD`, `TSTH`.
fn is_safe_fluke5440b_output(uc: &str, tokens: &[&str]) -> bool {
    if matches!(
        uc,
        "OPER" | "STBY" | "RESET" | "ISNS" | "ESNS" | "IGRD" | "EGRD" | "DIVY" | "DIVN" | "BSTO"
    ) {
        return true;
    }
    if tokens.first().copied() == Some("SOUT") && tokens.len() == 2 {
        return tokens[1]
            .parse::<f64>()
            .is_ok_and(|v| v.is_finite() && v.abs() <= 1100.0);
    }
    false
}

/// Calibration-unlocked Fluke 5440A/B commands (internal/external calibration and self-tests).
fn is_fluke5440b_cal_unlocked(uc: &str, tokens: &[&str]) -> bool {
    if matches!(
        uc,
        "CALI" | "CALE" | "CNUL" | "CSKP" | "TSTA" | "TSTD" | "TSTH"
    ) {
        return true;
    }
    if tokens.first().copied() == Some("CSTD") && tokens.len() == 2 {
        return tokens[1]
            .parse::<f64>()
            .is_ok_and(|v| v.is_finite() && v.abs() <= 1100.0);
    }
    if tokens.first().copied() == Some("GCAL") && tokens.len() == 2 {
        return tokens[1].parse::<u32>().is_ok();
    }
    false
}

/// Read-only status and characterized value queries for the Fluke 5450A Resistance Calibrator.
fn is_safe_fluke5450a_readonly(uc: &str) -> bool {
    matches!(uc, "STAT" | "STATUS" | "VALUE" | "?")
}

/// Non-EAROM resistance output and terminal configuration commands for the Fluke 5450A.
/// Explicitly excludes `ENTRY`, `ENTRY MODE`, `ENTER`, `DELETE`, and `PERSONALITY`.
fn is_safe_fluke5450a_output(uc: &str, tokens: &[&str]) -> bool {
    if matches!(
        uc,
        "OPEN"
            | "SHORT"
            | "CLEAR"
            | "PPM"
            | "%"
            | "PCT"
            | "PPM/%"
            | "ERR"
            | "ERROR"
            | "X1"
            | "X1.9"
            | "X1/X1.9"
            | "UP"
            | "DN"
            | "DOWN"
            | "2 WIRE COMP"
            | "2 WIRE COMP ON"
            | "2 WIRE COMP OFF"
            | "2WIRECOMPON"
            | "2WIRECOMPOFF"
            | "EXT GUARD"
            | "EXT GUARD ON"
            | "EXT GUARD OFF"
            | "EXTGUARDON"
            | "EXTGUARDOFF"
    ) {
        return true;
    }
    if tokens.first().copied() == Some("OUTPUT") && tokens.len() == 2 {
        return tokens[1]
            .parse::<f64>()
            .is_ok_and(|v| v.is_finite() && (0.0..=1.0e9).contains(&v));
    }
    false
}

/// Calibration-unlocked Fluke 5450A commands that can write EAROM when the rear-panel
/// CALIBRATION switch is enabled (or update volatile 2-wire offset when disabled).
fn is_fluke5450a_cal_unlocked(uc: &str, tokens: &[&str]) -> bool {
    if matches!(uc, "ENTRY MODE" | "ENTER" | "DELETE") {
        return true;
    }
    if tokens.first().copied() == Some("ENTRY") && tokens.len() == 2 {
        return tokens[1]
            .parse::<f64>()
            .is_ok_and(|v| v.is_finite() && (0.0..=1.0e12).contains(&v));
    }
    if tokens.first().copied() == Some("PERSONALITY") && tokens.len() == 2 {
        return !tokens[1].is_empty() && tokens[1].len() <= 8;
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
        assert!(check_gate("STBY; *WAI", WriteGateMode::ReadOnly).is_ok());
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
            allow_hv_above_42v: false,
        };
        let high = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };

        assert!(check_gate("OUT 42 V, 0 HZ; OPER", low).is_ok());
        assert!(check_gate("OUT -42 V, 0 HZ; OPER", low).is_ok());
        assert!(check_gate("OUT 42.1 V, 0 HZ; OPER", low).is_err());
        assert!(check_gate("OUT -42.1 V, 0 HZ; OPER", low).is_err());
        assert!(check_gate("OUT 100 V, 0 HZ; OPER", low).is_err());
        assert!(check_gate("OUT 100 V, 0 HZ; OPER", high).is_ok());
        assert!(check_gate("OUT 220 mV, 1000 HZ", low).is_ok());
        assert!(check_gate("OUT 2.20000000E-01 V, 1.000000E+03 HZ", low).is_ok());
        assert!(check_gate("OUT 42000 mV, 0 HZ", low).is_ok());
        assert!(check_gate("OUT 100000 mV, 0 HZ", low).is_err());
        assert!(check_gate("OUT 100000 mV, 0 HZ", high).is_ok());
        assert!(check_gate("OUT 1000 OHM", low).is_ok());
        assert!(check_gate("OUT 1000 V, 0 HZ", low).is_err());
        assert!(check_gate("OUT 1000", low).is_err());
        assert!(check_gate("OUT 1000, 0 HZ", low).is_err());
        assert!(check_gate("OUT 0.001 MAV, 0 HZ", low).is_err());
        assert!(check_gate("OUT -250 V, 0 HZ", low).is_err());
        assert!(check_gate("OUT 750V, 1000HZ", low).is_err());
        assert!(check_gate("OUT 1.005E+02 V, 0 HZ", low).is_err());
        assert!(check_gate("OUT -1000 V, 0 HZ", high).is_ok());
        assert!(check_gate("CAL_TEMP? CAL", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("CAL_TEMP? ZERO", WriteGateMode::ReadOnly).is_err());
        assert!(check_gate("CAL_SLST?", WriteGateMode::ReadOnly).is_err());
        assert!(check_gate("CAL_SLST? CAL", WriteGateMode::ReadOnly).is_ok());

        // Case-sensitive SI prefix & unit-conversion HV interlock checks:
        // - Uppercase `MV` is Megavolts (1e6 V) and must NEVER be treated as millivolts.
        // - Lowercase `mV` (1e-3 V), `uV`/`UV` (1e-6 V), and `nV`/`NV` (1e-9 V) must be
        //   converted to volts before comparing against the 100 V interlock threshold.
        let locked_modes = [
            WriteGateMode::VerificationOutput {
                allow_hv_above_42v: false,
            },
            WriteGateMode::ExtendedStandardOutput {
                allow_hv_above_42v: false,
            },
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_42v: false,
            },
        ];
        let hv_bypass_cases = [
            "OUT 100500 MV, 0 HZ",
            "OUT 500000 MV, 0 HZ",
            "OUT 100500MV, 0 HZ",
            "OUT 220 MV, 1000 HZ",
            "OUT 100500 mV, 0 HZ",
            "OUT 100500mV, 0 HZ",
            "OUT -100500 mV, 0 HZ",
            "OUT 500000 mV, 0 HZ",
            "OUT 500000mV",
            "OUT 200000000 uV, 0 HZ",
            "OUT 200000000UV",
            "OUT 200000000000 nV, 0 HZ",
        ];
        for mode in locked_modes {
            for cmd in hv_bypass_cases {
                assert!(
                    check_gate(cmd, mode).is_err(),
                    "Expected HV interlock refusal for `{cmd}` in {mode:?}"
                );
            }
        }
        // Uppercase `MV` (Megavolts) exceeds hardware limits even with HV unlocked.
        assert!(check_gate("OUT 100500 MV, 0 HZ", high).is_err());
        assert!(check_gate("OUT 220 MV, 1000 HZ", high).is_err());
        assert!(check_gate("LIMIT 100500 MV", low).is_err());
        // Lowercase `mV` > 100 V is permitted once HV is explicitly unlocked (within 1000 V ceiling).
        assert!(check_gate("OUT 100500 mV, 0 HZ", high).is_ok());
        assert!(check_gate("OUT 500000 mV, 0 HZ", high).is_ok());

        // SMU SCPI voltage source commands must also convert prefixed voltage units to volts.
        let smu_low = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        assert!(check_gate(":SOUR:VOLT:LEV 100500 mV", smu_low).is_err());
        assert!(check_gate(":SOUR:VOLT:LEV 100500mV", smu_low).is_err());
        assert!(check_gate(":SOUR:VOLT:LEV 100500 MV", smu_low).is_err());
        assert!(check_gate(":SOUR:VOLT:LEV 220 mV", smu_low).is_ok());

        let cal_no_hv = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: false,
        };
        assert!(check_gate("CAL_RNG DC220V, 100V; OPER", cal_no_hv).is_err());
        assert!(check_gate("CAL_RNG DC1100V, 1000V; OPER", cal_no_hv).is_err());
        assert!(check_gate("CAL_RNG DC11V, 100500 mV; OPER", cal_no_hv).is_err());
        assert!(check_gate("CAL_RNG DC11V, 100500MV; OPER", cal_no_hv).is_err());
        assert!(check_gate("CAL_RNG DC11V, 10V; OPER", cal_no_hv).is_ok());
    }

    #[test]
    fn double_token_rejection() {
        let ext = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_42v: true,
        };
        assert!(check_gate("OUT 10 V, 5 V", ext).is_err());
        assert!(check_gate("OUT 10 V, 1000 HZ, 2000 HZ", ext).is_err());
        assert!(check_gate("OUT 100 OHM, 200 OHM", ext).is_err());
        assert!(check_gate("OUT 1 A, 2 A", ext).is_err());
        assert!(check_gate("OUT 10 V, 1000 HZ", ext).is_ok());
    }

    #[test]
    fn ext_std_voltage_ceiling() {
        let ext = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_42v: true,
        };
        let cal_unl = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: true,
        };
        assert!(check_gate("OUT 1100 V, 0 HZ", ext).is_ok());
        assert!(check_gate("OUT 1000 V, 1000 HZ", ext).is_ok());
        assert!(check_gate("OUT 1200 V, 1000 HZ", ext).is_ok());
        assert!(check_gate("OUT 1201 V, 10 HZ", ext).is_err()); // AC not allowed above 1200 V RMS
                                                                // ExtendedStandardOutput is verification-only and must refuse EEPROM/trim mutations
        assert!(check_gate("CAL_RNG DC1100V, 1000V", ext).is_err());
        // CalibrationUnlocked enforces the 1000 V 3458A DCV ceiling and 700 V RMS ACV ceiling
        assert!(check_gate("CAL_RNG DC1100V, 1000V", cal_unl).is_ok());
        assert!(check_gate("CAL_RNG DC1100V, 1100V", cal_unl).is_err());
        assert!(check_gate("CAL_RNG AC1100V, 1005V", cal_unl).is_err());
    }

    #[test]
    fn readonly_display_label_and_probe_commands_enforced() {
        let ro = WriteGateMode::ReadOnly;
        assert!(check_gate("DISP MSG,'REF-3458A'", ro).is_ok());
        assert!(check_gate("DISP ON", ro).is_ok());
        assert!(check_gate(":DISP:WIND1:TEXT:DATA 'K2002 REF'", ro).is_ok());
        assert!(check_gate(":DISP:WIND1:TEXT:STAT ON", ro).is_ok());
        assert!(check_gate(":DISP:WIND1:TEXT:STAT OFF", ro).is_ok());
        assert!(check_gate(":CAL:PROT:DATE?", ro).is_ok());
        assert!(check_gate("U0X", ro).is_ok());
        // Reject empty, oversized, or injected payloads in ReadOnly
        assert!(check_gate("DISP MSG,''", ro).is_err());
        assert!(check_gate("DISP MSG,'TOO_LONG_17_CHARS'", ro).is_err());
        assert!(check_gate("DISP MSG,'OK';OUT 1000 V", ro).is_err());
        assert!(check_gate(":DISP:WIND1:TEXT:DATA '012345678901234567890'", ro).is_err());
    }

    #[test]
    fn strict_allowlists() {
        let mode = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        assert!(check_gate("STBY", mode).is_ok());
        assert!(check_gate("TERM?", mode).is_ok());
        assert!(check_gate("LIMIT 100 V", mode).is_ok());
        assert!(check_gate("CAL 10", mode).is_err());
        assert!(check_gate("FORMAT ALL", mode).is_err());
    }

    #[test]
    fn format_rng_and_cal_store_guards() {
        let unlocked = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: true,
        };

        assert!(check_gate("CAL_STORE; *WAI", unlocked).is_ok());
        assert!(check_gate("FORMAT RNG; *WAI", unlocked).is_ok());
        assert!(check_gate("FORMAT CAL", unlocked).is_err());
        assert!(check_gate("FORMAT ALL", unlocked).is_err());
        assert!(check_gate("FORMAT EVERYTHING", unlocked).is_err());
    }

    #[test]
    fn hard_3458a_limits_enforced_even_when_fully_unlocked() {
        let unlocked = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: true,
        };

        assert!(check_gate("FUNC?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("DISP?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("DISP ON", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("DISP OFF,' '", WriteGateMode::ReadOnly).is_ok());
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

    #[test]
    fn cal_chk_and_tst_allowed_in_verification_and_extended_modes() {
        let verify = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let ext = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_42v: false,
        };
        assert!(check_gate("CAL_CHK; *WAI", verify).is_ok());
        assert!(check_gate("*TST?", verify).is_ok());
        assert!(check_gate("CAL_CHK", ext).is_ok());
        assert!(check_gate("*TST?", ext).is_ok());
        assert!(check_gate("*TST?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("CAL_CHK", WriteGateMode::ReadOnly).is_err());

        // DIAGFLT? and STATE? allowed in ReadOnly; DIAG and DIAGFLT allowed in VerificationOutput,
        // ExtendedStandardOutput, and CalibrationUnlocked with strict keyword validation.
        assert!(check_gate("DIAGFLT?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("STATE?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("CAL_SPEC? INPUT2,10.0,0.0", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("DIAG D5700", WriteGateMode::ReadOnly).is_err());
        assert!(check_gate("DIAGFLT HALT", WriteGateMode::ReadOnly).is_err());

        let cal_unl = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: false,
        };
        for m in [verify, ext, cal_unl] {
            assert!(check_gate("DIAGFLT?", m).is_ok());
            assert!(check_gate("CAL_SPEC? INPUT2,10.0,0.0", m).is_ok());
            for sub in ["HALT", "ABORT", "CONT"] {
                assert!(check_gate(&format!("DIAGFLT {sub}"), m).is_ok());
            }
            for sub in ["ALL", "D5700", "DV5725", "DI5725", "CONT", "ABORT"] {
                assert!(check_gate(&format!("DIAG {sub}"), m).is_ok());
            }
            assert!(check_gate("DIAG INVALID", m).is_err());
            assert!(check_gate("DIAG", m).is_err());
            assert!(check_gate("DIAGFLT INVALID", m).is_err());
            assert!(check_gate("DIAGFLT", m).is_err());
        }
    }

    #[test]
    fn datron_r2d2_gate_enforces_modes_hv_3458a_and_emergency_standby() {
        let ro = WriteGateMode::ReadOnly;
        let ver_low = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let ver_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };
        let cal_low = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: false,
        };
        let cal_hv = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: true,
        };

        // 1. Emergency `O0=` / `O0` unconditionally allowed in ALL gate modes
        for mode in [
            ro,
            ver_low,
            ver_hv,
            cal_low,
            cal_hv,
            WriteGateMode::Meter3458AArtifactCalUnlocked,
        ] {
            assert!(check_gate("O0=", mode).is_ok());
            assert!(check_gate("O0", mode).is_ok());
        }

        // 2. ReadOnly: allows K/L/Q/O0/P/U/V/X; blocks O1, F, R, M, A, W1, C, I
        assert!(check_gate("K0L0Q2=", ro).is_ok());
        assert!(check_gate("V3=", ro).is_ok());
        assert!(check_gate("V2=", ro).is_ok());
        assert!(check_gate("V0=", ro).is_ok());
        assert!(check_gate("P1=", ro).is_ok());
        assert!(check_gate("U1U4=", ro).is_ok());
        assert!(check_gate("X0X1X8=", ro).is_ok());
        for blocked_ro in [
            "O1=",
            "O0F0R6=",
            "M+10.0=",
            "A1=",
            "W1=",
            "C0=",
            "I2026-12-07 CAL  =",
        ] {
            assert!(
                check_gate(blocked_ro, ro).is_err(),
                "expected ReadOnly to block `{blocked_ro}`"
            );
        }

        // 3. VerificationOutput: HV locked (±42 V) vs unlocked, F4 resistance up to 100 MOhm allowed, W1/C/I blocked
        assert!(check_gate("O0F0R6M+10.000000S1O1=", ver_low).is_ok());
        assert!(check_gate("O0F0R7M-42.00000S1=", ver_low).is_ok());
        assert!(check_gate("O0F0R7M-43.00000S1=", ver_low).is_err());
        assert!(check_gate("O0F0R7M-100.00000S1=", ver_low).is_err());
        assert!(check_gate("O0F0R7M-100.00000S1=", ver_hv).is_ok());
        // Resistance R8 (10 MOhm) and R9 (100 MOhm) are Ohms, NOT high voltage!
        assert!(check_gate("O0F4R8A1S1O1=", ver_low).is_ok());
        assert!(check_gate("O0F4R9A1S0O1=", ver_low).is_ok());
        assert!(check_gate("O0F4R9M+1.0000000E+08S0O1=", ver_low).is_ok());

        // HV > 100 V or R8 on F0/F1 blocked when allow_hv_above_100v == false
        assert!(check_gate("O0F0R8M+1000.0000S1=", ver_low).is_err());
        assert!(check_gate("O0F0R7M+120.00000S1=", ver_low).is_err());
        assert!(check_gate("O0F1R8M+700.0000H1000.0=", ver_low).is_err());

        // Allowed once HV unlocked (within 3458A limits: <=1050 V DC, <=750 V AC, <=1.05 A)
        assert!(check_gate("O0F0R8M+1000.0000S1=", ver_hv).is_ok());
        assert!(check_gate("O1=", ver_hv).is_ok());
        assert!(check_gate("O0F1R8M+700.0000H1000.0=", ver_hv).is_ok());
        assert!(check_gate("O0F2R5M+1.0000000S0O1=", ver_hv).is_ok());

        // Exceeding 3458A input limits in VerificationOutput is blocked even with HV unlocked
        assert!(check_gate("O0F0R8M+1080.0=", ver_hv).is_err());
        assert!(check_gate("O0F1R8M+900.0H1000.0=", ver_hv).is_err());
        assert!(check_gate("O0F2R6M+2.0=", ver_hv).is_err());

        // Cal triggers W1, C0..C5, I blocked in VerificationOutput
        for cal_cmd in ["W1=", "C0=", "C1=", "C2=", "C3=", "I2026-12-07 CAL  ="] {
            assert!(
                check_gate(cal_cmd, ver_hv).is_err(),
                "expected VerificationOutput to block `{cal_cmd}`"
            );
        }

        // 4. CalibrationUnlocked: allows W1, C0..C5, I<=16chars=, while still honoring HV lock
        assert!(check_gate("W1=", cal_low).is_ok());
        assert!(check_gate("M+10000.018C1=", cal_low).is_ok());
        assert!(check_gate("C0=", cal_low).is_ok());
        assert!(check_gate("C2=", cal_low).is_ok());
        assert!(check_gate("C3=", cal_low).is_ok());
        assert!(check_gate("I2026-12-07 CAL  =", cal_low).is_ok());
        assert!(check_gate("W0=", cal_low).is_ok());
        assert!(check_gate("O0F0R8M+1000.0=", cal_low).is_err());
        assert!(check_gate("O0F0R8M+1000.0=", cal_hv).is_ok());
        // >16 char Aide-Memoire rejected
        assert!(check_gate("I0123456789ABCDEFG=", cal_hv).is_err());

        // 5. HPL / Fluke commands never misclassified as Datron R2D2, and smuggling `=` rejected
        for hpl in [
            "FUNC OHMF, 10000",
            "OHMF 10000",
            "MREAD 393216",
            "MATH OFF",
            "MEM OFF",
            "RESET",
            "RANGE 10",
            "OFORMAT ASCII",
            "OCOMP ON",
            "OPT?",
            "OUT 10 V, 0 HZ",
            "OPER",
        ] {
            assert!(!is_datron_r2d2_candidate(hpl), "`{hpl}` misclassified");
            assert!(check_gate(hpl, ver_low).is_ok(), "`{hpl}` should pass");
        }
        assert!(check_gate("FORMAT ALL=", cal_hv).is_err());

        // 6. RCOMP / RCOMP? and Datron fixed/scientific M tokens pass WriteGate
        assert!(check_gate("RCOMP?", ro).is_ok());
        assert!(check_gate("RCOMP OFF", ro).is_err());
        for m in [
            ver_low,
            WriteGateMode::ExtendedStandardOutput {
                allow_hv_above_42v: false,
            },
            cal_low,
        ] {
            assert!(check_gate("RCOMP?", m).is_ok());
            assert!(check_gate("RCOMP OFF; *WAI", m).is_ok());
            assert!(check_gate("RCOMP ON; *WAI", m).is_ok());
        }
        for dat_m in [
            "M+6.788=",
            "M-9.165=",
            "M+10.0=",
            "M+0.0=",
            "M-0.0=",
            "M+1.0E-04=",
            "M-1.9E-04=",
            "M+6.788E+00=",
            "O0F0R6M+6.788=",
        ] {
            assert!(
                check_gate(dat_m, ver_low).is_ok(),
                "expected `{dat_m}` to pass VerificationOutput gate"
            );
        }
    }

    #[test]
    fn calram_write_commands_strictly_gated() {
        let ro = WriteGateMode::ReadOnly;
        let ver = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let art = WriteGateMode::Meter3458AArtifactCalUnlocked;
        let calram = WriteGateMode::Meter3458ACalRamWriteUnlocked;

        assert!(check_gate("AUXERR?", ro).is_ok());
        assert!(check_gate("TEST", ver).is_ok());
        assert!(check_gate("TEST", ro).is_err());

        for blocked_mode in [ro, ver, art] {
            assert!(check_gate("MWRITE 1208832,1234", blocked_mode).is_err());
            assert!(check_gate("JSR 1220608", blocked_mode).is_err());
        }
        assert!(check_gate("MWRITE 1208832,1234", calram).is_ok());
        assert!(check_gate("JSR 1220608", calram).is_ok());
        assert!(check_gate("MREAD 393216", calram).is_ok());
        assert!(check_gate("OUT 1000 V, 0 HZ", calram).is_err());
    }

    #[test]
    fn smu_characterization_gate_and_hv_interlock() {
        let ro = WriteGateMode::ReadOnly;
        let smu_lv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let smu_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };

        // Emergency output-off commands must pass even in ReadOnly mode
        for off in [
            ":OUTP OFF",
            "CL",
            "N0X",
            "smua.source.output = smua.OUTPUT_OFF",
            "smub.source.output = smub.OUTPUT_OFF",
            "OUTP OFF, (@1:3)",
        ] {
            assert!(
                check_gate(off, ro).is_ok(),
                "expected `{off}` allowed in ReadOnly"
            );
        }

        // Low-voltage SMU sourcing (<= ±42 V) passes in VerificationOutput
        assert!(check_gate(":SOUR:VOLT:LEV 15.0", smu_lv).is_ok());
        assert!(check_gate("DV 1,0,10.0,0.05", smu_lv).is_ok());
        assert!(check_gate("smua.source.levelv = 20.0", smu_lv).is_ok());
        assert!(check_gate("SOUR:VOLT 12.0, (@1)", smu_lv).is_ok());
        assert!(check_gate("F0,0X", smu_lv).is_ok());
        assert!(check_gate("V0X", smu_lv).is_ok());
        assert!(check_gate("B42.0,0,0X", smu_lv).is_ok());
        assert!(check_gate("B50.0,0,0X", smu_lv).is_err());

        // > ±42 V SMU sourcing is blocked unless allow_hv_above_42v == true
        assert!(check_gate(":SOUR:VOLT:LEV 150.0", smu_lv).is_err());
        assert!(check_gate("DV 1,0,180.0,0.01", smu_lv).is_err());
        assert!(check_gate("smua.source.levelv = 190.0", smu_lv).is_err());
        assert!(check_gate("smu.source.level = 150.0", smu_lv).is_err());
        assert!(check_gate("smu.source.range = 200.0", smu_lv).is_err());
        assert!(check_gate("V1X", smu_lv).is_err());
        assert!(check_gate("B250.0,0,0X", smu_lv).is_err());
        assert!(check_gate("Q1,0,500,10,0,0X", smu_lv).is_err());

        assert!(check_gate(":SOUR:VOLT:LEV 150.0", smu_hv).is_ok());
        assert!(check_gate("DV 1,0,180.0,0.01", smu_hv).is_ok());
        assert!(check_gate("smua.source.levelv = 190.0", smu_hv).is_ok());
        assert!(check_gate("smu.source.level = 150.0", smu_hv).is_ok());
        assert!(check_gate("smu.source.output = smu.OFF", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("V1X", smu_hv).is_ok());
        assert!(check_gate("B1100.0,0,0X", smu_hv).is_ok());
        assert!(check_gate("Q1,0,500,10,0,0X", smu_hv).is_ok());

        // Calibration / NVM writes remain blocked in SmuCharacterization
        assert!(check_gate(":CAL:PROT:DATA 1.0", smu_hv).is_err());
        assert!(check_gate("smua.cal.save()", smu_hv).is_err());
        assert!(check_gate("C0X", smu_hv).is_err());
        assert!(check_gate("C1,10.0X", smu_hv).is_err());
        assert!(check_gate("MWRITE 1208832,1234", smu_hv).is_err());
    }

    #[test]
    fn embedded_crlf_rejected_and_reset_all_commands_unconditionally_allowed() {
        let modes = [
            WriteGateMode::ReadOnly,
            WriteGateMode::VerificationOutput {
                allow_hv_above_42v: false,
            },
            WriteGateMode::VerificationOutput {
                allow_hv_above_42v: false,
            },
        ];
        for mode in modes {
            // Embedded CR or LF smuggling a second command must always be refused
            assert!(
                check_gate("ID?\nCAL_STORE", mode).is_err(),
                "expected LF smuggling refused in {mode:?}"
            );
            assert!(
                check_gate("*IDN?\r\nOUT 1000 V", mode).is_err(),
                "expected CRLF smuggling refused in {mode:?}"
            );
            assert!(
                check_gate("STBY\rOPER", mode).is_err(),
                "expected CR smuggling refused in {mode:?}"
            );

            // Dialect-specific Reset All commands must pass in every mode (including ReadOnly)
            for safe_cmd in [
                "STBY",
                "O0=",
                ":OUTP OFF",
                "OUTP OFF, (@1:3)",
                "CL",
                "DZ",
                "N0X",
                "smua.source.output = 0",
                "smub.source.output = 0",
                "*RST",
                "*CLS",
                "RESET",
                "reset()",
                "J0X",
            ] {
                assert!(
                    check_gate(safe_cmd, mode).is_ok(),
                    "expected emergency/reset `{safe_cmd}` allowed in {mode:?}"
                );
                assert!(is_emergency_safe_command(safe_cmd));
            }
        }
    }

    #[test]
    fn datron_stateful_split_write_blocks_hv_and_3458a_limits() {
        let verif_no_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let mut st = DatronSessionGateState::default();
        // Split F0= then R8= must be refused without HV unlock
        assert!(check_datron_r2d2_stateful("F0=", verif_no_hv, &mut st).is_ok());
        assert!(check_datron_r2d2_stateful("R8=", verif_no_hv, &mut st).is_err());
        assert!(check_datron_r2d2_stateful("M1000=", verif_no_hv, &mut st).is_err());
        // Low voltage on F0 remains allowed
        assert!(check_datron_r2d2_stateful("R6=", verif_no_hv, &mut st).is_ok());
        assert!(check_datron_r2d2_stateful("M10.0=", verif_no_hv, &mut st).is_ok());

        // Split F1R8= then A1= exceeds HP 3458A 750 V RMS ACV limit even with HV unlocked
        let verif_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };
        let mut st_ac = DatronSessionGateState::default();
        assert!(check_datron_r2d2_stateful("F1R8=", verif_hv, &mut st_ac).is_ok());
        assert!(check_datron_r2d2_stateful("A1=", verif_hv, &mut st_ac).is_err());

        // Split F2= then M10= exceeds HP 3458A 1.05 A direct current limit
        let mut st_i = DatronSessionGateState::default();
        assert!(check_datron_r2d2_stateful("F2=", verif_hv, &mut st_i).is_ok());
        assert!(check_datron_r2d2_stateful("M10=", verif_hv, &mut st_i).is_err());

        // V2= reply seeding allows subsequent M1.0= without re-sending F0R6=
        let mut st_v2 = DatronSessionGateState::default();
        st_v2.observe_v2_reply("N0R6F0O0G0S0W0Q2D0L0K0");
        assert_eq!(st_v2.function, Some(0));
        assert_eq!(st_v2.range, Some(6));
        assert!(check_datron_r2d2_stateful("M1.0=", verif_no_hv, &mut st_v2).is_ok());
        assert!(check_datron_r2d2_stateful("M250.0=", verif_no_hv, &mut st_v2).is_err());
    }

    #[test]
    fn qa_section_1_safety_and_guard_regressions() {
        let verif_no_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let verif_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };

        // 1.8: Datron ACV > 42 V RMS requires HV unlock (unified ±42 V HV threshold)
        assert!(check_gate("O0F1R7M+42.0000H1000.0=", verif_no_hv).is_ok());
        assert!(check_gate("O0F1R7M+45.0000H1000.0=", verif_no_hv).is_err());
        assert!(check_gate("O0F1R7M+75.0000H1000.0=", verif_no_hv).is_err());
        assert!(check_gate("O0F1R7M+80.0000H1000.0=", verif_no_hv).is_err());
        assert!(check_gate("O0F1R7M+100.0000H1000.0=", verif_no_hv).is_err());
        assert!(check_gate("O0F1R7M+100.0000H1000.0=", verif_hv).is_ok());

        // 1.9: Delta-mode detector commands pass in VerificationOutput (no HV unlock needed)
        for cmd in [
            "DCV AUTO",
            "NPLC 1.000",
            "TARM SGL",
            ":CONF:VOLT:DC AUTO",
            ":MEAS:VOLT:DC?",
        ] {
            assert!(
                check_gate(cmd, verif_no_hv).is_ok(),
                "delta detector cmd `{cmd}` must pass VerificationOutput"
            );
        }

        // 1.10: Keithley electrometer emergency-off commands pass in every mode (including ReadOnly)
        for cmd in [":SOUR:VOLT:STAT OFF", ":SYST:ZCH ON", ":SOUR:VOLT 0"] {
            assert!(check_gate(cmd, WriteGateMode::ReadOnly).is_ok());
            assert!(is_emergency_safe_command(cmd));
        }

        // 1.11: HP 4142B UNT? allowed in ReadOnly and VerificationOutput
        assert!(check_gate("UNT?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("UNT?", verif_no_hv).is_ok());

        // 1.12: Explicit standby range probe `O0F0R8=` / `O0F1R8=` allowed without HV unlock,
        // while energized or magnitude-bearing R8 commands remain blocked.
        assert!(check_gate("O0F0R8=", verif_no_hv).is_ok());
        assert!(check_gate("O0F1R8=", verif_no_hv).is_ok());
        assert!(check_gate("O1F0R8=", verif_no_hv).is_err());
        assert!(check_gate("O0F0R8M+1000.0=", verif_no_hv).is_err());

        // Keithley 2400/SMU voltage compliance > ±42 V requires HV unlock in VerificationOutput
        let smu_no_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let smu_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };
        assert!(check_gate(":SENS:VOLT:PROT 42", smu_no_hv).is_ok());
        assert!(check_gate(":SENS:VOLT:PROT 43", smu_no_hv).is_err());
        assert!(check_gate(":SENS:VOLT:PROT 100", smu_no_hv).is_err());
        assert!(check_gate(":SENS:VOLT:PROT 150", smu_no_hv).is_err());
        assert!(check_gate(":SENS:VOLT:PROT 150", smu_hv).is_ok());
        assert!(check_gate("SENS:VOLT:PROT 200", smu_no_hv).is_err());
        assert!(check_gate("smua.source.limitv = 150", smu_no_hv).is_err());
        assert!(check_gate("smua.source.limitv = 150", smu_hv).is_ok());
        assert!(check_gate(":OUTP?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate(":OUTP:ENAB:TRIP?", WriteGateMode::ReadOnly).is_ok());

        // Datron ACI R2 (1 mA) capped at 5 kHz, and 4808 R6 (10 A) capped at 10.99999 A
        // while allowing > 2 A up to 10.99999 A in ExtendedStandardOutput / CalibrationUnlocked.
        let ext = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_42v: true,
        };
        let cal = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: true,
        };
        assert!(check_gate("O0F3R2M+0.001H5000.0=", ext).is_ok());
        assert!(check_gate("O0F3R2M+0.001H20000.0=", ext).is_err());
        assert!(check_gate("O0F2R6M+10.0=", ext).is_ok());
        assert!(check_gate("O0F2R6M+10.99999=", cal).is_ok());
        assert!(check_gate("O0F2R6M+11.0=", ext).is_err());
        assert!(check_gate("O0F3R6M+11.0H1000.0=", ext).is_err());
        assert!(check_gate("O0F2R5M+3.0=", ext).is_err());
    }

    #[test]
    fn datron1281_cal_gate_allows_only_validated_1281_cal_commands() {
        let d1281_cal = WriteGateMode::MeterDatron1281CalUnlocked;
        let ro = WriteGateMode::ReadOnly;
        let verif = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };

        // Allowed in MeterDatron1281CalUnlocked
        for cmd in [
            "ENBCAL SELF",
            "ENBCAL SELF,1281",
            "ENBCAL EXTNL",
            "ENBCAL EXTNL,1281",
            "ENBCAL SPECIAL",
            "ENBCAL SPECIAL,1281",
            "CLRMEM SELF",
            "SRCE_CAL?",
            "*CAL?",
            "CAL?",
            "CAL? 10.0000000",
            "CAL? -10.0000000",
            "CAL? 1.000000000E4",
            "EXITCAL",
            "EXITCAL \"122827\"",
            "EXT_DUE?",
            "INPUT FRONT",
            "INPUT CH_A",
            "DCV 10,RESL7,FAST_OFF,FILT_ON",
            "ACV 10,RESL6,ACCP,FILT100HZ,TFER_ON",
            "OHMS 1E7,RESL7,FAST_OFF,FILT_ON,LOI_OFF,FWR",
            "TRUE_OHMS 10,RESL7,FAST_OFF,FILT_ON",
            "HI_OHMS 1E8,FILT_ON,RESL6,FWR",
            "SELFCORR ON",
            "*TST?",
            "*OPC?",
            "EXQ?",
            "DDQ?",
        ] {
            assert!(
                check_gate(cmd, d1281_cal).is_ok(),
                "expected `{cmd}` to pass MeterDatron1281CalUnlocked"
            );
        }

        // Blocked in ReadOnly and VerificationOutput
        for cmd in [
            "ENBCAL SELF,1281",
            "ENBCAL EXTNL,1281",
            "*CAL?",
            "SRCE_CAL?",
            "CLRMEM SELF",
            "CAL?",
            "EXITCAL",
        ] {
            assert!(check_gate(cmd, ro).is_err(), "`{cmd}` must fail ReadOnly");
            assert!(
                check_gate(cmd, verif).is_err(),
                "`{cmd}` must fail VerificationOutput"
            );
        }

        // Blocked even inside MeterDatron1281CalUnlocked
        for cmd in [
            "ENBCAL EXT,1281",
            "ENBCAL ALL,1281",
            "ENBCAL OFF",
            "ENBCAL INVALID,1281",
            "CLRMEM ALL",
            "CLRMEM EXT",
            "CALSEAL",
            "ZERO?",
            "CAL",
            "CAL 10.0",
            "FORMAT ALL",
            "OUT 10 V",
            "O1F0R5M+10.0=",
        ] {
            assert!(
                check_gate(cmd, d1281_cal).is_err(),
                "`{cmd}` must be refused in MeterDatron1281CalUnlocked"
            );
        }
    }

    #[test]
    fn dynamic_protection_envelope_respects_downstream_driver_and_hv_interlock() {
        let nvm_env = ProtectionEnvelope {
            max_dc_volts: Some(30.0),
            max_ac_volts_rms: None,
            max_ac_volt_hz: None,
            max_dc_amps: None,
            max_ac_amps_rms: None,
            label: "Keithley 182".into(),
        };
        let d1281_env = ProtectionEnvelope {
            max_dc_volts: Some(1000.0),
            max_ac_volts_rms: Some(1000.0),
            max_ac_volt_hz: Some(3.0e7),
            max_dc_amps: Some(1.05),
            max_ac_amps_rms: Some(1.05),
            label: "Datron 1281".into(),
        };

        let verif_lv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let verif_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };
        let ext_hv = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_42v: true,
        };

        // Keithley 182 envelope blocks 50 V DC even though <= 100 V HV interlock
        assert!(check_gate_with_envelope("OUT 10 V", verif_lv, Some(&nvm_env)).is_ok());
        assert!(check_gate_with_envelope("OUT 50 V", verif_lv, Some(&nvm_env)).is_err());

        // Datron 1281 envelope allows 1000 V ACV when HV interlock is unlocked,
        // still enforces >100 V HV interlock when locked, and protects F2 (1.6 A fast-acting fuse)
        // by blocking direct current > 1.05 A on both Fluke OUT and Datron R2D2 commands!
        assert!(
            check_gate_with_envelope("OUT 1000 V, 1000 HZ", verif_lv, Some(&d1281_env)).is_err()
        );
        assert!(
            check_gate_with_envelope("OUT 1000 V, 1000 HZ", verif_hv, Some(&d1281_env)).is_ok()
        );
        assert!(check_gate_with_envelope("OUT 1.0 A", verif_lv, Some(&d1281_env)).is_ok());
        assert!(check_gate_with_envelope("OUT 1.9 A", verif_lv, Some(&d1281_env)).is_err());
        assert!(
            check_gate_with_envelope("OUT 1.9 A, 1000 HZ", verif_lv, Some(&d1281_env)).is_err()
        );

        // Datron 4708/4808 R2D2 commands must enforce the exact same downstream ProtectionEnvelope:
        assert!(check_gate_with_envelope("F2R5M1.0=", ext_hv, Some(&d1281_env)).is_ok());
        assert!(check_gate_with_envelope("F2R5M1.9=", ext_hv, Some(&d1281_env)).is_err());
        assert!(check_gate_with_envelope("F3R5M1.9H1000=", ext_hv, Some(&d1281_env)).is_err());
        assert!(check_gate_with_envelope("F2R6A1=", ext_hv, Some(&d1281_env)).is_err());
        assert!(check_gate_with_envelope("F0R7M50=", ext_hv, Some(&nvm_env)).is_err());
        assert!(check_gate_with_envelope("F0R6M10=", ext_hv, Some(&nvm_env)).is_ok());

        // Stateful Datron R2D2 checks across split writes (`F2=` then `R5M1.9=`):
        let mut st = DatronSessionGateState::default();
        assert!(
            check_datron_r2d2_stateful_with_envelope("F2=", ext_hv, &mut st, Some(&d1281_env))
                .is_ok()
        );
        assert!(check_datron_r2d2_stateful_with_envelope(
            "R5M1.0=",
            ext_hv,
            &mut st,
            Some(&d1281_env)
        )
        .is_ok());
        assert!(check_datron_r2d2_stateful_with_envelope(
            "M1.9=",
            ext_hv,
            &mut st,
            Some(&d1281_env)
        )
        .is_err());
        assert!(check_datron_r2d2_stateful_with_envelope(
            "O0=",
            WriteGateMode::ReadOnly,
            &mut st,
            Some(&d1281_env)
        )
        .is_ok());

        // ReadOnly & FORMAT ALL remain unconditionally blocked
        assert!(
            check_gate_with_envelope("OUT 1 V", WriteGateMode::ReadOnly, Some(&d1281_env)).is_err()
        );
        assert!(check_gate_with_envelope("FORMAT ALL", verif_hv, Some(&d1281_env)).is_err());
        assert!(
            check_gate_with_envelope("STBY", WriteGateMode::ReadOnly, Some(&d1281_env)).is_ok()
        );
    }

    #[test]
    fn fluke5440b_gate_enforces_hv_and_cal_boundaries() {
        let ro = WriteGateMode::ReadOnly;
        let verif_lv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let verif_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };
        let cal_lv = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: false,
        };

        for cmd in ["GVRS", "GSTS", "GERR", "GOUT", "GDNG", "GSPB", "STBY"] {
            assert!(check_gate(cmd, ro).is_ok(), "`{cmd}` must pass ReadOnly");
        }
        assert!(check_gate("SOUT 10", ro).is_err());
        assert!(check_gate("OPER", ro).is_err());

        for cmd in [
            "SOUT 0", "SOUT 10", "SOUT -22", "OPER", "STBY", "RESET", "ISNS", "ESNS", "IGRD",
            "EGRD", "DIVY", "DIVN", "BSTO",
        ] {
            assert!(
                check_gate(cmd, verif_lv).is_ok(),
                "`{cmd}` must pass LV verif"
            );
        }
        // >±42 V HV interlock on SOUT
        assert!(check_gate("SOUT 100", verif_lv).is_err());
        assert!(check_gate("SOUT -1000", verif_lv).is_err());
        assert!(check_gate("SOUT 100", verif_hv).is_ok());
        assert!(check_gate("SOUT -1000", verif_hv).is_ok());
        // Out of instrument range (>1100 V) blocked
        assert!(check_gate("SOUT 1200", verif_hv).is_err());

        // Calibration & self-test commands blocked in VerificationOutput, allowed in CalibrationUnlocked
        for cmd in [
            "CALI", "CALE", "CSTD 10", "CNUL", "CSKP", "TSTA", "TSTD", "TSTH",
        ] {
            assert!(
                check_gate(cmd, verif_hv).is_err(),
                "`{cmd}` must be blocked in Verif"
            );
            assert!(
                check_gate(cmd, cal_lv).is_ok(),
                "`{cmd}` must pass CalUnlocked"
            );
        }
    }

    #[test]
    fn fluke5450a_gate_protects_earom_entry_commands() {
        let ro = WriteGateMode::ReadOnly;
        let verif = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        };
        let ext = WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_42v: false,
        };
        let console = WriteGateMode::InteractiveConsole {
            allow_hv_above_42v: false,
        };
        let cal = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_42v: false,
        };

        // ReadOnly permits STAT;, VALUE;, ?;, and emergency OPEN;
        for cmd in ["STAT;", "STATUS;", "VALUE;", "?;", "OPEN;"] {
            assert!(check_gate(cmd, ro).is_ok(), "`{cmd}` must pass ReadOnly");
        }
        assert!(is_emergency_safe_command("OPEN;"));
        assert!(is_emergency_safe_command("OPEN"));

        // VerificationOutput & ExtendedStandardOutput allow resistance output & terminal controls
        for cmd in [
            "OUTPUT 1.000000E+04;",
            "SHORT;",
            "OPEN;",
            "CLEAR;",
            "2 WIRE COMP ON;",
            "2 WIRE COMP OFF;",
            "EXT GUARD ON;",
            "EXT GUARD OFF;",
            "STAT;",
            "VALUE;",
        ] {
            assert!(check_gate(cmd, verif).is_ok(), "`{cmd}` must pass Verif");
            assert!(check_gate(cmd, ext).is_ok(), "`{cmd}` must pass Ext");
        }

        // EAROM-capable ENTRY / ENTER / DELETE / PERSONALITY MUST be blocked everywhere except CalibrationUnlocked
        for cmd in [
            "ENTRY MODE;",
            "ENTRY 10000.05;",
            "ENTER;",
            "DELETE;",
            "PERSONALITY 5450A;",
        ] {
            assert!(check_gate(cmd, ro).is_err(), "`{cmd}` must fail ReadOnly");
            assert!(check_gate(cmd, verif).is_err(), "`{cmd}` must fail Verif");
            assert!(check_gate(cmd, ext).is_err(), "`{cmd}` must fail Ext");
            assert!(
                check_gate(cmd, console).is_ok(),
                "`{cmd}` must pass InteractiveConsole (unfiltered manual console)"
            );
            assert!(
                check_gate(cmd, cal).is_ok(),
                "`{cmd}` must pass CalibrationUnlocked"
            );
        }
    }

    #[test]
    fn interactive_console_never_blocks_and_bridge_stateful_allows_m_commands() {
        let console = WriteGateMode::InteractiveConsole {
            allow_hv_above_42v: false,
        };
        let mut st = DatronSessionGateState::default();
        for cmd in [
            "M80",
            "M10",
            "OUT 1000 V",
            "CAL_STORE",
            "FORMAT ALL",
            "F0R8M+1000=",
        ] {
            assert!(
                check_gate(cmd, console).is_ok(),
                "InteractiveConsole must never block `{cmd}`"
            );
            assert!(
                check_datron_r2d2_stateful(cmd, console, &mut st).is_ok(),
                "InteractiveConsole stateful check must never block `{cmd}`"
            );
        }

        let bm = WriteGateMode::BridgeMeasurement;
        for cmd in [
            "Q",
            "S",
            "I5.000",
            "T8",
            "A10.000000",
            "B10.000055",
            "M10",
            "J10",
        ] {
            assert!(
                check_datron_r2d2_stateful(cmd, bm, &mut st).is_ok(),
                "BridgeMeasurement stateful check must allow MIL 6010B command `{cmd}`"
            );
        }
    }

    #[test]
    fn bridge_measurement_mode_allows_mil6010b_without_datron_interlock() {
        let bm = WriteGateMode::BridgeMeasurement;
        for cmd in [
            "Q",
            "S",
            "L",
            "R",
            "I5.000",
            "I200.000",
            "T8",
            "A1.000000",
            "B10.000000",
            "M64",
            "M10",
            "J10",
            "Y10",
            "Z",
            "X",
            "O",
        ] {
            assert!(
                check_gate(cmd, bm).is_ok(),
                "`{cmd}` must pass BridgeMeasurement mode"
            );
        }
        for blocked in [
            "C",
            "FORMAT ALL",
            "CAL_STORE",
            "OUT 1000 V, 0 HZ",
            "O1F0R8M1000=",
            "M0",
            "I-5.0",
        ] {
            assert!(
                check_gate(blocked, bm).is_err(),
                "`{blocked}` must be blocked in BridgeMeasurement mode"
            );
        }
    }

    #[test]
    fn zero_null_commands_allowed_and_refusal_omits_hv_debug_struct() {
        let ver = WriteGateMode::VerificationOutput {
            allow_hv_above_42v: true,
        };
        for cmd in [
            "MATH OFF",
            "MATH NULL",
            "RMATH OFFSET",
            "SUB_C OFF",
            "SUB_C ON",
            "C LAST_RDG",
            "C?",
            ":SENS:VOLT:DC:REF:ACQ",
            ":SENS:VOLT:DC:REF:STAT ON",
            ":SENS:VOLT:DC:REF:STAT OFF",
            ":SENS:VOLT:DC:REF?",
            ":SENS:FRES:REF:ACQ",
            ":SENS:FRES:REF:STAT ON",
            ":SENS:FRES:REF?",
        ] {
            assert!(
                check_gate(cmd, ver).is_ok(),
                "`{cmd}` must pass Verification mode"
            );
        }
        // Non-HV refusal must render human-readable mode without leaking `allow_hv_above_42v`
        let err = check_gate("CAL_STORE", ver).unwrap_err().to_string();
        assert!(
            !err.contains("allow_hv_above_42v") && err.contains("Verification mode"),
            "unexpected refusal formatting: {err}"
        );
    }
}
