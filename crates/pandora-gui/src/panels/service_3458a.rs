//! HP/Agilent/Keysight 3458A Adjustment & Service Workspaces (`Pandora-3458A`):
//! - `Adjustment`: Password-locked external artifact adjustment (`CAL 0`, `CAL 10`, `CAL 10E3`, `ACAL ALL`, `CALSTR`).
//! - `Service`: Instrument footprint & condition readout, built-in `TEST` self-test + `AUXERR?`/`ERRSTR?`
//!   fault history, service manual diagnostic actions (`SETACV SYNC`, `ACAL`, `RESET`, 253-constant dump),
//!   and `U132` (`DS1220Y`, 2048 B) CalRAM Read/Backup (open) & Write/Verify (password-protected).

use crate::app::Cal5700App;
use crate::theme::{card_frame, draw_pill, Palette};
use chrono::{DateTime, Utc};
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use pandora_core::{CalibrationPhase, EngineCommand, OperationMode, ADJUSTMENT_UNLOCK_PASSWORD};
use pandora_instruments::hp3458a::{
    validate_3458a_calstr, validate_calram_image, AcalKind, CalRamImageSummary, Hp3458ADriver,
    Hp3458AFootprint, HP3458A_CALSTR_MAX_LEN,
};
use pandora_transport::{EndpointConfig, WriteGateMode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

const CALRAM_CONFIRM_PHRASE: &str = "OVERWRITE CALRAM";
const SERVICE_HISTORY_FILENAME: &str = "3458a_service_condition_history.json";
const SERVICE_HISTORY_FORMAT: &str = "pandora_3458a_service_history";
const SERVICE_HISTORY_SCHEMA_VERSION: u32 = 1;

/// One entry in the per-meter Self-Test & Fault / Condition History log.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServiceFaultRecord {
    pub timestamp_utc: String,
    pub slot_id: String,
    pub action: String,
    pub passed: bool,
    pub summary: String,
}

/// Portable JSON container for persisting and sharing Self-Test & Fault / Condition History
/// across Pandora stations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServiceConditionHistoryFile {
    pub format: String,
    pub schema_version: u32,
    pub exported_at_utc: String,
    pub app_version: String,
    pub records: Vec<ServiceFaultRecord>,
}

impl ServiceConditionHistoryFile {
    pub fn new(records: Vec<ServiceFaultRecord>) -> Self {
        Self {
            format: SERVICE_HISTORY_FORMAT.to_string(),
            schema_version: SERVICE_HISTORY_SCHEMA_VERSION,
            exported_at_utc: Utc::now().to_rfc3339(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            records,
        }
    }
}

/// Saves a `ServiceConditionHistoryFile` to `path`.
pub fn save_service_history_file(
    path: &Path,
    records: &[ServiceFaultRecord],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
        }
    }
    let payload = ServiceConditionHistoryFile::new(records.to_vec());
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("Failed to serialize service history: {e}"))?;
    std::fs::write(path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Loads `ServiceFaultRecord`s from a Pandora service history file (either wrapped
/// `ServiceConditionHistoryFile` or a plain JSON array of `ServiceFaultRecord`).
pub fn load_service_history_file(path: &Path) -> Result<Vec<ServiceFaultRecord>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    if let Ok(wrapped) = serde_json::from_str::<ServiceConditionHistoryFile>(&raw) {
        if !wrapped.format.is_empty() && wrapped.format != SERVICE_HISTORY_FORMAT {
            return Err(format!(
                "Unsupported service history format `{}` (expected `{SERVICE_HISTORY_FORMAT}`)",
                wrapped.format
            ));
        }
        return Ok(wrapped.records);
    }
    if let Ok(plain) = serde_json::from_str::<Vec<ServiceFaultRecord>>(&raw) {
        return Ok(plain);
    }
    Err(format!(
        "File {} is not a valid Pandora Self-Test & Condition History JSON file",
        path.display()
    ))
}

/// Merges `incoming` records into `existing`, skipping exact duplicates and sorting chronologically.
/// Returns `(added_count, skipped_duplicates)`.
pub fn merge_service_history_records(
    existing: &mut Vec<ServiceFaultRecord>,
    incoming: Vec<ServiceFaultRecord>,
) -> (usize, usize) {
    let mut added = 0usize;
    let mut skipped = 0usize;
    for rec in incoming {
        if existing.contains(&rec) {
            skipped += 1;
        } else {
            existing.push(rec);
            added += 1;
        }
    }
    existing.sort_by(|a, b| a.timestamp_utc.cmp(&b.timestamp_utc));
    (added, skipped)
}

#[derive(Debug, Clone)]
pub enum Service3458aWorkerMsg {
    Progress {
        frac: f32,
        text: String,
    },
    FootprintDone {
        slot_id: String,
        footprint: Hp3458AFootprint,
    },
    SelfTestDone {
        slot_id: String,
        auxerr_raw: u16,
        auxerr_decoded: Vec<String>,
        errors: Vec<(i32, String)>,
    },
    CalRamBackupDone {
        slot_id: String,
        path: PathBuf,
        summary: Result<CalRamImageSummary, String>,
    },
    CalRamTestWriteDone {
        slot_id: String,
        fw_major: u8,
        word: u16,
    },
    CalRamWriteDone {
        slot_id: String,
        backup_path: PathBuf,
    },
    CalRamVerifyDone {
        slot_id: String,
        diffs: Vec<(usize, u8, u8)>,
    },
    ActionMessage {
        slot_id: String,
        action: String,
        ok: bool,
        message: String,
    },
    Error {
        slot_id: String,
        action: String,
        message: String,
    },
}

/// Persistent UI state for the `Pandora-3458A` Service & CalRAM workspace.
pub struct Service3458aState {
    pub selected_slot_idx: usize,
    pub thp_chart_channel: usize,
    pub latest_footprint: Option<Hp3458AFootprint>,
    pub history: Vec<ServiceFaultRecord>,
    pub history_loaded: bool,
    pub hide_monitor_faults_before_utc: Option<DateTime<Utc>>,
    pub confirm_clear_history: bool,
    pub add_note_open: bool,
    pub add_note_timestamp: String,
    pub add_note_text: String,
    pub add_note_is_fault: bool,
    pub history_status_banner: Option<(bool, String)>,
    pub op_busy: bool,
    pub op_progress: f32,
    pub op_status: String,
    pub op_abort: Arc<AtomicBool>,
    pub worker_handle: Option<std::thread::JoinHandle<()>>,
    pub rx: Receiver<Service3458aWorkerMsg>,
    pub tx: Sender<Service3458aWorkerMsg>,
    // CalRAM Write (strictly password-protected)
    pub calram_write_unlocked: bool,
    pub calram_pw_input: String,
    pub calram_pw_error: Option<String>,
    pub calram_path_input: String,
    pub calram_loaded_path: Option<PathBuf>,
    pub calram_loaded_bytes: Option<Vec<u8>>,
    pub calram_loaded_summary: Option<CalRamImageSummary>,
    pub calram_test_write_passed: bool,
    pub calram_confirm_checked: bool,
    pub calram_confirm_text: String,
    pub calram_last_backup_path: Option<PathBuf>,
    pub calram_status_banner: Option<(bool, String)>,
}

impl Default for Service3458aState {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            selected_slot_idx: 0,
            thp_chart_channel: 0,
            latest_footprint: None,
            history: Vec::new(),
            history_loaded: false,
            hide_monitor_faults_before_utc: None,
            confirm_clear_history: false,
            add_note_open: false,
            add_note_timestamp: String::new(),
            add_note_text: String::new(),
            add_note_is_fault: false,
            history_status_banner: None,
            op_busy: false,
            op_progress: 0.0,
            op_status: String::new(),
            op_abort: Arc::new(AtomicBool::new(false)),
            worker_handle: None,
            rx,
            tx,
            calram_write_unlocked: false,
            calram_pw_input: String::new(),
            calram_pw_error: None,
            calram_path_input: String::new(),
            calram_loaded_path: None,
            calram_loaded_bytes: None,
            calram_loaded_summary: None,
            calram_test_write_passed: false,
            calram_confirm_checked: false,
            calram_confirm_text: String::new(),
            calram_last_backup_path: None,
            calram_status_banner: None,
        }
    }
}

pub struct Service3458aPanel;

impl Service3458aPanel {
    fn history_file_path(app: &Cal5700App) -> PathBuf {
        pandora_transport::resolve_app_path(&app.config.output_dir).join(SERVICE_HISTORY_FILENAME)
    }

    fn ensure_history_loaded(app: &mut Cal5700App) {
        if app.service_3458a.history_loaded {
            return;
        }
        app.service_3458a.history_loaded = true;
        let path = Self::history_file_path(app);
        if path.exists() {
            if let Ok(loaded) = load_service_history_file(&path) {
                let _ = merge_service_history_records(&mut app.service_3458a.history, loaded);
            }
        }
    }

    fn persist_history(app: &mut Cal5700App) {
        let path = Self::history_file_path(app);
        if let Err(e) = save_service_history_file(&path, &app.service_3458a.history) {
            app.service_3458a.history_status_banner = Some((false, e));
        }
    }

