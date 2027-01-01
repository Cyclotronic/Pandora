//! Pipe-delimited (`|`) schema-v4 record journal framing and line parsing.

use pandora_transport::{format_schema_version_header, join_pipe_fields, split_pipe_fields};
use serde_json::Value;

/// Version of the line layout written by record journals (see [`crate::record_upgrade`]).
pub const JOURNAL_SCHEMA: u32 = crate::record_upgrade::JOURNAL_SCHEMA_VERSION;

/// Pipe-delimited column header for schema-v4 record journals.
pub const JOURNAL_PIPE_HEADER: &str = "schema|kind|run_id|timestamp_utc|meta|payload_json";

/// File-name prefix of a record journal: `pandora_records_<run id>.log` (legacy: `.jsonl`).
pub const JOURNAL_FILE_PREFIX: &str = "pandora_records_";

/// File extension of a record journal written by the current schema (v4).
pub const JOURNAL_FILE_EXTENSION: &str = "log";

/// The journal file name for a run id (a run id contains only digits, `T`, `Z`, `.`, `-` and
/// lower-case hex, so it is safe in a file name).
pub fn journal_file_name(run_id: &str) -> String {
    format!("{JOURNAL_FILE_PREFIX}{run_id}.{JOURNAL_FILE_EXTENSION}")
}

/// Header lines written at the top of every schema-v4 record journal segment.
pub fn journal_v4_header_lines() -> Vec<String> {
    vec![
        format_schema_version_header(JOURNAL_SCHEMA),
        JOURNAL_PIPE_HEADER.to_string(),
    ]
}

/// Formats one canonical journal JSON `Value` (`run_start`, `point`, or `run_end`) into a
/// single schema-v4 pipe-delimited (`|`) line with lossless escaping.
pub fn format_journal_pipe_line(value: &Value) -> Result<String, String> {
    let schema = value
        .get("schema_version")
        .or_else(|| value.get("schema"))
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(JOURNAL_SCHEMA));
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    let run_id = value
        .get("run_id")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .get("record")
                .and_then(|r| r.get("run_id"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    let timestamp_utc = match kind {
        "run_start" => value
            .get("started_at")
            .and_then(Value::as_str)
            .unwrap_or(""),
        "point" => value
            .get("record")
            .and_then(|r| r.get("completed_at"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        "run_end" => value.get("ended_at").and_then(Value::as_str).unwrap_or(""),
        _ => "",
    };
    let meta = match kind {
        "run_start" => {
            let app_ver = value
                .get("app_version")
                .and_then(Value::as_str)
                .unwrap_or("");
            let stage = value
                .get("capture_stage")
                .and_then(Value::as_str)
                .unwrap_or("");
            format!("app_version={app_ver},capture_stage={stage}")
        }
        "point" => {
            let rec = value.get("record");
            let pid = rec
                .and_then(|r| r.get("point_id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let func = rec
                .and_then(|r| r.get("function"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let range = rec
                .and_then(|r| r.get("range_token"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let nom = rec
                .and_then(|r| r.get("nominal"))
                .and_then(Value::as_f64)
                .map(|v| format!("{v}"))
                .unwrap_or_default();
            format!("{pid};{func};{range};{nom}")
        }
        "run_end" => {
            let aborted = value
                .get("aborted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let pts = value
                .get("points_written")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            format!("aborted={aborted},points_written={pts}")
        }
        _ => String::new(),
    };
    let payload_json = serde_json::to_string(value).map_err(|e| e.to_string())?;
    let schema_s = schema.to_string();
    Ok(join_pipe_fields(&[
        schema_s.as_str(),
        kind,
        run_id,
        timestamp_utc,
        meta.as_str(),
        payload_json.as_str(),
    ]))
}

/// Parses one record journal line in either schema-v4 pipe-delimited (`|`) format or legacy
/// v1–v3 JSON Lines format. Returns `Ok(None)` for blank lines, `#` comments, and column headers.
pub fn parse_journal_line(line: &str) -> Result<Option<Value>, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == JOURNAL_PIPE_HEADER {
        return Ok(None);
    }
    if trimmed.starts_with('{') {
        let v = serde_json::from_str::<Value>(trimmed).map_err(|e| e.to_string())?;
        return Ok(Some(v));
    }
    let cols = split_pipe_fields(trimmed);
    if cols.len() < 6 {
        return Err(format!(
            "expected at least 6 pipe-delimited columns, found {}",
            cols.len()
        ));
    }
    let v = serde_json::from_str::<Value>(&cols[5]).map_err(|e| e.to_string())?;
    Ok(Some(v))
}
