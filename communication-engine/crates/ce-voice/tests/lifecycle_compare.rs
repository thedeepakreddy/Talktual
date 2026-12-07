//! Phase 8.7: `VoiceLifecycle::compare_with_profile`, lifecycle comparison
//! of one stored profile representation with one caller-held
//! representation.
//!
//! The probes are representations the lifecycle itself produced (extracted
//! under `extract_representation`) or modified copies of them. The audio is
//! synthetic (`ce_voice::synth`). Nothing here measures biometric accuracy.

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier};

use ce_core::CeError;
use ce_core::ids::*;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::scripted::{ScriptedComparator, ScriptedComparison};
use ce_voice::{Budget, Comparator, CosineComparator, LifecycleLimits};
use common::*;
use uuid::Uuid;

const MAX: u32 = 1_024;
const ENROLL: [VoiceScope; 3] = [
    VoiceScope::Enroll,
    VoiceScope::ReadProfile,
    VoiceScope::ExtractRepresentation,
];
const BOTH: [VoiceScope; 2] = [VoiceScope::Compare, VoiceScope::ExtractRepresentation];

/// The real cosine comparator, counting how often each method runs.
#[derive(Debug, Default)]
struct Counting {
    decides: AtomicU32,
    compares: AtomicU32,
}
impl Comparator for Counting {
    fn capabilities(&self) -> VoiceCapabilities {
        CosineComparator.capabilities()
    }
    fn decide(
        &self,
        a: &RepresentationMeta,
        b: &RepresentationMeta,
        max_dims: u32,
    ) -> Result<Compatibility, CeError> {
        self.decides.fetch_add(1, Ordering::SeqCst);
        CosineComparator.decide(a, b, max_dims)
    }
    fn compare(
        &self,
        a: &VoiceRepresentation,
        b: &VoiceRepresentation,
        max_dims: u32,
    ) -> Result<ComparisonOutcome, CeError> {
        self.compares.fetch_add(1, Ordering::SeqCst);
        CosineComparator.compare(a, b, max_dims)
    }
}

struct Setup {
    h: Harness,
    counting: Arc<Counting>,
    owner: VoiceGrant,
    id: VoiceProfileId,
    /// The stored representation (obtained under `extract_representation`).
    stored: VoiceRepresentation,
}

fn setup_with(comparator: Option<Arc<dyn Comparator>>) -> Setup {
    let counting = Arc::new(Counting::default());
    let cmp: Arc<dyn Comparator> = comparator.unwrap_or_else(|| counting.clone());
    let h = harness_full(settings(), LifecycleLimits::default(), None, cmp);
    let owner = h.grant("subj-a", session(1), &ENROLL);
    let id = enroll(&h, &owner);
    let stored =
        h.lc.profile_representations(&ctx(&owner), id)
            .unwrap()
            .remove(0);
    Setup {
        h,
        counting,
        owner,
        id,
        stored,
    }
}

fn setup() -> Setup {
    setup_with(None)
}

fn comparer(s: &Setup) -> RequestContext {
    ctx(&s.h.grant("subj-a", session(1), &BOTH))
}

/// A compatible probe from another synthetic sample of the same subject.
fn other_probe(s: &Setup) -> VoiceRepresentation {
    let g = s.h.grant("subj-a", session(1), &ENROLL);
    let c = ctx(&g);
    let e = s.h.lc.begin_enrollment(&c, &request(&g)).unwrap();
    s.h.lc
        .add_sample(
            &c,
            e.id,
            &sample_of(&g, &voice_clip(190.0, 2.0)),
            &Budget::unbounded(),
        )
        .unwrap();
    let p = s.h.lc.finish_enrollment(&c, e.id).unwrap().profile.unwrap();
    s.h.lc.profile_representations(&c, p).unwrap().remove(0)
}

fn at_rate(r: &VoiceRepresentation, rate: u32) -> VoiceRepresentation {
    let mut p = r.clone();
    p.meta.source = Some(SourceFormat {
        sample_rate_hz: rate,
        ..p.meta.source.unwrap()
    });
    p
}

fn refused(reasons: &[IncompatibilityReason]) -> ComparisonOutcome {
    ComparisonOutcome::Refused {
        compatibility: Compatibility::Incompatible {
            reasons: reasons.to_vec(),
        },
    }
}

