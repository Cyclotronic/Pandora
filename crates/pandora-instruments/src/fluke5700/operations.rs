//! Fluke 5700A / 5720A / 5730A output programming, operate and limit operations.

use super::{CurrentPostSelection, Fluke5700Driver, FlukeError};
use crate::units::{format_out, parse_out, IsrState};
use crate::{CalFunction, CalibratorLiveState, CalibratorModel};
use chrono::Utc;

impl Fluke5700Driver {
    /// Post-programming settle delay (50 ms on real hardware endpoints; skipped in simulation
    /// so unit tests remain fast) to prevent `FAULT?` / `RANGE?` / `ISR?` queries immediately
    /// following `OUT ...; *WAI` or `OPER; *WAI` from racing calibrator relay settling.
    fn post_program_settle_delay(&mut self) {
        if !self.is_simulated_endpoint() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn normalize_range_token(tok: &str) -> String {
        tok.trim().to_ascii_uppercase().replace(['_', '.', ' '], "")
    }

    fn expected_ac_range_token(func: CalFunction, abs_val: f64) -> Option<&'static str> {
        match func {
            CalFunction::WidebandAc => Some(if abs_val <= 0.0011 * 1.001 {
                "WB11MV" // normalized WB1.1MV -> WB11MV; distinguish via exact prefix check below
            } else if abs_val <= 0.0033 * 1.001 {
                "WB33MV"
            } else if abs_val <= 0.011 * 1.001 {
                "WB11MV"
            } else if abs_val <= 0.033 * 1.001 {
                "WB33MV"
            } else if abs_val <= 0.11 * 1.001 {
                "WB110MV"
            } else if abs_val <= 0.33 * 1.001 {
                "WB330MV"
            } else if abs_val <= 1.1 * 1.001 {
                "WB11V"
            } else {
                "WB35V"
            }),
            CalFunction::AcVolts => Some(if abs_val <= 0.0022 * 1.001 {
                "AC2_2MV"
            } else if abs_val <= 0.022 * 1.001 {
                "AC22MV"
            } else if abs_val <= 0.22 * 1.001 {
                "AC220MV"
            } else if abs_val <= 2.2 * 1.001 {
                "AC2_2V"
            } else if abs_val <= 22.0 * 1.001 {
                "AC22V"
            } else if abs_val <= 220.0 * 1.001 {
                "AC220V"
            } else {
                "AC1100V"
            }),
            CalFunction::AcCurrent => Some(if abs_val <= 0.00022 * 1.001 {
                "AC220UA"
            } else if abs_val <= 0.0022 * 1.001 {
                "AC2_2MA"
            } else if abs_val <= 0.022 * 1.001 {
                "AC22MA"
            } else if abs_val <= 0.22 * 1.001 {
                "AC220MA"
            } else {
                "AC2_2A"
            }),
            _ => None,
        }
    }

    fn is_same_ac_range(&self, func: CalFunction, value: f64, ext_sense: bool) -> bool {
        let Some(st) = &self.live_state else {
            return false;
        };
        if !st.operate || st.function != Some(func) || st.ext_sense != ext_sense {
            return false;
        }
        if matches!(func, CalFunction::WidebandAc) {
            let cur = st.active_range.trim().to_ascii_uppercase();
            let expected = if value.abs() <= 0.0011 * 1.001 {
                "WB1.1MV"
            } else if value.abs() <= 0.0033 * 1.001 {
                "WB3.3MV"
            } else if value.abs() <= 0.011 * 1.001 {
                "WB11MV"
            } else if value.abs() <= 0.033 * 1.001 {
                "WB33MV"
            } else if value.abs() <= 0.11 * 1.001 {
                "WB110MV"
            } else if value.abs() <= 0.33 * 1.001 {
                "WB330MV"
            } else if value.abs() <= 1.1 * 1.001 {
                "WB1.1V"
            } else {
                "WB3.5V"
            };
            return cur == expected || cur == expected.replace('.', "_");
        }
        let Some(exp) = Self::expected_ac_range_token(func, value.abs()) else {
            return false;
        };
        Self::normalize_range_token(&st.active_range) == Self::normalize_range_token(exp)
    }

