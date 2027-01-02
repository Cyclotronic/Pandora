//! Interactive `pandora-tui` runner and pure frame adapter for the three metrology binaries:
//! `Pandora-57xx`, `Pandora-Datron`, and `Pandora-3458A`.
//!
//! Shares the exact same background engine worker (`EngineChannels`), `SharedWebSnapshot`, and
//! concurrent embedded HTTP/JSON Web UI (`WebServerHandle`, enabled by default with `--no-web`
//! opt-out) as `--headless`.

use crate::app::EndpointFormState;
use crate::cli::{
    format_endpoint_spec, parse_endpoint_spec, resolve_web_launch_policy, LaunchMode,
    MetrologyCliArgs,
};
use crate::formatting::format_metrology_reading;
use crate::presets::{LastSessionSnapshot, UserProfilesStore};
use crate::service_manager::format_compact_web_url;
use crate::web_server::{
    prepare_headless_engine_snapshot, spawn_web_server_with_port_fallback, SharedWebSnapshot,
    WebServerHandle,
};
use crate::AppFlavor;
use pandora_core::manual_specs::CalInterval;
use pandora_core::protocol::CalibratorFamily;
use pandora_core::{
    model_display_str, Cal72PollMode, CalibrationPhase, CurrentPostChoice, EngineChannels,
    EngineCommand, LogLevel, OperationMode, PrimaryReferenceDmm, SpecGrade,
};
use pandora_datavisualization::Cell;
use pandora_instruments::{
    CalibratorLiveState, Fluke5790ALiveState, HardwareStateCertainty, Meter3458ALiveState,
};
use pandora_transport::BusDirection;
use pandora_tui::crossterm::event::KeyEvent;
use pandora_tui::{
    format_utc_hms, is_interactive_tty, map_key_event, poll_key_event, render_app_frame,
    ConfigField, ConfigFormEvent, HardwareBadgeKind, HeaderStatus, LogEntryView, ReadoutCard,
    ReadoutRole, SparklineSeries, TerminalSession, TuiAction, TuiFrameModel, TuiPalette,
    TuiShellState, TuiTab, TuiTableColumn, TuiTableModel,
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
            return (
                HardwareBadgeKind::HighVoltage,
                format!("HV >{} V", pandora_core::HV_GATE_THRESHOLD_V as u32),
            );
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
        card = card.with_indicator(format!(
            "HV >{} V",
            pandora_core::HV_GATE_THRESHOLD_V as u32
        ));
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
        TuiTableColumn::new("Err [ppm]", 10),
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
        TuiTableColumn::new("Delta [ppm]", 11),
        TuiTableColumn::new("TEMP [°C]", 9),
        TuiTableColumn::new("Noise [ppm]", 11),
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
    let config_fields = build_metrology_config_fields(flavor, snap);

    TuiFrameModel {
        header,
        status_banner,
        progress,
        readouts,
        sparklines,
        table,
        logs,
        config_fields,
        extra_footer_hint: None,
    }
}

const CAL_FAMILIES_ALL: [CalibratorFamily; 6] = [
    CalibratorFamily::Fluke5700A,
    CalibratorFamily::Fluke5700Aep,
    CalibratorFamily::Fluke5720A,
    CalibratorFamily::Fluke5730A,
    CalibratorFamily::Datron4708,
    CalibratorFamily::Datron4808,
];

const CAL_INTERVALS_ALL: [CalInterval; 5] = [
    CalInterval::Hours24,
    CalInterval::Days90,
    CalInterval::Days180,
    CalInterval::Year1,
    CalInterval::Years2,
];

fn cal_interval_label(ci: CalInterval) -> &'static str {
    match ci {
        CalInterval::Hours24 => "24 Hours",
        CalInterval::Days90 => "90 Days",
        CalInterval::Days180 => "180 Days",
        CalInterval::Year1 => "1 Year",
        CalInterval::Years2 => "2 Years",
    }
}

const CURRENT_POSTS_ALL: [CurrentPostChoice; 4] = [
    CurrentPostChoice::Normal,
    CurrentPostChoice::Aux,
    CurrentPostChoice::Boost5725A,
    CurrentPostChoice::Datron4600Solo,
];

fn current_post_label(p: CurrentPostChoice) -> &'static str {
    match p {
        CurrentPostChoice::Normal => "Normal (2.2 A)",
        CurrentPostChoice::Aux => "AUX Current",
        CurrentPostChoice::Boost5725A => "Fluke 5725A Booster",
        CurrentPostChoice::Datron4600Solo => "Datron 4600 Solo (100 A)",
    }
}

const CAL72_POLL_MODES: [Cal72PollMode; 3] = [
    Cal72PollMode::AcalDcvAndQuery,
    Cal72PollMode::AcalAllAndQuery,
    Cal72PollMode::PassiveReadOnly,
];

