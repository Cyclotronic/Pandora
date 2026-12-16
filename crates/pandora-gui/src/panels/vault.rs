//! Workspace 4: Calibration Data Vault — SHA-256 EEPROM Backups, Constant Diffs & Guarded Restore.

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
        let is_datron = app.flavor == crate::AppFlavor::Datron4708;
        ui.heading("Calibration Constants & Backups");
        ui.label(
            RichText::new(if is_datron {
                "Capture SHA-256 verified Datron X0..X8 calibration store archives, HP 3458A CAL? dumps, and compare archived snapshots."
            } else {
                "Capture SHA-256 verified calibration constant archives, compare active vs previous EEPROM banks, and run serial-guarded SETCCO restores."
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
                        "1. Datron 4708 / 4808 Store (X0..X8)"
                    } else {
                        "1. Fluke 5700 / 5720A EEPROM"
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
                .min_size(egui::vec2(ui.available_width(), 36.0));
                if ui.add(bkp_btn).clicked() {
                    app.sync_config_from_forms();
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::CaptureCalibratorBackup {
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

            // Card 2: HP 3458A Reference Backup
            card_frame(pal).show(&mut cols[1], |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(172.0);
                ui.label(
                    RichText::new("2. HP 3458A Reference DMM")
                        .size(15.5)
                        .strong(),
                );
                ui.label(
                    RichText::new(
                        "Archives all CAL? calibration constants and optionally dumps the 2 KB U132 cal NVRAM (MREAD).",
                    )
                    .size(12.5)
                    .color(pal.text_muted),
                );
                ui.add_space(8.0);
                ui.checkbox(
                    &mut app.include_u132_nvram,
                    "Include 2 KB U132 NVRAM Binary Dump",
                );
                ui.add_space(6.0);

                let dmm_btn = egui::Button::new(RichText::new("Backup HP 3458A Now").strong())
                    .min_size(egui::vec2(ui.available_width(), 36.0));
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

                if let Some(ref p) = app.last_meter_backup_path {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Saved: {}", p.display()))
                            .size(12.0)
                            .color(pal.good),
                    );
                }
            });

            // Card 3: Diff (& Guarded SETCCO Restore on Fluke)
            card_frame(pal).show(&mut cols[2], |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(172.0);
                ui.label(
                    RichText::new(if is_datron {
                        "3. Compare Backup Archives"
                    } else {
                        "3. Diff & Guarded SETCCO Restore"
                    })
                    .size(15.5)
                    .strong(),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.restore_path)
                        .hint_text("Archive path (.cal5700.json)")
                        .desired_width(ui.available_width()),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.diff_right_path)
                        .hint_text("Compare against (blank = ROM Defaults)")
                        .desired_width(ui.available_width()),
                );
                if !is_datron {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut app.restore_tw_only, "TW1..60 Only");
                        ui.checkbox(&mut app.restore_force_serial, "Force Cross-SN");
                    });
                }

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

                    if !is_datron {
                        if !app.confirm_restore_armed {
                            if ui
                                .add_enabled(
                                    !app.restore_path.trim().is_empty(),
                                    egui::Button::new("Arm Restore..."),
                                )
                                .clicked()
                            {
                                app.confirm_restore_armed = true;
                            }
                        } else {
                            let ex_btn = egui::Button::new(
                                RichText::new("EXECUTE RESTORE")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.hv_danger);
                            if ui.add(ex_btn).clicked() {
                                app.confirm_restore_armed = false;
                                app.sync_config_from_forms();
                                let _ = app
                                    .channels
                                    .cmd_tx
                                    .send(EngineCommand::RestoreCalibratorBackup {
                                        config: app.config.clone(),
                                        backup_path: PathBuf::from(app.restore_path.trim()),
                                        range_tweaks_only: app.restore_tw_only,
                                        force_cross_serial: app.restore_force_serial,
                                    });
                            }
                            if ui.small_button("Cancel").clicked() {
                                app.confirm_restore_armed = false;
                            }
                        }
                    }
                });

                if let Some(ref sum) = app.last_restore_summary {
                    ui.label(
                        RichText::new(format!(
                            "Restored {} constants ({} verified)",
                            sum.constants_written, sum.constants_verified
                        ))
                        .size(12.0)
                        .color(pal.good),
                    );
                }
            });
        });

        ui.add_space(12.0);

        // Bottom Full-Width Card: Constant Diff Table
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Constant Comparison Matrix").size(16.0).strong());
                egui::ComboBox::from_id_salt("vault_cat_flt")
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
                "Relative Shift (ppm)",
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

            let mut table = TableBuilder::new(ui)

                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center));

            if let Some(target) = grid.scroll_target() {
                table = table.scroll_to_row(target, None);
            }

            let out = table
                .column(Column::initial(58.0))
                .column(Column::initial(100.0))
                .column(Column::initial(175.0))
                .column(Column::initial(160.0))
                .column(Column::initial(160.0))
                .column(Column::initial(135.0))
                .column(Column::remainder())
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
                        row.set_selected(grid.selected_row(r_idx));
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
                });

            let _ = grid.finish(ui, out.inner_rect);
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
