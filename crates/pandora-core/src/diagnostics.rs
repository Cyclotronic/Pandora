//! Self-contained diagnostic bundle writer (`<exe_dir>/diagnostics/<app>_*.diag.json` + `.log`)
//! and concise issue tracking system diagnostic summary formatter.

use crate::protocol::{model_display_str, InstrumentUserTags};
use chrono::Utc;
use pandora_instruments::{CalibratorLiveState, Fluke5790ALiveState, Meter3458ALiveState};
use pandora_transport::{exe_base_dir, resolve_app_path, BusEvent};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedDebugBundle {
    pub json_path: PathBuf,
    pub log_path: PathBuf,
    pub clipboard_summary: String,
}

#[derive(Debug, Serialize)]
struct DebugBundlePayload<'a> {
    captured_at_utc: String,
    app_flavor: &'a str,
    version: &'a str,
    git_hash: &'a str,
    os_arch: &'a str,
    exe_base_dir: String,
    abort_reason: Option<&'a str>,
    user_tags: Option<&'a InstrumentUserTags>,
    calibrator: Option<&'a CalibratorLiveState>,
    meter: Option<&'a Meter3458ALiveState>,
    fluke_5790a: Option<&'a Fluke5790ALiveState>,
    bus_events: &'a [BusEvent],
}

