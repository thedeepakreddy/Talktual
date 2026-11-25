//! CE-managed erasure orchestration (Phase 8.4).
//!
//! One run, entirely under the commit lock:
//! 1. **Requested → Authorized**: an authorized request (`delete` scope,
//!    same subject) or a system cause (grant revocation, retention end,
//!    session end).
//! 2. **→ DeletionPending**: resolve the target to profile ids. Block them
//!    so no read, update or reactivation can use them. Cancel and discard
//!    matching pending enrollments (their candidate samples, values
//!    included) and cancel matching pending updates.
//! 3. **→ Deleting**: remove each profile record (metadata,
//!    characterization and representation values together), with bounded
//!    retries. Session erasure also removes the session's grants.
//! 4. **→ VerificationPending**: read every resolved id back, and re-scan
//!    the store for anything else the target covers.
//! 5. **→ Completed** only when nothing is retrievable. Otherwise
//!    **Incomplete** (something was deleted, something remains blocked) or
//!    **Failed** (nothing could be deleted). A repeat request retries.
//!
//! Erased ids leave a bounded tombstone (id, subject reference, terminal
//! status; no voice data), so a repeat request reports `already_erased`
//! instead of failing. Nothing can resurrect an erased profile:
//! * updates commit by compare-and-swap, which fails on a missing record;
//! * enrollments commit new ids only;
//! * the candidates and updates that were in flight were cancelled.

use ce_core::CeError;
use ce_core::ids::{CorrelationId, VoiceErasureId, VoiceProfileId};
use ce_core::voice::common::codes;
use ce_core::voice::{
    AuditSubsystem, DenyReason, EnrollmentState, ErasureCause, ErasureState, ProfileStatus,
    RequestContext, SubjectRef, VoiceErasureReport, VoiceErasureTarget, VoiceEvent, VoiceScope,
};

use super::policy::ProfileRequirement;
use super::store::ProfileRecord;
use super::{State, Tombstone, VoiceLifecycle, not_authorized, unavailable};

fn terminal_status(cause: ErasureCause) -> ProfileStatus {
    match cause {
        ErasureCause::Requested => ProfileStatus::Deleted,
        ErasureCause::GrantRevoked => ProfileStatus::Revoked,
        ErasureCause::RetentionExpired | ErasureCause::SessionEnded => ProfileStatus::Expired,
    }
}

fn covers(target: &VoiceErasureTarget, rec: &ProfileRecord) -> bool {
    match target {
        VoiceErasureTarget::Profile { profile } => rec.profile.id == *profile,
        VoiceErasureTarget::Subject { subject } => rec.profile.subject == *subject,
        VoiceErasureTarget::Session { session } => rec.session == *session,
        VoiceErasureTarget::Grant { grant } => rec.anchor == *grant,
    }
}

struct Run {
    report: VoiceErasureReport,
    correlation: Option<CorrelationId>,
}

impl VoiceLifecycle {
    fn step(&self, st: &mut State, run: &mut Run, to: ErasureState) {
        // The workflow only takes legal steps; a bug here fails the run.
        let to = match run.report.state.transition(to) {
            Ok(s) => s,
            Err(_) => ErasureState::Failed,
        };
        run.report.state = to;
        run.report.trace.push(to);
        self.audit(
            st,
            run.correlation,
            AuditSubsystem::Erasure,
            VoiceEvent::Erasure {
                erasure: run.report.id,
                cause: run.report.cause,
                state: to,
            },
        );
    }

