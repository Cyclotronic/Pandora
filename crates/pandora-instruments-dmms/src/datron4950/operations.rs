//! High-level measurement operations for the Datron / Wavetek Model 4950
//! Multifunction Transfer Standard, including High-Resolution ACV, Model 4953
//! 10 A shunt gating, and Front / Rear input terminal switching.

use super::{
    build_measure_command, covering_4950_range, format_input_command, parse_idn_reply,
    parse_reading_reply, validate_input_limits, Datron4950AcFilterBand, Datron4950Coupling,
    Datron4950Driver, Datron4950Error, Datron4950Function, Datron4950GuardMode, Datron4950Identity,
    Datron4950InputTerminal, Datron4950Options, Datron4950Resolution,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Complete configuration payload for a Datron 4950 measurement setup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron4950MeasureConfig {
    pub function: Datron4950Function,
    /// Fixed nominal range (`Some(10.0)`), or `None` for autorange (`AUTO`).
    pub range: Option<f64>,
    /// Expected signal frequency in Hz (for ACV/ACI protection & `Auto` filter selection).
    pub expected_freq_hz: Option<f64>,
    pub resolution: Datron4950Resolution,
    /// Enables 6½-digit High-Resolution ACV mode (`RESL6`, `FAST_OFF`).
    pub acv_hires: bool,
    pub acv_coupling: Datron4950Coupling,
    pub acv_filter: Datron4950AcFilterBand,
    pub dc_filter_on: bool,
    pub fast_mode: bool,
    pub four_wire: bool,
    /// Companion Model 4953 external 10 A current shunt present/enabled.
    pub shunt_4953_enabled: bool,
    pub guard_mode: Datron4950GuardMode,
    /// Optional input terminal routing (`Front`, `Rear`, `Off`).
    pub input_terminal: Option<Datron4950InputTerminal>,
}

impl Default for Datron4950MeasureConfig {
    fn default() -> Self {
        Self {
            function: Datron4950Function::DcVolts,
            range: Some(10.0),
            expected_freq_hz: None,
            resolution: Datron4950Resolution::Res8_5,
            acv_hires: true,
            acv_coupling: Datron4950Coupling::AcCoupled,
            acv_filter: Datron4950AcFilterBand::Auto,
            dc_filter_on: true,
            fast_mode: false,
            four_wire: true,
            shunt_4953_enabled: false,
            guard_mode: Datron4950GuardMode::Internal,
            input_terminal: None,
        }
    }
}

/// Single timestamped reading returned by the Datron 4950.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron4950Reading {
    pub value: f64,
    pub function: Datron4950Function,
    pub input_terminal: Datron4950InputTerminal,
    pub range: f64,
    pub timestamp: DateTime<Utc>,
}

impl Datron4950Driver {
    /// Queries `*IDN?` and verifies the connected instrument is a Datron / Wavetek 4950.
    pub fn identify(&mut self) -> Result<Datron4950Identity, Datron4950Error> {
        let t = self.io_timeout;
        let raw = self.link.query("*IDN?", t)?;
        let idn = parse_idn_reply(&raw)?;
        self.live_state.identity = idn.clone();
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(idn)
    }

    /// Queries `*OPT?` and decodes installed Datron 4950 hardware options.
    pub fn query_options(&mut self) -> Result<Datron4950Options, Datron4950Error> {
        let t = self.io_timeout;
        let raw = self.link.query("*OPT?", t)?;
        let opts = Datron4950Options::parse(&raw);
        self.live_state.options = opts;
        self.live_state.updated_at = Utc::now();
        Ok(opts)
    }

    /// Queries the active input terminal routing via `INPUT?`.
    pub fn query_input_terminal(&mut self) -> Result<Datron4950InputTerminal, Datron4950Error> {
        let t = self.io_timeout;
        let raw = self.link.query("INPUT?", t)?;
        let term = Datron4950InputTerminal::from_reply(&raw).ok_or_else(|| {
            Datron4950Error::Parse(format!("unrecognized INPUT? reply `{}`", raw.trim()))
        })?;
        self.live_state.input_terminal = term;
        self.live_state.updated_at = Utc::now();
        Ok(term)
    }

