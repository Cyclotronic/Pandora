//! Upgrading older saved records to the current layout.
//!
//! Every file format that Pandora writes and later reads back carries an explicit integer schema
//! version, and has a chain of small pure functions, one per version step (`vN -> vN+1`). A reader
//! runs the chain on the raw JSON value (or CSV text) before deserializing into the current
//! struct, so a file from an earlier release loads like a current one. A file from a **newer**
//! release than this program is refused with a clear message and never loaded.
//!
//! Rules every step follows:
//!
//! * A step only fills a new field with a value that can be derived honestly from the data that
//!   is already in the record (for example `point_id` is rebuilt with `point_id_for`). Anything
//!   that cannot be derived stays absent and is shown as unknown. Nothing is invented.
//! * A step only fills a field that is absent or empty, so it is safe on a record that already has
//!   the field (a file with no version, or one written by a development build, may have it).
//! * The original file is never modified. [`upgrade_path`] (the `--upgrade-records` command line
//!   flag and the "Upgrade file" button) writes an upgraded copy next to it, named
//!   `<name>.v<N>.<ext>`.
//!
//! To add a version: bump the format's `*_SCHEMA_VERSION`, add one step function to its `*_STEPS`
//! list, and add one fixture to `tests/fixtures/records/`. See `docs/RECORD-FORMATS.md`.

use crate::schema_helpers::point_id_for;
use serde_json::{Map, Value};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Current version of the results / session dataset JSON (also the `ExportCsvJson` bundle).
pub const DATASET_SCHEMA_VERSION: u32 = 4;
/// Current version of the record journal (`pandora_records_<run id>.log`; legacy `.jsonl`).
pub const JOURNAL_SCHEMA_VERSION: u32 = 4;
/// Current version of the stability-monitor slot log (`<slot>_cal72.csv`, pipe-delimited from v3).
pub const SLOT_CSV_SCHEMA_VERSION: u32 = 3;
/// Current version of the calibrator backup manifest (`.cal5700.json`).
pub const VAULT_SCHEMA_VERSION: u32 = 1;
/// Current version of the stability-monitor session checkpoint JSON.
pub const CHECKPOINT_SCHEMA_VERSION: u32 = 1;
/// Current version of the app settings (`*.local.json`) and portable `*.config.json` bundles.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Current version of the PPA setup file (`Pandora-PPA.local.json`).
pub const PPA_SETTINGS_SCHEMA_VERSION: u32 = 1;

/// First line of a slot CSV (a comment, which every reader of the file skips) naming its version.
pub const SLOT_CSV_VERSION_PREFIX: &str = "# pandora_schema_version=";

/// Why a file could not be read or upgraded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UpgradeError {
    /// The file was written by a newer release of Pandora than this one.
    #[error("{what} was written by a newer version of Pandora (file format version {found}; this version reads up to {supported}). Update Pandora to open it. The file was not changed.")]
    Newer {
        what: &'static str,
        found: u32,
        supported: u32,
    },
    /// The content is not what the format says it is.
    #[error("{0}")]
    Invalid(String),
    /// A file could not be read or written.
    #[error("{0}")]
    Io(String),
}

/// One version step on a JSON value: takes a value of version `N` and returns it as `N + 1`
/// (including setting the version marker).
pub type JsonStep = fn(Value) -> Result<Value, UpgradeError>;
/// One version step on CSV text.
pub type TextStep = fn(&str) -> Result<String, UpgradeError>;

/// Steps of the dataset JSON; entry `i` upgrades version `i + 1` to `i + 2`.
pub const DATASET_STEPS: &[JsonStep] = &[dataset_v1_to_v2, dataset_v2_to_v3, dataset_v3_to_v4];
/// Steps of one record journal line.
pub const JOURNAL_STEPS: &[JsonStep] = &[
    journal_line_v1_to_v2,
    journal_line_v2_to_v3,
    journal_line_v3_to_v4,
];
/// Steps of the slot log text.
pub const SLOT_CSV_STEPS: &[TextStep] = &[slot_csv_v1_to_v2, slot_csv_v2_to_v3];
/// Steps of the calibrator backup manifest (none yet).
pub const VAULT_STEPS: &[JsonStep] = &[];
/// Steps of the stability-monitor checkpoint (none yet).
pub const CHECKPOINT_STEPS: &[JsonStep] = &[];
/// Steps of the settings files (none yet).
pub const SETTINGS_STEPS: &[JsonStep] = &[];
/// Steps of the PPA setup file (none yet).
pub const PPA_SETTINGS_STEPS: &[JsonStep] = &[];

/// The version a JSON object declares in `schema_version`; a file without the field is version 1.
pub fn declared_version(v: &Value) -> u32 {
    v.get("schema_version")
        .and_then(Value::as_u64)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        .unwrap_or(1)
}

