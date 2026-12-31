//! Compile-time application version metadata and on-demand GitHub Releases update checker.
//! Never phones home automatically on launch — network queries run strictly when the operator
//! clicks "Check for Updates" in the Desktop UI or Web UI.

use crate::AppFlavor;
use chrono::Utc;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_VERSION_TAG: &str = concat!("v", env!("CARGO_PKG_VERSION"));
pub const APP_GIT_HASH: &str = env!("CAL5700_GIT_HASH");

/// Published binary stem of the standalone parametric analyzer.
pub const PPA_BIN_NAME: &str = "Pandora-PPA";

/// Published binary stem of the standalone GPIB gateway workbench utility.
pub const GATEWAY_BIN_NAME: &str = "Pandora-Gateway";

pub const REPO_WEB_URL: &str = "https://github.com/Cyclotronic/Pandora";
pub const RELEASES_WEB_URL: &str = "https://github.com/Cyclotronic/Pandora/releases";
pub const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/Cyclotronic/Pandora/releases/latest";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAvailability {
    UpToDate,
    UpdateAvailable,
    AheadOfRelease,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub size_bytes: u64,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckReport {
    pub current_version: String,
    pub git_hash: String,
    pub platform: String,
    pub latest_tag: String,
    pub latest_version: String,
    pub release_name: String,
    pub published_at: String,
    pub html_url: String,
    pub matched_asset: Option<ReleaseAssetInfo>,
    pub sha256_asset_url: Option<String>,
    pub notes_excerpt: String,
    pub availability: UpdateAvailability,
    pub checked_at_utc: String,
}

#[derive(Debug, Clone, Default)]
pub enum UpdateUiState {
    #[default]
    Idle,
    Checking,
    Checked(Box<UpdateCheckReport>),
    Failed {
        message: String,
        checked_at_utc: String,
    },
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GithubAssetDto {
    name: String,
    #[serde(default)]
    size: u64,
    browser_download_url: String,
}

pub fn platform_label() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-amd64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "windows-arm64"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-amd64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-arm64"
    } else if cfg!(all(target_os = "windows", target_arch = "x86")) {
        "windows-i386"
    } else if cfg!(all(target_os = "linux", target_arch = "x86")) {
        "linux-i386"
    } else if cfg!(all(target_os = "linux", target_arch = "arm")) {
        "linux-armhf"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-arm64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "macos-amd64"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        std::env::consts::OS
    }
}

/// Platform tail shared by every release asset name (`Pandora-<app>-<tail>`).
fn asset_platform_tail(target_os: &str, target_arch: &str) -> Option<&'static str> {
    match (target_os, target_arch) {
        ("windows", "x86_64") => Some("windows-amd64.exe"),
        ("windows", "aarch64") => Some("windows-arm64.exe"),
        ("linux", "x86_64") => Some("linux-amd64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("linux", "x86") => Some("linux-i386"),
        ("linux", "arm") => Some("linux-armhf"),
        ("macos", "aarch64") => Some("macos-arm64"),
        ("macos", "x86_64") => Some("macos-amd64"),
        _ => None,
    }
}

/// Release asset name for the app whose published binary stem is `stem` (for example
/// `Pandora-PPA`), on the given target.
pub fn expected_asset_name_for_stem_target(
    stem: &str,
    target_os: &str,
    target_arch: &str,
) -> Option<String> {
    asset_platform_tail(target_os, target_arch).map(|tail| format!("{stem}-{tail}"))
}

pub fn expected_asset_name_for_target(
    flavor: AppFlavor,
    target_os: &str,
    target_arch: &str,
) -> Option<String> {
    expected_asset_name_for_stem_target(flavor.bin_name(), target_os, target_arch)
}

pub fn expected_asset_name(flavor: AppFlavor) -> Option<String> {
    expected_asset_name_for_target(flavor, std::env::consts::OS, std::env::consts::ARCH)
}

/// Normalizes a version string such as `"v0.2.4"` or `"0.2.4-rc.1"` into `"0.2.4"` + `(0, 2, 4)`
/// and whether a pre-release suffix (`-alpha`, `-rc1`, etc.) is attached.
pub fn parse_semver_tuple(raw: &str) -> Option<((u64, u64, u64), Option<String>)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, (!p.is_empty()).then(|| p.to_string())),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some(((major, minor, patch), pre))
}

