//! Native `egui` Markdown renderer for Pandora Parametric Analyzer (PPA) offline Reference Docs.
//!
//! Renders headings (`#`..`####`), striped Markdown tables (`| col | col |`), fenced code blocks
//! with a Copy button, bullet/numbered lists, blockquotes, horizontal rules, and inline
//! `**bold**`, `` `code` ``, and `*italic*` spans instead of raw plain text.

use crate::theme::Palette;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};

#[derive(Debug, PartialEq)]
enum MdBlock<'a> {
    Heading(u8, &'a str),
    CodeBlock(&'a str, String),
    Table(Vec<Vec<&'a str>>),
    Bullet(&'a str),
    Numbered(&'a str, &'a str),
    Quote(&'a str),
    Rule,
    Paragraph(&'a str),
}

fn parse_markdown_blocks(src: &str) -> Vec<MdBlock<'_>> {
    let lines: Vec<&str> = src.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim_end();
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Horizontal rule
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            blocks.push(MdBlock::Rule);
            i += 1;
            continue;
        }

        // Fenced code block
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim();
            i += 1;
            let mut code = String::new();
            while i < lines.len() {
                if lines[i].trim().starts_with("```") {
                    i += 1;
                    break;
                }
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(lines[i]);
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock(lang, code));
            continue;
        }

        // Headings
        if let Some(rest) = trimmed.strip_prefix("#### ") {
            blocks.push(MdBlock::Heading(4, rest.trim()));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            blocks.push(MdBlock::Heading(3, rest.trim()));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            blocks.push(MdBlock::Heading(2, rest.trim()));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            blocks.push(MdBlock::Heading(1, rest.trim()));
            i += 1;
            continue;
        }

        // Markdown table
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            let mut rows = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if !(t.starts_with('|') && t.ends_with('|')) {
                    break;
                }
                let cells: Vec<&str> = t.trim_matches('|').split('|').map(|c| c.trim()).collect();
                // Skip separator row like |---|---|
                let is_sep = !cells.is_empty()
                    && cells.iter().all(|c| {
                        !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
                    });
                if !is_sep {
                    rows.push(cells);
                }
                i += 1;
            }
            if !rows.is_empty() {
                blocks.push(MdBlock::Table(rows));
            }
            continue;
        }

        // Blockquote
        if let Some(rest) = trimmed.strip_prefix("> ") {
            blocks.push(MdBlock::Quote(rest.trim()));
            i += 1;
            continue;
        }

        // Bullet list item
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            blocks.push(MdBlock::Bullet(rest.trim()));
            i += 1;
            continue;
        }

        // Numbered list item (e.g. "1. text")
        if let Some((num, rest)) = split_numbered_item(trimmed) {
            blocks.push(MdBlock::Numbered(num, rest));
            i += 1;
            continue;
        }

        blocks.push(MdBlock::Paragraph(trimmed));
        i += 1;
    }

    blocks
}

fn split_numbered_item(s: &str) -> Option<(&str, &str)> {
    let dot = s.find(". ")?;
    let prefix = &s[..dot];
    if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
        Some((prefix, s[dot + 2..].trim()))
    } else {
        None
    }
}

/// Renders Markdown documentation natively into `ui` using Pandora's palette.
pub fn render_markdown(ui: &mut egui::Ui, markdown: &str, pal: &Palette) {
    let blocks = parse_markdown_blocks(markdown);
    for (idx, block) in blocks.into_iter().enumerate() {
        match block {
            MdBlock::Heading(level, text) => {
                if idx > 0 {
                    ui.add_space(match level {
                        1 => 10.0,
                        2 => 8.0,
                        _ => 5.0,
                    });
                }
                let (size, col) = match level {
                    1 => (19.0, pal.cyan),
                    2 => (15.5, pal.text_primary),
                    3 => (13.8, pal.source_digits),
                    _ => (12.8, pal.text_primary),
                };
                ui.label(RichText::new(text).strong().size(size).color(col));
                if level <= 2 {
                    ui.separator();
                }
            }
            MdBlock::Rule => {
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
            }
            MdBlock::CodeBlock(lang, code) => {
                ui.add_space(3.0);
                egui::Frame::group(ui.style())
                    .fill(pal.readout_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border_strong))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if !lang.is_empty() {
                                ui.label(
                                    RichText::new(lang.to_ascii_uppercase())
                                        .monospace()
                                        .size(10.5)
                                        .color(pal.text_muted),
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("Copy").clicked() {
                                        ui.ctx().copy_text(code.clone());
                                    }
                                },
                            );
                        });
                        ui.label(
                            RichText::new(&code)
                                .monospace()
                                .size(12.0)
                                .color(pal.meter_digits),
                        );
                    });
                ui.add_space(4.0);
            }
            MdBlock::Table(rows) => {
                ui.add_space(4.0);
                let num_cols = rows.iter().map(|r| r.len()).max().unwrap_or(1);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        crate::theme::show_bidirectional_grid(
                            ui,
                            format!("md_table_scroll_{idx}"),
                            16.0,
                            60.0,
                            Some(360.0),
                            |ui| {
                                egui::Grid::new(format!("md_table_{idx}"))
                                    .num_columns(num_cols)
                                    .striped(true)
                                    .spacing([14.0, 4.0])
                                    .show(ui, |ui| {
                                        for (r_idx, row) in rows.iter().enumerate() {
                                            for c_idx in 0..num_cols {
                                                let cell = row.get(c_idx).copied().unwrap_or("");
                                                if r_idx == 0 {
                                                    ui.label(
                                                        RichText::new(strip_inline_markers(cell))
                                                            .strong()
                                                            .size(12.2)
                                                            .color(pal.cyan),
                                                    );
                                                } else {
                                                    render_inline_rich(ui, cell, pal);
                                                }
                                            }
                                            ui.end_row();
                                        }
                                    });
                            },
                        );
                    });
                ui.add_space(5.0);
            }
            MdBlock::Quote(text) => {
                egui::Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.cyan))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        render_inline_rich(ui, text, pal);
                    });
                ui.add_space(3.0);
            }
            MdBlock::Bullet(text) => {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new("•").strong().color(pal.cyan));
                    render_inline_rich(ui, text, pal);
                });
            }
            MdBlock::Numbered(num, text) => {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("{num}.")).strong().color(pal.cyan));
                    render_inline_rich(ui, text, pal);
                });
            }
            MdBlock::Paragraph(text) => {
                render_inline_rich(ui, text, pal);
                ui.add_space(3.0);
            }
        }
    }
}

