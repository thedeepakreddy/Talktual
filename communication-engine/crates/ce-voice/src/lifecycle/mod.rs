//! Voice lifecycle (Phase 8.4): default-deny policy, grants, explicit
//! enrollment, managed profiles, versioned updates, CE-managed erasure and
//! privacy-safe audit.
//!
//! ```text
//!            host (authenticates people, runs consent UX, attests consent)
//!              │ issue / revoke grants · end sessions · sweep
//!              ▼
//!  ┌──────────────────────── VoiceLifecycle ─────────────────────────┐
//!  │ policy::evaluate (default deny) ◀─ ConsentSource (host)          │
//!  │ commit lock ─┬─ GrantStore    (bounded, in memory)               │
//!  │              ├─ ProfileStore  (bounded, in memory, CAS versions) │
//!  │              ├─ enrollment candidates (isolated, bounded)        │
//!  │              ├─ pending updates · blocked ids · tombstones       │
//!  │              └─ AuditLog      (bounded ring, operational only)   │
//!  │ analysis lock ── AnalysisPipeline (Phase 8.2/8.3, outside commit │
//!  │                  lock; cancellable)                              │
//!  └──────────────────────────────────────────────────────────────────┘
//! ```
//!
//! **Consent withdrawal erases** (plan §11; 8.9 audit A-1, owner decision
//! B). When the session's `voice_profile` consent reads `Revoked`:
//! * access is denied at once;
//! * the session's live grants are revoked, and what they anchor erased,
//!   at the next critical section ([`VoiceLifecycle::sweep`] polls for
//!   withdrawals no operation has seen).
//!
//! **Concurrency model.** Every state change happens under one commit
//! lock, and each operation re-validates authorization, profile state and
//! version inside it before writing. Slow work (DSP analysis) runs outside
//! the commit lock, and its result is committed only after that recheck.
//! So a revocation, erasure or competing update that lands while the
//! analysis runs is always seen at commit. There is no window in which an
//! unauthorized commit, a lost update or a resurrection can slip through.
//! Analyses are serialized by a separate lock. Bounded parallelism was
//! planned for the runtime job service (D5, deferred, no slot yet).
//!
//! **Caller paths.** Operations on voice data take a [`RequestContext`]
//! and are authorized by [`policy::evaluate`]. Host-only calls never return
//! voice data:
//! * `issue_grant` records a host attestation, and requires session
//!   consent;
//! * `revoke_grant`, `end_session` and `sweep` only withdraw authority or
//!   delete data.
//!
//! **Scopes used.**
//!
//! | Operation | Scopes |
//! |---|---|
//! | enroll | `enroll` |
//! | read profile metadata, list a subject's profiles | `read_profile` |
//! | read representation values | `read_profile` + `extract_representation` |
//! | suspend, reactivate | `modify_profile` |
//! | update (new biometric data) | `enroll` + `modify_profile` |
//! | delete, erase a subject | `delete` |
//! | compare a caller-held representation with a profile (8.7) | `compare` + `extract_representation` |
//!
//! Every other scope is denied here (`restricted`).
//!
//! **Comparison is extraction-equivalent (Phase 8.7).** A precise score
//! against an arbitrary caller-held representation reveals one linear
//! projection of the stored vector, so 32 crafted probes reconstruct a
//! `ce.voice.stats` vector. `compare` is therefore never sufficient alone
//! and is not a least-privilege capability. No budget, rate limit or
//! rounding is applied (deliberately deferred), and the bounded audit ring
//! does not prevent probing campaigns. In a host's hands, comparison can
//! serve as a 1:1 verification primitive. CE itself returns only an
//! uncalibrated measurement and makes no identity decision.
//!
//! **Not here.** Identification, search, verification, matching, voice
//! creation, persistence, runtime wiring and the job service.

pub mod audit;
pub mod policy;
pub mod store;

