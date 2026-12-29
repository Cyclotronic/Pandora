//! Canonical `DigitalCalReport` model for Pandora 0.8.x.
//!
//! Represents machine-readable calibration certificates attached to an [`InstrumentFootprint`]
//! (originating from native PPS v2.0, JSON, or future PTB DCC v3.3 XML codecs) so the live
//! uncertainty recalculation engine can select *"As-Calibrated Certificate"* alongside published
//! manufacturer intervals.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Origin format of a [`DigitalCalReport`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalReportFormat {
    #[default]
    NativePps,
    NativeJson,
    PtbDccV33,
}

/// Electrical or physical measurement function recorded on a calibration certificate point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasureFunction {
    Dcv,
    Acv,
    Dci,
    Aci,
    Ohm2W,
    Ohm4W,
    Freq,
    Temp,
    Ratio,
}

impl MeasureFunction {
    pub const fn pps_code(self) -> &'static str {
        match self {
            Self::Dcv => "DCV",
            Self::Acv => "ACV",
            Self::Dci => "DCI",
            Self::Aci => "ACI",
            Self::Ohm2W => "OHM2W",
            Self::Ohm4W => "OHM",
            Self::Freq => "FREQ",
            Self::Temp => "TEMP",
            Self::Ratio => "RATIO",
        }
    }

    pub fn from_pps_code(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "DCV" | "V_DC" => Ok(Self::Dcv),
            "ACV" | "V_AC" => Ok(Self::Acv),
            "DCI" | "I_DC" => Ok(Self::Dci),
            "ACI" | "I_AC" => Ok(Self::Aci),
            "OHM2W" | "RES2W" => Ok(Self::Ohm2W),
            "OHM" | "OHM4W" | "RES" | "RES4W" => Ok(Self::Ohm4W),
            "FREQ" | "HZ" => Ok(Self::Freq),
            "TEMP" | "C" => Ok(Self::Temp),
            "RATIO" => Ok(Self::Ratio),
            other => Err(format!("Unknown measurement function `{other}`")),
        }
    }
}

/// Probability distribution associated with an uncertainty component.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UncDistribution {
    #[default]
    Normal,
    Rectangular,
    Triangular,
    UShaped,
}

impl UncDistribution {
    pub const fn pps_code(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Rectangular => "rectangular",
            Self::Triangular => "triangular",
            Self::UShaped => "u_shaped",
        }
    }

    pub fn from_pps_code(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "normal" | "gaussian" | "norm" => Ok(Self::Normal),
            "rectangular" | "uniform" | "rect" => Ok(Self::Rectangular),
            "triangular" | "tri" => Ok(Self::Triangular),
            "u_shaped" | "ushaped" | "u" => Ok(Self::UShaped),
            other => Err(format!("Unknown uncertainty distribution `{other}`")),
        }
    }
}

/// Single calibrated test point recorded inside a [`DigitalCalReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalReportPoint {
    pub function: MeasureFunction,
    #[serde(default)]
    pub range_label: Option<String>,
    pub nominal_si: f64,
    #[serde(default)]
    pub freq_hz: f64,
    pub measured_si: f64,
    /// Expanded uncertainty $U$ in base SI units (`V`, `A`, `Ω`, `Hz`, `°C`, or dimensionless ratio).
    pub expanded_unc_si: f64,
    /// Coverage factor $k$ (e.g. `2.0`).
    pub coverage_factor_k: f64,
    /// Coverage probability (e.g. `0.9545` for $k=2$ normal).
    pub coverage_prob: f64,
    pub distribution: UncDistribution,
    /// Effective degrees of freedom (`None` represents $\infty$).
    #[serde(default)]
    pub dof: Option<f64>,
    /// Optional traceability reference Footprint ID of the higher-level Standard used.
    #[serde(default)]
    pub reference_id: Option<String>,
}

impl CalReportPoint {
    /// Standard ($1\sigma$) uncertainty in base SI units: $u = U / k$.
    pub fn standard_unc_si(&self) -> f64 {
        let k = if self.coverage_factor_k.is_finite() && self.coverage_factor_k > 0.0 {
            self.coverage_factor_k
        } else {
            2.0
        };
        self.expanded_unc_si.abs() / k
    }

    /// Expanded uncertainty expressed in ppm of `|nominal_si|` (returns `None` at zero nominal).
    pub fn expanded_unc_ppm(&self) -> Option<f64> {
        if self.nominal_si.abs() > 1e-15 {
            Some((self.expanded_unc_si.abs() / self.nominal_si.abs()) * 1e6)
        } else {
            None
        }
    }
}

/// Result of looking up an as-calibrated uncertainty from a [`DigitalCalReport`].
#[derive(Debug, Clone, PartialEq)]
pub struct CalReportLookup {
    pub exact_match: bool,
    pub measured_si: f64,
    pub expanded_unc_si: f64,
    pub coverage_factor_k: f64,
    pub reference_id: Option<String>,
}

/// Canonical machine-readable calibration certificate attached to an instrument Footprint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DigitalCalReport {
    pub cert_id: String,
    #[serde(default)]
    pub footprint_id: Option<String>,
    pub issuer: String,
    /// ISO-8601 calibration date (`YYYY-MM-DD`).
    pub cal_date: String,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub pdf_path: Option<String>,
    #[serde(default)]
    pub pdf_sha256: Option<String>,
    #[serde(default)]
    pub ambient_temp_c: Option<f64>,
    #[serde(default)]
    pub ambient_temp_tol_c: Option<f64>,
    #[serde(default)]
    pub ambient_rh_pct: Option<f64>,
    #[serde(default)]
    pub ambient_rh_tol_pct: Option<f64>,
    #[serde(default)]
    pub source_format: CalReportFormat,
    #[serde(default)]
    pub points: Vec<CalReportPoint>,
}

