//! Auto-scheduled `CAL_CHK` and Self-Diagnostics scheduler configuration, status,
//! and crash-safe CSV history persistence for Fluke 57xx calibrators and Fluke 5790A/5790B voltmeters.

use crate::protocol::RunConfiguration;
use chrono::{DateTime, Utc};
use pandora_transport::EndpointConfig;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

fn default_interval_minutes() -> u32 {
    240
}

fn default_sim_accelerated_secs() -> u32 {
    10
}

fn default_true() -> bool {
    true
}

/// User-configured auto-schedule for periodic Fluke 57xx `CAL_CHK` / `*TST? + DIAG`
/// and Fluke 5790A / 5790B `*TST?` / `DIAG ALL` diagnostic runs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServiceScheduleConfig {
    /// Run Fluke 5700A/5720A/5730A internal `CAL_CHK` (CalCheck) in `STBY`.
    #[serde(default = "default_true")]
    pub run_57xx_cal_chk: bool,
    /// Run Fluke 5700A/5720A/5730A full self-diagnostics (`*TST?` + `DIAG` with `DIAGFLT CONT`) in `STBY`.
    #[serde(default)]
    pub run_57xx_diag: bool,
    /// Run Fluke 5790A / 5790B built-in self-test (`*TST?` + `ERR?`).
    #[serde(default)]
    pub run_5790a_self_test: bool,
    /// Run Fluke 5790A / 5790B full internal diagnostics (`*TST?` + `DIAGFLT CONT` + `DIAG ALL`).
    /// When enabled, subsumes `run_5790a_self_test` so `*TST?` is not executed twice per cycle.
    #[serde(default)]
    pub run_5790a_full_diag: bool,
    /// Scheduled interval between cycles in minutes (`1..=43200`, default `240` = 4 h).
    #[serde(default = "default_interval_minutes")]
    pub interval_minutes: u32,
    /// When all selected target endpoints are `EndpointConfig::Simulated` and this is `> 0`,
    /// ticks every `sim_accelerated_secs` wall-clock seconds so offline testing runs interactively.
    #[serde(default = "default_sim_accelerated_secs")]
    pub sim_accelerated_secs: u32,
    /// Execute the first cycle immediately upon starting the schedule (vs. waiting one interval).
    #[serde(default = "default_true")]
    pub run_immediately: bool,
}

impl Default for ServiceScheduleConfig {
    fn default() -> Self {
        Self {
            run_57xx_cal_chk: true,
            run_57xx_diag: false,
            run_5790a_self_test: false,
            run_5790a_full_diag: false,
            interval_minutes: default_interval_minutes(),
            sim_accelerated_secs: default_sim_accelerated_secs(),
            run_immediately: true,
        }
    }
}

impl ServiceScheduleConfig {
    /// Returns true if at least one supported task is enabled for the active bench configuration.
    pub fn any_effective_task_for(&self, cfg: &RunConfiguration) -> bool {
        let wants_57xx =
            cfg.calibrator_family.is_fluke() && (self.run_57xx_cal_chk || self.run_57xx_diag);
        let wants_5790 = cfg.meter_5790a_endpoint.is_some()
            && (self.run_5790a_self_test || self.run_5790a_full_diag);
        wants_57xx || wants_5790
    }

    /// Returns true if every enabled & applicable target endpoint uses `EndpointConfig::Simulated`.
    pub fn all_selected_are_simulated(&self, cfg: &RunConfiguration) -> bool {
        let mut any = false;
        if cfg.calibrator_family.is_fluke() && (self.run_57xx_cal_chk || self.run_57xx_diag) {
            any = true;
            if !matches!(cfg.calibrator_endpoint, EndpointConfig::Simulated { .. }) {
                return false;
            }
        }
        if cfg.meter_5790a_endpoint.is_some()
            && (self.run_5790a_self_test || self.run_5790a_full_diag)
        {
            any = true;
            if !matches!(
                cfg.meter_5790a_endpoint,
                Some(EndpointConfig::Simulated { .. })
            ) {
                return false;
            }
        }
        any
    }

    /// Effective interval in seconds between scheduled cycles.
    pub fn effective_interval_secs(&self, cfg: &RunConfiguration) -> u64 {
        if self.all_selected_are_simulated(cfg) && self.sim_accelerated_secs > 0 {
            u64::from(self.sim_accelerated_secs.max(1))
        } else {
            u64::from(self.interval_minutes.clamp(1, 43_200)) * 60
        }
    }

    /// Validates that at least one task is selected and compatible with the configured bench.
    pub fn validate_for_config(&self, cfg: &RunConfiguration) -> Result<(), String> {
        let wants_57xx = self.run_57xx_cal_chk || self.run_57xx_diag;
        let wants_5790 = self.run_5790a_self_test || self.run_5790a_full_diag;
        if !wants_57xx && !wants_5790 {
            return Err(
                "Select at least one scheduled task (57xx CAL_CHK, 57xx Diagnostics, or 5790A/B Diagnostics)."
                    .to_string(),
            );
        }
        if !self.any_effective_task_for(cfg) {
            if wants_57xx && !cfg.calibrator_family.is_fluke() {
                return Err(format!(
                    "Scheduled 57xx tasks require an active Fluke 5700A/5720A/5730A calibrator (current: {}).",
                    cfg.calibrator_family.label()
                ));
            }
            if wants_5790 && cfg.meter_5790a_endpoint.is_none() {
                return Err(
                    "Scheduled Fluke 5790A/5790B diagnostics require an active 5790A/5790B endpoint in Bench Connection."
                        .to_string(),
                );
            }
        }
        Ok(())
    }

