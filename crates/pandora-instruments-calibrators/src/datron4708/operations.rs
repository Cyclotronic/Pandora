//! Datron 4708 / 4808 output programming, verified readback and live state snapshot.

use super::{
    datron_range_lsb_exp10, format_datron_m_for_range, parse_datron_value_and_legend,
    validate_datron_output_limits, Datron4708Driver, DatronError, DatronFunction, DatronLiveState,
    DatronStatusWord, DatronStbDecoded,
};
use chrono::Utc;
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Structured output programming request for `Datron4708Driver::program_and_verify_output()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronOutputRequest {
    pub function: DatronFunction,
    pub range_code: u8,
    /// Explicit amplitude (`M<val>`). Omit in `F4` Resistance to source cardinal `A1` / `A0`.
    pub amplitude: Option<f64>,
    /// Optional cardinal selector (`0` = Zero `A0`, `1` = `+FS` `A1`, `2` = `-FS` `A2`).
    pub cardinal: Option<u8>,
    pub frequency_hz: Option<f64>,
    pub remote_sense: bool,
    pub remote_guard: bool,
    pub override_hv_delay: bool,
    pub engage_output: bool,
}

impl DatronOutputRequest {
    pub fn dcv(range_code: u8, volts: f64, remote_sense: bool, engage_output: bool) -> Self {
        Self {
            function: DatronFunction::DcVolts,
            range_code,
            amplitude: Some(volts),
            cardinal: None,
            frequency_hz: None,
            remote_sense,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn acv(
        range_code: u8,
        volts_rms: f64,
        freq_hz: f64,
        remote_sense: bool,
        engage_output: bool,
    ) -> Self {
        Self {
            function: DatronFunction::AcVolts,
            range_code,
            amplitude: Some(volts_rms),
            cardinal: None,
            frequency_hz: Some(freq_hz),
            remote_sense,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn dci(range_code: u8, amps: f64, engage_output: bool) -> Self {
        Self {
            function: DatronFunction::DcCurrent,
            range_code,
            amplitude: Some(amps),
            cardinal: None,
            frequency_hz: None,
            remote_sense: false,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn aci(range_code: u8, amps_rms: f64, freq_hz: f64, engage_output: bool) -> Self {
        Self {
            function: DatronFunction::AcCurrent,
            range_code,
            amplitude: Some(amps_rms),
            cardinal: None,
            frequency_hz: Some(freq_hz),
            remote_sense: false,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn resistance_cardinal(
        range_code: u8,
        zero_short_a0: bool,
        remote_sense: bool,
        engage_output: bool,
    ) -> Self {
        Self {
            function: DatronFunction::Resistance,
            range_code,
            amplitude: None,
            cardinal: Some(if zero_short_a0 { 0 } else { 1 }),
            frequency_hz: None,
            remote_sense,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    /// Returns `true` when Datron hardware requires `O1=` to be sent as a separate command string
    /// (`> 110 V` DC, `> 75 V` AC, or `R8` `1000 V` range on `F0`/`F1`).
    pub fn requires_two_step_hv(&self) -> bool {
        let mag = self.amplitude.unwrap_or(0.0).abs();
        match self.function {
            DatronFunction::DcVolts => {
                self.range_code == 8
                    || mag > 110.0
                    || (self.range_code == 7 && matches!(self.cardinal, Some(1 | 2)) && mag > 110.0)
            }
            DatronFunction::AcVolts => {
                self.range_code == 8
                    || mag > 75.0
                    || (self.range_code >= 7 && matches!(self.cardinal, Some(1 | 2)))
            }
            _ => false,
        }
    }
}

/// Verified output state and true readback value (`V0=`) returned by `program_and_verify_output()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronVerifiedOutput {
    /// Parsed `V0=` value (in `F4` Resistance, the true calibrated cardinal value stored in NVM!).
    pub readback_value: f64,
    pub readback_unit: String,
    pub frequency_hz: Option<f64>,
    pub status: DatronStatusWord,
    pub stb: DatronStbDecoded,
    pub used_two_step_hv: bool,
}

