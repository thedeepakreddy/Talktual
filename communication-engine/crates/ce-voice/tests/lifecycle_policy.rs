//! Phase 8.4 M2: default-deny policy and grant lifecycle.

mod common;

use std::sync::atomic::Ordering;

use ce_core::ids::*;
use ce_core::privacy::ConsentState;
use ce_core::time::WallTime;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::lifecycle::policy::{PolicyInput, ProfileRequirement, SERVED_SCOPES, evaluate};
use common::*;
use uuid::Uuid;

fn base_grant() -> VoiceGrant {
    VoiceGrant {
        id: VoiceGrantId::from_uuid(Uuid::from_u128(5)),
        schema_version: GRANT_SCHEMA_VERSION,
        subject: subject("subj-a"),
        session: session(1),
        scopes: [VoiceScope::Enroll, VoiceScope::ReadProfile]
            .into_iter()
            .collect(),
        purpose: purpose(),
        granted_by: subject("consent-1"),
        granted_at: WallTime::from_unix_nanos(1_000),
        expires_at: WallTime::from_unix_nanos(10_000),
        max_uses: Some(2),
        uses: 0,
        revoked_at: None,
    }
}

fn eval(
    g: Option<&VoiceGrant>,
    ctx: &RequestContext,
    scope: VoiceScope,
    consent: Result<ConsentState, ()>,
    profile: ProfileRequirement,
    count_uses: bool,
    now: u64,
) -> PolicyDecision {
    evaluate(&PolicyInput {
        ctx,
        scope,
        grant: Ok(g),
        consent,
        profile,
        count_uses,
        now: WallTime::from_unix_nanos(now),
    })
}

fn denied(d: PolicyDecision) -> DenyReason {
    match d {
        PolicyDecision::Deny { reason } => reason,
        PolicyDecision::Allow { .. } => panic!("unexpectedly allowed"),
    }
}

const OK: Result<ConsentState, ()> = Ok(ConsentState::Granted {
    at: WallTime::from_unix_nanos(0),
});