/// Compares `current` against `latest_tag` following SemVer rules:
/// - `Ordering::Less` => `latest_tag` is newer than `current` (`UpdateAvailable`)
/// - `Ordering::Equal` => `UpToDate`
/// - `Ordering::Greater` => local build is ahead of latest published tag (`AheadOfRelease`)
pub fn compare_versions(current: &str, latest_tag: &str) -> Ordering {
    match (parse_semver_tuple(current), parse_semver_tuple(latest_tag)) {
        (Some((c_ver, c_pre)), Some((l_ver, l_pre))) => match c_ver.cmp(&l_ver) {
            Ordering::Equal => match (&c_pre, &l_pre) {
                (None, None) => Ordering::Equal,
                // 0.2.4-rc1 < 0.2.4 final
                (Some(_), None) => Ordering::Less,
                // 0.2.4 final > 0.2.4-rc1
                (None, Some(_)) => Ordering::Greater,
                (Some(a), Some(b)) => a.cmp(b),
            },
            other => other,
        },
        _ => current
            .trim()
            .trim_start_matches(['v', 'V'])
            .cmp(latest_tag.trim().trim_start_matches(['v', 'V'])),
    }
}

fn summarize_release_notes(raw_body: &str, max_lines: usize, max_chars: usize) -> String {
    let mut lines_out = Vec::new();
    let mut total_chars = 0usize;
    for raw_line in raw_body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !lines_out.is_empty() && lines_out.last() != Some(&String::new()) {
                lines_out.push(String::new());
            }
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches("### ")
            .trim_start_matches("## ")
            .trim_start_matches("# ")
            .replace("**", "");
        total_chars += cleaned.len();
        lines_out.push(cleaned);
        if lines_out.len() >= max_lines || total_chars >= max_chars {
            lines_out.push("… (open release page for full notes)".to_string());
            break;
        }
    }
    while lines_out.last().is_some_and(|s| s.is_empty()) {
        lines_out.pop();
    }
    lines_out.join("\n")
}

pub fn parse_github_release_json(
    json_str: &str,
    current_version: &str,
    git_hash: &str,
    expected_asset: Option<&str>,
) -> Result<UpdateCheckReport, String> {
    let dto: GithubReleaseDto = serde_json::from_str(json_str)
        .map_err(|e| format!("Unexpected GitHub release JSON: {e}"))?;

    let latest_tag = dto.tag_name.trim().to_string();
    if latest_tag.is_empty() {
        return Err("GitHub release payload had an empty tag_name".to_string());
    }
    let latest_version = latest_tag.trim_start_matches(['v', 'V']).to_string();
    let availability = match compare_versions(current_version, &latest_tag) {
        Ordering::Less => UpdateAvailability::UpdateAvailable,
        Ordering::Equal => UpdateAvailability::UpToDate,
        Ordering::Greater => UpdateAvailability::AheadOfRelease,
    };

    let matched_asset = expected_asset.and_then(|target_name| {
        dto.assets
            .iter()
            .find(|a| a.name == target_name)
            .map(|a| ReleaseAssetInfo {
                name: a.name.clone(),
                size_bytes: a.size,
                download_url: a.browser_download_url.clone(),
            })
    });

    let sha256_asset_url = expected_asset.and_then(|target_name| {
        let sha_name = format!("{target_name}.sha256");
        dto.assets
            .iter()
            .find(|a| a.name == sha_name)
            .map(|a| a.browser_download_url.clone())
    });

    let release_name = dto
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&latest_tag)
        .to_string();

    let published_at = dto
        .published_at
        .as_deref()
        .map(|s| s.trim().trim_end_matches('Z').replace('T', " "))
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s} UTC"))
        .unwrap_or_else(|| "Unknown".to_string());

    let html_url = dto
        .html_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{RELEASES_WEB_URL}/tag/{latest_tag}"));

    let notes_excerpt = summarize_release_notes(dto.body.as_deref().unwrap_or(""), 16, 1200);

    Ok(UpdateCheckReport {
        current_version: current_version.to_string(),
        git_hash: git_hash.to_string(),
        platform: platform_label().to_string(),
        latest_tag,
        latest_version,
        release_name,
        published_at,
        html_url,
        matched_asset,
        sha256_asset_url,
        notes_excerpt,
        availability,
        checked_at_utc: Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
    })
}

/// Synchronously queries GitHub Releases for the latest published version of `cal5700`.
pub fn fetch_latest_release(flavor: AppFlavor) -> Result<UpdateCheckReport, String> {
    fetch_latest_release_for_stem(flavor.bin_name())
}

