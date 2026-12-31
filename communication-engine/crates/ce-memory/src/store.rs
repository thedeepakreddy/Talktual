//! The journal store seam (plan D-03).
//!
//! Only a bounded in-memory reference store exists. Nothing is written to
//! disk: memory ends with the process. Persistence is approval gate A-2.

use std::collections::BTreeMap;
use std::fmt;

use ce_core::memory::TimelineEvent;

/// A store failure. The operation that failed changed nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError {
    /// What failed (`append`, `get`, `remove`, `list`, `clear`).
    pub operation: &'static str,
    /// Detail, safe to log (no record content).
    pub detail: String,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "store {} failed: {}", self.operation, self.detail)
    }
}

impl std::error::Error for StoreError {}

/// Append-only record storage keyed by journal sequence.
pub trait JournalStore: Send {
    /// Store a record under its `seq`. On error nothing is stored.
    fn append(&mut self, record: &TimelineEvent) -> Result<(), StoreError>;
    /// Read a record. `Ok(None)` when the store does not hold it.
    fn get(&self, seq: u64) -> Result<Option<TimelineEvent>, StoreError>;
    /// Remove a record; `Ok(false)` when it was not held.
    fn remove(&mut self, seq: u64) -> Result<bool, StoreError>;
    /// Every held sequence, ascending.
    fn seqs(&self) -> Result<Vec<u64>, StoreError>;
    /// Records held (a recount, used to verify erasure).
    fn len(&self) -> usize;
    /// Whether the store is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The in-memory reference store.
#[derive(Debug, Default)]
pub struct InMemoryJournal {
    records: BTreeMap<u64, TimelineEvent>,
}

impl InMemoryJournal {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl JournalStore for InMemoryJournal {
    fn append(&mut self, record: &TimelineEvent) -> Result<(), StoreError> {
        if self.records.contains_key(&record.seq) {
            return Err(StoreError {
                operation: "append",
                detail: format!("sequence {} already stored", record.seq),
            });
        }
        self.records.insert(record.seq, record.clone());
        Ok(())
    }

    fn get(&self, seq: u64) -> Result<Option<TimelineEvent>, StoreError> {
        Ok(self.records.get(&seq).cloned())
    }

    fn remove(&mut self, seq: u64) -> Result<bool, StoreError> {
        Ok(self.records.remove(&seq).is_some())
    }

    fn seqs(&self) -> Result<Vec<u64>, StoreError> {
        Ok(self.records.keys().copied().collect())
    }

    fn len(&self) -> usize {
        self.records.len()
    }
}
