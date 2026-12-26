//! Phase 8.9, audit finding A-1, owner decision B (plan §11): withdrawing
//! a session's `voice_profile` consent revokes the session's grants and
//! erases what they anchor.
//!
//! When it happens:
//! * at the next critical section after any operation sees the withdrawal;
//! * at `sweep`, which polls every session holding a live grant.
//!
//! Consent-source failures and `Denied`/`Unknown` states deny without
//! erasing. No timing is involved: every step is a direct call.

mod common;

use std::sync::atomic::Ordering;

use ce_core::privacy::ConsentState;
use ce_core::time::WallTime;
use ce_core::voice::*;
use common::*;

fn withdraw(h: &Harness, s: ce_core::ids::SessionId) {
    h.consent.set(
        s,
        ConsentState::Revoked {
            at: WallTime::from_unix_nanos(T0 + 1),
        },
    );
}

fn restore(h: &Harness, s: ce_core::ids::SessionId) {
    h.consent.set(
        s,
        ConsentState::Granted {
            at: WallTime::from_unix_nanos(T0),
        },
    );
}

fn grant_revoked_events(h: &Harness, g: ce_core::ids::VoiceGrantId) -> Vec<u32> {
    h.lc.audit_records()
        .unwrap()
        .iter()
        .filter_map(|r| match &r.event {
            VoiceEvent::GrantRevoked {
                grant,
                profiles_revoked,
                ..
            } if *grant == g => Some(*profiles_revoked),
            _ => None,
        })
        .collect()
}

#[test]
fn a_withdrawal_seen_at_access_erases_the_sessions_data_and_nothing_else() {
    let h = harness();
    let g1 = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let p1 = enroll(&h, &g1);
    let g2 = h.grant("subj-b", session(2), &ALL_LIFECYCLE);
    let p2 = enroll(&h, &g2);
    assert_eq!(h.status().profiles, 2);

    withdraw(&h, session(1));
    // Denied at once.
    h.lc.profile(&ctx(&g1), p1).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::SessionConsentMissing));
    // Applied at the next critical section (here a status read).
    let st = h.status();
    assert_eq!(st.profiles, 1, "session 1's profile is erased");
    assert_eq!(st.blocked, 0);
    assert_eq!(
        h.lc.grant_status(g1.id).unwrap(),
        Some(GrantStatus::Revoked)
    );
    assert_eq!(grant_revoked_events(&h, g1.id), vec![1]);
    // The other session is untouched.
    h.lc.profile(&ctx(&g2), p2).unwrap();

    // Restoring consent does not resurrect anything: the grant stays
    // revoked and the profile is gone.
    restore(&h, session(1));
    h.lc.profile(&ctx(&g1), p1).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::GrantRevoked));
    assert_eq!(h.status().profiles, 1);
    // Applied once: no repeated revocation on later calls.
    assert_eq!(grant_revoked_events(&h, g1.id), vec![1]);
}

#[test]
fn sweep_erases_after_a_withdrawal_no_operation_has_seen() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    enroll(&h, &g);
    // An enrollment in progress under the same session.
    let c = ctx(&g);
    h.lc.begin_enrollment(&c, &request(&g)).unwrap();
    assert_eq!(h.status().enrollments, 1);

    withdraw(&h, session(1));
    // Nothing has observed the withdrawal yet: data still held.
    assert_eq!(h.status().profiles, 1);
    let report = h.lc.sweep().unwrap();
    assert_eq!(report.erasures_incomplete, 0);
    let st = h.status();
    assert_eq!(st.profiles, 0);
    assert_eq!(st.enrollments, 0, "the enrollment ended (revoked)");
    // Revoked, then removed by the same sweep's grant clean-up (it no
    // longer anchors anything).
    assert_eq!(grant_revoked_events(&h, g.id), vec![1]);
    assert_eq!(report.grants_removed, 1);
    assert_eq!(h.lc.grant_status(g.id).unwrap(), None);
    assert!(h.lc.audit_records().unwrap().iter().any(|r| matches!(
        r.event,
        VoiceEvent::Erasure {
            cause: ErasureCause::GrantRevoked,
            state: ErasureState::Completed,
            ..
        }
    )));
}

