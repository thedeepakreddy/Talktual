//! Managed profile lifecycle (Phase 8.4).
//!
//! ```text
//! Active ──suspend / anchor grant expired or exhausted──▶ Suspended
//! Suspended ──reactivate (modify_profile; anchor moves to that grant)──▶ Active
//! Active | Suspended ──erasure──▶ (record removed; tombstone: Deleted | Revoked | Expired)
//! ```
//!
//! * **Access is by explicit id under a grant for the same subject.** An id
//!   alone authorizes nothing. Unknown, erased, blocked and other subjects'
//!   ids all give `voice.profile_unavailable`; only the audit record says
//!   which.
//! * **Enumeration** lists only the grant's own subject's profiles, bounded
//!   by `LifecycleLimits::max_list`. There is no search and no lookup by
//!   voice.
//! * **Every change is versioned and compare-and-swap.** A caller passes
//!   the version it read, and a stale version gets `voice.version_conflict`
//!   (no silent lost update). A missing record is never written back (no
//!   resurrection). Old versions are not kept: the record is replaced, so
//!   no biometric history accumulates.
//! * **Update** is candidate-based:
//!   1. analyse a new sample outside the commit lock (the update is
//!      registered as pending work that erasure and revocation cancel);
//!   2. validate it (kinds, real implementation, compatibility with the
//!      current representations, and the Phase 8.3 characterization update
//!      rules);
//!   3. recheck the policy, state and version;
//!   4. replace atomically.
//!
//!   On any failure the previous version stays as it was.
//! * **Integrity.** Each read checks the record:
//!   * the profile contract;
//!   * the non-cryptographic fingerprint;
//!   * that values match their summaries.
//!
//!   A record that fails is never returned. A direct read blocks it and
//!   reports `voice.integrity_mismatch`. `list_profiles` only skips it,
//!   and the next direct read or sweep blocks it (audit A-8).

use ce_core::CeError;
use ce_core::ids::VoiceProfileId;
use ce_core::time::WallTime;
use ce_core::voice::common::codes;
use ce_core::voice::{
    AnalysisRequest, AuditSubsystem, ComparisonOutcome, Compatibility, DenyReason, EnrollmentState,
    ErasureCause, GrantStatus, IncompatibilityReason, ProfileKind, ProfileStatus, RequestContext,
    VoiceErasureTarget, VoiceEvent, VoiceProfile, VoiceRepresentation, VoiceScope,
};

use crate::clip::Budget;

use super::enroll::{SampleVerdict, check_sample, judge_sample};
use super::policy::ProfileRequirement;
use super::store::ProfileRecord;
use super::{
    PendingUpdate, State, SweepReport, VoiceLifecycle, not_authorized, store_failed, unavailable,
};

/// A profile record whose metadata and values passed full verification
/// (F-1). It can only be built by `VoiceLifecycle::verify`, and the
/// suspension write-back in `refresh` takes its record from one, so an
/// unverified record cannot be made durable there.
struct Verified(ProfileRecord);

impl Verified {
    fn into_inner(self) -> ProfileRecord {
        self.0
    }
}

/// One entry of a subject's profile list (metadata only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileListing {
    /// Id.
    pub id: VoiceProfileId,
    /// Status.
    pub status: ProfileStatus,
    /// Version.
    pub version: u32,
    /// Kind.
    pub kind: ProfileKind,
    /// Created at.
    pub created_at: WallTime,
    /// Expires at.
    pub expires_at: Option<WallTime>,
}

fn version_conflict() -> CeError {
    CeError::invalid_input(
        codes::VERSION_CONFLICT,
        "the profile changed since it was read",
    )
}

impl VoiceLifecycle {
    /// Integrity of everything except representation values (Phase 8.7):
    /// * the profile contract and content fingerprint (which covers the
    ///   summaries);
    /// * for each stored representation, its id, kind, dims, adapter and
    ///   version against its summary;
    /// * its metadata fingerprint ([`RepresentationMeta::fingerprint`])
    ///   against the summary's `meta_fingerprint`.
    ///
    /// No value is read. FNV detects accidental corruption, not deliberate
    /// tampering.
    ///
    /// [`RepresentationMeta::fingerprint`]: ce_core::voice::RepresentationMeta::fingerprint
    fn check_metadata(&self, rec: &ProfileRecord) -> Result<(), CeError> {
        let r = &self.settings.resources;
        rec.profile.validate(r.max_representations_per_profile)?;
        let consistent = rec.values.len() == rec.profile.representations.len()
            && rec
                .values
                .iter()
                .zip(&rec.profile.representations)
                .all(|(v, s)| {
                    v.id == s.id
                        && v.meta.kind == s.kind
                        && v.meta.dims == s.dims
                        && v.meta.provenance.adapter == s.adapter
                        && v.meta.provenance.version == s.version
                        && v.meta.fingerprint() == s.meta_fingerprint
                });
        if !consistent {
            return Err(CeError::invalid_input(
                codes::INTEGRITY_MISMATCH,
                "profile metadata does not match its summaries",
            ));
        }
        Ok(())
    }

