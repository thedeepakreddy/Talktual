//! Phase 8.4 M4: explicit enrollment, candidates, commit and cleanup.

mod common;

use std::sync::atomic::Ordering;
use std::time::Instant;

use ce_core::ids::*;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::analyzer::DspAnalyzer;
use ce_voice::representation::{Representer, StatsRepresenter};
use ce_voice::scripted::{
    ScriptedAnalyzer, ScriptedBehavior, ScriptedRepresentation, ScriptedRepresenter,
};
use ce_voice::{Budget, CancelToken, LifecycleLimits, VoiceAnalyzer};
use common::*;
use uuid::Uuid;

fn open(h: &Harness, g: &VoiceGrant) -> EnrollmentId {
    h.lc.begin_enrollment(&ctx(g), &request(g)).unwrap().id
}

#[test]
fn a_valid_enrollment_commits_one_active_profile_and_keeps_no_candidate() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = h.lc.begin_enrollment(&c, &request(&g)).unwrap();
    assert_eq!(e.state, EnrollmentState::AwaitingInput);
    assert_eq!(h.status().profiles, 0, "nothing exists before the commit");
    let st =
        h.lc.add_sample(&c, e.id, &sample(&g), &Budget::unbounded())
            .unwrap();
    assert_eq!(
        (st.samples_accepted, st.state),
        (1, EnrollmentState::AwaitingInput)
    );
    assert!(st.speech_ms >= 1_000, "{st:?}");
    assert_eq!(h.status().profiles, 0, "a candidate is not a profile");
    let done = h.lc.finish_enrollment(&c, e.id).unwrap();
    done.validate().unwrap();
    assert_eq!(done.state, EnrollmentState::Completed);
    assert_eq!(
        EnrollmentOutcome::of(done.state, done.failure),
        EnrollmentOutcome::Completed
    );
    let p = h.lc.profile(&c, done.profile.unwrap()).unwrap();
    assert_eq!((p.status, p.version), (ProfileStatus::Active, 1));
    assert_eq!(p.provenance.grant, g.id);
    assert_eq!(p.provenance.enrollment, e.id);
    assert_eq!(p.representations.len(), 1);
    let rep = &h.lc.profile_representations(&c, p.id).unwrap()[0];
    assert_eq!(rep.meta.provenance.implementation, ImplementationKind::Dsp);
    assert_eq!(rep.meta.data_class, ce_core::privacy::DataClass::Biometric);
    let s = h.status();
    assert_eq!((s.profiles, s.enrollments), (1, 0));
    // Repeating finish returns the same outcome; no second profile.
    let again = h.lc.finish_enrollment(&c, e.id).unwrap();
    assert_eq!(again, done);
    assert_eq!(h.status().profiles, 1);
}

