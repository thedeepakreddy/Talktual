//! Phase 8.6: the pairwise comparison contract at the public comparator
//! boundary (`Comparator::compare`). It covers the score semantics label,
//! non-finite, extreme and subnormal values, degenerate vectors, and the
//! cosine invariants.
//!
//! **Synthetic only.** The base representation is extracted by the real
//! pipeline from `ce_voice::synth` (not speech). The other vectors are
//! seeded pseudo-random values (`ce_audio_intel::synth::Rng`, seeds below)
//! under the same recognized metadata. Nothing here measures biometric
//! accuracy.

use ce_audio_intel::synth::Rng;
use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
use ce_core::ids::*;
use ce_core::time::MonotonicTime;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::scripted::{ScriptedComparator, ScriptedComparison, ScriptedRepresenter};
use ce_voice::synth::{SynthVoice, voice};
use ce_voice::{
    AnalysisPipeline, Budget, Comparator, CosineComparator, DspAnalyzer, StatsRepresenter, cosine,
};
use uuid::Uuid;

const MAX: u32 = 1_024;
const SEED: u64 = 86;

#[derive(Debug, Default)]
struct Seq(std::sync::atomic::AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> Uuid {
        Uuid::from_u128(u128::from(
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
        ))
    }
}

/// A real `ce.voice.stats` representation of a synthetic signal (16 kHz mono).
fn base() -> VoiceRepresentation {
    let rate = 16_000;
    let x = voice(&SynthVoice::default(), rate, 4.0);
    let per = (rate / 50) as usize;
    let audio: Vec<AudioBlock> = x
        .chunks(per)
        .enumerate()
        .map(|(i, c)| AudioBlock {
            meta: AudioFrameMeta {
                stream_id: AudioStreamId::from_uuid(Uuid::from_u128(1)),
                session_id: SessionId::from_uuid(Uuid::from_u128(2)),
                correlation_id: CorrelationId::from_uuid(Uuid::from_u128(3)),
                sequence: i as u64,
                frame_index: (i * per) as u64,
                frames: c.len() as u32,
                sample_rate: rate,
                channels: 1,
                layout: ChannelLayout::Mono,
                sample_format: SampleFormat::F32,
                timestamp: MonotonicTime::from_nanos(0),
                host_time: MonotonicTime::from_nanos(0),
                device_time: None,
                discontinuity: None,
            },
            samples: c.to_vec(),
        })
        .collect();
    let req = AnalysisRequest {
        subject: SubjectRef::parse("synthetic-1").unwrap(),
        grant: VoiceGrantId::from_uuid(Uuid::from_u128(9)),
        provenance: InputProvenance {
            source: InputSource::Synthetic,
            session: SessionId::from_uuid(Uuid::from_u128(2)),
        },
        audio,
        options: AnalysisOptions {
            representations: vec![RepresentationKind::AcousticStatistics],
            ..Default::default()
        },
    };
    AnalysisPipeline::new(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(StatsRepresenter)],
    )
    .unwrap()
    .run(
        &req,
        &Seq::default(),
        MonotonicTime::from_nanos(0),
        &Budget::unbounded(),
    )
    .unwrap()
    .representations
    .remove(0)
}

/// The same recognized metadata with other values (no renormalization).
fn with_values(b: &VoiceRepresentation, values: Vec<f32>) -> VoiceRepresentation {
    let mut r = b.clone();
    r.id = RepresentationId::from_uuid(Uuid::from_u128(500));
    r.values = values;
    r
}

/// Scale to unit L2 norm in f64.
fn unit(v: Vec<f64>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    v.iter().map(|x| (x / n) as f32).collect()
}

fn score(o: &ComparisonOutcome) -> f32 {
    match o {
        ComparisonOutcome::Compared { score, .. } => score.value,
        ComparisonOutcome::Refused { .. } => panic!("refused: {o:?}"),
    }
}

