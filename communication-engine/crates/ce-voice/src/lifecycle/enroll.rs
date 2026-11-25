//! Explicit enrollment (Phase 8.4).
//!
//! ```text
//! begin ─▶ Created ─▶ AwaitingInput ◀──────────────┐
//!                         │ add_sample             │ accepted / rejected
//!                         ▼                        │
//!                     Validating ── analysis ──────┘   (outside the commit lock)
//!                         │ finish
//!                         ▼
//!                     Processing ── commit (recheck) ─▶ Completed (profile Active)
//! any non-terminal ─▶ Cancelled | Revoked | Expired | Failed{reason}
//! ```
//!
//! * **Explicit only.** Nothing here runs on its own. An enrollment exists
//!   only after `begin_enrollment` with an `enroll` grant, and samples are
//!   only what the host passes to `add_sample`.
//! * **One open enrollment per subject.** A second `begin` is refused, and
//!   a repeated `finish` returns the same outcome (no duplicate profile).
//! * **Candidates are isolated.** Accepted samples (their characterization
//!   and representation values) live only in the candidate. Nothing can
//!   read them, and they are dropped on every terminal state. A profile
//!   exists only after the commit.
//! * **Reuse.** Samples go through the Phase 8.2/8.3 pipeline (validation,
//!   quality gates, eligibility, output and representation validation).
//!   Enrollment then rejects:
//!   * scripted adapters and synthetic input (`test_data_refused`);
//!   * representations that are malformed, of the wrong kind, or
//!     incompatible with the other samples (`invalid_representation`).
//! * **No averaging.** The profile takes its characterization and
//!   representations from the accepted sample with the most usable speech
//!   (earliest on ties). Aggregating across samples is a modelling decision
//!   not taken in Phase 8.4.
//! * **Commit boundary.** Authorization (grant revoked or expired, purpose,
//!   session consent) is checked again before the sample is accepted and
//!   again before the profile is written. Capacity is checked at commit. A
//!   store failure fails the enrollment and never reports success.
//! * **No source audio is kept.** The pipeline borrows the clip; nothing
//!   copies it.

use ce_core::CeError;
use ce_core::ids::{CorrelationId, EnrollmentId, VoiceGrantId, VoiceProfileId};
use ce_core::voice::common::codes;
use ce_core::voice::{
    AnalysisRequest, AnalysisStatus, AuditSubsystem, Compatibility, EnrollmentFailure,
    EnrollmentRequest, EnrollmentState, EnrollmentStatus, ImplementationKind, InputSource,
    ProfileIntegrity, ProfileKind, ProfileProvenance, ProfileStatus, RejectionReason,
    RequestContext, SubjectRef, VOICE_SCHEMA_VERSION, VoiceCharacterization, VoiceEvent,
    VoiceProfile, VoiceRepresentation, VoiceScope, compatibility,
};

use crate::clip::{Budget, CancelToken};
use crate::pipeline::AnalysisReport;

use super::policy::ProfileRequirement;
use super::store::ProfileRecord;
use super::{State, VoiceLifecycle, add_ms};

/// One accepted sample (biometric; candidate-only).
pub(crate) struct AcceptedSample {
    pub(crate) speech_ms: u32,
    pub(crate) characterization: VoiceCharacterization,
    pub(crate) representations: Vec<VoiceRepresentation>,
}

/// An enrollment in progress.
pub(crate) struct Candidate {
    pub(crate) status: EnrollmentStatus,
    pub(crate) request: EnrollmentRequest,
    pub(crate) last_activity: ce_core::time::WallTime,
    pub(crate) active: Option<CancelToken>,
    pub(crate) samples: Vec<AcceptedSample>,
}

/// A finished enrollment's status (no voice data).
pub(crate) struct Finished {
    pub(crate) subject: SubjectRef,
    pub(crate) grant: VoiceGrantId,
    pub(crate) status: EnrollmentStatus,
}

