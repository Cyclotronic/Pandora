//! High-level measurement operations for the Datron / Wavetek Model 1271 DMM,
//! including High-Resolution ACV and Front / Rear input terminal switching.

use super::{
    build_measure_command, covering_1271_range, format_guard_command, format_input_command,
    parse_idn_reply, parse_reading_reply, validate_input_limits, Datron1271AcFilterBand,
    Datron1271Coupling, Datron1271Driver, Datron1271Error, Datron1271Function, Datron1271GuardMode,
    Datron1271Identity, Datron1271InputTerminal, Datron1271Options, Datron1271Resolution,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Complete configuration payload for a Datron 1271 measurement setup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1271MeasureConfig {
    pub function: Datron1271Function,
    /// Fixed nominal range (`Some(10.0)`), or `None` for autorange (`AUTO`).
    pub range: Option<f64>,
    /// Expected signal frequency in Hz (for ACV/ACI protection & `Auto` filter selection).
    pub expected_freq_hz: Option<f64>,
    pub resolution: Datron1271Resolution,
    /// Enables 6½-digit High-Resolution ACV mode (`RESL6`, `FAST_OFF`).
    pub acv_hires: bool,
    pub acv_coupling: Datron1271Coupling,
    pub acv_filter: Datron1271AcFilterBand,
    pub dc_filter_on: bool,
    pub fast_mode: bool,
    pub four_wire: bool,
    pub guard_mode: Datron1271GuardMode,
    /// Optional input terminal routing (`Front`, `Rear`, `Off`).
    pub input_terminal: Option<Datron1271InputTerminal>,
}

impl Default for Datron1271MeasureConfig {
    fn default() -> Self {
        Self {
            function: Datron1271Function::DcVolts,
            range: Some(10.0),
            expected_freq_hz: None,
            resolution: Datron1271Resolution::Res8_5,
            acv_hires: true,
            acv_coupling: Datron1271Coupling::AcCoupled,
            acv_filter: Datron1271AcFilterBand::Auto,
            dc_filter_on: true,
            fast_mode: false,
            four_wire: true,
            guard_mode: Datron1271GuardMode::Internal,
            input_terminal: None,
        }
    }
}

/// Single timestamped reading returned by the Datron 1271.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1271Reading {
    pub value: f64,
    pub function: Datron1271Function,
    pub input_terminal: Datron1271InputTerminal,
    pub range: f64,
    pub timestamp: DateTime<Utc>,
}

impl Datron1271Driver {
    /// Queries `*IDN?` and verifies the connected instrument is a Datron / Wavetek 1271.
    pub fn identify(&mut self) -> Result<Datron1271Identity, Datron1271Error> {
        let t = self.io_timeout;
        let raw = self.link.query("*IDN?", t)?;
        let idn = parse_idn_reply(&raw)?;
        self.live_state.identity = idn.clone();
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(idn)
    }

    /// Queries `*OPT?` and decodes installed Datron 1271 hardware options.
    pub fn query_options(&mut self) -> Result<Datron1271Options, Datron1271Error> {
        let t = self.io_timeout;
        let raw = self.link.query("*OPT?", t)?;
        let opts = Datron1271Options::parse(&raw);
        self.live_state.options = opts;
        self.live_state.updated_at = Utc::now();
        Ok(opts)
    }

