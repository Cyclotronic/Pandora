use crate::pipe_log::{
    format_schema_version_header, join_pipe_fields, parse_schema_version_header, split_pipe_fields,
};
use crate::rotating_log::{rotated_segment_paths, RotatingLineWriter, DEFAULT_LOG_ROTATION_BYTES};
use crate::{resolve_app_path, BusDirection, BusEvent};
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// Current schema version of Activity & Fault Logs (`<app>_activity_*.log`).
/// Version 1 was `<RFC3339> [<LEVEL>] <message>`; version 2 is pipe-delimited (`|`).
pub const ACTIVITY_LOG_SCHEMA_VERSION: u32 = 2;

/// Pipe-delimited column header for Activity & Fault Logs (schema v2).
pub const ACTIVITY_LOG_HEADER: &str = "timestamp_utc|level|message";

/// Current schema version of Flight Logs, Bus Session Journals, and Session Recordings.
/// Version 1 was JSON Lines (`.jsonl`); version 2 is pipe-delimited (`|`).
pub const BUS_LOG_SCHEMA_VERSION: u32 = 2;

/// Pipe-delimited column header for Flight Logs & Bus Session Journals (schema v2).
pub const BUS_LOG_HEADER: &str =
    "seq|timestamp_utc|backend|target|direction|payload|eoi|stb|elapsed_us";

fn activity_log_header_lines() -> Vec<String> {
    vec![
        format_schema_version_header(ACTIVITY_LOG_SCHEMA_VERSION),
        ACTIVITY_LOG_HEADER.to_string(),
    ]
}

fn bus_log_header_lines() -> Vec<String> {
    vec![
        format_schema_version_header(BUS_LOG_SCHEMA_VERSION),
        BUS_LOG_HEADER.to_string(),
    ]
}

fn bus_direction_to_str(dir: BusDirection) -> &'static str {
    match dir {
        BusDirection::Tx => "TX",
        BusDirection::Rx => "RX",
        BusDirection::Spoll => "SPOLL",
        BusDirection::Clear => "CLEAR",
        BusDirection::Local => "LOCAL",
        BusDirection::AddrSwitch => "ADDR_SWITCH",
        BusDirection::GateRefused => "GATE_REFUSED",
        BusDirection::Error => "ERROR",
    }
}

fn bus_direction_from_str(s: &str) -> Option<BusDirection> {
    match s.trim() {
        "TX" | "Tx" => Some(BusDirection::Tx),
        "RX" | "Rx" => Some(BusDirection::Rx),
        "SPOLL" | "Spoll" => Some(BusDirection::Spoll),
        "CLEAR" | "Clear" => Some(BusDirection::Clear),
        "LOCAL" | "Local" => Some(BusDirection::Local),
        "ADDR_SWITCH" | "AddrSwitch" => Some(BusDirection::AddrSwitch),
        "GATE_REFUSED" | "GateRefused" => Some(BusDirection::GateRefused),
        "ERROR" | "Error" => Some(BusDirection::Error),
        _ => None,
    }
}

/// Formats one [`BusEvent`] as a single schema-v2 pipe-delimited (`|`) line with lossless
/// escaping for embedded `|`, `\`, `\r`, and `\n`.
pub fn format_bus_event_pipe_line(ev: &BusEvent) -> String {
    let seq = ev.seq.to_string();
    let ts = ev.timestamp.to_rfc3339();
    let dir = bus_direction_to_str(ev.direction);
    let eoi = if ev.eoi { "1" } else { "0" };
    let stb = ev.stb.map(|b| b.to_string()).unwrap_or_default();
    let elapsed = ev.elapsed_us.to_string();
    join_pipe_fields(&[
        seq.as_str(),
        ts.as_str(),
        ev.backend.as_str(),
        ev.target.as_str(),
        dir,
        ev.payload.as_str(),
        eoi,
        stb.as_str(),
        elapsed.as_str(),
    ])
}

/// Parses one bus log line in either schema-v2 pipe-delimited (`|`) format or legacy schema-v1
/// JSON Lines format. Comment lines (`#...`), blank lines, and column headers return `None`.
pub fn parse_bus_event_line(line: &str) -> Option<BusEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == BUS_LOG_HEADER {
        return None;
    }
    if trimmed.starts_with('{') {
        return serde_json::from_str::<BusEvent>(trimmed).ok();
    }
    let cols = split_pipe_fields(trimmed);
    if cols.len() < 9 {
        return None;
    }
    let seq = cols[0].parse::<u64>().ok()?;
    let timestamp = chrono::DateTime::parse_from_rfc3339(&cols[1])
        .ok()?
        .with_timezone(&chrono::Utc);
    let backend = cols[2].clone();
    let target = cols[3].clone();
    let direction = bus_direction_from_str(&cols[4])?;
    let payload = cols[5].clone();
    let eoi = matches!(cols[6].trim(), "1" | "true" | "TRUE" | "True");
    let stb = if cols[7].trim().is_empty() {
        None
    } else {
        Some(cols[7].trim().parse::<u8>().ok()?)
    };
    let elapsed_us = cols[8].trim().parse::<u64>().ok()?;
    Some(BusEvent {
        seq,
        timestamp,
        backend,
        target,
        direction,
        payload,
        eoi,
        stb,
        elapsed_us,
    })
}

