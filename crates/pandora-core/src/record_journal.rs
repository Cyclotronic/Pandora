//! Append-only journal of the point records of one campaign run.
//!
//! The engine writes one JSON object per line (JSON Lines) to `pandora_records_<run id>.jsonl`
//! in the run's output folder: a `run_start` line, one `point` line for every point record as it
//! is emitted, and a `run_end` line. Each line is flushed (and synced on a best-effort basis) as it
//! is written, so a crash, a power cut or a later rerun never loses a record that was already
//! emitted. The apps do not load the journal back into a run; it is a safety copy for the operator.
//! A reader of it (a script, or `record_upgrade::upgrade_journal_text`) upgrades older versions
//! on read: see `docs/RECORD-FORMATS.md`.
//!
//! Writing the journal must never disturb a run: the writer never panics, and the engine drops
//! the journal after the first error (see `engine.rs`).

use crate::protocol::{CaptureStageMode, InstrumentRoles, RangePointResult};
use crate::resolved_plan::ResolvedTestPlan;
use chrono::{DateTime, Utc};
use pandora_transport::{RotatingLineWriter, DEFAULT_LOG_ROTATION_BYTES};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Version of the line layout written by this module (see [`crate::record_upgrade`]).
pub const JOURNAL_SCHEMA: u32 = crate::record_upgrade::JOURNAL_SCHEMA_VERSION;

/// File-name prefix of a record journal: `pandora_records_<run id>.jsonl`.
pub const JOURNAL_FILE_PREFIX: &str = "pandora_records_";

/// File extension of a record journal.
pub const JOURNAL_FILE_EXTENSION: &str = "jsonl";

/// The journal file name for a run id (a run id contains only digits, `T`, `Z`, `.`, `-` and
/// lower-case hex, so it is safe in a file name).
pub fn journal_file_name(run_id: &str) -> String {
    format!("{JOURNAL_FILE_PREFIX}{run_id}.{JOURNAL_FILE_EXTENSION}")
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
/// deterministic sequential segments (`<base>.part0002.jsonl`, `<base>.part0003.jsonl`, ...)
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
        let writer =
            RotatingLineWriter::open_with_max_bytes(path, max_bytes)?.with_sync_on_write(true);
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

    /// Serializes one line, writes it with a single call (rolling over cleanly on line boundaries
    /// at the configured threshold), flushes, and asks the operating system to put it on disk
    /// (best effort: a failing `sync_data` is not an error).
    fn write_line<T: Serialize>(&mut self, line: &T) -> std::io::Result<()> {
        let text = serde_json::to_string(line)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        self.writer.write_line(&text)?;
        Ok(())
    }
}
