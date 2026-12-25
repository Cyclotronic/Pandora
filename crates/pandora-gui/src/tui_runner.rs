//! Interactive `pandora-tui` runner and pure frame adapter for the three metrology binaries:
//! `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`.
//!
//! Shares the exact same background engine worker (`EngineChannels`), `SharedWebSnapshot`, and
//! concurrent embedded HTTP/JSON Web UI (`WebServerHandle`, enabled by default with `--no-web`
//! opt-out) as `--headless`.

use crate::cli::{resolve_web_launch_policy, LaunchMode, MetrologyCliArgs};
use crate::formatting::format_metrology_reading;
use crate::web_server::{
    prepare_headless_engine_snapshot, spawn_web_server_with_port_fallback, SharedWebSnapshot,
    WebServerHandle,
};
use crate::AppFlavor;
use pandora_core::{
    model_display_str, CalibrationPhase, EngineChannels, EngineCommand, LogLevel, SpecGrade,
};
use pandora_datavisualization::Cell;
use pandora_instruments::{
    CalibratorLiveState, Fluke5790ALiveState, HardwareStateCertainty, Meter3458ALiveState,
};
use pandora_transport::BusDirection;
use pandora_tui::crossterm::event::KeyEvent;
use pandora_tui::{
    format_utc_hms, is_interactive_tty, map_key_event, poll_key_event, render_app_frame,
    HardwareBadgeKind, HeaderStatus, LogEntryView, ReadoutCard, ReadoutRole, SparklineSeries,
    TerminalSession, TuiAction, TuiFrameModel, TuiPalette, TuiShellState, TuiTableColumn,
    TuiTableModel,
};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// RAII safety guard ensuring hardware outputs park to `STBY`, active monitors stop,
/// the engine shuts down cleanly, and the web server stops on any exit or panic.
struct TuiSafetyGuard {
    flavor: AppFlavor,
    channels: EngineChannels,
    web_server: Option<WebServerHandle>,
}

impl Drop for TuiSafetyGuard {
    fn drop(&mut self) {
        self.channels.trigger_emergency_standby();
        if self.flavor == AppFlavor::Study3458a {
            let _ = self.channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
        }
        let _ = self.channels.cmd_tx.send(EngineCommand::Shutdown);
        if let Some(mut srv) = self.web_server.take() {
            srv.stop();
        }
    }
}

fn certainty_override(
    certainty: &HardwareStateCertainty,
) -> Option<(HardwareBadgeKind, &'static str)> {
    match certainty {
        HardwareStateCertainty::Verified => None,
        HardwareStateCertainty::LocalControlUnknown => {
            Some((HardwareBadgeKind::Unknown, "LOCAL (STATE UNKNOWN)"))
        }
        HardwareStateCertainty::Unknown { .. } => {
            Some((HardwareBadgeKind::Unknown, "STATE UNKNOWN"))
        }
    }
}

fn header_badge_from_snapshot(
    flavor: AppFlavor,
    snap: &SharedWebSnapshot,
) -> (HardwareBadgeKind, String) {
    if let Some(ref c) = snap.calibrator_state {
        if let Some((kind, lbl)) = certainty_override(&c.state_certainty) {
            return (kind, lbl.to_string());
        }
    }
    if let Some(ref m) = snap.meter_state {
        if let Some((kind, lbl)) = certainty_override(&m.state_certainty) {
            return (kind, lbl.to_string());
        }
    }
    if let Some(ref f) = snap.meter_5790a_state {
        if let Some((kind, lbl)) = certainty_override(&f.state_certainty) {
            return (kind, lbl.to_string());
        }
    }

    if flavor == AppFlavor::Study3458a {
        if snap.cal72_polling_now {
            return (HardwareBadgeKind::Measuring, "POLLING".to_string());
        }
        if snap.cal72_active {
            return (HardwareBadgeKind::Measuring, "MONITOR ACTIVE".to_string());
        }
        if snap.meter_state.is_some()
            || snap
                .cal72_slots
                .iter()
                .any(|s| s.enabled && !s.samples.is_empty())
        {
            return (HardwareBadgeKind::Standby, "STANDBY".to_string());
        }
        return (HardwareBadgeKind::Unknown, "STATE UNKNOWN".to_string());
    }

    if let Some(ref c) = snap.calibrator_state {
        if c.last_fault.is_some() {
            return (HardwareBadgeKind::Fault, "FAULT".to_string());
        }
        if c.high_voltage_active && c.operate {
            return (HardwareBadgeKind::HighVoltage, "HV >100 V".to_string());
        }
        if c.operate {
            return (HardwareBadgeKind::Operate, "OPERATE".to_string());
        }
        if snap.phase_status.3 {
            return (HardwareBadgeKind::Measuring, "MEASURING".to_string());
        }
        return (HardwareBadgeKind::Standby, "STANDBY".to_string());
    }

    if snap.phase_status.3 {
        (HardwareBadgeKind::Measuring, "RUNNING".to_string())
    } else {
        (HardwareBadgeKind::Unknown, "STATE UNKNOWN".to_string())
    }
}