#[test]
fn unusable_and_insufficient_input_fail_honestly() {
    let h = harness();
    // Silence, then noise only: both unusable; the enrollment stays open.
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let silence = vec![0.0f32; RATE as usize * 2];
    let st =
        h.lc.add_sample(&c, e, &sample_of(&g, &silence), &Budget::unbounded())
            .unwrap();
    assert_eq!(
        (st.samples_rejected, st.state),
        (1, EnrollmentState::AwaitingInput)
    );
    let noise = ce_audio_intel::synth::noise(3, RATE as usize * 2, 0.05);
    let st =
        h.lc.add_sample(&c, e, &sample_of(&g, &noise), &Budget::unbounded())
            .unwrap();
    assert_eq!(st.samples_rejected, 2, "{st:?}");
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    assert_eq!(
        (done.state, done.failure),
        (
            EnrollmentState::Failed,
            Some(EnrollmentFailure::UnusableInput)
        )
    );
    assert_eq!(
        EnrollmentOutcome::of(done.state, done.failure),
        EnrollmentOutcome::QualityFailure
    );

    // Empty audio is malformed input: refused, the enrollment stays open.
    let g = h.grant("subj-b", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let err =
        h.lc.add_sample(&c, e, &sample_of(&g, &[]), &Budget::unbounded())
            .unwrap_err();
    assert_eq!(err.code(), codes::INPUT_INVALID);
    assert_eq!(
        h.lc.enrollment_status(&c, e).unwrap().state,
        EnrollmentState::AwaitingInput
    );

    // Too little speech in total.
    let mut req = request(&g);
    req.requirements.min_total_speech_ms = 60_000;
    h.lc.cancel_enrollment(&c, e).unwrap();
    let e = h.lc.begin_enrollment(&c, &req).unwrap().id;
    h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
        .unwrap();
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    assert_eq!(done.failure, Some(EnrollmentFailure::InsufficientSpeech));
    assert_eq!(
        EnrollmentOutcome::of(done.state, done.failure),
        EnrollmentOutcome::InsufficientInput
    );

    // Heavily clipped input: whatever the quality gates decide, the outcome
    // is consistent and never a profile built from a rejected sample.
    let g = h.grant("subj-c", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let clipped: Vec<f32> = voice_clip(140.0, 2.0)
        .iter()
        .map(|x| (x * 40.0).clamp(-1.0, 1.0))
        .collect();
    let st =
        h.lc.add_sample(&c, e, &sample_of(&g, &clipped), &Budget::unbounded())
            .unwrap();
    st.validate().unwrap();
    assert_eq!(st.samples_accepted + st.samples_rejected, 1);
    assert_eq!(h.status().profiles, 0);
}

fn scripted_harness(analyzer: Box<dyn VoiceAnalyzer>, reps: Vec<Box<dyn Representer>>) -> Harness {
    harness_with(
        settings(),
        LifecycleLimits::default(),
        Some((analyzer, reps)),
    )
}

#[test]
fn scripted_and_synthetic_data_never_become_a_real_enrollment() {
    // Synthetic input source.
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let mut s = sample(&g);
    s.provenance.source = InputSource::Synthetic;
    let err =
        h.lc.add_sample(&c, e, &s, &Budget::unbounded())
            .unwrap_err();
    assert_eq!(err.code(), codes::TEST_DATA_REFUSED);
    let st = h.lc.enrollment_status(&c, e).unwrap();
    assert_eq!(st.failure, Some(EnrollmentFailure::TestDataRefused));
    assert_eq!(h.status().enrollments, 0);

    // A scripted analyzer.
    let h = scripted_harness(
        Box::new(ScriptedAnalyzer::new(ScriptedBehavior::Succeed(140.0))),
        vec![Box::new(StatsRepresenter)],
    );
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let st =
        h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
            .unwrap();
    assert_eq!(
        st.failure,
        Some(EnrollmentFailure::TestDataRefused),
        "{st:?}"
    );

    // A real analyzer with a scripted representer, even one with valid
    // values.
    let h = scripted_harness(
        Box::new(DspAnalyzer),
        vec![Box::new(ScriptedRepresenter::new(
            ScriptedRepresentation::Values(vec![0.25; 32]),
        ))],
    );
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let st =
        h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
            .unwrap();
    assert_eq!(
        st.failure,
        Some(EnrollmentFailure::TestDataRefused),
        "{st:?}"
    );
    assert_eq!(h.status().profiles, 0);
}

#[test]
fn malformed_or_incompatible_representations_are_rejected() {
    for behavior in [
        ScriptedRepresentation::WrongDims,
        ScriptedRepresentation::NonFinite,
        ScriptedRepresentation::WrongFingerprint,
        ScriptedRepresentation::ImpersonateReal,
        ScriptedRepresentation::Fail,
    ] {
        let h = scripted_harness(
            Box::new(DspAnalyzer),
            vec![Box::new(ScriptedRepresenter::new(behavior.clone()))],
        );
        let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
        let c = ctx(&g);
        let e = open(&h, &g);
        let st =
            h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
                .unwrap();
        assert_eq!(st.state, EnrollmentState::Failed, "{behavior:?}");
        assert_eq!(
            EnrollmentOutcome::of(st.state, st.failure),
            EnrollmentOutcome::Rejected,
            "{behavior:?}: {st:?}"
        );
        assert_eq!(h.status().profiles, 0);
    }
    // A sample must request exactly the enrollment's kinds.
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let mut s = sample(&g);
    s.options.representations.clear();
    assert_eq!(
        h.lc.add_sample(&c, e, &s, &Budget::unbounded())
            .unwrap_err()
            .code(),
        codes::INPUT_INVALID
    );
    let mut s = sample(&g);
    s.subject = subject("someone-else");
    assert_eq!(
        h.lc.add_sample(&c, e, &s, &Budget::unbounded())
            .unwrap_err()
            .code(),
        codes::INPUT_INVALID
    );
    // Requested kinds must be supported; persistent profiles are refused.
    let mut req = request(&g);
    req.requirements.representations = vec![RepresentationKind::Prosody];
    h.lc.cancel_enrollment(&c, e).unwrap();
    assert_eq!(
        h.lc.begin_enrollment(&c, &req).unwrap_err().code(),
        codes::UNSUPPORTED
    );
    let mut req = request(&g);
    req.profile_kind = ProfileKind::Persistent;
    assert_eq!(
        h.lc.begin_enrollment(&c, &req).unwrap_err().code(),
        codes::PERSISTENCE_NOT_APPROVED
    );
}

#[test]
fn cancellation_and_deadlines_end_the_enrollment_and_discard_samples() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    let b = Budget::unbounded();
    b.cancel.cancel();
    let st = h.lc.add_sample(&c, e, &sample(&g), &b).unwrap();
    assert_eq!(st.state, EnrollmentState::Cancelled);
    assert_eq!(
        EnrollmentOutcome::of(st.state, st.failure),
        EnrollmentOutcome::Cancelled
    );

    let e = open(&h, &g);
    let b = Budget {
        cancel: CancelToken::new(),
        deadline: Some(Instant::now()),
    };
    let st = h.lc.add_sample(&c, e, &sample(&g), &b).unwrap();
    assert_eq!(st.failure, Some(EnrollmentFailure::DeadlineExceeded));
    assert_eq!(
        EnrollmentOutcome::of(st.state, st.failure),
        EnrollmentOutcome::Timeout
    );

    // Explicit cancel after an accepted sample discards it; repeat is
    // idempotent.
    let e = open(&h, &g);
    h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
        .unwrap();
    let st = h.lc.cancel_enrollment(&c, e).unwrap();
    assert_eq!(st.state, EnrollmentState::Cancelled);
    assert_eq!(h.lc.cancel_enrollment(&c, e).unwrap(), st);
    assert_eq!(h.lc.finish_enrollment(&c, e).unwrap(), st);
    let s = h.status();
    assert_eq!((s.profiles, s.enrollments), (0, 0));
}

#[test]
fn revocation_during_analysis_cancels_it_and_nothing_is_committed() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    h.gate.arm();
    let lc = h.lc.clone();
    let (c2, s2) = (c.clone(), sample(&g));
    let worker = std::thread::spawn(move || lc.add_sample(&c2, e, &s2, &Budget::unbounded()));
    h.gate.wait_entered();
    let rev = h.lc.revoke_grant(g.id).unwrap();
    assert_eq!(rev.erasure.candidates_erased, 1);
    h.gate.release();
    let st = worker.join().unwrap().unwrap();
    assert_eq!(st.state, EnrollmentState::Revoked);
    assert_eq!(
        EnrollmentOutcome::of(st.state, st.failure),
        EnrollmentOutcome::AuthorizationFailure
    );
    assert_eq!(
        h.lc.finish_enrollment(&c, e).unwrap().state,
        EnrollmentState::Revoked
    );
    let s = h.status();
    assert_eq!((s.profiles, s.enrollments), (0, 0));
}

