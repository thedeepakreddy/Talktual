//! Phase 8.2 tests of the real DSP analysis code on **synthetic** signals
//! (harmonic tones through resonators, `ce_voice::synth`; not speech).
//! Tolerances describe these signals only, not real voices.

use ce_audio_intel::synth::{Rng, noise};
use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
use ce_core::ids::*;
use ce_core::time::MonotonicTime;
use ce_core::voice::characteristic::builtin;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::analyzer::{AnalysisInputs, characteristics};
use ce_voice::scripted::{ScriptedAnalyzer, ScriptedBehavior};
use ce_voice::synth::{SynthVoice, voice};
use ce_voice::*;
use uuid::Uuid;

#[derive(Debug, Default)]
struct Seq(std::sync::atomic::AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> Uuid {
        Uuid::from_u128(u128::from(
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
        ))
    }
}

fn blocks(samples: &[f32], rate: u32, channels: u16) -> Vec<AudioBlock> {
    let per = (rate / 50) as usize * channels as usize; // 20 ms blocks
    samples
        .chunks(per)
        .enumerate()
        .map(|(i, c)| AudioBlock {
            meta: AudioFrameMeta {
                stream_id: AudioStreamId::from_uuid(Uuid::from_u128(1)),
                session_id: SessionId::from_uuid(Uuid::from_u128(2)),
                correlation_id: CorrelationId::from_uuid(Uuid::from_u128(3)),
                sequence: i as u64,
                frame_index: (i * per / channels as usize) as u64,
                frames: (c.len() / channels as usize) as u32,
                sample_rate: rate,
                channels,
                layout: if channels == 1 {
                    ChannelLayout::Mono
                } else {
                    ChannelLayout::Stereo
                },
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

fn request(samples: &[f32], rate: u32, channels: u16, options: AnalysisOptions) -> AnalysisRequest {
    AnalysisRequest {
        subject: SubjectRef::parse("synthetic-1").unwrap(),
        grant: VoiceGrantId::from_uuid(Uuid::from_u128(9)),
        provenance: InputProvenance {
            source: InputSource::Synthetic,
            session: SessionId::from_uuid(Uuid::from_u128(2)),
        },
        audio: blocks(samples, rate, channels),
        options,
    }
}

fn pipeline() -> AnalysisPipeline {
    AnalysisPipeline::new(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(StatsRepresenter)],
    )
    .unwrap()
}

fn run(samples: &[f32], rate: u32, options: AnalysisOptions) -> AnalysisReport {
    pipeline()
        .run(
            &request(samples, rate, 1, options),
            &Seq::default(),
            MonotonicTime::from_nanos(7),
            &Budget::unbounded(),
        )
        .unwrap()
}

fn with_repr() -> AnalysisOptions {
    AnalysisOptions {
        representations: vec![RepresentationKind::AcousticStatistics],
        ..Default::default()
    }
}

fn value(a: &VoiceAnalysis, id: &str) -> CharacteristicValue {
    a.characterization
        .as_ref()
        .unwrap()
        .get(id)
        .unwrap()
        .value
        .clone()
}

fn num(a: &VoiceAnalysis, id: &str) -> f64 {
    match value(a, id) {
        CharacteristicValue::Measured { value, .. }
        | CharacteristicValue::Estimated { value, .. } => value,
        other => panic!("{id} not numeric: {other:?}"),
    }
}

fn secs(v: &SynthVoice, rate: u32, s: f32) -> Vec<f32> {
    voice(v, rate, s)
}

// ---------------------------------------------------------------- pitch

#[test]
fn pitch_is_measured_within_one_percent_across_frequencies_and_rates() {
    for rate in [16_000u32, 48_000] {
        for f0 in [90.0f32, 120.0, 180.0, 250.0, 400.0] {
            let r = run(
                &secs(
                    &SynthVoice {
                        f0,
                        ..Default::default()
                    },
                    rate,
                    3.0,
                ),
                rate,
                AnalysisOptions::default(),
            );
            assert_eq!(
                r.analysis.status,
                AnalysisStatus::Complete,
                "{f0} Hz @ {rate}"
            );
            let got = num(&r.analysis, builtin::PITCH_MEDIAN_HZ);
            let err = (got - f64::from(f0)).abs() / f64::from(f0);
            assert!(
                err < 0.01,
                "{f0} Hz @ {rate}: measured {got:.2} ({:.3} %)",
                err * 100.0
            );
            assert!(matches!(
                value(&r.analysis, builtin::PITCH_MEDIAN_HZ),
                CharacteristicValue::Measured {
                    unit: CharacteristicUnit::Hz,
                    ..
                }
            ));
        }
    }
}

#[test]
fn vibrato_widens_pitch_range_and_lowers_stability() {
    let steady = run(
        &secs(&SynthVoice::default(), 16_000, 3.0),
        16_000,
        AnalysisOptions::default(),
    );
    let vib = run(
        &secs(
            &SynthVoice {
                vibrato: 0.05,
                ..Default::default()
            },
            16_000,
            3.0,
        ),
        16_000,
        AnalysisOptions::default(),
    );
    let (r0, r1) = (
        num(&steady.analysis, builtin::PITCH_RANGE_ST),
        num(&vib.analysis, builtin::PITCH_RANGE_ST),
    );
    // ±5 % vibrato spans ≈ 1.7 semitones; p10–p90 must show most of it.
    assert!(
        r0 < 0.2 && (1.0..2.0).contains(&r1),
        "range steady {r0:.2} vibrato {r1:.2}"
    );
    assert!(
        num(&vib.analysis, builtin::PITCH_STABILITY_ST)
            > num(&steady.analysis, builtin::PITCH_STABILITY_ST)
    );
    let jit = run(
        &secs(
            &SynthVoice {
                jitter: 0.03,
                ..Default::default()
            },
            16_000,
            3.0,
        ),
        16_000,
        AnalysisOptions::default(),
    );
    assert!(
        num(&jit.analysis, builtin::PITCH_STABILITY_ST)
            > num(&steady.analysis, builtin::PITCH_STABILITY_ST)
    );
}

#[test]
fn stereo_with_identical_channels_matches_mono() {
    let mono = secs(&SynthVoice::default(), 16_000, 2.0);
    let stereo: Vec<f32> = mono.iter().flat_map(|v| [*v, *v]).collect();
    let a = run(&mono, 16_000, AnalysisOptions::default());
    let b = pipeline()
        .run(
            &request(&stereo, 16_000, 2, AnalysisOptions::default()),
            &Seq::default(),
            MonotonicTime::from_nanos(7),
            &Budget::unbounded(),
        )
        .unwrap();
    assert_eq!(b.analysis.format.channels, 2);
    assert_eq!(a.analysis.characterization, b.analysis.characterization);
}

// ---------------------------------------------------------------- energy, spectrum

#[test]
fn energy_follows_amplitude_while_pitch_and_spectral_shape_do_not() {
    let loud = run(
        &secs(
            &SynthVoice {
                amplitude: 0.5,
                ..Default::default()
            },
            16_000,
            3.0,
        ),
        16_000,
        with_repr(),
    );
    let quiet = run(
        &secs(
            &SynthVoice {
                amplitude: 0.05,
                ..Default::default()
            },
            16_000,
            3.0,
        ),
        16_000,
        with_repr(),
    );
    let d = num(&loud.analysis, builtin::ENERGY_MEAN_DBFS)
        - num(&quiet.analysis, builtin::ENERGY_MEAN_DBFS);
    assert!(
        (d - 20.0).abs() < 0.5,
        "a 10× amplitude change is 20 dB: got {d:.2}"
    );
    assert!(
        (num(&loud.analysis, builtin::PITCH_MEDIAN_HZ)
            - num(&quiet.analysis, builtin::PITCH_MEDIAN_HZ))
        .abs()
            < 0.5
    );
    assert!(
        (num(&loud.analysis, builtin::SPECTRAL_TILT_DB_OCT)
            - num(&quiet.analysis, builtin::SPECTRAL_TILT_DB_OCT))
        .abs()
            < 0.5
    );
    let s = cosine(
        &loud.representations[0].values,
        &quiet.representations[0].values,
    )
    .unwrap();
    assert!(s > 0.999, "the representation is level-independent: {s}");
}

#[test]
fn spectral_measures_follow_the_spectrum() {
    // A steeper harmonic roll-off lowers the centroid, roll-off point and tilt.
    let bright = run(
        &secs(
            &SynthVoice {
                tilt_db_per_octave: -3.0,
                ..Default::default()
            },
            16_000,
            3.0,
        ),
        16_000,
        AnalysisOptions::default(),
    );
    let dark = run(
        &secs(
            &SynthVoice {
                tilt_db_per_octave: -18.0,
                ..Default::default()
            },
            16_000,
            3.0,
        ),
        16_000,
        AnalysisOptions::default(),
    );
    for id in [
        builtin::SPECTRAL_CENTROID_HZ,
        builtin::SPECTRAL_ROLLOFF_HZ,
        builtin::SPECTRAL_TILT_DB_OCT,
    ] {
        assert!(num(&bright.analysis, id) > num(&dark.analysis, id), "{id}");
    }
    // Pure tone: centroid at the tone, roll-off within one bin of it.
    let tone = ce_audio_intel::synth::sine(500.0, 16_000, 0.5, 48_000);
    let r = run(&tone, 16_000, AnalysisOptions::default());
    assert!((num(&r.analysis, builtin::SPECTRAL_CENTROID_HZ) - 500.0).abs() < 40.0);
    assert!(
        (num(&r.analysis, builtin::SPECTRAL_ROLLOFF_HZ) - 500.0).abs() <= 31.25 + 1e-6,
        "one 31.25 Hz bin"
    );
    assert!((num(&r.analysis, builtin::PITCH_MEDIAN_HZ) - 500.0).abs() < 5.0);
}

// ---------------------------------------------------------------- quality and rejection

#[test]
fn silence_noise_short_input_and_tiny_clips_are_rejected_with_reasons() {
    let silence = vec![0.0f32; 48_000];
    let r = run(&silence, 16_000, AnalysisOptions::default());
    assert_eq!(
        r.analysis.status,
        AnalysisStatus::Rejected {
            reason: RejectionReason::UnusableInput
        }
    );
    assert!(r.analysis.quality.issues.contains(&QualityIssue::Silence));
    assert!(r.analysis.characterization.is_none());

    let white = noise(7, 48_000, 0.3);
    let r = run(&white, 16_000, AnalysisOptions::default());
    assert_eq!(
        r.analysis.status,
        AnalysisStatus::Rejected {
            reason: RejectionReason::UnusableInput
        },
        "{:?}",
        r.analysis.quality
    );
    assert!(
        r.analysis
            .quality
            .issues
            .contains(&QualityIssue::InsufficientSpeech),
        "noise has no voiced speech"
    );

    let short = secs(&SynthVoice::default(), 16_000, 0.5);
    let r = run(&short, 16_000, AnalysisOptions::default());
    assert!(
        r.analysis
            .quality
            .issues
            .contains(&QualityIssue::InsufficientSpeech)
    );
    assert_eq!(r.analysis.quality.verdict, QualityVerdict::Unusable);

    let tiny = secs(&SynthVoice::default(), 16_000, 0.01); // shorter than one frame
    let r = run(&tiny, 16_000, AnalysisOptions::default());
    assert_eq!(r.diagnostics.frames, 0);
    assert_eq!(
        r.analysis.status,
        AnalysisStatus::Rejected {
            reason: RejectionReason::UnusableInput
        }
    );
    r.analysis.validate().unwrap();
}

#[test]
fn noise_lowers_the_snr_estimate_and_is_flagged() {
    let clean = secs(&SynthVoice::default(), 16_000, 4.0);
    let mut snrs = Vec::new();
    for noise_amp in [0.001f32, 0.01, 0.1] {
        let mut s = clean.clone();
        let nz = noise(3, s.len(), noise_amp);
        ce_audio_intel::synth::mix_into(&mut s, &nz);
        let r = run(&s, 16_000, AnalysisOptions::default());
        snrs.push(
            r.analysis
                .quality
                .snr_db
                .expect("pauses give an SNR estimate"),
        );
        if noise_amp >= 0.1 {
            assert!(
                r.analysis.quality.issues.contains(&QualityIssue::Noisy),
                "{:?}",
                r.analysis.quality
            );
            assert_eq!(r.analysis.quality.verdict, QualityVerdict::Marginal);
        }
        // Pitch stays within 2 % at these levels (synthetic; uniform noise
        // of peak 0.1 is ≈ 12 dB below the voice).
        let p = num(&r.analysis, builtin::PITCH_MEDIAN_HZ);
        assert!(
            (p - 140.0).abs() / 140.0 < 0.02,
            "noise {noise_amp}: {p:.2}"
        );
    }
    assert!(snrs[0] > snrs[1] && snrs[1] > snrs[2], "{snrs:?}");
    // HNR estimate falls with noise.
    let mut noisy = clean.clone();
    let nz = noise(3, noisy.len(), 0.05);
    ce_audio_intel::synth::mix_into(&mut noisy, &nz);
    let a = run(&clean, 16_000, AnalysisOptions::default());
    let b = run(&noisy, 16_000, AnalysisOptions::default());
    assert!(num(&a.analysis, builtin::HNR_DB) > num(&b.analysis, builtin::HNR_DB));
    assert!(
        matches!(
            value(&a.analysis, builtin::HNR_DB),
            CharacteristicValue::Estimated { .. }
        ),
        "HNR is an estimate"
    );
}

#[test]
fn clipping_is_flagged_and_makes_hnr_unavailable() {
    let mut s = secs(
        &SynthVoice {
            amplitude: 0.5,
            ..Default::default()
        },
        16_000,
        3.0,
    );
    for v in &mut s {
        *v = (*v * 4.0).clamp(-1.0, 1.0);
    }
    let r = run(&s, 16_000, AnalysisOptions::default());
    assert!(r.analysis.quality.clipped_ratio > 0.01);
    assert!(r.analysis.quality.issues.contains(&QualityIssue::Clipping));
    assert_eq!(
        value(&r.analysis, builtin::HNR_DB),
        CharacteristicValue::Unavailable {
            reason: UnavailableReason::Clipped
        }
    );
}

#[test]
fn low_sample_rates_are_marginal_and_refuse_the_representation() {
    let r = run(
        &secs(&SynthVoice::default(), 8_000, 3.0),
        8_000,
        with_repr(),
    );
    assert!(
        r.analysis
            .quality
            .issues
            .contains(&QualityIssue::LowSampleRate)
    );
    assert_eq!(r.analysis.quality.verdict, QualityVerdict::Marginal);
    assert!(r.representations.is_empty());
    assert_eq!(
        r.diagnostics.representation_failures,
        vec![(
            RepresentationKind::AcousticStatistics,
            codes::REPRESENTATION_INVALID.to_string()
        )]
    );
    let p = num(&r.analysis, builtin::PITCH_MEDIAN_HZ);
    assert!(
        (p - 140.0).abs() < 1.5,
        "pitch still measured at 8 kHz: {p}"
    );
}

#[test]
fn invalid_input_is_an_error_not_a_result() {
    let mut s = secs(&SynthVoice::default(), 16_000, 1.0);
    s[100] = f32::NAN;
    let e = pipeline()
        .run(
            &request(&s, 16_000, 1, AnalysisOptions::default()),
            &Seq::default(),
            MonotonicTime::from_nanos(0),
            &Budget::unbounded(),
        )
        .unwrap_err();
    assert_eq!(e.code(), codes::INPUT_INVALID);
    s[100] = f32::INFINITY;
    assert!(
        pipeline()
            .run(
                &request(&s, 16_000, 1, AnalysisOptions::default()),
                &Seq::default(),
                MonotonicTime::from_nanos(0),
                &Budget::unbounded()
            )
            .is_err()
    );
    let long = vec![0.1f32; 16_000 * 31];
    assert_eq!(
        pipeline()
            .run(
                &request(&long, 16_000, 1, AnalysisOptions::default()),
                &Seq::default(),
                MonotonicTime::from_nanos(0),
                &Budget::unbounded()
            )
            .unwrap_err()
            .code(),
        codes::INPUT_INVALID,
        "longer than max_clip_ms (30 s)"
    );
    assert!(MonoClip::from_mono(vec![], 16_000, &VoiceInputLimits::default()).is_err());
    assert!(MonoClip::from_mono(vec![0.1; 10], 1_000, &VoiceInputLimits::default()).is_err());
}

// ---------------------------------------------------------------- pipeline behaviour

#[test]
fn requested_subsets_unknown_ids_and_unsupported_capabilities() {
    let s = secs(&SynthVoice::default(), 16_000, 2.0);
    let opts = AnalysisOptions {
        characteristics: vec![
            CharacteristicId::parse(builtin::PITCH_MEDIAN_HZ).unwrap(),
            CharacteristicId::parse("x.vendor.unknown").unwrap(),
        ],
        ..Default::default()
    };
    let r = run(&s, 16_000, opts);
    let c = r.analysis.characterization.as_ref().unwrap();
    assert_eq!(c.characteristics.len(), 1, "only what was asked for");
    assert_eq!(
        r.analysis.status,
        AnalysisStatus::Partial {
            missing: vec![CharacteristicId::parse("x.vendor.unknown").unwrap()]
        }
    );
    let bad_analyzer = AnalysisOptions {
        analyzer: Some("x.other".into()),
        ..Default::default()
    };
    assert_eq!(
        pipeline()
            .run(
                &request(&s, 16_000, 1, bad_analyzer),
                &Seq::default(),
                MonotonicTime::from_nanos(0),
                &Budget::unbounded()
            )
            .unwrap_err()
            .code(),
        codes::UNSUPPORTED
    );
    let embedding = AnalysisOptions {
        representations: vec![RepresentationKind::IdentityEmbedding],
        ..Default::default()
    };
    assert_eq!(
        pipeline()
            .run(
                &request(&s, 16_000, 1, embedding),
                &Seq::default(),
                MonotonicTime::from_nanos(0),
                &Budget::unbounded()
            )
            .unwrap_err()
            .code(),
        codes::UNSUPPORTED,
        "no identity embeddings exist"
    );
}

fn scripted(b: ScriptedBehavior) -> AnalysisPipeline {
    AnalysisPipeline::new(
        VoiceSettings::default(),
        Box::new(ScriptedAnalyzer::new(b)),
        vec![],
    )
    .unwrap()
}

#[test]
fn failures_timeouts_cancellation_and_invalid_output_never_become_success() {
    let s = secs(&SynthVoice::default(), 16_000, 2.0);
    let req = request(&s, 16_000, 1, AnalysisOptions::default());
    let go = |p: &mut AnalysisPipeline, b: &Budget| {
        p.run(&req, &Seq::default(), MonotonicTime::from_nanos(0), b)
            .unwrap()
    };
    let status = |r: &AnalysisReport| r.analysis.status.clone();

    let ok = go(
        &mut scripted(ScriptedBehavior::Succeed(123.0)),
        &Budget::unbounded(),
    );
    assert_eq!(status(&ok), AnalysisStatus::Complete);
    assert_eq!(
        ok.analysis
            .characterization
            .as_ref()
            .unwrap()
            .provenance
            .implementation,
        ImplementationKind::Scripted
    );

    assert_eq!(
        status(&go(
            &mut scripted(ScriptedBehavior::Fail),
            &Budget::unbounded()
        )),
        AnalysisStatus::Rejected {
            reason: RejectionReason::AnalyzerFailed
        }
    );
    for b in [
        ScriptedBehavior::NonFinite,
        ScriptedBehavior::Undeclared,
        ScriptedBehavior::WrongProvenance,
    ] {
        let r = go(&mut scripted(b.clone()), &Budget::unbounded());
        assert_eq!(
            status(&r),
            AnalysisStatus::Rejected {
                reason: RejectionReason::InvalidAnalyzerOutput
            },
            "{b:?}"
        );
        assert!(r.diagnostics.invalid_output);
        assert!(r.analysis.characterization.is_none());
    }
    // Deadline during a slow analyzer.
    let budget = Budget {
        cancel: CancelToken::new(),
        deadline: Some(std::time::Instant::now() + std::time::Duration::from_millis(30)),
    };
    let t0 = std::time::Instant::now();
    let r = go(
        &mut scripted(ScriptedBehavior::Delay(std::time::Duration::from_secs(5))),
        &budget,
    );
    assert_eq!(
        status(&r),
        AnalysisStatus::Rejected {
            reason: RejectionReason::DeadlineExceeded
        }
    );
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(2),
        "stopped promptly"
    );
    // Cancellation before and during.
    let pre = Budget::unbounded();
    pre.cancel.cancel();
    assert_eq!(
        status(&go(&mut pipeline(), &pre)),
        AnalysisStatus::Rejected {
            reason: RejectionReason::Cancelled
        }
    );
    let during = Budget::unbounded();
    let tok = during.cancel.clone();
    let h = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        tok.cancel();
    });
    let r = go(
        &mut scripted(ScriptedBehavior::Delay(std::time::Duration::from_secs(5))),
        &during,
    );
    h.join().unwrap();
    assert_eq!(
        status(&r),
        AnalysisStatus::Rejected {
            reason: RejectionReason::Cancelled
        }
    );
    // Deadline already passed: rejected without analysing.
    let past = Budget {
        cancel: CancelToken::new(),
        deadline: Some(std::time::Instant::now()),
    };
    assert_eq!(
        status(&go(&mut pipeline(), &past)),
        AnalysisStatus::Rejected {
            reason: RejectionReason::DeadlineExceeded
        }
    );
}

