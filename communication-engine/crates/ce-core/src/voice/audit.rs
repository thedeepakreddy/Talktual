//! Privacy-safe voice audit records (Phase 8.4).
//!
//! A record wraps one operational [`VoiceEvent`] with a sequence number, a
//! timestamp, a correlation id and the subsystem that emitted it. Records
//! carry ids, scopes, states, counts and bounded reason codes. They **never**
//! carry audio, transcripts, representation or characteristic values,
//! subject references, purposes, consent wording or credentials.
//!
//! **No durability or tamper-evidence is claimed.** The Phase 8.4 audit log
//! is a bounded in-memory ring. The oldest records are dropped when it is
//! full, and the drop count is reported.

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::CorrelationId;
use crate::privacy::DataClass;
use crate::time::WallTime;

use super::common::codes;
use super::event::VoiceEvent;

/// Version of the audit record schema.
pub const AUDIT_SCHEMA_VERSION: u32 = 1;

/// Which subsystem emitted a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditSubsystem {
    /// Policy decisions.
    Policy,
    /// Grant lifecycle.
    Grants,
    /// Enrollment.
    Enrollment,
    /// Profile lifecycle.
    Profiles,
    /// Erasure.
    Erasure,
}

/// One audit record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceAuditRecord {
    /// Schema version ([`AUDIT_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Monotonic sequence number within one audit log.
    pub seq: u64,
    /// When.
    pub at: WallTime,
    /// Correlation id of the request, when there is one.
    pub correlation: Option<CorrelationId>,
    /// Emitting subsystem.
    pub subsystem: AuditSubsystem,
    /// The event (operational).
    pub event: VoiceEvent,
}

impl VoiceAuditRecord {
    /// Always operational.
    pub fn data_class(&self) -> DataClass {
        DataClass::Operational
    }

    /// Supported version and an operational event.
    pub fn validate(&self) -> Result<(), CeError> {
        if self.schema_version != AUDIT_SCHEMA_VERSION {
            return Err(CeError::invalid_input(
                codes::UNSUPPORTED_VERSION,
                "unsupported audit schema version",
            ));
        }
        Ok(())
    }
}