    /// Run one erasure (see the module docs). Authorization is the
    /// caller's job.
    pub(crate) fn run_erasure(
        &self,
        st: &mut State,
        target: VoiceErasureTarget,
        cause: ErasureCause,
        correlation: Option<CorrelationId>,
    ) -> VoiceErasureReport {
        let mut run = Run {
            report: VoiceErasureReport {
                id: VoiceErasureId::generate(self.ids.as_ref()),
                target: target.clone(),
                cause,
                state: ErasureState::Requested,
                trace: vec![ErasureState::Requested],
                profiles_erased: 0,
                representations_erased: 0,
                candidates_erased: 0,
                updates_cancelled: 0,
                grants_removed: 0,
                already_erased: 0,
                remaining: 0,
                verified: false,
                failure: None,
            },
            correlation,
        };
        self.audit(
            st,
            correlation,
            AuditSubsystem::Erasure,
            VoiceEvent::Erasure {
                erasure: run.report.id,
                cause,
                state: ErasureState::Requested,
            },
        );
        self.step(st, &mut run, ErasureState::Authorized);

        // Resolve.
        // (id, representation count, subject: `None` when unreadable).
        let mut targets: Vec<(VoiceProfileId, u32, Option<SubjectRef>)> = Vec::new();
        let mut versions: std::collections::BTreeMap<VoiceProfileId, u32> = Default::default();
        let mut store_error = false;
        match &target {
            VoiceErasureTarget::Profile { profile } => match st.profiles.get(*profile) {
                Ok(Some(rec)) => {
                    versions.insert(*profile, rec.profile.version);
                    targets.push((*profile, rec.values.len() as u32, Some(rec.profile.subject)))
                }
                Ok(None) => {}
                Err(_) => {
                    // Unknown whether it exists: block it, try, verify below.
                    store_error = true;
                    targets.push((*profile, 0, None));
                }
            },
            _ => match st.profiles.ids() {
                Ok(ids) => {
                    for id in ids {
                        match st.profiles.get(id) {
                            Ok(Some(rec)) if covers(&target, &rec) => {
                                versions.insert(id, rec.profile.version);
                                targets.push((
                                    id,
                                    rec.values.len() as u32,
                                    Some(rec.profile.subject),
                                ))
                            }
                            Ok(_) => {}
                            Err(_) => store_error = true,
                        }
                    }
                }
                Err(_) => store_error = true,
            },
        }
        run.report.already_erased = st
            .tombstones
            .iter()
            .filter(|t| match &target {
                VoiceErasureTarget::Profile { profile } => t.id == *profile,
                VoiceErasureTarget::Subject { subject } => t.subject == *subject,
                _ => false,
            })
            .filter(|t| !targets.iter().any(|(id, _, _)| *id == t.id))
            .count() as u32;

        // Block and cancel pending work.
        for (id, _, _) in &targets {
            st.blocked.insert(*id);
        }
        let cancel_state = if cause == ErasureCause::GrantRevoked {
            EnrollmentState::Revoked
        } else {
            EnrollmentState::Cancelled
        };
        let doomed: Vec<_> = st
            .enrollments
            .iter()
            .filter(|(_, c)| match &target {
                VoiceErasureTarget::Profile { .. } => false,
                VoiceErasureTarget::Subject { subject } => c.request.subject == *subject,
                VoiceErasureTarget::Session { session } => c.request.session == *session,
                VoiceErasureTarget::Grant { grant } => c.request.grant == *grant,
            })
            .map(|(id, _)| *id)
            .collect();
        for id in doomed {
            if self
                .terminate(st, id, cancel_state, None, correlation)
                .is_ok()
            {
                run.report.candidates_erased += 1;
            }
        }
        let tickets: Vec<u64> = st
            .pending
            .iter()
            .filter(|(_, p)| {
                targets.iter().any(|(id, _, _)| *id == p.profile)
                    || match &target {
                        VoiceErasureTarget::Profile { profile } => p.profile == *profile,
                        VoiceErasureTarget::Subject { subject } => p.subject == *subject,
                        VoiceErasureTarget::Session { session } => p.session == *session,
                        VoiceErasureTarget::Grant { grant } => p.grant == *grant,
                    }
            })
            .map(|(t, _)| *t)
            .collect();
        for t in tickets {
            if let Some(p) = st.pending.remove(&t) {
                p.token.cancel();
                run.report.updates_cancelled += 1;
            }
        }
        self.step(st, &mut run, ErasureState::DeletionPending);

        // Delete.
        self.step(st, &mut run, ErasureState::Deleting);
        let attempts = 1 + self.limits.store_retries;
        let mut erased: Vec<(VoiceProfileId, Option<SubjectRef>)> = Vec::new();
        for (id, reps, subject) in &targets {
            for _ in 0..attempts {
                match st.profiles.remove(*id) {
                    Ok(true) => {
                        run.report.profiles_erased += 1;
                        run.report.representations_erased += reps;
                        erased.push((*id, subject.clone()));
                        break;
                    }
                    Ok(false) => break,
                    Err(_) => store_error = true,
                }
            }
        }
        if let VoiceErasureTarget::Session { session } = &target {
            if let Ok(ids) = st.grants.ids() {
                for g in ids {
                    if let Ok(Some(grant)) = st.grants.get(g) {
                        if grant.session == *session {
                            for _ in 0..attempts {
                                match st.grants.remove(g) {
                                    Ok(true) => {
                                        run.report.grants_removed += 1;
                                        break;
                                    }
                                    Ok(false) => break,
                                    Err(_) => store_error = true,
                                }
                            }
                        }
                    }
                }
            } else {
                store_error = true;
            }
        }

        // Verify.
        if run.report.state == ErasureState::Deleting {
            self.step(st, &mut run, ErasureState::VerificationPending);
        }
        let mut remaining = 0u32;
        for (id, _, _) in &targets {
            match st.profiles.get(*id) {
                Ok(None) => {
                    st.blocked.remove(id);
                }
                Ok(Some(_)) | Err(_) => remaining += 1,
            }
        }
        if !matches!(target, VoiceErasureTarget::Profile { .. }) {
            match st.profiles.ids() {
                Ok(ids) => {
                    for id in ids {
                        if targets.iter().any(|(t, _, _)| *t == id) {
                            continue;
                        }
                        match st.profiles.get(id) {
                            Ok(Some(rec)) if covers(&target, &rec) => {
                                st.blocked.insert(id);
                                remaining += 1;
                            }
                            Ok(_) => {}
                            Err(_) => remaining += 1,
                        }
                    }
                }
                Err(_) => remaining += 1,
            }
        }
        if let VoiceErasureTarget::Session { session } = &target {
            match st.grants.ids() {
                Ok(ids) => {
                    for g in ids {
                        match st.grants.get(g) {
                            Ok(Some(grant)) if grant.session == *session => remaining += 1,
                            Ok(_) => {}
                            Err(_) => remaining += 1,
                        }
                    }
                }
                Err(_) => remaining += 1,
            }
        }
        run.report.remaining = remaining;
        let deleted_any = run.report.profiles_erased
            + run.report.candidates_erased
            + run.report.updates_cancelled
            + run.report.grants_removed
            > 0;
        if remaining == 0 {
            // Store errors on the way are fine once the read-back is clean.
            let _ = store_error;
            run.report.verified = true;
            self.step(st, &mut run, ErasureState::Completed);
        } else {
            run.report.failure = Some(codes::STORE_FAILED.to_string());
            let to = if deleted_any {
                ErasureState::Incomplete
            } else {
                ErasureState::Failed
            };
            self.step(st, &mut run, to);
        }

        // Tombstones and events.
        let status = terminal_status(cause);
        for (id, subject) in erased {
            if let Some(subject) = subject {
                if st.tombstones.len() >= self.limits.max_tombstones {
                    st.tombstones.pop_front();
                }
                st.tombstones.push_back(Tombstone { id, subject });
            }
            self.audit(
                st,
                correlation,
                AuditSubsystem::Profiles,
                VoiceEvent::Profile {
                    profile: id,
                    status,
                    version: versions.get(&id).map_or(0, |v| v.saturating_add(1)),
                },
            );
        }
        let summary = run.report.summary();
        self.audit(
            st,
            correlation,
            AuditSubsystem::Erasure,
            VoiceEvent::Erased {
                items: summary.items_erased,
                verified: summary.verified,
            },
        );
        debug_assert!(run.report.validate().is_ok(), "{:?}", run.report);
        run.report
    }