#[test]
fn analysis_and_representation_are_deterministic() {
    let s = secs(
        &SynthVoice {
            jitter: 0.02,
            vibrato: 0.03,
            ..Default::default()
        },
        16_000,
        3.0,
    );
    let a = run(&s, 16_000, with_repr());
    let b = run(&s, 16_000, with_repr());
    assert_eq!(
        serde_json::to_string(&a.analysis).unwrap(),
        serde_json::to_string(&b.analysis).unwrap()
    );
    let bits = |r: &AnalysisReport| {
        r.representations[0]
            .values
            .iter()
            .map(|v| v.to_bits())
            .collect::<Vec<_>>()
    };
    assert_eq!(bits(&a), bits(&b));
    assert_eq!(
        a.representations[0].fingerprint(),
        b.representations[0].fingerprint()
    );
}

// ---------------------------------------------------------------- representation and similarity

#[test]
fn stats_representation_is_valid_biometric_and_l2_normalized() {
    let r = run(
        &secs(&SynthVoice::default(), 16_000, 3.0),
        16_000,
        with_repr(),
    );
    let rep = &r.representations[0];
    rep.validate(VoiceResourceLimits::default().max_representation_dims)
        .unwrap();
    assert_eq!(
        rep.meta.kind,
        RepresentationKind::AcousticStatistics,
        "never an identity embedding"
    );
    assert_eq!(rep.meta.data_class, ce_core::privacy::DataClass::Biometric);
    assert_eq!(
        (rep.meta.dims, rep.meta.normalization),
        (32, Normalization::L2)
    );
    let norm: f64 = rep
        .values
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    assert!((norm - 1.0).abs() < 1e-5);
    assert_eq!(rep.meta.provenance.implementation, ImplementationKind::Dsp);
}

