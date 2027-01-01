//! High-level measurement, zero-point nulling, thermal EMF reversal, and parking
//! operations for the HP / Agilent / Keysight 34420A NanoVolt / Micro-Ohm Meter.

use super::{
    build_configure_commands, build_display_text_command, parse_error_reply, parse_idn_reply,
    parse_reading_reply, validate_34420a_range, Hp34420aDriver, Hp34420aError, Hp34420aFunction,
    Hp34420aIdentity, Hp34420aMeasureConfig,
};
use crate::HardwareStateCertainty;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Single timestamped reading from an HP / Agilent 34420A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hp34420aReading {
    pub timestamp: DateTime<Utc>,
    pub function: Hp34420aFunction,
    pub range: f64,
    pub value_si: f64,
    pub null_active: bool,
    pub null_offset_si: f64,
}

/// Result of a polarity-reversed measurement pair (`+V` and `-V`) cancelling thermal EMF.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Hp34420aThermalReversalReading {
    pub positive_reading_si: f64,
    pub negative_reading_si: f64,
    /// `(+V - (-V)) / 2` — true signal with constant thermal EMF cancelled.
    pub corrected_value_si: f64,
    /// `(+V + (-V)) / 2` — estimated constant thermal EMF offset in the circuit.
    pub thermal_emf_offset_si: f64,
}

/// Computes the thermal-EMF-cancelled value and residual thermal EMF from a `+V` / `-V` pair.
pub fn compute_thermal_reversal(pos_si: f64, neg_si: f64) -> Hp34420aThermalReversalReading {
    Hp34420aThermalReversalReading {
        positive_reading_si: pos_si,
        negative_reading_si: neg_si,
        corrected_value_si: (pos_si - neg_si) * 0.5,
        thermal_emf_offset_si: (pos_si + neg_si) * 0.5,
    }
}

impl Hp34420aDriver {
    /// Queries `*IDN?` and updates the driver's live identity snapshot.
    pub fn identify(&mut self) -> Result<Hp34420aIdentity, Hp34420aError> {
        let raw = self.query_str("*IDN?")?;
        let id = parse_idn_reply(&raw)?;
        self.live_state.identity = id.clone();
        self.live_state.updated_at = Utc::now();
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        Ok(id)
    }

    /// Initializes the HP 34420A into a clean, deterministic remote state (`*CLS`, `SYST:REM`),
    /// verifies `*IDN?`, and drains any pre-existing error queue entries.
    pub fn initialize(&mut self) -> Result<Hp34420aIdentity, Hp34420aError> {
        let _ = self.write_cmd("*CLS");
        let id = self.identify()?;
        let _ = self.drain_errors();
        Ok(id)
    }

    /// Applies an [`Hp34420aMeasureConfig`] to the meter and checks `SYST:ERR?`.
    pub fn configure(&mut self, cfg: &Hp34420aMeasureConfig) -> Result<(), Hp34420aError> {
        let cmds = build_configure_commands(cfg)?;
        let resolved_range = if cfg.autorange {
            *cfg.function.ranges().last().unwrap_or(&100.0)
        } else {
            validate_34420a_range(cfg.function, cfg.range)?
        };
        for cmd in &cmds {
            self.write_cmd(cmd)?;
        }
        self.live_state.active_function = cfg.function;
        self.live_state.active_channel = cfg.function.channel();
        self.live_state.meter_range = resolved_range;
        self.live_state.autorange = cfg.autorange;
        self.live_state.nplc = super::snap_34420a_nplc(cfg.nplc);
        self.live_state.autozero_enabled = cfg.autozero;
        self.live_state.filter_enabled = cfg.filter_enabled;
        self.live_state.filter_type = cfg.filter_type;
        self.live_state.digital_filter_response = cfg.digital_filter_response;
        self.live_state.ocomp_on = cfg.ocomp;
        self.live_state.voltage_limit = cfg.voltage_limit;
        self.live_state.null_enabled = cfg.null_enabled;
        if let Some(offs) = cfg.null_offset_si {
            self.live_state.null_offset_si = offs;
        } else if !cfg.null_enabled {
            self.live_state.null_offset_si = 0.0;
        }
        self.live_state.updated_at = Utc::now();
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.check_no_errors()
    }