/// Detects the schema version of a Flight Log / Bus Session Journal text:
/// - `Some(v)` from `# pandora_schema_version=v` when present
/// - `Some(2)` if the pipe-delimited column header is present
/// - `Some(1)` if the first non-empty line is a legacy JSONL `BusEvent`
/// - `None` if the text is empty or not a bus log
pub fn detect_bus_log_version(text: &str) -> Option<u32> {
    let marker = parse_schema_version_header(text);
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t == BUS_LOG_HEADER {
            return Some(marker.unwrap_or(BUS_LOG_SCHEMA_VERSION));
        }
        if t.starts_with('{') && serde_json::from_str::<BusEvent>(t).is_ok() {
            return Some(marker.unwrap_or(1));
        }
        return None;
    }
    marker
}

/// Upgrades a legacy v1 JSONL bus/flight log text to schema v2 pipe-delimited (`|`) format.
/// Returns `(upgraded_text, found_version)`. Refuses files declaring a version newer than
/// [`BUS_LOG_SCHEMA_VERSION`].
pub fn upgrade_bus_log_text(text: &str) -> Result<(String, u32), String> {
    let found = detect_bus_log_version(text)
        .ok_or_else(|| "Not a Pandora bus/flight log file.".to_string())?;
    if found > BUS_LOG_SCHEMA_VERSION {
        return Err(format!(
            "Bus log was written by a newer version of Pandora (schema {found}; supported up to {BUS_LOG_SCHEMA_VERSION})."
        ));
    }
    if found == BUS_LOG_SCHEMA_VERSION {
        return Ok((text.to_string(), found));
    }
    let mut out = String::with_capacity(text.len() + 128);
    out.push_str(&format_schema_version_header(BUS_LOG_SCHEMA_VERSION));
    out.push('\n');
    out.push_str(BUS_LOG_HEADER);
    out.push('\n');
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(ev) = parse_bus_event_line(t) {
            out.push_str(&format_bus_event_pipe_line(&ev));
            out.push('\n');
        }
    }
    Ok((out, found))
}

/// Parses one Activity & Fault Log line in either schema-v2 pipe-delimited (`|`) format or
/// legacy schema-v1 `<RFC3339> [<LEVEL>] <message>` format, returning `(timestamp_rfc3339, level, message)`.
pub fn parse_activity_log_line(line: &str) -> Option<(String, String, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == ACTIVITY_LOG_HEADER {
        return None;
    }
    // Check legacy v1 format first: `<RFC3339> [<LEVEL>] <message>`
    if let Some((ts_part, rest)) = trimmed.split_once(" [") {
        if chrono::DateTime::parse_from_rfc3339(ts_part).is_ok() {
            if let Some((lvl, msg)) = rest.split_once("] ") {
                let unescaped = msg.replace("\\r", "\r").replace("\\n", "\n");
                return Some((ts_part.to_string(), lvl.to_string(), unescaped));
            }
        }
    }
    let cols = split_pipe_fields(trimmed);
    if cols.len() >= 3 && chrono::DateTime::parse_from_rfc3339(&cols[0]).is_ok() {
        return Some((cols[0].clone(), cols[1].clone(), cols[2].clone()));
    }
    None
}

/// Detects the schema version of an Activity & Fault Log text.
pub fn detect_activity_log_version(text: &str) -> Option<u32> {
    let marker = parse_schema_version_header(text);
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t == ACTIVITY_LOG_HEADER {
            return Some(marker.unwrap_or(ACTIVITY_LOG_SCHEMA_VERSION));
        }
        if let Some((ts_part, rest)) = t.split_once(" [") {
            if chrono::DateTime::parse_from_rfc3339(ts_part).is_ok() && rest.contains("] ") {
                return Some(marker.unwrap_or(1));
            }
        }
        return None;
    }
    marker
}

/// Upgrades a legacy v1 Activity & Fault Log text to schema v2 pipe-delimited (`|`) format.
/// Returns `(upgraded_text, found_version)`.
pub fn upgrade_activity_log_text(text: &str) -> Result<(String, u32), String> {
    let found = detect_activity_log_version(text)
        .ok_or_else(|| "Not a Pandora activity log file.".to_string())?;
    if found > ACTIVITY_LOG_SCHEMA_VERSION {
        return Err(format!(
            "Activity log was written by a newer version of Pandora (schema {found}; supported up to {ACTIVITY_LOG_SCHEMA_VERSION})."
        ));
    }
    if found == ACTIVITY_LOG_SCHEMA_VERSION {
        return Ok((text.to_string(), found));
    }
    let mut out = String::with_capacity(text.len() + 128);
    out.push_str(&format_schema_version_header(ACTIVITY_LOG_SCHEMA_VERSION));
    out.push('\n');
    out.push_str(ACTIVITY_LOG_HEADER);
    out.push('\n');
    for line in text.lines() {
        if let Some((ts, lvl, msg)) = parse_activity_log_line(line) {
            out.push_str(&join_pipe_fields(&[
                ts.as_str(),
                lvl.as_str(),
                msg.as_str(),
            ]));
            out.push('\n');
        }
    }
    Ok((out, found))
}

fn global_active_session() -> &'static Mutex<Option<(PathBuf, u64, Instant)>> {
    static SESSION: OnceLock<Mutex<Option<(PathBuf, u64, Instant)>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(None))
}

fn global_flight_log() -> &'static Mutex<Option<PathBuf>> {
    static FLIGHT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    FLIGHT.get_or_init(|| Mutex::new(None))
}

