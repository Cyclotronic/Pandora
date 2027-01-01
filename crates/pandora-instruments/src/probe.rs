//! Non-disruptive instrument configuration validation and capability-gated front-panel
//! display label support across all Pandora instrument drivers.
//!
//! Safety invariants:
//! - Every validation session opens strictly in [`WriteGateMode::ReadOnly`]: it NEVER enables
//!   outputs, NEVER modifies measurement/calibrator ranges, and NEVER alters calibration state.
//! - Optional queries (`serial`, `cal_date`) and front-panel display commands (`display_text`)
//!   are strictly gated behind explicit per-driver capability flags using only documented
//!   instrument syntax. Undocumented commands are never guessed.

use crate::datron4708::DatronModel;
use crate::smu::SmuFamily;
use pandora_transport::{EndpointConfig, GpibSession, TransportError, TransportHub, WriteGateMode};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Instrument driver family targeted by configuration validation and front-panel display labeling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstrumentProbeKind {
    Fluke57xx,
    Fluke5440B,
    Fluke5450A,
    Datron4708,
    Hp3458A,
    Hp34420a,
    Keithley182,
    Keithley2182,
    Fluke5790A,
    Keithley2001,
    Keithley2002,
    Datron1271,
    Datron1281,
    Datron4950,
    Fluke8508a,
    SiglentSdm3065x,
    Smu(SmuFamily),
}

impl InstrumentProbeKind {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Fluke57xx => "Fluke 5700A / 5720A / 5730A",
            Self::Fluke5440B => "Fluke 5440A/B Direct Voltage Calibrator",
            Self::Fluke5450A => "Fluke 5450A Resistance Calibrator",
            Self::Datron4708 => "Datron 4708 / 4808",
            Self::Hp3458A => "HP / Agilent / Keysight 3458A",
            Self::Hp34420a => "HP / Agilent / Keysight 34420A",
            Self::Keithley182 => "Keithley Model 182 / 182-M",
            Self::Keithley2182 => "Keithley Model 2182 / 2182A",
            Self::Fluke5790A => "Fluke 5790A / 5790B",
            Self::Keithley2001 => "Keithley Model 2001",
            Self::Keithley2002 => "Keithley Model 2002",
            Self::Datron1271 => "Datron / Wavetek 1271",
            Self::Datron1281 => "Datron / Wavetek 1281",
            Self::Datron4950 => "Datron / Wavetek 4950",
            Self::Fluke8508a => "Fluke 8508A",
            Self::SiglentSdm3065x => "Siglent SDM3065X",
            Self::Smu(f) => f.short_label(),
        }
    }

    /// Explicit, documented capability flags for this instrument driver.
    pub const fn capabilities(self) -> InstrumentProbeCapabilities {
        match self {
            Self::Fluke57xx => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: true,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Fluke5440B => InstrumentProbeCapabilities {
                id_query: "GVRS",
                supports_serial: false,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Fluke5450A => InstrumentProbeCapabilities {
                id_query: "STAT;",
                supports_serial: false,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Datron4708 => InstrumentProbeCapabilities {
                id_query: "V3=",
                supports_serial: false,
                supports_cal_date: true,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Hp3458A => InstrumentProbeCapabilities {
                id_query: "ID?",
                supports_serial: false,
                supports_cal_date: true,
                supports_display_text: true,
                max_display_chars: 16,
            },
            Self::Hp34420a => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: true,
                supports_display_text: true,
                max_display_chars: 12,
            },
            Self::Keithley182 => InstrumentProbeCapabilities {
                id_query: "U0X",
                supports_serial: false,
                supports_cal_date: true,
                supports_display_text: true,
                max_display_chars: 16,
            },
            Self::Keithley2182 => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: true,
                supports_display_text: true,
                max_display_chars: 12,
            },
            Self::Fluke5790A => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: true,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Keithley2001 => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: true,
                supports_display_text: true,
                max_display_chars: 20,
            },
            Self::Keithley2002 => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: true,
                supports_display_text: true,
                max_display_chars: 20,
            },
            Self::Datron1271 => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Datron1281 => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Datron4950 => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Fluke8508a => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::SiglentSdm3065x => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Smu(SmuFamily::Keithley2400) | Self::Smu(SmuFamily::Keithley2450Series) => {
                InstrumentProbeCapabilities {
                    id_query: "*IDN?",
                    supports_serial: true,
                    supports_cal_date: true,
                    supports_display_text: true,
                    max_display_chars: 20,
                }
            }
            Self::Smu(SmuFamily::Keithley6430 | SmuFamily::KeithleyElectrometer) => {
                InstrumentProbeCapabilities {
                    id_query: "*IDN?",
                    supports_serial: true,
                    supports_cal_date: false,
                    supports_display_text: true,
                    max_display_chars: 20,
                }
            }
            Self::Smu(SmuFamily::Keithley2600Series | SmuFamily::KeysightU2722A) => {
                InstrumentProbeCapabilities {
                    id_query: "*IDN?",
                    supports_serial: true,
                    supports_cal_date: false,
                    supports_display_text: false,
                    max_display_chars: 0,
                }
            }
            Self::Smu(SmuFamily::Hp4142B) => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: false,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
            Self::Smu(SmuFamily::Keithley236 | SmuFamily::Keithley237 | SmuFamily::Keithley238) => {
                InstrumentProbeCapabilities {
                    id_query: "U0X",
                    supports_serial: false,
                    supports_cal_date: false,
                    supports_display_text: false,
                    max_display_chars: 0,
                }
            }
            Self::Smu(SmuFamily::ExternalDmm) => InstrumentProbeCapabilities {
                id_query: "*IDN?",
                supports_serial: true,
                supports_cal_date: false,
                supports_display_text: false,
                max_display_chars: 0,
            },
        }
    }
}

