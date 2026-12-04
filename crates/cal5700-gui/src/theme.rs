//! Switchable Crisp Light & High-Contrast Dark metrology themes, typography scale,
//! generous spacing, and semantic color tokens for `cal5700`.

use cal5700_core::SpecGrade;
use cal5700_transport::BusDirection;
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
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
            ThemeMode::Light => Self {
                is_dark: false,
                app_bg: Color32::from_rgb(243, 246, 250),
                rail_bg: Color32::from_rgb(232, 237, 244),
                card_bg: Color32::from_rgb(255, 255, 255),
                card_alt_bg: Color32::from_rgb(248, 250, 252),
                readout_bg: Color32::from_rgb(17, 24, 39), // Crisp dark instrument bezel in both modes!
                border: Color32::from_rgb(203, 213, 225),
                border_strong: Color32::from_rgb(148, 163, 184),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_secondary: Color32::from_rgb(51, 65, 85),
                text_muted: Color32::from_rgb(100, 116, 139),
                accent: Color32::from_rgb(2, 106, 199),
                accent_soft_bg: Color32::from_rgb(224, 242, 254),
                source_digits: Color32::from_rgb(74, 246, 158),
                meter_digits: Color32::from_rgb(94, 234, 248),
                good: Color32::from_rgb(21, 128, 61),
                pass: Color32::from_rgb(3, 105, 161),
                weak: Color32::from_rgb(180, 83, 9),
                fail: Color32::from_rgb(194, 65, 12),
                bad: Color32::from_rgb(185, 28, 28),
                hv_danger: Color32::from_rgb(204, 24, 24),
            },
            ThemeMode::Dark => Self {
                is_dark: true,
                app_bg: Color32::from_rgb(15, 21, 30),
                rail_bg: Color32::from_rgb(19, 26, 37),
                card_bg: Color32::from_rgb(25, 34, 48),
                card_alt_bg: Color32::from_rgb(20, 28, 40),
                readout_bg: Color32::from_rgb(10, 14, 20),
                border: Color32::from_rgb(51, 65, 85),
                border_strong: Color32::from_rgb(100, 116, 139),
                text_primary: Color32::from_rgb(241, 245, 249),
                text_secondary: Color32::from_rgb(203, 213, 225),
                text_muted: Color32::from_rgb(148, 163, 184),
                accent: Color32::from_rgb(14, 132, 212),
                accent_soft_bg: Color32::from_rgb(23, 49, 77),
                source_digits: Color32::from_rgb(74, 246, 158),
                meter_digits: Color32::from_rgb(94, 234, 248),
                good: Color32::from_rgb(22, 163, 74),
                pass: Color32::from_rgb(14, 132, 212),
                weak: Color32::from_rgb(217, 119, 6),
                fail: Color32::from_rgb(234, 88, 12),
                bad: Color32::from_rgb(220, 38, 38),
                hv_danger: Color32::from_rgb(220, 38, 38),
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
            Color32::from_rgb(96, 195, 250)
        } else {
            self.accent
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
                    Color32::from_rgb(126, 34, 206)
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
        FontId::new(20.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(14.5, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(14.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.5, FontFamily::Monospace),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(12.0, FontFamily::Proportional),
    );

    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.interact_size = egui::vec2(44.0, 30.0);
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
        Color32::from_rgb(12, 17, 25)
    } else {
        Color32::from_rgb(255, 255, 255)
    };
    visuals.faint_bg_color = pal.card_alt_bg;
    visuals.override_text_color = Some(pal.text_primary);
    visuals.selection.bg_fill = pal.accent_soft_bg;
    visuals.selection.stroke = Stroke::new(1.5_f32, pal.accent);

    visuals.widgets.noninteractive.bg_fill = pal.card_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = if pal.is_dark {
        Color32::from_rgb(33, 45, 63)
    } else {
        Color32::from_rgb(236, 241, 247)
    };
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = if pal.is_dark {
        Color32::from_rgb(45, 61, 84)
    } else {
        Color32::from_rgb(222, 232, 244)
    };
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.2_f32, pal.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, pal.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = pal.accent_soft_bg;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, pal.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.2_f32, pal.border_strong);

    style.visuals = visuals;
    ctx.set_style(style);
}

/// Reusable elevated card container with consistent border, corner radius, and padding.
pub fn card_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.card_bg)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(16, 14))
}

/// Pill badge helper for crisp status chips.
pub fn draw_pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(12.0).strong().color(fg));
        });
}