fn global_flight_log_seq() -> &'static AtomicU64 {
    static FLIGHT_SEQ: OnceLock<AtomicU64> = OnceLock::new();
    FLIGHT_SEQ.get_or_init(|| AtomicU64::new(0))
}

fn global_activity_log() -> &'static Mutex<Option<PathBuf>> {
    static ACTIVITY: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    ACTIVITY.get_or_init(|| Mutex::new(None))
}

fn rotating_writers() -> &'static Mutex<HashMap<PathBuf, RotatingLineWriter>> {
    static WRITERS: OnceLock<Mutex<HashMap<PathBuf, RotatingLineWriter>>> = OnceLock::new();
    WRITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A failure to write one of the bus journals, kept until a later write to the same file works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageFault {
    /// Names the file that failed, for example `Flight log <path>`; one fault is kept per source.
    pub source: String,
    /// What the operator is told, including the operating system's reason.
    pub message: String,
    /// Position in the order faults were first reported, from 1; see [`storage_faults_since`].
    pub seq: u64,
}

static STORAGE_FAULT_SEQ: AtomicU64 = AtomicU64::new(0);

static HAS_STORAGE_FAULTS: AtomicBool = AtomicBool::new(false);

fn storage_faults() -> &'static Mutex<Vec<StorageFault>> {
    static FAULTS: OnceLock<Mutex<Vec<StorageFault>>> = OnceLock::new();
    FAULTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Records a storage failure. The first failure of a source is new (see
/// [`storage_faults_since`]); repeats of the same source change nothing.
pub fn report_storage_fault(source: &str, message: String) {
    let mut faults = storage_faults().lock();
    if faults.iter().any(|f| f.source == source) {
        return;
    }
    faults.push(StorageFault {
        source: source.to_string(),
        message,
        seq: STORAGE_FAULT_SEQ.fetch_add(1, Ordering::SeqCst) + 1,
    });
    HAS_STORAGE_FAULTS.store(true, Ordering::SeqCst);
}

/// Forgets a source's fault after a write to it worked again.
pub fn clear_storage_fault(source: &str) {
    let mut faults = storage_faults().lock();
    faults.retain(|f| f.source != source);
    HAS_STORAGE_FAULTS.store(!faults.is_empty(), Ordering::SeqCst);
}

/// Every storage fault that is still standing (the persistent state the header shows).
pub fn storage_fault_snapshot() -> Vec<StorageFault> {
    storage_faults().lock().clone()
}

/// The standing faults first reported after `seen` (0 for all), so each consumer can write one
/// Error entry per fault to its activity log by remembering the highest `seq` it has handled.
pub fn storage_faults_since(seen: u64) -> Vec<StorageFault> {
    storage_faults()
        .lock()
        .iter()
        .filter(|f| f.seq > seen)
        .cloned()
        .collect()
}

/// Appends one line to a rotating log rooted at `path` (rolling over cleanly on line boundaries
/// at `max_bytes` with no deletion of rotated segments). A failure is reported as a storage fault
/// instead of being dropped, and a later success clears the fault of the same file.
fn append_journal_line(
    label: &str,
    path: &Path,
    line: &str,
    max_bytes: u64,
    header_lines: Vec<String>,
) -> bool {
    let result = {
        let mut map = rotating_writers().lock();
        let writer = map
            .entry(path.to_path_buf())
            .or_insert_with(|| RotatingLineWriter::with_max_bytes(path.to_path_buf(), max_bytes));
        writer.set_max_bytes(max_bytes);
        writer.set_header_lines(header_lines);
        let res = writer.write_line(line);
        if res.is_err() {
            map.remove(path);
        }
        res
    };
    let source = format!("{label} {}", path.display());
    match result {
        Ok(_) => {
            if HAS_STORAGE_FAULTS.load(Ordering::SeqCst) {
                clear_storage_fault(&source);
            }
            true
        }
        Err(e) => {
            report_storage_fault(
                &source,
                format!("{label} not written to {}: {e}", path.display()),
            );
            false
        }
    }
}

/// File name of the flight log of the session that started at `started`:
/// `<app>_flight_<YYYYMMDDTHHMMSSZ>.log`, UTC (schema v2 pipe-delimited).
pub fn flight_log_file_name(app: &str, started: chrono::DateTime<chrono::Utc>) -> String {
    format!("{app}_flight_{}.log", started.format("%Y%m%dT%H%M%SZ"))
}

/// File name of the activity & fault log of the session that started at `started`:
/// `<app>_activity_<YYYYMMDDTHHMMSSZ>.log`, UTC.
pub fn activity_log_file_name(app: &str, started: chrono::DateTime<chrono::Utc>) -> String {
    format!("{app}_activity_{}.log", started.format("%Y%m%dT%H%M%SZ"))
}

/// Creates a new, empty session log file and returns its path. Never touches an existing file.
/// A failure is reported as a storage fault and the wanted path is returned anyway, so later
/// writes fail visibly instead of going nowhere.
fn reserve_session_log_file(
    label: &str,
    dir: &Path,
    file_name: &str,
    ext: &str,
    fallback_stem: &str,
) -> PathBuf {
    let dir = resolve_app_path(dir);
    let first = dir.join(file_name);
    let mut path = first.clone();
    let mut n = 2u32;
    let outcome = std::fs::create_dir_all(&dir).and_then(|()| loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => break Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 10_000 => {
                let stem = first
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(fallback_stem);
                path = dir.join(format!("{stem}_{n}.{ext}"));
                n += 1;
            }
            Err(e) => break Err(e),
        }
    });
    if let Err(e) = outcome {
        report_storage_fault(
            &format!("{label} {}", first.display()),
            format!("{label} not written to {}: {e}", first.display()),
        );
        return first;
    }
    path
}

