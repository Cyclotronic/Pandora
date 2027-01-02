//! Driver-agnostic diagnostic notices and live instrument telemetry snapshots.
//!
//! These types form the Phase 1 boundary between instrument drivers and UI/logging
//! layers so GUI panels render severity badges and Virtual Front Panel telemetry
//! without hardcoding model-specific fault codes or state branches.

use crate::HardwareStateCertainty;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Severity classification for instrument diagnostic, self-test, and bus events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    /// Informational notice (e.g. code `0` or absent optional hardware assembly).
    Info,
    /// Non-fatal operational warning that warrants operator attention.
    Warn,
    /// Hardware or protocol fault requiring operator inspection.
    Fault,
}

impl DiagnosticSeverity {
    /// Uppercase badge label suitable for GUI pills, VFD readouts, and logs.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Fault => "FAULT",
        }
    }

    pub const fn is_info(self) -> bool {
        matches!(self, Self::Info)
    }

    pub const fn is_warn(self) -> bool {
        matches!(self, Self::Warn)
    }

    pub const fn is_fault(self) -> bool {
        matches!(self, Self::Fault)
    }
}

/// Structured, driver-classified instrument diagnostic or fault-queue entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticNotice {
    pub code: u16,
    pub severity: DiagnosticSeverity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl DiagnosticNotice {
    pub fn new(
        code: u16,
        severity: DiagnosticSeverity,
        message: impl Into<String>,
        source: Option<String>,
    ) -> Self {
        Self {
            code,
            severity,
            message: message.into(),
            source,
        }
    }

    /// Formats the notice concisely for VFD / single-line status displays (`"3904: ..."`).
    pub fn display_summary(&self) -> String {
        if self.message.trim().is_empty() {
            format!("Code {}", self.code)
        } else {
            format!("{}: {}", self.code, self.message)
        }
    }
}

/// Key/value auxiliary readout displayed alongside a primary Virtual Front Panel value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryAuxField {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<DiagnosticSeverity>,
    #[serde(default)]
    pub emphasized: bool,
}

/// Driver-agnostic live telemetry snapshot rendered by GUI Virtual Front Panels and status decks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstrumentLiveTelemetry {
    pub instrument_label: String,
    pub serial: String,
    pub updated_at: DateTime<Utc>,
    pub certainty: HardwareStateCertainty,
    /// `true` when an active source/calibrator output is energized (`OPERATE`), `false` in `STANDBY` or for passive meters.
    pub output_energized: bool,
    pub high_voltage_active: bool,
    pub primary_value: Option<f64>,
    pub primary_unit: String,
    pub frequency_hz: Option<f64>,
    pub active_range_label: String,
    pub range_locked: bool,
    pub uncertainty_ppm: Option<f64>,
    pub internal_temp_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<DiagnosticNotice>,
    #[serde(default)]
    pub aux_fields: Vec<TelemetryAuxField>,
}