fn enrollment_unavailable() -> CeError {
    CeError::invalid_input(
        codes::ENROLLMENT_UNAVAILABLE,
        "the enrollment is unavailable",
    )
}

/// How a sample's analysis output is judged.
pub(crate) enum SampleVerdict {
    /// Accepted.
    Accept(AcceptedSample),
    /// The sample is unusable; the enrollment stays open.
    Unusable,
    /// The enrollment (or update) ends with this state and reason.
    End(EnrollmentState, Option<EnrollmentFailure>),
    /// A representation is incompatible with the reference (Phase 8.5):
    /// an enrollment fails with `invalid_representation`, an update with
    /// `voice.incompatible_representations` naming the reasons.
    Incompatible(Vec<ce_core::voice::IncompatibilityReason>),
}

/// Validate a pipeline report for enrollment or update. `reference` holds
/// earlier representations the new ones must be compatible with.
pub(crate) fn judge_sample(
    report: AnalysisReport,
    kinds: &[ce_core::voice::RepresentationKind],
    reference: &[VoiceRepresentation],
    max_dims: u32,
    budget: &Budget,
) -> SampleVerdict {
    use EnrollmentFailure as F;
    let fail = |f| SampleVerdict::End(EnrollmentState::Failed, Some(f));
    match &report.analysis.status {
        AnalysisStatus::Rejected { reason } => {
            return match reason {
                RejectionReason::Cancelled => SampleVerdict::End(EnrollmentState::Cancelled, None),
                RejectionReason::DeadlineExceeded => fail(F::DeadlineExceeded),
                RejectionReason::UnusableInput => SampleVerdict::Unusable,
                RejectionReason::Unsupported => fail(F::UnsupportedRepresentation),
                RejectionReason::NotAuthorized => fail(F::NotAuthorized),
                RejectionReason::AnalyzerFailed | RejectionReason::InvalidAnalyzerOutput => {
                    fail(F::AdapterFailed)
                }
            };
        }
        AnalysisStatus::Complete | AnalysisStatus::Partial { .. } => {}
    }
    let Some(characterization) = report.analysis.characterization else {
        return fail(F::AdapterFailed);
    };
    if characterization.provenance.implementation == ImplementationKind::Scripted {
        return fail(F::TestDataRefused);
    }
    if !report.diagnostics.representation_failures.is_empty() {
        return match budget.check() {
            Err(crate::clip::Interrupt::Cancelled) => {
                SampleVerdict::End(EnrollmentState::Cancelled, None)
            }
            Err(crate::clip::Interrupt::Deadline) => fail(F::DeadlineExceeded),
            Ok(()) => fail(F::InvalidRepresentation),
        };
    }
    let reps = report.representations;
    if reps.len() != kinds.len()
        || kinds
            .iter()
            .any(|k| reps.iter().filter(|r| r.meta.kind == *k).count() != 1)
    {
        return fail(F::InvalidRepresentation);
    }
    for r in &reps {
        if r.meta.provenance.implementation == ImplementationKind::Scripted {
            return fail(F::TestDataRefused);
        }
        if r.validate(max_dims).is_err() {
            return fail(F::InvalidRepresentation);
        }
        if let Some(prev) = reference.iter().find(|p| p.meta.kind == r.meta.kind) {
            if let Compatibility::Incompatible { reasons } = compatibility(&prev.meta, &r.meta) {
                return SampleVerdict::Incompatible(reasons);
            }
        }
    }
    SampleVerdict::Accept(AcceptedSample {
        speech_ms: report.analysis.quality.speech_ms,
        characterization,
        representations: reps,
    })
}