/// Same query for an app identified only by its published binary stem (`Pandora-PPA`).
pub fn fetch_latest_release_for_stem(stem: &str) -> Result<UpdateCheckReport, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(6))
        .timeout_read(Duration::from_secs(10))
        .build();

    let ua = format!("{stem}/{APP_VERSION} (+{REPO_WEB_URL})");

    let response = agent
        .get(LATEST_RELEASE_API_URL)
        .set("User-Agent", &ua)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| match err {
            ureq::Error::Status(404, _) => "No published releases found on GitHub yet.".to_string(),
            ureq::Error::Status(403, _) | ureq::Error::Status(429, _) => {
                "GitHub API rate limit reached — open the Releases page directly in your browser."
                    .to_string()
            }
            ureq::Error::Status(code, _) => {
                format!("GitHub API returned HTTP {code}.")
            }
            ureq::Error::Transport(t) => {
                format!("Could not reach api.github.com (isolated lab network or offline): {t}")
            }
        })?;

    let body = response
        .into_string()
        .map_err(|e| format!("Failed reading GitHub response body: {e}"))?;

    parse_github_release_json(
        &body,
        APP_VERSION,
        APP_GIT_HASH,
        expected_asset_name_for_stem_target(stem, std::env::consts::OS, std::env::consts::ARCH)
            .as_deref(),
    )
}

/// Spawns a non-blocking background thread to query GitHub Releases and repaint the egui window.
pub fn spawn_update_check(flavor: AppFlavor, slot: Arc<Mutex<UpdateUiState>>, ctx: egui::Context) {
    spawn_update_check_for_stem(flavor.bin_name(), slot, ctx);
}