fn check_version(what: &'static str, found: u32, current: u32) -> Result<(), UpgradeError> {
    if found > current {
        return Err(UpgradeError::Newer {
            what,
            found,
            supported: current,
        });
    }
    if found == 0 {
        return Err(UpgradeError::Invalid(format!(
            "{what} declares format version 0, which never existed."
        )));
    }
    Ok(())
}

/// Runs a JSON chain from `found` to `current`.
pub fn run_json_chain(
    what: &'static str,
    steps: &[JsonStep],
    current: u32,
    found: u32,
    mut v: Value,
) -> Result<Value, UpgradeError> {
    check_version(what, found, current)?;
    for from in found..current {
        v = steps[(from - 1) as usize](v)?;
    }
    Ok(v)
}

/// Runs a text chain from `found` to `current`.
pub fn run_text_chain(
    what: &'static str,
    steps: &[TextStep],
    current: u32,
    found: u32,
    text: &str,
) -> Result<String, UpgradeError> {
    check_version(what, found, current)?;
    let mut out = text.to_string();
    for from in found..current {
        out = steps[(from - 1) as usize](&out)?;
    }
    Ok(out)
}

/// Upgrades a parsed JSON value of a format whose version is the top-level `schema_version`.
/// Returns the upgraded value and the version it had.
fn upgrade_json_value(
    what: &'static str,
    steps: &[JsonStep],
    current: u32,
    v: Value,
) -> Result<(Value, u32), UpgradeError> {
    let found = declared_version(&v);
    let out = run_json_chain(what, steps, current, found, v)?;
    Ok((out, found))
}

/// Upgrades a calibrator backup manifest value (refuses a newer one).
pub fn upgrade_vault_value(v: Value) -> Result<(Value, u32), UpgradeError> {
    upgrade_json_value(
        "The calibrator backup",
        VAULT_STEPS,
        VAULT_SCHEMA_VERSION,
        v,
    )
}

/// Upgrades a stability-monitor checkpoint value (refuses a newer one).
pub fn upgrade_checkpoint_value(v: Value) -> Result<(Value, u32), UpgradeError> {
    upgrade_json_value(
        "The stability-monitor checkpoint",
        CHECKPOINT_STEPS,
        CHECKPOINT_SCHEMA_VERSION,
        v,
    )
}

/// Upgrades a settings value (refuses a newer one).
pub fn upgrade_settings_value(v: Value) -> Result<(Value, u32), UpgradeError> {
    upgrade_json_value(
        "The settings file",
        SETTINGS_STEPS,
        SETTINGS_SCHEMA_VERSION,
        v,
    )
}

/// Upgrades a PPA setup value (refuses a newer one).
pub fn upgrade_ppa_settings_value(v: Value) -> Result<(Value, u32), UpgradeError> {
    upgrade_json_value(
        "The PPA setup file",
        PPA_SETTINGS_STEPS,
        PPA_SETTINGS_SCHEMA_VERSION,
        v,
    )
}

// ---------------------------------------------------------------------------------------------
// Dataset JSON
// ---------------------------------------------------------------------------------------------

/// Brings any of the three shapes the results loader accepts (dataset file, `ExportCsvJson`
/// bundle, bare array of records) into the dataset shape, keeping its declared version.
fn normalize_dataset_shape(v: Value) -> Result<Value, UpgradeError> {
    match v {
        Value::Array(results) => {
            let mut o = Map::new();
            o.insert("schema_version".into(), 1.into());
            o.insert("saved_at_utc".into(), latest_completed_at(&results));
            o.insert("results".into(), Value::Array(results));
            Ok(Value::Object(o))
        }
        Value::Object(mut o) => {
            if !o.contains_key("results") {
                return Err(UpgradeError::Invalid(
                    "Invalid calibration results JSON: no \"results\" list".into(),
                ));
            }
            let is_bundle = o.contains_key("config") || o.contains_key("generated_at_utc");
            if is_bundle {
                if let Some(generated) = o.remove("generated_at_utc") {
                    o.insert("saved_at_utc".into(), generated);
                }
                if let Some(tags) = o
                    .get("config")
                    .and_then(|c| c.get("user_tags"))
                    .filter(|t| !t.is_null())
                    .cloned()
                {
                    o.insert("user_tags".into(), tags);
                }
                o.remove("config");
                o.remove("total_points");
            }
            if !o.contains_key("saved_at_utc") {
                let results = o
                    .get("results")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                o.insert("saved_at_utc".into(), latest_completed_at(&results));
            }
            Ok(Value::Object(o))
        }
        _ => Err(UpgradeError::Invalid(
            "Invalid calibration results JSON: expected an object or a list".into(),
        )),
    }
}

