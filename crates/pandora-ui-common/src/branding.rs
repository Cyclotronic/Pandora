//! Embedded Pandora branding assets (icons, horizontal logos, and ASCII mark).
//!
//! All assets are compiled directly into the binaries from `assets/branding/`
//! so desktop GUIs, web interfaces, and offline help remain 100% self-contained
//! with zero external URL or filesystem dependencies.

use eframe::egui;
pub use pandora_web::branding::{
    HORIZONTAL_DARK_PNG, HORIZONTAL_DARK_SVG, HORIZONTAL_LIGHT_PNG, HORIZONTAL_LIGHT_SVG, ICON_ICO,
    ICON_PNG, ICON_SVG,
};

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
