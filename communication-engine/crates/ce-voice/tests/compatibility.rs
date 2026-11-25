//! Phase 8.5: representation compatibility end to end. Uses the real DSP
//! pipeline (on synthetic signals) and both comparators, plus the
//! lifecycle commit boundaries.
//!
//! Synthetic signals (`ce_voice::synth`) are not speech. These tests show
//! the software's compatibility behaviour, not biometric accuracy.

mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier};

use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
use ce_core::ids::*;
use ce_core::time::MonotonicTime;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::scripted::{
    ScriptedComparator, ScriptedComparison, ScriptedRepresentation, ScriptedRepresenter,
};
use ce_voice::synth::{SynthVoice, voice};
use ce_voice::{
    AnalysisPipeline, Budget, Comparator, CosineComparator, DspAnalyzer, StatsRepresenter,
};
use common::*;
use uuid::Uuid;

const MAX: u32 = 1_024;

/// Interleave `mono` into `channels` identical channels.
fn interleave(mono: &[f32], channels: u16) -> Vec<f32> {
    mono.iter()
        .flat_map(|s| std::iter::repeat_n(*s, channels as usize))
        .collect()
}

fn blocks_at(samples: &[f32], rate: u32, channels: u16, sess: SessionId) -> Vec<AudioBlock> {
    let per = (rate / 50) as usize * channels as usize;
    samples
        .chunks(per)
        .enumerate()
        .map(|(i, c)| AudioBlock {
            meta: AudioFrameMeta {
                stream_id: AudioStreamId::from_uuid(Uuid::from_u128(1)),
                session_id: sess,
                correlation_id: CorrelationId::from_uuid(Uuid::from_u128(3)),
                sequence: i as u64,
                frame_index: (i * per / channels as usize) as u64,
                frames: (c.len() / channels as usize) as u32,
                sample_rate: rate,
                channels,
                layout: ChannelLayout::from_channels(channels),
                sample_format: SampleFormat::F32,
                timestamp: MonotonicTime::from_nanos(0),
                host_time: MonotonicTime::from_nanos(0),
                device_time: None,
                discontinuity: None,
            },
            samples: c.to_vec(),
        })
        .collect()
}

/// A host-clip request for `g` at `rate` with `channels` channels.
fn sample_at(g: &VoiceGrant, rate: u32, channels: u16, f0: f32) -> AnalysisRequest {
    let mono = voice(
        &SynthVoice {
            f0,
            ..Default::default()
        },
        rate,
        2.0,
    );
    AnalysisRequest {
        subject: g.subject.clone(),
        grant: g.id,
        provenance: InputProvenance {
            source: InputSource::HostClip,
            session: g.session,
        },
        audio: blocks_at(&interleave(&mono, channels), rate, channels, g.session),
        options: AnalysisOptions {
            representations: vec![RepresentationKind::AcousticStatistics],
            ..Default::default()
        },
    }
}

fn offline_grant() -> VoiceGrant {
    VoiceGrant {
        id: VoiceGrantId::from_uuid(Uuid::from_u128(9)),
        schema_version: GRANT_SCHEMA_VERSION,
        subject: subject("subj-a"),
        session: session(1),
        scopes: [VoiceScope::Analyze].into_iter().collect(),
        purpose: purpose(),
        granted_by: subject("consent-1"),
        granted_at: ce_core::time::WallTime::from_unix_nanos(1),
        expires_at: ce_core::time::WallTime::from_unix_nanos(2),
        max_uses: None,
        uses: 0,
        revoked_at: None,
    }
}

fn pipeline_with(reps: Vec<Box<dyn ce_voice::Representer>>) -> AnalysisPipeline {
    let mut s = settings();
    s.input.max_channels = 4;
    AnalysisPipeline::new(s, Box::new(DspAnalyzer), reps).unwrap()
}

fn extract(rate: u32, channels: u16) -> VoiceRepresentation {
    let mut p = pipeline_with(vec![Box::new(StatsRepresenter)]);
    let r = p
        .run(
            &sample_at(&offline_grant(), rate, channels, 140.0),
            &Seq::default(),
            MonotonicTime::from_nanos(0),
            &Budget::unbounded(),
        )
        .unwrap();
    assert!(
        r.diagnostics.representation_failures.is_empty(),
        "{:?}",
        r.diagnostics
    );
    r.representations.into_iter().next().unwrap()
}

