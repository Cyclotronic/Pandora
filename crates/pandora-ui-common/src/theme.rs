//! Instrument-grade Obsidian Dark (default) & High-Contrast Studio Light themes,
//! tactile control styling, card elevation shadows, and semantic color tokens for `cal5700`.

use eframe::egui::{
    self, epaint::Shadow, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle,
    Visuals,
};
use pandora_core::SpecGrade;
use pandora_transport::BusDirection;
use serde::{Deserialize, Serialize};

/// Custom downward-only dropdown arrow icon painter for `egui::ComboBox::icon(...)` so
/// selector triangles never flip upward when resizing the window leaves less space below.
pub fn paint_downward_combo_icon(
    ui: &egui::Ui,
    rect: egui::Rect,
    widget_visuals: &egui::style::WidgetVisuals,
    _is_open: bool,
    _above_or_below: egui::AboveOrBelow,
) {
    let rect = egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(rect.width() * 0.7, rect.height() * 0.45),
    );
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(rect.left(), rect.top()),
            egui::pos2(rect.right(), rect.top()),
            egui::pos2(rect.center().x, rect.bottom()),
        ],
        widget_visuals.fg_stroke.color,
        egui::Stroke::NONE,
    ));
}

/// Builds an `egui::ComboBox` whose dropdown indicator always points downward regardless of
/// window height or resize position.
pub fn combo_box(id_salt: impl std::hash::Hash) -> egui::ComboBox {
    egui::ComboBox::from_id_salt(id_salt).icon(paint_downward_combo_icon)
}

/// Canonical uniform height (in logical points) for all interactive buttons and user value
/// controls (`Button`, `ComboBox`, `DragValue`, `TextEdit`) across all Pandora applications.
pub const UNIFORM_CONTROL_HEIGHT: f32 = 29.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// User-selectable visual theme for the top live instrument displays (VFD / LCD front-panel bezels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DisplayTheme {
    /// Classic vacuum fluorescent teal-green phosphor with warm amber auxiliary indicators.
    #[default]
    ClassicTealVfd,
    /// Warm late-80s HP / Datron amber-gold dot-matrix VFD / plasma look.
    HpAmberPlasma,
    /// Modern dark-lab telemetry with semantic gold source & cyan reference digits.
    ModernLab,
    /// Ultra-crisp high-contrast white/daylight LCD readout for bright bench lighting.
    HighContrastLcd,
}

impl DisplayTheme {
    pub const ALL: [Self; 4] = [
        Self::ClassicTealVfd,
        Self::HpAmberPlasma,
        Self::ModernLab,
        Self::HighContrastLcd,
    ];

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::ClassicTealVfd => "VFD: Teal",
            Self::HpAmberPlasma => "VFD: Amber",
            Self::ModernLab => "VFD: Cyan",
            Self::HighContrastLcd => "LCD: Crisp",
        }
    }

    pub const fn menu_label(self) -> &'static str {
        match self {
            Self::ClassicTealVfd => "Classic Teal VFD (5720A / Vacuum Phosphor)",
            Self::HpAmberPlasma => "HP Amber VFD / Plasma (3458A Warm Gold)",
            Self::ModernLab => "Modern Lab Telemetry (Gold Source / Cyan Meter)",
            Self::HighContrastLcd => "High-Contrast Daylight LCD",
        }
    }
}

/// Dedicated color tokens for the recessed front-panel VFD / LCD instrument displays.
#[derive(Debug, Clone, Copy)]
pub struct VfdPalette {
    pub bezel_bg: Color32,
    pub bezel_stroke: Color32,
    pub glass_bg: Color32,
    pub glass_stroke: Color32,
    pub divider: Color32,
    pub source_primary: Color32,
    pub meter_primary: Color32,
    pub secondary: Color32,
    pub label_muted: Color32,
    pub title_fg: Color32,
    pub tile_bg: Color32,
    pub tile_stroke: Color32,
    pub tile_active_bg: Color32,
    pub tile_active_stroke: Color32,
    pub tile_active_fg: Color32,
}