#[test]
fn the_policy_denies_by_default_and_names_every_reason() {
    let g = base_grant();
    let c = ctx(&g);
    let none = ProfileRequirement::None;
    // Allowed only when everything matches.
    assert!(eval(Some(&g), &c, VoiceScope::Enroll, OK, none, true, 5_000).allowed());

    // Every scope the lifecycle does not serve is denied, even when granted.
    for s in VoiceScope::ALL {
        if SERVED_SCOPES.contains(&s) {
            continue;
        }
        let mut wide = g.clone();
        wide.scopes = VoiceScope::ALL.into_iter().collect();
        assert_eq!(
            denied(eval(Some(&wide), &c, s, OK, none, true, 5_000)),
            DenyReason::Restricted,
            "{s:?}"
        );
    }

    // Unreadable inputs fail closed.
    let d = evaluate(&PolicyInput {
        ctx: &c,
        scope: VoiceScope::Enroll,
        grant: Err(()),
        consent: OK,
        profile: none,
        count_uses: true,
        now: WallTime::from_unix_nanos(5_000),
    });
    assert_eq!(denied(d), DenyReason::PolicyUnavailable);
    assert_eq!(
        denied(eval(
            Some(&g),
            &c,
            VoiceScope::Enroll,
            Err(()),
            none,
            true,
            5_000
        )),
        DenyReason::PolicyUnavailable
    );
    assert_eq!(
        denied(eval(None, &c, VoiceScope::Enroll, OK, none, true, 5_000)),
        DenyReason::UnknownGrant
    );

    // Malformed grants are never used.
    for broken in [
        VoiceGrant {
            schema_version: 2,
            ..g.clone()
        },
        VoiceGrant {
            scopes: Default::default(),
            ..g.clone()
        },
        VoiceGrant {
            expires_at: WallTime::from_unix_nanos(500),
            ..g.clone()
        },
        VoiceGrant {
            uses: 3,
            ..g.clone()
        },
        VoiceGrant {
            id: VoiceGrantId::from_uuid(Uuid::from_u128(6)),
            ..g.clone()
        },
    ] {
        assert_eq!(
            denied(eval(
                Some(&broken),
                &c,
                VoiceScope::Enroll,
                OK,
                none,
                true,
                5_000
            )),
            DenyReason::InvalidGrant
        );
    }

    // Binding: subject, session, purpose.
    let mut other = c.clone();
    other.subject = subject("subj-b");
    assert_eq!(
        denied(eval(
            Some(&g),
            &other,
            VoiceScope::Enroll,
            OK,
            none,
            true,
            5_000
        )),
        DenyReason::SubjectMismatch
    );
    let mut other = c.clone();
    other.session = session(9);
    assert_eq!(
        denied(eval(
            Some(&g),
            &other,
            VoiceScope::Enroll,
            OK,
            none,
            true,
            5_000
        )),
        DenyReason::SessionMismatch
    );
    let mut other = c.clone();
    other.purpose = PurposeRef::parse("marketing.voice").unwrap();
    assert_eq!(
        denied(eval(
            Some(&g),
            &other,
            VoiceScope::Enroll,
            OK,
            none,
            true,
            5_000
        )),
        DenyReason::PurposeMismatch
    );

    // Expiry boundary: valid strictly before expires_at.
    assert!(eval(Some(&g), &c, VoiceScope::Enroll, OK, none, true, 9_999).allowed());
    assert_eq!(
        denied(eval(
            Some(&g),
            &c,
            VoiceScope::Enroll,
            OK,
            none,
            true,
            10_000
        )),
        DenyReason::GrantExpired
    );
    // Revocation overrides expiry.
    let revoked = VoiceGrant {
        revoked_at: Some(WallTime::from_unix_nanos(2_000)),
        ..g.clone()
    };
    assert_eq!(
        denied(eval(
            Some(&revoked),
            &c,
            VoiceScope::Enroll,
            OK,
            none,
            true,
            50_000
        )),
        DenyReason::GrantRevoked
    );
    // Exhaustion counts at admission only.
    let used = VoiceGrant {
        uses: 2,
        ..g.clone()
    };
    assert_eq!(
        denied(eval(
            Some(&used),
            &c,
            VoiceScope::Enroll,
            OK,
            none,
            true,
            5_000
        )),
        DenyReason::GrantExhausted
    );
    assert!(eval(Some(&used), &c, VoiceScope::Enroll, OK, none, false, 5_000).allowed());

    // Scope independence: an enroll grant does not allow deletion.
    assert_eq!(
        denied(eval(
            Some(&g),
            &c,
            VoiceScope::Delete,
            OK,
            none,
            true,
            5_000
        )),
        DenyReason::ScopeNotGranted
    );
    // Session consent: only an explicit grant counts.
    for cs in [
        ConsentState::Unknown,
        ConsentState::Denied,
        ConsentState::Revoked {
            at: WallTime::from_unix_nanos(1),
        },
    ] {
        assert_eq!(
            denied(eval(
                Some(&g),
                &c,
                VoiceScope::Enroll,
                Ok(cs),
                none,
                true,
                5_000
            )),
            DenyReason::SessionConsentMissing
        );
    }
    // Profile state.
    assert_eq!(
        denied(eval(
            Some(&g),
            &c,
            VoiceScope::ReadProfile,
            OK,
            ProfileRequirement::Active(ProfileStatus::Suspended),
            true,
            5_000
        )),
        DenyReason::ProfileNotActive
    );
    assert!(
        eval(
            Some(&g),
            &c,
            VoiceScope::ReadProfile,
            OK,
            ProfileRequirement::HoldsData(ProfileStatus::Suspended),
            true,
            5_000
        )
        .allowed()
    );
}

