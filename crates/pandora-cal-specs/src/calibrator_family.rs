//! Calibrator family identifiers and OEM live-calibration validation gates.

use serde::{Deserialize, Serialize};

/// OEM manual audit and bench-validation status for live hardware calibration/adjustment
/// procedures.
///
/// Only workflows explicitly audited line-by-line against OEM calibration/service manuals
/// and bench-verified are permitted to transmit live adjustment or NVM/EEPROM write commands
/// to physical hardware. All other workflows remain locked to dry-run preview / simulator mode.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationValidationStatus {
    /// Audited against OEM manuals and bench-verified; live hardware execution is allowed.
    OemValidated,
    /// Awaiting line-by-line OEM manual validation; restricted to Simulator / Dry-Run Preview.
    DryRunOnly,
}

impl CalibrationValidationStatus {
    pub const fn is_live_allowed(self) -> bool {
        matches!(self, Self::OemValidated)
    }
}

/// Calibrator instrument family supported across `57xxCal` and `DatronCal`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CalibratorFamily {
    Fluke5700A,
    Fluke5700Aep,
    #[default]
    #[serde(alias = "fluke57xx")]
    Fluke5720A,
    Fluke5730A,
    #[serde(alias = "fluke5440a", alias = "fluke5440")]
    Fluke5440B,
    Fluke5450A,
    Datron4808,
    Datron4708,
    #[serde(alias = "datron4200")]
    Datron4200A,
}

impl CalibratorFamily {
    pub const ALL: [Self; 9] = [
        Self::Fluke5700A,
        Self::Fluke5700Aep,
        Self::Fluke5720A,
        Self::Fluke5730A,
        Self::Fluke5440B,
        Self::Fluke5450A,
        Self::Datron4808,
        Self::Datron4708,
        Self::Datron4200A,
    ];

    pub const FLUKE_ALL: [Self; 4] = [
        Self::Fluke5700A,
        Self::Fluke5700Aep,
        Self::Fluke5720A,
        Self::Fluke5730A,
    ];

    pub const DATRON_ALL: [Self; 3] = [Self::Datron4808, Self::Datron4708, Self::Datron4200A];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fluke5700A => "Fluke 5700A",
            Self::Fluke5700Aep => "Fluke 5700A/EP",
            Self::Fluke5720A => "Fluke 5720A",
            Self::Fluke5730A => "Fluke 5730A",
            Self::Fluke5440B => "Fluke 5440A/B (DCV)",
            Self::Fluke5450A => "Fluke 5450A (Resistance)",
            Self::Datron4808 => "Datron / Wavetek 4808",
            Self::Datron4708 => "Datron / Wavetek 4708",
            Self::Datron4200A => "Datron / Wavetek 4200A (AC)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Fluke5700A => "5700A",
            Self::Fluke5700Aep => "5700A/EP",
            Self::Fluke5720A => "5720A",
            Self::Fluke5730A => "5730A",
            Self::Fluke5440B => "5440A/B",
            Self::Fluke5450A => "5450A",
            Self::Datron4808 => "Datron 4808",
            Self::Datron4708 => "Datron 4708",
            Self::Datron4200A => "Datron 4200A",
        }
    }

    /// Filesystem-safe lowercase slug identifying the active calibrator in exported
    /// report/data filenames (e.g. `datron4708`, `datron4200a`, `fluke5720a`, `fluke5440b`).
    pub const fn filename_slug(self) -> &'static str {
        match self {
            Self::Fluke5700A => "fluke5700a",
            Self::Fluke5700Aep => "fluke5700a_ep",
            Self::Fluke5720A => "fluke5720a",
            Self::Fluke5730A => "fluke5730a",
            Self::Fluke5440B => "fluke5440b",
            Self::Fluke5450A => "fluke5450a",
            Self::Datron4808 => "datron4808",
            Self::Datron4708 => "datron4708",
            Self::Datron4200A => "datron4200a",
        }
    }

    pub const fn is_datron(self) -> bool {
        matches!(
            self,
            Self::Datron4808 | Self::Datron4708 | Self::Datron4200A
        )
    }

    /// True when this calibrator supports AC functions only (ACV / ACI; DCV, DCI, and Ohms disabled).
    pub const fn is_ac_only(self) -> bool {
        matches!(self, Self::Datron4200A)
    }

    /// Converts a Datron `CalibratorFamily` variant into its corresponding `DatronModel`.
    pub const fn to_datron_model(self) -> pandora_instruments::DatronModel {
        match self {
            Self::Datron4708 => pandora_instruments::DatronModel::Datron4708,
            Self::Datron4200A => pandora_instruments::DatronModel::Datron4200A,
            _ => pandora_instruments::DatronModel::Datron4808,
        }
    }

    /// True for the Fluke 5700A / 5720A / 5730A SCPI multifunction calibrator family.
    /// Intentionally `false` for `Fluke5450A` (IEEE-488.1 resistance-only calibrator).
    pub const fn is_fluke(self) -> bool {
        matches!(
            self,
            Self::Fluke5700A | Self::Fluke5700Aep | Self::Fluke5720A | Self::Fluke5730A
        )
    }

    /// True for the Fluke 5440A / 5440B IEEE-488.1 Direct Voltage Calibrator.
    pub const fn is_fluke_5440(self) -> bool {
        matches!(self, Self::Fluke5440B)
    }

    /// True when this calibrator supports DC voltage outputs only (AC, current, and resistance disabled).
    pub const fn is_dcv_only(self) -> bool {
        matches!(self, Self::Fluke5440B)
    }

    /// True for the Fluke 5450A IEEE-488.1 Resistance Calibrator.
    pub const fn is_fluke_5450a(self) -> bool {
        matches!(self, Self::Fluke5450A)
    }

    /// True when this calibrator supports resistance outputs only (non-resistance functions disabled).
    pub const fn is_resistance_only(self) -> bool {
        matches!(self, Self::Fluke5450A)
    }

    /// OEM manual validation status for live hardware calibration/adjustment workflows.
    pub const fn calibration_validation_status(self) -> CalibrationValidationStatus {
        match self {
            Self::Fluke5700A
            | Self::Fluke5700Aep
            | Self::Fluke5720A
            | Self::Fluke5730A
            | Self::Fluke5450A
            | Self::Datron4808
            | Self::Datron4708 => CalibrationValidationStatus::OemValidated,
            Self::Fluke5440B | Self::Datron4200A => CalibrationValidationStatus::DryRunOnly,
        }
    }

    /// Returns `true` when this calibrator's adjustment/NVM procedures are OEM-validated for live hardware.
    pub const fn oem_calibration_validated(self) -> bool {
        self.calibration_validation_status().is_live_allowed()
    }

    pub const fn sub_profile_key(self) -> &'static str {
        match self {
            Self::Fluke5700A => "fluke5700a",
            Self::Fluke5700Aep => "fluke5700aep",
            Self::Fluke5720A => "fluke5720a",
            Self::Fluke5730A => "fluke5730a",
            Self::Fluke5440B => "fluke5440b",
            Self::Fluke5450A => "fluke5450a",
            Self::Datron4808 => "datron4808",
            Self::Datron4708 => "datron4708",
            Self::Datron4200A => "datron4200a",
        }
    }
}
