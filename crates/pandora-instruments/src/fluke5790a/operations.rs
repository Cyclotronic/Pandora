//! Fluke 5790A measurement configuration and settled readings.

use super::{
    covering_5790a_range, format_5790a_range_label, Fluke5790ADriver, Fluke5790AError,
    Fluke5790AInput, FLUKE_5790A_MAX_INPUT_RMS_V, FLUKE_5790A_MIN_MEASURABLE_V,
};
use crate::HardwareStateCertainty;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Fluke5790AReading {
    pub volts: f64,
    pub freq_hz: f64,
    pub status: u8,
    pub uncert_ppm: Option<f64>,
}

impl Fluke5790ADriver {
    /// Configures the Fluke 5790A for either DC (`freq_hz == 0.0`) or AC (`freq_hz > 0.0`)
    /// measurement with explicit digital filter response (`OFF|FAST|MEDIUM|SLOW|AUTO`),
    /// filter restart threshold (`FINE|MEDIUM|COARSE`, 2-parameter `DFILT <mode>,<restart>` per
    /// Remote Programmer's Guide p. 19), display resolution (`HIRES ON|OFF`), and optional
    /// range override in safe hardware order.
    #[allow(clippy::too_many_arguments)]
    pub fn configure_measurement_with_options(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        freq_hz: f64,
        range_override_v: Option<f64>,
        ext_guard: bool,
        hires: bool,
        filter_mode: &str,
        filter_restart: &str,
    ) -> Result<f64, Fluke5790AError> {
        if !nominal_volts.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(Fluke5790AError::Parse(format!(
                "Invalid 5790A measurement parameters: nominal_volts={nominal_volts}, freq_hz={freq_hz}"
            )));
        }
        if input == Fluke5790AInput::Wbnd && freq_hz == 0.0 {
            return Err(Fluke5790AError::Parse(
                "Fluke 5790A WBND input is AC-only (10 Hz..30 MHz) and cannot measure DC (0 Hz)"
                    .to_string(),
            ));
        }
        let (max_allowed, max_input_ceiling) = match input {
            Fluke5790AInput::Shunt => (0.70, 0.70 * (1.0 + 1e-9)),
            Fluke5790AInput::Wbnd => (7.0, 7.0 * (1.0 + 1e-9)),
            Fluke5790AInput::Input1 | Fluke5790AInput::Input2 => (
                FLUKE_5790A_MAX_INPUT_RMS_V,
                FLUKE_5790A_MAX_INPUT_RMS_V * (1.0 + 1e-9),
            ),
        };
        if nominal_volts.abs() > max_input_ceiling {
            return Err(Fluke5790AError::Parse(format!(
                "Nominal voltage {nominal_volts} V exceeds Fluke 5790A {} input limit ({max_allowed} V)",
                input.as_str()
            )));
        }

        // Anti-overload protection: NEVER allow `range_override_v` to lock a 5790A range smaller
        // than `nominal_volts.abs()`. If `ovr < nominal_volts.abs() * 0.99`, clamp upward to
        // `covering_5790a_range(nominal_volts.abs())` so the thermal RMS sensor cannot be overloaded.
        let min_safe_r = covering_5790a_range(nominal_volts.abs());
        let best_r = if let Some(ovr) = range_override_v.filter(|v| v.is_finite() && *v > 0.0) {
            if ovr.abs() > max_input_ceiling {
                return Err(Fluke5790AError::Parse(format!(
                    "Range override {ovr} V exceeds Fluke 5790A {} input limit ({max_allowed} V)",
                    input.as_str()
                )));
            }
            if ovr < nominal_volts.abs() * 0.99 {
                min_safe_r
            } else {
                let snapped = covering_5790a_range(ovr);
                if snapped < nominal_volts.abs() * 0.99 {
                    min_safe_r
                } else {
                    snapped
                }
            }
        } else {
            min_safe_r
        };

        let mode_up = filter_mode.trim().to_ascii_uppercase();
        let dfilt = match mode_up.as_str() {
            "OFF" => "OFF",
            "FAST" => "FAST",
            "MEDIUM" => "MEDIUM",
            "SLOW" => "SLOW",
            _ => {
                if freq_hz == 0.0 {
                    "MEDIUM"
                } else if freq_hz < 40.0 {
                    "SLOW"
                } else if freq_hz > 1000.0 {
                    "FAST"
                } else {
                    "MEDIUM"
                }
            }
        };

        let restart_up = filter_restart.trim().to_ascii_uppercase();
        let restart = match restart_up.as_str() {
            "FINE" => "FINE",
            "MEDIUM" | "" => "MEDIUM",
            "COARSE" => "COARSE",
            _ => "MEDIUM",
        };

        self.last_commanded_nominal_v = Some(nominal_volts.abs());

        let prev_range_v = self.live_state.as_ref().map(|s| s.active_range_v);
        let crossed_from_le_220v_into_hv =
            best_r >= 700.0 * 0.98 && prev_range_v.map(|pr| pr <= 220.0 * 1.02).unwrap_or(true);