impl DisplayTheme {
    pub fn vfd_palette(self, app_pal: &Palette) -> VfdPalette {
        match self {
            Self::ClassicTealVfd => {
                if app_pal.is_dark {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(13, 18, 20),
                        bezel_stroke: Color32::from_rgb(56, 86, 84),
                        glass_bg: Color32::from_rgb(5, 14, 13),
                        glass_stroke: Color32::from_rgb(28, 72, 66),
                        divider: Color32::from_rgb(24, 62, 57),
                        source_primary: Color32::from_rgb(72, 255, 208),
                        meter_primary: Color32::from_rgb(86, 246, 255),
                        secondary: Color32::from_rgb(255, 198, 74),
                        label_muted: Color32::from_rgb(116, 168, 160),
                        title_fg: Color32::from_rgb(214, 236, 232),
                        tile_bg: Color32::from_rgb(9, 20, 19),
                        tile_stroke: Color32::from_rgb(30, 58, 55),
                        tile_active_bg: Color32::from_rgb(12, 46, 40),
                        tile_active_stroke: Color32::from_rgb(52, 211, 153),
                        tile_active_fg: Color32::from_rgb(167, 255, 228),
                    }
                } else {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(236, 246, 244),
                        bezel_stroke: Color32::from_rgb(45, 122, 114),
                        glass_bg: Color32::from_rgb(220, 238, 235),
                        glass_stroke: Color32::from_rgb(70, 138, 130),
                        divider: Color32::from_rgb(138, 184, 178),
                        source_primary: Color32::from_rgb(6, 78, 59),
                        meter_primary: Color32::from_rgb(12, 74, 110),
                        secondary: Color32::from_rgb(146, 64, 14),
                        label_muted: Color32::from_rgb(45, 88, 84),
                        title_fg: Color32::from_rgb(15, 39, 36),
                        tile_bg: Color32::from_rgb(228, 242, 240),
                        tile_stroke: Color32::from_rgb(120, 166, 160),
                        tile_active_bg: Color32::from_rgb(187, 247, 208),
                        tile_active_stroke: Color32::from_rgb(5, 122, 85),
                        tile_active_fg: Color32::from_rgb(6, 78, 59),
                    }
                }
            }
            Self::HpAmberPlasma => {
                if app_pal.is_dark {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(20, 16, 12),
                        bezel_stroke: Color32::from_rgb(96, 72, 42),
                        glass_bg: Color32::from_rgb(14, 9, 4),
                        glass_stroke: Color32::from_rgb(84, 56, 22),
                        divider: Color32::from_rgb(72, 48, 20),
                        source_primary: Color32::from_rgb(255, 184, 48),
                        meter_primary: Color32::from_rgb(255, 198, 82),
                        secondary: Color32::from_rgb(255, 226, 154),
                        label_muted: Color32::from_rgb(178, 146, 104),
                        title_fg: Color32::from_rgb(242, 226, 202),
                        tile_bg: Color32::from_rgb(22, 15, 9),
                        tile_stroke: Color32::from_rgb(68, 48, 26),
                        tile_active_bg: Color32::from_rgb(54, 34, 10),
                        tile_active_stroke: Color32::from_rgb(245, 158, 11),
                        tile_active_fg: Color32::from_rgb(254, 232, 168),
                    }
                } else {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(252, 245, 235),
                        bezel_stroke: Color32::from_rgb(168, 118, 52),
                        glass_bg: Color32::from_rgb(247, 236, 218),
                        glass_stroke: Color32::from_rgb(180, 128, 60),
                        divider: Color32::from_rgb(212, 178, 130),
                        source_primary: Color32::from_rgb(120, 53, 15),
                        meter_primary: Color32::from_rgb(146, 64, 14),
                        secondary: Color32::from_rgb(92, 44, 12),
                        label_muted: Color32::from_rgb(112, 80, 44),
                        title_fg: Color32::from_rgb(54, 32, 10),
                        tile_bg: Color32::from_rgb(244, 232, 214),
                        tile_stroke: Color32::from_rgb(196, 156, 104),
                        tile_active_bg: Color32::from_rgb(254, 243, 199),
                        tile_active_stroke: Color32::from_rgb(180, 83, 9),
                        tile_active_fg: Color32::from_rgb(120, 53, 15),
                    }
                }
            }
            Self::ModernLab => {
                if app_pal.is_dark {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(16, 20, 26),
                        bezel_stroke: Color32::from_rgb(72, 92, 120),
                        glass_bg: Color32::from_rgb(9, 13, 19),
                        glass_stroke: Color32::from_rgb(44, 62, 88),
                        divider: Color32::from_rgb(38, 52, 74),
                        source_primary: Color32::from_rgb(251, 191, 36),
                        meter_primary: Color32::from_rgb(56, 189, 248),
                        secondary: Color32::from_rgb(226, 232, 240),
                        label_muted: Color32::from_rgb(148, 163, 184),
                        title_fg: Color32::from_rgb(226, 232, 240),
                        tile_bg: Color32::from_rgb(15, 21, 30),
                        tile_stroke: Color32::from_rgb(44, 56, 74),
                        tile_active_bg: Color32::from_rgb(17, 46, 74),
                        tile_active_stroke: Color32::from_rgb(56, 189, 248),
                        tile_active_fg: Color32::from_rgb(224, 242, 254),
                    }
                } else {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(241, 246, 252),
                        bezel_stroke: Color32::from_rgb(90, 118, 152),
                        glass_bg: Color32::from_rgb(228, 238, 248),
                        glass_stroke: Color32::from_rgb(112, 138, 170),
                        divider: Color32::from_rgb(164, 184, 208),
                        source_primary: Color32::from_rgb(154, 52, 18),
                        meter_primary: Color32::from_rgb(3, 84, 166),
                        secondary: Color32::from_rgb(15, 23, 42),
                        label_muted: Color32::from_rgb(51, 65, 85),
                        title_fg: Color32::from_rgb(15, 23, 42),
                        tile_bg: Color32::from_rgb(234, 242, 250),
                        tile_stroke: Color32::from_rgb(148, 170, 196),
                        tile_active_bg: Color32::from_rgb(214, 234, 253),
                        tile_active_stroke: Color32::from_rgb(2, 106, 199),
                        tile_active_fg: Color32::from_rgb(7, 45, 92),
                    }
                }
            }
            Self::HighContrastLcd => {
                if app_pal.is_dark {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(16, 19, 24),
                        bezel_stroke: Color32::from_rgb(110, 126, 148),
                        glass_bg: Color32::from_rgb(7, 9, 12),
                        glass_stroke: Color32::from_rgb(82, 96, 116),
                        divider: Color32::from_rgb(64, 76, 94),
                        source_primary: Color32::WHITE,
                        meter_primary: Color32::from_rgb(240, 249, 255),
                        secondary: Color32::from_rgb(167, 243, 208),
                        label_muted: Color32::from_rgb(176, 190, 208),
                        title_fg: Color32::WHITE,
                        tile_bg: Color32::from_rgb(18, 22, 29),
                        tile_stroke: Color32::from_rgb(71, 85, 105),
                        tile_active_bg: Color32::from_rgb(20, 56, 44),
                        tile_active_stroke: Color32::from_rgb(74, 222, 128),
                        tile_active_fg: Color32::WHITE,
                    }
                } else {
                    VfdPalette {
                        bezel_bg: Color32::from_rgb(248, 250, 252),
                        bezel_stroke: Color32::from_rgb(71, 85, 105),
                        glass_bg: Color32::from_rgb(226, 236, 244),
                        glass_stroke: Color32::from_rgb(100, 116, 139),
                        divider: Color32::from_rgb(148, 163, 184),
                        source_primary: Color32::from_rgb(9, 14, 23),
                        meter_primary: Color32::from_rgb(7, 45, 92),
                        secondary: Color32::from_rgb(15, 23, 42),
                        label_muted: Color32::from_rgb(51, 65, 85),
                        title_fg: Color32::from_rgb(15, 23, 42),
                        tile_bg: Color32::from_rgb(238, 243, 249),
                        tile_stroke: Color32::from_rgb(148, 163, 184),
                        tile_active_bg: Color32::from_rgb(209, 250, 229),
                        tile_active_stroke: Color32::from_rgb(5, 122, 85),
                        tile_active_fg: Color32::from_rgb(6, 78, 59),
                    }
                }
            }
        }
    }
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
    pub plot_bg: Color32,
    pub plot_grid: Color32,
    pub cyan: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    /// High-contrast title color for all table and chart titles (#FFD700 dark / #0057B7 light).
    pub table_chart_title: Color32,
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
                top_bar_bg: Color32::from_rgb(18, 20, 23),
                top_bar_border: Color32::from_rgb(46, 52, 64),
                app_bg: Color32::from_rgb(18, 20, 23),
                rail_bg: Color32::from_rgb(22, 25, 31),
                card_bg: Color32::from_rgb(26, 29, 35),
                card_alt_bg: Color32::from_rgb(22, 25, 31),
                readout_bg: Color32::from_rgb(20, 23, 28),
                plot_bg: Color32::from_rgb(18, 20, 23),
                plot_grid: Color32::from_rgb(46, 52, 64),
                cyan: Color32::from_rgb(56, 189, 248),
                border: Color32::from_rgb(46, 52, 64),
                border_strong: Color32::from_rgb(90, 114, 148),
                text_primary: Color32::from_rgb(248, 250, 252),
                text_secondary: Color32::from_rgb(203, 213, 225),
                text_muted: Color32::from_rgb(148, 163, 184),
                table_chart_title: Color32::from_rgb(0xFF, 0xD7, 0x00),
                accent: Color32::from_rgb(14, 165, 233),
                accent_soft_bg: Color32::from_rgb(17, 48, 78),
                source_digits: Color32::from_rgb(251, 191, 36),
                meter_digits: Color32::from_rgb(56, 189, 248),
                good: Color32::from_rgb(52, 211, 153),
                pass: Color32::from_rgb(56, 189, 248),
                weak: Color32::from_rgb(251, 191, 36),
                fail: Color32::from_rgb(249, 115, 22),
                bad: Color32::from_rgb(248, 113, 113),
                hv_danger: Color32::from_rgb(248, 113, 113),
            },
            ThemeMode::Light => Self {
                is_dark: false,
                top_bar_bg: Color32::from_rgb(241, 245, 249),
                top_bar_border: Color32::from_rgb(148, 163, 184),
                // Cool steel-slate canvas (#CFD8E4) so bordered white (#FFFFFF) cards stand out sharply!
                app_bg: Color32::from_rgb(207, 216, 228),
                rail_bg: Color32::from_rgb(222, 230, 241),
                card_bg: Color32::from_rgb(255, 255, 255),
                card_alt_bg: Color32::from_rgb(238, 243, 249),
                readout_bg: Color32::from_rgb(248, 250, 252),
                plot_bg: Color32::from_rgb(255, 255, 255),
                plot_grid: Color32::from_rgb(233, 237, 244), // Subtle grid ~10% step below white plot_bg
                cyan: Color32::from_rgb(2, 132, 199),
                border: Color32::from_rgb(143, 161, 184),
                border_strong: Color32::from_rgb(71, 85, 105),
                text_primary: Color32::from_rgb(9, 14, 23),
                text_secondary: Color32::from_rgb(30, 41, 59),
                text_muted: Color32::from_rgb(71, 85, 105),
                table_chart_title: Color32::from_rgb(0x00, 0x57, 0xB7),
                accent: Color32::from_rgb(2, 106, 199),
                accent_soft_bg: Color32::from_rgb(214, 234, 253),
                source_digits: Color32::from_rgb(180, 83, 9),
                meter_digits: Color32::from_rgb(3, 105, 161),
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

    /// Returns high-contrast foreground text color (`Color32::WHITE` or near-black)
    /// against `bg` using sRGB relative luminance so colored buttons are always legible
    /// in both Dark and Light themes.
    pub fn contrast_fg(bg: Color32) -> Color32 {
        let to_lin = |c: u8| -> f32 {
            let s = c as f32 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        let lum = 0.2126 * to_lin(bg.r()) + 0.7152 * to_lin(bg.g()) + 0.0722 * to_lin(bg.b());
        if lum > 0.34 {
            Color32::from_rgb(12, 18, 28)
        } else {
            Color32::WHITE
        }
    }

    /// High-contrast emerald fill for primary Start / Run buttons (paired with `Color32::WHITE`).
    pub fn btn_start_fill(&self) -> Color32 {
        if self.is_dark {
            Color32::from_rgb(21, 128, 61)
        } else {
            Color32::from_rgb(5, 122, 85)
        }
    }

    /// High-contrast crimson fill for Stop / Emergency Reset buttons (paired with `Color32::WHITE`).
    pub fn btn_danger_fill(&self) -> Color32 {
        if self.is_dark {
            Color32::from_rgb(185, 28, 28)
        } else {
            Color32::from_rgb(198, 22, 22)
        }
    }

    /// High-contrast amber fill for Pause / Adjustment Run buttons (paired with `Color32::WHITE`).
    pub fn btn_warn_fill(&self) -> Color32 {
        Color32::from_rgb(180, 83, 9)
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

/// Smooth, feedback-compensated UI zoom controller for both multitouch pinch gestures
/// (e.g. Surface touchscreen) and desktop Ctrl+MouseWheel.
///
/// Why multitouch previously oscillated: `egui` computes `multi_touch().zoom_delta` in logical
/// points (`physical_px / pixels_per_point`). Calling `ctx.set_zoom_factor(new_zoom)` mid-pinch
/// immediately rescales logical touch coordinates by `old_zoom / new_zoom` on the next frame,
/// inverting `zoom_delta` into a rapid oscillation loop. Multiplying `raw_zoom_delta` by
/// `last_applied_ratio`, applying a finger-jitter deadzone, clamping per-frame step, and
/// smoothing via EMA eliminates oscillation completely and defers disk persistence until release.
#[derive(Debug, Clone)]
pub struct UiZoomController {
    target_zoom: f32,
    last_applied_ratio: f32,
    pinch_active: bool,
    pending_persist: bool,
}

impl Default for UiZoomController {
    fn default() -> Self {
        Self {
            target_zoom: 1.0,
            last_applied_ratio: 1.0,
            pinch_active: false,
            pending_persist: false,
        }
    }
}

impl UiZoomController {
    pub const MIN_ZOOM: f32 = 0.75;
    pub const MAX_ZOOM: f32 = 2.25;
    const PINCH_DEADZONE: f32 = 0.015;
    const PINCH_MAX_FRAME_STEP: f32 = 0.08;
    const PINCH_EMA_ALPHA: f32 = 0.25;
    const PINCH_APPLY_THRESHOLD: f32 = 0.008;

    /// Pure-math step for multitouch pinch updates (exposed for unit testing).
    pub fn step_multitouch(&mut self, raw_zoom_delta: f32, current_zoom: &mut f32) -> bool {
        if !self.pinch_active {
            self.pinch_active = true;
            self.target_zoom = *current_zoom;
            self.last_applied_ratio = 1.0;
        }
        let true_ratio = raw_zoom_delta * self.last_applied_ratio;
        self.last_applied_ratio = 1.0;

        if true_ratio.is_finite() && (true_ratio - 1.0).abs() >= Self::PINCH_DEADZONE {
            let clamped = true_ratio.clamp(
                1.0 - Self::PINCH_MAX_FRAME_STEP,
                1.0 + Self::PINCH_MAX_FRAME_STEP,
            );
            self.target_zoom = (self.target_zoom * clamped).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        }

        let smoothed = (*current_zoom + (self.target_zoom - *current_zoom) * Self::PINCH_EMA_ALPHA)
            .clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        if (smoothed - *current_zoom).abs() >= Self::PINCH_APPLY_THRESHOLD {
            let prev = (*current_zoom).max(0.1);
            self.last_applied_ratio = smoothed / prev;
            *current_zoom = smoothed;
            self.pending_persist = true;
            true
        } else {
            false
        }
    }

    /// Processes per-frame egui input and returns `(style_dirty, should_persist)`.
    pub fn update(&mut self, ctx: &egui::Context, current_zoom: &mut f32) -> (bool, bool) {
        let mut is_multitouch = false;
        let mut raw_zoom_delta = 1.0_f32;
        let mut ctrl_wheel_delta = 0.0_f32;

        ctx.input_mut(|i| {
            if let Some(mt) = i.multi_touch() {
                is_multitouch = true;
                raw_zoom_delta = mt.zoom_delta;
                i.smooth_scroll_delta.y = 0.0;
                i.raw_scroll_delta.y = 0.0;
            } else {
                let z = i.zoom_delta();
                if (z - 1.0).abs() > 0.002 {
                    ctrl_wheel_delta = (z - 1.0).clamp(-0.15, 0.15);
                    i.smooth_scroll_delta.y = 0.0;
                    i.raw_scroll_delta.y = 0.0;
                } else if (i.modifiers.ctrl || i.modifiers.command)
                    && i.raw_scroll_delta.y.abs() > 0.1
                {
                    ctrl_wheel_delta = (i.raw_scroll_delta.y / 480.0).clamp(-0.15, 0.15);
                    i.smooth_scroll_delta.y = 0.0;
                    i.raw_scroll_delta.y = 0.0;
                }
            }
        });

        if is_multitouch {
            let dirty = self.step_multitouch(raw_zoom_delta, current_zoom);
            return (dirty, false);
        }

        // Pinch gesture ended: reset compensation and flush deferred persistence once.
        self.last_applied_ratio = 1.0;
        let mut should_persist = false;
        if self.pinch_active {
            self.pinch_active = false;
            self.target_zoom = *current_zoom;
            if self.pending_persist {
                self.pending_persist = false;
                should_persist = true;
            }
        }

        if ctrl_wheel_delta.abs() > 0.001 {
            *current_zoom =
                (*current_zoom + ctrl_wheel_delta).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
            self.target_zoom = *current_zoom;
            return (true, true);
        }

        (false, should_persist)
    }
}

/// Default base UI body font size (pt) used when scaling `TextStyle` entries.
pub const DEFAULT_UI_FONT_SIZE: f32 = 13.5;
pub const UI_FONT_SIZE_MIN: f32 = 10.5;
pub const UI_FONT_SIZE_MAX: f32 = 20.0;

/// User-selectable primary UI font family.
///
/// System fonts are loaded safely from standard OS font directories with egui's built-in
/// fonts retained as fallbacks so technical Unicode glyphs (`µ`, `Ω`, `±`, `✓`, `≈`, `✕`)
/// always render cleanly.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum UiFontFamily {
    #[default]
    BuiltIn,
    SystemSans,
    Arial,
    Verdana,
    Tahoma,
    Monospace,
}

impl UiFontFamily {
    pub const ALL: [Self; 6] = [
        Self::BuiltIn,
        Self::SystemSans,
        Self::Arial,
        Self::Verdana,
        Self::Tahoma,
        Self::Monospace,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::BuiltIn => "Default (Built-in)",
            Self::SystemSans => "System Sans (Segoe UI / DejaVu)",
            Self::Arial => "Arial / Liberation Sans",
            Self::Verdana => "Verdana",
            Self::Tahoma => "Tahoma",
            Self::Monospace => "Monospace (Consolas / Courier)",
        }
    }

    /// Candidate system font file paths checked in order for this family.
    pub fn candidate_paths(self) -> &'static [&'static str] {
        match self {
            Self::BuiltIn => &[],
            Self::SystemSans => &[
                r"C:\Windows\Fonts\segoeui.ttf",
                "/System/Library/Fonts/Supplemental/Arial.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                "/usr/share/fonts/TTF/DejaVuSans.ttf",
            ],
            Self::Arial => &[
                r"C:\Windows\Fonts\arial.ttf",
                "/System/Library/Fonts/Supplemental/Arial.ttf",
                "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
            Self::Verdana => &[
                r"C:\Windows\Fonts\verdana.ttf",
                "/System/Library/Fonts/Supplemental/Verdana.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
            Self::Tahoma => &[
                r"C:\Windows\Fonts\tahoma.ttf",
                "/System/Library/Fonts/Supplemental/Tahoma.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
            Self::Monospace => &[
                r"C:\Windows\Fonts\consola.ttf",
                r"C:\Windows\Fonts\cour.ttf",
                "/System/Library/Fonts/Supplemental/Courier New.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
                "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            ],
        }
    }
}

/// Platform Unicode symbol fallback fonts appended to both Proportional and Monospace families
/// so metrology and UI symbols (`✓`, `✕`, `≈`, `↳`, `⏚`, `±`, `Ω`, `µ`, `°`, `→`) never render
/// as missing-glyph boxes (`▯`) on Windows, macOS, or Linux.
fn append_unicode_symbol_fallbacks(defs: &mut egui::FontDefinitions) {
    const FALLBACK_PATHS: &[(&str, &str)] = &[
        ("pandora_sym_seguisym", r"C:\Windows\Fonts\seguisym.ttf"),
        ("pandora_sym_segoeui", r"C:\Windows\Fonts\segoeui.ttf"),
        ("pandora_sym_cambria", r"C:\Windows\Fonts\cambria.ttc"),
        (
            "pandora_sym_apple_symbols",
            "/System/Library/Fonts/Apple Symbols.ttf",
        ),
        (
            "pandora_sym_dejavu_1",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ),
        (
            "pandora_sym_dejavu_2",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
        ),
        (
            "pandora_sym_noto_sym2",
            "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
        ),
    ];

    for (key, path) in FALLBACK_PATHS {
        if defs.font_data.contains_key(*key) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(path) {
            defs.font_data.insert(
                (*key).to_string(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            if let Some(prop) = defs.families.get_mut(&FontFamily::Proportional) {
                prop.push((*key).to_string());
            }
            if let Some(mono) = defs.families.get_mut(&FontFamily::Monospace) {
                mono.push((*key).to_string());
            }
        }
    }
}

/// Apply the user-selected UI font family to `ctx`.
///
/// Always keeps egui's built-in fonts and platform Unicode symbol fonts as fallbacks so
/// metrology and UI symbols render cleanly on every platform.
/// Returns `true` if the requested font (or built-in default) was applied, `false` if a system
/// font file could not be found and egui fell back to built-in defaults.
pub fn apply_ui_font(ctx: &egui::Context, family: UiFontFamily) -> bool {
    let mut defs = egui::FontDefinitions::default();
    if family == UiFontFamily::BuiltIn {
        append_unicode_symbol_fallbacks(&mut defs);
        ctx.set_fonts(defs);
        return true;
    }
    let mut applied = false;
    for path in family.candidate_paths() {
        if let Ok(bytes) = std::fs::read(path) {
            let key = format!("pandora_user_{family:?}");
            defs.font_data.insert(
                key.clone(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            if let Some(prop) = defs.families.get_mut(&FontFamily::Proportional) {
                prop.insert(0, key.clone());
            }
            if let Some(mono) = defs.families.get_mut(&FontFamily::Monospace) {
                if family == UiFontFamily::Monospace {
                    mono.insert(0, key);
                } else {
                    mono.push(key);
                }
            }
            applied = true;
            break;
        }
    }
    append_unicode_symbol_fallbacks(&mut defs);
    ctx.set_fonts(defs);
    applied
}

/// Configurable visual affordance for clickable buttons so interactive elements are
/// clearly distinguishable from static labels across all Pandora applications.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ButtonAffordanceStyle {
    /// Subtle low-visibility border around clickable buttons (default).
    #[default]
    SubtleBorder,
    /// Distinct tinted text label on clickable buttons without a prominent border.
    TintedLabel,
    /// Both a subtle low-visibility border and distinct tinted text label.
    BorderAndTint,
}

impl ButtonAffordanceStyle {
    pub const ALL: &'static [Self] = &[Self::SubtleBorder, Self::TintedLabel, Self::BorderAndTint];

    pub fn label(self) -> &'static str {
        match self {
            Self::SubtleBorder => "Subtle Border",
            Self::TintedLabel => "Tinted Text",
            Self::BorderAndTint => "Border + Tint",
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode, zoom: f32) {
    apply_theme_with_options(
        ctx,
        mode,
        zoom,
        DEFAULT_UI_FONT_SIZE,
        ButtonAffordanceStyle::default(),
    );
}

pub fn apply_theme_with_font_size(
    ctx: &egui::Context,
    mode: ThemeMode,
    zoom: f32,
    base_font_size: f32,
) {
    apply_theme_with_options(
        ctx,
        mode,
        zoom,
        base_font_size,
        ButtonAffordanceStyle::default(),
    );
}

pub fn apply_theme_with_options(
    ctx: &egui::Context,
    mode: ThemeMode,
    zoom: f32,
    base_font_size: f32,
    button_affordance: ButtonAffordanceStyle,
) {
    ctx.set_zoom_factor(zoom.clamp(0.75, 2.25));
    // Touchscreen-friendly single-tap responsiveness: raise the default click jitter tolerance
    // from egui's 6 pt to 11 pt (expanded to 20 pt whenever `Event::Touch` is active in `app.rs`)
    // so finger taps register on the first touch while preserving intentional 12+ pt mouse drags.
    ctx.options_mut(|opts| {
        opts.input_options.max_click_dist = 11.0;
        opts.input_options.max_click_duration = 0.8;
    });
    let pal = Palette::for_mode(mode);
    let body_sz = base_font_size.clamp(UI_FONT_SIZE_MIN, UI_FONT_SIZE_MAX);
    let font_scale = body_sz / DEFAULT_UI_FONT_SIZE;

    let mut style = (*ctx.style()).clone();
    style.interaction.interact_radius = 6.0;
    style.animation_time = 0.06;
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new((20.0 * font_scale).round(), FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(body_sz, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(body_sz, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new((12.5 * font_scale).max(9.5), FontFamily::Monospace),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new((12.0 * font_scale).max(9.0), FontFamily::Proportional),
    );

    style.spacing.scroll = egui::style::ScrollStyle::solid();
    style.spacing.scroll.floating = false;
    style.spacing.scroll.bar_width = 12.0;
    style.spacing.scroll.bar_inner_margin = 3.0;
    style.spacing.scroll.bar_outer_margin = 1.0;
    style.spacing.scroll.handle_min_length = 24.0;
    style.spacing.scroll.foreground_color = true;
    style.spacing.scroll.dormant_background_opacity = 0.55;
    style.spacing.scroll.active_background_opacity = 0.75;
    style.spacing.scroll.interact_background_opacity = 0.85;
    style.spacing.scroll.dormant_handle_opacity = 0.82;
    style.spacing.scroll.active_handle_opacity = 0.95;
    style.spacing.scroll.interact_handle_opacity = 1.0;

    style.spacing.item_spacing = egui::vec2(9.0, 7.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size = egui::vec2(42.0, UNIFORM_CONTROL_HEIGHT);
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

    visuals.button_frame = true;
    visuals.widgets.inactive.bg_fill = if pal.is_dark {
        Color32::from_rgb(36, 41, 50)
    } else {
        Color32::from_rgb(226, 234, 244)
    };
    visuals.widgets.inactive.weak_bg_fill = if pal.is_dark {
        Color32::from_rgb(26, 37, 55)
    } else {
        Color32::from_rgb(220, 229, 240)
    };
    let subtle_border_col = if pal.is_dark {
        Color32::from_rgba_unmultiplied(120, 148, 186, 130)
    } else {
        Color32::from_rgba_unmultiplied(88, 112, 144, 145)
    };
    let faint_border_col = if pal.is_dark {
        Color32::from_rgba_unmultiplied(72, 92, 122, 65)
    } else {
        Color32::from_rgba_unmultiplied(136, 154, 178, 80)
    };
    let tinted_btn_fg = if pal.is_dark {
        Color32::from_rgb(138, 206, 255)
    } else {
        Color32::from_rgb(12, 74, 158)
    };
    let (inactive_stroke, inactive_fg) = match button_affordance {
        ButtonAffordanceStyle::SubtleBorder => {
            (Stroke::new(1.0_f32, subtle_border_col), pal.text_primary)
        }
        ButtonAffordanceStyle::TintedLabel => {
            (Stroke::new(0.75_f32, faint_border_col), tinted_btn_fg)
        }
        ButtonAffordanceStyle::BorderAndTint => {
            (Stroke::new(1.0_f32, subtle_border_col), tinted_btn_fg)
        }
    };
    visuals.widgets.inactive.bg_stroke = inactive_stroke;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.1_f32, inactive_fg);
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
/// Non-finite (`NaN`/`Inf`) coordinates are stripped so invalid placeholder samples never poison
/// a decimation bucket or split a continuous plot trace.
pub fn decimate_minmax_pts(pts: &[[f64; 2]], max_buckets: usize) -> Vec<[f64; 2]> {
    let finite: Vec<[f64; 2]> = pts
        .iter()
        .copied()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .collect();
    if finite.len() <= max_buckets.saturating_mul(2) || max_buckets < 8 {
        return finite;
    }
    let chunk_sz = (finite.len() / max_buckets).max(2);
    let mut out = Vec::with_capacity(max_buckets * 2 + 2);
    for chunk in finite.chunks(chunk_sz) {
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
    if let Some(&last) = finite.last() {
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

/// Pill badge helper for crisp atomic status chips (never wraps mid-pill inside `horizontal_wrapped`).
/// Returns a high-contrast foreground color (dark ink or crisp white) for text rendered on `bg`
/// so badges and colored buttons remain readable across both Dark and Light themes.
pub fn contrast_fg_for(bg: Color32) -> Color32 {
    let r = bg.r() as f32 / 255.0;
    let g = bg.g() as f32 / 255.0;
    let b = bg.b() as f32 / 255.0;
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if lum > 0.45 {
        Color32::from_rgb(10, 15, 24)
    } else {
        Color32::WHITE
    }
}

pub fn draw_pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
    let eff_fg = if fg == Color32::WHITE {
        contrast_fg_for(bg)
    } else {
        fg
    };
    let font_id = egui::FontId::new(12.0, egui::FontFamily::Proportional);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font_id, eff_fg);
    let pad = egui::vec2(8.0, 3.0);
    let desired = galley.size() + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(5), bg);
        p.galley(rect.min + pad, galley, eff_fg);
    }
    resp
}

pub fn draw_outlined_pill(
    ui: &mut egui::Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    border: Color32,
) -> egui::Response {
    let font_id = egui::FontId::new(12.0, egui::FontFamily::Proportional);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font_id, fg);
    let pad = egui::vec2(8.0, 3.0);
    let desired = galley.size() + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same(5),
            bg,
            Stroke::new(1.2_f32, border),
            egui::StrokeKind::Inside,
        );
        p.galley(rect.min + pad, galley, fg);
    }
    resp
}

/// Segmented Front-Panel VFD `ON` / `OFF` toggle control for HP 3458A meters.
///
/// Directly reflects confirmed hardware `DISP?` state and displays an explicit `Pending...` or
/// `UNKNOWN` pill whenever an update is queued/in-flight or hardware state is unverified.
/// Returns `Some(new_blank_display)` (`false` = VFD ON, `true` = VFD OFF) when clicked.
pub fn draw_vfd_toggle(
    ui: &mut egui::Ui,
    pal: &Palette,
    blank_display: &mut bool,
    hardware_state: Option<pandora_instruments::Hp3458ADisplayState>,
    pending: bool,
    cycle_active: bool,
    hover_text: &str,
) -> Option<bool> {
    use pandora_instruments::Hp3458ADisplayState;

    let mut clicked_blank: Option<bool> = None;
    let confirmed_on = !pending
        && matches!(
            hardware_state,
            Some(Hp3458ADisplayState::On | Hp3458ADisplayState::Msg | Hp3458ADisplayState::Clr)
        );
    let confirmed_off = !pending && matches!(hardware_state, Some(Hp3458ADisplayState::Off));
    let desired_off = *blank_display;

    let (on_fill, on_fg, on_stroke) = if confirmed_on {
        let fg = if pal.is_dark {
            Color32::from_rgb(10, 24, 18)
        } else {
            Color32::WHITE
        };
        (pal.good, fg, Stroke::new(1.0_f32, pal.good))
    } else if !desired_off {
        let stroke_col = if pending { pal.weak } else { pal.border_strong };
        (
            pal.accent_soft_bg,
            pal.text_primary,
            Stroke::new(1.2_f32, stroke_col),
        )
    } else {
        (
            pal.card_alt_bg,
            pal.text_muted,
            Stroke::new(0.8_f32, pal.border),
        )
    };

    let (off_fill, off_fg, off_stroke) = if confirmed_off {
        let bg = if pal.is_dark {
            Color32::from_rgb(71, 85, 105)
        } else {
            Color32::from_rgb(51, 65, 85)
        };
        (bg, Color32::WHITE, Stroke::new(1.0_f32, pal.border_strong))
    } else if desired_off {
        let stroke_col = if pending { pal.weak } else { pal.border_strong };
        (
            pal.accent_soft_bg,
            pal.text_primary,
            Stroke::new(1.2_f32, stroke_col),
        )
    } else {
        (
            pal.card_alt_bg,
            pal.text_muted,
            Stroke::new(0.8_f32, pal.border),
        )
    };

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let on_btn = egui::Button::new(egui::RichText::new("ON").size(11.5).strong().color(on_fg))
            .fill(on_fill)
            .stroke(on_stroke)
            .corner_radius(CornerRadius {
                nw: 5,
                sw: 5,
                ne: 0,
                se: 0,
            })
            .min_size(egui::vec2(38.0, UNIFORM_CONTROL_HEIGHT));
        if ui.add(on_btn).on_hover_text(hover_text).clicked() {
            *blank_display = false;
            clicked_blank = Some(false);
        }

        let off_btn =
            egui::Button::new(egui::RichText::new("OFF").size(11.5).strong().color(off_fg))
                .fill(off_fill)
                .stroke(off_stroke)
                .corner_radius(CornerRadius {
                    nw: 0,
                    sw: 0,
                    ne: 5,
                    se: 5,
                })
                .min_size(egui::vec2(40.0, UNIFORM_CONTROL_HEIGHT));
        if ui.add(off_btn).on_hover_text(hover_text).clicked() {
            *blank_display = true;
            clicked_blank = Some(true);
        }

        ui.add_space(4.0);
        if pending {
            let lbl = if cycle_active {
                "Pending (cycle)..."
            } else {
                "Pending..."
            };
            draw_pill(ui, lbl, pal.weak, pal.card_alt_bg);
        } else {
            match hardware_state {
                None => {
                    draw_pill(ui, "UNKNOWN", pal.weak, pal.card_alt_bg);
                }
                Some(st @ (Hp3458ADisplayState::Msg | Hp3458ADisplayState::Clr)) => {
                    draw_pill(ui, st.short_label(), pal.good, pal.card_alt_bg);
                }
                Some(Hp3458ADisplayState::On | Hp3458ADisplayState::Off) => {}
            }
        }
    });

    clicked_blank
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
                ui.spacing_mut().interact_size.y = 16.0;
                for &(glyph, label) in entries {
                    let galley = ui.painter().layout_no_wrap(
                        label.to_string(),
                        egui::FontId::proportional(12.0),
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

/// Vertical `ScrollArea` that yields mouse-wheel events when hovering a scientific plot
/// while keeping the vertical scrollbar strictly within the scrolled panel's active zone.
pub fn begin_plot_safe_scroll_area(ui: &egui::Ui) -> egui::ScrollArea {
    let id = egui::Id::new("cal72_hovering_any_plot");
    let hovering = ui.ctx().data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    ui.ctx().data_mut(|d| d.insert_temp(id, false));
    let mut area = egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
        .enable_scrolling(!hovering);
    let avail_h = ui.available_height();
    if avail_h.is_finite() && avail_h > 1.0 {
        area = area.max_height(avail_h);
    }
    area
}

/// Returns a safe `TableBuilder::max_scroll_height` bounded strictly inside the current
/// `ui.available_height()` minus `header_and_chrome_px` so table scrollbars never extend
/// outside their active scrolled area.
pub fn bounded_table_scroll_height(
    ui: &egui::Ui,
    header_and_chrome_px: f32,
    min_h: f32,
    cap_h: Option<f32>,
) -> f32 {
    let avail = ui.available_height();
    let bounded = if avail.is_finite() {
        (avail - header_and_chrome_px).max(min_h)
    } else {
        cap_h.unwrap_or(320.0).max(min_h)
    };
    match cap_h {
        Some(cap) => bounded.min(cap.max(min_h)),
        None => bounded,
    }
}

/// Wraps an `egui_extras::TableBuilder` in a bounded horizontal `ScrollArea` while computing
/// a strictly bounded vertical `max_scroll_height` inside the current viewport.
///
/// This guarantees bidirectional (vertical + horizontal) scrolling whenever a table's columns
/// or rows exceed the available pane bounds:
/// - Headers remain sticky vertically inside `TableBuilder` while scrolling horizontally in
///   lockstep with their columns.
/// - Both scrollbars use `ScrollBarVisibility::VisibleWhenNeeded` and stay strictly inside
///   the active table zone without bleeding outside the pane.
/// - `drag_to_scroll(false)` preserves rectangular cell-range drag selection and column
///   resizing (`TableBuilder::resizable(true)`), while scrollbar thumb dragging and
///   Shift+mouse-wheel horizontal scrolling work seamlessly.
pub fn show_bidirectional_table<R>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    header_and_chrome_px: f32,
    min_h: f32,
    cap_h: Option<f32>,
    add_contents: impl FnOnce(&mut egui::Ui, f32) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let max_scroll_h = bounded_table_scroll_height(ui, header_and_chrome_px, min_h, cap_h);
    let avail_w = ui.available_width();
    let scope_id = ui.id().with(&id_salt);
    let mut area = egui::ScrollArea::horizontal()
        .id_salt(id_salt)
        .drag_to_scroll(false)
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    if avail_w.is_finite() && avail_w > 1.0 {
        area = area.max_width(avail_w);
    }
    area.show(ui, |ui| {
        ui.push_id(scope_id, |ui| add_contents(ui, max_scroll_h))
            .inner
    })
}

/// Wraps a tabular `egui::Grid` (or non-`TableBuilder` data table) in a bounded 2D
/// `egui::ScrollArea::both()` container with `VisibleWhenNeeded` scrollbars so both vertical
/// and horizontal scrolling engage automatically whenever content exceeds the viewport.
pub fn show_bidirectional_grid<R>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    header_and_chrome_px: f32,
    min_h: f32,
    cap_h: Option<f32>,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let max_h = bounded_table_scroll_height(ui, header_and_chrome_px, min_h, cap_h);
    let avail_w = ui.available_width();
    let mut area = egui::ScrollArea::both()
        .id_salt(id_salt)
        .drag_to_scroll(false)
        .auto_shrink([false, true])
        .max_height(max_h)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    if avail_w.is_finite() && avail_w > 1.0 {
        area = area.max_width(avail_w);
    }
    area.show(ui, add_contents)
}

/// Computes the clipped visible table body viewport and performs horizontal edge
/// auto-scrolling during `Grid` cell-range drag selection inside [`show_bidirectional_table`].
pub fn finish_bidirectional_table_grid<F>(
    ui: &mut egui::Ui,
    grid: &mut crate::grid::Grid<F>,
    scroll_out: &egui::scroll_area::ScrollAreaOutput<egui::scroll_area::ScrollAreaOutput<()>>,
) -> Option<usize>
where
    F: Fn(usize, usize) -> crate::grid::Cell,
{
    let viewport = scroll_out
        .inner
        .inner_rect
        .intersect(scroll_out.inner_rect)
        .intersect(ui.clip_rect());
    let newly_activated = grid.finish(ui, viewport);
    if grid.state.dragging && viewport.is_positive() {
        if let Some(pointer) = ui.ctx().pointer_interact_pos() {
            let dx = pointer.x - pointer.x.clamp(viewport.left(), viewport.right());
            if dx != 0.0 {
                let mut state = scroll_out.state;
                let step = dx.clamp(-400.0, 400.0) * 5.0 * ui.input(|i| i.stable_dt.min(0.05));
                state.offset.x = (state.offset.x + step)
                    .clamp(0.0, (scroll_out.content_size.x - viewport.width()).max(0.0));
                state.store(ui.ctx(), scroll_out.id);
                ui.ctx().request_repaint();
            }
        }
    }
    newly_activated
}

/// Draws compact inline controls for the real-time "Samples to settle" settling algorithm:
/// an Enabled/disabled toggle, the integer "Samples to settle" analysis window, and an
/// optional stability/drift threshold in ppm (`0 = auto` from reference detector uncertainty).
pub fn show_samples_to_settle_controls(
    ui: &mut egui::Ui,
    cfg: &mut pandora_core::SamplesToSettleConfig,
    interact: bool,
) {
    ui.add_enabled(
        interact,
        egui::Checkbox::new(&mut cfg.enabled, "Samples to settle"),
    )
    .on_hover_text(
        "Enable real-time settling detection: automatically stops collecting new samples for a point once the trailing analysis window reaches a flat response area with minimized linear drift",
    );
    ui.add_enabled(
        interact && cfg.enabled,
        egui::DragValue::new(&mut cfg.window_samples)
            .range(
                pandora_core::MIN_SAMPLES_TO_SETTLE_WINDOW
                    ..=pandora_core::MAX_SAMPLES_TO_SETTLE_WINDOW,
            )
            .suffix(" sa"),
    )
    .on_hover_text(
        "Number of trailing kept samples analyzed for flat stability and minimal linear drift",
    );
    let mut thr = cfg.threshold_ppm.unwrap_or(0.0);
    let resp = ui
        .add_enabled(
            interact && cfg.enabled,
            egui::DragValue::new(&mut thr)
                .speed(0.1)
                .range(0.0..=100_000.0)
                .fixed_decimals(2)
                .prefix("±")
                .suffix(" ppm"),
        )
        .on_hover_text(
            "Stability & linear-drift threshold in ppm (0 = automatic from reference detector short-term uncertainty)",
        );
    if resp.changed() {
        cfg.threshold_ppm = if thr > 0.0 { Some(thr) } else { None };
    }
}

/// Records the top content Y coordinate inside a `ScrollArea` so [`remaining_viewport_height`]
/// computes scroll-invariant remaining viewport height down to the bottom of the panel.
pub fn mark_scroll_content_origin(ui: &egui::Ui) {
    let id = egui::Id::new("cal72_scroll_origin_y");
    let top_y = ui.cursor().top();
    ui.ctx().data_mut(|d| d.insert_temp(id, top_y));
}

/// Returns the scroll-invariant remaining vertical height (`px`) from the current cursor position
/// down to the bottom of the active viewport (`clip_rect.height() - consumed_above`).
pub fn remaining_viewport_height(ui: &egui::Ui) -> f32 {
    let origin_id = egui::Id::new("cal72_scroll_origin_y");
    let origin_y = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(origin_id))
        .unwrap_or_else(|| ui.clip_rect().top());
    let consumed = (ui.cursor().top() - origin_y).max(0.0);
    let viewport_h = ui.clip_rect().height();
    if viewport_h.is_finite() && viewport_h > 80.0 {
        (viewport_h - consumed).max(0.0)
    } else {
        let avail = ui.available_height();
        if avail.is_finite() {
            avail.max(0.0)
        } else {
            600.0
        }
    }
}

/// Maximum absolute plot coordinate magnitude permitted before clamping extreme bounds.
pub const MAX_PLOT_ABS_COORD: f64 = 1e12;

/// Sanitizes a single plot axis interval `[lo, hi]` so extreme, inverted, non-finite, or
/// zero-span bounds remain finite, bounded within `±MAX_PLOT_ABS_COORD`, and non-degenerate.
pub fn sanitize_axis_bounds(
    mut lo: f64,
    mut hi: f64,
    default_lo: f64,
    default_hi: f64,
    clamp_non_negative: bool,
) -> (f64, f64) {
    if !lo.is_finite() || !hi.is_finite() {
        lo = default_lo;
        hi = default_hi;
    }
    if hi < lo {
        std::mem::swap(&mut lo, &mut hi);
    }
    lo = lo.clamp(-MAX_PLOT_ABS_COORD, MAX_PLOT_ABS_COORD);
    hi = hi.clamp(-MAX_PLOT_ABS_COORD, MAX_PLOT_ABS_COORD);
    if clamp_non_negative {
        lo = lo.max(0.0);
        hi = hi.max(lo);
    }
    let mag = lo.abs().max(hi.abs());
    let min_span = (mag * 1e-12).max(1e-6);
    if (hi - lo) < min_span {
        if clamp_non_negative {
            let expand = min_span.max(0.1);
            hi = (lo + expand).min(MAX_PLOT_ABS_COORD);
            lo = (hi - expand).max(0.0);
        } else {
            let expand = min_span.max(1.0);
            let half = expand * 0.5;
            let mid = (lo + hi) * 0.5;
            lo = (mid - half).max(-MAX_PLOT_ABS_COORD);
            hi = (lo + expand).min(MAX_PLOT_ABS_COORD);
            if (hi - lo) < expand {
                lo = (hi - expand).max(-MAX_PLOT_ABS_COORD);
            }
        }
    }
    (lo, hi)
}

/// Sanitizes a 2D `(x, y)` plot bounds pair for extreme, non-finite, inverted, or zero-span bounds.
pub fn sanitize_plot_bounds(
    x: (f64, f64),
    y: (f64, f64),
    clamp_x_non_negative: bool,
) -> ((f64, f64), (f64, f64)) {
    let sx = sanitize_axis_bounds(x.0, x.1, 0.0, 1.0, clamp_x_non_negative);
    let sy = sanitize_axis_bounds(y.0, y.1, -0.5, 0.5, false);
    (sx, sy)
}

/// Chooses the smallest clean 1-2-5 step size such that `span / step <= max_intervals`.
pub fn choose_125_step_for_max_intervals(span: f64, max_intervals: f64) -> f64 {
    if !span.is_finite() {
        return 1.0;
    }
    if span <= 0.0 {
        return 1e-15;
    }
    let divs = if max_intervals.is_finite() {
        max_intervals.max(1.0)
    } else {
        1.0
    };
    let min_step = (span / divs).max(1e-15);
    let exp10 = 10.0_f64.powf(min_step.log10().floor());
    if !exp10.is_finite() || exp10 <= 0.0 {
        return min_step.clamp(1e-15, f64::MAX);
    }
    for &mult in &[1.0, 2.0, 2.5, 5.0, 10.0] {
        let candidate = mult * exp10;
        if candidate.is_finite() && candidate + 1e-15 >= min_step {
            return candidate.max(1e-15);
        }
    }
    let fallback = 10.0 * exp10;
    if fallback.is_finite() && fallback > 0.0 {
        fallback.max(1e-15)
    } else {
        min_step.clamp(1e-15, f64::MAX)
    }
}

/// Computes dynamic Y-axis tick marks for a visible range `[lo, hi]` and rendered plot height:
/// - Always pins explicit boundary ticks at the bottom (`lo`) and top (`hi`) of the visible scale.
/// - Places evenly spaced 1-2-5 interior ticks adapted to `plot_height_px` so labels are dense
///   for the current window size without overlapping text.
/// - Suppresses any interior tick that falls within the minimum anti-overlap pitch of `lo` or `hi`.
/// - Optionally preserves `±spec_limit` ticks with priority over adjacent interior ticks.
pub fn compute_bounded_dynamic_y_ticks(
    lo: f64,
    hi: f64,
    plot_height_px: f32,
    spec_limit: Option<f64>,
) -> Vec<egui_plot::GridMark> {
    if !lo.is_finite() || !hi.is_finite() || hi <= lo {
        return Vec::new();
    }
    let half_span = (hi * 0.5 - lo * 0.5).abs();
    if !half_span.is_finite() {
        return Vec::new();
    }
    let raw_span = hi - lo;
    let span = if raw_span.is_finite() {
        raw_span.max(1e-12)
    } else {
        (half_span * 2.0).max(1e-12)
    };
    const MIN_LABEL_PITCH_PX: f64 = 26.0;
    let safe_h = if plot_height_px.is_finite() {
        plot_height_px.max(80.0) as f64
    } else {
        240.0
    };
    let h_px = (safe_h - 24.0).max(60.0);
    let max_intervals = (h_px / MIN_LABEL_PITCH_PX).floor().clamp(2.0, 24.0);
    let step = if span.is_finite() {
        choose_125_step_for_max_intervals(span, max_intervals)
    } else {
        choose_125_step_for_max_intervals(half_span, (max_intervals * 0.5).max(1.0))
    };
    if !step.is_finite() || step <= 0.0 {
        return Vec::new();
    }
    let edge_guard = if span.is_finite() {
        span * (MIN_LABEL_PITCH_PX / h_px) * 0.85
    } else {
        half_span * (MIN_LABEL_PITCH_PX / h_px) * 1.7
    };

    let mut marks = Vec::with_capacity(28);
    // Always include bottom and top boundary ticks.
    marks.push(egui_plot::GridMark {
        value: lo,
        step_size: step,
    });
    marks.push(egui_plot::GridMark {
        value: hi,
        step_size: step,
    });

    // Evenly spaced interior 1-2-5 ticks that do not collide with bottom/top boundary labels.
    let k_start_f = (lo / step).ceil();
    let k_end_f = (hi / step).floor();
    if k_start_f.is_finite() && k_end_f.is_finite() && k_end_f >= k_start_f {
        let count_f = k_end_f - k_start_f;
        if count_f.is_finite() && count_f <= 64.0 {
            let k_start = k_start_f as i64;
            let k_end = k_end_f as i64;
            for k in k_start..=k_end {
                let v = (k as f64) * step;
                let v_clean = if v.abs() < step * 1e-9 { 0.0 } else { v };
                if v_clean.is_finite() && (v_clean - lo) > edge_guard && (hi - v_clean) > edge_guard
                {
                    marks.push(egui_plot::GridMark {
                        value: v_clean,
                        step_size: step,
                    });
                }
            }
        }
    }

    // Preserve ±spec ticks on calibrator charts while never displacing bottom/top boundary ticks.
    if let Some(sp) = spec_limit.filter(|s| s.is_finite() && *s > 0.0) {
        let min_gap = edge_guard;
        for target in [-sp, sp] {
            if (target - lo) > min_gap && (hi - target) > min_gap {
                marks.retain(|m| {
                    let is_boundary = (m.value - lo).abs() <= half_span * 2e-9
                        || (m.value - hi).abs() <= half_span * 2e-9;
                    is_boundary || (m.value - target).abs() > min_gap
                });
                marks.push(egui_plot::GridMark {
                    value: target,
                    step_size: step,
                });
            }
        }
    }

    marks.sort_by(|a, b| a.value.total_cmp(&b.value));
    marks.truncate(32);
    marks
}

/// Height-aware Y-axis grid spacer that guarantees bottom/top boundary ticks and evenly spaced
/// non-overlapping interior ticks scaled to `plot_height_px`.
pub fn bounded_dynamic_y_grid_spacer(
    plot_height_px: f32,
    spec_limit: Option<f64>,
) -> impl Fn(egui_plot::GridInput) -> Vec<egui_plot::GridMark> + 'static {
    move |input: egui_plot::GridInput| {
        let (lo, hi) = input.bounds;
        let mut marks = compute_bounded_dynamic_y_ticks(lo, hi, plot_height_px, spec_limit);
        let min_visible_step = if input.base_step_size.is_finite() {
            input.base_step_size.abs() * 2.5
        } else {
            0.0
        };
        if min_visible_step.is_finite() {
            for m in &mut marks {
                if m.step_size < min_visible_step {
                    m.step_size = min_visible_step;
                }
            }
        }
        marks
    }
}

/// Precision-aware Y-axis tick formatter paired with [`bounded_dynamic_y_grid_spacer`].
pub fn bounded_dynamic_y_axis_formatter(
    spec_limit: Option<f64>,
) -> impl Fn(egui_plot::GridMark, &std::ops::RangeInclusive<f64>) -> String + 'static {
    move |mark: egui_plot::GridMark, range: &std::ops::RangeInclusive<f64>| {
        let v = mark.value;
        if !v.is_finite() {
            return String::new();
        }
        if let Some(sp) = spec_limit.filter(|s| s.is_finite() && *s > 0.0) {
            let tol = sp * 1e-5 + 1e-9;
            if (v - sp).abs() <= tol || (v + sp).abs() <= tol {
                if (sp - sp.round()).abs() < 1e-6 {
                    return format!("{v:+.0}");
                }
                let s3 = format!("{v:+.3}");
                let s2 = format!("{v:+.2}");
                if s3.ends_with('0') {
                    return s2;
                }
                return s3;
            }
        }
        let raw_span = range.end() - range.start();
        let span = if raw_span.is_finite() {
            raw_span.abs().max(1e-12)
        } else {
            ((range.end() * 0.5 - range.start() * 0.5).abs() * 2.0).max(1e-12)
        };
        let fine_step = choose_125_step_for_max_intervals(span, 24.0).max(1e-15);
        let ref_step = if mark.step_size.is_finite() && mark.step_size > 0.0 {
            mark.step_size.abs().min(fine_step).max(1e-15)
        } else {
            fine_step
        };
        if v.abs() < ref_step * 1e-6 {
            return "0".to_string();
        }
        if v.abs() >= 1e6 || (v.abs() > 0.0 && v.abs() < 1e-4 && span < 1e-3) {
            return format!("{v:.3e}");
        }
        let mut dec = (-ref_step.log10().floor()).clamp(0.0, 6.0) as usize;
        let step_scaled = ref_step * 10.0_f64.powi(dec as i32);
        if (step_scaled - step_scaled.round()).abs() > 0.05 && dec < 6 {
            dec += 1;
        }
        let scale = 10.0_f64.powi(dec as i32);
        let rounded = (v * scale).round() / scale;
        let eff_dec = if (v - rounded).abs() > ref_step * 0.05 && dec < 6 {
            (dec + 1).min(6)
        } else {
            dec
        };
        format!("{v:.eff_dec$}")
    }
}

/// Registers an optional linked X-axis group ID for a plot so per-graph Reset Zoom resets both
/// X and Y on the target graph while keeping the linked X-axis synchronized across sibling charts.
pub fn set_plot_x_link_group(ctx: &egui::Context, id_str: &str, group_id: egui::Id) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(("plot_x_link_group", id_str)), group_id));
}