#[test]
fn grants_need_session_consent_and_a_working_consent_source() {
    let h = harness();
    let req = GrantRequest {
        subject: subject("subj-a"),
        session: session(1),
        scopes: [VoiceScope::Enroll].into_iter().collect(),
        purpose: purpose(),
        granted_by: subject("consent-1"),
        ttl_ms: 60_000,
        max_uses: None,
    };
    let e = h.lc.issue_grant(&req).unwrap_err();
    assert_eq!(e.code(), codes::NOT_AUTHORIZED);
    h.consent.set(
        session(1),
        ConsentState::Granted {
            at: WallTime::from_unix_nanos(T0),
        },
    );
    h.consent.fail.store(true, Ordering::SeqCst);
    assert_eq!(
        h.lc.issue_grant(&req).unwrap_err().code(),
        codes::NOT_AUTHORIZED
    );
    h.consent.fail.store(false, Ordering::SeqCst);
    let g = h.lc.issue_grant(&req).unwrap();
    assert_eq!(
        g.expires_at.unix_nanos() - g.granted_at.unix_nanos(),
        60_000_000_000
    );
    g.validate().unwrap();
    // Malformed requests are refused before anything is stored.
    let bad = GrantRequest {
        ttl_ms: 1,
        ..req.clone()
    };
    assert_eq!(
        h.lc.issue_grant(&bad).unwrap_err().code(),
        codes::INPUT_INVALID
    );
    // Purpose tokens exclude free text and contact details.
    for p in [
        "",
        "Voice Notes",
        "a@b.com",
        "+4412345",
        "has space",
        "1abc",
    ] {
        assert!(PurposeRef::parse(p).is_err(), "{p}");
    }
    assert!(PurposeRef::parse(&"a".repeat(65)).is_err());
}

#[test]
fn every_lifecycle_operation_is_denied_without_a_valid_grant() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let pid = enroll(&h, &g);
    let mut c = ctx(&g);
    c.grant = VoiceGrantId::from_uuid(Uuid::from_u128(424242));
    let b = ce_voice::Budget::unbounded();
    let mut forged = request(&g);
    forged.grant = c.grant;
    let results = [
        h.lc.begin_enrollment(&c, &forged).map(|_| ()),
        h.lc.profile(&c, pid).map(|_| ()),
        h.lc.profile_representations(&c, pid).map(|_| ()),
        h.lc.list_profiles(&c, 8).map(|_| ()),
        h.lc.suspend_profile(&c, pid, 1).map(|_| ()),
        h.lc.reactivate_profile(&c, pid, 1).map(|_| ()),
        h.lc.update_profile(&c, pid, 1, &sample_of(&g, &voice_clip(140.0, 2.0)), &b)
            .map(|_| ()),
        h.lc.delete_profile(&c, pid).map(|_| ()),
    ];
    for r in results {
        assert_eq!(r.unwrap_err().code(), codes::NOT_AUTHORIZED);
        assert_eq!(last_denial(&h), Some(DenyReason::UnknownGrant));
    }
    // The profile is untouched.
    assert_eq!(h.lc.profile(&ctx(&g), pid).unwrap().version, 1);
}

#[test]
fn analysis_permission_implies_nothing_else() {
    let h = harness();
    let g = h.grant(
        "subj-a",
        session(1),
        &[
            VoiceScope::Analyze,
            VoiceScope::Characterize,
            VoiceScope::Compare,
        ],
    );
    let e = h.lc.begin_enrollment(&ctx(&g), &request(&g)).unwrap_err();
    assert_eq!(e.code(), codes::NOT_AUTHORIZED);
    assert_eq!(last_denial(&h), Some(DenyReason::ScopeNotGranted));
    assert_eq!(h.status().enrollments, 0);
}

#[test]
fn revocation_blocks_at_once_is_idempotent_and_distinct_from_expiry() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let r1 = h.lc.revoke_grant(g.id).unwrap();
    assert!(!r1.already_revoked);
    assert_eq!(r1.erasure.state, ErasureState::Completed);
    r1.erasure.validate().unwrap();
    let r2 = h.lc.revoke_grant(g.id).unwrap();
    assert!(r2.already_revoked);
    assert_eq!(h.lc.grant_status(g.id).unwrap(), Some(GrantStatus::Revoked));
    let e = h.lc.begin_enrollment(&ctx(&g), &request(&g)).unwrap_err();
    assert_eq!(e.code(), codes::NOT_AUTHORIZED);
    assert_eq!(last_denial(&h), Some(DenyReason::GrantRevoked));
    // Revoked stays revoked after the expiry passes.
    h.clock.advance_ms(10 * 3_600_000);
    assert_eq!(h.lc.grant_status(g.id).unwrap(), Some(GrantStatus::Revoked));
    // Unknown grants cannot be revoked silently.
    assert_eq!(
        h.lc.revoke_grant(VoiceGrantId::from_uuid(Uuid::from_u128(1)))
            .unwrap_err()
            .code(),
        codes::INPUT_INVALID
    );

    // Expiry blocks too, with its own reason.
    let g2 = h.grant_with("subj-b", session(2), &ALL_LIFECYCLE, 1_000, None);
    h.clock.advance_ms(1_000);
    h.lc.begin_enrollment(&ctx(&g2), &request(&g2)).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::GrantExpired));
}