fn build_source_card(cal: Option<&CalibratorLiveState>) -> ReadoutCard {
    let Some(c) = cal else {
        return ReadoutCard::new(ReadoutRole::Source, "Source Calibrator");
    };
    let title = model_display_str(c.model);
    if let Some((kind, lbl)) = certainty_override(&c.state_certainty) {
        return ReadoutCard::new(ReadoutRole::Source, title)
            .with_reading("STATE UNKNOWN", "", "Re-poll bench to verify output state")
            .with_badge(kind, lbl);
    }
    let formatted = format_metrology_reading(c.output_value, &c.output_unit, 7, true, false);
    let (val_part, unit_part) = formatted.rsplit_once(' ').unwrap_or((&formatted, ""));
    let sense = if c.ext_sense { "4W" } else { "2W" };
    let mut secondary = format!(
        "Rng {} | {:.1} Hz | {} | Guard {}",
        c.active_range,
        c.frequency_hz,
        sense,
        if c.ext_guard { "EXT" } else { "INT" }
    );
    if let Some((code, ref msg)) = c.last_fault {
        secondary = format!("FAULT {code}: {msg}");
    }
    let (badge_kind, badge_label) = if c.last_fault.is_some() {
        (HardwareBadgeKind::Fault, "FAULT")
    } else if c.high_voltage_active && c.operate {
        (HardwareBadgeKind::HighVoltage, "OPERATE")
    } else if c.operate {
        (HardwareBadgeKind::Operate, "OPERATE")
    } else {
        (HardwareBadgeKind::Standby, "STANDBY")
    };

    let mut card = ReadoutCard::new(ReadoutRole::Source, title)
        .with_reading(val_part, unit_part, secondary)
        .with_badge(badge_kind, badge_label);
    if c.high_voltage_active {
        card = card.with_indicator("HV >100 V");
    }
    card
}

fn build_reference_card(
    meter: Option<&Meter3458ALiveState>,
    m5790: Option<&Fluke5790ALiveState>,
    running: bool,
) -> ReadoutCard {
    if let Some(m) = meter {
        if let Some((kind, lbl)) = certainty_override(&m.state_certainty) {
            return ReadoutCard::new(ReadoutRole::Reference, "Reference HP 3458A")
                .with_reading("STATE UNKNOWN", "", "Front-panel or bus state unverified")
                .with_badge(kind, lbl);
        }
        let unit = if m.active_function.is_empty() {
            "V"
        } else {
            m.active_function.as_str()
        };
        let (val_part, unit_part) = match m.latest_reading {
            Some(v) => {
                let s = format_metrology_reading(v, unit, 8, true, false);
                let (vp, up) = s.rsplit_once(' ').unwrap_or((&s, ""));
                (vp.to_string(), up.to_string())
            }
            None => ("---".to_string(), unit.to_string()),
        };
        let mean_str = m
            .rolling_mean
            .map(|v| format_metrology_reading(v, unit, 8, true, false))
            .unwrap_or_else(|| "UNKNOWN".to_string());
        let spread_str = m
            .spread_ppm
            .map(|s| format!("{s:.2} ppm"))
            .unwrap_or_else(|| "UNKNOWN".to_string());
        let secondary = format!("Mean {mean_str} | σ {spread_str} | NPLC {:.1}", m.nplc);
        let (bk, bl) = if running {
            (HardwareBadgeKind::Measuring, "MEASURING")
        } else {
            (HardwareBadgeKind::Standby, "STANDBY")
        };
        return ReadoutCard::new(ReadoutRole::Reference, "Reference HP 3458A")
            .with_reading(val_part, unit_part, secondary)
            .with_badge(bk, bl);
    }

    if let Some(f) = m5790 {
        if let Some((kind, lbl)) = certainty_override(&f.state_certainty) {
            return ReadoutCard::new(ReadoutRole::Reference, format!("Ref {}", f.model))
                .with_reading("STATE UNKNOWN", "", "5790 state unverified")
                .with_badge(kind, lbl);
        }
        let formatted = format_metrology_reading(f.latest_volts, "V", 7, false, false);
        let (vp, up) = formatted.rsplit_once(' ').unwrap_or((&formatted, "V"));
        let secondary = format!(
            "Rng {:.0} V | Freq {:.1} Hz | Input {}",
            f.active_range_v, f.latest_freq_hz, f.active_input
        );
        let (bk, bl) = if running {
            (HardwareBadgeKind::Measuring, "MEASURING")
        } else {
            (HardwareBadgeKind::Standby, "STANDBY")
        };
        return ReadoutCard::new(ReadoutRole::Reference, format!("Ref {}", f.model))
            .with_reading(vp, up, secondary)
            .with_badge(bk, bl);
    }

    ReadoutCard::new(ReadoutRole::Reference, "Reference Meter")
}