fn rep(v: &SynthVoice) -> VoiceRepresentation {
    run(&secs(v, 16_000, 4.0), 16_000, with_repr())
        .representations
        .remove(0)
}

fn score(o: &ComparisonOutcome) -> f32 {
    match o {
        ComparisonOutcome::Compared { score, .. } => score.value,
        ComparisonOutcome::Refused { .. } => panic!("refused"),
    }
}

#[test]
fn cosine_similarity_is_uncalibrated_acoustic_and_refuses_incompatible_inputs() {
    let max = VoiceResourceLimits::default().max_representation_dims;
    let base = SynthVoice::default();
    let a = rep(&base);
    let a2 = rep(&SynthVoice {
        seed: 99,
        jitter: 0.01,
        ..base
    });
    let far = rep(&SynthVoice {
        f0: 260.0,
        tilt_db_per_octave: -4.0,
        formant1: 900.0,
        ..base
    });
    let c = CosineComparator;
    let same = c.compare(&a, &a, max).unwrap();
    assert!((score(&same) - 1.0).abs() < 1e-6);
    let near = c.compare(&a, &a2, max).unwrap();
    let distant = c.compare(&a, &far, max).unwrap();
    // Synthetic signals only: the same generator settings score higher than
    // different settings. This is not identity evidence.
    assert!(
        score(&near) > score(&distant),
        "near {} distant {}",
        score(&near),
        score(&distant)
    );
    let ComparisonOutcome::Compared {
        kind,
        limitations,
        score: s,
        method,
        ..
    } = &near
    else {
        unreachable!()
    };
    assert_eq!(*kind, SimilarityKind::Acoustic);
    assert!(!s.calibrated);
    assert_eq!(method, "cosine");
    assert!(limitations.contains(&ComparisonLimitation::NotIdentityVerification));
    assert!(limitations.contains(&ComparisonLimitation::Uncalibrated));
    // Symmetry.
    assert_eq!(
        score(&c.compare(&a, &far, max).unwrap()),
        score(&c.compare(&far, &a, max).unwrap())
    );
    // Short input is flagged.
    let short = run(&secs(&base, 16_000, 2.0), 16_000, with_repr())
        .representations
        .remove(0);
    let ComparisonOutcome::Compared { limitations, .. } = c.compare(&a, &short, max).unwrap()
    else {
        unreachable!()
    };
    assert!(limitations.contains(&ComparisonLimitation::ShortInput));
    // Incompatible: refused with reasons, no score.
    let mut other = a.clone();
    other.meta.provenance.version = "2.0.0".into();
    match c.compare(&a, &other, max).unwrap() {
        ComparisonOutcome::Refused { compatibility } => {
            assert_eq!(
                compatibility,
                Compatibility::Incompatible {
                    reasons: vec![IncompatibilityReason::VersionMismatch]
                }
            );
        }
        o => panic!("{o:?}"),
    }
    // Invalid representations are errors.
    let mut nan = a.clone();
    nan.values[3] = f32::NAN;
    assert!(c.compare(&a, &nan, max).is_err());
    let mut zero = a.clone();
    zero.meta.normalization = Normalization::None;
    zero.values.iter_mut().for_each(|v| *v = 0.0);
    let mut zero2 = zero.clone();
    zero2.id = RepresentationId::from_uuid(Uuid::from_u128(77));
    // Phase 8.5: `normalization: none` is not what `ce.voice.stats`
    // produces, so the pair is refused from metadata before any value is
    // read (it used to fail on the zero values).
    assert_eq!(
        c.compare(&zero, &zero2, max).unwrap(),
        ComparisonOutcome::Refused {
            compatibility: Compatibility::Incompatible {
                reasons: vec![IncompatibilityReason::UnrecognizedExtractor]
            }
        }
    );
    // With a recognized descriptor, zero values are still an error.
    let mut zero_l2 = a.clone();
    zero_l2.values.iter_mut().for_each(|v| *v = 0.0);
    assert_eq!(
        c.compare(&a, &zero_l2, max).unwrap_err().code(),
        codes::REPRESENTATION_INVALID
    );
}

