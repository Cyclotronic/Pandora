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
}

impl Fluke5700Driver {
    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session: Some(session),
            live_state: None,
            armed_by_session: false,
        }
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
        let _ = self.sess_mut()?.write("STBY", Duration::from_secs(3));
        self.armed_by_session = false;
        self.sess_mut()?.go_local()?;
        Ok(())
    }

    pub fn identify(&mut self) -> Result<CalibratorLiveState, FlukeError> {
        let idn_str = self.sess_mut()?.query("*IDN?", Duration::from_secs(3))?;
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
        let opt_str = self.sess_mut()?.query("*OPT?", Duration::from_secs(3))?;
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
        let t = Duration::from_secs(5);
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

    /// Programs output safely in `STBY`, enforcing V1.4 ROM invariants:
    /// - Explicitly disables `EXTSENSE` before `>= 50 MOhm` (`100 MOHM`) so fault `835` never leaves a stale output armed.
    /// - Always includes `, 0 HZ` on DC voltage/current so prior AC frequencies do not carry over.
    /// - Drains `FAULT?` and reads back `OUT?`, `RANGE?`, and `ISR?` before allowing `operate()`.
    pub fn program_and_verify_output(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        cur_post_aux: bool,
        range_lock: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        let t = Duration::from_secs(2);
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

        let unit = match func {
            CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc => "V",
            CalFunction::DcCurrent | CalFunction::AcCurrent => "A",
            CalFunction::Resistance2W | CalFunction::Resistance4W => "OHM",
        };
        let out_cmd = format_out(value, unit, freq_hz);
        self.sess_mut()?.write(&out_cmd, t)?;

        if range_lock {
            self.sess_mut()?.write("RANGELCK ON", t)?;
        }

        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }

        let read_out = self.sess_mut()?.query("OUT?", t)?;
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
        if !rb_unit.eq_ignore_ascii_case(unit) {
            return Err(FlukeError::Verification {
                expected: format!("{value} {unit}"),
                actual: read_out.trim().to_string(),
            });
        }
        // On resistance, OUT? returns the characterized standard value (within ~0.2% of nominal);
        // on V/A, OUT? matches programmed setpoint tightly.
        let tol = if is_res { 0.01 } else { 1e-5 };
        if value.abs() > 0.0 && ((rb_val - value).abs() / value.abs()) > tol {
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

    /// Non-destructive check of V1.4 `*STB?` bit 3 (`0x08`) indicating one or more queued faults
    /// without popping `FAULT?`.
    pub fn has_pending_fault(&mut self) -> Result<bool, FlukeError> {
        if let Ok(stb) = self.sess_mut()?.read_stb() {
            if (stb & 0x08) != 0 {
                return Ok(true);
            }
        }
        let stb_str = self.sess_mut()?.query("*STB?", Duration::from_secs(2))?;
        let stb_val = stb_str.trim().parse::<u8>().unwrap_or(0);
        Ok((stb_val & 0x08) != 0)
    }

    /// Drains the 5700/5720/5730A fault queue (`*STB?` bit 3 `0x08` + `FAULT?` LIFO pop until `0`).
    pub fn drain_faults(&mut self) -> Result<Vec<(u16, String)>, FlukeError> {
        let mut faults = Vec::new();
        for pass in 0..32 {
            let stb = self.sess_mut()?.read_stb().unwrap_or(0);
            // After at least one `FAULT?` check, if serial poll reports bit 3 (`0x08`) clear, stop early.
            if pass > 0 && (stb & 0x08) == 0 && faults.is_empty() {
                break;
            }
            let code_str = self.sess_mut()?.query("FAULT?", Duration::from_secs(2))?;
            let Ok(code) = code_str.trim().parse::<u16>() else {
                break;
            };
            if code == 0 {
                break;
            }
            let explanation = self
                .sess_mut()?
                .query(&format!("EXPLAIN? {code}"), Duration::from_secs(2))?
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
        self.sess_mut()?.write("STBY", Duration::from_secs(2))?;
        self.armed_by_session = false;
        if let Some(st) = &mut self.live_state {
            st.operate = false;
            st.high_voltage_active = false;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn operate(&mut self) -> Result<(), FlukeError> {
        self.armed_by_session = true;
        self.sess_mut()?
            .write("OPER; *WAI", Duration::from_secs(5))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        let isr_val: u16 = self
            .sess_mut()?
            .query("ISR?", Duration::from_secs(2))?
            .trim()
            .parse()
            .unwrap_or(0);
        let isr = IsrState::parse(isr_val);
        if !isr.operate {
            return Err(FlukeError::Verification {
                expected: "OPER (ISR bit 0 = 1)".to_string(),
                actual: format!("STBY (ISR={isr_val})"),
            });
        }
        if let Some(st) = &mut self.live_state {
            st.operate = true;
            st.high_voltage_active =
                st.output_unit.eq_ignore_ascii_case("V") && st.output_value.abs() > 100.0;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn unlock_5730a_if_needed(&mut self) -> Result<(), FlukeError> {
        if self
            .live_state
            .as_ref()
            .is_some_and(|st| st.model == CalibratorModel::Fluke5730A)
        {
            self.sess_mut()?
                .write("CAL_SECURE OFF, \"5730\"", Duration::from_secs(2))?;
        }
        Ok(())
    }

    pub fn set_cal_temp(&mut self, temp_c: f64) -> Result<(), FlukeError> {
        self.sess_mut()?
            .write(&format!("CAL_TEMP {temp_c:.2}"), Duration::from_secs(2))?;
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
        self.unlock_5730a_if_needed()?;
        if unit.is_empty() && !ext_sense {
            self.sess_mut()?
                .write("EXTSENSE OFF", Duration::from_secs(2))?;
        }
        let cal_cmd = format!("CAL_RNG {range_token}, {cal_value}{unit}; OPER; *WAI");
        self.armed_by_session = true;
        self.sess_mut()?.write(&cal_cmd, Duration::from_secs(10))?;
        if ext_sense {
            self.sess_mut()?
                .write("EXTSENSE ON", Duration::from_secs(2))?;
        }
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        let out_reply = self.sess_mut()?.query("OUT?", Duration::from_secs(2))?;
        let (stored_val, out_unit, freq) =
            parse_out(&out_reply).unwrap_or((cal_value, unit.to_string(), 0.0));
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
        self.sess_mut()?
            .write(&format!("INCR {delta:.8e}"), Duration::from_secs(5))?;
        self.sess_mut()?
            .write("CAL_RNG NULL; *WAI", Duration::from_secs(10))?;
        if store {
            self.sess_mut()?
                .write("CAL_RNG STORE; *WAI", Duration::from_secs(10))?;
        }
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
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
        let uncert = self.sess_mut()?.query("UNCERT?", Duration::from_secs(2))?;
        parse_and_normalize_uncert(&uncert, nominal).map_err(FlukeError::Parse)
    }

    pub fn read_constant_list(
        &mut self,
        keyword: &str,
    ) -> Result<BTreeMap<String, f64>, FlukeError> {
        let out = self
            .sess_mut()?
            .query(&format!("CAL_CLST? {keyword}"), Duration::from_secs(30))?;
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
}