#[test]
fn authorization_is_rechecked_at_the_commit_boundary() {
    // The grant expires between the sample and the commit.
    let h = harness();
    let g = h.grant_with("subj-a", session(1), &ALL_LIFECYCLE, 5_000, None);
    let c = ctx(&g);
    let e = open(&h, &g);
    h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
        .unwrap();
    h.clock.advance_ms(5_000);
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    assert_eq!(
        (done.state, done.failure),
        (
            EnrollmentState::Failed,
            Some(EnrollmentFailure::NotAuthorized)
        )
    );
    // Session consent withdrawn before the commit.
    let g = h.grant("subj-b", session(2), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
        .unwrap();
    h.consent
        .set(session(2), ce_core::privacy::ConsentState::Denied);
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    assert_eq!(done.failure, Some(EnrollmentFailure::NotAuthorized));
    let s = h.status();
    assert_eq!((s.profiles, s.enrollments), (0, 0));
}

#[test]
fn a_failed_store_commit_never_reports_success_or_leaves_state() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
        .unwrap();
    h.faults.insert.store(1, Ordering::SeqCst);
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    assert_eq!(done.failure, Some(EnrollmentFailure::StoreFailed));
    assert_eq!(
        EnrollmentOutcome::of(done.state, done.failure),
        EnrollmentOutcome::InternalFailure
    );
    assert!(done.profile.is_none());
    let s = h.status();
    assert_eq!((s.profiles, s.enrollments, s.blocked), (0, 0, 0));

    // A store that writes but reports failure: the record is removed again.
    let e = open(&h, &g);
    h.lc.add_sample(&c, e, &sample(&g), &Budget::unbounded())
        .unwrap();
    h.faults.insert_then_fail.store(true, Ordering::SeqCst);
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    h.faults.insert_then_fail.store(false, Ordering::SeqCst);
    assert_eq!(done.failure, Some(EnrollmentFailure::StoreFailed));
    assert_eq!(h.status().profiles, 0);
}