fn verdict(a: &VoiceRepresentation, b: &VoiceRepresentation) -> Compatibility {
    match CosineComparator.compare(a, b, MAX).unwrap() {
        ComparisonOutcome::Compared { .. } => Compatibility::Compatible,
        ComparisonOutcome::Refused { compatibility } => compatibility,
    }
}

fn refused(reasons: &[IncompatibilityReason]) -> Compatibility {
    Compatibility::Incompatible {
        reasons: reasons.to_vec(),
    }
}

#[test]
fn representations_record_the_real_source_format() {
    for (rate, ch, layout) in [
        (16_000, 1, ChannelLayout::Mono),
        (48_000, 1, ChannelLayout::Mono),
        (22_050, 2, ChannelLayout::Stereo),
        (16_000, 3, ChannelLayout::Discrete(3)),
    ] {
        let r = extract(rate, ch);
        assert_eq!(
            r.meta.source,
            Some(SourceFormat {
                sample_rate_hz: rate,
                layout
            })
        );
        r.validate(MAX).unwrap();
        assert!(StatsRepresenter::spec().recognizes(&r.meta));
    }
}

#[test]
fn only_equal_rates_and_layouts_are_compared() {
    let a = extract(16_000, 1);
    let a2 = extract(16_000, 1);
    assert_eq!(verdict(&a, &a2), Compatibility::Compatible);
    for (rate, ch, why) in [
        (48_000, 1, &[IncompatibilityReason::SampleRateMismatch][..]),
        (22_050, 1, &[IncompatibilityReason::SampleRateMismatch][..]),
        (
            16_000,
            2,
            &[IncompatibilityReason::ChannelLayoutMismatch][..],
        ),
        (
            48_000,
            2,
            &[
                IncompatibilityReason::SampleRateMismatch,
                IncompatibilityReason::ChannelLayoutMismatch,
            ][..],
        ),
    ] {
        let b = extract(rate, ch);
        assert_eq!(verdict(&a, &b), refused(why), "{rate} Hz {ch} ch");
        assert_eq!(verdict(&b, &a), refused(why), "symmetric");
    }
    // The mono mix of identical channels gives identical values, yet the
    // layouts differ, so the pair is still refused: no silent collapse.
    let stereo = extract(16_000, 2);
    assert_eq!(stereo.values, a.values);
    assert_eq!(
        verdict(&a, &stereo),
        refused(&[IncompatibilityReason::ChannelLayoutMismatch])
    );
    // Same rate, both stereo: compatible.
    assert_eq!(
        verdict(&stereo, &extract(16_000, 2)),
        Compatibility::Compatible
    );
}

#[test]
fn rates_the_extractor_does_not_support_produce_no_representation() {
    let mut p = pipeline_with(vec![Box::new(StatsRepresenter)]);
    let r = p
        .run(
            &sample_at(&offline_grant(), 8_000, 1, 140.0),
            &Seq::default(),
            MonotonicTime::from_nanos(0),
            &Budget::unbounded(),
        )
        .unwrap();
    assert!(r.representations.is_empty());
    assert_eq!(
        r.diagnostics.representation_failures,
        vec![(
            RepresentationKind::AcousticStatistics,
            codes::REPRESENTATION_INVALID.to_string()
        )]
    );
    // A hand-made 8 kHz descriptor claiming to be `ce.voice.stats` is
    // unrecognized.
    let mut low = extract(16_000, 1);
    low.meta.source = Some(SourceFormat {
        sample_rate_hz: 8_000,
        layout: ChannelLayout::Mono,
    });
    assert_eq!(
        verdict(&low, &low.clone()),
        refused(&[IncompatibilityReason::UnrecognizedExtractor])
    );
}

#[test]
fn unknown_extractor_versions_are_refused_even_when_they_agree() {
    let a = extract(16_000, 1);
    let mut future = a.clone();
    future.meta.provenance.version = "1.1.0".into();
    let mut future2 = future.clone();
    future2.id = RepresentationId::from_uuid(Uuid::from_u128(5));
    assert_eq!(
        verdict(&future, &future2),
        refused(&[IncompatibilityReason::UnrecognizedExtractor])
    );
    assert_eq!(
        verdict(&a, &future),
        refused(&[IncompatibilityReason::VersionMismatch])
    );
    let mut other_fp = a.clone();
    other_fp.meta.extraction_fingerprint = "00000000000000ff".into();
    assert_eq!(
        verdict(&other_fp, &other_fp.clone()),
        refused(&[IncompatibilityReason::UnrecognizedExtractor])
    );
    // A schema this build does not know is an error before any verdict.
    let mut schema = a.clone();
    schema.meta.schema_version = 2;
    assert_eq!(
        CosineComparator
            .compare(&a, &schema, MAX)
            .unwrap_err()
            .code(),
        codes::UNSUPPORTED_VERSION
    );
}