/// Builds the full interactive `5:Config` form for `Pandora-3458A` or Calibrator TUI apps.
pub fn build_metrology_config_fields(
    flavor: AppFlavor,
    snap: &SharedWebSnapshot,
) -> Vec<ConfigField> {
    let mut fields = Vec::new();
    if flavor == AppFlavor::Study3458a {
        let cfg = &snap.cal72_config;
        fields.push(ConfigField::section("3458A Monitor & Schedule"));
        let poll_idx = CAL72_POLL_MODES
            .iter()
            .position(|m| *m == cfg.poll_mode)
            .unwrap_or(0);
        fields.push(ConfigField::choice(
            "cal72.poll_mode",
            "Poll Mode",
            poll_idx,
            vec![
                "ACAL DCV + CAL? 72".into(),
                "ACAL ALL + CAL? 72".into(),
                "Passive Read-Only".into(),
            ],
            "Select ACAL DCV, full ACAL ALL, or passive read-only query mode",
        ));
        fields.push(ConfigField::number(
            "cal72.interval_minutes",
            "Poll Interval",
            cfg.interval_minutes as f64,
            "min",
            1.0,
            10080.0,
            15.0,
            0,
            "Scheduled minutes between ACAL + CAL? 72 captures (default 240)",
        ));
        fields.push(ConfigField::number(
            "cal72.sim_accel_secs",
            "Sim Accelerated Tick",
            cfg.sim_accelerated_secs as f64,
            "s",
            0.0,
            3600.0,
            1.0,
            0,
            "Wall-clock seconds per simulated cycle (0 = real-time)",
        ));
        fields.push(ConfigField::toggle(
            "cal72.auto_resume",
            "Auto-Resume on Launch",
            cfg.auto_resume_on_launch,
            "Reload CSV history and resume polling on restart",
        ));
        fields.push(ConfigField::toggle(
            "cal72.save_253",
            "Save All 253 CAL? Constants",
            cfg.save_all_253_constants,
            "Dump all 253 CAL? constants into .dsv history after each ACAL",
        ));
        fields.push(ConfigField::number(
            "cal72.drift_limit",
            "Drift Watch Limit",
            cfg.drift_limit_ppm_per_day,
            "ppm/day",
            0.001,
            10.0,
            0.01,
            3,
            "Daily drift watch threshold for U180 health verdict",
        ));
        fields.push(ConfigField::text(
            "cal72.log_dir",
            "Log Directory",
            cfg.log_dir.display().to_string(),
            "Directory where slot_*_cal72.csv and .dsv files are written",
        ));

        fields.push(ConfigField::section("Probes & I/O Timeouts"));
        fields.push(ConfigField::toggle(
            "cal72.noise_probe",
            "10V Noise Probe",
            cfg.run_noise_probe,
            "Capture short-term 10 V RMS noise & Allan deviation per cycle",
        ));
        fields.push(ConfigField::number(
            "cal72.noise_nplc",
            "Noise Probe NPLC",
            cfg.noise_nplc,
            "PLC",
            0.1,
            1000.0,
            1.0,
            1,
            "Integration aperture (NPLC) for 10 V noise probe",
        ));
        fields.push(ConfigField::number(
            "cal72.noise_samples",
            "Noise Probe Samples",
            cfg.noise_samples as f64,
            "pts",
            4.0,
            500.0,
            5.0,
            0,
            "Number of readings per noise probe burst",
        ));
        fields.push(ConfigField::toggle(
            "cal72.linearity_probe",
            "NPLC 1 vs 100 Linearity Probe",
            cfg.run_aperture_linearity_probe,
            "Check U180 switch charge-injection offset between NPLC 1 and 100",
        ));
        fields.push(ConfigField::number(
            "cal72.io_timeout",
            "I/O Timeout",
            cfg.io_timeout_secs as f64,
            "s",
            1.0,
            120.0,
            1.0,
            0,
            "Per-command GPIB/VXI-11/VISA timeout",
        ));
        fields.push(ConfigField::number(
            "cal72.acal_dcv_wait",
            "ACAL DCV Wait",
            cfg.acal_dcv_wait_secs as f64,
            "s",
            10.0,
            600.0,
            10.0,
            0,
            "Wait time after broadcasting ACAL DCV before querying results",
        ));
        fields.push(ConfigField::number(
            "cal72.acal_all_wait",
            "ACAL ALL Wait",
            cfg.acal_all_wait_secs as f64,
            "s",
            60.0,
            2400.0,
            30.0,
            0,
            "Wait time after broadcasting ACAL ALL before querying results",
        ));

        for (idx, slot) in cfg.slots.iter().enumerate() {
            let n = idx + 1;
            fields.push(ConfigField::section(format!(
                "3458A Slot #{n} ({})",
                slot.slot_id
            )));
            fields.push(ConfigField::toggle(
                format!("slot.{idx}.enabled"),
                format!("Slot #{n} Enabled"),
                slot.enabled,
                "Include this 3458A slot in scheduled monitoring",
            ));
            fields.push(ConfigField::text(
                format!("slot.{idx}.label"),
                format!("Slot #{n} Label"),
                slot.label.clone(),
                "Human-readable meter label shown in tables, plots, and optional VFD",
            ));
            fields.push(ConfigField::text(
                format!("slot.{idx}.endpoint"),
                format!("Slot #{n} Endpoint"),
                format_endpoint_spec(&slot.endpoint),
                "sim | visa:<RES> | vxi11:<HOST>[:INTF[:PAD]] | lxi-raw:<HOST>[:PORT] | prologix-eth:<HOST>:<PORT>:<PAD>",
            ));
            fields.push(ConfigField::toggle(
                format!("slot.{idx}.blank_vfd"),
                format!("Slot #{n} Blank VFD"),
                slot.blank_display,
                "Blank 3458A VFD (DISP OFF) during monitoring to save phosphor",
            ));
            fields.push(ConfigField::toggle(
                format!("slot.{idx}.keep_vfd_label"),
                format!("Slot #{n} Keep Label on VFD"),
                slot.keep_display_name,
                "Display configured slot label on 3458A front panel while active",
            ));
        }

        fields.push(ConfigField::section("THP Environmental Sensor"));
        fields.push(ConfigField::toggle(
            "thp.enabled",
            "THP Sensor Enabled",
            cfg.thp_sensor.enabled,
            "Poll LAN THP environmental sensor (DewK / BME280 TCP) during cycles",
        ));
        fields.push(ConfigField::text(
            "thp.host",
            "THP Sensor Host",
            cfg.thp_sensor.host.clone(),
            "Hostname or IPv4 address of LAN THP sensor",
        ));
        fields.push(ConfigField::number(
            "thp.port",
            "THP Sensor Port",
            cfg.thp_sensor.port as f64,
            "",
            1.0,
            65535.0,
            1.0,
            0,
            "TCP port of LAN THP sensor",
        ));
    } else {
        let cfg = &snap.run_config;
        fields.push(ConfigField::section("Calibrator & Hardware"));
        let fam_idx = CAL_FAMILIES_ALL
            .iter()
            .position(|f| *f == cfg.calibrator_family)
            .unwrap_or(0);
        fields.push(ConfigField::choice(
            "cal.family",
            "Calibrator Model",
            fam_idx,
            CAL_FAMILIES_ALL
                .iter()
                .map(|f| f.label().to_string())
                .collect(),
            "Select Fluke 5700A/5720A/5730A or Datron 4708/4808 calibrator",
        ));
        fields.push(ConfigField::text(
            "cal.endpoint",
            "Calibrator Endpoint",
            format_endpoint_spec(&cfg.calibrator_endpoint),
            "sim | visa:<RES> | vxi11:<HOST>[:INTF[:PAD]] | lxi-raw:<HOST>[:PORT] | prologix-eth:<HOST>:<PORT>:<PAD>",
        ));
        let post_idx = CURRENT_POSTS_ALL
            .iter()
            .position(|p| *p == cfg.current_post)
            .unwrap_or(0);
        fields.push(ConfigField::choice(
            "cal.current_post",
            "Current Output Post",
            post_idx,
            CURRENT_POSTS_ALL
                .iter()
                .map(|p| current_post_label(*p).to_string())
                .collect(),
            "Select Normal, AUX, or Fluke 5725A high-current booster post",
        ));
        fields.push(ConfigField::toggle(
            "cal.ext_guard",
            "External Guard",
            cfg.ext_guard_enabled,
            "Enable external guard routing on calibrator",
        ));
        if cfg.calibrator_family.is_datron() {
            fields.push(ConfigField::toggle(
                "cal.datron_opt20",
                "Datron Opt 20 (ACV)",
                cfg.datron_opt_20_acv,
                "Datron 4708/4808 AC Voltage option installed",
            ));
            fields.push(ConfigField::toggle(
                "cal.datron_opt30",
                "Datron Opt 30 (HV 1000V)",
                cfg.datron_opt_30_hv_1000v,
                "Datron 1000 V high-voltage option installed",
            ));
            fields.push(ConfigField::toggle(
                "cal.datron_opt40",
                "Datron Opt 40 (Current)",
                cfg.datron_opt_40_current,
                "Datron DC/AC current option installed",
            ));
            fields.push(ConfigField::toggle(
                "cal.datron_opt50",
                "Datron Opt 50 (Resistance)",
                cfg.datron_opt_50_resistance,
                "Datron resistance option installed",
            ));
            fields.push(ConfigField::toggle(
                "cal.datron_opt60",
                "Datron Opt 60 (10 A Current)",
                cfg.datron_opt_60_current_10a,
                "Datron 10 A high-current option installed",
            ));
            fields.push(ConfigField::toggle(
                "cal.datron_opt70",
                "Datron Opt 70 (Wideband)",
                cfg.datron_opt_70_wideband,
                "Datron Wideband AC option installed",
            ));
        }

        fields.push(ConfigField::section("Reference Meter"));
        fields.push(ConfigField::toggle(
            "meter.enabled",
            "Reference DMM Enabled",
            cfg.has_reference_dmm(),
            "Enable primary Reference DMM (disable only when 5790A is sole reference)",
        ));
        let dmm_idx = PrimaryReferenceDmm::ALL
            .iter()
            .position(|d| *d == cfg.primary_dmm)
            .unwrap_or(0);
        fields.push(ConfigField::choice(
            "meter.primary_dmm",
            "Primary Reference DMM",
            dmm_idx,
            PrimaryReferenceDmm::ALL
                .iter()
                .map(|d| d.label().to_string())
                .collect(),
            "Select Reference DMM family attached to Meter Endpoint",
        ));
        match cfg.primary_dmm {
            PrimaryReferenceDmm::Datron1281 => {
                let idx = pandora_instruments::Datron1281InputTerminal::ALL
                    .iter()
                    .position(|t| *t == cfg.datron1281_input_terminal)
                    .unwrap_or(0);
                fields.push(ConfigField::choice(
                    "meter.input_terminal",
                    "1281 Input Terminal",
                    idx,
                    pandora_instruments::Datron1281InputTerminal::ALL
                        .iter()
                        .map(|t| t.label().to_string())
                        .collect(),
                    "Active Datron 1281 input terminal routing (Front, Rear Ch A/B, Ratio)",
                ));
            }
            PrimaryReferenceDmm::Datron1271 => {
                let idx = pandora_instruments::Datron1271InputTerminal::ALL
                    .iter()
                    .position(|t| *t == cfg.datron1271_input_terminal)
                    .unwrap_or(0);
                fields.push(ConfigField::choice(
                    "meter.input_terminal",
                    "1271 Input Terminal",
                    idx,
                    pandora_instruments::Datron1271InputTerminal::ALL
                        .iter()
                        .map(|t| t.label().to_string())
                        .collect(),
                    "Active Datron 1271 input terminal routing (Front, Rear, Off)",
                ));
            }
            PrimaryReferenceDmm::Fluke8508a => {
                let idx = pandora_instruments::Fluke8508aInputTerminal::ALL
                    .iter()
                    .position(|t| *t == cfg.fluke8508a_input_terminal)
                    .unwrap_or(0);
                fields.push(ConfigField::choice(
                    "meter.input_terminal",
                    "8508A Input Terminal",
                    idx,
                    pandora_instruments::Fluke8508aInputTerminal::ALL
                        .iter()
                        .map(|t| t.label().to_string())
                        .collect(),
                    "Active Fluke 8508A input terminal routing (Front, Rear, Ratio, Off)",
                ));
            }
            _ => {}
        }
        fields.push(ConfigField::text(
            "meter.endpoint",
            "Meter Endpoint",
            format_endpoint_spec(&cfg.meter_endpoint),
            "sim | visa:<RES> | vxi11:<HOST>[:INTF[:PAD]] | lxi-raw:<HOST>[:PORT] | prologix-eth:<HOST>:<PORT>:<PAD>",
        ));
        fields.push(ConfigField::toggle(
            "meter.opt002",
            "3458A Opt 002 (4 ppm/yr)",
            cfg.meter_has_opt002,
            "Reference 3458A has High-Stability Option 002 A9 reference",
        ));
        fields.push(ConfigField::toggle(
            "meter.blank_vfd",
            "Blank 3458A VFD During Run",
            cfg.meter_3458a_blank_display,
            "Blank 3458A VFD during active runs and restore DISP ON at stop",
        ));
        let ep_5790 = cfg
            .meter_5790a_endpoint
            .as_ref()
            .map(format_endpoint_spec)
            .unwrap_or_default();
        fields.push(ConfigField::text(
            "meter.5790a_endpoint",
            "5790A/B AC Std Endpoint",
            ep_5790,
            "Optional Fluke 5790A/B endpoint (leave blank to disable)",
        ));
        fields.push(ConfigField::toggle(
            "meter.use_5790a_acv",
            "Use 5790A/B for ACV",
            cfg.use_5790a_for_acv,
            "Route AC Voltage verification points to Fluke 5790A/B",
        ));
        fields.push(ConfigField::toggle(
            "meter.use_5790a_aci",
            "Use 5790A/B for ACI",
            cfg.use_5790a_for_aci,
            "Route AC Current verification points to Fluke 5790A/B",
        ));

        fields.push(ConfigField::section("Calibration & Measurement Parameters"));
        let op_idx = OperationMode::ALL
            .iter()
            .position(|m| *m == cfg.operation_mode)
            .unwrap_or(0);
        fields.push(ConfigField::choice(
            "run.op_mode",
            "Operation Mode",
            op_idx,
            OperationMode::ALL
                .iter()
                .map(|m| m.title().to_string())
                .collect(),
            "Verification, Extended Calibration, or Artifact/Range Adjustment",
        ));
        let cal_int_idx = CAL_INTERVALS_ALL
            .iter()
            .position(|i| *i == cfg.cal_spec_interval)
            .unwrap_or(1);
        fields.push(ConfigField::choice(
            "run.cal_spec_interval",
            "Calibrator Spec Limits",
            cal_int_idx,
            CAL_INTERVALS_ALL
                .iter()
                .map(|i| cal_interval_label(*i).to_string())
                .collect(),
            "Calibrator (UUT) tolerance interval (24h / 90d / 180d / 1y / 2y)",
        ));
        let int_idx = CAL_INTERVALS_ALL
            .iter()
            .position(|i| *i == cfg.ref_spec_interval)
            .unwrap_or(1);
        fields.push(ConfigField::choice(
            "run.spec_interval",
            "Reference Spec Limits",
            int_idx,
            CAL_INTERVALS_ALL
                .iter()
                .map(|i| cal_interval_label(*i).to_string())
                .collect(),
            "Reference DMM / 5790A uncertainty interval (24h / 90d / 180d / 1y / 2y)",
        ));
        fields.push(ConfigField::number(
            "run.nplc",
            "Integration NPLC",
            cfg.nplc,
            "PLC",
            0.1,
            1000.0,
            1.0,
            1,
            "Power-line cycles per DMM reading (e.g. 10 or 100)",
        ));
        fields.push(ConfigField::number(
            "run.readings_per_point",
            "Readings per Point",
            cfg.readings_per_point as f64,
            "pts",
            1.0,
            200.0,
            1.0,
            0,
            "Number of retained readings averaged at each test point",
        ));
        fields.push(ConfigField::number(
            "run.discard_first",
            "Discard First Readings",
            cfg.discard_first_readings as f64,
            "pts",
            0.0,
            50.0,
            1.0,
            0,
            "Initial readings discarded per point to reject soak transients",
        ));
        fields.push(ConfigField::number(
            "run.io_timeout",
            "I/O Timeout",
            cfg.io_timeout_secs as f64,
            "s",
            1.0,
            120.0,
            1.0,
            0,
            "Per-command bus timeout in seconds",
        ));
        fields.push(ConfigField::toggle(
            "run.allow_hv",
            "Allow HV Output (>42 V)",
            cfg.allow_hv_above_100v,
            "Authorize high-voltage points above 42 V safety interlock threshold",
        ));
        fields.push(ConfigField::toggle(
            "run.perform_adjustment",
            "Perform Adjustment (Write)",
            cfg.perform_adjustment,
            "When OFF, range adjustment runs Read-Only As-Found without storing",
        ));
        fields.push(ConfigField::toggle(
            "run.sim_fast_settle",
            "Sim Fast Settle",
            cfg.sim_fast_settle,
            "Shorten multi-second settling delays when using simulated endpoints",
        ));
        fields.push(ConfigField::toggle(
            "run.sim_auto_gates",
            "Sim Auto-Confirm Gates",
            cfg.auto_confirm_gates_in_sim,
            "Auto-confirm operator wiring gates during simulated runs",
        ));
        fields.push(ConfigField::text(
            "run.output_dir",
            "Output Directory",
            cfg.output_dir.display().to_string(),
            "Directory for backups, journals, CSV exports, and PDF reports",
        ));
    }

    fields.push(ConfigField::section("Web Server & Security"));
    fields.push(ConfigField::text(
        "web.bind_addr",
        "Web Bind Address",
        snap.security.bind_addr.clone(),
        "ADDR:PORT for embedded Web UI (e.g. 0.0.0.0:6380 for LAN, 127.0.0.1:6380 local)",
    ));
    fields.push(ConfigField::text(
        "web.set_pin",
        "Set Web Control PIN",
        if snap.security.has_pin() {
            "(PIN configured — Enter to change)"
        } else {
            "(no PIN — Enter to set)"
        },
        "Optional salted SHA-256 PIN protecting mutating Web/MCP actions",
    ));
    fields.push(ConfigField::action(
        "web.clear_pin",
        "Clear Web Control PIN",
        "Clear PIN",
        "Remove configured Web Control PIN (allows unrestricted LAN control)",
    ));

    fields.push(ConfigField::section("Actions"));
    fields.push(ConfigField::action(
        "action.save",
        "Persist Configuration",
        "Save to Local JSON (Ctrl+S)",
        "Write current bench, instrument, and web settings to *.local.json",
    ));
    if flavor == AppFlavor::Study3458a {
        fields.push(ConfigField::action(
            "action.start_monitor",
            "3458A Monitor",
            "Start / Apply Monitor Config",
            "Start 3458A stability monitor with updated slot & schedule settings",
        ));
    } else {
        fields.push(ConfigField::action(
            "action.poll_bench",
            "Bench Hardware",
            "Poll / Refresh Bench State",
            "Connect to configured calibrator & meter endpoints and query live state",
        ));
    }
    fields
}

