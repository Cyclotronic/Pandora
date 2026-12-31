//! Append-only journal of the point records of one campaign run.
//!
//! The engine writes one pipe-delimited (`|`) record per line (schema v4) to
//! `pandora_records_<run id>.log` in the run's output folder: a `run_start` line, one `point`
//! line for every point record as it is emitted, and a `run_end` line. Each line is flushed
//! (and synced on a best-effort basis) as it is written, so a crash, a power cut or a later
//! rerun never loses a record that was already emitted. The apps do not load the journal back
//! into a run; it is a safety copy for the operator. A reader of it (a script, or
//! `record_upgrade::upgrade_journal_text`) upgrades older JSONL versions (v1–v3) on read:
//! see `docs/RECORD-FORMATS.md`.
//!
//! Writing the journal must never disturb a run: the writer never panics, and the engine drops
//! the journal after the first error (see `engine.rs`).

use crate::protocol::{CaptureStageMode, InstrumentRoles, RangePointResult};
use crate::resolved_plan::ResolvedTestPlan;
use chrono::{DateTime, Utc};
use pandora_transport::{
    format_schema_version_header, join_pipe_fields, split_pipe_fields, RotatingLineWriter,
    DEFAULT_LOG_ROTATION_BYTES,
};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Version of the line layout written by this module (see [`crate::record_upgrade`]).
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

#[derive(Serialize)]
struct RunStartLine<'a> {
    schema: u32,
    schema_version: u32,
    kind: &'static str,
    run_id: &'a str,
    started_at: DateTime<Utc>,
    app_version: &'static str,
    capture_stage: CaptureStageMode,
    instrument_roles: &'a InstrumentRoles,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_plan: Option<&'a ResolvedTestPlan>,
}

#[derive(Serialize)]
struct PointLine<'a> {
    schema: u32,
    kind: &'static str,
    record: &'a RangePointResult,
}

#[derive(Serialize)]
struct RunEndLine<'a> {
    schema: u32,
    kind: &'static str,
    run_id: &'a str,
    ended_at: DateTime<Utc>,
    aborted: bool,
    points_written: u64,
}

/// Writer for the record journal of one run.
///
/// Rolls over cleanly on line boundaries at [`DEFAULT_LOG_ROTATION_BYTES`] (100 MiB) into
/// deterministic sequential segments (`<base>.part0002.log`, `<base>.part0003.log`, ...)
/// with no retention cap and no deletion of rotated segments.
#[derive(Debug)]
pub struct RecordJournal {
    writer: RotatingLineWriter,
    run_id: String,
    points_written: u64,
}

impl RecordJournal {
    /// Opens (creating the folder and file when needed) the journal of `run_id` in `dir`, in append
    /// mode with the default 100 MiB line-boundary rotation threshold. Returns an error instead of
    /// panicking when the folder or file cannot be created.
    pub fn open(dir: &Path, run_id: &str) -> std::io::Result<Self> {
        Self::open_with_max_bytes(dir, run_id, DEFAULT_LOG_ROTATION_BYTES)
    }