        // Skip redundant RANGE/DFILT/EXTGUARD bus re-writes when staying on the exact same
        // verified input, range, filter, HIRES, and guard settings across adjacent frequencies.
        let already_configured = self.live_state.as_ref().is_some_and(|st| {
            matches!(st.state_certainty, HardwareStateCertainty::Verified)
                && st.range_locked
                && st.active_input.eq_ignore_ascii_case(input.as_str())
                && (st.active_range_v - best_r).abs() <= best_r * 1e-6
                && st.ext_guard == ext_guard
                && st.filter_mode.eq_ignore_ascii_case(dfilt)
                && st.hires == hires
                && st.extrig
        });
        if already_configured && !crossed_from_le_220v_into_hv {
            return Ok(best_r);
        }

        let t = self.io_timeout.max(Duration::from_secs(4));
        let range_nr3 = crate::units::format_nr3(best_r, 6);
        self.link
            .write(&format!("INPUT {}; RANGE {range_nr3} V", input.as_str()), t)?;
        self.link.write(
            &format!(
                "DFILT {dfilt},{restart}; HIRES {}; EXTRIG ON",
                if hires { "ON" } else { "OFF" }
            ),
            t,
        )?;
        // Honor Fluke 5790A Operators Manual p. 4-11 `EXTGUARD` range-transition rule:
        // when `ext_guard` is `true` and the locked range transitions from `<= 220.0 V` up into
        // `700.0 V` or `1000.0 V`, refresh `EXTGUARD OFF` followed by `EXTGUARD ON`!
        if ext_guard {
            if crossed_from_le_220v_into_hv {
                self.link.write("EXTGUARD OFF; EXTGUARD ON", t)?;
            } else {
                self.link.write("EXTGUARD ON", t)?;
            }
        } else {
            self.link.write("EXTGUARD OFF", t)?;
        }
        self.check_errors()?;

