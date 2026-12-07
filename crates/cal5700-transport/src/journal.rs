use crate::BusEvent;
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone)]
pub struct BusMonitor {
    seq: Arc<AtomicU64>,
    subscribers: Arc<Mutex<Vec<Sender<BusEvent>>>>,
    recent: Arc<Mutex<Vec<BusEvent>>>,
    journal_path: Arc<Mutex<Option<PathBuf>>>,
}

impl BusMonitor {
    pub fn new() -> Self {
        Self {
            seq: Arc::new(AtomicU64::new(0)),
            subscribers: Arc::new(Mutex::new(Vec::new())),
            recent: Arc::new(Mutex::new(Vec::new())),
            journal_path: Arc::new(Mutex::new(None)),
        }
    }

    pub fn subscribe(&self) -> Receiver<BusEvent> {
        let (tx, rx) = unbounded();
        self.subscribers.lock().push(tx);
        rx
    }

    pub fn recent_events(&self, limit: usize) -> Vec<BusEvent> {
        let r = self.recent.lock();
        r.iter().rev().take(limit).cloned().collect()
    }

    pub fn all_events_chronological(&self) -> Vec<BusEvent> {
        self.recent.lock().clone()
    }

    pub fn journal_path(&self) -> Option<PathBuf> {
        self.journal_path.lock().clone()
    }

    pub fn set_journal_path(&self, path: PathBuf) {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        *self.journal_path.lock() = Some(path);
    }

    pub fn set_journal_path_opt(&self, path: Option<PathBuf>) {
        if let Some(ref p) = path {
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
        }
        *self.journal_path.lock() = path;
    }

    pub fn broadcast(&self, mut event: BusEvent) {
        event.seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let mut subs = self.subscribers.lock();
        subs.retain(|s| s.send(event.clone()).is_ok());

        let mut rec = self.recent.lock();
        rec.push(event.clone());
        if rec.len() > 5000 {
            rec.remove(0);
        }

        if let Some(ref path) = *self.journal_path.lock() {
            if let Ok(json) = serde_json::to_string(&event) {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let _ = writeln!(f, "{}", json);
                }
            }
        }
    }
}

impl Default for BusMonitor {
    fn default() -> Self {
        Self::new()
    }
}