    /// Acquires `sample_count` zero-point readings (with a copper short connected at the input),
    /// averages them, programs `CALC:FUNC NULL; CALC:NULL:OFFS <mean>; CALC:STAT ON`, and returns
    /// the stored null offset in SI units.
    pub fn acquire_zero_point_null(&mut self, sample_count: usize) -> Result<f64, Hp34420aError> {
        let n = sample_count.clamp(1, 64);
        self.write_cmd("CALC:STAT OFF")?;
        let mut sum = 0.0;
        for _ in 0..n {
            let raw = self.query_str("READ?")?;
            sum += parse_reading_reply(&raw)?;
        }
        let mean_offset = sum / (n as f64);
        self.write_cmd("CALC:FUNC NULL")?;
        self.write_cmd(&format!("CALC:NULL:OFFS {mean_offset:.9E}"))?;
        self.write_cmd("CALC:STAT ON")?;
        self.live_state.null_enabled = true;
        self.live_state.null_offset_si = mean_offset;
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()?;
        Ok(mean_offset)
    }

    /// Disables zero-point nulling (`CALC:STAT OFF`).
    pub fn clear_zero_point_null(&mut self) -> Result<(), Hp34420aError> {
        self.write_cmd("CALC:STAT OFF")?;
        self.live_state.null_enabled = false;
        self.live_state.null_offset_si = 0.0;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Triggers and reads a single measurement (`READ?`).
    pub fn read_single(&mut self) -> Result<Hp34420aReading, Hp34420aError> {
        let raw = self.query_str("READ?")?;
        let val = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(val);
        self.live_state.updated_at = now;
        Ok(Hp34420aReading {
            timestamp: now,
            function: self.live_state.active_function,
            range: self.live_state.meter_range,
            value_si: val,
            null_active: self.live_state.null_enabled,
            null_offset_si: self.live_state.null_offset_si,
        })
    }

    /// Acquires `samples` readings, discarding the first `discard` settling samples, and returns
    /// `(mean, std_dev, kept_samples)`.
    pub fn read_averaged(
        &mut self,
        samples: usize,
        discard: usize,
    ) -> Result<(f64, f64, Vec<f64>), Hp34420aError> {
        let keep = samples.max(1);
        for _ in 0..discard {
            let _ = self.read_single()?;
        }
        let mut vals = Vec::with_capacity(keep);
        for _ in 0..keep {
            vals.push(self.read_single()?.value_si);
        }
        let mean = vals.iter().sum::<f64>() / (vals.len() as f64);
        let std_dev = if vals.len() > 1 {
            let var = vals
                .iter()
                .map(|v| {
                    let d = v - mean;
                    d * d
                })
                .sum::<f64>()
                / ((vals.len() - 1) as f64);
            var.sqrt()
        } else {
            0.0
        };
        Ok((mean, std_dev, vals))
    }

    /// Parks the meter in a safe high-impedance state: CH1 `100 V` DCV, Null OFF, Filter ON.
    pub fn park_safe(&mut self) -> Result<(), Hp34420aError> {
        let safe_cfg = Hp34420aMeasureConfig {
            function: Hp34420aFunction::DcVoltsCh1,
            range: 100.0,
            autorange: false,
            nplc: 1.0,
            autozero: true,
            filter_enabled: true,
            null_enabled: false,
            null_offset_si: None,
            ..Hp34420aMeasureConfig::default()
        };
        self.configure(&safe_cfg)
    }

    /// Displays up to 12 ASCII characters on the front-panel VFD (`DISP:TEXT`).
    pub fn set_display_text(&mut self, text: &str) -> Result<(), Hp34420aError> {
        let cmd = build_display_text_command(text);
        self.write_cmd(&cmd)
    }

    /// Restores normal front-panel measurement display (`DISP:TEXT:CLE`).
    pub fn clear_display_text(&mut self) -> Result<(), Hp34420aError> {
        self.write_cmd("DISP:TEXT:CLE")
    }

    /// Drains up to 32 queued entries from `SYST:ERR?`, returning non-zero errors.
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, Hp34420aError> {
        let mut errs = Vec::new();
        for _ in 0..32 {
            let raw = self.query_str("SYST:ERR?")?;
            let (code, msg) = parse_error_reply(&raw)?;
            if code == 0 {
                break;
            }
            self.live_state.last_error = Some((code, msg.clone()));
            errs.push((code, msg));
        }
        Ok(errs)
    }

    /// Drains `SYST:ERR?` and returns `Err(Hp34420aError::Errors(..))` if any errors were present.
    pub fn check_no_errors(&mut self) -> Result<(), Hp34420aError> {
        let errs = self.drain_errors()?;
        if errs.is_empty() {
            Ok(())
        } else {
            Err(Hp34420aError::Errors(errs))
        }
    }
}