fn persist_metrology_config(
    flavor: AppFlavor,
    shared: &Arc<RwLock<SharedWebSnapshot>>,
    store_path: &std::path::Path,
) -> Result<(), String> {
    let mut store = UserProfilesStore::load_for_flavor(store_path, flavor);
    let g = shared.read().unwrap_or_else(|e| e.into_inner());
    let cal_form = EndpointFormState::from_endpoint(&g.run_config.calibrator_endpoint);
    let meter_form = EndpointFormState::from_endpoint(&g.run_config.meter_endpoint);
    let mut snap = match store.last_session.take() {
        Some(existing) => existing,
        None => serde_json::from_value::<LastSessionSnapshot>(serde_json::json!({
            "calibrator": &cal_form,
            "meter": &meter_form,
            "meter_has_opt002": g.run_config.meter_has_opt002,
            "shunt_enabled": g.run_config.external_shunt_ohms.is_some(),
            "shunt_ohms_val": g.run_config.external_shunt_ohms.unwrap_or(0.1),
            "artifact_10v_pos": g.run_config.artifact_10v_pos,
            "artifact_10v_neg": g.run_config.artifact_10v_neg,
            "artifact_10k_ohm": g.run_config.artifact_10k_ohm,
            "artifact_1_ohm": g.run_config.artifact_1_ohm,
            "fn_dcv": g.run_config.enabled_functions.iter().any(|f| f == "DCV"),
            "fn_acv": g.run_config.enabled_functions.iter().any(|f| f == "ACV"),
            "fn_ohm": g.run_config.enabled_functions.iter().any(|f| f == "OHM"),
            "fn_dci": g.run_config.enabled_functions.iter().any(|f| f == "DCI"),
            "fn_aci": g.run_config.enabled_functions.iter().any(|f| f == "ACI"),
            "nplc": g.run_config.nplc,
            "readings_per_point": g.run_config.readings_per_point,
            "ambient_temp_c": g.run_config.ambient_temp_c,
            "ref_spec_interval": g.run_config.ref_spec_interval,
            "output_dir_text": g.run_config.output_dir.display().to_string(),
        }))
        .map_err(|e| format!("Failed building session snapshot: {e}"))?,
    };
    snap.web_security = g.security.clone();
    snap.calibrator = cal_form;
    snap.meter = meter_form;
    snap.reference_dmm_enabled = g.run_config.has_reference_dmm();
    snap.calibrator_family = Some(g.run_config.calibrator_family);
    snap.datron_opt_20_acv = g.run_config.datron_opt_20_acv;
    snap.datron_opt_30_hv_1000v = g.run_config.datron_opt_30_hv_1000v;
    snap.datron_opt_40_current = g.run_config.datron_opt_40_current;
    snap.datron_opt_50_resistance = g.run_config.datron_opt_50_resistance;
    snap.datron_opt_60_current_10a = g.run_config.datron_opt_60_current_10a;
    snap.datron_opt_70_wideband = g.run_config.datron_opt_70_wideband;
    snap.meter_has_opt002 = g.run_config.meter_has_opt002;
    snap.meter_3458a_blank_display = g.run_config.meter_3458a_blank_display;
    snap.use_5790a_for_acv = g.run_config.use_5790a_for_acv;
    snap.use_5790a_for_aci = g.run_config.use_5790a_for_aci;
    snap.operation_mode = g.run_config.operation_mode;
    snap.io_timeout_secs = g.run_config.io_timeout_secs;
    snap.nplc = g.run_config.nplc;
    snap.readings_per_point = g.run_config.readings_per_point;
    snap.discard_first_readings = g.run_config.discard_first_readings;
    snap.cal_spec_interval = g.run_config.cal_spec_interval;
    snap.ref_spec_interval = g.run_config.ref_spec_interval;
    snap.output_dir_text = g.run_config.output_dir.display().to_string();
    snap.cal72_monitor = Some(g.cal72_config.clone());
    snap.cal72_log_dir_text = g.cal72_config.log_dir.display().to_string();
    store.last_session = Some(snap);
    drop(g);
    store.save_to(store_path)
}

