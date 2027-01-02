//! Unified Reference DMM session dispatch layer (`PrimaryDmmSession`).
//!
//! Routes every measurement, verification, calibration, linearity, AC flatness,
//! display-blank, local-release, emergency-reset, and calibration-backup operation
//! to the actual selected [`PrimaryReferenceDmm`] driver instead of hardcoding
//! [`Hp3458ADriver`].

use crate::protocol::{EngineEvent, PrimaryReferenceDmm, RunConfiguration};
use crate::vault;
use chrono::Utc;
use crossbeam_channel::Sender;
use pandora_instruments::{
    datron1271::{
        covering_1271_range, Datron1271Driver, Datron1271Error, Datron1271Function,
        Datron1271MeasureConfig,
    },
    datron1281::{
        covering_1281_range, Datron1281Driver, Datron1281Error, Datron1281Function,
        Datron1281MeasureConfig,
    },
    datron4950::{
        covering_4950_range, Datron4950Driver, Datron4950Error, Datron4950Function,
        Datron4950MeasureConfig,
    },
    fluke8508a::{
        covering_8508a_range, Fluke8508aDriver, Fluke8508aError, Fluke8508aFunction,
        Fluke8508aMeasureConfig,
    },
    hp34420a::{
        Hp34420aDigitalFilterResponse, Hp34420aDriver, Hp34420aError, Hp34420aFunction,
        Hp34420aMeasureConfig, Hp34420aVoltageLimit,
    },
    hp3458a::{Hp3458ADriver, Meter3458ABackup, MeterError},
    keithley182::{Keithley182Driver, Keithley182Error, Keithley182MeasureConfig},
    keithley2001::{
        covering_2001_range, Keithley2001AutozeroType, Keithley2001Driver, Keithley2001Error,
        Keithley2001FilterType, Keithley2001Function, Keithley2001MeasureConfig,
        KEITHLEY2001_MAX_NPLC, KEITHLEY2001_MAX_OCOMP_OHMS, KEITHLEY2001_MIN_NPLC,
    },
    keithley2002::{
        covering_2002_range, Keithley2002Driver, Keithley2002Error, Keithley2002FilterType,
        Keithley2002Function, Keithley2002MeasureConfig, KEITHLEY2002_MAX_NPLC,
        KEITHLEY2002_MAX_OCOMP_OHMS, KEITHLEY2002_MIN_NPLC,
    },
    keithley2182::{
        Keithley2182Driver, Keithley2182Error, Keithley2182FilterMode, Keithley2182Function,
        Keithley2182MeasureConfig,
    },
    siglent_sdm3065x::{
        covering_sdm3065x_range, sdm3065x_uncertainty_for_value, snap_sdm3065x_nplc,
        SiglentSdm3065xAutozero, SiglentSdm3065xCalWindow, SiglentSdm3065xDriver,
        SiglentSdm3065xError, SiglentSdm3065xFunction, SiglentSdm3065xMeasureConfig,
    },
    CalFunction, Hp3458ADisplayState, Meter3458ALiveState,
};
use pandora_transport::{EndpointConfig, GpibSession};
use serde::{Deserialize, Serialize};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Unified reading error returned by [`PrimaryDmmSession::read_burst_streaming_cancellable`].
#[derive(Debug, Clone)]
pub enum PrimaryDmmReadError {
    Overload,
    Cancelled,
    Other(String),
}

impl std::fmt::Display for PrimaryDmmReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Overload => write!(f, "Reference DMM input overload"),
            Self::Cancelled => write!(f, "Measurement cancelled"),
            Self::Other(msg) => write!(f, "{msg}"),
        }
    }
}

/// Non-3458A Reference DMM self-test & calibration-constants backup artifact saved to disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenericDmmBackup {
    pub dmm_model: String,
    pub serial: String,
    pub firmware: String,
    pub captured_at_utc: String,
    pub self_test_passed: Option<bool>,
    pub self_test_code: Option<i32>,
    pub self_test_faults: Vec<String>,
    pub cal_unlocked: Option<bool>,
    pub cal_date: Option<String>,
    pub cal_due_date: Option<String>,
    pub cal_count: Option<u32>,
    pub cal_data_raw: Option<String>,
    pub notes: String,
}

/// Outcome of [`PrimaryDmmSession::capture_dmm_backup`].
pub enum DmmBackupOutcome {
    Hp3458A {
        json_path: PathBuf,
        nvram_bin_path: Option<PathBuf>,
        backup: Meter3458ABackup,
    },
    Generic {
        json_path: PathBuf,
        backup: GenericDmmBackup,
    },
}

/// Unified Reference DMM driver wrapper holding the active [`PrimaryReferenceDmm`] driver.
#[allow(clippy::large_enum_variant)]
pub enum PrimaryDmmDriver {
    Hp3458A(Hp3458ADriver),
    Keithley2002(Keithley2002Driver),
    Keithley2001(Keithley2001Driver),
    Fluke8508a(Fluke8508aDriver),
    Datron1281(Datron1281Driver),
    Datron1271(Datron1271Driver),
    Datron4950(Datron4950Driver),
    Hp34420a(Hp34420aDriver),
    Keithley182(Keithley182Driver),
    Keithley2182(Keithley2182Driver),
    SiglentSdm3065x(SiglentSdm3065xDriver),
}

/// Active Reference DMM session paired with the bench [`RunConfiguration`] preferences.
pub struct PrimaryDmmSession {
    pub driver: PrimaryDmmDriver,
    config: RunConfiguration,
    last_configured_range_si: Option<f64>,
    last_configured_func: CalFunction,
}

fn format_dmm_error_list(errors: &[(i32, String)]) -> String {
    if errors.is_empty() {
        return " (0 errors)".to_string();
    }
    let items: Vec<String> = errors
        .iter()
        .take(5)
        .map(|(code, msg)| format!("{code}: {msg}"))
        .collect();
    let suffix = if errors.len() > 5 {
        format!(" (+{} more)", errors.len() - 5)
    } else {
        String::new()
    };
    format!(" ({} error(s): {}{suffix})", errors.len(), items.join("; "))
}

impl PrimaryDmmSession {
    /// Wraps an already-opened [`GpibSession`] in the concrete driver matching `config.primary_dmm`.
    pub fn new(sess: Box<dyn GpibSession>, config: &RunConfiguration, tmo: Duration) -> Self {
        let driver = match config.primary_dmm {
            PrimaryReferenceDmm::Hp3458A => {
                let mut m = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                m.set_ocomp_policy(config.meter_ocomp_mode, config.meter_ocomp_delay_secs);
                m.set_ac_aperture_secs(config.ac_aperture_secs);
                PrimaryDmmDriver::Hp3458A(m)
            }
            PrimaryReferenceDmm::Keithley2002 => {
                PrimaryDmmDriver::Keithley2002(Keithley2002Driver::new(sess).with_io_timeout(tmo))
            }
            PrimaryReferenceDmm::Keithley2001 => {
                PrimaryDmmDriver::Keithley2001(Keithley2001Driver::new(sess).with_io_timeout(tmo))
            }
            PrimaryReferenceDmm::Fluke8508a => {
                PrimaryDmmDriver::Fluke8508a(Fluke8508aDriver::new(sess).with_io_timeout(tmo))
            }
            PrimaryReferenceDmm::Datron1281 => {
                PrimaryDmmDriver::Datron1281(Datron1281Driver::new(sess).with_io_timeout(tmo))
            }
            PrimaryReferenceDmm::Datron1271 => {
                PrimaryDmmDriver::Datron1271(Datron1271Driver::new(sess).with_io_timeout(tmo))
            }
            PrimaryReferenceDmm::Datron4950 => {
                let mut d = Datron4950Driver::new(sess).with_io_timeout(tmo);
                d.set_shunt_4953_enabled(config.datron4950_shunt_4953);
                PrimaryDmmDriver::Datron4950(d)
            }
            PrimaryReferenceDmm::Hp34420a => {
                PrimaryDmmDriver::Hp34420a(Hp34420aDriver::new(sess).with_timeout(tmo))
            }
            PrimaryReferenceDmm::Keithley182 => {
                PrimaryDmmDriver::Keithley182(Keithley182Driver::new(sess).with_timeout(tmo))
            }
            PrimaryReferenceDmm::Keithley2182 => {
                PrimaryDmmDriver::Keithley2182(Keithley2182Driver::new(sess).with_timeout(tmo))
            }
            PrimaryReferenceDmm::SiglentSdm3065x => PrimaryDmmDriver::SiglentSdm3065x(
                SiglentSdm3065xDriver::new(sess).with_io_timeout(tmo),
            ),
        };
        Self {
            driver,
            config: config.clone(),
            last_configured_range_si: None,
            last_configured_func: CalFunction::DcVolts,
        }
    }

    pub const fn kind(&self) -> PrimaryReferenceDmm {
        match &self.driver {
            PrimaryDmmDriver::Hp3458A(_) => PrimaryReferenceDmm::Hp3458A,
            PrimaryDmmDriver::Keithley2002(_) => PrimaryReferenceDmm::Keithley2002,
            PrimaryDmmDriver::Keithley2001(_) => PrimaryReferenceDmm::Keithley2001,
            PrimaryDmmDriver::Fluke8508a(_) => PrimaryReferenceDmm::Fluke8508a,
            PrimaryDmmDriver::Datron1281(_) => PrimaryReferenceDmm::Datron1281,
            PrimaryDmmDriver::Datron1271(_) => PrimaryReferenceDmm::Datron1271,
            PrimaryDmmDriver::Datron4950(_) => PrimaryReferenceDmm::Datron4950,
            PrimaryDmmDriver::Hp34420a(_) => PrimaryReferenceDmm::Hp34420a,
            PrimaryDmmDriver::Keithley182(_) => PrimaryReferenceDmm::Keithley182,
            PrimaryDmmDriver::Keithley2182(_) => PrimaryReferenceDmm::Keithley2182,
            PrimaryDmmDriver::SiglentSdm3065x(_) => PrimaryReferenceDmm::SiglentSdm3065x,
        }
    }

    /// Returns `true` when OEM-verified volatile hardware Zero NULL (`MATH NULL` / `REL` /
    /// `SUB_C` / `CALC:FUNC NULL` / `:NULL:STAT`) is implemented for this DMM model.
    ///
    /// Note: The Datron / Wavetek 4950 has no volatile math/null subtraction mode; its `ZERO?`
    /// command writes to non-volatile RAM (0% band of DCV/DCI/Ohms only) and can only be cleared
    /// by entering Calibration Mode (`ENBCAL CERTIFIED` with the rear switch enabled).
    pub const fn supports_zero_null(&self) -> bool {
        !matches!(&self.driver, PrimaryDmmDriver::Datron4950(_))
    }