/// As [`spawn_update_check`], for an app identified by its published binary stem.
pub fn spawn_update_check_for_stem(
    stem: &'static str,
    slot: Arc<Mutex<UpdateUiState>>,
    ctx: egui::Context,
) {
    {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*guard, UpdateUiState::Checking) {
            return;
        }
        *guard = UpdateUiState::Checking;
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        let next_state = match fetch_latest_release_for_stem(stem) {
            Ok(report) => UpdateUiState::Checked(Box::new(report)),
            Err(message) => UpdateUiState::Failed {
                message,
                checked_at_utc: Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
            },
        };
        if let Ok(mut guard) = slot.lock() {
            *guard = next_state;
        }
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_tags_and_multi_digit_patches() {
        assert_eq!(compare_versions("0.2.3", "v0.2.4"), Ordering::Less);
        assert_eq!(compare_versions("0.2.4", "v0.2.4"), Ordering::Equal);
        assert_eq!(compare_versions("v0.2.4", "0.2.4"), Ordering::Equal);
        assert_eq!(compare_versions("0.2.4", "v0.2.10"), Ordering::Less);
        assert_eq!(compare_versions("0.3.0", "v0.2.99"), Ordering::Greater);
        assert_eq!(compare_versions("0.2.4-rc1", "v0.2.4"), Ordering::Less);
        assert_eq!(compare_versions("0.2.4", "v0.2.4-rc1"), Ordering::Greater);
    }

    #[test]
    fn parses_github_release_payload_and_matches_platform_binary() {
        let sample = r###"{
            "tag_name": "v0.6.0",
            "name": "v0.6.0 — Pandora Metrology Suite",
            "html_url": "https://github.com/Cyclotronic/Pandora/releases/tag/v0.6.0",
            "published_at": "2026-12-06T20:45:00Z",
            "body": "## Highlights\n- **Added** in-app version check\n- Improved 3458A status readout",
            "assets": [
                {
                    "name": "Pandora-57xx-windows-amd64.exe",
                    "size": 12451840,
                    "browser_download_url": "https://github.com/Cyclotronic/Pandora/releases/download/v0.6.0/Pandora-57xx-windows-amd64.exe"
                },
                {
                    "name": "Pandora-57xx-windows-amd64.exe.sha256",
                    "size": 92,
                    "browser_download_url": "https://github.com/Cyclotronic/Pandora/releases/download/v0.6.0/Pandora-57xx-windows-amd64.exe.sha256"
                }
            ]
        }"###;

        let rep = parse_github_release_json(
            sample,
            "0.2.4",
            "62c7fac",
            Some("Pandora-57xx-windows-amd64.exe"),
        )
        .expect("release JSON should parse");

        assert_eq!(rep.availability, UpdateAvailability::UpdateAvailable);
        assert_eq!(rep.latest_tag, "v0.6.0");
        assert_eq!(rep.latest_version, "0.6.0");
        assert_eq!(rep.published_at, "2026-12-06 20:45:00 UTC");
        let asset = rep.matched_asset.expect("windows asset matched");
        assert_eq!(asset.name, "Pandora-57xx-windows-amd64.exe");
        assert_eq!(asset.size_bytes, 12_451_840);
        assert!(rep.sha256_asset_url.is_some());
        assert!(rep.notes_excerpt.contains("Added in-app version check"));
    }

    #[test]
    fn maps_release_assets_for_arm64_and_intel_targets() {
        assert_eq!(
            expected_asset_name_for_target(AppFlavor::Cal57xx, "linux", "aarch64"),
            Some("Pandora-57xx-linux-arm64".to_string())
        );
        assert_eq!(
            expected_asset_name_for_target(AppFlavor::Study3458a, "linux", "aarch64"),
            Some("Pandora-3458A-linux-arm64".to_string())
        );
        assert_eq!(
            expected_asset_name_for_target(AppFlavor::Datron4708, "linux", "aarch64"),
            Some("Pandora-Datron-linux-arm64".to_string())
        );
        assert_eq!(
            expected_asset_name_for_target(AppFlavor::Cal57xx, "macos", "x86_64"),
            Some("Pandora-57xx-macos-amd64".to_string())
        );
        assert_eq!(
            expected_asset_name_for_target(AppFlavor::Study3458a, "windows", "aarch64"),
            Some("Pandora-3458A-windows-arm64.exe".to_string())
        );
    }

    #[test]
    fn maps_release_assets_for_32_bit_targets() {
        for (flavor, stem) in [
            (AppFlavor::Cal57xx, "Pandora-57xx"),
            (AppFlavor::Study3458a, "Pandora-3458A"),
            (AppFlavor::Datron4708, "Pandora-Datron"),
        ] {
            // 32-bit Windows release builds are dropped; only 64-bit Windows assets exist.
            assert_eq!(
                expected_asset_name_for_target(flavor, "windows", "x86"),
                None
            );
            assert_eq!(
                expected_asset_name_for_target(flavor, "linux", "x86"),
                Some(format!("{stem}-linux-i386"))
            );
            assert_eq!(
                expected_asset_name_for_target(flavor, "linux", "arm"),
                Some(format!("{stem}-linux-armhf"))
            );
        }
        // A 32-bit build must never be offered a 64-bit file, and the reverse.
        assert_ne!(
            expected_asset_name_for_target(AppFlavor::Cal57xx, "linux", "arm"),
            expected_asset_name_for_target(AppFlavor::Cal57xx, "linux", "aarch64")
        );
        assert_ne!(
            expected_asset_name_for_target(AppFlavor::Cal57xx, "windows", "x86"),
            expected_asset_name_for_target(AppFlavor::Cal57xx, "windows", "x86_64")
        );
    }

    #[test]
    fn maps_ppa_release_assets_for_all_eight_targets() {
        for (os, arch, tail) in [
            ("windows", "x86_64", "windows-amd64.exe"),
            ("windows", "aarch64", "windows-arm64.exe"),
            ("linux", "x86_64", "linux-amd64"),
            ("linux", "aarch64", "linux-arm64"),
            ("linux", "x86", "linux-i386"),
            ("linux", "arm", "linux-armhf"),
            ("macos", "aarch64", "macos-arm64"),
            ("macos", "x86_64", "macos-amd64"),
        ] {
            assert_eq!(
                expected_asset_name_for_stem_target("Pandora-PPA", os, arch),
                Some(format!("Pandora-PPA-{tail}"))
            );
        }
        assert_eq!(
            expected_asset_name_for_stem_target("Pandora-PPA", "windows", "x86"),
            None
        );
        assert_eq!(
            expected_asset_name_for_stem_target("Pandora-PPA", "freebsd", "x86_64"),
            None
        );
    }

    #[test]
    fn ppa_release_payload_matches_ppa_asset_not_another_app() {
        let sample = r###"{
            "tag_name": "v9.0.0",
            "assets": [
                {"name": "Pandora-57xx-linux-amd64", "size": 1, "browser_download_url": "https://example.invalid/57xx"},
                {"name": "Pandora-PPA-linux-amd64", "size": 2, "browser_download_url": "https://example.invalid/ppa"},
                {"name": "Pandora-PPA-linux-amd64.sha256", "size": 3, "browser_download_url": "https://example.invalid/ppa.sha"}
            ]
        }"###;
        let expected = expected_asset_name_for_stem_target("Pandora-PPA", "linux", "x86_64");
        let rep = parse_github_release_json(sample, "0.1.0", "abc", expected.as_deref()).unwrap();
        assert_eq!(
            rep.matched_asset.unwrap().download_url,
            "https://example.invalid/ppa"
        );
        assert_eq!(
            rep.sha256_asset_url.as_deref(),
            Some("https://example.invalid/ppa.sha")
        );
    }
}