fn build_calibrator_table(snap: &SharedWebSnapshot) -> TuiTableModel {
    let columns = vec![
        TuiTableColumn::new("#", 5),
        TuiTableColumn::new("Phase", 8),
        TuiTableColumn::new("Func", 6),
        TuiTableColumn::new("Point", 14),
        TuiTableColumn::new("Mean", 15),
        TuiTableColumn::new("Err(ppm)", 10),
        TuiTableColumn::new("Spec", 9),
        TuiTableColumn::new("%Spec", 8),
        TuiTableColumn::new("Grade", 7),
    ];

    let rows: Vec<Vec<Cell>> = snap
        .completed_results
        .iter()
        .map(|r| {
            let phase_lbl = match r.phase {
                CalibrationPhase::PreflightAndBackup => "PreChk",
                CalibrationPhase::ZeroCalibration => "Zero",
                CalibrationPhase::ExternalArtifactCal => "ExtArt",
                CalibrationPhase::WidebandAndBoostCal => "WBV",
                CalibrationPhase::RangeAdjustment => "Adj",
                CalibrationPhase::PerformanceVerification => "Verify",
                CalibrationPhase::Meter3458AArtifactCal => "3458A",
            };
            if r.is_skipped() {
                return vec![
                    Cell::number(format!("{}", r.index + 1), (r.index + 1) as f64, ""),
                    Cell::text(phase_lbl),
                    Cell::text(&r.function),
                    Cell::text(&r.point_label),
                    Cell::empty("—"),
                    Cell::empty("—"),
                    Cell::number(format!("{:.2}", r.spec_ppm), r.spec_ppm, "ppm"),
                    Cell::empty("—"),
                    Cell::text("SKIP"),
                ];
            }
            let mean_disp = format_metrology_reading(r.pre_stats.mean, &r.unit, 7, true, false);
            let grade_lbl = match r.pre_grade {
                SpecGrade::Good => "Good",
                SpecGrade::Pass => "Pass",
                SpecGrade::Weak => "Weak",
                SpecGrade::Fail => "Fail",
                SpecGrade::Bad => "Bad",
            };
            vec![
                Cell::number(format!("{}", r.index + 1), (r.index + 1) as f64, ""),
                Cell::text(phase_lbl),
                Cell::text(&r.function),
                Cell::text(&r.point_label),
                Cell::number(mean_disp, r.pre_stats.mean, &r.unit),
                Cell::number(
                    format!("{:+.3}", r.pre_stats.mean_ppm),
                    r.pre_stats.mean_ppm,
                    "ppm",
                ),
                Cell::number(format!("{:.2}", r.spec_ppm), r.spec_ppm, "ppm"),
                Cell::number(format!("{:.1}%", r.pct_of_spec_pre), r.pct_of_spec_pre, "%"),
                Cell::text(grade_lbl),
            ]
        })
        .collect();

    TuiTableModel::new("Verification Results", columns, rows)
}

