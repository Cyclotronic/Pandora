use crate::rotating_log::{rotated_segment_paths, RotatingLineWriter, DEFAULT_LOG_ROTATION_BYTES};
use crate::{resolve_app_path, BusEvent};
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

fn global_active_session() -> &'static Mutex<Option<(PathBuf, u64, Instant)>> {
    static SESSION: OnceLock<Mutex<Option<(PathBuf, u64, Instant)>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(None))
}

fn global_flight_log() -> &'static Mutex<Option<PathBuf>> {
    static FLIGHT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    FLIGHT.get_or_init(|| Mutex::new(None))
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
fn append_journal_line(label: &str, path: &Path, line: &str, max_bytes: u64) -> bool {
    let result = {
        let mut map = rotating_writers().lock();
        let writer = map
            .entry(path.to_path_buf())
            .or_insert_with(|| RotatingLineWriter::with_max_bytes(path.to_path_buf(), max_bytes));
        writer.set_max_bytes(max_bytes);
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
/// `<app>_flight_<YYYYMMDDTHHMMSSZ>.jsonl`, UTC.
pub fn flight_log_file_name(app: &str, started: chrono::DateTime<chrono::Utc>) -> String {
    format!("{app}_flight_{}.jsonl", started.format("%Y%m%dT%H%M%SZ"))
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
    reserve_session_log_file("Flight log", dir, &name, "jsonl", app)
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

/// Formats one activity/fault log entry as a single line (`<RFC3339-UTC> [<LEVEL>] <message>`),
/// escaping embedded newlines so every entry stays on one line across 100 MiB rotation boundaries.
pub fn format_activity_log_line(
    timestamp: chrono::DateTime<chrono::Utc>,
    level: &str,
    message: &str,
) -> String {
    let sanitized = message.replace('\r', "\\r").replace('\n', "\\n");
    format!("{} [{level}] {sanitized}", timestamp.to_rfc3339())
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
    append_journal_line("Activity log", base_path, &line, max_bytes)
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

/// Reads all activity log lines across all rotated segments of `path` in chronological order.
pub fn load_activity_log_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let resolved = resolve_app_path(path);
    crate::rotating_log::read_rotated_lines(&resolved)
}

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
        let target = global_flight_log().lock().clone();
        if let Some(ref path) = target {
            if let Ok(json) = serde_json::to_string(event) {
                if !json.is_empty() {
                    append_journal_line("Flight log", path, &json, DEFAULT_LOG_ROTATION_BYTES);
                }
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
        if resolved.extension().and_then(|e| e.to_str()) == Some("jsonl")
            || resolved.to_string_lossy().ends_with(".jsonl")
        {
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
                    if line.trim().is_empty() {
                        continue;
                    }
                    if let Ok(ev) = serde_json::from_str::<BusEvent>(line) {
                        events.push(ev);
                    }
                }
            }
            Ok(events)
        } else {
            let content = std::fs::read_to_string(&resolved).map_err(|e| e.to_string())?;
            #[derive(serde::Deserialize)]
            struct Bundle {
                bus_events: Option<Vec<BusEvent>>,
            }
            match serde_json::from_str::<Bundle>(&content) {
                Ok(b) => Ok(b.bus_events.unwrap_or_default()),
                Err(_) => {
                    let mut events = Vec::new();
                    for line in content.lines() {
                        if line.trim().is_empty() {
                            continue;
                        }
                        if let Ok(ev) = serde_json::from_str::<BusEvent>(line) {
                            events.push(ev);
                        }
                    }
                    Ok(events)
                }
            }
        }
    }

    pub fn broadcast(&self, mut event: BusEvent) {
        event.seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let mut subs = self.subscribers.lock();
        subs.retain(|s| s.send(event.clone()).is_ok());

        let mut rec = self.recent.lock();
        rec.push_back(event.clone());
        drop(rec);

        let json = serde_json::to_string(&event).unwrap_or_default();
        if json.is_empty() {
            return;
        }
        let max_bytes = self.rotation_bytes();
        if let Some(ref path) = *self.journal_path.lock() {
            append_journal_line("Bus journal", path, &json, max_bytes);
        }

        let flight_target = self
            .flight_log_path
            .lock()
            .clone()
            .or_else(|| global_flight_log().lock().clone());
        if let Some(ref path) = flight_target {
            append_journal_line("Flight log", path, &json, max_bytes);
        }

        if let Some(session) = &mut *global_active_session().lock() {
            if append_journal_line("Session recording", &session.0, &json, max_bytes) {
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
        let journal = dir.join("bus.jsonl");
        let flight = dir.join("flight.jsonl");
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
                target: "FL5720A".to_string(),
                direction: BusDirection::Tx,
                payload: format!("*IDN? seq_{i}"),
                eoi: true,
                stb: None,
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
            for line in text.lines() {
                let _: BusEvent = serde_json::from_str(line).unwrap();
            }
        }

        // Replay reader seamlessly loads all rotated segments in order.
        let on_disk = BusMonitor::load_recorded_events(&journal).unwrap();
        assert_eq!(on_disk.len(), total_events);
        assert_eq!(on_disk.first().unwrap().seq, 0);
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
                &format!("Activity entry #{i:03}\nwith newline"),
                256,
            ));
        }

        let segs = rotated_segment_paths(&base);
        assert!(
            segs.len() >= 10,
            "expected multiple rotated activity segments: {segs:?}"
        );
        for seg in &segs {
            let raw = std::fs::read_to_string(seg).unwrap();
            assert!(raw.len() as u64 <= 256);
            assert!(raw.ends_with('\n'));
        }

        let lines = load_activity_log_lines(&base).unwrap();
        assert_eq!(lines.len(), total);
        assert!(lines[0].contains("Activity entry #000\\nwith newline"));
        assert!(
            lines[total - 1].contains(&format!("Activity entry #{:03}\\nwith newline", total - 1))
        );
        let _ = std::fs::remove_dir_all(&dir);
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
            "Pandora-57xx_flight_20261216T153005Z.jsonl"
        );
        let m1 = BusMonitor::new();
        m1.set_flight_log_path(Some(first.clone()));
        m1.broadcast(sample_event("session one"));
        // A file well over the old 25 MB rotation size must not be touched at the next start.
        let before = std::fs::read(&first).unwrap();

        let second = reserve_flight_log_file(&dir, "Pandora-57xx", t2);
        assert_eq!(
            second.file_name().unwrap().to_str().unwrap(),
            "Pandora-57xx_flight_20261216T160102Z.jsonl"
        );
        // Same second again: a suffix, never the earlier file.
        let third = reserve_flight_log_file(&dir, "Pandora-57xx", t2);
        assert_eq!(
            third.file_name().unwrap().to_str().unwrap(),
            "Pandora-57xx_flight_20261216T160102Z_2.jsonl"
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
}