impl DigitalCalReport {
    /// Serializes this certificate to pretty JSON.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parses a certificate from JSON.
    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Computes lowercase hex SHA-256 of raw PDF bytes for integrity linking on a Footprint.
    pub fn sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        hex::encode(hasher.finalize())
    }

    /// Looks up the calibrated value and expanded uncertainty for a given function, nominal, and
    /// frequency (`freq_hz == 0.0` for DC / resistance).
    ///
    /// First checks for an exact match (within 0.1% relative tolerance on nominal & frequency);
    /// otherwise selects the closest calibrated point of the same function & polarity.
    pub fn lookup_point(
        &self,
        function: MeasureFunction,
        nominal_si: f64,
        freq_hz: f64,
    ) -> Option<CalReportLookup> {
        let candidates: Vec<&CalReportPoint> = self
            .points
            .iter()
            .filter(|p| p.function == function)
            .collect();
        if candidates.is_empty() {
            return None;
        }

        let is_close = |a: f64, b: f64| -> bool {
            let scale = a.abs().max(b.abs()).max(1e-12);
            (a - b).abs() / scale <= 1e-3
        };

        if let Some(exact) = candidates
            .iter()
            .find(|p| is_close(p.nominal_si, nominal_si) && is_close(p.freq_hz, freq_hz))
        {
            return Some(CalReportLookup {
                exact_match: true,
                measured_si: exact.measured_si,
                expanded_unc_si: exact.expanded_unc_si,
                coverage_factor_k: exact.coverage_factor_k,
                reference_id: exact.reference_id.clone(),
            });
        }

        // Nearest point fallback within the same function (preferring matching sign when non-zero).
        let best = candidates.iter().min_by(|a, b| {
            let score = |p: &CalReportPoint| -> f64 {
                let sign_penalty = if nominal_si != 0.0
                    && p.nominal_si != 0.0
                    && nominal_si.signum() != p.nominal_si.signum()
                {
                    1e9
                } else {
                    0.0
                };
                let nom_dist = (p.nominal_si - nominal_si).abs() / nominal_si.abs().max(1e-12);
                let freq_dist = (p.freq_hz - freq_hz).abs() / freq_hz.abs().max(1.0);
                sign_penalty + nom_dist + 0.5 * freq_dist
            };
            score(a).total_cmp(&score(b))
        })?;

        Some(CalReportLookup {
            exact_match: false,
            measured_si: best.measured_si,
            expanded_unc_si: best.expanded_unc_si,
            coverage_factor_k: best.coverage_factor_k,
            reference_id: best.reference_id.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report() -> DigitalCalReport {
        DigitalCalReport {
            cert_id: "CAL-2026-0412".into(),
            footprint_id: Some("FP_DMM_1281_A".into()),
            issuer: "Example Metrology Lab".into(),
            cal_date: "2026-06-15".into(),
            due_date: Some("2027-06-15".into()),
            pdf_path: Some("CAL-2026-0412_1281.pdf".into()),
            pdf_sha256: Some(DigitalCalReport::sha256_hex(b"%PDF-1.7 sample")),
            ambient_temp_c: Some(23.0),
            ambient_temp_tol_c: Some(0.5),
            ambient_rh_pct: Some(45.0),
            ambient_rh_tol_pct: Some(5.0),
            source_format: CalReportFormat::NativeJson,
            points: vec![
                CalReportPoint {
                    function: MeasureFunction::Dcv,
                    range_label: Some("10V".into()),
                    nominal_si: 10.0,
                    freq_hz: 0.0,
                    measured_si: 9.999_998_2,
                    expanded_unc_si: 1.8e-6,
                    coverage_factor_k: 2.0,
                    coverage_prob: 0.9545,
                    distribution: UncDistribution::Normal,
                    dof: None,
                    reference_id: Some("FP_JVS_01".into()),
                },
                CalReportPoint {
                    function: MeasureFunction::Ohm4W,
                    range_label: Some("10k".into()),
                    nominal_si: 10_000.0,
                    freq_hz: 0.0,
                    measured_si: 10_000.012,
                    expanded_unc_si: 0.008,
                    coverage_factor_k: 2.0,
                    coverage_prob: 0.9545,
                    distribution: UncDistribution::Normal,
                    dof: None,
                    reference_id: Some("FP_SR104_01".into()),
                },
            ],
        }
    }

    #[test]
    fn json_round_trip_and_exact_lookup() {
        let rep = sample_report();
        let json = rep.to_json_pretty().expect("serialize");
        let parsed = DigitalCalReport::from_json(&json).expect("deserialize");
        assert_eq!(parsed, rep);

        let hit = parsed
            .lookup_point(MeasureFunction::Dcv, 10.0, 0.0)
            .expect("exact 10V hit");
        assert!(hit.exact_match);
        assert!((hit.expanded_unc_si - 1.8e-6).abs() < 1e-15);
        assert_eq!(hit.reference_id.as_deref(), Some("FP_JVS_01"));
    }

    #[test]
    fn expanded_unc_ppm_and_standard_unc() {
        let pt = &sample_report().points[0];
        assert!((pt.standard_unc_si() - 0.9e-6).abs() < 1e-15);
        assert!((pt.expanded_unc_ppm().unwrap() - 0.18).abs() < 1e-9);
    }
}