fn reserve_flight_log_file(
    dir: &Path,
    app: &str,
    started: chrono::DateTime<chrono::Utc>,
) -> PathBuf {
    let name = flight_log_file_name(app, started);
    reserve_session_log_file("Flight log", dir, &name, "log", app)
}

/// Starts the always-on rotating activity & fault log for a session in `dir`:
/// `<app>_activity_<YYYYMMDDTHHMMSSZ>.log` (rolling over cleanly at 100 MiB on line boundaries
/// with no deletion of rotated segments).
pub fn start_activity_log_session(
    dir: &Path,
    app: &str,
    started: chrono::DateTime<chrono::Utc>,
) -> PathBuf {
    let name = activity_log_file_name(app, started);
    let path = reserve_session_log_file("Activity log", dir, &name, "log", app);
    *global_activity_log().lock() = Some(path.clone());
    path
}

/// The activity & fault log file of this session (set by [`start_activity_log_session`]).
pub fn global_activity_log_path() -> Option<PathBuf> {
    global_activity_log().lock().clone()
}

/// Sets or clears the process-wide activity & fault log path.
pub fn set_global_activity_log_path(path: Option<PathBuf>) {
    let resolved = BusMonitor::prepare_flight_log(path);
    *global_activity_log().lock() = resolved;
}

/// Formats one activity/fault log entry as a single schema-v2 pipe-delimited (`|`) line
/// (`timestamp_utc|level|message`), losslessly escaping embedded `|`, `\`, `\r`, and `\n` so
/// every entry stays on one line across 100 MiB rotation boundaries.
pub fn format_activity_log_line(
    timestamp: chrono::DateTime<chrono::Utc>,
    level: &str,
    message: &str,
) -> String {
    let ts = timestamp.to_rfc3339();
    join_pipe_fields(&[ts.as_str(), level, message])
}

/// Appends one entry to a specific rotating activity log path with a custom rotation threshold.
pub fn append_activity_log_entry_to(
    base_path: &Path,
    timestamp: chrono::DateTime<chrono::Utc>,
    level: &str,
    message: &str,
    max_bytes: u64,
) -> bool {
    let line = format_activity_log_line(timestamp, level, message);
    append_journal_line(
        "Activity log",
        base_path,
        &line,
        max_bytes,
        activity_log_header_lines(),
    )
}

/// Appends one entry to the active session's rotating activity & fault log (if configured).
pub fn append_activity_log_entry(
    timestamp: chrono::DateTime<chrono::Utc>,
    level: &str,
    message: &str,
) -> bool {
    let target = global_activity_log().lock().clone();
    if let Some(ref path) = target {
        append_activity_log_entry_to(path, timestamp, level, message, DEFAULT_LOG_ROTATION_BYTES)
    } else {
        false
    }
}

/// Reads all activity log data lines across all rotated segments of `path` in chronological order,
/// skipping schema comment lines and repeated column header lines.
pub fn load_activity_log_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let resolved = resolve_app_path(path);
    let raw = crate::rotating_log::read_rotated_lines(&resolved)?;
    Ok(raw
        .into_iter()
        .filter(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with('#') && t != ACTIVITY_LOG_HEADER
        })
        .collect())
}

/// Maximum number of `BusEvent`s retained in `BusMonitor`'s in-memory ring buffer.
/// Every event is still appended losslessly to the rotating on-disk flight log / bus journal.
pub const MAX_IN_MEMORY_BUS_EVENTS: usize = 8_192;

#[derive(Clone)]
pub struct BusMonitor {
    seq: Arc<AtomicU64>,
    subscribers: Arc<Mutex<Vec<Sender<BusEvent>>>>,
    recent: Arc<Mutex<std::collections::VecDeque<BusEvent>>>,
    journal_path: Arc<Mutex<Option<PathBuf>>>,
    flight_log_path: Arc<Mutex<Option<PathBuf>>>,
    rotation_bytes: Arc<AtomicU64>,
}

impl BusMonitor {
    pub fn new() -> Self {
        Self {
            seq: Arc::new(AtomicU64::new(0)),
            subscribers: Arc::new(Mutex::new(Vec::new())),
            recent: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            journal_path: Arc::new(Mutex::new(None)),
            flight_log_path: Arc::new(Mutex::new(None)),
            rotation_bytes: Arc::new(AtomicU64::new(DEFAULT_LOG_ROTATION_BYTES)),
        }
    }

    /// Configures the on-disk line-boundary rotation threshold (defaults to 100 MiB).
    pub fn set_rotation_bytes(&self, max_bytes: u64) {
        self.rotation_bytes
            .store(max_bytes.max(1), Ordering::SeqCst);
    }

    /// Current on-disk line-boundary rotation threshold in bytes.
    pub fn rotation_bytes(&self) -> u64 {
        self.rotation_bytes.load(Ordering::SeqCst)
    }

    pub fn subscribe(&self) -> Receiver<BusEvent> {
        let (tx, rx) = unbounded();
        self.subscribers.lock().push(tx);
        rx
    }