/// Applies a [`ConfigFormEvent`] emitted by `5:Config` to the live `SharedWebSnapshot` and engine.
pub fn apply_metrology_config_event(
    flavor: AppFlavor,
    ev: ConfigFormEvent,
    channels: &EngineChannels,
    shared: &Arc<RwLock<SharedWebSnapshot>>,
    store_path: &std::path::Path,
    shell_state: &mut TuiShellState,
) {
    match ev {
        ConfigFormEvent::Action { id } => match id.as_str() {
            "action.save" => match persist_metrology_config(flavor, shared, store_path) {
                Ok(()) => {
                    shell_state.config_state.dirty = false;
                    let msg = format!("Saved config to {}", store_path.display());
                    shell_state.config_state.status_msg = msg.clone();
                    shell_state.last_feedback = msg;
                }
                Err(e) => {
                    let msg = format!("Save failed: {e}");
                    shell_state.config_state.status_msg = msg.clone();
                    shell_state.last_feedback = msg;
                }
            },
            "web.clear_pin" => {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.security.clear_pin();
                g.bump_control_seq();
                shell_state.config_state.dirty = true;
                shell_state.config_state.status_msg =
                    "Cleared Web Control PIN (Ctrl+S to save)".to_string();
                shell_state.last_feedback = shell_state.config_state.status_msg.clone();
            }
            "action.start_monitor" => {
                let cfg = shared
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .cal72_config
                    .clone();
                if let Err(reason) = cfg.validate_unique_endpoints() {
                    shell_state.config_state.status_msg = format!("Blocked: {reason}");
                    shell_state.last_feedback = shell_state.config_state.status_msg.clone();
                } else {
                    let _ = channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                        config: cfg,
                        capture_immediately: true,
                    });
                    shell_state.config_state.status_msg =
                        "Started 3458A monitor with updated config".to_string();
                    shell_state.last_feedback = shell_state.config_state.status_msg.clone();
                }
            }
            "action.poll_bench" => {
                let cfg = shared
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .run_config
                    .clone();
                let _ = channels
                    .cmd_tx
                    .send(EngineCommand::ConnectAndPoll { config: cfg });
                shell_state.config_state.status_msg =
                    "Polling calibrator & meter endpoints...".to_string();
                shell_state.last_feedback = shell_state.config_state.status_msg.clone();
            }
            _ => {}
        },
        ConfigFormEvent::Toggle { id, value } => {
            let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
            if let Some(rest) = id.strip_prefix("slot.") {
                if let Some((idx_s, field)) = rest.split_once('.') {
                    if let Ok(idx) = idx_s.parse::<usize>() {
                        if let Some(slot) = g.cal72_config.slots.get_mut(idx) {
                            match field {
                                "enabled" => slot.enabled = value,
                                "blank_vfd" => slot.blank_display = value,
                                "keep_vfd_label" => slot.keep_display_name = value,
                                _ => {}
                            }
                        }
                    }
                }
            } else {
                match id.as_str() {
                    "cal72.auto_resume" => g.cal72_config.auto_resume_on_launch = value,
                    "cal72.save_253" => g.cal72_config.save_all_253_constants = value,
                    "cal72.noise_probe" => g.cal72_config.run_noise_probe = value,
                    "cal72.linearity_probe" => g.cal72_config.run_aperture_linearity_probe = value,
                    "thp.enabled" => g.cal72_config.thp_sensor.enabled = value,
                    "cal.ext_guard" => g.run_config.ext_guard_enabled = value,
                    "cal.datron_opt20" => g.run_config.datron_opt_20_acv = value,
                    "cal.datron_opt30" => g.run_config.datron_opt_30_hv_1000v = value,
                    "cal.datron_opt40" => g.run_config.datron_opt_40_current = value,
                    "cal.datron_opt50" => g.run_config.datron_opt_50_resistance = value,
                    "cal.datron_opt60" => g.run_config.datron_opt_60_current_10a = value,
                    "cal.datron_opt70" => g.run_config.datron_opt_70_wideband = value,
                    "meter.enabled" => g.run_config.set_reference_dmm_enabled(value),
                    "meter.opt002" => g.run_config.meter_has_opt002 = value,
                    "meter.blank_vfd" => g.run_config.meter_3458a_blank_display = value,
                    "meter.use_5790a_acv" => g.run_config.use_5790a_for_acv = value,
                    "meter.use_5790a_aci" => g.run_config.use_5790a_for_aci = value,
                    "run.allow_hv" => g.run_config.allow_hv_above_100v = value,
                    "run.perform_adjustment" => g.run_config.perform_adjustment = value,
                    "run.sim_fast_settle" => g.run_config.sim_fast_settle = value,
                    "run.sim_auto_gates" => g.run_config.auto_confirm_gates_in_sim = value,
                    _ => {}
                }
            }
            g.bump_control_seq();
            shell_state.last_feedback = format!("Updated {id}");
        }
        ConfigFormEvent::Choice { id, index, .. } => {
            let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
            match id.as_str() {
                "cal72.poll_mode" => {
                    if let Some(&m) = CAL72_POLL_MODES.get(index) {
                        g.cal72_config.poll_mode = m;
                    }
                }
                "cal.family" => {
                    if let Some(&f) = CAL_FAMILIES_ALL.get(index) {
                        g.run_config.calibrator_family = f;
                    }
                }
                "cal.current_post" => {
                    if let Some(&p) = CURRENT_POSTS_ALL.get(index) {
                        g.run_config.current_post = p;
                    }
                }
                "meter.primary_dmm" => {
                    if let Some(&d) = PrimaryReferenceDmm::ALL.get(index) {
                        g.run_config.primary_dmm = d;
                    }
                }
                "meter.input_terminal" => match g.run_config.primary_dmm {
                    PrimaryReferenceDmm::Datron1281 => {
                        if let Some(&t) =
                            pandora_instruments::Datron1281InputTerminal::ALL.get(index)
                        {
                            g.run_config.datron1281_input_terminal = t;
                        }
                    }
                    PrimaryReferenceDmm::Datron1271 => {
                        if let Some(&t) =
                            pandora_instruments::Datron1271InputTerminal::ALL.get(index)
                        {
                            g.run_config.datron1271_input_terminal = t;
                        }
                    }
                    PrimaryReferenceDmm::Fluke8508a => {
                        if let Some(&t) =
                            pandora_instruments::Fluke8508aInputTerminal::ALL.get(index)
                        {
                            g.run_config.fluke8508a_input_terminal = t;
                        }
                    }
                    _ => {}
                },
                "run.op_mode" => {
                    if let Some(&m) = OperationMode::ALL.get(index) {
                        g.run_config.operation_mode = m;
                    }
                }
                "run.cal_spec_interval" => {
                    if let Some(&ci) = CAL_INTERVALS_ALL.get(index) {
                        g.run_config.cal_spec_interval = ci;
                    }
                }
                "run.spec_interval" => {
                    if let Some(&ci) = CAL_INTERVALS_ALL.get(index) {
                        g.run_config.ref_spec_interval = ci;
                    }
                }
                _ => {}
            }
            g.bump_control_seq();
            shell_state.last_feedback = format!("Updated {id}");
        }
        ConfigFormEvent::Number { id, value } => {
            let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
            match id.as_str() {
                "cal72.interval_minutes" => {
                    g.cal72_config.interval_minutes = value.round().clamp(1.0, 10080.0) as u32;
                }
                "cal72.sim_accel_secs" => {
                    g.cal72_config.sim_accelerated_secs = value.round().clamp(0.0, 3600.0) as u32;
                }
                "cal72.drift_limit" => g.cal72_config.drift_limit_ppm_per_day = value,
                "cal72.noise_nplc" => g.cal72_config.noise_nplc = value,
                "cal72.noise_samples" => {
                    g.cal72_config.noise_samples = value.round().clamp(4.0, 500.0) as usize;
                }
                "cal72.io_timeout" => {
                    g.cal72_config.io_timeout_secs = value.round().clamp(1.0, 120.0) as u32;
                }
                "cal72.acal_dcv_wait" => {
                    g.cal72_config.acal_dcv_wait_secs = value.round().clamp(10.0, 600.0) as u32;
                }
                "cal72.acal_all_wait" => {
                    g.cal72_config.acal_all_wait_secs = value.round().clamp(60.0, 2400.0) as u32;
                }
                "thp.port" => {
                    g.cal72_config.thp_sensor.port = value.round().clamp(1.0, 65535.0) as u16;
                }
                "run.nplc" => g.run_config.nplc = value,
                "run.readings_per_point" => {
                    g.run_config.readings_per_point = value.round().clamp(1.0, 200.0) as usize;
                }
                "run.discard_first" => {
                    g.run_config.discard_first_readings = value.round().clamp(0.0, 50.0) as usize;
                }
                "run.io_timeout" => {
                    g.run_config.io_timeout_secs = value.round().clamp(1.0, 120.0) as u64;
                }
                _ => {}
            }
            g.bump_control_seq();
            shell_state.last_feedback = format!("Updated {id}");
        }
        ConfigFormEvent::Text { id, value } => {
            let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
            if let Some(rest) = id.strip_prefix("slot.") {
                if let Some((idx_s, field)) = rest.split_once('.') {
                    if let Ok(idx) = idx_s.parse::<usize>() {
                        if let Some(slot) = g.cal72_config.slots.get_mut(idx) {
                            match field {
                                "label" => slot.label = value,
                                "endpoint" => match parse_endpoint_spec(&value) {
                                    Ok(ep) => slot.endpoint = ep,
                                    Err(e) => {
                                        shell_state.config_state.status_msg = e.clone();
                                        shell_state.last_feedback = e;
                                        return;
                                    }
                                },
                                _ => {}
                            }
                        }
                    }
                }
            } else {
                match id.as_str() {
                    "cal72.log_dir" => g.cal72_config.log_dir = PathBuf::from(value),
                    "thp.host" => g.cal72_config.thp_sensor.host = value,
                    "cal.endpoint" => match parse_endpoint_spec(&value) {
                        Ok(ep) => g.run_config.calibrator_endpoint = ep,
                        Err(e) => {
                            shell_state.config_state.status_msg = e.clone();
                            shell_state.last_feedback = e;
                            return;
                        }
                    },
                    "meter.endpoint" => match parse_endpoint_spec(&value) {
                        Ok(ep) => g.run_config.meter_endpoint = ep,
                        Err(e) => {
                            shell_state.config_state.status_msg = e.clone();
                            shell_state.last_feedback = e;
                            return;
                        }
                    },
                    "meter.5790a_endpoint" => {
                        if value.trim().is_empty() {
                            g.run_config.meter_5790a_endpoint = None;
                        } else {
                            match parse_endpoint_spec(&value) {
                                Ok(ep) => g.run_config.meter_5790a_endpoint = Some(ep),
                                Err(e) => {
                                    shell_state.config_state.status_msg = e.clone();
                                    shell_state.last_feedback = e;
                                    return;
                                }
                            }
                        }
                    }
                    "run.output_dir" => g.run_config.output_dir = PathBuf::from(value),
                    "web.bind_addr" if !value.is_empty() => {
                        g.security.bind_addr = value;
                        shell_state.config_state.status_msg =
                            "Updated Web Bind (Ctrl+S & restart to rebind)".to_string();
                    }
                    "web.set_pin" if !value.is_empty() && !value.starts_with('(') => {
                        g.security.set_pin(&value);
                        shell_state.config_state.status_msg =
                            "Updated Web Control PIN (Ctrl+S to save)".to_string();
                    }
                    _ => {}
                }
            }
            g.bump_control_seq();
            shell_state.last_feedback = format!("Updated {id}");
        }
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
        .map(|s| format_compact_web_url(&s.bound_addr));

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
                let mut consumed = false;
                if shell_state.active_tab == TuiTab::Config && !shell_state.show_help {
                    let fields = {
                        let snap = shared.read().unwrap_or_else(|e| e.into_inner());
                        build_metrology_config_fields(flavor, &snap)
                    };
                    let (c, ev) = shell_state.config_state.handle_key(key, &fields);
                    consumed = c;
                    if let Some(cfg_ev) = ev {
                        apply_metrology_config_event(
                            flavor,
                            cfg_ev,
                            &channels,
                            &shared,
                            &store_path,
                            &mut shell_state,
                        );
                    }
                }
                if !consumed {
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
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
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

    #[test]
    fn tui_config_tab_edits_and_persists_3458a_and_calibrator_settings() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));
        let mut shell = TuiShellState::new();
        let tmp = std::env::temp_dir().join("pandora_tui_cfg_test_3458a.json");
        let _ = std::fs::remove_file(&tmp);

        let fields = build_metrology_config_fields(AppFlavor::Study3458a, &shared.read().unwrap());
        assert!(fields.iter().any(|f| f.id == "cal72.interval_minutes"));
        assert!(fields.iter().any(|f| f.id == "slot.0.endpoint"));
        assert!(fields.iter().any(|f| f.id == "web.bind_addr"));

        apply_metrology_config_event(
            AppFlavor::Study3458a,
            ConfigFormEvent::Number {
                id: "cal72.interval_minutes".into(),
                value: 120.0,
            },
            &channels,
            &shared,
            &tmp,
            &mut shell,
        );
        apply_metrology_config_event(
            AppFlavor::Study3458a,
            ConfigFormEvent::Text {
                id: "slot.0.endpoint".into(),
                value: "vxi11:192.0.2.10:gpib0:22".into(),
            },
            &channels,
            &shared,
            &tmp,
            &mut shell,
        );
        apply_metrology_config_event(
            AppFlavor::Study3458a,
            ConfigFormEvent::Action {
                id: "action.save".into(),
            },
            &channels,
            &shared,
            &tmp,
            &mut shell,
        );
        assert!(!shell.config_state.dirty);
        assert_eq!(shared.read().unwrap().cal72_config.interval_minutes, 120);
        let reloaded = UserProfilesStore::load_for_flavor(&tmp, AppFlavor::Study3458a);
        let saved_c72 = reloaded
            .last_session
            .expect("saved session")
            .cal72_monitor
            .expect("saved cal72");
        assert_eq!(saved_c72.interval_minutes, 120);
        assert_eq!(
            format_endpoint_spec(&saved_c72.slots[0].endpoint),
            "vxi11:192.0.2.10:gpib0:22"
        );
        let _ = std::fs::remove_file(&tmp);
    }
}