#[test]
fn cosine_is_numerically_stable() {
    assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]), Some(1.0));
    assert_eq!(cosine(&[1.0, 0.0], &[-1.0, 0.0]), Some(-1.0));
    assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]), Some(0.0));
    assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), None);
    assert_eq!(cosine(&[1.0], &[1.0, 2.0]), None);
    assert_eq!(cosine(&[], &[]), None);
    assert_eq!(cosine(&[f32::NAN], &[1.0]), None);
    assert_eq!(cosine(&[f32::INFINITY, 1.0], &[1.0, 1.0]), None);
    // Tiny and huge magnitudes (f64 accumulation).
    let tiny = vec![1e-20f32; 32];
    assert!((cosine(&tiny, &tiny).unwrap() - 1.0).abs() < 1e-6);
    let huge = vec![1e18f32; 32];
    assert!((cosine(&huge, &huge).unwrap() - 1.0).abs() < 1e-6);
    let mut rng = Rng::new(5);
    let a: Vec<f32> = (0..1024).map(|_| rng.next_f32()).collect();
    let b: Vec<f32> = (0..1024).map(|_| rng.next_f32()).collect();
    let s = cosine(&a, &b).unwrap();
    assert!((-1.0..=1.0).contains(&s));
}

// ---------------------------------------------------------------- capabilities, privacy, bounds