// ------------------------------------------------------------ authorization

#[test]
fn both_scopes_are_required_and_each_call_uses_the_grant_once() {
    let s = setup();
    let probe = other_probe(&s);
    for (scopes, missing) in [
        (
            &[VoiceScope::Compare][..],
            VoiceScope::ExtractRepresentation,
        ),
        (
            &[VoiceScope::ExtractRepresentation][..],
            VoiceScope::Compare,
        ),
        (
            &[VoiceScope::ReadProfile, VoiceScope::Enroll][..],
            VoiceScope::Compare,
        ),
    ] {
        let g = s.h.grant("subj-a", session(1), scopes);
        let e =
            s.h.lc
                .compare_with_profile(&ctx(&g), s.id, &probe)
                .unwrap_err();
        assert_eq!(e.code(), codes::NOT_AUTHORIZED, "{scopes:?}");
        let last =
            s.h.lc
                .audit_records()
                .unwrap()
                .into_iter()
                .rev()
                .find_map(|r| match r.event {
                    VoiceEvent::Authorization { scope, denied, .. } => Some((scope, denied)),
                    _ => None,
                })
                .unwrap();
        assert_eq!(
            last,
            (missing, Some(DenyReason::ScopeNotGranted)),
            "{scopes:?}"
        );
    }
    assert_eq!(s.counting.decides.load(Ordering::SeqCst), 0);
    // Both scopes: allowed. One use per call.
    let g =
        s.h.grant_with("subj-a", session(1), &BOTH, 3_600_000, Some(2));
    for _ in 0..2 {
        assert!(matches!(
            s.h.lc.compare_with_profile(&ctx(&g), s.id, &probe).unwrap(),
            ComparisonOutcome::Compared { .. }
        ));
    }
    s.h.lc
        .compare_with_profile(&ctx(&g), s.id, &probe)
        .unwrap_err();
    assert_eq!(last_denial(&s.h), Some(DenyReason::GrantExhausted));
    // Revocation and consent withdrawal deny at once.
    let g = s.h.grant("subj-a", session(1), &BOTH);
    s.h.lc.revoke_grant(g.id).unwrap();
    s.h.lc
        .compare_with_profile(&ctx(&g), s.id, &probe)
        .unwrap_err();
    assert_eq!(last_denial(&s.h), Some(DenyReason::GrantRevoked));
    let c = comparer(&s);
    s.h.consent
        .set(session(1), ce_core::privacy::ConsentState::Denied);
    s.h.lc.compare_with_profile(&c, s.id, &probe).unwrap_err();
    assert_eq!(last_denial(&s.h), Some(DenyReason::SessionConsentMissing));
}

#[test]
fn another_subject_cannot_compare_and_cannot_tell_the_profile_exists() {
    let s = setup();
    let other = s.h.grant("subj-b", session(1), &BOTH);
    let cross =
        s.h.lc
            .compare_with_profile(&ctx(&other), s.id, &s.stored)
            .unwrap_err();
    let unknown =
        s.h.lc
            .compare_with_profile(
                &ctx(&other),
                VoiceProfileId::from_uuid(Uuid::from_u128(999_999)),
                &s.stored,
            )
            .unwrap_err();
    assert_eq!(cross.code(), codes::PROFILE_UNAVAILABLE);
    assert_eq!(
        (cross.code(), cross.message()),
        (unknown.code(), unknown.message())
    );
    assert_eq!(s.counting.decides.load(Ordering::SeqCst), 0);
}

// ------------------------------------------------------------ delegation

