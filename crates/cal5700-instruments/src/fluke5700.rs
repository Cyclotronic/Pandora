use crate::units::{
    format_out, parse_and_normalize_uncert, parse_idn, parse_opt, parse_out, IsrState,
    NormalizedUncert,
};
use crate::{CalFunction, CalibratorLiveState, CalibratorModel};
use cal5700_transport::{GpibSession, TransportError};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FlukeError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Parse error: {0}")]
    Parse(String),
    #[error("Instrument fault(s): {0:?}")]
    Faults(Vec<(u16, String)>),
    #[error("Output readback verification failed: expected {expected}, got {actual}")]
    Verification { expected: String, actual: String },
    #[error("Safety violation: {0}")]
    Safety(String),
    #[error("Driver session already extracted")]
    SessionClosed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratorMetadata {
    pub isr: u16,
    pub operate: bool,
    pub ext_sense: bool,
    pub ext_guard: bool,
    pub active_range: String,
    pub output_value: f64,
    pub output_unit: String,
    pub frequency_hz: f64,
    pub cal_date_cal: String,
    pub cal_date_zero: String,
    pub cal_temp_cal_c: Option<f64>,
    pub cal_temp_zero_c: Option<f64>,
    pub cal_interval_days: u32,
    pub cal_confidence: String,
    pub cur_post: String,
}

pub struct Fluke5700Driver {
    session: Option<Box<dyn GpibSession>>,
    live_state: Option<CalibratorLiveState>,
    armed_by_session: bool,
    active_cal_rng_nominal: Option<(String, f64, f64)>,
    io_timeout: Duration,
    extended_standards_mode: bool,
}

