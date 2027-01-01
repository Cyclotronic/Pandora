//! Fluke 5790A self-test, calibration report (`CAL_RPT? ACTIVE|STORED|CONSTS`),
//! report parsing, and DC zero service operations.

use super::{Fluke5790ADriver, Fluke5790AError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5790ACalReportKind {
    /// `CAL_RPT? ACTIVE` — Calibration Shifts: ACTIVE vs. STORED Constants (~2–3 min on hardware).
    #[default]
    Active,
    /// `CAL_RPT? STORED` — Calibration Shifts: STORED vs. OLD Constants (~2–3 min on hardware).
    Stored,
    /// `CAL_RPT? CONSTS` — Calibration Constant List: ACTIVE / STORED / OLD (~20 s on hardware).
    Consts,
}

impl Fluke5790ACalReportKind {
    pub const fn scpi_arg(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Stored => "STORED",
            Self::Consts => "CONSTS",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE vs. STORED Shifts",
            Self::Stored => "STORED vs. OLD Shifts",
            Self::Consts => "Calibration Constants",
        }
    }

    pub const fn file_tag(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Stored => "stored",
            Self::Consts => "consts",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fluke5790ACalDateEntry {
    pub cal_type: String,
    pub active_date_temp: String,
    pub stored_date: String,
    pub old_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fluke5790ACalShiftRow {
    pub range: String,
    pub frequency: String,
    pub is_direct_cal: bool,
    pub shift_ppm: f64,
    pub shift_display: String,
    pub spec_ppm: Option<f64>,
    pub spec_display: String,
    pub pct_of_spec: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fluke5790ACalConstRow {
    pub range: String,
    pub description: String,
    pub name: String,
    pub active: f64,
    pub stored: f64,
    pub old: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Fluke5790AParsedCalReport {
    pub report_title: String,
    pub printed_on: String,
    pub serial: String,
    pub report_string: String,
    pub software_versions: String,
    pub dates: Vec<Fluke5790ACalDateEntry>,
    pub shifts: Vec<Fluke5790ACalShiftRow>,
    pub constants: Vec<Fluke5790ACalConstRow>,
    pub max_abs_pct_of_spec: Option<f64>,
    pub over_spec_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ASelfTestResult {
    pub model: String,
    pub serial: String,
    pub tst_code: i32,
    pub diag_ran: bool,
    pub elapsed_secs: f64,
    pub faults: Vec<(u16, String)>,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ACalReport {
    pub model: String,
    pub serial: String,
    #[serde(default)]
    pub kind: Fluke5790ACalReportKind,
    pub cal_date: String,
    pub report_text: String,
    #[serde(default)]
    pub parsed: Fluke5790AParsedCalReport,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ADcZeroResult {
    pub model: String,
    pub serial: String,
    pub elapsed_secs: f64,
    pub faults: Vec<(u16, String)>,
    pub passed: bool,
}

fn parse_5790_value_unit_to_ppm(val_tok: &str, unit_tok: &str) -> Option<(f64, String)> {
    let v = val_tok.parse::<f64>().ok()?;
    if !v.is_finite() {
        return None;
    }
    if unit_tok.eq_ignore_ascii_case("ppm") {
        Some((v, format!("{val_tok} ppm")))
    } else if unit_tok == "%" || unit_tok.eq_ignore_ascii_case("pct") {
        Some((v * 10_000.0, format!("{val_tok} %")))
    } else {
        None
    }
}

/// Parses a Fluke 5790A / 5790B `CAL_RPT? ACTIVE`, `CAL_RPT? STORED`, or `CAL_RPT? CONSTS`
/// ASCII report into structured metadata, calibration dates, shift rows, and constant rows.
pub fn parse_5790a_cal_report(raw: &str) -> Fluke5790AParsedCalReport {
    let mut parsed = Fluke5790AParsedCalReport::default();
    let mut current_range = String::from("System / Global");
    let mut in_dates = false;
    let mut in_consts = false;

    for raw_line in raw.lines() {
        let line = raw_line.trim_matches(|c: char| c == '\r' || c == '\x0c');
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("----") {
            in_dates = false;
            continue;
        }
        if trimmed.starts_with("Calibration Shifts") || trimmed.starts_with("Calibration Constant")
        {
            parsed.report_title = trimmed.to_string();
            if trimmed.starts_with("Calibration Constant") {
                in_consts = true;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Printed on") {
            parsed.printed_on = rest.trim().to_string();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Serial Number:") {
            parsed.serial = rest.trim().to_string();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Report String:") {
            parsed.report_string = rest.trim().to_string();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Software Versions:") {
            parsed.software_versions = rest.trim().to_string();
            continue;
        }
        if trimmed.eq_ignore_ascii_case("CALIBRATION DATES AND TEMPERATURES") {
            in_dates = true;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("CALIBRATION CONSTANT NAMES AND VALUES") {
            in_dates = false;
            in_consts = true;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("MEASUREMENT SHIFTS") {
            in_dates = false;
            in_consts = false;
            continue;
        }

        if in_dates {
            if trimmed.starts_with("CAL TYPE") {
                continue;
            }
            if let Some((left, right)) = trimmed.split_once(':') {
                let cal_type = left.trim().to_string();
                let toks: Vec<&str> = right.split_whitespace().collect();
                if toks.len() >= 2 {
                    let old_date = toks.last().copied().unwrap_or("").to_string();
                    let stored_date = if toks.len() >= 2 {
                        toks[toks.len() - 2].to_string()
                    } else {
                        String::new()
                    };
                    let active_date_temp = if toks.len() > 2 {
                        toks[..toks.len() - 2].join(" ")
                    } else {
                        String::new()
                    };
                    parsed.dates.push(Fluke5790ACalDateEntry {
                        cal_type,
                        active_date_temp,
                        stored_date,
                        old_date,
                    });
                }
            }
            continue;
        }

        // Range banner lines, e.g. "2.2 mV RANGE", "1 kV RANGE", "7 V WIDEBAND RANGE"
        if trimmed.ends_with("RANGE") && !trimmed.contains(':') && !trimmed.contains('=') {
            current_range = trimmed.to_string();
            continue;
        }

        // Skip table column headers / notes
        if trimmed.starts_with("DC Cal:")
            || trimmed.starts_with("FREQUENCY")
            || trimmed.starts_with("CONSTANT")
            || trimmed.starts_with("NOTE:")
            || trimmed.starts_with("JOHN FLUKE")
        {
            continue;
        }

        // Constant list row: "<desc> <NAME> = <active> <stored> <old>"
        if in_consts {
            if let Some((lhs, rhs)) = trimmed.split_once('=') {
                let lhs_toks: Vec<&str> = lhs.split_whitespace().collect();
                let rhs_toks: Vec<&str> = rhs.split_whitespace().collect();
                if !lhs_toks.is_empty() && rhs_toks.len() >= 3 {
                    if let (Ok(active), Ok(stored), Ok(old)) = (
                        rhs_toks[0].parse::<f64>(),
                        rhs_toks[1].parse::<f64>(),
                        rhs_toks[2].parse::<f64>(),
                    ) {
                        let name = lhs_toks[lhs_toks.len() - 1].to_string();
                        let description = if lhs_toks.len() > 1 {
                            lhs_toks[..lhs_toks.len() - 1].join(" ")
                        } else {
                            name.clone()
                        };
                        parsed.constants.push(Fluke5790ACalConstRow {
                            range: current_range.clone(),
                            description,
                            name,
                            active,
                            stored,
                            old,
                        });
                    }
                }
            }
            continue;
        }

        // Measurement shift row:
        // e.g. "***           + DC        +780.4 ppm              (No Spec)"
        // e.g. "          10.0  Hz        +704.5 ppm          2290.9 ppm    +30.8 %"
        // e.g. "***       30.0 MHz         -0.6111 %            0.6571 %     -93.0 %"
        // e.g. "I2 vs I1 @ 1.0 MHz          -0.1 ppm"
        let (is_direct_cal, body) = if let Some(rest) = trimmed.strip_prefix("***") {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        let toks: Vec<&str> = body.split_whitespace().collect();
        if toks.len() < 3 {
            continue;
        }

        // Find the first `(numeric, "ppm" | "%")` pair: that is the shift column.
        let mut shift_idx = None;
        for i in 1..(toks.len().saturating_sub(1)) {
            if parse_5790_value_unit_to_ppm(toks[i], toks[i + 1]).is_some() {
                shift_idx = Some(i);
                break;
            }
        }
        let Some(si) = shift_idx else {
            continue;
        };
        let Some((shift_ppm, shift_display)) = parse_5790_value_unit_to_ppm(toks[si], toks[si + 1])
        else {
            continue;
        };
        let frequency = toks[..si].join(" ");
        let tail = &toks[(si + 2)..];

        let mut spec_ppm = None;
        let mut spec_display = String::new();
        let mut pct_of_spec = None;

        if !tail.is_empty() {
            let tail_joined = tail.join(" ");
            if tail_joined.contains("No Spec") {
                spec_display = "(No Spec)".to_string();
            } else if tail.len() >= 2 {
                if let Some((sp_ppm, sp_disp)) = parse_5790_value_unit_to_ppm(tail[0], tail[1]) {
                    spec_ppm = Some(sp_ppm);
                    spec_display = sp_disp;
                }
                if tail.len() >= 4 && tail[3] == "%" {
                    if let Ok(pct) = tail[2].parse::<f64>() {
                        if pct.is_finite() {
                            pct_of_spec = Some(pct);
                        }
                    }
                }
            }
        }

        if let Some(pct) = pct_of_spec {
            let ap = pct.abs();
            parsed.max_abs_pct_of_spec =
                Some(parsed.max_abs_pct_of_spec.map_or(ap, |cur| cur.max(ap)));
            if ap > 100.0 {
                parsed.over_spec_count += 1;
            }
        }

        parsed.shifts.push(Fluke5790ACalShiftRow {
            range: current_range.clone(),
            frequency,
            is_direct_cal,
            shift_ppm,
            shift_display,
            spec_ppm,
            spec_display,
            pct_of_spec,
        });
    }

    parsed
}

impl Fluke5790ADriver {
    /// Runs the Fluke 5790A / 5790B internal self-test (`*TST?`) and, when `include_full_diag`
    /// is true, executes the full analog/digital self-diagnostics (`DIAG ALL`) under
    /// `DIAGFLT CONT` so all faults are captured into the error queue (`ERR?`) without halting
    /// (Fluke 5790A Operators Manual pp. 6-26 to 6-27).
    pub fn run_self_test(
        &mut self,
        include_full_diag: bool,
        cancel: &AtomicBool,
    ) -> Result<Fluke5790ASelfTestResult, Fluke5790AError> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let (model, serial) = self
            .live_state
            .as_ref()
            .map(|s| (s.model.clone(), s.serial.clone()))
            .unwrap_or_else(|| ("5790A".to_string(), String::new()));

        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("*CLS", t)?;
        let _ = self.drain_errors();

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        // IEEE-488.2 built-in 5790A self-test (`*TST?`).
        let tst_timeout = if is_sim {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(120))
        };
        let tst_reply = self.link.query("*TST?", tst_timeout)?;
        let tst_code = tst_reply.trim().parse::<i32>().map_err(|e| {
            Fluke5790AError::Parse(format!("Unreadable *TST? reply ({tst_reply:?}): {e}"))
        })?;

        let mut all_faults = self.drain_errors()?;
        let mut diag_ran = false;

        if include_full_diag {
            if cancel.load(Ordering::Relaxed) {
                return Err(Fluke5790AError::Cancelled);
            }
            // Save prior DIAGFLT setting and arm DIAGFLT CONT so all diagnostic faults are
            // logged to ERR? instead of halting/aborting on the first fault.
            let saved_diagflt = self
                .link
                .query("DIAGFLT?", t)
                .ok()
                .map(|s| s.trim().trim_matches('"').trim().to_ascii_uppercase())
                .filter(|s| matches!(s.as_str(), "HALT" | "ABORT" | "CONT"))
                .unwrap_or_else(|| "ABORT".to_string());
            self.link.write("DIAGFLT CONT", t)?;

            let diag_max_secs: u64 = if is_sim { 15 } else { 1200 };
            let poll_interval = if is_sim {
                Duration::from_millis(10)
            } else {
                Duration::from_millis(1000)
            };

            let diag_res: Result<(), Fluke5790AError> = (|| {
                self.link.write("*CLS", t)?;
                self.link.write("*ESE 1", t)?;
                self.link.write("DIAG ALL; *OPC", t)?;
                let diag_start = Instant::now();
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        let _ = self.link.write("ABORT", t);
                        let _ = self.link.clear();
                        return Err(Fluke5790AError::Cancelled);
                    }
                    if diag_start.elapsed().as_secs() > diag_max_secs {
                        let _ = self.link.write("ABORT", t);
                        let _ = self.link.clear();
                        return Err(Fluke5790AError::Transport(
                            pandora_transport::TransportError::Timeout(Duration::from_secs(
                                diag_max_secs,
                            )),
                        ));
                    }
                    if is_sim {
                        // Simulated 5790A completes `DIAG ALL` synchronously.
                        let _ = self.link.query("*OPC?", t)?;
                        break;
                    }
                    let stb = self.link.read_stb()?;
                    // Bit 5 (0x20): ESB -> *OPC latched ESR bit 0 via *ESE 1.
                    if (stb & 0x20) != 0 {
                        let _ = self.link.query("*ESR?", t);
                        break;
                    }
                    // Bit 3 (0x08): EAV -> error available in ERR? queue; drain and continue.
                    if (stb & 0x08) != 0 {
                        if let Ok(mut step_faults) = self.drain_errors() {
                            all_faults.append(&mut step_faults);
                        }
                    }
                    std::thread::sleep(poll_interval);
                }
                Ok(())
            })();

            // Always restore prior DIAGFLT posture on every exit path.
            let _ = self.link.write(&format!("DIAGFLT {saved_diagflt}"), t);
            diag_res?;
            diag_ran = true;
            if let Ok(mut trailing) = self.drain_errors() {
                all_faults.append(&mut trailing);
            }
        }

        let passed = tst_code == 0 && all_faults.is_empty();
        Ok(Fluke5790ASelfTestResult {
            model,
            serial,
            tst_code,
            diag_ran,
            elapsed_secs: start.elapsed().as_secs_f64(),
            faults: all_faults,
            passed,
        })
    }

    /// Reads a Fluke 5790A / 5790B calibration report (`CAL_RPT? ACTIVE`, `CAL_RPT? STORED`,
    /// or `CAL_RPT? CONSTS`).
    ///
    /// On real 5790A hardware, `CAL_RPT? ACTIVE` and `CAL_RPT? STORED` take ~2–3 minutes to
    /// compute and stream, while `CAL_RPT? CONSTS` takes ~20 seconds; an extended timeout
    /// (minimum 300 s on real hardware) is enforced.
    pub fn read_calibration_report(
        &mut self,
        kind: Fluke5790ACalReportKind,
        cancel: &AtomicBool,
    ) -> Result<Fluke5790ACalReport, Fluke5790AError> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let (model, serial) = self
            .live_state
            .as_ref()
            .map(|s| (s.model.clone(), s.serial.clone()))
            .unwrap_or_else(|| ("5790A".to_string(), String::new()));

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        let t_short = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("*CLS", t_short)?;
        let _ = self.drain_errors();

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        let rpt_timeout = if is_sim {
            Duration::from_secs(10)
        } else {
            self.io_timeout.max(Duration::from_secs(300))
        };
        let cmd = format!("CAL_RPT? {}", kind.scpi_arg());
        let report_text = self.link.query(&cmd, rpt_timeout)?;
        let _ = self.link.write("*CLS", t_short);
        let _ = self.drain_errors();

        let cleaned = report_text.trim().to_string();
        let parsed = parse_5790a_cal_report(&cleaned);
        let cal_date = parsed
            .dates
            .iter()
            .find(|d| d.cal_type.eq_ignore_ascii_case("Main Periodic"))
            .or_else(|| parsed.dates.first())
            .map(|d| d.active_date_temp.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "N/A".to_string());

        Ok(Fluke5790ACalReport {
            model,
            serial: if !serial.is_empty() {
                serial
            } else {
                parsed.serial.clone()
            },
            kind,
            cal_date,
            report_text: cleaned,
            parsed,
            elapsed_secs: start.elapsed().as_secs_f64(),
        })
    }

    /// Executes the Fluke 5790A / 5790B internal DC Zero routine (`CAL_ZERO`).
    /// Polls for completion with an extended timeout (up to 180 s on real hardware) and drains `ERR?`.
    pub fn run_dc_zero(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Fluke5790ADcZeroResult, Fluke5790AError> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let (model, serial) = self
            .live_state
            .as_ref()
            .map(|s| (s.model.clone(), s.serial.clone()))
            .unwrap_or_else(|| ("5790A".to_string(), String::new()));

        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("*CLS; *ESE 1", t)?;
        let _ = self.drain_errors();

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        self.link.write("CAL_ZERO; *OPC", t)?;

        let max_wait = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(180)
        };
        let poll_start = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = self.link.clear();
                return Err(Fluke5790AError::Cancelled);
            }
            if is_sim {
                let _ = self.link.query("*OPC?", Duration::from_secs(3));
                break;
            }
            if let Ok(stb) = self.link.read_stb() {
                if (stb & 0x20) != 0 || (stb & 0x10) != 0 {
                    let _ = self.link.query("*ESR?", Duration::from_secs(5));
                    break;
                }
            }
            if poll_start.elapsed() >= max_wait {
                let _ = self.link.clear();
                return Err(Fluke5790AError::Transport(
                    pandora_transport::TransportError::Timeout(max_wait),
                ));
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        let faults = self.drain_errors()?;
        let passed = faults.is_empty();
        Ok(Fluke5790ADcZeroResult {
            model,
            serial,
            elapsed_secs: start.elapsed().as_secs_f64(),
            faults,
            passed,
        })
    }
}