fn build_study3458a_cards(snap: &SharedWebSnapshot) -> Vec<ReadoutCard> {
    let mut cards = Vec::new();
    for slot in snap.cal72_slots.iter().filter(|s| s.enabled).take(3) {
        let mut card = ReadoutCard::new(ReadoutRole::Reference, &slot.label);
        if let Some(last) = slot.samples.last() {
            let drift_txt = slot
                .analysis
                .sn18a_endpoint_ppm_per_day
                .map(|d| format!("{d:+.4} ppm/d"))
                .unwrap_or_else(|| "n<2".to_string());
            let secondary = format!(
                "Drift {} | T {:.2}°C | n={}",
                drift_txt,
                last.temp_c,
                slot.samples.len()
            );
            let (bk, bl) = if slot.analysis.verdict
                == pandora_core::U180HealthVerdict::CriticalHardwareFault
            {
                (HardwareBadgeKind::Fault, "FAULT")
            } else if snap.cal72_polling_now {
                (HardwareBadgeKind::Measuring, "POLLING")
            } else if snap.cal72_active {
                (HardwareBadgeKind::Measuring, "ACTIVE")
            } else {
                (HardwareBadgeKind::Standby, "STANDBY")
            };
            card = card
                .with_reading(format!("{:.7}", last.cal72), "CAL?72", secondary)
                .with_badge(bk, bl);
        } else {
            let (bk, bl) = if snap.cal72_polling_now {
                (HardwareBadgeKind::Measuring, "POLLING")
            } else {
                (HardwareBadgeKind::Unknown, "NO SAMPLES")
            };
            card = card
                .with_reading("Awaiting poll", "", "Press [s] to start monitor")
                .with_badge(bk, bl);
        }
        cards.push(card);
    }

    let next_due = snap
        .cal72_next_due_utc
        .map(format_utc_hms)
        .unwrap_or_else(|| "—".to_string());
    let total_samples: usize = snap.cal72_slots.iter().map(|s| s.samples.len()).sum();
    let (sbk, sbl) = if snap.cal72_active {
        (HardwareBadgeKind::Measuring, "ACTIVE")
    } else {
        (HardwareBadgeKind::Standby, "IDLE")
    };
    cards.push(
        ReadoutCard::new(ReadoutRole::Status, "3458A Monitor")
            .with_reading(
                &snap.cal72_status_text,
                "",
                format!("Samples: {total_samples} | Next: {next_due} UTC"),
            )
            .with_badge(sbk, sbl),
    );
    cards
}

fn build_study3458a_table(snap: &SharedWebSnapshot) -> TuiTableModel {
    let columns = vec![
        TuiTableColumn::new("Slot", 12),
        TuiTableColumn::new("Time UTC", 9),
        TuiTableColumn::new("CAL? 72", 14),
        TuiTableColumn::new("Delta(ppm)", 11),
        TuiTableColumn::new("TEMP(°C)", 9),
        TuiTableColumn::new("Noise(ppm)", 11),
        TuiTableColumn::new("Verdict", 10),
    ];

    let mut rows = Vec::new();
    for slot in snap.cal72_slots.iter().filter(|s| s.enabled) {
        let verdict = slot.analysis.verdict.badge_text();
        for sample in slot.samples.iter().rev() {
            rows.push(vec![
                Cell::text(&slot.label),
                Cell::text(format_utc_hms(sample.timestamp_utc)),
                Cell::number(format!("{:.7}", sample.cal72), sample.cal72, ""),
                Cell::number(format!("{:+.3}", sample.cal72_ppm), sample.cal72_ppm, "ppm"),
                Cell::number(format!("{:.2}", sample.temp_c), sample.temp_c, "°C"),
                sample
                    .rms_noise_ppm
                    .map(|n| Cell::number(format!("{n:.3}"), n, "ppm"))
                    .unwrap_or_else(|| Cell::empty("—")),
                Cell::text(verdict),
            ]);
        }
    }

    TuiTableModel::new("3458A Stability Samples", columns, rows)
}