    /// Integrity of the stored values: each representation's full
    /// fingerprint (metadata and values) matches its summary, and its values
    /// are valid.
    fn check_values(&self, rec: &ProfileRecord) -> Result<(), CeError> {
        let max = self.settings.resources.max_representation_dims;
        let consistent = rec.values.len() == rec.profile.representations.len()
            && rec
                .values
                .iter()
                .zip(&rec.profile.representations)
                .all(|(v, s)| v.summary() == *s && v.validate(max).is_ok());
        if !consistent {
            return Err(CeError::invalid_input(
                codes::INTEGRITY_MISMATCH,
                "profile values do not match their summaries",
            ));
        }
        Ok(())
    }

    /// Full integrity (metadata, then values), as used by every operation
    /// before Phase 8.7.
    fn check_record(&self, rec: &ProfileRecord) -> Result<(), CeError> {
        self.check_metadata(rec)?;
        self.check_values(rec)
    }

    /// Fully verify a record (metadata and values) and wrap it as
    /// [`Verified`]. That is the only way to obtain a `Verified` (F-1).
    fn verify(&self, rec: ProfileRecord) -> Result<Verified, CeError> {
        self.check_record(&rec)?;
        Ok(Verified(rec))
    }

    /// Block a profile whose integrity check failed and report it
    /// (`voice.integrity_mismatch`), as every load does.
    fn integrity_failed(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        id: VoiceProfileId,
        e: &CeError,
    ) -> CeError {
        self.block_integrity(st, Some(ctx.correlation), id, e)
    }

    /// [`Self::integrity_failed`] without a request context (sweep).
    fn block_integrity(
        &self,
        st: &mut State,
        correlation: Option<ce_core::ids::CorrelationId>,
        id: VoiceProfileId,
        e: &CeError,
    ) -> CeError {
        st.blocked.insert(id);
        self.audit(
            st,
            correlation,
            AuditSubsystem::Profiles,
            VoiceEvent::ProfileUpdateRefused {
                profile: id,
                code: codes::INTEGRITY_MISMATCH.into(),
            },
        );
        CeError::invalid_input(codes::INTEGRITY_MISMATCH, "profile integrity check failed")
            .with_context("detail", e.code().to_string())
    }

    fn deny_profile(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        scope: VoiceScope,
        id: VoiceProfileId,
        reason: DenyReason,
    ) {
        self.audit(
            st,
            Some(ctx.correlation),
            AuditSubsystem::Profiles,
            VoiceEvent::Authorization {
                scope,
                grant: ctx.grant,
                profile: Some(id),
                denied: Some(reason),
            },
        );
    }

    /// Load a profile for `ctx` (see the module docs), with full integrity
    /// (metadata and values); applies retention and anchor-grant status.
    fn load(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        scope: VoiceScope,
        id: VoiceProfileId,
    ) -> Result<ProfileRecord, CeError> {
        self.load_checked(st, ctx, scope, id, true)
    }

    /// Like [`Self::load`], but `verify_values: false` checks metadata
    /// integrity only and leaves the stored values unread (Phase 8.7
    /// comparison; the caller must run [`Self::check_values`] before any
    /// value is used).
    fn load_checked(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        scope: VoiceScope,
        id: VoiceProfileId,
        verify_values: bool,
    ) -> Result<ProfileRecord, CeError> {
        if st.blocked.contains(&id) {
            self.deny_profile(st, ctx, scope, id, DenyReason::ProfileNotActive);
            return Err(unavailable());
        }
        let Some(rec) = st.profiles.get(id).map_err(|e| store_failed(&e))? else {
            return Err(unavailable());
        };
        if rec.profile.subject != ctx.subject {
            self.deny_profile(st, ctx, scope, id, DenyReason::SubjectMismatch);
            return Err(unavailable());
        }
        let checked = if verify_values {
            self.check_record(&rec)
        } else {
            self.check_metadata(&rec)
        };
        if let Err(e) = checked {
            return Err(self.integrity_failed(st, ctx, id, &e));
        }
        self.refresh(st, rec, Some(ctx))?.ok_or_else(unavailable)
    }

