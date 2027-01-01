//! High-level measurement, zero-point nulling (REL), thermal EMF reversal, and safe parking
//! operations for the Keithley Model 2182 / 2182A Dual-Channel Nanovoltmeters.

use super::{
    build_configure_commands, build_display_text_commands, build_safe_park_commands,
    parse_error_reply, parse_idn_reply, parse_reading_reply, Keithley2182Channel,
    Keithley2182Driver, Keithley2182Error, Keithley2182Identity, Keithley2182MeasureConfig,
};
use crate::HardwareStateCertainty;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Single timestamped reading from a Keithley 2182 / 2182A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2182Reading {
    pub value_si: f64,
    pub channel: Keithley2182Channel,
    pub range: f64,
    pub nplc: f64,
    pub rel_active: bool,
    pub timestamp: DateTime<Utc>,
}

/// Polarity-reversed measurement pair canceling constant thermoelectric EMFs:
/// `V_corr = (+V − (−V)) / 2`, `V_emf = (+V + (−V)) / 2`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Keithley2182ThermalReversalReading {
    pub v_pos: f64,
    pub v_neg: f64,
    pub v_corrected: f64,
    pub v_thermal_emf: f64,
}

/// Computes thermal-EMF-canceled voltage and parasitic EMF estimate from a `(+V, -V)` pair.
pub fn compute_2182_thermal_reversal(
    v_pos: f64,
    v_neg: f64,
) -> Result<Keithley2182ThermalReversalReading, Keithley2182Error> {
    if !v_pos.is_finite() || !v_neg.is_finite() {
        return Err(Keithley2182Error::InvalidParameter(
            "Thermal reversal readings must be finite".into(),
        ));
    }
    Ok(Keithley2182ThermalReversalReading {
        v_pos,
        v_neg,
        v_corrected: 0.5 * (v_pos - v_neg),
        v_thermal_emf: 0.5 * (v_pos + v_neg),
    })
}

impl Keithley2182Driver {
    /// Identifies the Keithley 2182 / 2182A (`*IDN?`), detects variant (`2182` vs `2182A`),
    /// and drains any pending SCPI errors. Safe in `WriteGateMode::ReadOnly`.
    pub fn initialize(&mut self) -> Result<Keithley2182Identity, Keithley2182Error> {
        let raw = self.query_str("*IDN?")?;
        let id = parse_idn_reply(&raw)?;
        let _ = self.drain_errors();

        self.live_state.identity = id.clone();
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(id)
    }

    /// Drains the `:SYST:ERR?` queue until `0,"No error"` is returned (max 32 entries).
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, Keithley2182Error> {
        let mut errs = Vec::new();
        for _ in 0..32 {
            let raw = self.query_str(":SYST:ERR?")?;
            let (code, msg) = parse_error_reply(&raw)?;
            if code == 0 {
                break;
            }
            errs.push((code, msg));
        }
        self.live_state.last_error = errs.last().cloned();
        Ok(errs)
    }

    /// Verifies the SCPI error queue is empty; returns `Keithley2182Error::Errors` otherwise.
    pub fn check_no_errors(&mut self) -> Result<(), Keithley2182Error> {
        let errs = self.drain_errors()?;
        if errs.is_empty() {
            Ok(())
        } else {
            Err(Keithley2182Error::Errors(errs))
        }
    }