    /// Draws a crisp vector eraser icon button (for clearing Self-Test & Condition History).
    fn draw_eraser_icon_button(ui: &mut egui::Ui, pal: &Palette, active: bool) -> egui::Response {
        let size = egui::vec2(26.0, 22.0);
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let bg = if active {
            pal.bad.gamma_multiply(0.22)
        } else if resp.hovered() {
            pal.card_bg
        } else {
            pal.card_alt_bg
        };
        let border_col = if active {
            pal.bad
        } else if resp.hovered() {
            pal.text_secondary
        } else {
            pal.border
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(4),
            bg,
            Stroke::new(1.0_f32, border_col),
            egui::StrokeKind::Inside,
        );
        let c = rect.center();
        let fg = if active || resp.hovered() {
            pal.bad
        } else {
            pal.text_primary
        };
        // Tilted eraser body (parallelogram) + sweep baseline
        let body = vec![
            egui::pos2(c.x - 5.5, c.y + 3.0),
            egui::pos2(c.x - 1.0, c.y - 4.5),
            egui::pos2(c.x + 6.0, c.y - 1.0),
            egui::pos2(c.x + 1.5, c.y + 4.5),
        ];
        painter.add(egui::Shape::convex_polygon(
            body,
            fg.gamma_multiply(0.22),
            Stroke::new(1.3_f32, fg),
        ));
        // Divider stripe across the eraser body
        painter.line_segment(
            [
                egui::pos2(c.x - 3.0, c.y - 0.8),
                egui::pos2(c.x + 3.5, c.y + 2.2),
            ],
            Stroke::new(1.1_f32, fg),
        );
        // Bottom erase line
        painter.line_segment(
            [
                egui::pos2(c.x - 6.0, c.y + 5.5),
                egui::pos2(c.x + 6.0, c.y + 5.5),
            ],
            Stroke::new(1.2_f32, fg.gamma_multiply(0.8)),
        );
        resp.on_hover_text("Clear Self-Test & Fault / Condition History")
    }

    /// Draws a crisp vector `[+]` icon button (for adding a manual condition history record).
    fn draw_plus_icon_button(ui: &mut egui::Ui, pal: &Palette, active: bool) -> egui::Response {
        let size = egui::vec2(26.0, 22.0);
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let bg = if active {
            pal.accent.gamma_multiply(0.22)
        } else if resp.hovered() {
            pal.card_bg
        } else {
            pal.card_alt_bg
        };
        let border_col = if active {
            pal.accent
        } else if resp.hovered() {
            pal.text_secondary
        } else {
            pal.border
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(4),
            bg,
            Stroke::new(1.0_f32, border_col),
            egui::StrokeKind::Inside,
        );
        let c = rect.center();
        let fg = if active || resp.hovered() {
            pal.accent
        } else {
            pal.text_primary
        };
        let arm = 4.5_f32;
        painter.line_segment(
            [egui::pos2(c.x - arm, c.y), egui::pos2(c.x + arm, c.y)],
            Stroke::new(1.8_f32, fg),
        );
        painter.line_segment(
            [egui::pos2(c.x, c.y - arm), egui::pos2(c.x, c.y + arm)],
            Stroke::new(1.8_f32, fg),
        );
        resp.on_hover_text("Add custom condition history note with timestamp")
    }