#[test]
fn duplicates_capacity_and_expiry_are_bounded() {
    let mut s = settings();
    s.resources.max_enrollments = 2;
    s.resources.enrollment_ttl_ms = 10_000;
    let limits = LifecycleLimits {
        max_profiles_per_subject: 1,
        ..Default::default()
    };
    let h = harness_with(s, limits, None);
    let a = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let b = h.grant("subj-b", session(1), &ALL_LIFECYCLE);
    let x = h.grant("subj-x", session(1), &ALL_LIFECYCLE);
    let ea = open(&h, &a);
    // One open enrollment per subject.
    assert_eq!(
        h.lc.begin_enrollment(&ctx(&a), &request(&a))
            .unwrap_err()
            .code(),
        codes::INPUT_INVALID
    );
    open(&h, &b);
    assert_eq!(
        h.lc.begin_enrollment(&ctx(&x), &request(&x))
            .unwrap_err()
            .code(),
        codes::CAPACITY_EXHAUSTED
    );
    // Another subject's grant cannot see or drive the enrollment.
    assert_eq!(
        h.lc.enrollment_status(&ctx(&b), ea).unwrap_err().code(),
        codes::ENROLLMENT_UNAVAILABLE
    );
    // Waiting too long for input expires it and frees the slot.
    h.clock.advance_ms(10_000);
    let st = h.lc.enrollment_status(&ctx(&a), ea).unwrap();
    assert_eq!(st.state, EnrollmentState::Expired);
    assert_eq!(h.lc.sweep().unwrap().enrollments_expired, 1);
    assert_eq!(h.status().enrollments, 0);
    // Per-subject profile capacity is enforced at the commit.
    enroll(&h, &a);
    let e = open(&h, &a);
    h.lc.add_sample(&ctx(&a), e, &sample(&a), &Budget::unbounded())
        .unwrap();
    let done = h.lc.finish_enrollment(&ctx(&a), e).unwrap();
    assert_eq!(done.failure, Some(EnrollmentFailure::CapacityExhausted));
    assert_eq!(h.status().profiles, 1);
    // Sample count per enrollment is bounded.
    let e = open(&h, &x);
    for _ in 0..settings().resources.max_samples_per_enrollment {
        h.lc.add_sample(
            &ctx(&x),
            e,
            &sample_of(&x, &[0.0; 3_200]),
            &Budget::unbounded(),
        )
        .unwrap();
    }
    assert_eq!(
        h.lc.add_sample(&ctx(&x), e, &sample(&x), &Budget::unbounded())
            .unwrap_err()
            .code(),
        codes::CAPACITY_EXHAUSTED
    );
    let _ = EnrollmentId::from_uuid(Uuid::from_u128(1));
}

#[test]
fn the_best_sample_is_used_without_averaging() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = open(&h, &g);
    h.lc.add_sample(
        &c,
        e,
        &sample_of(&g, &voice_clip(120.0, 1.5)),
        &Budget::unbounded(),
    )
    .unwrap();
    h.lc.add_sample(
        &c,
        e,
        &sample_of(&g, &voice_clip(200.0, 3.0)),
        &Budget::unbounded(),
    )
    .unwrap();
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    assert_eq!(done.samples_accepted, 2);
    let p = h.lc.profile(&c, done.profile.unwrap()).unwrap();
    assert_eq!(p.provenance.samples, 2);
    let f0 = p
        .characterization
        .unwrap()
        .characteristics
        .into_iter()
        .find(|ch| ch.id.as_str() == "pitch.median_hz")
        .and_then(|ch| match ch.value {
            CharacteristicValue::Measured { value, .. }
            | CharacteristicValue::Estimated { value, .. } => Some(value),
            _ => None,
        })
        .unwrap();
    // From the longer 200 Hz sample, not a blend with 120 Hz.
    assert!((f0 - 200.0).abs() < 10.0, "f0 {f0}");
}
