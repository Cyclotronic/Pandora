//! Fluke 5790A self-test, calibration report and DC zero service operations.

use super::{Fluke5790ADriver, Fluke5790AError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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
    pub cal_date: String,
    pub report_text: String,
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

impl Fluke5790ADriver {
    /// Runs the Fluke 5790A / 5790B internal self-test (`*TST?`) and optional analog/digital
    /// self-diagnostics (`DIAG ALL` with `DIAGFLT CONT` polling `*OPC?` / `ERR?`).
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

        // 1. IEEE-488.2 non-volatile memory / checksum self-test (`*TST?`).
        let tst_timeout = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(60)
        };
        let tst_reply = self.link.query("*TST?", tst_timeout)?;
        let tst_code = tst_reply.trim().parse::<i32>().map_err(|e| {
            Fluke5790AError::Parse(format!("Unreadable *TST? reply ({tst_reply:?}): {e}"))
        })?;

        let mut diag_ran = false;
        if include_full_diag {
            if cancel.load(Ordering::Relaxed) {
                return Err(Fluke5790AError::Cancelled);
            }
            // Best-effort `DIAGFLT CONT` so all diagnostic faults are captured.
            let _ = self.link.write("DIAGFLT CONT", t);
            let _ = self.link.write("*CLS; *ESE 1", t);
            self.link.write("DIAG ALL; *OPC", t)?;
            diag_ran = true;

            // Poll STB / *OPC? up to 180 s (or immediately in simulation).
            let max_wait = if is_sim {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(180)
            };
            let poll_start = Instant::now();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = self.link.write("DIAG ABORT", Duration::from_secs(3));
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
                    let _ = self.link.write("DIAG ABORT", Duration::from_secs(3));
                    let _ = self.link.clear();
                    return Err(Fluke5790AError::Transport(
                        pandora_transport::TransportError::Timeout(max_wait),
                    ));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }

        let faults = self.drain_errors()?;
        let passed = tst_code == 0 && faults.is_empty();
        Ok(Fluke5790ASelfTestResult {
            model,
            serial,
            tst_code,
            diag_ran,
            elapsed_secs: start.elapsed().as_secs_f64(),
            faults,
            passed,
        })
    }

    /// Reads the stored calibration report (`CAL_DATE?` and `CAL_RPT?`) from the Fluke 5790A/5790B.
    /// Uses an extended I/O timeout (120 s on real hardware) because formatting and streaming
    /// the full calibration report takes extra time.
    pub fn read_calibration_report(
        &mut self,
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
        let cal_date = self
            .link
            .query("CAL_DATE?", t_short)
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "N/A".to_string());

        if cancel.load(Ordering::Relaxed) {
            return Err(Fluke5790AError::Cancelled);
        }

        let rpt_timeout = if is_sim {
            Duration::from_secs(10)
        } else {
            self.io_timeout.max(Duration::from_secs(120))
        };
        let report_text = self.link.query("CAL_RPT?", rpt_timeout)?;

        Ok(Fluke5790ACalReport {
            model,
            serial,
            cal_date,
            report_text: report_text.trim().to_string(),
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
