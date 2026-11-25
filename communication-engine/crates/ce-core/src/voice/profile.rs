//! Voice profiles and their lifecycle (Phase 8).
//!
//! A profile is a versioned, structured reference to voice characteristics
//! and representations of one subject, created by an authorized enrollment.
//! It is not a recording, transcript, speaker label, device, model or
//! provider.
//!
//! **Storage.** In memory only: `Temporary` (bounded TTL) and `Session`
//! (until the session closes). `Persistent` is a defined kind that is
//! **refused** in Phase 8 (`voice.persistence_not_approved`); no raw audio
//! is ever kept in a profile.
//!
//! **Integrity.** A non-cryptographic FNV-1a fingerprint detects accidental
//! corruption only. It is not tamper-proof and not a security mechanism.

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::{EnrollmentId, RepresentationId, VoiceGrantId, VoiceProfileId};
use crate::privacy::RetentionPolicy;
use crate::time::WallTime;

use super::characteristic::VoiceCharacterization;
use super::common::{FINGERPRINT_ALGORITHM, SubjectRef, codes, fingerprint};
use super::representation::RepresentationSummary;

/// How long a profile lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ProfileKind {
    /// In memory, with a TTL.
    Temporary {
        /// Lifetime, ms.
        ttl_ms: u64,
    },
    /// In memory until the session closes.
    Session,
    /// Persistent storage. **Not approved in Phase 8**: always refused.
    Persistent,
}

impl ProfileKind {
    /// The Phase 1 retention policy this kind corresponds to.
    pub fn retention(self) -> Result<RetentionPolicy, CeError> {
        match self {
            ProfileKind::Temporary { ttl_ms } => Ok(RetentionPolicy::Bounded { max_ms: ttl_ms }),
            ProfileKind::Session => Ok(RetentionPolicy::Session),
            ProfileKind::Persistent => Err(CeError::new(
                crate::error::ErrorCategory::Unauthorized,
                codes::PERSISTENCE_NOT_APPROVED,
                "persistent voice profiles are not approved",
            )),
        }
    }
}

/// Lifecycle status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileStatus {
    /// Usable under an active grant.
    Active,
    /// Its grant expired or was exhausted; a new grant can reactivate it.
    Suspended,
    /// Revoked: data erased, terminal.
    Revoked,
    /// Retention ended: data erased, terminal.
    Expired,
    /// Deleted on request: data erased, terminal.
    Deleted,
}

impl ProfileStatus {
    /// Whether biometric data may still exist.
    pub fn holds_data(self) -> bool {
        matches!(self, ProfileStatus::Active | ProfileStatus::Suspended)
    }

    /// Terminal statuses cannot change.
    pub fn is_terminal(self) -> bool {
        !self.holds_data()
    }

    /// Whether `self → to` is a legal transition.
    pub fn can_transition(self, to: ProfileStatus) -> bool {
        use ProfileStatus::*;
        matches!(
            (self, to),
            (Active, Suspended | Revoked | Expired | Deleted)
                | (Suspended, Active | Revoked | Expired | Deleted)
        )
    }

    /// Transition or fail with `voice.invalid_transition`.
    pub fn transition(self, to: ProfileStatus) -> Result<ProfileStatus, CeError> {
        if self.can_transition(to) {
            Ok(to)
        } else {
            Err(CeError::invalid_input(
                codes::INVALID_TRANSITION,
                "illegal profile status transition",
            )
            .with_context("from", format!("{self:?}"))
            .with_context("to", format!("{to:?}")))
        }
    }
}

/// How the profile was created.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileProvenance {
    /// Enrollment that created it.
    pub enrollment: EnrollmentId,
    /// Grant under which it was created.
    pub grant: VoiceGrantId,
    /// Samples used.
    pub samples: u32,
    /// Speech used, ms.
    pub speech_ms: u32,
}

/// Integrity record (non-cryptographic).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileIntegrity {
    /// Always [`FINGERPRINT_ALGORITHM`].
    pub algorithm: String,
    /// Always false: this is not a cryptographic integrity mechanism.
    pub cryptographic: bool,
    /// Fingerprint of the profile content (excluding this record).
    pub fingerprint: String,
}

/// A voice profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfile {
    /// Id.
    pub id: VoiceProfileId,
    /// Schema version.
    pub schema_version: u32,
    /// Profile version (increments on every change).
    pub version: u32,
    /// Subject.
    pub subject: SubjectRef,
    /// Kind (storage lifetime).
    pub kind: ProfileKind,
    /// Status.
    pub status: ProfileStatus,
    /// Created at.
    pub created_at: WallTime,
    /// Expires at (temporary profiles).
    pub expires_at: Option<WallTime>,
    /// Representations (summaries only; values are held separately).
    pub representations: Vec<RepresentationSummary>,
    /// Characterization from enrollment.
    pub characterization: Option<VoiceCharacterization>,
    /// Creation provenance.
    pub provenance: ProfileProvenance,
    /// Integrity record.
    pub integrity: ProfileIntegrity,
}

impl VoiceProfile {
    /// Fingerprint of everything except the integrity record.
    pub fn content_fingerprint(&self) -> String {
        fingerprint(&format!(
            "profile.v1|{:?}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            self.id,
            self.schema_version,
            self.version,
            self.subject,
            self.kind,
            self.status,
            self.created_at,
            self.expires_at,
            self.representations,
            self.characterization,
            self.provenance
        ))
    }

    /// Recompute the integrity record after a change.
    pub fn seal(&mut self) {
        self.integrity = ProfileIntegrity {
            algorithm: FINGERPRINT_ALGORITHM.into(),
            cryptographic: false,
            fingerprint: self.content_fingerprint(),
        };
    }

    /// Representation ids of this profile.
    pub fn representation_ids(&self) -> Vec<RepresentationId> {
        self.representations.iter().map(|r| r.id).collect()
    }

    /// Version, kind allowed, bounds, terminal profiles hold no data,
    /// integrity matches.
    pub fn validate(&self, max_representations: u32) -> Result<(), CeError> {
        if self.schema_version != super::VOICE_SCHEMA_VERSION {
            return Err(CeError::invalid_input(
                codes::UNSUPPORTED_VERSION,
                "unsupported voice schema version",
            ));
        }
        self.kind.retention()?;
        if self.representations.len() > max_representations as usize {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "too many representations",
            ));
        }
        if self.status.is_terminal()
            && (!self.representations.is_empty() || self.characterization.is_some())
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "a terminal profile holds no voice data",
            ));
        }
        if let Some(c) = &self.characterization {
            c.validate()?;
        }
        if self.integrity.algorithm != FINGERPRINT_ALGORITHM
            || self.integrity.cryptographic
            || self.integrity.fingerprint != self.content_fingerprint()
        {
            return Err(CeError::invalid_input(
                codes::INTEGRITY_MISMATCH,
                "profile integrity check failed",
            ));
        }
        Ok(())
    }

    /// Erase voice data and move to a terminal status.
    pub fn erase(&mut self, to: ProfileStatus) -> Result<(), CeError> {
        if !to.is_terminal() {
            return Err(CeError::invalid_input(
                codes::INVALID_TRANSITION,
                "erasure ends in a terminal status",
            ));
        }
        self.status = self.status.transition(to)?;
        self.representations.clear();
        self.characterization = None;
        self.version += 1;
        self.seal();
        Ok(())
    }
}
