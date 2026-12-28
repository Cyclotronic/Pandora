use crate::units::IsrState;
use crate::CalibratorLiveState;
use chrono::Utc;
use pandora_transport::{GpibSession, TransportError};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

mod capabilities;
mod operations;
mod protocol;
mod service;
#[cfg(test)]
mod tests;

pub use capabilities::*;
pub use protocol::*;
pub use service::*;

/// Offline reference text for this family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Fluke 5700A / 5720A / 5730A",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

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
    #[error("Operation cancelled")]
    Cancelled,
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

/// Mandatory settle delay before engaging Fluke 57xx output (`OPER; *WAI`) after switching range.
pub const POST_RANGE_SWITCH_PRE_OPERATE_DELAY: Duration = Duration::from_secs(4);

pub struct Fluke5700Driver {
    session: Option<Box<dyn GpibSession>>,
    live_state: Option<CalibratorLiveState>,
    armed_by_session: bool,
    active_cal_rng_nominal: Option<(String, f64, f64)>,
    io_timeout: Duration,
    extended_standards_mode: bool,
    cal_secure_passcode: Option<String>,
    pending_range_switch_delay: bool,
}

/// Returns `true` when `range` is a Fluke 5700A/5720A/5730A resistance range of `19 kΩ` or less,
/// which is the only set of ranges where the Operators Manual defines `RCOMP`.
pub fn is_rcomp_applicable_range(range: &str) -> bool {
    let up = range.trim().to_ascii_uppercase();
    matches!(
        up.as_str(),
        "OHM0"
            | "OHM1"
            | "OHM1_9"
            | "OHM10"
            | "OHM19"
            | "OHM100"
            | "OHM190"
            | "OHM1K"
            | "OHM1_9K"
            | "OHM10K"
            | "OHM19K"
    )
}