/// The time of the newest record: the honest save time of a file that does not carry one. An
/// empty list has no such time, so the present moment is used.
fn latest_completed_at(results: &[Value]) -> Value {
    results
        .iter()
        .filter_map(|r| r.get("completed_at").and_then(Value::as_str))
        .max()
        .map(|s| Value::String(s.to_string()))
        .unwrap_or_else(|| Value::String(chrono::Utc::now().to_rfc3339()))
}

/// Upgrades a results file value (any of the three accepted shapes) to the current dataset shape.
/// Returns the value and the version the file declared (1 when it declares none).
pub fn upgrade_dataset_value(v: Value) -> Result<(Value, u32), UpgradeError> {
    let shaped = normalize_dataset_shape(v)?;
    upgrade_json_value(
        "The results file",
        DATASET_STEPS,
        DATASET_SCHEMA_VERSION,
        shaped,
    )
}

/// Fills `point_id` of one point record from its function, range, planned target and frequency,
/// when the record has none. The same derivation as `RangePointResult::effective_point_id`.
fn fill_point_id(record: &mut Value) {
    let Some(o) = record.as_object_mut() else {
        return;
    };
    let missing = match o.get("point_id") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    };
    if !missing {
        return;
    }
    let function = o.get("function").and_then(Value::as_str);
    let range = o.get("range_token").and_then(Value::as_str);
    let target = o
        .get("nominal_setpoint")
        .and_then(Value::as_f64)
        .or_else(|| o.get("nominal").and_then(Value::as_f64));
    let freq = o.get("freq_hz").and_then(Value::as_f64);
    if let (Some(function), Some(range), Some(target), Some(freq)) = (function, range, target, freq)
    {
        o.insert(
            "point_id".into(),
            Value::String(point_id_for(function, range, target, freq)),
        );
    }
}

/// Dataset v1 -> v2: records gain `point_id` (rebuilt from the point), `readback_at` and
/// `failed_attempts` (not derivable: they stay absent, which reads as unknown / none).
fn dataset_v1_to_v2(mut v: Value) -> Result<Value, UpgradeError> {
    if let Some(results) = v.get_mut("results").and_then(Value::as_array_mut) {
        for r in results {
            fill_point_id(r);
        }
    }
    if let Some(o) = v.as_object_mut() {
        o.insert("schema_version".into(), 2.into());
    }
    Ok(v)
}

/// Dataset v2 -> v3: datasets gain `resolved_plans` (immutable resolved test plans captured at
/// campaign start, `DESIGN.md` Section 5.2). Older files do not contain a resolved plan, so the
/// field stays absent and reads as empty rather than inventing one.
fn dataset_v2_to_v3(mut v: Value) -> Result<Value, UpgradeError> {
    if let Some(o) = v.as_object_mut() {
        o.insert("schema_version".into(), 3.into());
    }
    Ok(v)
}

/// Derives an honest partial `capture_context` from legacy `instrument_roles` / `readback_source`
/// when absent. Fields that cannot be derived (such as SI hardware ranges or mode flags) stay
/// absent rather than being invented.
fn fill_legacy_capture_context(record: &mut Value) {
    let Some(o) = record.as_object_mut() else {
        return;
    };
    if o.get("capture_context").is_some_and(|c| !c.is_null()) {
        return;
    }
    let src_drv = o
        .get("instrument_roles")
        .and_then(|r| r.get("source"))
        .and_then(Value::as_str)
        .and_then(crate::schema_helpers::infer_driver_id_from_label);
    let ref_drv = o
        .get("instrument_roles")
        .and_then(|r| r.get("reference_meter"))
        .and_then(Value::as_str)
        .and_then(crate::schema_helpers::infer_driver_id_from_label)
        .or_else(|| {
            o.get("readback_source")
                .and_then(Value::as_str)
                .and_then(crate::schema_helpers::infer_driver_id_from_label)
        });
    if src_drv.is_none() && ref_drv.is_none() {
        return;
    }
    let mut ctx = Map::new();
    if let Some(s) = src_drv {
        ctx.insert("source_driver_id".into(), Value::String(s.to_string()));
        ctx.insert(
            "source_footprint_id".into(),
            Value::String(format!("FP_LEGACY_{}", s.to_ascii_uppercase())),
        );
    }
    if let Some(r) = ref_drv {
        ctx.insert("reference_driver_id".into(), Value::String(r.to_string()));
        ctx.insert(
            "reference_footprint_id".into(),
            Value::String(format!("FP_LEGACY_{}", r.to_ascii_uppercase())),
        );
    }
    if let Some(tok) = o.get("range_token").and_then(Value::as_str) {
        if !tok.is_empty() {
            ctx.insert("source_range_token".into(), Value::String(tok.to_string()));
        }
    }
    if let Some(lbl) = o.get("dmm_range_label").and_then(Value::as_str) {
        if !lbl.is_empty() {
            ctx.insert(
                "reference_range_token".into(),
                Value::String(lbl.to_string()),
            );
        }
    }
    o.insert("capture_context".into(), Value::Object(ctx));
}