#[test]
fn declared_capabilities_are_honest() {
    for caps in [
        DspAnalyzer::describe(),
        StatsRepresenter::describe(),
        CosineComparator::describe(),
        ScriptedAnalyzer::describe(),
    ] {
        caps.validate().unwrap();
        assert!(!caps.supports(VoiceOperation::VerifyIdentity));
        assert!(!caps.supports(VoiceOperation::Create));
        assert!(!caps.supports(VoiceOperation::Transform));
        assert_eq!(caps.locality, VoiceLocality::InProcess);
        assert!(caps.offline && !caps.streaming);
    }
    assert_eq!(
        DspAnalyzer::describe().implementation,
        ImplementationKind::Dsp
    );
    assert_eq!(
        ScriptedAnalyzer::describe().implementation,
        ImplementationKind::Scripted
    );
    assert_eq!(
        DspAnalyzer::describe().characteristics.len(),
        builtin::ALL.len()
    );
    assert_eq!(
        StatsRepresenter::describe().representation_kinds,
        vec![RepresentationKind::AcousticStatistics]
    );
    // Every characteristic the analyzer produces is declared, built in and
    // none is in a prohibited namespace.
    let r = run(
        &secs(&SynthVoice::default(), 16_000, 2.0),
        16_000,
        AnalysisOptions::default(),
    );
    for c in &r
        .analysis
        .characterization
        .as_ref()
        .unwrap()
        .characteristics
    {
        assert!(c.id.is_builtin());
        assert!(
            !PROHIBITED_NAMESPACES
                .iter()
                .any(|p| c.id.as_str().contains(p))
        );
    }
    assert!(
        r.analysis.characterization.unwrap().labels.is_empty(),
        "no descriptive labels"
    );
}