/// Per-driver capability flags governing non-disruptive validation queries and display labeling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstrumentProbeCapabilities {
    pub id_query: &'static str,
    pub supports_serial: bool,
    pub supports_cal_date: bool,
    pub supports_display_text: bool,
    pub max_display_chars: usize,
}

/// Structured outcome of a non-disruptive `Test / Validate Configuration` probe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstrumentValidationResult {
    pub ok: bool,
    pub kind: InstrumentProbeKind,
    pub endpoint_label: String,
    pub id_query: String,
    pub supports_serial: bool,
    pub supports_cal_date: bool,
    pub supports_display_text: bool,
    pub max_display_chars: usize,
    pub raw_id: String,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    pub last_cal_date: Option<String>,
    pub fallback_used: bool,
    pub display_label_written: Option<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

impl InstrumentValidationResult {
    fn base(kind: InstrumentProbeKind, endpoint: &EndpointConfig) -> Self {
        let caps = kind.capabilities();
        Self {
            ok: false,
            kind,
            endpoint_label: endpoint
                .format_bus_target(kind.display_name(), kind == InstrumentProbeKind::Hp3458A),
            id_query: caps.id_query.to_string(),
            supports_serial: caps.supports_serial,
            supports_cal_date: caps.supports_cal_date,
            supports_display_text: caps.supports_display_text,
            max_display_chars: caps.max_display_chars,
            raw_id: String::new(),
            model: None,
            serial: None,
            firmware: None,
            last_cal_date: None,
            fallback_used: false,
            display_label_written: None,
            warnings: Vec::new(),
            error: None,
        }
    }

    /// Concise one-line summary suitable for GUI pills, Web UI badges, and CLI/TUI output.
    pub fn summary_line(&self) -> String {
        if !self.ok {
            return format!(
                "FAIL ({}): {}",
                self.endpoint_label,
                self.error.as_deref().unwrap_or("unreachable")
            );
        }
        let mut parts = Vec::new();
        if let Some(m) = self.model.as_deref().filter(|s| !s.is_empty()) {
            parts.push(m.to_string());
        } else if !self.raw_id.is_empty() {
            parts.push(self.raw_id.clone());
        }
        if let Some(sn) = self.serial.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("S/N {sn}"));
        }
        if let Some(fw) = self.firmware.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("FW {fw}"));
        }
        if let Some(cd) = self.last_cal_date.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("Cal {cd}"));
        }
        if let Some(lbl) = self
            .display_label_written
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("DISP '{lbl}'"));
        }
        if parts.is_empty() {
            format!("OK ({})", self.endpoint_label)
        } else {
            format!("OK: {}", parts.join(" | "))
        }
    }
}