mod enroll;
mod erasure;
mod profiles;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use ce_core::CeError;
use ce_core::ids::{
    CorrelationId, EnrollmentId, IdGenerator, SessionId, VoiceGrantId, VoiceProfileId,
};
use ce_core::privacy::ConsentState;
use ce_core::time::{Clock, WallTime};
use ce_core::voice::common::codes;
use ce_core::voice::{
    AuditSubsystem, DenyReason, ErasureCause, GRANT_SCHEMA_VERSION, GrantRequest, GrantStatus,
    PolicyDecision, RequestContext, SubjectRef, VoiceAuditRecord, VoiceErasureReport,
    VoiceErasureTarget, VoiceEvent, VoiceGrant, VoiceScope, VoiceSettings,
};

use crate::pipeline::AnalysisPipeline;
use crate::similarity::Comparator;

use self::audit::AuditLog;
use self::enroll::{Candidate, Finished};
use self::policy::{ConsentSource, PolicyInput, ProfileRequirement, evaluate};
use self::store::{GrantStore, InMemoryGrantStore, InMemoryProfileStore, ProfileStore};

pub use self::profiles::ProfileListing;

/// Lifecycle bounds beyond `VoiceSettings::resources`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifecycleLimits {
    /// Audit records kept (16..=65 536). Default 1024.
    pub audit_capacity: usize,
    /// Erased-profile tombstones kept for idempotent repeat erasure
    /// (1..=65 536). Default 256. Tombstones hold an id, the subject
    /// reference and a terminal status: no voice data.
    pub max_tombstones: usize,
    /// Finished enrollment statuses kept for status queries (1..=4096).
    /// Default 64.
    pub max_finished_enrollments: usize,
    /// Profile updates in flight (1..=256). Default 8.
    pub max_pending_updates: usize,
    /// Profiles per subject (1..=64). Default 4.
    pub max_profiles_per_subject: u32,
    /// Largest enumeration page (1..=256). Default 64.
    pub max_list: u32,
    /// Extra attempts per failed store deletion (0..=5). Default 2.
    pub store_retries: u32,
}

impl Default for LifecycleLimits {
    fn default() -> Self {
        Self {
            audit_capacity: 1_024,
            max_tombstones: 256,
            max_finished_enrollments: 64,
            max_pending_updates: 8,
            max_profiles_per_subject: 4,
            max_list: 64,
            store_retries: 2,
        }
    }
}

impl LifecycleLimits {
    /// Validate ranges (`config.voice_invalid`).
    pub fn validate(&self) -> Result<(), CeError> {
        let ok = (16..=65_536).contains(&self.audit_capacity)
            && (1..=65_536).contains(&self.max_tombstones)
            && (1..=4_096).contains(&self.max_finished_enrollments)
            && (1..=256).contains(&self.max_pending_updates)
            && (1..=64).contains(&self.max_profiles_per_subject)
            && (1..=256).contains(&self.max_list)
            && self.store_retries <= 5;
        if !ok {
            return Err(CeError::invalid_config(
                codes::CONFIG_INVALID,
                "voice lifecycle limits are out of range",
            ));
        }
        Ok(())
    }
}

/// What a grant revocation did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRevocation {
    /// Whether the grant was already revoked (the call is idempotent).
    pub already_revoked: bool,
    /// The erasure of everything anchored to the grant (cancelled
    /// enrollments and updates, erased profiles).
    pub erasure: VoiceErasureReport,
}

/// What a sweep did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Profiles erased because their retention ended.
    pub profiles_expired: u32,
    /// Profiles suspended because their anchor grant expired or ran out.
    pub profiles_suspended: u32,
    /// Enrollments expired while awaiting input.
    pub enrollments_expired: u32,
    /// Inactive grants removed (none anchoring a profile).
    pub grants_removed: u32,
    /// Erasures that did not complete.
    pub erasures_incomplete: u32,
}

/// Operational status (counts only).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LifecycleStatus {
    /// Grants held.
    pub grants: u32,
    /// Profiles held (including blocked ones).
    pub profiles: u32,
    /// Profiles blocked after an incomplete erasure or integrity failure.
    pub blocked: u32,
    /// Enrollments open.
    pub enrollments: u32,
    /// Updates in flight.
    pub pending_updates: u32,
    /// Tombstones held.
    pub tombstones: u32,
    /// Audit records held.
    pub audit_records: u32,
    /// Audit records dropped (ring full).
    pub audit_dropped: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Tombstone {
    pub(crate) id: VoiceProfileId,
    pub(crate) subject: SubjectRef,
}

