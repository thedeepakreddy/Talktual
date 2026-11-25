//! Voice enrollment lifecycle (Phase 8).
//!
//! ```text
//! Created ─▶ AwaitingInput ─▶ Validating ─▶ Processing ─▶ Completed
//!                 ▲               │
//!                 └─ needs more ──┘
//! any non-terminal ─▶ Cancelled | Revoked | Expired | Failed
//! ```
//!
//! `PendingAuthorization` from the directive's list is intentionally absent:
//! authorization is decided when an enrollment is created, so an
//! unauthorized request is refused rather than parked.

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::{EnrollmentId, SessionId, VoiceGrantId, VoiceProfileId};

use super::common::{SubjectRef, codes};
use super::profile::ProfileKind;
use super::representation::RepresentationKind;

/// Enrollment state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentState {
    /// Accepted, not yet open for samples.
    Created,
    /// Waiting for samples.
    AwaitingInput,
    /// Checking sample quality.
    Validating,
    /// Characterizing and extracting representations.
    Processing,
    /// Done; a profile exists.
    Completed,
    /// Failed (see the failure reason).
    Failed,
    /// Cancelled by the host.
    Cancelled,
    /// Its grant or the session consent was revoked.
    Revoked,
    /// It waited for input longer than the enrollment TTL.
    Expired,
}

impl EnrollmentState {
    /// Terminal states.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            EnrollmentState::Completed
                | EnrollmentState::Failed
                | EnrollmentState::Cancelled
                | EnrollmentState::Revoked
                | EnrollmentState::Expired
        )
    }

    /// Whether `self → to` is legal.
    pub fn can_transition(self, to: EnrollmentState) -> bool {
        use EnrollmentState::*;
        if self.is_terminal() {
            return false;
        }
        match to {
            Cancelled | Revoked | Failed => true,
            Expired => self == AwaitingInput,
            AwaitingInput => matches!(self, Created | Validating),
            Validating => self == AwaitingInput,
            Processing => self == Validating,
            Completed => self == Processing,
            Created => false,
        }
    }

    /// Transition or fail with `voice.invalid_transition`.
    pub fn transition(self, to: EnrollmentState) -> Result<EnrollmentState, CeError> {
        if self.can_transition(to) {
            Ok(to)
        } else {
            Err(
                CeError::invalid_input(codes::INVALID_TRANSITION, "illegal enrollment transition")
                    .with_context("from", format!("{self:?}"))
                    .with_context("to", format!("{to:?}")),
            )
        }
    }
}

/// Why an enrollment failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentFailure {
    /// Too little usable speech across samples.
    InsufficientSpeech,
    /// Every sample was unusable.
    UnusableInput,
    /// No adapter supports a requested representation kind.
    UnsupportedRepresentation,
    /// Adapter failure.
    AdapterFailed,
    /// Deadline exceeded.
    DeadlineExceeded,
    /// Profile capacity exhausted.
    CapacityExhausted,
    /// Authorization failed at a later boundary (grant expired, purpose or
    /// session consent changed) (Phase 8.4).
    NotAuthorized,
    /// A representation was malformed, incompatible with the others or did
    /// not match its declared extractor (Phase 8.4).
    InvalidRepresentation,
    /// Scripted representations or synthetic input cannot be enrolled as
    /// real biometric data (Phase 8.4).
    TestDataRefused,
    /// The profile store failed; nothing was committed (Phase 8.4).
    StoreFailed,
}

/// The typed outcome class of an enrollment (Phase 8.4), derived from its
/// state and failure reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentOutcome {
    /// Not finished.
    InProgress,
    /// A profile was committed.
    Completed,
    /// The input or a representation was refused.
    Rejected,
    /// Not enough usable speech.
    InsufficientInput,
    /// Every sample failed the quality gates.
    QualityFailure,
    /// Authorization was withdrawn or failed.
    AuthorizationFailure,
    /// Cancelled.
    Cancelled,
    /// Timed out (deadline or input TTL).
    Timeout,
    /// An internal failure (adapter, store, capacity).
    InternalFailure,
}