    pub fn recent_events(&self, limit: usize) -> Vec<BusEvent> {
        let r = self.recent.lock();
        let start = r.len().saturating_sub(limit);
        r.iter().skip(start).cloned().collect()
    }

    pub fn all_events_chronological(&self) -> Vec<BusEvent> {
        self.recent.lock().iter().cloned().collect()
    }

    pub fn journal_path(&self) -> Option<PathBuf> {
        self.journal_path.lock().clone()
    }

    pub fn set_journal_path(&self, path: Option<PathBuf>) {
        self.set_journal_path_opt(path);
    }

    pub fn set_journal_path_opt(&self, path: Option<PathBuf>) {
        let resolved = path.map(|p| {
            let r = resolve_app_path(&p);
            if let Some(parent) = r.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            r
        });
        *self.journal_path.lock() = resolved;
    }

    pub fn flight_log_path(&self) -> Option<PathBuf> {
        self.flight_log_path
            .lock()
            .clone()
            .or_else(|| global_flight_log().lock().clone())
    }

    /// The flight log file of this session (set by [`Self::start_flight_log_session`]).
    pub fn global_flight_log_path() -> Option<PathBuf> {
        global_flight_log().lock().clone()
    }

    pub fn set_flight_log_path(&self, path: Option<PathBuf>) {
        let resolved = Self::prepare_flight_log(path);
        *self.flight_log_path.lock() = resolved;
    }

    pub fn set_global_flight_log_path(path: Option<PathBuf>) {
        let resolved = Self::prepare_flight_log(path);
        *global_flight_log().lock() = resolved;
    }

    /// Resolves the flight log path and creates its folder. An existing file is never renamed,
    /// truncated or deleted; lines are only ever appended.
    fn prepare_flight_log(path: Option<PathBuf>) -> Option<PathBuf> {
        path.map(|raw| {
            let p = resolve_app_path(&raw);
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            p
        })
    }

    /// Starts the always-on flight log of a new session in `dir`: a file of its own named after
    /// the session start (see [`flight_log_file_name`]). A file of an earlier session is never
    /// reused; when the name is taken (two sessions in one second) a `_2`, `_3`, ... suffix is
    /// added. The file is created now, so a folder that cannot be written is reported at once as
    /// a storage fault. Returns the path every later bus event of the process is appended to.
    pub fn start_flight_log_session(
        dir: &Path,
        app: &str,
        started: chrono::DateTime<chrono::Utc>,
    ) -> PathBuf {
        let path = reserve_flight_log_file(dir, app, started);
        global_flight_log_seq().store(0, Ordering::SeqCst);
        *global_flight_log().lock() = Some(path.clone());
        path
    }

    pub fn start_session_recording(path: PathBuf) {
        let resolved = resolve_app_path(&path);
        if let Some(parent) = resolved.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        rotating_writers().lock().remove(&resolved);
        let _ = std::fs::File::create(&resolved);
        *global_active_session().lock() = Some((resolved, 0, Instant::now()));
    }

    /// Records a standalone bus event directly to the process-wide rotating flight log
    /// (used by apps such as Pandora-PPA whose instrument loop emits `BusEvent`s directly).
    pub fn record_global_flight_event(event: &BusEvent) {
        let guard = global_flight_log().lock();
        if let Some(ref path) = *guard {
            let mut stamped = event.clone();
            stamped.seq = global_flight_log_seq().fetch_add(1, Ordering::SeqCst);
            let line = format_bus_event_pipe_line(&stamped);
            if !line.is_empty() {
                append_journal_line(
                    "Flight log",
                    path,
                    &line,
                    DEFAULT_LOG_ROTATION_BYTES,
                    bus_log_header_lines(),
                );
            }
        }
    }

    pub fn stop_session_recording() -> Option<(PathBuf, u64)> {
        global_active_session()
            .lock()
            .take()
            .map(|(path, count, _)| (path, count))
    }

    pub fn active_session_recording() -> Option<(PathBuf, u64, Instant)> {
        global_active_session().lock().clone()
    }

    pub fn load_recorded_events(path: &std::path::Path) -> Result<Vec<BusEvent>, String> {
        let resolved = resolve_app_path(path);
        let ext = resolved
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "json" {
            let content = std::fs::read_to_string(&resolved).map_err(|e| e.to_string())?;
            #[derive(serde::Deserialize)]
            struct Bundle {
                bus_events: Option<Vec<BusEvent>>,
            }
            if let Ok(b) = serde_json::from_str::<Bundle>(&content) {
                return Ok(b.bus_events.unwrap_or_default());
            }
        }
        let segments = rotated_segment_paths(&resolved);
        let files = if segments.is_empty() {
            vec![resolved]
        } else {
            segments
        };
        let mut events = Vec::new();
        for seg in files {
            let content = std::fs::read_to_string(&seg).map_err(|e| e.to_string())?;
            for line in content.lines() {
                if let Some(ev) = parse_bus_event_line(line) {
                    events.push(ev);
                }
            }
        }
        Ok(events)
    }

