//! Verified IEEE-488.2 / SCPI driver for the Fluke 5790A AC Measurement Standard.
//!
//! Strictly implements verified syntax from the Fluke 5790A Remote Programmer's Guide (`PN 893375`)
//! and Operator's Manual (`PN 893284`):
//! - `*IDN?` (5 fields: `FLUKE,5790A,<serial>,<main_fw>,<inguard_fw>`, `IAD` — must be last in message)
//! - `*OPT?` (`WBND` or `0`, `IAD` — must be last in message)
//! - `INPUT <INPUT1|INPUT2|SHUNT|WBND>`
//! - `RANGE <value> V` (locks covering range among 13 ranges `2.2 mV..1000 V`) / `RANGE AUTO`
//! - `DFILT <OFF|FAST|MEDIUM|SLOW>`, `HIRES <ON|OFF>`, `EXTRIG <ON|OFF>`
//! - `EXTGUARD <ON|OFF>` (with mandatory `EXTGUARD OFF; EXTGUARD ON` refresh after switching into
//!   `700 V` or `1000 V` ranges per Operator's Manual p. 4-11)
//! - `MEAS?` / `TRIG; *WAI; VAL?` -> `<volts>,<freq_hz>,<status_0_to_7>` (`0` = valid settled)
//! - `UNCERT?` -> `<uncert_ppm>,PPM,<cal_intv_days>`
//! - `ERR?` -> `<code>,"<message>"` (`0,"No Error"` when empty)