    /// Erase a profile or every profile of the caller's subject (`delete`
    /// scope). Profiles of other subjects and unknown ids are
    /// `voice.profile_unavailable`, indistinguishably. Repeating a
    /// completed erasure reports `already_erased`.
    pub fn erase(
        &self,
        ctx: &RequestContext,
        target: &VoiceErasureTarget,
    ) -> Result<VoiceErasureReport, CeError> {
        let mut st = self.lock()?;
        let profile_id = match target {
            VoiceErasureTarget::Profile { profile } => Some(*profile),
            _ => None,
        };
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::Delete,
            ProfileRequirement::None,
            profile_id,
            true,
        )?;
        match target {
            VoiceErasureTarget::Profile { profile } => {
                let owned = match st.profiles.get(*profile) {
                    Ok(Some(rec)) => rec.profile.subject == ctx.subject,
                    Ok(None) => st
                        .tombstones
                        .iter()
                        .any(|t| t.id == *profile && t.subject == ctx.subject),
                    // Ownership cannot be established: refuse, change nothing.
                    Err(e) => return Err(super::store_failed(&e)),
                };
                if !owned {
                    self.audit(
                        &mut st,
                        Some(ctx.correlation),
                        AuditSubsystem::Erasure,
                        VoiceEvent::Authorization {
                            scope: VoiceScope::Delete,
                            grant: ctx.grant,
                            profile: Some(*profile),
                            denied: Some(DenyReason::SubjectMismatch),
                        },
                    );
                    return Err(unavailable());
                }
            }
            VoiceErasureTarget::Subject { subject } => {
                if *subject != ctx.subject {
                    return Err(not_authorized(DenyReason::SubjectMismatch));
                }
            }
            VoiceErasureTarget::Session { .. } | VoiceErasureTarget::Grant { .. } => {
                return Err(CeError::invalid_input(
                    codes::INPUT_INVALID,
                    "session and grant erasure are host lifecycle calls (end_session, revoke_grant)",
                ));
            }
        }
        Ok(self.run_erasure(
            &mut st,
            target.clone(),
            ErasureCause::Requested,
            Some(ctx.correlation),
        ))
    }

    /// Erase everything held about one subject (host-level; Phase 1
    /// data-subject erasure). It only deletes: no grant is needed, and
    /// nothing is returned but the report. Grants are left as they are;
    /// revoke them separately.
    pub fn erase_subject_data(&self, subject: &SubjectRef) -> Result<VoiceErasureReport, CeError> {
        let mut st = self.lock()?;
        Ok(self.run_erasure(
            &mut st,
            VoiceErasureTarget::Subject {
                subject: subject.clone(),
            },
            ErasureCause::Requested,
            None,
        ))
    }

    /// End a session (host-level): erase its profiles, cancel its pending
    /// enrollments and updates, and remove its grants. Idempotent.
    pub fn end_session(
        &self,
        session: ce_core::ids::SessionId,
    ) -> Result<VoiceErasureReport, CeError> {
        let mut st = self.lock()?;
        Ok(self.run_erasure(
            &mut st,
            VoiceErasureTarget::Session { session },
            ErasureCause::SessionEnded,
            None,
        ))
    }
}

/// The Phase 1 erasure contract: `Session` ends the session, and `Subject`
/// erases everything held about the subject. `verified` is true only when
/// the workflow completed. An incomplete or failed erasure reports
/// `verified: false` and leaves what remains blocked.
impl ce_core::privacy::DataErasure for VoiceLifecycle {
    fn erase<'a>(
        &'a self,
        scope: &'a ce_core::privacy::ErasureScope,
    ) -> ce_core::BoxFuture<'a, Result<ce_core::privacy::ErasureReport, CeError>> {
        Box::pin(async move {
            let report = match scope {
                ce_core::privacy::ErasureScope::Session { session_id } => {
                    self.end_session(*session_id)?
                }
                ce_core::privacy::ErasureScope::Subject { subject_ref } => {
                    self.erase_subject_data(&SubjectRef::parse(subject_ref)?)?
                }
            };
            Ok(report.summary())
        })
    }
}
