//! Phase 8.7 remediation F-1: no lifecycle read or housekeeping path may
//! write back a record whose stored values were not verified.
//!
//! Stage D found that `compare_with_profile` (metadata-only load) let
//! `refresh` re-seal and write back a record whose anchor grant had expired,
//! with values that had never been verified. A transient read corruption
//! therefore became permanent. The same gap existed in `sweep` (Phase 8.4),
//! which refreshed records without any integrity check.
//!
//! Invariant tested here: data that fails, or has not passed, value
//! integrity validation is never written to the profile store by a read,
//! comparison or sweep. Integrity failures follow the existing 8.4 policy
//! (the profile is blocked and reported); nothing is repaired, normalized or
//! silently erased.
//!
//! `Faults::profile_writes` counts every successful profile-store mutation,
//! so "unchanged" means nothing was written. The audio is synthetic.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use ce_core::CeError;
use ce_core::ids::*;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::{Budget, Comparator, CosineComparator, LifecycleLimits};
use common::*;

const MAX: u32 = 1_024;
const ENROLL: [VoiceScope; 3] = [
    VoiceScope::Enroll,
    VoiceScope::ReadProfile,
    VoiceScope::ExtractRepresentation,
];
const BOTH: [VoiceScope; 2] = [VoiceScope::Compare, VoiceScope::ExtractRepresentation];
const ANCHOR_TTL_MS: u64 = 1_000;

/// Cosine for the decision, then a failure instead of a score.
#[derive(Debug)]
struct FailingCompare;
impl Comparator for FailingCompare {
    fn capabilities(&self) -> VoiceCapabilities {
        CosineComparator.capabilities()
    }
    fn decide(
        &self,
        a: &RepresentationMeta,
        b: &RepresentationMeta,
        max_dims: u32,
    ) -> Result<Compatibility, CeError> {
        CosineComparator.decide(a, b, max_dims)
    }
    fn compare(
        &self,
        _: &VoiceRepresentation,
        _: &VoiceRepresentation,
        _: u32,
    ) -> Result<ComparisonOutcome, CeError> {
        Err(CeError::internal(
            "test.comparator_down",
            "injected failure",
        ))
    }
}

struct Setup {
    h: Harness,
    /// Anchor grant of the profile; expires after `ANCHOR_TTL_MS`.
    anchor: VoiceGrant,
    id: VoiceProfileId,
    /// The stored representation as enrolled (known good).
    stored: VoiceRepresentation,
    /// A compatible probe (from another profile of the same subject).
    probe: VoiceRepresentation,
    /// A long-lived grant with `compare` + `extract_representation`.
    comparer: RequestContext,
    /// A long-lived grant with `read_profile` + `extract_representation`.
    reader: RequestContext,
}

fn setup_with(comparator: Arc<dyn Comparator>) -> Setup {
    let h = harness_full(settings(), LifecycleLimits::default(), None, comparator);
    let anchor = h.grant_with("subj-a", session(1), &ENROLL, ANCHOR_TTL_MS, None);
    let id = enroll(&h, &anchor);
    let stored =
        h.lc.profile_representations(&ctx(&anchor), id)
            .unwrap()
            .remove(0);
    let other = h.grant("subj-a", session(1), &ENROLL);
    let c = ctx(&other);
    let e = h.lc.begin_enrollment(&c, &request(&other)).unwrap();
    h.lc.add_sample(
        &c,
        e.id,
        &sample_of(&other, &voice_clip(190.0, 2.0)),
        &Budget::unbounded(),
    )
    .unwrap();
    let pid = h.lc.finish_enrollment(&c, e.id).unwrap().profile.unwrap();
    let probe = h.lc.profile_representations(&c, pid).unwrap().remove(0);
    let comparer = ctx(&h.grant("subj-a", session(1), &BOTH));
    let reader = ctx(&h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::ReadProfile, VoiceScope::ExtractRepresentation],
    ));
    Setup {
        h,
        anchor,
        id,
        stored,
        probe,
        comparer,
        reader,
    }
}

fn setup() -> Setup {
    setup_with(Arc::new(CosineComparator))
}

fn writes(s: &Setup) -> u32 {
    s.h.faults.profile_writes.load(Ordering::SeqCst)
}

fn suspensions(s: &Setup) -> usize {
    s.h.lc
        .audit_records()
        .unwrap()
        .iter()
        .filter(|r| {
            matches!(
                r.event,
                VoiceEvent::Profile {
                    status: ProfileStatus::Suspended,
                    ..
                }
            )
        })
        .count()
}

/// Reactivate under a new grant (a full, verified load) and return the
/// stored representation.
fn reactivated_values(s: &Setup, version: u32) -> VoiceRepresentation {
    let modify =
        s.h.grant("subj-a", session(1), &[VoiceScope::ModifyProfile]);
    s.h.lc
        .reactivate_profile(&ctx(&modify), s.id, version)
        .unwrap();
    s.h.lc
        .profile_representations(&s.reader, s.id)
        .unwrap()
        .remove(0)
}