#[test]
fn the_injected_comparator_does_the_comparison_and_the_result_is_unchanged() {
    let s = setup();
    let c = comparer(&s);
    let probe = other_probe(&s);
    let out = s.h.lc.compare_with_profile(&c, s.id, &probe).unwrap();
    let direct = CosineComparator.compare(&s.stored, &probe, MAX).unwrap();
    assert_eq!(out, direct, "bit-for-bit the comparator's own outcome");
    let ComparisonOutcome::Compared { score, method, .. } = &out else {
        panic!("{out:?}")
    };
    assert_eq!(score.semantics, SimilaritySemantics::UncalibratedMeasure);
    assert!(!score.calibrated);
    assert_eq!(method, "cosine");
    assert_eq!(
        (
            s.counting.decides.load(Ordering::SeqCst),
            s.counting.compares.load(Ordering::SeqCst)
        ),
        (1, 1)
    );
    // Self-comparison, and decide agrees with compare.
    match s.h.lc.compare_with_profile(&c, s.id, &s.stored).unwrap() {
        ComparisonOutcome::Compared { score, .. } => assert!((score.value - 1.0).abs() < 1e-6),
        o => panic!("{o:?}"),
    }
    assert_eq!(
        CosineComparator
            .decide(&s.stored.meta, &probe.meta, MAX)
            .unwrap(),
        Compatibility::Compatible
    );
    let far = at_rate(&probe, 48_000);
    assert_eq!(
        CosineComparator
            .decide(&s.stored.meta, &far.meta, MAX)
            .unwrap(),
        match CosineComparator.compare(&s.stored, &far, MAX).unwrap() {
            ComparisonOutcome::Refused { compatibility } => compatibility,
            o => panic!("{o:?}"),
        }
    );
    // A scripted comparator, injected instead, is the one consulted: it
    // does not recognize the real extractor and refuses.
    let sc = setup_with(Some(Arc::new(ScriptedComparator {
        behavior: ScriptedComparison::Score(0.42),
    })));
    assert_eq!(
        sc.h.lc
            .compare_with_profile(&comparer(&sc), sc.id, &sc.stored)
            .unwrap(),
        refused(&[IncompatibilityReason::UnrecognizedExtractor])
    );
}

#[test]
fn refusals_and_errors_are_typed_and_refused_pairs_are_never_compared() {
    let s = setup();
    let c = comparer(&s);
    let p = other_probe(&s);
    // Refusals (Ok, no score), decided from metadata.
    let mut version = p.clone();
    version.meta.provenance.version = "1.0.1".into();
    let mut kind = p.clone();
    kind.meta.kind = RepresentationKind::Style;
    let mut layout = p.clone();
    layout.meta.source = Some(SourceFormat {
        layout: ce_core::audio::ChannelLayout::Stereo,
        ..p.meta.source.unwrap()
    });
    for (probe, why) in [
        (
            at_rate(&p, 48_000),
            IncompatibilityReason::SampleRateMismatch,
        ),
        (layout, IncompatibilityReason::ChannelLayoutMismatch),
        (version, IncompatibilityReason::VersionMismatch),
        (kind, IncompatibilityReason::KindMismatch),
    ] {
        assert_eq!(
            s.h.lc.compare_with_profile(&c, s.id, &probe).unwrap(),
            refused(&[why])
        );
    }
    assert_eq!(
        s.counting.compares.load(Ordering::SeqCst),
        0,
        "never compared"
    );
    // Errors: invalid probe descriptors and values.
    let mut missing = p.clone();
    missing.meta.source = None;
    let e = s.h.lc.compare_with_profile(&c, s.id, &missing).unwrap_err();
    assert_eq!(e.code(), codes::REPRESENTATION_INVALID);
    assert!(format!("{e:?}").contains("missing_source_format"));
    let mut big = p.clone();
    big.meta.dims = MAX + 1;
    assert!(
        format!(
            "{:?}",
            s.h.lc.compare_with_profile(&c, s.id, &big).unwrap_err()
        )
        .contains("invalid_dimensions")
    );
    let n = p.values.len();
    let mut cases: Vec<Vec<f32>> = Vec::new();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut v = p.values.clone();
        v[3] = bad;
        cases.push(v);
    }
    cases.push(vec![0.0; n]);
    cases.push(vec![f32::MAX; n]);
    cases.push(p.values.iter().map(|v| v * 2.0).collect()); // non-unit
    cases.push(p.values[..n - 1].to_vec()); // count ≠ dims
    for v in cases {
        let mut probe = p.clone();
        probe.values = v;
        assert_eq!(
            s.h.lc
                .compare_with_profile(&c, s.id, &probe)
                .unwrap_err()
                .code(),
            codes::REPRESENTATION_INVALID
        );
    }
    // Nothing above blocked or changed the profile.
    assert_eq!(s.h.status().blocked, 0);
    assert_eq!(s.h.lc.profile(&ctx(&s.owner), s.id).unwrap().version, 1);
}

