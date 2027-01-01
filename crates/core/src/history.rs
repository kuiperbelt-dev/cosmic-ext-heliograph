//! What was sent and received on purpose: the last links, texts and files, kept on disk. Text
//! that the clipboard carries by itself is not part of it.

use crate::core::{Core, Event};
use crate::{packet, share, store};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

const KEPT: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Milliseconds since 1970 on this computer's clock.
    pub time_ms: i64,
    pub device: String,
    /// From here to the phone.
    pub sent: bool,
    /// `link`, `text` or `file`.
    pub kind: String,
    /// The address, the text, or the file's path on this computer.
    pub value: String,
    /// A file that did not reach the phone.
    #[serde(default)]
    pub failed: bool,
    /// The folder of the phone it was meant for; empty for the one where its kind belongs.
    #[serde(default)]
    pub folder: String,
}

pub(crate) struct History {
    path: PathBuf,
    entries: Mutex<Vec<HistoryEntry>>,
    /// The file lags behind `entries`; set and cleared while that lock is held.
    unsaved: AtomicBool,
    /// Held from copying `entries` to the end of the write, so an older list never lands last.
    writing: Mutex<()>,
}

impl History {
    pub(crate) fn open(state_dir: &Path) -> History {
        let path = state_dir.join("history.json");
        let entries = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        History {
            path,
            entries: Mutex::new(entries),
            unsaved: AtomicBool::new(false),
            writing: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<HistoryEntry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the list if the file lags behind it, and waits for a write under way. It blocks.
    pub(crate) fn save(&self) {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let entries = {
            let entries = self.lock();
            if !self.unsaved.swap(false, Ordering::Relaxed) {
                return;
            }
            entries.clone()
        };
        if let Err(e) = store::write_json(&self.path, &entries) {
            self.unsaved.store(true, Ordering::Relaxed);
            cosmic_ext_log::warning!(
                "unsaved",
                "The list of what was sent could not be saved: {}",
                e.kind()
            );
        }
    }
}

impl Core {
    /// The newest first.
    pub fn history(&self) -> Vec<HistoryEntry> {
        self.inner.history.lock().iter().rev().cloned().collect()
    }

    pub fn clear_history(&self) {
        {
            let mut entries = self.inner.history.lock();
            entries.clear();
            self.inner.history.unsaved.store(true, Ordering::Relaxed);
        }
        self.save_history();
        self.emit(Event::HistoryChanged);
    }

    pub(crate) fn add_history(&self, device: &str, sent: bool, kind: &str, value: &str) {
        let mut end = value.len().min(share::MAX_TEXT);
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        self.put_history(HistoryEntry {
            time_ms: packet::now_ms(),
            device: device.to_string(),
            sent,
            kind: kind.to_string(),
            value: value[..end].to_string(),
            failed: false,
            folder: String::new(),
        });
    }

    /// A file that did not reach the phone, kept so that it can be sent again.
    pub(crate) fn add_unsent(&self, device: &str, path: &Path, folder: Option<String>) {
        self.put_history(HistoryEntry {
            time_ms: packet::now_ms(),
            device: device.to_string(),
            sent: true,
            kind: "file".to_string(),
            value: path.to_string_lossy().into_owned(),
            failed: true,
            folder: folder.unwrap_or_default(),
        });
    }

    fn put_history(&self, entry: HistoryEntry) {
        {
            let mut entries = self.inner.history.lock();
            // Another try takes the place of the one that failed.
            entries.retain(|e| {
                !(e.failed && entry.sent && e.device == entry.device && e.value == entry.value)
            });
            entries.push(entry);
            let over = entries.len().saturating_sub(KEPT);
            entries.drain(..over);
            self.inner.history.unsaved.store(true, Ordering::Relaxed);
        }
        self.save_history();
        self.emit(Event::HistoryChanged);
    }

    /// Writes off the calling thread; during and after `shutdown`, on it.
    fn save_history(&self) {
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) if !*self.inner.stop.borrow() => {
                let core = self.clone();
                runtime.spawn_blocking(move || core.inner.history.save());
            }
            _ => self.inner.history.save(),
        }
    }
}
