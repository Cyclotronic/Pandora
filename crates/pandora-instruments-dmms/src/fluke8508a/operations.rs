//! High-level measurement operations for the Fluke 8508A Reference Multimeter,
//! including High-Resolution ACV, True-Ohms, and Option 01 Front / Rear / Ratio routing.

use super::{
    build_measure_command, covering_8508a_range, format_input_command, parse_idn_reply,
    parse_reading_reply, validate_input_limits, Fluke8508aAcFilterBand, Fluke8508aCoupling,
    Fluke8508aDriver, Fluke8508aError, Fluke8508aFunction, Fluke8508aGuardMode, Fluke8508aIdentity,
    Fluke8508aInputTerminal, Fluke8508aOptions, Fluke8508aResolution,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Complete configuration payload for a Fluke 8508A measurement setup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke8508aMeasureConfig {
    pub function: Fluke8508aFunction,
    /// Fixed nominal 2-series range (`Some(20.0)`), or `None` for autorange (`AUTO`).
    pub range: Option<f64>,
    /// Expected signal frequency in Hz (for ACV/ACI protection & `Auto` filter selection).
    pub expected_freq_hz: Option<f64>,
    pub resolution: Fluke8508aResolution,
    /// Enables 6½-digit High-Resolution ACV mode (`RESL6`, `FAST_OFF`).
    pub acv_hires: bool,
    pub acv_coupling: Fluke8508aCoupling,
    pub acv_filter: Fluke8508aAcFilterBand,
    pub dc_filter_on: bool,
    pub fast_mode: bool,
    pub four_wire: bool,
    pub guard_mode: Fluke8508aGuardMode,
    /// Optional input terminal routing (`Front`, `Rear`, `Ratio`, `Off`).
    pub input_terminal: Option<Fluke8508aInputTerminal>,
}

impl Default for Fluke8508aMeasureConfig {
    fn default() -> Self {
        Self {
            function: Fluke8508aFunction::DcVolts,
            range: Some(20.0),
            expected_freq_hz: None,
            resolution: Fluke8508aResolution::Res8_5,
            acv_hires: true,
            acv_coupling: Fluke8508aCoupling::AcCoupled,
            acv_filter: Fluke8508aAcFilterBand::Auto,
            dc_filter_on: true,
            fast_mode: false,
            four_wire: true,
            guard_mode: Fluke8508aGuardMode::Internal,
            input_terminal: None,
        }
    }
}

/// Single timestamped reading returned by the Fluke 8508A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke8508aReading {
    pub value: f64,
    pub function: Fluke8508aFunction,
    pub input_terminal: Fluke8508aInputTerminal,
    pub range: f64,
    pub timestamp: DateTime<Utc>,
}

impl Fluke8508aDriver {
    /// Queries `*IDN?` and verifies the connected instrument is a Fluke 8508A.
    pub fn identify(&mut self) -> Result<Fluke8508aIdentity, Fluke8508aError> {
        let t = self.io_timeout;
        let raw = self.link.query("*IDN?", t)?;
        let idn = parse_idn_reply(&raw)?;
        self.live_state.identity = idn.clone();
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(idn)
    }

    /// Queries `*OPT?` and decodes installed Fluke 8508A hardware options (Option 01).
    pub fn query_options(&mut self) -> Result<Fluke8508aOptions, Fluke8508aError> {
        let t = self.io_timeout;
        let raw = self.link.query("*OPT?", t)?;
        let opts = Fluke8508aOptions::parse(&raw);
        self.live_state.options = opts;
        self.live_state.updated_at = Utc::now();
        Ok(opts)
    }

    /// Queries the active input terminal routing via `INPUT?`.
    pub fn query_input_terminal(&mut self) -> Result<Fluke8508aInputTerminal, Fluke8508aError> {
        let t = self.io_timeout;
        let raw = self.link.query("INPUT?", t)?;
        let term = Fluke8508aInputTerminal::from_reply(&raw).ok_or_else(|| {
            Fluke8508aError::Parse(format!("unrecognized INPUT? reply `{}`", raw.trim()))
        })?;
        self.live_state.input_terminal = term;
        self.live_state.updated_at = Utc::now();
        Ok(term)
    }