    /// Apply retention and the anchor grant's status: an expired profile is
    /// erased, an anchor revoked is erased, an anchor expired or exhausted
    /// suspends an active profile. `None`: erased.
    ///
    /// **No unverified write-back (F-1).** Suspension changes only status
    /// and version, but the store writes whole records. So the suspended
    /// record is written only after it passes full verification
    /// ([`Self::verify`]: metadata and values), whatever the caller checked
    /// before. If verification fails, the profile is blocked, the failure is
    /// audited (code only), `voice.integrity_mismatch` is returned and
    /// **nothing is written**. This covers every caller: `load`, the
    /// metadata-only load of `compare_with_profile`, and `sweep`.
    fn refresh(
        &self,
        st: &mut State,
        rec: ProfileRecord,
        ctx: Option<&RequestContext>,
    ) -> Result<Option<ProfileRecord>, CeError> {
        let now = self.now();
        let corr = ctx.map(|c| c.correlation);
        let id = rec.profile.id;
        if rec.profile.expires_at.is_some_and(|t| now >= t) {
            self.run_erasure(
                st,
                VoiceErasureTarget::Profile { profile: id },
                ErasureCause::RetentionExpired,
                corr,
            );
            return Ok(None);
        }
        let anchor = st.grants.get(rec.anchor).map_err(|e| store_failed(&e))?;
        let anchor_status = anchor.map(|g| g.status_at(now));
        if anchor_status == Some(GrantStatus::Revoked) {
            self.run_erasure(
                st,
                VoiceErasureTarget::Profile { profile: id },
                ErasureCause::GrantRevoked,
                corr,
            );
            return Ok(None);
        }
        if rec.profile.status == ProfileStatus::Active && anchor_status != Some(GrantStatus::Active)
        {
            let id = rec.profile.id;
            let verified = match self.verify(rec) {
                Ok(v) => v,
                Err(e) => return Err(self.block_integrity(st, corr, id, &e)),
            };
            let rec = verified.into_inner();
            let mut next = rec.clone();
            next.profile.status = rec.profile.status.transition(ProfileStatus::Suspended)?;
            next.profile.version = rec
                .profile
                .version
                .checked_add(1)
                .ok_or_else(version_conflict)?;
            next.profile.seal();
            st.profiles
                .replace(next.clone(), rec.profile.version)
                .map_err(|e| store_failed(&e))?;
            self.audit(
                st,
                corr,
                AuditSubsystem::Profiles,
                VoiceEvent::Profile {
                    profile: id,
                    status: ProfileStatus::Suspended,
                    version: next.profile.version,
                },
            );
            return Ok(Some(next));
        }
        Ok(Some(rec))
    }

    fn require(
        &self,
        st: &mut State,
        ctx: &RequestContext,
        scope: VoiceScope,
        rec: &ProfileRecord,
        req: ProfileRequirement,
    ) -> Result<(), CeError> {
        let ok = match req {
            ProfileRequirement::None => true,
            ProfileRequirement::HoldsData(_) => rec.profile.status.holds_data(),
            ProfileRequirement::Active(_) => rec.profile.status == ProfileStatus::Active,
            ProfileRequirement::Suspended(_) => rec.profile.status == ProfileStatus::Suspended,
        };
        if !ok {
            self.deny_profile(st, ctx, scope, rec.profile.id, DenyReason::ProfileNotActive);
            return Err(not_authorized(DenyReason::ProfileNotActive));
        }
        Ok(())
    }

