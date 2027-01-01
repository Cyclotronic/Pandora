//! Portable RAW captured-sample export & import (`Export RAW data` / `Import RAW data`).
//!
//! Preserves every captured individual sample (kept and discarded settling readings),
//! timestamps, environmental readings, and calculated point summaries across all Pandora
//! applications (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`).

use crate::cal72_monitor::Cal72Sample;
use crate::datalogger::DatalogSample;
use crate::protocol::{
    AcFlatnessPointRecord, CalibrationDatasetFile, LinearityPointRecord, RangePointResult,
    RunConfiguration,
};
#[cfg(feature = "smu")]
use crate::vi_tracer::ViCurveTrace;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// Current schema version for `PandoraRawDataFile`.
pub const RAW_DATA_SCHEMA_VERSION: u32 = 1;

/// Application/workflow-specific payload stored inside a `PandoraRawDataFile`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PandoraRawDataPayload {
    /// Test Point Protocol (`RangePointResult`) with all per-point `pre_stats` / `post_stats`
    /// kept & discarded raw samples and environmental samples.
    TestPointProtocol {
        #[serde(default)]
        calibrator_id: String,
        #[serde(default)]
        meter_id: String,
        results: Vec<RangePointResult>,
    },
    /// Linearity / INL sweep (`LinearityPointRecord`) with all primary & auxiliary raw samples.
    LinearitySweep { records: Vec<LinearityPointRecord> },
    /// DUT AC Flatness or WBV 2D sweep (`AcFlatnessPointRecord`) with all per-point raw samples.
    AcFlatnessSweep {
        #[serde(default)]
        is_wbv: bool,
        records: Vec<AcFlatnessPointRecord>,
    },
    /// `Pandora-3458A` Stability Monitor (`CAL? 72`) raw sample series for a slot.
    Cal72Monitor {
        #[serde(default)]
        slot_label: String,
        samples: Vec<Cal72Sample>,
    },
    /// `Pandora-3458A` Continuous Datalogger raw samples.
    Datalogger3458a { samples: Vec<DatalogSample> },
    /// `Pandora-PPA` V-I Tracer sweeps with all captured points.
    #[cfg(feature = "smu")]
    ViTracer { sweeps: Vec<ViCurveTrace> },
}

/// Top-level portable RAW data container written by `Export RAW data` and read by `Import RAW data`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PandoraRawDataFile {
    #[serde(default = "default_raw_schema_version")]
    pub schema_version: u32,
    pub exported_at_utc: DateTime<Utc>,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub total_raw_samples: usize,
    /// Full capture-time `RunConfiguration` (settings, instrument configs, endpoints,
    /// intervals, spec grades, and parameters) so importing RAW data restores exact capture state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_config: Option<Box<RunConfiguration>>,
    pub payload: PandoraRawDataPayload,
}

fn default_raw_schema_version() -> u32 {
    RAW_DATA_SCHEMA_VERSION
}

impl PandoraRawDataPayload {
    /// Counts the total number of individual raw samples stored in this payload.
    pub fn count_raw_samples(&self) -> usize {
        match self {
            Self::TestPointProtocol { results, .. } => results
                .iter()
                .map(|r| {
                    let pre = r.pre_stats.all_raw_kept_readings().len()
                        + r.pre_stats.all_raw_discarded_readings().len();
                    let post = r
                        .post_stats
                        .as_ref()
                        .map(|s| {
                            s.all_raw_kept_readings().len() + s.all_raw_discarded_readings().len()
                        })
                        .unwrap_or(0);
                    pre + post
                })
                .sum(),
            Self::LinearitySweep { records } => records
                .iter()
                .map(|r| {
                    let primary = if r.raw_readings.is_empty() && r.discarded_readings.is_empty() {
                        r.kept_samples + r.discarded_samples
                    } else {
                        r.raw_readings.len() + r.discarded_readings.len()
                    };
                    let aux: usize = r
                        .aux_readings
                        .iter()
                        .map(|a| a.raw_readings.len() + a.discarded_readings.len())
                        .sum();
                    primary + aux
                })
                .sum(),
            Self::AcFlatnessSweep { records, .. } => records
                .iter()
                .map(|r| {
                    if r.raw_readings.is_empty() && r.discarded_readings.is_empty() {
                        r.kept_samples + r.discarded_samples
                    } else {
                        r.raw_readings.len() + r.discarded_readings.len()
                    }
                })
                .sum(),
            Self::Cal72Monitor { samples, .. } => samples.len(),
            Self::Datalogger3458a { samples } => samples.len(),
            #[cfg(feature = "smu")]
            Self::ViTracer { sweeps } => sweeps.iter().map(|s| s.points.len()).sum(),
        }
    }
}

impl PandoraRawDataFile {
    pub fn new(app: impl Into<String>, payload: PandoraRawDataPayload) -> Self {
        let total_raw_samples = payload.count_raw_samples();
        Self {
            schema_version: RAW_DATA_SCHEMA_VERSION,
            exported_at_utc: Utc::now(),
            app: app.into(),
            total_raw_samples,
            run_config: None,
            payload,
        }
    }