#[test]
fn refused_pairs_are_decided_from_metadata_without_reading_values() {
    let a = extract(16_000, 1);
    let mut b = extract(48_000, 1);
    // Values that would make any computation fail.
    b.values.iter_mut().for_each(|v| *v = f32::NAN);
    assert_eq!(
        verdict(&a, &b),
        refused(&[IncompatibilityReason::SampleRateMismatch])
    );
    // A compatible pair with bad values: the values are checked, an error.
    let mut c = extract(16_000, 1);
    c.values[0] = f32::NAN;
    assert_eq!(
        CosineComparator.compare(&a, &c, MAX).unwrap_err().code(),
        codes::REPRESENTATION_INVALID
    );
    // Missing or invalid descriptors are typed errors, never a score.
    let mut missing = a.clone();
    missing.meta.source = None;
    let e = CosineComparator.compare(&a, &missing, MAX).unwrap_err();
    assert_eq!(e.code(), codes::REPRESENTATION_INVALID);
    assert!(format!("{e:?}").contains("missing_source_format"));
    let mut invalid = a.clone();
    invalid.meta.source = Some(SourceFormat {
        sample_rate_hz: 16_000,
        layout: ChannelLayout::Discrete(0),
    });
    let e = CosineComparator.compare(&invalid, &a, MAX).unwrap_err();
    assert!(format!("{e:?}").contains("invalid_source_format"));
}

#[test]
fn the_scripted_comparator_follows_the_same_contract() {
    let mono16 = SourceFormat {
        sample_rate_hz: 16_000,
        layout: ChannelLayout::Mono,
    };
    let r = |n: u128, src: SourceFormat| {
        ScriptedRepresenter::representation(
            RepresentationId::from_uuid(Uuid::from_u128(n)),
            &[1.0, 2.0, 3.0],
            4_000,
            src,
        )
    };
    let c = ScriptedComparator {
        behavior: ScriptedComparison::Score(0.5),
    };
    assert!(matches!(
        c.compare(&r(1, mono16), &r(2, mono16), MAX).unwrap(),
        ComparisonOutcome::Compared { .. }
    ));
    let other_rate = SourceFormat {
        sample_rate_hz: 44_100,
        ..mono16
    };
    assert_eq!(
        c.compare(&r(1, mono16), &r(2, other_rate), MAX).unwrap(),
        ComparisonOutcome::Refused {
            compatibility: refused(&[IncompatibilityReason::SampleRateMismatch])
        }
    );
    // Even a failing scripted comparator never runs for a refused pair.
    let failing = ScriptedComparator {
        behavior: ScriptedComparison::Fail,
    };
    assert!(matches!(
        failing
            .compare(&r(1, mono16), &r(2, other_rate), MAX)
            .unwrap(),
        ComparisonOutcome::Refused { .. }
    ));
    assert!(failing.compare(&r(1, mono16), &r(2, mono16), MAX).is_err());
    // Real representations are unknown to the scripted comparator.
    let real = extract(16_000, 1);
    let mut real2 = real.clone();
    real2.id = RepresentationId::from_uuid(Uuid::from_u128(8));
    assert_eq!(
        c.compare(&real, &real2, MAX).unwrap(),
        ComparisonOutcome::Refused {
            compatibility: refused(&[IncompatibilityReason::UnrecognizedExtractor])
        }
    );
}

#[test]
fn the_pipeline_rejects_representers_that_misstate_their_source() {
    for behavior in [
        ScriptedRepresentation::MissingSource,
        ScriptedRepresentation::WrongSource,
    ] {
        let mut p = pipeline_with(vec![Box::new(ScriptedRepresenter::new(behavior.clone()))]);
        let r = p
            .run(
                &sample_at(&offline_grant(), 16_000, 1, 140.0),
                &Seq::default(),
                MonotonicTime::from_nanos(0),
                &Budget::unbounded(),
            )
            .unwrap();
        assert!(r.representations.is_empty(), "{behavior:?}");
        assert_eq!(
            r.diagnostics.representation_failures,
            vec![(
                RepresentationKind::AcousticStatistics,
                codes::REPRESENTATION_INVALID.to_string()
            )],
            "{behavior:?}"
        );
    }
    // A correct scripted representer is accepted and records the clip.
    let mut p = pipeline_with(vec![Box::new(ScriptedRepresenter::new(
        ScriptedRepresentation::Values(vec![1.0, 2.0]),
    ))]);
    let r = p
        .run(
            &sample_at(&offline_grant(), 22_050, 2, 140.0),
            &Seq::default(),
            MonotonicTime::from_nanos(0),
            &Budget::unbounded(),
        )
        .unwrap();
    assert_eq!(
        r.representations[0].meta.source,
        Some(SourceFormat {
            sample_rate_hz: 22_050,
            layout: ChannelLayout::Stereo
        })
    );
}