// ------------------------------------------------------------ metadata first and integrity

#[test]
fn incompatible_probes_never_reach_corrupted_stored_values() {
    let s = setup();
    let c = comparer(&s);
    let p = other_probe(&s);
    s.h.faults.corrupt.store(true, Ordering::SeqCst); // values only
    assert_eq!(
        s.h.lc
            .compare_with_profile(&c, s.id, &at_rate(&p, 48_000))
            .unwrap(),
        refused(&[IncompatibilityReason::SampleRateMismatch])
    );
    assert_eq!(s.h.status().blocked, 0, "stored values were never checked");
    assert_eq!(s.counting.compares.load(Ordering::SeqCst), 0);
    // A compatible probe reaches the value check: mismatch, blocked, and
    // the comparator never runs on corrupted values.
    let e = s.h.lc.compare_with_profile(&c, s.id, &p).unwrap_err();
    assert_eq!(e.code(), codes::INTEGRITY_MISMATCH);
    assert_eq!(s.h.status().blocked, 1);
    assert_eq!(s.counting.compares.load(Ordering::SeqCst), 0);
    s.h.faults.corrupt.store(false, Ordering::SeqCst);
    assert_eq!(
        s.h.lc
            .compare_with_profile(&c, s.id, &p)
            .unwrap_err()
            .code(),
        codes::PROFILE_UNAVAILABLE,
        "blocked from then on"
    );
}

#[test]
fn stored_metadata_tampering_is_caught_before_any_decision() {
    let s = setup();
    let c = comparer(&s);
    // The stored descriptor's rate changes; its values do not.
    s.h.faults.corrupt_meta.store(true, Ordering::SeqCst);
    let e =
        s.h.lc
            .compare_with_profile(&c, s.id, &at_rate(&s.stored, 44_100))
            .unwrap_err();
    assert_eq!(e.code(), codes::INTEGRITY_MISMATCH);
    assert_eq!(s.h.status().blocked, 1);
    assert_eq!(
        s.counting.decides.load(Ordering::SeqCst),
        0,
        "the tampered descriptor never reached the decision"
    );
    // The full load used by every other operation detects it too.
    s.h.faults.corrupt_meta.store(false, Ordering::SeqCst);
    let s2 = setup();
    s2.h.faults.corrupt_meta.store(true, Ordering::SeqCst);
    assert_eq!(
        s2.h.lc.profile(&ctx(&s2.owner), s2.id).unwrap_err().code(),
        codes::INTEGRITY_MISMATCH
    );
}

#[test]
fn the_metadata_fingerprint_covers_every_descriptor_field() {
    let s = setup();
    let base = s.stored.meta.clone();
    let fp = base.fingerprint();
    assert_eq!(fp, s.stored.summary().meta_fingerprint);
    assert_eq!(fp.len(), 16);
    type M = fn(&mut RepresentationMeta);
    let changes: [M; 10] = [
        |m| m.schema_version += 1,
        |m| m.kind = RepresentationKind::Style,
        |m| m.dims += 1,
        |m| m.normalization = Normalization::None,
        |m| m.provenance.version = "9".into(),
        |m| m.source_speech_ms += 1,
        |m| m.data_class = ce_core::privacy::DataClass::Operational,
        |m| m.extraction_fingerprint = "0000000000000000".into(),
        |m| m.source = None,
        |m| {
            if let Some(s) = m.source.as_mut() {
                s.layout = ce_core::audio::ChannelLayout::Stereo;
            }
        },
    ];
    for (i, f) in changes.into_iter().enumerate() {
        let mut m = base.clone();
        f(&mut m);
        assert_ne!(m.fingerprint(), fp, "field change {i}");
    }
    // It does not depend on the values.
    let mut v = s.stored.clone();
    v.values[0] += 0.5;
    assert_eq!(v.meta.fingerprint(), fp);
    assert_ne!(v.summary().fingerprint, s.stored.summary().fingerprint);
}

// ------------------------------------------------------------ lifecycle