    pub fn broadcast(&self, mut event: BusEvent) {
        event.seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let mut subs = self.subscribers.lock();
        subs.retain(|s| s.send(event.clone()).is_ok());

        let mut rec = self.recent.lock();
        rec.push_back(event.clone());
        while rec.len() > MAX_IN_MEMORY_BUS_EVENTS {
            rec.pop_front();
        }
        drop(rec);

        let line = format_bus_event_pipe_line(&event);
        if line.is_empty() {
            return;
        }
        let max_bytes = self.rotation_bytes();
        let headers = bus_log_header_lines();
        if let Some(ref path) = *self.journal_path.lock() {
            append_journal_line("Bus journal", path, &line, max_bytes, headers.clone());
        }

        let local_flight = self.flight_log_path.lock().clone();
        if let Some(ref path) = local_flight {
            append_journal_line("Flight log", path, &line, max_bytes, headers.clone());
        } else {
            let guard = global_flight_log().lock();
            if let Some(ref path) = *guard {
                let mut stamped = event.clone();
                stamped.seq = global_flight_log_seq().fetch_add(1, Ordering::SeqCst);
                let flight_line = format_bus_event_pipe_line(&stamped);
                if !flight_line.is_empty() {
                    append_journal_line(
                        "Flight log",
                        path,
                        &flight_line,
                        max_bytes,
                        headers.clone(),
                    );
                }
            }
        }

        if let Some(session) = &mut *global_active_session().lock() {
            if append_journal_line("Session recording", &session.0, &line, max_bytes, headers) {
                session.1 += 1;
            }
        }
    }
}

