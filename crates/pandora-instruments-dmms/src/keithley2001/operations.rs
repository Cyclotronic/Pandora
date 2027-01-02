//! Keithley Model 2001 measurement configuration, triggered reading acquisition,
//! B-firmware-gated Model 1801 Nanovolt Preamp control, and display operations.

use super::{
    build_ac_detector_cmd, build_autozero_cmd, build_digits_cmd, build_display_text_cmd,
    build_filter_cmd, build_format_elements_cmd, build_nplc_cmd, build_ocomp_cmd,
    build_preamp_1801_cmd, build_range_cmd, build_select_function_cmd, covering_2001_range,
    parse_reading_reply, validate_input_limits, Keithley1801FilterSpeed, Keithley2001AutozeroType,
    Keithley2001DataElement, Keithley2001Driver, Keithley2001Error, Keithley2001FilterType,
    Keithley2001Function, KEITHLEY2001_MAX_OCOMP_OHMS,
};
use crate::HardwareStateCertainty;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Complete measurement configuration applied by [`Keithley2001Driver::configure_measurement`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2001MeasureConfig {
    pub function: Keithley2001Function,
    /// `Some(range)` locks the covering fixed range; `None` enables autorange.
    pub range: Option<f64>,
    pub nplc: f64,
    /// Display/transfer resolution (`4` = 3½ digits .. `8` = 7½ digits).
    pub digits: u8,
    pub autozero_enabled: bool,
    pub autozero_type: Keithley2001AutozeroType,
    pub line_sync: bool,
    /// Offset-compensated ohms (`RES` / `FRES` only, up to `20 kΩ` on Model 2001).
    pub ocomp: bool,
    pub filter_enabled: bool,
    pub filter_type: Keithley2001FilterType,
    pub filter_count: u16,
    /// Enables the Keithley Model 1801 Nanovolt Preamp option (strictly requires B-series firmware).
    pub preamp_1801_enabled: bool,
    /// Keithley 1801 Nanovolt Preamp chopper/analog filter speed (`Slow` / `Medium` / `Fast`).
    pub preamp_1801_filter: Keithley1801FilterSpeed,
    /// Optional expected AC signal frequency (Hz) used to configure `:DET:FUNC` and `:DET:BAND`.
    #[serde(default)]
    pub expected_freq_hz: Option<f64>,
}

impl Default for Keithley2001MeasureConfig {
    fn default() -> Self {
        Self {
            function: Keithley2001Function::DcVolts,
            range: Some(20.0),
            nplc: 10.0,
            digits: 8,
            autozero_enabled: true,
            autozero_type: Keithley2001AutozeroType::Synchronous,
            line_sync: true,
            ocomp: false,
            filter_enabled: false,
            filter_type: Keithley2001FilterType::Repeat,
            filter_count: 10,
            preamp_1801_enabled: false,
            preamp_1801_filter: Keithley1801FilterSpeed::Slow,
            expected_freq_hz: None,
        }
    }
}

/// One validated reading returned by the Keithley Model 2001 (with optional 1801 preamp active).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2001Reading {
    pub value: f64,
    pub function: Keithley2001Function,
    pub range: f64,
    pub preamp_1801_active: bool,
    pub unit: String,
    pub timestamp_utc: DateTime<Utc>,
}

impl Keithley2001Driver {
    /// Verifies that the connected Keithley 2001 reports B-series main firmware (required for
    /// Model 1801 Nanovolt Preamp support).
    pub fn ensure_1801_firmware_supported(&self) -> Result<(), Keithley2001Error> {
        if !self.live_state.identity.supports_1801_preamp() {
            let fw = self.live_state.identity.firmware_display_str();
            return Err(Keithley2001Error::PreampUnsupportedFirmware {
                firmware: if fw.is_empty() {
                    "unknown (run identify first)".to_string()
                } else {
                    fw
                },
            });
        }
        Ok(())
    }