/// Resets zoom and pan state for a single plot (clearing its `PlotMemory` and custom Y-zoom flag,
/// and resetting its X-zoom scope — which keeps linked X-axis charts synchronized).
pub fn reset_single_plot_zoom(
    ctx: &egui::Context,
    plot_resp_id: egui::Id,
    id_str: &str,
    nonce: u64,
) {
    ctx.memory_mut(|m| {
        m.data.remove::<egui_plot::PlotMemory>(plot_resp_id);
    });
    let x_scope: egui::Id = ctx
        .data(|d| d.get_temp::<egui::Id>(egui::Id::new(("plot_x_link_group", id_str))))
        .unwrap_or_else(|| egui::Id::new(id_str));
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new(("plot_user_zoom_y", id_str, nonce)), false);
        d.insert_temp(egui::Id::new(("plot_user_zoom_x", x_scope, nonce)), false);
        d.remove::<u64>(egui::Id::new(("plot_last_pass", id_str, nonce)));
        d.remove::<(f64, f64)>(egui::Id::new(("plot_linked_x_bounds", x_scope, nonce)));
    });
}

/// Renders a compact `↺` reset-zoom icon button in the top-right corner of a rendered zoomable
/// chart. Clicking it resets only the affected graph (both X and Y, keeping any linked X-axis in
/// sync with sibling charts). Returns `true` if clicked.
pub fn draw_plot_reset_zoom_button(
    ui: &mut egui::Ui,
    pal: &Palette,
    plot_resp: &egui::Response,
    id_str: &str,
    nonce: u64,
) -> bool {
    let r = plot_resp.rect;
    if r.width() < 44.0 || r.height() < 36.0 {
        return false;
    }
    let btn_size = egui::vec2(22.0, 20.0);
    let btn_rect = egui::Rect::from_min_size(
        egui::pos2(r.right() - btn_size.x - 6.0, r.top() + 6.0),
        btn_size,
    );
    let mut clicked = false;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(btn_rect)
            .id_salt(("plot_reset_zoom_btn", plot_resp.id)),
    );
    let btn = egui::Button::new(
        egui::RichText::new("↺")
            .size(12.5)
            .strong()
            .color(pal.text_primary),
    )
    .fill(pal.card_bg.gamma_multiply(0.88))
    .stroke(Stroke::new(1.0_f32, pal.border))
    .corner_radius(CornerRadius::same(4))
    .min_size(btn_size);
    if child
        .add_sized(btn_size, btn)
        .on_hover_text("Reset zoom & pan (this graph)")
        .clicked()
    {
        reset_single_plot_zoom(ui.ctx(), plot_resp.id, id_str, nonce);
        clicked = true;
    }
    clicked
}

