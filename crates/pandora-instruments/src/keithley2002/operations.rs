//! Keithley Model 2002 measurement configuration, triggered reading acquisition,
//! scanner routing, setup storage, display control, and trace buffer operations.

use super::{
    build_ac_detector_cmd, build_autozero_cmd, build_digits_cmd, build_display_text_cmd,
    build_filter_cmd, build_format_elements_cmd, build_nplc_cmd, build_ocomp_cmd, build_range_cmd,
    build_route_close_cmd, build_select_function_cmd, covering_2002_range, parse_reading_reply,
    validate_input_limits, Keithley2002AutozeroType, Keithley2002DataElement, Keithley2002Driver,
    Keithley2002Error, Keithley2002FilterType, Keithley2002Function, KEITHLEY2002_MAX_OCOMP_OHMS,
};
use crate::HardwareStateCertainty;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Complete measurement configuration applied by [`Keithley2002Driver::configure_measurement`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2002MeasureConfig {
    pub function: Keithley2002Function,
    /// `Some(range)` locks the covering fixed range; `None` enables autorange.
    pub range: Option<f64>,
    pub nplc: f64,
    /// Display/transfer resolution (`4` = 3½ digits .. `9` = 8½ digits).
    pub digits: u8,
    pub autozero_enabled: bool,
    pub autozero_type: Keithley2002AutozeroType,
    pub line_sync: bool,
    /// Offset-compensated ohms (`RES` / `FRES` only, up to `200 kΩ`).
    pub ocomp: bool,
    pub filter_enabled: bool,
    pub filter_type: Keithley2002FilterType,
    pub filter_count: u16,
    /// Optional expected AC signal frequency (Hz) used to configure `:DET:FUNC` and `:DET:BAND`.
    #[serde(default)]
    pub expected_freq_hz: Option<f64>,
}

impl Default for Keithley2002MeasureConfig {
    fn default() -> Self {
        Self {
            function: Keithley2002Function::DcVolts,
            range: Some(20.0),
            nplc: 10.0,
            digits: 9,
            autozero_enabled: true,
            autozero_type: Keithley2002AutozeroType::Synchronous,
            line_sync: true,
            ocomp: false,
            filter_enabled: false,
            filter_type: Keithley2002FilterType::Repeat,
            filter_count: 10,
            expected_freq_hz: None,
        }
    }
}

/// One validated reading returned by the Keithley Model 2002.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2002Reading {
    pub value: f64,
    pub function: Keithley2002Function,
    pub range: f64,
    pub unit: String,
    pub timestamp_utc: DateTime<Utc>,
}

impl Keithley2002Driver {
    /// Applies a verified measurement configuration to the Keithley 2002.
    ///
    /// Enforces hardware input ceilings, NPLC/digits/filter bounds, idle-gated autozero updates
    /// (`:INIT:CONT OFF; :ABOR`), and `READ`-only ASCII data format (`:FORM:ELEM READ`).
    pub fn configure_measurement(
        &mut self,
        cfg: &Keithley2002MeasureConfig,
    ) -> Result<(), Keithley2002Error> {
        let resolved_range = match cfg.range {
            Some(r) if cfg.function.supports_manual_range() => {
                validate_input_limits(cfg.function, r)?;
                Some(covering_2002_range(cfg.function, r))
            }
            _ => None,
        };

        if cfg.ocomp {
            if !cfg.function.supports_ocomp() {
                return Err(Keithley2002Error::InvalidParameter(format!(
                    "Offset-compensated ohms is only valid for 2W/4W resistance, not {:?}",
                    cfg.function
                )));
            }
            if let Some(r) = resolved_range {
                if r > KEITHLEY2002_MAX_OCOMP_OHMS {
                    return Err(Keithley2002Error::InvalidParameter(format!(
                        "Offset-compensated ohms on Model 2002 is supported up to 20 kΩ (requested {r:E} Ω)"
                    )));
                }
            }
        }

        let func_cmd = build_select_function_cmd(cfg.function);
        let digits_cmd = build_digits_cmd(cfg.function, cfg.digits)?;
        let az_cmd = build_autozero_cmd(cfg.autozero_enabled, cfg.autozero_type);
        let fmt_cmd = build_format_elements_cmd(&[Keithley2002DataElement::Reading])?;
        let lsync_state = if cfg.line_sync { "ON" } else { "OFF" };

        let mut cmds = vec![
            az_cmd,
            format!(":SYST:LSYN:STAT {lsync_state}"),
            func_cmd,
            digits_cmd,
            fmt_cmd,
        ];

        // Disable OCOMP *before* setting a higher manual range (> 20 kΩ), because Keithley 2002
        // rejects or clamps `:RANG` above 20 kΩ while `:OCOM ON` is active. Conversely, when
        // enabling OCOMP, select the <= 20 kΩ range first and then enable `:OCOM ON`.
        if cfg.function.supports_ocomp() && !cfg.ocomp {
            cmds.push(build_ocomp_cmd(cfg.function, false)?);
        }
        if cfg.function.supports_manual_range() {
            cmds.push(build_range_cmd(cfg.function, resolved_range)?);
        }
        if cfg.function.supports_nplc_and_filter() {
            cmds.push(build_nplc_cmd(cfg.function, cfg.nplc)?);
            cmds.push(build_filter_cmd(
                cfg.function,
                cfg.filter_enabled,
                cfg.filter_type,
                cfg.filter_count,
            )?);
        }
        if cfg.function.supports_ocomp() && cfg.ocomp {
            cmds.push(build_ocomp_cmd(cfg.function, true)?);
        }
        if let Some(ac_det_cmd) = build_ac_detector_cmd(cfg.function, cfg.expected_freq_hz) {
            cmds.push(ac_det_cmd);
        }

        // Send each subsystem configuration as a short SCPI write (< 100 bytes) rather than a
        // single >300-byte compound line so older A10/A02 GPIB input buffers never overrun.
        let t = self.io_timeout.max(Duration::from_secs(10));
        for cmd in &cmds {
            self.link.write(cmd, t)?;
        }

        self.live_state.active_function = cfg.function;
        self.live_state.autorange = resolved_range.is_none();
        if let Some(r) = resolved_range {
            self.live_state.meter_range = r;
        }
        self.live_state.nplc = cfg.nplc;
        self.live_state.digits = cfg.digits;
        self.live_state.autozero_enabled = cfg.autozero_enabled;
        self.live_state.autozero_type = cfg.autozero_type;
        self.live_state.line_sync = cfg.line_sync;
        self.live_state.ocomp_on = cfg.ocomp && cfg.function.supports_ocomp();
        self.live_state.filter_enabled =
            cfg.filter_enabled && cfg.function.supports_nplc_and_filter();
        self.live_state.filter_type = cfg.filter_type;
        self.live_state.filter_count = cfg.filter_count;
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Triggers and fetches a single reading via `:READ?`.
    pub fn read_single(&mut self) -> Result<Keithley2002Reading, Keithley2002Error> {
        let t = self.reading_timeout();
        let raw = self.link.query(":READ?", t)?;
        self.record_reading(raw)
    }

    /// Reads the most recent reading without re-triggering (`:SENS:DATA:LAT?`).
    pub fn read_latest(&mut self) -> Result<Keithley2002Reading, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        let raw = self.link.query(":SENS:DATA:LAT?", t)?;
        self.record_reading(raw)
    }

