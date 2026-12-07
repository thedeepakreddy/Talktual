//! Phase 8.7 remediation F-2: deterministic interleavings of
//! `compare_with_profile` with every lifecycle mutation.
//!
//! Stage D found that the original race tests (`lifecycle_compare.rs`) never
//! exercised their race boundaries: the update finished after the
//! comparisons, and no thread ever saw success followed by failure. Those
//! tests remain as stress tests only. This file forces each interleaving:
//!
//! * **Mid-comparison.** A gated comparator holds a comparison inside
//!   `Comparator::compare`. At that point authorization, the load, refresh,
//!   the `Active` check, the decision and the value check have all run under
//!   the commit lock. The mutation is then issued from another thread.
//!   Asserted:
//!   1. it does not complete while the comparison is held (bounded wait; the
//!      only timing-based assertion here, and it can only fail if the lock
//!      were missing, never spuriously pass a broken ordering on its own);
//!   2. the comparison returns the pre-mutation result;
//!   3. in the audit log, the comparison's records (two authorizations,
//!      then `ProfileCompared`) come before any record of the mutation, and
//!      the mutation's records follow (it was serialized after the whole
//!      comparison);
//!   4. the mutation then takes effect, and a later comparison sees it.
//! * **Mutation first.** The mutation completes, then the comparison runs
//!   and must see it.
//! * **Update in flight.** The update's analysis runs outside the lock (the
//!   real DSP analyzer behind the harness gate); comparisons during it see
//!   the old version whole.
//!
//! Invariant: each comparison is linearizable with respect to every
//! lifecycle mutation; it sees exactly the state before or after it, never
//! a mix, and never a stale authorization.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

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
/// How long a held comparison must keep a mutation from completing.
const HELD: Duration = Duration::from_millis(300);

/// The real cosine comparator, held at a gate inside `compare`.
#[derive(Debug)]
struct GatedComparator(Arc<Gate>);
impl Comparator for GatedComparator {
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
        a: &VoiceRepresentation,
        b: &VoiceRepresentation,
        max_dims: u32,
    ) -> Result<ComparisonOutcome, CeError> {
        self.0.pass();
        CosineComparator.compare(a, b, max_dims)
    }
}

struct Setup {
    h: Harness,
    cmp_gate: Arc<Gate>,
    anchor: VoiceGrant,
    id: VoiceProfileId,
    stored: VoiceRepresentation,
    probe: VoiceRepresentation,
    comparer: VoiceGrant,
    /// `compare_with_profile` on the stored representation, before any
    /// mutation.
    before: ComparisonOutcome,
}

fn setup_with_anchor_ttl(ttl_ms: u64) -> Setup {
    let cmp_gate = Arc::new(Gate::default());
    let h = harness_full(
        settings(),
        LifecycleLimits::default(),
        None,
        Arc::new(GatedComparator(cmp_gate.clone())),
    );
    let anchor = h.grant_with("subj-a", session(1), &ENROLL, ttl_ms, None);
    let id = enroll(&h, &anchor);
    let stored =
        h.lc.profile_representations(&ctx(&anchor), id)
            .unwrap()
            .remove(0);
    // The probe comes from another profile, anchored to another grant.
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
    let comparer = h.grant("subj-a", session(1), &BOTH);
    let before = CosineComparator.compare(&stored, &probe, MAX).unwrap();
    Setup {
        h,
        cmp_gate,
        anchor,
        id,
        stored,
        probe,
        comparer,
        before,
    }
}

fn setup() -> Setup {
    setup_with_anchor_ttl(3_600_000)
}

fn compare(s: &Setup) -> Result<ComparisonOutcome, CeError> {
    s.h.lc
        .compare_with_profile(&ctx(&s.comparer), s.id, &s.probe)
}

fn last_seq(s: &Setup) -> u64 {
    s.h.lc
        .audit_records()
        .unwrap()
        .last()
        .map(|r| r.seq)
        .unwrap_or(0)
}

/// The audit records written since `seq`, checked to start with the held
/// comparison's own records: its two authorizations, then its
/// `ProfileCompared`. Nothing from the mutation may come before them.
fn comparison_came_first(s: &Setup, seq: u64) -> Vec<VoiceAuditRecord> {
    let new: Vec<_> =
        s.h.lc
            .audit_records()
            .unwrap()
            .into_iter()
            .filter(|r| r.seq > seq)
            .collect();
    let at = new
        .iter()
        .position(|r| is_compared_record(r, s.id))
        .expect("the comparison was audited");
    for r in &new[..at] {
        assert!(
            matches!(
                r.event,
                VoiceEvent::Authorization { grant, denied: None, .. } if grant == s.comparer.id
            ),
            "a record of the mutation came before the comparison's: {r:?}"
        );
    }
    assert_eq!(at, 2, "compare + extract_representation authorizations");
    new[at + 1..].to_vec()
}