fn build_logs_from_snapshot(snap: &SharedWebSnapshot) -> Vec<LogEntryView> {
    let mut entries = Vec::with_capacity(snap.activity_log.len() + snap.bus_events.len());
    // Both deques in SharedWebSnapshot use push_front (newest first); iterate .rev() for chronological.
    for (ts, lvl, msg) in snap.activity_log.iter().rev() {
        entries.push(LogEntryView::new(*ts, *lvl, "APP", msg));
    }
    for bus in snap.bus_events.iter().rev() {
        let lvl = match bus.direction {
            BusDirection::Error | BusDirection::GateRefused => LogLevel::Error,
            BusDirection::Clear | BusDirection::AddrSwitch => LogLevel::Warn,
            _ => LogLevel::Info,
        };
        entries.push(LogEntryView::new(
            bus.timestamp,
            lvl,
            format!("{:?} {}", bus.direction, bus.target),
            &bus.payload,
        ));
    }
    entries.sort_by_key(|e| e.timestamp);
    entries
}

/// Pure snapshot-to-[`TuiFrameModel`] adapter shared by `Pandora-57xx`, `Pandora-Datron`, and
/// `Pandora-3458A` (and directly unit-testable with `TestBackend`).
pub fn build_metrology_tui_frame(
    flavor: AppFlavor,
    snap: &SharedWebSnapshot,
    web_url: Option<&str>,
) -> TuiFrameModel {
    let (badge, badge_label) = header_badge_from_snapshot(flavor, snap);
    let mut header = HeaderStatus::new(flavor.bin_name());
    header.hardware_badge = badge;
    header.hardware_state_label = badge_label;
    header.web_url = web_url.map(str::to_string);

    let (readouts, sparklines, table, status_banner, progress) = if flavor == AppFlavor::Study3458a
    {
        let cards = build_study3458a_cards(snap);
        let sparks: Vec<SparklineSeries> = snap
            .cal72_slots
            .iter()
            .filter(|s| s.enabled)
            .take(4)
            .map(|s| {
                let lim = snap.cal72_config.drift_limit_ppm_per_day;
                SparklineSeries::new(
                    format!("{} Drift", s.label),
                    "ppm",
                    s.samples.iter().map(|pt| pt.cal72_ppm).collect(),
                )
                .with_bounds(Some(0.0), Some(-lim), Some(lim))
            })
            .collect();
        let table = build_study3458a_table(snap);
        let banner = match snap.cal72_config.validate_unique_endpoints() {
            Ok(()) => snap.cal72_status_text.clone(),
            Err(conflict) => format!("ENDPOINT CONFLICT: {conflict}"),
        };
        (cards, sparks, table, banner, None)
    } else {
        let src = build_source_card(snap.calibrator_state.as_ref());
        let ref_card = build_reference_card(
            snap.meter_state.as_ref(),
            snap.meter_5790a_state.as_ref(),
            snap.phase_status.3,
        );
        let (status_primary, status_unit) =
            if let Some((ref lbl, rem, _tot)) = snap.settling_countdown {
                (format!("Settling {lbl}"), format!("{rem:.1}s"))
            } else {
                (
                    snap.phase_status.1.clone(),
                    format!("{:.0}%", snap.phase_status.2.clamp(0.0, 1.0) * 100.0),
                )
            };
        let endpoint_conflict = snap.run_config.validate_unique_endpoints().err();
        let (st_badge, st_label) = if endpoint_conflict.is_some() {
            (HardwareBadgeKind::Fault, "CONFLICT")
        } else if snap.campaign_paused {
            (HardwareBadgeKind::Operate, "PAUSED")
        } else if snap.phase_status.3 {
            (HardwareBadgeKind::Measuring, "RUNNING")
        } else {
            (HardwareBadgeKind::Standby, "IDLE")
        };
        let status_card = ReadoutCard::new(ReadoutRole::Status, "Campaign")
            .with_reading(
                status_primary,
                status_unit,
                format!(
                    "Pts: {} | HV Lock: {}",
                    snap.completed_results.len(),
                    if snap.run_config.allow_hv_above_100v {
                        "UNLOCKED"
                    } else {
                        "SAFE"
                    }
                ),
            )
            .with_badge(st_badge, st_label);

        let err_spark = SparklineSeries::new(
            "Verification Error",
            "ppm",
            snap.completed_results
                .iter()
                .map(|r| r.pre_stats.mean_ppm)
                .collect(),
        )
        .with_bounds(Some(0.0), None, None);
        let pct_spark = SparklineSeries::new(
            "% of Spec",
            "%",
            snap.completed_results
                .iter()
                .map(|r| r.pct_of_spec_pre)
                .collect(),
        )
        .with_bounds(None, Some(0.0), Some(100.0));

        let prog = if snap.phase_status.3 {
            Some((snap.phase_status.2, snap.phase_status.1.clone()))
        } else {
            None
        };
        (
            vec![src, ref_card, status_card],
            vec![err_spark, pct_spark],
            build_calibrator_table(snap),
            endpoint_conflict
                .map(|c| format!("ENDPOINT CONFLICT: {c}"))
                .unwrap_or_else(|| snap.phase_status.1.clone()),
            prog,
        )
    };

    let logs = build_logs_from_snapshot(snap);

    TuiFrameModel {
        header,
        status_banner,
        progress,
        readouts,
        sparklines,
        table,
        logs,
        extra_footer_hint: None,
    }
}

