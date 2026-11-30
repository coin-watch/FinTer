//! Local, process-wide notification history.
//!
//! Every toast that FinTer hands to the notification layer is also appended to
//! this audit log, including muted categories. The log is local-only: it lives
//! under the user's config directory, is never uploaded, and a missing or
//! corrupt file degrades to an empty history.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};

/// Maximum number of entries retained. The oldest entry is dropped on overflow.
pub const MAX_ENTRIES: usize = 500;

/// Number of most recent entries considered when deduplicating by key.
const DEDUPE_WINDOW: usize = 32;

/// One notification entry, newest first in the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationEntry {
    pub id: String,
    pub timestamp_ms: i64,
    pub category: String,
    pub kind: String,
    pub title: Option<String>,
    pub message: String,
    pub key: Option<String>,
}

static STORE: OnceLock<Mutex<HistoryStore>> = OnceLock::new();
static REVISION: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct HistoryStore {
    /// Newest-first; `front` is the most recent entry.
    entries: VecDeque<NotificationEntry>,
}

impl HistoryStore {
    fn from_disk() -> Self {
        Self {
            entries: load_entries(),
        }
    }

    /// Append an entry unless a matching key is already in the recent window.
    /// Returns true when the entry was appended.
    fn record_entry(&mut self, entry: NotificationEntry) -> bool {
        if let Some(key) = entry.key.as_deref()
            && self
                .entries
                .iter()
                .take(DEDUPE_WINDOW)
                .any(|existing| existing.key.as_deref() == Some(key))
        {
            return false;
        }

        self.entries.push_front(entry);
        while self.entries.len() > MAX_ENTRIES {
            self.entries.pop_back();
        }
        true
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

fn store() -> &'static Mutex<HistoryStore> {
    STORE.get_or_init(|| Mutex::new(HistoryStore::from_disk()))
}

fn lock_store() -> MutexGuard<'static, HistoryStore> {
    // A poisoned lock still holds usable data; recovery beats panicking in the
    // UI thread.
    store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn history_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("finter").join("notification_history.json"))
}

fn load_entries() -> VecDeque<NotificationEntry> {
    let Some(path) = history_path() else {
        return VecDeque::new();
    };

    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return VecDeque::new(),
        Err(error) => {
            tracing::warn!(?error, path = %path.display(), "failed to read notification history");
            return VecDeque::new();
        }
    };

    match serde_json::from_slice::<Vec<NotificationEntry>>(&bytes) {
        Ok(entries) => entries.into_iter().take(MAX_ENTRIES).collect(),
        Err(error) => {
            tracing::warn!(?error, path = %path.display(), "corrupt notification history, starting empty");
            VecDeque::new()
        }
    }
}

fn persist(entries: &VecDeque<NotificationEntry>) {
    let Some(path) = history_path() else {
        return;
    };

    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(?error, path = %parent.display(), "failed to create notification history dir");
        return;
    }

    let bytes = match serde_json::to_vec_pretty(entries) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(?error, "failed to serialize notification history");
            return;
        }
    };

    let tmp = path.with_extension("json.tmp");
    if let Err(error) = std::fs::write(&tmp, &bytes) {
        tracing::warn!(?error, path = %tmp.display(), "failed to write notification history");
        return;
    }
    if let Err(error) = std::fs::rename(&tmp, &path) {
        tracing::warn!(?error, path = %path.display(), "failed to replace notification history");
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Append a notification to the local history.
///
/// `key`, when present, suppresses a record if any of the most recent 32
/// entries already carries the same key. Recording never touches the network.
pub fn record(category: &str, kind: &str, title: Option<&str>, message: &str, key: Option<&str>) {
    let entry = NotificationEntry {
        id: uuid::Uuid::new_v4().to_string(),
        timestamp_ms: chrono::Local::now().timestamp_millis(),
        category: category.to_string(),
        kind: kind.to_string(),
        title: title.map(str::to_string),
        message: message.to_string(),
        key: key.map(str::to_string),
    };

    let mut store = lock_store();
    if store.record_entry(entry) {
        REVISION.fetch_add(1, Ordering::Relaxed);
        persist(&store.entries);
    }
}

/// Snapshot of the history, newest first.
pub fn entries() -> Vec<NotificationEntry> {
    lock_store().entries.iter().cloned().collect()
}

/// Monotonically increasing revision, bumped whenever the history changes.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// Remove every entry and persist the empty list.
pub fn clear() {
    let mut store = lock_store();
    store.clear();
    REVISION.fetch_add(1, Ordering::Relaxed);
    persist(&store.entries);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(index: usize, key: Option<&str>) -> NotificationEntry {
        NotificationEntry {
            id: format!("id-{index}"),
            timestamp_ms: 1_700_000_000_000 + index as i64,
            category: "system".to_string(),
            kind: "info".to_string(),
            title: Some(format!("Title {index}")),
            message: format!("Message {index}"),
            key: key.map(str::to_string),
        }
    }

    #[test]
    fn entry_serde_roundtrip() {
        let original = entry(7, Some("alert-1"));
        let json = serde_json::to_string(&original).expect("serialize entry");
        let parsed: NotificationEntry = serde_json::from_str(&json).expect("deserialize entry");
        assert_eq!(original, parsed);

        let list = vec![entry(2, None), entry(1, Some("k"))];
        let json = serde_json::to_string(&list).expect("serialize list");
        let parsed: Vec<NotificationEntry> = serde_json::from_str(&json).expect("deserialize list");
        assert_eq!(list, parsed);
    }

    #[test]
    fn cap_evicts_oldest_entries() {
        let mut store = HistoryStore::default();
        for index in 0..(MAX_ENTRIES + 25) {
            assert!(store.record_entry(entry(index, None)));
        }

        assert_eq!(store.entries.len(), MAX_ENTRIES);
        assert_eq!(store.entries.front().map(|e| e.id.as_str()), Some("id-524"));
        assert_eq!(store.entries.back().map(|e| e.id.as_str()), Some("id-25"));
    }

    #[test]
    fn key_dedupes_within_recent_window() {
        let mut store = HistoryStore::default();
        assert!(store.record_entry(entry(0, Some("alert-42"))));
        assert!(!store.record_entry(entry(1, Some("alert-42"))));
        assert_eq!(store.entries.len(), 1);

        // A different key is not deduped, and only keyed entries are checked.
        assert!(store.record_entry(entry(2, Some("alert-43"))));
        assert!(store.record_entry(entry(3, None)));
        assert!(store.record_entry(entry(4, None)));
        assert_eq!(store.entries.len(), 4);

        let mut windowed = HistoryStore::default();
        for index in 0..=DEDUPE_WINDOW {
            assert!(windowed.record_entry(entry(index, Some(&format!("k-{index}")))));
        }
        // `k-0` is now older than the 32-entry window, so it may be recorded again.
        assert!(windowed.record_entry(entry(999, Some("k-0"))));
    }

    #[test]
    fn clear_removes_every_entry() {
        let mut store = HistoryStore::default();
        for index in 0..5 {
            assert!(store.record_entry(entry(index, None)));
        }
        assert_eq!(store.entries.len(), 5);

        store.clear();
        assert!(store.entries.is_empty());
    }
}