#[test]
fn only_active_profiles_can_be_compared() {
    let s = setup();
    let c = comparer(&s);
    let o = ctx(&s.owner);
    // Explicit suspension.
    let modify =
        s.h.grant("subj-a", session(1), &[VoiceScope::ModifyProfile]);
    s.h.lc.suspend_profile(&ctx(&modify), s.id, 1).unwrap();
    s.h.lc
        .compare_with_profile(&c, s.id, &s.stored)
        .unwrap_err();
    assert_eq!(last_denial(&s.h), Some(DenyReason::ProfileNotActive));
    s.h.lc.reactivate_profile(&ctx(&modify), s.id, 2).unwrap();
    assert!(s.h.lc.compare_with_profile(&c, s.id, &s.stored).is_ok());
    // Anchor expiry suspends (the anchor is now `modify`'s grant).
    let short = s.h.grant_with(
        "subj-a",
        session(1),
        &[VoiceScope::ModifyProfile],
        1_000,
        None,
    );
    s.h.lc.suspend_profile(&ctx(&short), s.id, 3).unwrap();
    s.h.lc.reactivate_profile(&ctx(&short), s.id, 4).unwrap();
    s.h.clock.advance_ms(1_000);
    let c2 = comparer(&s);
    s.h.lc
        .compare_with_profile(&c2, s.id, &s.stored)
        .unwrap_err();
    assert_eq!(last_denial(&s.h), Some(DenyReason::ProfileNotActive));
    // Erasure.
    s.h.lc.end_session(session(1)).unwrap();
    let after = s.h.grant("subj-a", session(1), &BOTH);
    assert_eq!(
        s.h.lc
            .compare_with_profile(&ctx(&after), s.id, &s.stored)
            .unwrap_err()
            .code(),
        codes::PROFILE_UNAVAILABLE
    );
    let _ = o;
}

#[test]
fn retention_expiry_erases_before_any_comparison() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ENROLL);
    let c = ctx(&g);
    let mut req = request(&g);
    req.profile_kind = ProfileKind::Temporary { ttl_ms: 5_000 };
    let e = h.lc.begin_enrollment(&c, &req).unwrap();
    h.lc.add_sample(&c, e.id, &sample(&g), &Budget::unbounded())
        .unwrap();
    let id = h.lc.finish_enrollment(&c, e.id).unwrap().profile.unwrap();
    let stored = h.lc.profile_representations(&c, id).unwrap().remove(0);
    h.clock.advance_ms(5_000);
    let cmp = h.grant("subj-a", session(1), &BOTH);
    assert_eq!(
        h.lc.compare_with_profile(&ctx(&cmp), id, &stored)
            .unwrap_err()
            .code(),
        codes::PROFILE_UNAVAILABLE
    );
    assert_eq!(h.status().profiles, 0);
}