#[test]
fn only_an_explicit_withdrawal_erases() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let p = enroll(&h, &g);
    let c = ctx(&g);
    // A consent-source outage denies but never erases.
    h.consent.fail.store(true, Ordering::SeqCst);
    h.lc.profile(&c, p).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::PolicyUnavailable));
    h.lc.sweep().unwrap();
    h.consent.fail.store(false, Ordering::SeqCst);
    assert_eq!(h.status().profiles, 1);
    // `Denied` and `Unknown` deny but do not erase.
    for state in [ConsentState::Denied, ConsentState::Unknown] {
        h.consent.set(session(1), state);
        h.lc.profile(&c, p).unwrap_err();
        assert_eq!(last_denial(&h), Some(DenyReason::SessionConsentMissing));
        h.lc.sweep().unwrap();
        assert_eq!(h.status().profiles, 1);
    }
    restore(&h, session(1));
    h.lc.profile(&c, p).unwrap();
}

#[test]
fn a_caller_cannot_trigger_another_sessions_erasure() {
    let h = harness();
    let g1 = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let p1 = enroll(&h, &g1);
    // Session 2's consent is withdrawn; its caller presents session 1's
    // grant. The request is denied and session 1 keeps its data.
    withdraw(&h, session(2));
    let mut c = ctx(&g1);
    c.session = session(2);
    h.lc.profile(&c, p1).unwrap_err();
    assert_eq!(h.status().profiles, 1);
    assert_eq!(h.lc.grant_status(g1.id).unwrap(), Some(GrantStatus::Active));
    h.lc.profile(&ctx(&g1), p1).unwrap();
}

#[test]
fn a_store_failure_defers_the_withdrawal_and_access_stays_denied() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let p = enroll(&h, &g);
    withdraw(&h, session(1));
    h.lc.profile(&ctx(&g), p).unwrap_err();
    // The grant cannot be marked revoked: the withdrawal stays recorded
    // and the data stays (access remains denied by the consent check).
    h.faults.grant_put.store(1, Ordering::SeqCst);
    assert_eq!(h.status().profiles, 1);
    // Retried at the next critical section (every call takes the commit
    // lock, so this status read is that retry), now successfully.
    assert_eq!(h.status().profiles, 0);
    assert_eq!(grant_revoked_events(&h, g.id), vec![1]);
    assert_eq!(h.lc.grant_status(g.id).unwrap(), Some(GrantStatus::Revoked));
}

/// Re-check C-1: a withdrawal also revokes an anchor grant that has
/// expired but was never revoked, and erases the profile it anchors. This
/// holds both at access time and at `sweep`.
#[test]
fn a_withdrawal_erases_profiles_whose_anchor_grant_has_expired() {
    for via_sweep in [false, true] {
        let h = harness();
        let g = h.grant_with("subj-a", session(1), &ALL_LIFECYCLE, 60_000, None);
        let p = enroll(&h, &g);
        h.clock.advance_ms(120_000);
        assert_eq!(h.lc.grant_status(g.id).unwrap(), Some(GrantStatus::Expired));
        assert_eq!(h.status().profiles, 1);
        withdraw(&h, session(1));
        if via_sweep {
            h.lc.sweep().unwrap();
        } else {
            h.lc.profile(&ctx(&g), p).unwrap_err();
        }
        assert_eq!(h.status().profiles, 0, "via_sweep = {via_sweep}");
        assert_eq!(grant_revoked_events(&h, g.id), vec![1]);
    }
}

/// Re-check C-2: a grant-store read failure while a withdrawal is applied
/// keeps the session recorded, and the next critical section completes it.
#[test]
fn a_grant_read_failure_defers_the_withdrawal() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let p = enroll(&h, &g);
    withdraw(&h, session(1));
    h.lc.profile(&ctx(&g), p).unwrap_err();
    h.faults.grant_get.store(1, Ordering::SeqCst);
    assert_eq!(h.status().profiles, 1);
    assert_eq!(h.status().profiles, 0);
    assert_eq!(grant_revoked_events(&h, g.id), vec![1]);
}
