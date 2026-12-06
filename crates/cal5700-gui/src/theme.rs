//! Instrument-grade Obsidian Dark (default) & High-Contrast Studio Light themes,
//! tactile control styling, card elevation shadows, and semantic color tokens for `cal5700`.

use cal5700_core::SpecGrade;
use cal5700_transport::BusDirection;
use eframe::egui::{
    self, epaint::Shadow, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle,
    Visuals,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    pub top_bar_bg: Color32,
    pub top_bar_border: Color32,
    pub app_bg: Color32,
    pub rail_bg: Color32,
    pub card_bg: Color32,
    pub card_alt_bg: Color32,
    pub readout_bg: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_soft_bg: Color32,
    pub source_digits: Color32,
    pub meter_digits: Color32,
    pub good: Color32,
    pub pass: Color32,
    pub weak: Color32,
    pub fail: Color32,
    pub bad: Color32,
    pub hv_danger: Color32,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                is_dark: true,
                top_bar_bg: Color32::from_rgb(8, 12, 20),
                top_bar_border: Color32::from_rgb(40, 56, 80),
                app_bg: Color32::from_rgb(11, 16, 26),
                rail_bg: Color32::from_rgb(15, 22, 34),
                card_bg: Color32::from_rgb(19, 27, 42),
                card_alt_bg: Color32::from_rgb(14, 20, 32),
                readout_bg: Color32::from_rgb(6, 9, 15),
                border: Color32::from_rgb(46, 63, 90),
                border_strong: Color32::from_rgb(90, 114, 148),
                text_primary: Color32::from_rgb(248, 250, 252),
                text_secondary: Color32::from_rgb(203, 213, 225),
                text_muted: Color32::from_rgb(148, 163, 184),
                accent: Color32::from_rgb(14, 165, 233),
                accent_soft_bg: Color32::from_rgb(17, 48, 78),
                source_digits: Color32::from_rgb(251, 191, 36), // Crisp amber calibrator OLED
                meter_digits: Color32::from_rgb(56, 224, 248),  // Crisp cyan 8.5-digit DMM VFD
                good: Color32::from_rgb(16, 185, 129),          // Emerald (<=30% spec / Ref)
                pass: Color32::from_rgb(56, 189, 248), // Sky sapphire (<=60% spec, CVD-distinct)
                weak: Color32::from_rgb(245, 158, 11), // Amber (<=100% spec / Watch)
                fail: Color32::from_rgb(249, 115, 22), // Orange (>100% spec)
                bad: Color32::from_rgb(239, 68, 68),   // Crimson (SN18A / Hardware Fail)
                hv_danger: Color32::from_rgb(220, 38, 38),
            },
            ThemeMode::Light => Self {
                is_dark: false,
                // Deep slate-navy command bar even in Light Mode so top chrome never washes out!
                top_bar_bg: Color32::from_rgb(15, 23, 42),
                top_bar_border: Color32::from_rgb(51, 65, 85),
                // Cool steel-slate canvas (#CFD8E4) so bordered white (#FFFFFF) cards stand out sharply!
                app_bg: Color32::from_rgb(207, 216, 228),
                rail_bg: Color32::from_rgb(222, 230, 241),
                card_bg: Color32::from_rgb(255, 255, 255),
                card_alt_bg: Color32::from_rgb(238, 243, 249),
                readout_bg: Color32::from_rgb(13, 19, 31),
                border: Color32::from_rgb(143, 161, 184),
                border_strong: Color32::from_rgb(71, 85, 105),
                text_primary: Color32::from_rgb(9, 14, 23),
                text_secondary: Color32::from_rgb(30, 41, 59),
                text_muted: Color32::from_rgb(71, 85, 105),
                accent: Color32::from_rgb(2, 106, 199),
                accent_soft_bg: Color32::from_rgb(214, 234, 253),
                source_digits: Color32::from_rgb(251, 191, 36),
                meter_digits: Color32::from_rgb(74, 232, 248),
                good: Color32::from_rgb(5, 122, 85), // Deep emerald
                pass: Color32::from_rgb(2, 106, 199), // Deep sapphire blue (CVD-distinct from emerald!)
                weak: Color32::from_rgb(180, 83, 9),  // Ochre amber
                fail: Color32::from_rgb(194, 65, 12), // Burnt orange
                bad: Color32::from_rgb(185, 28, 28),  // Deep crimson
                hv_danger: Color32::from_rgb(198, 22, 22),
            },
        }
    }

    pub fn grade_color(&self, g: SpecGrade) -> Color32 {
        match g {
            SpecGrade::Good => self.good,
            SpecGrade::Pass => self.pass,
            SpecGrade::Weak => self.weak,
            SpecGrade::Fail => self.fail,
            SpecGrade::Bad => self.bad,
        }
    }

    pub fn accent_fg(&self) -> Color32 {
        if self.is_dark {
            Color32::from_rgb(88, 196, 252)
        } else {
            Color32::from_rgb(3, 84, 166)
        }
    }

    pub fn bus_dir_color(&self, d: BusDirection) -> Color32 {
        match d {
            BusDirection::Tx => self.pass,
            BusDirection::Rx => self.good,
            BusDirection::Spoll => {
                if self.is_dark {
                    Color32::from_rgb(192, 132, 252)
                } else {
                    Color32::from_rgb(109, 40, 217)
                }
            }
            BusDirection::Clear => self.weak,
            BusDirection::Local => self.accent_fg(),
            BusDirection::AddrSwitch => self.text_muted,
            BusDirection::GateRefused => self.bad,
            BusDirection::Error => self.fail,
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode, zoom: f32) {
    ctx.set_zoom_factor(zoom.clamp(0.85, 1.50));
    let pal = Palette::for_mode(mode);

    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(19.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.8, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.2, FontFamily::Monospace),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.8, FontFamily::Proportional),
    );

    style.spacing.item_spacing = egui::vec2(9.0, 7.0);
    style.spacing.button_padding = egui::vec2(11.0, 6.0);
    style.spacing.interact_size = egui::vec2(42.0, 29.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);

    let mut visuals = if pal.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.panel_fill = pal.app_bg;
    visuals.window_fill = pal.card_bg;
    visuals.extreme_bg_color = if pal.is_dark {
        Color32::from_rgb(8, 12, 19)
    } else {
        Color32::from_rgb(248, 250, 252)
    };
    visuals.faint_bg_color = pal.card_alt_bg;
    visuals.override_text_color = None;

    // Strong, crisp active selection pills:
    // - Dark mode: sapphire fill + white text
    // - Light mode: rich sky-blue fill + deep navy text/border so colored cells in selected rows remain legible
    visuals.selection.bg_fill = if pal.is_dark {
        Color32::from_rgb(18, 78, 132)
    } else {
        Color32::from_rgb(191, 223, 253)
    };
    visuals.selection.stroke = Stroke::new(
        1.5_f32,
        if pal.is_dark {
            Color32::from_rgb(248, 250, 252)
        } else {
            Color32::from_rgb(7, 45, 92)
        },
    );

    // Noninteractive strokes control plot gridlines — keep crisp yet visually subordinate to data traces!
    visuals.widgets.noninteractive.bg_fill = pal.card_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(
        0.75_f32,
        if pal.is_dark {
            Color32::from_rgb(35, 49, 72)
        } else {
            Color32::from_rgb(172, 186, 204)
        },
    );
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = if pal.is_dark {
        Color32::from_rgb(30, 42, 62)
    } else {
        Color32::from_rgb(226, 234, 244)
    };
    visuals.widgets.inactive.weak_bg_fill = if pal.is_dark {
        Color32::from_rgb(26, 37, 55)
    } else {
        Color32::from_rgb(220, 229, 240)
    };
    visuals.widgets.inactive.bg_stroke = Stroke::new(
        1.0_f32,
        if pal.is_dark {
            Color32::from_rgb(56, 74, 102)
        } else {
            Color32::from_rgb(128, 146, 168)
        },
    );
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.1_f32, pal.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = if pal.is_dark {
        Color32::from_rgb(42, 59, 86)
    } else {
        Color32::from_rgb(198, 218, 242)
    };
    visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.4_f32, pal.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, pal.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    // Note: egui derives `strong_text_color()` from `widgets.active.fg_stroke.color`!
    // Keep it crisp near-black in Light Mode and crisp white in Dark Mode.
    visuals.widgets.active.bg_fill = if pal.is_dark {
        pal.accent
    } else {
        Color32::from_rgb(164, 208, 250)
    };
    visuals.widgets.active.weak_bg_fill = visuals.widgets.active.bg_fill;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(
        1.5_f32,
        if pal.is_dark {
            Color32::WHITE
        } else {
            pal.text_primary
        },
    );
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.3_f32, pal.border_strong);
    visuals.window_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if pal.is_dark { 120 } else { 55 }),
    };

    style.visuals = visuals;
    ctx.set_style(style);
}

