//! Operation-scoped voice grants and policy decisions (Phase 8).
//!
//! **Two layers, both required for every voice operation.**
//! 1. The session's existing [`ConsentPurpose::VoiceProfile`] consent is
//!    `Granted` (Phase 1 contract, unchanged).
//! 2. A [`VoiceGrant`] for the subject names the **operation scopes**, an
//!    expiry and optionally a use limit.
//!
//! Scopes are independent:
//! * consent to analyze is not consent to enroll;
//! * consent to enroll is not consent to create;
//! * a creation grant expires like any other.
//!
//! **Attestation boundary.** CE cannot verify who consented. The host
//! attests it when issuing a grant (`granted_by` is an opaque reference).
//! CE enforces the grant on every operation and records every decision.
//! Possession of audio is never authorization.
//!
//! [`ConsentPurpose::VoiceProfile`]: crate::privacy::ConsentPurpose::VoiceProfile

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::{SessionId, VoiceGrantId};
use crate::time::WallTime;

use super::common::{SubjectRef, codes};

/// One operation a grant can authorize.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceScope {
    /// Run voice analysis on supplied audio.
    Analyze,
    /// Produce characteristics.
    Characterize,
    /// Extract representations and receive their values.
    ExtractRepresentation,
    /// Enroll (create a profile).
    Enroll,
    /// Read a profile (metadata; values need `ExtractRepresentation`).
    ReadProfile,
    /// Compare named items.
    Compare,
    /// Check consistency against a reference profile.
    VerifyConsistency,
    /// Create a voice configuration from a profile.
    Create,
    /// Adapt (contracts only in Phase 8).
    Adapt,
    /// Modify profile metadata.
    ModifyProfile,
    /// Revoke profiles.
    Revoke,
    /// Delete profiles.
    Delete,
}

impl VoiceScope {
    /// Every scope.
    pub const ALL: [VoiceScope; 12] = [
        VoiceScope::Analyze,
        VoiceScope::Characterize,
        VoiceScope::ExtractRepresentation,
        VoiceScope::Enroll,
        VoiceScope::ReadProfile,
        VoiceScope::Compare,
        VoiceScope::VerifyConsistency,
        VoiceScope::Create,
        VoiceScope::Adapt,
        VoiceScope::ModifyProfile,
        VoiceScope::Revoke,
        VoiceScope::Delete,
    ];
}

/// A request to issue a grant (the host attests the consent behind it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GrantRequest {
    /// Subject.
    pub subject: SubjectRef,
    /// Session whose `voice_profile` consent is also required.
    pub session: SessionId,
    /// Scopes (1..=12, unique).
    pub scopes: BTreeSet<VoiceScope>,
    /// Opaque reference to whoever gave consent (1..=128 chars of
    /// `[A-Za-z0-9._:-]`; never a raw personal identifier).
    pub granted_by: SubjectRef,
    /// Lifetime, ms (1000..=30 days). There is no indefinite grant.
    pub ttl_ms: u64,
    /// Optional use limit (1..=1_000_000).
    pub max_uses: Option<u32>,
}

/// Longest grant lifetime: 30 days.
pub const MAX_GRANT_TTL_MS: u64 = 30 * 24 * 3_600_000;

impl GrantRequest {
    /// Bounds.
    pub fn validate(&self) -> Result<(), CeError> {
        if self.scopes.is_empty()
            || !(1_000..=MAX_GRANT_TTL_MS).contains(&self.ttl_ms)
            || self.max_uses.is_some_and(|m| !(1..=1_000_000).contains(&m))
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "a grant needs scopes, a ttl of 1 s..=30 days and a use limit of 1..=1000000 if set",
            ));
        }
        Ok(())
    }
}

/// State of a grant at a given time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantStatus {
    /// Usable.
    Active,
    /// Past its expiry.
    Expired,
    /// Its use limit is reached.
    Exhausted,
    /// Revoked (terminal).
    Revoked,
}

/// An issued grant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceGrant {
    /// Id.
    pub id: VoiceGrantId,
    /// Subject.
    pub subject: SubjectRef,
    /// Session.
    pub session: SessionId,
    /// Scopes.
    pub scopes: BTreeSet<VoiceScope>,
    /// Attesting party (opaque).
    pub granted_by: SubjectRef,
    /// Issued at.
    pub granted_at: WallTime,
    /// Expires at.
    pub expires_at: WallTime,
    /// Use limit.
    pub max_uses: Option<u32>,
    /// Uses so far.
    pub uses: u32,
    /// Revoked at (terminal).
    pub revoked_at: Option<WallTime>,
}

impl VoiceGrant {
    /// Status at `now`. Revocation wins over expiry and exhaustion.
    pub fn status_at(&self, now: WallTime) -> GrantStatus {
        if self.revoked_at.is_some() {
            GrantStatus::Revoked
        } else if now.unix_nanos() >= self.expires_at.unix_nanos() {
            GrantStatus::Expired
        } else if self.max_uses.is_some_and(|m| self.uses >= m) {
            GrantStatus::Exhausted
        } else {
            GrantStatus::Active
        }
    }
}

/// Why an operation was denied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    /// No such grant.
    UnknownGrant,
    /// The grant does not include the scope.
    ScopeNotGranted,
    /// The grant names another subject.
    SubjectMismatch,
    /// The grant belongs to another session.
    SessionMismatch,
    /// The grant expired.
    GrantExpired,
    /// The grant's uses are exhausted.
    GrantExhausted,
    /// The grant was revoked.
    GrantRevoked,
    /// The session's `voice_profile` consent is not granted.
    SessionConsentMissing,
    /// The profile is not active (suspended, revoked, expired, deleted).
    ProfileNotActive,
    /// The adapter's locality is not permitted.
    LocalityNotPermitted,
    /// The operation is restricted in Phase 8 (persistence, real creation,
    /// identity verification, live identification).
    Restricted,
}

/// A policy decision (audited as an operational event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "decision")]
pub enum PolicyDecision {
    /// Allowed under this grant.
    Allow {
        /// Grant.
        grant: VoiceGrantId,
    },
    /// Denied.
    Deny {
        /// Why.
        reason: DenyReason,
    },
}

impl PolicyDecision {
    /// Whether allowed.
    pub fn allowed(&self) -> bool {
        matches!(self, PolicyDecision::Allow { .. })
    }

    /// The error a denial maps to (`voice.not_authorized`, reason in context).
    pub fn into_result(self) -> Result<VoiceGrantId, CeError> {
        match self {
            PolicyDecision::Allow { grant } => Ok(grant),
            PolicyDecision::Deny { reason } => Err(CeError::new(
                crate::error::ErrorCategory::Unauthorized,
                codes::NOT_AUTHORIZED,
                "the voice operation is not authorized",
            )
            .with_context("reason", format!("{reason:?}"))),
        }
    }
}
