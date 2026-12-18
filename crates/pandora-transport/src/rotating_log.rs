//! Line-boundary rotating append-only log writer and multi-segment reader.
//!
//! Every continuous on-disk log in Pandora (flight logs, optional bus session journals,
//! session recordings, activity/fault logs, and per-run record journals) rolls over cleanly
//! at [`DEFAULT_LOG_ROTATION_BYTES`] (100 MiB) on line boundaries with **no retention cap
//! and no deletion** of rotated segments.
//!
//! Segment naming for a base path `<dir>/<stem>.<ext>`:
//! - Segment 1: `<dir>/<stem>.<ext>`
//! - Segment 2: `<dir>/<stem>.part0002.<ext>`
//! - Segment 3: `<dir>/<stem>.part0003.<ext>`
//! - Segment N: `<dir>/<stem>.part{N:04}.<ext>` (unbounded; never overwrites or deletes)

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Default on-disk rotation threshold for all Pandora logs: 100 MiB (`100 * 1024 * 1024` bytes).
pub const DEFAULT_LOG_ROTATION_BYTES: u64 = 100 * 1024 * 1024;

/// Splits a file name into `(stem, Option<ext>)` at the last `.` (ignoring a leading dot).
fn split_name_ext(file_name: &str) -> (&str, Option<&str>) {
    match file_name.rfind('.') {
        Some(idx) if idx > 0 => (&file_name[..idx], Some(&file_name[idx + 1..])),
        _ => (file_name, None),
    }
}

/// Computes the deterministic path for 1-based `segment` of `base_path`.
///
/// - Segment 1 returns `base_path` unchanged.
/// - Segment N >= 2 returns `<stem>.part{N:04}.<ext>` (or `<name>.part{N:04}` if there is no extension).
pub fn segment_path(base_path: &Path, segment: u64) -> PathBuf {
    if segment <= 1 {
        return base_path.to_path_buf();
    }
    let Some(file_name) = base_path.file_name().and_then(|s| s.to_str()) else {
        return base_path.to_path_buf();
    };
    let (stem, ext) = split_name_ext(file_name);
    let seg_name = match ext {
        Some(e) => format!("{stem}.part{segment:04}.{e}"),
        None => format!("{stem}.part{segment:04}"),
    };
    match base_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(seg_name),
        _ => PathBuf::from(seg_name),
    }
}

/// If `candidate` is a segment of `base_path`, returns its 1-based segment number.
pub fn parse_segment_number(base_path: &Path, candidate: &Path) -> Option<u64> {
    let base_name = base_path.file_name()?.to_str()?;
    let cand_name = candidate.file_name()?.to_str()?;
    if cand_name == base_name {
        return Some(1);
    }
    let (base_stem, base_ext) = split_name_ext(base_name);
    let (cand_stem, cand_ext) = split_name_ext(cand_name);
    if base_ext != cand_ext {
        return None;
    }
    let prefix = format!("{base_stem}.part");
    let digits = cand_stem.strip_prefix(&prefix)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = digits.parse().ok()?;
    (n >= 2).then_some(n)
}

/// Returns `true` when `path`'s file name has a `.part<digits>` rotation suffix (segment >= 2).
pub fn is_rotated_segment_path(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let (stem, _) = split_name_ext(file_name);
    let Some(idx) = stem.rfind(".part") else {
        return false;
    };
    let digits = &stem[idx + 5..];
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && digits.parse::<u64>().map(|n| n >= 2).unwrap_or(false)
}

/// Normalizes a path that may be a rotated segment (`foo.part0002.jsonl`) back to its base path
/// (`foo.jsonl`), leaving non-segment paths unchanged.
pub fn base_path_for_segment(path: &Path) -> PathBuf {
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return path.to_path_buf();
    };
    let (stem, ext) = split_name_ext(file_name);
    let Some(idx) = stem.rfind(".part") else {
        return path.to_path_buf();
    };
    let digits = &stem[idx + 5..];
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || !digits.parse::<u64>().map(|n| n >= 2).unwrap_or(false)
    {
        return path.to_path_buf();
    }
    let base_stem = &stem[..idx];
    let base_name = match ext {
        Some(e) => format!("{base_stem}.{e}"),
        None => base_stem.to_string(),
    };
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(base_name),
        _ => PathBuf::from(base_name),
    }
}