/// Reusable elevated card container with crisp border, subtle shadow, and balanced padding.
pub fn card_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.card_bg)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(8))
        .shadow(Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(if pal.is_dark { 70 } else { 26 }),
        })
        .inner_margin(Margin::symmetric(14, 11))
}

/// Peak-preserving min/max decimation for multi-thousand-point scientific time-series traces,
/// guaranteeing spikes and extrema remain visible while keeping 60 fps OpenGL interactivity.
pub fn decimate_minmax_pts(pts: &[[f64; 2]], max_buckets: usize) -> Vec<[f64; 2]> {
    if pts.len() <= max_buckets.saturating_mul(2) || max_buckets < 8 {
        return pts.to_vec();
    }
    let chunk_sz = (pts.len() / max_buckets).max(2);
    let mut out = Vec::with_capacity(max_buckets * 2 + 2);
    for chunk in pts.chunks(chunk_sz) {
        let mut min_i = 0usize;
        let mut max_i = 0usize;
        for (i, p) in chunk.iter().enumerate().skip(1) {
            if p[1] < chunk[min_i][1] {
                min_i = i;
            }
            if p[1] > chunk[max_i][1] {
                max_i = i;
            }
        }
        if min_i <= max_i {
            out.push(chunk[min_i]);
            if max_i != min_i {
                out.push(chunk[max_i]);
            }
        } else {
            out.push(chunk[max_i]);
            out.push(chunk[min_i]);
        }
    }
    if let Some(&last) = pts.last() {
        if out.last().copied() != Some(last) {
            out.push(last);
        }
    }
    out
}

