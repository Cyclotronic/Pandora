use crate::{CalFunction, Meter3458ALiveState};
use cal5700_transport::{EndpointConfig, GpibSession, TransportError};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MeterError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected HP/Agilent/Keysight 3458A)")]
    UnexpectedIdentity(String),
    #[error("3458A HPL error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("3458A input overload (+9.99E+37) persisted across retries")]
    Overload,
    #[error("Range {0} A exceeds HP 3458A 1.05 A direct input limit (use external shunt)")]
    CurrentExceedsDirectLimit(f64),
    #[error("HP 3458A input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("HP 3458A mode/range readback mismatch: expected {expected}, got `{actual}`")]
    ConfigurationMismatch { expected: String, actual: String },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AcalKind {
    DcVolts,
    Ohms,
    Ac,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meter3458ABackup {
    pub captured_at_utc: String,
    pub id_string: String,
    pub firmware_rev: String,
    pub calnum: u32,
    pub calstr: String,
    pub temp_c: f64,
    pub constants: BTreeMap<u16, f64>,
    pub nvram_u132_sha256: Option<String>,
}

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
    /// `(mean(NPLC 1) - mean(NPLC 100)) / range_v * 1e6` — probes `U180` switch charge-injection
    /// and rundown offset consistency across integration apertures.
    pub nplc1_vs_100_offset_ppm: Option<f64>,
    pub hardware_errors: Vec<(i32, String)>,
}

pub struct Hp3458ADriver {
    session: Box<dyn GpibSession>,
    live_state: Meter3458ALiveState,
    bus_prepared: bool,
}