    /// Opens the journal of `run_id` in `dir` with a custom line-boundary rotation threshold
    /// `max_bytes` (useful for tests; production code uses [`Self::open`] at 100 MiB).
    pub fn open_with_max_bytes(dir: &Path, run_id: &str, max_bytes: u64) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(journal_file_name(run_id));
        let writer = RotatingLineWriter::open_with_max_bytes(path, max_bytes)?
            .with_sync_on_write(true)
            .with_header_lines(journal_v4_header_lines());
        Ok(Self {
            writer,
            run_id: run_id.to_string(),
            points_written: 0,
        })
    }

    /// Base path (segment 1) of this journal.
    pub fn path(&self) -> &Path {
        self.writer.base_path()
    }

    /// Currently active segment path being written to.
    pub fn active_segment_path(&self) -> &Path {
        self.writer.active_path()
    }

    /// All existing on-disk segments of this journal in chronological order.
    pub fn segment_paths(&self) -> Vec<PathBuf> {
        self.writer.segment_paths()
    }

    /// Number of `point` lines written so far.
    pub fn points_written(&self) -> u64 {
        self.points_written
    }

    /// Writes the `run_start` line, including the immutable resolved test plan when available.
    pub fn write_run_start(
        &mut self,
        capture_stage: CaptureStageMode,
        roles: &InstrumentRoles,
        resolved_plan: Option<&ResolvedTestPlan>,
    ) -> std::io::Result<()> {
        let run_id = self.run_id.clone();
        self.write_line(&RunStartLine {
            schema: JOURNAL_SCHEMA,
            schema_version: JOURNAL_SCHEMA,
            kind: "run_start",
            run_id: &run_id,
            started_at: Utc::now(),
            app_version: env!("CARGO_PKG_VERSION"),
            capture_stage,
            instrument_roles: roles,
            resolved_plan,
        })
    }

    /// Writes one `point` line holding the full record exactly as emitted.
    pub fn write_point(&mut self, record: &RangePointResult) -> std::io::Result<()> {
        self.write_line(&PointLine {
            schema: JOURNAL_SCHEMA,
            kind: "point",
            record,
        })?;
        self.points_written += 1;
        Ok(())
    }

    /// Writes the `run_end` line.
    pub fn write_run_end(&mut self, aborted: bool) -> std::io::Result<()> {
        let run_id = self.run_id.clone();
        let points_written = self.points_written;
        self.write_line(&RunEndLine {
            schema: JOURNAL_SCHEMA,
            kind: "run_end",
            run_id: &run_id,
            ended_at: Utc::now(),
            aborted,
            points_written,
        })
    }

    /// Serializes one line into schema-v4 pipe-delimited format, writes it with a single call
    /// (rolling over cleanly on line boundaries at the configured threshold), flushes, and asks
    /// the operating system to put it on disk (best effort: a failing `sync_data` is not an error).
    fn write_line<T: Serialize>(&mut self, line: &T) -> std::io::Result<()> {
        let value = serde_json::to_value(line)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let text = format_journal_pipe_line(&value)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        #[cfg(test)]
        test_faults::check_and_record_write(self.writer.base_path())?;
        self.writer.write_line(&text)?;
        #[cfg(test)]
        test_faults::note_write_succeeded(self.writer.base_path());
        Ok(())
    }
}

#[cfg(test)]
mod test_faults {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct DirWriteFault {
        dir: PathBuf,
        succeed_writes: usize,
        writes_succeeded: Arc<AtomicUsize>,
        armed: Arc<AtomicBool>,
        failed_attempts: Arc<AtomicUsize>,
    }

    static DIR_WRITE_FAULTS: Mutex<Vec<DirWriteFault>> = Mutex::new(Vec::new());

    fn normalize_dir(dir: &Path) -> PathBuf {
        dir.components().collect()
    }

    /// Scoped RAII handle that fails `RecordJournal` writes in `dir` after `succeed_writes`
    /// successful line writes while armed, without disturbing parallel tests in other folders.
    pub struct JournalWriteFaultGuard {
        armed: Arc<AtomicBool>,
        writes_succeeded: Arc<AtomicUsize>,
        failed_attempts: Arc<AtomicUsize>,
    }

    impl JournalWriteFaultGuard {
        /// Arms a write failure in `dir` after `succeed_writes` successful `write_line` calls.
        pub fn arm(dir: &Path, succeed_writes: usize) -> Self {
            let dir = normalize_dir(dir);
            let armed = Arc::new(AtomicBool::new(true));
            let writes_succeeded = Arc::new(AtomicUsize::new(0));
            let failed_attempts = Arc::new(AtomicUsize::new(0));
            let mut guard = DIR_WRITE_FAULTS.lock().unwrap_or_else(|e| e.into_inner());
            guard.retain(|entry| entry.dir != dir);
            guard.push(DirWriteFault {
                dir,
                succeed_writes,
                writes_succeeded: writes_succeeded.clone(),
                armed: armed.clone(),
                failed_attempts: failed_attempts.clone(),
            });
            Self {
                armed,
                writes_succeeded,
                failed_attempts,
            }
        }

        /// Clears the injected write failure so subsequent writes proceed normally.
        pub fn clear(&self) {
            self.armed.store(false, Ordering::SeqCst);
        }

        /// Re-arms the write failure immediately (since `writes_succeeded` already exceeds the threshold
        /// or with `succeed_writes` already reached).
        pub fn rearm(&self) {
            self.armed.store(true, Ordering::SeqCst);
        }