impl<'a, S: GpibSession + ?Sized> Datron4708Driver<'a, S> {
    const fn datron_s1_allowed(func: DatronFunction, range_code: u8) -> bool {
        match func {
            DatronFunction::Resistance => true,
            // On 4808/4708 DCV, remote sense (`S1=`) is supported ONLY on `R5..R7` (`1 V..200 V`).
            // Never send `S1=` on `R8` (`1000 V` HV DCV).
            DatronFunction::DcVolts => range_code >= 5 && range_code <= 7,
            // On 4808/4708 ACV, remote sense (`S1=`) is supported ONLY on `1 V` (`R5`) and `10 V` (`R6`).
            // Sending `S1=` on `R7` (`100 V`) or `R8` (`1000 V`) HV ACV forces the 4808 down to `R6`!
            DatronFunction::AcVolts => range_code >= 5 && range_code <= 6,
            DatronFunction::DcCurrent | DatronFunction::AcCurrent => false,
        }
    }

    /// Programs function, range, and sense (`S0=`/`S1=`) while in `O0=` standby.
    /// Returns `(effective_remote_sense, range_latched)`. When entering `R8` (1000 V) on some
    /// 4808 firmware revisions, `V2=` may remain on `R7` until an amplitude `M<val>=` is written;
    /// in that case `range_latched` is returned as `false` so `program_and_verify_output` can
    /// follow through with `M<val>=` / `F0R8M<val>=` before verifying final `V2=`.
    pub(super) fn write_sense_and_range_in_o0(
        &mut self,
        cur_func: DatronFunction,
        cur_range: u8,
        cur_remote_sense: bool,
        target_func: DatronFunction,
        target_range: u8,
        remote_sense: bool,
    ) -> Result<(bool, bool), DatronError> {
        let allow_s1 = Self::datron_s1_allowed(target_func, target_range);
        let eff_sense = remote_sense && allow_s1;
        let fxrx = format!("F{}R{}=", target_func.code(), target_range);
        let bare_rx = format!("R{target_range}=");
        if cur_func != target_func {
            // Combine `FxRx=` in one command string so the 4808/4708 transitions function and range
            // atomically (sending bare `F2=` while on `R6..R8` DCV is rejected by 4808 firmware).
            if !eff_sense {
                if cur_remote_sense {
                    self.write_single_r2d2("S0=")?;
                    self.post_program_settle_delay();
                }
                self.write_single_r2d2(&fxrx)?;
            } else {
                self.write_single_r2d2(&fxrx)?;
                if !cur_remote_sense {
                    self.write_single_r2d2("S1=")?;
                }
            }
            let settle_ms = if target_range >= 8 { 400 } else { 120 };
            if !self.is_simulated() {
                std::thread::sleep(Duration::from_millis(settle_ms));
            }
            let mut post_f = self.query_status_v2()?;
            if post_f.function != target_func {
                let _ = self.write_single_r2d2("O0=");
                let opt_hint = match target_func {
                    DatronFunction::DcCurrent | DatronFunction::AcCurrent => {
                        " (Error 3: verify Option 40 Current Converter on 4808 / Option 30 on 4708 is installed)"
                    }
                    DatronFunction::AcVolts => " (Error 3: verify Option 20 AC Voltage is installed)",
                    DatronFunction::Resistance => {
                        " (Error 3: verify Option 50 Resistance on 4808 / Option 30 on 4708 is installed)"
                    }
                    DatronFunction::DcVolts => " (verify Option 10 DC Voltage is installed)",
                };
                return Err(DatronError::Protocol(format!(
                    "Datron stayed in {:?} after {fxrx}{opt_hint}",
                    post_f.function
                )));
            }
            // Verify target range latched (especially R8 1000 V HV range on 4808).
            let mut latched = post_f.range_code == target_range;
            for attempt in 0..2 {
                if latched {
                    break;
                }
                // Try standalone `R8=` first when already in target_func, then `FxRx=`.
                let retry_cmd = if attempt == 0 { &bare_rx } else { &fxrx };
                self.write_single_r2d2(retry_cmd)?;
                if eff_sense {
                    self.write_single_r2d2("S1=")?;
                }
                if !self.is_simulated() {
                    std::thread::sleep(Duration::from_millis(if target_range >= 8 {
                        400
                    } else {
                        200
                    }));
                }
                post_f = self.query_status_v2()?;
                latched = post_f.range_code == target_range;
                if !latched && attempt == 1 {
                    if target_range >= 8 {
                        // Allow caller to send `M<val>=` / `R8=` + `M<val>=` before declaring mismatch.
                        return Ok((eff_sense, false));
                    }
                    let stb_note = self
                        .serial_poll()
                        .map(|s| format!(", STB=0x{:02X}", s.raw))
                        .unwrap_or_default();
                    let _ = self.write_single_r2d2("O0=");
                    return Err(DatronError::Protocol(format!(
                        "Datron range mismatch after {fxrx}: expected R{target_range}, got R{} ({}{stb_note})",
                        post_f.range_code, post_f.raw
                    )));
                }
            }
            Ok((eff_sense, latched))
        } else if cur_range != target_range {
            if !eff_sense {
                // Only send `S0=` when remote sense is actually active (avoids redundant `S0=`
                // immediately prior to `F0R8=` on 4808 firmware).
                if cur_remote_sense {
                    self.write_single_r2d2("S0=")?;
                    if cur_func == DatronFunction::Resistance {
                        // On Datron 4708/4808 F4 Resistance, dropping from 4W (`S1=`) to 2W (`S0=`)
                        // switches the sense/guard relay bank before range switching; wait for
                        // `V2=` to confirm `S0` settled so the subsequent range command (`R8=`
                        // 10 MΩ) never collides with an in-flight sense relay transition.
                        if !self.is_simulated() {
                            std::thread::sleep(Duration::from_millis(250));
                        }
                        let _ = self.query_status_v2();
                    } else {
                        self.post_program_settle_delay();
                    }
                }
                // Already in `F4` Resistance: send bare `R<n>=` so firmware switches range
                // directly without re-running the full `F4` function-entry relay cycle.
                if cur_func == DatronFunction::Resistance {
                    self.write_single_r2d2(&bare_rx)?;
                } else {
                    self.write_single_r2d2(&fxrx)?;
                }
            } else if Self::datron_s1_allowed(cur_func, cur_range) {
                if !cur_remote_sense {
                    self.write_single_r2d2("S1=")?;
                    self.post_program_settle_delay();
                }
                self.write_single_r2d2(&fxrx)?;
            } else {
                // Current range does not accept `S1=` (e.g. stepping up from `<= 100 mV` or down from `HV ACV`);
                // select `FxRx=` first and then `S1=` immediately before `M...=` while still in `O0=`.
                self.write_single_r2d2(&fxrx)?;
                self.write_single_r2d2("S1=")?;
            }
            // Wait for range relays (especially R8 1000 V HV range) to latch and verify via V2=,
            // cascading to standalone `R<n>=` and then `FxRx=` before falling through for R8.
            let settle_ms = if target_range >= 8 { 400 } else { 200 };
            for attempt in 0..3 {
                if !self.is_simulated() {
                    std::thread::sleep(Duration::from_millis(settle_ms));
                }
                let post_r = self.query_status_v2()?;
                if post_r.function == target_func && post_r.range_code == target_range {
                    return Ok((eff_sense, true));
                }
                if attempt == 0 {
                    // Try standalone `R<n>=` (without `F<n>`) while already in `target_func`.
                    self.write_single_r2d2(&bare_rx)?;
                    if eff_sense {
                        self.write_single_r2d2("S1=")?;
                    }
                } else if attempt == 1 {
                    self.write_single_r2d2(&fxrx)?;
                    if eff_sense {
                        self.write_single_r2d2("S1=")?;
                    }
                } else {
                    if target_range >= 8 {
                        // On 4808 firmware where `R8` does not latch in `O0=` until amplitude `M<val>=`
                        // is written, defer final mismatch check until after amplitude programming.
                        return Ok((eff_sense, false));
                    }
                    let stb_note = self
                        .serial_poll()
                        .map(|s| format!(", STB=0x{:02X}", s.raw))
                        .unwrap_or_default();
                    let _ = self.write_single_r2d2("O0=");
                    return Err(DatronError::Protocol(format!(
                        "Datron range mismatch after {fxrx}: expected R{target_range}, got R{} ({}{stb_note})",
                        post_r.range_code, post_r.raw
                    )));
                }
            }
            Ok((eff_sense, true))
        } else {
            // Same function and same range: only assert sense (`S0=` / `S1=`) if it actually changed.
            if cur_remote_sense != eff_sense {
                self.write_single_r2d2(if eff_sense { "S1=" } else { "S0=" })?;
            }
            Ok((eff_sense, true))
        }
    }

