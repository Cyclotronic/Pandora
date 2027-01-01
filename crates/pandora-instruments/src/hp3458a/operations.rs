//! HP / Agilent / Keysight 3458A measurement configuration, readings, display and datalogger operations.

use super::{covering_3458a_range, format_3458a_range_label, Hp3458ADriver, MeterError};
use crate::{CalFunction, Meter3458ALiveState, MeterOcompMode};
use chrono::Utc;
use pandora_transport::EndpointConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

/// Result of a short-term DCV noise, Allan deviation, and `U180` NPLC aperture-ratio probe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DcvStabilityProbe {
    pub range_v: f64,
    pub primary_nplc: f64,
    pub sample_count: usize,
    pub mean_v: f64,
    pub rms_noise_v: f64,
    pub rms_noise_ppm: f64,
    pub pp_noise_ppm: f64,
    pub allan_dev_ppm: f64,
    /// `allan_dev_ppm` is the two-sample (`tau = 1 reading`) first-difference Allan deviation.
    /// `nplc1_vs_100_offset_ppm` is a sequential 1-vs-100 NPLC difference that includes source drift unless measured on an independent reference.
    pub nplc1_vs_100_offset_ppm: Option<f64>,
    pub hardware_errors: Vec<(i32, String)>,
}

impl Hp3458ADriver {
    /// Queries the live hardware configuration of the HP 3458A (`FUNC?`, `NPLC?`, `OCOMP?`,
    /// `TEMP?`, and `CAL? 175` last ACAL DCV temperature) in `ReadOnly` mode and marks
    /// `live_state.state_certainty = Verified` once `FUNC?` and `NPLC?` confirm communication.
    pub fn snapshot_live_state(&mut self) -> Result<&Meter3458ALiveState, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(15));

        let raw_func = self.session.query("FUNC?", t)?;
        let cleaned_func = raw_func
            .trim()
            .strip_prefix("FUNC ")
            .or_else(|| raw_func.trim().strip_prefix("FUNC"))
            .unwrap_or(raw_func.trim())
            .trim();
        if let Some((f_part, r_part)) = cleaned_func.split_once(',') {
            let mode = match f_part.trim().to_ascii_uppercase().as_str() {
                "1" | "DCV" => Some("DCV"),
                "2" | "ACV" => Some("ACV"),
                "3" | "ACDCV" => Some("ACDCV"),
                "4" | "OHM" => Some("OHM"),
                "5" | "OHMF" => Some("OHMF"),
                "6" | "DCI" => Some("DCI"),
                "7" | "ACI" => Some("ACI"),
                "8" | "ACDCI" => Some("ACDCI"),
                _ => None,
            };
            if let Some(m) = mode {
                self.live_state.active_function = m.to_string();
            }
            if let Ok(rng) = r_part.trim().parse::<f64>() {
                if rng.is_finite() && rng > 0.0 {
                    self.live_state.meter_range = rng;
                }
            }
        }

        let raw_nplc = self.session.query("NPLC?", t)?;
        let cleaned_nplc = raw_nplc
            .trim()
            .strip_prefix("NPLC ")
            .or_else(|| raw_nplc.trim().strip_prefix("NPLC"))
            .unwrap_or(raw_nplc.trim())
            .trim();
        if let Ok(nplc_val) = cleaned_nplc.parse::<f64>() {
            if nplc_val.is_finite() && nplc_val > 0.0 {
                self.live_state.nplc = nplc_val;
            }
        }

        if let Ok(raw_ocomp) = self.session.query("OCOMP?", t) {
            let cleaned_oc = raw_ocomp
                .trim()
                .strip_prefix("OCOMP ")
                .or_else(|| raw_ocomp.trim().strip_prefix("OCOMP"))
                .unwrap_or(raw_ocomp.trim())
                .trim();
            self.live_state.ocomp_on = cleaned_oc == "1" || cleaned_oc.eq_ignore_ascii_case("ON");
        }

        let _ = self.query_temp_c();
        let _ = self.query_display_state();

        if let Ok(raw_c175) = self.session.query("CAL? 175", t) {
            let cleaned_c175 = raw_c175
                .trim()
                .strip_prefix("CAL ")
                .or_else(|| raw_c175.trim().strip_prefix("CAL"))
                .unwrap_or(raw_c175.trim())
                .trim();
            if let Ok(acal_t) = cleaned_c175.parse::<f64>() {
                if acal_t.is_finite() && (5.0..=80.0).contains(&acal_t) {
                    self.live_state.last_acal_temp_c = Some(acal_t);
                }
            }
        }

        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(&self.live_state)
    }

    /// Blanks (`DISP OFF,' '`) or restores (`DISP ON`) the HP 3458A front-panel VFD display.
    /// Passing a single space with `DISP OFF,' '` suppresses the default `----` dashes and disables
    /// all annunciators except `ERR` (HP 3458A User's Guide 03458-90014, pp. 171-172).
    /// Ensures bus framing (`prepare_for_queries`) runs *before* the `DISP` command so a subsequent
    /// `DISP?` verification never triggers IEEE-488 Selected Device Clear on top of the write.
    pub fn set_display_blank(
        &mut self,
        blank: bool,
    ) -> Result<crate::Hp3458ADisplayState, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(10));
        let (cmd, state) = if blank {
            ("DISP OFF,' '", crate::Hp3458ADisplayState::Off)
        } else {
            ("DISP ON", crate::Hp3458ADisplayState::On)
        };
        self.session.write(cmd, t)?;
        self.live_state.display_state = Some(state);
        self.live_state.updated_at = Utc::now();
        Ok(state)
    }

    /// Writes a sanitized front-panel label (`DISP MSG,'<label>'`, max 16 printable ASCII chars)
    /// to the HP 3458A VFD display. Restored to normal readings via `restore_display_on()` (`DISP ON`).
    pub fn set_display_label(&mut self, label: &str) -> Result<Option<String>, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(10));
        let written = crate::probe::write_display_label(
            crate::InstrumentProbeKind::Hp3458A,
            self.session.as_mut(),
            label,
            t,
        )?;
        if written.is_some() {
            self.live_state.display_state = Some(crate::Hp3458ADisplayState::Msg);
            self.live_state.updated_at = Utc::now();
        }
        Ok(written)
    }

    /// Best-effort restoration of the HP 3458A front-panel VFD (`DISP ON`) when the link is healthy.
    pub fn restore_display_on(&mut self) {
        if !self.session.is_desync_suspected()
            && self
                .session
                .write("DISP ON", self.io_timeout.max(Duration::from_secs(10)))
                .is_ok()
        {
            self.live_state.display_state = Some(crate::Hp3458ADisplayState::On);
            self.live_state.updated_at = Utc::now();
        }
    }

    /// Queries the current HP 3458A front-panel display control state (`DISP?`: `0`=OFF, `1`=ON, `2`=MSG, `3`=CLR).
    pub fn query_display_state(&mut self) -> Result<crate::Hp3458ADisplayState, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(10));
        let raw = self.session.query("DISP?", t)?;
        let token = raw
            .trim()
            .strip_prefix("DISP")
            .unwrap_or(raw.trim())
            .trim()
            .split([',', ' ', '\t'])
            .next()
            .unwrap_or("");
        let code = token
            .parse::<f64>()
            .ok()
            .map(|v| v.round() as i32)
            .ok_or_else(|| {
                MeterError::Parse(format!("Unexpected DISP? response `{}`", raw.trim()))
            })?;
        let state = crate::Hp3458ADisplayState::from_disp_code(code).ok_or_else(|| {
            MeterError::Parse(format!(
                "Out-of-range DISP? code `{code}` from `{}`",
                raw.trim()
            ))
        })?;
        self.live_state.display_state = Some(state);
        self.live_state.updated_at = Utc::now();
        Ok(state)
    }

    pub fn initialize_for_metrology(&mut self, nplc: f64) -> Result<(), MeterError> {
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        self.session.clear()?;
        if !is_sim {
            std::thread::sleep(Duration::from_millis(50));
        }
        let t = self.io_timeout.max(Duration::from_secs(15));
        self.session.write("PRESET NORM", t)?;
        if !is_sim {
            std::thread::sleep(Duration::from_millis(100));
        }
        // `PRESET NORM` resets EOI framing and arms `TARM AUTO` + `TRIG SYN`. Set `END ALWAYS`
        // and `TARM HOLD` immediately before switching `TRIG AUTO` so no autonomous conversion
        // starts while configuring measurement parameters.
        self.session.write("END ALWAYS", t)?;
        self.session.write("TARM HOLD", t)?;
        self.session.write("OFORMAT ASCII", t)?;
        self.session.write("QFORMAT NORM", t)?;
        self.session.write("MEM OFF", t)?;
        self.session.write("AZERO ON", t)?;
        self.session.write("FIXEDZ OFF", t)?;
        self.session.write("TRIG AUTO", t)?;
        self.session.write("NRDGS 1,AUTO", t)?;
        self.session.write("DCV 10", t)?;
        self.session.write(&format!("NPLC {nplc}"), t)?;
        self.session.write("NDIG 8", t)?;
        self.bus_prepared = true;
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.nplc = nplc;
        self.live_state.active_function = "DCV".to_string();
        self.live_state.meter_range = 10.0;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Measures short-term DCV noise (RMS, peak-to-peak, 1-step Allan deviation) and optional
    /// `NPLC 1` vs `NPLC 100` aperture charge-injection offset on `range_v` (typically `10.0 V`
    /// with a low-thermal 4-wire short or stable DC reference attached).
    pub fn measure_dcv_noise_and_aperture_linearity(
        &mut self,
        range_v: f64,
        primary_nplc: f64,
        samples: usize,
        check_aperture_linearity: bool,
    ) -> Result<DcvStabilityProbe, MeterError> {
        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(15));
        let abs_r = range_v.abs().max(0.1);
        let n = samples.clamp(3, 200);
        let nplc = primary_nplc.clamp(0.1, 1000.0);

        self.session.write("MEM OFF", t)?;
        self.session.write("AZERO ON", t)?;
        self.session.write("FIXEDZ OFF", t)?;
        self.session.write("TRIG AUTO", t)?;
        self.session.write("NRDGS 1,AUTO", t)?;
        self.session.write(&format!("DCV {abs_r}"), t)?;
        self.session.write("TARM HOLD", t)?;

        self.session.write("NDIG 8", t)?;
        self.live_state.active_function = "DCV".to_string();
        self.live_state.meter_range = abs_r;

        let rdgs = self.read_burst_streaming(n, nplc, |_, _, _| {})?;
        let cnt = rdgs.len() as f64;
        let mean_v = rdgs.iter().sum::<f64>() / cnt;
        let var_v = if rdgs.len() >= 2 {
            rdgs.iter().map(|v| (v - mean_v).powi(2)).sum::<f64>() / (cnt - 1.0)
        } else {
            0.0
        };
        let rms_noise_v = var_v.sqrt();
        let rms_noise_ppm = (rms_noise_v / abs_r) * 1e6;
        let min_v = rdgs.iter().copied().fold(f64::INFINITY, f64::min);
        let max_v = rdgs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let pp_noise_ppm = ((max_v - min_v) / abs_r) * 1e6;

        let allan_dev_ppm = if rdgs.len() >= 2 {
            let pair_sum: f64 = rdgs
                .windows(2)
                .map(|w| {
                    let dy_ppm = ((w[1] - w[0]) / abs_r) * 1e6;
                    dy_ppm * dy_ppm
                })
                .sum();
            (pair_sum / (2.0 * ((rdgs.len() - 1) as f64))).sqrt()
        } else {
            0.0
        };

        let nplc1_vs_100_offset_ppm = if check_aperture_linearity {
            let ref_100_mean = if (nplc - 100.0).abs() <= 1.0 {
                mean_v
            } else {
                let r100 = self.read_burst_streaming(3, 100.0, |_, _, _| {})?;
                r100.iter().sum::<f64>() / (r100.len() as f64)
            };
            let r1 = self.read_burst_streaming(4, 1.0, |_, _, _| {})?;
            let mean_1 = r1.iter().sum::<f64>() / (r1.len() as f64);
            // Restore primary NPLC after probe
            let _ = self.session.write(&format!("NPLC {nplc}"), t);
            Some(((mean_1 - ref_100_mean) / abs_r) * 1e6)
        } else {
            None
        };

        let hardware_errors = self.drain_errors().unwrap_or_default();

        Ok(DcvStabilityProbe {
            range_v: abs_r,
            primary_nplc: nplc,
            sample_count: rdgs.len(),
            mean_v,
            rms_noise_v,
            rms_noise_ppm,
            pp_noise_ppm,
            allan_dev_ppm,
            nplc1_vs_100_offset_ppm,
            hardware_errors,
        })
    }

    /// Configures the HP 3458A once for timed parallel datalogger sampling (`END ALWAYS`,
    /// `TARM HOLD`, `OFORMAT ASCII`, `QFORMAT NORM`, `MEM OFF`, `AZERO ON`, `TRIG AUTO`,
    /// `NRDGS 1,AUTO`, `NDIG 8`, `FIXEDZ`, `OCOMP`, `DELAY`, optional `SETACV` + `ACBAND`,
    /// `<FUNC> <RANGE|AUTO>`, and `APER` or `NPLC`).
    #[allow(clippy::too_many_arguments)]
    pub fn configure_for_datalogger(
        &mut self,
        func_cmd: &str,
        range: Option<f64>,
        nplc: f64,
        ocomp_on: bool,
        delay_on: bool,
        delay_secs: f64,
        fixedz_10m: bool,
        acv_mode_cmd: &str,
        aperture_secs: f64,
        acband_low_hz: f64,
        acband_high_hz: f64,
    ) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.session.write("END ALWAYS", t)?;
        self.session.write("TARM HOLD", t)?;
        self.session.write("OFORMAT ASCII", t)?;
        self.session.write("QFORMAT NORM", t)?;
        self.session.write("MEM OFF", t)?;
        self.session.write("AZERO ON", t)?;
        self.session.write("TRIG AUTO", t)?;
        self.session.write("NRDGS 1,AUTO", t)?;
        self.session.write("NDIG 8", t)?;

        let func_up = func_cmd.trim().to_ascii_uppercase();
        let range_cmd = match range {
            Some(r) if r.is_finite() && r > 0.0 && func_up != "FREQ" => format!("{func_up} {r}"),
            _ => format!("{func_up} AUTO"),
        };
        self.session.write(&range_cmd, t)?;
        // Per HP 3458A User's Guide p. 180, FIXEDZ ON places 10 MOhm in parallel with the input
        // terminals and corrupts OHM/OHMF resistance measurements; always force FIXEDZ OFF for OHM/OHMF.
        let eff_fixedz_10m = fixedz_10m && !matches!(func_up.as_str(), "OHM" | "OHMF");
        self.session.write(
            if eff_fixedz_10m {
                "FIXEDZ ON"
            } else {
                "FIXEDZ OFF"
            },
            t,
        )?;
        self.session
            .write(if ocomp_on { "OCOMP ON" } else { "OCOMP OFF" }, t)?;
        let delay_cmd = if delay_on {
            Self::format_delay_cmd(delay_secs)
        } else {
            "DELAY 0".to_string()
        };
        self.session.write(&delay_cmd, t)?;

        if matches!(func_up.as_str(), "ACV" | "ACI") {
            let acv_cmd = match acv_mode_cmd.trim().to_ascii_uppercase().as_str() {
                "RNDM" | "RANDOM" => "SETACV RNDM",
                "ANA" | "ANALOG" => "SETACV ANA",
                _ => "SETACV SYNC",
            };
            self.session.write(acv_cmd, t)?;
            let lo = acband_low_hz.clamp(1.0, 10_000_000.0);
            let hi = acband_high_hz.clamp(lo, 10_000_000.0);
            self.session.write(&format!("ACBAND {lo:.1},{hi:.1}"), t)?;
            self.live_state.acv_mode = acv_cmd.to_string();
            self.live_state.acband_hz = Some((lo, hi));
        }

        if aperture_secs.is_finite() && aperture_secs > 0.0 {
            let ap = aperture_secs.clamp(5e-7, 1.0);
            self.session.write(&format!("APER {ap:.6}"), t)?;
        } else {
            let np = if nplc.is_finite() {
                nplc.clamp(0.0001, 1000.0)
            } else {
                10.0
            };
            self.session.write(&format!("NPLC {np}"), t)?;
            self.live_state.nplc = np;
        }

        self.bus_prepared = true;
        self.ocomp_active_now = ocomp_on;
        self.live_state.active_function = func_up;
        self.live_state.meter_range = range.unwrap_or(0.0);
        self.live_state.ocomp_on = ocomp_on;
        self.live_state.delay_secs = delay_on.then_some(delay_secs);
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Arms a single non-blocking integration (`INBUF ON` + `TARM SGL`) so multiple 3458A meters
    /// can integrate in parallel before readback.
    pub fn arm_datalogger_trigger(&mut self) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.session.write("INBUF ON", t)?;
        self.session.write("TARM SGL", t)?;
        Ok(())
    }

    /// Returns `true` when the 3458A IEEE-488 Status Byte indicates either Data Available (`0x80`)
    /// or Ready for Instructions (`0x10`).
    pub fn is_datalogger_reading_ready(&mut self) -> Result<bool, MeterError> {
        let stb = self.session.read_stb()?;
        Ok((stb & 0x80) != 0 || (stb & 0x10) != 0)
    }

    /// Reads back the ASCII floating-point value from a previously triggered datalogger sample.
    pub fn fetch_datalogger_reading(&mut self, read_timeout: Duration) -> Result<f64, MeterError> {
        let t = read_timeout.max(self.io_timeout);
        let raw = self.session.read_to_eoi(t)?;
        let val = raw
            .trim()
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("Datalogger reading parse ({raw:?}): {e}")))?;
        if !val.is_finite() || val.abs() >= 9.9e37 {
            return Err(MeterError::Overload);
        }
        self.live_state.latest_reading = Some(val);
        self.live_state.updated_at = Utc::now();
        Ok(val)
    }

    /// Reads the standard multi-domain 3458A `CAL?` constant suite after `ACAL` completes,
    /// returning `(temp_c, cal72, cal73, cal_40k, cal_7v, calnum, extra_constants, errors)`.
    #[allow(clippy::type_complexity)]
    pub fn read_post_acal_suite(
        &mut self,
        io_timeout: Duration,
    ) -> Result<
        (
            f64,
            f64,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<u32>,
            BTreeMap<String, f64>,
            Vec<(i32, String)>,
        ),
        MeterError,
    > {
        let t = io_timeout.max(Duration::from_secs(2));
        self.bus_prepared = true;
        let _ = self.session.write("INBUF OFF", t);
        let mut errs = self.drain_errors()?;
        let temp_c = self.query_temp_c()?;
        self.live_state.last_acal_temp_c = Some(temp_c);

        let cal72 = self.query_cal_constant_with_timeout(72, None, t)?;
        let cal73 = self.query_cal_constant_with_timeout(73, None, t).ok();
        let cal_40k = self.query_cal_constant_with_timeout(1, Some(1), t).ok();
        let cal_7v = self.query_cal_constant_with_timeout(2, Some(1), t).ok();
        let calnum = self.query_calnum().ok();

        let mut extra = BTreeMap::new();
        // Standard 3458A multi-domain health constants (`03458-90014` / `03458-90017`):
        // 70 = DCV 100 mV gain, 71 = DCV 1 V gain, 78 = OHM 10 kOhm gain, 79 = OHM 100 kOhm gain,
        // 87 = 10 kOhm OCOMP gain, 97 = DCI 1 mA gain,
        // 175 = ACAL DCV Temp, 176 = ACAL Ohms Temp, 177 = ACAL ACV Temp, 59 = Ext 10V Cal Temp.
        for &(key, idx) in &[
            ("CAL70_DCV100mV", 70u16),
            ("CAL71_DCV1V", 71),
            ("CAL78_R10k", 78),
            ("CAL79_R100k", 79),
            ("CAL87_R10kO", 87),
            ("CAL97_DCI1mA", 97),
            ("CAL175_ACAL_DCV_TEMP", 175),
            ("CAL176_ACAL_OHMS_TEMP", 176),
            ("CAL177_ACAL_AC_TEMP", 177),
            ("CAL59_CAL10V_TEMP", 59),
        ] {
            if let Ok(val) = self.query_cal_constant_with_timeout(idx, None, t) {
                if val.is_finite() {
                    extra.insert(key.to_string(), val);
                }
            }
        }
        // Drain any non-fatal unsupported constant query error (parameter/undefined/syntax text)
        // on older firmware revisions so the error register stays clean, deciding strictly from
        // the full explanatory error text rather than numeric error codes.
        if let Ok(post_errs) = self.drain_errors() {
            for (code, msg) in post_errs {
                let lower = msg.to_ascii_lowercase();
                let is_unsupported_param = (lower.contains("parameter")
                    || lower.contains("undefined")
                    || lower.contains("syntax"))
                    && !lower.contains("cal value out of range")
                    && !lower.contains("hardware")
                    && !lower.contains("system error");
                if !is_unsupported_param {
                    errs.push((code, msg));
                }
            }
        }

        Ok((temp_c, cal72, cal73, cal_40k, cal_7v, calnum, extra, errs))
    }

    pub fn configure_measurement(
        &mut self,
        func: CalFunction,
        range_val: f64,
    ) -> Result<(), MeterError> {
        self.configure_measurement_with_freq(func, range_val, Some(1000.0))
    }

    /// Configures measurement mode, optional explicit HP 3458A range override (including all
    /// `100 nA`..`1 A` `DCI` ranges), and AC frequency band, verifying `FUNC?` readback.
    pub fn configure_measurement_with_range(
        &mut self,
        func: CalFunction,
        nominal_val: f64,
        range_override: Option<f64>,
        freq_hz: Option<f64>,
    ) -> Result<f64, MeterError> {
        if !nominal_val.is_finite() {
            return Err(MeterError::InputLimitExceeded(format!(
                "non-finite nominal measurement value {nominal_val}"
            )));
        }
        if let Some(ovr) = range_override.filter(|r| r.is_finite() && *r > 0.0) {
            let snapped = covering_3458a_range(func, ovr.abs());
            let max_cap = match func {
                CalFunction::DcVolts if snapped >= 999.0 => {
                    pandora_transport::HP3458A_MAX_DCV_VOLTS
                }
                CalFunction::AcVolts | CalFunction::WidebandAc if snapped >= 999.0 => {
                    pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS
                }
                CalFunction::DcCurrent | CalFunction::AcCurrent if snapped >= 0.99 => {
                    pandora_transport::HP3458A_MAX_DIRECT_AMPS
                }
                _ => snapped * 1.2,
            };
            if nominal_val.abs() > max_cap * (1.0 + 1e-6) {
                return Err(MeterError::InputLimitExceeded(format!(
                    "nominal input {nominal_val} exceeds overridden 3458A {} range capacity ({max_cap})",
                    format_3458a_range_label(func, snapped)
                )));
            }
            // Enforce terminal ceilings on both nominal_val and ovr (e.g. > 1.05 A -> CurrentExceedsDirectLimit)
            if matches!(func, CalFunction::DcCurrent | CalFunction::AcCurrent)
                && ovr.abs() > pandora_transport::HP3458A_MAX_DIRECT_AMPS
            {
                return Err(MeterError::CurrentExceedsDirectLimit(ovr.abs()));
            }
            self.configure_measurement_with_freq(func, snapped, freq_hz)?;
            let actual = self.live_state.meter_range;
            if (actual - snapped).abs() > snapped * 0.05 {
                return Err(MeterError::ConfigurationMismatch {
                    expected: format!(
                        "{} {}",
                        self.live_state.active_function,
                        format_3458a_range_label(func, snapped)
                    ),
                    actual: format!("{} {actual:E}", self.live_state.active_function),
                });
            }
            Ok(actual)
        } else {
            self.configure_measurement_with_freq(func, nominal_val, freq_hz)?;
            Ok(self.live_state.meter_range)
        }
    }

    pub fn configure_measurement_with_freq(
        &mut self,
        func: CalFunction,
        range_val: f64,
        freq_hz: Option<f64>,
    ) -> Result<(), MeterError> {
        if !range_val.is_finite() {
            return Err(MeterError::InputLimitExceeded(format!(
                "non-finite measurement range {range_val}"
            )));
        }
        let abs_r = range_val.abs();
        let f_hz = freq_hz
            .filter(|&f| f.is_finite() && f > 0.0)
            .unwrap_or(1000.0);

        // Enforce HP 3458A terminal limits BEFORE touching the GPIB bus so `CurrentExceedsDirectLimit`
        // and `InputLimitExceeded` trigger immediately without side effects.
        match func {
            CalFunction::DcVolts => {
                if abs_r > pandora_transport::HP3458A_MAX_DCV_VOLTS {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V DC exceeds HP 3458A ±{} V maximum rated input",
                        pandora_transport::HP3458A_MAX_DCV_VOLTS
                    )));
                }
            }
            CalFunction::AcVolts | CalFunction::WidebandAc => {
                let v_pk = abs_r * std::f64::consts::SQRT_2;
                let v_hz = abs_r * f_hz;
                if abs_r > pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS
                    || v_pk > pandora_transport::HP3458A_MAX_PEAK_VOLTS
                {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V RMS ({v_pk:.1} V pk) exceeds HP 3458A {} V RMS / {} V peak rating",
                        pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                        pandora_transport::HP3458A_MAX_PEAK_VOLTS
                    )));
                }
                if v_hz > pandora_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        pandora_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if abs_r > 120.0 && f_hz > pandora_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
            CalFunction::DcCurrent | CalFunction::AcCurrent => {
                if abs_r > pandora_transport::HP3458A_MAX_DIRECT_AMPS {
                    return Err(MeterError::CurrentExceedsDirectLimit(abs_r));
                }
            }
            CalFunction::Resistance2W | CalFunction::Resistance4W => {
                if abs_r > 1.2e9 {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} Ohm exceeds HP 3458A 1 GOhm resistance ceiling"
                    )));
                }
            }
        }

        self.prepare_for_queries()?;
        let t = self.io_timeout.max(Duration::from_secs(15));
        let lfilter_cmd = if f_hz <= 50_000.0 {
            "LFILTER ON"
        } else {
            "LFILTER OFF"
        };
        let acband_cmd = if (f_hz - 1000.0).abs() < 1.0 {
            "ACBAND 900,1100".to_string()
        } else {
            let lo = (f_hz * 0.8).max(1.0).floor();
            let hi = (f_hz * 1.2).max(lo + 2.0).ceil();
            format!("ACBAND {lo:.0},{hi:.0}")
        };
        let expected_mode = match func {
            CalFunction::DcVolts => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("DCV {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                "DCV"
            }
            CalFunction::AcVolts | CalFunction::WidebandAc => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("ACV {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                self.session.write(lfilter_cmd, t)?;
                self.session.write(&acband_cmd, t)?;
                self.session.write("SETACV SYNC", t)?;
                "ACV"
            }
            CalFunction::DcCurrent => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("DCI {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                "DCI"
            }
            CalFunction::AcCurrent => {
                if self.ocomp_active_now {
                    self.session.write("DELAY -1", t)?;
                    self.ocomp_active_now = false;
                }
                self.session.write(&format!("ACI {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                self.session.write(lfilter_cmd, t)?;
                self.session.write(&acband_cmd, t)?;
                self.session.write("SETACV SYNC", t)?;
                "ACI"
            }
            CalFunction::Resistance2W | CalFunction::Resistance4W => {
                // HP 3458A Users Guide (`03458-90014`, Chapter 3 p. 62 & Appendix A p. 285):
                // Offset compensation (`OCOMP ON`) is supported on both 2-wire (`OHM`) and
                // 4-wire (`OHMF`) resistance, strictly on the `10 Ω` through `100 kΩ` ranges.
                let snapped_ohm_rng = covering_3458a_range(func, abs_r);
                let use_ocomp = matches!(self.ocomp_mode, MeterOcompMode::On)
                    && snapped_ohm_rng <= 100.0e3 * 1.05;
                let hpl_fn = match func {
                    CalFunction::Resistance2W => "OHM",
                    CalFunction::Resistance4W => "OHMF",
                    _ => unreachable!(),
                };

                if !use_ocomp {
                    self.session.write("OCOMP OFF", t)?;
                    if self.ocomp_active_now {
                        self.session.write("DELAY -1", t)?;
                        self.ocomp_active_now = false;
                    }
                }

                self.session.write(&format!("{hpl_fn} {abs_r}"), t)?;
                self.session.write("TARM HOLD", t)?;

                if use_ocomp {
                    self.session.write("OCOMP ON", t)?;
                    let d = self.ocomp_delay_secs.clamp(0.0, 10.0);
                    self.session.write(&format!("DELAY {d:.3}"), t)?;
                    self.ocomp_active_now = true;
                }
                hpl_fn
            }
        };

        // Drain HPL error queue AND verify `FUNC?` readback before returning Ok so the Fluke
        // calibrator can never assert `OPER` against a 3458A stuck on a lower range or wrong mode!
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        let verified_range = self.verify_func_and_range(expected_mode, abs_r, t)?;
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.active_function = expected_mode.to_string();
        self.live_state.meter_range = verified_range;
        self.live_state.ocomp_on = self.ocomp_active_now;
        self.live_state.delay_secs = if self.ocomp_active_now {
            Some(self.ocomp_delay_secs)
        } else {
            None
        };
        if matches!(
            func,
            CalFunction::AcVolts | CalFunction::WidebandAc | CalFunction::AcCurrent
        ) {
            self.live_state.acv_mode = "SETACV SYNC".to_string();
            self.live_state.lfilter_on = f_hz <= 50_000.0;
            let (lo, hi) = if (f_hz - 1000.0).abs() < 1.0 {
                (900.0, 1100.0)
            } else {
                let lo = (f_hz * 0.8).max(1.0).floor();
                let hi = (f_hz * 1.2).max(lo + 2.0).ceil();
                (lo, hi)
            };
            self.live_state.acband_hz = Some((lo, hi));
        }
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    fn verify_func_and_range(
        &mut self,
        expected_mode: &str,
        required_input: f64,
        timeout: Duration,
    ) -> Result<f64, MeterError> {
        let raw = self.session.query("FUNC?", timeout)?;
        let cleaned = raw
            .trim()
            .strip_prefix("FUNC ")
            .or_else(|| raw.trim().strip_prefix("FUNC"))
            .unwrap_or(raw.trim())
            .trim();
        let Some((f_part, r_part)) = cleaned.split_once(',') else {
            return Err(MeterError::ConfigurationMismatch {
                expected: format!("{expected_mode} >= {required_input}"),
                actual: raw.trim().to_string(),
            });
        };
        let actual_mode = match f_part.trim().to_ascii_uppercase().as_str() {
            "1" | "DCV" => "DCV",
            "2" | "ACV" => "ACV",
            "3" | "ACDCV" => "ACDCV",
            "4" | "OHM" => "OHM",
            "5" | "OHMF" => "OHMF",
            "6" | "DCI" => "DCI",
            "7" | "ACI" => "ACI",
            "8" | "ACDCI" => "ACDCI",
            other => {
                return Err(MeterError::ConfigurationMismatch {
                    expected: format!("{expected_mode} >= {required_input}"),
                    actual: other.to_string(),
                });
            }
        };
        if actual_mode != expected_mode {
            return Err(MeterError::ConfigurationMismatch {
                expected: expected_mode.to_string(),
                actual: cleaned.to_string(),
            });
        }
        let active_range =
            r_part
                .trim()
                .parse::<f64>()
                .map_err(|_| MeterError::ConfigurationMismatch {
                    expected: format!("{expected_mode} >= {required_input}"),
                    actual: cleaned.to_string(),
                })?;
        if !active_range.is_finite() || active_range <= 0.0 {
            return Err(MeterError::ConfigurationMismatch {
                expected: format!("{expected_mode} >= {required_input}"),
                actual: cleaned.to_string(),
            });
        }
        let max_capacity = match expected_mode {
            "DCV" if active_range >= 999.0 => 1000.0,
            "ACV" if active_range >= 999.0 => 700.0,
            "DCI" | "ACI" if active_range >= 0.99 => 1.05,
            _ => active_range * 1.2,
        };
        if required_input > max_capacity * (1.0 + 1e-6) {
            return Err(MeterError::ConfigurationMismatch {
                expected: format!("{expected_mode} capacity >= {required_input}"),
                actual: format!("{actual_mode} range {active_range} (max {max_capacity})"),
            });
        }
        Ok(active_range)
    }

    /// Acquires `nreads` samples via `TARM SGL`, updating `live_state` and invoking
    /// `on_sample(idx, value, live_state)` immediately after every single reading arrives.
    pub fn read_burst_streaming<F>(
        &mut self,
        nreads: usize,
        nplc: f64,
        mut on_sample: F,
    ) -> Result<Vec<f64>, MeterError>
    where
        F: FnMut(usize, f64, &Meter3458ALiveState),
    {
        self.read_burst_streaming_cancellable(
            nreads,
            nplc,
            || false,
            |idx, val, st| {
                on_sample(idx, val, st);
                std::ops::ControlFlow::Continue(())
            },
        )
    }

    /// Acquires `nreads` samples via `TARM SGL`, updating `live_state` and invoking
    /// `on_sample(idx, value, live_state)` immediately after every single reading arrives.
    pub fn read_burst_streaming_cancellable<S, F>(
        &mut self,
        nreads: usize,
        nplc: f64,
        mut should_abort: S,
        mut on_sample: F,
    ) -> Result<Vec<f64>, MeterError>
    where
        S: FnMut() -> bool,
        F: FnMut(usize, f64, &Meter3458ALiveState) -> std::ops::ControlFlow<()>,
    {
        let t_cmd = self.io_timeout.max(Duration::from_secs(15));
        let is_ac = matches!(self.live_state.active_function.as_str(), "ACV" | "ACI");
        let per_read_timeout = if is_ac {
            let aper = self.ac_aperture_secs.clamp(5.0e-7, 1.0);
            self.session.write(&format!("APER {aper}"), t_cmd)?;
            self.session.write("NDIG 8", t_cmd)?;
            self.live_state.aperture_secs = Some(aper);
            Duration::from_millis((aper * 4_000.0 + 25_000.0) as u64).max(self.io_timeout)
        } else {
            self.session.write(&format!("NPLC {nplc}"), t_cmd)?;
            self.session.write("NDIG 8", t_cmd)?;
            self.live_state.nplc = nplc;
            self.live_state.aperture_secs = None;
            let ocomp_extra_ms = if self.ocomp_active_now {
                (self.ocomp_delay_secs * 2_500.0 + nplc * 50.0) as u64
            } else {
                0
            };
            Duration::from_millis((nplc * 50.0 + 25_000.0) as u64)
                .saturating_add(Duration::from_millis(ocomp_extra_ms))
                .max(self.io_timeout)
        };
        self.live_state.target_reads = nreads;
        self.live_state.current_read_index = 0;
        let mut readings = Vec::with_capacity(nreads);

        for i in 0..nreads {
            if should_abort() {
                return Err(MeterError::Cancelled);
            }

            let mut valid_sample = None;
            let mut last_parse_err: Option<String> = None;
            let sample_start = std::time::Instant::now();
            for attempt in 0..3 {
                if should_abort() {
                    return Err(MeterError::Cancelled);
                }
                self.session.write("TARM SGL", t_cmd)?;
                let raw = self.session.read_to_eoi(per_read_timeout)?;
                let parsed_opt = match raw.trim().parse::<f64>() {
                    Ok(v) if v.is_finite() => Some(v),
                    Ok(_) => {
                        last_parse_err = Some(format!("non-finite reading ({raw:?})"));
                        None
                    }
                    Err(e) => {
                        // A stray/out-of-sync query response (e.g. `0,"NO ERROR"`) may sit ahead
                        // of the real `TARM SGL` reading in the output buffer; try one quick drain
                        // read before retrying `TARM SGL` cleanly.
                        last_parse_err = Some(format!("reading parse failed ({raw:?}): {e}"));
                        if let Ok(drain_raw) = self
                            .session
                            .read_to_eoi(Duration::from_millis(750).min(per_read_timeout))
                        {
                            drain_raw
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|v| v.is_finite())
                        } else {
                            None
                        }
                    }
                };
                if let Some(parsed) = parsed_opt {
                    if parsed.abs() <= 1e30 {
                        valid_sample = Some(parsed);
                        break;
                    }
                } else if attempt == 2 {
                    if let Some(err_msg) = last_parse_err.take() {
                        return Err(MeterError::Parse(err_msg));
                    }
                }
            }
            let sample_ms = sample_start.elapsed().as_secs_f64() * 1000.0;
            let val = valid_sample.ok_or(MeterError::Overload)?;
            readings.push(val);

            let count = readings.len() as f64;
            let mean = readings.iter().sum::<f64>() / count;
            let (stdev, spread_ppm) = if readings.len() >= 2 {
                let var = readings.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1.0);
                let max = readings.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let min = readings.iter().copied().fold(f64::INFINITY, f64::min);
                let spread = if mean.abs() > 0.0 {
                    Some(((max - min) / mean.abs()) * 1e6)
                } else {
                    None
                };
                (Some(var.sqrt()), spread)
            } else {
                (None, None)
            };

            let mut sorted = readings.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let median = if sorted.is_empty() {
                0.0
            } else if sorted.len() % 2 == 0 {
                (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2.0
            } else {
                sorted[sorted.len() / 2]
            };

            self.live_state.current_read_index = i + 1;
            self.live_state.latest_reading = Some(val);
            self.live_state.rolling_mean = Some(mean);
            self.live_state.rolling_stdev = stdev;
            self.live_state.spread_ppm = spread_ppm;
            self.live_state.rolling_median = Some(median);
            self.live_state.rolling_min = Some(sorted.first().copied().unwrap_or(val));
            self.live_state.rolling_max = Some(sorted.last().copied().unwrap_or(val));
            self.live_state.measured_sample_ms = Some(sample_ms);
            self.live_state.updated_at = Utc::now();

            if on_sample(i, val, &self.live_state).is_break() {
                break;
            }
        }

        Ok(readings)
    }

    /// Acquires and enables HP 3458A real-time `MATH NULL` (`03458-90014` pp. 118-120, 230):
    /// disables any prior math (`MATH OFF`), enables `MATH NULL`, triggers one single reading
    /// (`TARM SGL`) which populates the `OFFSET` register, and returns the stored `RMATH OFFSET` value.
    pub fn enable_zero_null(&mut self) -> Result<f64, MeterError> {
        let t_cmd = self.io_timeout.max(Duration::from_secs(15));
        self.session.write("MATH OFF", t_cmd)?;
        self.session.write("MATH NULL", t_cmd)?;
        self.session.write("TARM SGL", t_cmd)?;
        let _first = self.session.read_to_eoi(t_cmd)?;
        let raw_off = self.session.query("RMATH OFFSET", t_cmd)?;
        let offset = raw_off.trim().parse::<f64>().map_err(|e| {
            MeterError::Parse(format!("RMATH OFFSET parse failed ({raw_off:?}): {e}"))
        })?;
        Ok(offset)
    }

    /// Disables HP 3458A real-time math nulling (`MATH OFF`, `03458-90014` p. 118).
    pub fn disable_zero_null(&mut self) -> Result<(), MeterError> {
        let t_cmd = self.io_timeout.max(Duration::from_secs(15));
        self.session.write("MATH OFF", t_cmd)?;
        Ok(())
    }
}