    /// Human-readable summary of the active tasks for a given bench configuration.
    pub fn active_task_labels(&self, cfg: &RunConfiguration) -> Vec<String> {
        let mut out = Vec::new();
        if cfg.calibrator_family.is_fluke() {
            if self.run_57xx_cal_chk {
                out.push(format!("{} CAL_CHK", cfg.calibrator_family.short_label()));
            }
            if self.run_57xx_diag {
                out.push(format!("{} DIAG", cfg.calibrator_family.short_label()));
            }
        }
        if cfg.meter_5790a_endpoint.is_some() {
            let lbl = cfg.fluke_5790_model.display_name();
            if self.run_5790a_full_diag {
                out.push(format!("{lbl} DIAG ALL"));
            } else if self.run_5790a_self_test {
                out.push(format!("{lbl} *TST?"));
            }
        }
        out
    }
}

/// Summary record of one completed auto-scheduled `CAL_CHK` / diagnostics cycle.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServiceScheduleCycleRecord {
    pub cycle_number: u64,
    pub completed_at_utc: DateTime<Utc>,
    pub tasks_run: Vec<String>,
    pub passed: bool,
    pub fault_count: usize,
    pub elapsed_secs: f64,
    pub summary: String,
}

/// Live status snapshot emitted by the engine for the Service Diagnostics Auto-Scheduler.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServiceScheduleStatus {
    pub active: bool,
    pub cycle_in_progress: bool,
    pub cycles_completed: u64,
    pub last_cycle_utc: Option<DateTime<Utc>>,
    pub next_due_utc: Option<DateTime<Utc>>,
    pub last_cycle_passed: Option<bool>,
    pub status_text: String,
    pub history_csv_path: Option<PathBuf>,
    pub recent_cycles: Vec<ServiceScheduleCycleRecord>,
}

/// Appends one completed scheduled diagnostic cycle to `<output_dir>/service_schedule_history.csv`.
pub fn append_service_schedule_csv(
    output_dir: &Path,
    record: &ServiceScheduleCycleRecord,
) -> std::io::Result<PathBuf> {
    let resolved_dir = pandora_transport::resolve_app_path(output_dir);
    fs::create_dir_all(&resolved_dir)?;
    let csv_path = resolved_dir.join("service_schedule_history.csv");
    let needs_header = !csv_path.exists()
        || fs::metadata(&csv_path)
            .map(|m| m.len() == 0)
            .unwrap_or(true);
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&csv_path)?;
    if needs_header {
        writeln!(
            f,
            "cycle_number,completed_at_utc,tasks_run,passed,fault_count,elapsed_secs,summary"
        )?;
    }
    let tasks_joined = record.tasks_run.join("; ").replace('"', "\"\"");
    let summary_esc = record.summary.replace('"', "\"\"");
    writeln!(
        f,
        "{},{},\"{}\",{},{},{:.2},\"{}\"",
        record.cycle_number,
        record.completed_at_utc.to_rfc3339(),
        tasks_joined,
        record.passed,
        record.fault_count,
        record.elapsed_secs,
        summary_esc
    )?;
    Ok(csv_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CalibratorFamily;

    #[test]
    fn service_schedule_validation_and_interval_routing() {
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5720A,
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".to_string(),
                pad: 1,
            },
            meter_5790a_endpoint: Some(EndpointConfig::Simulated {
                profile: "fluke5790a".to_string(),
                pad: 6,
            }),
            ..Default::default()
        };

        let mut sched = ServiceScheduleConfig::default();
        assert!(sched.validate_for_config(&cfg).is_ok());
        assert_eq!(sched.effective_interval_secs(&cfg), 10);
        assert_eq!(sched.active_task_labels(&cfg), vec!["5720A CAL_CHK"]);

        // Disable accelerated sim tick -> real interval in seconds
        sched.sim_accelerated_secs = 0;
        sched.interval_minutes = 60;
        assert_eq!(sched.effective_interval_secs(&cfg), 3600);

        // Full 5790A DIAG subsumes *TST?
        sched.run_5790a_self_test = true;
        sched.run_5790a_full_diag = true;
        assert_eq!(
            sched.active_task_labels(&cfg),
            vec!["5720A CAL_CHK", "Fluke 5790A DIAG ALL"]
        );

        // Rejects empty task selection
        let empty = ServiceScheduleConfig {
            run_57xx_cal_chk: false,
            run_57xx_diag: false,
            run_5790a_self_test: false,
            run_5790a_full_diag: false,
            ..Default::default()
        };
        assert!(empty.validate_for_config(&cfg).is_err());

        // Non-57xx calibrator without 5790A rejects 57xx-only schedule
        let mut datron_cfg = cfg.clone();
        datron_cfg.calibrator_family = CalibratorFamily::Datron4808;
        datron_cfg.meter_5790a_endpoint = None;
        let f57_only = ServiceScheduleConfig::default();
        assert!(f57_only.validate_for_config(&datron_cfg).is_err());
    }
}