/// Hold a comparison inside the comparator, issue `mutate` from another
/// thread, check that it cannot complete meanwhile, then release. Returns
/// the comparison's result, the mutation's result, and the audit records
/// written after the comparison's own (checked to come first).
fn while_comparing<T: Send + 'static>(
    s: &Setup,
    mutate: impl FnOnce() -> T + Send + 'static,
) -> (Result<ComparisonOutcome, CeError>, T, Vec<VoiceAuditRecord>) {
    // Read before the hold: the audit log is behind the commit lock.
    let seq = last_seq(s);
    s.cmp_gate.arm();
    let comparison: JoinHandle<_> = {
        let (lc, g, id, p) = (s.h.lc.clone(), s.comparer.clone(), s.id, s.probe.clone());
        std::thread::spawn(move || lc.compare_with_profile(&ctx(&g), id, &p))
    };
    s.cmp_gate.wait_entered();
    let (issued_tx, issued_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let mutation = std::thread::spawn(move || {
        issued_tx.send(()).unwrap();
        let out = mutate();
        done_tx.send(()).unwrap();
        out
    });
    issued_rx.recv().unwrap();
    assert_eq!(
        done_rx.recv_timeout(HELD),
        Err(mpsc::RecvTimeoutError::Timeout),
        "a mutation completed while a comparison held the commit lock"
    );
    s.cmp_gate.release();
    let compared = comparison.join().unwrap();
    let mutated = mutation.join().unwrap();
    (compared, mutated, comparison_came_first(s, seq))
}

fn is_compared_record(r: &VoiceAuditRecord, id: VoiceProfileId) -> bool {
    matches!(r.event, VoiceEvent::ProfileCompared { profile } if profile == id)
}

fn grant(s: &Setup, scopes: &[VoiceScope]) -> RequestContext {
    ctx(&s.h.grant("subj-a", session(1), scopes))
}

// ------------------------------------------------------------ compare / update

#[test]
fn update_issued_mid_comparison_waits_and_the_comparison_sees_the_old_version() {
    let s = setup();
    let upd = s.h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::Enroll, VoiceScope::ModifyProfile],
    );
    let (lc, id, u) = (s.h.lc.clone(), s.id, upd.clone());
    let (compared, updated, after) = while_comparing(&s, move || {
        lc.update_profile(
            &ctx(&u),
            id,
            1,
            &sample_of(&u, &voice_clip(230.0, 2.0)),
            &Budget::unbounded(),
        )
    });
    assert!(
        !after.is_empty(),
        "the mutation was audited after the comparison"
    );
    assert_eq!(compared.unwrap(), s.before, "old version, whole");
    // The update analysed outside the lock, then committed after the
    // comparison, against the version the comparison left untouched.
    assert_eq!(updated.unwrap().version, 2);
    let after = compare(&s).unwrap();
    assert_ne!(after, s.before);
    let reader = grant(
        &s,
        &[VoiceScope::ReadProfile, VoiceScope::ExtractRepresentation],
    );
    let new_stored =
        s.h.lc
            .profile_representations(&reader, s.id)
            .unwrap()
            .remove(0);
    assert_eq!(
        after,
        CosineComparator
            .compare(&new_stored, &s.probe, MAX)
            .unwrap()
    );
}

#[test]
fn comparisons_during_an_update_in_flight_see_the_old_version_then_the_new() {
    let s = setup();
    let upd = s.h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::Enroll, VoiceScope::ModifyProfile],
    );
    // Hold the update inside the real analyzer (outside the commit lock).
    s.h.gate.arm();
    let update = {
        let (lc, id, u) = (s.h.lc.clone(), s.id, upd.clone());
        std::thread::spawn(move || {
            lc.update_profile(
                &ctx(&u),
                id,
                1,
                &sample_of(&u, &voice_clip(230.0, 2.0)),
                &Budget::unbounded(),
            )
        })
    };
    s.h.gate.wait_entered();
    // The update is pending: comparisons are not blocked by it and see
    // version 1 whole.
    for _ in 0..3 {
        assert_eq!(compare(&s).unwrap(), s.before);
    }
    s.h.gate.release();
    assert_eq!(update.join().unwrap().unwrap().version, 2);
    assert_ne!(compare(&s).unwrap(), s.before, "then version 2");
}