    /// Safely places the Datron 4708 / 4808 in `O0=` Standby and pre-selects the upcoming
    /// function and range (`F<func>R<range>=`) without energizing the output so the physical
    /// front-panel display shows the active mode while waiting at an operator wiring gate.
    pub fn preselect_mode_in_standby(
        &mut self,
        target_func: DatronFunction,
        target_range: u8,
    ) -> Result<DatronStatusWord, DatronError> {
        let pre = self.standby()?;
        if pre.function != target_func || pre.range_code != target_range {
            let cmd = format!("F{}R{}=", target_func.code(), target_range);
            self.write_single_r2d2(&cmd)?;
            if !self.is_simulated() {
                std::thread::sleep(Duration::from_millis(120));
            }
            let st = self.query_status_v2()?;
            if st.operate {
                return self.standby();
            }
            return Ok(st);
        }
        Ok(pre)
    }

    /// Programs function, range, sense (`S0`/`S1`), guard (`G0`/`G1`), amplitude (`M` or `A0..A2`),
    /// and frequency (`H`) using strictly unchained individual `=` commands (required by 4808 firmware),
    fn post_program_settle_delay(&self) {
        if !self.is_simulated() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Reprograms amplitude (`M...=`) and frequency (`H...=`) live in `O1=` without dropping to
    /// `O0=` Standby when the Datron is already live on the exact same function, range, sense,
    /// and guard. On range/function/sense/guard changes or when not yet operating, falls back
    /// to the full `O0=` Standby -> program -> `O1=` sequence in [`Self::program_and_verify_output`].
    pub fn program_and_verify_output_live_if_same_range(
        &mut self,
        req: &DatronOutputRequest,
    ) -> Result<DatronVerifiedOutput, DatronError> {
        validate_datron_output_limits(
            self.detected_model,
            req.function,
            req.range_code,
            req.amplitude,
            req.frequency_hz,
        )?;
        let pre_status = self.query_status_v2()?;
        let eff_sense = req.remote_sense && Self::datron_s1_allowed(req.function, req.range_code);
        let can_stay_live = req.engage_output
            && pre_status.operate
            && pre_status.function == req.function
            && pre_status.range_code == req.range_code
            && pre_status.remote_sense == eff_sense
            && pre_status.remote_guard == req.remote_guard
            && matches!(
                req.function,
                DatronFunction::AcVolts | DatronFunction::AcCurrent
            );
        if !can_stay_live {
            return self.program_and_verify_output(req);
        }

        let mut gate_preview = format!("O1F{}R{}", req.function.code(), req.range_code);
        let formatted_amp = if let Some(amp) = req.amplitude {
            if !amp.is_finite() {
                return Err(DatronError::InvalidParameter(
                    "non-finite Datron amplitude".into(),
                ));
            }
            let m_str = format_datron_m_for_range(req.function, req.range_code, amp);
            gate_preview.push_str(&format!("M{m_str}"));
            Some(m_str)
        } else {
            None
        };
        if let Some(freq) = req.frequency_hz {
            if !freq.is_finite() || freq <= 0.0 {
                return Err(DatronError::InvalidParameter(format!(
                    "invalid Datron AC frequency `{freq}` Hz"
                )));
            }
            gate_preview.push_str(&format!("H{freq:.1}"));
        }
        gate_preview.push('=');
        pandora_transport::gate::check_gate(&gate_preview, self.session.gate_mode())?;

        if let Some(ref m_str) = formatted_amp {
            self.write_single_r2d2(&format!("M{m_str}="))?;
            self.post_program_settle_delay();
        }
        if let Some(freq) = req.frequency_hz {
            self.write_single_r2d2(&format!("H{freq:.1}="))?;
            self.post_program_settle_delay();
        }
        let stb = self.verify_stb_clean(&gate_preview)?;
        let status = self.query_status_v2()?;
        if !status.operate || status.function != req.function || status.range_code != req.range_code
        {
            return self.program_and_verify_output(req);
        }
        let (readback_value, readback_unit) = self.query_output_v0()?;
        let frequency_hz = {
            let v1_raw = self.session.query("V1=", self.timeout)?;
            let (f_val, _) = parse_datron_value_and_legend(&v1_raw)?;
            if !(0.0..=1.1e6).contains(&f_val) || f_val == 0.0 {
                return Err(DatronError::Protocol(format!(
                    "Datron V1= frequency readback out of range: {f_val} Hz ({v1_raw:?})"
                )));
            }
            Some(f_val)
        };
        Ok(DatronVerifiedOutput {
            readback_value,
            readback_unit,
            frequency_hz,
            status,
            stb,
            used_two_step_hv: false,
        })
    }

    /// Reprograms a live ACV output to `1 mV @ 1 kHz` keep-alive on the current range without
    /// returning to `O0=` standby. Falls back to `standby()` if not currently live in ACV.
    pub fn keep_alive_1mv_1khz_same_range(&mut self) -> Result<DatronStatusWord, DatronError> {
        let pre = self.query_status_v2()?;
        if !pre.operate || pre.function != DatronFunction::AcVolts {
            return self.standby();
        }
        let m_str = format_datron_m_for_range(DatronFunction::AcVolts, pre.range_code, 0.001);
        let gate_preview = format!("O1F1R{}M{m_str}H1000.0=", pre.range_code);
        pandora_transport::gate::check_gate(&gate_preview, self.session.gate_mode())?;
        self.write_single_r2d2(&format!("M{m_str}="))?;
        self.post_program_settle_delay();
        self.write_single_r2d2("H1000.0=")?;
        self.post_program_settle_delay();
        let _ = self.verify_stb_clean(&gate_preview)?;
        self.query_status_v2()
    }

    /// executes `O1=` in its own bus transaction after setup, verifies `V2=` & `serial_poll()`,
    /// and returns the actual `V0=` readback (including true calibrated cardinal resistance in `F4`!).
    pub fn program_and_verify_output(
        &mut self,
        req: &DatronOutputRequest,
    ) -> Result<DatronVerifiedOutput, DatronError> {
        validate_datron_output_limits(
            self.detected_model,
            req.function,
            req.range_code,
            req.amplitude,
            req.frequency_hz,
        )?;
        let two_step_hv = req.engage_output && req.requires_two_step_hv();

        // Pre-validate the full logical state against WriteGate safety envelopes BEFORE touching the bus!
        let mut gate_preview = format!("O0F{}R{}", req.function.code(), req.range_code);
        let formatted_amp = if let Some(card) = req.cardinal {
            if card > 2 {
                return Err(DatronError::InvalidParameter(format!(
                    "invalid Datron cardinal code A{card}"
                )));
            }
            gate_preview.push_str(&format!("A{card}"));
            None
        } else if let Some(amp) = req.amplitude {
            if !amp.is_finite() {
                return Err(DatronError::InvalidParameter(
                    "non-finite Datron amplitude".into(),
                ));
            }
            let m_str = format_datron_m_for_range(req.function, req.range_code, amp);
            gate_preview.push_str(&format!("M{m_str}"));
            Some(m_str)
        } else if req.function == DatronFunction::Resistance {
            gate_preview.push_str("A1");
            None
        } else {
            None
        };
        if let Some(freq) = req.frequency_hz {
            if !freq.is_finite() || freq <= 0.0 {
                return Err(DatronError::InvalidParameter(format!(
                    "invalid Datron AC frequency `{freq}` Hz"
                )));
            }
            gate_preview.push_str(&format!("H{freq:.1}"));
        }
        gate_preview.push('=');
        pandora_transport::gate::check_gate(&gate_preview, self.session.gate_mode())?;

        // 1. Enter `O0=` standby and wait via `V2=` until the ~800 ms relay/opto-link `O0`
        //    transition completes before sending `F`, `S`, `R`, or `M`.
        let pre_status = self.standby()?;

        // 2. Guard selection in `O0=`
        if req.remote_guard {
            self.write_single_r2d2("G1=")?;
        } else if pre_status.remote_guard {
            self.write_single_r2d2("G0=")?;
        }

        // 3. Combined `FxRx=` function+range selection + Local/Remote Sense (`S0=` / `S1=`) in `O0=`.
        //    Skips redundant `FxRx=` on same-function same-range sweeps (e.g. DCV Linearity) so the
        //    main register is not reset between steps.
        let range_or_func_changed =
            pre_status.function != req.function || pre_status.range_code != req.range_code;
        self.last_range_switch_delay_applied = false;
        let (_eff_sense, range_latched) = self.write_sense_and_range_in_o0(
            pre_status.function,
            pre_status.range_code,
            pre_status.remote_sense,
            req.function,
            req.range_code,
            req.remote_sense,
        )?;

        if req.override_hv_delay {
            self.write_single_r2d2("D1=")?;
        }

        // 5. Cardinal (`A0..A2`) or range-LSB-quantized Amplitude (`M...=`), then `H<hz>=`
        if let Some(card) = req.cardinal {
            self.write_single_r2d2(&format!("A{card}="))?;
            self.post_program_settle_delay();
        } else if let Some(ref m_str) = formatted_amp {
            if !range_latched && req.range_code >= 8 {
                // On 4808 firmware where `F0R8=` alone leaves `V2=` on `R7`, send combined
                // `F<f>R<r>M<val>=` so the 1000 V range and amplitude latch atomically.
                self.write_single_r2d2(&format!(
                    "F{}R{}M{m_str}=",
                    req.function.code(),
                    req.range_code
                ))?;
                if !self.is_simulated() {
                    std::thread::sleep(Duration::from_millis(400));
                }
                let post_m = self.query_status_v2()?;
                if post_m.range_code != req.range_code {
                    // One final standalone `R8=` + `M<val>=` fallback.
                    self.write_single_r2d2(&format!("R{}=", req.range_code))?;
                    self.post_program_settle_delay();
                    self.write_single_r2d2(&format!("M{m_str}="))?;
                    if !self.is_simulated() {
                        std::thread::sleep(Duration::from_millis(400));
                    }
                }
            } else {
                self.write_single_r2d2(&format!("M{m_str}="))?;
                self.post_program_settle_delay();
            }
        } else if req.function == DatronFunction::Resistance {
            self.write_single_r2d2("A1=")?;
            self.post_program_settle_delay();
        }

        if let Some(freq) = req.frequency_hz {
            if matches!(
                req.function,
                DatronFunction::AcVolts | DatronFunction::AcCurrent
            ) {
                self.write_single_r2d2(&format!("H{freq:.1}="))?;
                self.post_program_settle_delay();
            }
        }

        let mut stb = self.verify_stb_clean(&gate_preview)?;

        // 6. Engage `O1=` as its own dedicated command transaction.
        //    Apply a mandatory 4 s settle delay whenever range or function changed before enabling output,
        //    and always allow a brief post-SPOLL settle window before issuing `O1=` on real hardware.
        if req.engage_output {
            if range_or_func_changed {
                self.last_range_switch_delay_applied = true;
                if !self.is_simulated() {
                    std::thread::sleep(super::POST_RANGE_SWITCH_PRE_OPERATE_DELAY);
                }
            } else {
                self.post_program_settle_delay();
            }
            if two_step_hv && !req.override_hv_delay && !self.is_simulated() {
                std::thread::sleep(Duration::from_millis(3200));
            }
            self.write_single_r2d2("O1=")?;
            self.post_program_settle_delay();
            stb = self.verify_stb_clean("O1= output engage")?;
        }

        let mut status = self.query_status_v2()?;
        // On 4808 hardware with `D0` safety delay active on >=10 V / HV ranges, re-assert `O1=` after delay if still `O0`
        if req.engage_output && !status.operate && !self.is_simulated() {
            std::thread::sleep(Duration::from_millis(3200));
            self.write_single_r2d2("O1=")?;
            stb = self.verify_stb_clean("O1= post-delay engage")?;
            status = self.query_status_v2()?;
        }

        if status.function != req.function {
            return Err(DatronError::Protocol(format!(
                "Datron function mismatch: expected {:?}, got {:?} (V2={}, STB=0x{:02X})",
                req.function, status.function, status.raw, stb.raw
            )));
        }
        if status.range_code != req.range_code {
            return Err(DatronError::Protocol(format!(
                "Datron range mismatch: expected R{}, got R{} (V2={}, STB=0x{:02X})",
                req.range_code, status.range_code, status.raw, stb.raw
            )));
        }
        if status.operate != req.engage_output {
            return Err(DatronError::Protocol(format!(
                "Datron operate mismatch: expected O{}, got O{} (V2={})",
                u8::from(req.engage_output),
                u8::from(status.operate),
                status.raw
            )));
        }

        // 7. Query `V0=` and verify output register updated to requested amplitude
        let (readback_value, readback_unit) = self.query_output_v0()?;
        if let Some(target_amp) = req.amplitude {
            if req.function != DatronFunction::Resistance {
                let lsb = datron_range_lsb_exp10(req.function, req.range_code)
                    .map(|e| 10_f64.powi(e))
                    .unwrap_or(1e-6);
                let tol = (target_amp.abs() * 1e-4).max(lsb * 4.0).max(1e-7);
                if (readback_value - target_amp).abs() > tol {
                    let _ = self.standby();
                    return Err(DatronError::Protocol(format!(
                        "Datron V0= output readback mismatch: requested {target_amp}, got {readback_value} {readback_unit}"
                    )));
                }
            }
        }

        let frequency_hz = if matches!(
            req.function,
            DatronFunction::AcVolts | DatronFunction::AcCurrent
        ) {
            let v1_raw = self.session.query("V1=", self.timeout)?;
            let (f_val, _) = parse_datron_value_and_legend(&v1_raw)?;
            if !(0.0..=1.1e6).contains(&f_val) || f_val == 0.0 {
                return Err(DatronError::Protocol(format!(
                    "Datron V1= frequency readback out of range: {f_val} Hz ({v1_raw:?})"
                )));
            }
            Some(f_val)
        } else {
            None
        };

        Ok(DatronVerifiedOutput {
            readback_value,
            readback_unit,
            frequency_hz,
            status,
            stb,
            used_two_step_hv: two_step_hv,
        })
    }

    /// Queries internal specification tolerance `(rel_pu, lower_limit, upper_limit)` for
    /// `interval_idx` (`0` = `24h`, `1` = `90d`, `2` = `1y`) via `P0..P2` and `U0..U5`.
    pub fn query_spec_limits(&mut self, interval_idx: u8) -> Result<(f64, f64, f64), DatronError> {
        if interval_idx > 2 {
            return Err(DatronError::InvalidParameter(format!(
                "Datron spec interval index {interval_idx} out of range 0..=2"
            )));
        }
        let p_raw = self
            .session
            .query(&format!("P{interval_idx}="), self.timeout)?;
        let u_lo_raw = self
            .session
            .query(&format!("U{interval_idx}="), self.timeout)?;
        let u_hi_raw = self
            .session
            .query(&format!("U{}=", interval_idx + 3), self.timeout)?;
        let (rel_pu, _) = parse_datron_value_and_legend(&p_raw)?;
        let (lo, _) = parse_datron_value_and_legend(&u_lo_raw)?;
        let (hi, _) = parse_datron_value_and_legend(&u_hi_raw)?;
        if !(0.0..=1.0).contains(&rel_pu) {
            return Err(DatronError::Protocol(format!(
                "Datron P{interval_idx}= relative uncertainty out of range [0, 1]: {rel_pu:E}"
            )));
        }
        if lo.abs() > 1.0e10 || hi.abs() > 1.0e10 || lo > hi {
            return Err(DatronError::Protocol(format!(
                "Datron U{interval_idx}/U{} limit readback out of range: [{lo:E}, {hi:E}]",
                interval_idx + 3
            )));
        }
        Ok((rel_pu, lo, hi))
    }

    /// Captures a complete `DatronLiveState` telemetry snapshot for GUI display.
    pub fn snapshot_live_state(&mut self) -> Result<DatronLiveState, DatronError> {
        let id = self.identify()?;
        let (output_value, output_unit) = self.query_output_v0()?;
        let frequency_hz = if matches!(
            id.status_v2.function,
            DatronFunction::AcVolts | DatronFunction::AcCurrent
        ) {
            let v1 = self.session.query("V1=", self.timeout)?;
            parse_datron_value_and_legend(&v1).ok().map(|(f, _)| f)
        } else {
            None
        };
        let stb = self.serial_poll()?;

        Ok(DatronLiveState {
            updated_at: Utc::now(),
            model: id.model,
            firmware_v3: id.firmware_v3,
            cal_message_x8: id.cal_message_x8,
            operate: id.status_v2.operate,
            high_voltage_active: stb.high_voltage_active,
            function: id.status_v2.function,
            range_code: id.status_v2.range_code,
            autorange: id.status_v2.autorange,
            output_value,
            output_unit,
            frequency_hz,
            remote_sense: id.status_v2.remote_sense,
            remote_guard: id.status_v2.remote_guard,
            cal_enabled_w1: id.status_v2.cal_enabled_w1,
            stb,
        })
    }
}
