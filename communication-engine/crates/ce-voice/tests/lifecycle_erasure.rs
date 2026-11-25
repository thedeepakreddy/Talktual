//! Phase 8.4 M5: erasure orchestration, verification, idempotency, races
//! and store failure.

mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier};

use ce_core::ids::*;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::Budget;
use common::*;

fn gone(h: &Harness, g: &VoiceGrant, id: VoiceProfileId) {
    let c = ctx(g);
    assert_eq!(
        h.lc.profile(&c, id).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert_eq!(
        h.lc.profile_representations(&c, id).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert!(
        !h.lc
            .list_profiles(&c, 64)
            .unwrap()
            .0
            .iter()
            .any(|l| l.id == id)
    );
}

#[test]
fn deleting_a_profile_erases_and_verifies_and_repeats_idempotently() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let id = enroll(&h, &g);
    let r = h.lc.delete_profile(&c, id).unwrap();
    r.validate().unwrap();
    assert_eq!(r.state, ErasureState::Completed);
    assert_eq!(
        r.trace,
        vec![
            ErasureState::Requested,
            ErasureState::Authorized,
            ErasureState::DeletionPending,
            ErasureState::Deleting,
            ErasureState::VerificationPending,
            ErasureState::Completed
        ]
    );
    assert_eq!((r.profiles_erased, r.representations_erased), (1, 1));
    assert!(r.verified && r.remaining == 0);
    assert!(r.summary().verified);
    gone(&h, &g, id);
    // A repeat request is a completed no-op that says so.
    let r2 = h.lc.delete_profile(&c, id).unwrap();
    assert_eq!(
        (r2.state, r2.profiles_erased, r2.already_erased),
        (ErasureState::Completed, 0, 1)
    );
    // An update or reactivation prepared earlier cannot bring it back.
    assert_eq!(
        h.lc.reactivate_profile(&c, id, 1).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert_eq!(h.status().profiles, 0);
}

#[test]
fn suspended_profiles_and_whole_subjects_are_erased_with_pending_work() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let p1 = enroll(&h, &g);
    let p2 = enroll(&h, &g);
    h.lc.suspend_profile(&c, p2, 1).unwrap();
    let other = h.grant("subj-b", session(1), &ALL_LIFECYCLE);
    let keep = enroll(&h, &other);
    // An open enrollment with an accepted sample (candidate data).
    let e = h.lc.begin_enrollment(&c, &request(&g)).unwrap().id;
    h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
        .unwrap();
    let r =
        h.lc.erase(
            &c,
            &VoiceErasureTarget::Subject {
                subject: subject("subj-a"),
            },
        )
        .unwrap();
    r.validate().unwrap();
    assert_eq!(
        (r.state, r.profiles_erased, r.candidates_erased),
        (ErasureState::Completed, 2, 1)
    );
    gone(&h, &g, p1);
    gone(&h, &g, p2);
    assert_eq!(
        h.lc.enrollment_status(&c, e).unwrap().state,
        EnrollmentState::Cancelled
    );
    assert_eq!(h.status().enrollments, 0);
    // Other subjects are untouched; the grant itself is not revoked.
    h.lc.profile(&ctx(&other), keep).unwrap();
    assert_eq!(h.lc.grant_status(g.id).unwrap(), Some(GrantStatus::Active));
    // Erasing another subject or via host-only targets is refused.
    assert_eq!(
        h.lc.erase(
            &c,
            &VoiceErasureTarget::Subject {
                subject: subject("subj-b")
            }
        )
        .unwrap_err()
        .code(),
        codes::NOT_AUTHORIZED
    );
    for t in [
        VoiceErasureTarget::Session {
            session: session(1),
        },
        VoiceErasureTarget::Grant { grant: g.id },
    ] {
        assert_eq!(h.lc.erase(&c, &t).unwrap_err().code(), codes::INPUT_INVALID);
    }
    // Deletion needs the delete scope.
    let no_delete = h.grant("subj-b", session(1), &[VoiceScope::ReadProfile]);
    h.lc.delete_profile(&ctx(&no_delete), keep).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::ScopeNotGranted));
}

#[test]
fn ending_a_session_erases_its_profiles_enrollments_and_grants() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    let other = h.grant("subj-a", session(2), &ALL_LIFECYCLE);
    let keep = enroll(&h, &other);
    let e = h.lc.begin_enrollment(&ctx(&g), &request(&g)).unwrap().id;
    let r = h.lc.end_session(session(1)).unwrap();
    r.validate().unwrap();
    assert_eq!(
        (
            r.state,
            r.profiles_erased,
            r.candidates_erased,
            r.grants_removed
        ),
        (ErasureState::Completed, 1, 1, 1)
    );
    assert_eq!(h.lc.grant_status(g.id).unwrap(), None);
    h.lc.profile(&ctx(&other), keep).unwrap();
    gone(&h, &other, id);
    let _ = e;
    // Idempotent.
    let r = h.lc.end_session(session(1)).unwrap();
    assert_eq!((r.state, r.profiles_erased), (ErasureState::Completed, 0));
}

