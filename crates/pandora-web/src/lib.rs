//! Embedded HTTP/1.1 + JSON web console servers, embedded web UI assets, shared numeric limits,
//! and GitHub release checker for the Pandora metrology suite.

use serde::{Deserialize, Serialize};
use std::net::UdpSocket;

pub mod limits;
#[cfg(feature = "smu")]
pub mod ppa_web;
pub mod updater;
pub mod web_server;

/// Embedded Pandora branding asset bytes shared between desktop GUI and embedded web servers.
pub mod branding {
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
}

/// Identifies which dedicated standalone application binary is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppFlavor {
    /// `Pandora-Calibration` — Unified Calibration Suite (Fluke 5700A/5720A/5730A + Datron 4708/4808).
    Calibration,
    /// Legacy alias: `Pandora-57xx` — Pandora - 5700A / 5720A / 5730A Metrology.
    Cal57xx,
    /// `Pandora-3458A` — Pandora - 3458A Stability Lab.
    Study3458a,
    /// Legacy alias: `Pandora-Datron` — Pandora - Datron 4708 / 4808 Metrology.
    Datron4708,
}

impl AppFlavor {
    pub fn is_calibrator_suite(self) -> bool {
        matches!(self, Self::Calibration | Self::Cal57xx | Self::Datron4708)
    }

    pub fn bin_name(self) -> &'static str {
        match self {
            Self::Calibration => "Pandora-Calibration",
            Self::Cal57xx => "Pandora-57xx",
            Self::Study3458a => "Pandora-3458A",
            Self::Datron4708 => "Pandora-Datron",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Calibration => "Pandora - Calibration Suite",
            Self::Cal57xx => "Pandora - 5700A / 5720A / 5730A Metrology",
            Self::Study3458a => "Pandora - 3458A Stability Lab",
            Self::Datron4708 => "Pandora - Datron 4708 / 4808 Metrology",
        }
    }

    pub fn window_title(self) -> String {
        format!("{} {}", self.display_name(), updater::APP_VERSION_TAG)
    }

    pub fn header_brand(self) -> &'static str {
        let _ = self;
        "Pandora"
    }

    pub fn header_subtitle(self) -> &'static str {
        match self {
            Self::Calibration => "Calibration",
            Self::Cal57xx => "5700A / 5720A / 5730A Metrology",
            Self::Study3458a => "3458A Stability Lab",
            Self::Datron4708 => "Datron 4708 / 4808 Metrology",
        }
    }

    pub fn default_web_bind(self) -> &'static str {
        let _ = self;
        "0.0.0.0:6380"
    }

    pub fn default_mcp_attach_addr(self) -> &'static str {
        let _ = self;
        "127.0.0.1:6380"
    }

    pub fn default_lan_bind(self) -> &'static str {
        let _ = self;
        "0.0.0.0:6380"
    }

    pub fn default_store_filename(self) -> &'static str {
        match self {
            Self::Calibration => "Pandora-Calibration.local.json",
            Self::Cal57xx => "Pandora-57xx.local.json",
            Self::Study3458a => "Pandora-3458A.local.json",
            Self::Datron4708 => "Pandora-Datron.local.json",
        }
    }

    pub fn legacy_store_filename(self) -> &'static str {
        match self {
            Self::Calibration => "Pandora-57xx.local.json",
            Self::Cal57xx => "57xxCal.local.json",
            Self::Study3458a => "3458aStudy.local.json",
            Self::Datron4708 => "DatronCal.local.json",
        }
    }

    pub fn default_bundle_filename(self) -> &'static str {
        match self {
            Self::Calibration => "Pandora-Calibration-bench.config.json",
            Self::Cal57xx => "Pandora-57xx-bench.config.json",
            Self::Study3458a => "Pandora-3458A-bench.config.json",
            Self::Datron4708 => "Pandora-Datron-bench.config.json",
        }
    }
}

/// Pure local routing-table lookup (zero packets transmitted) to discover the host's primary LAN IPv4.
pub fn detect_primary_lan_ipv4() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    let s = ip.to_string();
    if s == "0.0.0.0" || s.starts_with("127.") {
        None
    } else {
        Some(s)
    }
}

/// Formats a bound web server address (`0.0.0.0:<port>`, `[::]:<port>`, or explicit `<ip>:<port>`)
/// into a human-readable URL suitable for headless startup logs. When bound to all interfaces,
/// displays the host's detected LAN IPv4 rather than `127.0.0.1`.
pub fn format_reachable_web_url(bound_addr: &str) -> String {
    let trimmed = bound_addr.trim();
    if let Some(port) = trimmed
        .strip_prefix("0.0.0.0:")
        .or_else(|| trimmed.strip_prefix("[::]:"))
    {
        if let Some(lan_ip) = detect_primary_lan_ipv4() {
            format!("http://{lan_ip}:{port} (all interfaces, bound {trimmed})")
        } else {
            format!("http://{trimmed} (all interfaces)")
        }
    } else {
        format!("http://{trimmed}")
    }
}

/// Compact reachable URL for space-constrained TUI headers (`http://<lan-ip>:<port>` when
/// bound to all interfaces and a LAN IPv4 is available, otherwise `http://<bound_addr>`).
pub fn format_compact_web_url(bound_addr: &str) -> String {
    let trimmed = bound_addr.trim();
    if let Some(port) = trimmed
        .strip_prefix("0.0.0.0:")
        .or_else(|| trimmed.strip_prefix("[::]:"))
    {
        if let Some(lan_ip) = detect_primary_lan_ipv4() {
            format!("http://{lan_ip}:{port}")
        } else {
            format!("http://{trimmed}")
        }
    } else {
        format!("http://{trimmed}")
    }
}