    /// Switches front / rear input terminals (`INPUT FRONT`, `INPUT REAR`, `INPUT OFF`).
    ///
    /// Note: `INPUT` is command-only on the Datron 1271 (no `INPUT?` query exists); commanded
    /// state is tracked locally in `live_state.input_terminal`.
    pub fn set_input_terminal(
        &mut self,
        terminal: Datron1271InputTerminal,
    ) -> Result<(), Datron1271Error> {
        if terminal.uses_rear_inputs() && !self.live_state.options.opt40_rear_inputs {
            return Err(Datron1271Error::OptionRequired(
                "Option 40 (Rear Input Terminals) not installed on this Datron 1271".into(),
            ));
        }
        let cmd = format_input_command(terminal);
        self.link.write(&cmd, self.io_timeout)?;
        self.live_state.input_terminal = terminal;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Sets the guard connection mode via standalone command `GUARD LCL` / `GUARD REM`.
    pub fn set_guard_mode(&mut self, mode: Datron1271GuardMode) -> Result<(), Datron1271Error> {
        self.link
            .write(format_guard_command(mode), self.io_timeout)?;
        self.live_state.guard_mode = mode;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Configures the Datron 1271 for the requested function, range, resolution, filter,
    /// guard, High-Res ACV, and optional front/rear input routing.
    pub fn configure(&mut self, cfg: &Datron1271MeasureConfig) -> Result<(), Datron1271Error> {
        if cfg.function == Datron1271Function::AcVolts && !self.live_state.options.opt10_acv {
            return Err(Datron1271Error::OptionRequired(
                "Option 10 (ACV) required".into(),
            ));
        }
        if cfg.function.is_resistance() && !self.live_state.options.opt20_ohms {
            return Err(Datron1271Error::OptionRequired(
                "Option 20 (Ohms) required".into(),
            ));
        }
        if matches!(
            cfg.function,
            Datron1271Function::DcCurrent | Datron1271Function::AcCurrent
        ) && !self.live_state.options.opt30_current
        {
            return Err(Datron1271Error::OptionRequired(
                "Option 30 (Current) required".into(),
            ));
        }

        if let Some(rng) = cfg.range {
            validate_input_limits(cfg.function, rng, cfg.expected_freq_hz)?;
        }

        if let Some(term) = cfg.input_terminal {
            self.set_input_terminal(term)?;
        }

        let eff_range = cfg
            .range
            .and_then(|r| covering_1271_range(cfg.function, r))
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
        self.set_guard_mode(cfg.guard_mode)?;

        self.live_state.active_function = cfg.function;
        self.live_state.autorange = eff_range.is_none();
        if let Some(r) = eff_range {
            self.live_state.meter_range = r;
        }
        let is_hi_ohms = cfg.function == Datron1271Function::HighVoltageOhms
            || (cfg.function.is_resistance()
                && cfg.function != Datron1271Function::TrueOhms
                && eff_range.is_some_and(|r| r > 2.0e6));
        self.live_state.resolution = if cfg.function.is_ac() {
            if cfg.function == Datron1271Function::AcVolts && cfg.acv_hires {
                Datron1271Resolution::Res6_5
            } else {
                cfg.resolution.clamp_max(Datron1271Resolution::Res5_5)
            }
        } else if is_hi_ohms {
            cfg.resolution.clamp_max(Datron1271Resolution::Res6_5)
        } else {
            cfg.resolution.clamp_max(cfg.function.max_resolution())
        };
        self.live_state.acv_hires = cfg.acv_hires;
        self.live_state.acv_coupling = cfg.acv_coupling;
        self.live_state.acv_filter = cfg.acv_filter;
        self.live_state.dc_filter_on = cfg.dc_filter_on;
        self.live_state.fast_mode = cfg.fast_mode && !(cfg.function.is_ac() && cfg.acv_hires);
        self.live_state.four_wire = cfg.four_wire;
        self.live_state.true_ohms = cfg.function == Datron1271Function::TrueOhms;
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
        coupling: Datron1271Coupling,
        filter: Datron1271AcFilterBand,
        input_terminal: Option<Datron1271InputTerminal>,
    ) -> Result<(), Datron1271Error> {
        let cfg = Datron1271MeasureConfig {
            function: Datron1271Function::AcVolts,
            range: range_v,
            expected_freq_hz,
            resolution: Datron1271Resolution::Res6_5,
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

    /// Triggers a single reading (`X?`) and parses the numeric result.
    pub fn trigger_and_read(&mut self) -> Result<Datron1271Reading, Datron1271Error> {
        let read_tmo = self.io_timeout.max(Duration::from_secs(20));
        let raw = self.link.query("X?", read_tmo)?;
        let value = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(value);
        self.live_state.updated_at = now;
        Ok(Datron1271Reading {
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
    ) -> Result<Vec<f64>, Datron1271Error> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if cancel.load(Ordering::Relaxed) {
                return Err(Datron1271Error::Cancelled);
            }
            let r = self.trigger_and_read()?;
            out.push(r.value);
        }
        Ok(out)
    }

    /// Synchronizes identity and hardware options (`*IDN?`, `*OPT?`).
    ///
    /// Note: `INPUT` and `SELFCORR` are command-only headers on the Datron 1271 with no query
    /// form, so they are intentionally not queried here.
    pub fn sync_live_state(&mut self) -> Result<super::Datron1271LiveState, Datron1271Error> {
        self.identify()?;
        let _ = self.query_options();
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(self.live_state.clone())
    }

    /// Initializes the Datron 1271 for deterministic metrology acquisition:
    /// syncs identity/options, clears status (`*CLS`), routes the selected `INPUT` terminal,
    /// sets `GUARD`, selects external trigger (`TRG_SRCE EXT`) with `DELAY 0` so `X?`
    /// triggers a fresh full-resolution integration, and configures `SELFCORR`.
    pub fn initialize_for_metrology(
        &mut self,
        input_terminal: Datron1271InputTerminal,
        guard_mode: Datron1271GuardMode,
        selfcorr: bool,
    ) -> Result<super::Datron1271LiveState, Datron1271Error> {
        self.sync_live_state()?;
        let t = self.io_timeout;
        self.link.write("*CLS", t)?;
        self.set_input_terminal(input_terminal)?;
        self.set_guard_mode(guard_mode)?;
        self.link.write("TRG_SRCE EXT", t)?;
        self.link.write("DELAY 0", t)?;
        self.set_selfcorr(selfcorr)?;
        Ok(self.live_state.clone())
    }

    /// Acquires and enables Datron 1271 Math Subtraction Zero NULL (User Manual §§5-58..5-59):
    /// disables prior subtraction (`SUB_C OFF`), triggers one raw reading (`X?`), latches it
    /// via `C LAST_RDG`, enables `SUB_C ON`, and returns the verified `C?` subtraction constant.
    pub fn enable_zero_null(&mut self) -> Result<f64, Datron1271Error> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("SUB_C OFF", t)?;
        let _raw_rdg = self.trigger_and_read()?;
        self.link.write("C LAST_RDG", t)?;
        self.link.write("SUB_C ON", t)?;
        let raw_c = self.link.query("C?", t)?;
        parse_reading_reply(&raw_c)
    }

    /// Disables Datron 1271 Math Subtraction Zero NULL (`SUB_C OFF`, User Manual §5-58).
    pub fn disable_zero_null(&mut self) -> Result<(), Datron1271Error> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("SUB_C OFF", t)?;
        Ok(())
    }
}
