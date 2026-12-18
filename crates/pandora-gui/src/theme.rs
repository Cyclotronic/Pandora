//! Instrument-grade Obsidian Dark (default) & High-Contrast Studio Light themes,
//! tactile control styling, card elevation shadows, and semantic color tokens for `cal5700`.

use eframe::egui::{
    self, epaint::Shadow, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle,
    Visuals,
};
use pandora_core::SpecGrade;
use pandora_transport::BusDirection;
use serde::{Deserialize, Serialize};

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
            Self::ClassicTealVfd => VfdPalette {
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
            },
            Self::HpAmberPlasma => VfdPalette {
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
            },
            Self::ModernLab => VfdPalette {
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
            },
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
    ctx.set_zoom_factor(zoom.clamp(0.75, 2.25));
    let pal = Palette::for_mode(mode);

    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(20.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.5, FontFamily::Monospace),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(12.0, FontFamily::Proportional),
    );

    style.spacing.scroll = egui::style::ScrollStyle::solid();
    style.spacing.scroll.floating = false;
    style.spacing.scroll.bar_width = 14.0;
    style.spacing.scroll.handle_min_length = 40.0;
    style.spacing.scroll.foreground_color = true;
    style.spacing.scroll.dormant_background_opacity = 0.55;
    style.spacing.scroll.active_background_opacity = 0.75;
    style.spacing.scroll.interact_background_opacity = 0.85;
    style.spacing.scroll.dormant_handle_opacity = 0.82;
    style.spacing.scroll.active_handle_opacity = 0.95;
    style.spacing.scroll.interact_handle_opacity = 1.0;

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
        Color32::from_rgb(36, 41, 50)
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

/// Pill badge helper for crisp atomic status chips (never wraps mid-pill inside `horizontal_wrapped`).
pub fn draw_pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    let font_id = egui::FontId::new(12.0, egui::FontFamily::Proportional);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font_id, fg);
    let pad = egui::vec2(8.0, 3.0);
    let desired = galley.size() + pad * 2.0;
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(5), bg);
        p.galley(rect.min + pad, galley, fg);
    }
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
            .min_size(egui::vec2(38.0, 21.0));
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
                .min_size(egui::vec2(40.0, 21.0));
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
                None => draw_pill(ui, "UNKNOWN", pal.weak, pal.card_alt_bg),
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
/// while keeping the vertical scrollbar always visible.
pub fn begin_plot_safe_scroll_area(ui: &egui::Ui) -> egui::ScrollArea {
    let id = egui::Id::new("cal72_hovering_any_plot");
    let hovering = ui.ctx().data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    ui.ctx().data_mut(|d| d.insert_temp(id, false));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .enable_scrolling(!hovering)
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

/// Renders an upright horizontal Y-axis unit/quantity label positioned cleanly above the left
/// Y-axis tick gutter instead of `egui_plot`'s 90°-CCW sideways vertical text (#592).
pub fn draw_upright_y_axis_label(ui: &mut egui::Ui, pal: &Palette, label: impl AsRef<str>) {
    let text = label.as_ref().trim();
    if text.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(format!("↑ {text}"))
                .size(11.0)
                .strong()
                .color(pal.text_secondary),
        );
    });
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