/// Perceptually ordered time-progression color ramp (`0.0 = start` cyan/blue -> `0.5 = mid` amber -> `1.0 = latest` rose/magenta)
/// for visualizing trajectory evolution on thermal hysteresis loops.
pub fn time_gradient_color(frac_0_to_1: f32, is_dark: bool) -> Color32 {
    let t = frac_0_to_1.clamp(0.0, 1.0);
    let (c0, c1, c2) = if is_dark {
        (
            (56u8, 189u8, 248u8),
            (250u8, 204u8, 21u8),
            (244u8, 63u8, 94u8),
        )
    } else {
        ((2u8, 106u8, 199u8), (180u8, 83u8, 9u8), (190u8, 18u8, 60u8))
    };
    let lerp =
        |a: u8, b: u8, u: f32| -> u8 { ((a as f32) * (1.0 - u) + (b as f32) * u).round() as u8 };
    if t < 0.5 {
        let u = t * 2.0;
        Color32::from_rgb(
            lerp(c0.0, c1.0, u),
            lerp(c0.1, c1.1, u),
            lerp(c0.2, c1.2, u),
        )
    } else {
        let u = (t - 0.5) * 2.0;
        Color32::from_rgb(
            lerp(c1.0, c2.0, u),
            lerp(c1.1, c2.1, u),
            lerp(c1.2, c2.2, u),
        )
    }
}

/// Pill badge helper for crisp status chips.
pub fn draw_pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(11.8).strong().color(fg));
        });
}

/// Vector glyph styles for external chart legends (rendered outside active plot areas).
#[derive(Debug, Clone, Copy)]
pub enum LegendGlyph {
    OpenCircle(Color32),
    FilledCircle(Color32),
    FilledTriangle(Color32),
    FilledDiamond(Color32),
    Cross(Color32),
    SolidLine(Color32),
    DashedLine(Color32),
    DottedLine(Color32),
    ShadedBand(Color32),
}

