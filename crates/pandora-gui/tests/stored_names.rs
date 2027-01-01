//! Names that are stored on users' machines or exchanged with their browsers.
//!
//! The strings pinned here are used for saved settings files and folders, saved report and export
//! file names, the web interface's request headers and the browser's saved page state. Renaming the
//! product or its crates must not change any of them: old settings would stop being found, scripts
//! and open browser pages would stop authenticating, and users' saved theme choice would be lost.
//! If one of these tests fails, the change is almost certainly a mistake; restore the old name
//! rather than editing the test.
//!
//! The old product stem is spelled in pieces on purpose so that a blanket text replacement of the
//! stem across the source tree cannot rewrite what these tests expect.

use pandora_gui::presets::{SavedBenchPreset, UserProfilesStore};
use pandora_gui::AppFlavor;

const STEM: &str = concat!("cal5", "700");
const STEM_CAP: &str = concat!("Cal5", "700");

const PRESETS_SRC: &str = include_str!("../src/presets.rs");
const RESULTS_SRC: &str = include_str!("../src/panels/results.rs");
const WEB_SERVER_SRC: &str = include_str!("../src/web_server.rs");
const WEB_UI_HTML: &str = include_str!("../src/web_ui.html");

fn assert_source_contains(source: &str, file: &str, needle: &str) {
    assert!(
        source.contains(needle),
        "stored name {needle} missing from {file}"
    );
}

#[test]
fn legacy_settings_file_is_still_migrated() {
    let dir = std::env::temp_dir().join("stored_names_legacy_settings_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let template = UserProfilesStore::with_factory_defaults_for_flavor(AppFlavor::Cal57xx);
    let mut legacy = UserProfilesStore::default();
    let mut preset: SavedBenchPreset = template.bench_presets[0].clone();
    preset.name = "stored-names-marker".to_string();
    legacy.upsert_bench(preset);
    legacy
        .save_to(&dir.join(format!("{STEM}.local.json")))
        .unwrap();

    let new_path = dir.join(AppFlavor::Cal57xx.default_store_filename());
    let loaded = UserProfilesStore::load_for_flavor(&new_path, AppFlavor::Cal57xx);
    assert_eq!(loaded.bench_presets.len(), 1);
    assert_eq!(loaded.bench_presets[0].name, "stored-names-marker");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn legacy_settings_names_are_pinned_in_source() {
    // The legacy per-user settings folders depend on environment variables, so pin the literals.
    assert_source_contains(
        PRESETS_SRC,
        "presets.rs",
        &format!("parent.join(\"{STEM}.local.json\")"),
    );
    let folder = format!(".join(\"{STEM}\")");
    assert!(
        PRESETS_SRC.matches(&folder).count() >= 3,
        "legacy settings folder {folder} must be searched under APPDATA, XDG_CONFIG_HOME and HOME"
    );
}

#[test]
fn default_output_file_names_are_pinned_in_source() {
    for needle in [
        format!("format!(\"{STEM}_as_returned_{{modes_slug}}_{{ts}}.pdf\")"),
        format!("format!(\"{STEM}_as_found_{{modes_slug}}_{{ts}}.pdf\")"),
        format!("format!(\"{STEM}_results_{{modes_slug}}_{{ts}}.csv\")"),
        format!("format!(\"{STEM}_results_{{modes_slug}}_{{ts}}.json\")"),
    ] {
        assert_source_contains(RESULTS_SRC, "panels/results.rs", &needle);
    }
}

#[test]
fn web_request_headers_are_pinned_in_source() {
    // Header names are matched in lower case by the server and sent by the page in mixed case.
    assert_source_contains(
        WEB_SERVER_SRC,
        "web_server.rs",
        &format!("\"x-{STEM}-token\""),
    );
    assert_source_contains(
        WEB_SERVER_SRC,
        "web_server.rs",
        &format!("\"x-{STEM}-pin\""),
    );
    // The page now sends the product-named token header; the server keeps accepting the legacy
    // name above so scripts and already-open old pages still authenticate.
    assert_source_contains(WEB_SERVER_SRC, "web_server.rs", "\"x-pandora-token\"");
    assert_source_contains(WEB_UI_HTML, "web_ui.html", "X-Pandora-Token");
    assert!(
        !WEB_UI_HTML.contains(&format!("X-{STEM_CAP}-Token")),
        "page should send the primary X-Pandora-Token header"
    );
}

#[test]
fn browser_storage_keys_are_pinned_in_source() {
    for key in [format!("{STEM}_web_theme"), format!("{STEM}_token")] {
        assert_source_contains(
            WEB_UI_HTML,
            "web_ui.html",
            &format!("localStorage.getItem('{key}')"),
        );
        assert_source_contains(
            WEB_UI_HTML,
            "web_ui.html",
            &format!("localStorage.setItem('{key}'"),
        );
    }
}
