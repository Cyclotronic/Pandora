//! Datron 4708 / 4808 calibration store backup, autocalibration and standby self-diagnostics.

use super::{
    format_datron_m_for_range, strip_cr_lf, Datron4708Driver, DatronError, DatronFunction,
    DatronModel, DatronOutputRequest, DatronResistanceRangeBase, DatronStatusWord,
    DatronStbDecoded,
};
use chrono::{DateTime, Utc};
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Per-(function, range) dump of non-volatile calibration stores `X0..X6`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatronCalStoreEntry {
    pub function: DatronFunction,
    pub range_code: u8,
    pub x0_zero_cal: String,
    pub x1_gain_cal: String,
    pub x2_std_factor: String,
    pub x3_zero_off: String,
    pub x4_gain_off: String,
    pub x5_linearity: String,
    pub x6_ref_div: String,
}

/// Complete calibration NVM backup manifest across all active functions/ranges + `X8` stamp,
/// sealed with a FIPS 180-4 SHA-256 hex digest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronCalBackupManifest {
    pub captured_at: DateTime<Utc>,
    pub model: DatronModel,
    pub firmware_v3: String,
    pub cal_message_x8: String,
    pub resistance_base: DatronResistanceRangeBase,
    pub entries: Vec<DatronCalStoreEntry>,
    pub sha256_hex: String,
}

impl DatronCalBackupManifest {
    pub fn compute_canonical_sha256(
        model: DatronModel,
        firmware_v3: &str,
        cal_message_x8: &str,
        resistance_base: DatronResistanceRangeBase,
        entries: &[DatronCalStoreEntry],
    ) -> String {
        let mut buf = String::with_capacity(entries.len() * 96 + 128);
        buf.push_str(&format!(
            "MODEL={}\nFW={}\nX8={}\nRBASE={:?}\n",
            model.short_name(),
            firmware_v3.trim(),
            cal_message_x8,
            resistance_base
        ));
        for e in entries {
            buf.push_str(&format!(
                "F{}R{}:X0={}|X1={}|X2={}|X3={}|X4={}|X5={}|X6={}\n",
                e.function.code(),
                e.range_code,
                e.x0_zero_cal.trim(),
                e.x1_gain_cal.trim(),
                e.x2_std_factor.trim(),
                e.x3_zero_off.trim(),
                e.x4_gain_off.trim(),
                e.x5_linearity.trim(),
                e.x6_ref_div.trim(),
            ));
        }
        sha256_hex(buf.as_bytes())
    }

    /// Recomputes the canonical SHA-256 digest and verifies it matches `self.sha256_hex`.
    pub fn verify_integrity(&self) -> bool {
        let expected = Self::compute_canonical_sha256(
            self.model,
            &self.firmware_v3,
            &self.cal_message_x8,
            self.resistance_base,
            &self.entries,
        );
        expected.eq_ignore_ascii_case(&self.sha256_hex)
    }
}

/// Section 8 range-by-range autocalibration action executed by `Datron4708Driver::run_autocal_step()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DatronAutocalStepRequest {
    /// Sends `O0W1=` and verifies rear `RUN / CALIBRATION ENABLE` switch is in `ENABLE` (`W1` in `V2=`).
    EnableCalMode,
    /// Transfers the external `10 V` master reference via `C2=` (`STD`), optionally entering its exact value via `M<val>C1=`.
    MasterStandardTransfer { true_10v_reference: Option<f64> },
    /// Performs `C3=` (`±0` / Precal zero) on the specified `(function, range_code)`.
    ZeroPrecal {
        function: DatronFunction,
        range_code: u8,
        remote_sense: bool,
    },
    /// Performs full-scale gain/characterization calibration (`C1=` `SET` non-nominal value + `C0=` `CAL`).
    GainCalibrate {
        function: DatronFunction,
        range_code: u8,
        negative_polarity: bool,
        true_standard_value: Option<f64>,
        frequency_hz: Option<f64>,
        remote_sense: bool,
    },
    /// Triggers `C4=` (DC Coarse Linearity) or `C5=` (DC Fine Linearity) on the specified DCV range.
    DcLinearity { range_code: u8, coarse: bool },
    /// Writes the 16-character non-volatile Aide-Memoire calibration date/stamp (`I<16char>=`) and verifies `X8=`.
    StampAideMemoire { message_16: String },
    /// Safely drops output to `O0` and exits calibration mode (`O0W0=`), verifying `W0` in `V2=`.
    DisableCalMode,
}