impl Fluke5700Driver {
    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session: Some(session),
            live_state: None,
            armed_by_session: false,
            active_cal_rng_nominal: None,
            io_timeout: Duration::from_secs(12),
            extended_standards_mode: false,
        }
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(3));
        self
    }

    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_secs(3));
    }

    pub fn set_extended_standards_mode(&mut self, enabled: bool) {
        self.extended_standards_mode = enabled;
    }

    fn cmd_timeout(&self) -> Duration {
        self.io_timeout.max(Duration::from_secs(6))
    }

    fn post_switch_timeout(&self) -> Duration {
        self.io_timeout.max(Duration::from_secs(15))
    }

    fn sess_mut(&mut self) -> Result<&mut (dyn GpibSession + 'static), FlukeError> {
        match self.session.as_mut() {
            Some(b) => Ok(&mut **b),
            None => Err(FlukeError::SessionClosed),
        }
    }

    pub fn live_state(&self) -> Option<&CalibratorLiveState> {
        self.live_state.as_ref()
    }

    pub fn session(&self) -> &dyn GpibSession {
        &**self
            .session
            .as_ref()
            .expect("Fluke5700Driver session still owned")
    }

    pub fn session_mut(&mut self) -> &mut (dyn GpibSession + 'static) {
        &mut **self
            .session
            .as_mut()
            .expect("Fluke5700Driver session still owned")
    }

    /// Extracts the underlying `GpibSession` without triggering Drop's `STBY` write.
    pub fn into_session(mut self) -> Box<dyn GpibSession> {
        self.live_state = None;
        self.armed_by_session = false;
        self.session
            .take()
            .expect("Fluke5700Driver session still owned")
    }

    /// Places the calibrator in `STBY` and issues IEEE-488 `GTL` so the front panel unlocks.
    pub fn disconnect_local(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let _ = self.sess_mut()?.write("STBY", t);
        self.armed_by_session = false;
        self.sess_mut()?.go_local()?;
        Ok(())
    }

    pub fn identify(&mut self) -> Result<CalibratorLiveState, FlukeError> {
        let t = self.cmd_timeout();
        let idn_str = self.sess_mut()?.query("*IDN?", t)?;
        let (model, serial, firmware) = parse_idn(&idn_str).map_err(FlukeError::Parse)?;

        let state = CalibratorLiveState {
            updated_at: Utc::now(),
            model,
            serial,
            firmware,
            operate: false,
            high_voltage_active: false,
            function: None,
            output_value: 0.0,
            output_unit: "V".to_string(),
            frequency_hz: 0.0,
            active_range: String::new(),
            range_locked: false,
            ext_sense: false,
            ext_guard: false,
            boost_5725a: false,
            cal_switch_enabled: None,
            cal_temp_c: None,
            last_fault: None,
        };
        self.live_state = Some(state.clone());
        Ok(state)
    }

    pub fn query_options(&mut self) -> Result<Vec<String>, FlukeError> {
        let t = self.cmd_timeout();
        let opt_str = self.sess_mut()?.query("*OPT?", t)?;
        let opts = parse_opt(&opt_str);
        if let Some(st) = &mut self.live_state {
            st.boost_5725a = opts.iter().any(|o| o.contains("5725"));
        }
        Ok(opts)
    }

    /// Captures full non-invasive metadata (`ISR?`, `OUT?`, `RANGE?`, `CAL_DATE? CAL|ZERO`,
    /// `CAL_TEMP? CAL`, `CAL_INTV?`, `CAL_CONF?`, `CUR_POST?`).
    /// Never issues bare `CAL_DATE?` (hangs on V1.4) or `CAL_TEMP? ZERO` (fault 2203 on V1.4).
    pub fn snapshot_metadata(&mut self) -> Result<CalibratorMetadata, FlukeError> {
        let t = self.cmd_timeout();
        let isr_raw: u16 = self
            .sess_mut()?
            .query("ISR?", t)?
            .trim()
            .parse()
            .unwrap_or(0);
        let isr = IsrState::parse(isr_raw);
        let out_str = self.sess_mut()?.query("OUT?", t)?;
        let (output_value, output_unit, frequency_hz) =
            parse_out(&out_str).unwrap_or((0.0, "V".to_string(), 0.0));
        let active_range = self.sess_mut()?.query("RANGE?", t)?.trim().to_string();
        let cal_date_cal = self
            .sess_mut()?
            .query("CAL_DATE? CAL", t)?
            .trim()
            .to_string();
        let cal_date_zero = self
            .sess_mut()?
            .query("CAL_DATE? ZERO", t)?
            .trim()
            .to_string();
        let cal_temp_cal_c = self
            .sess_mut()?
            .query("CAL_TEMP? CAL", t)?
            .trim()
            .parse::<f64>()
            .ok();
        let cal_temp_zero_c = None;
        let cal_interval_days = self
            .sess_mut()?
            .query("CAL_INTV?", t)?
            .trim()
            .parse::<u32>()
            .unwrap_or(365);
        let cal_confidence = self.sess_mut()?.query("CAL_CONF?", t)?.trim().to_string();
        let cur_post = self.sess_mut()?.query("CUR_POST?", t)?.trim().to_string();

        if let Some(st) = &mut self.live_state {
            st.operate = isr.operate;
            st.ext_sense = isr.extsense;
            st.ext_guard = isr.extguard;
            st.output_value = output_value;
            st.output_unit = output_unit.clone();
            st.frequency_hz = frequency_hz;
            st.active_range = active_range.clone();
            st.cal_temp_c = cal_temp_cal_c;
            st.high_voltage_active =
                isr.operate && output_unit.eq_ignore_ascii_case("V") && output_value.abs() > 100.0;
            st.updated_at = Utc::now();
        }

        Ok(CalibratorMetadata {
            isr: isr_raw,
            operate: isr.operate,
            ext_sense: isr.extsense,
            ext_guard: isr.extguard,
            active_range,
            output_value,
            output_unit,
            frequency_hz,
            cal_date_cal,
            cal_date_zero,
            cal_temp_cal_c,
            cal_temp_zero_c,
            cal_interval_days,
            cal_confidence,
            cur_post,
        })
    }

    /// Enforces HP 3458A maximum input protection ratings (`5965-4971E` / `03458-90014`) on any
    /// output programmed or read back from the Fluke 5700A/5720A/5730A before `OPER` is permitted.
    pub fn validate_3458a_safe_output(
        unit: &str,
        value: f64,
        freq_hz: f64,
    ) -> Result<(), FlukeError> {
        if !value.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(FlukeError::Safety(format!(
                "Non-finite or invalid output parameters: value={value}, freq_hz={freq_hz}"
            )));
        }
        if unit.eq_ignore_ascii_case("V") {
            let v_abs = value.abs();
            if v_abs > cal5700_transport::HP3458A_MAX_DCV_VOLTS {
                return Err(FlukeError::Safety(format!(
                    "Voltage {value} V exceeds HP 3458A ±{} V maximum rated input",
                    cal5700_transport::HP3458A_MAX_DCV_VOLTS
                )));
            }
            if freq_hz > 0.0 {
                let v_pk = v_abs * std::f64::consts::SQRT_2;
                let v_hz = v_abs * freq_hz;
                if v_abs > cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS
                    || v_pk > cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                {
                    return Err(FlukeError::Safety(format!(
                        "AC voltage {v_abs} V RMS ({v_pk:.1} V pk) @ {freq_hz} Hz exceeds HP 3458A {} V RMS / {} V peak rating",
                        cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                        cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                    )));
                }
                if v_hz > cal5700_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(FlukeError::Safety(format!(
                        "AC output {v_abs} V @ {freq_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        cal5700_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if v_abs > 120.0 && freq_hz > cal5700_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(FlukeError::Safety(format!(
                        "AC output {v_abs} V @ {freq_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
        } else if unit.eq_ignore_ascii_case("A")
            && value.abs() > cal5700_transport::FLUKE_MAINFRAME_MAX_AMPS
        {
            return Err(FlukeError::Safety(format!(
                "Current {value} A exceeds {} A mainframe limit",
                cal5700_transport::FLUKE_MAINFRAME_MAX_AMPS
            )));
        }
        Ok(())
    }

    pub fn validate_output_for_mode(
        &self,
        unit: &str,
        value: f64,
        freq_hz: f64,
    ) -> Result<(), FlukeError> {
        if !self.extended_standards_mode {
            return Self::validate_3458a_safe_output(unit, value, freq_hz);
        }
        if !value.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(FlukeError::Safety(format!(
                "Non-finite or invalid output parameters: value={value}, freq_hz={freq_hz}"
            )));
        }
        if unit.eq_ignore_ascii_case("V") && value.abs() > 1100.0 {
            return Err(FlukeError::Safety(format!(
                "Voltage {value} V exceeds 1100 V calibrator / 5790A / 752A limit"
            )));
        }
        if unit.eq_ignore_ascii_case("A") && value.abs() > 11.0 {
            return Err(FlukeError::Safety(format!(
                "Current {value} A exceeds 11 A 5725A limit"
            )));
        }
        Ok(())
    }

    /// Programs output safely in `STBY`, enforcing V1.4/V1.8 ROM invariants:
    /// - Explicitly disables `EXTSENSE` before `>= 50 MOhm` (`100 MOHM`) so fault `835` never leaves a stale output armed.
    /// - Always includes `, 0 HZ` on DC voltage/current so prior AC frequencies do not carry over.
    /// - Appends `; *WAI` and uses `post_switch_timeout()` (>= 15 s) so physical relay & guard-crossing
    ///   transitions on real Fluke 5700A/5720A hardware complete before `FAULT?`, `OUT?`, `RANGE?`, and `ISR?` readbacks.
    pub fn program_and_verify_output(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        cur_post_aux: bool,
        range_lock: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();

        let unit = match func {
            CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc => "V",
            CalFunction::DcCurrent | CalFunction::AcCurrent => "A",
            CalFunction::Resistance2W | CalFunction::Resistance4W => "OHM",
        };
        self.validate_output_for_mode(unit, value, freq_hz)?;
        self.standby()?;

        let is_res = matches!(func, CalFunction::Resistance2W | CalFunction::Resistance4W);
        let effective_ext_sense = if is_res && value >= 50e6 {
            false
        } else {
            ext_sense
        };
        let es_cmd = if effective_ext_sense {
            "EXTSENSE ON"
        } else {
            "EXTSENSE OFF"
        };
        self.sess_mut()?.write(es_cmd, t)?;

        if matches!(func, CalFunction::DcCurrent | CalFunction::AcCurrent) {
            let cp = if cur_post_aux {
                "CUR_POST AUX"
            } else {
                "CUR_POST NORMAL"
            };
            self.sess_mut()?.write(cp, t)?;
        }

        self.sess_mut()?.write("RANGELCK OFF", t)?;

        let out_cmd = format_out(value, unit, freq_hz);
        self.sess_mut()?.write(&format!("{out_cmd}; *WAI"), t_sw)?;

        if range_lock {
            self.sess_mut()?.write("RANGELCK ON", t)?;
        }

        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }

        let read_out = self.sess_mut()?.query("OUT?", t_sw)?;
        let read_range = self.sess_mut()?.query("RANGE?", t)?.trim().to_string();
        let isr_val: u16 = self
            .sess_mut()?
            .query("ISR?", t)?
            .trim()
            .parse()
            .unwrap_or(0);
        let isr = IsrState::parse(isr_val);

        let (rb_val, rb_unit, rb_freq) =
            parse_out(&read_out).map_err(|e| FlukeError::Parse(e.to_string()))?;
        self.validate_output_for_mode(&rb_unit, rb_val, rb_freq)?;
        if !rb_unit.eq_ignore_ascii_case(unit) {
            return Err(FlukeError::Verification {
                expected: format!("{value} {unit}"),
                actual: read_out.trim().to_string(),
            });
        }
        // On resistance, OUT? returns the characterized standard value (within ~0.2% of nominal);
        // on V/A, OUT? matches programmed setpoint tightly.
        let tol = if is_res { 0.01 } else { 1e-5 };
        if value.abs() == 0.0 {
            let abs_tol = if is_res || unit.eq_ignore_ascii_case("V") {
                1e-4
            } else {
                1e-6
            };
            if rb_val.abs() > abs_tol {
                return Err(FlukeError::Verification {
                    expected: format!("{value} {unit}"),
                    actual: format!("{rb_val} {rb_unit}"),
                });
            }
        } else if ((rb_val - value).abs() / value.abs()) > tol {
            return Err(FlukeError::Verification {
                expected: format!("{value} {unit}"),
                actual: format!("{rb_val} {rb_unit}"),
            });
        }
        if (rb_freq - freq_hz).abs() > 0.05 {
            return Err(FlukeError::Verification {
                expected: format!("{freq_hz} HZ"),
                actual: format!("{rb_freq} HZ"),
            });
        }
        if isr.extsense != effective_ext_sense {
            return Err(FlukeError::Verification {
                expected: format!("EXTSENSE={effective_ext_sense}"),
                actual: format!("EXTSENSE={}", isr.extsense),
            });
        }

        let updated = match &mut self.live_state {
            Some(st) => {
                st.updated_at = Utc::now();
                st.operate = isr.operate;
                st.high_voltage_active = false;
                st.function = Some(func);
                st.output_value = rb_val;
                st.output_unit = rb_unit;
                st.frequency_hz = rb_freq;
                st.active_range = read_range;
                st.range_locked = range_lock;
                st.ext_sense = isr.extsense;
                st.ext_guard = isr.extguard;
                st.clone()
            }
            None => {
                let st = CalibratorLiveState {
                    updated_at: Utc::now(),
                    model: CalibratorModel::Fluke5720A,
                    serial: String::new(),
                    firmware: String::new(),
                    operate: isr.operate,
                    high_voltage_active: false,
                    function: Some(func),
                    output_value: rb_val,
                    output_unit: rb_unit,
                    frequency_hz: rb_freq,
                    active_range: read_range,
                    range_locked: range_lock,
                    ext_sense: isr.extsense,
                    ext_guard: isr.extguard,
                    boost_5725a: false,
                    cal_switch_enabled: None,
                    cal_temp_c: None,
                    last_fault: None,
                };
                self.live_state = Some(st.clone());
                st
            }
        };

        Ok(updated)
    }

    /// Non-destructive check of `*STB?` bit 3 (`0x08`) indicating one or more queued faults
    /// without popping `FAULT?`.
    pub fn has_pending_fault(&mut self) -> Result<bool, FlukeError> {
        let t = self.cmd_timeout();
        if let Ok(stb) = self.sess_mut()?.read_stb() {
            if (stb & 0x08) != 0 {
                return Ok(true);
            }
        }
        let stb_str = self.sess_mut()?.query("*STB?", t)?;
        let stb_val = stb_str.trim().parse::<u8>().unwrap_or(0);
        Ok((stb_val & 0x08) != 0)
    }

    /// Drains the 5700/5720/5730A fault queue (`FAULT?` LIFO pop until `0`) using `post_switch_timeout()`
    /// so slow internal relay/guard-crossing transitions after `OUT`, `OPER; *WAI`, or `CAL_RNG` never
    /// trip a premature 2-second VXI-11 read timeout.
    pub fn drain_faults(&mut self) -> Result<Vec<(u16, String)>, FlukeError> {
        let t = self.post_switch_timeout();
        let mut faults = Vec::new();
        for _pass in 0..32 {
            let code_str = self.sess_mut()?.query("FAULT?", t)?;
            let Ok(code) = code_str.trim().parse::<u16>() else {
                break;
            };
            if code == 0 {
                break;
            }
            let explanation = self
                .sess_mut()?
                .query(&format!("EXPLAIN? {code}"), t)?
                .trim()
                .trim_matches('"')
                .to_string();
            faults.push((code, explanation));
        }
        if let Some(last) = faults.last() {
            if let Some(st) = &mut self.live_state {
                st.last_fault = Some(last.clone());
                if last.0 == 838 || last.0 == 855 {
                    st.cal_switch_enabled = Some(false);
                }
            }
        }
        Ok(faults)
    }

    pub fn standby(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        if self.sess_mut()?.is_desync_suspected() {
            let _ = self.sess_mut()?.clear();
        }
        self.sess_mut()?.write("STBY", t)?;

        let isr_str = self
            .sess_mut()?
            .query("ISR?", t.min(Duration::from_secs(4)))?;
        let isr_val: u16 = isr_str.trim().parse().unwrap_or(0);
        let isr = IsrState::parse(isr_val);

        if isr.operate {
            return Err(FlukeError::Safety(
                "Failed to enter STBY: ISR reports operate is still true".to_string(),
            ));
        }

        self.armed_by_session = false;
        self.active_cal_rng_nominal = None;
        if let Some(st) = &mut self.live_state {
            st.operate = false;
            st.high_voltage_active = false;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn restore_safe_idle_state(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        let t = self.cmd_timeout();
        self.sess_mut()?.write("RANGELCK OFF", t)?;
        self.sess_mut()?.write("EXTSENSE OFF", t)?;
        self.sess_mut()?.write("CUR_POST NORMAL", t)?;
        Ok(())
    }

    pub fn operate(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        // Always read back `OUT?` directly from the calibrator and verify it lies within the
        // active safe input envelope BEFORE closing output relays (`OPER`).
        let out_rb = self.sess_mut()?.query("OUT?", t)?;
        let (rb_val, rb_unit, rb_freq) =
            parse_out(&out_rb).map_err(|e| FlukeError::Parse(e.to_string()))?;
        if let Err(e) = self.validate_output_for_mode(&rb_unit, rb_val, rb_freq) {
            let _ = self.standby();
            return Err(e);
        }

        self.armed_by_session = true;
        self.sess_mut()?.write("OPER; *WAI", t_sw)?;
        let faults = match self.drain_faults() {
            Ok(f) => f,
            Err(e) => {
                let _ = self.standby();
                return Err(e);
            }
        };
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
        }
        let isr_val: u16 = self
            .sess_mut()?
            .query("ISR?", t_sw)
            .map_err(|e| {
                let _ = self.standby();
                FlukeError::Transport(e)
            })?
            .trim()
            .parse()
            .unwrap_or(0);
        let isr = IsrState::parse(isr_val);
        if !isr.operate {
            let _ = self.standby();
            return Err(FlukeError::Verification {
                expected: "OPER (ISR bit 0 = 1)".to_string(),
                actual: format!("STBY (ISR={isr_val})"),
            });
        }
        if let Some(st) = &mut self.live_state {
            st.operate = true;
            st.output_value = rb_val;
            st.output_unit = rb_unit.clone();
            st.frequency_hz = rb_freq;
            st.high_voltage_active = rb_unit.eq_ignore_ascii_case("V") && rb_val.abs() > 100.0;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn unlock_5730a_if_needed(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        if self
            .live_state
            .as_ref()
            .is_some_and(|st| st.model == CalibratorModel::Fluke5730A)
        {
            self.sess_mut()?.write("CAL_SECURE OFF, \"5730\"", t)?;
        }
        Ok(())
    }

    pub fn set_cal_temp(&mut self, temp_c: f64) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        self.sess_mut()?
            .write(&format!("CAL_TEMP {temp_c:.2}"), t)?;
        if let Some(st) = &mut self.live_state {
            st.cal_temp_c = Some(temp_c);
        }
        Ok(())
    }

    pub fn run_zero_cal(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        self.unlock_5730a_if_needed()?;
        self.sess_mut()?.write("CAL_ZERO", Duration::from_secs(5))?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(300))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn run_artifact_ref_step(&mut self, true_value: f64, unit: &str) -> Result<(), FlukeError> {
        self.unlock_5730a_if_needed()?;
        self.sess_mut()?.write(
            &format!("CAL_REF {true_value:.8} {unit}; *WAI"),
            Duration::from_secs(5),
        )?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(120))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn run_cal_adj(&mut self) -> Result<(), FlukeError> {
        self.sess_mut()?
            .write("CAL_ADJ; *WAI", Duration::from_secs(5))?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(600))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn run_cal_check(&mut self) -> Result<(), FlukeError> {
        self.sess_mut()?
            .write("CAL_CHK; *WAI", Duration::from_secs(5))?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(600))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn read_cal_shifts(&mut self, check_set: bool) -> Result<String, FlukeError> {
        let cmd = if check_set {
            "CAL_RPT? CHECK"
        } else {
            "CAL_RPT? CAL"
        };
        Ok(self.sess_mut()?.query(cmd, Duration::from_secs(15))?)
    }

    pub fn commit_cal_store(&mut self) -> Result<(), FlukeError> {
        self.unlock_5730a_if_needed()?;
        self.sess_mut()?
            .write("CAL_STORE; *WAI", Duration::from_secs(5))?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(60))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        if let Some(st) = &mut self.live_state {
            st.cal_switch_enabled = Some(true);
        }
        Ok(())
    }

    pub fn begin_range_cal(
        &mut self,
        range_token: &str,
        cal_value: f64,
        unit: &str,
        ext_sense: bool,
    ) -> Result<f64, FlukeError> {
        self.begin_range_cal_with_post(range_token, cal_value, unit, ext_sense, false)
    }

    pub fn begin_range_cal_with_post(
        &mut self,
        range_token: &str,
        cal_value: f64,
        unit: &str,
        ext_sense: bool,
        cur_post_aux: bool,
    ) -> Result<f64, FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        let eff_unit = if unit.is_empty() { "OHM" } else { unit };
        let expected_freq = if range_token.trim().to_ascii_uppercase().starts_with("AC") {
            1000.0
        } else {
            0.0
        };
        self.validate_output_for_mode(eff_unit, cal_value, expected_freq)?;
        // Program and verify `CAL_RNG` in `STBY` first so an out-of-spec setpoint or fault can
        // never close the output relays (`OPER`) into the HP 3458A.
        self.standby()?;

        self.unlock_5730a_if_needed()?;
        let es_cmd = if ext_sense {
            "EXTSENSE ON"
        } else {
            "EXTSENSE OFF"
        };
        self.sess_mut()?.write(es_cmd, t)?;

        if matches!(eff_unit, "A" | "MA" | "UA") {
            let auto_aux = cur_post_aux || cal_value.abs() <= 2.2;
            let cp = if auto_aux {
                "CUR_POST AUX"
            } else {
                "CUR_POST NORMAL"
            };
            self.sess_mut()?.write(cp, t)?;
        }

        let cal_cmd = format!("CAL_RNG {range_token}, {cal_value}{unit}; *WAI");
        self.sess_mut()?.write(&cal_cmd, t_sw)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
        }

        let out_reply = self.sess_mut()?.query("OUT?", t_sw)?;
        let (stored_val, out_unit, freq) =
            parse_out(&out_reply).map_err(|e| FlukeError::Parse(e.to_string()))?;
        self.validate_output_for_mode(&out_unit, stored_val, freq)?;

        if matches!(eff_unit, "A" | "MA" | "UA") {
            let cp_rb = self.sess_mut()?.query("CUR_POST?", t)?;
            let expected_cp = if cur_post_aux || cal_value.abs() <= 2.2 {
                "AUX"
            } else {
                "NORMAL"
            };
            if !cp_rb.trim().eq_ignore_ascii_case(expected_cp) {
                let _ = self.standby();
                return Err(FlukeError::Verification {
                    expected: format!("CUR_POST {expected_cp}"),
                    actual: cp_rb.trim().to_string(),
                });
            }
        }

        self.operate()?;
        self.active_cal_rng_nominal = Some((out_unit.clone(), stored_val, freq));

        if let Some(st) = &mut self.live_state {
            st.operate = true;
            st.active_range = range_token.to_string();
            st.output_value = stored_val;
            st.output_unit = out_unit.clone();
            st.frequency_hz = freq;
            st.ext_sense = ext_sense;
            st.high_voltage_active = out_unit.eq_ignore_ascii_case("V") && stored_val.abs() > 100.0;
            st.updated_at = Utc::now();
        }
        Ok(stored_val)
    }

    pub fn apply_range_cal_adjustment(
        &mut self,
        delta: f64,
        store: bool,
    ) -> Result<(), FlukeError> {
        self.preview_range_cal_trim(delta)?;
        if store {
            self.commit_range_cal_store()?;
        }
        Ok(())
    }

    pub fn preview_range_cal_trim(&mut self, delta: f64) -> Result<f64, FlukeError> {
        let Some((rng_unit, rng_nom, rng_freq)) = self.active_cal_rng_nominal.clone() else {
            let _ = self.standby();
            return Err(FlukeError::Safety(
                "Refused range adjustment: no active CAL_RNG session".to_string(),
            ));
        };
        let mut max_delta = (rng_nom.abs() * 0.005).max(1e-9);
        if rng_unit.eq_ignore_ascii_case("V") && rng_nom.abs() >= 999.0 {
            // At the 1000 V DC top point (`CAL_RNG DC1100V, 1000V`), cap INCR to ±0.5 V (500 ppm)
            // rather than ±5 V (0.5%) so a trim step can never push output to 1005 V.
            max_delta = max_delta.min(0.5);
        }
        if !delta.is_finite()
            || delta.abs() > max_delta
            || delta.abs() > cal5700_transport::MAX_INCR_DELTA_ABS
        {
            let _ = self.standby();
            return Err(FlukeError::Safety(format!(
                "Refused range adjustment delta {delta}: exceeds ±{max_delta:.6e} on active {rng_nom} {rng_unit} range"
            )));
        }

        let projected_val = rng_nom + delta;
        let check_val = if !self.extended_standards_mode
            && rng_unit.eq_ignore_ascii_case("V")
            && rng_freq == 0.0
            && (rng_nom.abs() - 1000.0).abs() <= 0.5
            && projected_val.abs() <= 1000.5
        {
            projected_val.signum() * 1000.0
        } else {
            projected_val
        };
        if let Err(e) = self.validate_output_for_mode(&rng_unit, check_val, rng_freq) {
            let _ = self.standby();
            return Err(FlukeError::Safety(format!(
                "Projected output {projected_val} {rng_unit} @ {rng_freq} Hz exceeds bounds: {e}"
            )));
        }

        if let Err(e) = self
            .sess_mut()?
            .write(&format!("INCR {delta:.8e}"), Duration::from_secs(5))
        {
            let _ = self.standby();
            return Err(FlukeError::Transport(e));
        }
        if let Err(e) = self
            .sess_mut()?
            .write("CAL_RNG NULL; *WAI", Duration::from_secs(10))
        {
            let _ = self.standby();
            return Err(FlukeError::Transport(e));
        }
        let faults = match self.drain_faults() {
            Ok(f) => f,
            Err(e) => {
                let _ = self.standby();
                return Err(e);
            }
        };
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
        }

        let t_sw = self.post_switch_timeout();
        let out_reply = self.sess_mut()?.query("OUT?", t_sw)?;
        let (stored_val, out_unit, freq) =
            parse_out(&out_reply).map_err(|e| FlukeError::Parse(e.to_string()))?;
        self.validate_output_for_mode(&out_unit, stored_val, freq)?;

        Ok(stored_val)
    }

    pub fn commit_range_cal_store(&mut self) -> Result<(), FlukeError> {
        if let Err(e) = self
            .sess_mut()?
            .write("CAL_RNG STORE; *WAI", Duration::from_secs(10))
        {
            let _ = self.standby();
            return Err(FlukeError::Transport(e));
        }
        let faults = match self.drain_faults() {
            Ok(f) => f,
            Err(e) => {
                let _ = self.standby();
                return Err(e);
            }
        };
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
        }
        self.active_cal_rng_nominal = None;
        Ok(())
    }

    pub fn format_range_constants(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        self.unlock_5730a_if_needed()?;
        self.sess_mut()?
            .write("FORMAT RNG; *WAI", Duration::from_secs(60))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn query_live_uncert(&mut self, nominal: f64) -> Result<NormalizedUncert, FlukeError> {
        let t = self.cmd_timeout();
        let uncert = self.sess_mut()?.query("UNCERT?", t)?;
        parse_and_normalize_uncert(&uncert, nominal).map_err(FlukeError::Parse)
    }

    pub fn read_constant_list(
        &mut self,
        keyword: &str,
    ) -> Result<BTreeMap<String, f64>, FlukeError> {
        let list_t = self.io_timeout.max(Duration::from_secs(45));
        let out = self
            .sess_mut()?
            .query(&format!("CAL_CLST? {keyword}"), list_t)?;
        let mut map = BTreeMap::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = if line.contains(',') {
                line.splitn(2, ',').collect()
            } else {
                let p: Vec<&str> = line.split_whitespace().collect();
                if p.len() >= 2 {
                    vec![p[0], p[1]]
                } else {
                    vec![]
                }
            };
            if parts.len() == 2 {
                let name = parts[0].trim().trim_matches('"').to_string();
                let val_str = parts[1].trim().trim_matches('"').trim();
                if !name.is_empty() {
                    if let Ok(val) = val_str.parse::<f64>() {
                        map.insert(name, val);
                    }
                }
            }
        }
        Ok(map)
    }

    pub fn read_setup_list(&mut self) -> Result<BTreeMap<String, String>, FlukeError> {
        let out = self
            .sess_mut()?
            .query("CAL_SLST? CAL", Duration::from_secs(15))?;
        let mut map = BTreeMap::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = if line.contains(',') {
                line.splitn(2, ',').collect()
            } else {
                let p: Vec<&str> = line.split_whitespace().collect();
                if p.len() >= 2 {
                    vec![p[0], p[1]]
                } else {
                    vec![]
                }
            };
            if parts.len() == 2 {
                let name = parts[0].trim().trim_matches('"').to_string();
                let val = parts[1].trim().trim_matches('"').to_string();
                map.insert(name, val);
            }
        }
        Ok(map)
    }
    pub fn query_limits(&mut self) -> Result<(f64, f64, f64, f64), FlukeError> {
        let t = self.cmd_timeout();
        let limit_str = self.sess_mut()?.query("LIMIT?", t)?;
        // Format: +1.1000000E+03,-1.1000000E+03,+2.2000000E+00,-2.2000000E+00
        let parts: Vec<&str> = limit_str.split(',').collect();
        if parts.len() >= 4 {
            let v_max = parts[0].trim().parse::<f64>().unwrap_or(1100.0);
            let v_min = parts[1].trim().parse::<f64>().unwrap_or(-1100.0);
            let a_max = parts[2].trim().parse::<f64>().unwrap_or(2.2);
            let a_min = parts[3].trim().parse::<f64>().unwrap_or(-2.2);
            Ok((v_max, v_min, a_max, a_min))
        } else {
            Err(FlukeError::Parse(format!(
                "LIMIT? returned unexpected format: {limit_str}"
            )))
        }
    }

    pub fn set_voltage_current_limits(
        &mut self,
        v_max: f64,
        v_min: f64,
        a_max: f64,
        a_min: f64,
    ) -> Result<(), FlukeError> {
        if !v_max.is_finite() || !v_min.is_finite() || !a_max.is_finite() || !a_min.is_finite() {
            return Err(FlukeError::Safety(
                "LIMIT arguments must be finite".to_string(),
            ));
        }
        let t = self.cmd_timeout();
        self.sess_mut()?.write(
            &format!(
                "LIMIT {:.8e} V, {:.8e} V, {:.8e} A, {:.8e} A",
                v_max, v_min, a_max, a_min
            ),
            t,
        )?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }
}