impl EnrollmentOutcome {
    /// Classify a state and failure reason.
    pub fn of(state: EnrollmentState, failure: Option<EnrollmentFailure>) -> Self {
        use EnrollmentFailure as F;
        match state {
            EnrollmentState::Completed => Self::Completed,
            EnrollmentState::Cancelled => Self::Cancelled,
            EnrollmentState::Revoked => Self::AuthorizationFailure,
            EnrollmentState::Expired => Self::Timeout,
            EnrollmentState::Failed => match failure {
                Some(F::InsufficientSpeech) => Self::InsufficientInput,
                Some(F::UnusableInput) => Self::QualityFailure,
                Some(F::NotAuthorized) => Self::AuthorizationFailure,
                Some(F::DeadlineExceeded) => Self::Timeout,
                Some(
                    F::UnsupportedRepresentation | F::InvalidRepresentation | F::TestDataRefused,
                ) => Self::Rejected,
                Some(F::AdapterFailed | F::CapacityExhausted | F::StoreFailed) | None => {
                    Self::InternalFailure
                }
            },
            _ => Self::InProgress,
        }
    }
}

/// Requirements an enrollment must meet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnrollmentRequirements {
    /// Least usable speech in total, ms. Default 3000.
    pub min_total_speech_ms: u32,
    /// Least samples. Default 1.
    pub min_samples: u32,
    /// Representation kinds to extract (default: acoustic statistics).
    pub representations: Vec<RepresentationKind>,
}

impl Default for EnrollmentRequirements {
    fn default() -> Self {
        Self {
            min_total_speech_ms: 3_000,
            min_samples: 1,
            representations: vec![RepresentationKind::AcousticStatistics],
        }
    }
}

/// A request to start an enrollment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnrollmentRequest {
    /// Subject.
    pub subject: SubjectRef,
    /// Session (its `voice_profile` consent applies).
    pub session: SessionId,
    /// Grant with the `enroll` scope.
    pub grant: VoiceGrantId,
    /// Profile kind to create (`persistent` is refused).
    pub profile_kind: ProfileKind,
    /// Requirements.
    pub requirements: EnrollmentRequirements,
}

impl EnrollmentRequest {
    /// Bounds and allowed kind.
    pub fn validate(&self, max_samples: u32) -> Result<(), CeError> {
        self.profile_kind.retention()?;
        if let ProfileKind::Temporary { ttl_ms } = self.profile_kind {
            if !(1_000..=super::policy::MAX_GRANT_TTL_MS).contains(&ttl_ms) {
                return Err(CeError::invalid_input(
                    codes::INPUT_INVALID,
                    "temporary profile ttl must be 1 s..=30 days",
                ));
            }
        }
        let r = &self.requirements;
        if r.min_samples == 0
            || r.min_samples > max_samples
            || r.min_total_speech_ms > 300_000
            || r.representations.is_empty()
            || r.representations.len() > 8
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "enrollment requirements are out of range",
            ));
        }
        Ok(())
    }
}

/// Status of an enrollment (operational: no voice data).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentStatus {
    /// Id.
    pub id: EnrollmentId,
    /// Subject.
    pub subject: SubjectRef,
    /// State.
    pub state: EnrollmentState,
    /// Samples accepted.
    pub samples_accepted: u32,
    /// Samples rejected for quality.
    pub samples_rejected: u32,
    /// Usable speech so far, ms.
    pub speech_ms: u32,
    /// Failure reason, when failed.
    pub failure: Option<EnrollmentFailure>,
    /// The profile, when completed.
    pub profile: Option<VoiceProfileId>,
}

impl EnrollmentStatus {
    /// Failure iff failed; profile iff completed.
    pub fn validate(&self) -> Result<(), CeError> {
        let ok = (self.failure.is_some() == (self.state == EnrollmentState::Failed))
            && (self.profile.is_some() == (self.state == EnrollmentState::Completed));
        if !ok {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "enrollment status is inconsistent",
            ));
        }
        Ok(())
    }
}