pub(crate) struct PendingUpdate {
    pub(crate) profile: VoiceProfileId,
    pub(crate) grant: VoiceGrantId,
    pub(crate) subject: SubjectRef,
    pub(crate) session: SessionId,
    pub(crate) token: crate::clip::CancelToken,
}

pub(crate) struct State {
    pub(crate) grants: Box<dyn GrantStore>,
    pub(crate) profiles: Box<dyn ProfileStore>,
    pub(crate) enrollments: BTreeMap<EnrollmentId, Candidate>,
    pub(crate) finished: VecDeque<Finished>,
    pub(crate) pending: BTreeMap<u64, PendingUpdate>,
    pub(crate) next_ticket: u64,
    pub(crate) blocked: BTreeSet<VoiceProfileId>,
    pub(crate) tombstones: VecDeque<Tombstone>,
    pub(crate) audit: AuditLog,
    /// Sessions whose `voice_profile` consent was seen withdrawn and whose
    /// grants are not yet revoked (plan §11, audit A-1). Bounded by the
    /// grant store: a session is recorded only while it holds a live grant.
    pub(crate) withdrawn: BTreeSet<SessionId>,
}

/// The voice lifecycle service.
pub struct VoiceLifecycle {
    settings: VoiceSettings,
    limits: LifecycleLimits,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdGenerator>,
    consent: Arc<dyn ConsentSource>,
    /// Representation kinds the pipeline produces (cached so admission
    /// never waits behind a running analysis).
    kinds: Vec<ce_core::voice::RepresentationKind>,
    pipeline: Mutex<AnalysisPipeline>,
    /// Comparator for `compare_with_profile` (injected, Phase 8.7).
    comparator: Arc<dyn Comparator>,
    state: Mutex<State>,
}

impl std::fmt::Debug for VoiceLifecycle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceLifecycle")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// Dependencies of a lifecycle.
#[derive(Debug)]
pub struct LifecycleDeps {
    /// Time source.
    pub clock: Arc<dyn Clock>,
    /// Id source.
    pub ids: Arc<dyn IdGenerator>,
    /// Session consent source (host).
    pub consent: Arc<dyn ConsentSource>,
    /// Grant store.
    pub grants: Box<dyn GrantStore>,
    /// Profile store.
    pub profiles: Box<dyn ProfileStore>,
    /// Comparator used by `compare_with_profile` (Phase 8.7).
    pub comparator: Arc<dyn Comparator>,
}

impl std::fmt::Debug for dyn GrantStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GrantStore({} records)", self.len())
    }
}

impl std::fmt::Debug for dyn ProfileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProfileStore({} records)", self.len())
    }
}

impl std::fmt::Debug for dyn ConsentSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConsentSource")
    }
}

impl LifecycleDeps {
    /// In-memory reference stores sized from `settings`, with the given
    /// comparator.
    pub fn in_memory(
        settings: &VoiceSettings,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdGenerator>,
        consent: Arc<dyn ConsentSource>,
        comparator: Arc<dyn Comparator>,
    ) -> Self {
        Self {
            clock,
            ids,
            consent,
            comparator,
            grants: Box::new(InMemoryGrantStore::new(
                settings.resources.max_grants as usize,
            )),
            profiles: Box::new(InMemoryProfileStore::new(
                settings.resources.max_profiles as usize,
            )),
        }
    }
}

pub(crate) fn not_authorized(reason: DenyReason) -> CeError {
    PolicyDecision::Deny { reason }
        .into_result()
        .expect_err("a denial is an error")
}

pub(crate) fn unavailable() -> CeError {
    CeError::invalid_input(codes::PROFILE_UNAVAILABLE, "the profile is unavailable")
}

pub(crate) fn store_failed(e: &CeError) -> CeError {
    CeError::internal(codes::STORE_FAILED, "a voice store operation failed")
        .with_context("store_code", e.code().to_string())
}

pub(crate) fn add_ms(t: WallTime, ms: u64) -> WallTime {
    WallTime::from_unix_nanos(t.unix_nanos().saturating_add(ms.saturating_mul(1_000_000)))
}