impl Drop for Fluke5700Driver {
    fn drop(&mut self) {
        if self.armed_by_session || self.live_state.as_ref().is_some_and(|s| s.operate) {
            let _ = self.standby();
        }
    }
}

/// RAII guard for service-level `WIZARD ELBERETH` constant inspection and restore.
/// Guarantees `WIZARD X` relock on drop even if an error or panic occurs mid-restore.
pub struct WizardSession<'a> {
    driver: &'a mut Fluke5700Driver,
}

impl<'a> WizardSession<'a> {
    pub fn enter(driver: &'a mut Fluke5700Driver) -> Result<Self, FlukeError> {
        driver
            .sess_mut()?
            .write("WIZARD ELBERETH", Duration::from_secs(2))?;
        let faults = driver.drain_faults()?;
        if !faults.is_empty() {
            let _ = driver.sess_mut()?.write("WIZARD X", Duration::from_secs(2));
            return Err(FlukeError::Faults(faults));
        }
        Ok(Self { driver })
    }

    /// Queries `GETCCO <name_or_id>`, parsing the 5 V1.4 sets:
    /// `[RAM, EEPROM, DEFAULT, PREVIOUS, CALCHECK]`.
    /// Handles both real V1.4 single-line `"RAM",val,"EEPROM",val,...` format and multi-line format.
    pub fn get_cco_all_sets(&mut self, name_or_id: &str) -> Result<[f64; 5], FlukeError> {
        let out = self
            .driver
            .sess_mut()?
            .query(&format!("GETCCO {name_or_id}"), Duration::from_secs(3))?;
        let mut sets = [f64::NAN; 5];
        let mut positional_idx = 0usize;
        let mut pending_key: Option<String> = None;

        for raw_tok in out.split([',', '\n', '\r']) {
            let tok = raw_tok.trim();
            if tok.is_empty() {
                continue;
            }
            let unquoted = tok.trim_matches('"').trim();
            if unquoted.is_empty() {
                continue;
            }
            if let Ok(num) = unquoted.parse::<f64>() {
                if let Some(key) = pending_key.take() {
                    match key.as_str() {
                        "RAM" => sets[0] = num,
                        "EEPROM" => sets[1] = num,
                        "DEFAULT" => sets[2] = num,
                        "PREVIOUS" => sets[3] = num,
                        "CALCHECK" => sets[4] = num,
                        _ => {
                            if positional_idx < 5 {
                                sets[positional_idx] = num;
                                positional_idx += 1;
                            }
                        }
                    }
                } else if positional_idx < 5 {
                    sets[positional_idx] = num;
                    positional_idx += 1;
                }
            } else {
                pending_key = Some(unquoted.to_ascii_uppercase());
            }
        }

        if sets.iter().all(|v| v.is_finite()) {
            Ok(sets)
        } else {
            Err(FlukeError::Parse(format!(
                "GETCCO {name_or_id} did not return all 5 sets: {out:?}"
            )))
        }
    }