/// A representer declaring one version but writing another.
struct Misversioned;
impl ce_voice::Representer for Misversioned {
    fn capabilities(&self) -> VoiceCapabilities {
        StatsRepresenter::describe()
    }
    fn extraction_fingerprint(&self) -> String {
        ce_voice::StatsExtractionConfig::CURRENT.fingerprint()
    }
    fn extract(
        &mut self,
        inputs: &ce_voice::AnalysisInputs<'_>,
        id: RepresentationId,
    ) -> Result<VoiceRepresentation, ce_core::CeError> {
        let mut r = StatsRepresenter.extract(inputs, id)?;
        r.meta.provenance.version = "1.0.1".into();
        Ok(r)
    }
}

#[test]
fn the_pipeline_rejects_a_version_other_than_the_declared_one() {
    let mut p = pipeline_with(vec![Box::new(Misversioned)]);
    let r = p
        .run(
            &sample_at(&offline_grant(), 16_000, 1, 140.0),
            &Seq::default(),
            MonotonicTime::from_nanos(0),
            &Budget::unbounded(),
        )
        .unwrap();
    assert!(r.representations.is_empty());
}

// ------------------------------------------------------------ lifecycle

#[test]
fn enrollment_refuses_samples_of_another_rate_or_layout_before_commit() {
    let mut s = settings();
    s.input.max_channels = 4;
    let h = harness_with(s, Default::default(), None);
    for (rate, ch) in [(48_000, 1), (16_000, 2)] {
        let g = h.grant(&format!("subj-{rate}-{ch}"), session(1), &ALL_LIFECYCLE);
        let c = ctx(&g);
        let e = h.lc.begin_enrollment(&c, &request(&g)).unwrap().id;
        let st =
            h.lc.add_sample(
                &c,
                e,
                &sample_at(&g, 16_000, 1, 140.0),
                &Budget::unbounded(),
            )
            .unwrap();
        assert_eq!(st.samples_accepted, 1);
        let st =
            h.lc.add_sample(&c, e, &sample_at(&g, rate, ch, 140.0), &Budget::unbounded())
                .unwrap();
        assert_eq!(
            (st.state, st.failure),
            (
                EnrollmentState::Failed,
                Some(EnrollmentFailure::InvalidRepresentation)
            ),
            "{rate} Hz {ch} ch"
        );
    }
    let s = h.status();
    assert_eq!((s.profiles, s.enrollments), (0, 0));
    // Consistent samples at 48 kHz stereo enroll fine.
    let g = h.grant("subj-ok", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let e = h.lc.begin_enrollment(&c, &request(&g)).unwrap().id;
    for _ in 0..2 {
        h.lc.add_sample(
            &c,
            e,
            &sample_at(&g, 48_000, 2, 140.0),
            &Budget::unbounded(),
        )
        .unwrap();
    }
    let done = h.lc.finish_enrollment(&c, e).unwrap();
    assert_eq!(done.state, EnrollmentState::Completed);
    let reps =
        h.lc.profile_representations(&c, done.profile.unwrap())
            .unwrap();
    assert_eq!(
        reps[0].meta.source,
        Some(SourceFormat {
            sample_rate_hz: 48_000,
            layout: ChannelLayout::Stereo
        })
    );
}

#[test]
fn updates_of_another_rate_are_refused_with_reasons_and_change_nothing() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let id = enroll(&h, &g);
    let before = h.lc.profile_representations(&c, id).unwrap();
    let e =
        h.lc.update_profile(
            &c,
            id,
            1,
            &sample_at(&g, 48_000, 1, 140.0),
            &Budget::unbounded(),
        )
        .unwrap_err();
    assert_eq!(e.code(), codes::INCOMPATIBLE);
    let dbg = format!("{e:?}");
    assert!(dbg.contains("SampleRateMismatch"), "{dbg}");
    assert!(!dbg.contains("48000") && !dbg.contains("16000"), "{dbg}");
    assert_eq!(h.lc.profile(&c, id).unwrap().version, 1);
    assert_eq!(h.lc.profile_representations(&c, id).unwrap(), before);
    // Audit records the refusal by code only.
    let audit = h.lc.audit_records().unwrap();
    assert!(audit.iter().any(|r| matches!(
        &r.event,
        VoiceEvent::ProfileUpdateRefused { code, .. } if code == codes::INCOMPATIBLE
    )));
    for r in &audit {
        let json = serde_json::to_string(r).unwrap();
        assert!(
            !json.contains("sample_rate")
                && !json.contains("48000")
                && !json.contains("\"values\""),
            "{json}"
        );
    }
}

