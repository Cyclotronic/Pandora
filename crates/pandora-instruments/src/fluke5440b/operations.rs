//! High-level IEEE-488.1 operations for the Fluke 5440A/B Direct Voltage Calibrator.

use chrono::Utc;
use pandora_transport::GpibSession;
use std::time::Duration;

use super::{
    cmd_sout, parse_f64_reply, parse_u32_reply, Fluke5440bDriver, Fluke5440bError,
    Fluke5440bLiveState, Fluke5440bSetupStatus, Fluke5440bSpsb, CMD_BSTO, CMD_DIVN, CMD_DIVY,
    CMD_EGRD, CMD_ESNS, CMD_GDNG, CMD_GERR, CMD_GOUT, CMD_GSPB, CMD_GSTS, CMD_GVRS, CMD_IGRD,
    CMD_ISNS, CMD_OPER, CMD_RESET, CMD_STBY, FLUKE_5440B_DIVIDER_MAX_VOLTS, FLUKE_5440B_MAX_VOLTS,
};

impl<S: GpibSession + ?Sized> Fluke5440bDriver<'_, S> {
    fn write_paced(&mut self, cmd: &str) -> Result<(), Fluke5440bError> {
        self.session.write(cmd, self.timeout)?;
        self.pace();
        Ok(())
    }

    fn query_paced(&mut self, cmd: &str) -> Result<String, Fluke5440bError> {
        let reply = self.session.query(cmd, self.timeout)?;
        self.pace();
        Ok(reply)
    }

    /// Query software version (`GVRS`, returns `dd.dd`).
    pub fn query_version(&mut self) -> Result<String, Fluke5440bError> {
        let reply = self.query_paced(CMD_GVRS)?;
        let v = reply.trim().to_string();
        if v.is_empty() {
            return Err(Fluke5440bError::Protocol(
                "empty response to GVRS query".to_string(),
            ));
        }
        Ok(v)
    }

    /// Query Setup Status Byte (`GSTS`).
    pub fn query_status(&mut self) -> Result<Fluke5440bSetupStatus, Fluke5440bError> {
        let reply = self.query_paced(CMD_GSTS)?;
        Fluke5440bSetupStatus::parse(&reply).map_err(Fluke5440bError::Protocol)
    }

    /// Query Remote Error status (`GERR`, `0` = no error).
    pub fn query_error(&mut self) -> Result<u32, Fluke5440bError> {
        let reply = self.query_paced(CMD_GERR)?;
        parse_u32_reply(&reply, "GERR").map_err(Fluke5440bError::Protocol)
    }

    /// Query current programmed output voltage (`GOUT`).
    pub fn query_output(&mut self) -> Result<f64, Fluke5440bError> {
        let reply = self.query_paced(CMD_GOUT)?;
        parse_f64_reply(&reply, "GOUT").map_err(Fluke5440bError::Protocol)
    }

    /// Query Long-Term Operation state (`GDNG`, `0` = idle).
    pub fn query_doing(&mut self) -> Result<u32, Fluke5440bError> {
        let reply = self.query_paced(CMD_GDNG)?;
        parse_u32_reply(&reply, "GDNG").map_err(Fluke5440bError::Protocol)
    }

    /// Query Serial Poll Status Byte (`GSPB`).
    pub fn query_spsb(&mut self) -> Result<Fluke5440bSpsb, Fluke5440bError> {
        let reply = self.query_paced(CMD_GSPB)?;
        Fluke5440bSpsb::parse(&reply).map_err(Fluke5440bError::Protocol)
    }

    /// Probe instrument identity & live state using IEEE-488.1 queries (`GVRS`, `GSTS`, `GOUT`, `GERR`, `GDNG`).
    /// Never sends SCPI `*IDN?`.
    pub fn probe_identity(&mut self) -> Result<Fluke5440bLiveState, Fluke5440bError> {
        let firmware_version = self.query_version()?;
        let status = self.query_status()?;
        let output_volts = self.query_output()?;
        let error_code = self.query_error()?;
        let doing_state = self.query_doing()?;
        Ok(Fluke5440bLiveState {
            updated_at: Utc::now(),
            firmware_version,
            output_volts,
            operate: status.operate,
            divider_enabled: status.divider_on,
            internal_sense: status.internal_sense,
            internal_guard: status.internal_guard,
            rear_output: status.rear_output,
            error_code,
            doing_state,
        })
    }

    /// Reset the calibrator (`RESET`) and wait for recovery (5 s on live hardware).
    pub fn reset(&mut self) -> Result<(), Fluke5440bError> {
        self.write_paced(CMD_RESET)?;
        self.output_engaged = false;
        if !self.inter_cmd_delay.is_zero() {
            std::thread::sleep(Duration::from_secs(5));
        }
        Ok(())
    }

    /// Configure normal voltage mode, sense, guard, and divider routing.
    pub fn configure_terminals(
        &mut self,
        external_sense: bool,
        external_guard: bool,
        divider_enabled: bool,
    ) -> Result<(), Fluke5440bError> {
        self.write_paced(CMD_BSTO)?;
        self.write_paced(if external_sense { CMD_ESNS } else { CMD_ISNS })?;
        self.write_paced(if external_guard { CMD_EGRD } else { CMD_IGRD })?;
        self.write_paced(if divider_enabled { CMD_DIVY } else { CMD_DIVN })?;
        Ok(())
    }

    /// Program a DC voltage output and optionally switch to `OPER`.
    ///
    /// Per Section 4-16 of the Fluke 5440B Operator Manual, programming `SOUT` above ±22 V
    /// automatically trips the calibrator to Standby; when `operate` is true, `OPER` is
    /// sent after `SOUT` so the high-voltage output is cleanly enabled (subject to Pandora's
    /// transport HV interlock).
    pub fn set_dcv_output(
        &mut self,
        volts: f64,
        divider_mode: bool,
        operate: bool,
    ) -> Result<(), Fluke5440bError> {
        let max_v = if divider_mode {
            FLUKE_5440B_DIVIDER_MAX_VOLTS
        } else {
            FLUKE_5440B_MAX_VOLTS
        };
        if !volts.is_finite() || volts.abs() > max_v + 1e-9 {
            return Err(Fluke5440bError::VoltageOutOfRange(volts));
        }
        self.write_paced(if divider_mode { CMD_DIVY } else { CMD_DIVN })?;
        self.write_paced(&cmd_sout(volts))?;
        if operate {
            // Outputs >±22 V trip to Standby on SOUT (Section 4-16); always issue OPER explicitly after SOUT.
            self.write_paced(CMD_OPER)?;
            self.output_engaged = true;
        } else {
            self.write_paced(CMD_STBY)?;
            self.output_engaged = false;
        }
        Ok(())
    }

    /// Return the calibrator to safe Standby (`STBY`, `SOUT 0`).
    pub fn standby(&mut self) -> Result<(), Fluke5440bError> {
        self.write_paced(CMD_STBY)?;
        self.write_paced(&cmd_sout(0.0))?;
        self.output_engaged = false;
        Ok(())
    }
}