fn expire_anchor(s: &Setup) {
    s.h.clock.advance_ms(ANCHOR_TTL_MS);
}

// ------------------------------------------------------------ comparison path

/// Stage D experiment E1: one corrupted read plus an expired anchor grant.
/// Before the fix the comparison re-sealed and wrote the corrupted values
/// back, and a later clean read reported `integrity_mismatch`.
#[test]
fn a_comparison_never_writes_back_an_unverified_record() {
    let s = setup();
    expire_anchor(&s);
    let w0 = writes(&s);
    s.h.faults.corrupt.store(true, Ordering::SeqCst); // transient, values only
    let e =
        s.h.lc
            .compare_with_profile(&s.comparer, s.id, &s.probe)
            .unwrap_err();
    assert_eq!(e.code(), codes::NOT_AUTHORIZED, "suspended in effect");
    assert_eq!(last_denial(&s.h), Some(DenyReason::ProfileNotActive));
    assert_eq!(writes(&s), w0, "the comparison wrote nothing");
    assert_eq!(suspensions(&s), 0, "no suspension was persisted");
    assert_eq!(s.h.status().blocked, 0, "values were never read");

    // The corruption was transient: a clean full read verifies the values,
    // then persists the suspension over the known-good record.
    s.h.faults.corrupt.store(false, Ordering::SeqCst);
    let p = s.h.lc.profile(&s.reader, s.id).unwrap();
    assert_eq!(p.status, ProfileStatus::Suspended);
    assert_eq!(p.version, 2);
    assert_eq!(writes(&s), w0 + 1);
    assert_eq!(
        reactivated_values(&s, 2),
        s.stored,
        "the stored values are the enrolled ones"
    );
}

#[test]
fn persistent_value_corruption_is_blocked_by_the_next_full_read_not_persisted() {
    let s = setup();
    expire_anchor(&s);
    let w0 = writes(&s);
    s.h.faults.corrupt.store(true, Ordering::SeqCst);
    s.h.lc
        .compare_with_profile(&s.comparer, s.id, &s.probe)
        .unwrap_err();
    // A full read verifies before its refresh may write: mismatch, blocked
    // (the 8.4 policy), nothing written.
    assert_eq!(
        s.h.lc.profile(&s.reader, s.id).unwrap_err().code(),
        codes::INTEGRITY_MISMATCH
    );
    assert_eq!(s.h.status().blocked, 1);
    assert_eq!(writes(&s), w0);
    assert_eq!(suspensions(&s), 0);
    // Blocked from then on, for comparison as for every other read.
    s.h.faults.corrupt.store(false, Ordering::SeqCst);
    assert_eq!(
        s.h.lc
            .compare_with_profile(&s.comparer, s.id, &s.probe)
            .unwrap_err()
            .code(),
        codes::PROFILE_UNAVAILABLE
    );
}

#[test]
fn corrupted_metadata_with_an_expired_anchor_is_blocked_before_any_write() {
    let s = setup();
    expire_anchor(&s);
    let w0 = writes(&s);
    s.h.faults.corrupt_meta.store(true, Ordering::SeqCst);
    assert_eq!(
        s.h.lc
            .compare_with_profile(&s.comparer, s.id, &s.probe)
            .unwrap_err()
            .code(),
        codes::INTEGRITY_MISMATCH
    );
    assert_eq!(s.h.status().blocked, 1);
    assert_eq!(writes(&s), w0);
    assert_eq!(suspensions(&s), 0);
}

#[test]
fn refusals_comparisons_and_comparator_errors_never_write() {
    // Active profile, valid anchor: refusals and comparisons are pure reads.
    let s = setup();
    let w0 = writes(&s);
    let far = {
        let mut p = s.probe.clone();
        p.meta.source = Some(SourceFormat {
            sample_rate_hz: 48_000,
            ..p.meta.source.unwrap()
        });
        p
    };
    for _ in 0..3 {
        assert!(matches!(
            s.h.lc
                .compare_with_profile(&s.comparer, s.id, &far)
                .unwrap(),
            ComparisonOutcome::Refused { .. }
        ));
        assert!(matches!(
            s.h.lc
                .compare_with_profile(&s.comparer, s.id, &s.probe)
                .unwrap(),
            ComparisonOutcome::Compared { .. }
        ));
    }
    // Value corruption with a refused probe: refused, values unread,
    // nothing written. With a compatible probe: blocked, nothing written.
    s.h.faults.corrupt.store(true, Ordering::SeqCst);
    assert!(matches!(
        s.h.lc
            .compare_with_profile(&s.comparer, s.id, &far)
            .unwrap(),
        ComparisonOutcome::Refused { .. }
    ));
    assert_eq!(s.h.status().blocked, 0);
    assert_eq!(
        s.h.lc
            .compare_with_profile(&s.comparer, s.id, &s.probe)
            .unwrap_err()
            .code(),
        codes::INTEGRITY_MISMATCH
    );
    assert_eq!(s.h.status().blocked, 1);
    assert_eq!(writes(&s), w0, "no comparison outcome writes");

    // A comparator error leaves the record as it was.
    let f = setup_with(Arc::new(FailingCompare));
    let w0 = writes(&f);
    assert_eq!(
        f.h.lc
            .compare_with_profile(&f.comparer, f.id, &f.probe)
            .unwrap_err()
            .code(),
        "test.comparator_down"
    );
    assert_eq!(writes(&f), w0);
    assert_eq!(f.h.status().blocked, 0);
    let p = f.h.lc.profile(&f.reader, f.id).unwrap();
    assert_eq!((p.status, p.version), (ProfileStatus::Active, 1));

    // Comparison followed by persistence: the next authorized update starts
    // from the untouched version 1 and commits exactly one write.
    let upd = f.h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::Enroll, VoiceScope::ModifyProfile],
    );
    let w1 = writes(&f);
    f.h.lc
        .update_profile(
            &ctx(&upd),
            f.id,
            1,
            &sample_of(&upd, &voice_clip(230.0, 2.0)),
            &Budget::unbounded(),
        )
        .unwrap();
    assert_eq!(writes(&f), w1 + 1);
    assert_eq!(f.h.lc.profile(&f.reader, f.id).unwrap().version, 2);
}