    /// Writes a single constant into `RAM` + active `EEPROM` bank via V1.4 comma-separated
    /// `SETCCO <name>, <val>` and immediately verifies Set 2 (`EEPROM`) readback via `GETCCO`.
    pub fn set_cco_verified(&mut self, name: &str, value: f64) -> Result<f64, FlukeError> {
        let name = name.trim();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(FlukeError::Safety(format!("Invalid CCO name: `{name}`")));
        }
        if !value.is_finite() {
            return Err(FlukeError::Safety("CCO value must be finite".to_string()));
        }
        self.driver.sess_mut()?.write(
            &format!("SETCCO {name}, {value:.12e}"),
            Duration::from_secs(3),
        )?;
        let faults = self.driver.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }

        let sets = self.get_cco_all_sets(name)?;
        let eeprom_rb = sets[1];
        let rel_err = if value.abs() > 0.0 {
            (eeprom_rb - value).abs() / value.abs()
        } else {
            0.0
        };
        let abs_err = (eeprom_rb - value).abs();

        if rel_err > 1e-7 && abs_err > 1e-14 {
            Err(FlukeError::Verification {
                expected: format!("{value:.12e}"),
                actual: format!("{eeprom_rb:.12e}"),
            })
        } else {
            Ok(eeprom_rb)
        }
    }

    pub fn relock_verified(self) -> Result<(), FlukeError> {
        let s = self;
        s.driver
            .sess_mut()?
            .write("WIZARD X", Duration::from_secs(2))?;
        let faults = s.driver.drain_faults()?;
        // Prevent Drop from writing WIZARD X again, though it doesn't hurt.
        // But we want to fail explicitly.
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }
}

