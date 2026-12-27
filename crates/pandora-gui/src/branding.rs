//! Embedded Pandora branding assets (icons, horizontal logos, and ASCII mark).
//!
//! All assets are compiled directly into the binaries from `assets/branding/`
//! so desktop GUIs, web interfaces, and offline help remain 100% self-contained
//! with zero external URL or filesystem dependencies.

use eframe::egui;

/// Square color application icon (PNG, 1024x1024).
pub const ICON_PNG: &[u8] = include_bytes!("../../../assets/branding/color/icon.png");
/// Square color application icon (SVG).
pub const ICON_SVG: &[u8] = include_bytes!("../../../assets/branding/color/icon.svg");
/// Multi-resolution Windows icon (ICO, 16..256 px).
pub const ICON_ICO: &[u8] = include_bytes!("../../../assets/branding/color/icon.ico");

/// Horizontal color wordmark for dark backgrounds (PNG, 1280x256, 5:1 aspect).
pub const HORIZONTAL_DARK_PNG: &[u8] =
    include_bytes!("../../../assets/branding/color/horizontal-dark.png");
/// Horizontal color wordmark for light backgrounds (PNG, 1280x256, 5:1 aspect).
pub const HORIZONTAL_LIGHT_PNG: &[u8] =
    include_bytes!("../../../assets/branding/color/horizontal-light.png");
/// Horizontal color wordmark for dark backgrounds (SVG).
pub const HORIZONTAL_DARK_SVG: &[u8] =
    include_bytes!("../../../assets/branding/color/horizontal-dark.svg");
/// Horizontal color wordmark for light backgrounds (SVG).
pub const HORIZONTAL_LIGHT_SVG: &[u8] =
    include_bytes!("../../../assets/branding/color/horizontal-light.svg");

/// Decodes the embedded Pandora PNG icon for `eframe::ViewportBuilder::with_icon`.
pub fn window_icon() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(ICON_PNG).ok()
}

/// Applies the Pandora window icon to a `ViewportBuilder` if decoding succeeds.
pub fn with_window_icon(builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
    if let Some(icon) = window_icon() {
        builder.with_icon(icon)
    } else {
        builder
    }
}

/// Renders the theme-appropriate Pandora horizontal logo at the requested logical height.
pub fn show_horizontal_logo(ui: &mut egui::Ui, is_dark: bool, height: f32) -> egui::Response {
    egui_extras::install_image_loaders(ui.ctx());
    let (uri, bytes) = if is_dark {
        ("bytes://pandora-horizontal-dark.png", HORIZONTAL_DARK_PNG)
    } else {
        ("bytes://pandora-horizontal-light.png", HORIZONTAL_LIGHT_PNG)
    };
    let width = height * 5.0;
    ui.add(
        egui::Image::from_bytes(uri, bytes)
            .fit_to_exact_size(egui::vec2(width, height))
            .maintain_aspect_ratio(true)
            .sense(egui::Sense::click()),
    )
}

/// Renders the square Pandora icon at the requested logical size.
pub fn show_icon(ui: &mut egui::Ui, size: f32) -> egui::Response {
    egui_extras::install_image_loaders(ui.ctx());
    ui.add(
        egui::Image::from_bytes("bytes://pandora-icon.png", ICON_PNG)
            .fit_to_exact_size(egui::vec2(size, size))
            .maintain_aspect_ratio(true)
            .sense(egui::Sense::click()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_branding_assets_are_valid() {
        let icon = window_icon().expect("embedded icon.png must decode cleanly");
        assert!(icon.width > 0 && icon.height > 0);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
        assert!(ICON_SVG.starts_with(b"<svg"));
        assert!(HORIZONTAL_DARK_SVG.starts_with(b"<svg"));
        assert!(HORIZONTAL_LIGHT_SVG.starts_with(b"<svg"));
        assert_eq!(&ICON_ICO[0..4], &[0x00, 0x00, 0x01, 0x00]);
        assert!(HORIZONTAL_DARK_PNG.starts_with(b"\x89PNG"));
        assert!(HORIZONTAL_LIGHT_PNG.starts_with(b"\x89PNG"));
    }
}
