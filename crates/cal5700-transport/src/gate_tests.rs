#[cfg(test)]
mod tests {
    use super::*;
    use crate::TransportError;

    #[test]
    fn test_gate_readonly() {
        assert!(check_gate("*IDN?", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("STBY", WriteGateMode::ReadOnly).is_ok());
        assert!(check_gate("CAL? 1", WriteGateMode::ReadOnly).is_ok());
        
        let res = check_gate("CAL?", WriteGateMode::ReadOnly);
        assert!(matches!(res, Err(TransportError::GateRefused { .. })));
        
        let res = check_gate("FORMAT ALL", WriteGateMode::ReadOnly);
        assert!(matches!(res, Err(TransportError::GateRefused { .. })));
        
        let res = check_gate("OUT 10V", WriteGateMode::ReadOnly);
        assert!(matches!(res, Err(TransportError::GateRefused { .. })));
    }

    #[test]
    fn test_gate_verification() {
        let mode_low = WriteGateMode::VerificationOutput { allow_hv_above_100v: false };
        let mode_high = WriteGateMode::VerificationOutput { allow_hv_above_100v: true };

        assert!(check_gate("OUT 10V", mode_low).is_ok());
        assert!(check_gate("OUT 1000V", mode_high).is_ok());
        
        let res = check_gate("OUT 1000V", mode_low);
        assert!(matches!(res, Err(TransportError::GateRefused { .. })));

        let res = check_gate("CAL_STORE", mode_low);
        assert!(matches!(res, Err(TransportError::GateRefused { .. })));
    }

    #[test]
    fn test_gate_calibration() {
        let mode_locked = WriteGateMode::CalibrationUnlocked { allow_hv_above_100v: true, allow_wizard_cco: false };
        let mode_unlocked = WriteGateMode::CalibrationUnlocked { allow_hv_above_100v: true, allow_wizard_cco: true };

        assert!(check_gate("CAL_STORE", mode_locked).is_ok());
        
        let res = check_gate("WIZARD", mode_locked);
        assert!(matches!(res, Err(TransportError::GateRefused { .. })));
        
        assert!(check_gate("WIZARD", mode_unlocked).is_ok());
    }
}