#[allow(clippy::too_many_arguments)]
pub fn write_debug_capture_bundle(
    app_flavor: &str,
    version: &str,
    git_hash: &str,
    os_arch: &str,
    calibrator: Option<&CalibratorLiveState>,
    meter: Option<&Meter3458ALiveState>,
    fluke_5790a: Option<&Fluke5790ALiveState>,
    abort_reason: Option<&str>,
    bus_events: &[BusEvent],
) -> Result<SavedDebugBundle, String> {
    write_debug_capture_bundle_in_dir(
        None,
        app_flavor,
        version,
        git_hash,
        os_arch,
        calibrator,
        meter,
        fluke_5790a,
        abort_reason,
        bus_events,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn write_debug_capture_bundle_in_dir(
    base_dir: Option<&Path>,
    app_flavor: &str,
    version: &str,
    git_hash: &str,
    os_arch: &str,
    calibrator: Option<&CalibratorLiveState>,
    meter: Option<&Meter3458ALiveState>,
    fluke_5790a: Option<&Fluke5790ALiveState>,
    abort_reason: Option<&str>,
    bus_events: &[BusEvent],
) -> Result<SavedDebugBundle, String> {
    write_debug_capture_bundle_with_tags(
        base_dir,
        app_flavor,
        version,
        git_hash,
        os_arch,
        calibrator,
        meter,
        fluke_5790a,
        abort_reason,
        bus_events,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn write_debug_capture_bundle_with_tags(
    base_dir: Option<&Path>,
    app_flavor: &str,
    version: &str,
    git_hash: &str,
    os_arch: &str,
    calibrator: Option<&CalibratorLiveState>,
    meter: Option<&Meter3458ALiveState>,
    fluke_5790a: Option<&Fluke5790ALiveState>,
    abort_reason: Option<&str>,
    bus_events: &[BusEvent],
    user_tags: Option<&crate::protocol::InstrumentUserTags>,
) -> Result<SavedDebugBundle, String> {
    let now = Utc::now();
    let tag = if abort_reason.is_some() {
        "auto_fault"
    } else {
        "debug"
    };
    let safe_flavor: String = app_flavor
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe_flavor = safe_flavor.trim_matches('_');
    let safe_flavor = if safe_flavor.is_empty() {
        "pandora"
    } else {
        safe_flavor
    };
    let file_prefix = format!("{safe_flavor}_{tag}_{}", now.format("%Y%m%d_%H%M%S_%3fZ"));
    let diag_dir = match base_dir {
        Some(dir) => resolve_app_path(&dir.join("diagnostics")),
        None => resolve_app_path(Path::new("diagnostics")),
    };
    std::fs::create_dir_all(&diag_dir).map_err(|e| e.to_string())?;

    let json_path = diag_dir.join(format!("{file_prefix}.diag.json"));
    let log_path = diag_dir.join(format!("{file_prefix}.bundle.log"));

    let mut clipboard = String::with_capacity(512 + bus_events.len().saturating_mul(96));
    let _ = writeln!(
        clipboard,
        "{}",
        pandora_transport::format_schema_version_header(pandora_transport::BUS_LOG_SCHEMA_VERSION)
    );
    let _ = writeln!(
        clipboard,
        "# [{app_flavor} {version} ({git_hash}, {os_arch})] @ {}",
        now.to_rfc3339()
    );
    let _ = writeln!(clipboard, "# Exe Dir: {}", exe_base_dir().display());
    if let Some(r) = abort_reason {
        let _ = writeln!(clipboard, "# ABORTED DUE TO: {r}");
    }
    if let Some(tags) = user_tags.filter(|t| !t.is_empty()) {
        let mut parts = Vec::new();
        if !tags.calibrator.trim().is_empty() {
            parts.push(format!("Calibrator=\"{}\"", tags.calibrator.trim()));
        }
        if !tags.meter_3458a.trim().is_empty() {
            parts.push(format!("DMM=\"{}\"", tags.meter_3458a.trim()));
        }
        if !tags.meter_5790a.trim().is_empty() {
            parts.push(format!("5790A=\"{}\"", tags.meter_5790a.trim()));
        }
        if !tags.thp_sensor.trim().is_empty() {
            parts.push(format!("THP=\"{}\"", tags.thp_sensor.trim()));
        }
        if !parts.is_empty() {
            let _ = writeln!(clipboard, "# User Tags: {}", parts.join(" | "));
        }
    }
    let cal_tag_suffix = user_tags
        .map(|t| t.calibrator.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!(" [Tag: {s}]"))
        .unwrap_or_default();
    let m3458_tag_suffix = user_tags
        .map(|t| t.meter_3458a.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!(" [Tag: {s}]"))
        .unwrap_or_default();
    let m5790_tag_suffix = user_tags
        .map(|t| t.meter_5790a.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!(" [Tag: {s}]"))
        .unwrap_or_default();

    if let Some(c) = calibrator {
        let _ = writeln!(
            clipboard,
            "# Calibrator: {} SN {} (FW {}){cal_tag_suffix} | Range={} | Oper={} | Sense={} | Guard={} | State={:?} | Fault={:?}",
            model_display_str(c.model),
            c.serial,
            c.firmware,
            c.active_range,
            c.operate,
            c.ext_sense,
            c.ext_guard,
            c.state_certainty,
            c.last_fault
        );
    }
    if let Some(m) = meter {
        let model = if m.id_string.trim().is_empty() {
            "Unknown DMM"
        } else {
            m.id_string.trim()
        };
        let _ = writeln!(
            clipboard,
            "# DMM {model}{m3458_tag_suffix} | Func={} Range={} NPLC={} | Temp={:?} C | State={:?}",
            m.active_function, m.meter_range, m.nplc, m.internal_temp_c, m.state_certainty
        );
    }
    if let Some(f) = fluke_5790a {
        let _ = writeln!(
            clipboard,
            "# Fluke 5790A: SN {} (FW {}){m5790_tag_suffix} | Input={} Range={}V Locked={} ExtGuard={} | State={:?}",
            f.serial,
            f.firmware_display(),
            f.active_input,
            f.active_range_v,
            f.range_locked,
            f.ext_guard,
            f.state_certainty
        );
    }

    let mut full_log = clipboard;
    let _ = writeln!(
        full_log,
        "# I/O Stream Frames ({} recorded)",
        bus_events.len()
    );
    let _ = writeln!(full_log, "{}", pandora_transport::BUS_LOG_HEADER);
    for ev in bus_events {
        let _ = writeln!(
            full_log,
            "{}",
            pandora_transport::format_bus_event_pipe_line(ev)
        );
    }
    let payload = DebugBundlePayload {
        captured_at_utc: now.to_rfc3339(),
        app_flavor,
        version,
        git_hash,
        os_arch,
        exe_base_dir: exe_base_dir().display().to_string(),
        abort_reason,
        user_tags,
        calibrator,
        meter,
        fluke_5790a,
        bus_events,
    };
    let json_bytes = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
    std::fs::write(&json_path, json_bytes).map_err(|e| e.to_string())?;
    std::fs::write(&log_path, &full_log).map_err(|e| e.to_string())?;
    let _ = writeln!(full_log, "Saved Bundle: {}", json_path.display());

    Ok(SavedDebugBundle {
        json_path,
        log_path,
        clipboard_summary: full_log,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_capture_bundle_with_tags_writes_json_and_log() {
        let dir = std::env::temp_dir().join("pandora_diag_tags_test");
        let _ = std::fs::remove_dir_all(&dir);
        let tags = InstrumentUserTags {
            calibrator: "Lab-5720A".to_string(),
            meter_3458a: "Gold-DMM".to_string(),
            meter_5790a: "AC-Std".to_string(),
            thp_sensor: "Lab-BME280".to_string(),
            disciplined_dut_dmm: String::new(),
        };
        let bundle = write_debug_capture_bundle_with_tags(
            Some(&dir),
            "57xxCal",
            "0.6.2",
            "abc1234",
            "windows / x86_64",
            None,
            None,
            None,
            Some("Simulated test fault"),
            &[],
            Some(&tags),
        )
        .unwrap();
        assert!(bundle.clipboard_summary.contains("Lab-5720A"));
        assert!(bundle.clipboard_summary.contains("Gold-DMM"));
        assert!(bundle.clipboard_summary.contains("AC-Std"));
        assert!(bundle.clipboard_summary.contains("Lab-BME280"));
        let json_txt = std::fs::read_to_string(&bundle.json_path).unwrap();
        assert!(json_txt.contains("\"user_tags\""));
        assert!(json_txt.contains("Lab-5720A"));
        let log_txt = std::fs::read_to_string(&bundle.log_path).unwrap();
        assert!(log_txt.contains("User Tags:"));
        assert!(log_txt.contains("Lab-BME280"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_capture_bundle_sanitizes_slashes_in_app_flavor() {
        let dir = std::env::temp_dir().join("pandora_diag_slash_test");
        let _ = std::fs::remove_dir_all(&dir);
        let bundle = write_debug_capture_bundle_in_dir(
            Some(&dir),
            "5440A/B",
            "0.8.42",
            "abc1234",
            "windows / x86_64",
            None,
            None,
            None,
            Some("HV interlock locked"),
            &[],
        )
        .expect("slash in flavor must be sanitized so Windows does not return os error 3");
        assert!(bundle.json_path.exists());
        assert!(bundle.log_path.exists());
        let fname = bundle
            .json_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        assert!(fname.starts_with("5440A_B_auto_fault_"), "got {fname}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