/// Dataset v3 -> v4: datasets gain optional `evaluation_profile` and records gain optional
/// `capture_context` (participating Footprints, driver IDs, SI ranges, mode flags) for live
/// post-capture uncertainty recalculation. Legacy records with `instrument_roles` or
/// `readback_source` receive an honestly derived partial `capture_context`; unavailable fields
/// stay absent.
fn dataset_v3_to_v4(mut v: Value) -> Result<Value, UpgradeError> {
    if let Some(results) = v.get_mut("results").and_then(Value::as_array_mut) {
        for r in results {
            fill_legacy_capture_context(r);
        }
    }
    if let Some(o) = v.as_object_mut() {
        o.insert("schema_version".into(), 4.into());
    }
    Ok(v)
}

// ---------------------------------------------------------------------------------------------
// Record journal
// ---------------------------------------------------------------------------------------------

/// A record journal read into memory, upgraded to the current version.
#[derive(Debug, Clone, PartialEq)]
pub struct JournalFile {
    /// Version the file was written in.
    pub found_version: u32,
    /// Every line, upgraded to the current version.
    pub lines: Vec<Value>,
    /// The last line was cut off (the program stopped while writing it) and was left out.
    pub partial_last_line: bool,
}

/// Journal v1 -> v2: every line says `"schema": 2`; the `run_start` line gains `schema_version`;
/// every `point` record gains `point_id`.
fn journal_line_v1_to_v2(mut line: Value) -> Result<Value, UpgradeError> {
    let kind = line
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(o) = line.as_object_mut() {
        o.insert("schema".into(), 2.into());
        if kind == "run_start" {
            o.insert("schema_version".into(), 2.into());
        }
    }
    if kind == "point" {
        if let Some(rec) = line.get_mut("record") {
            fill_point_id(rec);
        }
    }
    Ok(line)
}

/// Journal v2 -> v3: every line says `"schema": 3`; `run_start` gains `resolved_plan` (immutable
/// resolved test plan, `DESIGN.md` Section 5.2). Not derivable from an older journal, so it stays
/// absent rather than inventing one.
fn journal_line_v2_to_v3(mut line: Value) -> Result<Value, UpgradeError> {
    let kind = line
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(o) = line.as_object_mut() {
        o.insert("schema".into(), 3.into());
        if kind == "run_start" {
            o.insert("schema_version".into(), 3.into());
        }
    }
    Ok(line)
}

/// Journal v3 -> v4: wire format moves from JSON Lines to pipe-delimited (`|`) records with
/// explicit `# pandora_schema_version=4` header and lossless `payload_json` column. Every line
/// declares `"schema": 4` (and `run_start` declares `"schema_version": 4`).
fn journal_line_v3_to_v4(mut line: Value) -> Result<Value, UpgradeError> {
    let kind = line
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(o) = line.as_object_mut() {
        o.insert("schema".into(), 4.into());
        if kind == "run_start" {
            o.insert("schema_version".into(), 4.into());
        }
    }
    Ok(line)
}

/// Formats upgraded journal lines into schema-v4 pipe-delimited (`|`) text with explicit
/// `# pandora_schema_version=4` and column headers.
pub fn format_journal_v4_text(lines: &[Value]) -> Result<String, UpgradeError> {
    let mut out = String::new();
    for h in crate::journal_wire::journal_v4_header_lines() {
        out.push_str(&h);
        out.push('\n');
    }
    for l in lines {
        let pipe_line = crate::journal_wire::format_journal_pipe_line(l)
            .map_err(|e| UpgradeError::Invalid(format!("Could not write a journal line: {e}")))?;
        out.push_str(&pipe_line);
        out.push('\n');
    }
    Ok(out)
}