#[test]
fn results_and_diagnostics_carry_no_audio_and_stay_bounded() {
    let s = secs(&SynthVoice::default(), 16_000, 3.0);
    let r = run(&s, 16_000, with_repr());
    let json = serde_json::to_string(&r.analysis).unwrap();
    assert!(!json.contains("samples"), "no audio in the analysis");
    assert!(json.len() < 8_192, "bounded result: {} bytes", json.len());
    let diag = format!("{:?}", r.diagnostics);
    assert!(!diag.contains("values") && !diag.contains("samples"));
    let clip = MonoClip::from_mono(s.clone(), 16_000, &VoiceInputLimits::default()).unwrap();
    let dbg = format!("{clip:?}");
    assert!(
        !dbg.contains(&format!("{}", s[1000])) && dbg.len() < 300,
        "Debug never prints samples: {dbg}"
    );
    let summary = serde_json::to_string(&r.representations[0].summary()).unwrap();
    assert!(!summary.contains("values"));
}

#[test]
fn work_is_bounded_by_the_clip_limit() {
    let lim = VoiceInputLimits::default();
    // The longest accepted clip: frames = (n − frame) / hop + 1 ≤ 3000.
    let s = secs(
        &SynthVoice::default(),
        16_000,
        lim.max_clip_ms as f32 / 1_000.0,
    );
    let clip = MonoClip::from_mono(s, 16_000, &lim).unwrap();
    let f = features::extract(&clip, &Budget::unbounded()).unwrap();
    assert!(f.frames.len() <= 3_000, "{}", f.frames.len());
    assert_eq!(f.ltas.len(), f.frame_len / 2 + 1);
    let q = quality::assess(&clip, &f, &lim);
    let inputs = AnalysisInputs {
        clip: &clip,
        features: &f,
        quality: &q,
        config_fingerprint: "x",
    };
    assert_eq!(
        characteristics(&inputs, &Budget::unbounded())
            .unwrap()
            .len(),
        builtin::ALL.len()
    );
    assert_eq!(features::frame_len(16_000), 512);
    assert_eq!(features::frame_len(48_000), 2_048);
    assert_eq!(features::frame_len(8_000), 256);
}