/// Lists all existing segments for `path` (base or any rotated segment) in ascending chronological
/// order: `[base, base.part0002, base.part0003, ...]`.
pub fn rotated_segment_paths(path: &Path) -> Vec<PathBuf> {
    let base = base_path_for_segment(path);
    let dir = match base.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return if base.is_file() {
            vec![base]
        } else {
            Vec::new()
        };
    };
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if let Some(seg) = parse_segment_number(&base, &p) {
            if p.is_file() {
                found.push((seg, p));
            }
        }
    }
    found.sort_by_key(|(seg, _)| *seg);
    found.into_iter().map(|(_, p)| p).collect()
}

/// Reads all lines across all rotated segments of `base_path` in chronological order.
pub fn read_rotated_lines(base_path: &Path) -> std::io::Result<Vec<String>> {
    let segments = rotated_segment_paths(base_path);
    if segments.is_empty() {
        // Trigger the natural OS error (e.g. NotFound) on `base_path`.
        let content = std::fs::read_to_string(base_path)?;
        return Ok(content.lines().map(ToString::to_string).collect());
    }
    let mut out = Vec::new();
    for seg in segments {
        let content = std::fs::read_to_string(&seg)?;
        out.extend(content.lines().map(ToString::to_string));
    }
    Ok(out)
}

/// Append-only writer that rotates to deterministic sequential segments (`.part0002`, `.part0003`, ...)
/// cleanly on line boundaries whenever writing the next line would exceed `max_bytes`.
///
/// - Never splits a line across segments.
/// - Never overwrites, truncates, or deletes any existing segment.
/// - Lazily opens/reopens its file handle on write so transient storage faults can recover cleanly.
#[derive(Debug)]
pub struct RotatingLineWriter {
    base_path: PathBuf,
    active_path: PathBuf,
    active_segment: u64,
    active_size: u64,
    max_bytes: u64,
    sync_on_write: bool,
    header_lines: Vec<String>,
    file: Option<File>,
}

impl RotatingLineWriter {
    /// Creates a writer targeting `base_path` with [`DEFAULT_LOG_ROTATION_BYTES`] (100 MiB).
    /// Does not create or modify any file on disk until [`Self::write_line`] is called.
    pub fn new(base_path: PathBuf) -> Self {
        Self::with_max_bytes(base_path, DEFAULT_LOG_ROTATION_BYTES)
    }

    /// Creates a writer targeting `base_path` with a custom rotation threshold `max_bytes`
    /// (clamped to at least 1 byte).
    pub fn with_max_bytes(base_path: PathBuf, max_bytes: u64) -> Self {
        let max_bytes = max_bytes.max(1);
        let (active_segment, active_path, active_size) = Self::discover_latest_segment(&base_path);
        Self {
            base_path,
            active_path,
            active_segment,
            active_size,
            max_bytes,
            sync_on_write: false,
            header_lines: Vec::new(),
            file: None,
        }
    }

    /// Opens (creating parent directories and the active segment file immediately) with
    /// [`DEFAULT_LOG_ROTATION_BYTES`].
    pub fn open(base_path: PathBuf) -> std::io::Result<Self> {
        Self::open_with_max_bytes(base_path, DEFAULT_LOG_ROTATION_BYTES)
    }

    /// Opens (creating parent directories and the active segment file immediately) with a custom
    /// `max_bytes` threshold.
    pub fn open_with_max_bytes(base_path: PathBuf, max_bytes: u64) -> std::io::Result<Self> {
        if let Some(parent) = base_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut writer = Self::with_max_bytes(base_path, max_bytes);
        writer.ensure_open()?;
        Ok(writer)
    }

    /// Enables or disables best-effort `File::sync_data()` after each line flush.
    pub fn with_sync_on_write(mut self, sync: bool) -> Self {
        self.sync_on_write = sync;
        self
    }

    /// Configures header lines written automatically at the start of every empty segment
    /// (both segment 1 when newly created and every rotated `.partNNNN` segment).
    pub fn with_header_lines(mut self, header_lines: Vec<String>) -> Self {
        self.header_lines = header_lines;
        self
    }

    /// Updates the header lines written automatically at the start of every empty segment.
    pub fn set_header_lines(&mut self, header_lines: Vec<String>) {
        self.header_lines = header_lines;
    }