/// The version a journal line declares: `schema_version` (journal v2 on) or `schema`.
fn journal_line_version(line: &Value) -> Option<u32> {
    line.get("schema_version")
        .or_else(|| line.get("schema"))
        .and_then(Value::as_u64)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// Reads a record journal from `path` — automatically concatenating all 100 MiB rotated segments
/// (`<base>.jsonl`, `<base>.part0002.jsonl`, ...) in chronological order — and upgrades every line.
pub fn upgrade_journal_path(path: &Path) -> Result<JournalFile, UpgradeError> {
    let segments = pandora_transport::rotated_segment_paths(path);
    let files = if segments.is_empty() {
        vec![path.to_path_buf()]
    } else {
        segments
    };
    let mut combined = String::new();
    for seg in files {
        let bytes = std::fs::read(&seg).map_err(|e| {
            UpgradeError::Invalid(format!(
                "Could not read record journal segment {}: {e}",
                seg.display()
            ))
        })?;
        combined.push_str(&String::from_utf8_lossy(&bytes));
        if !combined.ends_with('\n') {
            combined.push('\n');
        }
    }
    upgrade_journal_text(&combined)
}

/// Reads journal text (either schema-v4 pipe-delimited or legacy v1–v3 JSONL) and upgrades every
/// line to the current version. The version comes from `# pandora_schema_version=N` or the
/// `run_start` line. A cut-off last line (a crash) is left out and reported.
pub fn upgrade_journal_text(text: &str) -> Result<JournalFile, UpgradeError> {
    let header_version = pandora_transport::parse_schema_version_header(text);
    if let Some(v) = header_version {
        check_version("The record journal", v, JOURNAL_SCHEMA_VERSION)?;
    }
    let mut parsed: Vec<Value> = Vec::new();
    let mut partial_last_line = false;
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty() && !l.starts_with('#') && *l != crate::journal_wire::JOURNAL_PIPE_HEADER
        })
        .collect();
    for (i, l) in lines.iter().enumerate() {
        match crate::journal_wire::parse_journal_line(l) {
            Ok(Some(v)) => parsed.push(v),
            Ok(None) => {}
            Err(_) if i + 1 == lines.len() => partial_last_line = true,
            Err(e) => {
                return Err(UpgradeError::Invalid(format!(
                    "The record journal has an unreadable line {}: {e}",
                    i + 1
                )))
            }
        }
    }
    let found = match parsed.first() {
        None => header_version.unwrap_or(JOURNAL_SCHEMA_VERSION),
        Some(first) if first.get("kind").and_then(Value::as_str) == Some("run_start") => {
            header_version
                .or_else(|| journal_line_version(first))
                .unwrap_or(1)
        }
        Some(_) => {
            return Err(UpgradeError::Invalid(
                "The record journal does not start with a run_start line.".into(),
            ))
        }
    };
    check_version("The record journal", found, JOURNAL_SCHEMA_VERSION)?;
    let mut out = Vec::with_capacity(parsed.len());
    for line in parsed {
        out.push(run_json_chain(
            "The record journal",
            JOURNAL_STEPS,
            JOURNAL_SCHEMA_VERSION,
            found,
            line,
        )?);
    }
    Ok(JournalFile {
        found_version: found,
        lines: out,
        partial_last_line,
    })
}

// ---------------------------------------------------------------------------------------------
// Stability-monitor slot CSV
// ---------------------------------------------------------------------------------------------

/// The column count of the native slot CSV before `temp_imputed` was added (version 1).
const SLOT_CSV_V1_COLUMNS: usize = crate::schema_helpers::CAL72_CSV_LEGACY_COLUMNS;

/// The version of a slot log text: the `# pandora_schema_version=N` comment when there is one,
/// otherwise inferred from the header (pipe-delimited is v3, comma-delimited with `temp_imputed`
/// is v2, comma-delimited without `temp_imputed` is v1).
/// `None` when the text is not a native slot log (an external tool's layout, or empty).
pub fn slot_csv_version(text: &str) -> Option<u32> {
    let mut marker = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix(SLOT_CSV_VERSION_PREFIX) {
            marker = rest.trim().parse::<u32>().ok().or(marker);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with("timestamp_utc|elapsed_hours|slot_id|") {
            return Some(marker.unwrap_or(3));
        }
        if line.starts_with("timestamp_utc,elapsed_hours,slot_id,") {
            return Some(marker.unwrap_or(if line.ends_with(",temp_imputed") {
                2
            } else {
                1
            }));
        }
        return None;
    }
    None
}

