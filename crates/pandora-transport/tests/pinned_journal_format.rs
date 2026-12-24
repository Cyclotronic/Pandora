//! The bus journal (`.jsonl`, one event per line) that the app writes and reads back.
//!
//! The fixture stands for a journal written by an earlier release. The reader skips lines it
//! cannot parse, so a renamed field would not raise an error but silently empty the journal; these
//! tests make that visible. Restore a changed name rather than editing the fixture. Adding a key
//! is expected to require updating the expected text on purpose.

use chrono::{TimeZone, Utc};
use pandora_transport::{BusDirection, BusEvent, BusMonitor};
use std::path::PathBuf;

/// The fixture is kept under a `.txt` name because journals (`*.jsonl`) are runtime files that the
/// repository ignores.
fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("bus_journal_lines.txt")
}

/// Loads the fixture through the real reader, which only reads journal lines from a `.jsonl` file.
fn load_fixture(tag: &str) -> Vec<BusEvent> {
    let dir = std::env::temp_dir().join(format!(
        "pandora_pinned_journal_{tag}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fixture.jsonl");
    std::fs::copy(fixture(), &path).unwrap();
    let events = BusMonitor::load_recorded_events(&path).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    events
}

#[test]
fn journal_fixture_still_loads() {
    let events = load_fixture("load");
    assert_eq!(events.len(), 3, "a line was dropped by the reader");

    let tx = &events[0];
    assert_eq!(tx.seq, 0);
    assert_eq!(
        tx.timestamp,
        Utc.with_ymd_and_hms(2026, 3, 14, 9, 0, 0).unwrap() + chrono::Duration::milliseconds(250)
    );
    assert_eq!(tx.backend, "visa");
    assert_eq!(tx.target, "FL5720A [192.0.2.10|gpib0|4]");
    assert_eq!(tx.direction, BusDirection::Tx);
    assert_eq!(tx.payload, "*IDN?");
    assert!(tx.eoi);
    assert_eq!(tx.stb, None);
    assert_eq!(tx.elapsed_us, 120);
    assert_eq!(
        tx.display_address_columns(),
        (
            "FL5720A".to_string(),
            "192.0.2.10".to_string(),
            "gpib0".to_string(),
            "4".to_string()
        )
    );

    let rx = &events[1];
    assert_eq!(rx.seq, 1);
    assert_eq!(rx.direction, BusDirection::Rx);
    assert_eq!(rx.payload, "FLUKE,5720A,0000000,1.0");
    assert_eq!(rx.elapsed_us, 2450);

    let poll = &events[2];
    assert_eq!(poll.seq, 2);
    assert_eq!(poll.direction, BusDirection::Spoll);
    assert_eq!(poll.payload, "");
    assert!(!poll.eoi);
    assert_eq!(poll.stb, Some(64));
}

#[test]
fn journal_writer_reproduces_the_fixture_line_for_line() {
    let loaded = load_fixture("rewrite_source");
    assert_eq!(loaded.len(), 3, "a line was dropped by the reader");

    let dir = std::env::temp_dir().join(format!(
        "pandora_pinned_journal_rewrite_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("journal.log");

    let monitor = BusMonitor::new();
    monitor.set_journal_path(Some(path.clone()));
    for ev in &loaded {
        monitor.broadcast(BusEvent {
            seq: 99,
            ..ev.clone()
        });
    }
    let written = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    let expected = concat!(
        "# pandora_schema_version=2\n",
        "seq|timestamp_utc|backend|target|direction|payload|eoi|stb|elapsed_us\n",
        "0|2026-03-14T09:00:00.250+00:00|visa|FL5720A [192.0.2.10\\|gpib0\\|4]|TX|*IDN?|1||120\n",
        "1|2026-03-14T09:00:00.500+00:00|visa|FL5720A [192.0.2.10\\|gpib0\\|4]|RX|FLUKE,5720A,0000000,1.0|1||2450\n",
        "2|2026-03-14T09:00:01+00:00|visa|FL5720A [192.0.2.10\\|gpib0\\|4]|SPOLL||0|64|310\n",
    );
    assert_eq!(written, expected);

    let reread = BusMonitor::load_recorded_events(&path).unwrap();
    assert_eq!(reread.len(), 3);
    assert_eq!(reread[0].target, loaded[0].target);
    assert_eq!(reread[1].payload, loaded[1].payload);
    assert_eq!(reread[2].stb, loaded[2].stb);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn bus_direction_names_are_pinned() {
    let names: Vec<String> = [
        BusDirection::Tx,
        BusDirection::Rx,
        BusDirection::Spoll,
        BusDirection::Clear,
        BusDirection::Local,
        BusDirection::AddrSwitch,
        BusDirection::GateRefused,
        BusDirection::Error,
    ]
    .iter()
    .map(|d| serde_json::to_string(d).unwrap())
    .collect();
    assert_eq!(
        names,
        [
            "\"TX\"",
            "\"RX\"",
            "\"SPOLL\"",
            "\"CLEAR\"",
            "\"LOCAL\"",
            "\"ADDR_SWITCH\"",
            "\"GATE_REFUSED\"",
            "\"ERROR\""
        ]
    );
}