    /// Reprograms amplitude/frequency live in `OPER` without dropping to `STBY` when the
    /// calibrator is already operating on the exact same range and sense state.
    /// When the range or sense changes or output is not yet live, performs the normal `STBY` -> program -> `OPER` sequence.
    pub fn program_and_verify_output_live_if_same_range(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        cur_post_aux: bool,
        range_lock: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        self.program_and_verify_output_live_impl(
            func,
            value,
            freq_hz,
            ext_sense,
            cur_post_aux,
            range_lock,
            false,
        )
    }

    /// Reprograms ACV/ACI live in `OPER` without dropping to `STBY` when already operating in the
    /// same AC function and sense state (used when `1 mV @ 1 kHz` keep-alive is active so stepping
    /// back up from `0.001 V` never issues `STBY`).
    pub fn program_and_verify_output_live_keep_alive(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        cur_post_aux: bool,
        range_lock: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        self.program_and_verify_output_live_impl(
            func,
            value,
            freq_hz,
            ext_sense,
            cur_post_aux,
            range_lock,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn program_and_verify_output_live_impl(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        cur_post_aux: bool,
        range_lock: bool,
        allow_same_ac_func_step: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        let can_stay_live = if allow_same_ac_func_step {
            self.live_state.as_ref().is_some_and(|st| {
                st.operate
                    && st.function == Some(func)
                    && st.ext_sense == ext_sense
                    && matches!(func, CalFunction::AcVolts | CalFunction::AcCurrent)
            })
        } else {
            self.is_same_ac_range(func, value, ext_sense)
        };
        if !can_stay_live {
            let st = self.program_and_verify_output(
                func,
                value,
                freq_hz,
                ext_sense,
                cur_post_aux,
                range_lock,
            )?;
            self.operate()?;
            return Ok(self.live_state.clone().unwrap_or(st));
        }

        let t_sw = self.post_switch_timeout();
        let unit = match func {
            CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc => "V",
            CalFunction::DcCurrent | CalFunction::AcCurrent => "A",
            CalFunction::Resistance2W | CalFunction::Resistance4W => "OHM",
        };
        self.validate_output_for_mode(unit, value, freq_hz)?;
        let out_cmd = format_out(value, unit, freq_hz);
        self.sess_mut()?.write(&format!("{out_cmd}; *WAI"), t_sw)?;
        self.post_program_settle_delay();

        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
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
        if !isr.operate {
            // Calibrator dropped to STBY (e.g. hardware range boundary); re-arm cleanly
            let st = self.program_and_verify_output(
                func,
                value,
                freq_hz,
                ext_sense,
                cur_post_aux,
                range_lock,
            )?;
            self.operate()?;
            return Ok(self.live_state.clone().unwrap_or(st));
        }

        let (rb_val, rb_unit, rb_freq) =
            parse_out(&read_out).map_err(|e| FlukeError::Parse(e.to_string()))?;
        self.validate_output_for_mode(&rb_unit, rb_val, rb_freq)?;
        let live_uncert_ppm = if rb_val.abs() > 0.0 {
            self.query_live_uncert(rb_val).ok().map(|u| u.ppm)
        } else {
            None
        };
        if let Some(st) = &mut self.live_state {
            st.updated_at = Utc::now();
            st.state_certainty = crate::HardwareStateCertainty::Verified;
            st.operate = true;
            st.output_value = rb_val;
            st.output_unit = rb_unit;
            st.frequency_hz = rb_freq;
            st.active_range = read_range;
            st.live_uncert_ppm = live_uncert_ppm;
            return Ok(st.clone());
        }
        let st = self.program_and_verify_output(
            func,
            value,
            freq_hz,
            ext_sense,
            cur_post_aux,
            range_lock,
        )?;
        self.operate()?;
        Ok(self.live_state.clone().unwrap_or(st))
    }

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

    /// Programs output safely in `STBY`, enforcing documented Series II invariants:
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

        // Clear `RCOMP OFF` (only when currently on a `<= 19 kOhm` resistance range where
        // the manual defines `RCOMP`) and `EXTSENSE OFF` BEFORE changing function/range so
        // stepping out of `<= 19 kOhm` 2W-compensated resistance or 4W ranges never triggers
        // Fault 836/835, then assert `EXTSENSE ON` AFTER `OUT` once the target range is active.
        let prev_range = self
            .disable_rcomp_if_applicable(t)?
            .map(|r| Self::normalize_range_token(&r))
            .filter(|s| !s.is_empty());
        self.sess_mut()?.write("EXTSENSE OFF; *WAI", t)?;

        let out_cmd = format_out(value, unit, freq_hz);
        if matches!(func, CalFunction::WidebandAc) {
            self.sess_mut()?.write("WBAND ON; *WAI", t_sw)?;
            self.post_program_settle_delay();
            let wb_faults = self.drain_faults()?;
            if !wb_faults.is_empty() {
                return Err(FlukeError::Faults(wb_faults));
            }
        }
        self.sess_mut()?.write(&format!("{out_cmd}; *WAI"), t_sw)?;
        self.post_program_settle_delay();

        let read_range = self.sess_mut()?.query("RANGE?", t_sw)?.trim().to_string();
        let norm_new_range = Self::normalize_range_token(&read_range);
        if prev_range.as_deref() != Some(norm_new_range.as_str()) {
            self.pending_range_switch_delay = true;
        }
        let r_upper = read_range.to_ascii_uppercase();

        if matches!(func, CalFunction::DcCurrent | CalFunction::AcCurrent) {
            self.sess_mut()?
                .write(&format!("{}; *WAI", cur_post.scpi_cmd()), t)?;
            self.post_program_settle_delay();
        }

        let is_unsupported_es = r_upper.starts_with("DC220MV")
            || r_upper.starts_with("AC2_2MV")
            || r_upper.starts_with("AC22MV")
            || r_upper.starts_with("WB")
            || (r_upper.starts_with("OHM") && value >= 50e6);
        let effective_ext_sense = if is_unsupported_es { false } else { ext_sense };

        if effective_ext_sense {
            self.sess_mut()?.write("EXTSENSE ON; *WAI", t)?;
            self.post_program_settle_delay();
        }

        if let Some(eg) = ext_guard {
            let eg_cmd = if eg {
                "EXTGUARD ON; *WAI"
            } else {
                "EXTGUARD OFF; *WAI"
            };
            self.sess_mut()?.write(eg_cmd, t)?;
            self.post_program_settle_delay();
        }

        if range_lock && !is_ac {
            self.sess_mut()?.write("RANGELCK ON; *WAI", t)?;
            self.post_program_settle_delay();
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
        // On resistance, OUT? returns the actual characterized internal standard value stored in
        // NVRAM (low-ohm fixed resistors like 1 OHM / 1.9 OHM routinely sit >1% from nominal), so
        // skip the relative amplitude tolerance check and accept the finite OHM readback directly
        // as the reference value. On V/A, OUT? must match the programmed setpoint tightly.
        if is_res {
            if !rb_val.is_finite() {
                return Err(FlukeError::Verification {
                    expected: format!("{value} {unit}"),
                    actual: format!("{rb_val} {rb_unit}"),
                });
            }
        } else if value.abs() == 0.0 {
            let abs_tol = if unit.eq_ignore_ascii_case("V") {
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
        } else if ((rb_val - value).abs() / value.abs()) > 1e-5 {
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

        if std::mem::take(&mut self.pending_range_switch_delay) && !self.is_simulated_endpoint() {
            std::thread::sleep(super::POST_RANGE_SWITCH_PRE_OPERATE_DELAY);
        }

        self.armed_by_session = true;
        self.sess_mut()?.write("OPER; *WAI", t_sw)?;
        self.post_program_settle_delay();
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