impl<'a> Drop for WizardSession<'a> {
    fn drop(&mut self) {
        if let Ok(s) = self.driver.sess_mut() {
            let _ = s.write("WIZARD X", Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cal5700_transport::{EndpointConfig, WriteGateMode};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct SharedLog {
        cmds: Arc<Mutex<Vec<String>>>,
        replies: Arc<Mutex<VecDeque<String>>>,
        stb: u8,
    }

    struct MockSession {
        ep: EndpointConfig,
        log: SharedLog,
    }

    impl MockSession {
        fn new(replies: Vec<&str>) -> (Self, Arc<Mutex<Vec<String>>>) {
            let cmds = Arc::new(Mutex::new(Vec::new()));
            let q = Arc::new(Mutex::new(replies.into_iter().map(String::from).collect()));
            (
                Self {
                    ep: EndpointConfig::default_calibrator_visa(),
                    log: SharedLog {
                        cmds: cmds.clone(),
                        replies: q,
                        stb: 0,
                    },
                },
                cmds,
            )
        }
    }

    impl GpibSession for MockSession {
        fn target_name(&self) -> &str {
            "mock5720a"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.ep
        }
        fn gate_mode(&self) -> WriteGateMode {
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_100v: true,
                allow_wizard_cco: true,
            }
        }
        fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn write(&mut self, cmd: &str, _t: Duration) -> Result<(), TransportError> {
            self.log.cmds.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
            Ok(self
                .log
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_default())
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(self.log.stb)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn program_100mohm_forces_extsense_off_before_out() {
        let (mock, cmds) = MockSession::new(vec![
            "0",                    // ISR? inside standby()
            "0",                    // FAULT?
            "+1.0000120E+08,OHM,0", // OUT?
            "OHM100M",              // RANGE?
            "6144",                 // ISR? (4096 | 2048, extsense = 0, stby)
        ]);
        let mut drv = Fluke5700Driver::new(Box::new(mock));
        let st = drv
            .program_and_verify_output(CalFunction::Resistance4W, 100e6, 0.0, true, false, false)
            .unwrap();
        assert!(!st.ext_sense);
        assert_eq!(st.active_range, "OHM100M");

        let log = cmds.lock().unwrap().clone();
        let es_idx = log.iter().position(|c| c == "EXTSENSE OFF").unwrap();
        let out_idx = log.iter().position(|c| c.starts_with("OUT ")).unwrap();
        assert!(es_idx < out_idx, "EXTSENSE OFF must precede OUT 100 MOHM");
    }

    #[test]
    fn wizard_session_parses_multiline_getcco_and_relocks_on_drop() {
        let cco_reply = concat!(
            "\"RAM\",+1.0000150E+00\n",
            "\"EEPROM\",+1.0000150E+00\n",
            "\"DEFAULT\",+1.0000000E+00\n",
            "\"PREVIOUS\",+1.0000000E+00\n",
            "\"CALCHECK\",+1.0000000E+00\n"
        );
        let (mock, cmds) = MockSession::new(vec![
            "0",       // FAULT? on WIZARD ELBERETH
            "0",       // FAULT? on SETCCO
            cco_reply, // GETCCO TW1
        ]);
        let mut drv = Fluke5700Driver::new(Box::new(mock));
        {
            let mut wiz = WizardSession::enter(&mut drv).unwrap();
            let rb = wiz.set_cco_verified("TW1", 1.000015).unwrap();
            assert!((rb - 1.000015).abs() < 1e-12);
        }
        let log = cmds.lock().unwrap().clone();
        assert_eq!(log.first().unwrap(), "WIZARD ELBERETH");
        assert_eq!(log.last().unwrap(), "WIZARD X");
    }

    #[test]
    fn driver_blocks_unsafe_3458a_voltages_and_aborts_oper_on_unsafe_readback() {
        // 1. Direct requests exceeding 3458A DCV (1000 V) or ACV (700 V RMS / 1000 V pk) are refused before bus I/O
        let (mock, cmds) = MockSession::new(vec![]);
        let mut drv = Fluke5700Driver::new(Box::new(mock));
        assert!(drv
            .program_and_verify_output(CalFunction::AcVolts, 750.0, 1000.0, false, false, false)
            .is_err());
        assert!(drv
            .program_and_verify_output(CalFunction::DcVolts, 1050.0, 0.0, false, false, false)
            .is_err());
        assert!(drv.begin_range_cal("AC1100V", 750.0, "V", false).is_err());
        assert!(
            cmds.lock().unwrap().iter().all(|c| c == "STBY"),
            "Only STBY may be sent when rejecting unsafe setpoints"
        );

        // 2. If hardware OUT? readback before OPER reports an unsafe AC HV output (1000 V @ 1 kHz),
        //    operate() must refuse to send OPER, command STBY, and return an error.
        let (mock_ro, cmds_ro) = MockSession::new(vec![
            "+1.0000000E+03,V,1000", // OUT? readback inside operate() -> unsafe 1414 V pk!
            "0",                     // FAULT? inside standby()
        ]);
        let mut drv_ro = Fluke5700Driver::new(Box::new(mock_ro));
        assert!(drv_ro.operate().is_err());
        let sent = cmds_ro.lock().unwrap().clone();
        assert!(
            !sent.iter().any(|c| c.contains("OPER")),
            "OPER must never be sent when OUT? readback exceeds 3458A specs: {sent:?}"
        );
        assert!(
            sent.iter().any(|c| c == "STBY"),
            "Driver must force STBY on unsafe OUT? readback: {sent:?}"
        );
    }
}