        /// Number of `write_line` calls that succeeded under this guard.
        pub fn writes_succeeded(&self) -> usize {
            self.writes_succeeded.load(Ordering::SeqCst)
        }

        /// Number of `write_line` calls rejected by this guard.
        pub fn failed_attempts(&self) -> usize {
            self.failed_attempts.load(Ordering::SeqCst)
        }

        /// Returns a shared handle to the armed flag so another thread can clear the fault.
        pub fn clone_armed_handle(&self) -> Arc<AtomicBool> {
            self.armed.clone()
        }
    }

    impl Drop for JournalWriteFaultGuard {
        fn drop(&mut self) {
            self.armed.store(false, Ordering::SeqCst);
            if let Ok(mut guard) = DIR_WRITE_FAULTS.lock() {
                guard.retain(|entry| !Arc::ptr_eq(&entry.armed, &self.armed));
            }
        }
    }

    fn find_fault(journal_base_path: &Path) -> Option<DirWriteFault> {
        let dir = normalize_dir(journal_base_path.parent()?);
        let guard = DIR_WRITE_FAULTS.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().find(|e| e.dir == dir).cloned()
    }

    pub(super) fn check_and_record_write(journal_base_path: &Path) -> std::io::Result<()> {
        let Some(entry) = find_fault(journal_base_path) else {
            return Ok(());
        };
        if entry.armed.load(Ordering::SeqCst)
            && entry.writes_succeeded.load(Ordering::SeqCst) >= entry.succeed_writes
        {
            entry.failed_attempts.fetch_add(1, Ordering::SeqCst);
            return Err(std::io::Error::other(
                "injected mid-run record journal write failure",
            ));
        }
        Ok(())
    }

    pub(super) fn note_write_succeeded(journal_base_path: &Path) {
        if let Some(entry) = find_fault(journal_base_path) {
            entry.writes_succeeded.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
pub use test_faults::JournalWriteFaultGuard;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CalibrationPhase, SampleBurstStats, SpecGrade};

    fn dummy_point(index: usize) -> RangePointResult {
        RangePointResult {
            index,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            point_label: format!("{} V", index + 1),
            nominal_setpoint: Some((index + 1) as f64),
            nominal: (index + 1) as f64,
            unit: "V".to_string(),
            freq_hz: 0.0,
            spec_ppm: 10.0,
            ref_uncert_ppm: None,
            tur: None,
            pre_stats: SampleBurstStats::compute_with_discard(
                (index + 1) as f64,
                vec![(index + 1) as f64],
                0,
                None,
            ),
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Pass,
            post_grade: None,
            pct_of_spec_pre: 0.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "test".to_string(),
            skipped_reason: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: None,
            run_id: Some("run-fault-test".to_string()),
            attempt: Some(1),
            capture_stage: Some(CaptureStageMode::AsFound),
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: format!("pt-{index}"),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        }
    }

    #[test]
    fn fault_guard_fails_after_n_writes_and_recovers_without_losing_count() {
        let dir = std::env::temp_dir().join(format!(
            "pandora_record_journal_fault_guard_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let roles = InstrumentRoles {
            source: Some("Fluke 5720A".to_string()),
            reference_meter: Some("HP 3458A".to_string()),
            ac_transfer_standard: None,
            environment_sensor: None,
        };
        let fault = JournalWriteFaultGuard::arm(&dir, 2);
        let mut journal = RecordJournal::open(&dir, "run-fault-test").unwrap();
        journal
            .write_run_start(CaptureStageMode::AsFound, &roles, None)
            .unwrap();
        journal.write_point(&dummy_point(0)).unwrap();
        assert_eq!(journal.points_written(), 1);
        assert_eq!(fault.writes_succeeded(), 2);

        let err = journal.write_point(&dummy_point(1)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        assert_eq!(journal.points_written(), 1);
        assert_eq!(fault.failed_attempts(), 1);

        fault.clear();
        journal.write_point(&dummy_point(1)).unwrap();
        assert_eq!(journal.points_written(), 2);

        fault.rearm();
        assert!(journal.write_point(&dummy_point(2)).is_err());
        assert_eq!(journal.points_written(), 2);

        fault.clear();
        journal.write_point(&dummy_point(2)).unwrap();
        assert_eq!(journal.points_written(), 3);
        journal.write_run_end(false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
