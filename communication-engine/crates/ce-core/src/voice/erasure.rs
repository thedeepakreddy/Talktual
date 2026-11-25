//! Voice erasure workflow contracts (Phase 8.4).
//!
//! **Erasure is a workflow, not a profile status label.** An accepted
//! erasure blocks new operations on what it covers, cancels pending work,
//! deletes CE-managed voice data and then checks that none of it can be
//! retrieved or used again.
//!
//! ```text
//! Requested ─▶ Authorized ─▶ DeletionPending ─▶ Deleting ─▶ VerificationPending ─▶ Completed
//!     │             │               │               │                │
//!     └─────────────┴───────────────┴───────────────┴────────────────┴─▶ Incomplete | Failed
//! ```
//!
//! * `Completed`: every covered component confirmed deletion and the
//!   verification found nothing retrievable.
//! * `Incomplete`: some data was deleted but some could not be (or could not
//!   be verified). What remains stays blocked, and a repeated request
//!   retries it.
//! * `Failed`: nothing could be deleted, or authorization failed. What
//!   exists stays blocked if the request was authorized.
//!
//! **Revocation and erasure are distinct.** Revoking a grant withdraws
//! authorization. Erasure deletes data. Revoking the grant a profile is
//! anchored to *starts* an erasure of that profile (cause
//! [`ErasureCause::GrantRevoked`]), as the Phase 8.1 contract
//! (`ProfileStatus::Revoked`: data erased) requires. Each has its own
//! outcome.
//!
//! **What erasure does not claim.** It covers CE-managed in-memory
//! components only. It cannot reach copies the host made, backups, swap or
//! storage-medium remanence, or third parties, and says nothing about them.

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::{SessionId, VoiceErasureId, VoiceGrantId, VoiceProfileId};
use crate::privacy::ErasureReport;

use super::common::{SubjectRef, codes};

/// What an erasure covers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "target")]
pub enum VoiceErasureTarget {
    /// One profile (and its representations and characterization).
    Profile {
        /// Profile.
        profile: VoiceProfileId,
    },
    /// Every profile and pending enrollment of one subject.
    Subject {
        /// Subject.
        subject: SubjectRef,
    },
    /// Every profile, pending enrollment and grant of one session (session
    /// end).
    Session {
        /// Session.
        session: SessionId,
    },
    /// Every profile anchored to one grant, and its pending work (grant
    /// revocation).
    Grant {
        /// Grant.
        grant: VoiceGrantId,
    },
}

/// Why an erasure runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErasureCause {
    /// An authorized delete request.
    Requested,
    /// The grant the data is anchored to was revoked.
    GrantRevoked,
    /// The profile's retention ended.
    RetentionExpired,
    /// The session ended.
    SessionEnded,
}

/// Erasure workflow state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErasureState {
    /// Received.
    Requested,
    /// Authorized (or system-initiated).
    Authorized,
    /// Scope resolved and blocked; deletion not yet started.
    DeletionPending,
    /// Deleting.
    Deleting,
    /// Deleted; checking nothing is retrievable.
    VerificationPending,
    /// Everything deleted and verified.
    Completed,
    /// Partly deleted or not verified; remains blocked.
    Incomplete,
    /// Nothing deleted, or not authorized.
    Failed,
}

impl ErasureState {
    /// Terminal states.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ErasureState::Completed | ErasureState::Incomplete | ErasureState::Failed
        )
    }

    /// Whether `self → to` is legal.
    pub fn can_transition(self, to: ErasureState) -> bool {
        use ErasureState::*;
        if self.is_terminal() {
            return false;
        }
        match to {
            Authorized => self == Requested,
            DeletionPending => self == Authorized,
            Deleting => self == DeletionPending,
            VerificationPending => self == Deleting,
            Completed => self == VerificationPending,
            Incomplete => matches!(self, Deleting | VerificationPending),
            Failed => true,
            Requested => false,
        }
    }

    /// Transition or fail with `voice.invalid_transition`.
    pub fn transition(self, to: ErasureState) -> Result<ErasureState, CeError> {
        if self.can_transition(to) {
            Ok(to)
        } else {
            Err(
                CeError::invalid_input(codes::INVALID_TRANSITION, "illegal erasure transition")
                    .with_context("from", format!("{self:?}"))
                    .with_context("to", format!("{to:?}")),
            )
        }
    }
}

/// Most states a report trace holds (the longest legal path is 6).
pub const MAX_ERASURE_TRACE: usize = 8;

/// Outcome of one erasure (operational: counts and states, no voice data).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceErasureReport {
    /// Id.
    pub id: VoiceErasureId,
    /// Target.
    pub target: VoiceErasureTarget,
    /// Cause.
    pub cause: ErasureCause,
    /// Final state.
    pub state: ErasureState,
    /// States passed through, in order (starts `Requested`, ends `state`).
    pub trace: Vec<ErasureState>,
    /// Profiles deleted by this request.
    pub profiles_erased: u32,
    /// Representations (values) deleted with them.
    pub representations_erased: u32,
    /// Pending enrollments cancelled and discarded.
    pub candidates_erased: u32,
    /// Pending profile updates cancelled.
    pub updates_cancelled: u32,
    /// Grants removed (session erasure only).
    pub grants_removed: u32,
    /// Profiles that were already erased (repeat request).
    pub already_erased: u32,
    /// Items that still exist (blocked) after this request.
    pub remaining: u32,
    /// Whether the verification found nothing retrievable.
    pub verified: bool,
    /// Error code of the failure, if any.
    pub failure: Option<String>,
}

impl VoiceErasureReport {
    /// Consistency: legal trace from `Requested` to `state`; `Completed` iff
    /// verified with nothing remaining; `Incomplete` means something
    /// remains; `Failed` carries a code.
    pub fn validate(&self) -> Result<(), CeError> {
        let trace_ok = self.trace.first() == Some(&ErasureState::Requested)
            && self.trace.last() == Some(&self.state)
            && self.trace.len() <= MAX_ERASURE_TRACE
            && self.trace.windows(2).all(|w| w[0].can_transition(w[1]));
        let state_ok = match self.state {
            ErasureState::Completed => self.verified && self.remaining == 0,
            ErasureState::Incomplete => !self.verified && self.remaining > 0,
            ErasureState::Failed => !self.verified && self.failure.is_some(),
            _ => false,
        };
        if !(trace_ok && state_ok) {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "erasure report is inconsistent",
            ));
        }
        Ok(())
    }

    /// The Phase 1 summary ([`ErasureReport`]).
    pub fn summary(&self) -> ErasureReport {
        ErasureReport {
            items_erased: u64::from(self.profiles_erased)
                + u64::from(self.candidates_erased)
                + u64::from(self.grants_removed),
            verified: self.state == ErasureState::Completed,
        }
    }
}