/// Checks a sample request against the context (bindings, source, kinds).
pub(crate) fn check_sample(
    ctx: &RequestContext,
    sample: &AnalysisRequest,
    kinds: &[ce_core::voice::RepresentationKind],
) -> Result<(), CeError> {
    if sample.subject != ctx.subject
        || sample.grant != ctx.grant
        || sample.provenance.session != ctx.session
    {
        return Err(CeError::invalid_input(
            codes::INPUT_INVALID,
            "the sample's subject, grant and session must match the request context",
        ));
    }
    if sample.provenance.source == InputSource::Synthetic {
        return Err(CeError::invalid_input(
            codes::TEST_DATA_REFUSED,
            "synthetic input cannot be enrolled as real biometric data",
        ));
    }
    let mut want: Vec<_> = kinds.iter().map(|k| format!("{k:?}")).collect();
    let mut got: Vec<_> = sample
        .options
        .representations
        .iter()
        .map(|k| format!("{k:?}"))
        .collect();
    want.sort();
    want.dedup();
    got.sort();
    got.dedup();
    if want != got || got.len() != sample.options.representations.len() {
        return Err(CeError::invalid_input(
            codes::INPUT_INVALID,
            "the sample must request exactly the enrollment's representation kinds",
        ));
    }
    Ok(())
}

impl VoiceLifecycle {
    /// End an enrollment: legal transition, cancel in-flight analysis, drop
    /// the candidate (its samples included), remember the status.
    pub(crate) fn terminate(
        &self,
        st: &mut State,
        id: EnrollmentId,
        to: EnrollmentState,
        failure: Option<EnrollmentFailure>,
        correlation: Option<CorrelationId>,
    ) -> Result<EnrollmentStatus, CeError> {
        let mut cand = st
            .enrollments
            .remove(&id)
            .ok_or_else(enrollment_unavailable)?;
        let to = match cand.status.state.transition(to) {
            Ok(s) => s,
            Err(e) => {
                st.enrollments.insert(id, cand);
                return Err(e);
            }
        };
        if let Some(t) = cand.active.take() {
            t.cancel();
        }
        cand.samples.clear();
        cand.status.state = to;
        cand.status.failure = if to == EnrollmentState::Failed {
            Some(failure.unwrap_or(EnrollmentFailure::AdapterFailed))
        } else {
            None
        };
        let status = cand.status.clone();
        self.remember(
            st,
            &cand.request.subject,
            cand.request.grant,
            status.clone(),
        );
        self.audit(
            st,
            correlation,
            AuditSubsystem::Enrollment,
            VoiceEvent::Enrollment {
                enrollment: id,
                state: status.state,
                failure: status.failure,
            },
        );
        Ok(status)
    }

    fn remember(
        &self,
        st: &mut State,
        subject: &SubjectRef,
        grant: VoiceGrantId,
        status: EnrollmentStatus,
    ) {
        if st.finished.len() >= self.limits.max_finished_enrollments {
            st.finished.pop_front();
        }
        st.finished.push_back(Finished {
            subject: subject.clone(),
            grant,
            status,
        });
    }

    fn finished_status(
        &self,
        st: &State,
        ctx: &RequestContext,
        id: EnrollmentId,
    ) -> Result<EnrollmentStatus, CeError> {
        st.finished
            .iter()
            .rev()
            .find(|f| f.status.id == id && f.subject == ctx.subject && f.grant == ctx.grant)
            .map(|f| f.status.clone())
            .ok_or_else(enrollment_unavailable)
    }

