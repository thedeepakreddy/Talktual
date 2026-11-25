//! Phase 8.4 contract tests: purpose binding, request context, grant
//! validation, erasure workflow and report, enrollment outcome classes,
//! audit records and the new events.

use std::collections::BTreeSet;

use ce_core::ids::*;
use ce_core::privacy::DataClass;
use ce_core::time::WallTime;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(v: &T) -> T {
    let back: T = serde_json::from_str(&serde_json::to_string(v).unwrap()).unwrap();
    assert_eq!(&back, v);
    back
}

#[test]
fn purposes_are_bounded_tokens_and_contexts_round_trip() {
    let p = PurposeRef::parse("accessibility.voice-notes_2").unwrap();
    round_trip(&p);
    assert!(serde_json::from_str::<PurposeRef>("\"Free text purpose\"").is_err());
    assert!(serde_json::from_str::<PurposeRef>("\"x@y.z\"").is_err());
    let ctx = RequestContext {
        subject: SubjectRef::parse("subj-1").unwrap(),
        session: SessionId::from_uuid(uid(1)),
        grant: VoiceGrantId::from_uuid(uid(2)),
        purpose: p,
        correlation: CorrelationId::from_uuid(uid(3)),
    };
    round_trip(&ctx);
}

fn grant() -> VoiceGrant {
    VoiceGrant {
        id: VoiceGrantId::from_uuid(uid(9)),
        schema_version: GRANT_SCHEMA_VERSION,
        subject: SubjectRef::parse("subj-1").unwrap(),
        session: SessionId::from_uuid(uid(2)),
        scopes: [VoiceScope::Enroll].into_iter().collect(),
        purpose: PurposeRef::parse("test.purpose").unwrap(),
        granted_by: SubjectRef::parse("consent-1").unwrap(),
        granted_at: WallTime::from_unix_nanos(1_000),
        expires_at: WallTime::from_unix_nanos(2_000),
        max_uses: Some(3),
        uses: 1,
        revoked_at: None,
    }
}

#[test]
fn grant_records_validate_their_shape() {
    let g = grant();
    g.validate().unwrap();
    round_trip(&g);
    let bad = [
        VoiceGrant {
            schema_version: 0,
            ..g.clone()
        },
        VoiceGrant {
            scopes: BTreeSet::new(),
            ..g.clone()
        },
        VoiceGrant {
            expires_at: WallTime::from_unix_nanos(1_000),
            ..g.clone()
        },
        VoiceGrant {
            expires_at: WallTime::from_unix_nanos(1_000 + (MAX_TTL + 1) * 1_000_000),
            ..g.clone()
        },
        VoiceGrant {
            max_uses: Some(0),
            ..g.clone()
        },
        VoiceGrant {
            uses: 4,
            ..g.clone()
        },
        VoiceGrant {
            revoked_at: Some(WallTime::from_unix_nanos(10)),
            ..g.clone()
        },
    ];
    for b in bad {
        assert_eq!(
            b.validate().unwrap_err().code(),
            codes::INPUT_INVALID,
            "{b:?}"
        );
    }
    // A grant JSON without a purpose is refused at deserialization.
    let mut v = serde_json::to_value(&g).unwrap();
    v.as_object_mut().unwrap().remove("purpose");
    assert!(serde_json::from_value::<VoiceGrant>(v).is_err());
    for r in [
        DenyReason::PurposeMismatch,
        DenyReason::InvalidGrant,
        DenyReason::PolicyUnavailable,
    ] {
        round_trip(&r);
        let e = PolicyDecision::Deny { reason: r }
            .into_result()
            .unwrap_err();
        assert_eq!(e.code(), codes::NOT_AUTHORIZED);
    }
}

const MAX_TTL: u64 = ce_core::voice::policy::MAX_GRANT_TTL_MS;

#[test]
fn erasure_transitions_are_exactly_the_documented_ones() {
    use ErasureState::*;
    let all = [
        Requested,
        Authorized,
        DeletionPending,
        Deleting,
        VerificationPending,
        Completed,
        Incomplete,
        Failed,
    ];
    let legal: BTreeSet<(usize, usize)> = [
        (Requested, Authorized),
        (Authorized, DeletionPending),
        (DeletionPending, Deleting),
        (Deleting, VerificationPending),
        (VerificationPending, Completed),
        (Deleting, Incomplete),
        (VerificationPending, Incomplete),
        (Requested, Failed),
        (Authorized, Failed),
        (DeletionPending, Failed),
        (Deleting, Failed),
        (VerificationPending, Failed),
    ]
    .iter()
    .map(|(a, b)| {
        (
            all.iter().position(|x| x == a).unwrap(),
            all.iter().position(|x| x == b).unwrap(),
        )
    })
    .collect();
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(
                a.can_transition(*b),
                legal.contains(&(i, j)),
                "{a:?} -> {b:?}"
            );
            if !legal.contains(&(i, j)) {
                assert_eq!(
                    a.transition(*b).unwrap_err().code(),
                    codes::INVALID_TRANSITION
                );
            }
        }
        round_trip(a);
    }
    for t in [Completed, Incomplete, Failed] {
        assert!(t.is_terminal());
    }
}

fn report(state: ErasureState, trace: Vec<ErasureState>) -> VoiceErasureReport {
    VoiceErasureReport {
        id: VoiceErasureId::from_uuid(uid(4)),
        target: VoiceErasureTarget::Subject {
            subject: SubjectRef::parse("subj-1").unwrap(),
        },
        cause: ErasureCause::Requested,
        state,
        trace,
        profiles_erased: 1,
        representations_erased: 1,
        candidates_erased: 0,
        updates_cancelled: 0,
        grants_removed: 0,
        already_erased: 0,
        remaining: 0,
        verified: true,
        failure: None,
    }
}