    /// Applies a full [`Keithley2182MeasureConfig`] and checks `:SYST:ERR?`.
    pub fn configure(&mut self, cfg: &Keithley2182MeasureConfig) -> Result<(), Keithley2182Error> {
        let variant = self.live_state.identity.variant;
        let cmds = build_configure_commands(cfg, variant)?;
        for cmd in cmds {
            self.write_cmd(&cmd)?;
        }
        self.live_state.active_function = cfg.function;
        self.live_state.active_channel = cfg.function.channel();
        self.live_state.meter_range = cfg.range;
        self.live_state.autorange = cfg.autorange;
        self.live_state.nplc = cfg.nplc;
        self.live_state.resolution_digits = cfg.resolution_digits.clamp(4, 8);
        self.live_state.autozero_enabled = cfg.autozero;
        self.live_state.front_autozero_enabled = cfg.front_autozero;
        self.live_state.line_sync_enabled = cfg.line_sync;
        self.live_state.analog_filter_enabled = cfg.analog_filter;
        self.live_state.digital_filter_enabled = cfg.digital_filter;
        self.live_state.digital_filter_count = cfg.digital_filter_count.clamp(1, 100);
        self.live_state.digital_filter_mode = cfg.digital_filter_mode;
        self.live_state.rel_enabled = cfg.rel_enabled;
        if let Some(v) = cfg.rel_offset_si {
            self.live_state.rel_offset_si = v;
        }
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }

    /// Triggers and fetches a single measurement reading (`:READ?`).
    pub fn read_single(&mut self) -> Result<Keithley2182Reading, Keithley2182Error> {
        let raw = self.query_str(":READ?")?;
        let val = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(val);
        self.live_state.updated_at = now;
        Ok(Keithley2182Reading {
            value_si: val,
            channel: self.live_state.active_channel,
            range: self.live_state.meter_range,
            nplc: self.live_state.nplc,
            rel_active: self.live_state.rel_enabled,
            timestamp: now,
        })
    }

    /// Acquires a zero-point REL null on `channel` (input must be shorted with a low-thermal short):
    /// disables old REL, sends `:SENS:VOLT:CHAN<n>:REF:ACQ`, enables `:REF:STAT ON`, and returns
    /// the stored offset via `:SENS:VOLT:CHAN<n>:REF?`.
    pub fn acquire_zero_point_null(
        &mut self,
        channel: Keithley2182Channel,
    ) -> Result<f64, Keithley2182Error> {
        let ch = channel.index();
        self.write_cmd(&format!(":SENS:CHAN {ch}"))?;
        self.write_cmd(&format!(":SENS:VOLT:CHAN{ch}:REF:STAT OFF"))?;
        self.write_cmd(&format!(":SENS:VOLT:CHAN{ch}:REF:ACQ"))?;
        self.write_cmd(&format!(":SENS:VOLT:CHAN{ch}:REF:STAT ON"))?;
        let raw = self.query_str(&format!(":SENS:VOLT:CHAN{ch}:REF?"))?;
        let offset = parse_reading_reply(&raw)?;

        self.live_state.active_channel = channel;
        self.live_state.rel_enabled = true;
        self.live_state.rel_offset_si = offset;
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()?;
        Ok(offset)
    }

    /// Disables REL zero-point nulling on `channel`.
    pub fn clear_zero_point_null(
        &mut self,
        channel: Keithley2182Channel,
    ) -> Result<(), Keithley2182Error> {
        let ch = channel.index();
        self.write_cmd(&format!(":SENS:VOLT:CHAN{ch}:REF:STAT OFF"))?;
        self.live_state.rel_enabled = false;
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }

    /// Displays a sanitized label on the Keithley 2182/2182A front-panel VFD (or clears if empty).
    pub fn set_display_text(&mut self, text: &str) -> Result<(), Keithley2182Error> {
        for cmd in build_display_text_commands(text) {
            self.write_cmd(&cmd)?;
        }
        Ok(())
    }

    /// Parks the instrument safely on CH1 100 V DCV with REL/digital filter disabled.
    pub fn safe_park(&mut self) -> Result<(), Keithley2182Error> {
        for cmd in build_safe_park_commands() {
            self.write_cmd(&cmd)?;
        }
        self.live_state.active_channel = Keithley2182Channel::Ch1;
        self.live_state.meter_range = 100.0;
        self.live_state.autorange = false;
        self.live_state.digital_filter_enabled = false;
        self.live_state.rel_enabled = false;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }
}