#[test]
fn store_failures_give_honest_incomplete_outcomes_and_stay_blocked() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    // A transient failure is absorbed by the bounded retry.
    let id = enroll(&h, &g);
    h.faults.remove.store(2, Ordering::SeqCst);
    let r = h.lc.delete_profile(&c, id).unwrap();
    assert_eq!(r.state, ErasureState::Completed);
    // A persistent failure: nothing deleted → Failed, still blocked.
    let id = enroll(&h, &g);
    h.faults.remove.store(3, Ordering::SeqCst);
    let r = h.lc.delete_profile(&c, id).unwrap();
    r.validate().unwrap();
    assert_eq!(
        (r.state, r.remaining, r.verified),
        (ErasureState::Failed, 1, false)
    );
    assert_eq!(r.failure.as_deref(), Some(codes::STORE_FAILED));
    assert!(!r.summary().verified);
    assert_eq!(h.status().blocked, 1);
    assert_eq!(
        h.lc.profile(&c, id).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    // Partial: one of two subject profiles fails → Incomplete.
    let id2 = enroll(&h, &g);
    h.faults.remove.store(3, Ordering::SeqCst);
    let r =
        h.lc.erase(
            &c,
            &VoiceErasureTarget::Subject {
                subject: subject("subj-a"),
            },
        )
        .unwrap();
    r.validate().unwrap();
    assert_eq!(
        (r.state, r.profiles_erased, r.remaining),
        (ErasureState::Incomplete, 1, 1)
    );
    // The retry completes.
    let r =
        h.lc.erase(
            &c,
            &VoiceErasureTarget::Subject {
                subject: subject("subj-a"),
            },
        )
        .unwrap();
    assert_eq!(r.state, ErasureState::Completed);
    assert_eq!(h.status().blocked, 0);
    gone(&h, &g, id);
    gone(&h, &g, id2);
    // A failed verification scan is not reported as complete.
    enroll(&h, &g);
    h.faults.ids.store(2, Ordering::SeqCst);
    let r =
        h.lc.erase(
            &c,
            &VoiceErasureTarget::Subject {
                subject: subject("subj-a"),
            },
        )
        .unwrap();
    assert_ne!(r.state, ErasureState::Completed);
    r.validate().unwrap();
}

#[test]
fn erasure_during_an_update_cancels_it_and_prevents_resurrection() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    h.gate.arm();
    let (lc, g2) = (h.lc.clone(), g.clone());
    let worker = std::thread::spawn(move || {
        lc.update_profile(&ctx(&g2), id, 1, &sample(&g2), &Budget::unbounded())
    });
    h.gate.wait_entered();
    let r = h.lc.delete_profile(&ctx(&g), id).unwrap();
    assert_eq!((r.state, r.updates_cancelled), (ErasureState::Completed, 1));
    h.gate.release();
    let e = worker.join().unwrap().unwrap_err();
    assert_eq!(e.code(), codes::CANCELLED);
    assert_eq!(h.status().profiles, 0, "not written back");
    gone(&h, &g, id);
}

#[test]
fn erasure_during_an_enrollment_leaves_no_profile() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = h.lc.begin_enrollment(&c, &request(&g)).unwrap().id;
    h.gate.arm();
    let (lc, c2, s) = (h.lc.clone(), c.clone(), sample(&g));
    let worker = std::thread::spawn(move || lc.add_sample(&c2, e, &s, &Budget::unbounded()));
    h.gate.wait_entered();
    let r =
        h.lc.erase(
            &c,
            &VoiceErasureTarget::Subject {
                subject: subject("subj-a"),
            },
        )
        .unwrap();
    assert_eq!(r.candidates_erased, 1);
    h.gate.release();
    let st = worker.join().unwrap().unwrap();
    assert_eq!(st.state, EnrollmentState::Cancelled);
    assert_eq!(
        h.lc.finish_enrollment(&c, e).unwrap().state,
        EnrollmentState::Cancelled
    );
    let s = h.status();
    assert_eq!((s.profiles, s.enrollments), (0, 0));
}