/// Removes any version comment and puts `# pandora_schema_version=<n>` first.
pub fn set_slot_csv_version(text: &str, n: u32) -> String {
    let mut out = format!("{SLOT_CSV_VERSION_PREFIX}{n}\n");
    for line in text.lines() {
        if line.trim().starts_with(SLOT_CSV_VERSION_PREFIX) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Slot CSV v1 -> v2: header and every row gain the `temp_imputed` column (short rows are padded
/// with empty fields first; the new value is `0`, "measured"). No existing value changes. A row
/// wider than the version 1 layout is an error (the file is not a version 1 file).
fn slot_csv_v1_to_v2(text: &str) -> Result<String, UpgradeError> {
    let mut out = String::with_capacity(text.len() + text.lines().count() * 4 + 64);
    let mut header_done = false;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            if !t.starts_with(SLOT_CSV_VERSION_PREFIX) {
                out.push_str(line);
                out.push('\n');
            }
            continue;
        }
        if !header_done {
            header_done = true;
            out.push_str(crate::schema_helpers::CAL72_CSV_V2_HEADER);
        } else {
            let n = crate::schema_helpers::split_delimited_line(t, ',').len();
            if n > SLOT_CSV_V1_COLUMNS {
                return Err(UpgradeError::Invalid(
                    "A slot CSV row is wider than the version 1 layout.".into(),
                ));
            }
            out.push_str(t);
            for _ in n..SLOT_CSV_V1_COLUMNS {
                out.push(',');
            }
            out.push_str(",0");
        }
        out.push('\n');
    }
    Ok(set_slot_csv_version(&out, 2))
}

/// Slot log v2 -> v3: converts comma-delimited RFC-4180 CSV (including any quoted fields or
/// multiline annotations) into single-line pipe-delimited (`|`) format with lossless escaping and
/// `# pandora_schema_version=3`.
fn slot_csv_v2_to_v3(text: &str) -> Result<String, UpgradeError> {
    let mut out = String::with_capacity(text.len() + 64);
    let mut header_done = false;
    for record in crate::schema_helpers::split_csv_records(text) {
        let t = record.trim();
        if t.is_empty() || t.starts_with('#') {
            if !t.starts_with(SLOT_CSV_VERSION_PREFIX) && !t.is_empty() {
                out.push_str(&record);
                out.push('\n');
            }
            continue;
        }
        if !header_done {
            header_done = true;
            out.push_str(crate::schema_helpers::CAL72_CSV_HEADER);
        } else {
            let cols = crate::schema_helpers::split_delimited_line(t, ',');
            out.push_str(&pandora_transport::join_pipe_fields(&cols));
        }
        out.push('\n');
    }
    Ok(set_slot_csv_version(&out, 3))
}

/// Upgrades slot CSV text to the current version. Returns the text and the version it had.
/// Text that is not a native slot CSV is an error.
pub fn upgrade_slot_csv_text(text: &str) -> Result<(String, u32), UpgradeError> {
    let found = slot_csv_version(text)
        .ok_or_else(|| UpgradeError::Invalid("Not a Pandora stability-monitor slot CSV.".into()))?;
    let out = run_text_chain(
        "The slot file",
        SLOT_CSV_STEPS,
        SLOT_CSV_SCHEMA_VERSION,
        found,
        text,
    )?;
    Ok((out, found))
}

// ---------------------------------------------------------------------------------------------
// Upgrade action: write an upgraded copy next to the original
// ---------------------------------------------------------------------------------------------

/// What [`upgrade_path`] did with one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeOutcome {
    /// An upgraded copy was written.
    Upgraded {
        source: PathBuf,
        copy: PathBuf,
        from_version: u32,
        to_version: u32,
        note: Option<String>,
    },
    /// The file is already at the current version; nothing was written.
    AlreadyCurrent { source: PathBuf, version: u32 },
    /// The file is not a Pandora record file (folders skip these).
    NotARecord { source: PathBuf },
    /// The file could not be upgraded; the message says why.
    Failed { source: PathBuf, message: String },
}

impl UpgradeOutcome {
    /// One line for the operator.
    pub fn describe(&self) -> String {
        match self {
            Self::Upgraded {
                source,
                copy,
                from_version,
                to_version,
                note,
            } => format!(
                "{}: upgraded from version {from_version} to {to_version}; copy written to {}{}",
                source.display(),
                copy.display(),
                note.as_ref().map(|n| format!(" ({n})")).unwrap_or_default()
            ),
            Self::AlreadyCurrent { source, version } => format!(
                "{}: already at the current version ({version}); nothing written",
                source.display()
            ),
            Self::NotARecord { source } => {
                format!("{}: not a Pandora record file; skipped", source.display())
            }
            Self::Failed { source, message } => {
                format!("{}: NOT upgraded: {message}", source.display())
            }
        }
    }

    pub fn is_failure(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }
}

/// Path of the upgraded copy: `<name>.v<N>.<ext>` next to `source`.
pub fn upgraded_copy_path(source: &Path, version: u32) -> PathBuf {
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match source.extension() {
        Some(ext) => format!("{stem}.v{version}.{}", ext.to_string_lossy()),
        None => format!("{stem}.v{version}"),
    };
    source.with_file_name(name)
}

