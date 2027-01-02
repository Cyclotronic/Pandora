//! Workspace 4: Calibration Data Vault — SHA-256 EEPROM Backups & Constant Diffs.

use crate::app::Cal5700App;
use crate::theme::{card_frame, draw_pill, Palette};
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use pandora_core::{ConstantCategory, EngineCommand};
use std::path::PathBuf;

pub struct VaultPanel;

fn human_category_name(cat: ConstantCategory) -> &'static str {
    match cat {
        ConstantCategory::RangeTweakTw => "Range Constant (TW)",
        ConstantCategory::ExternalArtifactRef => "Artifact Ref (10V/10k/1)",
        ConstantCategory::Mainframe => "Mainframe Internal",
        ConstantCategory::Wideband => "Wideband Option",
        ConstantCategory::Boost5725A => "5725A Amplifier",
    }
}

impl VaultPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let is_datron = app.is_datron_active();
        ui.heading(RichText::new("Calibration Constants & Backups").color(pal.table_chart_title));
        let active_dmm_lbl = app.config.primary_dmm.short_label();
        ui.label(
            RichText::new(if is_datron {
                format!(
                    "Capture SHA-256 verified Datron X0..X8 calibration store archives, {active_dmm_lbl} snapshots, run built-in Self-Tests, and compare archived snapshots."
                )
            } else {
                format!(
                    "Capture SHA-256 verified calibration constant archives, run {active_dmm_lbl} & calibrator Self-Tests, and compare active vs previous EEPROM banks."
                )
            })
            .color(pal.text_secondary),
        );
        ui.add_space(12.0);

        // Top Row: 3 Action Cards
        ui.columns(3, |cols| {
            // Card 1: Calibrator Backup (& Fluke FORMAT RNG)
            card_frame(pal).show(&mut cols[0], |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(172.0);
                ui.label(
                    RichText::new(if is_datron {
                        "Datron 4708 / 4808 Store (X0..X8)"
                    } else {
                        "Fluke 5700 / 5720A EEPROM"
                    })
                    .size(15.5)
                    .strong(),
                );
                ui.label(
                    RichText::new(if is_datron {
                        "Reads X0..X8 calibration store records across installed functions and ranges into a SHA-256 signed JSON archive."
                    } else {
                        "Reads all 435 constants (CAL, PREVIOUS, DEFAULT) + dates & cal temps into a signed JSON archive."
                    })
                    .size(12.5)
                    .color(pal.text_muted),
                );
                ui.add_space(10.0);

                let bkp_btn = egui::Button::new(
                    RichText::new(if is_datron {
                        "Backup 4708/4808 Now"
                    } else {
                        "Backup 5700/5720A Now"
                    })
                    .strong()
                    .color(Color32::WHITE),
                )
                .fill(pal.accent)
                .min_size(egui::vec2(ui.available_width(), crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add(bkp_btn).clicked() {
                    app.sync_config_from_forms();
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::CaptureCalibratorBackup {
                            config: app.config.clone(),
                        });
                }

                ui.add_space(6.0);
                let cal_tst_btn = egui::Button::new(
                    RichText::new(if is_datron {
                        "Run Datron Remote Self-Test / Diagnostics"
                    } else {
                        "Run Calibrator Self-Test (*TST?)"
                    })
                    .strong(),
                )
                .min_size(egui::vec2(ui.available_width(), crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add(cal_tst_btn)
                    .on_hover_text(if is_datron {
                        "Runs O0= Standby, V3=/V2=/STB check, and X0..X8 store verification (Note: Datron front-panel Stage 1 TEST is hardware-inhibited while REM is asserted)"
                    } else {
                        "Executes built-in calibrator self-test (*TST?) and checks fault queue"
                    })
                    .clicked()
                {
                    app.sync_config_from_forms();
                    let _ = app.channels.cmd_tx.send(EngineCommand::RunSelfTest {
                        config: app.config.clone(),
                    });
                }

                if !is_datron {
                    ui.add_space(6.0);
                    if !app.confirm_reset_tw_armed {
                        if ui
                            .button(
                                RichText::new("Reset TW1..TW60 Range Constants (FORMAT RNG)")
                                    .size(12.5)
                                    .color(pal.weak),
                            )
                            .clicked()
                        {
                            app.confirm_reset_tw_armed = true;
                        }
                    } else {
                        ui.horizontal(|ui| {
                            let c_btn = egui::Button::new(
                                RichText::new("Confirm FORMAT RNG")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.hv_danger);
                            if ui.add(c_btn).clicked() {
                                app.confirm_reset_tw_armed = false;
                                app.sync_config_from_forms();
                                let _ = app
                                    .channels
                                    .cmd_tx
                                    .send(EngineCommand::ResetRangeConstants {
                                        config: app.config.clone(),
                                    });
                            }
                            if ui.button("Cancel").clicked() {
                                app.confirm_reset_tw_armed = false;
                            }
                        });
                    }
                }

                if let Some(ref p) = app.last_cal_backup_path {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Saved: {}", p.display()))
                            .size(12.0)
                            .color(pal.good),
                    );
                }
            });

            // Card 2: Active Reference DMM Backup & Self-Test
            card_frame(pal).show(&mut cols[1], |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(172.0);
                let dmm_kind = app.config.primary_dmm;
                let (title, desc, chk_label, btn_label) = match dmm_kind {
                    pandora_core::PrimaryReferenceDmm::Hp3458A => (
                        "HP 3458A Reference DMM",
                        "Archives all CAL? calibration constants and optionally dumps the 2 KB U132 cal NVRAM (MREAD).",
                        "Include 2 KB U132 NVRAM Binary Dump",
                        "Backup HP 3458A Now",
                    ),
                    pandora_core::PrimaryReferenceDmm::Keithley2002 => (
                        "Keithley 2002 Reference DMM",
                        "Queries :CAL:PROT:SWIT?/:DATE?/:NDUE?/:COUN?, archives :CAL:PROT:DATA? constants, and optionally runs *TST? self-test.",
                        "Run Keithley 2002 *TST? Self-Test",
                        "Backup Keithley 2002 Now",
                    ),
                    pandora_core::PrimaryReferenceDmm::Keithley2001 => (
                        "Keithley 2001 Reference DMM",
                        "Queries :CAL:PROT:SWIT?/:DATE?/:NDUE?/:COUN?, archives :CAL:PROT:DATA? constants, and optionally runs *TST? self-test.",
                        "Run Keithley 2001 *TST? Self-Test",
                        "Backup Keithley 2001 Now",
                    ),
                    other => (
                        other.label(),
                        "Captures Reference DMM identity, firmware, and optional built-in self-test snapshot to the backup vault.",
                        "Run Built-In Self-Test before Snapshot",
                        "Backup Reference DMM Now",
                    ),
                };
                ui.label(RichText::new(title).size(15.5).strong());
                ui.label(RichText::new(desc).size(12.5).color(pal.text_muted));
                ui.add_space(8.0);
                ui.checkbox(&mut app.include_u132_nvram, chk_label);
                ui.add_space(6.0);

                let dmm_btn = egui::Button::new(RichText::new(btn_label).strong())
                    .min_size(egui::vec2(ui.available_width(), crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add(dmm_btn).clicked() {
                    app.sync_config_from_forms();
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::CaptureMeter3458ABackup {
                            config: app.config.clone(),
                            include_u132_nvram: app.include_u132_nvram,
                        });
                }

                ui.add_space(6.0);
                let supports_cnftst = matches!(
                    dmm_kind,
                    pandora_core::PrimaryReferenceDmm::Datron1281
                        | pandora_core::PrimaryReferenceDmm::Datron1271
                        | pandora_core::PrimaryReferenceDmm::Fluke8508a
                );
                if supports_cnftst {
                    let cnf_btn = egui::Button::new(
                        RichText::new(format!(
                            "Run {} Fast Confidence Test (CNFTST?, ~1 min)",
                            dmm_kind.short_label()
                        ))
                        .strong()
                        .color(Color32::WHITE),
                    )
                    .fill(pal.good)
                    .min_size(egui::vec2(ui.available_width(), crate::theme::UNIFORM_CONTROL_HEIGHT));
                    if ui
                        .add_enabled(app.config.has_reference_dmm(), cnf_btn)
                        .on_hover_text(
                            "Runs rapid confidence check (CNFTST?, ~1 min) with MAV polling and drains EXQ? + DDQ? error queues.",
                        )
                        .clicked()
                    {
                        app.sync_config_from_forms();
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::RunDmmConfidenceTest {
                                config: app.config.clone(),
                            });
                    }
                    ui.add_space(4.0);
                }

                let dmm_tst_label = match dmm_kind {
                    pandora_core::PrimaryReferenceDmm::Hp3458A => {
                        "Run HP 3458A Self-Test (TEST)".to_string()
                    }
                    pandora_core::PrimaryReferenceDmm::Datron1281
                    | pandora_core::PrimaryReferenceDmm::Datron1271 => format!(
                        "Run {} Full Self-Test (*TST?, up to 15 min)",
                        dmm_kind.short_label()
                    ),
                    pandora_core::PrimaryReferenceDmm::Fluke8508a => {
                        "Run Fluke 8508A Full Self-Test (*TST?, up to 10 min)".to_string()
                    }
                    other => format!("Run {} Self-Test (*TST?)", other.short_label()),
                };
                let dmm_tst_btn = egui::Button::new(
                    RichText::new(dmm_tst_label)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(if supports_cnftst { pal.accent } else { pal.good })
                .min_size(egui::vec2(ui.available_width(), crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(app.config.has_reference_dmm(), dmm_tst_btn)
                    .on_hover_text(
                        "Runs the active Reference DMM's full built-in self-test (TEST on HP 3458A; MAV-polled *TST? + EXQ?/DDQ? on Datron 1281/1271/4950 & Fluke 8508A; *TST? on SCPI meters)",
                    )
                    .clicked()
                {
                    app.sync_config_from_forms();
                    let _ = app.channels.cmd_tx.send(EngineCommand::RunDmmSelfTest {
                        config: app.config.clone(),
                    });
                }

                if let Some((ref lbl, passed, ref summary)) = app.last_dmm_self_test {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(
                            ui,
                            if passed {
                                "SELF-TEST PASS"
                            } else {
                                "SELF-TEST FAIL"
                            },
                            Color32::WHITE,
                            if passed { pal.good } else { pal.hv_danger },
                        );
                        ui.label(
                            RichText::new(format!("{lbl}: {summary}"))
                                .size(11.5)
                                .color(if passed { pal.good } else { pal.hv_danger }),
                        );
                    });
                }

                if !app.dmm_self_test_history.is_empty() {
                    ui.add_space(4.0);
                    egui::CollapsingHeader::new(
                        RichText::new(format!(
                            "Self-Test & Error Drain History ({})",
                            app.dmm_self_test_history.len()
                        ))
                        .size(12.0)
                        .strong(),
                    )
                    .id_salt("vault_dmm_self_test_hist")
                    .default_open(true)
                    .show(ui, |ui| {
                        for (ts, lbl, passed, summary) in app.dmm_self_test_history.iter().take(10)
                        {
                            ui.label(
                                RichText::new(format!(
                                    "[{}] {} ({}) — {}",
                                    ts.format("%H:%M:%S"),
                                    lbl,
                                    if *passed { "PASS" } else { "FAIL" },
                                    summary
                                ))
                                .monospace()
                                .size(11.0)
                                .color(if *passed { pal.good } else { pal.hv_danger }),
                            );
                        }
                    });
                }

                if dmm_kind == pandora_core::PrimaryReferenceDmm::Datron1281 {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Datron 1281 Standalone Selfcal & SELFCORR")
                            .size(13.0)
                            .strong(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        let sc_btn = egui::Button::new(
                            RichText::new("Run Selfcal (*CAL?)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.accent);
                        if ui
                            .add_enabled(app.config.has_reference_dmm(), sc_btn)
                            .on_hover_text(
                                "Runs ENBCAL SELF -> *CAL? -> EXITCAL -> SELFCORR ON (requires rear-panel CAL ENABLE = ENABLE; no full adjustment password required)",
                            )
                            .clicked()
                        {
                            app.sync_config_from_forms();
                            let pass = app.config.artifact_datron1281.passnumber.clone();
                            let _ = app.channels.cmd_tx.send(
                                EngineCommand::RunDatron1281StandaloneSelfcal {
                                    config: Box::new(app.config.clone()),
                                    passnumber: pass,
                                    clear_selfcal_memory: false,
                                    run_source_cal: false,
                                    enable_selfcorr_after: true,
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                app.config.has_reference_dmm(),
                                egui::Button::new("SELFCORR ON"),
                            )
                            .clicked()
                        {
                            app.sync_config_from_forms();
                            let _ =
                                app.channels
                                    .cmd_tx
                                    .send(EngineCommand::SetDatron1281Selfcorr {
                                        config: Box::new(app.config.clone()),
                                        enable: true,
                                    });
                        }
                        if ui
                            .add_enabled(
                                app.config.has_reference_dmm(),
                                egui::Button::new("SELFCORR OFF"),
                            )
                            .clicked()
                        {
                            app.sync_config_from_forms();
                            let _ =
                                app.channels
                                    .cmd_tx
                                    .send(EngineCommand::SetDatron1281Selfcorr {
                                        config: Box::new(app.config.clone()),
                                        enable: false,
                                    });
                        }
                    });
                    if let Some((passed, ref msg)) = app.last_d1281_selfcal_status {
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(msg)
                                .size(11.5)
                                .color(if passed { pal.good } else { pal.hv_danger }),
                        );
                    }
                }

                if let Some(ref p) = app.last_meter_backup_path {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Saved: {}", p.display()))
                            .size(12.0)
                            .color(pal.good),
                    );
                }
            });

            // Card 3: Compare Backup Archives
            card_frame(pal).show(&mut cols[2], |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(172.0);
                ui.label(RichText::new("Compare Backup Archives").size(15.5).strong());
                ui.add(
                    egui::TextEdit::singleline(&mut app.restore_path)
                        .hint_text("Archive path (.cal5700.json)")
                        .desired_width(ui.available_width()),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.diff_right_path)
                        .hint_text("Compare against (blank = PREVIOUS Bank)")
                        .desired_width(ui.available_width()),
                );

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !app.restore_path.trim().is_empty(),
                            egui::Button::new("Compare Archive"),
                        )
                        .clicked()
                    {
                        let right = (!app.diff_right_path.trim().is_empty())
                            .then(|| PathBuf::from(app.diff_right_path.trim()));
                        let _ = app.channels.cmd_tx.send(EngineCommand::DiffBackups {
                            left_path: PathBuf::from(app.restore_path.trim()),
                            right_path: right,
                        });
                    }
                });
            });
        });

        ui.add_space(12.0);

        // Bottom Full-Width Card: Constant Diff Table
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Constant Comparison Matrix").size(16.0).strong());
                crate::theme::combo_box("vault_cat_flt")
                    .selected_text(match app.vault_cat_filter {
                        1 => "Filter: Range Constants (TW1..TW60)",
                        2 => "Filter: Artifact Refs (A6FJ..L)",
                        3 => "Filter: Mainframe Internal",
                        4 => "Filter: Wideband",
                        5 => "Filter: 5725A Amplifier",
                        _ => "Filter: All Categories",
                    })
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.vault_cat_filter, 0, "Filter: All Categories");
                        ui.selectable_value(
                            &mut app.vault_cat_filter,
                            1,
                            "Filter: Range Constants (TW1..TW60)",
                        );
                        ui.selectable_value(
                            &mut app.vault_cat_filter,
                            2,
                            "Filter: Artifact Refs (A6FJ..L)",
                        );
                        ui.selectable_value(
                            &mut app.vault_cat_filter,
                            3,
                            "Filter: Mainframe Internal",
                        );
                        ui.selectable_value(&mut app.vault_cat_filter, 4, "Filter: Wideband");
                        ui.selectable_value(
                            &mut app.vault_cat_filter,
                            5,
                            "Filter: 5725A Amplifier",
                        );
                    });

                ui.checkbox(&mut app.vault_changed_only, "Changed Constants Only");

                if let Some(ref prev_d) = app.active_vs_prev_diff.clone() {
                    if ui.button("View Active vs PREVIOUS Bank").clicked() {
                        app.vault_diff = Some(prev_d.clone());
                    }
                }

                if let Some(ref d) = app.vault_diff {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        draw_pill(
                            ui,
                            &format!(
                                "{} vs {}  •  {} changed / {} total",
                                d.left_label, d.right_label, d.changed_count, d.total_compared
                            ),
                            pal.text_primary,
                            pal.accent_soft_bg,
                        );
                    });
                }
            });

            ui.add_space(6.0);

            let Some(ref diff) = app.vault_diff else {
                ui.add_space(18.0);
                ui.label(
                    RichText::new(
                        "No constant diff loaded yet. Click 'Backup 5700/5720A Now' or 'Compare Archive' above to inspect EEPROM constants.",
                    )
                    .color(pal.text_muted),
                );
                return;
            };

            let is_filtered = app.vault_changed_only || app.vault_cat_filter != 0;

            let mut rows: Vec<usize> = if is_filtered {
                diff.rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        if app.vault_changed_only && !r.changed {
                            return false;
                        }
                        match app.vault_cat_filter {
                            1 => r.category == ConstantCategory::RangeTweakTw,
                            2 => r.category == ConstantCategory::ExternalArtifactRef,
                            3 => r.category == ConstantCategory::Mainframe,
                            4 => r.category == ConstantCategory::Wideband,
                            5 => r.category == ConstantCategory::Boost5725A,
                            _ => true,
                        }
                    })
                    .map(|(i, _)| i)
                    .collect()
            } else {
                (0..diff.rows.len()).collect()
            };

            // View-only column sort: only this local row list is reordered; `diff` is untouched.
            const VAULT_HEADER_COUNT: usize = 7;
            if let Some(sort) =
                crate::grid::Grid::stored_sort(ui, "vault_diff", VAULT_HEADER_COUNT)
            {
                let order = crate::grid::sort_permutation(rows.len(), Some(sort), |r| {
                    Self::format_diff_row_cell(&diff.rows[rows[r]], sort.column)
                });
                rows = order.into_iter().map(|p| rows[p]).collect();
            }

            let ids: Vec<u64> = rows
                .iter()
                .map(|&idx| {
                    let r = &diff.rows[idx];
                    egui::Id::new((&diff.left_label, &diff.right_label, r.id, idx, &r.name)).value()
                })
                .collect();

            const HEADERS: &[&str] = &[
                "ROM ID",
                "Constant",
                "Category",
                "Left Value",
                "Right Value",
                "Absolute Δ",
                "Relative Shift [ppm]",
            ];

            let mut grid = crate::grid::Grid::new(ui, "vault_diff", HEADERS, ids, |r, c| {
                if let Some(&orig_idx) = rows.get(r) {
                    if let Some(row_data) = diff.rows.get(orig_idx) {
                        Self::format_diff_row_cell(row_data,c)
                    } else {
                        crate::grid::Cell::empty("")
                    }
                } else {
                    crate::grid::Cell::empty("")
                }
            });

            grid.toolbar(ui);

            let scroll_out = crate::theme::show_bidirectional_table(
                ui,
                "vault_diff_hscroll",
                42.0,
                80.0,
                Some(360.0),
                |ui, vault_tbl_h| {
                    let mut table = TableBuilder::new(ui)
                        .id_salt("vault_diff_tbl")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(80.0)
                        .max_scroll_height(vault_tbl_h)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center));

                    if let Some(target) = grid.scroll_target() {
                        table = table.scroll_to_row(target, None);
                    }

                    table
                        .column(Column::initial(58.0))
                        .column(Column::initial(100.0))
                        .column(Column::initial(175.0))
                        .column(Column::initial(160.0))
                        .column(Column::initial(160.0))
                        .column(Column::initial(135.0))
                        .column(Column::remainder().at_least(110.0))
                .header(26.0, |mut h| {
                    for (c, title) in HEADERS.iter().enumerate() {
                        let title = format!("{title}{}", grid.sort_marker(c));
                        let resp = grid.column(&mut h, true, |ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary));
                        });
                        grid.sort_header(&resp, c);
                    }
                })
                .body(|body| {
                    body.rows(24.0, rows.len(), |mut row| {
                        let r_idx = row.index();
                        row.set_selected(grid.selected_row(r_idx) || grid.is_all_selected());
                        let r = &diff.rows[rows[r_idx]];

                        let resp0 = grid.column(&mut row, false, |ui| {
                            ui.monospace(r.id.map_or_else(|| "—".into(), |id| format!("#{id}")));
                        });
                        grid.cell(&resp0, r_idx, 0);

                        let resp1 = grid.column(&mut row, false, |ui| {
                            ui.label(RichText::new(&r.name).monospace().strong());
                        });
                        grid.cell(&resp1, r_idx, 1);

                        let resp2 = grid.column(&mut row, false, |ui| {
                            ui.label(human_category_name(r.category));
                        });
                        grid.cell(&resp2, r_idx, 2);

                        let resp3 = grid.column(&mut row, false, |ui| {
                            ui.monospace(
                                r.left_value
                                    .map_or_else(|| "—".into(), |v| format!("{v:+.7e}")),
                            );
                        });
                        grid.cell(&resp3, r_idx, 3);

                        let resp4 = grid.column(&mut row, false, |ui| {
                            ui.monospace(
                                r.right_value
                                    .map_or_else(|| "—".into(), |v| format!("{v:+.7e}")),
                            );
                        });
                        grid.cell(&resp4, r_idx, 4);

                        let resp5 = grid.column(&mut row, false, |ui| {
                            ui.monospace(
                                r.abs_delta
                                    .map_or_else(|| "—".into(), |v| format!("{v:+.4e}")),
                            );
                        });
                        grid.cell(&resp5, r_idx, 5);

                        let resp6 = grid.column(&mut row, false, |ui| {
                            if let Some(ppm) = r.ppm_delta {
                                draw_pill(
                                    ui,
                                    &format!("{ppm:+.2} ppm"),
                                    if r.changed {
                                        Color32::WHITE
                                    } else {
                                        pal.text_secondary
                                    },
                                    if r.changed { pal.accent } else { pal.card_alt_bg },
                                );
                            } else {
                                ui.label(RichText::new("—").color(pal.text_muted));
                            }
                        });
                        grid.cell(&resp6, r_idx, 6);
                    });
                    })
                },
            );

            let _ = crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
        });
    }

    fn format_diff_row_cell(
        row: &pandora_core::protocol::ConstantDiffRow,
        col: usize,
    ) -> crate::grid::Cell {
        let (id, name, cat, left, right, abs, ppm) = (
            row.id,
            &row.name,
            row.category,
            row.left_value,
            row.right_value,
            row.abs_delta,
            row.ppm_delta,
        );
        match col {
            0 => id.map_or_else(
                || crate::grid::Cell::empty("—"),
                |v| crate::grid::Cell::number(format!("#{v}"), v as f64, ""),
            ),
            1 => crate::grid::Cell::text(name),
            2 => crate::grid::Cell::text(human_category_name(cat)),
            3 => left.map_or_else(
                || crate::grid::Cell::empty("—"),
                |v| crate::grid::Cell::number(format!("{v:+.7e}"), v, ""),
            ),
            4 => right.map_or_else(
                || crate::grid::Cell::empty("—"),
                |v| crate::grid::Cell::number(format!("{v:+.7e}"), v, ""),
            ),
            5 => abs.map_or_else(
                || crate::grid::Cell::empty("—"),
                |v| crate::grid::Cell::number(format!("{v:+.4e}"), v, ""),
            ),
            6 => ppm.map_or_else(
                || crate::grid::Cell::empty("—"),
                |v| crate::grid::Cell::number(format!("{v:+.2} ppm"), v, "ppm"),
            ),
            _ => crate::grid::Cell::empty(""),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_diff_row_cell() {
        let row = pandora_core::protocol::ConstantDiffRow {
            id: Some(42),
            name: "TW_10V".into(),
            category: ConstantCategory::RangeTweakTw,
            left_value: Some(10.0000001),
            right_value: Some(10.0000005),
            abs_delta: Some(0.0000004),
            ppm_delta: Some(0.04),
            changed: true,
        };
        let cell = |i| VaultPanel::format_diff_row_cell(&row, i);
        assert_eq!(cell(0).display, "#42");
        assert_eq!(cell(1).display, "TW_10V");
        assert_eq!(cell(6).display, "+0.04 ppm");
    }
}
