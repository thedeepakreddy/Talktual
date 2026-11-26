//! Default-deny policy evaluation for lifecycle operations (Phase 8.4).
//!
//! [`evaluate`] is a pure function of its inputs: the presented context,
//! the scope, the grant record (or the failure to read it), the session's
//! `voice_profile` consent (or the failure to read it), the profile status
//! and CE's own time. It allows only what it explicitly can allow.
//! * A scope this service does not serve is `restricted`.
//! * An unreadable input is `policy_unavailable`; the policy fails closed.
//! * A malformed grant is `invalid_grant`.
//!
//! **Evaluation order** (the first failing check decides):
//! 1. the scope is served;
//! 2. consent and grant inputs are readable;
//! 3. the grant exists;
//! 4. the grant is well formed;
//! 5. the subject, session and purpose match;
//! 6. the grant is not revoked (revocation wins over expiry), expired or,
//!    when uses are counted, exhausted;
//! 7. the scope is granted;
//! 8. session consent is granted;
//! 9. the profile status permits the operation.
//!
//! **Host responsibility.** CE cannot establish who stands behind a subject
//! reference, or that consent was given lawfully. The host authenticates
//! people, runs the consent experience and attests consent when it issues
//! a grant. CE enforces grants and consent at every operation and commit
//! boundary, and audits every decision.

use ce_core::CeError;
use ce_core::ids::SessionId;
use ce_core::privacy::ConsentState;
use ce_core::time::WallTime;
use ce_core::voice::{
    DenyReason, GrantStatus, PolicyDecision, ProfileStatus, RequestContext, VoiceGrant, VoiceScope,
};

/// Source of the session's `voice_profile` consent (Phase 1 contract),
/// supplied by the host or runtime.
///
/// It is called while the lifecycle holds its commit lock, so it must not
/// call back into the lifecycle. An error means "unknown", and the policy
/// then denies (`policy_unavailable`).
pub trait ConsentSource: Send + Sync {
    /// The session's `ConsentPurpose::VoiceProfile` state.
    fn voice_profile_consent(&self, session: SessionId) -> Result<ConsentState, CeError>;
}

/// Scopes the lifecycle serves. Every other scope is denied as
/// `restricted` (consistency, creation and adaptation are later phases;
/// analysis and characterization are not lifecycle operations).
///
/// `compare` was added in Phase 8.7: an intentional change to the 8.4
/// policy. It is **never sufficient alone**. The comparison operation also
/// requires `extract_representation`, because comparing against arbitrary
/// caller-held representations can reconstruct the stored vector:
/// comparison is extraction-equivalent in information exposure.
pub const SERVED_SCOPES: [VoiceScope; 6] = [
    VoiceScope::Enroll,
    VoiceScope::ReadProfile,
    VoiceScope::ExtractRepresentation,
    VoiceScope::ModifyProfile,
    VoiceScope::Delete,
    VoiceScope::Compare,
];

/// What the profile must be for the operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileRequirement {
    /// No profile involved.
    None,
    /// The profile holds data (active or suspended).
    HoldsData(ProfileStatus),
    /// The profile is active.
    Active(ProfileStatus),
    /// The profile is suspended (reactivation).
    Suspended(ProfileStatus),
}

/// Inputs of one evaluation.
#[derive(Debug)]
pub struct PolicyInput<'a> {
    /// Presented context.
    pub ctx: &'a RequestContext,
    /// Scope required.
    pub scope: VoiceScope,
    /// Grant lookup: `Err` when the store failed.
    pub grant: Result<Option<&'a VoiceGrant>, ()>,
    /// Consent lookup: `Err` when the source failed.
    pub consent: Result<ConsentState, ()>,
    /// Profile requirement.
    pub profile: ProfileRequirement,
    /// Whether exhaustion counts (admission) or not (continuation and
    /// commit rechecks of an already admitted operation).
    pub count_uses: bool,
    /// CE's time.
    pub now: WallTime,
}

/// Evaluate (default deny).
pub fn evaluate(input: &PolicyInput<'_>) -> PolicyDecision {
    let deny = |reason| PolicyDecision::Deny { reason };
    if !SERVED_SCOPES.contains(&input.scope) {
        return deny(DenyReason::Restricted);
    }
    let (Ok(grant), Ok(consent)) = (&input.grant, &input.consent) else {
        return deny(DenyReason::PolicyUnavailable);
    };
    let Some(grant) = grant else {
        return deny(DenyReason::UnknownGrant);
    };
    if grant.id != input.ctx.grant || grant.validate().is_err() {
        return deny(DenyReason::InvalidGrant);
    }
    if grant.subject != input.ctx.subject {
        return deny(DenyReason::SubjectMismatch);
    }
    if grant.session != input.ctx.session {
        return deny(DenyReason::SessionMismatch);
    }
    if grant.purpose != input.ctx.purpose {
        return deny(DenyReason::PurposeMismatch);
    }
    match grant.status_at(input.now) {
        GrantStatus::Revoked => return deny(DenyReason::GrantRevoked),
        GrantStatus::Expired => return deny(DenyReason::GrantExpired),
        GrantStatus::Exhausted if input.count_uses => return deny(DenyReason::GrantExhausted),
        GrantStatus::Exhausted | GrantStatus::Active => {}
    }
    if !grant.scopes.contains(&input.scope) {
        return deny(DenyReason::ScopeNotGranted);
    }
    if !consent.is_granted() {
        return deny(DenyReason::SessionConsentMissing);
    }
    let profile_ok = match input.profile {
        ProfileRequirement::None => true,
        ProfileRequirement::HoldsData(s) => s.holds_data(),
        ProfileRequirement::Active(s) => s == ProfileStatus::Active,
        ProfileRequirement::Suspended(s) => s == ProfileStatus::Suspended,
    };
    if !profile_ok {
        return deny(DenyReason::ProfileNotActive);
    }
    PolicyDecision::Allow { grant: grant.id }
}
