//! Bounded in-memory audit log (Phase 8.4).
//!
//! A ring of [`VoiceAuditRecord`]s. When it is full the oldest record is
//! dropped and counted. It is **not durable and not tamper-evident**.
//! Records hold operational data only (see `ce_core::voice::audit`).

use std::collections::VecDeque;

use ce_core::ids::CorrelationId;
use ce_core::time::WallTime;
use ce_core::voice::{AUDIT_SCHEMA_VERSION, AuditSubsystem, VoiceAuditRecord, VoiceEvent};

/// The audit ring.
#[derive(Debug)]
pub struct AuditLog {
    capacity: usize,
    records: VecDeque<VoiceAuditRecord>,
    next_seq: u64,
    dropped: u64,
}

impl AuditLog {
    /// A ring holding at most `capacity` records.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            records: VecDeque::with_capacity(capacity.min(1_024)),
            next_seq: 0,
            dropped: 0,
        }
    }

    /// Append one record.
    pub fn push(
        &mut self,
        at: WallTime,
        correlation: Option<CorrelationId>,
        subsystem: AuditSubsystem,
        event: VoiceEvent,
    ) {
        if self.records.len() >= self.capacity {
            self.records.pop_front();
            self.dropped += 1;
        }
        self.records.push_back(VoiceAuditRecord {
            schema_version: AUDIT_SCHEMA_VERSION,
            seq: self.next_seq,
            at,
            correlation,
            subsystem,
            event,
        });
        self.next_seq += 1;
    }

    /// Records held, oldest first.
    pub fn snapshot(&self) -> Vec<VoiceAuditRecord> {
        self.records.iter().cloned().collect()
    }

    /// Records dropped because the ring was full.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Records held.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether empty.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}
