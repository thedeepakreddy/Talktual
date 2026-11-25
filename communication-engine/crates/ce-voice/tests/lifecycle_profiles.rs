//! Phase 8.4 M3: profile access, lifecycle, versioning, atomic updates,
//! integrity and retention.

mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier};

use ce_core::ids::*;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::Budget;
use common::*;
use uuid::Uuid;

#[test]
fn access_is_by_explicit_id_for_the_same_subject_only() {
    let h = harness();
    let a = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let b = h.grant("subj-b", session(1), &ALL_LIFECYCLE);
    let pa = enroll(&h, &a);
    // Metadata has summaries, never values.
    let p = h.lc.profile(&ctx(&a), pa).unwrap();
    let json = serde_json::to_string(&p).unwrap();
    assert!(!json.contains("\"values\""), "{json}");
    // Values need extract_representation as well as read_profile.
    let read_only = h.grant("subj-a", session(1), &[VoiceScope::ReadProfile]);
    h.lc.profile(&ctx(&read_only), pa).unwrap();
    assert_eq!(
        h.lc.profile_representations(&ctx(&read_only), pa)
            .unwrap_err()
            .code(),
        codes::NOT_AUTHORIZED
    );
    assert_eq!(last_denial(&h), Some(DenyReason::ScopeNotGranted));
    assert_eq!(h.lc.profile_representations(&ctx(&a), pa).unwrap().len(), 1);

    // Another subject's grant: indistinguishable from an unknown id.
    let cross = h.lc.profile(&ctx(&b), pa).unwrap_err();
    let unknown =
        h.lc.profile(
            &ctx(&b),
            VoiceProfileId::from_uuid(Uuid::from_u128(999_999)),
        )
        .unwrap_err();
    assert_eq!(cross.code(), codes::PROFILE_UNAVAILABLE);
    assert_eq!(cross.code(), unknown.code());
    assert_eq!(cross.message(), unknown.message());
    assert!(
        h.lc.audit_records().unwrap().iter().any(|r| matches!(
            r.event,
            VoiceEvent::Authorization { profile: Some(p), denied: Some(DenyReason::SubjectMismatch), .. } if p == pa
        )),
        "the audit keeps the precise reason"
    );
    for r in [
        h.lc.profile_representations(&ctx(&b), pa).map(|_| ()),
        h.lc.suspend_profile(&ctx(&b), pa, 1).map(|_| ()),
        h.lc.delete_profile(&ctx(&b), pa).map(|_| ()),
        h.lc.update_profile(&ctx(&b), pa, 1, &sample(&b), &Budget::unbounded())
            .map(|_| ()),
    ] {
        assert_eq!(r.unwrap_err().code(), codes::PROFILE_UNAVAILABLE);
    }
    assert_eq!(h.lc.profile(&ctx(&a), pa).unwrap().version, 1, "untouched");
}

#[test]
fn enumeration_is_subject_scoped_and_bounded() {
    let h = harness();
    let a = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let b = h.grant("subj-b", session(1), &ALL_LIFECYCLE);
    let mine: Vec<_> = (0..3).map(|_| enroll(&h, &a)).collect();
    enroll(&h, &b);
    let (page, more) = h.lc.list_profiles(&ctx(&a), 64).unwrap();
    assert!(!more);
    let mut ids: Vec<_> = page.iter().map(|l| l.id).collect();
    ids.sort();
    let mut want = mine.clone();
    want.sort();
    assert_eq!(ids, want, "only the grant's own subject");
    let (page, more) = h.lc.list_profiles(&ctx(&a), 2).unwrap();
    assert_eq!((page.len(), more), (2, true));
    for bad in [0, 65] {
        assert_eq!(
            h.lc.list_profiles(&ctx(&a), bad).unwrap_err().code(),
            codes::INPUT_INVALID
        );
    }
}