    /// Updates the rotation threshold (at least 1 byte).
    pub fn set_max_bytes(&mut self, max_bytes: u64) {
        self.max_bytes = max_bytes.max(1);
    }

    /// Base path (segment 1) of this rotating log.
    pub fn base_path(&self) -> &Path {
        &self.base_path
    }

    /// Path of the currently active segment being appended to.
    pub fn active_path(&self) -> &Path {
        &self.active_path
    }

    /// Configured rotation threshold in bytes.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Lists all existing segments on disk for this log in chronological order.
    pub fn segment_paths(&self) -> Vec<PathBuf> {
        rotated_segment_paths(&self.base_path)
    }

    fn discover_latest_segment(base_path: &Path) -> (u64, PathBuf, u64) {
        let existing = rotated_segment_paths(base_path);
        if let Some(last) = existing.last() {
            let seg = parse_segment_number(base_path, last).unwrap_or(1);
            let len = std::fs::metadata(last).map(|m| m.len()).unwrap_or(0);
            (seg, last.clone(), len)
        } else {
            let len = std::fs::metadata(base_path).map(|m| m.len()).unwrap_or(0);
            (1, base_path.to_path_buf(), len)
        }
    }

    fn ensure_open(&mut self) -> std::io::Result<()> {
        if self.file.is_some() {
            return Ok(());
        }
        if let Some(parent) = self.active_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.active_path)?;
        self.active_size = file.metadata().map(|m| m.len()).unwrap_or(self.active_size);
        self.file = Some(file);
        Ok(())
    }

    fn roll_to_next_segment(&mut self) -> std::io::Result<()> {
        if let Some(mut old) = self.file.take() {
            let _ = old.flush();
            if self.sync_on_write {
                let _ = old.sync_data();
            }
        }
        if let Some(parent) = self.base_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut next_seg = self.active_segment.saturating_add(1).max(2);
        loop {
            let candidate = segment_path(&self.base_path, next_seg);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    self.active_segment = next_seg;
                    self.active_path = candidate;
                    self.active_size = 0;
                    self.file = Some(file);
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    next_seg = next_seg.saturating_add(1);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Writes a single complete line (appending `\n` if not already terminated with `\n`),
    /// rolling over cleanly before writing if the current non-empty segment would exceed
    /// `max_bytes`. Returns the path of the segment written to.
    pub fn write_line(&mut self, line: &str) -> std::io::Result<PathBuf> {
        let needs_nl = !line.ends_with('\n');
        let bytes_needed = (line.len() as u64).saturating_add(u64::from(needs_nl));

        // Ensure we know the current segment size on disk if not yet open.
        self.ensure_open()?;

        if self.active_size > 0 && self.active_size.saturating_add(bytes_needed) > self.max_bytes {
            self.roll_to_next_segment()?;
        }

        let mut header_bytes_written = 0u64;
        let write_result = (|| -> std::io::Result<()> {
            let file = self.file.as_mut().expect("segment file opened");
            if self.active_size == 0 && !self.header_lines.is_empty() {
                let mut hbuf = Vec::new();
                for h in &self.header_lines {
                    hbuf.extend_from_slice(h.as_bytes());
                    if !h.ends_with('\n') {
                        hbuf.push(b'\n');
                    }
                }
                file.write_all(&hbuf)?;
                header_bytes_written = hbuf.len() as u64;
            }
            if needs_nl {
                let mut buf = Vec::with_capacity(line.len() + 1);
                buf.extend_from_slice(line.as_bytes());
                buf.push(b'\n');
                file.write_all(&buf)?;
            } else {
                file.write_all(line.as_bytes())?;
            }
            file.flush()?;
            if self.sync_on_write {
                let _ = file.sync_data();
            }
            Ok(())
        })();

        match write_result {
            Ok(()) => {
                self.active_size = self
                    .active_size
                    .saturating_add(header_bytes_written)
                    .saturating_add(bytes_needed);
                Ok(self.active_path.clone())
            }
            Err(e) => {
                // Drop handle so the next write attempt can reopen cleanly once storage recovers.
                self.file = None;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pandora_rotating_log_{name}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_rotation_threshold_is_100_mib() {
        assert_eq!(DEFAULT_LOG_ROTATION_BYTES, 100 * 1024 * 1024);
    }

    #[test]
    fn rotates_on_exact_line_boundaries_without_splitting_or_deleting() {
        let dir = test_dir("line_boundaries");
        let base = dir.join("session.jsonl");
        let max_bytes = 90;
        let mut writer = RotatingLineWriter::open_with_max_bytes(base.clone(), max_bytes).unwrap();

        let total = 40usize;
        let mut expected = Vec::with_capacity(total);
        for i in 0..total {
            let line = format!(r#"{{"seq":{i},"msg":"record_{i:03}"}}"#);
            writer.write_line(&line).unwrap();
            expected.push(line);
        }

        let segments = rotated_segment_paths(&base);
        assert!(
            segments.len() >= 10,
            "expected many rotated segments without deletion, got {}",
            segments.len()
        );
        assert_eq!(segments[0], base);
        assert_eq!(segments[1], dir.join("session.part0002.jsonl"));
        assert_eq!(segments[2], dir.join("session.part0003.jsonl"));

        // Every segment must be <= max_bytes and contain only complete valid JSON lines.
        for seg in &segments {
            let raw = std::fs::read_to_string(seg).unwrap();
            assert!(
                raw.len() as u64 <= max_bytes,
                "segment {} exceeded max_bytes: {} > {max_bytes}",
                seg.display(),
                raw.len()
            );
            assert!(raw.ends_with('\n'), "segment must end on a line boundary");
            for line in raw.lines() {
                let parsed: serde_json::Value = serde_json::from_str(line)
                    .expect("no JSON line may ever be split across segments");
                assert!(parsed.get("seq").is_some());
            }
        }

        // Reading across all segments recovers 100% of records in exact order.
        let reread = read_rotated_lines(&base).unwrap();
        assert_eq!(reread, expected);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_single_line_is_written_intact_on_fresh_segment() {
        let dir = test_dir("oversized_line");
        let base = dir.join("big.log");
        let mut writer = RotatingLineWriter::open_with_max_bytes(base.clone(), 40).unwrap();

        writer.write_line("short_line_1").unwrap();
        let huge = "X".repeat(120);
        writer.write_line(&huge).unwrap();
        writer.write_line("short_line_2").unwrap();

        let segments = rotated_segment_paths(&base);
        assert_eq!(segments.len(), 3, "{segments:?}");
        assert_eq!(
            std::fs::read_to_string(&segments[0]).unwrap(),
            "short_line_1\n"
        );
        assert_eq!(
            std::fs::read_to_string(&segments[1]).unwrap(),
            format!("{huge}\n")
        );
        assert_eq!(
            std::fs::read_to_string(&segments[2]).unwrap(),
            "short_line_2\n"
        );
        assert_eq!(
            read_rotated_lines(&base).unwrap(),
            vec!["short_line_1", huge.as_str(), "short_line_2"]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resumes_from_latest_segment_and_never_overwrites_existing_segments() {
        let dir = test_dir("resume_no_overwrite");
        let base = dir.join("resume.log");
        {
            let mut w = RotatingLineWriter::open_with_max_bytes(base.clone(), 30).unwrap();
            w.write_line("line-0001-abcdef").unwrap(); // 17 bytes -> part 1
            w.write_line("line-0002-abcdef").unwrap(); // 17 bytes -> part 2
        }
        // Pre-create part0003 manually to ensure we skip over it rather than overwriting it.
        let manual = dir.join("resume.part0003.log");
        std::fs::write(&manual, "preexisting-0003-content-123456\n").unwrap();

        {
            let mut w = RotatingLineWriter::open_with_max_bytes(base.clone(), 30).unwrap();
            w.write_line("line-0004-abcdef").unwrap(); // manual is > 30 bytes -> rolls to part 4
        }

        assert_eq!(
            std::fs::read_to_string(&manual).unwrap(),
            "preexisting-0003-content-123456\n"
        );
        let segments = rotated_segment_paths(&base);
        assert_eq!(segments.len(), 4, "{segments:?}");
        assert_eq!(segments[3], dir.join("resume.part0004.log"));
        assert_eq!(
            read_rotated_lines(&base).unwrap(),
            vec![
                "line-0001-abcdef",
                "line-0002-abcdef",
                "preexisting-0003-content-123456",
                "line-0004-abcdef",
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