    /// Applies a verified measurement configuration to the Keithley 2001.
    ///
    /// Enforces hardware input ceilings, B-series firmware gating for the Model 1801 Nanovolt
    /// Preamp, NPLC/digits/filter bounds, idle-gated autozero updates (`:INIT:CONT OFF; :ABOR`),
    /// and `READ`-only ASCII data format (`:FORM:ELEM READ`).
    pub fn configure_measurement(
        &mut self,
        cfg: &Keithley2001MeasureConfig,
    ) -> Result<(), Keithley2001Error> {
        if cfg.preamp_1801_enabled {
            self.ensure_1801_firmware_supported()?;
            if !cfg.function.supports_1801_preamp() {
                return Err(Keithley2001Error::InvalidParameter(format!(
                    "Keithley 1801 Nanovolt Preamp is not supported on {:?}",
                    cfg.function
                )));
            }
        }

        let resolved_range = match cfg.range {
            Some(r) if cfg.function.supports_manual_range() => {
                validate_input_limits(cfg.function, r, cfg.preamp_1801_enabled)?;
                Some(covering_2001_range(
                    cfg.function,
                    r,
                    cfg.preamp_1801_enabled,
                ))
            }
            _ => None,
        };

        if cfg.ocomp {
            if !cfg.function.supports_ocomp() {
                return Err(Keithley2001Error::InvalidParameter(format!(
                    "Offset-compensated ohms is only valid for 2W/4W resistance, not {:?}",
                    cfg.function
                )));
            }
            if let Some(r) = resolved_range {
                if r > KEITHLEY2001_MAX_OCOMP_OHMS {
                    return Err(Keithley2001Error::InvalidParameter(format!(
                        "Offset-compensated ohms on Model 2001 is supported up to 20 kΩ (requested {r:E} Ω)"
                    )));
                }
            }
        }

        let func_cmd = build_select_function_cmd(cfg.function);
        let digits_cmd = build_digits_cmd(cfg.function, cfg.digits)?;
        let az_cmd = build_autozero_cmd(cfg.autozero_enabled, cfg.autozero_type);
        let fmt_cmd = build_format_elements_cmd(&[Keithley2001DataElement::Reading])?;
        let lsync_state = if cfg.line_sync { "ON" } else { "OFF" };

        let mut parts = vec![
            az_cmd,
            format!(":SYST:LSYN:STAT {lsync_state}"),
            func_cmd,
            digits_cmd,
            fmt_cmd,
        ];

        if cfg.preamp_1801_enabled {
            parts.push(build_preamp_1801_cmd(
                cfg.function,
                true,
                cfg.preamp_1801_filter,
            )?);
        } else if self.live_state.preamp_1801_enabled
            && self.live_state.identity.supports_1801_preamp()
        {
            parts.push(build_preamp_1801_cmd(
                cfg.function,
                false,
                cfg.preamp_1801_filter,
            )?);
        }

        // Disable OCOMP *before* setting a higher manual range (> 20 kΩ), because Keithley 2001
        // rejects or clamps `:RANG` above 20 kΩ while `:OCOM ON` is active. Conversely, when
        // enabling OCOMP, select the <= 20 kΩ range first and then enable `:OCOM ON`.
        if cfg.function.supports_ocomp() && !cfg.ocomp {
            parts.push(build_ocomp_cmd(cfg.function, false)?);
        }
        if cfg.function.supports_manual_range() {
            parts.push(build_range_cmd(cfg.function, resolved_range)?);
        }
        if cfg.function.supports_nplc_and_filter() {
            parts.push(build_nplc_cmd(cfg.function, cfg.nplc)?);
            parts.push(build_filter_cmd(
                cfg.function,
                cfg.filter_enabled,
                cfg.filter_type,
                cfg.filter_count,
            )?);
        }
        if cfg.function.supports_ocomp() && cfg.ocomp {
            parts.push(build_ocomp_cmd(cfg.function, true)?);
        }
        if let Some(ac_det_cmd) = build_ac_detector_cmd(cfg.function, cfg.expected_freq_hz) {
            parts.push(ac_det_cmd);
        }

        let compound = parts.join("; ");
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write(&compound, t)?;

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
        self.live_state.preamp_1801_enabled = cfg.preamp_1801_enabled;
        self.live_state.preamp_1801_filter = cfg.preamp_1801_filter;
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Enables or disables the Keithley Model 1801 Nanovolt Preamp option (B-series firmware only).
    pub fn set_preamp_1801_state(
        &mut self,
        enabled: bool,
        filter_speed: Keithley1801FilterSpeed,
    ) -> Result<(), Keithley2001Error> {
        self.ensure_1801_firmware_supported()?;
        let func = if self.live_state.active_function.supports_1801_preamp() {
            self.live_state.active_function
        } else {
            Keithley2001Function::DcVolts
        };
        let cmd = build_preamp_1801_cmd(func, enabled, filter_speed)?;
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(&cmd, t)?;
        self.live_state.preamp_1801_enabled = enabled;
        self.live_state.preamp_1801_filter = filter_speed;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Triggers and fetches a single reading via `:READ?`.
    pub fn read_single(&mut self) -> Result<Keithley2001Reading, Keithley2001Error> {
        let t = self.reading_timeout();
        let raw = self.link.query(":READ?", t)?;
        self.record_reading(raw)
    }

    /// Reads the most recent reading without re-triggering (`:SENS:DATA:LAT?`).
    pub fn read_latest(&mut self) -> Result<Keithley2001Reading, Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        let raw = self.link.query(":SENS:DATA:LAT?", t)?;
        self.record_reading(raw)
    }

    /// Waits for and returns the next fresh reading (`:SENS:DATA:FRES?`).
    pub fn read_fresh(&mut self) -> Result<Keithley2001Reading, Keithley2001Error> {
        let t = self.reading_timeout();
        let raw = self.link.query(":SENS:DATA:FRES?", t)?;
        self.record_reading(raw)
    }

    /// Acquires `count` consecutive triggered readings with cancellation support.
    pub fn read_samples(
        &mut self,
        count: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<Keithley2001Reading>, Keithley2001Error> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if cancel.load(Ordering::Relaxed) {
                return Err(Keithley2001Error::Cancelled);
            }
            out.push(self.read_single()?);
        }
        Ok(out)
    }