    /// Read a profile's metadata (summaries, characterization, provenance;
    /// no representation values). Scope `read_profile`.
    pub fn profile(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
    ) -> Result<VoiceProfile, CeError> {
        let mut st = self.lock()?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ReadProfile,
            ProfileRequirement::None,
            Some(id),
            true,
        )?;
        let rec = self.load(&mut st, ctx, VoiceScope::ReadProfile, id)?;
        let s = rec.profile.status;
        self.require(
            &mut st,
            ctx,
            VoiceScope::ReadProfile,
            &rec,
            ProfileRequirement::HoldsData(s),
        )?;
        self.audit(
            &mut st,
            Some(ctx.correlation),
            AuditSubsystem::Profiles,
            VoiceEvent::ProfileRead {
                profile: id,
                with_values: false,
            },
        );
        Ok(rec.profile)
    }

    /// Read an active profile's representation values (biometric). Scopes
    /// `read_profile` and `extract_representation`.
    pub fn profile_representations(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
    ) -> Result<Vec<VoiceRepresentation>, CeError> {
        let mut st = self.lock()?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ReadProfile,
            ProfileRequirement::None,
            Some(id),
            false,
        )?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ExtractRepresentation,
            ProfileRequirement::None,
            Some(id),
            true,
        )?;
        let rec = self.load(&mut st, ctx, VoiceScope::ExtractRepresentation, id)?;
        let s = rec.profile.status;
        self.require(
            &mut st,
            ctx,
            VoiceScope::ExtractRepresentation,
            &rec,
            ProfileRequirement::Active(s),
        )?;
        self.audit(
            &mut st,
            Some(ctx.correlation),
            AuditSubsystem::Profiles,
            VoiceEvent::ProfileRead {
                profile: id,
                with_values: true,
            },
        );
        Ok(rec.values)
    }

    /// Compare one stored profile representation with one caller-held
    /// representation (Phase 8.7), delegating to the injected
    /// [`Comparator`](crate::similarity::Comparator).
    ///
    /// **Scopes: `compare` and `extract_representation`, on the same
    /// grant.** Neither is enough alone. Comparison against arbitrary
    /// caller-held representations is extraction-equivalent: 32 crafted
    /// probes reconstruct a stored `ce.voice.stats` vector.
    ///
    /// **Order** (under the commit lock):
    /// 1. authorize both scopes (one use);
    /// 2. metadata-only load (blocked, subject, profile integrity, metadata
    ///    fingerprints; a failure blocks the profile);
    /// 3. retention and anchor refresh; a suspension write-back first fully
    ///    verifies the record, and a failure blocks it and writes nothing;
    /// 4. require `Active`;
    /// 5. select the stored representation of the probe's kind (none:
    ///    `Refused { kind_mismatch }`);
    /// 6. the comparator's metadata-only decision (`Comparator::decide`);
    ///    an incompatible pair is refused **without reading stored
    ///    values**;
    /// 7. stored-value integrity (a failure blocks the profile);
    /// 8. `Comparator::compare`;
    /// 9. audit `ProfileCompared { profile }`.
    ///
    /// **Returns** the comparator's `ComparisonOutcome` (an uncalibrated
    /// measurement, never a decision). Never returns stored values. It is not
    /// identification, verification or authentication. A host can still use
    /// it as a 1:1 verification primitive.
    pub fn compare_with_profile(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
        probe: &VoiceRepresentation,
    ) -> Result<ComparisonOutcome, CeError> {
        let mut st = self.lock()?;
        // 1. Both scopes; one use of the grant.
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::Compare,
            ProfileRequirement::None,
            Some(id),
            false,
        )?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ExtractRepresentation,
            ProfileRequirement::None,
            Some(id),
            true,
        )?;
        // 2–3. Metadata-only load, then refresh.
        let rec = self.load_checked(&mut st, ctx, VoiceScope::Compare, id, false)?;
        // 4. Active only.
        let s = rec.profile.status;
        self.require(
            &mut st,
            ctx,
            VoiceScope::Compare,
            &rec,
            ProfileRequirement::Active(s),
        )?;
        let audit_compared = |st: &mut State| {
            self.audit(
                st,
                Some(ctx.correlation),
                AuditSubsystem::Profiles,
                VoiceEvent::ProfileCompared { profile: id },
            );
        };
        // 5. The stored representation of the probe's kind (kinds are
        // unique per profile).
        let Some(stored) = rec.values.iter().find(|v| v.meta.kind == probe.meta.kind) else {
            audit_compared(&mut st);
            return Ok(ComparisonOutcome::Refused {
                compatibility: Compatibility::Incompatible {
                    reasons: vec![IncompatibilityReason::KindMismatch],
                },
            });
        };
        // 6. Metadata-only decision; refused pairs never reach the values.
        let max = self.settings.resources.max_representation_dims;
        let decision = self.comparator.decide(&stored.meta, &probe.meta, max)?;
        if decision != Compatibility::Compatible {
            audit_compared(&mut st);
            return Ok(ComparisonOutcome::Refused {
                compatibility: decision,
            });
        }
        // 7. Stored-value integrity before any value is used.
        if let Err(e) = self.check_values(&rec) {
            return Err(self.integrity_failed(&mut st, ctx, id, &e));
        }
        // 8. Delegate.
        let outcome = self.comparator.compare(stored, probe, max)?;
        // 9. Audit (no score, no reasons, no values).
        audit_compared(&mut st);
        Ok(outcome)
    }

    /// List the caller's subject's profiles (metadata only), at most
    /// `limit` (1..=`max_list`), ordered by id. Scope `read_profile`.
    /// Returns the page and whether more exist.
    pub fn list_profiles(
        &self,
        ctx: &RequestContext,
        limit: u32,
    ) -> Result<(Vec<ProfileListing>, bool), CeError> {
        if limit == 0 || limit > self.limits.max_list {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "list limit out of range",
            ));
        }
        let mut st = self.lock()?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ReadProfile,
            ProfileRequirement::None,
            None,
            true,
        )?;
        let mut out = Vec::new();
        let mut more = false;
        for id in st.profiles.ids().map_err(|e| store_failed(&e))? {
            if st.blocked.contains(&id) {
                continue;
            }
            let Some(rec) = st.profiles.get(id).map_err(|e| store_failed(&e))? else {
                continue;
            };
            if rec.profile.subject != ctx.subject || self.check_record(&rec).is_err() {
                continue;
            }
            let Some(rec) = self.refresh(&mut st, rec, Some(ctx))? else {
                continue;
            };
            if out.len() == limit as usize {
                more = true;
                break;
            }
            out.push(ProfileListing {
                id,
                status: rec.profile.status,
                version: rec.profile.version,
                kind: rec.profile.kind,
                created_at: rec.profile.created_at,
                expires_at: rec.profile.expires_at,
            });
        }
        Ok((out, more))
    }

    fn change_status(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
        expected_version: u32,
        to: ProfileStatus,
    ) -> Result<VoiceProfile, CeError> {
        let mut st = self.lock()?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ModifyProfile,
            ProfileRequirement::None,
            Some(id),
            true,
        )?;
        let rec = self.load(&mut st, ctx, VoiceScope::ModifyProfile, id)?;
        let s = rec.profile.status;
        let req = match to {
            ProfileStatus::Suspended => ProfileRequirement::Active(s),
            _ => ProfileRequirement::Suspended(s),
        };
        self.require(&mut st, ctx, VoiceScope::ModifyProfile, &rec, req)?;
        if rec.profile.version != expected_version {
            return Err(version_conflict());
        }
        let mut next = rec.clone();
        next.profile.status = rec.profile.status.transition(to)?;
        next.profile.version = rec
            .profile
            .version
            .checked_add(1)
            .ok_or_else(version_conflict)?;
        if to == ProfileStatus::Active {
            // The reactivating grant becomes the anchor: its revocation now
            // erases the profile, its expiry suspends it.
            next.anchor = ctx.grant;
        }
        next.profile.seal();
        st.profiles
            .replace(next.clone(), expected_version)
            .map_err(|e| {
                if e.code() == codes::VERSION_CONFLICT || e.code() == codes::PROFILE_UNAVAILABLE {
                    e
                } else {
                    store_failed(&e)
                }
            })?;
        self.audit(
            &mut st,
            Some(ctx.correlation),
            AuditSubsystem::Profiles,
            VoiceEvent::Profile {
                profile: id,
                status: to,
                version: next.profile.version,
            },
        );
        Ok(next.profile)
    }

    /// Suspend an active profile (`modify_profile`). It keeps its data but
    /// cannot be used until reactivated.
    pub fn suspend_profile(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
        expected_version: u32,
    ) -> Result<VoiceProfile, CeError> {
        self.change_status(ctx, id, expected_version, ProfileStatus::Suspended)
    }

    /// Reactivate a suspended profile (`modify_profile`, with a grant that
    /// is active and not exhausted). The grant becomes the profile's
    /// anchor.
    pub fn reactivate_profile(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
        expected_version: u32,
    ) -> Result<VoiceProfile, CeError> {
        self.change_status(ctx, id, expected_version, ProfileStatus::Active)
    }

    /// Update an active profile from one new sample (scopes `enroll` and
    /// `modify_profile`). See the module docs. `budget.cancel` is the
    /// operation's token: erasure or revocation cancels it.
    pub fn update_profile(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
        expected_version: u32,
        sample: &AnalysisRequest,
        budget: &Budget,
    ) -> Result<VoiceProfile, CeError> {
        let refuse = |st: &mut State, e: CeError| {
            self.audit(
                st,
                Some(ctx.correlation),
                AuditSubsystem::Profiles,
                VoiceEvent::ProfileUpdateRefused {
                    profile: id,
                    code: e.code().to_string(),
                },
            );
            e
        };
        // Phase A: admit and register as pending work.
        let (ticket, kinds, reference) = {
            let mut st = self.lock()?;
            self.authorize(
                &mut st,
                ctx,
                VoiceScope::ModifyProfile,
                ProfileRequirement::None,
                Some(id),
                false,
            )?;
            self.authorize(
                &mut st,
                ctx,
                VoiceScope::Enroll,
                ProfileRequirement::None,
                Some(id),
                true,
            )?;
            let rec = self.load(&mut st, ctx, VoiceScope::Enroll, id)?;
            let s = rec.profile.status;
            self.require(
                &mut st,
                ctx,
                VoiceScope::Enroll,
                &rec,
                ProfileRequirement::Active(s),
            )?;
            if rec.profile.version != expected_version {
                return Err(refuse(&mut st, version_conflict()));
            }
            let kinds: Vec<_> = rec.values.iter().map(|v| v.meta.kind).collect();
            check_sample(ctx, sample, &kinds).map_err(|e| refuse(&mut st, e))?;
            if st.pending.len() >= self.limits.max_pending_updates {
                self.audit(
                    &mut st,
                    Some(ctx.correlation),
                    AuditSubsystem::Profiles,
                    VoiceEvent::CapacityRefused {
                        limit: "max_pending_updates".into(),
                    },
                );
                return Err(CeError::new(
                    ce_core::ErrorCategory::QueueSaturated,
                    codes::CAPACITY_EXHAUSTED,
                    "too many profile updates in flight",
                ));
            }
            let ticket = st.next_ticket;
            st.next_ticket += 1;
            st.pending.insert(
                ticket,
                PendingUpdate {
                    profile: id,
                    grant: ctx.grant,
                    subject: ctx.subject.clone(),
                    session: ctx.session,
                    token: budget.cancel.clone(),
                },
            );
            (ticket, kinds, rec.values)
        };

        // Phase B: analyse (no commit lock held).
        let result = match self.pipeline.lock() {
            Ok(mut p) => p.run(sample, self.ids.as_ref(), self.clock.monotonic(), budget),
            Err(_) => Err(CeError::internal(
                codes::STORE_FAILED,
                "the analysis pipeline is unusable",
            )),
        };

        // Phase C: validate, recheck, compare-and-swap.
        let mut st = self.lock()?;
        if st.pending.remove(&ticket).is_none() {
            // Cancelled by erasure or revocation meanwhile.
            return Err(refuse(
                &mut st,
                CeError::new(
                    ce_core::ErrorCategory::Cancelled,
                    codes::CANCELLED,
                    "the update was cancelled",
                ),
            ));
        }
        let report = result.map_err(|e| refuse(&mut st, e))?;
        let accepted = match judge_sample(
            report,
            &kinds,
            &reference,
            self.settings.resources.max_representation_dims,
            budget,
        ) {
            SampleVerdict::Accept(a) => a,
            SampleVerdict::Incompatible(reasons) => {
                let names: Vec<String> = reasons.iter().map(|r| format!("{r:?}")).collect();
                return Err(refuse(
                    &mut st,
                    CeError::invalid_input(
                        codes::INCOMPATIBLE,
                        "the new representations are incompatible with the profile's",
                    )
                    .with_context("reasons", names.join(",")),
                ));
            }
            SampleVerdict::Unusable => {
                return Err(refuse(
                    &mut st,
                    CeError::invalid_input(
                        codes::INPUT_INVALID,
                        "the sample failed the quality gates",
                    ),
                ));
            }
            SampleVerdict::End(state, failure) => {
                let e = match (state, failure) {
                    (EnrollmentState::Cancelled, _) => CeError::new(
                        ce_core::ErrorCategory::Cancelled,
                        codes::CANCELLED,
                        "the update was cancelled",
                    ),
                    (_, Some(ce_core::voice::EnrollmentFailure::DeadlineExceeded)) => CeError::new(
                        ce_core::ErrorCategory::Timeout,
                        codes::DEADLINE_EXCEEDED,
                        "the update's deadline passed",
                    ),
                    (_, Some(ce_core::voice::EnrollmentFailure::TestDataRefused)) => {
                        CeError::invalid_input(
                            codes::TEST_DATA_REFUSED,
                            "scripted output cannot update a real profile",
                        )
                    }
                    (_, Some(ce_core::voice::EnrollmentFailure::InvalidRepresentation)) => {
                        CeError::invalid_input(
                            codes::INCOMPATIBLE,
                            "the new representations are malformed or incompatible with the profile",
                        )
                    }
                    _ => CeError::invalid_input(
                        codes::INPUT_INVALID,
                        "the sample could not be analysed",
                    ),
                };
                return Err(refuse(&mut st, e));
            }
        };
        // Recheck at the commit boundary.
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ModifyProfile,
            ProfileRequirement::None,
            Some(id),
            false,
        )?;
        self.authorize(
            &mut st,
            ctx,
            VoiceScope::Enroll,
            ProfileRequirement::None,
            Some(id),
            false,
        )?;
        let rec = self.load(&mut st, ctx, VoiceScope::Enroll, id)?;
        let s = rec.profile.status;
        self.require(
            &mut st,
            ctx,
            VoiceScope::Enroll,
            &rec,
            ProfileRequirement::Active(s),
        )?;
        if rec.profile.version != expected_version {
            return Err(refuse(&mut st, version_conflict()));
        }
        let characterization = match &rec.profile.characterization {
            Some(old) => {
                crate::characterization::update(old, &accepted.characterization)
                    .map_err(|e| refuse(&mut st, e))?
                    .characterization
            }
            None => accepted.characterization,
        };
        let mut next = rec.clone();
        next.values = accepted.representations;
        next.values
            .sort_by_key(|v| kinds.iter().position(|k| *k == v.meta.kind));
        next.profile.representations = next.values.iter().map(|v| v.summary()).collect();
        next.profile.characterization = Some(characterization);
        next.profile.provenance.samples = next.profile.provenance.samples.saturating_add(1);
        next.profile.provenance.speech_ms = next
            .profile
            .provenance
            .speech_ms
            .saturating_add(accepted.speech_ms);
        next.profile.version = rec
            .profile
            .version
            .checked_add(1)
            .ok_or_else(version_conflict)?;
        next.profile.seal();
        if let Err(e) = self.check_record(&next) {
            return Err(refuse(&mut st, e));
        }
        if let Err(e) = st.profiles.replace(next.clone(), expected_version) {
            let e = if e.code() == codes::VERSION_CONFLICT || e.code() == codes::PROFILE_UNAVAILABLE
            {
                e
            } else {
                store_failed(&e)
            };
            return Err(refuse(&mut st, e));
        }
        self.audit(
            &mut st,
            Some(ctx.correlation),
            AuditSubsystem::Profiles,
            VoiceEvent::Profile {
                profile: id,
                status: ProfileStatus::Active,
                version: next.profile.version,
            },
        );
        Ok(next.profile)
    }

    /// Delete one profile (`delete` scope): the erasure workflow.
    pub fn delete_profile(
        &self,
        ctx: &RequestContext,
        id: VoiceProfileId,
    ) -> Result<ce_core::voice::VoiceErasureReport, CeError> {
        self.erase(ctx, &VoiceErasureTarget::Profile { profile: id })
    }

    /// Host-level housekeeping:
    /// * erase profiles whose retention ended;
    /// * suspend profiles whose anchor grant expired or ran out;
    /// * expire enrollments that waited too long;
    /// * remove inactive grants that anchor nothing.
    pub fn sweep(&self) -> Result<SweepReport, CeError> {
        let mut st = self.lock()?;
        let now = self.now();
        let mut report = SweepReport::default();
        // Plan §11 (audit A-1, owner decision B): poll the consent of every
        // session holding a live grant; a withdrawal revokes the session's
        // grants and erases what they anchor. A consent-source error erases
        // nothing (access is already denied, fail closed).
        // A grant-store failure here skips the poll for this sweep only;
        // retention and the rest of the sweep still run (re-check C-13).
        let mut sessions = std::collections::BTreeSet::new();
        for g in st.grants.ids().unwrap_or_default() {
            if let Ok(Some(grant)) = st.grants.get(g) {
                if grant.revoked_at.is_none() {
                    sessions.insert(grant.session);
                }
            }
        }
        for session in sessions {
            if let Ok(ce_core::privacy::ConsentState::Revoked { .. }) =
                self.consent.voice_profile_consent(session)
            {
                st.withdrawn.insert(session);
            }
        }
        report.erasures_incomplete += self.apply_withdrawals(&mut st);
        for id in st.profiles.ids().map_err(|e| store_failed(&e))? {
            if st.blocked.contains(&id) {
                // Blocked records wait for a repeated erasure request.
                continue;
            }
            let Some(rec) = st.profiles.get(id).map_err(|e| store_failed(&e))? else {
                continue;
            };
            let (was_active, expired) = (
                rec.profile.status == ProfileStatus::Active,
                rec.profile.expires_at.is_some_and(|t| now >= t),
            );
            let refreshed = match self.refresh(&mut st, rec, None) {
                Ok(r) => r,
                // F-1: blocked, audited and not written; keep sweeping.
                Err(e) if e.code() == codes::INTEGRITY_MISMATCH => continue,
                Err(e) => return Err(e),
            };
            match refreshed {
                None if expired && st.blocked.contains(&id) => report.erasures_incomplete += 1,
                None if expired => report.profiles_expired += 1,
                None => {}
                Some(r) if was_active && r.profile.status == ProfileStatus::Suspended => {
                    report.profiles_suspended += 1
                }
                Some(_) => {}
            }
        }
        let due: Vec<_> = st
            .enrollments
            .iter()
            .filter(|(_, c)| {
                c.status.state == EnrollmentState::AwaitingInput
                    && now
                        >= super::add_ms(c.last_activity, self.settings.resources.enrollment_ttl_ms)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            if self
                .terminate(&mut st, id, EnrollmentState::Expired, None, None)
                .is_ok()
            {
                report.enrollments_expired += 1;
            }
        }
        let mut anchors = std::collections::BTreeSet::new();
        for id in st.profiles.ids().map_err(|e| store_failed(&e))? {
            if let Ok(Some(r)) = st.profiles.get(id) {
                anchors.insert(r.anchor);
            }
        }
        let busy: std::collections::BTreeSet<_> = st
            .enrollments
            .values()
            .map(|c| c.request.grant)
            .chain(st.pending.values().map(|p| p.grant))
            .collect();
        for g in st.grants.ids().map_err(|e| store_failed(&e))? {
            let Ok(Some(grant)) = st.grants.get(g) else {
                continue;
            };
            if grant.status_at(now) != GrantStatus::Active
                && !anchors.contains(&g)
                && !busy.contains(&g)
                && matches!(st.grants.remove(g), Ok(true))
            {
                report.grants_removed += 1;
            }
        }
        Ok(report)
    }
}

