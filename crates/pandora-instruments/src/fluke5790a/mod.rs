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
use chrono::{DateTime, Utc};
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

mod capabilities;
mod operations;
mod protocol;
mod service;
#[cfg(test)]
mod tests;

pub use capabilities::*;
pub use operations::*;
pub use service::*;

/// Offline reference text for this family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Fluke 5790A",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Fluke5790AError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Fluke 5790A error {code}: {msg}")]
    Fault { code: u16, msg: String },
    #[error("Fluke 5790A value underrange (status 5, LLLLLLLL) at {volts:.3e} V on {range_label} range: input is below the 5790A 600 µV thermal RMS range floor")]
    Underrange {
        volts: f64,
        range_v: f64,
        range_label: String,
    },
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

impl Fluke5790ALiveState {
    /// Formats main + inguard firmware cleanly (`"1.7+1.2"` when both are present, or `"1.7"`),
    /// handling both 4-field (`1.7+1.2`) and 5-field (`1.7,1.2`) `*IDN?` instrument replies.
    pub fn firmware_display(&self) -> String {
        let m = self.main_fw.trim();
        let i = self.inguard_fw.trim();
        if i.is_empty() {
            m.to_string()
        } else if m.is_empty() {
            i.to_string()
        } else {
            format!("{m}+{i}")
        }
    }
}

/// Supported Fluke 5790 AC Measurement Standard hardware models.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5790Model {
    #[default]
    Fluke5790A,
    Fluke5790B,
}

impl Fluke5790Model {
    pub const ALL: [Self; 2] = [Self::Fluke5790A, Self::Fluke5790B];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fluke5790A => "5790A",
            Self::Fluke5790B => "5790B",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Fluke5790A => "Fluke 5790A",
            Self::Fluke5790B => "Fluke 5790B",
        }
    }

    pub fn from_idn_model(model: &str) -> Self {
        if model.to_ascii_uppercase().contains("5790B") {
            Self::Fluke5790B
        } else {
            Self::Fluke5790A
        }
    }
}

impl std::fmt::Display for Fluke5790Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.display_name())
    }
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

pub struct Fluke5790ADriver {
    link: Box<dyn GpibSession>,
    pub live_state: Option<Fluke5790ALiveState>,
    io_timeout: Duration,
    last_commanded_nominal_v: Option<f64>,
}