/// Draws a clean, compact horizontal legend strip outside the active plot canvas using crisp vector primitives.
pub fn draw_external_legend(ui: &mut egui::Ui, pal: &Palette, entries: &[(LegendGlyph, &str)]) {
    egui::Frame::NONE
        .fill(pal.card_alt_bg)
        .stroke(Stroke::new(0.8_f32, pal.border))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(12.0, 3.0);
                for &(glyph, label) in entries {
                    let galley = ui.painter().layout_no_wrap(
                        label.to_string(),
                        egui::FontId::proportional(11.4),
                        pal.text_secondary,
                    );
                    let glyph_w = 18.0_f32;
                    let gap = 5.0_f32;
                    let item_h = galley.size().y.max(13.0);
                    let (item_rect, _) = ui.allocate_exact_size(
                        egui::vec2(glyph_w + gap + galley.size().x, item_h),
                        egui::Sense::hover(),
                    );
                    let p = ui.painter();
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(item_rect.left(), item_rect.center().y - 6.0),
                        egui::vec2(glyph_w, 12.0),
                    );
                    let c = rect.center();
                    match glyph {
                        LegendGlyph::OpenCircle(col) => {
                            p.circle_stroke(c, 4.0, Stroke::new(1.6_f32, col));
                        }
                        LegendGlyph::FilledCircle(col) => {
                            p.circle_filled(c, 4.0, col);
                        }
                        LegendGlyph::FilledTriangle(col) => {
                            let pts = vec![
                                egui::pos2(c.x, c.y - 4.6),
                                egui::pos2(c.x + 4.5, c.y + 3.8),
                                egui::pos2(c.x - 4.5, c.y + 3.8),
                            ];
                            p.add(egui::Shape::convex_polygon(
                                pts,
                                col,
                                Stroke::new(0.8_f32, col),
                            ));
                        }
                        LegendGlyph::FilledDiamond(col) => {
                            let pts = vec![
                                egui::pos2(c.x, c.y - 4.8),
                                egui::pos2(c.x + 4.8, c.y),
                                egui::pos2(c.x, c.y + 4.8),
                                egui::pos2(c.x - 4.8, c.y),
                            ];
                            p.add(egui::Shape::convex_polygon(
                                pts,
                                col,
                                Stroke::new(0.8_f32, col),
                            ));
                        }
                        LegendGlyph::Cross(col) => {
                            let st = Stroke::new(1.8_f32, col);
                            p.line_segment(
                                [
                                    egui::pos2(c.x - 3.8, c.y - 3.8),
                                    egui::pos2(c.x + 3.8, c.y + 3.8),
                                ],
                                st,
                            );
                            p.line_segment(
                                [
                                    egui::pos2(c.x - 3.8, c.y + 3.8),
                                    egui::pos2(c.x + 3.8, c.y - 3.8),
                                ],
                                st,
                            );
                        }
                        LegendGlyph::SolidLine(col) => {
                            p.line_segment(
                                [egui::pos2(rect.left(), c.y), egui::pos2(rect.right(), c.y)],
                                Stroke::new(2.2_f32, col),
                            );
                        }
                        LegendGlyph::DashedLine(col) => {
                            let st = Stroke::new(2.0_f32, col);
                            p.line_segment(
                                [egui::pos2(rect.left(), c.y), egui::pos2(c.x - 1.5, c.y)],
                                st,
                            );
                            p.line_segment(
                                [egui::pos2(c.x + 1.5, c.y), egui::pos2(rect.right(), c.y)],
                                st,
                            );
                        }
                        LegendGlyph::DottedLine(col) => {
                            for dx in [-6.0_f32, -2.0, 2.0, 6.0] {
                                p.circle_filled(egui::pos2(c.x + dx, c.y), 1.3, col);
                            }
                        }
                        LegendGlyph::ShadedBand(col) => {
                            p.rect(
                                rect.shrink2(egui::vec2(1.0, 2.0)),
                                CornerRadius::same(2),
                                col.gamma_multiply(0.32),
                                Stroke::new(1.0_f32, col),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    p.galley(
                        egui::pos2(
                            item_rect.left() + glyph_w + gap,
                            item_rect.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        pal.text_secondary,
                    );
                }
            });
        });
}