/// Sanitizes an operator-configured display label for front-panel display commands:
/// strips control characters, quotes, and semicolons, trims whitespace, and truncates to
/// `max_chars` ASCII characters. Returns `None` if empty or `max_chars == 0`.
pub fn sanitize_display_label(label: &str, max_chars: usize) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let cleaned: String = label
        .chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '\'' && *c != '"' && *c != ';')
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Builds the exact documented command(s) to write a sanitized label to the instrument's
/// front-panel display, or `None` if the driver does not support display text.
pub fn build_display_label_commands(
    kind: InstrumentProbeKind,
    label: &str,
) -> Option<(String, Vec<String>)> {
    let caps = kind.capabilities();
    if !caps.supports_display_text {
        return None;
    }
    let clean = sanitize_display_label(label, caps.max_display_chars)?;
    let cmds = match kind {
        InstrumentProbeKind::Hp3458A => vec![format!("DISP MSG,'{clean}'")],
        InstrumentProbeKind::Keithley182 => vec![format!("A1,'{clean}'X")],
        InstrumentProbeKind::Keithley2002
        | InstrumentProbeKind::Keithley2182
        | InstrumentProbeKind::Smu(
            SmuFamily::Keithley2400 | SmuFamily::Keithley6430 | SmuFamily::KeithleyElectrometer,
        ) => vec![
            format!(":DISP:WIND1:TEXT:DATA '{clean}'"),
            ":DISP:WIND1:TEXT:STAT ON".to_string(),
        ],
        _ => return None,
    };
    Some((clean, cmds))
}

/// Builds the exact documented command(s) to restore the instrument's normal front-panel display,
/// or `None` if the driver does not support display text.
pub fn build_display_restore_commands(kind: InstrumentProbeKind) -> Option<Vec<String>> {
    if !kind.capabilities().supports_display_text {
        return None;
    }
    match kind {
        InstrumentProbeKind::Hp3458A => Some(vec!["DISP ON".to_string()]),
        InstrumentProbeKind::Keithley182 => Some(vec!["A0X".to_string()]),
        InstrumentProbeKind::Keithley2002
        | InstrumentProbeKind::Keithley2182
        | InstrumentProbeKind::Smu(
            SmuFamily::Keithley2400 | SmuFamily::Keithley6430 | SmuFamily::KeithleyElectrometer,
        ) => Some(vec![":DISP:WIND1:TEXT:STAT OFF".to_string()]),
        _ => None,
    }
}

/// Writes a front-panel display label over an existing session (strictly capability-gated).
/// Returns `Ok(Some(sanitized_label))` if written, `Ok(None)` if unsupported or empty.
pub fn write_display_label(
    kind: InstrumentProbeKind,
    session: &mut dyn GpibSession,
    label: &str,
    timeout: Duration,
) -> Result<Option<String>, TransportError> {
    let Some((clean, cmds)) = build_display_label_commands(kind, label) else {
        return Ok(None);
    };
    for cmd in &cmds {
        session.write(cmd, timeout)?;
    }
    Ok(Some(clean))
}

/// Restores normal front-panel display over an existing session (`DISP ON` / `:DISP:WIND1:TEXT:STAT OFF`).
pub fn restore_display_normal(
    kind: InstrumentProbeKind,
    session: &mut dyn GpibSession,
    timeout: Duration,
) -> Result<bool, TransportError> {
    let Some(cmds) = build_display_restore_commands(kind) else {
        return Ok(false);
    };
    for cmd in &cmds {
        session.write(cmd, timeout)?;
    }
    Ok(true)
}

/// Opens a read-only session to `endpoint` and restores the instrument's normal front-panel display.
pub fn restore_endpoint_display(
    hub: &TransportHub,
    kind: InstrumentProbeKind,
    endpoint: &EndpointConfig,
    timeout: Duration,
) -> Result<bool, TransportError> {
    if !kind.capabilities().supports_display_text {
        return Ok(false);
    }
    let t = timeout.max(Duration::from_secs(2));
    let target = if kind == InstrumentProbeKind::Hp3458A {
        "restore_display_3458a"
    } else {
        "restore_display"
    };
    let mut session =
        hub.open_session_with_timeout(target, endpoint.clone(), WriteGateMode::ReadOnly, t)?;
    if kind == InstrumentProbeKind::Hp3458A {
        let _ = session.clear();
        let _ = session.write("END ALWAYS", t);
        let _ = session.write("TARM HOLD", t);
    }
    let restored = restore_display_normal(kind, session.as_mut(), t)?;
    if kind == InstrumentProbeKind::Hp3458A {
        let _ = session.write("TARM AUTO", t);
    }
    let _ = session.go_local();
    Ok(restored)
}

