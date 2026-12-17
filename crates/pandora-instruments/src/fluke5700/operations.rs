//! Fluke 5700A / 5720A / 5730A output programming, operate and limit operations.

use super::{CurrentPostSelection, Fluke5700Driver, FlukeError};
use crate::units::{format_out, parse_out, IsrState};
use crate::{CalFunction, CalibratorLiveState, CalibratorModel};
use chrono::Utc;

impl Fluke5700Driver {
    /// Sets `EXTGUARD ON` or `EXTGUARD OFF` on the calibrator and verifies no faults are queued.
    pub fn set_ext_guard(&mut self, enabled: bool) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let cmd = if enabled {
            "EXTGUARD ON"
        } else {
            "EXTGUARD OFF"
        };
        self.sess_mut()?.write(cmd, t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        if let Some(st) = &mut self.live_state {
            st.ext_guard = enabled;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    /// Selects the active current output terminal (`CUR_POST NORMAL`, `CUR_POST AUX`, or `CUR_POST IB5725`)
    /// and confirms terminal readback via `CUR_POST?` before energized tests.
    pub fn set_current_post(&mut self, post: CurrentPostSelection) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        self.sess_mut()?.write(post.scpi_cmd(), t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        let rb = self.sess_mut()?.query("CUR_POST?", t)?;
        let rb_clean = rb.trim().trim_matches('"');
        let expected = post.expected_readback();
        let matches_expected = rb_clean.eq_ignore_ascii_case(expected)
            || (post == CurrentPostSelection::Boost5725A && rb_clean.eq_ignore_ascii_case("BOOST"));
        if !matches_expected {
            return Err(FlukeError::Verification {
                expected: expected.to_string(),
                actual: rb_clean.to_string(),
            });
        }
        if let Some(st) = &mut self.live_state {
            st.cur_post = rb_clean.to_ascii_uppercase();
            st.updated_at = Utc::now();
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
        let post = if cur_post_aux {
            CurrentPostSelection::Aux
        } else {
            CurrentPostSelection::Normal
        };
        self.program_and_verify_output_with_options(
            func, value, freq_hz, ext_sense, None, post, range_lock,
        )
    }

    /// Extended output programmer supporting explicit `EXTGUARD` (`Some(true/false)`) and
    /// [`CurrentPostSelection`] (`NORMAL` / `AUX` / `BOOST`).
    #[allow(clippy::too_many_arguments)]
    pub fn program_and_verify_output_with_options(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        ext_guard: Option<bool>,
        cur_post: CurrentPostSelection,
        range_lock: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();

        let unit = match func {
            CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc => "V",
            CalFunction::DcCurrent | CalFunction::AcCurrent => "A",
            CalFunction::Resistance2W | CalFunction::Resistance4W => "OHM",
        };
        let is_res = matches!(func, CalFunction::Resistance2W | CalFunction::Resistance4W);
        let is_ac = matches!(
            func,
            CalFunction::AcVolts | CalFunction::AcCurrent | CalFunction::WidebandAc
        );
        if is_ac && (!freq_hz.is_finite() || freq_hz <= 0.0) {
            return Err(FlukeError::Safety(format!(
                "AC/Wideband function {func:?} requires frequency > 0 Hz (got {freq_hz} Hz)"
            )));
        }
        if !is_ac && freq_hz != 0.0 {
            return Err(FlukeError::Safety(format!(
                "DC/Resistance function {func:?} requires frequency == 0 Hz (got {freq_hz} Hz)"
            )));
        }
        self.validate_output_for_mode(unit, value, freq_hz)?;
        self.standby()?;

        if !is_ac {
            self.sess_mut()?.write("RANGELCK OFF; *WAI", t)?;
        }

        // Always clear `RCOMP OFF` and `EXTSENSE OFF` BEFORE changing function/range so stepping
        // from a `<= 19 kOhm` 2W-compensated range into `>= 100 kOhm` never triggers Fault 836
        // (`Can't Use 2 Wire Comp On Selected Range`), and stepping from a 4W range into `100 MOhm`
        // or `DC220MV` never triggers Fault 835 (`Can't Use Ext Sense On Selected Range`),
        // then assert `EXTSENSE ON` AFTER `OUT` once the target range is active (`#4673`).
        self.sess_mut()?.write("RCOMP OFF; *WAI", t)?;
        self.sess_mut()?.write("EXTSENSE OFF; *WAI", t)?;

        let out_cmd = format_out(value, unit, freq_hz);
        if matches!(func, CalFunction::WidebandAc) {
            self.sess_mut()?.write("WIDEBAND ON; *WAI", t_sw)?;
        }
        self.sess_mut()?.write(&format!("{out_cmd}; *WAI"), t_sw)?;

        let read_range = self.sess_mut()?.query("RANGE?", t_sw)?.trim().to_string();
        let r_upper = read_range.to_ascii_uppercase();

        if matches!(func, CalFunction::DcCurrent | CalFunction::AcCurrent) {
            self.sess_mut()?
                .write(&format!("{}; *WAI", cur_post.scpi_cmd()), t)?;
        }

        let is_unsupported_es = r_upper.starts_with("DC220MV")
            || r_upper.starts_with("AC2_2MV")
            || r_upper.starts_with("AC22MV")
            || r_upper.starts_with("WB")
            || (r_upper.starts_with("OHM") && value >= 50e6);
        let effective_ext_sense = if is_unsupported_es { false } else { ext_sense };

        if effective_ext_sense {
            self.sess_mut()?.write("EXTSENSE ON; *WAI", t)?;
        }

        if let Some(eg) = ext_guard {
            let eg_cmd = if eg {
                "EXTGUARD ON; *WAI"
            } else {
                "EXTGUARD OFF; *WAI"
            };
            self.sess_mut()?.write(eg_cmd, t)?;
        }

        if range_lock && !is_ac {
            self.sess_mut()?.write("RANGELCK ON; *WAI", t)?;
        }

        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        if let Some(st) = &mut self.live_state {
            st.last_fault = None;
        }

        let read_out = self.sess_mut()?.query("OUT?", t_sw)?;
        let read_range = self.sess_mut()?.query("RANGE?", t_sw)?.trim().to_string();
        let isr_val: u16 = self
            .sess_mut()?
            .query("ISR?", t_sw)?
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
        // Fluke 57xx quantizes programmed AC frequency to 4 significant digits
        // (1 Hz in 1..10 kHz, 10 Hz in 10..100 kHz, 100 Hz in 100 kHz..1.2 MHz,
        // 1 kHz in 1..10 MHz, 10 kHz in 10..30 MHz). Match hardware quantization
        // so valid rounded readbacks (e.g. 615848 Hz -> 615800 Hz) succeed while
        // genuinely wrong frequencies still fail verification.
        let freq_tol = if freq_hz.abs() > 0.0 {
            let dec = 10f64.powf(freq_hz.abs().log10().floor() - 3.0);
            (dec * 1.05).max(0.5)
        } else {
            0.05
        };
        if (rb_freq - freq_hz).abs() > freq_tol {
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

        let live_uncert_ppm = if rb_val.abs() > 0.0 {
            self.query_live_uncert(rb_val).ok().map(|u| u.ppm)
        } else {
            None
        };

        let updated = match &mut self.live_state {
            Some(st) => {
                st.updated_at = Utc::now();
                st.state_certainty = crate::HardwareStateCertainty::Verified;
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
                st.cur_post = cur_post.label().to_string();
                st.live_uncert_ppm = live_uncert_ppm;
                st.clone()
            }
            None => {
                let st = CalibratorLiveState {
                    updated_at: Utc::now(),
                    cur_post: cur_post.label().to_string(),
                    live_uncert_ppm,
                    state_certainty: crate::HardwareStateCertainty::Verified,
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
        // Fluke 5700A/5720A/5730A Operators Manual p. 6-34:
        // `LIMIT?` returns 4 parameters (vmax,vmin,amax,amin), whereas `LIMIT` accepts ONLY 2
        // parameters of the same unit per command (`LIMIT <pos> V, <neg> V` and `LIMIT <pos> A, <neg> A`).
        self.sess_mut()?
            .write(&format!("LIMIT {:.8e} V, {:.8e} V", v_max, v_min), t)?;
        let faults_v = self.drain_faults()?;
        if !faults_v.is_empty() {
            return Err(FlukeError::Faults(faults_v));
        }
        self.sess_mut()?
            .write(&format!("LIMIT {:.8e} A, {:.8e} A", a_max, a_min), t)?;
        let faults_a = self.drain_faults()?;
        if !faults_a.is_empty() {
            return Err(FlukeError::Faults(faults_a));
        }
        if let Some(st) = &mut self.live_state {
            st.last_fault = None;
        }
        Ok(())
    }
}