#[test]
fn use_limits_count_admissions_not_continuations() {
    let h = harness();
    let g = h.grant_with("subj-a", session(1), &ALL_LIFECYCLE, 3_600_000, Some(1));
    let c = ctx(&g);
    let e = h.lc.begin_enrollment(&c, &request(&g)).unwrap();
    // Continuing the admitted enrollment does not need another use.
    h.lc.add_sample(&c, e.id, &sample(&g), &ce_voice::Budget::unbounded())
        .unwrap();
    let done = h.lc.finish_enrollment(&c, e.id).unwrap();
    assert_eq!(done.state, EnrollmentState::Completed);
    // A new operation does.
    h.lc.profile(&c, done.profile.unwrap()).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::GrantExhausted));
}

#[test]
fn consent_withdrawal_and_policy_outage_fail_closed_everywhere() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let pid = enroll(&h, &g);
    let c = ctx(&g);
    // Withdrawal (another session, so the outage checks below keep their
    // data): denied at once. Since the 8.9 A-1 decision it also erases;
    // see `lifecycle_consent_withdrawal.rs`.
    let g2 = h.grant("subj-b", session(2), &ALL_LIFECYCLE);
    let pid2 = enroll(&h, &g2);
    h.consent.set(
        session(2),
        ConsentState::Revoked {
            at: WallTime::from_unix_nanos(T0 + 1),
        },
    );
    h.lc.profile(&ctx(&g2), pid2).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::SessionConsentMissing));
    h.consent.fail.store(true, Ordering::SeqCst);
    h.lc.profile(&c, pid).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::PolicyUnavailable));
    h.consent.fail.store(false, Ordering::SeqCst);
    // Grant store outage.
    h.faults.grant_get.store(1, Ordering::SeqCst);
    h.lc.profile(&c, pid).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::PolicyUnavailable));
    // Failing to record the use fails closed as well.
    h.faults.grant_put.store(1, Ordering::SeqCst);
    assert_eq!(
        h.lc.profile(&c, pid).unwrap_err().code(),
        codes::NOT_AUTHORIZED
    );
    assert_eq!(last_denial(&h), Some(DenyReason::PolicyUnavailable));
    // Back to normal.
    h.lc.profile(&c, pid).unwrap();
}

#[test]
fn grant_capacity_is_bounded_and_reported() {
    let mut s = settings();
    s.resources.max_grants = 3;
    let h = harness_with(s, Default::default(), None);
    for i in 0..3 {
        h.grant(&format!("subj-{i}"), session(1), &[VoiceScope::Enroll]);
    }
    h.consent.set(
        session(1),
        ConsentState::Granted {
            at: WallTime::from_unix_nanos(T0),
        },
    );
    let e =
        h.lc.issue_grant(&GrantRequest {
            subject: subject("subj-x"),
            session: session(1),
            scopes: [VoiceScope::Enroll].into_iter().collect(),
            purpose: purpose(),
            granted_by: subject("consent-1"),
            ttl_ms: 60_000,
            max_uses: None,
        })
        .unwrap_err();
    assert_eq!(e.code(), codes::CAPACITY_EXHAUSTED);
    assert!(h.lc.audit_records().unwrap().iter().any(|r| matches!(
        &r.event,
        VoiceEvent::CapacityRefused { limit } if limit == "max_grants"
    )));
    // Expired grants anchoring nothing are swept, freeing capacity.
    h.clock.advance_ms(4 * 3_600_000);
    assert_eq!(h.lc.sweep().unwrap().grants_removed, 3);
    h.grant("subj-y", session(1), &[VoiceScope::Enroll]);
}