    /// Switches front / rear input terminals (`INPUT FRONT`, `INPUT REAR`, `INPUT OFF`).
    pub fn set_input_terminal(
        &mut self,
        terminal: Datron4950InputTerminal,
    ) -> Result<(), Datron4950Error> {
        if terminal.uses_rear_inputs() && !self.live_state.options.opt40_rear_inputs {
            return Err(Datron4950Error::OptionRequired(
                "Option 40 (Rear Input Terminals) not installed on this Datron 4950".into(),
            ));
        }
        let cmd = format_input_command(terminal);
        self.link.write(&cmd, self.io_timeout)?;
        self.live_state.input_terminal = terminal;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Updates whether the companion Model 4953 external 10 A shunt is installed.
    pub fn set_shunt_4953_enabled(&mut self, enabled: bool) {
        self.live_state.shunt_4953_enabled = enabled;
        self.live_state.updated_at = Utc::now();
    }

    /// Configures the Datron 4950 for the requested function, range, resolution, filter,
    /// guard, High-Res ACV, Model 4953 shunt ceiling, and optional front/rear input routing.
    pub fn configure(&mut self, cfg: &Datron4950MeasureConfig) -> Result<(), Datron4950Error> {
        if cfg.function == Datron4950Function::AcVolts && !self.live_state.options.opt10_acv {
            return Err(Datron4950Error::OptionRequired(
                "Option 10 (ACV) required".into(),
            ));
        }
        if cfg.function.is_resistance() && !self.live_state.options.opt20_ohms {
            return Err(Datron4950Error::OptionRequired(
                "Option 20 (Ohms) required".into(),
            ));
        }
        if matches!(
            cfg.function,
            Datron4950Function::DcCurrent | Datron4950Function::AcCurrent
        ) && !self.live_state.options.opt30_current
        {
            return Err(Datron4950Error::OptionRequired(
                "Option 30 (Current) required".into(),
            ));
        }

        if let Some(rng) = cfg.range {
            validate_input_limits(
                cfg.function,
                rng,
                cfg.expected_freq_hz,
                cfg.shunt_4953_enabled,
            )?;
        }

        if let Some(term) = cfg.input_terminal {
            self.set_input_terminal(term)?;
        }

        let eff_range = cfg
            .range
            .and_then(|r| covering_4950_range(cfg.function, r))
            .or(cfg.range);

        let cmd = build_measure_command(
            cfg.function,
            eff_range,
            cfg.resolution,
            cfg.acv_hires,
            cfg.acv_coupling,
            cfg.acv_filter,
            cfg.expected_freq_hz,
            cfg.dc_filter_on,
            cfg.fast_mode,
            cfg.four_wire,
            cfg.guard_mode,
        );
        self.link.write(&cmd, self.io_timeout)?;

        self.live_state.active_function = cfg.function;
        self.live_state.autorange = eff_range.is_none();
        if let Some(r) = eff_range {
            self.live_state.meter_range = r;
        }
        self.live_state.resolution = if cfg.function.is_ac() {
            if cfg.acv_hires {
                Datron4950Resolution::Res6_5
            } else {
                cfg.resolution.clamp_max(Datron4950Resolution::Res5_5)
            }
        } else {
            cfg.resolution.clamp_max(cfg.function.max_resolution())
        };
        self.live_state.acv_hires = cfg.acv_hires;
        self.live_state.acv_coupling = cfg.acv_coupling;
        self.live_state.acv_filter = cfg.acv_filter;
        self.live_state.dc_filter_on = cfg.dc_filter_on;
        self.live_state.fast_mode = cfg.fast_mode && !(cfg.function.is_ac() && cfg.acv_hires);
        self.live_state.four_wire = cfg.four_wire;
        self.live_state.true_ohms = cfg.function == Datron4950Function::TrueOhms;
        self.live_state.shunt_4953_enabled = cfg.shunt_4953_enabled;
        self.live_state.guard_mode = cfg.guard_mode;
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Convenience helper for High-Resolution 6½-digit ACV (`RESL6`, `FAST_OFF`, selectable
    /// AC/DC coupling and bandwidth filter).
    pub fn configure_high_res_acv(
        &mut self,
        range_v: Option<f64>,
        expected_freq_hz: Option<f64>,
        coupling: Datron4950Coupling,
        filter: Datron4950AcFilterBand,
        input_terminal: Option<Datron4950InputTerminal>,
    ) -> Result<(), Datron4950Error> {
        let cfg = Datron4950MeasureConfig {
            function: Datron4950Function::AcVolts,
            range: range_v,
            expected_freq_hz,
            resolution: Datron4950Resolution::Res6_5,
            acv_hires: true,
            acv_coupling: coupling,
            acv_filter: filter,
            dc_filter_on: false,
            fast_mode: false,
            four_wire: false,
            shunt_4953_enabled: self.live_state.shunt_4953_enabled,
            guard_mode: self.live_state.guard_mode,
            input_terminal,
        };
        self.configure(&cfg)
    }

    /// Triggers a single reading (`X?`) and parses the numeric result.
    pub fn trigger_and_read(&mut self) -> Result<Datron4950Reading, Datron4950Error> {
        let read_tmo = self.io_timeout.max(Duration::from_secs(20));
        let raw = self.link.query("X?", read_tmo)?;
        let value = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(value);
        self.live_state.updated_at = now;
        Ok(Datron4950Reading {
            value,
            function: self.live_state.active_function,
            input_terminal: self.live_state.input_terminal,
            range: self.live_state.meter_range,
            timestamp: now,
        })
    }

    /// Acquires `count` readings sequentially, respecting `cancel`.
    pub fn read_multiple(
        &mut self,
        count: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<f64>, Datron4950Error> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if cancel.load(Ordering::Relaxed) {
                return Err(Datron4950Error::Cancelled);
            }
            let r = self.trigger_and_read()?;
            out.push(r.value);
        }
        Ok(out)
    }

    /// Synchronizes identity, hardware options, active input terminal, and Certified Ambient status.
    pub fn sync_live_state(&mut self) -> Result<super::Datron4950LiveState, Datron4950Error> {
        self.identify()?;
        let _ = self.query_options();
        let _ = self.query_input_terminal();
        let _ = self.query_cert_ambient();
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(self.live_state.clone())
    }
}