/// Vertical `ScrollArea` that automatically yields mouse-wheel events whenever the pointer hovers any scientific plot.
pub fn begin_plot_safe_scroll_area(ui: &egui::Ui) -> egui::ScrollArea {
    let id = egui::Id::new("cal72_hovering_any_plot");
    let hovering = ui.ctx().data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    ui.ctx().data_mut(|d| d.insert_temp(id, false));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .enable_scrolling(!hovering)
}

/// Configures an `egui_plot::Plot` with full independent 2D zoom, drag, axis-drag, and right-drag box-zoom,
/// without inner legend clutter.
pub fn interactive_plot(id_str: &'static str, nonce: u64) -> egui_plot::Plot<'static> {
    egui_plot::Plot::new((id_str, nonce))
        .allow_zoom([true, true])
        .allow_drag([true, true])
        .allow_boxed_zoom(true)
        .allow_scroll(false)
        .show_background(false)
        .show_grid([true, true])
}

/// Applies initial preset/custom `[X, Y]` bounds once per `nonce`, and enables direct mouse-wheel zoom
/// (`Wheel` = 2D zoom, `Shift+Wheel` = X-only zoom, `Alt+Wheel` = Y-only zoom) when hovering the plot.
pub fn apply_plot_zoom_and_preset_bounds(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    id_str: &'static str,
    nonce: u64,
    fallback_x: (f64, f64),
    fallback_y: (f64, f64),
    preset_x: Option<(f64, f64)>,
    preset_y: Option<(f64, f64)>,
) {
    if preset_x.is_some() || preset_y.is_some() {
        let init_key = egui::Id::new((id_str, "bounds_applied", nonce));
        let already = plot_ui
            .ctx()
            .data(|d| d.get_temp::<bool>(init_key).unwrap_or(false));
        if !already {
            let (mut x0, mut x1) = preset_x.unwrap_or(fallback_x);
            let (mut y0, mut y1) = preset_y.unwrap_or(fallback_y);
            if (x1 - x0).abs() < 1e-6 {
                x0 -= 0.5;
                x1 += 0.5;
            }
            if (y1 - y0).abs() < 1e-6 {
                y0 -= 0.5;
                y1 += 0.5;
            }
            if x1 < x0 {
                std::mem::swap(&mut x0, &mut x1);
            }
            if y1 < y0 {
                std::mem::swap(&mut y0, &mut y1);
            }
            plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max([x0, y0], [x1, y1]));
            plot_ui.ctx().data_mut(|d| d.insert_temp(init_key, true));
        }
    }

    if plot_ui.response().hovered() {
        let hover_id = egui::Id::new("cal72_hovering_any_plot");
        plot_ui.ctx().data_mut(|d| d.insert_temp(hover_id, true));

        let (scroll_y, modifiers) = plot_ui
            .ctx()
            .input(|i| (i.smooth_scroll_delta.y, i.modifiers));
        if !modifiers.ctrl && !modifiers.command && scroll_y.abs() > 0.1 {
            let b = plot_ui.plot_bounds();
            let min = b.min();
            let max = b.max();
            let span_x = max[0] - min[0];
            let span_y = max[1] - min[1];
            if span_x.is_finite() && span_y.is_finite() && span_x > 1e-12 && span_y > 1e-12 {
                let anchor = plot_ui
                    .pointer_coordinate()
                    .map(|p| [p.x, p.y])
                    .unwrap_or([(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5]);
                let factor = ((scroll_y as f64) * 0.0038).exp().clamp(0.72, 1.38);
                let sx = if modifiers.alt { 1.0 } else { 1.0 / factor };
                let sy = if modifiers.shift { 1.0 } else { 1.0 / factor };
                let nx0 = anchor[0] - (anchor[0] - min[0]) * sx;
                let nx1 = anchor[0] + (max[0] - anchor[0]) * sx;
                let ny0 = anchor[1] - (anchor[1] - min[1]) * sy;
                let ny1 = anchor[1] + (max[1] - anchor[1]) * sy;
                plot_ui
                    .set_plot_bounds(egui_plot::PlotBounds::from_min_max([nx0, ny0], [nx1, ny1]));
            }
        }
    }
}
