//! High-level measurement, zero-point nulling (`Z0X`/`Z1X`), thermal EMF reversal,
//! display, and safe-parking operations for the Keithley Model 182 / 182-M.

use super::{
    build_configure_commands, build_display_normal_command, build_display_text_command,
    parse_reading_reply, parse_u0_status_reply, parse_u1_error_reply, validate_182_range,
    Keithley182Driver, Keithley182Error, Keithley182Identity, Keithley182IntegrationRate,
    Keithley182MeasureConfig, Keithley182Resolution,
};
use crate::HardwareStateCertainty;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Single timestamped DC voltage reading from the Keithley Model 182 / 182-M.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley182Reading {
    pub value_v: f64,
    pub range_v: f64,
    pub resolution: Keithley182Resolution,
    pub integration_rate: Keithley182IntegrationRate,
    pub rel_applied: bool,
    pub timestamp: DateTime<Utc>,
}

/// Result of a polarity-reversed thermal EMF cancellation measurement on the Keithley 182.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keithley182ThermalReversalReading {
    pub positive_reading_v: f64,
    pub negative_reading_v: f64,
    /// `(+V - (-V)) / 2` — true signal with constant thermal EMF offset removed.
    pub corrected_value_v: f64,
    /// `(+V + (-V)) / 2` — residual thermal EMF offset present in the loop.
    pub thermal_emf_offset_v: f64,
}

/// Computes polarity-reversed thermal EMF cancellation:
/// `V_corr = (+V - (-V)) / 2`, `V_emf = (+V + (-V)) / 2`.
pub fn compute_182_thermal_reversal(v_pos: f64, v_neg: f64) -> Keithley182ThermalReversalReading {
    Keithley182ThermalReversalReading {
        positive_reading_v: v_pos,
        negative_reading_v: v_neg,
        corrected_value_v: 0.5 * (v_pos - v_neg),
        thermal_emf_offset_v: 0.5 * (v_pos + v_neg),
    }
}

impl Keithley182Driver {
    /// Identifies the Keithley 182 (`U0X`, `U2X`, `U14X`), checks `U1X` error status,
    /// and parks safely on the `30 V` range (`R5`).
    pub fn initialize(&mut self) -> Result<Keithley182Identity, Keithley182Error> {
        let u0 = self.query_str("U0X")?;
        let mut id = parse_u0_status_reply(&u0)?;
        if let Ok(fw) = self.query_str("U2X") {
            id.firmware = fw.trim().to_string();
        }
        if let Ok(msg) = self.query_str("U14X") {
            id.cal_message = msg.trim().to_string();
            self.live_state.stored_message = Some(id.cal_message.clone());
        }
        let errs = self.check_errors().unwrap_or_default();
        self.live_state.identity = id.clone();
        self.live_state.last_errors = errs;
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        let _ = self.park_safe();
        Ok(id)
    }

    /// Queries the `U1X` error status word and returns decoded active error descriptions.
    pub fn check_errors(&mut self) -> Result<Vec<String>, Keithley182Error> {
        let raw = self.query_str("U1X")?;
        let errs = parse_u1_error_reply(&raw)?;
        self.live_state.last_errors = errs.clone();
        self.live_state.updated_at = Utc::now();
        Ok(errs)
    }

    /// Applies a full [`Keithley182MeasureConfig`] over IEEE-488.1 DDC.
    pub fn configure(&mut self, cfg: &Keithley182MeasureConfig) -> Result<(), Keithley182Error> {
        let resolved_range = if cfg.autorange {
            30.0
        } else {
            validate_182_range(cfg.range_v)?
        };
        let cmds = build_configure_commands(cfg)?;
        for cmd in &cmds {
            self.write_cmd(cmd)?;
        }
        self.live_state.meter_range_v = resolved_range;
        self.live_state.autorange = cfg.autorange;
        self.live_state.resolution = cfg.resolution;
        self.live_state.integration_rate = cfg.integration_rate;
        self.live_state.analog_filter = cfg.analog_filter;
        self.live_state.digital_filter = cfg.digital_filter;
        self.live_state.rel_enabled = cfg.rel_enabled;
        if !cfg.rel_enabled {
            self.live_state.rel_offset_v = 0.0;
        }
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Triggers and reads a single DC voltage measurement (`X`).
    pub fn read_single(&mut self) -> Result<Keithley182Reading, Keithley182Error> {
        let raw = self.query_str("X")?;
        let value_v = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading_v = Some(value_v);
        self.live_state.updated_at = now;
        Ok(Keithley182Reading {
            value_v,
            range_v: self.live_state.meter_range_v,
            resolution: self.live_state.resolution,
            integration_rate: self.live_state.integration_rate,
            rel_applied: self.live_state.rel_enabled,
            timestamp: now,
        })
    }

    /// Acquires `samples` readings at the zero point (shorted input or 0 V calibrator),
    /// enables hardware relative nulling (`Z1X`), and records the measured zero offset.
    pub fn acquire_zero_point_null(&mut self, samples: usize) -> Result<f64, Keithley182Error> {
        let n = samples.clamp(1, 50);
        // Disable REL first so we measure the true raw zero offset.
        self.write_cmd("Z0X")?;
        self.live_state.rel_enabled = false;

        let mut sum = 0.0;
        for _ in 0..n {
            let r = self.read_single()?;
            sum += r.value_v;
        }
        let mean_zero = sum / (n as f64);

        // Engage hardware REL (Z1X) on the current zero point.
        self.write_cmd("Z1X")?;
        self.live_state.rel_enabled = true;
        self.live_state.rel_offset_v = mean_zero;
        self.live_state.updated_at = Utc::now();
        Ok(mean_zero)
    }

    /// Disables hardware relative / zero-point nulling (`Z0X`).
    pub fn disable_zero_null(&mut self) -> Result<(), Keithley182Error> {
        self.write_cmd("Z0X")?;
        self.live_state.rel_enabled = false;
        self.live_state.rel_offset_v = 0.0;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Parks the Keithley 182 on its safest highest range (`30 V`, `R5`, REL off, 6½ digits, 100 ms).
    pub fn park_safe(&mut self) -> Result<(), Keithley182Error> {
        self.write_cmd("Z0R5S2B1X")?;
        self.live_state.meter_range_v = 30.0;
        self.live_state.autorange = false;
        self.live_state.rel_enabled = false;
        self.live_state.rel_offset_v = 0.0;
        self.live_state.resolution = Keithley182Resolution::Digits6_5;
        self.live_state.integration_rate = Keithley182IntegrationRate::Slow100ms;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Displays a custom message on the front-panel VFD (`A1,'<msg>'X`).
    pub fn set_display_text(&mut self, text: &str) -> Result<(), Keithley182Error> {
        let cmd = build_display_text_command(text);
        self.write_cmd(&cmd)
    }

    /// Restores normal front-panel measurement display (`A0X`).
    pub fn clear_display_text(&mut self) -> Result<(), Keithley182Error> {
        self.write_cmd(build_display_normal_command())
    }
}