fn parse_scpi_idn(raw: &str) -> (Option<String>, Option<String>, Option<String>) {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    let model = match (parts.first(), parts.get(1)) {
        (Some(mfr), Some(mdl)) if !mfr.is_empty() && !mdl.is_empty() => {
            Some(format!("{mfr} {mdl}"))
        }
        (Some(mfr), _) if !mfr.is_empty() => Some((*mfr).to_string()),
        _ => None,
    };
    let serial = parts
        .get(2)
        .copied()
        .filter(|s| !s.is_empty() && *s != "0")
        .map(ToString::to_string);
    let firmware = parts
        .get(3)
        .copied()
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    (model, serial, firmware)
}

/// Non-disruptive `Test / Validate Configuration` probe for any supported Pandora instrument.
///
/// Opens a strictly `WriteGateMode::ReadOnly` transport session, queries identity / serial /
/// last calibration date per the driver's explicit capability flags, falls back cleanly when
/// optional queries are unavailable, and optionally writes `display_label` to the front panel
/// when `capabilities.supports_display_text` is true.
pub fn validate_instrument_endpoint(
    hub: &TransportHub,
    kind: InstrumentProbeKind,
    endpoint: &EndpointConfig,
    display_label: Option<&str>,
    timeout: Duration,
) -> InstrumentValidationResult {
    let mut out = InstrumentValidationResult::base(kind, endpoint);
    let caps = kind.capabilities();
    let t = timeout.max(Duration::from_secs(2));
    let base_label = if kind == InstrumentProbeKind::Hp3458A {
        "validate_3458a"
    } else {
        "validate_instrument"
    };
    let target_name = endpoint.format_bus_target(base_label, false);

    let mut session = match hub.open_session_with_timeout(
        &target_name,
        endpoint.clone(),
        WriteGateMode::ReadOnly,
        t,
    ) {
        Ok(s) => s,
        Err(e) => {
            out.error = Some(format!("Transport connect failed: {e}"));
            return out;
        }
    };

    match kind {
        InstrumentProbeKind::Hp3458A => {
            let is_sim = matches!(endpoint, EndpointConfig::Simulated { .. });
            let _ = session.clear();
            if !is_sim {
                std::thread::sleep(Duration::from_millis(30));
            }
            if let Err(e) = session
                .write("END ALWAYS", t)
                .and_then(|_| session.write("TARM HOLD", t))
                .and_then(|_| session.write("OFORMAT ASCII", t))
                .and_then(|_| session.write("QFORMAT NORM", t))
            {
                out.error = Some(format!("HP 3458A framing setup failed: {e}"));
                return out;
            }
            match session.write("ID?", t).and_then(|_| {
                let mut found = None;
                for _ in 0..4 {
                    let raw = session.read_to_eoi(t)?;
                    let trimmed = raw.trim().to_string();
                    if trimmed.to_ascii_uppercase().contains("3458") {
                        found = Some(trimmed);
                        break;
                    }
                    if trimmed.parse::<f64>().is_ok() {
                        continue;
                    }
                    found = Some(trimmed);
                    break;
                }
                found.ok_or(TransportError::Timeout(t))
            }) {
                Ok(id) => {
                    out.raw_id = id.clone();
                    out.model = Some(id.clone());
                    if !id.to_ascii_uppercase().contains("3458") {
                        out.warnings
                            .push(format!("Unexpected ID? reply '{id}' (expected HP3458A)"));
                    }
                    out.ok = true;
                }
                Err(e) => {
                    out.error = Some(format!("ID? query failed: {e}"));
                    return out;
                }
            }
            match session.query("REV?", t) {
                Ok(raw_rev) => {
                    let rev = raw_rev
                        .trim()
                        .strip_prefix("REV ")
                        .or_else(|| raw_rev.trim().strip_prefix("REV"))
                        .unwrap_or(raw_rev.trim())
                        .trim()
                        .to_string();
                    if !rev.is_empty() {
                        out.firmware = Some(rev);
                    }
                }
                Err(e) => {
                    out.fallback_used = true;
                    out.warnings.push(format!("REV? unavailable: {e}"));
                }
            }
            match session.query("CALSTR?", t) {
                Ok(raw_cal) => {
                    let cleaned = raw_cal
                        .trim()
                        .strip_prefix("CALSTR ")
                        .or_else(|| raw_cal.trim().strip_prefix("CALSTR"))
                        .unwrap_or(raw_cal.trim())
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .trim()
                        .to_string();
                    if !cleaned.is_empty() {
                        out.last_cal_date = Some(cleaned);
                    }
                }
                Err(e) => {
                    out.fallback_used = true;
                    out.warnings.push(format!("CALSTR? unavailable: {e}"));
                }
            }
        }
        InstrumentProbeKind::Fluke5440B => match session.query("GVRS", t) {
            Ok(raw) => {
                let ver = raw.trim().to_string();
                out.raw_id = ver.clone();
                if ver.is_empty() {
                    out.error = Some("Fluke 5440A/B GVRS returned empty response".to_string());
                    return out;
                }
                out.ok = true;
                out.model = Some("Fluke 5440A/B".to_string());
                out.firmware = Some(format!("FW {ver}"));
                if let Ok(st_raw) = session.query("GSTS", t) {
                    if let Ok(st) = crate::fluke5440b::Fluke5440bSetupStatus::parse(&st_raw) {
                        out.firmware = Some(format!(
                            "FW {ver} ({}, {}, {})",
                            if st.operate { "OPER" } else { "STBY" },
                            if st.internal_sense { "ISNS" } else { "ESNS" },
                            if st.divider_on { "DIV" } else { "OUT" }
                        ));
                    }
                }
            }
            Err(e) => {
                out.error = Some(format!("Fluke 5440A/B GVRS query failed: {e}"));
                return out;
            }
        },
        InstrumentProbeKind::Fluke5450A => match session.query("STAT;", t) {
            Ok(raw) => {
                out.raw_id = raw.trim().to_string();
                match crate::fluke5450a::Fluke5450aStatus::parse(&raw) {
                    Ok(st) => {
                        out.ok = true;
                        let pers = if st.personality.is_empty() {
                            "5450A"
                        } else {
                            st.personality.as_str()
                        };
                        out.model = Some(format!("Fluke 5450A ({pers})"));
                        out.firmware = Some(format!(
                            "CalSwitch={} 2WComp={} ExtGuard={}",
                            st.cal_switch.label(),
                            if st.two_wire_comp { "ON" } else { "OFF" },
                            if st.ext_guard { "ON" } else { "OFF" }
                        ));
                    }
                    Err(e) => {
                        out.error = Some(format!("Fluke 5450A STAT; parse failed: {e}"));
                        return out;
                    }
                }
            }
            Err(e) => {
                out.error = Some(format!("Fluke 5450A STAT; query failed: {e}"));
                return out;
            }
        },
        InstrumentProbeKind::Datron4708 => {
            let is_sim = matches!(endpoint, EndpointConfig::Simulated { .. });
            let _ = session.clear();
            if !is_sim {
                std::thread::sleep(Duration::from_millis(30));
            }
            if let Err(e) = session
                .write("K0=", t)
                .and_then(|_| session.write("L0=", t))
                .and_then(|_| session.write("Q2=", t))
            {
                out.error = Some(format!("Datron R2D2 framing setup failed: {e}"));
                return out;
            }
            match session.query("V3=", t) {
                Ok(v3) => {
                    let fw = v3.trim().to_string();
                    out.raw_id = fw.clone();
                    out.firmware = Some(fw.clone());
                    if let Some(m) = DatronModel::try_from_firmware_v3(&fw) {
                        out.model = Some(m.display_name().to_string());
                    } else {
                        out.model = Some("Datron 4708/4808".to_string());
                        out.warnings
                            .push(format!("Unrecognized Datron V3= firmware string '{fw}'"));
                    }
                    out.ok = true;
                }
                Err(e) => {
                    // Fallback: check IEEE-488 serial poll to confirm link health
                    match session.read_stb() {
                        Ok(stb) => {
                            out.ok = true;
                            out.fallback_used = true;
                            out.model = Some("Datron (Serial Poll OK)".to_string());
                            out.raw_id = format!("STB=0x{stb:02X}");
                            out.warnings
                                .push(format!("V3= failed ({e}); confirmed via STB=0x{stb:02X}"));
                        }
                        Err(_) => {
                            out.error = Some(format!("Datron V3= query failed: {e}"));
                            return out;
                        }
                    }
                }
            }
            if out.ok {
                match session.query("X8=", t) {
                    Ok(x8) => {
                        let stamp = x8.trim().to_string();
                        if !stamp.is_empty() {
                            out.last_cal_date = Some(stamp);
                        }
                    }
                    Err(e) => {
                        out.fallback_used = true;
                        out.warnings.push(format!("X8= cal stamp unavailable: {e}"));
                    }
                }
            }
        }
        InstrumentProbeKind::Keithley182 => match session.query("U0X", t) {
            Ok(raw) => {
                let trimmed = raw.trim().to_string();
                out.raw_id = trimmed.clone();
                if let Ok(id) = crate::keithley182::parse_u0_status_reply(&trimmed) {
                    out.model = Some(format!("{} {}", id.manufacturer, id.model));
                } else {
                    out.model = Some(trimmed);
                }
                if let Ok(fw) = session.query("U2X", t) {
                    let fw_clean = fw.trim().to_string();
                    if !fw_clean.is_empty() {
                        out.firmware = Some(fw_clean);
                    }
                }
                if let Ok(msg) = session.query("U14X", t) {
                    let msg_clean = msg.trim().to_string();
                    if !msg_clean.is_empty() {
                        out.last_cal_date = Some(msg_clean);
                    }
                }
                out.ok = true;
            }
            Err(e) => {
                out.error = Some(format!("Keithley 182 U0X query failed: {e}"));
                return out;
            }
        },
        InstrumentProbeKind::Smu(SmuFamily::Keithley237) => match session.query("U0X", t) {
            Ok(raw) => {
                let trimmed = raw.trim().to_string();
                out.raw_id = trimmed.clone();
                if let Some((mdl, fw)) = crate::smu::keithley237::parse_u0_idn(&trimmed) {
                    out.model = Some(format!("Keithley {mdl}"));
                    out.firmware = Some(fw);
                } else {
                    out.model = Some(trimmed);
                }
                out.ok = true;
            }
            Err(e) => {
                out.error = Some(format!("Keithley 237 U0X query failed: {e}"));
                return out;
            }
        },
        InstrumentProbeKind::Fluke57xx
        | InstrumentProbeKind::Hp34420a
        | InstrumentProbeKind::Keithley2182
        | InstrumentProbeKind::Fluke5790A
        | InstrumentProbeKind::Keithley2001
        | InstrumentProbeKind::Keithley2002
        | InstrumentProbeKind::Datron1271
        | InstrumentProbeKind::Datron1281
        | InstrumentProbeKind::Datron4950
        | InstrumentProbeKind::Fluke8508a
        | InstrumentProbeKind::SiglentSdm3065x
        | InstrumentProbeKind::Smu(_) => {
            match session.query("*IDN?", t) {
                Ok(raw) => {
                    let trimmed = raw.trim().to_string();
                    out.raw_id = trimmed.clone();
                    let (model, serial, firmware) = parse_scpi_idn(&trimmed);
                    out.model = model;
                    if caps.supports_serial {
                        out.serial = serial;
                    }
                    out.firmware = firmware;
                    out.ok = true;
                }
                Err(e) => {
                    // Fallback: try *STB? to distinguish link-alive from unreachable
                    match session.query("*STB?", t) {
                        Ok(stb) => {
                            out.ok = true;
                            out.fallback_used = true;
                            out.raw_id = format!("*STB?={}", stb.trim());
                            out.model = Some(format!("{} (STB fallback)", kind.display_name()));
                            out.warnings.push(format!(
                                "*IDN? failed ({e}); link confirmed via *STB?={}",
                                stb.trim()
                            ));
                        }
                        Err(_) => {
                            out.error = Some(format!("*IDN? query failed: {e}"));
                            return out;
                        }
                    }
                }
            }

            if out.ok && caps.supports_cal_date {
                let cal_cmd = match kind {
                    InstrumentProbeKind::Fluke57xx => Some("CAL_DATE? CAL"),
                    InstrumentProbeKind::Fluke5790A => Some("CAL_DATE? AC, ACTIVE"),
                    InstrumentProbeKind::Keithley2002
                    | InstrumentProbeKind::Keithley2182
                    | InstrumentProbeKind::Smu(SmuFamily::Keithley2400) => Some(":CAL:PROT:DATE?"),
                    _ => None,
                };
                if let Some(cmd) = cal_cmd {
                    match session.query(cmd, t) {
                        Ok(raw_cal) => {
                            let cleaned = raw_cal.trim().trim_matches('"').trim().to_string();
                            if !cleaned.is_empty() {
                                out.last_cal_date = Some(cleaned);
                            }
                        }
                        Err(e) => {
                            out.fallback_used = true;
                            out.warnings.push(format!("{cmd} unavailable: {e}"));
                        }
                    }
                }
            }
        }
    }

    if out.ok {
        if let Some(lbl) = display_label.map(str::trim).filter(|s| !s.is_empty()) {
            if caps.supports_display_text {
                match write_display_label(kind, session.as_mut(), lbl, t) {
                    Ok(Some(written)) => {
                        out.display_label_written = Some(written);
                    }
                    Ok(None) => {
                        out.warnings
                            .push("Display label contained no printable ASCII characters".into());
                    }
                    Err(e) => {
                        out.warnings
                            .push(format!("Display label write failed (link still OK): {e}"));
                    }
                }
            } else {
                out.warnings.push(format!(
                    "{} does not support front-panel display text commands",
                    kind.display_name()
                ));
            }
        } else if kind == InstrumentProbeKind::Hp3458A {
            // Release HP 3458A back to free-running local when not holding a display label
            let _ = session.write("TARM AUTO", t);
            let _ = session.go_local();
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
    use std::time::Duration;

    #[test]
    fn capability_flags_never_claim_unsupported_display_text() {
        assert!(
            !InstrumentProbeKind::Fluke57xx
                .capabilities()
                .supports_display_text
        );
        assert!(
            !InstrumentProbeKind::Datron4708
                .capabilities()
                .supports_display_text
        );
        assert!(
            !InstrumentProbeKind::Fluke5790A
                .capabilities()
                .supports_display_text
        );
        assert!(
            InstrumentProbeKind::Hp3458A
                .capabilities()
                .supports_display_text
        );
        assert_eq!(
            InstrumentProbeKind::Hp3458A
                .capabilities()
                .max_display_chars,
            16
        );
        assert!(
            InstrumentProbeKind::Keithley2002
                .capabilities()
                .supports_display_text
        );
        assert_eq!(
            InstrumentProbeKind::Keithley2002
                .capabilities()
                .max_display_chars,
            20
        );
        assert!(
            !InstrumentProbeKind::Smu(SmuFamily::Keithley237)
                .capabilities()
                .supports_display_text
        );
    }

    #[test]
    fn sanitize_display_label_strips_quotes_semicolons_and_truncates() {
        assert_eq!(
            sanitize_display_label("  REF'1;\"BAD\nLABEL_EXTRA_LONG  ", 16).as_deref(),
            Some("REF1BADLABEL_EXT")
        );
        assert_eq!(sanitize_display_label("''\";;", 16), None);
        assert_eq!(sanitize_display_label("HELLO", 0), None);
    }

    #[test]
    fn validate_simulated_fluke_5720a_returns_id_and_cal_date_and_warns_on_display_label() {
        let hub = TransportHub::new();
        let ep = EndpointConfig::Simulated {
            profile: "fluke5720a".to_string(),
            pad: 1,
        };
        let res = validate_instrument_endpoint(
            &hub,
            InstrumentProbeKind::Fluke57xx,
            &ep,
            Some("CAL-1"),
            Duration::from_secs(2),
        );
        assert!(res.ok, "expected ok, got {:?}", res.error);
        assert!(res.model.as_deref().unwrap_or("").contains("5720A"));
        assert!(res.last_cal_date.is_some());
        assert!(res.display_label_written.is_none());
        assert!(res
            .warnings
            .iter()
            .any(|w| w.contains("does not support front-panel display text")));
    }

    #[test]
    fn validate_simulated_datron_4808_uses_r2d2_not_idn() {
        let hub = TransportHub::new();
        let ep = EndpointConfig::Simulated {
            profile: "4808".to_string(),
            pad: 16,
        };
        let res = validate_instrument_endpoint(
            &hub,
            InstrumentProbeKind::Datron4708,
            &ep,
            None,
            Duration::from_secs(2),
        );
        assert!(res.ok, "expected ok, got {:?}", res.error);
        assert!(res.model.as_deref().unwrap_or("").contains("4808"));
        assert!(res.firmware.as_deref().unwrap_or("").contains("890088"));
        assert!(res.last_cal_date.as_deref().unwrap_or("").contains("2025"));
    }

    #[test]
    fn validate_simulated_5790a_returns_id_and_cal_date() {
        let hub = TransportHub::new();
        let ep = EndpointConfig::Simulated {
            profile: "fluke5790a".to_string(),
            pad: 6,
        };
        let res = validate_instrument_endpoint(
            &hub,
            InstrumentProbeKind::Fluke5790A,
            &ep,
            None,
            Duration::from_secs(2),
        );
        assert!(res.ok, "expected ok, got {:?}", res.error);
        assert!(res.model.as_deref().unwrap_or("").contains("5790"));
        assert!(res.last_cal_date.is_some());
    }

    #[test]
    fn validate_simulated_3458a_writes_and_restores_display_label() {
        let hub = TransportHub::new();
        let ep = EndpointConfig::Simulated {
            profile: "hp3458a".to_string(),
            pad: 22,
        };
        let t = Duration::from_secs(2);
        let res = validate_instrument_endpoint(
            &hub,
            InstrumentProbeKind::Hp3458A,
            &ep,
            Some("REF-3458A-BENCH1_LONG"),
            t,
        );
        assert!(res.ok, "expected ok, got {:?}", res.error);
        assert_eq!(res.model.as_deref(), Some("HP3458A"));
        assert!(res.firmware.is_some());
        assert!(res.last_cal_date.as_deref().unwrap_or("").contains("2025"));
        assert_eq!(
            res.display_label_written.as_deref(),
            Some("REF-3458A-BENCH1")
        );

        // Verify write_display_label + restore_display_normal over a single ReadOnly session
        let mut session = hub
            .open_session_with_timeout("disp_test_3458a", ep.clone(), WriteGateMode::ReadOnly, t)
            .unwrap();
        session.write("END ALWAYS", t).unwrap();
        session.write("TARM HOLD", t).unwrap();
        let written = write_display_label(
            InstrumentProbeKind::Hp3458A,
            session.as_mut(),
            "SLOT 1 REF",
            t,
        )
        .unwrap();
        assert_eq!(written.as_deref(), Some("SLOT 1 REF"));
        assert_eq!(session.query("DISP?", t).unwrap().trim(), "2");

        let restored =
            restore_display_normal(InstrumentProbeKind::Hp3458A, session.as_mut(), t).unwrap();
        assert!(restored);
        assert_eq!(session.query("DISP?", t).unwrap().trim(), "1");
    }

    #[test]
    fn keithley_scpi_display_commands_build_cleanly_and_pass_readonly_gate() {
        let (clean, cmds) =
            build_display_label_commands(InstrumentProbeKind::Keithley2002, "K2002 REF '1';X")
                .unwrap();
        assert_eq!(clean, "K2002 REF 1X");
        assert_eq!(cmds.len(), 2);
        for cmd in &cmds {
            assert!(
                pandora_transport::check_gate(cmd, WriteGateMode::ReadOnly).is_ok(),
                "expected ReadOnly gate to allow {cmd}"
            );
        }
        let restore = build_display_restore_commands(InstrumentProbeKind::Keithley2002).unwrap();
        assert_eq!(restore, vec![":DISP:WIND1:TEXT:STAT OFF".to_string()]);
        assert!(pandora_transport::check_gate(&restore[0], WriteGateMode::ReadOnly).is_ok());
    }
}