impl VoiceLifecycle {
    /// Build. `pipeline` provides the Phase 8.2/8.3 analysis used by
    /// enrollment and updates; its settings must equal `settings`.
    pub fn new(
        settings: VoiceSettings,
        limits: LifecycleLimits,
        pipeline: AnalysisPipeline,
        deps: LifecycleDeps,
    ) -> Result<Self, CeError> {
        settings.validate()?;
        limits.validate()?;
        if pipeline.settings() != &settings {
            return Err(CeError::invalid_config(
                codes::CONFIG_INVALID,
                "the analysis pipeline must use the lifecycle's voice settings",
            ));
        }
        let audit = AuditLog::new(limits.audit_capacity);
        let kinds = pipeline.representation_kinds();
        Ok(Self {
            kinds,
            settings,
            limits,
            clock: deps.clock,
            ids: deps.ids,
            consent: deps.consent,
            pipeline: Mutex::new(pipeline),
            comparator: deps.comparator,
            state: Mutex::new(State {
                grants: deps.grants,
                profiles: deps.profiles,
                enrollments: BTreeMap::new(),
                finished: VecDeque::new(),
                pending: BTreeMap::new(),
                next_ticket: 0,
                blocked: BTreeSet::new(),
                tombstones: VecDeque::new(),
                audit,
                withdrawn: BTreeSet::new(),
            }),
        })
    }

    /// Settings.
    pub fn settings(&self) -> &VoiceSettings {
        &self.settings
    }

    /// Limits.
    pub fn limits(&self) -> &LifecycleLimits {
        &self.limits
    }

    /// Take the commit lock. Consent withdrawals observed since the last
    /// critical section are applied first, under the same lock, so no
    /// operation runs against data whose consent was seen withdrawn.
    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, State>, CeError> {
        // A poisoned lock means a panic mid-change: fail closed.
        let mut st = self.state.lock().map_err(|_| {
            CeError::internal(codes::STORE_FAILED, "the voice lifecycle state is unusable")
        })?;
        self.apply_withdrawals(&mut st);
        Ok(st)
    }

    /// **Consent withdrawal erases** (plan §11; 8.9 audit A-1, owner
    /// decision B). For every recorded session, each live grant of the
    /// session is revoked exactly as [`Self::revoke_grant`] does: its
    /// enrollments end `Revoked`, its pending updates are cancelled, and
    /// the profiles it anchors are erased (status `Revoked`), all audited.
    ///
    /// * A session whose grant list or any grant could not be read, or a
    ///   grant that could not be marked revoked, stays recorded and is
    ///   retried at the next critical section.
    /// * Revocation covers every unrevoked grant of the session, expired
    ///   ones included.
    /// * An erasure that does not complete leaves its profiles blocked
    ///   (unreadable). As for any erasure, a repeated request
    ///   (`revoke_grant`, `erase`) retries it.
    ///
    /// Returns the number of revocations whose erasure did not complete.
    pub(crate) fn apply_withdrawals(&self, st: &mut State) -> u32 {
        if st.withdrawn.is_empty() {
            return 0;
        }
        let sessions = std::mem::take(&mut st.withdrawn);
        let mut incomplete = 0;
        for session in sessions {
            let Ok(ids) = st.grants.ids() else {
                st.withdrawn.insert(session);
                continue;
            };
            let mut live: Vec<VoiceGrantId> = Vec::new();
            for g in ids {
                match st.grants.get(g) {
                    Ok(Some(x)) if x.session == session && x.revoked_at.is_none() => live.push(g),
                    Ok(_) => {}
                    // Unknown whether it belongs to the session: retry the
                    // whole session later (8.9 re-check C-2).
                    Err(_) => {
                        st.withdrawn.insert(session);
                    }
                }
            }
            for g in live {
                match self.revoke_locked(st, g) {
                    Ok(r) if r.erasure.verified => {}
                    Ok(_) => incomplete += 1,
                    // The grant could not be marked revoked: retry later.
                    Err(_) => {
                        st.withdrawn.insert(session);
                    }
                }
            }
        }
        incomplete
    }