#[test]
fn scores_are_labelled_uncalibrated_measures_never_confidence() {
    let a = base();
    let out = CosineComparator.compare(&a, &a.clone(), MAX).unwrap();
    let ComparisonOutcome::Compared {
        score,
        method,
        provenance,
        limitations,
        ..
    } = &out
    else {
        panic!("{out:?}")
    };
    assert_eq!(score.semantics, SimilaritySemantics::UncalibratedMeasure);
    assert!(!score.calibrated);
    assert_eq!(method, "cosine");
    assert_eq!(
        (provenance.adapter.as_str(), provenance.version.as_str()),
        ("ce.voice.cosine", "1.0.0"),
        "metric and version identity"
    );
    assert!(limitations.contains(&ComparisonLimitation::Uncalibrated));
    assert!(limitations.contains(&ComparisonLimitation::NotIdentityVerification));
    let json = serde_json::to_value(&out).unwrap();
    assert_eq!(json["score"]["semantics"], "uncalibrated_measure");
    let text = json.to_string();
    assert!(
        !text.contains("confidence") && !text.contains("probability"),
        "{text}"
    );
    // The old labels are not accepted back.
    for old in ["heuristic_confidence", "calibrated_probability", "binary"] {
        let mut j = json.clone();
        j["score"]["semantics"] = old.into();
        assert!(
            serde_json::from_value::<ComparisonOutcome>(j).is_err(),
            "{old}"
        );
    }
    // A score claiming calibration is invalid even with the right label.
    let mut s = *score;
    s.calibrated = true;
    assert!(s.validate().is_err());
    // The scripted comparator carries the same label.
    let mono16 = SourceFormat {
        sample_rate_hz: 16_000,
        layout: ChannelLayout::Mono,
    };
    let r = |n| {
        ScriptedRepresenter::representation(
            RepresentationId::from_uuid(Uuid::from_u128(n)),
            &[1.0, 2.0],
            4_000,
            mono16,
        )
    };
    match (ScriptedComparator {
        behavior: ScriptedComparison::Score(0.3),
    })
    .compare(&r(1), &r(2), MAX)
    .unwrap()
    {
        ComparisonOutcome::Compared { score, .. } => {
            assert_eq!(score.semantics, SimilaritySemantics::UncalibratedMeasure)
        }
        o => panic!("{o:?}"),
    }
}

#[test]
fn infinities_are_errors_for_compatible_pairs_and_unread_for_refused_ones() {
    let a = base();
    for bad in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        let mut v = a.values.clone();
        v[7] = bad;
        let b = with_values(&a, v);
        for (x, y) in [(&a, &b), (&b, &a)] {
            let e = CosineComparator.compare(x, y, MAX).unwrap_err();
            assert_eq!(e.code(), codes::REPRESENTATION_INVALID, "{bad}");
        }
        // Refused from metadata first: the bad value is never read.
        let mut other_rate = b.clone();
        other_rate.meta.source = Some(SourceFormat {
            sample_rate_hz: 48_000,
            layout: ChannelLayout::Mono,
        });
        assert_eq!(
            CosineComparator.compare(&a, &other_rate, MAX).unwrap(),
            ComparisonOutcome::Refused {
                compatibility: Compatibility::Incompatible {
                    reasons: vec![IncompatibilityReason::SampleRateMismatch]
                }
            },
            "{bad}"
        );
    }
}

#[test]
fn extreme_finite_values_are_rejected_not_overflowed_or_rescaled() {
    let a = base();
    let n = a.values.len();
    // f32::MAX-scale values: finite, but not the unit vector the descriptor
    // declares. Refused as invalid; never rescaled or clamped.
    for v in [
        vec![f32::MAX; n],
        {
            let mut v = a.values.clone();
            v[0] = f32::MAX;
            v
        },
        {
            let mut v = a.values.clone();
            v[0] = -f32::MAX;
            v
        },
    ] {
        let b = with_values(&a, v);
        assert_eq!(
            CosineComparator.compare(&a, &b, MAX).unwrap_err().code(),
            codes::REPRESENTATION_INVALID
        );
    }
    // The cosine itself accumulates in f64: f32::MAX-scale input neither
    // overflows nor yields a non-finite result.
    let big = vec![f32::MAX; n];
    let c = cosine(&big, &big).unwrap();
    assert!((c - 1.0).abs() < 1e-6 && c.is_finite());
    let mut mixed = big.clone();
    mixed[0] = -f32::MAX;
    let c = cosine(&big, &mixed).unwrap();
    assert!(c.is_finite() && (-1.0..=1.0).contains(&c));
}