    /// Switches front / rear / ratio input terminals (`INPUT FRONT`, `INPUT REAR`, `INPUT RATIO`, `INPUT OFF`).
    pub fn set_input_terminal(
        &mut self,
        terminal: Fluke8508aInputTerminal,
    ) -> Result<(), Fluke8508aError> {
        if terminal.requires_opt01() && !self.live_state.options.opt01_rear_inputs_ratio {
            return Err(Fluke8508aError::OptionRequired(
                "Option 01 (Rear Input Terminals / Ratio) not installed on this Fluke 8508A".into(),
            ));
        }
        let cmd = format_input_command(terminal);
        self.link.write(&cmd, self.io_timeout)?;
        self.live_state.input_terminal = terminal;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Configures the Fluke 8508A for the requested function, range, resolution, filter,
    /// guard, High-Res ACV, and optional front/rear/ratio input routing.
    pub fn configure(&mut self, cfg: &Fluke8508aMeasureConfig) -> Result<(), Fluke8508aError> {
        if let Some(rng) = cfg.range {
            validate_input_limits(cfg.function, rng, cfg.expected_freq_hz)?;
        }

        if let Some(term) = cfg.input_terminal {
            self.set_input_terminal(term)?;
        }

        let eff_range = cfg
            .range
            .and_then(|r| covering_8508a_range(cfg.function, r))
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
                Fluke8508aResolution::Res6_5
            } else {
                cfg.resolution.clamp_max(Fluke8508aResolution::Res5_5)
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
        self.live_state.true_ohms = cfg.function == Fluke8508aFunction::TrueOhms;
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
        coupling: Fluke8508aCoupling,
        filter: Fluke8508aAcFilterBand,
        input_terminal: Option<Fluke8508aInputTerminal>,
    ) -> Result<(), Fluke8508aError> {
        let cfg = Fluke8508aMeasureConfig {
            function: Fluke8508aFunction::AcVolts,
            range: range_v,
            expected_freq_hz,
            resolution: Fluke8508aResolution::Res6_5,
            acv_hires: true,
            acv_coupling: coupling,
            acv_filter: filter,
            dc_filter_on: false,
            fast_mode: false,
            four_wire: false,
            guard_mode: self.live_state.guard_mode,
            input_terminal,
        };
        self.configure(&cfg)
    }

    /// Convenience helper for Option 01 Front/Rear Ratio mode (`INPUT RATIO`) on DCV or Ohms.
    pub fn configure_ratio(
        &mut self,
        function: Fluke8508aFunction,
        range: Option<f64>,
        resolution: Fluke8508aResolution,
    ) -> Result<(), Fluke8508aError> {
        if !(function == Fluke8508aFunction::DcVolts || function.is_resistance()) {
            return Err(Fluke8508aError::InvalidParameter(
                "Fluke 8508A Front/Rear Ratio mode is supported on DCV and Resistance functions"
                    .into(),
            ));
        }
        let cfg = Fluke8508aMeasureConfig {
            function,
            range,
            resolution,
            input_terminal: Some(Fluke8508aInputTerminal::Ratio),
            guard_mode: self.live_state.guard_mode,
            ..Default::default()
        };
        self.configure(&cfg)
    }

    /// Triggers a single reading (`RDG?`) and parses the numeric result.
    pub fn trigger_and_read(&mut self) -> Result<Fluke8508aReading, Fluke8508aError> {
        let read_tmo = self.io_timeout.max(Duration::from_secs(20));
        let raw = self.link.query("RDG?", read_tmo)?;
        let value = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(value);
        self.live_state.updated_at = now;
        Ok(Fluke8508aReading {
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
    ) -> Result<Vec<f64>, Fluke8508aError> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if cancel.load(Ordering::Relaxed) {
                return Err(Fluke8508aError::Cancelled);
            }
            let r = self.trigger_and_read()?;
            out.push(r.value);
        }
        Ok(out)
    }

    /// Synchronizes identity, hardware options, and active input terminal.
    pub fn sync_live_state(&mut self) -> Result<super::Fluke8508aLiveState, Fluke8508aError> {
        self.identify()?;
        let _ = self.query_options();
        let _ = self.query_input_terminal();
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(self.live_state.clone())
    }

    /// Acquires and enables Fluke 8508A Math Subtraction Zero NULL (Users Manual §§4-28..4-29):
    /// disables prior subtraction (`SUB_C OFF`), triggers one raw reading (`RDG?`), latches it
    /// via `C LAST_RDG`, enables `SUB_C ON`, and returns the verified `C?` subtraction constant.
    pub fn enable_zero_null(&mut self) -> Result<f64, Fluke8508aError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("SUB_C OFF", t)?;
        let _raw_rdg = self.trigger_and_read()?;
        self.link.write("C LAST_RDG", t)?;
        self.link.write("SUB_C ON", t)?;
        let raw_c = self.link.query("C?", t)?;
        parse_reading_reply(&raw_c)
    }

    /// Disables Fluke 8508A Math Subtraction Zero NULL (`SUB_C OFF`, Users Manual §4-28).
    pub fn disable_zero_null(&mut self) -> Result<(), Fluke8508aError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("SUB_C OFF", t)?;
        Ok(())
    }
}
