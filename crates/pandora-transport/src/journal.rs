use crate::{resolve_app_path, BusEvent};
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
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

#[derive(Clone)]
pub struct BusMonitor {
    seq: Arc<AtomicU64>,
    subscribers: Arc<Mutex<Vec<Sender<BusEvent>>>>,
    recent: Arc<Mutex<Vec<BusEvent>>>,
    journal_path: Arc<Mutex<Option<PathBuf>>>,
    flight_log_path: Arc<Mutex<Option<PathBuf>>>,
}

impl BusMonitor {
    pub fn new() -> Self {
        Self {
            seq: Arc::new(AtomicU64::new(0)),
            subscribers: Arc::new(Mutex::new(Vec::new())),
            recent: Arc::new(Mutex::new(Vec::new())),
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
        r[start..].to_vec()
    }

    pub fn all_events_chronological(&self) -> Vec<BusEvent> {
        self.recent.lock().clone()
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

    pub fn set_flight_log_path(&self, path: Option<PathBuf>) {
        let resolved = Self::prepare_flight_log(path);
        *self.flight_log_path.lock() = resolved;
    }

    pub fn set_global_flight_log_path(path: Option<PathBuf>) {
        let resolved = Self::prepare_flight_log(path);
        *global_flight_log().lock() = resolved;
    }

    fn prepare_flight_log(path: Option<PathBuf>) -> Option<PathBuf> {
        path.map(|raw| {
            let p = resolve_app_path(&raw);
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            if let Ok(meta) = std::fs::metadata(&p) {
                if meta.len() > 25 * 1024 * 1024 {
                    let rotated = p.with_extension("jsonl.prev");
                    let _ = std::fs::rename(&p, rotated);
                }
            }
            p
        })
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
        rec.push(event.clone());
        drop(rec);

        let json = serde_json::to_string(&event).unwrap_or_default();
        if json.is_empty() {
            return;
        }
        use std::io::Write;

        if let Some(ref path) = *self.journal_path.lock() {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(f, "{json}");
            }
        }

        let flight_target = self
            .flight_log_path
            .lock()
            .clone()
            .or_else(|| global_flight_log().lock().clone());
        if let Some(ref path) = flight_target {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(f, "{json}");
            }
        }

        if let Some(session) = &mut *global_active_session().lock() {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&session.0)
            {
                let _ = writeln!(f, "{json}");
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
    fn bus_monitor_retains_more_than_25000_events_preserving_oldest_and_newest() {
        let monitor = BusMonitor::new();
        let total_events = 26_000;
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

        let all = monitor.all_events_chronological();
        assert_eq!(all.len(), total_events);
        assert_eq!(all.first().unwrap().payload, "*IDN? seq_0");
        assert_eq!(all.first().unwrap().seq, 0);
        assert_eq!(
            all.last().unwrap().payload,
            format!("*IDN? seq_{}", total_events - 1)
        );
        assert_eq!(all.last().unwrap().seq, (total_events - 1) as u64);
    }
}