/// Scopes subtle ~10%-luminosity plot grid lines (`pal.plot_grid`) and clean plot background (`pal.plot_bg`)
/// around `Plot::show` while keeping `fg_stroke` untouched so axis labels remain crisp.
pub fn with_subtle_plot_grid<R>(
    ui: &mut egui::Ui,
    pal: &Palette,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.scope(|ui| {
        let vis = ui.visuals_mut();
        vis.extreme_bg_color = pal.plot_bg;
        vis.widgets.noninteractive.bg_fill = pal.plot_bg;
        vis.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.plot_grid);
        add_contents(ui)
    })
    .inner
}

/// Draws a draggable bottom resize bar for a chart pane so the user can smoothly enlarge or shrink it
/// vertically. Double-clicking resets the height to `default_h` when `default_h` is `Some`.
pub fn chart_resize_handle_with_reset(
    ui: &mut egui::Ui,
    id_salt: &str,
    height: &mut f32,
    default_h: Option<f32>,
    min_h: f32,
    max_h: f32,
    pal: &Palette,
) {
    ui.push_id(id_salt, |ui| {
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 9.0),
            egui::Sense::click_and_drag(),
        );
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        if resp.double_clicked() {
            if let Some(def) = default_h {
                *height = def.clamp(min_h, max_h);
            }
        } else if resp.dragged() {
            *height = (*height + resp.drag_delta().y).clamp(min_h, max_h);
        }
        let color = if resp.dragged() {
            pal.accent
        } else if resp.hovered() {
            pal.text_secondary
        } else {
            pal.border
        };
        let cy = rect.center().y;
        let cx = rect.center().x;
        ui.painter().line_segment(
            [egui::pos2(cx - 28.0, cy), egui::pos2(cx + 28.0, cy)],
            Stroke::new(2.0_f32, color),
        );
        let tip = if default_h.is_some() {
            "Drag vertically to resize chart pane (double-click to reset height)"
        } else {
            "Drag vertically to resize chart pane"
        };
        resp.on_hover_text(tip);
    });
}

/// Draws a draggable bottom resize bar for a chart pane bound to an explicit `&mut f32` height.
pub fn chart_resize_handle(
    ui: &mut egui::Ui,
    id_salt: &str,
    height: &mut f32,
    min_h: f32,
    max_h: f32,
    pal: &Palette,
) {
    chart_resize_handle_with_reset(ui, id_salt, height, None, min_h, max_h, pal);
}

/// Reads the persisted vertical height for a resizable chart pane (or `default_h` on first render).
pub fn resizable_chart_height(
    ui: &egui::Ui,
    id_salt: &str,
    default_h: f32,
    min_h: f32,
    max_h: f32,
) -> f32 {
    let id = egui::Id::new(("pandora_resizable_chart_h", id_salt));
    ui.ctx()
        .data(|d| d.get_temp::<f32>(id))
        .unwrap_or(default_h)
        .clamp(min_h, max_h)
}

/// Draws a draggable bottom resize bar for a chart pane backed by `resizable_chart_height`.
pub fn resizable_chart_handle(
    ui: &mut egui::Ui,
    id_salt: &str,
    default_h: f32,
    min_h: f32,
    max_h: f32,
    pal: &Palette,
) {
    let id = egui::Id::new(("pandora_resizable_chart_h", id_salt));
    let mut h = resizable_chart_height(ui, id_salt, default_h, min_h, max_h);
    let prev = h;
    chart_resize_handle_with_reset(ui, id_salt, &mut h, Some(default_h), min_h, max_h, pal);
    if (h - prev).abs() > f32::EPSILON {
        ui.ctx().data_mut(|d| d.insert_temp(id, h));
    }
}

/// Configures an `egui_plot::Plot` with full independent 2D zoom, drag, axis-drag, and right-drag box-zoom,
/// disabling built-in 100%-opacity grid lines and free-space cursor crosshairs so ~10% subtle grid marks
/// and nearest-datapoint cursor snapping control the canvas cleanly.
pub fn interactive_plot(id_str: &'static str, nonce: u64) -> egui_plot::Plot<'static> {
    egui_plot::Plot::new((id_str, nonce))
        .allow_zoom([false, false])
        .allow_drag([false, false])
        .allow_boxed_zoom(true)
        .allow_scroll(false)
        .show_x(false)
        .show_y(false)
        .show_background(true)
        .show_grid([false, false])
}

/// Applies initial preset/custom `[X, Y]` bounds, and enables direct mouse-wheel zoom
/// (`Wheel` = Y-only zoom, `Shift+Wheel` = X-only zoom) when hovering the plot.
pub fn apply_plot_zoom_and_preset_bounds(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    id_str: &'static str,
    nonce: u64,
    fallback_x: (f64, f64),
    fallback_y: (f64, f64),
    preset_x: Option<(f64, f64)>,
    preset_y: Option<(f64, f64)>,
) {
    apply_plot_zoom_and_bounds_inner(
        plot_ui, id_str, nonce, fallback_x, fallback_y, preset_x, preset_y, false,
    );
}

/// Same as [`apply_plot_zoom_and_preset_bounds`] for elapsed-time X axes (`Days` / `Hours`),
/// guaranteeing X bounds originate at `>= 0.0` with no negative-day padding (`-5..-1` days).
pub fn update_and_draw_ab_delta_cursors(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    pal: &Palette,
    plot_id: &'static str,
    unit_y: &str,
    unit_x: &str,
    series_pts: &[[f64; 2]],
) -> Option<String> {
    let cx_a_id = egui::Id::new((plot_id, "cx_a"));
    let cx_b_id = egui::Id::new((plot_id, "cx_b"));

    let resp = plot_ui.response().clone();

    // Clear cursors on double right click
    if resp.double_clicked_by(egui::PointerButton::Secondary) {
        plot_ui.ctx().data_mut(|d| {
            d.remove::<f64>(cx_a_id);
            d.remove::<f64>(cx_b_id);
        });
    } else if resp.clicked_by(egui::PointerButton::Secondary)
        || resp.clicked_by(egui::PointerButton::Middle)
        || (resp.clicked() && plot_ui.ctx().input(|i| i.modifiers.ctrl))
    {
        if let Some(pos) = plot_ui.pointer_coordinate() {
            plot_ui.ctx().data_mut(|d| {
                let has_a = d.get_temp::<f64>(cx_a_id).is_some();
                let has_b = d.get_temp::<f64>(cx_b_id).is_some();

                if !has_a || (has_a && has_b) {
                    d.insert_temp(cx_a_id, pos.x);
                    d.remove::<f64>(cx_b_id);
                } else {
                    d.insert_temp(cx_b_id, pos.x);
                }
            });
        }
    }

    let cx_a = plot_ui.ctx().data(|d| d.get_temp::<f64>(cx_a_id));
    let cx_b = plot_ui.ctx().data(|d| d.get_temp::<f64>(cx_b_id));

    if let Some(x_a) = cx_a {
        plot_ui.vline(
            egui_plot::VLine::new(x_a)
                .color(pal.cyan)
                .width(1.5_f32)
                .name("A"),
        );
    }
    if let Some(x_b) = cx_b {
        plot_ui.vline(
            egui_plot::VLine::new(x_b)
                .color(pal.source_digits)
                .width(1.5_f32)
                .name("B"),
        );
    }

    if let (Some(x_a), Some(x_b)) = (cx_a, cx_b) {
        let x_min = x_a.min(x_b);
        let x_max = x_a.max(x_b);

        let mut y_min = f64::MAX;
        let mut y_max = f64::MIN;
        let mut n = 0;
        let mut sum_y = 0.0;

        let mut y_a = 0.0;
        let mut y_b = 0.0;
        let mut min_dist_a = f64::MAX;
        let mut min_dist_b = f64::MAX;

        for p in series_pts {
            if p[0] >= x_min && p[0] <= x_max {
                y_min = y_min.min(p[1]);
                y_max = y_max.max(p[1]);
                sum_y += p[1];
                n += 1;
            }

            let dist_a = (p[0] - x_a).abs();
            if dist_a < min_dist_a {
                min_dist_a = dist_a;
                y_a = p[1];
            }

            let dist_b = (p[0] - x_b).abs();
            if dist_b < min_dist_b {
                min_dist_b = dist_b;
                y_b = p[1];
            }
        }

        if n > 0 {
            let _mean_y = sum_y / (n as f64);
            let p_p = y_max - y_min;
            let dy = y_b - y_a;
            let dt = x_b - x_a;
            let rate = if dt.abs() > 1e-9 { dy / dt } else { 0.0 };

            let mut sum_sq = 0.0;
            let mean = sum_y / (n as f64);
            for p in series_pts {
                if p[0] >= x_min && p[0] <= x_max {
                    sum_sq += (p[1] - mean) * (p[1] - mean);
                }
            }
            let sigma = (sum_sq / (n as f64)).sqrt();

            return Some(format!(
                "Cursor Δ: Δt = {:.4} {}, ΔY = {:.4} {}, dY/dt = {:.4} {}/{}, σ = {:.4} {}, p-p = {:.4} {}",
                dt, unit_x, dy, unit_y, rate, unit_y, unit_x, sigma, unit_y, p_p, unit_y
            ));
        }
    }

    None
}

/// Same as [`apply_plot_zoom_and_preset_bounds`] for elapsed-time X axes (`Days` / `Hours`),
/// guaranteeing X bounds originate at `>= 0.0` with a hard stop at `0.0` (never dragging into negative time).
pub fn apply_time_plot_zoom_and_bounds(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    id_str: &'static str,
    nonce: u64,
    fallback_x: (f64, f64),
    fallback_y: (f64, f64),
    preset_x: Option<(f64, f64)>,
    preset_y: Option<(f64, f64)>,
) {
    apply_plot_zoom_and_bounds_inner(
        plot_ui, id_str, nonce, fallback_x, fallback_y, preset_x, preset_y, true,
    );
}

/// Applies zoom & preset bounds for any time-series plot honoring `GraphTimeAxisMode`:
/// in `Timestamp` mode, X bounds are Unix epoch seconds without clamping to `0.0`;
/// in `ElapsedSinceEpoch` mode, X bounds clamp at `>= 0.0` when data starts at or after epoch `0`.
#[allow(clippy::too_many_arguments)]
pub fn apply_time_axis_plot_zoom_and_bounds(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    id_str: &'static str,
    nonce: u64,
    mode: pandora_core::GraphTimeAxisMode,
    fallback_x: (f64, f64),
    fallback_y: (f64, f64),
    preset_x: Option<(f64, f64)>,
    preset_y: Option<(f64, f64)>,
) {
    let clamp_non_neg = mode.is_elapsed() && fallback_x.0 >= 0.0;
    apply_plot_zoom_and_bounds_inner(
        plot_ui,
        id_str,
        nonce,
        fallback_x,
        fallback_y,
        preset_x,
        preset_y,
        clamp_non_neg,
    );
}

/// Configures a time-series `egui_plot::Plot`'s X-axis label, grid spacer, and tick formatter
/// consistently for both `GraphTimeAxisMode::Timestamp` (adaptive UTC clock/calendar ticks)
/// and `GraphTimeAxisMode::ElapsedSinceEpoch` (adaptive engineering units `s`, `min`, `h`, `d`, `mo`).
pub fn configure_time_axis_plot(
    plot: egui_plot::Plot<'static>,
    mode: pandora_core::GraphTimeAxisMode,
    span_secs: f64,
    suffix: Option<&str>,
) -> egui_plot::Plot<'static> {
    let label = pandora_core::format_time_axis_label(mode, span_secs, suffix);
    match mode {
        pandora_core::GraphTimeAxisMode::Timestamp => plot
            .x_axis_label(label)
            .x_grid_spacer(|input| {
                let (ticks, step) =
                    pandora_core::choose_utc_timestamp_ticks(input.bounds.0, input.bounds.1, 6);
                ticks
                    .into_iter()
                    .map(|value| egui_plot::GridMark {
                        value,
                        step_size: step,
                    })
                    .collect()
            })
            .x_axis_formatter(|mark, range| {
                let vis_span = (range.end() - range.start()).abs().max(1.0);
                pandora_core::format_utc_timestamp_tick(mark.value, vis_span)
            }),
        pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => plot
            .x_axis_label(label)
            .x_grid_spacer(|input| {
                let (ticks, step, _, _) =
                    pandora_core::choose_elapsed_ticks(input.bounds.0, input.bounds.1, 7);
                ticks
                    .into_iter()
                    .map(|value| egui_plot::GridMark {
                        value,
                        step_size: step,
                    })
                    .collect()
            })
            .x_axis_formatter(|mark, range| {
                let vis_span = (range.end() - range.start()).abs().max(1.0);
                pandora_core::format_elapsed_tick(mark.value, vis_span)
            }),
    }
}

/// Renders a compact segmented `[ Elapsed | Timestamp ]` toggle for switching all time-series
/// graph X-axes between elapsed time since active epoch (default) and record UTC timestamps.
/// Returns `true` if the operator changed the mode.
pub fn show_time_axis_mode_segmented(
    mode: &mut pandora_core::GraphTimeAxisMode,
    ui: &mut egui::Ui,
    pal: &Palette,
) -> bool {
    let mut changed = false;
    let is_ts = mode.is_timestamp();
    egui::Frame::NONE
        .fill(if pal.is_dark {
            Color32::from_rgb(18, 24, 36)
        } else {
            Color32::from_rgb(226, 232, 240)
        })
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(3, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let el_btn = egui::Button::new(
                    egui::RichText::new(if !is_ts { "● Elapsed" } else { "Elapsed" })
                        .size(11.5)
                        .strong()
                        .color(if !is_ts {
                            Color32::WHITE
                        } else {
                            pal.text_secondary
                        }),
                )
                .fill(if !is_ts {
                    Color32::from_rgb(2, 132, 199)
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(if !is_ts {
                    Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248))
                } else {
                    Stroke::NONE
                })
                .corner_radius(CornerRadius::same(4));
                let el_r = ui.add(el_btn).on_hover_text(
                    "Plot time-series X-axis as elapsed time since active epoch origin (default; s / min / h / d / mo)",
                );
                if el_r.clicked() && is_ts {
                    *mode = pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch;
                    changed = true;
                }

                let ts_btn = egui::Button::new(
                    egui::RichText::new(if is_ts { "● Timestamp" } else { "Timestamp" })
                        .size(11.5)
                        .strong()
                        .color(if is_ts {
                            Color32::WHITE
                        } else {
                            pal.text_secondary
                        }),
                )
                .fill(if is_ts {
                    Color32::from_rgb(2, 132, 199)
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(if is_ts {
                    Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248))
                } else {
                    Stroke::NONE
                })
                .corner_radius(CornerRadius::same(4));
                let ts_r = ui.add(ts_btn).on_hover_text(
                    "Plot time-series X-axis by each record's absolute UTC timestamp",
                );
                if ts_r.clicked() && !is_ts {
                    *mode = pandora_core::GraphTimeAxisMode::Timestamp;
                    changed = true;
                }
            });
        });
    changed
}

/// Which extreme tick mark of a 2D chart axis is being locked or edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AxisExtreme {
    XMin,
    XMax,
    YMin,
    YMax,
}

impl AxisExtreme {
    pub const ALL: [Self; 4] = [Self::XMin, Self::XMax, Self::YMin, Self::YMax];

    pub fn label(self) -> &'static str {
        match self {
            Self::XMin => "X Min",
            Self::XMax => "X Max",
            Self::YMin => "Y Min",
            Self::YMax => "Y Max",
        }
    }
}

/// Per-chart user-locked axis boundary limits entered via right-click or touch double-tap on
/// extreme tick marks. Clearing a value (`None`) returns that bound to normal automatic scaling.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisBoundLocks {
    pub x_min: Option<f64>,
    pub x_max: Option<f64>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
}

impl AxisBoundLocks {
    pub fn is_empty(&self) -> bool {
        self.x_min.is_none() && self.x_max.is_none() && self.y_min.is_none() && self.y_max.is_none()
    }

    pub fn has_x_lock(&self) -> bool {
        self.x_min.is_some() || self.x_max.is_some()
    }

    pub fn has_y_lock(&self) -> bool {
        self.y_min.is_some() || self.y_max.is_some()
    }

    pub fn get(&self, extreme: AxisExtreme) -> Option<f64> {
        match extreme {
            AxisExtreme::XMin => self.x_min,
            AxisExtreme::XMax => self.x_max,
            AxisExtreme::YMin => self.y_min,
            AxisExtreme::YMax => self.y_max,
        }
    }

    pub fn set(&mut self, extreme: AxisExtreme, val: Option<f64>) {
        match extreme {
            AxisExtreme::XMin => self.x_min = val,
            AxisExtreme::XMax => self.x_max = val,
            AxisExtreme::YMin => self.y_min = val,
            AxisExtreme::YMax => self.y_max = val,
        }
    }

    /// Applies optional min/max locks to a single axis `(auto_min, auto_max)`, guaranteeing
    /// finite strictly increasing bounds (`lo < hi`).
    pub fn apply_to_axis(
        auto_min: f64,
        auto_max: f64,
        lock_min: Option<f64>,
        lock_max: Option<f64>,
    ) -> (f64, f64) {
        let fallback_span = if auto_min.is_finite() && auto_max.is_finite() {
            (auto_max - auto_min).abs().max(1e-6)
        } else {
            1.0
        };
        match (
            lock_min.filter(|v| v.is_finite()),
            lock_max.filter(|v| v.is_finite()),
        ) {
            (Some(lo), Some(hi)) => {
                if (hi - lo).abs() < 1e-12 {
                    let pad = lo.abs().max(1.0) * 0.05;
                    (lo - pad, lo + pad)
                } else if lo < hi {
                    (lo, hi)
                } else {
                    (hi, lo)
                }
            }
            (Some(lo), None) => {
                let hi = if auto_max.is_finite() && auto_max > lo {
                    auto_max
                } else {
                    lo + fallback_span
                };
                (lo, hi)
            }
            (None, Some(hi)) => {
                let lo = if auto_min.is_finite() && auto_min < hi {
                    auto_min
                } else {
                    hi - fallback_span
                };
                (lo, hi)
            }
            (None, None) => (auto_min, auto_max),
        }
    }

    /// Applies any locked X/Y extremes to `(x, y)` bounds.
    pub fn apply_to_bounds(&self, x: (f64, f64), y: (f64, f64)) -> ((f64, f64), (f64, f64)) {
        (
            Self::apply_to_axis(x.0, x.1, self.x_min, self.x_max),
            Self::apply_to_axis(y.0, y.1, self.y_min, self.y_max),
        )
    }
}

/// Parses user text from an extreme tick-mark editor:
/// - Empty / whitespace-only string -> `Ok(None)` (removes lock, restores automatic scaling)
/// - Finite floating-point value -> `Ok(Some(v))` (locks axis extreme to `v`)
/// - Invalid / NaN / Infinity -> `Err(...)`
pub fn parse_axis_lock_input(raw: &str) -> Result<Option<f64>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(Some(v)),
        _ => Err("Enter a finite number, or clear to unlock"),
    }
}

fn axis_locks_data_id(plot_key_id: egui::Id) -> egui::Id {
    egui::Id::new(("pandora_axis_bound_locks", plot_key_id))
}

pub fn get_axis_bound_locks(ctx: &egui::Context, plot_key_id: egui::Id) -> AxisBoundLocks {
    ctx.data(|d| {
        d.get_temp::<AxisBoundLocks>(axis_locks_data_id(plot_key_id))
            .unwrap_or_default()
    })
}

pub fn set_axis_bound_locks(ctx: &egui::Context, plot_key_id: egui::Id, locks: AxisBoundLocks) {
    let key = axis_locks_data_id(plot_key_id);
    ctx.data_mut(|d| {
        if locks.is_empty() {
            d.remove::<AxisBoundLocks>(key);
        } else {
            d.insert_temp(key, locks);
        }
    });
}

#[derive(Clone, Debug)]
struct ActiveAxisLockEditor {
    plot_key_id: egui::Id,
    extreme: AxisExtreme,
    buf: String,
    anchor: egui::Pos2,
    error: Option<&'static str>,
    just_opened: bool,
}

#[derive(Clone, Copy, Debug)]
struct ExtremeTapRecord {
    plot_key_id: egui::Id,
    extreme: AxisExtreme,
    time: f64,
    pos: egui::Pos2,
}