    /// The candidate, if it belongs to the context; also expires it when it
    /// waited for input too long.
    fn candidate_mut<'a>(
        &self,
        st: &'a mut State,
        ctx: &RequestContext,
        id: EnrollmentId,
    ) -> Result<Option<&'a mut Candidate>, CeError> {
        match st.enrollments.get(&id) {
            None => return Ok(None),
            Some(c) if c.request.subject != ctx.subject || c.request.grant != ctx.grant => {
                return Err(enrollment_unavailable());
            }
            Some(c) => {
                let due = add_ms(c.last_activity, self.settings.resources.enrollment_ttl_ms);
                if c.status.state == EnrollmentState::AwaitingInput && self.now() >= due {
                    self.terminate(
                        st,
                        id,
                        EnrollmentState::Expired,
                        None,
                        Some(ctx.correlation),
                    )?;
                    return Ok(None);
                }
            }
        }
        Ok(st.enrollments.get_mut(&id))
    }

    /// Start an explicit enrollment (`enroll` scope; one use of the grant).
    pub fn begin_enrollment(
        &self,
        ctx: &RequestContext,
        req: &EnrollmentRequest,
    ) -> Result<EnrollmentStatus, CeError> {
        let r = &self.settings.resources;
        req.validate(r.max_samples_per_enrollment)?;
        if req.subject != ctx.subject || req.session != ctx.session || req.grant != ctx.grant {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "the enrollment's subject, session and grant must match the request context",
            ));
        }
        if req.requirements.representations.len() > r.max_representations_per_profile as usize {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "more representation kinds than a profile may hold",
            ));
        }
        let supported = &self.kinds;
        if req
            .requirements
            .representations
            .iter()
            .any(|k| !supported.contains(k))
        {
            return Err(CeError::new(
                ce_core::ErrorCategory::CapabilityResolution,
                codes::UNSUPPORTED,
                "no representer supports a requested representation kind",
            ));
        }
        let mut st = self.lock()?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::Enroll,
            ProfileRequirement::None,
            None,
            true,
        )?;
        if st
            .enrollments
            .values()
            .any(|c| c.request.subject == ctx.subject)
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "an enrollment is already open for this subject",
            ));
        }
        if st.enrollments.len() >= r.max_enrollments as usize {
            self.audit(
                &mut st,
                Some(ctx.correlation),
                AuditSubsystem::Enrollment,
                VoiceEvent::CapacityRefused {
                    limit: "max_enrollments".into(),
                },
            );
            return Err(CeError::new(
                ce_core::ErrorCategory::QueueSaturated,
                codes::CAPACITY_EXHAUSTED,
                "too many open enrollments",
            ));
        }
        let id = EnrollmentId::generate(self.ids.as_ref());
        let state = EnrollmentState::Created.transition(EnrollmentState::AwaitingInput)?;
        let status = EnrollmentStatus {
            id,
            subject: ctx.subject.clone(),
            state,
            samples_accepted: 0,
            samples_rejected: 0,
            speech_ms: 0,
            failure: None,
            profile: None,
        };
        st.enrollments.insert(
            id,
            Candidate {
                status: status.clone(),
                request: req.clone(),
                last_activity: self.now(),
                active: None,
                samples: Vec::new(),
            },
        );
        self.audit(
            &mut st,
            Some(ctx.correlation),
            AuditSubsystem::Enrollment,
            VoiceEvent::Enrollment {
                enrollment: id,
                state,
                failure: None,
            },
        );
        Ok(status)
    }

    /// Analyse one sample for an open enrollment. The analysis runs outside
    /// the commit lock and is committed to the candidate only after
    /// authorization is checked again. Revocation, erasure or cancellation
    /// meanwhile cancels the analysis (`budget.cancel` is the operation's
    /// token) and discards its result.
    pub fn add_sample(
        &self,
        ctx: &RequestContext,
        enrollment: EnrollmentId,
        sample: &AnalysisRequest,
        budget: &Budget,
    ) -> Result<EnrollmentStatus, CeError> {
        // Phase A: admit.
        let kinds = {
            let mut st = self.lock()?;
            let Some(cand) = self.candidate_mut(&mut st, ctx, enrollment)? else {
                return self.finished_status(&st, ctx, enrollment);
            };
            if cand.status.state != EnrollmentState::AwaitingInput {
                return Err(CeError::invalid_input(
                    codes::INPUT_INVALID,
                    "the enrollment is not awaiting input",
                ));
            }
            let used = cand.status.samples_accepted + cand.status.samples_rejected;
            if used >= self.settings.resources.max_samples_per_enrollment {
                return Err(CeError::new(
                    ce_core::ErrorCategory::QueueSaturated,
                    codes::CAPACITY_EXHAUSTED,
                    "the enrollment has received its maximum number of samples",
                ));
            }
            let kinds = cand.request.requirements.representations.clone();
            if let Err(e) = self.authorize(
                &mut st,
                ctx,
                VoiceScope::Enroll,
                ProfileRequirement::None,
                None,
                false,
            ) {
                self.end_for_denial(&mut st, ctx, enrollment)?;
                return Err(e);
            }
            if let Err(e) = check_sample(ctx, sample, &kinds) {
                if e.code() == codes::TEST_DATA_REFUSED {
                    self.terminate(
                        &mut st,
                        enrollment,
                        EnrollmentState::Failed,
                        Some(EnrollmentFailure::TestDataRefused),
                        Some(ctx.correlation),
                    )?;
                }
                return Err(e);
            }
            let cand = st
                .enrollments
                .get_mut(&enrollment)
                .ok_or_else(enrollment_unavailable)?;
            cand.status.state = cand.status.state.transition(EnrollmentState::Validating)?;
            cand.active = Some(budget.cancel.clone());
            kinds
        };

        // Phase B: analyse (no commit lock held).
        let result = match self.pipeline.lock() {
            Ok(mut p) => p.run(sample, self.ids.as_ref(), self.clock.monotonic(), budget),
            Err(_) => Err(CeError::internal(
                codes::STORE_FAILED,
                "the analysis pipeline is unusable",
            )),
        };

        // Phase C: commit to the candidate.
        let mut st = self.lock()?;
        let Some(cand) = st.enrollments.get_mut(&enrollment) else {
            // Cancelled, revoked or erased meanwhile: the result is dropped.
            return self.finished_status(&st, ctx, enrollment);
        };
        cand.active = None;
        let reference: Vec<VoiceRepresentation> = cand
            .samples
            .first()
            .map(|s| s.representations.clone())
            .unwrap_or_default();
        let report = match result {
            Ok(r) => r,
            Err(e) => {
                cand.status.samples_rejected += 1;
                cand.status.state = cand
                    .status
                    .state
                    .transition(EnrollmentState::AwaitingInput)?;
                cand.status.validate()?;
                return Err(e);
            }
        };
        let verdict = judge_sample(
            report,
            &kinds,
            &reference,
            self.settings.resources.max_representation_dims,
            budget,
        );
        match verdict {
            SampleVerdict::End(state, failure) => {
                self.terminate(&mut st, enrollment, state, failure, Some(ctx.correlation))
            }
            SampleVerdict::Incompatible(_) => self.terminate(
                &mut st,
                enrollment,
                EnrollmentState::Failed,
                Some(EnrollmentFailure::InvalidRepresentation),
                Some(ctx.correlation),
            ),
            SampleVerdict::Unusable => {
                let cand = st
                    .enrollments
                    .get_mut(&enrollment)
                    .ok_or_else(enrollment_unavailable)?;
                cand.status.samples_rejected += 1;
                cand.status.state = cand
                    .status
                    .state
                    .transition(EnrollmentState::AwaitingInput)?;
                cand.last_activity = self.now();
                Ok(cand.status.clone())
            }
            SampleVerdict::Accept(accepted) => {
                if self
                    .authorize(
                        &mut st,
                        ctx,
                        VoiceScope::Enroll,
                        ProfileRequirement::None,
                        None,
                        false,
                    )
                    .is_err()
                {
                    return self.end_for_denial(&mut st, ctx, enrollment);
                }
                let now = self.now();
                let cand = st
                    .enrollments
                    .get_mut(&enrollment)
                    .ok_or_else(enrollment_unavailable)?;
                cand.status.samples_accepted += 1;
                cand.status.speech_ms = cand.status.speech_ms.saturating_add(accepted.speech_ms);
                cand.samples.push(accepted);
                cand.status.state = cand
                    .status
                    .state
                    .transition(EnrollmentState::AwaitingInput)?;
                cand.last_activity = now;
                Ok(cand.status.clone())
            }
        }
    }

    /// End an enrollment after a denial: `Revoked` when the grant was
    /// revoked, `Failed { not_authorized }` otherwise.
    fn end_for_denial(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        enrollment: EnrollmentId,
    ) -> Result<EnrollmentStatus, CeError> {
        let revoked = matches!(
            st.grants.get(ctx.grant),
            Ok(Some(g)) if g.revoked_at.is_some()
        );
        if revoked {
            self.terminate(
                st,
                enrollment,
                EnrollmentState::Revoked,
                None,
                Some(ctx.correlation),
            )
        } else {
            self.terminate(
                st,
                enrollment,
                EnrollmentState::Failed,
                Some(EnrollmentFailure::NotAuthorized),
                Some(ctx.correlation),
            )
        }
    }

    /// Finish: check the requirements, build the profile from the best
    /// sample, re-check authorization and capacity, and commit. Repeating
    /// the call returns the same outcome.
    pub fn finish_enrollment(
        &self,
        ctx: &RequestContext,
        enrollment: EnrollmentId,
    ) -> Result<EnrollmentStatus, CeError> {
        let mut st = self.lock()?;
        let Some(cand) = self.candidate_mut(&mut st, ctx, enrollment)? else {
            return self.finished_status(&st, ctx, enrollment);
        };
        if cand.status.state != EnrollmentState::AwaitingInput {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "a sample is still being processed",
            ));
        }
        if self
            .authorize(
                &mut st,
                ctx,
                VoiceScope::Enroll,
                ProfileRequirement::None,
                None,
                false,
            )
            .is_err()
        {
            return self.end_for_denial(&mut st, ctx, enrollment);
        }
        let cand = st
            .enrollments
            .get_mut(&enrollment)
            .ok_or_else(enrollment_unavailable)?;
        cand.status.state = cand.status.state.transition(EnrollmentState::Validating)?;
        let req = &cand.request.requirements;
        if cand.status.samples_accepted < req.min_samples
            || cand.status.speech_ms < req.min_total_speech_ms
        {
            let reason = if cand.status.samples_accepted == 0 && cand.status.samples_rejected > 0 {
                EnrollmentFailure::UnusableInput
            } else {
                EnrollmentFailure::InsufficientSpeech
            };
            return self.terminate(
                &mut st,
                enrollment,
                EnrollmentState::Failed,
                Some(reason),
                Some(ctx.correlation),
            );
        }
        cand.status.state = cand.status.state.transition(EnrollmentState::Processing)?;

        // Capacity at the commit boundary.
        let per_subject = self.count_subject_profiles(&st, &ctx.subject)?;
        if st.profiles.len() >= self.settings.resources.max_profiles as usize
            || per_subject >= self.limits.max_profiles_per_subject
        {
            self.audit(
                &mut st,
                Some(ctx.correlation),
                AuditSubsystem::Enrollment,
                VoiceEvent::CapacityRefused {
                    limit: "max_profiles".into(),
                },
            );
            return self.terminate(
                &mut st,
                enrollment,
                EnrollmentState::Failed,
                Some(EnrollmentFailure::CapacityExhausted),
                Some(ctx.correlation),
            );
        }

        // Build the profile from the best sample.
        let now = self.now();
        let cand = st
            .enrollments
            .get_mut(&enrollment)
            .ok_or_else(enrollment_unavailable)?;
        let best = cand
            .samples
            .iter()
            .enumerate()
            .max_by_key(|(i, s)| (s.speech_ms, std::cmp::Reverse(*i)))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let best = cand.samples.swap_remove(best);
        let kind = cand.request.profile_kind;
        let mut profile = VoiceProfile {
            id: VoiceProfileId::generate(self.ids.as_ref()),
            schema_version: VOICE_SCHEMA_VERSION,
            version: 1,
            subject: ctx.subject.clone(),
            kind,
            status: ProfileStatus::Active,
            created_at: now,
            expires_at: match kind {
                ProfileKind::Temporary { ttl_ms } => Some(add_ms(now, ttl_ms)),
                ProfileKind::Session | ProfileKind::Persistent => None,
            },
            representations: best.representations.iter().map(|r| r.summary()).collect(),
            characterization: Some(best.characterization),
            provenance: ProfileProvenance {
                enrollment,
                grant: ctx.grant,
                samples: cand.status.samples_accepted,
                speech_ms: cand.status.speech_ms,
            },
            integrity: ProfileIntegrity {
                algorithm: String::new(),
                cryptographic: false,
                fingerprint: String::new(),
            },
        };
        profile.seal();
        let record = ProfileRecord {
            profile,
            values: best.representations,
            session: ctx.session,
            anchor: ctx.grant,
        };
        if record
            .profile
            .validate(self.settings.resources.max_representations_per_profile)
            .is_err()
        {
            return self.terminate(
                &mut st,
                enrollment,
                EnrollmentState::Failed,
                Some(EnrollmentFailure::InvalidRepresentation),
                Some(ctx.correlation),
            );
        }
        let id = record.profile.id;
        if let Err(e) = st.profiles.insert(record) {
            // Never report success; make sure nothing half-written stays
            // usable.
            if !matches!(st.profiles.get(id), Ok(None)) && st.profiles.remove(id).is_err() {
                st.blocked.insert(id);
            }
            let reason = if e.code() == codes::CAPACITY_EXHAUSTED {
                EnrollmentFailure::CapacityExhausted
            } else {
                EnrollmentFailure::StoreFailed
            };
            return self.terminate(
                &mut st,
                enrollment,
                EnrollmentState::Failed,
                Some(reason),
                Some(ctx.correlation),
            );
        }
        let cand = st
            .enrollments
            .get_mut(&enrollment)
            .ok_or_else(enrollment_unavailable)?;
        cand.status.profile = Some(id);
        let status = self.terminate(
            &mut st,
            enrollment,
            EnrollmentState::Completed,
            None,
            Some(ctx.correlation),
        )?;
        self.audit(
            &mut st,
            Some(ctx.correlation),
            AuditSubsystem::Profiles,
            VoiceEvent::Profile {
                profile: id,
                status: ProfileStatus::Active,
                version: 1,
            },
        );
        Ok(status)
    }

    /// Cancel an open enrollment (idempotent; a finished one returns its
    /// outcome). Its samples are discarded.
    pub fn cancel_enrollment(
        &self,
        ctx: &RequestContext,
        enrollment: EnrollmentId,
    ) -> Result<EnrollmentStatus, CeError> {
        let mut st = self.lock()?;
        match self.candidate_mut(&mut st, ctx, enrollment)? {
            Some(_) => self.terminate(
                &mut st,
                enrollment,
                EnrollmentState::Cancelled,
                None,
                Some(ctx.correlation),
            ),
            None => self.finished_status(&st, ctx, enrollment),
        }
    }

    /// Status of an enrollment of the caller's subject and grant.
    pub fn enrollment_status(
        &self,
        ctx: &RequestContext,
        enrollment: EnrollmentId,
    ) -> Result<EnrollmentStatus, CeError> {
        let mut st = self.lock()?;
        match self.candidate_mut(&mut st, ctx, enrollment)? {
            Some(c) => Ok(c.status.clone()),
            None => self.finished_status(&st, ctx, enrollment),
        }
    }

    pub(crate) fn count_subject_profiles(
        &self,
        st: &State,
        subject: &SubjectRef,
    ) -> Result<u32, CeError> {
        let mut n = 0;
        for id in st.profiles.ids().map_err(|e| super::store_failed(&e))? {
            match st.profiles.get(id) {
                Ok(Some(r)) if r.profile.subject == *subject => n += 1,
                Ok(_) => {}
                Err(e) => return Err(super::store_failed(&e)),
            }
        }
        Ok(n)
    }
}