fn dispatch_metrology_action(
    flavor: AppFlavor,
    action: TuiAction,
    key_raw: Option<KeyEvent>,
    channels: &EngineChannels,
    shared: &Arc<RwLock<SharedWebSnapshot>>,
    shell_state: &mut TuiShellState,
) -> bool {
    let _ = key_raw;
    if shell_state.apply_action(action) {
        return false;
    }

    match action {
        TuiAction::Quit => true,
        TuiAction::EmergencyStandby => {
            channels.trigger_emergency_standby();
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.campaign_paused = false;
                g.bump_control_seq();
            }
            shell_state.last_feedback = "EMERGENCY STANDBY dispatched (STBY)".to_string();
            false
        }
        TuiAction::StartOrRun => {
            if flavor == AppFlavor::Study3458a {
                let cfg = shared
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .cal72_config
                    .clone();
                if let Err(reason) = cfg.validate_unique_endpoints() {
                    shell_state.last_feedback = format!("Blocked: {reason}");
                    return false;
                }
                let _ = channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                    config: cfg,
                    capture_immediately: true,
                });
                shell_state.last_feedback = "Started 3458A stability monitor".to_string();
            } else {
                let cfg = shared
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .run_config
                    .clone();
                if let Err(reason) = cfg.validate_unique_endpoints() {
                    shell_state.last_feedback = format!("Blocked: {reason}");
                    return false;
                }
                {
                    let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                    g.completed_results.clear();
                    g.completed_results_epoch = g.completed_results_epoch.wrapping_add(1).max(1);
                    g.campaign_paused = false;
                    g.phase_status = (None, "Starting calibration campaign".into(), 0.0, true);
                    g.bump_control_seq();
                }
                let _ = channels.cmd_tx.send(EngineCommand::StartCampaign {
                    config: cfg,
                    phases: vec![CalibrationPhase::PerformanceVerification],
                });
                shell_state.last_feedback = "Started verification campaign".to_string();
            }
            false
        }
        TuiAction::PauseOrResume => {
            let next_paused = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.campaign_paused = !g.campaign_paused;
                g.bump_control_seq();
                g.campaign_paused
            };
            channels.set_paused(next_paused);
            shell_state.last_feedback = if next_paused {
                "Paused".to_string()
            } else {
                "Resumed".to_string()
            };
            false
        }
        TuiAction::Stop => {
            if flavor == AppFlavor::Study3458a {
                let _ = channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
                shell_state.last_feedback = "Stop requested for 3458A monitor".to_string();
            } else {
                channels.trigger_emergency_standby();
                {
                    let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                    g.campaign_paused = false;
                    g.bump_control_seq();
                }
                shell_state.last_feedback = "Stopped active campaign (STBY)".to_string();
            }
            false
        }
        _ => false,
    }
}