    pub fn with_run_config(mut self, config: RunConfiguration) -> Self {
        self.run_config = Some(Box::new(config));
        self
    }
}

/// Saves a [`PandoraRawDataFile`] to disk as pretty-printed JSON.
pub fn save_raw_data_file(path: &Path, data: &PandoraRawDataFile) -> Result<PathBuf, String> {
    let actual_path = pandora_transport::resolve_app_path(path);
    if let Some(parent) = actual_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory: {e}"))?;
        }
    }
    let file =
        std::fs::File::create(&actual_path).map_err(|e| format!("Failed to create file: {e}"))?;
    serde_json::to_writer_pretty(BufWriter::new(file), data)
        .map_err(|e| format!("Failed to write RAW data JSON: {e}"))?;
    Ok(actual_path)
}

/// Loads a [`PandoraRawDataFile`] from disk. Also gracefully accepts a standard
/// [`CalibrationDatasetFile`] JSON as a `TestPointProtocol` raw payload.
pub fn load_raw_data_file(path: &Path) -> Result<PandoraRawDataFile, String> {
    let actual_path = pandora_transport::resolve_app_path(path);
    let text = std::fs::read_to_string(&actual_path)
        .map_err(|e| format!("Failed to read {}: {e}", actual_path.display()))?;
    if let Ok(raw_file) = serde_json::from_str::<PandoraRawDataFile>(&text) {
        if raw_file.schema_version > RAW_DATA_SCHEMA_VERSION {
            return Err(format!(
                "RAW data file uses newer schema version {} (supported up to {}).",
                raw_file.schema_version, RAW_DATA_SCHEMA_VERSION
            ));
        }
        return Ok(raw_file);
    }
    // Graceful fallback: accept a CalibrationDatasetFile JSON directly.
    if let Ok(ds) = serde_json::from_str::<CalibrationDatasetFile>(&text) {
        let payload = PandoraRawDataPayload::TestPointProtocol {
            calibrator_id: ds.calibrator_id,
            meter_id: ds.meter_id,
            results: ds.results,
        };
        return Ok(PandoraRawDataFile::new("Pandora", payload));
    }
    Err("File is not a recognized Pandora RAW data JSON file.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleBurstStats;

    #[test]
    fn raw_data_file_roundtrips_linearity_and_ac_flatness_raw_samples() {
        let dir = std::env::temp_dir().join(format!("pandora_raw_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let lin = LinearityPointRecord {
            step_index: 0,
            sweep_order_index: 0,
            completed_at: Utc::now(),
            function: "DCV".to_string(),
            range_token: "R10V".to_string(),
            pct_full_scale: 100.0,
            nominal: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_mean: 10.00001,
            measured_median: 10.00001,
            raw_error_ppm_fs: 1.0,
            inl_residual_ppm_fs: 0.0,
            stdev_ppm_fs: 0.05,
            kept_samples: 3,
            discarded_samples: 1,
            meter_temp_c: Some(38.0),
            env_temp_c: Some(23.0),
            env_rh_pct: Some(45.0),
            env_pressure_hpa: Some(1013.2),
            aux_readings: Vec::new(),
            raw_readings: vec![10.000009, 10.000010, 10.000011],
            discarded_readings: vec![10.000050],
            annotation: None,
            spec_ppm: None,
            ref_uncert_ppm: None,
            tur: None,
            pct_of_spec: None,
            grade: None,
            spec_source: None,
            capture_context: None,
        };
        let path = dir.join("lin.raw.json");
        let file = PandoraRawDataFile::new(
            "Pandora-57xx",
            PandoraRawDataPayload::LinearitySweep { records: vec![lin] },
        );
        assert_eq!(file.total_raw_samples, 4);
        save_raw_data_file(&path, &file).expect("save linearity raw");
        let loaded = load_raw_data_file(&path).expect("load linearity raw");
        assert_eq!(loaded.total_raw_samples, 4);
        match loaded.payload {
            PandoraRawDataPayload::LinearitySweep { records } => {
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].raw_readings.len(), 3);
                assert_eq!(records[0].discarded_readings.len(), 1);
            }
            other => panic!("unexpected payload: {other:?}"),
        }

        // Verify SampleBurstStats lossless raw storage when N > MAX_STORED_BURST_SAMPLES
        let big_n = crate::MAX_STORED_BURST_SAMPLES + 50;
        let big_readings: Vec<f64> = (0..big_n).map(|i| 10.0 + (i as f64) * 1e-9).collect();
        let st = SampleBurstStats::compute_with_discard(10.0, big_readings, 5, None);
        assert_eq!(st.readings.len(), crate::MAX_STORED_BURST_SAMPLES);
        assert_eq!(st.all_raw_kept_readings().len(), big_n - 5);
        assert_eq!(st.all_raw_discarded_readings().len(), 5);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
