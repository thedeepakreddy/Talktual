//! Voice jobs, events and status (Phase 8).
//!
//! **Every voice event is `Operational`.** Events carry ids, scopes,
//! decisions, states, counts and fingerprints. They never carry audio,
//! characteristic values, representation values or profile contents. Those
//! are returned only to an authorized caller, never broadcast.

use serde::{Deserialize, Serialize};

use crate::ids::{
    EnrollmentId, RepresentationId, VoiceAnalysisId, VoiceGrantId, VoiceJobId, VoiceProfileId,
};
use crate::privacy::DataClass;
use crate::speech::Percentiles;

use crate::ids::VoiceErasureId;

use super::capability::VoiceOperation;
use super::common::codes;
use super::enrollment::{EnrollmentFailure, EnrollmentState};
use super::erasure::{ErasureCause, ErasureState};
use super::policy::{DenyReason, VoiceScope};
use super::profile::ProfileStatus;
use super::representation::RepresentationKind;

/// State of a voice job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Waiting for a worker.
    Queued,
    /// Running.
    Running,
    /// Succeeded.
    Succeeded,
    /// Failed (adapter error, invalid output).
    Failed,
    /// Cancelled (host, revocation, shutdown).
    Cancelled,
    /// Deadline expired; result discarded.
    TimedOut,
    /// Worker stalled and was abandoned.
    Abandoned,
}

impl JobState {
    /// Terminal states.
    pub fn is_terminal(self) -> bool {
        !matches!(self, JobState::Queued | JobState::Running)
    }

    /// Whether `self → to` is legal.
    pub fn can_transition(self, to: JobState) -> bool {
        use JobState::*;
        match self {
            Queued => matches!(to, Running | Cancelled),
            Running => matches!(to, Succeeded | Failed | Cancelled | TimedOut | Abandoned),
            _ => false,
        }
    }

    /// Transition or fail with `voice.invalid_transition`.
    pub fn transition(self, to: JobState) -> Result<JobState, crate::error::CeError> {
        if self.can_transition(to) {
            Ok(to)
        } else {
            Err(crate::error::CeError::invalid_input(
                codes::INVALID_TRANSITION,
                "illegal job transition",
            ))
        }
    }
}

/// Why a job was cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelReason {
    /// The host cancelled it.
    Requested,
    /// Its grant or the session consent was revoked.
    Revoked,
    /// The engine is shutting down or the session closed.
    Shutdown,
}

/// Voice events (`Operational`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "voice_event")]
#[non_exhaustive]
pub enum VoiceEvent {
    /// A policy decision (audit trail).
    Decision {
        /// Operation.
        operation: VoiceOperation,
        /// Scope evaluated.
        scope: VoiceScope,
        /// Grant, if one was named.
        grant: Option<VoiceGrantId>,
        /// Denial reason (`None`: allowed).
        denied: Option<DenyReason>,
    },
    /// A grant was issued.
    GrantIssued {
        /// Grant.
        grant: VoiceGrantId,
        /// Scopes.
        scopes: Vec<VoiceScope>,
    },
    /// A grant was revoked.
    GrantRevoked {
        /// Grant.
        grant: VoiceGrantId,
        /// Jobs cancelled as a consequence.
        jobs_cancelled: u32,
        /// Profiles revoked as a consequence.
        profiles_revoked: u32,
    },
    /// A job changed state.
    Job {
        /// Job.
        job: VoiceJobId,
        /// Operation.
        operation: VoiceOperation,
        /// New state.
        state: JobState,
        /// Error code when failed.
        error: Option<String>,
    },
    /// An analysis completed (no values).
    AnalysisCompleted {
        /// Analysis.
        analysis: VoiceAnalysisId,
        /// Characteristics computed.
        characteristics: u32,
        /// Partial.
        partial: bool,
    },
    /// A representation was extracted (no values).
    RepresentationExtracted {
        /// Id.
        id: RepresentationId,
        /// Kind.
        kind: RepresentationKind,
        /// Dimensions.
        dims: u32,
    },
    /// An enrollment changed state.
    Enrollment {
        /// Enrollment.
        enrollment: EnrollmentId,
        /// New state.
        state: EnrollmentState,
        /// Failure reason.
        failure: Option<EnrollmentFailure>,
    },
    /// A profile changed status.
    Profile {
        /// Profile.
        profile: VoiceProfileId,
        /// New status.
        status: ProfileStatus,
        /// Profile version.
        version: u32,
    },
    /// Voice data was erased.
    Erased {
        /// Items erased.
        items: u64,
        /// Whether nothing remains (verified by the store).
        verified: bool,
    },
    /// A bounded resource refused work.
    CapacityRefused {
        /// Which limit (operational name).
        limit: String,
    },
    /// A lifecycle policy decision (Phase 8.4): scope, grant and profile
    /// ids, and the denial reason (`None`: allowed).
    Authorization {
        /// Scope evaluated.
        scope: VoiceScope,
        /// Grant presented.
        grant: VoiceGrantId,
        /// Profile concerned.
        profile: Option<VoiceProfileId>,
        /// Denial reason.
        denied: Option<DenyReason>,
    },
    /// A profile was read (Phase 8.4).
    ProfileRead {
        /// Profile.
        profile: VoiceProfileId,
        /// Whether representation values were returned (the values
        /// themselves never appear in events).
        with_values: bool,
    },
    /// A profile update was refused or failed (Phase 8.4).
    ProfileUpdateRefused {
        /// Profile.
        profile: VoiceProfileId,
        /// Error code.
        code: String,
    },
    /// A profile was compared with a caller-held representation (Phase
    /// 8.7). Deliberately minimal: no score, outcome, refusal reason,
    /// representation metadata or value.
    ProfileCompared {
        /// Profile.
        profile: VoiceProfileId,
    },
    /// An erasure changed state (Phase 8.4).
    Erasure {
        /// Erasure.
        erasure: VoiceErasureId,
        /// Cause.
        cause: ErasureCause,
        /// New state.
        state: ErasureState,
    },
}