impl Default for BusMonitor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BusDirection;
    use chrono::Utc;

    #[test]
    fn bus_monitor_retains_uncapped_events_and_rotates_journal_on_line_boundaries() {
        let dir = test_dir("uncapped_rotate");
        let journal = dir.join("bus.log");
        let flight = dir.join("flight.log");
        let monitor = BusMonitor::new();
        assert_eq!(monitor.rotation_bytes(), DEFAULT_LOG_ROTATION_BYTES);
        monitor.set_rotation_bytes(1024);
        monitor.set_journal_path(Some(journal.clone()));
        monitor.set_flight_log_path(Some(flight.clone()));

        let total_events = 5_500usize;
        for i in 0..total_events {
            monitor.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: "FL5720A [192.0.2.10|gpib0|4]".to_string(),
                direction: BusDirection::Tx,
                payload: format!("*IDN? seq_{i}|=SUM(A1:A2)\nline2"),
                eoi: true,
                stb: Some(0x10),
                elapsed_us: 10,
            });
        }

        // Uncapped in-memory history keeps every single event.
        let in_mem = monitor.all_events_chronological();
        assert_eq!(in_mem.len(), total_events);
        assert_eq!(in_mem.first().unwrap().seq, 0);
        assert_eq!(in_mem.last().unwrap().seq, (total_events - 1) as u64);

        // Both bus journal and flight log rotated into multiple segments with zero deletion.
        let journal_segs = rotated_segment_paths(&journal);
        let flight_segs = rotated_segment_paths(&flight);
        assert!(journal_segs.len() > 10, "{journal_segs:?}");
        assert_eq!(journal_segs.len(), flight_segs.len());
        for seg in &journal_segs {
            let text = std::fs::read_to_string(seg).unwrap();
            assert!(text.len() as u64 <= 1024);
            assert!(text.ends_with('\n'));
            let mut lines = text.lines();
            assert_eq!(lines.next(), Some("# pandora_schema_version=2"));
            assert_eq!(lines.next(), Some(BUS_LOG_HEADER));
            for line in lines {
                let parsed = parse_bus_event_line(line)
                    .expect("every pipe-delimited bus line must parse cleanly");
                assert_eq!(parsed.target, "FL5720A [192.0.2.10|gpib0|4]");
                assert_eq!(parsed.stb, Some(0x10));
            }
        }

        // Replay reader seamlessly loads all rotated segments in order with lossless escaping.
        let on_disk = BusMonitor::load_recorded_events(&journal).unwrap();
        assert_eq!(on_disk.len(), total_events);
        assert_eq!(on_disk.first().unwrap().seq, 0);
        assert_eq!(
            on_disk.first().unwrap().payload,
            "*IDN? seq_0|=SUM(A1:A2)\nline2"
        );
        assert_eq!(on_disk.last().unwrap().seq, (total_events - 1) as u64);

        let flight_on_disk = BusMonitor::load_recorded_events(&flight).unwrap();
        assert_eq!(flight_on_disk.len(), total_events);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn activity_log_rotates_on_line_boundaries_without_dropping_entries() {
        let dir = test_dir("activity_rotate");
        let base = dir.join("Pandora-57xx_activity_20261217T233000Z.log");
        let total = 60usize;
        for i in 0..total {
            assert!(append_activity_log_entry_to(
                &base,
                Utc::now(),
                "Info",
                &format!("Activity entry #{i:03} | pipe\nwith newline"),
                512,
            ));
        }

        let segs = rotated_segment_paths(&base);
        assert!(
            segs.len() >= 10,
            "expected multiple rotated activity segments: {segs:?}"
        );
        for seg in &segs {
            let raw = std::fs::read_to_string(seg).unwrap();
            assert!(raw.len() as u64 <= 512);
            assert!(raw.ends_with('\n'));
            let mut lines = raw.lines();
            assert_eq!(lines.next(), Some("# pandora_schema_version=2"));
            assert_eq!(lines.next(), Some(ACTIVITY_LOG_HEADER));
        }

        let lines = load_activity_log_lines(&base).unwrap();
        assert_eq!(lines.len(), total);
        let (_, lvl0, msg0) = parse_activity_log_line(&lines[0]).unwrap();
        assert_eq!(lvl0, "Info");
        assert_eq!(msg0, "Activity entry #000 | pipe\nwith newline");
        let (_, _, msg_last) = parse_activity_log_line(&lines[total - 1]).unwrap();
        assert_eq!(
            msg_last,
            format!("Activity entry #{:03} | pipe\nwith newline", total - 1)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_v1_bus_and_activity_logs_upgrade_to_v2_pipe_format() {
        let ev = BusEvent {
            seq: 7,
            timestamp: Utc::now(),
            backend: "vxi11".to_string(),
            target: "3458A [192.0.2.20|gpib0|22]".to_string(),
            direction: BusDirection::Rx,
            payload: "+1.000000E+01 | \"quoted\"\r\n".to_string(),
            eoi: true,
            stb: Some(0x14),
            elapsed_us: 420,
        };
        let legacy_bus = format!("{}\n", serde_json::to_string(&ev).unwrap());
        assert_eq!(detect_bus_log_version(&legacy_bus), Some(1));
        let (up_bus, found_bus) = upgrade_bus_log_text(&legacy_bus).unwrap();
        assert_eq!(found_bus, 1);
        assert_eq!(
            detect_bus_log_version(&up_bus),
            Some(BUS_LOG_SCHEMA_VERSION)
        );
        let parsed = up_bus
            .lines()
            .filter_map(parse_bus_event_line)
            .collect::<Vec<_>>();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].seq, ev.seq);
        assert_eq!(parsed[0].target, ev.target);
        assert_eq!(parsed[0].payload, ev.payload);
        assert_eq!(parsed[0].stb, ev.stb);

        let legacy_act = "2026-12-17T23:00:00Z [Warn] Timeout | retry\\nnext line\n";
        assert_eq!(detect_activity_log_version(legacy_act), Some(1));
        let (up_act, found_act) = upgrade_activity_log_text(legacy_act).unwrap();
        assert_eq!(found_act, 1);
        assert_eq!(
            detect_activity_log_version(&up_act),
            Some(ACTIVITY_LOG_SCHEMA_VERSION)
        );
        let parsed_act = up_act
            .lines()
            .filter_map(parse_activity_log_line)
            .collect::<Vec<_>>();
        assert_eq!(parsed_act.len(), 1);
        assert_eq!(parsed_act[0].1, "Warn");
        assert_eq!(parsed_act[0].2, "Timeout | retry\nnext line");
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pandora_journal_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_event(payload: &str) -> BusEvent {
        BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "sim".to_string(),
            target: "FL5720A".to_string(),
            direction: BusDirection::Tx,
            payload: payload.to_string(),
            eoi: true,
            stb: None,
            elapsed_us: 10,
        }
    }

    #[test]
    fn each_session_gets_its_own_flight_log_and_earlier_ones_survive() {
        use chrono::TimeZone;
        let dir = test_dir("sessions");
        let t1 = Utc.with_ymd_and_hms(2026, 12, 16, 15, 30, 5).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 16, 16, 1, 2).unwrap();

        let first = reserve_flight_log_file(&dir, "Pandora-57xx", t1);
        assert_eq!(
            first.file_name().unwrap().to_str().unwrap(),
            "Pandora-57xx_flight_20261216T153005Z.log"
        );
        let m1 = BusMonitor::new();
        m1.set_flight_log_path(Some(first.clone()));
        m1.broadcast(sample_event("session one"));
        // A file well over the old 25 MB rotation size must not be touched at the next start.
        let before = std::fs::read(&first).unwrap();

        let second = reserve_flight_log_file(&dir, "Pandora-57xx", t2);
        assert_eq!(
            second.file_name().unwrap().to_str().unwrap(),
            "Pandora-57xx_flight_20261216T160102Z.log"
        );
        // Same second again: a suffix, never the earlier file.
        let third = reserve_flight_log_file(&dir, "Pandora-57xx", t2);
        assert_eq!(
            third.file_name().unwrap().to_str().unwrap(),
            "Pandora-57xx_flight_20261216T160102Z_2.log"
        );
        let m2 = BusMonitor::new();
        m2.set_flight_log_path(Some(second.clone()));
        m2.broadcast(sample_event("session two"));

        assert_eq!(std::fs::read(&first).unwrap(), before);
        assert!(String::from_utf8_lossy(&before).contains("session one"));
        assert!(std::fs::read_to_string(&second)
            .unwrap()
            .contains("session two"));
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.iter().all(|n| !n.ends_with(".prev")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_old_flight_log_is_not_rotated_when_a_new_session_starts() {
        use chrono::TimeZone;
        let dir = test_dir("nolarge");
        let old = dir.join("Pandora-57xx_flight_20260101T000000Z.jsonl");
        let f = std::fs::File::create(&old).unwrap();
        f.set_len(26 * 1024 * 1024).unwrap();
        drop(f);
        let t = Utc.with_ymd_and_hms(2026, 12, 16, 15, 30, 5).unwrap();
        let _ = reserve_flight_log_file(&dir, "Pandora-57xx", t);
        BusMonitor::new().set_flight_log_path(Some(old.clone()));
        assert_eq!(std::fs::metadata(&old).unwrap().len(), 26 * 1024 * 1024);
        assert!(!old.with_extension("jsonl.prev").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwritable_bus_journal_and_flight_log_are_reported_and_recover() {
        let dir = test_dir("faults");
        // A folder where the file should be: opening it for append fails.
        let journal = dir.join("bus_journal.jsonl");
        let flight = dir.join("flight.jsonl");
        std::fs::create_dir_all(&journal).unwrap();
        std::fs::create_dir_all(&flight).unwrap();
        let monitor = BusMonitor::new();
        monitor.set_journal_path(Some(journal.clone()));
        monitor.set_flight_log_path(Some(flight.clone()));
        monitor.broadcast(sample_event("one"));
        monitor.broadcast(sample_event("two"));

        let mine = |f: &StorageFault| f.source.contains(&dir.display().to_string());
        let standing: Vec<_> = storage_fault_snapshot().into_iter().filter(mine).collect();
        assert_eq!(
            standing.len(),
            2,
            "one fault per failing file: {standing:?}"
        );
        assert!(standing.iter().any(|f| f.source.starts_with("Bus journal")));
        assert!(standing.iter().any(|f| f.source.starts_with("Flight log")));
        assert!(standing.iter().all(|f| f.message.contains("not written")));
        // A consumer that has handled the highest seq sees nothing new from these faults.
        let top = standing.iter().map(|f| f.seq).max().unwrap();
        assert!(storage_faults_since(top).into_iter().all(|f| !mine(&f)));
        assert_eq!(storage_faults_since(0).into_iter().filter(mine).count(), 2);
        // The in-memory history keeps every event despite the failing files.
        assert_eq!(monitor.all_events_chronological().len(), 2);

        // Once the path works again the fault goes away.
        std::fs::remove_dir_all(&flight).unwrap();
        monitor.broadcast(sample_event("three"));
        let after: Vec<_> = storage_fault_snapshot().into_iter().filter(mine).collect();
        assert_eq!(after.len(), 1);
        assert!(after[0].source.starts_with("Bus journal"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwritable_session_folder_is_reported_at_start() {
        use chrono::TimeZone;
        let dir = test_dir("startfault");
        let blocker = dir.join("not_a_folder");
        std::fs::write(&blocker, b"file").unwrap();
        let t = Utc.with_ymd_and_hms(2026, 12, 16, 15, 30, 5).unwrap();
        let path = reserve_flight_log_file(&blocker.join("diagnostics"), "Pandora-57xx", t);
        assert!(path.starts_with(&blocker));
        let found = storage_fault_snapshot()
            .into_iter()
            .any(|f| f.source.starts_with("Flight log") && f.source.contains("not_a_folder"));
        assert!(found);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bus_monitor_caps_in_memory_ring_while_preserving_all_on_disk_events() {
        let dir = test_dir("bounded_ring");
        let journal = dir.join("bus.log");
        let monitor = BusMonitor::new();
        monitor.set_journal_path(Some(journal.clone()));

        let total = MAX_IN_MEMORY_BUS_EVENTS + 1_500;
        for i in 0..total {
            monitor.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: "HP3458A".to_string(),
                direction: BusDirection::Tx,
                payload: format!("CAL? {}", (i % 253) + 1),
                eoi: true,
                stb: None,
                elapsed_us: 5,
            });
        }

        let in_mem = monitor.all_events_chronological();
        assert_eq!(in_mem.len(), MAX_IN_MEMORY_BUS_EVENTS);
        assert_eq!(in_mem.first().unwrap().seq, 1_500);
        assert_eq!(in_mem.last().unwrap().seq, (total - 1) as u64);

        let on_disk = BusMonitor::load_recorded_events(&journal).unwrap();
        assert_eq!(on_disk.len(), total);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn global_flight_log_assigns_monotonic_seq_across_monitors_and_direct_events() {
        let dir = test_dir("monotonic_flight_seq");
        let path = BusMonitor::start_flight_log_session(&dir, "Pandora-PPA", Utc::now());

        // Simulate two separate console operations (two fresh BusMonitor instances)
        // plus a direct global flight event — seq must never reset to 0 mid-file.
        let m1 = BusMonitor::new();
        let m2 = BusMonitor::new();
        let mk_ev = |payload: &str| BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "sim".to_string(),
            target: "SMU".to_string(),
            direction: BusDirection::Tx,
            payload: payload.to_string(),
            eoi: true,
            stb: None,
            elapsed_us: 10,
        };
        m1.broadcast(mk_ev("OP1_A"));
        m1.broadcast(mk_ev("OP1_B"));
        m2.broadcast(mk_ev("OP2_A"));
        m2.broadcast(mk_ev("OP2_B"));
        BusMonitor::record_global_flight_event(&mk_ev("DIRECT_1"));

        let events = BusMonitor::load_recorded_events(&path).unwrap();
        let all_seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
        assert!(
            all_seqs.windows(2).all(|w| w[1] > w[0]),
            "flight log seqs must be strictly monotonic: {all_seqs:?}"
        );
        let ours: Vec<u64> = events
            .iter()
            .filter(|e| {
                matches!(
                    e.payload.as_str(),
                    "OP1_A" | "OP1_B" | "OP2_A" | "OP2_B" | "DIRECT_1"
                )
            })
            .map(|e| e.seq)
            .collect();
        assert_eq!(ours.len(), 5, "expected all 5 test events, got {events:?}");
        assert!(
            ours.windows(2).all(|w| w[1] > w[0]),
            "test event seqs must never reset across monitors: {ours:?}"
        );

        BusMonitor::set_global_flight_log_path(None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