/// Writes `bytes` to a new file; an existing file is never replaced.
fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), UpgradeError> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                UpgradeError::Io(format!(
                    "{} already exists; it was not overwritten. Move or delete it and try again.",
                    path.display()
                ))
            } else {
                UpgradeError::Io(format!("Could not create {}: {e}", path.display()))
            }
        })?;
    f.write_all(bytes)
        .and_then(|_| f.flush())
        .and_then(|_| f.sync_all())
        .map_err(|e| UpgradeError::Io(format!("Could not write {}: {e}", path.display())))
}

/// Which format a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dataset,
    Journal,
    SlotCsv,
    Vault,
    Checkpoint,
    Settings,
    PpaSettings,
}

fn classify_json(v: &Value) -> Option<Kind> {
    if v.is_array() {
        return Some(Kind::Dataset);
    }
    let o = v.as_object()?;
    if o.contains_key("payload_sha256") && o.contains_key("active_constants") {
        Some(Kind::Vault)
    } else if o.contains_key("monitoring_active") && o.contains_key("updated_at_utc") {
        Some(Kind::Checkpoint)
    } else if o.contains_key("results") {
        Some(Kind::Dataset)
    } else if o.contains_key("family") && o.contains_key("endpoint") && o.contains_key("topology") {
        Some(Kind::PpaSettings)
    } else if o.contains_key("bench_presets")
        || o.contains_key("workflow_presets")
        || o.contains_key("last_session")
    {
        Some(Kind::Settings)
    } else {
        None
    }
}

/// Upgrades one file: writes `<name>.v<N>.<ext>` next to it and leaves the original untouched.
pub fn upgrade_file(source: &Path) -> UpgradeOutcome {
    let fail = |message: String| UpgradeOutcome::Failed {
        source: source.to_path_buf(),
        message,
    };
    let bytes = match std::fs::read(source) {
        Ok(b) => b,
        Err(e) => return fail(format!("Could not read the file: {e}")),
    };
    let text = String::from_utf8_lossy(&bytes);
    let ext = source
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    let not_a_record = || UpgradeOutcome::NotARecord {
        source: source.to_path_buf(),
    };
    let current_of = |kind: Kind| match kind {
        Kind::Dataset => DATASET_SCHEMA_VERSION,
        Kind::Journal => JOURNAL_SCHEMA_VERSION,
        Kind::SlotCsv => SLOT_CSV_SCHEMA_VERSION,
        Kind::Vault => VAULT_SCHEMA_VERSION,
        Kind::Checkpoint => CHECKPOINT_SCHEMA_VERSION,
        Kind::Settings => SETTINGS_SCHEMA_VERSION,
        Kind::PpaSettings => PPA_SETTINGS_SCHEMA_VERSION,
    };

    let file_name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    // Each branch gives (kind, found version, upgraded bytes, note).
    let result: Result<(Kind, u32, Vec<u8>, Option<String>), UpgradeError> = match ext.as_str() {
        "jsonl" => upgrade_journal_path(source).and_then(|j| {
            if j.lines.is_empty() {
                return Err(UpgradeError::Invalid("The journal is empty.".into()));
            }
            let out = format_journal_v4_text(&j.lines)?;
            let note = j
                .partial_last_line
                .then(|| "a cut-off last line was left out".to_string());
            Ok((Kind::Journal, j.found_version, out.into_bytes(), note))
        }),
        "log" if file_name.starts_with(crate::journal_wire::JOURNAL_FILE_PREFIX) => {
            upgrade_journal_path(source).and_then(|j| {
                if j.lines.is_empty() {
                    return Err(UpgradeError::Invalid("The journal is empty.".into()));
                }
                let out = format_journal_v4_text(&j.lines)?;
                let note = j
                    .partial_last_line
                    .then(|| "a cut-off last line was left out".to_string());
                Ok((Kind::Journal, j.found_version, out.into_bytes(), note))
            })
        }
        "csv" => {
            if slot_csv_version(&text).is_none() {
                return not_a_record();
            }
            upgrade_slot_csv_text(&text)
                .map(|(t, found)| (Kind::SlotCsv, found, t.into_bytes(), None))
        }
        "json" => {
            let Ok(value) = serde_json::from_str::<Value>(&text) else {
                return not_a_record();
            };
            let Some(kind) = classify_json(&value) else {
                return not_a_record();
            };
            let upgraded = match kind {
                Kind::Dataset => upgrade_dataset_value(value),
                Kind::Vault => upgrade_vault_value(value),
                Kind::Checkpoint => upgrade_checkpoint_value(value),
                Kind::Settings => upgrade_settings_value(value),
                Kind::PpaSettings => upgrade_ppa_settings_value(value),
                Kind::Journal | Kind::SlotCsv => return not_a_record(),
            };
            upgraded.and_then(|(v, found)| {
                serde_json::to_string_pretty(&v)
                    .map(|mut s| {
                        s.push('\n');
                        (kind, found, s.into_bytes(), None)
                    })
                    .map_err(|e| UpgradeError::Invalid(format!("Could not write JSON: {e}")))
            })
        }
        _ => return not_a_record(),
    };
    let (kind, found, out, note) = match result {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let current = current_of(kind);
    if found >= current {
        return UpgradeOutcome::AlreadyCurrent {
            source: source.to_path_buf(),
            version: found,
        };
    }
    let copy = upgraded_copy_path(source, current);
    match write_new_file(&copy, &out) {
        Ok(()) => UpgradeOutcome::Upgraded {
            source: source.to_path_buf(),
            copy,
            from_version: found,
            to_version: current,
            note,
        },
        Err(e) => fail(e.to_string()),
    }
}

/// Upgrades a file, or every file directly inside a folder (not its sub-folders; files that are
/// not Pandora records, earlier upgraded copies and `.pre-migration` copies are skipped).
pub fn upgrade_path(path: &Path) -> Vec<UpgradeOutcome> {
    if !path.is_dir() {
        return vec![upgrade_file(path)];
    }
    let mut files: Vec<PathBuf> = match std::fs::read_dir(path) {
        Ok(rd) => rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect(),
        Err(e) => {
            return vec![UpgradeOutcome::Failed {
                source: path.to_path_buf(),
                message: format!("Could not read the folder: {e}"),
            }]
        }
    };
    files.sort();
    files
        .iter()
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            !name.ends_with(".pre-migration")
                && !is_upgraded_copy_name(&name)
                && !pandora_transport::is_rotated_segment_path(p)
        })
        .map(|p| upgrade_file(p))
        .collect()
}