/// Runs the interactive `pandora-tui` terminal UI for `Pandora-57xx`, `Pandora-Datron`, or
/// `Pandora-3458A`, with the embedded HTTP/JSON Web UI enabled by default (`--no-web` opts out).
pub fn run_metrology_tui(
    flavor: AppFlavor,
    cli: &MetrologyCliArgs,
    store_path: PathBuf,
) -> Result<(), String> {
    if !is_interactive_tty() {
        return Err(format!(
            "{} --tui requires an interactive terminal (TTY). Use --headless for background daemon mode.",
            flavor.bin_name()
        ));
    }

    let (channels, shared) =
        prepare_headless_engine_snapshot(flavor, cli.common.sim, cli.fresh_session, &store_path);

    let saved_bind = {
        shared
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .security
            .bind_addr
            .clone()
    };
    let (web_enabled, bind) = resolve_web_launch_policy(
        LaunchMode::Tui,
        &cli.common,
        Some(&saved_bind),
        flavor.default_web_bind(),
    )?;

    {
        let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
        g.security.enabled = web_enabled;
        if web_enabled {
            g.security.bind_addr = bind.clone();
        }
    }

    let web_server = if web_enabled {
        let (srv, _) =
            spawn_web_server_with_port_fallback(&bind, shared.clone(), channels.clone())?;
        Some(srv)
    } else {
        None
    };
    let web_url = web_server
        .as_ref()
        .map(|s| format!("http://{}", s.bound_addr));

    let _guard = TuiSafetyGuard {
        flavor,
        channels: channels.clone(),
        web_server,
    };

    let mut session = TerminalSession::enter()
        .map_err(|e| format!("Failed initializing terminal UI session: {e}"))?;

    let palette = TuiPalette::METRIC_DARK;
    let mut shell_state = TuiShellState::new();
    shell_state.last_feedback = "Ready".to_string();
    let mut last_draw = Instant::now() - Duration::from_secs(1);

    loop {
        let mut dirty = false;
        while let Ok(ev) = channels.event_rx.try_recv() {
            shared
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .apply_engine_event(&ev);
            dirty = true;
        }

        match poll_key_event(Duration::from_millis(40)) {
            Ok(Some(key)) => {
                let action = map_key_event(key);
                if dispatch_metrology_action(
                    flavor,
                    action,
                    Some(key),
                    &channels,
                    &shared,
                    &mut shell_state,
                ) {
                    break;
                }
                dirty = true;
            }
            Ok(None) => {}
            Err(_) => break,
        }

        if dirty || last_draw.elapsed() >= Duration::from_millis(250) {
            let snap = shared.read().unwrap_or_else(|e| e.into_inner()).clone();
            let model = build_metrology_tui_frame(flavor, &snap, web_url.as_deref());
            session
                .terminal_mut()
                .draw(|frame| {
                    render_app_frame(frame, &model, &mut shell_state, palette);
                })
                .map_err(|e| format!("TUI draw failed: {e}"))?;
            last_draw = Instant::now();
        }
    }

    let _ = session.leave();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use pandora_core::{Cal72Sample, RangePointResult, SampleBurstStats, U180HealthVerdict};
    use pandora_instruments::{CalFunction, CalibratorModel};
    use pandora_tui::{render_to_test_buffer, TuiTab};

    fn buffer_text(buf: &pandora_tui::ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn make_sample_result(idx: usize, label: &str, err_ppm: f64) -> RangePointResult {
        let stats = SampleBurstStats::compute_with_discard(
            10.0,
            vec![10.0 * (1.0 + err_ppm * 1e-6); 4],
            0,
            Some(1.0),
        );
        RangePointResult {
            index: idx,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            point_label: label.to_string(),
            nominal_setpoint: Some(10.0),
            nominal: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_freq_hz: None,
            spec_ppm: 10.0,
            ref_uncert_ppm: Some(1.0),
            tur: Some(5.0),
            pre_stats: stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: err_ppm.abs() * 10.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "90d".to_string(),
            skipped_reason: None,
            env_temp_c: Some(23.1),
            env_rh_pct: Some(45.0),
            env_pressure_hpa: Some(1013.2),
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 1,
            env_temp_samples_c: vec![23.1],
            env_rh_samples_pct: vec![45.0],
            env_pressure_samples_hpa: vec![1013.2],
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
        }
    }

    #[test]
    fn build_metrology_tui_frame_renders_cleanly_for_cal57xx_and_datron4708() {
        for (flavor, model_enum, title) in [
            (
                AppFlavor::Cal57xx,
                CalibratorModel::Fluke5720A,
                "Pandora-57xx",
            ),
            (
                AppFlavor::Datron4708,
                CalibratorModel::Datron4808,
                "Pandora-Datron",
            ),
        ] {
            let mut snap = SharedWebSnapshot::new(flavor, true);
            // Default unpolled snapshot shows STATE UNKNOWN truthfully
            let unknown_frame = build_metrology_tui_frame(flavor, &snap, None);
            assert_eq!(
                unknown_frame.header.hardware_badge,
                HardwareBadgeKind::Unknown
            );
            assert!(unknown_frame
                .header
                .hardware_state_label
                .contains("UNKNOWN"));

            // Populated HV operate snapshot
            snap.calibrator_state = Some(CalibratorLiveState {
                state_certainty: HardwareStateCertainty::Verified,
                live_uncert_ppm: Some(3.2),
                cur_post: "NORMAL".to_string(),
                updated_at: Utc::now(),
                model: model_enum,
                serial: "12345".to_string(),
                firmware: "1.0".to_string(),
                operate: true,
                high_voltage_active: true,
                function: Some(CalFunction::DcVolts),
                output_value: 1000.0,
                output_unit: "V".to_string(),
                frequency_hz: 0.0,
                active_range: "1100V".to_string(),
                range_locked: true,
                ext_sense: true,
                ext_guard: false,
                boost_5725a: false,
                cal_switch_enabled: Some(false),
                cal_temp_c: Some(23.1),
                last_fault: None,
            });
            snap.completed_results
                .push(make_sample_result(0, "10 V", 0.45));
            snap.activity_log.push_front((
                Utc::now(),
                LogLevel::Info,
                "Campaign step 1".to_string(),
            ));

            let model = build_metrology_tui_frame(flavor, &snap, Some("http://127.0.0.1:6380"));
            assert_eq!(model.header.hardware_badge, HardwareBadgeKind::HighVoltage);

            let mut shell = TuiShellState::new();
            for tab in TuiTab::ALL {
                shell.active_tab = tab;
                let buf = render_to_test_buffer(120, 36, |frame| {
                    render_app_frame(frame, &model, &mut shell, TuiPalette::METRIC_DARK);
                });
                let txt = buffer_text(&buf);
                assert!(txt.contains(title));

                let _ = render_to_test_buffer(40, 14, |frame| {
                    render_app_frame(frame, &model, &mut shell, TuiPalette::METRIC_DARK);
                });
            }
        }
    }

    #[test]
    fn build_metrology_tui_frame_renders_cleanly_for_study3458a() {
        let mut snap = SharedWebSnapshot::new(AppFlavor::Study3458a, true);
        snap.cal72_active = true;
        snap.cal72_status_text = "Monitoring 2 slots".to_string();
        if let Some(slot) = snap.cal72_slots.first_mut() {
            slot.samples.push(Cal72Sample {
                timestamp_utc: Utc::now(),
                elapsed_hours: 0.0,
                slot_id: slot.slot_id.clone(),
                meter_id: "3458A-SIM".to_string(),
                event_kind: "ACAL_DCV".to_string(),
                temp_c: 34.2,
                temp_imputed: false,
                cal72: 1.000_000_1,
                cal72_ppm: 0.1,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(12),
                dcv_mean_v: Some(10.0),
                rms_noise_ppm: Some(0.08),
                allan_dev_ppm: Some(0.05),
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: Default::default(),
                env_temp_c: Some(23.1),
                env_rh_pct: Some(44.5),
                env_pressure_hpa: Some(1013.2),
                calstr: String::new(),
                annotation: None,
            });
            slot.analysis.sample_count = 1;
            slot.analysis.verdict = U180HealthVerdict::HealthyPass;
        }

        let model =
            build_metrology_tui_frame(AppFlavor::Study3458a, &snap, Some("http://127.0.0.1:6380"));
        assert_eq!(model.header.hardware_badge, HardwareBadgeKind::Measuring);

        let mut shell = TuiShellState::new();
        for tab in TuiTab::ALL {
            shell.active_tab = tab;
            let buf = render_to_test_buffer(120, 36, |frame| {
                render_app_frame(frame, &model, &mut shell, TuiPalette::METRIC_DARK);
            });
            assert!(buffer_text(&buf).contains("Pandora-3458A"));
        }
    }

    #[test]
    fn emergency_standby_action_sets_atomic_stop_and_enqueues_command() {
        let (channels, cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Cal57xx,
            true,
        )));
        let mut shell = TuiShellState::new();
        let quit = dispatch_metrology_action(
            AppFlavor::Cal57xx,
            TuiAction::EmergencyStandby,
            None,
            &channels,
            &shared,
            &mut shell,
        );
        assert!(!quit);
        assert!(channels
            .emergency_stop
            .load(std::sync::atomic::Ordering::SeqCst));
        assert!(matches!(
            cmd_rx.try_recv().unwrap(),
            EngineCommand::EmergencyStandby
        ));
    }
}