#[test]
fn suspend_and_reactivate_follow_the_state_machine_with_versions() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let id = enroll(&h, &g);
    let p = h.lc.suspend_profile(&c, id, 1).unwrap();
    assert_eq!((p.status, p.version), (ProfileStatus::Suspended, 2));
    p.validate(4).unwrap();
    // Invalid transitions are refused and change nothing.
    h.lc.suspend_profile(&c, id, 2).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::ProfileNotActive));
    // A suspended profile's values cannot be used, and it cannot be updated.
    h.lc.profile_representations(&c, id).unwrap_err();
    h.lc.update_profile(&c, id, 2, &sample(&g), &Budget::unbounded())
        .unwrap_err();
    // Metadata stays readable so the host can see the state.
    assert_eq!(
        h.lc.profile(&c, id).unwrap().status,
        ProfileStatus::Suspended
    );
    // A stale version is a conflict.
    assert_eq!(
        h.lc.reactivate_profile(&c, id, 1).unwrap_err().code(),
        codes::VERSION_CONFLICT
    );
    let p = h.lc.reactivate_profile(&c, id, 2).unwrap();
    assert_eq!((p.status, p.version), (ProfileStatus::Active, 3));
    h.lc.reactivate_profile(&c, id, 3).unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::ProfileNotActive));
}

#[test]
fn the_anchor_grant_governs_suspension_and_revocation() {
    let h = harness();
    let g1 = h.grant_with("subj-a", session(1), &ALL_LIFECYCLE, 10_000, None);
    let id = enroll(&h, &g1);
    // The anchor expires: the profile is suspended (data kept, unusable).
    h.clock.advance_ms(10_000);
    let g2 = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c2 = ctx(&g2);
    let p = h.lc.profile(&c2, id).unwrap();
    assert_eq!((p.status, p.version), (ProfileStatus::Suspended, 2));
    h.lc.profile_representations(&c2, id).unwrap_err();
    // Reactivation moves the anchor to the reactivating grant.
    h.lc.reactivate_profile(&c2, id, 2).unwrap();
    assert_eq!(h.lc.profile_representations(&c2, id).unwrap().len(), 1);
    // Revoking the old anchor no longer touches it.
    let r = h.lc.revoke_grant(g1.id).unwrap();
    assert_eq!(r.erasure.profiles_erased, 0);
    assert_eq!(h.lc.profile(&c2, id).unwrap().status, ProfileStatus::Active);
    // Revoking the current anchor erases it.
    let r = h.lc.revoke_grant(g2.id).unwrap();
    assert_eq!(r.erasure.profiles_erased, 1);
    assert_eq!(h.status().profiles, 0);
}

#[test]
fn updates_are_versioned_atomic_and_keep_no_history() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let id = enroll(&h, &g);
    let before = h.lc.profile_representations(&c, id).unwrap();
    let p =
        h.lc.update_profile(
            &c,
            id,
            1,
            &sample_of(&g, &voice_clip(180.0, 2.0)),
            &Budget::unbounded(),
        )
        .unwrap();
    assert_eq!(p.version, 2);
    assert_eq!(p.provenance.samples, 2);
    let after = h.lc.profile_representations(&c, id).unwrap();
    assert_eq!(after.len(), 1);
    assert_ne!(after[0].id, before[0].id, "replaced, not appended");
    assert_ne!(after[0].values, before[0].values);
    assert_eq!(
        compatibility(&before[0].meta, &after[0].meta),
        Compatibility::Compatible
    );
    // The stale version loses.
    assert_eq!(
        h.lc.update_profile(&c, id, 1, &sample(&g), &Budget::unbounded())
            .unwrap_err()
            .code(),
        codes::VERSION_CONFLICT
    );
    // A store failure at commit leaves the previous version intact.
    h.faults.replace.store(1, Ordering::SeqCst);
    assert_eq!(
        h.lc.update_profile(&c, id, 2, &sample(&g), &Budget::unbounded())
            .unwrap_err()
            .code(),
        codes::STORE_FAILED
    );
    assert_eq!(h.lc.profile(&c, id).unwrap().version, 2);
    assert_eq!(h.lc.profile_representations(&c, id).unwrap(), after);
    // Updates need both enroll and modify_profile.
    let only_modify = h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::ModifyProfile, VoiceScope::ReadProfile],
    );
    h.lc.update_profile(
        &ctx(&only_modify),
        id,
        2,
        &sample(&only_modify),
        &Budget::unbounded(),
    )
    .unwrap_err();
    assert_eq!(last_denial(&h), Some(DenyReason::ScopeNotGranted));
    // Synthetic input cannot update a profile either.
    let mut s = sample(&g);
    s.provenance.source = InputSource::Synthetic;
    assert_eq!(
        h.lc.update_profile(&c, id, 2, &s, &Budget::unbounded())
            .unwrap_err()
            .code(),
        codes::TEST_DATA_REFUSED
    );
    // An unusable sample changes nothing.
    h.lc.update_profile(
        &c,
        id,
        2,
        &sample_of(&g, &vec![0.0; RATE as usize * 2]),
        &Budget::unbounded(),
    )
    .unwrap_err();
    assert_eq!(h.lc.profile(&c, id).unwrap().version, 2);
}