    /// Drains any pending background worker messages into `app.service_3458a`.
    pub fn poll_worker(app: &mut Cal5700App) {
        Self::ensure_history_loaded(app);
        let prev_len = app.service_3458a.history.len();
        while let Ok(msg) = app.service_3458a.rx.try_recv() {
            let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
            match msg {
                Service3458aWorkerMsg::Progress { frac, text } => {
                    app.service_3458a.op_progress = frac.clamp(0.0, 1.0);
                    app.service_3458a.op_status = text;
                }
                Service3458aWorkerMsg::FootprintDone { slot_id, footprint } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 1.0;
                    let ok = footprint.auxerr_raw == 0 && footprint.errors.is_empty();
                    let summary = if ok {
                        format!(
                            "{} REV {} | TEMP?={} | CALSTR='{}' | AUXERR=0 | ERRSTR=NO ERROR",
                            footprint.id_str,
                            footprint.rev_str,
                            footprint
                                .temp_c
                                .map(|t| format!("{t:.2}°C"))
                                .unwrap_or_else(|| "—".into()),
                            footprint.calstr
                        )
                    } else {
                        let errs = footprint
                            .errors
                            .iter()
                            .map(|(c, m)| {
                                pandora_instruments::hp3458a::annotate_hp3458a_error_with_cal_constant(
                                    &format!("{c}:{m}"),
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" | ");
                        format!(
                            "AUXERR={} ({}) | ERRSTR={}",
                            footprint.auxerr_raw,
                            footprint.auxerr_decoded.join("; "),
                            if errs.is_empty() { "NONE" } else { &errs }
                        )
                    };
                    app.service_3458a.op_status = format!("Footprint read: {summary}");
                    app.service_3458a.latest_footprint = Some(footprint);
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action: "Footprint".into(),
                        passed: ok,
                        summary,
                    });
                }
                Service3458aWorkerMsg::SelfTestDone {
                    slot_id,
                    auxerr_raw,
                    auxerr_decoded,
                    errors,
                } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 1.0;
                    let passed = auxerr_raw == 0 && errors.is_empty();
                    let summary = if passed {
                        "SELF-TEST PASSED (AUXERR=0, ERRSTR=0,\"NO ERROR\")".to_string()
                    } else {
                        let err_s = errors
                            .iter()
                            .map(|(c, m)| {
                                pandora_instruments::hp3458a::annotate_hp3458a_error_with_cal_constant(
                                    &format!("{c}:{m}"),
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" | ");
                        let aux_s = if auxerr_decoded.is_empty() {
                            format!("AUXERR={auxerr_raw}")
                        } else {
                            format!("AUXERR={auxerr_raw} [{}]", auxerr_decoded.join("; "))
                        };
                        format!("SELF-TEST FAULT: {aux_s} | {err_s}")
                    };
                    app.service_3458a.op_status = summary.clone();
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action: "Self-Test (TEST)".into(),
                        passed,
                        summary,
                    });
                }
                Service3458aWorkerMsg::CalRamBackupDone {
                    slot_id,
                    path,
                    summary,
                } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 1.0;
                    app.service_3458a.calram_last_backup_path = Some(path.clone());
                    let detail = match summary {
                        Ok(s) => format!(
                            "Saved 2048 B -> {} (40k={:.4} Ω, 7V={:.6} V, FNV64={})",
                            path.display(),
                            s.ref_40k_ohm,
                            s.ref_7v,
                            s.fnv64_hex
                        ),
                        Err(warn) => {
                            format!("Saved 2048 B -> {} (note: {warn})", path.display())
                        }
                    };
                    app.service_3458a.op_status = detail.clone();
                    app.service_3458a.calram_status_banner = Some((true, detail.clone()));
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action: "CalRAM Backup".into(),
                        passed: true,
                        summary: detail,
                    });
                }
                Service3458aWorkerMsg::CalRamTestWriteDone {
                    slot_id,
                    fw_major,
                    word,
                } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 1.0;
                    app.service_3458a.calram_test_write_passed = true;
                    let detail = format!(
                        "TEST WRITE PASSED (FW Rev {fw_major}, 0x60000 word {word:#06X} verified unchanged)"
                    );
                    app.service_3458a.op_status = detail.clone();
                    app.service_3458a.calram_status_banner = Some((true, detail.clone()));
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action: "CalRAM Test Write".into(),
                        passed: true,
                        summary: detail,
                    });
                }
                Service3458aWorkerMsg::CalRamWriteDone {
                    slot_id,
                    backup_path,
                } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 1.0;
                    let detail = format!(
                        "CalRAM 2048 B WRITE COMPLETE — readback of all 2048 bytes matched. Pre-write backup: {}",
                        backup_path.display()
                    );
                    app.service_3458a.op_status = detail.clone();
                    app.service_3458a.calram_status_banner = Some((true, detail.clone()));
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action: "CalRAM Write".into(),
                        passed: true,
                        summary: detail,
                    });
                }
                Service3458aWorkerMsg::CalRamVerifyDone { slot_id, diffs } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 1.0;
                    let passed = diffs.is_empty();
                    let detail = if passed {
                        "CALRAM VERIFIED — ALL 2048 BYTES MATCH EXACTLY.".to_string()
                    } else {
                        let first = diffs
                            .iter()
                            .take(4)
                            .map(|(off, exp, act)| {
                                format!("+{off:#05X}(exp={exp:02X},got={act:02X})")
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!(
                            "CALRAM VERIFY FAILED — {} byte mismatch(es): {first}",
                            diffs.len()
                        )
                    };
                    app.service_3458a.op_status = detail.clone();
                    app.service_3458a.calram_status_banner = Some((passed, detail.clone()));
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action: "CalRAM Verify".into(),
                        passed,
                        summary: detail,
                    });
                }
                Service3458aWorkerMsg::ActionMessage {
                    slot_id,
                    action,
                    ok,
                    message,
                } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 1.0;
                    app.service_3458a.op_status = message.clone();
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action,
                        passed: ok,
                        summary: message,
                    });
                }
                Service3458aWorkerMsg::Error {
                    slot_id,
                    action,
                    message,
                } => {
                    app.service_3458a.op_busy = false;
                    app.service_3458a.op_progress = 0.0;
                    app.service_3458a.op_status = format!("{action} failed: {message}");
                    if action.contains("CalRAM") {
                        app.service_3458a.calram_status_banner =
                            Some((false, format!("{action} failed: {message}")));
                    }
                    app.service_3458a.history.push(ServiceFaultRecord {
                        timestamp_utc: ts,
                        slot_id,
                        action,
                        passed: false,
                        summary: message,
                    });
                }
            }
        }
        if app.service_3458a.op_busy
            && app
                .service_3458a
                .worker_handle
                .as_ref()
                .is_some_and(|h| h.is_finished())
        {
            app.service_3458a.worker_handle = None;
            app.service_3458a.op_busy = false;
            app.service_3458a.op_progress = 0.0;
            app.service_3458a.op_status =
                "Service worker exited unexpectedly (controls unlocked)".to_string();
        }
        if app.service_3458a.history.len() != prev_len {
            Self::persist_history(app);
        }
    }

    fn show_slot_selector(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        id_salt: &str,
    ) -> Option<(String, String, EndpointConfig)> {
        if app.cal72_slots.is_empty() {
            ui.label("No 3458A meters configured in 'Meters & Schedule'.");
            return None;
        }
        if app.service_3458a.selected_slot_idx >= app.cal72_slots.len() {
            app.service_3458a.selected_slot_idx = 0;
        }
        let cur_idx = app.service_3458a.selected_slot_idx;
        let cur_lbl = format!(
            "{}  [{}]",
            app.cal72_slots[cur_idx].label,
            app.cal72_slots[cur_idx].ep_form.to_endpoint().bus_summary()
        );
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Target 3458A:").strong());
            let cb = crate::theme::combo_box(id_salt)
                .selected_text(&cur_lbl)
                .width(300.0)
                .show_ui(ui, |ui| {
                    for (i, s) in app.cal72_slots.iter().enumerate() {
                        ui.selectable_value(
                            &mut app.service_3458a.selected_slot_idx,
                            i,
                            format!("{}  [{}]", s.label, s.ep_form.to_endpoint().bus_summary()),
                        );
                    }
                });
            if let Some(next_i) = crate::panels::wheel_step_index(
                ui,
                cb.response.rect,
                app.service_3458a.selected_slot_idx,
                app.cal72_slots.len(),
            ) {
                app.service_3458a.selected_slot_idx = next_i;
            }
        });
        let s = &app.cal72_slots[app.service_3458a.selected_slot_idx];
        Some((s.slot_id.clone(), s.label.clone(), s.ep_form.to_endpoint()))
    }

    /// `Adjustment` workspace for `Pandora-3458A` (external artifact adjustment ported from 5700A app).
    pub fn show_adjustment(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Self::poll_worker(app);
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("HP 3458A External Artifact Adjustment")
                        .size(16.0)
                        .strong()
                        .color(pal.text_primary),
                );
                if app.config.adjustment_dry_run {
                    draw_pill(ui, "DRY-RUN", Color32::WHITE, pal.accent);
                } else if app.config.adjustments_unlocked {
                    draw_pill(ui, "UNLOCKED", Color32::WHITE, pal.hv_danger);
                } else {
                    draw_pill(ui, "LOCKED", Color32::from_rgb(20, 20, 20), pal.weak);
                }
            });
            ui.label(
                RichText::new(
                    "HP 3458A Calibration Manual (03458-90017) external standards adjustment: 4-wire low-thermal zero short (CAL 0, 430 s), 10 V DC external reference (CAL 10, 180 s), 10000 Ω 4W resistance external reference (OCOMP + DELAY + CAL 10000, 680 s), High-Frequency AC Service Calibration (SCAL p. 32), post-cal ACAL ALL (900 s+), and CALSTR stamp. Always back up CalRAM in 'Service' before adjusting.",
                )
                .size(12.2)
                .color(pal.text_muted),
            );
            ui.add_space(8.0);

            let selected = Self::show_slot_selector(app, ui, "cal72_adj_slot_sel");
            ui.add_space(8.0);

            // Password-locked adjustment authorization banner (same password as 5700A/Datron)
            let unlocked = app.config.adjustments_unlocked;
            let banner_bg = if unlocked {
                if pal.is_dark {
                    Color32::from_rgb(65, 22, 22)
                } else {
                    Color32::from_rgb(254, 226, 226)
                }
            } else {
                pal.card_alt_bg
            };
            Frame::NONE
                .fill(banner_bg)
                .stroke(Stroke::new(
                    1.2_f32,
                    if unlocked { pal.hv_danger } else { pal.weak },
                ))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        if unlocked {
                            draw_pill(ui, "ADJUSTMENTS UNLOCKED", Color32::WHITE, pal.hv_danger);
                            ui.label(
                                RichText::new("Non-volatile CAL write commands are armed.")
                                    .size(12.2)
                                    .color(pal.text_primary),
                            );
                            if ui.button("Lock Adjustments").clicked() {
                                app.config.adjustments_unlocked = false;
                                app.adj_password_input.clear();
                                app.adj_password_error = None;
                            }
                        } else {
                            ui.label(RichText::new("Adjustment Unlock Password:").strong());
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut app.adj_password_input)
                                    .hint_text("Enter unlock password")
                                    .desired_width(170.0),
                            );
                            let submit = ui.button("Unlock Adjustments").clicked()
                                || (resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                            if submit {
                                if app.adj_password_input == ADJUSTMENT_UNLOCK_PASSWORD {
                                    app.config.adjustments_unlocked = true;
                                    app.adj_password_input.clear();
                                    app.adj_password_error = None;
                                } else {
                                    app.adj_password_error =
                                        Some("Incorrect adjustment unlock password.".into());
                                }
                            }
                        }
                    });
                    if let Some(ref err) = app.adj_password_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(err).color(pal.bad).strong());
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(
                            &mut app.config.adjustment_dry_run,
                            RichText::new("Universal Dry-Run Mode (Zero Bus I/O & Zero CalRAM Writes)")
                                .size(12.4)
                                .strong(),
                        )
                        .on_hover_text(
                            "Preview the complete HP 3458A artifact adjustment command sequence in the Activity Log without opening a GPIB session, unlocking CalRAM, or sending any hardware commands.",
                        );
                        if app.config.adjustment_dry_run {
                            draw_pill(ui, "DRY-RUN ACTIVE", Color32::WHITE, pal.accent);
                        }
                    });
                });

            ui.add_space(10.0);

            // Artifact adjustment parameters
            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("Artifact Adjustment Steps & Standards")
                            .size(13.2)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut app.config.artifact_3458a.cal_zero_front,
                        "Front Terminals 4-Wire Low-Thermal Short (TERM FRONT; CAL 0)",
                    );
                    ui.checkbox(
                        &mut app.config.artifact_3458a.cal_zero_rear,
                        "Rear Terminals 4-Wire Low-Thermal Short (TERM REAR; CAL 0)",
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(
                            &mut app.config.artifact_3458a.cal_10v_enabled,
                            "10 V DC External Reference (CAL 10):",
                        );
                        ui.add_enabled(
                            app.config.artifact_3458a.cal_10v_enabled,
                            egui::DragValue::new(&mut app.config.artifact_3458a.exact_10v)
                                .speed(1e-6)
                                .range(crate::limits::ARTIFACT_10V_MIN..=crate::limits::ARTIFACT_10V_MAX)
                                .fixed_decimals(7)
                                .suffix(" V"),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(
                            &mut app.config.artifact_3458a.cal_10k_enabled,
                            "10000 Ω Resistance External Reference (CAL 10000):",
                        );
                        ui.add_enabled(
                            app.config.artifact_3458a.cal_10k_enabled,
                            egui::DragValue::new(&mut app.config.artifact_3458a.exact_10k_ohm)
                                .speed(1e-3)
                                .range(crate::limits::ARTIFACT_10K_OHM_MIN..=crate::limits::ARTIFACT_10K_OHM_MAX)
                                .fixed_decimals(4)
                                .suffix(" Ω"),
                        );
                    });
                    ui.indent("cal_10k_ocomp_delay_indent", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let en_10k = app.config.artifact_3458a.cal_10k_enabled;
                            let ocomp_on = app.config.artifact_3458a.cal_10k_ocomp_on;
                            let ocomp_lbl = if ocomp_on { "OCOMP ON" } else { "OCOMP OFF" };
                            let ocomp_btn = egui::Button::new(
                                RichText::new(ocomp_lbl).strong().color(if ocomp_on {
                                    Color32::WHITE
                                } else {
                                    pal.text_primary
                                }),
                            )
                            .fill(if ocomp_on { pal.accent } else { pal.card_bg });
                            if ui
                                .add_enabled(en_10k, ocomp_btn)
                                .on_hover_text(
                                    "Always transmitted before CAL 10000 to explicitly reset meter OCOMP state (Default: ON)",
                                )
                                .clicked()
                            {
                                app.config.artifact_3458a.cal_10k_ocomp_on = !ocomp_on;
                            }
                            ui.label("DELAY:");
                            ui.add_enabled(
                                en_10k,
                                egui::DragValue::new(
                                    &mut app.config.artifact_3458a.cal_10k_delay_secs,
                                )
                                .speed(0.05)
                                .range(0.0..=600.0)
                                .fixed_decimals(2)
                                .suffix(" s"),
                            )
                            .on_hover_text(
                                "Always transmitted as `DELAY <x.x>` immediately before `CAL 10000` (Default: 0.2 s)",
                            );
                            ui.label(
                                RichText::new(
                                    "(Always sent before CAL 10000: OCOMP -> DELAY -> CAL)",
                                )
                                .size(11.0)
                                .color(pal.text_muted),
                            );
                        });
                    });

                    ui.add_space(8.0);
                    // High-Frequency AC Service Calibration (`SCAL` — 03458-90017 Page 32)
                    // placed between 10000 Ohm External Reference and Run ACAL ALL.
                    Frame::NONE
                        .fill(pal.card_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(
                                        "AC High-Frequency Service Adjustment (SCAL — 03458-90017 p. 32)",
                                    )
                                    .size(12.5)
                                    .strong(),
                                );
                                if ui.button("Select All SCAL").clicked() {
                                    app.config.artifact_3458a.scal_freq_1e5_enabled = true;
                                    app.config.artifact_3458a.scal_10v_enabled = true;
                                    app.config.artifact_3458a.scal_1v_enabled = true;
                                    app.config.artifact_3458a.scal_100mv_enabled = true;
                                }
                                if ui.button("Clear SCAL").clicked() {
                                    app.config.artifact_3458a.scal_freq_1e5_enabled = false;
                                    app.config.artifact_3458a.scal_10v_enabled = false;
                                    app.config.artifact_3458a.scal_1v_enabled = false;
                                    app.config.artifact_3458a.scal_100mv_enabled = false;
                                }
                            });
                            ui.label(
                                RichText::new(
                                    "Requires characterized RF Synthesizer + 50 Ω load connected to Front HI/LO (Guard To LO). Operator confirmation gate pauses before each step.",
                                )
                                .size(11.0)
                                .color(pal.text_muted),
                            );
                            ui.add_space(4.0);
                            ui.checkbox(
                                &mut app.config.artifact_3458a.scal_freq_1e5_enabled,
                                "Line A — Frequency Adjustment: 3 V rms @ 100 kHz -> SCAL 1E5",
                            );
                            ui.checkbox(
                                &mut app.config.artifact_3458a.scal_10v_enabled,
                                "Lines B–D — 10 V Range Ref, Interpolator & Flatness: 3 V rms @ 100 kHz, 2 MHz, 8 MHz -> SCAL 10",
                            );
                            ui.checkbox(
                                &mut app.config.artifact_3458a.scal_1v_enabled,
                                "Lines E–F — 1 V Range Ref & Flatness: 1 V rms @ 100 kHz, 8 MHz -> SCAL 1",
                            );
                            ui.checkbox(
                                &mut app.config.artifact_3458a.scal_100mv_enabled,
                                "Lines G–H — 100 mV Range Ref & Flatness: 100 mV rms @ 100 kHz, 8 MHz -> SCAL .1",
                            );
                        });

                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut app.config.artifact_3458a.run_acal_all_after,
                        "Run ACAL ALL after external artifact steps (~12-15 min on hardware, 900 s+ timeout)",
                    );
                    ui.add_space(6.0);
                    let calstr_check = if app.config.artifact_3458a.calstr_stamp.trim().is_empty() {
                        None
                    } else {
                        Some(validate_3458a_calstr(
                            &app.config.artifact_3458a.calstr_stamp,
                        ))
                    };
                    let calstr_len = app
                        .config
                        .artifact_3458a
                        .calstr_stamp
                        .trim()
                        .chars()
                        .count();
                    let svc_busy = app.service_3458a.op_busy || app.cal72_polling_now;
                    egui::Grid::new("study_3458a_adj_grid")
                        .num_columns(2)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("3458A Security Code:");
                            ui.add(
                                egui::TextEdit::singleline(
                                    &mut app.config.artifact_3458a.security_code,
                                )
                                .hint_text("3458 (blank if unsecured)")
                                .desired_width(150.0),
                            );
                            ui.end_row();
                            ui.label("Custom CALSTR Stamp:");
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut app.config.artifact_3458a.calstr_stamp,
                                    )
                                    .hint_text("e.g. 2026-12-16 732B/742A (max 75 ASCII chars)")
                                    .desired_width(290.0),
                                );
                                let count_color = if calstr_len > HP3458A_CALSTR_MAX_LEN
                                    || matches!(calstr_check, Some(Err(_)))
                                {
                                    pal.bad
                                } else {
                                    pal.text_muted
                                };
                                ui.label(
                                    RichText::new(format!(
                                        "{calstr_len}/{HP3458A_CALSTR_MAX_LEN} chars"
                                    ))
                                    .size(11.2)
                                    .color(count_color),
                                );
                                let calstr_valid = matches!(calstr_check, Some(Ok(_)));
                                let can_prog_calstr = unlocked
                                    && !svc_busy
                                    && !app.phase_status.3
                                    && selected.is_some()
                                    && calstr_valid;
                                if ui
                                    .add_enabled(
                                        can_prog_calstr,
                                        egui::Button::new(
                                            RichText::new("Program CALSTR Stamp").strong(),
                                        ),
                                    )
                                    .on_hover_text(if !unlocked {
                                        "Unlock Adjustments above to program CALSTR into 3458A CalRAM"
                                    } else if !calstr_valid {
                                        "Enter a valid 1-75 character printable ASCII string (no quotes or ';')"
                                    } else {
                                        "Writes CALSTR to 3458A non-volatile CalRAM and verifies via CALSTR?"
                                    })
                                    .clicked()
                                {
                                    if let Some((sid, lbl, ep)) = selected.clone() {
                                        let stamp =
                                            app.config.artifact_3458a.calstr_stamp.clone();
                                        let sec =
                                            app.config.artifact_3458a.security_code.clone();
                                        Self::spawn_write_calstr(app, sid, lbl, ep, stamp, sec);
                                    }
                                }
                            });
                            ui.end_row();
                        });
                    if let Some(Err(ref err_msg)) = calstr_check {
                        ui.add_space(3.0);
                        ui.label(RichText::new(err_msg).size(11.5).color(pal.bad).strong());
                    }
                    if !app.service_3458a.op_status.is_empty()
                        && app.service_3458a.op_status.contains("CALSTR")
                    {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&app.service_3458a.op_status)
                                .size(11.8)
                                .color(pal.text_secondary),
                        );
                    }
                });

            ui.add_space(10.0);

            let running = app.phase_status.3;
            let dry_run = app.config.adjustment_dry_run;
            ui.horizontal_wrapped(|ui| {
                let can_start = (dry_run || unlocked) && !running && (dry_run || selected.is_some());
                let start_fill = if !can_start {
                    pal.border
                } else if dry_run {
                    pal.accent
                } else {
                    pal.hv_danger
                };
                let start_btn = egui::Button::new(
                    RichText::new(if dry_run {
                        "Run Dry-Run: 3458A Artifact Adjustment"
                    } else {
                        "Start 3458A Artifact Adjustment"
                    })
                    .strong()
                    .color(Color32::WHITE),
                )
                .fill(start_fill);
                if ui
                    .add_enabled(can_start, start_btn)
                    .on_hover_text(if dry_run {
                        "Runs a zero-bus-I/O Dry-Run preview of the selected HP 3458A artifact adjustment sequence (0 hardware commands, 0 CalRAM writes)"
                    } else if !unlocked {
                        "Enable Dry-Run Mode or enter the Adjustment Unlock Password above to enable execution"
                    } else {
                        "Executes the selected HP 3458A artifact adjustment sequence on the target meter"
                    })
                    .clicked()
                {
                    if let Some((_, _, ep)) = selected {
                        app.config.meter_endpoint = ep;
                    }
                    app.config.set_reference_dmm_enabled(true);
                    app.config.primary_dmm = pandora_core::PrimaryReferenceDmm::Hp3458A;
                    app.config.operation_mode = OperationMode::ArtifactAdjustment3458A;
                    app.config.io_timeout_secs = u64::from(app.cal72_io_timeout_secs.max(5));
                    if dry_run {
                        app.simulated_adjustment_steps =
                            pandora_core::protocol::simulate_adjustment_plan(&app.config);
                    }
                    let _ = app.channels.cmd_tx.send(EngineCommand::StartCampaign {
                        config: app.config.clone(),
                        phases: vec![CalibrationPhase::Meter3458AArtifactCal],
                    });
                }
                if ui
                    .add_enabled(
                        running,
                        egui::Button::new(RichText::new("Abort Adjustment").strong()),
                    )
                    .clicked()
                {
                    app.channels.trigger_emergency_standby();
                }
                ui.separator();
                ui.label(
                    RichText::new(format!("Status: {}", app.phase_status.1))
                        .size(12.2)
                        .color(pal.text_secondary),
                );
            });
            if running || app.phase_status.2 > 0.0 {
                ui.add_space(6.0);
                ui.add(
                    egui::ProgressBar::new(app.phase_status.2.clamp(0.0, 1.0))
                        .show_percentage()
                        .animate(running),
                );
            }
        });
    }

    /// `Service` workspace for `Pandora-3458A`:
    /// Self-Test, Fault/Condition History, Service Manual Diagnostics, and CalRAM Read & Write.
    pub fn show_service(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Self::poll_worker(app);

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("HP 3458A Service, Self-Test & CalRAM Tools")
                        .size(16.0)
                        .strong()
                        .color(pal.text_primary),
                );
                if app.service_3458a.op_busy {
                    draw_pill(ui, "RUNNING", Color32::WHITE, pal.accent);
                }
            });
            ui.label(
                RichText::new(
                    "Instrument footprint & condition diagnostics (AUXERR?, ERRSTR?, CALSTR?, CAL? 2,1 / 1,1 / 72), full built-in Self-Test (TEST), service-manual processes, and U132 (DS1220Y) 2048-byte CalRAM backup & password-protected restore.",
                )
                .size(12.2)
                .color(pal.text_muted),
            );
            ui.add_space(8.0);

            let selected = Self::show_slot_selector(app, ui, "cal72_svc_slot_sel");
            let busy = app.service_3458a.op_busy || app.cal72_polling_now;

            if busy || !app.service_3458a.op_status.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::ProgressBar::new(app.service_3458a.op_progress)
                            .desired_width(240.0)
                            .show_percentage()
                            .animate(busy),
                    );
                    if busy && ui.button("Abort").clicked() {
                        app.service_3458a.op_abort.store(true, Ordering::SeqCst);
                    }
                    ui.label(
                        RichText::new(&app.service_3458a.op_status)
                            .size(12.0)
                            .color(pal.text_secondary),
                    );
                });
            }

            ui.add_space(10.0);

            // 1. Self-Test & Service Manual Diagnostics Card
            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("Self-Test & Service Manual Diagnostics")
                            .size(13.5)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let enabled = !busy && selected.is_some();
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Button::new(RichText::new("Read Footprint & Condition").strong()),
                            )
                            .on_hover_text(
                                "Queries ID?, REV?, OPT?, TEMP?, CALSTR?, CALNUM?, AUXERR?, ERRSTR?, CAL? 2,1, CAL? 1,1, and CAL? 72",
                            )
                            .clicked()
                        {
                            if let Some((sid, lbl, ep)) = selected.clone() {
                                Self::spawn_footprint(app, sid, lbl, ep);
                            }
                        }
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Button::new(
                                    RichText::new("Run Full Self-Test (TEST)")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(pal.accent),
                            )
                            .on_hover_text(
                                "Executes HP 3458A internal ROM/RAM/digital/analog self-test (~80 s on hardware), then reads AUXERR? and drains ERRSTR?",
                            )
                            .clicked()
                        {
                            if let Some((sid, lbl, ep)) = selected.clone() {
                                Self::spawn_self_test(app, sid, lbl, ep);
                            }
                        }
                        if ui
                            .add_enabled(enabled, egui::Button::new("Drain ERRSTR? + AUXERR?"))
                            .clicked()
                        {
                            if let Some((sid, lbl, ep)) = selected.clone() {
                                Self::spawn_drain_faults(app, sid, lbl, ep);
                            }
                        }
                        if ui
                            .add_enabled(enabled, egui::Button::new("Set ACV Sync (A2 Diag)"))
                            .on_hover_text("Configures SETACV SYNC + ACV + NPLC 10 to verify A2 AC converter PCBA")
                            .clicked()
                        {
                            if let Some((sid, lbl, ep)) = selected.clone() {
                                Self::spawn_acv_sync(app, sid, lbl, ep);
                            }
                        }
                        if ui
                            .add_enabled(enabled, egui::Button::new("RESET + PRESET NORM"))
                            .clicked()
                        {
                            if let Some((sid, lbl, ep)) = selected.clone() {
                                Self::spawn_reset_preset(app, sid, lbl, ep);
                            }
                        }
                        if ui
                            .add_enabled(enabled, egui::Button::new("Dump All 253 CAL? (.dsv)"))
                            .clicked()
                        {
                            if let Some((sid, lbl, ep)) = selected.clone() {
                                Self::spawn_dump_253(app, sid, lbl, ep);
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let enabled = !busy && selected.is_some();
                        ui.label(RichText::new("Service ACAL:").size(12.0).color(pal.text_secondary));
                        for (lbl, kind) in [
                            ("ACAL DCV (~2.5m)", AcalKind::DcVolts),
                            ("ACAL OHMS (~10m)", AcalKind::Ohms),
                            ("ACAL AC (~2.5m)", AcalKind::Ac),
                            ("ACAL ALL (~14m)", AcalKind::All),
                        ] {
                            if ui.add_enabled(enabled, egui::Button::new(lbl)).clicked() {
                                if let Some((sid, slbl, ep)) = selected.clone() {
                                    Self::spawn_acal(app, sid, slbl, ep, kind);
                                }
                            }
                        }
                    });

                    if let Some(ref fp) = app.service_3458a.latest_footprint {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);
                        egui::Grid::new("svc_3458a_fp_grid")
                            .num_columns(4)
                            .spacing([14.0, 4.0])
                            .show(ui, |ui| {
                                ui.label(RichText::new("ID? / REV?").strong());
                                ui.monospace(format!("{} / REV {}", fp.id_str, fp.rev_str));
                                ui.label(RichText::new("OPT?").strong());
                                ui.monospace(&fp.opt_str);
                                ui.end_row();

                                ui.label(RichText::new("TEMP?").strong());
                                ui.monospace(
                                    fp.temp_c
                                        .map(|t| format!("{t:.2} °C"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                                ui.label(RichText::new("CALNUM? / Overloads").strong());
                                ui.monospace(format!(
                                    "{} / {}",
                                    fp.calnum
                                        .map(|n| n.to_string())
                                        .unwrap_or_else(|| "—".into()),
                                    fp.overloads_2941
                                        .map(|v| format!("{v:.0}"))
                                        .unwrap_or_else(|| "—".into())
                                ));
                                ui.end_row();

                                ui.label(RichText::new("CALSTR?").strong());
                                ui.monospace(if fp.calstr.is_empty() { "—" } else { &fp.calstr });
                                ui.label(RichText::new("AUXERR?").strong());
                                ui.monospace(if fp.auxerr_raw == 0 {
                                    "0 (CLEAN)".to_string()
                                } else {
                                    format!("{} ({})", fp.auxerr_raw, fp.auxerr_decoded.join("; "))
                                });
                                ui.end_row();

                                ui.label(RichText::new("CAL? 72 / 2,1 / 1,1").strong());
                                ui.monospace(format!(
                                    "{} | {} V | {} Ω",
                                    fp.cal_72
                                        .map(|v| format!("{v:.8}"))
                                        .unwrap_or_else(|| "—".into()),
                                    fp.cal_7v_ref
                                        .map(|v| format!("{v:.7}"))
                                        .unwrap_or_else(|| "—".into()),
                                    fp.cal_40k_ohm
                                        .map(|v| format!("{v:.4}"))
                                        .unwrap_or_else(|| "—".into()),
                                ));
                                ui.label(RichText::new("ERRSTR?").strong());
                                ui.monospace(if fp.errors.is_empty() {
                                    "0,\"NO ERROR\"".to_string()
                                } else {
                                    fp.errors
                                        .iter()
                                        .map(|(c, m)| format!("{c}:{m}"))
                                        .collect::<Vec<_>>()
                                        .join(" | ")
                                });
                                ui.end_row();
                            });
                    }
                });

            ui.add_space(10.0);

            // 2. CalRAM (U132 DS1220Y, 2048 B) Backup & Password-Protected Restore
            Self::show_calram_card(app, ui, pal, selected.as_ref(), busy);

            ui.add_space(10.0);

            // 3. Self-Test & Fault / Condition History Table
            Self::show_fault_history_card(app, ui, pal);
        });
    }

    fn show_calram_card(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        selected: Option<&(String, String, EndpointConfig)>,
        busy: bool,
    ) {
        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("HP 3458A Calibration RAM (U132 DS1220Y • 2048 Bytes)")
                            .size(13.5)
                            .strong(),
                    );
                    if app.service_3458a.calram_write_unlocked {
                        draw_pill(ui, "WRITE UNLOCKED", Color32::WHITE, pal.hv_danger);
                    } else {
                        draw_pill(
                            ui,
                            "READ-ONLY (WRITE LOCKED)",
                            Color32::from_rgb(20, 20, 20),
                            pal.weak,
                        );
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(
                            "CalRAM Read/Backup is always open. CalRAM Write uses the staged Settings-RAM + Level-7 NMI block procedure (checksums written last), inspired by Ian Johnston's WinGPIB:",
                        )
                        .size(11.8)
                        .color(pal.text_muted),
                    );
                    if ui
                        .link(
                            RichText::new("github.com/Ian-Johnston/WinGPIBproj")
                                .monospace()
                                .size(11.6),
                        )
                        .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(
                            "https://github.com/Ian-Johnston/WinGPIBproj",
                        ));
                    }
                });

                ui.add_space(8.0);
                // Read / Backup row (NO password required)
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !busy && selected.is_some(),
                            egui::Button::new(
                                RichText::new("Read / Backup CalRAM (.bin)")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.good),
                        )
                        .on_hover_text(
                            "Reads all 2048 bytes of U132 (0x60000..0x60FFE) via MREAD and saves a timestamped .bin backup (no password required)",
                        )
                        .clicked()
                    {
                        if let Some((sid, slbl, ep)) = selected.cloned() {
                            Self::spawn_calram_backup(app, sid, slbl, ep);
                        }
                    }
                    if let Some(ref p) = app.service_3458a.calram_last_backup_path {
                        ui.label(
                            RichText::new(format!("Last backup: {}", p.display()))
                                .monospace()
                                .size(11.5)
                                .color(pal.text_secondary),
                        );
                    }
                });

                if let Some((ok, ref txt)) = app.service_3458a.calram_status_banner {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(txt)
                            .size(12.0)
                            .strong()
                            .color(if ok { pal.good } else { pal.bad }),
                    );
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                // Password gate for CalRAM WRITE
                if !app.service_3458a.calram_write_unlocked {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("CalRAM Write Unlock Password:").strong());
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut app.service_3458a.calram_pw_input)
                                .hint_text("Enter unlock password")
                                .desired_width(170.0),
                        );
                        let submit = ui.button("Unlock CalRAM Write").clicked()
                            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if submit {
                            if app.service_3458a.calram_pw_input == ADJUSTMENT_UNLOCK_PASSWORD {
                                app.service_3458a.calram_write_unlocked = true;
                                app.service_3458a.calram_pw_input.clear();
                                app.service_3458a.calram_pw_error = None;
                            } else {
                                app.service_3458a.calram_pw_error =
                                    Some("Incorrect unlock password.".into());
                            }
                        }
                    });
                    if let Some(ref e) = app.service_3458a.calram_pw_error {
                        ui.label(RichText::new(e).color(pal.bad).strong());
                    }
                } else {
                    // Quick-pick existing .bin backups from cal72_logs/calram_backups/ (cached to avoid per-frame read_dir)
                    #[derive(Clone)]
                    struct CachedCalramBins {
                        dir: PathBuf,
                        bins: Vec<PathBuf>,
                    }
                    let backup_dir = pandora_transport::resolve_app_path(std::path::Path::new(
                        app.cal72_log_dir_text.trim(),
                    ))
                    .join("calram_backups");
                    let bins_cache_id = egui::Id::new("service_3458a_calram_bins_cache");
                    let cached_bins = ui
                        .ctx()
                        .data_mut(|d| d.get_temp::<CachedCalramBins>(bins_cache_id))
                        .filter(|c| c.dir == backup_dir);
                    let existing_bins: Vec<PathBuf> = if let Some(hit) = cached_bins {
                        hit.bins
                    } else {
                        let mut bins: Vec<PathBuf> = std::fs::read_dir(&backup_dir)
                            .ok()
                            .into_iter()
                            .flatten()
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| {
                                p.extension()
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| e.eq_ignore_ascii_case("bin"))
                            })
                            .collect();
                        bins.sort();
                        bins.reverse();
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(
                                bins_cache_id,
                                CachedCalramBins {
                                    dir: backup_dir.clone(),
                                    bins: bins.clone(),
                                },
                            );
                        });
                        bins
                    };

                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("1. CalRAM .bin Image Path:").strong());
                        ui.add(
                            egui::TextEdit::singleline(&mut app.service_3458a.calram_path_input)
                                .hint_text("Path to 2048-byte HP 3458A CalRAM .bin file")
                                .desired_width(310.0),
                        );
                        if ui.button("Refresh").clicked() {
                            ui.ctx()
                                .data_mut(|d| d.remove::<CachedCalramBins>(bins_cache_id));
                        }
                        if !existing_bins.is_empty() {
                            crate::theme::combo_box("calram_backup_picker")
                                .selected_text("Pick backup...")
                                .width(150.0)
                                .show_ui(ui, |ui| {
                                    for p in &existing_bins {
                                        let name = p
                                            .file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| p.display().to_string());
                                        if ui.selectable_label(false, name).clicked() {
                                            app.service_3458a.calram_path_input =
                                                p.display().to_string();
                                        }
                                    }
                                });
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("Load & Validate .bin"))
                            .clicked()
                        {
                            let raw = app.service_3458a.calram_path_input.trim();
                            if raw.is_empty() {
                                app.service_3458a.calram_status_banner =
                                    Some((false, "Enter or pick a 2048-byte .bin file path.".into()));
                            } else {
                                let path = PathBuf::from(raw);
                                match std::fs::read(&path) {
                                    Ok(bytes) => match validate_calram_image(&bytes) {
                                        Ok(sum) => {
                                            app.service_3458a.calram_loaded_path = Some(path);
                                            app.service_3458a.calram_loaded_bytes = Some(bytes);
                                            app.service_3458a.calram_loaded_summary = Some(sum);
                                            app.service_3458a.calram_test_write_passed = false;
                                            app.service_3458a.calram_status_banner = Some((
                                                true,
                                                "Valid 2048-byte CalRAM image loaded. Run Test Write next.".into(),
                                            ));
                                        }
                                        Err(e) => {
                                            app.service_3458a.calram_loaded_bytes = None;
                                            app.service_3458a.calram_loaded_summary = None;
                                            app.service_3458a.calram_status_banner =
                                                Some((false, e));
                                        }
                                    },
                                    Err(e) => {
                                        app.service_3458a.calram_status_banner =
                                            Some((false, format!("Failed to read file: {e}")));
                                    }
                                }
                            }
                        }
                        if ui.button("Lock CalRAM Write").clicked() {
                            app.service_3458a.calram_write_unlocked = false;
                            app.service_3458a.calram_confirm_checked = false;
                            app.service_3458a.calram_confirm_text.clear();
                        }
                    });

                    if let (Some(ref p), Some(ref sum)) = (
                        &app.service_3458a.calram_loaded_path,
                        &app.service_3458a.calram_loaded_summary,
                    ) {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Loaded: {}  |  40k Ref = {:.5} Ω  |  7V Ref = {:.7} V  |  CALSTR = '{}'  |  FNV64 = {}",
                                p.display(),
                                sum.ref_40k_ohm,
                                sum.ref_7v,
                                sum.calstr,
                                sum.fnv64_hex
                            ))
                            .monospace()
                            .size(11.6)
                            .color(pal.text_secondary),
                        );
                    }

                    let has_img = app.service_3458a.calram_loaded_bytes.is_some();
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                !busy && selected.is_some() && has_img,
                                egui::Button::new("2. Test Write (Safe Non-Destructive)"),
                            )
                            .on_hover_text(
                                "Reads 0x60000 word, writes the exact same word back via Level-7 NMI, and verifies ERRSTR? == NO ERROR",
                            )
                            .clicked()
                        {
                            if let Some((sid, slbl, ep)) = selected.cloned() {
                                Self::spawn_calram_test_write(app, sid, slbl, ep);
                            }
                        }
                        if ui
                            .add_enabled(
                                !busy && selected.is_some() && has_img,
                                egui::Button::new("4. Verify CalRAM (2048 B Readback)"),
                            )
                            .clicked()
                        {
                            if let (Some((sid, slbl, ep)), Some(bytes)) = (
                                selected.cloned(),
                                app.service_3458a.calram_loaded_bytes.clone(),
                            ) {
                                Self::spawn_calram_verify(app, sid, slbl, ep, bytes);
                            }
                        }
                    });

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(
                            &mut app.service_3458a.calram_confirm_checked,
                            format!("Confirm overwrite (type '{CALRAM_CONFIRM_PHRASE}'):"),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut app.service_3458a.calram_confirm_text)
                                .hint_text(CALRAM_CONFIRM_PHRASE)
                                .desired_width(175.0),
                        );
                        let write_armed = !busy
                            && selected.is_some()
                            && has_img
                            && app.service_3458a.calram_test_write_passed
                            && app.service_3458a.calram_confirm_checked
                            && app.service_3458a.calram_confirm_text.trim()
                                == CALRAM_CONFIRM_PHRASE;
                        let write_btn = egui::Button::new(
                            RichText::new("3. WRITE CALRAM (2048 B)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if write_armed {
                            pal.hv_danger
                        } else {
                            pal.border
                        });
                        if ui
                            .add_enabled(write_armed, write_btn)
                            .on_hover_text(
                                "Requires valid .bin image, passing Test Write, checkbox, and exact confirmation phrase",
                            )
                            .clicked()
                        {
                            if let (Some((sid, slbl, ep)), Some(bytes)) = (
                                selected.cloned(),
                                app.service_3458a.calram_loaded_bytes.clone(),
                            ) {
                                Self::spawn_calram_write(app, sid, slbl, ep, bytes);
                            }
                        }
                    });
                }
            });
    }

    fn show_fault_history_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Self::ensure_history_loaded(app);
        let active_slot_id = app
            .cal72_slots
            .get(app.service_3458a.selected_slot_idx)
            .map(|s| s.slot_id.clone())
            .unwrap_or_else(|| "slot1".to_string());

        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // Build merged rows first so Export includes both persisted history and monitor faults
                let mut merged_records: Vec<ServiceFaultRecord> = app.service_3458a.history.clone();
                if let Some(slot) = app.cal72_slots.get(app.service_3458a.selected_slot_idx) {
                    for s in &slot.samples {
                        if !s.err_codes.trim().is_empty() {
                            if let Some(cutoff) = app.service_3458a.hide_monitor_faults_before_utc {
                                if s.timestamp_utc <= cutoff {
                                    continue;
                                }
                            }
                            let rec = ServiceFaultRecord {
                                timestamp_utc: s
                                    .timestamp_utc
                                    .format("%Y-%m-%d %H:%M:%S UTC")
                                    .to_string(),
                                slot_id: slot.slot_id.clone(),
                                action: format!("Monitor {}", s.event_kind),
                                passed: false,
                                summary: s.err_codes.clone(),
                            };
                            if !merged_records.contains(&rec) {
                                merged_records.push(rec);
                            }
                        }
                    }
                }

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Self-Test & Fault / Condition History")
                            .size(13.5)
                            .strong()
                            .color(pal.table_chart_title),
                    );
                    ui.add_space(6.0);

                    // [+] Add manual condition history record
                    if Self::draw_plus_icon_button(ui, pal, app.service_3458a.add_note_open)
                        .clicked()
                    {
                        app.service_3458a.add_note_open = !app.service_3458a.add_note_open;
                        app.service_3458a.confirm_clear_history = false;
                        if app.service_3458a.add_note_open
                            && app.service_3458a.add_note_timestamp.trim().is_empty()
                        {
                            app.service_3458a.add_note_timestamp =
                                Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
                        }
                    }

                    // Eraser icon button to clear history
                    if Self::draw_eraser_icon_button(
                        ui,
                        pal,
                        app.service_3458a.confirm_clear_history,
                    )
                    .clicked()
                    {
                        app.service_3458a.confirm_clear_history =
                            !app.service_3458a.confirm_clear_history;
                        app.service_3458a.add_note_open = false;
                    }

                    if app.service_3458a.confirm_clear_history {
                        ui.label(
                            RichText::new("Clear all history?")
                                .size(11.8)
                                .strong()
                                .color(pal.bad),
                        );
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Confirm Clear").color(Color32::WHITE),
                                )
                                .fill(pal.bad),
                            )
                            .clicked()
                        {
                            app.service_3458a.history.clear();
                            app.service_3458a.hide_monitor_faults_before_utc = Some(Utc::now());
                            app.service_3458a.confirm_clear_history = false;
                            Self::persist_history(app);
                            app.service_3458a.history_status_banner = Some((
                                true,
                                "Cleared Self-Test & Fault / Condition History.".to_string(),
                            ));
                        }
                        if ui.button("Cancel").clicked() {
                            app.service_3458a.confirm_clear_history = false;
                        }
                    }

                    ui.separator();

                    // Export history JSON for sharing with another Pandora station
                    if ui
                        .button("Export...")
                        .on_hover_text(
                            "Export Self-Test & Fault / Condition History to a portable JSON report file",
                        )
                        .clicked()
                    {
                        let out_dir =
                            pandora_transport::resolve_app_path(&app.config.output_dir);
                        let def_name = format!(
                            "3458a_service_history_{}.json",
                            Utc::now().format("%Y%m%d_%H%M%S")
                        );
                        if let crate::file_dialog::DialogOutcome::Selected(path) =
                            crate::file_dialog::pick_save_dataset_json(Some(&out_dir), &def_name)
                        {
                            match save_service_history_file(&path, &merged_records) {
                                Ok(()) => {
                                    app.service_3458a.history_status_banner = Some((
                                        true,
                                        format!(
                                            "Exported {} history record(s) -> {}",
                                            merged_records.len(),
                                            path.display()
                                        ),
                                    ));
                                }
                                Err(e) => {
                                    app.service_3458a.history_status_banner = Some((false, e));
                                }
                            }
                        }
                    }

                    // Import history JSON from another Pandora station
                    if ui
                        .button("Import...")
                        .on_hover_text(
                            "Import and merge Self-Test & Fault / Condition History from another Pandora station",
                        )
                        .clicked()
                    {
                        let out_dir =
                            pandora_transport::resolve_app_path(&app.config.output_dir);
                        if let crate::file_dialog::DialogOutcome::Selected(path) =
                            crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                        {
                            match load_service_history_file(&path) {
                                Ok(incoming) => {
                                    let (added, skipped) = merge_service_history_records(
                                        &mut app.service_3458a.history,
                                        incoming,
                                    );
                                    Self::persist_history(app);
                                    app.service_3458a.history_status_banner = Some((
                                        true,
                                        format!(
                                            "Imported {added} new record(s) ({skipped} duplicate(s) skipped) <- {}",
                                            path.display()
                                        ),
                                    ));
                                }
                                Err(e) => {
                                    app.service_3458a.history_status_banner = Some((false, e));
                                }
                            }
                        }
                    }
                });

                // Inline manual condition note entry bar ([+])
                if app.service_3458a.add_note_open {
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(pal.card_bg)
                        .stroke(Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.55)))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("UTC Timestamp:").size(11.8).strong());
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut app.service_3458a.add_note_timestamp,
                                    )
                                    .desired_width(175.0)
                                    .hint_text("YYYY-MM-DD HH:MM:SS UTC"),
                                );
                                if ui.button("Now").clicked() {
                                    app.service_3458a.add_note_timestamp =
                                        Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
                                }
                                ui.separator();
                                ui.checkbox(
                                    &mut app.service_3458a.add_note_is_fault,
                                    "Mark as FAULT",
                                );
                            });
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Condition Note:").size(11.8).strong());
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut app.service_3458a.add_note_text,
                                    )
                                    .desired_width((ui.available_width() - 210.0).max(200.0))
                                    .hint_text(
                                        "Enter custom service / condition observation...",
                                    ),
                                );
                                let can_save = !app.service_3458a.add_note_text.trim().is_empty();
                                if ui
                                    .add_enabled(
                                        can_save,
                                        egui::Button::new(
                                            RichText::new("Save Entry").color(Color32::WHITE),
                                        )
                                        .fill(if can_save { pal.accent } else { pal.border }),
                                    )
                                    .clicked()
                                {
                                    let ts_clean =
                                        app.service_3458a.add_note_timestamp.trim().to_string();
                                    let timestamp_utc = if ts_clean.is_empty() {
                                        Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string()
                                    } else {
                                        ts_clean
                                    };
                                    let summary =
                                        app.service_3458a.add_note_text.trim().to_string();
                                    let passed = !app.service_3458a.add_note_is_fault;
                                    app.service_3458a.history.push(ServiceFaultRecord {
                                        timestamp_utc,
                                        slot_id: active_slot_id.clone(),
                                        action: "Condition Note".to_string(),
                                        passed,
                                        summary,
                                    });
                                    app.service_3458a
                                        .history
                                        .sort_by(|a, b| a.timestamp_utc.cmp(&b.timestamp_utc));
                                    Self::persist_history(app);
                                    app.service_3458a.add_note_text.clear();
                                    app.service_3458a.add_note_is_fault = false;
                                    app.service_3458a.add_note_open = false;
                                    app.service_3458a.history_status_banner = Some((
                                        true,
                                        "Saved custom condition history entry.".to_string(),
                                    ));
                                }
                                if ui.button("Cancel").clicked() {
                                    app.service_3458a.add_note_open = false;
                                }
                            });
                        });
                }

                if let Some((ok, ref msg)) = app.service_3458a.history_status_banner {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(msg)
                            .size(11.6)
                            .color(if ok { pal.good } else { pal.bad }),
                    );
                }

                ui.add_space(6.0);

                // Display newest first
                let rows: Vec<(String, String, bool, String)> = merged_records
                    .iter()
                    .rev()
                    .map(|r| {
                        (
                            r.timestamp_utc.clone(),
                            r.action.clone(),
                            r.passed,
                            r.summary.clone(),
                        )
                    })
                    .collect();

                if rows.is_empty() {
                    ui.label(
                        RichText::new("No self-test runs or hardware faults recorded yet.")
                            .size(12.0)
                            .color(pal.text_muted),
                    );
                } else {
                    crate::theme::show_bidirectional_table(
                        ui,
                        "svc_3458a_fault_hist_hscroll",
                        36.0,
                        80.0,
                        Some(220.0),
                        |ui, tbl_h| {
                            TableBuilder::new(ui)
                                .id_salt("svc_3458a_fault_hist_tbl")
                                .striped(true)
                                .resizable(true)
                                .min_scrolled_height(80.0)
                                .max_scroll_height(tbl_h)
                                .column(Column::initial(155.0))
                                .column(Column::initial(135.0))
                                .column(Column::initial(64.0))
                                .column(Column::remainder().at_least(180.0))
                                .header(22.0, |mut h| {
                                    for c in
                                        ["UTC Timestamp", "Action", "Result", "Details / Faults"]
                                    {
                                        h.col(|ui| {
                                            ui.label(RichText::new(c).strong().size(12.0));
                                        });
                                    }
                                })
                                .body(|body| {
                                    body.rows(20.0, rows.len(), |mut r| {
                                        let (ts, act, ok, det) = &rows[r.index()];
                                        r.col(|ui| {
                                            ui.monospace(ts);
                                        });
                                        r.col(|ui| {
                                            ui.monospace(act);
                                        });
                                        r.col(|ui| {
                                            ui.label(
                                                RichText::new(if *ok { "PASS" } else { "FAULT" })
                                                    .strong()
                                                    .color(if *ok { pal.good } else { pal.bad }),
                                            );
                                        });
                                        r.col(|ui| {
                                            ui.monospace(det);
                                        });
                                    });
                                });
                        },
                    );
                }
            });
    }

    fn start_worker_guard(
        app: &mut Cal5700App,
        initial_status: &str,
    ) -> (Sender<Service3458aWorkerMsg>, Arc<AtomicBool>, Duration) {
        app.service_3458a.op_busy = true;
        app.service_3458a.op_progress = 0.05;
        app.service_3458a.op_status = initial_status.to_string();
        app.service_3458a.op_abort.store(false, Ordering::SeqCst);
        (
            app.service_3458a.tx.clone(),
            app.service_3458a.op_abort.clone(),
            Duration::from_secs(u64::from(app.cal72_io_timeout_secs.max(10))),
        )
    }

    fn spawn_guarded(
        app: &mut Cal5700App,
        sid: String,
        action: &'static str,
        f: impl FnOnce() + Send + 'static,
    ) {
        let tx_guard = app.service_3458a.tx.clone();
        let h = std::thread::spawn(move || {
            struct ServiceWorkerPanicGuard {
                tx: Sender<Service3458aWorkerMsg>,
                slot_id: String,
                action: &'static str,
            }
            impl Drop for ServiceWorkerPanicGuard {
                fn drop(&mut self) {
                    if std::thread::panicking() {
                        let _ = self.tx.send(Service3458aWorkerMsg::Error {
                            slot_id: self.slot_id.clone(),
                            action: self.action.to_string(),
                            message: "Service worker panicked unexpectedly".to_string(),
                        });
                    }
                }
            }
            let _guard = ServiceWorkerPanicGuard {
                tx: tx_guard,
                slot_id: sid,
                action,
            };
            f();
        });
        app.service_3458a.worker_handle = Some(h);
    }

    fn spawn_footprint(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, _, tmo) = Self::start_worker_guard(app, "Reading 3458A footprint & condition...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::ReadOnly, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    match dmm.read_service_footprint() {
                        Ok(fp) => {
                            dmm.release_to_free_run();
                            let _ = tx.send(Service3458aWorkerMsg::FootprintDone {
                                slot_id: sid,
                                footprint: fp,
                            });
                        }
                        Err(e) => {
                            dmm.release_to_free_run();
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "Footprint".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "Footprint".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_self_test(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, abort, tmo) =
            Self::start_worker_guard(app, "Starting HP 3458A Self-Test (TEST)...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::VerificationOutput, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.run_self_test_cancellable(
                        || abort.load(Ordering::SeqCst),
                        |frac, txt| {
                            let _ = tx.send(Service3458aWorkerMsg::Progress {
                                frac,
                                text: txt.to_string(),
                            });
                        },
                    );
                    dmm.release_to_free_run();
                    match res {
                        Ok((aux, dec, errs)) => {
                            let _ = tx.send(Service3458aWorkerMsg::SelfTestDone {
                                slot_id: sid,
                                auxerr_raw: aux,
                                auxerr_decoded: dec.into_iter().map(str::to_string).collect(),
                                errors: errs,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "Self-Test (TEST)".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "Self-Test (TEST)".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_drain_faults(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, _, tmo) = Self::start_worker_guard(app, "Draining ERRSTR? & AUXERR?...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::ReadOnly, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let aux = dmm.query_auxerr().unwrap_or((0, Vec::new()));
                    let errs = dmm.drain_errors().unwrap_or_default();
                    dmm.release_to_free_run();
                    let ok = aux.0 == 0 && errs.is_empty();
                    let msg = if ok {
                        "AUXERR=0, ERRSTR=0,\"NO ERROR\"".to_string()
                    } else {
                        format!(
                            "AUXERR={} ({}) | ERRSTR={}",
                            aux.0,
                            aux.1.join("; "),
                            errs.iter()
                                .map(|(c, m)| {
                                    pandora_instruments::hp3458a::annotate_hp3458a_error_with_cal_constant(
                                        &format!("{c}:{m}"),
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(" | ")
                        )
                    };
                    let _ = tx.send(Service3458aWorkerMsg::ActionMessage {
                        slot_id: sid,
                        action: "Fault Queue Readout".into(),
                        ok,
                        message: msg,
                    });
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "Fault Queue Readout".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_write_calstr(
        app: &mut Cal5700App,
        sid: String,
        lbl: String,
        ep: EndpointConfig,
        stamp: String,
        security_code: String,
    ) {
        let (tx, _, tmo) = Self::start_worker_guard(app, "Programming CALSTR stamp...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(
                &tgt,
                ep,
                WriteGateMode::Meter3458AArtifactCalUnlocked,
                tmo,
            ) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let sec_opt =
                        (!security_code.trim().is_empty()).then_some(security_code.trim());
                    match dmm.write_calstr(&stamp, sec_opt) {
                        Ok(()) => {
                            let readback = dmm
                                .query_calstr_with_timeout(tmo)
                                .unwrap_or_else(|_| "(readback unavailable)".to_string());
                            dmm.release_to_free_run();
                            let _ = tx.send(Service3458aWorkerMsg::ActionMessage {
                                slot_id: sid,
                                action: "Program CALSTR".into(),
                                ok: true,
                                message: format!("CALSTR programmed & verified: '{readback}'"),
                            });
                        }
                        Err(e) => {
                            dmm.release_to_free_run();
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "Program CALSTR".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "Program CALSTR".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_acv_sync(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, _, tmo) = Self::start_worker_guard(app, "Configuring SETACV SYNC...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::VerificationOutput, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.set_acv_sync_diagnostic();
                    let errs = dmm.drain_errors().unwrap_or_default();
                    dmm.release_to_free_run();
                    match res {
                        Ok(()) => {
                            let _ = tx.send(Service3458aWorkerMsg::ActionMessage {
                                slot_id: sid,
                                action: "SETACV SYNC".into(),
                                ok: errs.is_empty(),
                                message: if errs.is_empty() {
                                    "Configured SETACV SYNC + ACV AUTO + NPLC 10 (A2 diagnostic mode)."
                                        .into()
                                } else {
                                    format!("SETACV SYNC completed with errors: {errs:?}")
                                },
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "SETACV SYNC".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "SETACV SYNC".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_reset_preset(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, _, tmo) = Self::start_worker_guard(app, "Sending RESET + PRESET NORM...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::VerificationOutput, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.initialize_for_metrology(10.0);
                    dmm.release_to_free_run();
                    match res {
                        Ok(()) => {
                            let _ = tx.send(Service3458aWorkerMsg::ActionMessage {
                                slot_id: sid,
                                action: "RESET + PRESET".into(),
                                ok: true,
                                message: "RESET + PRESET NORM completed cleanly.".into(),
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "RESET + PRESET".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "RESET + PRESET".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_acal(
        app: &mut Cal5700App,
        sid: String,
        lbl: String,
        ep: EndpointConfig,
        kind: AcalKind,
    ) {
        let label = format!("ACAL {kind:?}");
        let (tx, _, tmo) = Self::start_worker_guard(app, &format!("Running {label}..."));
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::VerificationOutput, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.run_acal(kind);
                    let errs = dmm.drain_errors().unwrap_or_default();
                    dmm.release_to_free_run();
                    match res {
                        Ok(t_c) => {
                            let _ = tx.send(Service3458aWorkerMsg::ActionMessage {
                                slot_id: sid,
                                action: label.clone(),
                                ok: errs.is_empty(),
                                message: if errs.is_empty() {
                                    format!("{label} completed cleanly at TEMP? = {t_c:.2} °C (NO ERROR).")
                                } else {
                                    format!("{label} completed at {t_c:.2} °C with errors: {errs:?}")
                                },
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: label,
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: label,
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_dump_253(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, abort, tmo) =
            Self::start_worker_guard(app, "Dumping all 253 CAL? constants to .dsv...");
        let hub = app.transport_hub.clone();
        let dir = pandora_transport::resolve_app_path(std::path::Path::new(
            app.cal72_log_dir_text.trim(),
        ));
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::ReadOnly, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let (id_str, rev) = dmm
                        .identify_with_timeout(tmo)
                        .unwrap_or_else(|_| ("HP3458A".into(), "?".into()));
                    let temp = dmm.query_temp_c().ok();
                    let res = dmm.dump_and_save_all_cal_constants_dsv(
                        &dir,
                        &lbl,
                        &id_str,
                        &rev,
                        temp,
                        || abort.load(Ordering::SeqCst),
                    );
                    dmm.release_to_free_run();
                    match res {
                        Ok((p, map)) => {
                            let _ = tx.send(Service3458aWorkerMsg::ActionMessage {
                                slot_id: sid,
                                action: "Dump 253 CAL?".into(),
                                ok: true,
                                message: format!(
                                    "Saved {} constants -> {}",
                                    map.len(),
                                    p.display()
                                ),
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "Dump 253 CAL?".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "Dump 253 CAL?".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_calram_backup(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, _, tmo) =
            Self::start_worker_guard(app, "Reading 2048-byte U132 CalRAM (MREAD)...");
        let hub = app.transport_hub.clone();
        let backup_dir = pandora_transport::resolve_app_path(std::path::Path::new(
            app.cal72_log_dir_text.trim(),
        ))
        .join("calram_backups");
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::ReadOnly, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.dump_cal_nvram_u132(|done, total| {
                        if done % 32 == 0 || done == total {
                            let _ = tx.send(Service3458aWorkerMsg::Progress {
                                frac: done as f32 / total as f32,
                                text: format!(
                                    "Reading U132 CalRAM via MREAD ({done}/{total} B)..."
                                ),
                            });
                        }
                    });
                    dmm.release_to_free_run();
                    match res {
                        Ok(bytes) => {
                            let _ = std::fs::create_dir_all(&backup_dir);
                            let stem = pandora_instruments::hp3458a::sanitize_slot_dsv_stem(&lbl);
                            let ts = Utc::now().format("%Y%m%d_%H%M%S");
                            let path = backup_dir.join(format!("{stem}_calram_u132_{ts}.bin"));
                            match std::fs::write(&path, &bytes) {
                                Ok(()) => {
                                    let summary = validate_calram_image(&bytes);
                                    let _ = tx.send(Service3458aWorkerMsg::CalRamBackupDone {
                                        slot_id: sid,
                                        path,
                                        summary,
                                    });
                                }
                                Err(e) => {
                                    let _ = tx.send(Service3458aWorkerMsg::Error {
                                        slot_id: sid,
                                        action: "CalRAM Backup".into(),
                                        message: format!("Disk write error: {e}"),
                                    });
                                }
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "CalRAM Backup".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "CalRAM Backup".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_calram_test_write(app: &mut Cal5700App, sid: String, lbl: String, ep: EndpointConfig) {
        let (tx, _, tmo) =
            Self::start_worker_guard(app, "Running safe non-destructive CalRAM Test Write...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(
                &tgt,
                ep,
                WriteGateMode::Meter3458ACalRamWriteUnlocked,
                tmo,
            ) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.test_write_calram_u132();
                    dmm.release_to_free_run();
                    match res {
                        Ok((fw_major, word)) => {
                            let _ = tx.send(Service3458aWorkerMsg::CalRamTestWriteDone {
                                slot_id: sid,
                                fw_major,
                                word,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "CalRAM Test Write".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "CalRAM Test Write".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_calram_write(
        app: &mut Cal5700App,
        sid: String,
        lbl: String,
        ep: EndpointConfig,
        bytes: Vec<u8>,
    ) {
        let (tx, abort, tmo) =
            Self::start_worker_guard(app, "Starting 4-phase staged CalRAM Write...");
        let backup_dir = pandora_transport::resolve_app_path(std::path::Path::new(
            app.cal72_log_dir_text.trim(),
        ))
        .join("calram_backups");
        let stem = pandora_instruments::hp3458a::sanitize_slot_dsv_stem(&lbl);
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(
                &tgt,
                ep,
                WriteGateMode::Meter3458ACalRamWriteUnlocked,
                tmo,
            ) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.write_calram_u132_with_backup(
                        &bytes,
                        &backup_dir,
                        &stem,
                        || abort.load(Ordering::SeqCst),
                        |frac, txt| {
                            let _ = tx.send(Service3458aWorkerMsg::Progress {
                                frac,
                                text: txt.to_string(),
                            });
                        },
                    );
                    dmm.release_to_free_run();
                    match res {
                        Ok(backup_path) => {
                            let _ = tx.send(Service3458aWorkerMsg::CalRamWriteDone {
                                slot_id: sid,
                                backup_path,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "CalRAM Write".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "CalRAM Write".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }

    fn spawn_calram_verify(
        app: &mut Cal5700App,
        sid: String,
        lbl: String,
        ep: EndpointConfig,
        bytes: Vec<u8>,
    ) {
        let (tx, abort, tmo) =
            Self::start_worker_guard(app, "Verifying 2048-byte U132 CalRAM readback...");
        let hub = app.transport_hub.clone();
        Self::spawn_guarded(app, sid.clone(), "Service", move || {
            let lock = hub.bus_lock_for(&ep);
            let _g = lock.lock();
            let tgt = ep.format_bus_target(&lbl, true);
            match hub.open_session_with_timeout(&tgt, ep, WriteGateMode::ReadOnly, tmo) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                    let res = dmm.verify_calram_u132_cancellable(
                        &bytes,
                        || abort.load(Ordering::SeqCst),
                        |frac, txt| {
                            let _ = tx.send(Service3458aWorkerMsg::Progress {
                                frac,
                                text: txt.to_string(),
                            });
                        },
                    );
                    dmm.release_to_free_run();
                    match res {
                        Ok(diffs) => {
                            let _ = tx.send(Service3458aWorkerMsg::CalRamVerifyDone {
                                slot_id: sid,
                                diffs,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(Service3458aWorkerMsg::Error {
                                slot_id: sid,
                                action: "CalRAM Verify".into(),
                                message: e.to_string(),
                            });
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Service3458aWorkerMsg::Error {
                        slot_id: sid,
                        action: "CalRAM Verify".into(),
                        message: e.to_string(),
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_condition_history_roundtrip_and_dedup_merge() {
        let dir =
            std::env::temp_dir().join(format!("pandora_svc_hist_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("3458a_service_condition_history.json");

        let rec1 = ServiceFaultRecord {
            timestamp_utc: "2026-12-20 14:30:00 UTC".to_string(),
            slot_id: "slot1".to_string(),
            action: "Condition Note".to_string(),
            passed: true,
            summary: "Replaced U132 DS1220Y backup RAM".to_string(),
        };
        let rec2 = ServiceFaultRecord {
            timestamp_utc: "2026-12-21 09:00:00 UTC".to_string(),
            slot_id: "slot1".to_string(),
            action: "Self-Test (TEST)".to_string(),
            passed: true,
            summary: "SELF-TEST PASSED (AUXERR=0, ERRSTR=0,\"NO ERROR\")".to_string(),
        };

        save_service_history_file(&file, &[rec1.clone(), rec2.clone()]).unwrap();
        let loaded = load_service_history_file(&file).unwrap();
        assert_eq!(loaded, vec![rec1.clone(), rec2.clone()]);

        // Merging the same records again skips all duplicates; a new manual record is inserted sorted.
        let mut target = vec![rec2.clone()];
        let rec0 = ServiceFaultRecord {
            timestamp_utc: "2026-12-19 08:15:00 UTC".to_string(),
            slot_id: "slot1".to_string(),
            action: "Condition Note".to_string(),
            passed: false,
            summary: "Observed fan rattle before bearing service".to_string(),
        };
        let (added, skipped) = merge_service_history_records(
            &mut target,
            vec![rec1.clone(), rec2.clone(), rec0.clone()],
        );
        assert_eq!(added, 2);
        assert_eq!(skipped, 1);
        assert_eq!(target, vec![rec0, rec1, rec2]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