#[allow(clippy::too_many_arguments)]
fn apply_plot_zoom_and_bounds_inner(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    _id_str: &'static str,
    nonce: u64,
    fallback_x: (f64, f64),
    fallback_y: (f64, f64),
    preset_x: Option<(f64, f64)>,
    preset_y: Option<(f64, f64)>,
    clamp_x_non_negative: bool,
) {
    let user_zoom_key = egui::Id::new(("cal72_user_zoomed", nonce));
    let resp = plot_ui.response().clone();
    if resp.double_clicked() {
        plot_ui
            .ctx()
            .data_mut(|d| d.insert_temp(user_zoom_key, false));
    }

    let mut user_zoomed = plot_ui
        .ctx()
        .data(|d| d.get_temp::<bool>(user_zoom_key).unwrap_or(false));

    let modifiers = plot_ui.ctx().input(|i| i.modifiers);
    if resp.dragged_by(egui::PointerButton::Primary) && !modifiers.ctrl {
        let d_px = resp.drag_delta();
        if d_px.length_sq() > 0.01 {
            plot_ui
                .ctx()
                .data_mut(|d| d.insert_temp(user_zoom_key, true));
            let b = plot_ui.plot_bounds();
            let min = b.min();
            let max = b.max();
            let span_x = (max[0] - min[0]).max(1e-12);
            let span_y = (max[1] - min[1]).max(1e-12);
            let rect = resp.rect;
            let dx_data = -(d_px.x as f64) * span_x / (rect.width().max(1.0) as f64);
            let dy_data = (d_px.y as f64) * span_y / (rect.height().max(1.0) as f64);
            let eff_dx = if clamp_x_non_negative && preset_x.is_none() {
                dx_data.max(-min[0])
            } else {
                dx_data
            };
            plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                [min[0] + eff_dx, min[1] + dy_data],
                [max[0] + eff_dx, max[1] + dy_data],
            ));
            draw_subtle_grid_marks(plot_ui);
            return;
        }
    } else if resp.dragged_by(egui::PointerButton::Secondary) {
        plot_ui
            .ctx()
            .data_mut(|d| d.insert_temp(user_zoom_key, true));
        user_zoomed = true;
    }

    if resp.hovered() {
        let hover_id = egui::Id::new("cal72_hovering_any_plot");
        plot_ui.ctx().data_mut(|d| d.insert_temp(hover_id, true));

        let scroll_y = plot_ui.ctx().input(|i| i.smooth_scroll_delta.y);
        if !modifiers.ctrl && !modifiers.command && scroll_y.abs() > 0.1 {
            plot_ui
                .ctx()
                .data_mut(|d| d.insert_temp(user_zoom_key, true));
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
                // Per #575: plain mouse-wheel roll rescales ONLY Vertical (Y) axis; Shift+Wheel rescales X.
                let sx = if modifiers.shift { 1.0 / factor } else { 1.0 };
                let sy = if modifiers.shift { 1.0 } else { 1.0 / factor };
                let mut nx0 = anchor[0] - (anchor[0] - min[0]) * sx;
                let mut nx1 = anchor[0] + (max[0] - anchor[0]) * sx;
                let ny0 = anchor[1] - (anchor[1] - min[1]) * sy;
                let ny1 = anchor[1] + (max[1] - anchor[1]) * sy;
                if clamp_x_non_negative && preset_x.is_none() && nx0 < 0.0 {
                    nx0 = 0.0;
                    nx1 = nx1.max(1e-4);
                }
                plot_ui
                    .set_plot_bounds(egui_plot::PlotBounds::from_min_max([nx0, ny0], [nx1, ny1]));
                draw_subtle_grid_marks(plot_ui);
                return;
            }
        }
    }

    if !user_zoomed {
        let (mut x0, mut x1) = preset_x.unwrap_or(fallback_x);
        let (mut y0, mut y1) = preset_y.unwrap_or(fallback_y);
        if !x0.is_finite() || !x1.is_finite() {
            x0 = 0.0;
            x1 = 1.0;
        }
        if !y0.is_finite() || !y1.is_finite() {
            y0 = -0.5;
            y1 = 0.5;
        }
        if x1 < x0 {
            std::mem::swap(&mut x0, &mut x1);
        }
        if y1 < y0 {
            std::mem::swap(&mut y0, &mut y1);
        }
        if clamp_x_non_negative && preset_x.is_none() {
            x0 = x0.max(0.0);
            if (x1 - x0).abs() < 1e-6 {
                x1 = x0 + 0.1;
            }
        } else if (x1 - x0).abs() < 1e-6 {
            x0 -= 0.5;
            x1 += 0.5;
        }
        if (y1 - y0).abs() < 1e-6 {
            y0 -= 0.5;
            y1 += 0.5;
        }
        plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max([x0, y0], [x1, y1]));
    } else if clamp_x_non_negative && preset_x.is_none() {
        let b = plot_ui.plot_bounds();
        let min = b.min();
        let max = b.max();
        if min[0].is_finite() && max[0].is_finite() && min[0] < 0.0 {
            let span_x = (max[0] - min[0]).max(1e-4);
            plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                [0.0, min[1]],
                [span_x, max[1]],
            ));
        }
    }
    draw_subtle_grid_marks(plot_ui);
}

pub fn draw_subtle_grid_marks(plot_ui: &mut egui_plot::PlotUi<'_>) {
    let b = plot_ui.plot_bounds();
    let min = b.min();
    let max = b.max();
    if !min[0].is_finite()
        || !max[0].is_finite()
        || !min[1].is_finite()
        || !max[1].is_finite()
        || max[0] <= min[0]
        || max[1] <= min[1]
    {
        return;
    }
    let rect = plot_ui.response().rect;
    let w_px = (rect.width().max(80.0)) as f64;
    let h_px = (rect.height().max(80.0)) as f64;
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

    let spacer = egui_plot::log_grid_spacer(10);
    let span_x = (max[0] - min[0]).max(1e-12);
    let x_marks = spacer(egui_plot::GridInput {
        bounds: (min[0], max[0]),
        base_step_size: (span_x / w_px) * 18.0,
    });
    let max_x_step = x_marks.iter().map(|m| m.step_size).fold(0.0_f64, f64::max);
    for m in x_marks {
        if m.value > min[0] && m.value < max[0] {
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
        }
    }

    let span_y = (max[1] - min[1]).max(1e-12);
    let y_marks = spacer(egui_plot::GridInput {
        bounds: (min[1], max[1]),
        base_step_size: (span_y / h_px) * 18.0,
    });
    let max_y_step = y_marks.iter().map(|m| m.step_size).fold(0.0_f64, f64::max);
    for m in y_marks {
        if m.value > min[1] && m.value < max[1] {
            let spacing_px = (m.step_size / span_y) * h_px;
            if spacing_px < 20.0 {
                continue;
            }
            let col = if m.step_size >= max_y_step * 0.5 || spacing_px >= 70.0 {
                major_col
            } else {
                minor_col
            };
            plot_ui.hline(
                egui_plot::HLine::new(m.value)
                    .color(col)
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
}