/// `true` for a file name like `results.v2.json`.
fn is_upgraded_copy_name(name: &str) -> bool {
    let parts: Vec<&str> = name.rsplitn(3, '.').collect();
    // rsplitn: [ext, "v<N>", rest]
    parts.len() == 3
        && parts[1].len() > 1
        && parts[1].starts_with('v')
        && parts[1][1..].chars().all(|c| c.is_ascii_digit())
}

/// The `--upgrade-records <file-or-folder>` command: prints one line per file and returns the
/// process exit code (0 when nothing failed).
pub fn run_upgrade_records_cli(path: &Path) -> i32 {
    if !path.exists() {
        eprintln!("{}: no such file or folder", path.display());
        return 2;
    }
    let outcomes = upgrade_path(path);
    let mut failed = false;
    for o in &outcomes {
        if o.is_failure() {
            eprintln!("{}", o.describe());
            failed = true;
        } else {
            println!("{}", o.describe());
        }
    }
    if outcomes.is_empty() {
        println!("{}: no files", path.display());
    }
    i32::from(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_has_one_step_per_version() {
        assert_eq!(DATASET_STEPS.len() as u32 + 1, DATASET_SCHEMA_VERSION);
        assert_eq!(JOURNAL_STEPS.len() as u32 + 1, JOURNAL_SCHEMA_VERSION);
        assert_eq!(SLOT_CSV_STEPS.len() as u32 + 1, SLOT_CSV_SCHEMA_VERSION);
        assert_eq!(VAULT_STEPS.len() as u32 + 1, VAULT_SCHEMA_VERSION);
        assert_eq!(CHECKPOINT_STEPS.len() as u32 + 1, CHECKPOINT_SCHEMA_VERSION);
        assert_eq!(SETTINGS_STEPS.len() as u32 + 1, SETTINGS_SCHEMA_VERSION);
        assert_eq!(
            PPA_SETTINGS_STEPS.len() as u32 + 1,
            PPA_SETTINGS_SCHEMA_VERSION
        );
    }

    #[test]
    fn upgraded_copy_names() {
        assert_eq!(
            upgraded_copy_path(Path::new("a/results.json"), 2),
            Path::new("a/results.v2.json")
        );
        assert_eq!(
            upgraded_copy_path(Path::new("Pandora-57xx.local.json"), 3),
            Path::new("Pandora-57xx.local.v3.json")
        );
        assert!(is_upgraded_copy_name("results.v2.json"));
        assert!(!is_upgraded_copy_name("results.json"));
        assert!(!is_upgraded_copy_name("v.json"));
    }

    #[test]
    fn version_defaults_to_one_and_newer_is_refused() {
        assert_eq!(declared_version(&serde_json::json!({})), 1);
        assert_eq!(
            declared_version(&serde_json::json!({"schema_version": 7})),
            7
        );
        let err = upgrade_vault_value(serde_json::json!({"schema_version": 9})).unwrap_err();
        assert!(matches!(err, UpgradeError::Newer { found: 9, .. }));
        assert!(err.to_string().contains("newer version of Pandora"));
    }
}