fn axis_extreme_hit_rects(frame: egui::Rect) -> [(AxisExtreme, egui::Rect); 4] {
    let y_left = frame.left() - 78.0;
    let y_right = frame.left() + 8.0;
    let x_top = frame.bottom() - 4.0;
    let x_bottom = frame.bottom() + 36.0;
    let mid_x = frame.center().x;

    let y_max = egui::Rect::from_min_max(
        egui::pos2(y_left, frame.top() - 10.0),
        egui::pos2(y_right, (frame.top() + 26.0).min(frame.center().y - 2.0)),
    );
    let y_min = egui::Rect::from_min_max(
        egui::pos2(y_left, (frame.bottom() - 26.0).max(frame.center().y + 2.0)),
        egui::pos2(y_right, frame.bottom() + 4.0),
    );
    let x_min = egui::Rect::from_min_max(
        egui::pos2(frame.left() + 8.0, x_top),
        egui::pos2((frame.left() + 88.0).min(mid_x - 4.0), x_bottom),
    );
    let x_max = egui::Rect::from_min_max(
        egui::pos2((frame.right() - 88.0).max(mid_x + 4.0), x_top),
        egui::pos2(frame.right() + 12.0, x_bottom),
    );
    [
        (AxisExtreme::YMax, y_max),
        (AxisExtreme::YMin, y_min),
        (AxisExtreme::XMin, x_min),
        (AxisExtreme::XMax, x_max),
    ]
}

fn format_axis_lock_value(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    let clean = if v == 0.0 { 0.0 } else { v };
    if clean.abs() >= 1e6 || (clean != 0.0 && clean.abs() < 1e-4) {
        format!("{clean:.6e}")
    } else {
        let s = format!("{clean:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn current_extreme_value(bounds: ([f64; 2], [f64; 2]), extreme: AxisExtreme) -> f64 {
    match extreme {
        AxisExtreme::XMin => bounds.0[0],
        AxisExtreme::XMax => bounds.1[0],
        AxisExtreme::YMin => bounds.0[1],
        AxisExtreme::YMax => bounds.1[1],
    }
}

/// Renders interactive hit-zones, visual lock indicators, and the inline floating editor for
/// right-click or touch double-tap extreme tick-mark axis locking on any `egui_plot` chart.
pub fn show_axis_extreme_lock_overlay(
    ctx: &egui::Context,
    plot_key_id: egui::Id,
    frame: egui::Rect,
    bounds_min: [f64; 2],
    bounds_max: [f64; 2],
) {
    if !frame.is_finite() || frame.width() < 24.0 || frame.height() < 24.0 {
        return;
    }
    let is_dark = ctx.style().visuals.dark_mode;
    let accent = if is_dark {
        Color32::from_rgb(56, 189, 248)
    } else {
        Color32::from_rgb(2, 132, 199)
    };
    let hover_fill = if is_dark {
        Color32::from_rgba_unmultiplied(56, 189, 248, 34)
    } else {
        Color32::from_rgba_unmultiplied(2, 132, 199, 28)
    };
    let lock_fill = if is_dark {
        Color32::from_rgba_unmultiplied(245, 158, 11, 46)
    } else {
        Color32::from_rgba_unmultiplied(217, 119, 6, 36)
    };
    let lock_stroke = if is_dark {
        Color32::from_rgb(251, 191, 36)
    } else {
        Color32::from_rgb(180, 83, 9)
    };

    let mut locks = get_axis_bound_locks(ctx, plot_key_id);
    let rects = axis_extreme_hit_rects(frame);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new(("pandora_axis_lock_overlay", plot_key_id)),
    ));

    let editor_id = egui::Id::new("pandora_active_axis_lock_editor");
    let tap_id = egui::Id::new("pandora_axis_lock_last_tap");

    let (hover_pos, secondary_click_pos, double_click_pos, primary_release_pos, now) =
        ctx.input(|i| {
            let latest = i.pointer.latest_pos();
            let interact = i.pointer.interact_pos();
            let sec = if i.pointer.secondary_clicked() {
                interact.or(latest)
            } else {
                None
            };
            let dbl = if i
                .pointer
                .button_double_clicked(egui::PointerButton::Primary)
            {
                interact.or(latest)
            } else {
                None
            };
            let touch_release = i.events.iter().find_map(|ev| match ev {
                egui::Event::Touch {
                    phase: egui::TouchPhase::End,
                    pos,
                    ..
                } => Some(*pos),
                _ => None,
            });
            (latest, sec, dbl, touch_release, i.time)
        });

    let mut trigger: Option<(AxisExtreme, egui::Rect)> = None;
    let mut hovered_extreme: Option<(AxisExtreme, egui::Rect)> = None;

    for (extreme, rect) in rects {
        if let Some(hp) = hover_pos {
            if rect.contains(hp) {
                hovered_extreme = Some((extreme, rect));
            }
        }
        if let Some(pos) = secondary_click_pos {
            if rect.contains(pos) {
                trigger = Some((extreme, rect));
            }
        }
        if trigger.is_none() {
            if let Some(pos) = double_click_pos {
                if rect.contains(pos) {
                    trigger = Some((extreme, rect));
                }
            }
        }
        if trigger.is_none() {
            if let Some(pos) = primary_release_pos {
                if rect.contains(pos) {
                    let prev = ctx.data(|d| d.get_temp::<ExtremeTapRecord>(tap_id));
                    if let Some(prev) = prev {
                        if prev.plot_key_id == plot_key_id
                            && prev.extreme == extreme
                            && (now - prev.time) <= 0.45
                            && prev.pos.distance(pos) <= 28.0
                        {
                            trigger = Some((extreme, rect));
                            ctx.data_mut(|d| d.remove::<ExtremeTapRecord>(tap_id));
                        } else {
                            ctx.data_mut(|d| {
                                d.insert_temp(
                                    tap_id,
                                    ExtremeTapRecord {
                                        plot_key_id,
                                        extreme,
                                        time: now,
                                        pos,
                                    },
                                );
                            });
                        }
                    } else {
                        ctx.data_mut(|d| {
                            d.insert_temp(
                                tap_id,
                                ExtremeTapRecord {
                                    plot_key_id,
                                    extreme,
                                    time: now,
                                    pos,
                                },
                            );
                        });
                    }
                }
            }
        }

        // Paint persistent lock indicator on locked extremes and subtle hover affordance
        let is_locked = locks.get(extreme).is_some();
        let is_hovered = hovered_extreme.is_some_and(|(e, _)| e == extreme);
        if is_locked {
            painter.rect(
                rect.shrink(1.0),
                CornerRadius::same(3),
                lock_fill,
                Stroke::new(1.2_f32, lock_stroke),
                egui::StrokeKind::Inside,
            );
        } else if is_hovered {
            painter.rect(
                rect.shrink(1.0),
                CornerRadius::same(3),
                hover_fill,
                Stroke::new(1.0_f32, accent),
                egui::StrokeKind::Inside,
            );
        }
    }

    if let Some((extreme, _rect)) = hovered_extreme {
        let cur_val = locks
            .get(extreme)
            .unwrap_or_else(|| current_extreme_value((bounds_min, bounds_max), extreme));
        let status = if locks.get(extreme).is_some() {
            format!(
                "{} LOCKED = {} — Right-click or double-tap to edit/unlock",
                extreme.label(),
                format_axis_lock_value(cur_val)
            )
        } else {
            format!(
                "{} = {} — Right-click or double-tap to lock axis bound",
                extreme.label(),
                format_axis_lock_value(cur_val)
            )
        };
        egui::show_tooltip_at_pointer(
            ctx,
            egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::new(("pandora_axis_lock_tip", plot_key_id, extreme)),
            ),
            egui::Id::new(("pandora_axis_lock_tip_id", plot_key_id, extreme)),
            |ui| {
                ui.label(egui::RichText::new(status).size(11.5));
            },
        );
    }

    if let Some((extreme, rect)) = trigger {
        let init_val = locks
            .get(extreme)
            .unwrap_or_else(|| current_extreme_value((bounds_min, bounds_max), extreme));
        let screen = ctx.screen_rect();
        let anchor = egui::pos2(
            rect.center()
                .x
                .clamp(screen.left() + 8.0, (screen.right() - 230.0).max(8.0)),
            rect.center()
                .y
                .clamp(screen.top() + 8.0, (screen.bottom() - 108.0).max(8.0)),
        );
        ctx.data_mut(|d| {
            d.insert_temp(
                editor_id,
                ActiveAxisLockEditor {
                    plot_key_id,
                    extreme,
                    buf: format_axis_lock_value(init_val),
                    anchor,
                    error: None,
                    just_opened: true,
                },
            );
        });
    }

    // Render inline editor popup if active for this chart
    let active_editor = ctx
        .data(|d| d.get_temp::<ActiveAxisLockEditor>(editor_id))
        .filter(|ed| ed.plot_key_id == plot_key_id);
    if let Some(mut ed) = active_editor {
        let mut close_editor = false;
        let mut commit_requested = false;
        let mut unlock_requested = false;

        egui::Area::new(egui::Id::new((
            "pandora_axis_lock_editor_area",
            plot_key_id,
            ed.extreme,
        )))
        .order(egui::Order::Foreground)
        .fixed_pos(ed.anchor)
        .show(ctx, |ui| {
            let pal = Palette::for_mode(if is_dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            });
            egui::Frame::popup(ui.style())
                .fill(pal.card_bg)
                .stroke(Stroke::new(1.2_f32, accent))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(205.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("Lock {} Bound", ed.extreme.label()))
                                .strong()
                                .size(12.0),
                        );
                    });
                    ui.label(
                        egui::RichText::new("Enter value, or leave blank to auto-scale")
                            .size(10.5)
                            .color(pal.text_secondary),
                    );
                    let te_resp = ui.add(
                        egui::TextEdit::singleline(&mut ed.buf)
                            .desired_width(185.0)
                            .hint_text("blank = auto"),
                    );
                    if ed.just_opened {
                        te_resp.request_focus();
                        ed.just_opened = false;
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close_editor = true;
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        commit_requested = true;
                    }
                    if let Some(err) = ed.error {
                        ui.label(egui::RichText::new(err).size(10.5).color(pal.bad));
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("Apply").clicked() {
                            commit_requested = true;
                        }
                        if ui.small_button("Unlock").clicked() {
                            unlock_requested = true;
                        }
                        if ui.small_button("Cancel").clicked() {
                            close_editor = true;
                        }
                    });
                });
        });

        if unlock_requested {
            locks.set(ed.extreme, None);
            set_axis_bound_locks(ctx, plot_key_id, locks);
            close_editor = true;
        } else if commit_requested {
            match parse_axis_lock_input(&ed.buf) {
                Ok(opt_val) => {
                    locks.set(ed.extreme, opt_val);
                    set_axis_bound_locks(ctx, plot_key_id, locks);
                    close_editor = true;
                }
                Err(msg) => {
                    ed.error = Some(msg);
                }
            }
        }

        if close_editor {
            ctx.data_mut(|d| d.remove::<ActiveAxisLockEditor>(editor_id));
        } else {
            ctx.data_mut(|d| d.insert_temp(editor_id, ed));
        }
    }
}

/// Applies user extreme tick-mark axis locks and renders the right-click / touch double-tap
/// lock overlay for standalone `egui_plot::Plot::new(...)` charts that do not go through
/// [`apply_plot_zoom_and_preset_bounds`].
pub fn apply_standalone_axis_locks(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    plot_key: impl std::hash::Hash,
) {
    let plot_key_id = egui::Id::new(plot_key);
    let locks = get_axis_bound_locks(plot_ui.ctx(), plot_key_id);
    let mut b = plot_ui.plot_bounds();
    if !locks.is_empty() {
        let cur_min = b.min();
        let cur_max = b.max();
        let ((x0, x1), (y0, y1)) =
            locks.apply_to_bounds((cur_min[0], cur_max[0]), (cur_min[1], cur_max[1]));
        let ((sx0, sx1), (sy0, sy1)) = sanitize_plot_bounds((x0, x1), (y0, y1), false);
        b = egui_plot::PlotBounds::from_min_max([sx0, sy0], [sx1, sy1]);
        plot_ui.set_plot_bounds(b);
    }
    show_axis_extreme_lock_overlay(
        plot_ui.ctx(),
        plot_key_id,
        *plot_ui.transform().frame(),
        b.min(),
        b.max(),
    );
}

fn bounds_approx_eq(cur: egui_plot::PlotBounds, fx0: f64, fy0: f64, fx1: f64, fy1: f64) -> bool {
    let cur_min = cur.min();
    let cur_max = cur.max();
    let tol_x = ((fx1 - fx0).abs() * 1e-11).max(1e-12);
    let tol_y = ((fy1 - fy0).abs() * 1e-11).max(1e-12);
    (cur_min[0] - fx0).abs() <= tol_x
        && (cur_max[0] - fx1).abs() <= tol_x
        && (cur_min[1] - fy0).abs() <= tol_y
        && (cur_max[1] - fy1).abs() <= tol_y
}

#[allow(clippy::too_many_arguments)]
fn apply_plot_zoom_and_bounds_inner(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    id_str: &'static str,
    nonce: u64,
    fallback_x: (f64, f64),
    fallback_y: (f64, f64),
    preset_x: Option<(f64, f64)>,
    preset_y: Option<(f64, f64)>,
    clamp_x_non_negative: bool,
) {
    let self_scope = egui::Id::new(id_str);
    let axis_locks = get_axis_bound_locks(plot_ui.ctx(), self_scope);
    let plot_frame = *plot_ui.transform().frame();
    let x_scope: egui::Id = plot_ui
        .ctx()
        .data(|d| d.get_temp::<egui::Id>(egui::Id::new(("plot_x_link_group", id_str))))
        .unwrap_or(self_scope);
    let is_x_linked = x_scope != self_scope;
    let user_zoom_y_key = egui::Id::new(("plot_user_zoom_y", id_str, nonce));
    let user_zoom_x_key = egui::Id::new(("plot_user_zoom_x", x_scope, nonce));
    let linked_x_key = egui::Id::new(("plot_linked_x_bounds", x_scope, nonce));
    let last_pass_key = egui::Id::new(("plot_last_pass", id_str, nonce));

    let pass = plot_ui.ctx().cumulative_pass_nr();
    let prev_pass = plot_ui.ctx().data(|d| d.get_temp::<u64>(last_pass_key));
    plot_ui
        .ctx()
        .data_mut(|d| d.insert_temp(last_pass_key, pass));
    let freshly_mounted = prev_pass.map_or(true, |p| pass.saturating_sub(p) > 2);

    let resp = plot_ui.response().clone();
    let has_plot_mem = !freshly_mounted;

    if resp.double_clicked() {
        plot_ui.ctx().data_mut(|d| {
            d.insert_temp(user_zoom_y_key, false);
            d.insert_temp(user_zoom_x_key, false);
            if is_x_linked {
                d.remove::<(f64, f64)>(linked_x_key);
            }
        });
    }

    let mut user_zoomed_y = plot_ui
        .ctx()
        .data(|d| d.get_temp::<bool>(user_zoom_y_key).unwrap_or(false));
    let mut user_zoomed_x = plot_ui
        .ctx()
        .data(|d| d.get_temp::<bool>(user_zoom_x_key).unwrap_or(false));

    let clamp_x_nn = clamp_x_non_negative && preset_x.is_none();
    let cur = plot_ui.plot_bounds();
    let cur_min = cur.min();
    let cur_max = cur.max();
    let cur_x_valid = cur_min[0].is_finite()
        && cur_max[0].is_finite()
        && cur_max[0] > cur_min[0]
        && (cur_max[0] - cur_min[0]).is_finite()
        && cur_min[0].abs() <= MAX_PLOT_ABS_COORD
        && cur_max[0].abs() <= MAX_PLOT_ABS_COORD;
    let cur_y_valid = cur_min[1].is_finite()
        && cur_max[1].is_finite()
        && cur_max[1] > cur_min[1]
        && (cur_max[1] - cur_min[1]).is_finite()
        && cur_min[1].abs() <= MAX_PLOT_ABS_COORD
        && cur_max[1].abs() <= MAX_PLOT_ABS_COORD;

    if is_x_linked && user_zoomed_x && !freshly_mounted && has_plot_mem && cur_x_valid {
        let sx = sanitize_axis_bounds(cur_min[0], cur_max[0], 0.0, 1.0, clamp_x_nn);
        plot_ui.ctx().data_mut(|d| d.insert_temp(linked_x_key, sx));
    }

    let modifiers = plot_ui.ctx().input(|i| i.modifiers);
    if resp.dragged_by(egui::PointerButton::Primary) && !modifiers.ctrl {
        let d_px = resp.drag_delta();
        if d_px.length_sq() > 0.01 {
            plot_ui.ctx().data_mut(|d| {
                d.insert_temp(user_zoom_y_key, true);
                d.insert_temp(user_zoom_x_key, true);
            });
            let (bx, by) = sanitize_plot_bounds(
                (cur_min[0], cur_max[0]),
                (cur_min[1], cur_max[1]),
                clamp_x_nn,
            );
            let span_x = (bx.1 - bx.0).max(1e-12);
            let span_y = (by.1 - by.0).max(1e-12);
            let rect = resp.rect;
            let dx_data = -(d_px.x as f64) * span_x / (rect.width().max(1.0) as f64);
            let dy_data = (d_px.y as f64) * span_y / (rect.height().max(1.0) as f64);
            let eff_dx = if clamp_x_nn {
                dx_data.max(-bx.0)
            } else {
                dx_data
            };
            let (sx, sy) = sanitize_plot_bounds(
                (bx.0 + eff_dx, bx.1 + eff_dx),
                (by.0 + dy_data, by.1 + dy_data),
                clamp_x_nn,
            );
            let (sx, sy) = axis_locks.apply_to_bounds(sx, sy);
            if is_x_linked {
                plot_ui.ctx().data_mut(|d| d.insert_temp(linked_x_key, sx));
            }
            plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                [sx.0, sy.0],
                [sx.1, sy.1],
            ));
            draw_subtle_grid_marks_for_bounds(plot_ui, [sx.0, sy.0], [sx.1, sy.1]);
            show_axis_extreme_lock_overlay(
                plot_ui.ctx(),
                self_scope,
                plot_frame,
                [sx.0, sy.0],
                [sx.1, sy.1],
            );
            return;
        }
    } else if resp.dragged_by(egui::PointerButton::Secondary) {
        plot_ui.ctx().data_mut(|d| {
            d.insert_temp(user_zoom_y_key, true);
            d.insert_temp(user_zoom_x_key, true);
        });
        user_zoomed_y = true;
        user_zoomed_x = true;
    }

    if resp.hovered() {
        let hover_id = egui::Id::new("cal72_hovering_any_plot");
        plot_ui.ctx().data_mut(|d| d.insert_temp(hover_id, true));

        let scroll_y = plot_ui.ctx().input(|i| i.smooth_scroll_delta.y);
        if !modifiers.ctrl && !modifiers.command && scroll_y.abs() > 0.1 {
            plot_ui.ctx().data_mut(|d| {
                if modifiers.shift {
                    d.insert_temp(user_zoom_x_key, true);
                } else {
                    d.insert_temp(user_zoom_y_key, true);
                }
            });
            let (bx, by) = sanitize_plot_bounds(
                (cur_min[0], cur_max[0]),
                (cur_min[1], cur_max[1]),
                clamp_x_nn,
            );
            let span_x = bx.1 - bx.0;
            let span_y = by.1 - by.0;
            if span_x.is_finite() && span_y.is_finite() && span_x > 1e-12 && span_y > 1e-12 {
                let anchor = plot_ui
                    .pointer_coordinate()
                    .filter(|p| p.x.is_finite() && p.y.is_finite())
                    .map(|p| [p.x.clamp(bx.0, bx.1), p.y.clamp(by.0, by.1)])
                    .unwrap_or([(bx.0 + bx.1) * 0.5, (by.0 + by.1) * 0.5]);
                let factor = ((scroll_y as f64) * 0.0038).exp().clamp(0.72, 1.38);
                // Plain mouse-wheel roll rescales ONLY Vertical (Y) axis; Shift+Wheel rescales X.
                let sx_scale = if modifiers.shift { 1.0 / factor } else { 1.0 };
                let sy_scale = if modifiers.shift { 1.0 } else { 1.0 / factor };
                let mut nx0 = anchor[0] - (anchor[0] - bx.0) * sx_scale;
                let mut nx1 = anchor[0] + (bx.1 - anchor[0]) * sx_scale;
                let mut ny0 = anchor[1] - (anchor[1] - by.0) * sy_scale;
                let mut ny1 = anchor[1] + (by.1 - anchor[1]) * sy_scale;
                let min_span_x = (bx.0.abs().max(bx.1.abs()) * 1e-10).max(1e-6);
                let min_span_y = (by.0.abs().max(by.1.abs()) * 1e-10).max(1e-6);
                if nx1 - nx0 < min_span_x {
                    let mid = (nx0 + nx1) * 0.5;
                    nx0 = mid - min_span_x * 0.5;
                    nx1 = mid + min_span_x * 0.5;
                }
                if ny1 - ny0 < min_span_y {
                    let mid = (ny0 + ny1) * 0.5;
                    ny0 = mid - min_span_y * 0.5;
                    ny1 = mid + min_span_y * 0.5;
                }
                let (sx, sy) = sanitize_plot_bounds((nx0, nx1), (ny0, ny1), clamp_x_nn);
                let (sx, sy) = axis_locks.apply_to_bounds(sx, sy);
                if is_x_linked && modifiers.shift {
                    plot_ui.ctx().data_mut(|d| d.insert_temp(linked_x_key, sx));
                }
                plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                    [sx.0, sy.0],
                    [sx.1, sy.1],
                ));
                draw_subtle_grid_marks_for_bounds(plot_ui, [sx.0, sy.0], [sx.1, sy.1]);
                show_axis_extreme_lock_overlay(
                    plot_ui.ctx(),
                    self_scope,
                    plot_frame,
                    [sx.0, sy.0],
                    [sx.1, sy.1],
                );
                return;
            }
        }
    }

    if !user_zoomed_x || !user_zoomed_y {
        let ((x0, x1), (y0, y1)) = sanitize_plot_bounds(
            preset_x.unwrap_or(fallback_x),
            preset_y.unwrap_or(fallback_y),
            clamp_x_nn,
        );
        let (fx0, fx1) = if user_zoomed_x {
            if is_x_linked {
                if !freshly_mounted && has_plot_mem && cur_x_valid {
                    (cur_min[0], cur_max[0])
                } else if let Some((lx0, lx1)) = plot_ui
                    .ctx()
                    .data(|d| d.get_temp::<(f64, f64)>(linked_x_key))
                {
                    (lx0, lx1)
                } else {
                    (x0, x1)
                }
            } else if has_plot_mem && cur_x_valid {
                (cur_min[0], cur_max[0])
            } else {
                (x0, x1)
            }
        } else {
            (x0, x1)
        };
        let (fy0, fy1) = if user_zoomed_y && has_plot_mem && cur_y_valid {
            (cur_min[1], cur_max[1])
        } else {
            (y0, y1)
        };
        let ((fx0, fx1), (fy0, fy1)) = sanitize_plot_bounds((fx0, fx1), (fy0, fy1), clamp_x_nn);
        let ((fx0, fx1), (fy0, fy1)) = axis_locks.apply_to_bounds((fx0, fx1), (fy0, fy1));
        if is_x_linked && user_zoomed_x {
            plot_ui
                .ctx()
                .data_mut(|d| d.insert_temp(linked_x_key, (fx0, fx1)));
        }
        if !has_plot_mem
            || freshly_mounted
            || !axis_locks.is_empty()
            || !bounds_approx_eq(cur, fx0, fy0, fx1, fy1)
        {
            plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max([fx0, fy0], [fx1, fy1]));
        }
        draw_subtle_grid_marks_for_bounds(plot_ui, [fx0, fy0], [fx1, fy1]);
        show_axis_extreme_lock_overlay(
            plot_ui.ctx(),
            self_scope,
            plot_frame,
            [fx0, fy0],
            [fx1, fy1],
        );
        return;
    }

    // Both axes are user-zoomed: ensure newly mounted linked plots inherit the active linked X
    // range and clamp any extreme / non-finite / negative-time bounds.
    let linked_x = if is_x_linked {
        plot_ui
            .ctx()
            .data(|d| d.get_temp::<(f64, f64)>(linked_x_key))
    } else {
        None
    };
    let need_resync_x = is_x_linked && freshly_mounted && linked_x.is_some();
    let need_clamp_nn = clamp_x_nn && (!cur_x_valid || cur_min[0] < 0.0);
    if !cur_x_valid || !cur_y_valid || need_resync_x || need_clamp_nn || !axis_locks.is_empty() {
        let raw_x = if let Some((lx0, lx1)) = linked_x.filter(|_| is_x_linked && freshly_mounted) {
            (lx0, lx1)
        } else if cur_x_valid {
            (cur_min[0], cur_max[0])
        } else {
            preset_x.unwrap_or(fallback_x)
        };
        let raw_y = if cur_y_valid {
            (cur_min[1], cur_max[1])
        } else {
            preset_y.unwrap_or(fallback_y)
        };
        let ((sx0, sx1), (sy0, sy1)) = sanitize_plot_bounds(raw_x, raw_y, clamp_x_nn);
        let ((sx0, sx1), (sy0, sy1)) = axis_locks.apply_to_bounds((sx0, sx1), (sy0, sy1));
        plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max([sx0, sy0], [sx1, sy1]));
        draw_subtle_grid_marks_for_bounds(plot_ui, [sx0, sy0], [sx1, sy1]);
        show_axis_extreme_lock_overlay(
            plot_ui.ctx(),
            self_scope,
            plot_frame,
            [sx0, sy0],
            [sx1, sy1],
        );
    } else {
        draw_subtle_grid_marks_for_bounds(plot_ui, cur_min, cur_max);
        show_axis_extreme_lock_overlay(plot_ui.ctx(), self_scope, plot_frame, cur_min, cur_max);
    }
}