#[test]
fn quiet_voiced_passages_are_not_mistaken_for_noise() {
    // Continuous syllabic signal with no pauses: troughs are voiced, so no
    // frame counts as noise, the SNR is unknown and nothing is flagged.
    let s = secs(
        &SynthVoice {
            pause_ratio: 0.0,
            ..Default::default()
        },
        16_000,
        3.0,
    );
    let r = run(&s, 16_000, AnalysisOptions::default());
    assert_eq!(r.analysis.quality.snr_db, None);
    assert!(
        !r.analysis.quality.issues.contains(&QualityIssue::Noisy),
        "{:?}",
        r.analysis.quality
    );
    assert_eq!(r.analysis.quality.verdict, QualityVerdict::Usable);
    // The energy threshold rule.
    assert_eq!(
        features::activity_threshold(-120.0, -10.0),
        -60.0,
        "never below -60 dBFS"
    );
    assert_eq!(
        features::activity_threshold(-40.0, -10.0),
        -30.0,
        "floor + 10 dB"
    );
    assert_eq!(
        features::activity_threshold(-20.0, -10.0),
        -15.0,
        "floor + half the range"
    );
    assert_eq!(
        features::activity_threshold(-12.0, -10.0),
        -40.0,
        "stationary: loudest - 30 dB"
    );
}