#[test]
fn revocation_during_an_update_aborts_it_and_erases_the_anchored_profile() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    h.gate.arm();
    let (lc, g2) = (h.lc.clone(), g.clone());
    let worker = std::thread::spawn(move || {
        lc.update_profile(&ctx(&g2), id, 1, &sample(&g2), &Budget::unbounded())
    });
    h.gate.wait_entered();
    let r = h.lc.revoke_grant(g.id).unwrap();
    assert_eq!(
        (r.erasure.profiles_erased, r.erasure.updates_cancelled),
        (1, 1)
    );
    h.gate.release();
    assert!(worker.join().unwrap().is_err());
    assert_eq!(h.status().profiles, 0);
}

#[test]
fn concurrent_repeated_erasures_delete_once() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    let n = 8;
    let barrier = Arc::new(Barrier::new(n));
    let workers: Vec<_> = (0..n)
        .map(|_| {
            let (lc, b, g) = (h.lc.clone(), barrier.clone(), g.clone());
            std::thread::spawn(move || {
                b.wait();
                lc.delete_profile(&ctx(&g), id).unwrap()
            })
        })
        .collect();
    let reports: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(reports.iter().map(|r| r.profiles_erased).sum::<u32>(), 1);
    assert!(reports.iter().all(|r| r.state == ErasureState::Completed));
    assert_eq!(
        reports.iter().filter(|r| r.already_erased == 1).count(),
        n - 1
    );
}

#[test]
fn reads_racing_a_deletion_see_all_or_nothing() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    let full = h.lc.profile_representations(&ctx(&g), id).unwrap();
    let barrier = Arc::new(Barrier::new(5));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (lc, b, g, full) = (h.lc.clone(), barrier.clone(), g.clone(), full.clone());
            std::thread::spawn(move || {
                b.wait();
                for _ in 0..200 {
                    match lc.profile_representations(&ctx(&g), id) {
                        Ok(v) => assert_eq!(v, full),
                        Err(e) => assert_eq!(e.code(), codes::PROFILE_UNAVAILABLE),
                    }
                }
            })
        })
        .collect();
    barrier.wait();
    h.lc.delete_profile(&ctx(&g), id).unwrap();
    for r in readers {
        r.join().unwrap();
    }
    gone(&h, &g, id);
}

#[test]
fn revocation_and_erasure_stay_distinct() {
    let h = harness();
    // Erasure does not revoke.
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    h.lc.delete_profile(&ctx(&g), id).unwrap();
    assert_eq!(h.lc.grant_status(g.id).unwrap(), Some(GrantStatus::Active));
    enroll(&h, &g);
    // Revoking a grant that anchors nothing erases nothing.
    let reader = h.grant("subj-a", session(1), &[VoiceScope::ReadProfile]);
    let r = h.lc.revoke_grant(reader.id).unwrap();
    assert_eq!(r.erasure.profiles_erased, 0);
    assert_eq!(h.status().profiles, 1);
    // Revocation of the anchor erases with cause grant_revoked.
    let r = h.lc.revoke_grant(g.id).unwrap();
    assert_eq!(r.erasure.cause, ErasureCause::GrantRevoked);
    assert_eq!(r.erasure.profiles_erased, 1);
    assert!(h.lc.audit_records().unwrap().iter().any(|rec| matches!(
        rec.event,
        VoiceEvent::Profile {
            status: ProfileStatus::Revoked,
            ..
        }
    )));
}

#[test]
fn the_phase_1_erasure_contract_is_implemented() {
    use ce_core::privacy::{DataErasure, ErasureScope};
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    fn ready<T>(f: impl Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("the lifecycle never waits"),
        }
    }
    let h = harness();
    let a = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let b = h.grant("subj-b", session(2), &ALL_LIFECYCLE);
    let pa = enroll(&h, &a);
    let pb = enroll(&h, &b);
    let lc: &dyn DataErasure = h.lc.as_ref();
    let r = ready(lc.erase(&ErasureScope::Subject {
        subject_ref: "subj-a".into(),
    }))
    .unwrap();
    assert_eq!((r.items_erased, r.verified), (1, true));
    gone(&h, &a, pa);
    // Malformed subject references are refused, not guessed.
    assert!(
        ready(lc.erase(&ErasureScope::Subject {
            subject_ref: "not a ref".into()
        }))
        .is_err()
    );
    let r = ready(lc.erase(&ErasureScope::Session {
        session_id: session(2),
    }))
    .unwrap();
    assert!(r.verified && r.items_erased >= 2, "{r:?}");
    assert_eq!(h.lc.grant_status(b.id).unwrap(), None);
    let _ = pb;
    // A failing store is reported as unverified.
    let c = h.grant("subj-c", session(3), &ALL_LIFECYCLE);
    enroll(&h, &c);
    h.faults.remove.store(3, Ordering::SeqCst);
    let r = ready(lc.erase(&ErasureScope::Subject {
        subject_ref: "subj-c".into(),
    }))
    .unwrap();
    assert!(!r.verified);
}