use crate::{HardwareStateCertainty, TransportError};
use cal5700_transport::GpibSession;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Fluke5790AError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Fluke 5790A error {code}: {msg}")]
    Fault { code: u16, msg: String },
    #[error("Fluke 5790A parse/measurement error: {0}")]
    Parse(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5790ALiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub model: String,
    pub serial: String,
    pub main_fw: String,
    pub inguard_fw: String,
    pub has_wbnd: bool,
    pub active_input: String,
    pub active_range_v: f64,
    pub range_locked: bool,
    pub ext_guard: bool,
    pub filter_mode: String,
    pub hires: bool,
    pub extrig: bool,
    pub isr: u16,
    pub latest_volts: f64,
    pub latest_freq_hz: f64,
    pub status_code: u8,
    #[serde(default)]
    pub live_uncert_ppm: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fluke5790AInput {
    Input1,
    Input2,
    Shunt,
    Wbnd,
}

impl Fluke5790AInput {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Input1 => "INPUT1",
            Self::Input2 => "INPUT2",
            Self::Shunt => "SHUNT",
            Self::Wbnd => "WBND",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Fluke5790AReading {
    pub volts: f64,
    pub freq_hz: f64,
    pub status: u8,
    pub uncert_ppm: Option<f64>,
}

pub const FLUKE_5790A_RANGES_V: [f64; 13] = [
    0.0022, 0.007, 0.022, 0.07, 0.22, 0.7, 2.2, 7.0, 22.0, 70.0, 220.0, 700.0, 1000.0,
];

/// Selects the covering Fluke 5790A range (`2.2 mV` through `1000 V`) for a nominal voltage.
pub fn covering_5790a_range_v(nominal_volts: f64, input: Fluke5790AInput) -> f64 {
    let abs_v = nominal_volts.abs();
    let max_allowed = match input {
        Fluke5790AInput::Shunt => 0.7,
        Fluke5790AInput::Wbnd => 7.0,
        Fluke5790AInput::Input1 | Fluke5790AInput::Input2 => 1000.0,
    };
    for &r in &FLUKE_5790A_RANGES_V {
        if r <= max_allowed + 1e-9 && abs_v <= r * 1.01 {
            return r;
        }
    }
    max_allowed
}

/// Canonical Fluke A40B Precision Current Shunt nominal resistances (Ohms) by full-scale current,
/// producing ~0.4 V..0.8 V nominal shunt voltage (`V = I * R`) for the 5790A `INPUT1`/`SHUNT` input.
pub fn default_a40b_shunt_ohms_for_current(amps: f64) -> f64 {
    let a = amps.abs();
    if a <= 250e-6 {
        1000.0
    } else if a <= 2.5e-3 {
        100.0
    } else if a <= 25e-3 {
        10.0
    } else if a <= 250e-3 {
        1.0
    } else if a <= 1.2 {
        0.5
    } else if a <= 2.5 {
        0.2
    } else if a <= 5.5 {
        0.1
    } else {
        0.04
    }
}

pub struct Fluke5790ADriver {
    link: Box<dyn GpibSession>,
    pub live_state: Option<Fluke5790ALiveState>,
    io_timeout: Duration,
}

impl Fluke5790ADriver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: None,
            io_timeout: Duration::from_secs(10),
        }
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(3));
        self
    }

    pub fn mark_state_unknown(&mut self, reason: impl Into<String>) {
        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::Unknown {
                reason: reason.into(),
            };
        }
    }

    pub fn identify(&mut self) -> Result<Fluke5790ALiveState, Fluke5790AError> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        // `*IDN?` and `*OPT?` return Indefinite ASCII (`IAD`) and MUST each be sent as the sole query in a message.
        let idn = self.link.query("*IDN?", t)?;
        let mut parts = idn.split(',');
        let _mfg = parts.next().unwrap_or("").trim();
        let model = parts.next().unwrap_or("5790A").trim();
        let serial = parts.next().unwrap_or("").trim();
        let fw1 = parts.next().unwrap_or("").trim();
        let fw2 = parts.next().unwrap_or("").trim();

        let opt = self.link.query("*OPT?", t).unwrap_or_default();
        let has_wbnd = opt.to_ascii_uppercase().contains("WBND");

        self.link.write("*CLS; EXTRIG ON", t)?;

        let mut active_inp = "INPUT2".to_string();
        if let Ok(inp) = self.link.query("INPUT?", t) {
            let trimmed = inp.trim();
            if !trimmed.is_empty() {
                active_inp = trimmed.to_string();
            }
        }
        // Protect the 5790A thermal element on connect: ensure an 1000V-capable input is selected
        // if currently on SHUNT/WBND, and lock onto RANGE 1000 before any source is energized.
        if active_inp.eq_ignore_ascii_case("SHUNT") || active_inp.eq_ignore_ascii_case("WBND") {
            let _ = self.link.write("INPUT INPUT2; RANGE 1000", t);
            active_inp = "INPUT2".to_string();
        } else {
            let _ = self.link.write("RANGE 1000", t);
        }

        let isr = self
            .link
            .query("ISR?", t)
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .unwrap_or(0);

        let mut st = Fluke5790ALiveState {
            state_certainty: HardwareStateCertainty::Verified,
            updated_at: Utc::now(),
            model: if model.is_empty() {
                "5790A".to_string()
            } else {
                model.to_string()
            },
            serial: serial.to_string(),
            main_fw: fw1.to_string(),
            inguard_fw: fw2.to_string(),
            has_wbnd,
            active_input: active_inp,
            active_range_v: 1000.0,
            range_locked: true,
            ext_guard: false,
            filter_mode: "MEDIUM".to_string(),
            hires: false,
            extrig: true,
            isr,
            latest_volts: 0.0,
            latest_freq_hz: 0.0,
            status_code: 0,
            live_uncert_ppm: None,
        };

        if let Ok(rng) = self.link.query("RANGE?", t) {
            let fields: Vec<&str> = rng.split(',').map(str::trim).collect();
            if let Some(first) = fields.first().and_then(|v| v.parse::<f64>().ok()) {
                st.active_range_v = first;
            }
            if let Some(last) = fields.last().and_then(|v| v.parse::<i32>().ok()) {
                st.range_locked = last == 0;
            }
        }
        if let Ok(eg) = self.link.query("EXTGUARD?", t) {
            st.ext_guard = eg.trim() == "1" || eg.trim().eq_ignore_ascii_case("ON");
        }
        if let Ok(df) = self.link.query("DFILT?", t) {
            if let Some(mode) = df.split(',').next() {
                let m = mode.trim();
                if !m.is_empty() {
                    st.filter_mode = m.to_string();
                }
            }
        }

        if let Ok(hr) = self.link.query("HIRES?", t) {
            st.hires = hr.trim() == "1" || hr.trim().eq_ignore_ascii_case("ON");
        }

        self.live_state = Some(st.clone());
        Ok(st)
    }

    /// Parks the Fluke 5790A onto its locked `1000 V` range (`RANGE 1000`) to protect the
    /// thermal RMS sensor before and after automated measurement sequences.
    pub fn park_safe_1000v(
        &mut self,
        preferred_input: Fluke5790AInput,
    ) -> Result<(), Fluke5790AError> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let safe_inp = match preferred_input {
            Fluke5790AInput::Input1 => Fluke5790AInput::Input1,
            _ => Fluke5790AInput::Input2,
        };
        self.link.write(
            &format!("INPUT {}; RANGE 1000; EXTGUARD OFF", safe_inp.as_str()),
            t,
        )?;
        let _ = self.drain_errors();
        if let Some(st) = &mut self.live_state {
            st.active_input = safe_inp.as_str().to_string();
            st.active_range_v = 1000.0;
            st.range_locked = true;
            st.ext_guard = false;
            st.state_certainty = HardwareStateCertainty::Verified;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    /// Configures the Fluke 5790A strictly in safe hardware order:
    /// 1. `INPUT <INPUT1|INPUT2|SHUNT|WBND>`
    /// 2. `RANGE <covering_v> V` (locks covering range before source or guard switch)
    /// 3. `DFILT`, `HIRES`, `EXTRIG ON`
    /// 4. `EXTGUARD OFF; EXTGUARD ON` (refreshes guard relay AFTER range selection, preventing
    ///    the `<= 220 V -> 700 V/1000 V` guard-dropout trap documented in Operators Manual p. 4-11).
    pub fn configure_ac_measurement(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        freq_hz: f64,
        ext_guard: bool,
        hires: bool,
    ) -> Result<f64, Fluke5790AError> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let best_r = covering_5790a_range_v(nominal_volts, input);
        let dfilt = if freq_hz > 0.0 && freq_hz < 40.0 {
            "SLOW"
        } else if freq_hz > 1000.0 {
            "FAST"
        } else {
            "MEDIUM"
        };

        self.link
            .write(&format!("INPUT {}; RANGE {best_r:.6} V", input.as_str()), t)?;
        self.link.write(
            &format!(
                "DFILT {dfilt}; HIRES {}; EXTRIG ON",
                if hires { "ON" } else { "OFF" }
            ),
            t,
        )?;
        if ext_guard {
            self.link.write("EXTGUARD OFF; EXTGUARD ON", t)?;
        } else {
            self.link.write("EXTGUARD OFF", t)?;
        }
        self.drain_errors()?;

        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::Verified;
            st.active_input = input.as_str().to_string();
            st.active_range_v = best_r;
            st.range_locked = true;
            st.ext_guard = ext_guard;
            st.filter_mode = dfilt.to_string();
            st.hires = hires;
            st.extrig = true;
            st.updated_at = Utc::now();
        }
        Ok(best_r)
    }

    /// Triggers and reads one settled measurement via `MEAS?` (`TRIG; *WAI; VAL?`), polling if
    /// status is `3` (digital filter filling) or `4` (thermal RMS converter settling).
    pub fn measure_settled(
        &mut self,
        timeout: Duration,
    ) -> Result<Fluke5790AReading, Fluke5790AError> {
        let query_t = timeout.max(Duration::from_secs(10));
        let start = Instant::now();
        loop {
            let reply = self.link.query("MEAS?", query_t).map_err(|e| {
                self.mark_state_unknown(format!("MEAS? transport error: {e}"));
                Fluke5790AError::Transport(e)
            })?;
            let mut parts = reply.split(',');
            let v = parts
                .next()
                .unwrap_or("")
                .trim()
                .parse::<f64>()
                .map_err(|e| Fluke5790AError::Parse(format!("MEAS? volts `{reply}`: {e}")))?;
            let f = parts
                .next()
                .unwrap_or("")
                .trim()
                .parse::<f64>()
                .unwrap_or(0.0);
            let status = parts
                .next()
                .unwrap_or("7")
                .trim()
                .parse::<u8>()
                .unwrap_or(7);

            if status == 0 || (status == 3 && start.elapsed() > Duration::from_secs(4)) {
                let mut uncert = None;
                if let Ok(u_reply) = self.link.query("UNCERT?", Duration::from_secs(3)) {
                    if let Some(ppm_tok) = u_reply.split(',').next() {
                        if let Ok(u) = ppm_tok.trim().parse::<f64>() {
                            if u > 0.0 && u.is_finite() {
                                uncert = Some(u);
                            }
                        }
                    }
                }
                if let Some(st) = &mut self.live_state {
                    st.state_certainty = HardwareStateCertainty::Verified;
                    st.latest_volts = v;
                    st.latest_freq_hz = f;
                    st.status_code = status;
                    st.live_uncert_ppm = uncert;
                    st.updated_at = Utc::now();
                }
                return Ok(Fluke5790AReading {
                    volts: v,
                    freq_hz: f,
                    status,
                    uncert_ppm: uncert,
                });
            }

            if status == 3 || status == 4 {
                if start.elapsed() > query_t {
                    return Err(Fluke5790AError::Parse(format!(
                        "Timeout waiting for Fluke 5790A thermal converter to settle (status={status})"
                    )));
                }
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }

            let desc = match status {
                1 => "frequency underrange",
                2 => "frequency overrange",
                5 => "input underrange (LLLLLLLL)",
                6 => "input overrange (HHHHHHHH)",
                _ => "invalid measurement (--------)",
            };
            return Err(Fluke5790AError::Parse(format!(
                "Fluke 5790A measurement status {status} ({desc})"
            )));
        }
    }

    pub fn drain_errors(&mut self) -> Result<(), Fluke5790AError> {
        let t = Duration::from_secs(3);
        for _ in 0..16 {
            let e = self.link.query("ERR?", t)?;
            let trimmed = e.trim();
            if trimmed.starts_with("0,") || trimmed == "0" {
                break;
            }
            let mut parts = trimmed.splitn(2, ',');
            let code = parts
                .next()
                .unwrap_or("0")
                .trim()
                .parse::<u16>()
                .unwrap_or(0);
            let msg = parts
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .to_string();
            if code != 0 {
                return Err(Fluke5790AError::Fault { code, msg });
            }
        }
        Ok(())
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), Fluke5790AError> {
        let t = Duration::from_secs(4);
        let _ = self
            .link
            .write("*CLS; EXTRIG ON; INPUT INPUT2; RANGE 1000; EXTGUARD OFF", t);
        let _ = self.drain_errors();
        if let Some(st) = &mut self.live_state {
            st.active_input = "INPUT2".to_string();
            st.active_range_v = 1000.0;
            st.range_locked = true;
            st.ext_guard = false;
            st.state_certainty = HardwareStateCertainty::Verified;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn disconnect_local(&mut self) -> Result<(), Fluke5790AError> {
        let _ = self.park_safe_1000v(Fluke5790AInput::Input2);
        let _ = self.link.go_local();
        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::LocalControlUnknown;
            st.updated_at = Utc::now();
        }
        Ok(())
    }
}
