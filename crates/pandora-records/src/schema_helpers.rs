//! Shared schema constants, CSV/DSV parsers, point-ID formatting, driver label inference,
//! and datalogger log schema upgrade helpers used by record migrations and core readers.

/// Canonical deterministic test-point identifier for record matching and upgrade migrations.
pub fn point_id_for(function: &str, range_token: &str, target: f64, freq_hz: f64) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase()
    };
    format!(
        "{}_R{}_{:e}_{:.3}HZ",
        clean(function),
        clean(range_token),
        target,
        freq_hz
    )
}

/// Infers an IAL `driver_id` from a free-text model/role label (used for legacy 0.7.x records
/// that predate `CaptureHardwareContext`).
pub fn infer_driver_id_from_label(label: &str) -> Option<&'static str> {
    let up = label.to_ascii_uppercase();
    if up.contains("4808") {
        Some("datron_4808")
    } else if up.contains("4708") {
        Some("datron_4708")
    } else if up.contains("4200") {
        Some("datron_4200a")
    } else if up.contains("5730") {
        Some("fluke_5730a")
    } else if up.contains("5720") {
        Some("fluke_5720a")
    } else if up.contains("5700A/EP") || up.contains("5700AEP") {
        Some("fluke_5700aep")
    } else if up.contains("5700") {
        Some("fluke_5700a")
    } else if up.contains("5440") {
        Some("fluke_5440b")
    } else if up.contains("5450") {
        Some("fluke_5450a")
    } else if up.contains("3458") {
        Some("hp_3458a")
    } else if up.contains("5790") {
        Some("fluke_5790a")
    } else if up.contains("1281") {
        Some("datron_1281")
    } else if up.contains("1271") {
        Some("datron_1271")
    } else if up.contains("4950") {
        Some("datron_4950")
    } else if up.contains("8508") {
        Some("fluke_8508a")
    } else if up.contains("2002") {
        Some("keithley_2002")
    } else if up.contains("2001") {
        Some("keithley_2001")
    } else if up.contains("3065") {
        Some("siglent_sdm3065x")
    } else if up.contains("34420") {
        Some("hp_34420a")
    } else if up.contains("2182A") {
        Some("keithley_2182a")
    } else if up.contains("2182") {
        Some("keithley_2182")
    } else if up.contains("182") {
        Some("keithley_182")
    } else if up.contains("6010") {
        Some("mil_6010b")
    } else {
        None
    }
}

/// Legacy comma-delimited schema v2 header for 3458A stability-monitor slot logs.
pub const CAL72_CSV_V2_HEADER: &str = "timestamp_utc,elapsed_hours,slot_id,meter_id,event_kind,temp_c,cal72,cal72_ppm,cal73,cal_40k_ohm,cal_7v_ref,calnum,dcv_mean_v,rms_noise_ppm,allan_dev_ppm,nplc1_vs_100_ppm,err_codes,extra_constants,env_temp_c,env_rh_pct,env_pressure_hpa,calstr,annotation,temp_imputed";

/// Pipe-delimited (`|`) schema v3 header for 3458A stability-monitor slot logs.
pub const CAL72_CSV_HEADER: &str = "timestamp_utc|elapsed_hours|slot_id|meter_id|event_kind|temp_c|cal72|cal72_ppm|cal73|cal_40k_ohm|cal_7v_ref|calnum|dcv_mean_v|rms_noise_ppm|allan_dev_ppm|nplc1_vs_100_ppm|err_codes|extra_constants|env_temp_c|env_rh_pct|env_pressure_hpa|calstr|annotation|temp_imputed";

/// Number of columns in legacy v1 3458A slot CSV files (before `temp_imputed` was added).
pub const CAL72_CSV_LEGACY_COLUMNS: usize = 23;

/// Splits RFC-4180 CSV text into logical records, keeping embedded `\n` / `\r\n` inside
/// double-quoted fields attached to their parent record so multiline annotations round-trip cleanly.
pub fn split_csv_records(text: &str) -> Vec<String> {
    let mut records = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                cur.push('"');
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push(chars.next().unwrap());
                } else {
                    in_quotes = !in_quotes;
                }
            }
            '\r' if !in_quotes => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                records.push(std::mem::take(&mut cur));
            }
            '\n' if !in_quotes => {
                records.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        records.push(cur);
    }
    records
}

/// Splits a delimited CSV/DSV line honoring RFC-4180 double-quoted fields.
pub fn split_delimited_line(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    let _ = chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == delim {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Schema version for continuous pipe-delimited (`|`) datalogger session logs.
/// Version 1 used comma-delimited CSV; version 2 uses pipe (`|`) delimiters with explicit schema
/// header and 100 MiB line-boundary rotation.
pub const DATALOG_LOG_SCHEMA_VERSION: u32 = 2;

/// Pipe-delimited column header for continuous datalogger session logs (schema v2).
pub const DATALOG_LOG_HEADER: &str = "timestamp_utc|elapsed_secs|slot_id|function|value|unit|env_temp_c|env_rh_pct|env_pressure_hpa|resumed_after_acal|gap_before_s";

/// Legacy comma-delimited header for v1 datalogger logs.
pub const DATALOG_CSV_V1_HEADER: &str = "timestamp_utc,elapsed_secs,slot_id,function,value,unit,env_temp_c,env_rh_pct,env_pressure_hpa,resumed_after_acal,gap_before_s";

/// Detects the schema version of a datalogger log file (v2 pipe-delimited or v1 comma-delimited).
pub fn detect_datalog_log_version(text: &str) -> Option<u32> {
    let marker = pandora_transport::parse_schema_version_header(text);
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t == DATALOG_LOG_HEADER {
            return Some(marker.unwrap_or(DATALOG_LOG_SCHEMA_VERSION));
        }
        if t == DATALOG_CSV_V1_HEADER {
            return Some(marker.unwrap_or(1));
        }
        return None;
    }
    marker
}

/// Upgrades a legacy v1 comma-delimited datalogger log to schema v2 pipe-delimited (`|`) format.
pub fn upgrade_datalog_log_text(text: &str) -> Result<(String, u32), String> {
    let found = detect_datalog_log_version(text)
        .ok_or_else(|| "Not a Pandora datalogger log file.".to_string())?;
    if found > DATALOG_LOG_SCHEMA_VERSION {
        return Err(format!(
            "Datalogger log was written by a newer version of Pandora (schema {found}; supported up to {DATALOG_LOG_SCHEMA_VERSION})."
        ));
    }
    if found == DATALOG_LOG_SCHEMA_VERSION {
        return Ok((text.to_string(), found));
    }
    let mut out = String::with_capacity(text.len() + 128);
    out.push_str(&pandora_transport::format_schema_version_header(
        DATALOG_LOG_SCHEMA_VERSION,
    ));
    out.push('\n');
    out.push_str(DATALOG_LOG_HEADER);
    out.push('\n');
    let mut header_done = false;
    for rec in split_csv_records(text) {
        let t = rec.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if !header_done {
            header_done = true;
            continue;
        }
        let cols = split_delimited_line(t, ',');
        out.push_str(&pandora_transport::join_pipe_fields(&cols));
        out.push('\n');
    }
    Ok((out, found))
}
