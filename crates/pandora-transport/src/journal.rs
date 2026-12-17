use crate::{resolve_app_path, BusEvent};
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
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

/// Appends one line to `path`; a failure is reported as a storage fault instead of being dropped,
/// and a success clears an earlier fault of the same file. Returns whether the line was written.
fn append_journal_line(label: &str, path: &Path, line: &str) -> bool {
    use std::io::Write;
    let result = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| writeln!(f, "{line}"));
    let source = format!("{label} {}", path.display());
    match result {
        Ok(()) => {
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

/// Creates the new, empty flight log file of a session and returns its path. Never touches an
/// existing file. A failure is reported as a storage fault and the wanted path is returned anyway,
/// so later writes fail visibly instead of going nowhere.
fn reserve_flight_log_file(
    dir: &Path,
    app: &str,
    started: chrono::DateTime<chrono::Utc>,
) -> PathBuf {
    let dir = resolve_app_path(dir);
    let first = dir.join(flight_log_file_name(app, started));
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
                let stem = first.file_stem().and_then(|s| s.to_str()).unwrap_or(app);
                path = dir.join(format!("{stem}_{n}.jsonl"));
                n += 1;
            }
            Err(e) => break Err(e),
        }
    });
    if let Err(e) = outcome {
        report_storage_fault(
            &format!("Flight log {}", first.display()),
            format!("Flight log not written to {}: {e}", first.display()),
        );
        return first;
    }
    path
}

/// Maximum number of recent bus events kept in memory by [`BusMonitor`].
/// Full unbounded history is always persisted to the on-disk journal / flight log.
pub const MAX_IN_MEMORY_BUS_EVENTS: usize = 5_000;

#[derive(Clone)]
pub struct BusMonitor {
    seq: Arc<AtomicU64>,
    subscribers: Arc<Mutex<Vec<Sender<BusEvent>>>>,
    recent: Arc<Mutex<std::collections::VecDeque<BusEvent>>>,
    journal_path: Arc<Mutex<Option<PathBuf>>>,
    flight_log_path: Arc<Mutex<Option<PathBuf>>>,
}

impl BusMonitor {
    pub fn new() -> Self {
        Self {
            seq: Arc::new(AtomicU64::new(0)),
            subscribers: Arc::new(Mutex::new(Vec::new())),
            recent: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            journal_path: Arc::new(Mutex::new(None)),
            flight_log_path: Arc::new(Mutex::new(None)),
        }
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
        let _ = std::fs::File::create(&resolved);
        *global_active_session().lock() = Some((resolved, 0, Instant::now()));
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
        let content = std::fs::read_to_string(&resolved).map_err(|e| e.to_string())?;
        if resolved.extension().and_then(|e| e.to_str()) == Some("jsonl")
            || resolved.to_string_lossy().ends_with(".jsonl")
        {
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
        } else {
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
        while rec.len() > MAX_IN_MEMORY_BUS_EVENTS {
            rec.pop_front();
        }
        drop(rec);

        let json = serde_json::to_string(&event).unwrap_or_default();
        if json.is_empty() {
            return;
        }
        if let Some(ref path) = *self.journal_path.lock() {
            append_journal_line("Bus journal", path, &json);
        }

        let flight_target = self
            .flight_log_path
            .lock()
            .clone()
            .or_else(|| global_flight_log().lock().clone());
        if let Some(ref path) = flight_target {
            append_journal_line("Flight log", path, &json);
        }

        if let Some(session) = &mut *global_active_session().lock() {
            if append_journal_line("Session recording", &session.0, &json) {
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
    fn bus_monitor_caps_in_memory_queue_while_persisting_full_journal() {
        let dir = test_dir("cap_ring");
        let journal = dir.join("bus.jsonl");
        let monitor = BusMonitor::new();
        monitor.set_journal_path(Some(journal.clone()));
        let total_events = MAX_IN_MEMORY_BUS_EVENTS + 500;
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

        let in_mem = monitor.all_events_chronological();
        assert_eq!(in_mem.len(), MAX_IN_MEMORY_BUS_EVENTS);
        assert_eq!(in_mem.first().unwrap().seq, 500);
        assert_eq!(
            in_mem.last().unwrap().payload,
            format!("*IDN? seq_{}", total_events - 1)
        );
        assert_eq!(in_mem.last().unwrap().seq, (total_events - 1) as u64);

        // Full unbounded record is still preserved in the on-disk journal file.
        let on_disk = BusMonitor::load_recorded_events(&journal).unwrap();
        assert_eq!(on_disk.len(), total_events);
        assert_eq!(on_disk.first().unwrap().seq, 0);
        assert_eq!(on_disk.last().unwrap().seq, (total_events - 1) as u64);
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