#[test]
fn racing_compatible_and_incompatible_updates_commit_only_a_compatible_one() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    let n = 6;
    let barrier = Arc::new(Barrier::new(n));
    let workers: Vec<_> = (0..n)
        .map(|i| {
            let (lc, b, g) = (h.lc.clone(), barrier.clone(), g.clone());
            std::thread::spawn(move || {
                let rate = if i % 2 == 0 { 48_000 } else { 16_000 };
                let s = sample_at(&g, rate, 1, 150.0 + i as f32);
                b.wait();
                (
                    rate,
                    lc.update_profile(&ctx(&g), id, 1, &s, &Budget::unbounded()),
                )
            })
        })
        .collect();
    let out: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let wins: Vec<_> = out.iter().filter(|(_, r)| r.is_ok()).collect();
    assert_eq!(wins.len(), 1, "exactly one update on version 1 commits");
    assert_eq!(wins[0].0, 16_000, "and it is a compatible one");
    for (rate, r) in &out {
        if *rate == 48_000 {
            let code = r.as_ref().unwrap_err().code().to_string();
            assert!(
                [
                    codes::INCOMPATIBLE,
                    codes::VERSION_CONFLICT,
                    codes::CAPACITY_EXHAUSTED
                ]
                .contains(&code.as_str()),
                "{code}"
            );
        }
    }
    let reps = h.lc.profile_representations(&ctx(&g), id).unwrap();
    assert_eq!(reps[0].meta.source.unwrap().sample_rate_hz, 16_000);
    assert_eq!(h.lc.profile(&ctx(&g), id).unwrap().version, 2);
}

#[test]
fn revocation_during_an_incompatible_update_still_erases_and_commits_nothing() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let id = enroll(&h, &g);
    h.gate.arm();
    let (lc, g2) = (h.lc.clone(), g.clone());
    let worker = std::thread::spawn(move || {
        lc.update_profile(
            &ctx(&g2),
            id,
            1,
            &sample_at(&g2, 48_000, 1, 140.0),
            &Budget::unbounded(),
        )
    });
    h.gate.wait_entered();
    let r = h.lc.revoke_grant(g.id).unwrap();
    assert_eq!(r.erasure.profiles_erased, 1);
    h.gate.release();
    assert!(worker.join().unwrap().is_err());
    assert_eq!(h.status().profiles, 0);
    // Compatibility is not authorization: with the grant gone, even a
    // compatible request is denied.
    let e = h.lc.profile_representations(&ctx(&g), id).unwrap_err();
    assert_eq!(e.code(), codes::NOT_AUTHORIZED);
}

#[test]
fn the_source_format_is_covered_by_the_profile_integrity_fingerprint() {
    let h = harness();
    let g = h.grant("subj-a", session(1), &ALL_LIFECYCLE);
    let c = ctx(&g);
    let id = enroll(&h, &g);
    let profile = h.lc.profile(&c, id).unwrap();
    let rep = h.lc.profile_representations(&c, id).unwrap().remove(0);
    assert_eq!(rep.summary(), profile.representations[0]);
    // Any change to the stored source format no longer matches the
    // profile's summary, which the 8.4 read-time integrity check compares.
    let mut tampered = rep.clone();
    tampered.meta.source = Some(SourceFormat {
        sample_rate_hz: 48_000,
        layout: ChannelLayout::Mono,
    });
    assert_ne!(
        tampered.summary().fingerprint,
        profile.representations[0].fingerprint
    );
    // And the store-level corruption path still blocks the profile.
    h.faults.corrupt.store(true, Ordering::SeqCst);
    assert_eq!(
        h.lc.profile_representations(&c, id).unwrap_err().code(),
        codes::INTEGRITY_MISMATCH
    );
}