#[test]
fn erasure_reports_cannot_claim_more_than_they_did() {
    use ErasureState::*;
    let full = vec![
        Requested,
        Authorized,
        DeletionPending,
        Deleting,
        VerificationPending,
        Completed,
    ];
    let ok = report(Completed, full.clone());
    ok.validate().unwrap();
    round_trip(&ok);
    assert_eq!(ok.summary().items_erased, 1);
    assert!(ok.summary().verified);
    // Completed with something remaining, or unverified: refused.
    let mut r = ok.clone();
    r.remaining = 1;
    assert!(r.validate().is_err());
    let mut r = ok.clone();
    r.verified = false;
    assert!(r.validate().is_err());
    // An illegal trace: skipping verification.
    let mut r = ok.clone();
    r.trace = vec![Requested, Authorized, DeletionPending, Deleting, Completed];
    assert!(r.validate().is_err());
    // Incomplete must leave something; Failed must name a code.
    let mut inc = report(
        Incomplete,
        full[..4].iter().copied().chain([Incomplete]).collect(),
    );
    inc.verified = false;
    inc.remaining = 1;
    inc.validate().unwrap();
    assert!(!inc.summary().verified);
    inc.remaining = 0;
    assert!(inc.validate().is_err());
    let mut failed = report(Failed, vec![Requested, Failed]);
    failed.verified = false;
    assert!(failed.validate().is_err());
    failed.failure = Some(codes::NOT_AUTHORIZED.into());
    failed.validate().unwrap();
    for t in [
        VoiceErasureTarget::Profile {
            profile: VoiceProfileId::from_uuid(uid(1)),
        },
        VoiceErasureTarget::Session {
            session: SessionId::from_uuid(uid(1)),
        },
        VoiceErasureTarget::Grant {
            grant: VoiceGrantId::from_uuid(uid(1)),
        },
    ] {
        round_trip(&t);
    }
}

#[test]
fn every_enrollment_end_maps_to_one_outcome_class() {
    use EnrollmentFailure as F;
    use EnrollmentOutcome as O;
    use EnrollmentState as S;
    let cases = [
        (S::Completed, None, O::Completed),
        (S::Cancelled, None, O::Cancelled),
        (S::Revoked, None, O::AuthorizationFailure),
        (S::Expired, None, O::Timeout),
        (S::AwaitingInput, None, O::InProgress),
        (S::Failed, Some(F::InsufficientSpeech), O::InsufficientInput),
        (S::Failed, Some(F::UnusableInput), O::QualityFailure),
        (S::Failed, Some(F::NotAuthorized), O::AuthorizationFailure),
        (S::Failed, Some(F::DeadlineExceeded), O::Timeout),
        (S::Failed, Some(F::InvalidRepresentation), O::Rejected),
        (S::Failed, Some(F::TestDataRefused), O::Rejected),
        (S::Failed, Some(F::UnsupportedRepresentation), O::Rejected),
        (S::Failed, Some(F::StoreFailed), O::InternalFailure),
        (S::Failed, Some(F::AdapterFailed), O::InternalFailure),
        (S::Failed, Some(F::CapacityExhausted), O::InternalFailure),
    ];
    for (s, f, o) in cases {
        assert_eq!(O::of(s, f), o, "{s:?} {f:?}");
        round_trip(&o);
    }
}

#[test]
fn audit_records_and_new_events_are_operational() {
    let events = vec![
        VoiceEvent::Authorization {
            scope: VoiceScope::Enroll,
            grant: VoiceGrantId::from_uuid(uid(1)),
            profile: Some(VoiceProfileId::from_uuid(uid(2))),
            denied: Some(DenyReason::PurposeMismatch),
        },
        VoiceEvent::ProfileRead {
            profile: VoiceProfileId::from_uuid(uid(2)),
            with_values: true,
        },
        VoiceEvent::ProfileUpdateRefused {
            profile: VoiceProfileId::from_uuid(uid(2)),
            code: codes::VERSION_CONFLICT.into(),
        },
        VoiceEvent::Erasure {
            erasure: VoiceErasureId::from_uuid(uid(3)),
            cause: ErasureCause::GrantRevoked,
            state: ErasureState::Deleting,
        },
    ];
    let mut kinds = BTreeSet::new();
    for (i, e) in events.into_iter().enumerate() {
        kinds.insert(e.kind());
        let rec = VoiceAuditRecord {
            schema_version: AUDIT_SCHEMA_VERSION,
            seq: i as u64,
            at: WallTime::from_unix_nanos(5),
            correlation: Some(CorrelationId::from_uuid(uid(7))),
            subsystem: AuditSubsystem::Erasure,
            event: e,
        };
        rec.validate().unwrap();
        assert_eq!(rec.data_class(), DataClass::Operational);
        let back = round_trip(&rec);
        let json = serde_json::to_string(&back).unwrap();
        for forbidden in ["\"values\"", "\"samples\"", "\"subject\"", "\"purpose\""] {
            assert!(!json.contains(forbidden), "{forbidden} in {json}");
        }
        let mut bad = rec.clone();
        bad.schema_version = 2;
        assert_eq!(
            bad.validate().unwrap_err().code(),
            codes::UNSUPPORTED_VERSION
        );
    }
    assert_eq!(kinds.len(), 4);
}