impl Hp3458ADriver {
    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session,
            live_state: Meter3458ALiveState {
                updated_at: Utc::now(),
                id_string: String::new(),
                active_function: "DCV".to_string(),
                meter_range: 10.0,
                nplc: 10.0,
                target_reads: 0,
                current_read_index: 0,
                latest_reading: None,
                rolling_mean: None,
                rolling_stdev: None,
                spread_ppm: None,
                internal_temp_c: None,
                last_acal_temp_c: None,
            },
            bus_prepared: false,
        }
    }

    pub fn live_state(&self) -> &Meter3458ALiveState {
        &self.live_state
    }

    pub fn set_last_acal_temp_c(&mut self, temp_c: f64) {
        self.live_state.last_acal_temp_c = Some(temp_c);
    }

    pub fn session(&self) -> &dyn GpibSession {
        &*self.session
    }

    pub fn session_mut(&mut self) -> &mut (dyn GpibSession + 'static) {
        &mut *self.session
    }

    /// Prepares a physical or simulated HP 3458A for deterministic query/response framing
    /// without altering measurement function or range:
    /// 1. Issues IEEE-488 Selected Device Clear (`clear()`) to flush queued readings from the
    ///    output buffer and clear any interrupted parser state.
    /// 2. Sends `END ALWAYS` so the 3458A asserts hardware `EOI` on every response (power-on
    ///    and `RESET` default to `END OFF`, which omits `EOI` on `\r\n` replies).
    /// 3. Sends `TARM HOLD` so free-running `TARM AUTO` conversions stop filling the output
    ///    buffer ahead of query replies, plus `OFORMAT ASCII` and `QFORMAT NORM`.
    pub fn prepare_for_queries(&mut self) -> Result<(), MeterError> {
        self.prepare_for_queries_with_timeout(Duration::from_secs(5))
    }

    pub fn prepare_for_queries_with_timeout(
        &mut self,
        io_timeout: Duration,
    ) -> Result<(), MeterError> {
        if self.bus_prepared && !self.session.is_desync_suspected() {
            return Ok(());
        }
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        self.session.clear()?;
        if !is_sim {
            std::thread::sleep(Duration::from_millis(50));
        }
        let t = io_timeout.max(Duration::from_secs(2));
        self.session.write("END ALWAYS", t)?;
        self.session.write("TARM HOLD", t)?;
        self.session.write("OFORMAT ASCII", t)?;
        self.session.write("QFORMAT NORM", t)?;
        if !is_sim {
            // Allow any conversion already mid-integration in the A/D when `TARM HOLD` arrived
            // to settle once at session open rather than racing subsequent queries.
            std::thread::sleep(Duration::from_millis(250));
        }
        self.bus_prepared = true;
        Ok(())
    }

    /// Leaves the HP 3458A free-running (`TARM AUTO`) for normal front-panel observation when a
    /// session finishes cleanly; skipped if the link is desynchronized or unresponsive.
    pub fn release_to_free_run(&mut self) {
        if !self.session.is_desync_suspected() {
            let _ = self.session.write("TARM AUTO", Duration::from_secs(3));
        }
        self.bus_prepared = false;
    }

    /// Restores free-running front-panel trigger arm (`TARM AUTO`) and issues IEEE-488 Go-To-Local
    /// (`GTL`) so the 3458A exits `REM` and unlocks local keypad control.
    pub fn disconnect_local(&mut self) -> Result<(), MeterError> {
        self.release_to_free_run();
        self.session.go_local()?;
        Ok(())
    }

    /// Queries `ID?` after preparing bus framing, boundedly skipping up to 3 in-flight numeric
    /// readings that completed between `clear()` and `TARM HOLD` (e.g. during an `NPLC 100`
    /// integration), and rejecting non-3458A instruments immediately.
    pub fn query_id_only(&mut self) -> Result<String, MeterError> {
        self.prepare_for_queries()?;
        let t = Duration::from_secs(5);
        self.session.write("ID?", t)?;
        for _ in 0..4 {
            let raw = self.session.read_to_eoi(t)?;
            let trimmed = raw.trim();
            if trimmed.to_ascii_uppercase().contains("3458") {
                let id = trimmed.to_string();
                self.live_state.id_string = id.clone();
                self.live_state.updated_at = Utc::now();
                return Ok(id);
            }
            if trimmed.parse::<f64>().is_ok() {
                // Skip one conversion reading that completed ahead of `ID?`.
                continue;
            }
            return Err(MeterError::UnexpectedIdentity(trimmed.to_string()));
        }
        Err(MeterError::UnexpectedIdentity(
            "no 3458A response to ID? after skipping 4 queued readings".to_string(),
        ))
    }

    /// Queries `ID?` and `REV?` using authentic HP 3458A HPL commands (never `*IDN?`!).
    pub fn identify(&mut self) -> Result<(String, String), MeterError> {
        self.identify_with_timeout(Duration::from_secs(5))
    }

    pub fn identify_with_timeout(
        &mut self,
        io_timeout: Duration,
    ) -> Result<(String, String), MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let id = self.query_id_only()?;
        let rev = self.session.query("REV?", t)?.trim().to_string();
        let rev = rev
            .strip_prefix("REV ")
            .or_else(|| rev.strip_prefix("REV"))
            .unwrap_or(&rev)
            .trim()
            .to_string();
        self.live_state.updated_at = Utc::now();
        Ok((id, rev))
    }

    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, MeterError> {
        self.prepare_for_queries()?;
        let mut errors = Vec::new();
        for _ in 0..32 {
            let errstr = self.session.query("ERRSTR?", Duration::from_secs(3))?;
            let cleaned = errstr
                .trim()
                .strip_prefix("ERRSTR ")
                .unwrap_or(errstr.trim());
            let Some((code_part, msg_part)) = cleaned.split_once(',') else {
                break;
            };
            let Ok(code) = code_part.trim().parse::<i32>() else {
                break;
            };
            if code == 0 {
                break;
            }
            errors.push((code, msg_part.trim().trim_matches('"').to_string()));
        }
        Ok(errors)
    }

    pub fn initialize_for_metrology(&mut self, nplc: f64) -> Result<(), MeterError> {
        let is_sim = matches!(self.session.endpoint(), EndpointConfig::Simulated { .. });
        self.session.clear()?;
        if !is_sim {
            std::thread::sleep(Duration::from_millis(50));
        }
        let t = Duration::from_secs(5);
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
        self.session.write("NDIG 9", t)?;
        self.bus_prepared = true;
        self.live_state.nplc = nplc;
        self.live_state.active_function = "DCV".to_string();
        self.live_state.meter_range = 10.0;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    pub fn query_temp_c(&mut self) -> Result<f64, MeterError> {
        self.prepare_for_queries()?;
        let raw = self.session.query("TEMP?", Duration::from_secs(5))?;
        let cleaned = raw
            .trim()
            .strip_prefix("TEMP ")
            .or_else(|| raw.trim().strip_prefix("TEMP"))
            .unwrap_or(raw.trim())
            .trim();
        let temp = cleaned
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("TEMP? parse error ({raw:?}): {e}")))?;
        self.live_state.internal_temp_c = Some(temp);
        self.live_state.updated_at = Utc::now();
        Ok(temp)
    }

    pub fn query_opt(&mut self) -> Result<String, MeterError> {
        self.prepare_for_queries()?;
        let raw = self.session.query("OPT?", Duration::from_secs(5))?;
        Ok(raw
            .trim()
            .strip_prefix("OPT ")
            .unwrap_or(raw.trim())
            .trim()
            .to_string())
    }

    pub fn query_calnum(&mut self) -> Result<u32, MeterError> {
        self.prepare_for_queries()?;
        let raw = self.session.query("CALNUM?", Duration::from_secs(5))?;
        let cleaned = raw
            .trim()
            .strip_prefix("CALNUM ")
            .unwrap_or(raw.trim())
            .trim();
        cleaned
            .parse::<u32>()
            .map_err(|e| MeterError::Parse(format!("CALNUM? parse error ({raw:?}): {e}")))
    }

    /// Queries an indexed calibration constant in `U132` (`CAL? <item>` or `CAL? <item>,<sub_sel>`),
    /// e.g. `query_cal_constant(72, None)` for the DCV 10 V A3 gain constant, `query_cal_constant(1, Some(1))`
    /// for the 40 kOhm internal standard, or `query_cal_constant(2, Some(1))` for the 7 V LTZ1000 standard.
    pub fn query_cal_constant(
        &mut self,
        item: u16,
        sub_sel: Option<u8>,
    ) -> Result<f64, MeterError> {
        self.query_cal_constant_with_timeout(item, sub_sel, Duration::from_secs(5))
    }

    pub fn query_cal_constant_with_timeout(
        &mut self,
        item: u16,
        sub_sel: Option<u8>,
        io_timeout: Duration,
    ) -> Result<f64, MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let cmd = match sub_sel {
            Some(s) => format!("CAL? {item},{s}"),
            None => format!("CAL? {item}"),
        };
        let reply = self.session.query(&cmd, t)?;
        let cleaned = reply
            .trim()
            .strip_prefix("CAL ")
            .unwrap_or(reply.trim())
            .trim();
        cleaned
            .parse::<f64>()
            .map_err(|e| MeterError::Parse(format!("{cmd} parse error ({reply:?}): {e}")))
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
        let t = Duration::from_secs(5);
        let abs_r = range_v.abs().max(0.1);
        let n = samples.clamp(3, 200);
        let nplc = primary_nplc.clamp(0.1, 1000.0);

        self.session.write("MEM OFF", t)?;
        self.session.write("AZERO ON", t)?;
        self.session.write("FIXEDZ OFF", t)?;
        self.session.write("TRIG AUTO", t)?;
        self.session.write("NRDGS 1,AUTO", t)?;
        self.session.write(&format!("DCV {abs_r}"), t)?;
        self.session.write("NDIG 9", t)?;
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

    pub fn run_acal(&mut self, kind: AcalKind) -> Result<f64, MeterError> {
        self.prepare_for_queries()?;
        let cmd = match kind {
            AcalKind::DcVolts => "ACAL DCV",
            AcalKind::Ohms => "ACAL OHMS",
            AcalKind::Ac => "ACAL AC",
            AcalKind::All => "ACAL ALL",
        };
        // With `INBUF OFF` (the 3458A default), the meter holds the GPIB handshake line during
        // `ACAL` execution (~1.5 min for `ACAL DCV`, ~11 min for `ACAL ALL`), so `write()` itself
        // requires the full 900 s timeout in addition to the post-ACAL `ERRSTR?` synchronization.
        let acal_timeout = Duration::from_secs(900);
        self.session.write(cmd, acal_timeout)?;
        let _ = self.session.query("ERRSTR?", acal_timeout)?;
        let temp = self.query_temp_c()?;
        self.live_state.last_acal_temp_c = Some(temp);
        Ok(temp)
    }

    /// Starts `ACAL` asynchronously via `INBUF ON` (`03458-90014`) so the 3458A immediately
    /// releases the GPIB handshake and multiple 3458As on the same gateway can run `ACAL` in
    /// parallel without tying up the bus or holding a 14-minute VXI-11 RPC call open.
    pub fn start_acal_nonblocking(
        &mut self,
        kind: AcalKind,
        io_timeout: Duration,
    ) -> Result<(), MeterError> {
        let t = io_timeout.max(Duration::from_secs(2));
        self.prepare_for_queries_with_timeout(t)?;
        let cmd = match kind {
            AcalKind::DcVolts => "ACAL DCV",
            AcalKind::Ohms => "ACAL OHMS",
            AcalKind::Ac => "ACAL AC",
            AcalKind::All => "ACAL ALL",
        };
        self.session.write("INBUF ON", t)?;
        self.session.write(cmd, t)?;
        Ok(())
    }

    /// Checks IEEE-488 Status Byte bit 4 (`0x10` = Ready for Instructions on HP 3458A).
    pub fn is_ready_for_instructions(&mut self) -> Result<bool, MeterError> {
        let stb = self.session.read_stb()?;
        Ok((stb & 0x10) != 0)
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
        // Standard 3458A multi-domain health constants (`03458-90014` / xDevs suite):
        // 70 = DCV 100 mV gain, 71 = DCV 1 V gain, 78 = OHM 10 kOhm gain, 79 = OHM 100 kOhm gain,
        // 87 = OHMF 10 kOhm gain, 97 = DCI 1 mA gain, 176 = High-Res ACAL Temp, 59 = Ext 10V Cal Temp.
        for &(key, idx) in &[
            ("CAL70_DCV100mV", 70u16),
            ("CAL71_DCV1V", 71),
            ("CAL78_R10k", 78),
            ("CAL79_R100k", 79),
            ("CAL87_R10kO", 87),
            ("CAL97_DCI1mA", 97),
            ("CAL176_ACAL_TEMP", 176),
            ("CAL59_CAL10V_TEMP", 59),
        ] {
            if let Ok(val) = self.query_cal_constant_with_timeout(idx, None, t) {
                if val.is_finite() {
                    extra.insert(key.to_string(), val);
                }
            }
        }
        // Drain any non-fatal constant query error on older firmware revisions so queue stays clean
        if let Ok(post_errs) = self.drain_errors() {
            for (code, msg) in post_errs {
                if code != 105 {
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
                if abs_r > cal5700_transport::HP3458A_MAX_DCV_VOLTS {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V DC exceeds HP 3458A ±{} V maximum rated input",
                        cal5700_transport::HP3458A_MAX_DCV_VOLTS
                    )));
                }
            }
            CalFunction::AcVolts | CalFunction::WidebandAc => {
                let v_pk = abs_r * std::f64::consts::SQRT_2;
                let v_hz = abs_r * f_hz;
                if abs_r > cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS
                    || v_pk > cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V RMS ({v_pk:.1} V pk) exceeds HP 3458A {} V RMS / {} V peak rating",
                        cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                        cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                    )));
                }
                if v_hz > cal5700_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        cal5700_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if abs_r > 120.0 && f_hz > cal5700_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(MeterError::InputLimitExceeded(format!(
                        "{abs_r} V @ {f_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
            CalFunction::DcCurrent | CalFunction::AcCurrent => {
                if abs_r > cal5700_transport::HP3458A_MAX_DIRECT_AMPS {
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
        let t = Duration::from_secs(5);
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
                self.session.write(&format!("DCV {abs_r}"), t)?;
                "DCV"
            }
            CalFunction::AcVolts | CalFunction::WidebandAc => {
                self.session.write(&format!("ACV {abs_r}"), t)?;
                self.session.write(lfilter_cmd, t)?;
                self.session.write(&acband_cmd, t)?;
                self.session.write("SETACV SYNC", t)?;
                "ACV"
            }
            CalFunction::DcCurrent => {
                self.session.write(&format!("DCI {abs_r}"), t)?;
                "DCI"
            }
            CalFunction::AcCurrent => {
                self.session.write(&format!("ACI {abs_r}"), t)?;
                self.session.write(lfilter_cmd, t)?;
                self.session.write(&acband_cmd, t)?;
                self.session.write("SETACV SYNC", t)?;
                "ACI"
            }
            CalFunction::Resistance2W | CalFunction::Resistance4W => {
                if abs_r >= 1e8 || matches!(func, CalFunction::Resistance2W) {
                    self.session.write(&format!("OHM {abs_r}"), t)?;
                    self.session.write("OCOMP OFF", t)?;
                    "OHM"
                } else {
                    self.session.write(&format!("OHMF {abs_r}"), t)?;
                    let ocomp = if abs_r <= 1e4 {
                        "OCOMP ON"
                    } else {
                        "OCOMP OFF"
                    };
                    self.session.write(ocomp, t)?;
                    "OHMF"
                }
            }
        };

        // Drain HPL error queue AND verify `FUNC?` readback before returning Ok so the Fluke
        // calibrator can never assert `OPER` against a 3458A stuck on a lower range or wrong mode!
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(MeterError::Errors(errs));
        }
        let verified_range = self.verify_func_and_range(expected_mode, abs_r, t)?;
        self.live_state.active_function = expected_mode.to_string();
        self.live_state.meter_range = verified_range;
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
        let t_cmd = Duration::from_secs(3);
        self.session.write(&format!("NPLC {nplc}"), t_cmd)?;
        self.session.write("NDIG 9", t_cmd)?;
        self.live_state.nplc = nplc;
        self.live_state.target_reads = nreads;
        self.live_state.current_read_index = 0;

        let per_read_timeout = Duration::from_millis((nplc * 50.0 + 25_000.0) as u64);
        let mut readings = Vec::with_capacity(nreads);

        for i in 0..nreads {
            let mut valid_sample = None;
            for _attempt in 0..3 {
                self.session.write("TARM SGL", t_cmd)?;
                let raw = self.session.read_to_eoi(per_read_timeout)?;
                let parsed = raw.trim().parse::<f64>().map_err(|e| {
                    MeterError::Parse(format!("reading parse failed ({raw:?}): {e}"))
                })?;
                if parsed.abs() <= 1e30 {
                    valid_sample = Some(parsed);
                    break;
                }
            }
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

            self.live_state.current_read_index = i + 1;
            self.live_state.latest_reading = Some(val);
            self.live_state.rolling_mean = Some(mean);
            self.live_state.rolling_stdev = stdev;
            self.live_state.spread_ppm = spread_ppm;
            self.live_state.updated_at = Utc::now();

            on_sample(i, val, &self.live_state);
        }

        Ok(readings)
    }

    pub fn backup_cal_metadata_and_constants(
        &mut self,
        indices: &[u16],
    ) -> Result<Meter3458ABackup, MeterError> {
        let (id_string, firmware_rev) = self.identify()?;
        let t = Duration::from_secs(5);
        let calnum_raw = self.session.query("CALNUM?", t)?;
        let calnum = calnum_raw
            .trim()
            .strip_prefix("CALNUM ")
            .unwrap_or(calnum_raw.trim())
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        let calstr_raw = self.session.query("CALSTR?", t)?;
        let calstr = calstr_raw
            .trim()
            .strip_prefix("CALSTR ")
            .unwrap_or(calstr_raw.trim())
            .trim()
            .trim_matches('"')
            .to_string();
        let temp_c = self.query_temp_c().unwrap_or(0.0);

        let mut constants = BTreeMap::new();
        for &idx in indices {
            if let Ok(reply) = self.session.query(&format!("CAL? {idx}"), t) {
                let cleaned = reply
                    .trim()
                    .strip_prefix("CAL ")
                    .unwrap_or(reply.trim())
                    .trim();
                if let Ok(v) = cleaned.parse::<f64>() {
                    constants.insert(idx, v);
                }
            }
        }

        Ok(Meter3458ABackup {
            captured_at_utc: Utc::now().to_rfc3339(),
            id_string,
            firmware_rev,
            calnum,
            calstr,
            temp_c,
            constants,
            nvram_u132_sha256: None,
        })
    }

    /// Performs a read-only GPIB `MREAD` dump of the 2 KB `U132` (`DS1220Y`) calibration NVRAM
    /// (`0x60000..0x60FFF` step 2 on the 3458A 68000 bus). Handles signed 16-bit HPL integers cleanly.
    pub fn dump_cal_nvram_u132<P>(&mut self, mut on_progress: P) -> Result<Vec<u8>, MeterError>
    where
        P: FnMut(usize, usize),
    {
        self.prepare_for_queries()?;
        let total = 2048usize;
        let mut image = Vec::with_capacity(total);
        let t = Duration::from_secs(3);

        for i in 0..total {
            let addr = 0x60000 + (i * 2);
            let resp = self.session.query(&format!("MREAD {addr}"), t)?;
            let cleaned = resp
                .trim()
                .strip_prefix("MREAD ")
                .unwrap_or(resp.trim())
                .trim();
            let word = cleaned.parse::<i32>().map_err(|e| {
                MeterError::Parse(format!("MREAD {addr:#X} parse error ({resp:?}): {e}"))
            })?;
            image.push((word & 0xFF) as u8);
            on_progress(i + 1, total);
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cal5700_transport::{EndpointConfig, WriteGateMode};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct Mock3458Session {
        ep: EndpointConfig,
        cmds: Arc<Mutex<Vec<String>>>,
        replies: Arc<Mutex<VecDeque<String>>>,
    }

    impl Mock3458Session {
        fn new(replies: Vec<String>) -> (Self, Arc<Mutex<Vec<String>>>) {
            let cmds = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    ep: EndpointConfig::Simulated {
                        profile: "3458A".to_string(),
                        pad: 22,
                    },
                    cmds: cmds.clone(),
                    replies: Arc::new(Mutex::new(replies.into())),
                },
                cmds,
            )
        }
    }

    impl GpibSession for Mock3458Session {
        fn target_name(&self) -> &str {
            "mock3458a"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.ep
        }
        fn gate_mode(&self) -> WriteGateMode {
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            }
        }
        fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn write(&mut self, cmd: &str, _t: Duration) -> Result<(), TransportError> {
            self.cmds.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
            Ok(self.replies.lock().unwrap().pop_front().unwrap_or_default())
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn identify_uses_hpl_id_never_scpi_idn() {
        let (mock, cmds) = Mock3458Session::new(vec!["HP3458A".into(), "9,2".into()]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        let (id, rev) = dmm.identify().unwrap();
        assert_eq!(id, "HP3458A");
        assert_eq!(rev, "9,2");
        let sent = cmds.lock().unwrap().clone();
        assert!(!sent.iter().any(|c| c.contains("*IDN?")));
    }

    #[test]
    fn burst_streaming_retries_transient_overload_and_streams_each_sample() {
        let (mock, _cmds) = Mock3458Session::new(vec![
            "+9.99999000E+37".into(), // transient overload -> retry
            "+1.00000100E+01".into(),
            "+1.00000200E+01".into(),
            "+1.00000300E+01".into(),
        ]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        let mut streamed = Vec::new();
        let rdgs = dmm
            .read_burst_streaming(3, 10.0, |idx, val, st| {
                streamed.push((idx, val, st.rolling_mean.unwrap()));
            })
            .unwrap();
        assert_eq!(rdgs.len(), 3);
        assert_eq!(streamed.len(), 3);
        assert!((dmm.live_state().rolling_mean.unwrap() - 10.00002).abs() < 1e-9);
    }

    #[test]
    fn current_above_1_05a_is_rejected_and_signed_mread_works() {
        let mread_replies: Vec<String> = (0..2048)
            .map(|i| {
                if i % 2 == 0 {
                    "-1".to_string() // signed 16-bit 0xFFFF -> low byte 0xFF
                } else {
                    "66".to_string() // 0x42
                }
            })
            .collect();
        let (mock, _cmds) = Mock3458Session::new(mread_replies);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        assert!(matches!(
            dmm.configure_measurement(CalFunction::DcCurrent, 2.0),
            Err(MeterError::CurrentExceedsDirectLimit(_))
        ));
        let dump = dmm.dump_cal_nvram_u132(|_, _| {}).unwrap();
        assert_eq!(dump.len(), 2048);
        assert_eq!(dump[0], 0xFF);
        assert_eq!(dump[1], 0x42);
    }

    #[test]
    fn identify_prepares_bus_skips_inflight_readings_and_rejects_wrong_instrument() {
        let (mock, cmds) = Mock3458Session::new(vec![
            "+1.00000120E+01".into(), // in-flight reading completed ahead of ID?
            "-0.00000015E+00".into(), // second queued reading
            "HP3458A".into(),
            "REV 9,2".into(),
            "TEMP 38.45".into(),
        ]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        let (id, rev) = dmm.identify().unwrap();
        assert_eq!(id, "HP3458A");
        assert_eq!(rev, "9,2");
        let temp = dmm.query_temp_c().unwrap();
        assert!((temp - 38.45).abs() < 1e-6);

        let sent = cmds.lock().unwrap().clone();
        let end_idx = sent.iter().position(|c| c == "END ALWAYS").unwrap();
        let hold_idx = sent.iter().position(|c| c == "TARM HOLD").unwrap();
        let id_idx = sent.iter().position(|c| c == "ID?").unwrap();
        assert!(end_idx < id_idx && hold_idx < id_idx);

        // Wrong instrument at the meter's GPIB address fails immediately without hanging
        let (wrong_mock, _) = Mock3458Session::new(vec!["FLUKE,5720A,0000100,1.4".into()]);
        let mut wrong_dmm = Hp3458ADriver::new(Box::new(wrong_mock));
        assert!(matches!(
            wrong_dmm.identify(),
            Err(MeterError::UnexpectedIdentity(_))
        ));
    }

    #[test]
    fn initialize_for_metrology_sets_end_always_and_tarm_hold_after_preset_norm() {
        let (mock, cmds) = Mock3458Session::new(vec![]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        dmm.initialize_for_metrology(10.0).unwrap();

        let sent = cmds.lock().unwrap().clone();
        let preset_idx = sent.iter().position(|c| c == "PRESET NORM").unwrap();
        let end_idx = sent.iter().position(|c| c == "END ALWAYS").unwrap();
        let hold_idx = sent.iter().position(|c| c == "TARM HOLD").unwrap();
        let trig_idx = sent.iter().position(|c| c == "TRIG AUTO").unwrap();
        assert!(preset_idx < end_idx, "END ALWAYS must follow PRESET NORM");
        assert!(preset_idx < hold_idx, "TARM HOLD must follow PRESET NORM");
        assert!(
            hold_idx < trig_idx,
            "TARM HOLD must precede TRIG AUTO to prevent unwanted autonomous readings"
        );
    }

    #[test]
    fn configure_measurement_enforces_3458a_envelopes_and_verifies_func_readback() {
        // 1. Over-spec DCV, ACV, and V*Hz are rejected before touching the bus
        let (mock, cmds) = Mock3458Session::new(vec![]);
        let mut dmm = Hp3458ADriver::new(Box::new(mock));
        assert!(matches!(
            dmm.configure_measurement_with_freq(CalFunction::DcVolts, 1050.0, None),
            Err(MeterError::InputLimitExceeded(_))
        ));
        assert!(matches!(
            dmm.configure_measurement_with_freq(CalFunction::AcVolts, 750.0, Some(1000.0)),
            Err(MeterError::InputLimitExceeded(_))
        ));
        assert!(matches!(
            dmm.configure_measurement_with_freq(CalFunction::AcVolts, 600.0, Some(200_000.0)),
            Err(MeterError::InputLimitExceeded(_))
        ));
        assert!(cmds.lock().unwrap().is_empty());

        // 2. FUNC? mode mismatch (e.g. stuck in OHMF = 5 when DCV = 1 requested) is caught
        let (mock_bad_mode, _) =
            Mock3458Session::new(vec!["0,\"NO ERROR\"".into(), "5,1000".into()]);
        let mut dmm_bad_mode = Hp3458ADriver::new(Box::new(mock_bad_mode));
        assert!(matches!(
            dmm_bad_mode.configure_measurement_with_freq(CalFunction::DcVolts, 100.0, None),
            Err(MeterError::ConfigurationMismatch { .. })
        ));

        // 3. FUNC? range under-capacity (stuck on 0.1 V range when 100 V requested) is caught
        let (mock_low_rng, _) = Mock3458Session::new(vec!["0,\"NO ERROR\"".into(), "1,0.1".into()]);
        let mut dmm_low_rng = Hp3458ADriver::new(Box::new(mock_low_rng));
        assert!(matches!(
            dmm_low_rng.configure_measurement_with_freq(CalFunction::DcVolts, 100.0, None),
            Err(MeterError::ConfigurationMismatch { .. })
        ));

        // 4. Valid 1000 V DCV and 600 V @ 1 kHz ACV succeed when FUNC? confirms mode & range
        let (mock_ok, _) = Mock3458Session::new(vec![
            "0,\"NO ERROR\"".into(),
            "1,1000".into(),
            "0,\"NO ERROR\"".into(),
            "ACV,1000".into(),
        ]);
        let mut dmm_ok = Hp3458ADriver::new(Box::new(mock_ok));
        dmm_ok
            .configure_measurement_with_freq(CalFunction::DcVolts, 1000.0, None)
            .unwrap();
        dmm_ok
            .configure_measurement_with_freq(CalFunction::AcVolts, 600.0, Some(1000.0))
            .unwrap();
    }
}