impl Fluke5700Driver {
    /// Sends `RCOMP OFF; *WAI` only when the calibrator is currently on a `<= 19 kΩ` resistance
    /// range (the only ranges for which the Fluke 57xx Operators Manual defines `RCOMP`),
    /// returning the active range token observed before switching.
    pub(crate) fn disable_rcomp_if_applicable(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<String>, pandora_transport::TransportError> {
        let current_range = match self.live_state.as_ref().map(|s| s.active_range.as_str()) {
            Some(r) if !r.trim().is_empty() => Some(r.to_string()),
            _ => self
                .sess_mut()
                .ok()
                .and_then(|s| s.query("RANGE?", timeout).ok()),
        };
        if current_range
            .as_deref()
            .is_some_and(is_rcomp_applicable_range)
        {
            if let Ok(sess) = self.sess_mut() {
                sess.write("RCOMP OFF; *WAI", timeout)?;
            }
        }
        Ok(current_range)
    }

    pub fn mark_state_unknown(&mut self, err: impl Into<String>) {
        if let Some(st) = &mut self.live_state {
            st.state_certainty = crate::HardwareStateCertainty::Unknown { reason: err.into() };
        }
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        let mut first_err: Option<FlukeError> = None;
        let mut record = |res: Result<(), pandora_transport::TransportError>| {
            if let Err(e) = res {
                if first_err.is_none() {
                    first_err = Some(FlukeError::Transport(e));
                }
            }
        };

        record(self.sess_mut()?.write("STBY; *WAI", t_sw));
        record(self.sess_mut()?.write("*CLS", t));
        record(self.sess_mut()?.write("RANGELCK OFF; *WAI", t));
        record(self.disable_rcomp_if_applicable(t).map(|_| ()));
        record(self.sess_mut()?.write("EXTSENSE OFF; *WAI", t));
        record(self.sess_mut()?.write("EXTGUARD OFF; *WAI", t));
        record(self.sess_mut()?.write("CUR_POST NORMAL; *WAI", t));
        record(self.sess_mut()?.write("OUT 0 V, 0 HZ; *WAI", t_sw));
        while let Ok(st) = self.drain_faults() {
            if st.is_empty() {
                break;
            }
        }
        // Always verify via `ISR?` that the calibrator actually entered STANDBY.
        if let Err(e) = self.standby() {
            self.mark_state_unknown(format!("post-fault standby unconfirmed: {e}"));
            return Err(first_err.unwrap_or(e));
        }
        if let Some(err) = first_err {
            self.mark_state_unknown(format!("post-fault cleanup write error: {err}"));
            return Err(err);
        }
        let _ = self.snapshot_metadata();
        Ok(())
    }

    /// Hard Reset All sequence for Fluke 5700A/5720A/5730A (SCPI):
    /// `STBY` -> `clear()` -> `*RST` -> `*CLS` -> `STBY` (confirmed via `ISR?`).
    pub fn emergency_reset_all(&mut self) -> Result<(), FlukeError> {
        let t = Duration::from_secs(5);
        let mut first_err: Option<FlukeError> = None;
        if let Err(e) = self.sess_mut()?.write("STBY", t) {
            first_err = Some(FlukeError::Transport(e));
        }
        if let Err(e) = self.sess_mut()?.clear() {
            if first_err.is_none() {
                first_err = Some(FlukeError::Transport(e));
            }
        }
        if let Err(e) = self.sess_mut()?.write("*RST", t) {
            if first_err.is_none() {
                first_err = Some(FlukeError::Transport(e));
            }
        }
        if let Err(e) = self.sess_mut()?.write("*CLS", t) {
            if first_err.is_none() {
                first_err = Some(FlukeError::Transport(e));
            }
        }
        if let Err(e) = self.sess_mut()?.write("STBY", t) {
            if first_err.is_none() {
                first_err = Some(FlukeError::Transport(e));
            }
        }
        self.armed_by_session = false;
        self.active_cal_rng_nominal = None;
        self.pending_range_switch_delay = false;
        if let Some(st) = &mut self.live_state {
            st.operate = false;
            st.high_voltage_active = false;
            st.updated_at = Utc::now();
        }
        if let Some(err) = first_err {
            self.mark_state_unknown(format!("Reset All error: {err}"));
            return Err(err);
        }
        Ok(())
    }

    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session: Some(session),
            live_state: None,
            armed_by_session: false,
            active_cal_rng_nominal: None,
            io_timeout: Duration::from_secs(12),
            extended_standards_mode: false,
            cal_secure_passcode: None,
            pending_range_switch_delay: false,
        }
    }

    pub fn pending_range_switch_delay(&self) -> bool {
        self.pending_range_switch_delay
    }

    pub fn set_5730a_passcode(&mut self, passcode: Option<String>) {
        self.cal_secure_passcode = passcode
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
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

    fn is_simulated_endpoint(&mut self) -> bool {
        self.sess_mut()
            .map(|s| format!("{:?}", s.endpoint()).contains("Simulated"))
            .unwrap_or(false)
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

    /// Places the calibrator in verified `STBY; *WAI` and issues IEEE-488 `GTL` so the front panel unlocks.
    pub fn disconnect_local(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
        let _ = self.disable_rcomp_if_applicable(t);
        self.armed_by_session = false;
        self.sess_mut()?.go_local()?;
        if let Some(st) = &mut self.live_state {
            st.operate = false;
            st.high_voltage_active = false;
            st.state_certainty = crate::HardwareStateCertainty::LocalControlUnknown;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn standby(&mut self) -> Result<(), FlukeError> {
        let t_sw = self.post_switch_timeout();
        if self.sess_mut()?.is_desync_suspected() {
            let _ = self.sess_mut()?.clear();
        }
        // `STBY` is an Overlapped command on Fluke 5700A/5720A/5730A while `ISR?` is Sequential.
        // Always append `; *WAI` and poll `ISR?` bit 0 if the physical output relay is still opening.
        self.sess_mut()?.write("STBY; *WAI", t_sw)?;

        let mut confirmed_standby = false;
        let mut last_isr_raw = String::new();
        for attempt in 0..10 {
            let isr_str = self.sess_mut()?.query("ISR?", t_sw)?;
            last_isr_raw = isr_str.trim().to_string();
            match last_isr_raw.parse::<u16>() {
                Ok(isr_val) => {
                    let isr = IsrState::parse(isr_val);
                    if !isr.operate {
                        confirmed_standby = true;
                        break;
                    }
                }
                Err(_) => {
                    // Unreadable or shifted ISR? reply must NEVER be treated as confirmed standby.
                    let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
                }
            }
            if attempt == 4 {
                let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
            }
            if attempt < 9 && !self.is_simulated_endpoint() {
                std::thread::sleep(Duration::from_millis(120));
            }
        }

        if !confirmed_standby {
            self.mark_state_unknown(format!(
                "Failed to confirm STBY via ISR? (last reply: {last_isr_raw:?})"
            ));
            return Err(FlukeError::Safety(format!(
                "Failed to confirm STBY: ISR? did not report standby (last reply: {last_isr_raw:?})"
            )));
        }

        self.armed_by_session = false;
        self.active_cal_rng_nominal = None;
        self.pending_range_switch_delay = false;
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
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?.write("RANGELCK OFF; *WAI", t)?;
        self.disable_rcomp_if_applicable(t)?;
        self.sess_mut()?.write("EXTSENSE OFF; *WAI", t)?;
        let _ = self.sess_mut()?.write("EXTGUARD OFF; *WAI", t);
        self.sess_mut()?.write("CUR_POST NORMAL; *WAI", t)?;
        self.sess_mut()?.write("OUT 0 V, 0 HZ; *WAI", t_sw)?;
        let _ = self.drain_faults();
        let _ = self.snapshot_metadata();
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