#[test]
fn concurrent_updates_never_lose_an_update_silently() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    let n = 6;
    let barrier = Arc::new(Barrier::new(n));
    let workers: Vec<_> = (0..n)
        .map(|i| {
            let (lc, b, g) = (h.lc.clone(), barrier.clone(), g.clone());
            std::thread::spawn(move || {
                let s = sample_of(&g, &voice_clip(120.0 + 15.0 * i as f32, 1.5));
                b.wait();
                lc.update_profile(&ctx(&g), id, 1, &s, &Budget::unbounded())
            })
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let ok = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(ok, 1, "exactly one update on version 1 wins");
    for r in results.iter().filter_map(|r| r.as_ref().err()) {
        assert!(
            [codes::VERSION_CONFLICT, codes::CAPACITY_EXHAUSTED].contains(&r.code()),
            "{r:?}"
        );
    }
    assert_eq!(h.lc.profile(&ctx(&g), id).unwrap().version, 2);
    assert_eq!(h.status().pending_updates, 0);
}

#[test]
fn corrupted_records_are_blocked_never_returned() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let id = enroll(&h, &g);
    h.faults.corrupt.store(true, Ordering::SeqCst);
    assert_eq!(
        h.lc.profile_representations(&c, id).unwrap_err().code(),
        codes::INTEGRITY_MISMATCH
    );
    h.faults.corrupt.store(false, Ordering::SeqCst);
    // Blocked from then on, even though the store reads clean again.
    assert_eq!(
        h.lc.profile(&c, id).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert_eq!(h.status().blocked, 1);
    assert!(h.lc.list_profiles(&c, 8).unwrap().0.is_empty());
    // Erasure still removes it.
    let r = h.lc.delete_profile(&c, id).unwrap();
    assert_eq!((r.state, r.profiles_erased), (ErasureState::Completed, 1));
    assert_eq!(h.status().blocked, 0);
}

#[test]
fn retention_ends_temporary_profiles() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let mut req = request(&g);
    req.profile_kind = ProfileKind::Temporary { ttl_ms: 60_000 };
    let e = h.lc.begin_enrollment(&c, &req).unwrap();
    h.lc.add_sample(&c, e.id, &sample(&g), &Budget::unbounded())
        .unwrap();
    let id = h.lc.finish_enrollment(&c, e.id).unwrap().profile.unwrap();
    let p = h.lc.profile(&c, id).unwrap();
    assert_eq!(
        p.expires_at.unwrap().unix_nanos() - p.created_at.unix_nanos(),
        60_000_000_000
    );
    h.clock.advance_ms(60_000);
    assert_eq!(
        h.lc.profile(&c, id).unwrap_err().code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert_eq!(h.status().profiles, 0);
    // The sweep does the same without a caller.
    let id = enroll(&h, &g);
    let _ = id;
    let mut req = request(&g);
    req.profile_kind = ProfileKind::Temporary { ttl_ms: 1_000 };
    let e = h.lc.begin_enrollment(&c, &req).unwrap();
    h.lc.add_sample(&c, e.id, &sample(&g), &Budget::unbounded())
        .unwrap();
    h.lc.finish_enrollment(&c, e.id).unwrap();
    h.clock.advance_ms(1_000);
    let s = h.lc.sweep().unwrap();
    assert_eq!(s.profiles_expired, 1);
    assert_eq!(h.status().profiles, 1, "the session profile remains");
}

#[test]
fn profile_capacity_is_bounded() {
    let mut s = settings();
    s.resources.max_profiles = 2;
    let h = harness_with(s, Default::default(), None);
    let a = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let b = h.grant("subj-b", session(1), &ALL_LIFECYCLE);
    enroll(&h, &a);
    enroll(&h, &a);
    let c = ctx(&b);
    let e = h.lc.begin_enrollment(&c, &request(&b)).unwrap();
    h.lc.add_sample(&c, e.id, &sample(&b), &Budget::unbounded())
        .unwrap();
    let done = h.lc.finish_enrollment(&c, e.id).unwrap();
    assert_eq!(done.failure, Some(EnrollmentFailure::CapacityExhausted));
    assert_eq!(h.status().profiles, 2);
}