pub fn draw_subtle_grid_marks(plot_ui: &mut egui_plot::PlotUi<'_>) {
    let b = plot_ui.plot_bounds();
    draw_subtle_grid_marks_for_bounds(plot_ui, b.min(), b.max());
}

fn draw_subtle_grid_marks_for_bounds(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    raw_min: [f64; 2],
    raw_max: [f64; 2],
) {
    if !raw_min[0].is_finite()
        || !raw_max[0].is_finite()
        || !raw_min[1].is_finite()
        || !raw_max[1].is_finite()
        || raw_max[0] <= raw_min[0]
        || raw_max[1] <= raw_min[1]
    {
        return;
    }
    let ((x0, x1), (y0, y1)) =
        sanitize_plot_bounds((raw_min[0], raw_max[0]), (raw_min[1], raw_max[1]), false);
    let min = [x0, y0];
    let max = [x1, y1];
    let span_x = max[0] - min[0];
    let span_y = max[1] - min[1];
    if !span_x.is_finite() || !span_y.is_finite() || span_x <= 0.0 || span_y <= 0.0 {
        return;
    }

    let rect = plot_ui.response().rect;
    let w_px = (rect.width().clamp(80.0, 16_384.0)) as f64;
    let h_px = (rect.height().clamp(80.0, 16_384.0)) as f64;
    let dark = plot_ui.ctx().style().visuals.dark_mode;
    let major_col = if dark {
        Color32::from_rgba_unmultiplied(226, 232, 240, 28) // ~11% subtle major grid
    } else {
        Color32::from_rgba_unmultiplied(15, 23, 42, 26)
    };
    let minor_col = if dark {
        Color32::from_rgba_unmultiplied(226, 232, 240, 14) // ~5.5% subtle minor grid
    } else {
        Color32::from_rgba_unmultiplied(15, 23, 42, 13)
    };

    let base_step_x = (span_x / w_px) * 18.0;
    if base_step_x.is_finite() && base_step_x > 0.0 {
        let spacer = egui_plot::log_grid_spacer(10);
        let x_marks = spacer(egui_plot::GridInput {
            bounds: (min[0], max[0]),
            base_step_size: base_step_x,
        });
        let max_x_step = x_marks
            .iter()
            .filter(|m| m.step_size.is_finite())
            .map(|m| m.step_size)
            .fold(0.0_f64, f64::max);
        let mut emitted_x = 0usize;
        for m in x_marks {
            if emitted_x >= 128 {
                break;
            }
            if m.value.is_finite()
                && m.step_size.is_finite()
                && m.step_size > 0.0
                && m.value > min[0]
                && m.value < max[0]
            {
                let spacing_px = (m.step_size / span_x) * w_px;
                if spacing_px < 22.0 {
                    continue;
                }
                let col = if m.step_size >= max_x_step * 0.5 || spacing_px >= 90.0 {
                    major_col
                } else {
                    minor_col
                };
                plot_ui.vline(
                    egui_plot::VLine::new(m.value)
                        .color(col)
                        .width(1.0_f32)
                        .allow_hover(false),
                );
                emitted_x += 1;
            }
        }
    }

    let y_marks = compute_bounded_dynamic_y_ticks(min[1], max[1], h_px as f32, None);
    for m in y_marks.into_iter().take(128) {
        if m.value.is_finite() && m.value > min[1] && m.value < max[1] {
            plot_ui.hline(
                egui_plot::HLine::new(m.value)
                    .color(major_col)
                    .width(1.0_f32)
                    .allow_hover(false),
            );
        }
    }
}

/// Candidate datapoint slice for exact cursor snapping inside [`snap_plot_cursor`].
pub struct SnapSeries<'a> {
    pub name: &'a str,
    pub points: &'a [[f64; 2]],
    pub color: Color32,
}

/// Nearest real datapoint selected when hovering a scientific plot.
#[derive(Debug, Clone)]
pub struct SnappedDatapoint {
    pub series_name: String,
    pub x: f64,
    pub y: f64,
    pub color: Color32,
    pub dist_px: f32,
}

/// Resolved metadata for a stationary right-click on a plotted datapoint (#591).
#[derive(Debug, Clone)]
pub struct GraphPointContextTarget {
    pub series_name: String,
    pub color: Color32,
    pub timestamp_utc: String,
    pub elapsed_label: String,
    pub slot_idx: usize,
    pub sample_idx: usize,
    pub has_custom_epoch: bool,
}

/// Action chosen from the graph-point right-click context menu.
#[derive(Debug, Clone)]
pub enum GraphPointContextAction {
    CopyTimestamp(String),
    ShowInTable { slot_idx: usize, sample_idx: usize },
    Annotate { slot_idx: usize, sample_idx: usize },
    SetEpochOrigin { slot_idx: usize, sample_idx: usize },
    ResetEpochOrigin { slot_idx: usize },
}

#[derive(Debug, Clone)]
struct OpenGraphPointMenu {
    plot_id: egui::Id,
    pos: egui::Pos2,
    target: GraphPointContextTarget,
}

/// Handles plain stationary left-click on a snapped plot datapoint (immediately jumping to and
/// highlighting that sample's table row) and stationary right-click (opening the full point
/// context menu), without interfering with `egui_plot`'s left-drag pan, double-click zoom reset,
/// or right-click-drag box zoom.
pub fn handle_graph_point_context_menu(
    response: &egui::Response,
    pal: &Palette,
    snapped: Option<&SnappedDatapoint>,
    resolve_target: impl FnOnce(&SnappedDatapoint) -> Option<GraphPointContextTarget>,
) -> Option<GraphPointContextAction> {
    const SNAP_THRESHOLD_PX: f32 = 24.0;
    const STATIONARY_DRAG_LIMIT_PX: f32 = 5.0;
    let menu_state_id = egui::Id::new("pandora_graph_point_ctx_menu_state");
    let ctx = response.ctx.clone();
    let is_stationary_click = || {
        ctx.input(|i| {
            i.pointer
                .press_origin()
                .zip(i.pointer.interact_pos())
                .map_or(true, |(a, b)| a.distance(b) <= STATIONARY_DRAG_LIMIT_PX)
        })
    };

    let menu_currently_open = ctx
        .data(|d| d.get_temp::<OpenGraphPointMenu>(menu_state_id))
        .is_some();

    if response.clicked()
        && !response.double_clicked()
        && !menu_currently_open
        && is_stationary_click()
    {
        if let Some(snap) = snapped.filter(|s| s.dist_px <= SNAP_THRESHOLD_PX) {
            if let Some(target) = resolve_target(snap) {
                return Some(GraphPointContextAction::ShowInTable {
                    slot_idx: target.slot_idx,
                    sample_idx: target.sample_idx,
                });
            }
        }
    } else if response.secondary_clicked() && is_stationary_click() {
        if let Some(snap) = snapped.filter(|s| s.dist_px <= SNAP_THRESHOLD_PX) {
            if let Some(target) = resolve_target(snap) {
                let pos = ctx
                    .input(|i| i.pointer.interact_pos())
                    .unwrap_or(response.rect.center());
                ctx.data_mut(|d| {
                    d.insert_temp(
                        menu_state_id,
                        OpenGraphPointMenu {
                            plot_id: response.id,
                            pos,
                            target,
                        },
                    );
                });
            } else {
                ctx.data_mut(|d| d.remove::<OpenGraphPointMenu>(menu_state_id));
            }
        } else {
            ctx.data_mut(|d| d.remove::<OpenGraphPointMenu>(menu_state_id));
        }
    }

    let menu: OpenGraphPointMenu = ctx.data(|d| d.get_temp(menu_state_id))?;
    if menu.plot_id != response.id {
        return None;
    }

    let mut action: Option<GraphPointContextAction> = None;
    let mut close_menu = ctx.input(|i| i.key_pressed(egui::Key::Escape));

    let area_resp = egui::Area::new(egui::Id::new(("pandora_graph_point_ctx_area", response.id)))
        .order(egui::Order::Foreground)
        .fixed_pos(menu.pos + egui::vec2(4.0, 4.0))
        .constrain(true)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(pal.card_bg)
                .stroke(Stroke::new(1.0_f32, pal.border_strong))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_min_width(235.0);
                    ui.horizontal(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, menu.target.color);
                        ui.label(
                            egui::RichText::new(&menu.target.series_name)
                                .size(12.0)
                                .strong()
                                .color(pal.text_primary),
                        );
                    });
                    ui.separator();

                    let ts_btn_lbl = format!(
                        "Time Stamp: {} ({})",
                        menu.target.timestamp_utc, menu.target.elapsed_label
                    );
                    if ui
                        .button(
                            egui::RichText::new(&ts_btn_lbl)
                                .monospace()
                                .size(11.6)
                                .color(pal.text_primary),
                        )
                        .on_hover_text("Click to copy exact UTC timestamp to clipboard")
                        .clicked()
                    {
                        ctx.copy_text(menu.target.timestamp_utc.clone());
                        action = Some(GraphPointContextAction::CopyTimestamp(
                            menu.target.timestamp_utc.clone(),
                        ));
                        close_menu = true;
                    }

                    if ui
                        .button(
                            egui::RichText::new("Show in table")
                                .size(12.2)
                                .strong()
                                .color(pal.accent_fg()),
                        )
                        .on_hover_text(
                            "Switch to Raw Log / CSV table, scroll to this exact sample, and highlight it",
                        )
                        .clicked()
                    {
                        action = Some(GraphPointContextAction::ShowInTable {
                            slot_idx: menu.target.slot_idx,
                            sample_idx: menu.target.sample_idx,
                        });
                        close_menu = true;
                    }

                    if ui
                        .button(
                            egui::RichText::new("Annotate")
                                .size(12.2)
                                .strong()
                                .color(pal.cyan),
                        )
                        .on_hover_text(
                            "Jump to this sample in the Raw Log / CSV table and focus its inline Annotation field",
                        )
                        .clicked()
                    {
                        action = Some(GraphPointContextAction::Annotate {
                            slot_idx: menu.target.slot_idx,
                            sample_idx: menu.target.sample_idx,
                        });
                        close_menu = true;
                    }

                    if ui
                        .button(
                            egui::RichText::new("Set as Epoch / Origin")
                                .size(12.2)
                                .strong()
                                .color(pal.good),
                        )
                        .on_hover_text(
                            "Non-destructively set this sample as t = 0 (Day 0.000, Δ = 0.000 ppm) and recalculate all drift regressions, statistics, and graphs from this point forward",
                        )
                        .clicked()
                    {
                        action = Some(GraphPointContextAction::SetEpochOrigin {
                            slot_idx: menu.target.slot_idx,
                            sample_idx: menu.target.sample_idx,
                        });
                        close_menu = true;
                    }

                    if menu.target.has_custom_epoch {
                        ui.separator();
                        if ui
                            .button(
                                egui::RichText::new("Reset Epoch / Origin to Start")
                                    .size(12.0)
                                    .strong()
                                    .color(pal.weak),
                            )
                            .on_hover_text(
                                "Restore elapsed time and baseline Δ = 0.000 ppm to the original first recorded sample",
                            )
                            .clicked()
                        {
                            action = Some(GraphPointContextAction::ResetEpochOrigin {
                                slot_idx: menu.target.slot_idx,
                            });
                            close_menu = true;
                        }
                    }
                });
        });

    if !close_menu {
        let clicked_outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area_resp.response.rect.contains(p))
        });
        if clicked_outside && !response.secondary_clicked() {
            close_menu = true;
        }
    }

    if close_menu {
        ctx.data_mut(|d| d.remove::<OpenGraphPointMenu>(menu_state_id));
    }
    action
}

/// Generic plotted datapoint descriptor for hover value callouts and right-click context menus
/// across all Pandora applications (`Pandora-57xx`, `Pandora-Datron`, `Pandora-3458A`, `Pandora-PPA`).
#[derive(Debug, Clone)]
pub struct GenericPlotPoint {
    pub x: f64,
    pub y: f64,
    pub color: Color32,
    pub series_name: String,
    pub title: String,
    pub details: String,
    pub raw_value: String,
    pub record_idx: Option<usize>,
}

/// Action chosen from [`handle_generic_plot_hover_and_context_menu`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenericPlotContextAction {
    ShowInTable(usize),
    ResetZoom,
}

#[derive(Debug, Clone)]
struct OpenGenericPlotMenu {
    plot_id: egui::Id,
    pos: egui::Pos2,
    point: Option<GenericPlotPoint>,
}

/// Finds the nearest [`GenericPlotPoint`] in screen-pixel coordinates when hovering `plot_ui`,
/// draws a crisp highlight ring on that datapoint, and returns a clone of the snapped point.
pub fn snap_generic_plot_point(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    pal: &Palette,
    points: &[GenericPlotPoint],
) -> Option<GenericPlotPoint> {
    if points.is_empty() || !plot_ui.response().hovered() {
        return None;
    }
    let ptr = plot_ui.pointer_coordinate()?;
    let b = plot_ui.plot_bounds();
    let min = b.min();
    let max = b.max();
    let dx_span = (max[0] - min[0]).abs().max(1e-18);
    let dy_span = (max[1] - min[1]).abs().max(1e-18);
    let rect = plot_ui.response().rect;
    let px_w = rect.width().max(1.0) as f64;
    let px_h = rect.height().max(1.0) as f64;

    let mut best: Option<(usize, f32)> = None;
    for (idx, p) in points.iter().enumerate() {
        if !p.x.is_finite() || !p.y.is_finite() {
            continue;
        }
        let dpx = ((p.x - ptr.x) / dx_span) * px_w;
        let dpy = ((p.y - ptr.y) / dy_span) * px_h;
        let dist = dpx.hypot(dpy) as f32;
        if best.map_or(true, |(_, bd)| dist < bd) {
            best = Some((idx, dist));
        }
    }
    let (best_idx, dist_px) = best?;
    if dist_px > 26.0 {
        return None;
    }
    let snapped = &points[best_idx];
    let ring_col = if pal.is_dark {
        Color32::from_rgb(56, 189, 248)
    } else {
        Color32::from_rgb(2, 132, 199)
    };
    plot_ui.points(
        egui_plot::Points::new(vec![[snapped.x, snapped.y]])
            .shape(egui_plot::MarkerShape::Circle)
            .radius(7.5_f32)
            .filled(false)
            .color(ring_col),
    );
    plot_ui.points(
        egui_plot::Points::new(vec![[snapped.x, snapped.y]])
            .shape(egui_plot::MarkerShape::Circle)
            .radius(3.0_f32)
            .filled(true)
            .color(snapped.color),
    );
    Some(snapped.clone())
}