// ------------------------------------------------------------ compare / revocation

#[test]
fn anchor_revocation_mid_comparison_is_serialized_after_it() {
    let s = setup();
    let (lc, anchor) = (s.h.lc.clone(), s.anchor.id);
    let (compared, revoked, after) = while_comparing(&s, move || lc.revoke_grant(anchor));
    assert!(
        !after.is_empty(),
        "the mutation was audited after the comparison"
    );
    assert_eq!(compared.unwrap(), s.before);
    revoked.unwrap();
    assert_eq!(compare(&s).unwrap_err().code(), codes::PROFILE_UNAVAILABLE);
}

#[test]
fn anchor_revocation_first_makes_the_profile_unavailable() {
    let s = setup();
    s.h.lc.revoke_grant(s.anchor.id).unwrap();
    assert_eq!(compare(&s).unwrap_err().code(), codes::PROFILE_UNAVAILABLE);
}

#[test]
fn revoking_the_comparers_grant_mid_comparison_is_serialized_after_it() {
    // Stage D noted no test revoked the comparison grant itself.
    let s = setup();
    let (lc, g) = (s.h.lc.clone(), s.comparer.id);
    let (compared, revoked, after) = while_comparing(&s, move || lc.revoke_grant(g));
    assert!(
        !after.is_empty(),
        "the mutation was audited after the comparison"
    );
    assert_eq!(compared.unwrap(), s.before, "authorized when it began");
    revoked.unwrap();
    assert_eq!(compare(&s).unwrap_err().code(), codes::NOT_AUTHORIZED);
    assert_eq!(last_denial(&s.h), Some(DenyReason::GrantRevoked));
    // The profile itself is untouched (anchored to another grant).
    let other = grant(&s, &BOTH);
    assert_eq!(
        s.h.lc.compare_with_profile(&other, s.id, &s.probe).unwrap(),
        s.before
    );
}

#[test]
fn consent_withdrawal_mid_comparison_is_serialized_after_it() {
    let s = setup();
    let consent = s.h.consent.clone();
    let lc = s.h.lc.clone();
    // Consent is read by authorization, which the held comparison already
    // passed. Withdrawal plus a lifecycle call is the mutation.
    let (compared, (), _) = while_comparing(&s, move || {
        consent.set(session(1), ce_core::privacy::ConsentState::Denied);
        let _ = lc.status();
    });
    assert_eq!(compared.unwrap(), s.before);
    assert_eq!(compare(&s).unwrap_err().code(), codes::NOT_AUTHORIZED);
}

// ------------------------------------------------------------ compare / suspension

#[test]
fn suspension_mid_comparison_is_serialized_after_it() {
    let s = setup();
    let modify = grant(&s, &[VoiceScope::ModifyProfile]);
    let (lc, id, m) = (s.h.lc.clone(), s.id, modify.clone());
    let (compared, suspended, after) = while_comparing(&s, move || lc.suspend_profile(&m, id, 1));
    assert!(
        !after.is_empty(),
        "the mutation was audited after the comparison"
    );
    assert_eq!(compared.unwrap(), s.before);
    assert_eq!(suspended.unwrap().status, ProfileStatus::Suspended);
    assert_eq!(compare(&s).unwrap_err().code(), codes::NOT_AUTHORIZED);
    assert_eq!(last_denial(&s.h), Some(DenyReason::ProfileNotActive));
}

#[test]
fn suspension_first_refuses_the_comparison() {
    let s = setup();
    let modify = grant(&s, &[VoiceScope::ModifyProfile]);
    s.h.lc.suspend_profile(&modify, s.id, 1).unwrap();
    assert_eq!(compare(&s).unwrap_err().code(), codes::NOT_AUTHORIZED);
    assert_eq!(last_denial(&s.h), Some(DenyReason::ProfileNotActive));
}

