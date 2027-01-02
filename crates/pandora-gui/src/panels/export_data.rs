//! Shared **Export Data** UI module and filename resolution helpers.
//!
//! Groups all data and report export actions into a single, clearly labeled card that stays
//! accessible in both Standard and Novice modes, with an editable file-name textbox pre-filled
//! with a generic default stem before saving.

use crate::theme::Palette;
use eframe::egui::{self, CornerRadius, Frame, Margin, RichText, Stroke};
use std::path::{Path, PathBuf};

/// Generic initial file-name stem for Calibration Results exports.
pub const DEFAULT_CALIBRATION_EXPORT_NAME: &str = "calibration_results";
/// Generic initial file-name stem for DUT Linearity Sweep exports.
pub const DEFAULT_LINEARITY_EXPORT_NAME: &str = "linearity_sweep";
/// Generic initial file-name stem for AC Flatness Sweep exports.
pub const DEFAULT_AC_FLATNESS_EXPORT_NAME: &str = "ac_flatness_sweep";
/// Generic initial file-name stem for Wideband (WBV) Flatness Sweep exports.
pub const DEFAULT_WBV_EXPORT_NAME: &str = "wbv_flatness_sweep";

/// Known export extensions stripped when normalizing a user-edited file-name stem so
/// typing e.g. `my_run.csv` and clicking **Export PDF** produces `my_run.pdf` rather than
/// `my_run.csv.pdf`.
const STRIP_EXTENSIONS: &[&str] = &[
    ".raw.json",
    ".pdf",
    ".csv",
    ".dsv",
    ".json",
    ".txt",
    ".yaml",
    ".yml",
    ".xml",
];

/// Sanitizes a user-supplied export file-name stem into a safe cross-platform filename stem.
///
/// - Trims leading/trailing whitespace and dots.
/// - Strips any known export extension (case-insensitive) so format buttons append their own
///   extension cleanly.
/// - Replaces path separators and OS-forbidden filename characters with `_`.
/// - Falls back to `fallback` when the cleaned stem is empty.
pub fn sanitize_export_filename_stem(raw: &str, fallback: &str) -> String {
    let mut s = raw.trim().to_string();
    loop {
        let lower = s.to_ascii_lowercase();
        if let Some(ext) = STRIP_EXTENSIONS.iter().find(|ext| lower.ends_with(*ext)) {
            let keep = s.len().saturating_sub(ext.len());
            s.truncate(keep);
            s = s.trim().to_string();
        } else {
            break;
        }
    }

    let mut cleaned = String::with_capacity(s.len());
    let mut last_was_sep = false;
    for ch in s.chars() {
        let forbidden = matches!(
            ch,
            '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\0'
        ) || ch.is_control();
        if forbidden {
            if !last_was_sep {
                cleaned.push('_');
                last_was_sep = true;
            }
        } else {
            cleaned.push(ch);
            last_was_sep = false;
        }
    }

    let trimmed = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '.' || c == '_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Builds the full file name (`<stem>.<extension>`) from the user's editable textbox value.
pub fn resolve_export_filename(
    filename_input: &str,
    fallback_stem: &str,
    extension: &str,
) -> String {
    let stem = sanitize_export_filename_stem(filename_input, fallback_stem);
    let ext = extension.trim().trim_start_matches('.');
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

/// Builds `<output_dir>/<stem>.<extension>` from the user's editable textbox value.
pub fn resolve_export_path(
    output_dir: &Path,
    filename_input: &str,
    fallback_stem: &str,
    extension: &str,
) -> PathBuf {
    output_dir.join(resolve_export_filename(
        filename_input,
        fallback_stem,
        extension,
    ))
}

/// Renders the grouped **Export Data** module card with an editable **File Name** textbox
/// (initialized to a generic default name) and a caller-provided row of export action buttons.
///
/// This module is intentionally always rendered in both Standard and Novice modes so operators
/// can always locate and save measurement reports and data files from one consistent place.
#[allow(clippy::too_many_arguments)]
pub fn show_export_data_module(
    ui: &mut egui::Ui,
    pal: &Palette,
    id_salt: &str,
    filename_buf: &mut String,
    default_stem: &str,
    output_dir: &Path,
    novice_mode: bool,
    add_buttons: impl FnOnce(&mut egui::Ui),
) {
    Frame::NONE
        .fill(pal.card_alt_bg)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().item_spacing.y = 4.0;

                ui.label(
                    RichText::new("Export Data")
                        .strong()
                        .size(12.2)
                        .color(pal.accent_fg()),
                )
                .on_hover_text(format!(
                    "Grouped data & report export controls. Direct exports save to: {}",
                    output_dir.display()
                ));
                ui.separator();

                ui.label(
                    RichText::new("File Name:")
                        .strong()
                        .size(11.8)
                        .color(pal.text_primary),
                );
                let name_edit = ui
                    .add(
                        egui::TextEdit::singleline(filename_buf)
                            .id_salt(format!("{id_salt}_export_filename"))
                            .desired_width(180.0)
                            .hint_text(default_stem),
                    )
                    .on_hover_text(format!(
                        "Base file name for exported PDF, CSV, DSV, JSON, and RAW files (extension is added automatically). Saved to: {}",
                        output_dir.display()
                    ));
                crate::theme::novice_datatip(
                    &name_edit,
                    novice_mode,
                    "Export File Name",
                    "Type the file name you want to use before clicking any export button. Leave the default name or customize it; the file extension (.pdf, .csv, .dsv, .json) is appended automatically.",
                );

                let reset_resp = ui
                    .add(egui::Button::new(RichText::new("Reset").size(11.2)))
                    .on_hover_text(format!("Restore default file name ({default_stem})"));
                if reset_resp.clicked() {
                    *filename_buf = default_stem.to_string();
                }

                ui.separator();
                add_buttons(ui);
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_known_extensions_and_illegal_chars() {
        assert_eq!(
            sanitize_export_filename_stem("my_run.csv", DEFAULT_CALIBRATION_EXPORT_NAME),
            "my_run"
        );
        assert_eq!(
            sanitize_export_filename_stem("bench/test:01.RAW.JSON", DEFAULT_LINEARITY_EXPORT_NAME),
            "bench_test_01"
        );
        assert_eq!(
            sanitize_export_filename_stem("   ...  ", DEFAULT_CALIBRATION_EXPORT_NAME),
            DEFAULT_CALIBRATION_EXPORT_NAME
        );
    }

    #[test]
    fn resolve_export_path_appends_extension_cleanly() {
        let dir = Path::new("reports");
        assert_eq!(
            resolve_export_path(dir, "fluke_5440b_10v", DEFAULT_LINEARITY_EXPORT_NAME, "pdf"),
            dir.join("fluke_5440b_10v.pdf")
        );
        assert_eq!(
            resolve_export_path(
                dir,
                "fluke_5440b_10v.pdf",
                DEFAULT_LINEARITY_EXPORT_NAME,
                "csv"
            ),
            dir.join("fluke_5440b_10v.csv")
        );
        assert_eq!(
            resolve_export_path(dir, "", DEFAULT_CALIBRATION_EXPORT_NAME, "raw.json"),
            dir.join("calibration_results.raw.json")
        );
    }
}