/// Renders a rich hover data-value callout over a snapped datapoint and handles stationary
/// right-click context menus (`Copy Point Values`, `Copy Raw Value`, `Show in Table`,
/// `Reset Plot Zoom`) across all Pandora charts, without interfering with left-drag pan,
/// double-click zoom reset, or right-drag box zoom.
pub fn handle_generic_plot_hover_and_context_menu(
    response: &egui::Response,
    pal: &Palette,
    snapped: Option<&GenericPlotPoint>,
    plot_id_str: &str,
) -> Option<GenericPlotContextAction> {
    const STATIONARY_DRAG_LIMIT_PX: f32 = 5.0;
    let menu_state_id = egui::Id::new("pandora_generic_plot_ctx_menu_state");
    let ctx = response.ctx.clone();
    let is_stationary_click = || {
        ctx.input(|i| {
            i.pointer
                .press_origin()
                .zip(i.pointer.interact_pos())
                .map_or(true, |(a, b)| a.distance(b) <= STATIONARY_DRAG_LIMIT_PX)
        })
    };

    let menu_currently_open = ctx
        .data(|d| d.get_temp::<OpenGenericPlotMenu>(menu_state_id))
        .is_some();

    // Hover callout showing exact data values assigned to the hovered datapoint
    if response.hovered() && !menu_currently_open {
        if let Some(pt) = snapped {
            if let Some(ptr_pos) = ctx.input(|i| i.pointer.hover_pos()) {
                egui::Area::new(egui::Id::new(("pandora_plot_hover_tip", response.id)))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .fixed_pos(ptr_pos + egui::vec2(14.0, 14.0))
                    .constrain(true)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style())
                            .fill(pal.card_bg)
                            .stroke(Stroke::new(1.0_f32, pal.border_strong))
                            .corner_radius(egui::CornerRadius::same(5))
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(
                                        egui::vec2(8.0, 8.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(r.center(), 4.0, pt.color);
                                    ui.label(
                                        egui::RichText::new(&pt.title)
                                            .size(12.0)
                                            .strong()
                                            .color(pal.text_primary),
                                    );
                                });
                                if !pt.series_name.is_empty() {
                                    ui.label(
                                        egui::RichText::new(&pt.series_name)
                                            .size(10.8)
                                            .color(pal.text_muted),
                                    );
                                }
                                ui.label(
                                    egui::RichText::new(&pt.details)
                                        .size(11.3)
                                        .monospace()
                                        .color(pal.text_secondary),
                                );
                            });
                    });
            }
        }
    }

    if response.secondary_clicked() && is_stationary_click() {
        let pos = ctx
            .input(|i| i.pointer.interact_pos())
            .unwrap_or(response.rect.center());
        ctx.data_mut(|d| {
            d.insert_temp(
                menu_state_id,
                OpenGenericPlotMenu {
                    plot_id: response.id,
                    pos,
                    point: snapped.cloned(),
                },
            );
        });
    }

    let menu: OpenGenericPlotMenu = ctx.data(|d| d.get_temp(menu_state_id))?;
    if menu.plot_id != response.id {
        return None;
    }

    let mut action: Option<GenericPlotContextAction> = None;
    let mut close_menu = ctx.input(|i| i.key_pressed(egui::Key::Escape));

    let area_resp = egui::Area::new(egui::Id::new((
        "pandora_generic_plot_ctx_area",
        response.id,
    )))
    .order(egui::Order::Foreground)
    .fixed_pos(menu.pos + egui::vec2(4.0, 4.0))
    .constrain(true)
    .show(&ctx, |ui| {
        egui::Frame::popup(ui.style())
            .fill(pal.card_bg)
            .stroke(Stroke::new(1.0_f32, pal.border_strong))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_min_width(225.0);
                if let Some(ref pt) = menu.point {
                    ui.horizontal(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, pt.color);
                        ui.label(
                            egui::RichText::new(&pt.title)
                                .size(12.2)
                                .strong()
                                .color(pal.text_primary),
                        );
                    });
                    ui.label(
                        egui::RichText::new(&pt.details)
                            .size(11.0)
                            .monospace()
                            .color(pal.text_muted),
                    );
                    ui.separator();

                    if ui
                        .button(egui::RichText::new("Copy Point Values").size(12.2))
                        .clicked()
                    {
                        ui.ctx().copy_text(format!("{} | {}", pt.title, pt.details));
                        close_menu = true;
                    }
                    if !pt.raw_value.is_empty()
                        && ui
                            .button(egui::RichText::new("Copy Raw Value").size(12.2))
                            .clicked()
                    {
                        ui.ctx().copy_text(pt.raw_value.clone());
                        close_menu = true;
                    }
                    if let Some(rec_idx) = pt.record_idx {
                        if ui
                            .button(
                                egui::RichText::new("Show in Table / Select Point")
                                    .size(12.2)
                                    .strong()
                                    .color(pal.accent),
                            )
                            .clicked()
                        {
                            action = Some(GenericPlotContextAction::ShowInTable(rec_idx));
                            close_menu = true;
                        }
                    }
                    ui.separator();
                }
                if ui
                    .button(
                        egui::RichText::new("Reset Plot Zoom / Auto-Fit")
                            .size(12.2)
                            .color(pal.text_primary),
                    )
                    .clicked()
                {
                    let _ = plot_id_str;
                    ctx.memory_mut(|m| {
                        m.data.remove::<egui_plot::PlotMemory>(response.id);
                    });
                    action = Some(GenericPlotContextAction::ResetZoom);
                    close_menu = true;
                }
            });
    });

    if !close_menu {
        let clicked_outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area_resp.response.rect.contains(p))
        });
        if clicked_outside && !response.secondary_clicked() {
            close_menu = true;
        }
    }

    if close_menu {
        ctx.data_mut(|d| d.remove::<OpenGenericPlotMenu>(menu_state_id));
    }
    action
}

/// Finds the nearest actual datapoint `(x_i, y_i)` in normalized screen-pixel coordinates when
/// hovering `plot_ui`, and draws a crisp cyan ring + center dot directly on that datapoint.
pub fn snap_plot_cursor(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    pal: &Palette,
    series: &[SnapSeries<'_>],
) -> Option<SnappedDatapoint> {
    if !plot_ui.response().hovered() {
        return None;
    }
    let ptr = plot_ui.pointer_coordinate()?;
    let b = plot_ui.plot_bounds();
    let min = b.min();
    let max = b.max();
    let span_x = (max[0] - min[0]).abs().max(1e-12);
    let span_y = (max[1] - min[1]).abs().max(1e-12);
    let rect = plot_ui.response().rect;
    let w_px = (rect.width().max(1.0)) as f64;
    let h_px = (rect.height().max(1.0)) as f64;

    let mut best: Option<(f64, &str, [f64; 2], Color32)> = None;
    for s in series {
        for &pt in s.points {
            if !pt[0].is_finite() || !pt[1].is_finite() {
                continue;
            }
            if pt[0] < min[0] - 0.03 * span_x
                || pt[0] > max[0] + 0.03 * span_x
                || pt[1] < min[1] - 0.03 * span_y
                || pt[1] > max[1] + 0.03 * span_y
            {
                continue;
            }
            let dx_px = ((pt[0] - ptr.x) / span_x) * w_px;
            let dy_px = ((pt[1] - ptr.y) / span_y) * h_px;
            let d2 = dx_px * dx_px + dy_px * dy_px;
            if best.map_or(true, |(best_d2, _, _, _)| d2 < best_d2) {
                best = Some((d2, s.name, pt, s.color));
            }
        }
    }

    let (best_d2, name, [nx, ny], col) = best?;
    plot_ui.points(
        egui_plot::Points::new(vec![[nx, ny]])
            .radius(6.5_f32)
            .shape(egui_plot::MarkerShape::Circle)
            .filled(false)
            .color(pal.cyan),
    );
    plot_ui.points(
        egui_plot::Points::new(vec![[nx, ny]])
            .radius(3.0_f32)
            .shape(egui_plot::MarkerShape::Circle)
            .filled(true)
            .color(pal.cyan),
    );

    Some(SnappedDatapoint {
        series_name: name.to_string(),
        x: nx,
        y: ny,
        color: col,
        dist_px: best_d2.sqrt() as f32,
    })
}

/// Renders a crisp hover tooltip anchored to the pointer for a [`SnappedDatapoint`].
pub fn show_snapped_hover_tooltip(
    response: egui::Response,
    pal: &Palette,
    snapped: Option<SnappedDatapoint>,
    fmt_coords: impl FnOnce(f64, f64) -> String,
) {
    if let Some(snap) = snapped {
        let coord_text = fmt_coords(snap.x, snap.y);
        response.on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(300.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, snap.color);
                ui.label(
                    egui::RichText::new(&snap.series_name)
                        .size(12.0)
                        .strong()
                        .color(pal.text_primary),
                );
            });
            ui.label(
                egui::RichText::new(coord_text)
                    .monospace()
                    .size(12.0)
                    .color(pal.text_secondary),
            );
        });
    }
}

/// Minimum sustained hover duration (seconds) before a Novice Mode datatip balloon opens.
pub const NOVICE_DATATIP_DELAY_SECS: f64 = 5.0;