    /// Enables or disables the front-panel VFD display (`:DISP:ENAB ON|OFF`).
    pub fn set_display_enabled(&mut self, enabled: bool) -> Result<(), Keithley2001Error> {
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
    ) -> Result<(), Keithley2001Error> {
        let cmd = build_display_text_cmd(window, text)?;
        let t = self.io_timeout.max(Duration::from_secs(4));
        self.link.write(&cmd, t)?;
        Ok(())
    }

    /// Acquires and enables Keithley Model 2001 relative/null reference for the active function
    /// (`2001-900-01` §3.6.2 & §4.19.9: `:SENS:<func>:REF:STAT OFF`, `:SENS:<func>:REF:ACQ`,
    /// `:SENS:<func>:REF:STAT ON`, readback `:SENS:<func>:REF?`).
    pub fn enable_zero_null(&mut self) -> Result<f64, Keithley2001Error> {
        let prefix = self.live_state.active_function.scpi_sense_prefix();
        let t = self.reading_timeout();
        self.link
            .write(&format!(":SENS:{prefix}:REF:STAT OFF"), t)?;
        self.link.write(&format!(":SENS:{prefix}:REF:ACQ"), t)?;
        self.link.write(&format!(":SENS:{prefix}:REF:STAT ON"), t)?;
        let raw = self.link.query(&format!(":SENS:{prefix}:REF?"), t)?;
        parse_reading_reply(&raw)
    }

    /// Disables Keithley Model 2001 relative/null reference for the active function
    /// (`2001-900-01` §4.19.9: `:SENS:<func>:REF:STAT OFF`).
    pub fn disable_zero_null(&mut self) -> Result<(), Keithley2001Error> {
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
        let preamp_extra = if self.live_state.preamp_1801_enabled {
            match self.live_state.preamp_1801_filter {
                Keithley1801FilterSpeed::Slow => 4.0,
                Keithley1801FilterSpeed::Medium => 2.0,
                Keithley1801FilterSpeed::Fast => 1.0,
            }
        } else {
            0.0
        };
        let ocomp_mult = if self.live_state.ocomp_on { 2.5 } else { 1.0 };
        let est = (single_secs * filter_mult * ocomp_mult + preamp_extra + 5.0).ceil() as u64;
        self.io_timeout.max(Duration::from_secs(est.clamp(10, 180)))
    }

    fn record_reading(&mut self, raw: String) -> Result<Keithley2001Reading, Keithley2001Error> {
        let value = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(value);
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = now;
        Ok(Keithley2001Reading {
            value,
            function: self.live_state.active_function,
            range: self.live_state.meter_range,
            preamp_1801_active: self.live_state.preamp_1801_enabled,
            unit: self.live_state.active_function.unit().to_string(),
            timestamp_utc: now,
        })
    }
}