    pub(crate) fn now(&self) -> WallTime {
        self.clock.wall()
    }

    pub(crate) fn audit(
        &self,
        st: &mut State,
        correlation: Option<CorrelationId>,
        subsystem: AuditSubsystem,
        event: VoiceEvent,
    ) {
        let at = self.now();
        st.audit.push(at, correlation, subsystem, event);
    }

    /// Evaluate the policy for `scope`, audit the decision and, when
    /// `admit`, count one use of the grant. `Err` is `voice.not_authorized`.
    pub(crate) fn authorize(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        scope: VoiceScope,
        profile: ProfileRequirement,
        profile_id: Option<VoiceProfileId>,
        admit: bool,
    ) -> Result<(), CeError> {
        self.authorize_reason(st, ctx, scope, profile, profile_id, admit)
            .map_err(not_authorized)
    }

    /// [`Self::authorize`] returning the denial reason (Phase 9 voice-use
    /// authorization reports it as a `PolicyDecision`).
    pub(crate) fn authorize_reason(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        scope: VoiceScope,
        profile: ProfileRequirement,
        profile_id: Option<VoiceProfileId>,
        admit: bool,
    ) -> Result<(), DenyReason> {
        let now = self.now();
        let grant = st.grants.get(ctx.grant);
        let consent = self.consent.voice_profile_consent(ctx.session);
        // Plan §11: a withdrawal seen here is recorded and applied at the
        // next critical section (see `apply_withdrawals`). Only a live
        // grant of the caller's own session records it, so the set stays
        // bounded and one session cannot trigger another's erasure.
        if let (Ok(ConsentState::Revoked { .. }), Ok(Some(g))) = (&consent, &grant) {
            if g.session == ctx.session && g.revoked_at.is_none() {
                st.withdrawn.insert(ctx.session);
            }
        }
        let decision = evaluate(&PolicyInput {
            ctx,
            scope,
            grant: grant.as_ref().map(Option::as_ref).map_err(|_| ()),
            consent: consent.map_err(|_| ()),
            profile,
            count_uses: admit,
            now,
        });
        let denied = match &decision {
            PolicyDecision::Allow { .. } => None,
            PolicyDecision::Deny { reason } => Some(*reason),
        };
        self.audit(
            st,
            Some(ctx.correlation),
            AuditSubsystem::Policy,
            VoiceEvent::Authorization {
                scope,
                grant: ctx.grant,
                profile: profile_id,
                denied,
            },
        );
        if let Some(reason) = denied {
            return Err(reason);
        }
        if admit {
            if let Ok(Some(mut g)) = grant {
                g.uses = g.uses.saturating_add(1);
                if st.grants.put(g).is_err() {
                    // The use could not be recorded: fail closed.
                    self.audit(
                        st,
                        Some(ctx.correlation),
                        AuditSubsystem::Policy,
                        VoiceEvent::Authorization {
                            scope,
                            grant: ctx.grant,
                            profile: profile_id,
                            denied: Some(DenyReason::PolicyUnavailable),
                        },
                    );
                    return Err(DenyReason::PolicyUnavailable);
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ grants

    /// Issue a grant. The host attests the consent behind it; CE requires
    /// the session's `voice_profile` consent to be granted now. No consent
    /// wording or identity document is accepted or stored.
    pub fn issue_grant(&self, req: &GrantRequest) -> Result<VoiceGrant, CeError> {
        req.validate()?;
        match self.consent.voice_profile_consent(req.session) {
            Err(_) => return Err(not_authorized(DenyReason::PolicyUnavailable)),
            Ok(c) if !c.is_granted() => {
                return Err(not_authorized(DenyReason::SessionConsentMissing));
            }
            Ok(_) => {}
        }
        let now = self.now();
        let grant = VoiceGrant {
            id: VoiceGrantId::generate(self.ids.as_ref()),
            schema_version: GRANT_SCHEMA_VERSION,
            subject: req.subject.clone(),
            session: req.session,
            scopes: req.scopes.clone(),
            purpose: req.purpose.clone(),
            granted_by: req.granted_by.clone(),
            granted_at: now,
            expires_at: add_ms(now, req.ttl_ms),
            max_uses: req.max_uses,
            uses: 0,
            revoked_at: None,
        };
        grant.validate()?;
        let mut st = self.lock()?;
        if let Err(e) = st.grants.insert(grant.clone()) {
            if e.code() == codes::CAPACITY_EXHAUSTED {
                self.audit(
                    &mut st,
                    None,
                    AuditSubsystem::Grants,
                    VoiceEvent::CapacityRefused {
                        limit: "max_grants".into(),
                    },
                );
                return Err(e);
            }
            return Err(store_failed(&e));
        }
        self.audit(
            &mut st,
            None,
            AuditSubsystem::Grants,
            VoiceEvent::GrantIssued {
                grant: grant.id,
                scopes: grant.scopes.iter().copied().collect(),
            },
        );
        Ok(grant)
    }

    /// Status of a grant now (`None`: unknown). Host-level.
    pub fn grant_status(&self, grant: VoiceGrantId) -> Result<Option<GrantStatus>, CeError> {
        let st = self.lock()?;
        let g = st.grants.get(grant).map_err(|e| store_failed(&e))?;
        Ok(g.map(|g| g.status_at(self.now())))
    }

    /// Revoke a grant (host-level; idempotent). It blocks every new
    /// operation under the grant at once. Pending enrollments and updates
    /// under it are cancelled, and every profile anchored to it is erased
    /// (Phase 8.1: `Revoked` means data erased). A repeat call retries an
    /// erasure that was incomplete.
    ///
    /// **Invariant: one critical section.** Marking the grant revoked and
    /// erasing what it anchors happen under one hold of the commit lock;
    /// `st` must not be released between them. Otherwise a concurrent
    /// operation could observe a revoked anchor with its profile still
    /// present (and the revocation report would undercount). No
    /// deterministic test can detect a violation without a production hook
    /// inside that window (8.7 review R-1, mutation M4); this comment and
    /// review are the guard.
    pub fn revoke_grant(&self, grant: VoiceGrantId) -> Result<GrantRevocation, CeError> {
        let mut st = self.lock()?;
        self.revoke_locked(&mut st, grant)
    }

    /// `revoke_grant` under a lock the caller holds (also used for consent
    /// withdrawal). The same invariant applies: one critical section.
    pub(crate) fn revoke_locked(
        &self,
        st: &mut State,
        grant: VoiceGrantId,
    ) -> Result<GrantRevocation, CeError> {
        let mut g = st
            .grants
            .get(grant)
            .map_err(|e| store_failed(&e))?
            .ok_or_else(|| CeError::invalid_input(codes::INPUT_INVALID, "unknown grant"))?;
        let already_revoked = g.revoked_at.is_some();
        if !already_revoked {
            g.revoked_at = Some(self.now());
            st.grants.put(g).map_err(|e| store_failed(&e))?;
        }
        let erasure = self.run_erasure(
            st,
            VoiceErasureTarget::Grant { grant },
            ErasureCause::GrantRevoked,
            None,
        );
        if !already_revoked {
            self.audit(
                st,
                None,
                AuditSubsystem::Grants,
                VoiceEvent::GrantRevoked {
                    grant,
                    jobs_cancelled: erasure.candidates_erased + erasure.updates_cancelled,
                    profiles_revoked: erasure.profiles_erased,
                },
            );
        }
        Ok(GrantRevocation {
            already_revoked,
            erasure,
        })
    }

    // ------------------------------------------------------------ status

    /// Counts.
    pub fn status(&self) -> Result<LifecycleStatus, CeError> {
        let st = self.lock()?;
        Ok(LifecycleStatus {
            grants: st.grants.len() as u32,
            profiles: st.profiles.len() as u32,
            blocked: st.blocked.len() as u32,
            enrollments: st.enrollments.len() as u32,
            pending_updates: st.pending.len() as u32,
            tombstones: st.tombstones.len() as u32,
            audit_records: st.audit.len() as u32,
            audit_dropped: st.audit.dropped(),
        })
    }

    /// Audit records held, oldest first (operational data only).
    pub fn audit_records(&self) -> Result<Vec<VoiceAuditRecord>, CeError> {
        Ok(self.lock()?.audit.snapshot())
    }
}