impl VoiceEvent {
    /// Always operational.
    pub fn data_class(&self) -> DataClass {
        DataClass::Operational
    }

    /// Stable kind name.
    pub fn kind(&self) -> &'static str {
        match self {
            VoiceEvent::Decision { .. } => "decision",
            VoiceEvent::GrantIssued { .. } => "grant_issued",
            VoiceEvent::GrantRevoked { .. } => "grant_revoked",
            VoiceEvent::Job { .. } => "job",
            VoiceEvent::AnalysisCompleted { .. } => "analysis_completed",
            VoiceEvent::RepresentationExtracted { .. } => "representation_extracted",
            VoiceEvent::Enrollment { .. } => "enrollment",
            VoiceEvent::Profile { .. } => "profile",
            VoiceEvent::Erased { .. } => "erased",
            VoiceEvent::CapacityRefused { .. } => "capacity_refused",
            VoiceEvent::Authorization { .. } => "authorization",
            VoiceEvent::ProfileRead { .. } => "profile_read",
            VoiceEvent::ProfileUpdateRefused { .. } => "profile_update_refused",
            VoiceEvent::Erasure { .. } => "erasure",
            VoiceEvent::ProfileCompared { .. } => "profile_compared",
        }
    }
}

/// Counters of the voice service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct VoiceCounters {
    /// Jobs submitted.
    pub jobs_submitted: u64,
    /// Jobs succeeded.
    pub jobs_succeeded: u64,
    /// Jobs failed.
    pub jobs_failed: u64,
    /// Jobs cancelled.
    pub jobs_cancelled: u64,
    /// Jobs timed out.
    pub jobs_timed_out: u64,
    /// Jobs abandoned.
    pub jobs_abandoned: u64,
    /// Requests refused for capacity.
    pub capacity_refused: u64,
    /// Policy denials.
    pub denials: u64,
    /// Grants issued.
    pub grants_issued: u64,
    /// Grants revoked.
    pub grants_revoked: u64,
    /// Profiles created.
    pub profiles_created: u64,
    /// Profiles erased (revoked, expired, deleted).
    pub profiles_erased: u64,
    /// Adapter outputs rejected for violating the contract.
    pub invalid_outputs: u64,
    /// Job run time, ms.
    pub job_ms: Percentiles,
    /// Job queue wait, ms.
    pub queue_ms: Percentiles,
}

/// Status of the voice service (operational).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceStatus {
    /// Registered adapter ids.
    pub adapters: Vec<String>,
    /// Settings fingerprint.
    pub config_fingerprint: String,
    /// Jobs queued.
    pub queued: u32,
    /// Jobs running.
    pub running: u32,
    /// Grants held.
    pub grants: u32,
    /// Profiles holding data.
    pub profiles: u32,
    /// Enrollments open.
    pub enrollments: u32,
    /// Results held.
    pub results: u32,
    /// Counters.
    pub counters: VoiceCounters,
}