        if let Some(st) = &mut self.live_state {
            st.state_certainty = HardwareStateCertainty::Verified;
            st.active_input = input.as_str().to_string();
            st.active_range_v = best_r;
            st.range_locked = true;
            st.ext_guard = ext_guard;
            st.filter_mode = dfilt.to_string();
            st.hires = hires;
            st.extrig = true;
            st.updated_at = Utc::now();
        }
        Ok(best_r)
    }

    /// Configures the Fluke 5790A for either DC (`freq_hz == 0.0`) or AC (`freq_hz > 0.0`)
    /// measurement with optional explicit range override, strictly in safe hardware order.
    pub fn configure_measurement_with_range(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        freq_hz: f64,
        range_override_v: Option<f64>,
        ext_guard: bool,
        hires: bool,
    ) -> Result<f64, Fluke5790AError> {
        self.configure_measurement_with_options(
            input,
            nominal_volts,
            freq_hz,
            range_override_v,
            ext_guard,
            hires,
            "AUTO",
            "MEDIUM",
        )
    }

    /// Convenience wrapper configuring the Fluke 5790A for DC voltage measurement (`freq_hz = 0.0`,
    /// `DFILT MEDIUM`, `INPUT1` or `INPUT2`) with optional explicit range override.
    pub fn configure_dc_measurement(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        range_override_v: Option<f64>,
        ext_guard: bool,
        hires: bool,
    ) -> Result<f64, Fluke5790AError> {
        self.configure_measurement_with_range(
            input,
            nominal_volts,
            0.0,
            range_override_v,
            ext_guard,
            hires,
        )
    }

    /// Configures the Fluke 5790A for AC measurement using automatic covering range selection.
    pub fn configure_ac_measurement(
        &mut self,
        input: Fluke5790AInput,
        nominal_volts: f64,
        freq_hz: f64,
        ext_guard: bool,
        hires: bool,
    ) -> Result<f64, Fluke5790AError> {
        self.configure_measurement_with_range(input, nominal_volts, freq_hz, None, ext_guard, hires)
    }

    /// Triggers and reads one settled measurement via `MEAS?` (`TRIG; *WAI; VAL?`), polling if
    /// status is `3` (digital filter filling) or `4` (thermal RMS converter settling).
    pub fn measure_settled(
        &mut self,
        timeout: Duration,
    ) -> Result<Fluke5790AReading, Fluke5790AError> {
        let query_t = timeout.max(self.io_timeout).max(Duration::from_secs(10));
        let start = Instant::now();
        let mut underrange_retries: u8 = 0;
        loop {
            let reply = self.link.query("MEAS?", query_t).map_err(|e| {
                self.mark_state_unknown(format!("MEAS? transport error: {e}"));
                Fluke5790AError::Transport(e)
            })?;
            let mut parts = reply.split(',');
            let v = parts
                .next()
                .unwrap_or("")
                .trim()
                .parse::<f64>()
                .map_err(|e| Fluke5790AError::Parse(format!("MEAS? volts `{reply}`: {e}")))?;
            if !v.is_finite() || v.abs() >= 9.9e36 {
                return Err(Fluke5790AError::Parse(format!(
                    "MEAS? non-finite or overload volts `{reply}`"
                )));
            }
            let f_raw = parts.next().unwrap_or("").trim();
            let f = if f_raw.is_empty() {
                0.0
            } else {
                let parsed_f = f_raw.parse::<f64>().map_err(|e| {
                    Fluke5790AError::Parse(format!("MEAS? frequency `{reply}`: {e}"))
                })?;
                if !parsed_f.is_finite() || parsed_f < 0.0 || parsed_f.abs() >= 9.9e36 {
                    return Err(Fluke5790AError::Parse(format!(
                        "MEAS? non-finite or invalid frequency `{reply}`"
                    )));
                }
                parsed_f
            };
            let status = parts
                .next()
                .unwrap_or("7")
                .trim()
                .parse::<u8>()
                .unwrap_or(7);

            if status == 0 || (status == 3 && start.elapsed() > Duration::from_secs(4)) {
                let mut uncert = None;
                let mut aux_link_fault = false;
                match self.link.query("UNCERT?", query_t) {
                    Ok(u_reply) => {
                        if let Some(ppm_tok) = u_reply.split(',').next() {
                            if let Ok(u) = ppm_tok.trim().parse::<f64>() {
                                if u > 0.0 && u.is_finite() {
                                    uncert = Some(u);
                                }
                            }
                        }
                    }
                    Err(_) => {
                        aux_link_fault = true;
                    }
                }
                let abs_v = v.abs();
                if !aux_link_fault && uncert.is_none() && abs_v >= FLUKE_5790A_MIN_MEASURABLE_V {
                    let active_inp = self
                        .live_state
                        .as_ref()
                        .map(|s| s.active_input.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "INPUT2".to_string());
                    match self.link.query(
                        &format!("CAL_SPEC? {active_inp},{abs_v:.8},{f:.4}"),
                        query_t,
                    ) {
                        Ok(spec_reply) => {
                            if let Some(ppm_tok) = spec_reply.split(',').next() {
                                if let Ok(u) = ppm_tok.trim().parse::<f64>() {
                                    if u > 0.0 && u.is_finite() {
                                        uncert = Some(u);
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            aux_link_fault = true;
                        }
                    }
                    // Fallback to 1 kHz AC midband spec if CAL_SPEC? at 0 Hz returns 0 on DC
                    if !aux_link_fault
                        && uncert.is_none()
                        && f == 0.0
                        && !active_inp.eq_ignore_ascii_case("SHUNT")
                    {
                        match self.link.query(
                            &format!("CAL_SPEC? {active_inp},{abs_v:.8},1000.0"),
                            query_t,
                        ) {
                            Ok(spec_ac) => {
                                if let Some(ppm_tok) = spec_ac.split(',').next() {
                                    if let Ok(u) = ppm_tok.trim().parse::<f64>() {
                                        if u > 0.0 && u.is_finite() {
                                            uncert = Some(u);
                                        }
                                    }
                                }
                            }
                            Err(_) => {
                                aux_link_fault = true;
                            }
                        }
                    }
                }
                if aux_link_fault {
                    // Do not leave a VXI-11 session poisoned with `desync_suspected` after a
                    // best-effort UNCERT?/CAL_SPEC? timeout; recover the link immediately.
                    let _ = self.clear_and_resync();
                }
                if let Some(st) = &mut self.live_state {
                    if !aux_link_fault {
                        st.state_certainty = HardwareStateCertainty::Verified;
                    }
                    st.latest_volts = v;
                    st.latest_freq_hz = f;
                    st.status_code = status;
                    st.live_uncert_ppm = uncert;
                    st.updated_at = Utc::now();
                }
                return Ok(Fluke5790AReading {
                    volts: v,
                    freq_hz: f,
                    status,
                    uncert_ppm: uncert,
                });
            }

            if status == 3 || status == 4 {
                if start.elapsed() > query_t {
                    return Err(Fluke5790AError::Parse(format!(
                        "Timeout waiting for Fluke 5790A thermal converter to settle (status={status})"
                    )));
                }
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }

            if status == 5 {
                let nominal_above_floor = self
                    .last_commanded_nominal_v
                    .is_some_and(|nom| nom >= FLUKE_5790A_MIN_MEASURABLE_V);
                if nominal_above_floor && underrange_retries < 3 && start.elapsed() < query_t {
                    underrange_retries += 1;
                    let delay = if self.is_simulated_endpoint() {
                        Duration::from_millis(5)
                    } else {
                        Duration::from_millis(500)
                    };
                    std::thread::sleep(delay);
                    continue;
                }
                let range_v = self
                    .live_state
                    .as_ref()
                    .map(|s| s.active_range_v)
                    .unwrap_or(0.0022);
                return Err(Fluke5790AError::Underrange {
                    volts: v,
                    range_v,
                    range_label: format_5790a_range_label(range_v),
                });
            }

            let desc = match status {
                1 => "frequency underrange",
                2 => "frequency overrange",
                6 => "input overrange (HHHHHHHH)",
                _ => "invalid measurement (--------)",
            };
            return Err(Fluke5790AError::Parse(format!(
                "Fluke 5790A measurement status {status} ({desc})"
            )));
        }
    }
}
