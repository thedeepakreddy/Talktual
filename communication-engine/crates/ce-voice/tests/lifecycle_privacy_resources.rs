//! Phase 8.4 M5: audit privacy, bounded resources, saturation and stress.

mod common;

use std::sync::{Arc, Barrier};

use ce_core::privacy::DataClass;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::lifecycle::store::{InMemoryProfileStore, ProfileRecord, ProfileStore};
use ce_voice::{Budget, LifecycleLimits};
use common::*;

/// Run every lifecycle operation once.
fn full_scenario(h: &Harness) -> (VoiceGrant, Vec<VoiceRepresentation>) {
    let g = h.grant("subj-private-77", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let id = enroll(h, &g);
    h.lc.profile(&c, id).unwrap();
    let values = h.lc.profile_representations(&c, id).unwrap();
    h.lc.list_profiles(&c, 8).unwrap();
    h.lc.update_profile(&c, id, 1, &sample(&g), &Budget::unbounded())
        .unwrap();
    h.lc.suspend_profile(&c, id, 2).unwrap();
    h.lc.reactivate_profile(&c, id, 3).unwrap();
    h.lc.profile(
        &ctx(&h.grant("other-subject", session(1), &ALL_LIFECYCLE)),
        id,
    )
    .unwrap_err();
    h.lc.delete_profile(&c, id).unwrap();
    enroll(h, &g);
    h.lc.revoke_grant(g.id).unwrap();
    h.lc.end_session(session(1)).unwrap();
    (g, values)
}

#[test]
fn audit_records_are_operational_and_carry_no_voice_or_personal_data() {
    let h = harness();
    let (g, values) = full_scenario(&h);
    let records = h.lc.audit_records().unwrap();
    assert!(records.len() > 30, "{}", records.len());
    let mut kinds = std::collections::BTreeSet::new();
    for w in records.windows(2) {
        assert!(w[0].seq < w[1].seq, "ordered");
    }
    for r in &records {
        r.validate().unwrap();
        assert_eq!(r.data_class(), DataClass::Operational);
        assert_eq!(r.event.data_class(), DataClass::Operational);
        kinds.insert(r.event.kind());
        let json = serde_json::to_string(r).unwrap();
        for forbidden in [
            g.subject.as_str(),
            "other-subject",
            g.purpose.as_str(),
            g.granted_by.as_str(),
            "\"values\"",
            "\"samples\"",
            "\"characteristics\"",
            "\"audio\"",
        ] {
            assert!(!json.contains(forbidden), "{forbidden} in {json}");
        }
        for v in values[0].values.iter().take(8) {
            assert!(!json.contains(&format!("{v}")), "value {v} in {json}");
        }
    }
    for k in [
        "authorization",
        "grant_issued",
        "grant_revoked",
        "enrollment",
        "profile",
        "profile_read",
        "erasure",
        "erased",
    ] {
        assert!(kinds.contains(k), "missing {k}: {kinds:?}");
    }
    // Debug output is redacted as well.
    let dbg = format!("{:?}", h.lc);
    assert!(!dbg.contains(g.subject.as_str()));
    let mut store = InMemoryProfileStore::new(4);
    let rec = ProfileRecord {
        profile: VoiceProfile {
            id: ce_core::ids::VoiceProfileId::from_uuid(uuid::Uuid::from_u128(1)),
            schema_version: VOICE_SCHEMA_VERSION,
            version: 1,
            subject: g.subject.clone(),
            kind: ProfileKind::Session,
            status: ProfileStatus::Active,
            created_at: ce_core::time::WallTime::from_unix_nanos(0),
            expires_at: None,
            representations: vec![],
            characterization: None,
            provenance: ProfileProvenance {
                enrollment: ce_core::ids::EnrollmentId::from_uuid(uuid::Uuid::from_u128(2)),
                grant: g.id,
                samples: 1,
                speech_ms: 1,
            },
            integrity: ProfileIntegrity {
                algorithm: String::new(),
                cryptographic: false,
                fingerprint: String::new(),
            },
        },
        values: values.clone(),
        session: g.session,
        anchor: g.id,
    };
    let dbg = format!("{rec:?}");
    assert!(!dbg.contains(&format!("{}", values[0].values[0])), "{dbg}");
    assert!(!dbg.contains(g.subject.as_str()), "{dbg}");
    store.insert(rec).unwrap();
}

#[test]
fn audit_tombstones_and_finished_statuses_are_bounded() {
    let limits = LifecycleLimits {
        audit_capacity: 16,
        max_tombstones: 2,
        max_finished_enrollments: 2,
        ..Default::default()
    };
    let h = harness_with(settings(), limits, None);
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let ids: Vec<_> = (0..3).map(|_| enroll(&h, &g)).collect();
    for id in &ids {
        h.lc.delete_profile(&ctx(&g), *id).unwrap();
    }
    let s = h.status();
    assert_eq!(s.audit_records, 16);
    assert!(s.audit_dropped > 0);
    assert_eq!(s.tombstones, 2);
    // The oldest tombstone was dropped: its repeat erasure is now an
    // unknown id rather than "already erased" (no data either way).
    assert_eq!(
        h.lc.delete_profile(&ctx(&g), ids[0]).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert_eq!(
        h.lc.delete_profile(&ctx(&g), ids[2])
            .unwrap()
            .already_erased,
        1
    );
}

#[test]
fn pending_updates_are_bounded() {
    let limits = LifecycleLimits {
        max_pending_updates: 1,
        ..Default::default()
    };
    let h = harness_with(settings(), limits, None);
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    h.gate.arm();
    let (lc, g2) = (h.lc.clone(), g.clone());
    let worker = std::thread::spawn(move || {
        lc.update_profile(&ctx(&g2), id, 1, &sample(&g2), &Budget::unbounded())
    });
    h.gate.wait_entered();
    assert_eq!(
        h.lc.update_profile(&ctx(&g), id, 1, &sample(&g), &Budget::unbounded())
            .unwrap_err()
            .code(),
        codes::CAPACITY_EXHAUSTED
    );
    h.gate.release();
    worker.join().unwrap().unwrap();
    assert_eq!(h.status().pending_updates, 0);
}

#[test]
fn saturation_never_over_commits_and_cleans_up_everything() {
    let mut s = settings();
    s.resources.max_profiles = 6;
    s.resources.max_enrollments = 16;
    let h = harness_with(s, LifecycleLimits::default(), None);
    let n = 10;
    let barrier = Arc::new(Barrier::new(n));
    let workers: Vec<_> = (0..n)
        .map(|i| {
            let g = h.grant(&format!("subj-{i}"), session(1), &ALL_LIFECYCLE);
            let (lc, b) = (h.lc.clone(), barrier.clone());
            std::thread::spawn(move || {
                let c = ctx(&g);
                b.wait();
                let e = lc.begin_enrollment(&c, &request(&g)).unwrap().id;
                let budget = Budget::unbounded();
                if i % 5 == 4 {
                    budget.cancel.cancel();
                }
                let st = lc.add_sample(&c, e, &sample(&g), &budget).unwrap();
                if st.state.is_terminal() {
                    return st;
                }
                lc.finish_enrollment(&c, e).unwrap()
            })
        })
        .collect();
    let out: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let completed = out
        .iter()
        .filter(|s| s.state == EnrollmentState::Completed)
        .count();
    let cancelled = out
        .iter()
        .filter(|s| s.state == EnrollmentState::Cancelled)
        .count();
    let full = out
        .iter()
        .filter(|s| s.failure == Some(EnrollmentFailure::CapacityExhausted))
        .count();
    assert_eq!(cancelled, 2);
    assert_eq!(completed, 6, "{out:?}");
    assert_eq!(full, 2);
    for st in &out {
        st.validate().unwrap();
    }
    let st = h.status();
    assert_eq!((st.profiles, st.enrollments, st.pending_updates), (6, 0, 0));
    // Everything is erasable in one go.
    let r = h.lc.end_session(session(1)).unwrap();
    assert_eq!((r.state, r.profiles_erased), (ErasureState::Completed, 6));
    assert_eq!(h.status().profiles, 0);
}

#[test]
fn limits_are_validated() {
    LifecycleLimits::default().validate().unwrap();
    for bad in [
        LifecycleLimits {
            audit_capacity: 1,
            ..Default::default()
        },
        LifecycleLimits {
            max_tombstones: 0,
            ..Default::default()
        },
        LifecycleLimits {
            max_pending_updates: 0,
            ..Default::default()
        },
        LifecycleLimits {
            max_profiles_per_subject: 65,
            ..Default::default()
        },
        LifecycleLimits {
            max_list: 0,
            ..Default::default()
        },
        LifecycleLimits {
            store_retries: 6,
            ..Default::default()
        },
        LifecycleLimits {
            max_finished_enrollments: 0,
            ..Default::default()
        },
    ] {
        assert_eq!(bad.validate().unwrap_err().code(), codes::CONFIG_INVALID);
    }
}