fn strip_inline_markers(s: &str) -> String {
    s.replace("**", "").replace('`', "")
}

/// Renders inline `**bold**`, `` `code` ``, and plain segments into a wrapped `egui::text::LayoutJob`.
fn render_inline_rich(ui: &mut egui::Ui, text: &str, pal: &Palette) {
    let mut job = egui::text::LayoutJob::default();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let normal_fmt = egui::TextFormat {
        font_id: egui::FontId::proportional(13.0),
        color: pal.text_primary,
        ..Default::default()
    };
    let bold_fmt = egui::TextFormat {
        font_id: egui::FontId::proportional(13.0),
        color: pal.text_primary,
        ..Default::default()
    };
    let code_fmt = egui::TextFormat {
        font_id: egui::FontId::monospace(12.2),
        color: pal.cyan,
        background: pal.readout_bg,
        ..Default::default()
    };

    let mut plain_start = 0usize;
    while i < bytes.len() {
        // Bold **...**
        if text[i..].starts_with("**") {
            if let Some(end_rel) = text[i + 2..].find("**") {
                if plain_start < i {
                    job.append(&text[plain_start..i], 0.0, normal_fmt.clone());
                }
                let inner = &text[i + 2..i + 2 + end_rel];
                let mut bf = bold_fmt.clone();
                bf.color = Color32::from_rgb(
                    pal.text_primary.r().saturating_add(18),
                    pal.text_primary.g().saturating_add(18),
                    pal.text_primary.b().saturating_add(18),
                );
                bf.underline = Stroke::new(0.0_f32, Color32::TRANSPARENT);
                job.append(inner, 0.0, bf);
                i = i + 2 + end_rel + 2;
                plain_start = i;
                continue;
            }
        }
        // Inline code `...`
        if bytes[i] == b'`' {
            if let Some(end_rel) = text[i + 1..].find('`') {
                if plain_start < i {
                    job.append(&text[plain_start..i], 0.0, normal_fmt.clone());
                }
                let inner = &text[i + 1..i + 1 + end_rel];
                job.append(&format!(" {inner} "), 0.0, code_fmt.clone());
                i = i + 1 + end_rel + 1;
                plain_start = i;
                continue;
            }
        }
        // Advance by one UTF-8 character
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }
    if plain_start < text.len() {
        job.append(&text[plain_start..], 0.0, normal_fmt);
    }
    ui.label(job);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_tables_code_and_lists() {
        let md = "# Title\n\n## Section\n\n| A | B |\n|---|---|\n| ±100 V | 20 µA |\n\n```scpi\n*IDN?\n```\n\n- Bullet **±210 V** item\n1. First `step`\n";
        let blocks = parse_markdown_blocks(md);
        assert!(matches!(blocks[0], MdBlock::Heading(1, "Title")));
        assert!(matches!(blocks[1], MdBlock::Heading(2, "Section")));
        assert!(matches!(blocks[2], MdBlock::Table(ref r) if r.len() == 2));
        assert!(matches!(blocks[3], MdBlock::CodeBlock("scpi", ref c) if c == "*IDN?"));
        assert!(matches!(
            blocks[4],
            MdBlock::Bullet("Bullet **±210 V** item")
        ));
        assert!(matches!(blocks[5], MdBlock::Numbered("1", "First `step`")));
    }
}
