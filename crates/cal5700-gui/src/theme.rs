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
                top_bar_bg: Color32::from_rgb(7, 11, 18),
                top_bar_border: Color32::from_rgb(38, 52, 74),
                app_bg: Color32::from_rgb(10, 14, 22),
                rail_bg: Color32::from_rgb(14, 20, 31),
                card_bg: Color32::from_rgb(20, 28, 43),
                card_alt_bg: Color32::from_rgb(15, 22, 34),
                readout_bg: Color32::from_rgb(6, 9, 15),
                border: Color32::from_rgb(44, 60, 86),
                border_strong: Color32::from_rgb(86, 108, 140),
                text_primary: Color32::from_rgb(248, 250, 252),
                text_secondary: Color32::from_rgb(203, 213, 225),
                text_muted: Color32::from_rgb(148, 163, 184),
                accent: Color32::from_rgb(14, 145, 233),
                accent_soft_bg: Color32::from_rgb(17, 56, 94),
                source_digits: Color32::from_rgb(251, 191, 36), // Crisp amber calibrator OLED
                meter_digits: Color32::from_rgb(56, 224, 248),  // Crisp cyan 8.5-digit DMM VFD
                good: Color32::from_rgb(16, 185, 129),
                pass: Color32::from_rgb(14, 165, 233),
                weak: Color32::from_rgb(245, 158, 11),
                fail: Color32::from_rgb(249, 115, 22),
                bad: Color32::from_rgb(239, 68, 68),
                hv_danger: Color32::from_rgb(220, 38, 38),
            },
            ThemeMode::Light => Self {
                is_dark: false,
                // Deep slate-navy command bar even in Light Mode so top chrome never washes out!
                top_bar_bg: Color32::from_rgb(15, 23, 42),
                top_bar_border: Color32::from_rgb(51, 65, 85),
                // Distinct cool-steel canvas (#CBD5E1) so crisp white (#FFFFFF) cards pop cleanly!
                app_bg: Color32::from_rgb(207, 216, 228),
                rail_bg: Color32::from_rgb(222, 230, 240),
                card_bg: Color32::from_rgb(255, 255, 255),
                card_alt_bg: Color32::from_rgb(238, 243, 249),
                readout_bg: Color32::from_rgb(13, 19, 31),
                border: Color32::from_rgb(148, 163, 184),
                border_strong: Color32::from_rgb(71, 85, 105),
                text_primary: Color32::from_rgb(9, 14, 23),
                text_secondary: Color32::from_rgb(30, 41, 59),
                text_muted: Color32::from_rgb(71, 85, 105),
                accent: Color32::from_rgb(2, 106, 199),
                accent_soft_bg: Color32::from_rgb(212, 234, 252),
                source_digits: Color32::from_rgb(251, 191, 36),
                meter_digits: Color32::from_rgb(74, 232, 248),
                good: Color32::from_rgb(5, 122, 85),
                pass: Color32::from_rgb(2, 106, 199),
                weak: Color32::from_rgb(180, 83, 9),
                fail: Color32::from_rgb(194, 65, 12),
                bad: Color32::from_rgb(185, 28, 28),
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

    // Noninteractive strokes control plot gridlines and separators — keep crisp in both modes!
    visuals.widgets.noninteractive.bg_fill = pal.card_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(
        1.0_f32,
        if pal.is_dark {
            Color32::from_rgb(44, 60, 86)
        } else {
            Color32::from_rgb(162, 177, 196)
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
        .stroke(Stroke::new(1.1_f32, pal.border))
        .shadow(Shadow {
            offset: [0, 2],
            blur: 6,
            spread: 0,
            color: Color32::from_black_alpha(if pal.is_dark { 75 } else { 26 }),
        })
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(15, 12))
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