#[test]
fn blocking_by_a_full_read_mid_comparison_is_serialized_after_it() {
    // Blocking is the lifecycle's reaction to an integrity failure. Here a
    // read that will find corrupted values is issued while a comparison is
    // held after its own (clean) value check.
    let s = setup();
    let reader = grant(&s, &[VoiceScope::ReadProfile]);
    let faults = s.h.faults.clone();
    let (lc, id) = (s.h.lc.clone(), s.id);
    let (compared, read, after) = while_comparing(&s, move || {
        faults.corrupt.store(true, Ordering::SeqCst);
        lc.profile(&reader, id)
    });
    assert!(
        !after.is_empty(),
        "the mutation was audited after the comparison"
    );
    s.h.faults.corrupt.store(false, Ordering::SeqCst);
    assert_eq!(compared.unwrap(), s.before);
    assert_eq!(read.unwrap_err().code(), codes::INTEGRITY_MISMATCH);
    assert_eq!(s.h.status().blocked, 1);
    assert_eq!(compare(&s).unwrap_err().code(), codes::PROFILE_UNAVAILABLE);
}

// ------------------------------------------------------------ compare / erasure

#[test]
fn erasure_mid_comparison_is_serialized_after_it() {
    let s = setup();
    let delete = grant(&s, &[VoiceScope::Delete]);
    let (lc, id) = (s.h.lc.clone(), s.id);
    let (compared, erased, after) = while_comparing(&s, move || lc.delete_profile(&delete, id));
    assert!(
        !after.is_empty(),
        "the mutation was audited after the comparison"
    );
    assert_eq!(compared.unwrap(), s.before);
    assert!(erased.unwrap().verified);
    assert_eq!(compare(&s).unwrap_err().code(), codes::PROFILE_UNAVAILABLE);
}

#[test]
fn erasure_first_makes_the_profile_unavailable() {
    let s = setup();
    let delete = grant(&s, &[VoiceScope::Delete]);
    assert!(s.h.lc.delete_profile(&delete, s.id).unwrap().verified);
    assert_eq!(compare(&s).unwrap_err().code(), codes::PROFILE_UNAVAILABLE);
}

#[test]
fn session_end_mid_comparison_is_serialized_after_it() {
    let s = setup();
    let lc = s.h.lc.clone();
    let (compared, ended, after) = while_comparing(&s, move || lc.end_session(session(1)));
    assert!(
        !after.is_empty(),
        "the mutation was audited after the comparison"
    );
    assert_eq!(compared.unwrap(), s.before);
    ended.unwrap();
    assert_eq!(s.h.status().profiles, 0);
}

// ------------------------------------------------------------ refresh / mutation

#[test]
fn a_comparisons_refresh_never_races_an_update_into_a_lost_or_corrupt_write() {
    // The anchor expires while an update is analysing. The comparison's
    // refresh applies the suspension in memory only (F-1): it writes
    // nothing, so it cannot bump the version under the update. The update's
    // own commit then performs the verified refresh (persisting the
    // suspension) and is refused because the profile is no longer active.
    let s = setup_with_anchor_ttl(1_000);
    let upd = s.h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::Enroll, VoiceScope::ModifyProfile],
    );
    s.h.gate.arm();
    let update = {
        let (lc, id, u) = (s.h.lc.clone(), s.id, upd.clone());
        std::thread::spawn(move || {
            lc.update_profile(
                &ctx(&u),
                id,
                1,
                &sample_of(&u, &voice_clip(230.0, 2.0)),
                &Budget::unbounded(),
            )
        })
    };
    s.h.gate.wait_entered();
    s.h.clock.advance_ms(1_000);
    let w0 = s.h.faults.profile_writes.load(Ordering::SeqCst);
    assert_eq!(compare(&s).unwrap_err().code(), codes::NOT_AUTHORIZED);
    assert_eq!(
        s.h.faults.profile_writes.load(Ordering::SeqCst),
        w0,
        "the comparison wrote nothing"
    );
    s.h.gate.release();
    let e = update.join().unwrap().unwrap_err();
    assert_eq!(e.code(), codes::NOT_AUTHORIZED, "{e:?}");
    assert_eq!(
        s.h.faults.profile_writes.load(Ordering::SeqCst),
        w0 + 1,
        "exactly one write: the verified suspension"
    );
    let reader = grant(&s, &[VoiceScope::ReadProfile]);
    let p = s.h.lc.profile(&reader, s.id).unwrap();
    assert_eq!((p.status, p.version), (ProfileStatus::Suspended, 2));
    // The update did not commit: reactivated, the values are the enrolled
    // ones.
    let modify = grant(&s, &[VoiceScope::ModifyProfile]);
    s.h.lc.reactivate_profile(&modify, s.id, 2).unwrap();
    let rr = grant(
        &s,
        &[VoiceScope::ReadProfile, VoiceScope::ExtractRepresentation],
    );
    assert_eq!(
        s.h.lc.profile_representations(&rr, s.id).unwrap().remove(0),
        s.stored
    );
}