/// Verified outcome of a single Section 8 autocalibration step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronAutocalStepResult {
    pub step_summary: String,
    pub status_v2: DatronStatusWord,
    pub stb: DatronStbDecoded,
    pub x0_zero_cal: Option<String>,
    pub x1_gain_cal: Option<String>,
    pub x8_stamp: Option<String>,
}

impl<'a, S: GpibSession + ?Sized> Datron4708Driver<'a, S> {
    /// Safely places the standard in `O0` standby, iterates across all active functions and ranges,
    /// reads `X0..X6` calibration stores + `X8` aide-memoire message, and seals a SHA-256 manifest.
    pub fn backup_calibration_stores(&mut self) -> Result<DatronCalBackupManifest, DatronError> {
        let id = self.identify()?;
        let res_base = if id.model.is_ac_only() {
            DatronResistanceRangeBase::R2ToR9
        } else {
            match self.resistance_base {
                Some(b) => b,
                None => self.detect_resistance_range_base()?,
            }
        };
        self.standby()?;

        let dci_ranges: &[u8] = match id.model {
            DatronModel::Datron4808 => &[1, 2, 3, 4, 5, 6],
            DatronModel::Datron4708 => &[1, 2, 3, 4, 5],
            DatronModel::Datron4200A => &[],
        };
        let aci_ranges: &[u8] = match id.model {
            DatronModel::Datron4808 => &[1, 2, 3, 4, 5, 6],
            DatronModel::Datron4708 | DatronModel::Datron4200A => &[1, 2, 3, 4, 5],
        };
        let res_ranges = res_base.all_range_codes();

        let groups: Vec<(DatronFunction, &[u8])> = if id.model.is_ac_only() {
            vec![
                (DatronFunction::AcVolts, &[2, 3, 4, 5, 6, 7, 8]),
                (DatronFunction::AcCurrent, aci_ranges),
            ]
        } else {
            vec![
                (DatronFunction::DcVolts, &[1, 2, 3, 4, 5, 6, 7, 8]),
                (DatronFunction::AcVolts, &[2, 3, 4, 5, 6, 7, 8]),
                (DatronFunction::DcCurrent, dci_ranges),
                (DatronFunction::AcCurrent, aci_ranges),
                (DatronFunction::Resistance, &res_ranges),
            ]
        };

        let mut entries = Vec::with_capacity(38);
        for &(func, ranges) in &groups {
            self.write_single_r2d2("O0=")?;
            for &r in ranges {
                let sel_cmd = format!("O0F{}R{r}=", func.code());
                self.write_single_r2d2(&sel_cmd)?;
                let stb = self.serial_poll()?;
                if stb.syntax_or_option_error || stb.error_mode {
                    // Uninstalled optional range (e.g. Opt 60 10A not fitted): clear, restore framing, and skip cleanly.
                    self.session.clear()?;
                    let _ = self.init_framing_single_tokens();
                    self.write_single_r2d2("O0=")?;
                    continue;
                }

                let x0 = strip_cr_lf(&self.session.query("X0=", self.timeout)?).to_string();
                let x1 = strip_cr_lf(&self.session.query("X1=", self.timeout)?).to_string();
                let x2 = strip_cr_lf(&self.session.query("X2=", self.timeout)?).to_string();
                let x3 = strip_cr_lf(&self.session.query("X3=", self.timeout)?).to_string();
                let x4 = strip_cr_lf(&self.session.query("X4=", self.timeout)?).to_string();
                let x5 = strip_cr_lf(&self.session.query("X5=", self.timeout)?).to_string();
                let x6 = strip_cr_lf(&self.session.query("X6=", self.timeout)?).to_string();

                entries.push(DatronCalStoreEntry {
                    function: func,
                    range_code: r,
                    x0_zero_cal: x0,
                    x1_gain_cal: x1,
                    x2_std_factor: x2,
                    x3_zero_off: x3,
                    x4_gain_off: x4,
                    x5_linearity: x5,
                    x6_ref_div: x6,
                });
            }
        }

        // Restore safe `O0` DCV `10 V` standby using combined `F0R6=`.
        self.write_single_r2d2("O0=")?;
        self.write_single_r2d2("F0R6=")?;
        let _ = self.verify_stb_clean("restore O0=/F0R6= after cal store backup")?;

        let sha256_hex = DatronCalBackupManifest::compute_canonical_sha256(
            id.model,
            &id.firmware_v3,
            &id.cal_message_x8,
            res_base,
            &entries,
        );

        Ok(DatronCalBackupManifest {
            captured_at: Utc::now(),
            model: id.model,
            firmware_v3: id.firmware_v3,
            cal_message_x8: id.cal_message_x8,
            resistance_base: res_base,
            entries,
            sha256_hex,
        })
    }