#[test]
fn the_comparison_still_erases_on_retention_and_revocation_as_before() {
    // Erasure is the approved outcome for an expired retention or a revoked
    // anchor, whatever the values hold: the record is removed, not written.
    let s = setup();
    s.h.faults.corrupt.store(true, Ordering::SeqCst);
    s.h.lc.revoke_grant(s.anchor.id).unwrap();
    assert_eq!(
        s.h.lc
            .compare_with_profile(&s.comparer, s.id, &s.probe)
            .unwrap_err()
            .code(),
        codes::PROFILE_UNAVAILABLE
    );
    s.h.faults.corrupt.store(false, Ordering::SeqCst);
    assert_eq!(
        s.h.lc.profile(&s.reader, s.id).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert_eq!(s.h.status().blocked, 0);
}

// ------------------------------------------------------------ sweep

#[test]
fn sweep_never_writes_back_an_unverified_record() {
    let s = setup();
    expire_anchor(&s);
    let w0 = writes(&s);
    s.h.faults.corrupt.store(true, Ordering::SeqCst);
    let report = s.h.lc.sweep().unwrap();
    assert_eq!(
        report.profiles_suspended, 0,
        "the corrupted record is not suspended"
    );
    assert_eq!(s.h.status().blocked, 1, "it is blocked (8.4 policy)");
    assert_eq!(writes(&s), w0, "nothing written");
    assert_eq!(suspensions(&s), 0);
    assert!(
        s.h.lc.audit_records().unwrap().iter().any(|r| matches!(
            &r.event,
            VoiceEvent::ProfileUpdateRefused { profile, code }
                if *profile == s.id && code == codes::INTEGRITY_MISMATCH
        )),
        "reported"
    );
    s.h.faults.corrupt.store(false, Ordering::SeqCst);
    assert_eq!(
        s.h.lc.profile(&s.reader, s.id).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    // A blocked record is skipped by later sweeps (it waits for erasure).
    assert_eq!(s.h.lc.sweep().unwrap().profiles_suspended, 0);
    assert_eq!(writes(&s), w0);
}

#[test]
fn sweep_blocks_corrupted_metadata_and_still_suspends_clean_records() {
    let s = setup();
    expire_anchor(&s);
    let w0 = writes(&s);
    s.h.faults.corrupt_meta.store(true, Ordering::SeqCst);
    assert_eq!(s.h.lc.sweep().unwrap().profiles_suspended, 0);
    assert_eq!(s.h.status().blocked, 1);
    assert_eq!(writes(&s), w0);

    // Control: a clean record with an expired anchor is suspended and
    // written exactly once, as in 8.4.
    let c = setup();
    expire_anchor(&c);
    let w0 = writes(&c);
    assert_eq!(c.h.lc.sweep().unwrap().profiles_suspended, 1);
    assert_eq!(writes(&c), w0 + 1);
    assert_eq!(suspensions(&c), 1);
    let p = c.h.lc.profile(&c.reader, c.id).unwrap();
    assert_eq!((p.status, p.version), (ProfileStatus::Suspended, 2));
    assert_eq!(reactivated_values(&c, 2), c.stored);
}

#[test]
fn listing_never_writes_back_an_unverified_record() {
    // `list_profiles` skips records that fail the full check and refreshes
    // only verified ones.
    let s = setup();
    expire_anchor(&s);
    let w0 = writes(&s);
    s.h.faults.corrupt.store(true, Ordering::SeqCst);
    let (listed, _) = s.h.lc.list_profiles(&s.reader, 10).unwrap();
    assert!(listed.iter().all(|l| l.id != s.id));
    assert_eq!(writes(&s), w0);
    let _ = MAX;
}