#[test]
fn subnormal_and_degenerate_vectors_behave_as_specified() {
    let a = base();
    let n = a.values.len();
    let sub = f32::from_bits(1); // smallest positive subnormal
    assert!(sub > 0.0 && !sub.is_normal());
    // A unit vector with one subnormal component is compared normally.
    let mut v: Vec<f64> = (0..n).map(|i| (i + 1) as f64).collect();
    v[3] = f64::from(sub);
    let mut b = with_values(&a, unit(v));
    b.values[3] = sub;
    let s = score(&CosineComparator.compare(&a, &b, MAX).unwrap());
    assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
    // An all-subnormal vector has (almost) zero norm: not a unit vector.
    let tiny = with_values(&a, vec![sub; n]);
    assert_eq!(
        CosineComparator.compare(&a, &tiny, MAX).unwrap_err().code(),
        codes::REPRESENTATION_INVALID
    );
    // The raw cosine of subnormal vectors is finite (f64 has the range).
    let c = cosine(&vec![sub; n], &vec![sub; n]).unwrap();
    assert!((c - 1.0).abs() < 1e-6);
    // Zero vector: invalid, no value fabricated.
    let zero = with_values(&a, vec![0.0; n]);
    assert_eq!(
        CosineComparator.compare(&zero, &a, MAX).unwrap_err().code(),
        codes::REPRESENTATION_INVALID
    );
    assert_eq!(cosine(&vec![0.0; n], &a.values), None);
    // Shape: a value count that differs from the declared dims is invalid.
    let mut short = with_values(&a, a.values[..n - 1].to_vec());
    short.meta.dims = n as u32;
    assert_eq!(
        CosineComparator
            .compare(&a, &short, MAX)
            .unwrap_err()
            .code(),
        codes::REPRESENTATION_INVALID
    );
}

#[test]
fn cosine_invariants_hold_on_seeded_synthetic_vectors() {
    let a = base();
    let c = CosineComparator;
    // Self: 1. Opposite: −1, the bottom of the range (no clamping needed).
    assert!((score(&c.compare(&a, &a.clone(), MAX).unwrap()) - 1.0).abs() < 1e-6);
    let neg = with_values(&a, a.values.iter().map(|v| -v).collect());
    assert!((score(&c.compare(&a, &neg, MAX).unwrap()) + 1.0).abs() < 1e-6);
    // Seeded random unit vectors under the same recognized metadata.
    let mut rng = Rng::new(SEED);
    let n = a.values.len();
    let vs: Vec<VoiceRepresentation> = (0..16)
        .map(|_| {
            let v: Vec<f64> = (0..n).map(|_| f64::from(rng.next_f32())).collect();
            with_values(&a, unit(v))
        })
        .collect();
    for x in &vs {
        for y in &vs {
            let s1 = c.compare(x, y, MAX).unwrap();
            let s2 = c.compare(y, x, MAX).unwrap();
            let (v1, v2) = (score(&s1), score(&s2));
            assert!((-1.0..=1.0).contains(&v1));
            assert_eq!(v1.to_bits(), v2.to_bits(), "symmetric, bit for bit");
            assert_eq!(
                score(&c.compare(x, y, MAX).unwrap()).to_bits(),
                v1.to_bits(),
                "deterministic"
            );
            s1.validate().unwrap();
        }
    }
}

#[test]
fn comparison_is_bounded_by_the_dimension_limit() {
    let a = base();
    // A descriptor over the configured limit is refused before any value.
    let e = CosineComparator.compare(&a, &a.clone(), 8).unwrap_err();
    assert_eq!(e.code(), codes::REPRESENTATION_INVALID);
    assert!(format!("{e:?}").contains("invalid_dimensions"));
}