    /// Executes a Section 8 range-by-range autocalibration step (`W1=`, `C2=` `STD`, `C3=` `±0`,
    /// `C1=` `SET`, `C0=` `CAL`, `C4=`/`C5=` Lin, `I<16char>=`, `W0=`), checking `serial_poll()`
    /// and `V2=` after each bus transaction.
    pub fn run_autocal_step(
        &mut self,
        step: &DatronAutocalStepRequest,
    ) -> Result<DatronAutocalStepResult, DatronError> {
        match step {
            DatronAutocalStepRequest::EnableCalMode => {
                self.write_single_r2d2("O0=")?;
                self.write_single_r2d2("W1=")?;
                let stb = self.serial_poll()?;
                if stb.syntax_or_option_error {
                    self.session.clear()?;
                    let _ = self.init_framing_single_tokens();
                    return Err(DatronError::CalSwitchLocked(
                        "W1= rejected (verify rear RUN / CALIBRATION ENABLE keyswitch is in ENABLE)"
                            .into(),
                    ));
                }
                let status_v2 = self.query_status_v2()?;
                if !status_v2.cal_enabled_w1 {
                    return Err(DatronError::CalSwitchLocked(format!(
                        "W1 not active in V2 status word: {}",
                        status_v2.raw
                    )));
                }
                Ok(DatronAutocalStepResult {
                    step_summary: "Calibration mode enabled (W1)".to_string(),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: None,
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::MasterStandardTransfer { true_10v_reference } => {
                self.ensure_w1_active()?;
                let pre = self.standby()?;
                let _ = self.write_sense_and_range_in_o0(
                    pre.function,
                    pre.range_code,
                    pre.remote_sense,
                    DatronFunction::DcVolts,
                    6,
                    true,
                )?;
                if let Some(ref_v) = *true_10v_reference {
                    let m_str = format_datron_m_for_range(DatronFunction::DcVolts, 6, ref_v);
                    self.write_single_r2d2(&format!("M{m_str}="))?;
                } else {
                    self.write_single_r2d2("A1=")?;
                }
                // Per 4808 Maintenance Handbook §1.2 / 4708 Servicing Handbook §1.5:
                // `C2=` (`STD`) is a preselector that MUST be followed by `O1=` and `C0=` (`CAL`) to execute & store!
                self.write_single_r2d2("C2=")?;
                let _ = self.verify_stb_clean("C2= STD preselector")?;
                self.write_single_r2d2("O1=")?;
                let _ = self.verify_stb_clean("O1= master reference engage")?;
                self.write_single_r2d2("C0=")?;
                let stb = self.verify_stb_clean("C0= execute C2 master reference transfer")?;
                let x2 = strip_cr_lf(&self.session.query("X2=", self.timeout)?).to_string();
                let status_v2 = self.standby()?;
                Ok(DatronAutocalStepResult {
                    step_summary: format!("Master STD transfer complete (X2={})", x2.trim()),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: Some(x2),
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::ZeroPrecal {
                function,
                range_code,
                remote_sense,
            } => {
                self.ensure_w1_active()?;
                if *function == DatronFunction::DcVolts && *range_code == 6 {
                    // 10 V `±0` polarity zero alignment: `F0R6=`, `S..=`, `M+0.0=`, `O1=`, `C3=`, `C0=`, `M-0.0=`, `C0=`, `O0=`
                    let pre = self.standby()?;
                    let _ = self.write_sense_and_range_in_o0(
                        pre.function,
                        pre.range_code,
                        pre.remote_sense,
                        DatronFunction::DcVolts,
                        6,
                        *remote_sense,
                    )?;
                    self.write_single_r2d2("M+0.0=")?;
                    self.write_single_r2d2("O1=")?;
                    let _ = self.verify_stb_clean("O1= +0.0 polarity zero engage")?;
                    self.write_single_r2d2("C3=")?;
                    let _ = self.verify_stb_clean("C3= ±0 polarity zero preselector")?;
                    self.write_single_r2d2("C0=")?;
                    let _ = self.verify_stb_clean("C0= +0.0 polarity zero execute")?;
                    self.write_single_r2d2("M-0.0=")?;
                    self.write_single_r2d2("C0=")?;
                    let stb = self.verify_stb_clean("C0= -0.0 polarity zero execute")?;
                    let x0 = strip_cr_lf(&self.session.query("X0=", self.timeout)?).to_string();
                    let status_v2 = self.standby()?;
                    Ok(DatronAutocalStepResult {
                        step_summary: "Zero alignment C3+C0 (±0) complete on DcVolts R6"
                            .to_string(),
                        status_v2,
                        stb,
                        x0_zero_cal: Some(x0),
                        x1_gain_cal: None,
                        x8_stamp: None,
                    })
                } else {
                    // Routine Range Zero on other DCV (`100 uV..1000 V`), DCI (`R1..R6`), or 2W Resistance (`F4`, `S0=`, `A0=`):
                    // `O0=`, `FxRx=`, `S..=`, `A0=` or `M+0.0=`, if `DcVolts && range_code <= 3` `C1=`, `O1=`, `C0=`, `O0=`
                    let pre = self.standby()?;
                    let _ = self.write_sense_and_range_in_o0(
                        pre.function,
                        pre.range_code,
                        pre.remote_sense,
                        *function,
                        *range_code,
                        *remote_sense,
                    )?;
                    if *function == DatronFunction::Resistance {
                        self.write_single_r2d2("A0=")?;
                    } else {
                        self.write_single_r2d2("M+0.0=")?;
                    }
                    if *function == DatronFunction::DcVolts && *range_code <= 3 {
                        self.write_single_r2d2("C1=")?;
                        let _ = self.verify_stb_clean("C1= low-DCV zero SET preselector")?;
                    }
                    if *function == DatronFunction::DcVolts
                        && *range_code == 8
                        && !self.is_simulated()
                    {
                        std::thread::sleep(Duration::from_millis(3200));
                    }
                    self.write_single_r2d2("O1=")?;
                    let _ = self.verify_stb_clean("O1= routine range zero engage")?;
                    self.write_single_r2d2("C0=")?;
                    let stb = self.verify_stb_clean("C0= routine range zero execute")?;
                    let x0 = strip_cr_lf(&self.session.query("X0=", self.timeout)?).to_string();
                    let status_v2 = self.standby()?;
                    Ok(DatronAutocalStepResult {
                        step_summary: format!(
                            "Routine range zero C0 complete on {:?} R{}",
                            function, range_code
                        ),
                        status_v2,
                        stb,
                        x0_zero_cal: Some(x0),
                        x1_gain_cal: None,
                        x8_stamp: None,
                    })
                }
            }
            DatronAutocalStepRequest::GainCalibrate {
                function,
                range_code,
                negative_polarity,
                true_standard_value,
                frequency_hz,
                remote_sense,
            } => {
                self.ensure_w1_active()?;
                if *function == DatronFunction::Resistance {
                    // On `F4` Resistance, `C1=` is NOT used: energize `F4=`, `S1=`/`S0=`, `R{range_code}=`,
                    // `A1=`, `O1=`, then send `M<measured_ohms>=` directly WITHOUT `C1=`, followed by `C0=`!
                    let req = DatronOutputRequest::resistance_cardinal(
                        *range_code,
                        false,
                        *remote_sense,
                        true,
                    );
                    let _ = self.program_and_verify_output(&req)?;
                    if let Some(std_val) = *true_standard_value {
                        let m_str = format_datron_m_for_range(
                            DatronFunction::Resistance,
                            *range_code,
                            std_val,
                        );
                        self.write_single_r2d2(&format!("M{m_str}="))?;
                        let _ =
                            self.verify_stb_clean("M<measured_ohms>= resistance characterization")?;
                    }
                    self.write_single_r2d2("C0=")?;
                    let stb = self.verify_stb_clean("C0= CAL resistance characterization")?;
                    let x1 = strip_cr_lf(&self.session.query("X1=", self.timeout)?).to_string();
                    let status_v2 = self.standby()?;
                    Ok(DatronAutocalStepResult {
                        step_summary: format!(
                            "Resistance cal M+C0 complete on R{} (S{})",
                            range_code,
                            u8::from(*remote_sense)
                        ),
                        status_v2,
                        stb,
                        x0_zero_cal: None,
                        x1_gain_cal: Some(x1),
                        x8_stamp: None,
                    })
                } else {
                    let cardinal = if *negative_polarity { 2 } else { 1 };
                    let setup_req = DatronOutputRequest {
                        function: *function,
                        range_code: *range_code,
                        amplitude: None,
                        cardinal: Some(cardinal),
                        frequency_hz: *frequency_hz,
                        remote_sense: *remote_sense,
                        remote_guard: false,
                        override_hv_delay: false,
                        engage_output: false,
                    };
                    let _ = self.program_and_verify_output(&setup_req)?;

                    if let Some(std_val) = *true_standard_value {
                        let signed_std = if *negative_polarity
                            && matches!(
                                *function,
                                DatronFunction::DcVolts | DatronFunction::DcCurrent
                            ) {
                            -std_val.abs()
                        } else {
                            std_val
                        };
                        let m_str = format_datron_m_for_range(*function, *range_code, signed_std);
                        self.write_single_r2d2(&format!("M{m_str}="))?;
                        self.write_single_r2d2("C1=")?;
                        let _ = self.verify_stb_clean(
                            "M<std>= / C1= SET non-nominal standard preselector",
                        )?;
                    }

                    let hv_req = DatronOutputRequest {
                        engage_output: true,
                        ..setup_req
                    };
                    if hv_req.requires_two_step_hv() && !self.is_simulated() {
                        std::thread::sleep(Duration::from_millis(3200));
                    }
                    self.write_single_r2d2("O1=")?;
                    let _ = self.verify_stb_clean("O1= gain calibration engage")?;
                    let mut v2_on = self.query_status_v2()?;
                    if !v2_on.operate && !self.is_simulated() {
                        std::thread::sleep(Duration::from_millis(3200));
                        self.write_single_r2d2("O1=")?;
                        let _ = self.verify_stb_clean("O1= post-delay gain calibration engage")?;
                        v2_on = self.query_status_v2()?;
                    }
                    if !v2_on.operate {
                        return Err(DatronError::Protocol(format!(
                            "Datron failed to enter O1 during GainCalibrate (V2={})",
                            v2_on.raw
                        )));
                    }

                    self.write_single_r2d2("C0=")?;
                    let stb = self.verify_stb_clean("C0= CAL gain execute")?;
                    let x1 = strip_cr_lf(&self.session.query("X1=", self.timeout)?).to_string();
                    let status_v2 = self.standby()?;
                    Ok(DatronAutocalStepResult {
                        step_summary: format!(
                            "Gain cal C0 complete on {:?} R{} (A{cardinal})",
                            function, range_code
                        ),
                        status_v2,
                        stb,
                        x0_zero_cal: None,
                        x1_gain_cal: Some(x1),
                        x8_stamp: None,
                    })
                }
            }
            DatronAutocalStepRequest::DcLinearity { range_code, coarse } => {
                self.ensure_w1_active()?;
                self.write_single_r2d2("O0=")?;
                self.write_single_r2d2("F0=")?;
                let sel = format!("R{range_code}=");
                self.write_single_r2d2(&sel)?;
                let _ = self.verify_stb_clean(&sel)?;
                let trig = if *coarse { "C4=" } else { "C5=" };
                self.write_single_r2d2(trig)?;
                let stb = self.verify_stb_clean(trig)?;
                let x5 = strip_cr_lf(&self.session.query("X5=", self.timeout)?).to_string();
                let status_v2 = self.standby()?;
                Ok(DatronAutocalStepResult {
                    step_summary: format!("DC linearity {trig} complete on R{range_code}"),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: Some(x5),
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::StampAideMemoire { message_16 } => {
                // `I<16 chars>=` requires `W1` to have been active in a PRIOR command string!
                self.ensure_w1_active()?;
                if !message_16
                    .bytes()
                    .all(|b| (0x20..=0x7E).contains(&b) && b != b'=' && b != b';')
                {
                    return Err(DatronError::InvalidParameter(
                        "Aide-Memoire message must contain printable ASCII without `=` or `;`"
                            .into(),
                    ));
                }
                let padded: String = format!("{message_16:<16}").chars().take(16).collect();
                let cmd = format!("I{padded}=");
                self.session.write(&cmd, self.timeout)?;
                let stb = self.verify_stb_clean("I<16char>= Aide-Memoire NVM write")?;
                let x8_raw = self.session.query("X8=", self.timeout)?;
                let x8 = strip_cr_lf(&x8_raw)
                    .strip_prefix(' ')
                    .unwrap_or_else(|| strip_cr_lf(&x8_raw))
                    .to_string();
                let status_v2 = self.query_status_v2()?;
                Ok(DatronAutocalStepResult {
                    step_summary: format!("Aide-Memoire X8 stamped: {x8:?}"),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: None,
                    x8_stamp: Some(x8),
                })
            }
            DatronAutocalStepRequest::DisableCalMode => {
                self.write_single_r2d2("O0=")?;
                self.write_single_r2d2("W0=")?;
                let stb = self.verify_stb_clean("O0=/W0= disable cal mode")?;
                let status_v2 = self.query_status_v2()?;
                if status_v2.cal_enabled_w1 || status_v2.operate {
                    return Err(DatronError::Protocol(format!(
                        "Datron failed to exit cal mode / standby (V2={})",
                        status_v2.raw
                    )));
                }
                Ok(DatronAutocalStepResult {
                    step_summary: "Calibration mode disabled (O0 / W0)".to_string(),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: None,
                    x8_stamp: None,
                })
            }
        }
    }

    fn ensure_w1_active(&mut self) -> Result<(), DatronError> {
        let status = self.query_status_v2()?;
        if !status.cal_enabled_w1 {
            self.session.write("W1=", self.timeout)?;
            let stb = self.serial_poll()?;
            if stb.syntax_or_option_error {
                self.session.clear()?;
                return Err(DatronError::CalSwitchLocked(
                    "W1= rejected (rear RUN / CALIBRATION ENABLE switch in RUN)".into(),
                ));
            }
            let recheck = self.query_status_v2()?;
            if !recheck.cal_enabled_w1 {
                return Err(DatronError::CalSwitchLocked(
                    "W1 failed to latch in V2 status word".into(),
                ));
            }
        }
        Ok(())
    }

    /// Runs non-destructive standby self-diagnostics (`O0=`), verifying communication, checking
    /// `STB` for active fail codes, probing `F0..F4` (and `F0 R8` `1000 V` HV range strictly in `O0=`)
    /// to detect installed vs missing options and `X0=`/`X1=` NVM store integrity (`FAIL 6`),
    /// and restoring `O0=`, `F0=`, `R6=` before returning `(status_code, findings)`.
    pub fn run_standby_self_diagnostics(
        &mut self,
    ) -> Result<(i32, Vec<(u16, String)>), DatronError> {
        let _ = self.write_single_r2d2("O0=");
        let pre_stb = self.serial_poll().ok();
        let id = self.identify()?;
        let _ = self.standby()?;

        let mut status_code: i32 = 0;
        let mut findings: Vec<(u16, String)> = Vec::new();

        let connect_err_stb = pre_stb.filter(|s| s.error_mode).or(if id.stb.error_mode {
            Some(id.stb)
        } else {
            None
        });
        if let Some(err_stb) = connect_err_stb {
            let code = u16::from(err_stb.error_code.unwrap_or(1));
            status_code = 1;
            findings.push((
                code,
                format!(
                    "Active Datron STB error/fail code on connect (STB=0x{:02X}, code={code})",
                    err_stb.raw
                ),
            ));
        }

        let is_4708 = id.model == DatronModel::Datron4708;
        let probes: [(DatronFunction, u8, &str); 5] = [
            (DatronFunction::DcVolts, 6, "Option 10 (DC Voltage)"),
            (DatronFunction::AcVolts, 6, "Option 20 (AC Voltage)"),
            (
                DatronFunction::DcCurrent,
                2,
                if is_4708 {
                    "Option 30 (DC Current)"
                } else {
                    "Option 40 (DC Current)"
                },
            ),
            (
                DatronFunction::AcCurrent,
                2,
                if is_4708 {
                    "Option 30 (AC Current)"
                } else {
                    "Option 40 (AC Current)"
                },
            ),
            (
                DatronFunction::Resistance,
                5,
                if is_4708 {
                    "Option 30 (Resistance)"
                } else {
                    "Option 50 (Resistance)"
                },
            ),
        ];

        for (func, probe_r, opt_label) in probes {
            self.write_single_r2d2("O0=")?;
            self.write_single_r2d2(&format!("F{}R{probe_r}=", func.code()))?;
            if !self.is_simulated() {
                std::thread::sleep(Duration::from_millis(120));
            }
            let stb_f = self.serial_poll()?;
            let v2_f = self.query_status_v2()?;

            if v2_f.function != func || stb_f.syntax_or_option_error || stb_f.error_mode {
                let err_c = u16::from(stb_f.error_code.unwrap_or(3));
                if stb_f.error_mode && stb_f.error_code == Some(6) {
                    status_code = 1;
                    findings.push((
                        6,
                        format!("FAIL 6 calibration NVM checksum fault on {opt_label}"),
                    ));
                } else {
                    if func == DatronFunction::DcVolts {
                        status_code = 1;
                    }
                    findings.push((
                        err_c,
                        format!(
                            "{opt_label} not installed (stayed in {:?} after F{}R{probe_r}=)",
                            v2_f.function,
                            func.code()
                        ),
                    ));
                }
                self.session.clear()?;
                let _ = self.init_framing_single_tokens();
                self.write_single_r2d2("O0=")?;
                continue;
            }

            let x0_res = self.session.query("X0=", self.timeout);
            let x1_res = self.session.query("X1=", self.timeout);
            let stb_x = self.serial_poll()?;
            if x0_res.is_err()
                || x1_res.is_err()
                || stb_x.syntax_or_option_error
                || stb_x.error_mode
            {
                let err_c = u16::from(stb_x.error_code.unwrap_or(6));
                status_code = 1;
                findings.push((
                    err_c,
                    format!(
                        "Calibration store X0=/X1= readback fault (FAIL {err_c}) on {opt_label} R{probe_r}"
                    ),
                ));
                self.session.clear()?;
                let _ = self.init_framing_single_tokens();
                self.write_single_r2d2("O0=")?;
            }
        }

        // Probe `O0F0R8=` (`1000 V` HV range) strictly in `O0` standby
        self.write_single_r2d2("O0F0R8=")?;
        let stb_hv = self.serial_poll()?;
        let v2_hv = self.query_status_v2()?;
        let hv_label = if is_4708 {
            "1000 V High-Voltage range"
        } else {
            "Option 30 (1000 V High-Voltage amplifier)"
        };
        if v2_hv.range_code != 8 || stb_hv.syntax_or_option_error || stb_hv.error_mode {
            let err_c = u16::from(stb_hv.error_code.unwrap_or(3));
            if stb_hv.error_mode && stb_hv.error_code == Some(6) {
                status_code = 1;
                findings.push((6, format!("FAIL 6 calibration NVM fault on {hv_label}")));
            } else {
                findings.push((
                    err_c,
                    format!(
                        "{hv_label} not installed (stayed on R{} after F0R8= in O0)",
                        v2_hv.range_code
                    ),
                ));
            }
            self.session.clear()?;
            let _ = self.init_framing_single_tokens();
        } else {
            let x0_hv = self.session.query("X0=", self.timeout);
            let x1_hv = self.session.query("X1=", self.timeout);
            let stb_x = self.serial_poll()?;
            if x0_hv.is_err() || x1_hv.is_err() || stb_x.error_mode || stb_x.syntax_or_option_error
            {
                let err_c = u16::from(stb_x.error_code.unwrap_or(6));
                status_code = 1;
                findings.push((
                    err_c,
                    format!(
                        "Calibration store X0=/X1= readback fault (FAIL {err_c}) on {hv_label}"
                    ),
                ));
                self.session.clear()?;
                let _ = self.init_framing_single_tokens();
            }
        }

        // Restore safe `O0=`, `F0R6=` standby state
        self.write_single_r2d2("O0=")?;
        self.write_single_r2d2("F0R6=")?;
        let _ = self.standby()?;

        Ok((status_code, findings))
    }
}

// ============================================================================
// Pure-Rust FIPS 180-4 SHA-256 Digest Helper (Zero External Crate Risk)
// ============================================================================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub(super) fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word_bytes) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word_bytes[0], word_bytes[1], word_bytes[2], word_bytes[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let mut a = h[0];
        let mut b = h[1];
        let mut c = h[2];
        let mut d = h[3];
        let mut e = h[4];
        let mut f = h[5];
        let mut g = h[6];
        let mut hh = h[7];

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}