    /// Waits for and returns the next fresh reading (`:SENS:DATA:FRES?`).
    pub fn read_fresh(&mut self) -> Result<Keithley2002Reading, Keithley2002Error> {
        let t = self.reading_timeout();
        let raw = self.link.query(":SENS:DATA:FRES?", t)?;
        self.record_reading(raw)
    }

    /// Acquires `count` consecutive triggered readings with cancellation support.
    pub fn read_samples(
        &mut self,
        count: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<Keithley2002Reading>, Keithley2002Error> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if cancel.load(Ordering::Relaxed) {
                return Err(Keithley2002Error::Cancelled);
            }
            out.push(self.read_single()?);
        }
        Ok(out)
    }

    /// Enables or disables the front-panel VFD display (`:DISP:ENAB ON|OFF`).
    pub fn set_display_enabled(&mut self, enabled: bool) -> Result<(), Keithley2002Error> {
        let state = if enabled { "ON" } else { "OFF" };
        let t = self.io_timeout.max(Duration::from_secs(4));
        self.link.write(&format!(":DISP:ENAB {state}"), t)?;
        self.live_state.display_enabled = enabled;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Displays or clears a user-defined text message on VFD window `1` (20 chars) or `2` (32 chars).
    pub fn set_display_message(
        &mut self,
        window: u8,
        text: Option<&str>,
    ) -> Result<(), Keithley2002Error> {
        let cmd = build_display_text_cmd(window, text)?;
        let t = self.io_timeout.max(Duration::from_secs(4));
        self.link.write(&cmd, t)?;
        Ok(())
    }

    /// Closes a single channel (`1..=10`) on an installed `2001-SCAN` / `2001-TCSCAN` card.
    pub fn route_close_channel(&mut self, channel: u8) -> Result<(), Keithley2002Error> {
        let max_ch = self.live_state.options.scanner.channel_count();
        let cmd = build_route_close_cmd(channel, max_ch)?;
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(&cmd, t)?;
        Ok(())
    }

    /// Opens all channels on an installed internal scanner card (`:ROUT:OPEN:ALL`).
    pub fn route_open_all(&mut self) -> Result<(), Keithley2002Error> {
        if !self.live_state.options.has_scanner() {
            return Err(Keithley2002Error::OptionRequired(
                "Internal scanner card (2001-SCAN / 2001-TCSCAN) not installed".to_string(),
            ));
        }
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(":ROUT:OPEN:ALL", t)?;
        Ok(())
    }

    /// Saves the current instrument setup to non-volatile memory slot `slot` (`*SAV <slot>`),
    /// validating against the installed memory option (`STD`: 0, `MEM1`: 0..=4, `MEM2`: 0..=9).
    pub fn save_setup(&mut self, slot: u8) -> Result<(), Keithley2002Error> {
        if !self.live_state.options.supports_save_slot(slot) {
            let max_slot = self
                .live_state
                .options
                .memory
                .max_setup_slots()
                .saturating_sub(1);
            return Err(Keithley2002Error::OptionRequired(format!(
                "Setup slot {slot} exceeds installed memory option {} (valid slots 0..={max_slot})",
                self.live_state.options.memory.label()
            )));
        }
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(&format!("*SAV {slot}"), t)?;
        Ok(())
    }

    /// Recalls a stored instrument setup from non-volatile memory slot `slot` (`*RCL <slot>`).
    pub fn recall_setup(&mut self, slot: u8) -> Result<(), Keithley2002Error> {
        if !self.live_state.options.supports_save_slot(slot) {
            let max_slot = self
                .live_state
                .options
                .memory
                .max_setup_slots()
                .saturating_sub(1);
            return Err(Keithley2002Error::OptionRequired(format!(
                "Setup slot {slot} exceeds installed memory option {} (valid slots 0..={max_slot})",
                self.live_state.options.memory.label()
            )));
        }
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(&format!("*RCL {slot}"), t)?;
        self.live_state.state_certainty = HardwareStateCertainty::Unknown {
            reason: format!("Recalled saved setup slot {slot}"),
        };
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Clears the internal reading trace buffer (`:TRAC:CLE`).
    pub fn trace_clear(&mut self) -> Result<(), Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(":TRAC:CLE", t)?;
        Ok(())
    }

    /// Configures trace buffer size and feed control (`:TRAC:POIN <n>; :TRAC:FEED:CONT NEXT`),
    /// enforcing the manual's memory-option limits (`2..=404` STD, `2..=1381` MEM1, `2..=5980` MEM2).
    pub fn trace_configure_points(&mut self, points: usize) -> Result<(), Keithley2002Error> {
        let max_points = self.live_state.options.memory.max_trace_points();
        if !(2..=max_points).contains(&points) {
            return Err(Keithley2002Error::InvalidParameter(format!(
                "Trace buffer points {points} out of range 2..={max_points} for {}",
                self.live_state.options.memory.label()
            )));
        }
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(
            &format!(":TRAC:CLE; :TRAC:POIN {points}; :TRAC:FEED SENS1; :TRAC:FEED:CONT NEXT"),
            t,
        )?;
        Ok(())
    }

    /// Reads all stored numeric readings from the internal trace buffer (`:TRAC:DATA?`).
    pub fn trace_read_data(&mut self) -> Result<Vec<f64>, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(15));
        let raw = self.link.query(":TRAC:DATA?", t)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for item in trimmed.split(',') {
            if !item.trim().is_empty() {
                out.push(parse_reading_reply(item)?);
            }
        }
        Ok(out)
    }

    /// Acquires and enables Keithley Model 2002 relative/null reference for the active function
    /// (`2002-900-01` §2.6: `:SENS:<func>:REF:ACQ`, `:SENS:<func>:REF:STAT ON`, readback `:SENS:<func>:REF?`).
    pub fn enable_zero_null(&mut self) -> Result<f64, Keithley2002Error> {
        let prefix = self.live_state.active_function.scpi_sense_prefix();
        let t = self.reading_timeout();
        self.link.write(&format!(":SENS:{prefix}:REF:ACQ"), t)?;
        self.link.write(&format!(":SENS:{prefix}:REF:STAT ON"), t)?;
        let raw = self.link.query(&format!(":SENS:{prefix}:REF?"), t)?;
        parse_reading_reply(&raw)
    }

    /// Disables Keithley Model 2002 relative/null reference for the active function
    /// (`2002-900-01` §2.6: `:SENS:<func>:REF:STAT OFF`).
    pub fn disable_zero_null(&mut self) -> Result<(), Keithley2002Error> {
        let prefix = self.live_state.active_function.scpi_sense_prefix();
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link
            .write(&format!(":SENS:{prefix}:REF:STAT OFF"), t)?;
        Ok(())
    }

    fn reading_timeout(&self) -> Duration {
        let line_hz = self.live_state.line_freq_hz.unwrap_or(50.0).max(50.0);
        let single_secs = (self.live_state.nplc / line_hz)
            * if self.live_state.autozero_enabled {
                3.0
            } else {
                1.5
            };
        let filter_mult = if self.live_state.filter_enabled {
            f64::from(self.live_state.filter_count.max(1))
        } else {
            1.0
        };
        let ocomp_mult = if self.live_state.ocomp_on { 2.5 } else { 1.0 };
        let est = (single_secs * filter_mult * ocomp_mult + 5.0).ceil() as u64;
        self.io_timeout.max(Duration::from_secs(est.clamp(10, 180)))
    }

    fn record_reading(&mut self, raw: String) -> Result<Keithley2002Reading, Keithley2002Error> {
        let value = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(value);
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = now;
        Ok(Keithley2002Reading {
            value,
            function: self.live_state.active_function,
            range: self.live_state.meter_range,
            unit: self.live_state.active_function.unit().to_string(),
            timestamp_utc: now,
        })
    }
}
