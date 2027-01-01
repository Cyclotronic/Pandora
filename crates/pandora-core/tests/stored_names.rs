//! Names that are stored on users' machines or exchanged with their tools.
//!
//! The strings pinned here are written into saved backup files, into saved settings (hashed web
//! PINs) and into the environment of installed setups. Renaming the product or its crates must not
//! change any of them: a changed backup extension hides old backups from the restore picker, and a
//! changed hash salt makes every stored web PIN stop matching. If one of these tests fails, the
//! change is almost certainly a mistake; restore the old name rather than editing the test.
//!
//! The old product stem is spelled in pieces on purpose so that a blanket text replacement of the
//! stem across the source tree cannot rewrite what these tests expect.

use pandora_core::vault::capture_calibrator_backup;
use pandora_core::{WebSecurityConfig, DEFAULT_WEB_PIN};
use pandora_instruments::fluke5700::Fluke5700Driver;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};

const STEM: &str = concat!("cal5", "700");
const STEM_UPPER: &str = concat!("CAL5", "700");

const LIB_SRC: &str = include_str!("../src/lib.rs");
const VAULT_SRC: &str = include_str!("../src/vault.rs");
const GUM_MC_SRC: &str = include_str!("../../pandora-analysis/src/gum_mc.rs");
const RECORD_JOURNAL_SRC: &str = include_str!("../../pandora-records/src/journal_wire.rs");

const FIXED_SALT_HEX: &str = "00112233445566778899aabbccddeeff";
const FIXED_PIN: &str = "4321";
const FIXED_PIN_DIGEST: &str = "ce52cc930bb5646814d3991810c4b8b763b8c36dfdd7e10638d240aca9af8195";
const FIXED_SESSION_TOKEN: &str = "009ae2d0e66e0ee912825bc8f045352c639fba3f267963ea";
const FIXED_SESSION_TOKEN_NO_PIN: &str = "9fdeae3cd39684e552f3ffde1bba666dfc0318fcdbb21b56";

const DEFAULT_SALT_HEX: &str = "63616c353730302d7765622d73616c74";
const DEFAULT_PIN_DIGEST: &str = "1212402e09e3ec1b6d700c53e329b34ec75c800c64c3d3cfd2b37d0fadf12054";
const DEFAULT_SESSION_TOKEN: &str = "09cb82f3d2462430cfbefc299392cc733679bcd39b4887b9";

fn fixed_config(pin_digest: Option<&str>) -> WebSecurityConfig {
    WebSecurityConfig {
        enabled: false,
        bind_addr: "127.0.0.1:6380".to_string(),
        pin_salt_hex: FIXED_SALT_HEX.to_string(),
        pin_sha256_hex: pin_digest.map(str::to_string),
    }
}

#[test]
fn pin_digest_is_pinned_for_fixed_salt() {
    // Uses the "-pin-v1:" hash prefix.
    let cfg = fixed_config(Some(FIXED_PIN_DIGEST));
    assert!(cfg.verify_pin(FIXED_PIN));
    assert!(!cfg.verify_pin("4322"));
}

#[test]
fn session_token_is_pinned_for_fixed_salt() {
    // Uses the "-web-session-v1:" hash prefix, with and without a stored PIN digest.
    assert_eq!(
        fixed_config(Some(FIXED_PIN_DIGEST)).session_token(),
        FIXED_SESSION_TOKEN
    );
    assert_eq!(
        fixed_config(None).session_token(),
        FIXED_SESSION_TOKEN_NO_PIN
    );
}

#[test]
fn default_web_security_has_no_pin_and_legacy_default_pin_digest_is_pinned() {
    let cfg = WebSecurityConfig::default();
    assert!(!cfg.has_pin(), "Web Control PIN must be off by default");
    assert_eq!(cfg.pin_sha256_hex, None);
    assert!(cfg.verify_pin(""));

    // Verify legacy/preset DEFAULT_WEB_PIN digest compatibility with fixed salt
    let mut preset = WebSecurityConfig {
        pin_salt_hex: DEFAULT_SALT_HEX.to_string(),
        ..WebSecurityConfig::default()
    };
    preset.pin_sha256_hex = Some(DEFAULT_PIN_DIGEST.to_string());
    assert_eq!(preset.session_token(), DEFAULT_SESSION_TOKEN);
    assert!(preset.verify_pin(DEFAULT_WEB_PIN));
}

#[test]
fn per_config_salt_prefix_is_pinned_in_source() {
    // The per-config salt is built from the clock when a PIN is set, so its prefix cannot be
    // checked by calling the function; pin the literal in the source instead.
    let needle = format!("b\"{STEM}-pin-salt:\"");
    assert!(
        LIB_SRC.contains(&needle),
        "PIN salt prefix {needle} missing from lib.rs"
    );
}

#[test]
fn hash_prefixes_are_pinned_in_source() {
    for tail in ["-pin-v1:", "-web-session-v1:"] {
        let needle = format!("b\"{STEM}{tail}\"");
        assert!(
            LIB_SRC.contains(&needle),
            "hash prefix {needle} missing from lib.rs"
        );
    }
}

#[test]
fn backup_file_name_keeps_stored_extension() {
    let hub = TransportHub::new();
    let sess = hub
        .open_session(
            "Sim",
            EndpointConfig::Simulated {
                profile: "default".into(),
                pad: 9,
            },
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_42v: false,
            },
        )
        .unwrap();
    let mut fluke = Fluke5700Driver::new(sess);
    let dir = std::env::temp_dir().join("stored_names_backup_ext_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let (path, manifest) = capture_calibrator_backup(&mut fluke, &dir).unwrap();
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let stamp = manifest.captured_at.format("%Y%m%dT%H%M%SZ").to_string();
    let serial = manifest
        .serial
        .trim()
        .replace(|c: char| !c.is_alphanumeric(), "_");
    assert_eq!(name, format!("{serial}_{stamp}.{STEM}.json"));
    assert!(name.ends_with(&format!(".{STEM}.json")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backup_name_is_pinned_in_source() {
    let needle = format!("\"{{}}_{{}}.{STEM}.json\"");
    assert!(
        VAULT_SRC.contains(&needle),
        "backup name {needle} missing from vault.rs"
    );
}

#[test]
fn suncal_environment_variables_are_pinned_in_source() {
    for tail in ["_SUNCAL_BIN", "_SUNCAL_PYTHON"] {
        let needle = format!("\"{STEM_UPPER}{tail}\"");
        assert!(
            GUM_MC_SRC.contains(&needle),
            "environment variable {needle} missing from gum_mc.rs"
        );
    }
}

#[test]
fn record_journal_file_name_is_pinned() {
    // Written beside the results of every run; the prefix and extension are how a person (or a
    // script) finds the journals, so they must not change.
    assert_eq!(
        pandora_core::record_journal::journal_file_name("20261216T153000.123Z-0123abcd"),
        "pandora_records_20261216T153000.123Z-0123abcd.log"
    );
    let needle = "\"pandora_records_\"";
    assert!(
        RECORD_JOURNAL_SRC.contains(needle),
        "journal file-name prefix {needle} missing from record_journal.rs"
    );
}