impl Fluke5790ADriver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: None,
            io_timeout: Duration::from_secs(10),
            last_commanded_nominal_v: None,
        }
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(3));
        self
    }

    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_secs(3));
    }

    fn is_simulated_endpoint(&self) -> bool {
        matches!(
            self.link.endpoint(),
            pandora_transport::EndpointConfig::Simulated { .. }
        )
    }

    pub fn mark_state_unknown(&mut self, reason: impl Into<String>) {
        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::Unknown {
                reason: reason.into(),
            };
        }
    }

    /// Clears the GPIB/VXI-11 link (`clear()`, retrying once on transient reconnect timeout),
    /// invalidates cached verified state so the next `configure_measurement_with_options` re-applies
    /// input/range/filter cleanly, clears SCPI status (`*CLS; EXTRIG ON`), and drains queued errors.
    pub fn clear_and_resync(&mut self) -> Result<(), Fluke5790AError> {
        let is_sim = self.is_simulated_endpoint();
        self.mark_state_unknown("link clear/resync after fault");
        if let Err(first_err) = self.link.clear() {
            if !is_sim {
                std::thread::sleep(Duration::from_millis(120));
            }
            if self.link.clear().is_err() {
                return Err(Fluke5790AError::Transport(first_err));
            }
        }
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write("*CLS; EXTRIG ON", t)?;
        let _ = self.drain_errors();
        Ok(())
    }

    /// Unconditionally clears the GPIB interface/device (`clear()`), clears status (`*CLS`),
    /// selects a safe `1000 V`-capable input (`INPUT1` or `INPUT2`, never `SHUNT`/`WBND`),
    /// locks `RANGE 1000` with `EXTGUARD OFF`, drains all queued FIFO errors, and verifies
    /// `RANGE?` best-effort so the thermal RMS sensor is protected even after a hung `MEAS?`.
    pub fn force_reset_and_park_1000v(
        &mut self,
        preferred_input: Fluke5790AInput,
    ) -> Result<Fluke5790ALiveState, Fluke5790AError> {
        let is_sim = self.is_simulated_endpoint();
        if self.link.clear().is_err() && !is_sim {
            std::thread::sleep(Duration::from_millis(120));
            let _ = self.link.clear();
        }
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }

        let safe_inp = if preferred_input == Fluke5790AInput::Input1
            || self
                .live_state
                .as_ref()
                .is_some_and(|s| s.active_input.eq_ignore_ascii_case("INPUT1"))
        {
            Fluke5790AInput::Input1
        } else {
            Fluke5790AInput::Input2
        };

        let park_t = self
            .io_timeout
            .clamp(Duration::from_secs(5), Duration::from_secs(30));
        self.link.write("*CLS; EXTRIG ON", park_t)?;
        self.link.write(
            &format!(
                "INPUT {}; RANGE 1.000000E+03 V; EXTGUARD OFF",
                safe_inp.as_str()
            ),
            park_t,
        )?;
        let _ = self.drain_errors();

        let mut verified_range_v = 1000.0;
        let mut verified_locked = true;
        if let Ok(rng) = self.link.query("RANGE?", park_t) {
            let fields: Vec<&str> = rng.split(',').map(str::trim).collect();
            if let Some(first) = fields.first().and_then(|v| v.parse::<f64>().ok()) {
                if first.is_finite() && (first - 1000.0).abs() <= 50.0 {
                    verified_range_v = first;
                }
            }
            if let Some(last) = fields.last().and_then(|v| v.parse::<i32>().ok()) {
                verified_locked = last == 0;
            }
        }

        let st = match self.live_state.take() {
            Some(mut prev) => {
                prev.active_input = safe_inp.as_str().to_string();
                prev.active_range_v = verified_range_v;
                prev.range_locked = verified_locked;
                prev.ext_guard = false;
                prev.extrig = true;
                prev.state_certainty = HardwareStateCertainty::Verified;
                prev.updated_at = Utc::now();
                prev
            }
            None => Fluke5790ALiveState {
                state_certainty: HardwareStateCertainty::Verified,
                updated_at: Utc::now(),
                model: "5790A".to_string(),
                serial: String::new(),
                main_fw: String::new(),
                inguard_fw: String::new(),
                has_wbnd: false,
                active_input: safe_inp.as_str().to_string(),
                active_range_v: verified_range_v,
                range_locked: verified_locked,
                ext_guard: false,
                filter_mode: "MEDIUM".to_string(),
                hires: false,
                extrig: true,
                isr: 0,
                latest_volts: 0.0,
                latest_freq_hz: 0.0,
                status_code: 0,
                live_uncert_ppm: None,
            },
        };

        self.live_state = Some(st.clone());
        Ok(st)
    }

    /// Parks the Fluke 5790A onto its locked `1000 V` range (`RANGE 1000`) to protect the
    /// thermal RMS sensor before and after automated measurement sequences.
    pub fn park_safe_1000v(
        &mut self,
        preferred_input: Fluke5790AInput,
    ) -> Result<(), Fluke5790AError> {
        self.force_reset_and_park_1000v(preferred_input).map(|_| ())
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), Fluke5790AError> {
        self.force_reset_and_park_1000v(Fluke5790AInput::Input2)
            .map(|_| ())
    }

    /// Hard Reset All sequence for Fluke 5790A / 5790B (SCPI):
    /// `clear()` -> `*RST` -> `*CLS` -> park safely on `1000 V` range.
    pub fn emergency_reset_all(&mut self) -> Result<(), Fluke5790AError> {
        let t = Duration::from_secs(5);
        let mut first_err: Option<Fluke5790AError> = None;
        if let Err(e) = self.link.clear() {
            first_err = Some(Fluke5790AError::Transport(e));
        }
        if let Err(e) = self.link.write("*RST", t) {
            if first_err.is_none() {
                first_err = Some(Fluke5790AError::Transport(e));
            }
        }
        if let Err(e) = self.link.write("*CLS", t) {
            if first_err.is_none() {
                first_err = Some(Fluke5790AError::Transport(e));
            }
        }
        if let Err(e) = self.park_safe_1000v(Fluke5790AInput::Input2) {
            if first_err.is_none() {
                first_err = Some(e);
            }
        }
        if let Some(err) = first_err {
            return Err(err);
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