    /// Acquires a fresh zero reference reading and enables hardware math NULL / REL on the DMM,
    /// returning the stored null offset read back from the instrument.
    pub fn enable_zero_null(&mut self) -> Result<f64, String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(m) => m.enable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2002(m) => m.enable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2001(m) => m.enable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Fluke8508a(m) => m.enable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Datron1281(m) => m.enable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Datron1271(m) => m.enable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Hp34420a(m) => {
                m.acquire_zero_point_null(1).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Keithley182(m) => {
                m.acquire_zero_point_null(1).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Keithley2182(m) => {
                let ch = m.live_state().active_channel;
                m.acquire_zero_point_null(ch).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::SiglentSdm3065x(m) => m.enable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Datron4950(_) => Err(
                "Datron 4950 has no volatile MATH/NULL/REL mode (its Input Zero `ZERO?` writes \
                 to non-volatile RAM and can only be cleared in Calibration Mode)"
                    .to_string(),
            ),
        }
    }

    /// Disables and clears hardware math NULL / REL on the DMM.
    pub fn disable_zero_null(&mut self) -> Result<(), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(m) => m.disable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2002(m) => m.disable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2001(m) => m.disable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Fluke8508a(m) => m.disable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Datron1281(m) => m.disable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Datron1271(m) => m.disable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Hp34420a(m) => m.clear_zero_point_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley182(m) => m.disable_zero_null().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2182(m) => {
                let ch = m.live_state().active_channel;
                m.clear_zero_point_null(ch).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::SiglentSdm3065x(m) => {
                m.disable_zero_null().map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Datron4950(_) => Err(
                "Datron 4950 has no volatile MATH/NULL/REL mode (its Input Zero `ZERO?` writes \
                 to non-volatile RAM and can only be cleared in Calibration Mode)"
                    .to_string(),
            ),
        }
    }

    pub fn as_3458a(&self) -> Option<&Hp3458ADriver> {
        match &self.driver {
            PrimaryDmmDriver::Hp3458A(d) => Some(d),
            _ => None,
        }
    }

    pub fn as_3458a_mut(&mut self) -> Option<&mut Hp3458ADriver> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => Some(d),
            _ => None,
        }
    }

    pub fn is_simulated(&self) -> bool {
        match &self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                matches!(d.session().endpoint(), EndpointConfig::Simulated { .. })
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                matches!(d.session().endpoint(), EndpointConfig::Simulated { .. })
            }
            PrimaryDmmDriver::Datron1281(d) => {
                matches!(d.session().endpoint(), EndpointConfig::Simulated { .. })
            }
            PrimaryDmmDriver::Datron1271(d) => {
                matches!(d.session().endpoint(), EndpointConfig::Simulated { .. })
            }
            PrimaryDmmDriver::Datron4950(d) => {
                matches!(d.session().endpoint(), EndpointConfig::Simulated { .. })
            }
            _ => matches!(self.config.meter_endpoint, EndpointConfig::Simulated { .. }),
        }
    }

    pub fn active_range_si(&self) -> Option<f64> {
        let live = match &self.driver {
            PrimaryDmmDriver::Hp3458A(d) => Some(d.live_state().meter_range),
            PrimaryDmmDriver::Keithley2002(d) => Some(d.live_state().meter_range),
            PrimaryDmmDriver::Keithley2001(d) => Some(d.live_state().meter_range),
            PrimaryDmmDriver::Keithley182(d) => Some(d.live_state().meter_range_v),
            PrimaryDmmDriver::SiglentSdm3065x(d) => Some(d.live_state().meter_range),
            _ => None,
        };
        live.filter(|r| r.is_finite() && *r > 0.0)
            .or(self.last_configured_range_si)
    }

    pub fn active_range_label(&self, func: CalFunction) -> String {
        if let Some(r) = self.active_range_si() {
            format_dmm_range_value_unit(self.kind(), func, r)
        } else {
            "Auto".to_string()
        }
    }

    pub fn mark_state_unknown(&mut self, reason: String) {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d.mark_state_unknown(reason),
            PrimaryDmmDriver::Keithley2002(d) => d.mark_state_unknown(reason),
            PrimaryDmmDriver::Keithley2001(d) => d.mark_state_unknown(reason),
            PrimaryDmmDriver::Fluke8508a(d) => d.mark_state_unknown(reason),
            PrimaryDmmDriver::Datron1281(d) => d.mark_state_unknown(reason),
            PrimaryDmmDriver::Datron1271(d) => d.mark_state_unknown(reason),
            PrimaryDmmDriver::Datron4950(d) => d.mark_state_unknown(reason),
            PrimaryDmmDriver::SiglentSdm3065x(d) => d.mark_state_unknown(reason),
            _ => {}
        }
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d.reset_safe_after_fault().map_err(|e| e.to_string()),
            _ => {
                self.emergency_reset();
                Ok(())
            }
        }
    }

    /// Initializes the selected Reference DMM for metrology measurements using its native dialect.
    pub fn initialize_for_metrology(&mut self, nplc: f64) -> Result<(), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                d.initialize_for_metrology(nplc).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                d.identify().map(|_| ()).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let st = d.identify().map_err(|e| e.to_string())?;
                if self.config.keithley2001_preamp_1801 && st.preamp_1801_firmware_supported {
                    let _ = d.set_preamp_1801_state(true, self.config.keithley2001_preamp_filter);
                }
                Ok(())
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                d.sync_live_state().map_err(|e| e.to_string())?;
                let _ = d.set_input_terminal(self.config.fluke8508a_input_terminal);
                Ok(())
            }
            PrimaryDmmDriver::Datron1281(d) => d
                .initialize_for_metrology(
                    self.config.datron1281_input_terminal,
                    self.config.datron1281_guard_mode,
                    self.config.datron1281_selfcorr,
                )
                .map(|_| ())
                .map_err(|e| e.to_string()),
            PrimaryDmmDriver::Datron1271(d) => d
                .initialize_for_metrology(
                    self.config.datron1271_input_terminal,
                    self.config.datron1271_guard_mode,
                    self.config.datron1271_selfcorr,
                )
                .map(|_| ())
                .map_err(|e| e.to_string()),
            PrimaryDmmDriver::Datron4950(d) => {
                d.sync_live_state().map_err(|e| e.to_string())?;
                let _ = d.set_input_terminal(self.config.datron4950_input_terminal);
                let _ = d.set_correction_mode(if self.config.datron4950_selfcorr {
                    pandora_instruments::datron4950::Datron4950CorrectionMode::Certified
                } else {
                    pandora_instruments::datron4950::Datron4950CorrectionMode::Base
                });
                Ok(())
            }
            PrimaryDmmDriver::Hp34420a(d) => d.initialize().map(|_| ()).map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley182(d) => {
                d.initialize().map(|_| ()).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                d.initialize().map(|_| ()).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                d.identify().map(|_| ()).map_err(|e| e.to_string())
            }
        }
    }

    pub fn set_ac_aperture_secs(&mut self, secs: f64) {
        if let PrimaryDmmDriver::Hp3458A(d) = &mut self.driver {
            d.set_ac_aperture_secs(secs);
        }
    }

    pub fn query_temp_c(&mut self) -> Result<Option<f64>, String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d.query_temp_c().map(Some).map_err(|e| e.to_string()),
            _ => Ok(None),
        }
    }

    pub fn internal_temp_c(&self) -> Option<f64> {
        self.as_3458a().and_then(|d| d.live_state().internal_temp_c)
    }

    pub fn set_gate_mode_allow_hv(&mut self) {
        let upgrade = |gm: pandora_transport::WriteGateMode| match gm {
            pandora_transport::WriteGateMode::VerificationOutput => {
                pandora_transport::WriteGateMode::VerificationOutput
            }
            pandora_transport::WriteGateMode::CalibrationUnlocked => {
                pandora_transport::WriteGateMode::CalibrationUnlocked
            }
            other => other,
        };
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                let gm = upgrade(d.session_mut().gate_mode());
                d.session_mut().set_gate_mode(gm);
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let gm = upgrade(d.session_mut().gate_mode());
                d.session_mut().set_gate_mode(gm);
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let gm = upgrade(d.session_mut().gate_mode());
                d.session_mut().set_gate_mode(gm);
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let gm = upgrade(d.session_mut().gate_mode());
                d.session_mut().set_gate_mode(gm);
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let gm = upgrade(d.session_mut().gate_mode());
                d.session_mut().set_gate_mode(gm);
            }
            _ => {}
        }
    }

    pub fn write_raw(&mut self, cmd: &str, tmo: Duration) -> Result<(), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                d.session_mut().write(cmd, tmo).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                d.session_mut().write(cmd, tmo).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Datron1281(d) => {
                d.session_mut().write(cmd, tmo).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Datron1271(d) => {
                d.session_mut().write(cmd, tmo).map_err(|e| e.to_string())
            }
            PrimaryDmmDriver::Datron4950(d) => {
                d.session_mut().write(cmd, tmo).map_err(|e| e.to_string())
            }
            _ => Ok(()),
        }
    }

    pub fn prepare_for_queries(&mut self) -> Result<(), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d.prepare_for_queries().map_err(|e| e.to_string()),
            _ => Ok(()),
        }
    }

    pub fn prepare_for_queries_with_timeout(&mut self, tmo: Duration) -> Result<(), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d
                .prepare_for_queries_with_timeout(tmo)
                .map_err(|e| e.to_string()),
            _ => Ok(()),
        }
    }

    pub fn identify_with_timeout(&mut self, tmo: Duration) -> Result<(String, String), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d.identify_with_timeout(tmo).map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2002(d) => {
                let st = d.identify().map_err(|e| e.to_string())?;
                let fw = st.identity.firmware_display_str();
                Ok((st.identity.model, fw))
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let st = d.identify().map_err(|e| e.to_string())?;
                let fw = st.identity.firmware_display_str();
                Ok((st.identity.model, fw))
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                Ok((st.identity.model, st.identity.firmware))
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                Ok((st.identity.model, st.identity.firmware))
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                Ok((st.identity.model, st.identity.firmware))
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                Ok((st.identity.model, st.identity.firmware))
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let id = d.identify().map_err(|e| e.to_string())?;
                Ok((id.model, id.firmware))
            }
            PrimaryDmmDriver::Keithley182(d) => {
                let id = d.initialize().map_err(|e| e.to_string())?;
                Ok((id.model, id.firmware))
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                let id = d.initialize().map_err(|e| e.to_string())?;
                Ok((id.model, id.firmware))
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let st = d.identify().map_err(|e| e.to_string())?;
                Ok((st.identity.model, st.identity.firmware))
            }
        }
    }

    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d.drain_errors().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2002(d) => d.drain_errors().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2001(d) => d.drain_errors().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Hp34420a(d) => d.drain_errors().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2182(d) => d.drain_errors().map_err(|e| e.to_string()),
            PrimaryDmmDriver::SiglentSdm3065x(d) => d.drain_errors().map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley182(d) => d
                .check_errors()
                .map(|v| v.into_iter().map(|s| (1, s)).collect())
                .map_err(|e| e.to_string()),
            PrimaryDmmDriver::Fluke8508a(_)
            | PrimaryDmmDriver::Datron1281(_)
            | PrimaryDmmDriver::Datron1271(_)
            | PrimaryDmmDriver::Datron4950(_) => Ok(Vec::new()),
        }
    }

    pub fn query_terminals_front(&mut self) -> Result<Option<bool>, String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d
                .query_terminals_front()
                .map(Some)
                .map_err(|e| e.to_string()),
            PrimaryDmmDriver::Keithley2002(d) => Ok(d.live_state().front_inputs),
            PrimaryDmmDriver::Keithley2001(d) => Ok(d.live_state().front_inputs),
            PrimaryDmmDriver::Fluke8508a(d) => {
                let term = d.query_input_terminal().map_err(|e| e.to_string())?;
                Ok(Some(matches!(
                    term,
                    pandora_instruments::Fluke8508aInputTerminal::Front
                )))
            }
            PrimaryDmmDriver::Datron1281(d) => Ok(Some(matches!(
                d.live_state().input_terminal,
                pandora_instruments::Datron1281InputTerminal::Front
            ))),
            PrimaryDmmDriver::Datron1271(d) => Ok(Some(matches!(
                d.live_state().input_terminal,
                pandora_instruments::Datron1271InputTerminal::Front
            ))),
            PrimaryDmmDriver::Datron4950(d) => {
                let term = d.query_input_terminal().map_err(|e| e.to_string())?;
                Ok(Some(matches!(
                    term,
                    pandora_instruments::Datron4950InputTerminal::Front
                )))
            }
            _ => Ok(None),
        }
    }

    /// Configures the active Reference DMM for `func`, `expected_value`, optional fixed
    /// `range_override`, optional AC frequency `expected_freq_hz`, and optional `nplc_override`.
    pub fn configure_measurement_with_range(
        &mut self,
        func: CalFunction,
        expected_value: f64,
        range_override: Option<f64>,
        expected_freq_hz: Option<f64>,
        nplc_override: Option<f64>,
    ) -> Result<(), String> {
        self.last_configured_func = func;
        let target_mag = range_override
            .filter(|r| r.is_finite() && *r > 0.0)
            .unwrap_or_else(|| expected_value.abs());

        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                d.configure_measurement_with_range(
                    func,
                    expected_value,
                    range_override,
                    expected_freq_hz,
                )
                .map_err(|e| e.to_string())?;
                self.last_configured_range_si = Some(d.live_state().meter_range);
                Ok(())
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                let kfunc = match func {
                    CalFunction::DcVolts => Keithley2002Function::DcVolts,
                    CalFunction::AcVolts | CalFunction::WidebandAc => Keithley2002Function::AcVolts,
                    CalFunction::DcCurrent => Keithley2002Function::DcCurrent,
                    CalFunction::AcCurrent => Keithley2002Function::AcCurrent,
                    CalFunction::Resistance2W => Keithley2002Function::Resistance2W,
                    CalFunction::Resistance4W => {
                        // Keithley 2002 4W ohms (:FRES) tops out at 2 MOhm; use 2W (:RES) above 2 MOhm.
                        if target_mag > 2.0e6 {
                            Keithley2002Function::Resistance2W
                        } else {
                            Keithley2002Function::Resistance4W
                        }
                    }
                };
                let eff_range = covering_2002_range(kfunc, target_mag.max(1e-9));
                let eff_nplc = nplc_override
                    .unwrap_or(self.config.keithley2002_nplc)
                    .clamp(KEITHLEY2002_MIN_NPLC, KEITHLEY2002_MAX_NPLC);
                let eff_ocomp = self.config.keithley2002_ocomp
                    && kfunc.supports_ocomp()
                    && eff_range <= KEITHLEY2002_MAX_OCOMP_OHMS;
                let cfg = Keithley2002MeasureConfig {
                    function: kfunc,
                    range: Some(eff_range),
                    nplc: eff_nplc,
                    digits: 9,
                    autozero_enabled: true,
                    autozero_type: self.config.keithley2002_autozero_type,
                    line_sync: self.config.keithley2002_line_sync,
                    ocomp: eff_ocomp,
                    filter_enabled: false,
                    filter_type: Keithley2002FilterType::Repeat,
                    filter_count: 10,
                    expected_freq_hz,
                };
                d.configure_measurement(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = Some(d.live_state().meter_range);
                Ok(())
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let kfunc = match func {
                    CalFunction::DcVolts => Keithley2001Function::DcVolts,
                    CalFunction::AcVolts | CalFunction::WidebandAc => Keithley2001Function::AcVolts,
                    CalFunction::DcCurrent => Keithley2001Function::DcCurrent,
                    CalFunction::AcCurrent => Keithley2001Function::AcCurrent,
                    CalFunction::Resistance2W => Keithley2001Function::Resistance2W,
                    CalFunction::Resistance4W => {
                        if target_mag > 2.0e6 {
                            Keithley2001Function::Resistance2W
                        } else {
                            Keithley2001Function::Resistance4W
                        }
                    }
                };
                let use_1801 = self.config.keithley2001_preamp_1801
                    && d.live_state().identity.supports_1801_preamp()
                    && kfunc.supports_1801_preamp()
                    && target_mag <= 2.0e-3;
                let eff_range = covering_2001_range(kfunc, target_mag.max(1e-9), use_1801);
                let eff_nplc = nplc_override
                    .unwrap_or(self.config.keithley2001_nplc)
                    .clamp(KEITHLEY2001_MIN_NPLC, KEITHLEY2001_MAX_NPLC);
                let eff_ocomp = self.config.keithley2001_ocomp
                    && kfunc.supports_ocomp()
                    && eff_range <= KEITHLEY2001_MAX_OCOMP_OHMS;
                let cfg = Keithley2001MeasureConfig {
                    function: kfunc,
                    range: Some(eff_range),
                    nplc: eff_nplc,
                    digits: 8,
                    autozero_enabled: true,
                    autozero_type: Keithley2001AutozeroType::Synchronous,
                    line_sync: true,
                    ocomp: eff_ocomp,
                    filter_enabled: false,
                    filter_type: Keithley2001FilterType::Repeat,
                    filter_count: 10,
                    preamp_1801_enabled: use_1801,
                    preamp_1801_filter: self.config.keithley2001_preamp_filter,
                    expected_freq_hz,
                };
                d.configure_measurement(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = Some(d.live_state().meter_range);
                Ok(())
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let true_ohms = self.config.fluke8508a_true_ohms
                    && matches!(func, CalFunction::Resistance4W)
                    && target_mag <= 20e3;
                let f8508_func = Fluke8508aFunction::from_cal_function(func, true_ohms);
                let eff_range = covering_8508a_range(f8508_func, target_mag.max(1e-9));
                let cfg = Fluke8508aMeasureConfig {
                    function: f8508_func,
                    range: eff_range,
                    expected_freq_hz,
                    resolution: self.config.fluke8508a_resolution,
                    acv_hires: self.config.fluke8508a_acv_hires,
                    acv_coupling: self.config.fluke8508a_acv_coupling,
                    acv_filter: self.config.fluke8508a_acv_filter,
                    dc_filter_on: true,
                    fast_mode: false,
                    four_wire: matches!(func, CalFunction::Resistance4W),
                    guard_mode: self.config.fluke8508a_guard_mode,
                    input_terminal: Some(self.config.fluke8508a_input_terminal),
                };
                d.configure(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = eff_range;
                Ok(())
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let true_ohms = self.config.datron1281_true_ohms
                    && matches!(func, CalFunction::Resistance4W)
                    && target_mag <= 10e3;
                let d_func = Datron1281Function::from_cal_function(func, true_ohms);
                let eff_range = covering_1281_range(d_func, target_mag.max(1e-9));
                let cfg = Datron1281MeasureConfig {
                    function: d_func,
                    range: eff_range,
                    expected_freq_hz,
                    resolution: self.config.datron1281_resolution,
                    acv_hires: self.config.datron1281_acv_hires,
                    acv_coupling: self.config.datron1281_acv_coupling,
                    acv_filter: self.config.datron1281_acv_filter,
                    dc_filter_on: self.config.datron1281_dc_filter,
                    fast_mode: false,
                    four_wire: matches!(func, CalFunction::Resistance4W),
                    guard_mode: self.config.datron1281_guard_mode,
                    input_terminal: Some(self.config.datron1281_input_terminal),
                };
                d.configure(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = eff_range;
                Ok(())
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let true_ohms = self.config.datron1271_true_ohms
                    && matches!(func, CalFunction::Resistance4W)
                    && target_mag <= 10e3;
                let d_func = Datron1271Function::from_cal_function(func, true_ohms);
                let eff_range = covering_1271_range(d_func, target_mag.max(1e-9));
                let cfg = Datron1271MeasureConfig {
                    function: d_func,
                    range: eff_range,
                    expected_freq_hz,
                    resolution: self.config.datron1271_resolution,
                    acv_hires: self.config.datron1271_acv_hires,
                    acv_coupling: self.config.datron1271_acv_coupling,
                    acv_filter: self.config.datron1271_acv_filter,
                    dc_filter_on: true,
                    fast_mode: false,
                    four_wire: matches!(func, CalFunction::Resistance4W),
                    guard_mode: self.config.datron1271_guard_mode,
                    input_terminal: Some(self.config.datron1271_input_terminal),
                };
                d.configure(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = eff_range;
                Ok(())
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let true_ohms = self.config.datron4950_true_ohms
                    && matches!(func, CalFunction::Resistance4W)
                    && target_mag <= 10e3;
                let d_func = Datron4950Function::from_cal_function(func, true_ohms);
                let eff_range = covering_4950_range(d_func, target_mag.max(1e-9));
                let cfg = Datron4950MeasureConfig {
                    function: d_func,
                    range: eff_range,
                    expected_freq_hz,
                    resolution: self.config.datron4950_resolution,
                    acv_hires: self.config.datron4950_acv_hires,
                    acv_coupling: self.config.datron4950_acv_coupling,
                    acv_filter: self.config.datron4950_acv_filter,
                    dc_filter_on: true,
                    fast_mode: false,
                    four_wire: matches!(func, CalFunction::Resistance4W),
                    guard_mode: self.config.datron4950_guard_mode,
                    input_terminal: Some(self.config.datron4950_input_terminal),
                    shunt_4953_enabled: self.config.datron4950_shunt_4953,
                };
                d.configure(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = eff_range;
                Ok(())
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let hfunc = match func {
                    CalFunction::DcVolts => match self.config.hp34420a_function {
                        Hp34420aFunction::DcVoltsCh2 => Hp34420aFunction::DcVoltsCh2,
                        _ => Hp34420aFunction::DcVoltsCh1,
                    },
                    CalFunction::Resistance2W => Hp34420aFunction::Ohms2W,
                    CalFunction::Resistance4W => Hp34420aFunction::Ohms4W,
                    other => {
                        return Err(format!(
                            "HP 34420A NanoVolt/Micro-Ohm Meter does not support {:?}",
                            other
                        ));
                    }
                };
                let eff_range = hfunc
                    .ranges()
                    .iter()
                    .copied()
                    .find(|&r| r * 1.19 >= target_mag)
                    .unwrap_or_else(|| *hfunc.ranges().last().unwrap_or(&100.0));
                let cfg = Hp34420aMeasureConfig {
                    function: hfunc,
                    range: eff_range,
                    autorange: false,
                    nplc: nplc_override.unwrap_or(self.config.hp34420a_nplc),
                    autozero: true,
                    filter_enabled: self.config.hp34420a_filter_enabled,
                    filter_type: self.config.hp34420a_filter_type,
                    digital_filter_response: Hp34420aDigitalFilterResponse::Medium,
                    ocomp: matches!(hfunc, Hp34420aFunction::Ohms4W) && eff_range <= 10e3,
                    voltage_limit: Hp34420aVoltageLimit::Mv20,
                    null_enabled: self.config.hp34420a_zero_null_enabled,
                    null_offset_si: None,
                };
                d.configure(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = Some(eff_range);
                Ok(())
            }
            PrimaryDmmDriver::Keithley182(d) => {
                if !matches!(func, CalFunction::DcVolts) {
                    return Err(format!(
                        "Keithley 182 Sensitive Digital Voltmeter only supports DCV (requested {:?})",
                        func
                    ));
                }
                let ranges = [3e-3, 30e-3, 300e-3, 3.0, 30.0];
                let eff_range = ranges
                    .iter()
                    .copied()
                    .find(|&r| r >= target_mag)
                    .unwrap_or(30.0);
                let cfg = Keithley182MeasureConfig {
                    range_v: eff_range,
                    autorange: false,
                    resolution: self.config.keithley182_resolution,
                    integration_rate: self.config.keithley182_integration_rate,
                    analog_filter: self.config.keithley182_analog_filter,
                    digital_filter: self.config.keithley182_digital_filter,
                    rel_enabled: self.config.keithley182_rel_enabled,
                    ..Keithley182MeasureConfig::default()
                };
                d.configure(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = Some(eff_range);
                Ok(())
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                if !matches!(func, CalFunction::DcVolts) {
                    return Err(format!(
                        "Keithley 2182/2182A Nanovoltmeter only supports DCV (requested {:?})",
                        func
                    ));
                }
                let kfunc = match self.config.keithley2182_channel {
                    pandora_instruments::Keithley2182Channel::Ch2 => {
                        Keithley2182Function::DcVoltsCh2
                    }
                    pandora_instruments::Keithley2182Channel::Ch1 => {
                        Keithley2182Function::DcVoltsCh1
                    }
                };
                let eff_range = kfunc
                    .ranges()
                    .iter()
                    .copied()
                    .find(|&r| r * 1.19 >= target_mag)
                    .unwrap_or_else(|| *kfunc.ranges().last().unwrap_or(&100.0));
                let cfg = Keithley2182MeasureConfig {
                    function: kfunc,
                    range: eff_range,
                    autorange: false,
                    nplc: nplc_override.unwrap_or(5.0).clamp(0.01, 50.0),
                    resolution_digits: 8,
                    autozero: true,
                    front_autozero: true,
                    line_sync: true,
                    analog_filter: self.config.keithley2182_analog_filter,
                    digital_filter: self.config.keithley2182_digital_filter,
                    digital_filter_mode: Keithley2182FilterMode::default(),
                    digital_filter_count: 10,
                    rel_enabled: self.config.keithley2182_rel_enabled,
                    rel_offset_si: None,
                };
                d.configure(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = Some(eff_range);
                Ok(())
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let sfunc = match func {
                    CalFunction::DcVolts => SiglentSdm3065xFunction::DcVolts,
                    CalFunction::AcVolts | CalFunction::WidebandAc => {
                        SiglentSdm3065xFunction::AcVolts
                    }
                    CalFunction::DcCurrent => SiglentSdm3065xFunction::DcCurrent,
                    CalFunction::AcCurrent => SiglentSdm3065xFunction::AcCurrent,
                    CalFunction::Resistance2W => SiglentSdm3065xFunction::Resistance2W,
                    CalFunction::Resistance4W => SiglentSdm3065xFunction::Resistance4W,
                };
                let eff_range = covering_sdm3065x_range(sfunc, target_mag.max(1e-9));
                let eff_nplc =
                    snap_sdm3065x_nplc(nplc_override.unwrap_or(self.config.siglent_sdm3065x_nplc));
                let cfg = SiglentSdm3065xMeasureConfig {
                    function: sfunc,
                    range: Some(eff_range),
                    nplc: eff_nplc,
                    autozero: if self.config.siglent_sdm3065x_autozero {
                        SiglentSdm3065xAutozero::On
                    } else {
                        SiglentSdm3065xAutozero::Off
                    },
                    high_z_10g: self.config.siglent_sdm3065x_high_z_10g,
                };
                d.configure_measurement(&cfg).map_err(|e| e.to_string())?;
                self.last_configured_range_si = Some(d.live_state().meter_range);
                Ok(())
            }
        }
    }

    pub fn configure_measurement_with_freq(
        &mut self,
        func: CalFunction,
        expected_value: f64,
        expected_freq_hz: Option<f64>,
    ) -> Result<(), String> {
        self.configure_measurement_with_range(func, expected_value, None, expected_freq_hz, None)
    }

    /// Acquires `count` readings, invoking `on_sample(idx, reading, opt_3458a_state)` after each
    /// reading and honoring both `is_cancelled()` and `ControlFlow::Break(())` early-settle.
    pub fn read_burst_streaming_cancellable<C, F>(
        &mut self,
        count: usize,
        nplc: f64,
        is_cancelled: C,
        on_sample: F,
    ) -> Result<Vec<f64>, PrimaryDmmReadError>
    where
        C: FnMut() -> bool,
        F: FnMut(usize, f64, Option<&Meter3458ALiveState>) -> ControlFlow<()>,
    {
        self.read_burst_streaming_inner(count, nplc, None, is_cancelled, on_sample)
    }

    /// Acquires `count` readings like [`Self::read_burst_streaming_cancellable`], and also emits
    /// the active Reference DMM's live state event (`Datron1281State`, `Datron1271State`,
    /// `Fluke8508aState`, etc.) on `ev_tx` after every non-3458A reading so the GUI status bezel
    /// updates in real time across Verification, Linearity, and AC Flatness.
    pub fn read_burst_streaming_with_live_state<C, F>(
        &mut self,
        count: usize,
        nplc: f64,
        ev_tx: &Sender<EngineEvent>,
        is_cancelled: C,
        on_sample: F,
    ) -> Result<Vec<f64>, PrimaryDmmReadError>
    where
        C: FnMut() -> bool,
        F: FnMut(usize, f64, Option<&Meter3458ALiveState>) -> ControlFlow<()>,
    {
        self.read_burst_streaming_inner(count, nplc, Some(ev_tx), is_cancelled, on_sample)
    }

    fn read_burst_streaming_inner<C, F>(
        &mut self,
        count: usize,
        nplc: f64,
        ev_tx: Option<&Sender<EngineEvent>>,
        mut is_cancelled: C,
        mut on_sample: F,
    ) -> Result<Vec<f64>, PrimaryDmmReadError>
    where
        C: FnMut() -> bool,
        F: FnMut(usize, f64, Option<&Meter3458ALiveState>) -> ControlFlow<()>,
    {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d
                .read_burst_streaming_cancellable(count, nplc, is_cancelled, |idx, val, st| {
                    on_sample(idx, val, Some(st))
                })
                .map_err(|e| match e {
                    MeterError::Overload => PrimaryDmmReadError::Overload,
                    MeterError::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                }),
            _ => {
                let total = count.max(1);
                let mut out = Vec::with_capacity(total);
                for idx in 0..total {
                    if is_cancelled() {
                        return Err(PrimaryDmmReadError::Cancelled);
                    }
                    let val = match self.read_one_non_3458a() {
                        Ok(v) => v,
                        Err(PrimaryDmmReadError::Overload) if idx == 0 => {
                            // One brief settle retry on the first reading after a range/output
                            // relay transition; if still overloaded, drain any SCPI error queue.
                            std::thread::sleep(Duration::from_millis(250));
                            if is_cancelled() {
                                return Err(PrimaryDmmReadError::Cancelled);
                            }
                            match self.read_one_non_3458a() {
                                Ok(v) => v,
                                Err(e) => {
                                    let _ = self.drain_errors();
                                    return Err(e);
                                }
                            }
                        }
                        Err(e) => return Err(e),
                    };
                    out.push(val);
                    if let Some(tx) = ev_tx {
                        self.emit_live_state(tx);
                    }
                    if matches!(on_sample(idx, val, None), ControlFlow::Break(())) {
                        break;
                    }
                }
                Ok(out)
            }
        }
    }

    /// Clears and resynchronizes the underlying GPIB/VXI-11 session after a read timeout or
    /// transport desynchronization (`device_clear` + `*CLS` / `CLS`), preventing a single
    /// point fault from cascading into every subsequent measurement point.
    pub fn clear_link(&mut self) {
        let t = Duration::from_secs(5);
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                let _ = d.session_mut().clear();
                let _ = d.session_mut().write("CSB", t);
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                let _ = d.session_mut().clear();
                let _ = d.session_mut().write("*CLS", t);
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let _ = d.session_mut().clear();
                let _ = d.session_mut().write("*CLS", t);
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let _ = d.session_mut().clear();
                let _ = d.session_mut().write("*CLS", t);
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let _ = d.session_mut().clear();
                let _ = d.session_mut().write("*CLS", t);
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let _ = d.session_mut().clear();
                let _ = d.session_mut().write("*CLS", t);
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let _ = d.session_mut().clear();
                let _ = d.session_mut().write("*CLS", t);
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let _ = d.park_safe();
            }
            PrimaryDmmDriver::Keithley182(d) => {
                let _ = d.park_safe();
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                let _ = d.safe_park();
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let _ = d.abort_and_clear();
            }
        }
    }

    fn read_one_non_3458a(&mut self) -> Result<f64, PrimaryDmmReadError> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(_) => {
                unreachable!("Hp3458A handled directly in read_burst_streaming_cancellable")
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                d.read_single().map(|r| r.value).map_err(|e| match e {
                    Keithley2002Error::Overload => PrimaryDmmReadError::Overload,
                    Keithley2002Error::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                d.read_single().map(|r| r.value).map_err(|e| match e {
                    Keithley2001Error::Overload => PrimaryDmmReadError::Overload,
                    Keithley2001Error::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                d.trigger_and_read().map(|r| r.value).map_err(|e| match e {
                    Fluke8508aError::Overload => PrimaryDmmReadError::Overload,
                    Fluke8508aError::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Datron1281(d) => {
                d.trigger_and_read().map(|r| r.value).map_err(|e| match e {
                    Datron1281Error::Overload => PrimaryDmmReadError::Overload,
                    Datron1281Error::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Datron1271(d) => {
                d.trigger_and_read().map(|r| r.value).map_err(|e| match e {
                    Datron1271Error::Overload => PrimaryDmmReadError::Overload,
                    Datron1271Error::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Datron4950(d) => {
                d.trigger_and_read().map(|r| r.value).map_err(|e| match e {
                    Datron4950Error::Overload => PrimaryDmmReadError::Overload,
                    Datron4950Error::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                d.read_single().map(|r| r.value_si).map_err(|e| match e {
                    Hp34420aError::Overload => PrimaryDmmReadError::Overload,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Keithley182(d) => {
                d.read_single().map(|r| r.value_v).map_err(|e| match e {
                    Keithley182Error::Overload => PrimaryDmmReadError::Overload,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                d.read_single().map(|r| r.value_si).map_err(|e| match e {
                    Keithley2182Error::Overload => PrimaryDmmReadError::Overload,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                d.read_single().map(|r| r.value).map_err(|e| match e {
                    SiglentSdm3065xError::Overload => PrimaryDmmReadError::Overload,
                    SiglentSdm3065xError::Cancelled => PrimaryDmmReadError::Cancelled,
                    other => PrimaryDmmReadError::Other(other.to_string()),
                })
            }
        }
    }

    /// Blanks or restores the front-panel display using the active DMM's native command set.
    /// Returns the verified display-enabled state (`true` = ON, `false` = OFF/blanked).
    pub fn set_display_blank(&mut self, blank_display: bool) -> Result<bool, String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                d.prepare_for_queries().map_err(|e| e.to_string())?;
                d.set_display_blank(blank_display)
                    .map_err(|e| e.to_string())?;
                let verified = d.query_display_state().map_err(|e| e.to_string())?;
                if verified == Hp3458ADisplayState::Off || blank_display {
                    d.release_to_free_run_keeping_display();
                } else {
                    d.release_to_free_run();
                }
                Ok(verified != Hp3458ADisplayState::Off)
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                d.set_display_enabled(!blank_display)
                    .map_err(|e| e.to_string())?;
                Ok(!blank_display)
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                d.set_display_enabled(!blank_display)
                    .map_err(|e| e.to_string())?;
                Ok(!blank_display)
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                d.set_display_enabled(!blank_display)
                    .map_err(|e| e.to_string())?;
                Ok(!blank_display)
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                if blank_display {
                    d.set_display_text(" ").map_err(|e| e.to_string())?;
                } else {
                    d.clear_display_text().map_err(|e| e.to_string())?;
                }
                Ok(!blank_display)
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                if blank_display {
                    d.set_display_text(" ").map_err(|e| e.to_string())?;
                } else {
                    d.set_display_text("").map_err(|e| e.to_string())?;
                }
                Ok(!blank_display)
            }
            PrimaryDmmDriver::Keithley182(d) => {
                if blank_display {
                    d.set_display_text(" ").map_err(|e| e.to_string())?;
                } else {
                    d.clear_display_text().map_err(|e| e.to_string())?;
                }
                Ok(!blank_display)
            }
            PrimaryDmmDriver::Fluke8508a(_)
            | PrimaryDmmDriver::Datron1281(_)
            | PrimaryDmmDriver::Datron1271(_)
            | PrimaryDmmDriver::Datron4950(_) => Ok(!blank_display),
        }
    }

    pub fn release_to_free_run(&mut self) {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => d.release_to_free_run(),
            PrimaryDmmDriver::Keithley2002(d) => {
                let _ = d.disconnect_local();
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let _ = d.disconnect_local();
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let _ = d.session_mut().go_local();
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let _ = d.session_mut().go_local();
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let _ = d.session_mut().go_local();
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let _ = d.session_mut().go_local();
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let _ = d.park_safe();
            }
            PrimaryDmmDriver::Keithley182(d) => {
                let _ = d.park_safe();
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                let _ = d.safe_park();
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let _ = d.release_to_local();
            }
        }
    }

    pub fn disconnect_local(&mut self) {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                let _ = d.disconnect_local();
            }
            _ => self.release_to_free_run(),
        }
    }

    pub fn emergency_reset(&mut self) {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                let _ = d.disconnect_local();
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                let _ = d.emergency_reset_all();
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let _ = d.park_safe_1000v();
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let _ = d.park_safe_1000v();
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let _ = d.park_safe_1000v();
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let _ = d.park_safe_1000v();
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let _ = d.park_safe_1000v();
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let _ = d.park_safe();
            }
            PrimaryDmmDriver::Keithley182(d) => {
                let _ = d.park_safe();
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                let _ = d.safe_park();
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let _ = d.abort_and_clear();
                let _ = d.release_to_local();
            }
        }
    }

    /// Emits the live-state event matching the active Reference DMM so the GUI header and
    /// status panels reflect real-time hardware parameters.
    pub fn emit_live_state(&self, ev_tx: &Sender<EngineEvent>) {
        match &self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                let _ = ev_tx.send(EngineEvent::MeterState(d.live_state().clone()));
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                let _ = ev_tx.send(EngineEvent::Keithley2002State(d.live_state().clone()));
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let _ = ev_tx.send(EngineEvent::Keithley2001State(d.live_state().clone()));
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let _ = ev_tx.send(EngineEvent::Fluke8508aState(d.live_state().clone()));
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let _ = ev_tx.send(EngineEvent::Datron1281State(d.live_state().clone()));
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let _ = ev_tx.send(EngineEvent::Datron1271State(d.live_state().clone()));
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let _ = ev_tx.send(EngineEvent::Datron4950State(d.live_state().clone()));
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let _ = ev_tx.send(EngineEvent::Hp34420aState(d.live_state().clone()));
            }
            PrimaryDmmDriver::Keithley182(d) => {
                let _ = ev_tx.send(EngineEvent::Keithley182State(d.live_state().clone()));
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                let _ = ev_tx.send(EngineEvent::Keithley2182State(d.live_state().clone()));
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let _ = ev_tx.send(EngineEvent::SiglentSdm3065xState(d.live_state().clone()));
            }
        }
    }

    /// Captures a model-specific self-test and calibration constants backup archive for the
    /// active Reference DMM.
    /// Executes the active Reference DMM's native built-in self-test (`TEST` on HP 3458A,
    /// `*TST?` on SCPI/IEEE-488.2 meters) and returns `(passed, human_summary)`.
    pub fn run_dmm_self_test(&mut self, cancel: &AtomicBool) -> Result<(bool, String), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                let res = d.run_self_test_cancellable(
                    || cancel.load(std::sync::atomic::Ordering::SeqCst),
                    |_, _| {},
                );
                d.release_to_free_run();
                let (aux_bits, aux_list, errs) = res.map_err(|e| e.to_string())?;
                let passed = aux_bits == 0 && errs.is_empty();
                let detail = format_dmm_error_list(&errs);
                let summary = if passed {
                    "HP 3458A Self-Test (TEST) PASSED (AUXERR=0, ERRSTR=0)".to_string()
                } else {
                    format!(
                        "HP 3458A Self-Test (TEST) FAILED: AUXERR=0x{aux_bits:04X} ({}), {} error(s){detail}",
                        if aux_list.is_empty() {
                            "none".to_string()
                        } else {
                            aux_list.join(", ")
                        },
                        errs.len()
                    )
                };
                Ok((passed, summary))
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                let r = d.run_self_test(cancel).map_err(|e| e.to_string())?;
                let summary = format!(
                    "Keithley 2002 Self-Test (*TST?={}): {} ({} fault(s))",
                    r.tst_code,
                    if r.passed { "PASSED" } else { "FAILED" },
                    r.faults.len()
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let r = d.run_self_test(cancel).map_err(|e| e.to_string())?;
                let summary = format!(
                    "Keithley 2001 Self-Test (*TST?={}): {} ({} fault(s))",
                    r.tst_code,
                    if r.passed { "PASSED" } else { "FAILED" },
                    r.faults.len()
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let r = d
                    .run_self_test_cancellable(cancel)
                    .map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Fluke 8508A Full Self-Test (*TST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let r = d
                    .run_self_test_cancellable(cancel)
                    .map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Datron 1281 Full Self-Test (*TST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let r = d
                    .run_self_test_cancellable(cancel)
                    .map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Datron 1271 Full Self-Test (*TST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let r = d
                    .run_self_test_cancellable(cancel)
                    .map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Datron 4950 Full Self-Test (*TST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let r = d.self_test().map_err(|e| e.to_string())?;
                let summary = format!(
                    "HP 34420A Self-Test (*TST?): {} ({} error(s))",
                    if r.passed { "PASSED" } else { "FAILED" },
                    r.errors.len()
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Keithley182(d) => {
                let r = d.run_self_test().map_err(|e| e.to_string())?;
                let summary = format!(
                    "Keithley 182 Self-Test: {}",
                    if r.passed { "PASSED" } else { "FAILED" }
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                let r = d.self_test().map_err(|e| e.to_string())?;
                let summary = format!(
                    "Keithley 2182/2182A Self-Test (*TST?): {} ({} error(s))",
                    if r.passed { "PASSED" } else { "FAILED" },
                    r.errors.len()
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let r = d.run_self_test().map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Siglent SDM3065X Self-Test (*TST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
        }
    }

    /// Executes the Fast Confidence Test (`CNFTST?`, ~1 min) on Datron 1281 / 1271 / Fluke 8508A,
    /// falling back to standard self-test on other DMMs.
    pub fn run_dmm_confidence_test(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<(bool, String), String> {
        match &mut self.driver {
            PrimaryDmmDriver::Datron1281(d) => {
                let r = d.run_confidence_test(cancel).map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Datron 1281 Fast Confidence Test (CNFTST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let r = d.run_confidence_test(cancel).map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Datron 1271 Fast Confidence Test (CNFTST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let r = d.run_confidence_test(cancel).map_err(|e| e.to_string())?;
                let detail = format_dmm_error_list(&r.errors);
                let summary = format!(
                    "Fluke 8508A Fast Confidence Test (CNFTST?={}): {}{detail}",
                    r.code,
                    if r.passed { "PASSED" } else { "FAILED" },
                );
                Ok((r.passed, summary))
            }
            _ => self.run_dmm_self_test(cancel),
        }
    }

    pub fn capture_dmm_backup(
        &mut self,
        output_dir: &Path,
        include_u132_nvram: bool,
        run_self_test: bool,
        cancel: &AtomicBool,
        on_progress: impl Fn(usize, usize),
    ) -> Result<DmmBackupOutcome, String> {
        let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
        let captured_at_utc = Utc::now().to_rfc3339();
        let backup_dir = output_dir.join("backups");
        std::fs::create_dir_all(&backup_dir)
            .map_err(|e| format!("Failed to create backup dir {}: {e}", backup_dir.display()))?;

        match &mut self.driver {
            PrimaryDmmDriver::Hp3458A(d) => {
                let (json_path, nvram_bin_path, backup) = vault::capture_meter_3458a_backup(
                    d,
                    output_dir,
                    include_u132_nvram,
                    on_progress,
                )
                .map_err(|e| e.to_string())?;
                Ok(DmmBackupOutcome::Hp3458A {
                    json_path,
                    nvram_bin_path,
                    backup,
                })
            }
            PrimaryDmmDriver::Keithley2002(d) => {
                let st = d.identify().map_err(|e| e.to_string())?;
                let tst = if run_self_test {
                    Some(d.run_self_test(cancel).map_err(|e| e.to_string())?)
                } else {
                    None
                };
                let cal = d.query_cal_status().map_err(|e| e.to_string())?;
                let cal_data = d.read_cal_data().map_err(|e| e.to_string())?;
                let backup = GenericDmmBackup {
                    dmm_model: st.identity.model.clone(),
                    serial: st.identity.serial.clone(),
                    firmware: st.identity.firmware_display_str(),
                    captured_at_utc,
                    self_test_passed: tst.as_ref().map(|r| r.passed),
                    self_test_code: tst.as_ref().map(|r| r.tst_code),
                    self_test_faults: tst
                        .map(|r| {
                            r.faults
                                .into_iter()
                                .map(|(c, m)| format!("{c}: {m}"))
                                .collect()
                        })
                        .unwrap_or_default(),
                    cal_unlocked: Some(cal.comprehensive_unlocked),
                    cal_date: Some(cal.cal_date),
                    cal_due_date: Some(cal.cal_due_date),
                    cal_count: cal.cal_count,
                    cal_data_raw: Some(cal_data),
                    notes: "Keithley 2002 :CAL:PROT:DATA? non-volatile constants backup"
                        .to_string(),
                };
                let json_path = backup_dir.join(format!("keithley2002_cal_backup_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Keithley 2002 backup: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Keithley2001(d) => {
                let st = d.identify().map_err(|e| e.to_string())?;
                let tst = if run_self_test {
                    Some(d.run_self_test(cancel).map_err(|e| e.to_string())?)
                } else {
                    None
                };
                let cal = d.query_adjustment_status().map_err(|e| e.to_string())?;
                let cal_data = d.read_adjustment_data().map_err(|e| e.to_string())?;
                let backup = GenericDmmBackup {
                    dmm_model: st.identity.model.clone(),
                    serial: st.identity.serial.clone(),
                    firmware: st.identity.firmware_display_str(),
                    captured_at_utc,
                    self_test_passed: tst.as_ref().map(|r| r.passed),
                    self_test_code: tst.as_ref().map(|r| r.tst_code),
                    self_test_faults: tst
                        .map(|r| {
                            r.faults
                                .into_iter()
                                .map(|(c, m)| format!("{c}: {m}"))
                                .collect()
                        })
                        .unwrap_or_default(),
                    cal_unlocked: Some(cal.adjustment_unlocked),
                    cal_date: Some(cal.adjustment_date),
                    cal_due_date: Some(cal.adjustment_due_date),
                    cal_count: cal.cal_count,
                    cal_data_raw: Some(cal_data),
                    notes: "Keithley 2001 :CAL:PROT:DATA? non-volatile constants backup"
                        .to_string(),
                };
                let json_path = backup_dir.join(format!("keithley2001_cal_backup_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Keithley 2001 backup: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Fluke8508a(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                let tst = if run_self_test {
                    d.run_self_test().ok()
                } else {
                    None
                };
                let backup = GenericDmmBackup {
                    dmm_model: st.identity.model.clone(),
                    serial: st.identity.serial.clone(),
                    firmware: st.identity.firmware.clone(),
                    captured_at_utc,
                    self_test_passed: tst.as_ref().map(|r| r.passed),
                    self_test_code: None,
                    self_test_faults: tst
                        .map(|r| {
                            r.errors
                                .into_iter()
                                .map(|(c, m)| format!("{c}: {m}"))
                                .collect()
                        })
                        .unwrap_or_default(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: None,
                    notes: "Fluke 8508A identity & self-test snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("fluke8508a_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Fluke 8508A snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Datron1281(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                let tst = if run_self_test {
                    d.run_self_test().ok()
                } else {
                    None
                };
                let backup = GenericDmmBackup {
                    dmm_model: st.identity.model.clone(),
                    serial: st.identity.serial.clone(),
                    firmware: st.identity.firmware.clone(),
                    captured_at_utc,
                    self_test_passed: tst.as_ref().map(|r| r.passed),
                    self_test_code: None,
                    self_test_faults: tst
                        .map(|r| {
                            r.errors
                                .into_iter()
                                .map(|(c, m)| format!("{c}: {m}"))
                                .collect()
                        })
                        .unwrap_or_default(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: None,
                    notes: "Datron 1281 identity & self-test snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("datron1281_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Datron 1281 snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Datron1271(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                let tst = if run_self_test {
                    d.run_self_test().ok()
                } else {
                    None
                };
                let backup = GenericDmmBackup {
                    dmm_model: st.identity.model.clone(),
                    serial: st.identity.serial.clone(),
                    firmware: st.identity.firmware.clone(),
                    captured_at_utc,
                    self_test_passed: tst.as_ref().map(|r| r.passed),
                    self_test_code: None,
                    self_test_faults: tst
                        .map(|r| {
                            r.errors
                                .into_iter()
                                .map(|(c, m)| format!("{c}: {m}"))
                                .collect()
                        })
                        .unwrap_or_default(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: None,
                    notes: "Datron 1271 identity & self-test snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("datron1271_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Datron 1271 snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Datron4950(d) => {
                let st = d.sync_live_state().map_err(|e| e.to_string())?;
                let tst = if run_self_test {
                    d.run_self_test().ok()
                } else {
                    None
                };
                let backup = GenericDmmBackup {
                    dmm_model: st.identity.model.clone(),
                    serial: st.identity.serial.clone(),
                    firmware: st.identity.firmware.clone(),
                    captured_at_utc,
                    self_test_passed: tst.as_ref().map(|r| r.passed),
                    self_test_code: None,
                    self_test_faults: tst
                        .map(|r| {
                            r.errors
                                .into_iter()
                                .map(|(c, m)| format!("{c}: {m}"))
                                .collect()
                        })
                        .unwrap_or_default(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: None,
                    notes: "Datron 4950 identity & self-test snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("datron4950_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Datron 4950 snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Hp34420a(d) => {
                let id = d.initialize().map_err(|e| e.to_string())?;
                let backup = GenericDmmBackup {
                    dmm_model: id.model,
                    serial: id.serial,
                    firmware: id.firmware,
                    captured_at_utc,
                    self_test_passed: None,
                    self_test_code: None,
                    self_test_faults: Vec::new(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: None,
                    notes: "HP 34420A identity snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("hp34420a_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize HP 34420A snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Keithley182(d) => {
                let id = d.initialize().map_err(|e| e.to_string())?;
                let backup = GenericDmmBackup {
                    dmm_model: id.model,
                    serial: String::new(),
                    firmware: id.firmware,
                    captured_at_utc,
                    self_test_passed: None,
                    self_test_code: None,
                    self_test_faults: Vec::new(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: Some(id.cal_message),
                    notes: "Keithley 182 identity & calibration message snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("keithley182_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Keithley 182 snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::Keithley2182(d) => {
                let id = d.initialize().map_err(|e| e.to_string())?;
                let backup = GenericDmmBackup {
                    dmm_model: id.model,
                    serial: id.serial,
                    firmware: id.firmware,
                    captured_at_utc,
                    self_test_passed: None,
                    self_test_code: None,
                    self_test_faults: Vec::new(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: None,
                    notes: "Keithley 2182/2182A identity snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("keithley2182_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Keithley 2182 snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
            PrimaryDmmDriver::SiglentSdm3065x(d) => {
                let st = d.identify().map_err(|e| e.to_string())?;
                let tst = if run_self_test {
                    d.run_self_test().ok()
                } else {
                    None
                };
                let backup = GenericDmmBackup {
                    dmm_model: st.identity.model.clone(),
                    serial: st.identity.serial.clone(),
                    firmware: st.identity.firmware.clone(),
                    captured_at_utc,
                    self_test_passed: tst.as_ref().map(|r| r.passed),
                    self_test_code: tst.as_ref().map(|r| r.code),
                    self_test_faults: tst
                        .map(|r| {
                            r.errors
                                .into_iter()
                                .map(|(c, m)| format!("{c}: {m}"))
                                .collect()
                        })
                        .unwrap_or_default(),
                    cal_unlocked: None,
                    cal_date: None,
                    cal_due_date: None,
                    cal_count: None,
                    cal_data_raw: None,
                    notes: "Siglent SDM3065X identity & self-test snapshot".to_string(),
                };
                let json_path = backup_dir.join(format!("siglent_sdm3065x_snapshot_{ts}.json"));
                let text = serde_json::to_string_pretty(&backup)
                    .map_err(|e| format!("Serialize Siglent SDM3065X snapshot: {e}"))?;
                std::fs::write(&json_path, text)
                    .map_err(|e| format!("Write {}: {e}", json_path.display()))?;
                Ok(DmmBackupOutcome::Generic { json_path, backup })
            }
        }
    }
}

/// Describes the native integration / aperture control exposed by a Reference DMM driver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DmmIntegrationKind {
    /// NPLC-based integration (power-line cycles), with exact per-driver min/max/default
    /// bounds, recommended presets, and whether the driver uses `APER` (seconds) for ACV/ACI.
    Nplc {
        min: f64,
        max: f64,
        default: f64,
        presets: &'static [(f64, &'static str)],
        supports_ac_aper: bool,
    },
    /// Resolution-based integration (digits), where the driver exposes discrete digit
    /// settings rather than NPLC (`Fluke 8508A`, `Datron 1281/1271/4950`, `Keithley 182`).
    Resolution {
        choices: &'static [&'static str],
        default_label: &'static str,
    },
}

/// Minimum MIL 6010B current-reversal sampling period `T` in seconds (`T2`..`T999`).
pub const MIL6010B_REVERSAL_MIN_SECS: u32 = 2;
/// Maximum MIL 6010B current-reversal sampling period `T` in seconds (`T2`..`T999`).
pub const MIL6010B_REVERSAL_MAX_SECS: u32 = 999;
/// Recommended MIL 6010B current-reversal sampling period presets (`T` in seconds).
pub const MIL6010B_REVERSAL_PRESETS: &[(u32, &str)] =
    &[(4, "4 s"), (8, "8 s"), (16, "16 s"), (32, "32 s")];

/// Returns the native per-driver integration capability (`Nplc` with exact driver bounds
/// & presets, or `Resolution` with discrete digit choices) for `dmm`.
pub const fn dmm_integration_kind(dmm: PrimaryReferenceDmm) -> DmmIntegrationKind {
    match dmm {
        PrimaryReferenceDmm::Hp3458A => DmmIntegrationKind::Nplc {
            min: 0.001,
            max: 1000.0,
            default: 10.0,
            presets: &[(0.1, "0.1"), (1.0, "1"), (10.0, "10"), (100.0, "100")],
            supports_ac_aper: true,
        },
        PrimaryReferenceDmm::Keithley2002 => DmmIntegrationKind::Nplc {
            min: 0.01,
            max: 50.0,
            default: 10.0,
            presets: &[(0.1, "0.1"), (1.0, "1"), (10.0, "10"), (50.0, "50")],
            supports_ac_aper: false,
        },
        PrimaryReferenceDmm::Keithley2001 => DmmIntegrationKind::Nplc {
            min: 0.01,
            max: 10.0,
            default: 10.0,
            presets: &[(0.1, "0.1"), (1.0, "1"), (5.0, "5"), (10.0, "10")],
            supports_ac_aper: false,
        },
        PrimaryReferenceDmm::Hp34420a => DmmIntegrationKind::Nplc {
            min: 0.02,
            max: 200.0,
            default: 10.0,
            presets: &[(1.0, "1"), (10.0, "10"), (20.0, "20"), (100.0, "100")],
            supports_ac_aper: false,
        },
        PrimaryReferenceDmm::Keithley2182 => DmmIntegrationKind::Nplc {
            min: 0.01,
            max: 50.0,
            default: 5.0,
            presets: &[(0.1, "0.1"), (1.0, "1"), (5.0, "5"), (50.0, "50")],
            supports_ac_aper: false,
        },
        PrimaryReferenceDmm::SiglentSdm3065x => DmmIntegrationKind::Nplc {
            min: 0.005,
            max: 100.0,
            default: 10.0,
            presets: &[
                (0.05, "0.05"),
                (0.5, "0.5"),
                (1.0, "1"),
                (10.0, "10"),
                (100.0, "100"),
            ],
            supports_ac_aper: false,
        },
        PrimaryReferenceDmm::Fluke8508a => DmmIntegrationKind::Resolution {
            choices: &["5.5d", "6.5d", "7.5d", "8.5d"],
            default_label: "8.5d",
        },
        PrimaryReferenceDmm::Datron1281
        | PrimaryReferenceDmm::Datron1271
        | PrimaryReferenceDmm::Datron4950 => DmmIntegrationKind::Resolution {
            choices: &["4.5d", "5.5d", "6.5d", "7.5d", "8.5d"],
            default_label: "8.5d",
        },
        PrimaryReferenceDmm::Keithley182 => DmmIntegrationKind::Resolution {
            choices: &["5.5d", "6.5d"],
            default_label: "6.5d",
        },
    }
}

/// Returns `(min_nplc, max_nplc, default_nplc)` for NPLC-based Reference DMMs, or `None`
/// for resolution-based DMMs (`Fluke 8508A`, `Datron 1281/1271/4950`, `Keithley 182`).
pub const fn dmm_nplc_bounds(dmm: PrimaryReferenceDmm) -> Option<(f64, f64, f64)> {
    match dmm_integration_kind(dmm) {
        DmmIntegrationKind::Nplc {
            min, max, default, ..
        } => Some((min, max, default)),
        DmmIntegrationKind::Resolution { .. } => None,
    }
}

/// Returns the clamped active NPLC for NPLC-based Reference DMMs from `config`,
/// or `None` when the active Reference DMM uses Resolution instead of NPLC.
pub fn active_dmm_nplc(config: &RunConfiguration) -> Option<f64> {
    let (lo, hi, def) = dmm_nplc_bounds(config.primary_dmm)?;
    let raw = match config.primary_dmm {
        PrimaryReferenceDmm::Keithley2002 => config.keithley2002_nplc,
        PrimaryReferenceDmm::Keithley2001 => config.keithley2001_nplc,
        PrimaryReferenceDmm::Hp34420a => config.hp34420a_nplc,
        PrimaryReferenceDmm::SiglentSdm3065x => config.siglent_sdm3065x_nplc,
        _ => config.nplc,
    };
    Some(if raw.is_finite() {
        raw.clamp(lo, hi)
    } else {
        def
    })
}

/// Returns the short resolution label (e.g. `"8.5d"`, `"6.5d"`) for resolution-based
/// Reference DMMs from `config`, or `None` when `config.primary_dmm` is NPLC-based.
pub fn active_dmm_resolution_short_label(config: &RunConfiguration) -> Option<&'static str> {
    match config.primary_dmm {
        PrimaryReferenceDmm::Fluke8508a => Some(config.fluke8508a_resolution.short_label()),
        PrimaryReferenceDmm::Datron1281 => Some(config.datron1281_resolution.short_label()),
        PrimaryReferenceDmm::Datron1271 => Some(config.datron1271_resolution.short_label()),
        PrimaryReferenceDmm::Datron4950 => Some(config.datron4950_resolution.short_label()),
        PrimaryReferenceDmm::Keithley182 => Some(match config.keithley182_resolution {
            pandora_instruments::Keithley182Resolution::Digits5_5 => "5.5d",
            pandora_instruments::Keithley182Resolution::Digits6_5 => "6.5d",
        }),
        _ => None,
    }
}

/// Applies a short resolution label (e.g. `"5.5d"`..`"8.5d"`) to the concrete driver field
/// in `config` for `dmm`. Returns `true` if `label` matched a valid resolution for `dmm`.
pub fn apply_resolution_label_to_config(
    config: &mut RunConfiguration,
    dmm: PrimaryReferenceDmm,
    label: &str,
) -> bool {
    let norm = label.trim().to_ascii_lowercase();
    match dmm {
        PrimaryReferenceDmm::Fluke8508a => {
            if let Some(r) = pandora_instruments::Fluke8508aResolution::ALL
                .into_iter()
                .find(|r| r.short_label().eq_ignore_ascii_case(&norm))
            {
                config.fluke8508a_resolution = r;
                return true;
            }
            false
        }
        PrimaryReferenceDmm::Datron1281 => {
            if let Some(r) = pandora_instruments::Datron1281Resolution::ALL
                .into_iter()
                .find(|r| r.short_label().eq_ignore_ascii_case(&norm))
            {
                config.datron1281_resolution = r;
                return true;
            }
            false
        }
        PrimaryReferenceDmm::Datron1271 => {
            if let Some(r) = pandora_instruments::Datron1271Resolution::ALL
                .into_iter()
                .find(|r| r.short_label().eq_ignore_ascii_case(&norm))
            {
                config.datron1271_resolution = r;
                return true;
            }
            false
        }
        PrimaryReferenceDmm::Datron4950 => {
            if let Some(r) = pandora_instruments::Datron4950Resolution::ALL
                .into_iter()
                .find(|r| r.short_label().eq_ignore_ascii_case(&norm))
            {
                config.datron4950_resolution = r;
                return true;
            }
            false
        }
        PrimaryReferenceDmm::Keithley182 => match norm.as_str() {
            "5.5d" => {
                config.keithley182_resolution =
                    pandora_instruments::Keithley182Resolution::Digits5_5;
                true
            }
            "6.5d" => {
                config.keithley182_resolution =
                    pandora_instruments::Keithley182Resolution::Digits6_5;
                true
            }
            _ => false,
        },
        _ => false,
    }
}

/// Returns the Test Points Editor integration column header appropriate for the active
/// Reference DMM and/or MIL 6010B bridge configuration.
pub const fn dmm_integration_column_header(
    dmm: PrimaryReferenceDmm,
    is_ac_group: bool,
    is_all_group: bool,
    bridge_only: bool,
) -> &'static str {
    if bridge_only {
        return "Rev T [s]";
    }
    match dmm_integration_kind(dmm) {
        DmmIntegrationKind::Resolution { .. } => {
            if is_all_group {
                "Resolution / Rev T"
            } else {
                "Resolution"
            }
        }
        DmmIntegrationKind::Nplc {
            supports_ac_aper: true,
            ..
        } => {
            if is_ac_group {
                "APER [s]"
            } else if is_all_group {
                "NPLC / APER [s]"
            } else {
                "NPLC"
            }
        }
        DmmIntegrationKind::Nplc {
            supports_ac_aper: false,
            ..
        } => "NPLC",
    }
}

/// Maximum direct current (Amps) accepted by the Reference DMM without an external shunt.
pub const fn dmm_max_direct_amps(dmm: PrimaryReferenceDmm, datron4950_shunt_4953: bool) -> f64 {
    match dmm {
        PrimaryReferenceDmm::Hp3458A => 1.05,
        PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001 => 2.1,
        PrimaryReferenceDmm::Fluke8508a => 20.0,
        PrimaryReferenceDmm::SiglentSdm3065x => 10.0,
        PrimaryReferenceDmm::Datron1281 | PrimaryReferenceDmm::Datron1271 => 1.05,
        PrimaryReferenceDmm::Datron4950 => {
            if datron4950_shunt_4953 {
                10.5
            } else {
                1.05
            }
        }
        PrimaryReferenceDmm::Hp34420a
        | PrimaryReferenceDmm::Keithley182
        | PrimaryReferenceDmm::Keithley2182 => 0.0,
    }
}

/// Formats a DMM range value and unit cleanly (e.g. `"200 kΩ"`, `"10 V"`, `"200 mV"`)
/// without including the instrument model name.
pub fn format_dmm_range_value_unit(
    dmm: PrimaryReferenceDmm,
    func: CalFunction,
    range_si: f64,
) -> String {
    let ranges = dmm_ranges_for_function(dmm, func);
    for (r, lbl) in ranges {
        if r > 0.0 && ((range_si - r).abs() / r) < 0.02 {
            return lbl;
        }
    }
    let unit = match func {
        CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc => "V",
        CalFunction::DcCurrent | CalFunction::AcCurrent => "A",
        CalFunction::Resistance2W | CalFunction::Resistance4W => "Ω",
    };
    let mag = range_si.abs();
    if mag >= 1e9 {
        format!(
            "{} G{unit}",
            pandora_instruments::units::format_trimmed_value(mag / 1e9, 4)
        )
    } else if mag >= 1e6 {
        format!(
            "{} M{unit}",
            pandora_instruments::units::format_trimmed_value(mag / 1e6, 4)
        )
    } else if mag >= 1e3 {
        format!(
            "{} k{unit}",
            pandora_instruments::units::format_trimmed_value(mag / 1e3, 4)
        )
    } else if mag >= 1.0 {
        format!(
            "{} {unit}",
            pandora_instruments::units::format_trimmed_value(mag, 4)
        )
    } else if mag >= 1e-3 {
        format!(
            "{} m{unit}",
            pandora_instruments::units::format_trimmed_value(mag * 1e3, 4)
        )
    } else if mag >= 1e-6 {
        format!(
            "{} µ{unit}",
            pandora_instruments::units::format_trimmed_value(mag * 1e6, 4)
        )
    } else if mag >= 1e-9 {
        format!(
            "{} n{unit}",
            pandora_instruments::units::format_trimmed_value(mag * 1e9, 4)
        )
    } else {
        format!(
            "{} {unit}",
            pandora_instruments::units::format_trimmed_value(mag, 4)
        )
    }
}

/// Returns the discrete hardware range table `(range_si, human_label)` for `(dmm, func)`.
pub fn dmm_ranges_for_function(dmm: PrimaryReferenceDmm, func: CalFunction) -> Vec<(f64, String)> {
    let raw: &[(f64, &str)] = match (dmm, func) {
        (PrimaryReferenceDmm::Hp3458A, CalFunction::DcVolts) => &[
            (0.1, "100 mV"),
            (1.0, "1 V"),
            (10.0, "10 V"),
            (100.0, "100 V"),
            (1000.0, "1000 V"),
        ],
        (PrimaryReferenceDmm::Hp3458A, CalFunction::AcVolts | CalFunction::WidebandAc) => &[
            (0.01, "10 mV"),
            (0.1, "100 mV"),
            (1.0, "1 V"),
            (10.0, "10 V"),
            (100.0, "100 V"),
            (700.0, "700 V"),
        ],
        (PrimaryReferenceDmm::Hp3458A, CalFunction::Resistance2W | CalFunction::Resistance4W) => &[
            (10.0, "10 Ω"),
            (100.0, "100 Ω"),
            (1e3, "1 kΩ"),
            (10e3, "10 kΩ"),
            (100e3, "100 kΩ"),
            (1e6, "1 MΩ"),
            (10e6, "10 MΩ"),
            (100e6, "100 MΩ"),
            (1e9, "1 GΩ"),
        ],
        (PrimaryReferenceDmm::Hp3458A, CalFunction::DcCurrent) => &[
            (1e-7, "100 nA"),
            (1e-6, "1 µA"),
            (1e-5, "10 µA"),
            (1e-4, "100 µA"),
            (1e-3, "1 mA"),
            (1e-2, "10 mA"),
            (1e-1, "100 mA"),
            (1.0, "1 A"),
        ],
        (PrimaryReferenceDmm::Hp3458A, CalFunction::AcCurrent) => &[
            (1e-4, "100 µA"),
            (1e-3, "1 mA"),
            (1e-2, "10 mA"),
            (1e-1, "100 mA"),
            (1.0, "1 A"),
        ],
        (
            PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001,
            CalFunction::DcVolts,
        ) => &[
            (0.2, "200 mV"),
            (2.0, "2 V"),
            (20.0, "20 V"),
            (200.0, "200 V"),
            (1000.0, "1000 V"),
        ],
        (
            PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001,
            CalFunction::AcVolts | CalFunction::WidebandAc,
        ) => &[
            (0.2, "200 mV"),
            (2.0, "2 V"),
            (20.0, "20 V"),
            (200.0, "200 V"),
            (750.0, "750 V"),
        ],
        (
            PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001,
            CalFunction::Resistance4W,
        ) => &[
            (20.0, "20 Ω"),
            (200.0, "200 Ω"),
            (2e3, "2 kΩ"),
            (20e3, "20 kΩ"),
            (200e3, "200 kΩ"),
            (2e6, "2 MΩ"),
        ],
        (
            PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001,
            CalFunction::Resistance2W,
        ) => &[
            (20.0, "20 Ω"),
            (200.0, "200 Ω"),
            (2e3, "2 kΩ"),
            (20e3, "20 kΩ"),
            (200e3, "200 kΩ"),
            (2e6, "2 MΩ"),
            (20e6, "20 MΩ"),
            (200e6, "200 MΩ"),
            (1e9, "1 GΩ"),
        ],
        (
            PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001,
            CalFunction::DcCurrent | CalFunction::AcCurrent,
        ) => &[
            (2e-4, "200 µA"),
            (2e-3, "2 mA"),
            (2e-2, "20 mA"),
            (2e-1, "200 mA"),
            (2.0, "2 A"),
        ],
        (PrimaryReferenceDmm::Fluke8508a, CalFunction::DcVolts) => &[
            (0.2, "200 mV"),
            (2.0, "2 V"),
            (20.0, "20 V"),
            (200.0, "200 V"),
            (1000.0, "1000 V"),
        ],
        (PrimaryReferenceDmm::Fluke8508a, CalFunction::AcVolts | CalFunction::WidebandAc) => &[
            (0.2, "200 mV"),
            (2.0, "2 V"),
            (20.0, "20 V"),
            (200.0, "200 V"),
            (1000.0, "1000 V"),
        ],
        (
            PrimaryReferenceDmm::Fluke8508a,
            CalFunction::Resistance2W | CalFunction::Resistance4W,
        ) => &[
            (2.0, "2 Ω"),
            (20.0, "20 Ω"),
            (200.0, "200 Ω"),
            (2e3, "2 kΩ"),
            (20e3, "20 kΩ"),
            (200e3, "200 kΩ"),
            (2e6, "2 MΩ"),
            (20e6, "20 MΩ"),
            (200e6, "200 MΩ"),
            (2e9, "2 GΩ"),
            (20e9, "20 GΩ"),
        ],
        (PrimaryReferenceDmm::Fluke8508a, CalFunction::DcCurrent | CalFunction::AcCurrent) => &[
            (2e-4, "200 µA"),
            (2e-3, "2 mA"),
            (2e-2, "20 mA"),
            (2e-1, "200 mA"),
            (2.0, "2 A"),
            (20.0, "20 A"),
        ],
        (
            PrimaryReferenceDmm::Datron1281
            | PrimaryReferenceDmm::Datron1271
            | PrimaryReferenceDmm::Datron4950,
            CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc,
        ) => &[
            (0.1, "100 mV"),
            (1.0, "1 V"),
            (10.0, "10 V"),
            (100.0, "100 V"),
            (1000.0, "1000 V"),
        ],
        (
            PrimaryReferenceDmm::Datron1281
            | PrimaryReferenceDmm::Datron1271
            | PrimaryReferenceDmm::Datron4950,
            CalFunction::Resistance2W | CalFunction::Resistance4W,
        ) => &[
            (10.0, "10 Ω"),
            (100.0, "100 Ω"),
            (1e3, "1 kΩ"),
            (10e3, "10 kΩ"),
            (100e3, "100 kΩ"),
            (1e6, "1 MΩ"),
            (10e6, "10 MΩ"),
            (100e6, "100 MΩ"),
            (1e9, "1 GΩ"),
        ],
        (
            PrimaryReferenceDmm::Datron1281 | PrimaryReferenceDmm::Datron1271,
            CalFunction::DcCurrent | CalFunction::AcCurrent,
        ) => &[
            (1e-4, "100 µA"),
            (1e-3, "1 mA"),
            (1e-2, "10 mA"),
            (1e-1, "100 mA"),
            (1.0, "1 A"),
        ],
        (PrimaryReferenceDmm::Datron4950, CalFunction::DcCurrent | CalFunction::AcCurrent) => &[
            (1e-4, "100 µA"),
            (1e-3, "1 mA"),
            (1e-2, "10 mA"),
            (1e-1, "100 mA"),
            (1.0, "1 A"),
            (10.0, "10 A (4953)"),
        ],
        (PrimaryReferenceDmm::Hp34420a, CalFunction::DcVolts) => &[
            (1e-3, "1 mV"),
            (10e-3, "10 mV"),
            (100e-3, "100 mV"),
            (1.0, "1 V"),
            (10.0, "10 V"),
            (100.0, "100 V"),
        ],
        (PrimaryReferenceDmm::Hp34420a, CalFunction::Resistance2W | CalFunction::Resistance4W) => {
            &[
                (1.0, "1 Ω"),
                (10.0, "10 Ω"),
                (100.0, "100 Ω"),
                (1e3, "1 kΩ"),
                (10e3, "10 kΩ"),
                (100e3, "100 kΩ"),
                (1e6, "1 MΩ"),
            ]
        }
        (PrimaryReferenceDmm::Keithley182, CalFunction::DcVolts) => &[
            (3e-3, "3 mV"),
            (30e-3, "30 mV"),
            (300e-3, "300 mV"),
            (3.0, "3 V"),
            (30.0, "30 V"),
        ],
        (PrimaryReferenceDmm::Keithley2182, CalFunction::DcVolts) => &[
            (10e-3, "10 mV"),
            (100e-3, "100 mV"),
            (1.0, "1 V"),
            (10.0, "10 V"),
            (100.0, "100 V"),
        ],
        (PrimaryReferenceDmm::SiglentSdm3065x, CalFunction::DcVolts) => &[
            (0.2, "200 mV"),
            (2.0, "2 V"),
            (20.0, "20 V"),
            (200.0, "200 V"),
            (1000.0, "1000 V"),
        ],
        (PrimaryReferenceDmm::SiglentSdm3065x, CalFunction::AcVolts | CalFunction::WidebandAc) => {
            &[
                (0.2, "200 mV"),
                (2.0, "2 V"),
                (20.0, "20 V"),
                (200.0, "200 V"),
                (750.0, "750 V"),
            ]
        }
        (
            PrimaryReferenceDmm::SiglentSdm3065x,
            CalFunction::Resistance2W | CalFunction::Resistance4W,
        ) => &[
            (200.0, "200 Ω"),
            (2e3, "2 kΩ"),
            (20e3, "20 kΩ"),
            (200e3, "200 kΩ"),
            (2e6, "2 MΩ"),
            (10e6, "10 MΩ"),
            (100e6, "100 MΩ"),
        ],
        (PrimaryReferenceDmm::SiglentSdm3065x, CalFunction::DcCurrent | CalFunction::AcCurrent) => {
            &[
                (2e-4, "200 µA"),
                (2e-3, "2 mA"),
                (2e-2, "20 mA"),
                (2e-1, "200 mA"),
                (2.0, "2 A"),
                (10.0, "10 A"),
            ]
        }
        _ => &[],
    };
    raw.iter().map(|&(v, lbl)| (v, lbl.to_string())).collect()
}

/// Selects the fixed range of `dmm` that safely covers `|value|` for `func` (and `freq_hz`)
/// while minimizing combined total uncertainty (calibrator source scale is fixed first, then
/// the DMM range is chosen to minimize reference DMM uncertainty on that point).
///
/// For zero points (`|value| < 1e-12`), returns the lowest native range for `(dmm, func)`.
pub fn optimal_dmm_range_for_point(
    dmm: PrimaryReferenceDmm,
    func: CalFunction,
    value: f64,
    freq_hz: Option<f64>,
) -> Option<f64> {
    let eff_func = if matches!(
        dmm,
        PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001
    ) && matches!(func, CalFunction::Resistance4W)
        && value.abs() > 2.0e6
    {
        CalFunction::Resistance2W
    } else {
        func
    };
    let ranges = dmm_ranges_for_function(dmm, eff_func);
    if ranges.is_empty() {
        return None;
    }
    let mag = value.abs();
    if mag < 1e-12 {
        return Some(ranges[0].0);
    }

    // Overrange headroom factor per DMM family (respecting hard HV/current ceilings).
    let overrange_factor = |r: f64| -> f64 {
        match dmm {
            PrimaryReferenceDmm::Hp3458A => {
                if (matches!(eff_func, CalFunction::DcVolts) && r >= 1000.0)
                    || (matches!(eff_func, CalFunction::AcVolts | CalFunction::WidebandAc)
                        && r >= 700.0)
                {
                    1.0
                } else {
                    1.2
                }
            }
            PrimaryReferenceDmm::Keithley2002 | PrimaryReferenceDmm::Keithley2001 => {
                if (matches!(eff_func, CalFunction::DcVolts) && r >= 1000.0)
                    || (matches!(eff_func, CalFunction::AcVolts | CalFunction::WidebandAc)
                        && r >= 750.0)
                {
                    1.0
                } else {
                    1.05
                }
            }
            PrimaryReferenceDmm::Fluke8508a => 1.0,
            PrimaryReferenceDmm::Datron1281
            | PrimaryReferenceDmm::Datron1271
            | PrimaryReferenceDmm::Datron4950 => {
                if matches!(
                    eff_func,
                    CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc
                ) && r >= 1000.0
                {
                    1.0
                } else {
                    1.99
                }
            }
            PrimaryReferenceDmm::Hp34420a | PrimaryReferenceDmm::Keithley2182 => 1.19,
            PrimaryReferenceDmm::Keithley182 => 1.0,
            PrimaryReferenceDmm::SiglentSdm3065x => {
                if (matches!(eff_func, CalFunction::DcVolts) && r >= 1000.0)
                    || (matches!(eff_func, CalFunction::AcVolts | CalFunction::WidebandAc)
                        && r >= 750.0)
                    || (matches!(eff_func, CalFunction::DcCurrent | CalFunction::AcCurrent)
                        && r >= 10.0)
                {
                    1.0
                } else {
                    1.1
                }
            }
        }
    };

    let covering: Vec<f64> = ranges
        .iter()
        .map(|(r, _)| *r)
        .filter(|&r| mag <= r * overrange_factor(r) + 1e-15)
        .collect();
    if covering.is_empty() {
        return ranges.last().map(|(r, _)| *r);
    }

    // Evaluate tightest covering range vs next range up using published DMM uncertainty where available.
    // Prefer the lowest covering range unless the next range up is meaningfully better (>= 2% lower
    // total uncertainty) so low-level points (e.g. 10 uV on a 200 mV range) never jump up a decade.
    let mut best_range = covering[0];
    let mut best_uncert = f64::INFINITY;
    for (idx, &r) in covering.iter().take(2).enumerate() {
        let u = match dmm {
            PrimaryReferenceDmm::Keithley2002 => {
                let kf = match eff_func {
                    CalFunction::DcVolts => Keithley2002Function::DcVolts,
                    CalFunction::AcVolts | CalFunction::WidebandAc => Keithley2002Function::AcVolts,
                    CalFunction::DcCurrent => Keithley2002Function::DcCurrent,
                    CalFunction::AcCurrent => Keithley2002Function::AcCurrent,
                    CalFunction::Resistance2W => Keithley2002Function::Resistance2W,
                    CalFunction::Resistance4W => Keithley2002Function::Resistance4W,
                };
                pandora_instruments::keithley2002_uncertainty_for_value(
                    kf,
                    mag,
                    freq_hz,
                    pandora_instruments::Keithley2002CalWindow::Year1,
                    Some(r),
                )
                .map(|s| s.abs_uncertainty)
                .unwrap_or(r)
            }
            PrimaryReferenceDmm::Keithley2001 => {
                let kf = match eff_func {
                    CalFunction::DcVolts => Keithley2001Function::DcVolts,
                    CalFunction::AcVolts | CalFunction::WidebandAc => Keithley2001Function::AcVolts,
                    CalFunction::DcCurrent => Keithley2001Function::DcCurrent,
                    CalFunction::AcCurrent => Keithley2001Function::AcCurrent,
                    CalFunction::Resistance2W => Keithley2001Function::Resistance2W,
                    CalFunction::Resistance4W => Keithley2001Function::Resistance4W,
                };
                pandora_instruments::keithley2001_uncertainty_for_value(
                    kf,
                    mag,
                    freq_hz,
                    pandora_instruments::Keithley2001CalWindow::Year1,
                    Some(r),
                    false,
                )
                .map(|s| s.abs_uncertainty)
                .unwrap_or(r)
            }
            PrimaryReferenceDmm::SiglentSdm3065x => {
                let sf = match eff_func {
                    CalFunction::DcVolts => SiglentSdm3065xFunction::DcVolts,
                    CalFunction::AcVolts | CalFunction::WidebandAc => {
                        SiglentSdm3065xFunction::AcVolts
                    }
                    CalFunction::DcCurrent => SiglentSdm3065xFunction::DcCurrent,
                    CalFunction::AcCurrent => SiglentSdm3065xFunction::AcCurrent,
                    CalFunction::Resistance2W => SiglentSdm3065xFunction::Resistance2W,
                    CalFunction::Resistance4W => SiglentSdm3065xFunction::Resistance4W,
                };
                sdm3065x_uncertainty_for_value(
                    sf,
                    mag,
                    freq_hz,
                    SiglentSdm3065xCalWindow::Year1,
                    Some(r),
                )
                .map(|s| s.uncertainty_abs)
                .unwrap_or(r)
            }
            _ => r,
        };
        if idx == 0 || u < best_uncert * 0.98 {
            best_uncert = u;
            best_range = r;
        }
    }
    Some(best_range)
}

/// Computes the published Reference DMM relative uncertainty (ppm of reading) for the active
/// `PrimaryReferenceDmm` using its own OEM specification table and calibration interval.
pub fn primary_dmm_uncertainty_ppm(
    dmm: PrimaryReferenceDmm,
    func_code: &str,
    value: f64,
    freq_hz: f64,
    interval: crate::manual_specs::CalInterval,
    tier_3458a: crate::manual_specs::Meter3458ARefTier,
    fixed_range: Option<f64>,
) -> Option<f64> {
    let fc = func_code.trim().to_ascii_uppercase();
    let freq_opt = (freq_hz > 0.0).then_some(freq_hz);
    match dmm {
        PrimaryReferenceDmm::Hp3458A => crate::manual_specs::meter_3458a_uncertainty_for_tier(
            &fc,
            value,
            freq_hz,
            interval,
            tier_3458a,
            fixed_range,
        ),
        PrimaryReferenceDmm::Keithley2002 => {
            let kf = match fc.as_str() {
                "DCV" => Keithley2002Function::DcVolts,
                "ACV" | "WB" => Keithley2002Function::AcVolts,
                "DCI" => Keithley2002Function::DcCurrent,
                "ACI" => Keithley2002Function::AcCurrent,
                "OHM2W" => Keithley2002Function::Resistance2W,
                "OHM" | "OHMF" | "RES" => {
                    if value.abs() > 2.0e6 {
                        Keithley2002Function::Resistance2W
                    } else {
                        Keithley2002Function::Resistance4W
                    }
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::Keithley2002CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::Keithley2002CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1 => {
                    pandora_instruments::Keithley2002CalWindow::Year1
                }
                crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::Keithley2002CalWindow::Year2
                }
            };
            pandora_instruments::keithley2002_uncertainty_for_value(
                kf,
                value,
                freq_opt,
                win,
                fixed_range,
            )
            .and_then(|u| u.ppm_uncertainty)
        }
        PrimaryReferenceDmm::Keithley2001 => {
            let kf = match fc.as_str() {
                "DCV" => Keithley2001Function::DcVolts,
                "ACV" | "WB" => Keithley2001Function::AcVolts,
                "DCI" => Keithley2001Function::DcCurrent,
                "ACI" => Keithley2001Function::AcCurrent,
                "OHM2W" => Keithley2001Function::Resistance2W,
                "OHM" | "OHMF" | "RES" => {
                    if value.abs() > 2.0e6 {
                        Keithley2001Function::Resistance2W
                    } else {
                        Keithley2001Function::Resistance4W
                    }
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::Keithley2001CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::Keithley2001CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::Keithley2001CalWindow::Year1
                }
            };
            pandora_instruments::keithley2001_uncertainty_for_value(
                kf,
                value,
                freq_opt,
                win,
                fixed_range,
                false,
            )
            .and_then(|u| u.ppm_uncertainty)
        }
        PrimaryReferenceDmm::SiglentSdm3065x => {
            let sf = match fc.as_str() {
                "DCV" => SiglentSdm3065xFunction::DcVolts,
                "ACV" | "WB" => SiglentSdm3065xFunction::AcVolts,
                "DCI" => SiglentSdm3065xFunction::DcCurrent,
                "ACI" => SiglentSdm3065xFunction::AcCurrent,
                "OHM2W" => SiglentSdm3065xFunction::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" => SiglentSdm3065xFunction::Resistance4W,
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => SiglentSdm3065xCalWindow::Hours24,
                crate::manual_specs::CalInterval::Days90 => SiglentSdm3065xCalWindow::Days90,
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => SiglentSdm3065xCalWindow::Year1,
            };
            sdm3065x_uncertainty_for_value(sf, value, freq_opt, win, fixed_range)
                .ok()
                .and_then(|u| u.uncertainty_ppm)
        }
        PrimaryReferenceDmm::Datron1281 => {
            let df = match fc.as_str() {
                "DCV" => Datron1281Function::DcVolts,
                "ACV" | "WB" => Datron1281Function::AcVolts,
                "DCI" => Datron1281Function::DcCurrent,
                "ACI" => Datron1281Function::AcCurrent,
                "OHM2W" => Datron1281Function::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Datron1281Function::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::datron1281::Datron1281CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::datron1281::Datron1281CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::datron1281::Datron1281CalWindow::Year1
                }
            };
            pandora_instruments::datron1281::datron1281_uncertainty_for_value(
                df,
                value,
                freq_opt,
                win,
                fixed_range,
            )
            .and_then(|u| u.ppm_uncertainty)
        }
        PrimaryReferenceDmm::Datron1271 => {
            let df = match fc.as_str() {
                "DCV" => Datron1271Function::DcVolts,
                "ACV" | "WB" => Datron1271Function::AcVolts,
                "DCI" => Datron1271Function::DcCurrent,
                "ACI" => Datron1271Function::AcCurrent,
                "OHM2W" => Datron1271Function::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Datron1271Function::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::datron1271::Datron1271CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::datron1271::Datron1271CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::datron1271::Datron1271CalWindow::Year1
                }
            };
            pandora_instruments::datron1271::datron1271_uncertainty_for_value(
                df,
                value,
                freq_opt,
                win,
                fixed_range,
            )
            .and_then(|u| u.ppm_uncertainty)
        }
        PrimaryReferenceDmm::Datron4950 => {
            let df = match fc.as_str() {
                "DCV" => Datron4950Function::DcVolts,
                "ACV" | "WB" => Datron4950Function::AcVolts,
                "DCI" => Datron4950Function::DcCurrent,
                "ACI" => Datron4950Function::AcCurrent,
                "OHM2W" => Datron4950Function::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Datron4950Function::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::datron4950::Datron4950CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::datron4950::Datron4950CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::datron4950::Datron4950CalWindow::Year1
                }
            };
            pandora_instruments::datron4950::datron4950_uncertainty_for_value(
                df,
                value,
                freq_opt,
                win,
                fixed_range,
            )
            .and_then(|u| u.ppm_uncertainty)
        }
        PrimaryReferenceDmm::Fluke8508a => {
            let ff = match fc.as_str() {
                "DCV" => Fluke8508aFunction::DcVolts,
                "ACV" | "WB" => Fluke8508aFunction::AcVolts,
                "DCI" => Fluke8508aFunction::DcCurrent,
                "ACI" => Fluke8508aFunction::AcCurrent,
                "OHM2W" => Fluke8508aFunction::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Fluke8508aFunction::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::fluke8508a::Fluke8508aCalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::fluke8508a::Fluke8508aCalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::fluke8508a::Fluke8508aCalWindow::Year1
                }
            };
            pandora_instruments::fluke8508a::fluke8508a_uncertainty_for_value(
                ff,
                value,
                freq_opt,
                win,
                fixed_range,
            )
            .and_then(|u| u.ppm_uncertainty)
        }
        PrimaryReferenceDmm::Hp34420a => {
            let hf = match fc.as_str() {
                "DCV" => Hp34420aFunction::DcVoltsCh1,
                "OHM2W" => Hp34420aFunction::Ohms2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" => Hp34420aFunction::Ohms4W,
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::hp34420a::Hp34420aCalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::hp34420a::Hp34420aCalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::hp34420a::Hp34420aCalWindow::Year1
                }
            };
            pandora_instruments::hp34420a::hp34420a_uncertainty_for_value(hf, value, win)
                .map(|u| u.total_ppm)
        }
        PrimaryReferenceDmm::Keithley182 => {
            if fc != "DCV" {
                return None;
            }
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::keithley182::Keithley182CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::keithley182::Keithley182CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::keithley182::Keithley182CalWindow::Year1
                }
            };
            pandora_instruments::keithley182::keithley182_uncertainty_for_value(value, win)
                .map(|u| u.total_ppm)
        }
        PrimaryReferenceDmm::Keithley2182 => {
            if fc != "DCV" {
                return None;
            }
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::keithley2182::Keithley2182CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::keithley2182::Keithley2182CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::keithley2182::Keithley2182CalWindow::Year1
                }
            };
            pandora_instruments::keithley2182::keithley2182_uncertainty_for_value(
                pandora_instruments::keithley2182::Keithley2182Variant::Model2182A,
                Keithley2182Function::DcVoltsCh1,
                value,
                win,
            )
            .map(|u| u.total_ppm)
        }
    }
}

/// Computes the published Reference DMM zero-point uncertainty (expressed in ppm of `zero_ref_scale`)
/// for the active `PrimaryReferenceDmm`.
pub fn primary_dmm_zero_uncertainty_ppm_fs(
    dmm: PrimaryReferenceDmm,
    func_code: &str,
    dmm_range_si: f64,
    zero_ref_scale: f64,
    interval: crate::manual_specs::CalInterval,
    tier_3458a: crate::manual_specs::Meter3458ARefTier,
) -> Option<f64> {
    if !zero_ref_scale.is_finite() || zero_ref_scale.abs() <= 1e-18 {
        return None;
    }
    let fc = func_code.trim().to_ascii_uppercase();
    match dmm {
        PrimaryReferenceDmm::Hp3458A => crate::manual_specs::meter_3458a_zero_uncertainty_ppm_fs(
            &fc,
            dmm_range_si,
            zero_ref_scale,
            interval,
            tier_3458a,
        ),
        PrimaryReferenceDmm::Keithley2002 => {
            let kf = match fc.as_str() {
                "DCV" => Keithley2002Function::DcVolts,
                "DCI" => Keithley2002Function::DcCurrent,
                "OHM2W" => Keithley2002Function::Resistance2W,
                "OHM" | "OHMF" | "RES" => Keithley2002Function::Resistance4W,
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::Keithley2002CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::Keithley2002CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1 => {
                    pandora_instruments::Keithley2002CalWindow::Year1
                }
                crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::Keithley2002CalWindow::Year2
                }
            };
            let u = pandora_instruments::keithley2002_uncertainty_for_value(
                kf,
                0.0,
                None,
                win,
                Some(dmm_range_si.abs().max(1e-9)),
            )?;
            Some((u.abs_uncertainty / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Keithley2001 => {
            let kf = match fc.as_str() {
                "DCV" => Keithley2001Function::DcVolts,
                "DCI" => Keithley2001Function::DcCurrent,
                "OHM2W" => Keithley2001Function::Resistance2W,
                "OHM" | "OHMF" | "RES" => Keithley2001Function::Resistance4W,
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::Keithley2001CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::Keithley2001CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::Keithley2001CalWindow::Year1
                }
            };
            let u = pandora_instruments::keithley2001_uncertainty_for_value(
                kf,
                0.0,
                None,
                win,
                Some(dmm_range_si.abs().max(1e-9)),
                false,
            )?;
            Some((u.abs_uncertainty / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::SiglentSdm3065x => {
            let sf = match fc.as_str() {
                "DCV" => SiglentSdm3065xFunction::DcVolts,
                "DCI" => SiglentSdm3065xFunction::DcCurrent,
                "OHM2W" => SiglentSdm3065xFunction::Resistance2W,
                "OHM" | "OHMF" | "RES" => SiglentSdm3065xFunction::Resistance4W,
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => SiglentSdm3065xCalWindow::Hours24,
                crate::manual_specs::CalInterval::Days90 => SiglentSdm3065xCalWindow::Days90,
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => SiglentSdm3065xCalWindow::Year1,
            };
            let u = sdm3065x_uncertainty_for_value(
                sf,
                0.0,
                None,
                win,
                Some(dmm_range_si.abs().max(1e-9)),
            )
            .ok()?;
            Some((u.uncertainty_abs / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Datron1281 => {
            let df = match fc.as_str() {
                "DCV" => Datron1281Function::DcVolts,
                "DCI" => Datron1281Function::DcCurrent,
                "OHM2W" => Datron1281Function::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Datron1281Function::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::datron1281::Datron1281CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::datron1281::Datron1281CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::datron1281::Datron1281CalWindow::Year1
                }
            };
            let u = pandora_instruments::datron1281::datron1281_uncertainty_for_value(
                df,
                0.0,
                None,
                win,
                Some(dmm_range_si.abs().max(1e-9)),
            )?;
            Some((u.abs_uncertainty / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Datron1271 => {
            let df = match fc.as_str() {
                "DCV" => Datron1271Function::DcVolts,
                "DCI" => Datron1271Function::DcCurrent,
                "OHM2W" => Datron1271Function::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Datron1271Function::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::datron1271::Datron1271CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::datron1271::Datron1271CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::datron1271::Datron1271CalWindow::Year1
                }
            };
            let u = pandora_instruments::datron1271::datron1271_uncertainty_for_value(
                df,
                0.0,
                None,
                win,
                Some(dmm_range_si.abs().max(1e-9)),
            )?;
            Some((u.abs_uncertainty / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Datron4950 => {
            let df = match fc.as_str() {
                "DCV" => Datron4950Function::DcVolts,
                "DCI" => Datron4950Function::DcCurrent,
                "OHM2W" => Datron4950Function::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Datron4950Function::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::datron4950::Datron4950CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::datron4950::Datron4950CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::datron4950::Datron4950CalWindow::Year1
                }
            };
            let u = pandora_instruments::datron4950::datron4950_uncertainty_for_value(
                df,
                0.0,
                None,
                win,
                Some(dmm_range_si.abs().max(1e-9)),
            )?;
            Some((u.abs_uncertainty / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Fluke8508a => {
            let ff = match fc.as_str() {
                "DCV" => Fluke8508aFunction::DcVolts,
                "DCI" => Fluke8508aFunction::DcCurrent,
                "OHM2W" => Fluke8508aFunction::Resistance2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" | "TRUE_OHMS" | "HI_OHMS" => {
                    Fluke8508aFunction::Resistance4W
                }
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::fluke8508a::Fluke8508aCalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::fluke8508a::Fluke8508aCalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::fluke8508a::Fluke8508aCalWindow::Year1
                }
            };
            let u = pandora_instruments::fluke8508a::fluke8508a_uncertainty_for_value(
                ff,
                0.0,
                None,
                win,
                Some(dmm_range_si.abs().max(1e-9)),
            )?;
            Some((u.abs_uncertainty / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Hp34420a => {
            let hf = match fc.as_str() {
                "DCV" => Hp34420aFunction::DcVoltsCh1,
                "OHM2W" => Hp34420aFunction::Ohms2W,
                "OHM" | "OHMF" | "OHM4W" | "OHMS" | "RES" => Hp34420aFunction::Ohms4W,
                _ => return None,
            };
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::hp34420a::Hp34420aCalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::hp34420a::Hp34420aCalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::hp34420a::Hp34420aCalWindow::Year1
                }
            };
            let u = pandora_instruments::hp34420a::hp34420a_uncertainty_for_value(
                hf,
                dmm_range_si.abs().max(1e-9),
                win,
            )?;
            let abs_u = (u.ppm_of_range * 1e-6) * u.range;
            Some((abs_u / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Keithley182 => {
            if fc != "DCV" {
                return None;
            }
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::keithley182::Keithley182CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::keithley182::Keithley182CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::keithley182::Keithley182CalWindow::Year1
                }
            };
            let u = pandora_instruments::keithley182::keithley182_uncertainty_for_value(
                dmm_range_si.abs().max(1e-9),
                win,
            )?;
            let abs_u = (u.ppm_of_range * 1e-6) * u.range_v;
            Some((abs_u / zero_ref_scale.abs()) * 1e6)
        }
        PrimaryReferenceDmm::Keithley2182 => {
            if fc != "DCV" {
                return None;
            }
            let win = match interval {
                crate::manual_specs::CalInterval::Hours24 => {
                    pandora_instruments::keithley2182::Keithley2182CalWindow::Hours24
                }
                crate::manual_specs::CalInterval::Days90 => {
                    pandora_instruments::keithley2182::Keithley2182CalWindow::Days90
                }
                crate::manual_specs::CalInterval::Days180
                | crate::manual_specs::CalInterval::Year1
                | crate::manual_specs::CalInterval::Years2 => {
                    pandora_instruments::keithley2182::Keithley2182CalWindow::Year1
                }
            };
            let u = pandora_instruments::keithley2182::keithley2182_uncertainty_for_value(
                pandora_instruments::keithley2182::Keithley2182Variant::Model2182A,
                Keithley2182Function::DcVoltsCh1,
                dmm_range_si.abs().max(1e-9),
                win,
            )?;
            let abs_u = (u.ppm_of_range * 1e-6) * u.range;
            Some((abs_u / zero_ref_scale.abs()) * 1e6)
        }
    }
}

#[cfg(test)]
mod primary_dmm_uncertainty_tests {
    use super::*;
    use crate::manual_specs::{CalInterval, Meter3458ARefTier};

    #[test]
    fn all_eleven_dmms_return_published_dcv_uncertainty() {
        let all = [
            PrimaryReferenceDmm::Hp3458A,
            PrimaryReferenceDmm::Keithley2002,
            PrimaryReferenceDmm::Keithley2001,
            PrimaryReferenceDmm::Fluke8508a,
            PrimaryReferenceDmm::Datron1281,
            PrimaryReferenceDmm::Datron1271,
            PrimaryReferenceDmm::Datron4950,
            PrimaryReferenceDmm::Hp34420a,
            PrimaryReferenceDmm::Keithley182,
            PrimaryReferenceDmm::Keithley2182,
            PrimaryReferenceDmm::SiglentSdm3065x,
        ];
        for dmm in all {
            let val = match dmm {
                PrimaryReferenceDmm::Keithley182 => 1.0,
                _ => 10.0,
            };
            let u = primary_dmm_uncertainty_ppm(
                dmm,
                "DCV",
                val,
                0.0,
                CalInterval::Year1,
                Meter3458ARefTier::Standard,
                None,
            );
            assert!(
                u.is_some_and(|ppm| ppm.is_finite() && ppm > 0.0),
                "{dmm:?} returned no DCV uncertainty: {u:?}"
            );
        }
    }

    #[test]
    fn datron1281_resistance_and_zero_uncertainty_are_computed() {
        let u_100 = primary_dmm_uncertainty_ppm(
            PrimaryReferenceDmm::Datron1281,
            "OHM",
            100.0,
            0.0,
            CalInterval::Year1,
            Meter3458ARefTier::Standard,
            Some(100.0),
        );
        assert!(
            u_100.is_some_and(|ppm| ppm.is_finite() && ppm > 0.0),
            "Datron 1281 100 Ohm uncertainty must be Some(>0), got {u_100:?}"
        );
        let u_zero = primary_dmm_zero_uncertainty_ppm_fs(
            PrimaryReferenceDmm::Datron1281,
            "OHM",
            100.0,
            100.0,
            CalInterval::Year1,
            Meter3458ARefTier::Standard,
        );
        assert!(
            u_zero.is_some_and(|ppm| ppm.is_finite() && ppm > 0.0),
            "Datron 1281 0 Ohm on 100 Ohm range uncertainty must be Some(>0), got {u_zero:?}"
        );
    }

    #[test]
    fn hardware_zero_null_roundtrip_across_all_primary_dmms() {
        use pandora_transport::{SimBench, SimSession, WriteGateMode};

        let bench = std::sync::Arc::new(parking_lot::Mutex::new(SimBench::with_seed(42)));
        let cases = [
            (PrimaryReferenceDmm::Keithley2001, "keithley_2001", 16, true),
            (PrimaryReferenceDmm::Fluke8508a, "fluke_8508a", 20, true),
            (PrimaryReferenceDmm::Datron1271, "datron_1271", 16, true),
            (PrimaryReferenceDmm::Hp34420a, "hp_34420a", 23, true),
            (PrimaryReferenceDmm::Keithley182, "keithley_182", 7, true),
            (PrimaryReferenceDmm::Keithley2182, "keithley_2182", 7, true),
            (
                PrimaryReferenceDmm::SiglentSdm3065x,
                "siglent_sdm3065x",
                12,
                true,
            ),
            (PrimaryReferenceDmm::Datron4950, "datron_4950", 16, false),
        ];

        for (kind, profile, pad, expected_supported) in cases {
            let ep = EndpointConfig::Simulated {
                profile: profile.to_string(),
                pad,
            };
            let cfg = RunConfiguration {
                primary_dmm: kind,
                meter_endpoint: ep.clone(),
                ..RunConfiguration::default()
            };
            let sess = Box::new(SimSession::new(
                profile,
                ep,
                WriteGateMode::VerificationOutput,
                bench.clone(),
                pad,
            ));
            let mut dmm = PrimaryDmmSession::new(sess, &cfg, Duration::from_secs(5));
            assert_eq!(
                dmm.supports_zero_null(),
                expected_supported,
                "supports_zero_null mismatch for {kind:?}"
            );
            if expected_supported {
                let offset = dmm
                    .enable_zero_null()
                    .unwrap_or_else(|e| panic!("enable_zero_null failed for {kind:?}: {e}"));
                assert!(
                    offset.is_finite(),
                    "enable_zero_null offset not finite for {kind:?}: {offset}"
                );
                dmm.disable_zero_null()
                    .unwrap_or_else(|e| panic!("disable_zero_null failed for {kind:?}: {e}"));
            } else {
                let err = dmm
                    .enable_zero_null()
                    .expect_err("Datron 4950 must refuse volatile zero NULL");
                assert!(
                    err.contains("non-volatile") && err.contains("ZERO?"),
                    "unexpected Datron 4950 error: {err}"
                );
            }
        }
    }

    #[test]
    fn per_driver_integration_kind_and_column_headers_match_driver_capabilities() {
        // NPLC-based DMMs expose exact per-driver bounds and presets.
        assert!(matches!(
            dmm_integration_kind(PrimaryReferenceDmm::Hp3458A),
            DmmIntegrationKind::Nplc {
                min,
                max,
                supports_ac_aper: true,
                ..
            } if (min - 0.001).abs() < 1e-9 && (max - 1000.0).abs() < 1e-9
        ));
        assert!(matches!(
            dmm_integration_kind(PrimaryReferenceDmm::Keithley2001),
            DmmIntegrationKind::Nplc {
                min,
                max,
                supports_ac_aper: false,
                ..
            } if (min - 0.01).abs() < 1e-9 && (max - 10.0).abs() < 1e-9
        ));
        assert_eq!(
            dmm_integration_column_header(PrimaryReferenceDmm::Hp3458A, true, false, false),
            "APER [s]"
        );
        assert_eq!(
            dmm_integration_column_header(PrimaryReferenceDmm::Keithley2002, true, false, false),
            "NPLC"
        );

        // Resolution-based DMMs never expose NPLC bounds and advertise Resolution headers.
        for dmm in [
            PrimaryReferenceDmm::Fluke8508a,
            PrimaryReferenceDmm::Datron1281,
            PrimaryReferenceDmm::Datron1271,
            PrimaryReferenceDmm::Datron4950,
            PrimaryReferenceDmm::Keithley182,
        ] {
            assert!(dmm_nplc_bounds(dmm).is_none());
            assert!(matches!(
                dmm_integration_kind(dmm),
                DmmIntegrationKind::Resolution { choices, .. } if !choices.is_empty()
            ));
            assert_eq!(
                dmm_integration_column_header(dmm, false, false, false),
                "Resolution"
            );
            assert_eq!(
                dmm_integration_column_header(dmm, false, true, false),
                "Resolution / Rev T"
            );
        }

        // Bridge-only benches always advertise Rev T [s].
        assert_eq!(
            dmm_integration_column_header(PrimaryReferenceDmm::Hp3458A, false, false, true),
            "Rev T [s]"
        );

        // Resolution label round-trip updates concrete RunConfiguration fields.
        let mut cfg = RunConfiguration {
            primary_dmm: PrimaryReferenceDmm::Datron1281,
            ..RunConfiguration::default()
        };
        assert!(apply_resolution_label_to_config(
            &mut cfg,
            PrimaryReferenceDmm::Datron1281,
            "6.5d"
        ));
        assert_eq!(active_dmm_resolution_short_label(&cfg), Some("6.5d"));
        assert!(active_dmm_nplc(&cfg).is_none());
        assert!(!apply_resolution_label_to_config(
            &mut cfg,
            PrimaryReferenceDmm::Keithley182,
            "8.5d"
        ));
        assert!(apply_resolution_label_to_config(
            &mut cfg,
            PrimaryReferenceDmm::Keithley182,
            "5.5d"
        ));
        cfg.primary_dmm = PrimaryReferenceDmm::Keithley182;
        assert_eq!(active_dmm_resolution_short_label(&cfg), Some("5.5d"));
    }
}