/// Stress test only (Phase 8.7 Stage D, F-2): the threads usually finish
/// before or after the revocation, so the race boundary is not reliably
/// exercised. Deterministic interleavings are in `lifecycle_compare_races.rs`.
#[test]
fn concurrent_revocation_is_linearizable() {
    let s = setup();
    let probe = other_probe(&s);
    let g = s.h.grant("subj-a", session(1), &BOTH);
    let n = 4;
    let barrier = Arc::new(Barrier::new(n + 1));
    let workers: Vec<_> = (0..n)
        .map(|_| {
            let (lc, b, g, p) = (s.h.lc.clone(), barrier.clone(), g.clone(), probe.clone());
            std::thread::spawn(move || {
                b.wait();
                (0..200)
                    .map(|_| lc.compare_with_profile(&ctx(&g), s.id, &p).is_ok())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    barrier.wait();
    // Revoking the anchor erases the profile; every later call fails.
    s.h.lc.revoke_grant(s.owner.id).unwrap();
    for w in workers {
        let oks = w.join().unwrap();
        if let Some(first_err) = oks.iter().position(|ok| !ok) {
            assert!(
                oks[first_err..].iter().all(|ok| !ok),
                "no success after the first failure"
            );
        }
    }
    // The compared profile is gone (the probe's own profile, anchored to
    // another grant, remains).
    assert_eq!(s.h.status().profiles, 1);
    assert_eq!(
        s.h.lc
            .compare_with_profile(&ctx(&g), s.id, &probe)
            .unwrap_err()
            .code(),
        codes::PROFILE_UNAVAILABLE
    );
}

/// Stress test only (Phase 8.7 Stage D, F-2): the update usually commits
/// after the comparing threads finish, so every comparison may see the old
/// version. Deterministic interleavings are in `lifecycle_compare_races.rs`.
#[test]
fn comparisons_racing_an_update_see_one_whole_version() {
    let s = setup();
    let probe = other_probe(&s);
    let g = s.h.grant("subj-a", session(1), &BOTH);
    let before = CosineComparator.compare(&s.stored, &probe, MAX).unwrap();
    let barrier = Arc::new(Barrier::new(3));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let (lc, b, g, p) = (s.h.lc.clone(), barrier.clone(), g.clone(), probe.clone());
            std::thread::spawn(move || {
                b.wait();
                (0..100)
                    .map(|_| lc.compare_with_profile(&ctx(&g), s.id, &p).unwrap())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    barrier.wait();
    let upd = s.h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::Enroll, VoiceScope::ModifyProfile],
    );
    s.h.lc
        .update_profile(
            &ctx(&upd),
            s.id,
            1,
            &sample_of(&upd, &voice_clip(230.0, 2.0)),
            &Budget::unbounded(),
        )
        .unwrap();
    let after_stored =
        s.h.lc
            .profile_representations(&ctx(&s.owner), s.id)
            .unwrap()
            .remove(0);
    let after = CosineComparator
        .compare(&after_stored, &probe, MAX)
        .unwrap();
    assert_ne!(before, after);
    for w in workers {
        for out in w.join().unwrap() {
            assert!(out == before || out == after, "{out:?}");
        }
    }
}

// ------------------------------------------------------------ privacy and audit

#[test]
fn comparison_audit_records_carry_only_the_profile_id() {
    let s = setup();
    let c = comparer(&s);
    let p = other_probe(&s);
    let out = s.h.lc.compare_with_profile(&c, s.id, &p).unwrap();
    let ComparisonOutcome::Compared { score, .. } = out else {
        panic!()
    };
    s.h.lc
        .compare_with_profile(&c, s.id, &at_rate(&p, 48_000))
        .unwrap();
    let only_compare = s.h.grant("subj-a", session(1), &[VoiceScope::Compare]);
    s.h.lc
        .compare_with_profile(&ctx(&only_compare), s.id, &p)
        .unwrap_err();
    let records = s.h.lc.audit_records().unwrap();
    let compared: Vec<_> = records
        .iter()
        .filter(|r| r.event.kind() == "profile_compared")
        .collect();
    assert_eq!(
        compared.len(),
        2,
        "one per completed comparison, refusals included"
    );
    for r in &compared {
        let v = serde_json::to_value(&r.event).unwrap();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, vec!["profile", "voice_event"]);
    }
    assert!(
        records.iter().any(|r| matches!(
            r.event,
            VoiceEvent::Authorization {
                scope: VoiceScope::ExtractRepresentation,
                denied: Some(DenyReason::ScopeNotGranted),
                ..
            }
        )),
        "denials are still audited"
    );
    let score_text = format!("{}", score.value);
    for r in &records {
        let json = serde_json::to_string(r).unwrap();
        for forbidden in [
            score_text.as_str(),
            "\"values\"",
            "\"score\"",
            "sample_rate",
            "48000",
            "rate_mismatch",
            "RateMismatch",
            "subj-a",
        ] {
            assert!(!json.contains(forbidden), "{forbidden} in {json}");
        }
    }
}

// ------------------------------------------------------------ documented contract

#[test]
fn the_documented_contract_states_the_exposure_honestly() {
    // Markdown wraps lines; compare with whitespace collapsed.
    let doc = include_str!("../../../docs/architecture/voice-comparison.md")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for must in [
        "extraction-equivalent",
        "`compare` and `extract_representation`",
        "`compare` alone is never sufficient",
        "not a least-privilege capability",
        "1:1 verification primitive",
        "not calibrated identity confidence",
        "makes no identity decision",
        "does not prevent probing",
        "no comparison budget",
    ] {
        assert!(doc.contains(must), "contract doc must state: {must}");
    }
    let policy = include_str!("../src/lifecycle/policy.rs");
    assert!(policy.contains("never sufficient alone"));
}