/// Displays a small floating datatip balloon with feature/control guidance after the user
/// hovers the mouse pointer over `response` for longer than [`NOVICE_DATATIP_DELAY_SECS`] (5 s).
///
/// Strictly active ONLY when `novice_mode` is enabled; does nothing when `novice_mode` is `false`.
pub fn novice_datatip(response: &egui::Response, novice_mode: bool, title: &str, summary: &str) {
    if !novice_mode {
        return;
    }
    let ctx = &response.ctx;
    let timer_id = egui::Id::new(("novice_datatip_hover_start", response.id));
    if response.hovered() && !response.is_pointer_button_down_on() {
        let now = ctx.input(|i| i.time);
        let start = ctx.data_mut(|d| {
            if let Some(t) = d.get_temp::<f64>(timer_id) {
                t
            } else {
                d.insert_temp(timer_id, now);
                now
            }
        });
        let elapsed = (now - start).max(0.0);
        if elapsed >= NOVICE_DATATIP_DELAY_SECS {
            let tip_id = egui::Id::new(("novice_datatip_balloon", response.id));
            egui::show_tooltip_at_pointer(ctx, response.layer_id, tip_id, |ui| {
                ui.set_max_width(300.0);
                ui.label(egui::RichText::new(title).strong().size(13.0));
                ui.add_space(3.0);
                ui.label(egui::RichText::new(summary).size(12.0));
            });
        } else {
            let remaining = (NOVICE_DATATIP_DELAY_SECS - elapsed).clamp(0.05, 0.5);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
        }
    } else {
        ctx.data_mut(|d| d.remove::<f64>(timer_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_left_click_on_snapped_point_returns_show_in_table() {
        let ctx = egui::Context::default();
        let pal = Palette::for_mode(ThemeMode::Dark);
        let screen = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(400.0, 300.0),
        ));

        // Frame 0: lay out the widget so egui records its hit-test rect
        let mut click_pos = egui::pos2(100.0, 100.0);
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: screen,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let r = ui
                        .allocate_response(egui::vec2(200.0, 200.0), egui::Sense::click_and_drag());
                    click_pos = r.rect.center();
                });
            },
        );

        // Frame 1: press primary mouse button on the plot rect
        let press_input = egui::RawInput {
            screen_rect: screen,
            events: vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let _ = ctx.run(press_input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ =
                    ui.allocate_response(egui::vec2(200.0, 200.0), egui::Sense::click_and_drag());
            });
        });

        // Frame 2: release at the same position -> stationary primary click
        let release_input = egui::RawInput {
            screen_rect: screen,
            events: vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let mut got_action = None;
        let mut far_action = None;
        let _ = ctx.run(release_input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let resp =
                    ui.allocate_response(egui::vec2(200.0, 200.0), egui::Sense::click_and_drag());
                let near_snap = SnappedDatapoint {
                    series_name: "3458A #1".into(),
                    x: 1.5,
                    y: 0.12,
                    color: pal.cyan,
                    dist_px: 4.0,
                };
                got_action = handle_graph_point_context_menu(&resp, &pal, Some(&near_snap), |_| {
                    Some(GraphPointContextTarget {
                        series_name: "3458A #1".into(),
                        color: pal.cyan,
                        timestamp_utc: "2026-12-17 01:00:00Z".into(),
                        elapsed_label: "Day 1.500".into(),
                        slot_idx: 2,
                        sample_idx: 17,
                        has_custom_epoch: false,
                    })
                });

                let far_snap = SnappedDatapoint {
                    dist_px: 40.0,
                    ..near_snap
                };
                far_action = handle_graph_point_context_menu(&resp, &pal, Some(&far_snap), |_| {
                    Some(GraphPointContextTarget {
                        series_name: "3458A #1".into(),
                        color: pal.cyan,
                        timestamp_utc: "2026-12-17 01:00:00Z".into(),
                        elapsed_label: "Day 1.500".into(),
                        slot_idx: 2,
                        sample_idx: 17,
                        has_custom_epoch: false,
                    })
                });
            });
        });

        assert!(matches!(
            got_action,
            Some(GraphPointContextAction::ShowInTable {
                slot_idx: 2,
                sample_idx: 17
            })
        ));
        assert!(far_action.is_none());
    }

    #[test]
    fn bidirectional_table_enables_horizontal_and_vertical_scroll_on_narrow_short_viewport() {
        use egui_extras::{Column, TableBuilder};

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(320.0, 220.0),
        ));

        let mut observed_max_h = 0.0_f32;
        let mut h_content_w = 0.0_f32;
        let mut h_viewport_w = 0.0_f32;
        let mut v_content_h = 0.0_f32;
        let mut v_viewport_h = 0.0_f32;

        // Run two frames so egui ScrollArea settles content_size measurements.
        for _ in 0..2 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: screen,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let out = show_bidirectional_table(
                            ui,
                            "test_2d_tbl_hscroll",
                            36.0,
                            50.0,
                            None,
                            |ui, max_h| {
                                observed_max_h = max_h;
                                TableBuilder::new(ui)
                                    .id_salt("test_2d_tbl")
                                    .striped(true)
                                    .resizable(true)
                                    .min_scrolled_height(50.0)
                                    .max_scroll_height(max_h)
                                    .column(Column::initial(120.0))
                                    .column(Column::initial(140.0))
                                    .column(Column::initial(160.0))
                                    .column(Column::initial(160.0))
                                    .column(Column::remainder().at_least(140.0))
                                    .header(24.0, |mut h| {
                                        for col in ["Col A", "Col B", "Col C", "Col D", "Col E"] {
                                            h.col(|ui| {
                                                ui.strong(col);
                                            });
                                        }
                                    })
                                    .body(|body| {
                                        body.rows(22.0, 40, |mut row| {
                                            let r = row.index();
                                            for c in 0..5 {
                                                row.col(|ui| {
                                                    ui.monospace(format!("r{r}_c{c}"));
                                                });
                                            }
                                        });
                                    })
                            },
                        );
                        h_content_w = out.content_size.x;
                        h_viewport_w = out.inner_rect.width();
                        v_content_h = out.inner.content_size.y;
                        v_viewport_h = out.inner.inner_rect.height();
                    });
                },
            );
        }

        assert!(
            observed_max_h.is_finite() && (50.0..=220.0).contains(&observed_max_h),
            "max_scroll_height must stay strictly finite and bounded inside viewport, got {observed_max_h}"
        );
        assert!(
            h_viewport_w <= 320.0,
            "horizontal viewport must not bleed past pane width, got {h_viewport_w}"
        );
        assert!(
            h_content_w > h_viewport_w + 100.0,
            "wide columns must exceed narrow viewport to engage horizontal scrolling ({h_content_w} vs {h_viewport_w})"
        );
        assert!(
            v_viewport_h <= 220.0,
            "vertical viewport must not bleed past pane height, got {v_viewport_h}"
        );
        assert!(
            v_content_h > v_viewport_h + 100.0,
            "many rows must exceed short viewport to engage vertical scrolling ({v_content_h} vs {v_viewport_h})"
        );
    }

    #[test]
    fn bidirectional_table_preserves_grid_selection_and_clipped_viewport() {
        use egui_extras::{Column, TableBuilder};

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(300.0, 200.0),
        ));
        let ids: Vec<u64> = (0..12).collect();

        let run_frame = |events: Vec<egui::Event>| -> (egui::Pos2, Option<usize>, bool) {
            let mut target_pos = egui::pos2(0.0, 0.0);
            let mut activated = None;
            let mut row1_selected = false;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: screen,
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut grid = crate::grid::Grid::new(
                            ui,
                            "test_2d_grid_sel",
                            &["#", "A", "B", "C"],
                            ids.clone(),
                            |r, c| crate::grid::Cell::text(format!("{r}-{c}")),
                        );
                        let scroll_out = show_bidirectional_table(
                            ui,
                            "test_2d_grid_sel_hscroll",
                            36.0,
                            50.0,
                            None,
                            |ui, max_h| {
                                TableBuilder::new(ui)
                                    .id_salt("test_2d_grid_sel_tbl")
                                    .striped(true)
                                    .min_scrolled_height(50.0)
                                    .max_scroll_height(max_h)
                                    .column(Column::initial(60.0))
                                    .column(Column::initial(150.0))
                                    .column(Column::initial(150.0))
                                    .column(Column::remainder().at_least(150.0))
                                    .header(22.0, |mut h| {
                                        for (c, title) in ["#", "A", "B", "C"].iter().enumerate() {
                                            let resp = grid.column(&mut h, true, |ui| {
                                                ui.strong(*title);
                                            });
                                            grid.header(&resp, c);
                                        }
                                    })
                                    .body(|body| {
                                        body.rows(22.0, ids.len(), |mut row| {
                                            let r = row.index();
                                            row.set_selected(grid.selected_row(r));
                                            for c in 0..4 {
                                                let resp = grid.column(&mut row, false, |ui| {
                                                    ui.monospace(format!("{r}-{c}"));
                                                });
                                                if r == 1 && c == 1 {
                                                    target_pos = resp.rect.center();
                                                }
                                                grid.cell(&resp, r, c);
                                            }
                                        });
                                    })
                            },
                        );
                        activated = finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
                        row1_selected = grid.is_cell_selected(1, 1);
                    });
                },
            );
            (target_pos, activated, row1_selected)
        };

        let _ = run_frame(vec![]);
        let (cell_center, _, _) = run_frame(vec![]);
        let (_, activated_press, selected_press) = run_frame(vec![
            egui::Event::PointerMoved(cell_center),
            egui::Event::PointerButton {
                pos: cell_center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let (_, activated_release, selected_release) = run_frame(vec![
            egui::Event::PointerMoved(cell_center),
            egui::Event::PointerButton {
                pos: cell_center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert_eq!(
            activated_press.or(activated_release),
            Some(1),
            "clicking visible row 1 inside bidirectional table should activate row 1"
        );
        assert!(
            selected_press && selected_release,
            "clicked cell (1, 1) should remain selected after pointer release"
        );
    }

    #[test]
    fn bidirectional_grid_bounds_both_axes_on_narrow_short_viewport() {
        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(280.0, 180.0),
        ));

        let mut content_sz = egui::vec2(0.0, 0.0);
        let mut inner_sz = egui::vec2(0.0, 0.0);

        for _ in 0..2 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: screen,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let out = show_bidirectional_grid(
                            ui,
                            "test_2d_egui_grid",
                            24.0,
                            50.0,
                            None,
                            |ui| {
                                egui::Grid::new("test_2d_egui_grid_inner")
                                    .num_columns(6)
                                    .striped(true)
                                    .show(ui, |ui| {
                                        for r in 0..30 {
                                            for c in 0..6 {
                                                ui.monospace(format!("Row{r:02}_Column{c:02}"));
                                            }
                                            ui.end_row();
                                        }
                                    });
                            },
                        );
                        content_sz = out.content_size;
                        inner_sz = out.inner_rect.size();
                    });
                },
            );
        }

        assert!(
            inner_sz.x <= 280.0 && inner_sz.y <= 180.0,
            "grid scroll viewport must stay bounded inside pane ({inner_sz:?})"
        );
        assert!(
            content_sz.x > inner_sz.x + 50.0 && content_sz.y > inner_sz.y + 50.0,
            "grid content must overflow both axes to activate bidirectional scrollbars ({content_sz:?} vs {inner_sz:?})"
        );
    }

    #[test]
    fn bounded_dynamic_y_ticks_always_include_bottom_and_top_and_scale_with_height() {
        let lo = 23.14;
        let hi = 24.87;
        let compact = compute_bounded_dynamic_y_ticks(lo, hi, 140.0, None);
        let tall = compute_bounded_dynamic_y_ticks(lo, hi, 520.0, None);

        assert!(compact.len() >= 2, "compact plot must have boundary ticks");
        assert!((compact.first().unwrap().value - lo).abs() < 1e-12);
        assert!((compact.last().unwrap().value - hi).abs() < 1e-12);
        assert!((tall.first().unwrap().value - lo).abs() < 1e-12);
        assert!((tall.last().unwrap().value - hi).abs() < 1e-12);
        assert!(
            tall.len() > compact.len(),
            "taller plot ({}) should emit more interior ticks than compact plot ({})",
            tall.len(),
            compact.len()
        );

        // Verify adjacent ticks never fall below anti-overlap threshold (~22 px).
        let span = hi - lo;
        let h_px = 520.0 - 24.0;
        for w in tall.windows(2) {
            let px_gap = ((w[1].value - w[0].value) / span) * h_px;
            assert!(
                px_gap >= 20.0,
                "adjacent ticks {:.4} and {:.4} are too close ({px_gap:.1} px)",
                w[0].value,
                w[1].value
            );
        }

        // Verify ±spec ticks are preserved without displacing lo/hi.
        let with_spec = compute_bounded_dynamic_y_ticks(-125.0, 125.0, 320.0, Some(100.0));
        assert!((with_spec.first().unwrap().value - (-125.0)).abs() < 1e-12);
        assert!((with_spec.last().unwrap().value - 125.0).abs() < 1e-12);
        assert!(with_spec.iter().any(|m| (m.value - 100.0).abs() < 1e-9));
        assert!(with_spec.iter().any(|m| (m.value + 100.0).abs() < 1e-9));
    }

    #[test]
    fn reset_single_plot_zoom_isolates_y_and_syncs_linked_x() {
        let ctx = egui::Context::default();
        let nonce = 7_u64;

        // Unlinked plots A and B
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new(("plot_user_zoom_y", "plot_a", nonce)), true);
            d.insert_temp(
                egui::Id::new(("plot_user_zoom_x", egui::Id::new("plot_a"), nonce)),
                true,
            );
            d.insert_temp(egui::Id::new(("plot_user_zoom_y", "plot_b", nonce)), true);
            d.insert_temp(
                egui::Id::new(("plot_user_zoom_x", egui::Id::new("plot_b"), nonce)),
                true,
            );
        });
        reset_single_plot_zoom(&ctx, egui::Id::new("resp_a"), "plot_a", nonce);
        ctx.data(|d| {
            assert_eq!(
                d.get_temp::<bool>(egui::Id::new(("plot_user_zoom_y", "plot_a", nonce))),
                Some(false)
            );
            assert_eq!(
                d.get_temp::<bool>(egui::Id::new((
                    "plot_user_zoom_x",
                    egui::Id::new("plot_a"),
                    nonce
                ))),
                Some(false)
            );
            assert_eq!(
                d.get_temp::<bool>(egui::Id::new(("plot_user_zoom_y", "plot_b", nonce))),
                Some(true)
            );
            assert_eq!(
                d.get_temp::<bool>(egui::Id::new((
                    "plot_user_zoom_x",
                    egui::Id::new("plot_b"),
                    nonce
                ))),
                Some(true)
            );
        });

        // Linked plots C and D sharing an X-axis group
        let link = egui::Id::new("shared_time_link");
        set_plot_x_link_group(&ctx, "plot_c", link);
        set_plot_x_link_group(&ctx, "plot_d", link);
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new(("plot_user_zoom_y", "plot_c", nonce)), true);
            d.insert_temp(egui::Id::new(("plot_user_zoom_y", "plot_d", nonce)), true);
            d.insert_temp(egui::Id::new(("plot_user_zoom_x", link, nonce)), true);
        });
        reset_single_plot_zoom(&ctx, egui::Id::new("resp_c"), "plot_c", nonce);
        ctx.data(|d| {
            assert_eq!(
                d.get_temp::<bool>(egui::Id::new(("plot_user_zoom_y", "plot_c", nonce))),
                Some(false)
            );
            assert_eq!(
                d.get_temp::<bool>(egui::Id::new(("plot_user_zoom_x", link, nonce))),
                Some(false)
            );
            assert_eq!(
                d.get_temp::<bool>(egui::Id::new(("plot_user_zoom_y", "plot_d", nonce))),
                Some(true),
                "sibling plot D must retain its own Y zoom when plot C resets"
            );
        });
    }

    #[test]
    fn extreme_plot_bounds_stay_bounded() {
        // 1. Direct bounds/tick/spacer/formatter checks across extreme, non-finite, and degenerate inputs.
        let extreme_pairs = [
            (-1e308, 1e308),
            (f64::MIN, f64::MAX),
            (-1e18, 1e18),
            (1e20, 2e20),
            (0.0, 0.0),
            (100.0, -100.0),
            (f64::NAN, 10.0),
            (f64::NEG_INFINITY, f64::INFINITY),
        ];
        for &(lo, hi) in &extreme_pairs {
            let ((sx0, sx1), (sy0, sy1)) = sanitize_plot_bounds((lo, hi), (lo, hi), true);
            assert!(
                sx0.is_finite()
                    && sx1.is_finite()
                    && sx0 >= 0.0
                    && sx1 > sx0
                    && sx1 <= MAX_PLOT_ABS_COORD,
                "sanitized non-negative X bounds out of range for ({lo}, {hi}): ({sx0}, {sx1})"
            );
            assert!(
                sy0.is_finite()
                    && sy1.is_finite()
                    && sy1 > sy0
                    && sy0 >= -MAX_PLOT_ABS_COORD
                    && sy1 <= MAX_PLOT_ABS_COORD,
                "sanitized Y bounds out of range for ({lo}, {hi}): ({sy0}, {sy1})"
            );

            let marks = compute_bounded_dynamic_y_ticks(lo, hi, 280.0, Some(100.0));
            assert!(marks.len() <= 32);
            assert!(marks
                .iter()
                .all(|m| m.value.is_finite() && m.step_size.is_finite() && m.step_size > 0.0));

            let spacer = bounded_dynamic_y_grid_spacer(280.0, None);
            let spaced = spacer(egui_plot::GridInput {
                bounds: (lo, hi),
                base_step_size: if (hi - lo).is_finite() {
                    (hi - lo).abs() * 0.01
                } else {
                    f64::INFINITY
                },
            });
            assert!(spaced.len() <= 32);
            assert!(spaced
                .iter()
                .all(|m| m.value.is_finite() && m.step_size.is_finite()));
        }

        // 2. Real egui_plot widget with extreme bounds, wheel zoom, and linked X switching.
        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(800.0, 600.0),
        ));

        let mut observed_extreme_bounds = egui_plot::PlotBounds::NOTHING;
        for frame in 0..4 {
            let events = if frame >= 1 {
                vec![
                    egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -4000.0),
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            } else {
                vec![]
            };
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: screen,
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let resp = interactive_plot("test_extreme_bounds_plot", 1)
                            .height(300.0)
                            .show(ui, |plot_ui| {
                                apply_time_axis_plot_zoom_and_bounds(
                                    plot_ui,
                                    "test_extreme_bounds_plot",
                                    1,
                                    pandora_core::GraphTimeAxisMode::Timestamp,
                                    (-1e308, 1e308),
                                    (f64::NEG_INFINITY, f64::INFINITY),
                                    None,
                                    None,
                                );
                            });
                        observed_extreme_bounds = *resp.transform.bounds();
                    });
                },
            );
            assert!(
                observed_extreme_bounds.is_valid()
                    && observed_extreme_bounds.min()[0].abs() <= MAX_PLOT_ABS_COORD
                    && observed_extreme_bounds.max()[0].abs() <= MAX_PLOT_ABS_COORD
                    && observed_extreme_bounds.min()[1].abs() <= MAX_PLOT_ABS_COORD
                    && observed_extreme_bounds.max()[1].abs() <= MAX_PLOT_ABS_COORD,
                "extreme plot bounds escaped safe limits at frame {frame}: {observed_extreme_bounds:?}"
            );
        }

        // 3. Linked X-axis switching: zooming sibling A must NOT be clobbered to [-1, 1] when
        // sibling B is freshly mounted with user_zoomed_y = false and user_zoomed_x = true.
        let link = egui::Id::new("test_extreme_link_group");
        let nonce = 42_u64;
        set_plot_x_link_group(&ctx, "linked_a", link);
        set_plot_x_link_group(&ctx, "linked_b", link);
        let mut show_b = false;
        let mut a_bounds = egui_plot::PlotBounds::NOTHING;
        let mut b_bounds = egui_plot::PlotBounds::NOTHING;
        let t_lo = 1_766_000_000.0_f64;
        let t_hi = 1_766_864_000.0_f64;
        let zoomed_lo = t_lo + 100_000.0;
        let zoomed_hi = t_lo + 300_000.0;

        for frame in 0..5 {
            if frame == 2 {
                // Simulate user having zoomed X on linked_a, then switching right-hand chart to linked_b.
                ctx.data_mut(|d| {
                    d.insert_temp(egui::Id::new(("plot_user_zoom_x", link, nonce)), true);
                    d.insert_temp(egui::Id::new(("plot_user_zoom_y", "linked_a", nonce)), true);
                    d.insert_temp(
                        egui::Id::new(("plot_linked_x_bounds", link, nonce)),
                        (zoomed_lo, zoomed_hi),
                    );
                });
                show_b = true;
            }
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: screen,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let ra = interactive_plot("linked_a", nonce)
                            .height(200.0)
                            .link_axis(link, [true, false])
                            .show(ui, |plot_ui| {
                                if frame == 1 {
                                    plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                                        [zoomed_lo, -0.5],
                                        [zoomed_hi, 0.5],
                                    ));
                                }
                                apply_time_axis_plot_zoom_and_bounds(
                                    plot_ui,
                                    "linked_a",
                                    nonce,
                                    pandora_core::GraphTimeAxisMode::Timestamp,
                                    (t_lo, t_hi),
                                    (-1.0, 1.0),
                                    None,
                                    None,
                                );
                            });
                        a_bounds = *ra.transform.bounds();

                        if show_b {
                            let rb = interactive_plot("linked_b", nonce)
                                .height(200.0)
                                .link_axis(link, [true, false])
                                .show(ui, |plot_ui| {
                                    apply_time_axis_plot_zoom_and_bounds(
                                        plot_ui,
                                        "linked_b",
                                        nonce,
                                        pandora_core::GraphTimeAxisMode::Timestamp,
                                        (t_lo, t_hi),
                                        (-0.2, 0.2),
                                        None,
                                        None,
                                    );
                                });
                            b_bounds = *rb.transform.bounds();
                        }
                    });
                },
            );
            if show_b {
                assert!(
                    b_bounds.min()[0] >= t_lo - 1.0 && b_bounds.max()[0] <= t_hi + 1.0,
                    "freshly mounted linked_b must inherit valid timestamp X bounds, got {b_bounds:?}"
                );
                assert!(
                    (b_bounds.min()[0] - zoomed_lo).abs() < 1.0
                        && (b_bounds.max()[0] - zoomed_hi).abs() < 1.0,
                    "linked_b must inherit zoomed X bounds ({zoomed_lo}..{zoomed_hi}), got {b_bounds:?}"
                );
                assert!(
                    (a_bounds.min()[0] - zoomed_lo).abs() < 1.0
                        && (a_bounds.max()[0] - zoomed_hi).abs() < 1.0,
                    "linked_a X bounds must not be clobbered after switching to linked_b, got {a_bounds:?}"
                );
            }
        }
    }

    #[test]
    fn decimate_minmax_pts_strips_non_finite_points_and_never_poisons_buckets() {
        // Short trace (early-return path) with interspersed NaN/Inf
        let short = vec![
            [0.0, 35.1],
            [1.0, f64::NAN],
            [2.0, 35.4],
            [f64::NAN, 35.5],
            [3.0, f64::INFINITY],
            [4.0, 35.2],
        ];
        let short_out = decimate_minmax_pts(&short, 50);
        assert_eq!(short_out.len(), 3);
        assert!(short_out
            .iter()
            .all(|p| p[0].is_finite() && p[1].is_finite()));

        // Long trace (chunked decimation path) with NaN at index 0 and every bucket start
        let mut long = Vec::new();
        for i in 0..200 {
            if i % 10 == 0 {
                long.push([i as f64, f64::NAN]);
            } else {
                let y = if i == 55 {
                    42.5
                } else {
                    35.0 + (i as f64) * 0.001
                };
                long.push([i as f64, y]);
            }
        }
        let dec = decimate_minmax_pts(&long, 16);
        assert!(!dec.is_empty());
        assert!(
            dec.iter().all(|p| p[0].is_finite() && p[1].is_finite()),
            "decimated points must never contain NaN/Inf"
        );
        assert!(
            dec.iter().any(|p| (p[1] - 42.5).abs() < 1e-9),
            "peak extrema must survive decimation even when bucket[0] was NaN"
        );
    }

    #[test]
    fn table_and_chart_title_colors_match_high_contrast_spec() {
        let dark = Palette::for_mode(ThemeMode::Dark);
        let light = Palette::for_mode(ThemeMode::Light);
        assert_eq!(dark.table_chart_title, Color32::from_rgb(0xFF, 0xD7, 0x00));
        assert_eq!(light.table_chart_title, Color32::from_rgb(0x00, 0x57, 0xB7));
    }

    #[test]
    fn resizable_chart_height_stays_locked_after_manual_drag_across_default_changes() {
        let ctx = egui::Context::default();
        apply_theme(&ctx, ThemeMode::Dark, 1.0);
        let pal = Palette::for_mode(ThemeMode::Dark);
        let screen = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 700.0),
        ));
        let mut observed_h = 0.0_f32;
        let mut handle_rect = egui::Rect::NOTHING;

        let run_frame = |default_h: f32,
                         events: Vec<egui::Event>,
                         observed_h: &mut f32,
                         handle_rect: &mut egui::Rect| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: screen,
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let h = resizable_chart_height(
                            ui,
                            "test_locked_chart",
                            default_h,
                            140.0,
                            600.0,
                        );
                        *observed_h = h;
                        let (r, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), h),
                            egui::Sense::hover(),
                        );
                        let before_y = r.bottom();
                        resizable_chart_handle(
                            ui,
                            "test_locked_chart",
                            default_h,
                            140.0,
                            600.0,
                            &pal,
                        );
                        *handle_rect = egui::Rect::from_min_max(
                            egui::pos2(r.left(), before_y),
                            egui::pos2(r.right(), before_y + 12.0),
                        );
                    });
                },
            );
        };

        // Initial render uses default_h = 260.0
        run_frame(260.0, vec![], &mut observed_h, &mut handle_rect);
        assert!((observed_h - 260.0).abs() < 0.5);

        // Drag the handle down by +90 px
        let p0 = handle_rect.center();
        let p1 = egui::pos2(p0.x, p0.y + 90.0);
        run_frame(
            260.0,
            vec![
                egui::Event::PointerMoved(p0),
                egui::Event::PointerButton {
                    pos: p0,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut observed_h,
            &mut handle_rect,
        );
        run_frame(
            260.0,
            vec![egui::Event::PointerMoved(p1)],
            &mut observed_h,
            &mut handle_rect,
        );
        run_frame(
            260.0,
            vec![egui::Event::PointerButton {
                pos: p1,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut observed_h,
            &mut handle_rect,
        );
        run_frame(260.0, vec![], &mut observed_h, &mut handle_rect);
        let locked_h = observed_h;
        assert!(
            (locked_h - 350.0).abs() < 5.0,
            "expected dragged height ~350, got {locked_h}"
        );

        // Subsequent frames with changing default_h must stay locked at locked_h
        for &new_default in &[180.0_f32, 310.0, 440.0, 220.0, 260.0] {
            run_frame(new_default, vec![], &mut observed_h, &mut handle_rect);
            assert!(
                (observed_h - locked_h).abs() < 0.5,
                "resizable_chart_height drifted when default_h={new_default}: locked={locked_h}, got={observed_h}"
            );
        }
    }

    #[test]
    fn multitouch_zoom_controller_filters_jitter_and_cancels_feedback_oscillation() {
        let mut ctrl = UiZoomController::default();
        let mut zoom = 1.0_f32;

        // 1. Small finger jitter (< 1.5%) must not move zoom at all
        for delta in [1.005, 0.994, 1.010, 0.991, 1.008] {
            assert!(!ctrl.step_multitouch(delta, &mut zoom));
            assert!((zoom - 1.0).abs() < 1e-6);
        }

        // 2. Real pinch-out (+6%): zoom increases smoothly without jumping
        let prev = zoom;
        assert!(ctrl.step_multitouch(1.06, &mut zoom));
        assert!(zoom > prev && zoom < 1.06);
        let applied_ratio = zoom / prev;

        // 3. Simulate egui's next-frame logical-coordinate feedback inversion (`1 / applied_ratio`)
        // when fingers are held stationary: zoom must NOT oscillate back downward!
        let after_first = zoom;
        ctrl.step_multitouch(1.0 / applied_ratio, &mut zoom);
        assert!(
            zoom >= after_first - 1e-5,
            "zoom oscillated backward on stationary pinch: {after_first} -> {zoom}"
        );
    }

    #[test]
    fn axis_bound_locks_parse_apply_and_unlock_cleanly() {
        assert_eq!(parse_axis_lock_input(""), Ok(None));
        assert_eq!(parse_axis_lock_input("   "), Ok(None));
        assert_eq!(parse_axis_lock_input("-10.25"), Ok(Some(-10.25)));
        assert_eq!(parse_axis_lock_input("1.5e-3"), Ok(Some(0.0015)));
        assert!(parse_axis_lock_input("NaN").is_err());
        assert!(parse_axis_lock_input("inf").is_err());
        assert!(parse_axis_lock_input("abc").is_err());

        let mut locks = AxisBoundLocks::default();
        assert!(locks.is_empty());
        assert_eq!(
            locks.apply_to_bounds((0.0, 10.0), (-5.0, 5.0)),
            ((0.0, 10.0), (-5.0, 5.0))
        );

        // Lock Y Max only: Y Min follows auto logic
        locks.set(AxisExtreme::YMax, Some(2.5));
        assert_eq!(
            locks.apply_to_bounds((0.0, 10.0), (-5.0, 5.0)),
            ((0.0, 10.0), (-5.0, 2.5))
        );

        // Lock both X bounds (even if entered inverted, bounds stay valid lo < hi)
        locks.set(AxisExtreme::XMin, Some(10.0));
        locks.set(AxisExtreme::XMax, Some(-10.0));
        assert_eq!(
            locks.apply_to_bounds((0.0, 5.0), (-5.0, 5.0)),
            ((-10.0, 10.0), (-5.0, 2.5))
        );

        // Unlocking returns that extreme to normal auto-scaling
        locks.set(AxisExtreme::YMax, None);
        locks.set(AxisExtreme::XMin, None);
        locks.set(AxisExtreme::XMax, None);
        assert!(locks.is_empty());
        assert_eq!(
            locks.apply_to_bounds((0.0, 10.0), (-5.0, 5.0)),
            ((0.0, 10.0), (-5.0, 5.0))
        );
    }

    #[test]
    fn button_affordance_styles_configure_distinct_border_and_label_visuals() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let ctx_border = egui::Context::default();
            apply_theme_with_options(
                &ctx_border,
                mode,
                1.0,
                DEFAULT_UI_FONT_SIZE,
                ButtonAffordanceStyle::SubtleBorder,
            );
            let s_border = ctx_border.style().visuals.widgets.inactive;

            let ctx_tint = egui::Context::default();
            apply_theme_with_options(
                &ctx_tint,
                mode,
                1.0,
                DEFAULT_UI_FONT_SIZE,
                ButtonAffordanceStyle::TintedLabel,
            );
            let s_tint = ctx_tint.style().visuals.widgets.inactive;

            let ctx_both = egui::Context::default();
            apply_theme_with_options(
                &ctx_both,
                mode,
                1.0,
                DEFAULT_UI_FONT_SIZE,
                ButtonAffordanceStyle::BorderAndTint,
            );
            let s_both = ctx_both.style().visuals.widgets.inactive;

            assert!(s_border.bg_stroke.width >= 1.0);
            assert_ne!(s_border.fg_stroke.color, s_tint.fg_stroke.color);
            assert_eq!(s_both.bg_stroke, s_border.bg_stroke);
            assert_eq!(s_both.fg_stroke.color, s_tint.fg_stroke.color);
        }
    }
}