// ---------------------------------------------------------------- Phase 9

/// Phase 9 bridge: speaking with a profile voice is the `create` scope on
/// that profile. **`create` is not served** (`SERVED_SCOPES`), so today
/// every decision is `Deny { restricted }`, audited like any other
/// authorization. The rest of the decision (grant, consent, an active
/// profile of the same subject) is already written so that serving
/// `create` later is a policy change, not new code; it is not reachable
/// now and is not claimed as tested.
impl VoiceLifecycle {
    fn decide_voice_use(
        &self,
        use_: &ce_core::delivery::VoiceUse<'_>,
        admit: bool,
    ) -> ce_core::voice::PolicyDecision {
        use ce_core::voice::PolicyDecision;
        let deny = |reason| PolicyDecision::Deny { reason };
        let Ok(mut st) = self.lock() else {
            return deny(DenyReason::PolicyUnavailable);
        };
        let ctx = use_.context;
        if let Err(reason) = self.authorize_reason(
            &mut st,
            ctx,
            VoiceScope::Create,
            ProfileRequirement::None,
            use_.profile,
            admit,
        ) {
            return deny(reason);
        }
        let Some(id) = use_.profile else {
            return deny(DenyReason::ProfileNotActive);
        };
        let Ok(rec) = self.load(&mut st, ctx, VoiceScope::Create, id) else {
            return deny(DenyReason::ProfileNotActive);
        };
        let s = rec.profile.status;
        if self
            .require(
                &mut st,
                ctx,
                VoiceScope::Create,
                &rec,
                ProfileRequirement::Active(s),
            )
            .is_err()
        {
            return deny(DenyReason::ProfileNotActive);
        }
        PolicyDecision::Allow { grant: ctx.grant }
    }
}

impl ce_core::delivery::VoiceUseAuthorizer for VoiceLifecycle {
    fn authorize_voice_use(
        &self,
        use_: &ce_core::delivery::VoiceUse<'_>,
    ) -> ce_core::voice::PolicyDecision {
        self.decide_voice_use(use_, true)
    }

    fn recheck_voice_use(
        &self,
        use_: &ce_core::delivery::VoiceUse<'_>,
    ) -> ce_core::voice::PolicyDecision {
        self.decide_voice_use(use_, false)
    }
}
