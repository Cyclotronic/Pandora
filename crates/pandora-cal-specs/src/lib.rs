//! Static published OEM manufacturer specification tables for calibrators and reference DMMs.

pub mod calibrator_family;
pub mod datron_specs;
pub mod fluke57xx_specs;
pub mod manual_specs;

pub use calibrator_family::{CalibrationValidationStatus, CalibratorFamily};
