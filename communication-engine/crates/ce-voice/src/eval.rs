//! Phase 8.8 synthetic evaluation (`phase-8-plan.md` §15).
//!
//! Deterministic, model-free measurements of the built-in analysis,
//! representation, similarity and lifecycle behaviour, run on signals
//! generated in code ([`crate::synth`], `ce_audio_intel::synth`).
//!
//! **Synthetic only.** These signals are not speech and not anyone's voice.
//! No recording, dataset, download or model is used. Nothing here is evidence
//! of accuracy on real voices, of speaker identity, or of biometric
//! performance. Similarity scores are acoustic, uncalibrated measurements of
//! synthetic generator settings.
//!
//! Every function is deterministic for a given build: no clock, no
//! randomness except seeded generators, no timing. Timing (cost per second
//! of audio) is measured by the `evaluate_voice` example and is never part
//! of a pinned value. The pinned gate is `tests/evaluation.rs`; the report
//! is `docs/phases/phase-8-evaluation.md`.

use ce_audio_intel::synth as asynth;
use ce_core::CeError;
use ce_core::ids::{IdGenerator, SessionId, VoiceGrantId};
use ce_core::time::MonotonicTime;
use ce_core::voice::characteristic::builtin;
use ce_core::voice::{
    AnalysisOptions, AnalysisRequest, AnalysisStatus, CharacteristicValue, ComparisonOutcome,
    Compatibility, InputProvenance, InputSource, QualityIssue, QualityVerdict, RepresentationKind,
    SubjectRef, VoiceRepresentation, VoiceResourceLimits, VoiceSettings,
};

use crate::pipeline::{AnalysisPipeline, AnalysisReport};
use crate::representation::StatsRepresenter;
use crate::similarity::{Comparator, CosineComparator};
use crate::synth::{SynthVoice, voice};
use crate::{Budget, DspAnalyzer};

/// Sample rates used across the evaluation.
pub const RATES: [u32; 3] = [8_000, 16_000, 48_000];
/// f0 grid, Hz (§15: 80–400 Hz).
pub const F0_GRID: [f32; 6] = [80.0, 110.0, 160.0, 230.0, 330.0, 400.0];
/// Clip length for the analysis grids, seconds.
pub const CLIP_SECS: f32 = 3.0;
/// Sample rate of the single-rate experiments.
pub const RATE: u32 = 16_000;

/// The built-in analysis pipeline (`ce.voice.dsp` + `ce.voice.stats`) with
/// default settings.
pub fn pipeline() -> Result<AnalysisPipeline, CeError> {
    AnalysisPipeline::new(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(StatsRepresenter)],
    )
}

/// A synthetic analysis request for mono samples at `rate`.
pub fn request(
    samples: &[f32],
    rate: u32,
    ids: &dyn IdGenerator,
) -> Result<AnalysisRequest, CeError> {
    Ok(AnalysisRequest {
        subject: SubjectRef::parse("synthetic-eval")?,
        grant: VoiceGrantId::generate(ids),
        provenance: InputProvenance {
            source: InputSource::Synthetic,
            session: SessionId::generate(ids),
        },
        audio: vec![asynth::block(0, 0, rate, 1, samples.to_vec())],
        options: AnalysisOptions {
            representations: vec![RepresentationKind::AcousticStatistics],
            ..Default::default()
        },
    })
}

/// Run the built-in pipeline once.
pub fn analyze(
    samples: &[f32],
    rate: u32,
    ids: &dyn IdGenerator,
) -> Result<AnalysisReport, CeError> {
    pipeline()?.run(
        &request(samples, rate, ids)?,
        ids,
        MonotonicTime::from_nanos(0),
        &Budget::unbounded(),
    )
}

fn measured(r: &AnalysisReport, id: &str) -> Option<f64> {
    match &r.analysis.characterization.as_ref()?.get(id)?.value {
        CharacteristicValue::Measured { value, .. } => Some(*value),
        _ => None,
    }
}

/// Median f0 reported by the analyzer, Hz.
pub fn pitch_hz(r: &AnalysisReport) -> Option<f64> {
    measured(r, builtin::PITCH_MEDIAN_HZ)
}

/// Voiced ratio reported by the analyzer (share of active frames that are
/// voiced), 0..1.
pub fn voiced_ratio(r: &AnalysisReport) -> Option<f64> {
    measured(r, builtin::VOICED_RATIO)
}

/// Absolute pitch error in Hz and percent against the generator's f0.
fn error(measured: Option<f64>, f0: f32) -> (Option<f64>, Option<f64>) {
    let f0 = f64::from(f0);
    match measured {
        Some(m) => (Some((m - f0).abs()), Some((m - f0).abs() / f0 * 100.0)),
        None => (None, None),
    }
}

/// One condition of an analysis experiment.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalysisRow {
    /// Condition label.
    pub label: String,
    /// Sample rate.
    pub rate: u32,
    /// Generator f0, Hz (0 when there is none).
    pub f0: f32,
    /// Reported median f0, Hz.
    pub measured_hz: Option<f64>,
    /// Absolute error, Hz.
    pub error_hz: Option<f64>,
    /// Absolute error, %.
    pub error_pct: Option<f64>,
    /// Reported voiced ratio.
    pub voiced_ratio: Option<f64>,
    /// Quality verdict.
    pub verdict: QualityVerdict,
    /// Quality issues.
    pub issues: Vec<QualityIssue>,
    /// Estimated SNR, dB.
    pub snr_db: Option<f32>,
    /// Share of clipped samples.
    pub clipped_ratio: f32,
    /// Whether the analysis was rejected.
    pub rejected: bool,
}

fn row(label: String, rate: u32, f0: f32, r: &AnalysisReport) -> AnalysisRow {
    let measured_hz = pitch_hz(r);
    let (error_hz, error_pct) = if f0 > 0.0 {
        error(measured_hz, f0)
    } else {
        (None, None)
    };
    let q = &r.analysis.quality;
    AnalysisRow {
        label,
        rate,
        f0,
        measured_hz,
        error_hz,
        error_pct,
        voiced_ratio: voiced_ratio(r),
        verdict: q.verdict,
        issues: q.issues.clone(),
        snr_db: q.snr_db,
        clipped_ratio: q.clipped_ratio,
        rejected: matches!(r.analysis.status, AnalysisStatus::Rejected { .. }),
    }
}

/// E-01: pitch error over [`F0_GRID`] × [`RATES`] (default generator,
/// 3 s).
pub fn pitch_grid(ids: &dyn IdGenerator) -> Result<Vec<AnalysisRow>, CeError> {
    let mut out = Vec::new();
    for rate in RATES {
        for f0 in F0_GRID {
            let s = voice(
                &SynthVoice {
                    f0,
                    ..Default::default()
                },
                rate,
                CLIP_SECS,
            );
            out.push(row(format!("f0 {f0}"), rate, f0, &analyze(&s, rate, ids)?));
        }
    }
    Ok(out)
}

/// E-02: jitter (fraction of f0) and peak level, at f0 160 Hz, 16 kHz.
pub fn jitter_and_level(ids: &dyn IdGenerator) -> Result<Vec<AnalysisRow>, CeError> {
    let f0 = 160.0;
    let mut out = Vec::new();
    for jitter in [0.0f32, 0.005, 0.01, 0.02, 0.04] {
        let s = voice(
            &SynthVoice {
                f0,
                jitter,
                seed: 88,
                ..Default::default()
            },
            RATE,
            CLIP_SECS,
        );
        out.push(row(
            format!("jitter {:.1} %", jitter * 100.0),
            RATE,
            f0,
            &analyze(&s, RATE, ids)?,
        ));
    }
    for amplitude in [0.01f32, 0.05, 0.2, 0.5, 0.9] {
        let s = voice(
            &SynthVoice {
                f0,
                amplitude,
                ..Default::default()
            },
            RATE,
            CLIP_SECS,
        );
        out.push(row(
            format!("peak {amplitude}"),
            RATE,
            f0,
            &analyze(&s, RATE, ids)?,
        ));
    }
    Ok(out)
}

/// SNR levels for [`noise_sweep`], dB (`None`: clean).
pub const SNR_DB: [Option<f32>; 7] = [
    None,
    Some(30.0),
    Some(20.0),
    Some(15.0),
    Some(10.0),
    Some(5.0),
    Some(0.0),
];

fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|x| f64::from(*x) * f64::from(*x)).sum::<f64>() / s.len() as f64).sqrt() as f32
}

/// Add seeded white noise at `snr_db` relative to the signal's RMS.
pub fn with_noise(s: &[f32], snr_db: f32, seed: u64) -> Vec<f32> {
    let target = rms(s) / 10f32.powf(snr_db / 20.0);
    let mut n = asynth::noise(seed, s.len(), 1.0);
    asynth::scale_to_rms(&mut n, target);
    let mut out = s.to_vec();
    asynth::mix_into(&mut out, &n);
    out
}

/// E-03: white noise at [`SNR_DB`], f0 160 Hz, 16 kHz, on two signals:
/// * `steady`: continuous tone, so the SNR is the same in every frame (the
///   pitch-error measurement);
/// * `paused`: the default syllabic signal with 20 % pauses, so the quality
///   assessment has noise-only frames from which to estimate the SNR.
///
/// The SNR is relative to the RMS of the whole clean signal.
pub fn noise_sweep(ids: &dyn IdGenerator) -> Result<Vec<AnalysisRow>, CeError> {
    let f0 = 160.0;
    let steady = voice(
        &SynthVoice {
            f0,
            syllable_rate: 0.0,
            pause_ratio: 0.0,
            ..Default::default()
        },
        RATE,
        CLIP_SECS,
    );
    let paused = voice(
        &SynthVoice {
            f0,
            ..Default::default()
        },
        RATE,
        CLIP_SECS,
    );
    let mut out = Vec::new();
    for (name, clean) in [("steady", &steady), ("paused", &paused)] {
        for snr in SNR_DB {
            let (label, s) = match snr {
                None => (format!("{name}, clean"), clean.clone()),
                Some(db) => (format!("{name}, SNR {db} dB"), with_noise(clean, db, 21)),
            };
            out.push(row(label, RATE, f0, &analyze(&s, RATE, ids)?));
        }
    }
    Ok(out)
}

/// E-04: clipping, f0 160 Hz, 16 kHz. Two kinds:
/// * full-scale saturation: the signal is driven to `gain` × full scale and
///   hard-limited at ±1.0, as a converter would;
/// * clipping below full scale: a 0.9 peak signal hard-limited at a lower
///   level (the clip detector counts samples at full scale only, so this
///   kind is expected to go undetected; recorded as a limitation).
pub fn clipping(ids: &dyn IdGenerator) -> Result<Vec<AnalysisRow>, CeError> {
    let f0 = 160.0;
    let base = voice(
        &SynthVoice {
            f0,
            amplitude: 0.9,
            ..Default::default()
        },
        RATE,
        CLIP_SECS,
    );
    let mut out = Vec::new();
    out.push(row(
        "unclipped".into(),
        RATE,
        f0,
        &analyze(&base, RATE, ids)?,
    ));
    for gain in [1.5f32, 3.0, 10.0] {
        let mut s: Vec<f32> = base.iter().map(|x| x / 0.9 * gain).collect();
        asynth::clip(&mut s, 1.0);
        out.push(row(
            format!("saturated, {gain}× full scale"),
            RATE,
            f0,
            &analyze(&s, RATE, ids)?,
        ));
    }
    for limit in [0.5f32, 0.1] {
        let mut s = base.clone();
        asynth::clip(&mut s, limit);
        out.push(row(
            format!("limited at {limit} (below full scale)"),
            RATE,
            f0,
            &analyze(&s, RATE, ids)?,
        ));
    }
    Ok(out)
}

/// One voiced-ratio condition: tone and silence spans of known length.
#[derive(Clone, Debug, PartialEq)]
pub struct VoicedRow {
    /// Condition label.
    pub label: String,
    /// Share of the clip that is tone (ground truth).
    pub true_tone_share: f64,
    /// Share of frames the pipeline marked active (speech-like).
    pub active_share: f64,
    /// Share of frames the pipeline marked voiced.
    pub voiced_share: f64,
    /// Absolute error of `voiced_share` against `true_tone_share`.
    pub abs_error: f64,
    /// Reported `pitch.voiced_ratio` (voiced among active frames).
    pub reported_voiced_ratio: Option<f64>,
}

/// E-05: voiced-ratio accuracy. Each clip alternates 500 ms steady
/// harmonic tone (f0 160 Hz) with silence so that the tone share is known
/// exactly; frame-level ground truth is that share.
pub fn voiced_share(ids: &dyn IdGenerator) -> Result<Vec<VoicedRow>, CeError> {
    let tone = voice(
        &SynthVoice {
            f0: 160.0,
            syllable_rate: 0.0,
            pause_ratio: 0.0,
            ..Default::default()
        },
        RATE,
        0.5,
    );
    let silence = vec![0.0f32; tone.len()];
    let mut out = Vec::new();
    // (tone spans, silence spans) per 4 s clip of 8 spans.
    for tone_spans in [8usize, 6, 4, 2, 1] {
        let mut s = Vec::new();
        for i in 0..8 {
            // Spread tone spans evenly.
            let is_tone = (i * tone_spans) / 8 != ((i + 1) * tone_spans) / 8;
            s.extend_from_slice(if is_tone { &tone } else { &silence });
        }
        let r = analyze(&s, RATE, ids)?;
        let d = &r.diagnostics;
        let frames = f64::from(d.frames.max(1));
        let truth = tone_spans as f64 / 8.0;
        let voiced = f64::from(d.voiced_frames) / frames;
        out.push(VoicedRow {
            label: format!("{tone_spans}/8 tone"),
            true_tone_share: truth,
            active_share: f64::from(d.active_frames) / frames,
            voiced_share: voiced,
            abs_error: (voiced - truth).abs(),
            reported_voiced_ratio: voiced_ratio(&r),
        });
    }
    Ok(out)
}

/// E-06: inputs with no voice that must be rejected or flagged unusable:
/// digital silence, white and pink noise, and a 150 ms burst (too short).
pub fn rejection(ids: &dyn IdGenerator) -> Result<Vec<AnalysisRow>, CeError> {
    let n = (CLIP_SECS * RATE as f32) as usize;
    let short = voice(&SynthVoice::default(), RATE, 0.15);
    let cases: Vec<(&str, Vec<f32>)> = vec![
        ("digital silence", vec![0.0; n]),
        ("white noise 0.1", asynth::noise(5, n, 0.1)),
        ("pink noise 0.1", asynth::pink(6, n, 0.1)),
        ("150 ms voice burst", short),
    ];
    let mut out = Vec::new();
    for (label, s) in cases {
        out.push(row(label.to_string(), RATE, 0.0, &analyze(&s, RATE, ids)?));
    }
    Ok(out)
}

/// E-07, E-08: representation determinism and validation.
#[derive(Clone, Debug, PartialEq)]
pub struct RepresentationEval {
    /// Identical input analysed 3 times: identical values and fingerprints.
    pub deterministic: bool,
    /// Values are bit-identical across the 3 runs.
    pub values_bit_identical: bool,
    /// Dimensions of `ce.voice.stats`.
    pub dims: usize,
    /// Representation version string.
    pub version: String,
    /// The valid representation validates.
    pub valid_accepted: bool,
    /// Rejections of malformed copies: (case, rejected). `validate` is a
    /// structural check (dims, finiteness, norm, version, schema); a
    /// well-formed altered vector passes it. Tamper detection is out of
    /// scope (D7: FNV fingerprints detect corruption, not tampering).
    pub malformed: Vec<(String, bool)>,
}

/// E-07, E-08.
pub fn representation(ids: &dyn IdGenerator) -> Result<RepresentationEval, CeError> {
    let s = voice(&SynthVoice::default(), RATE, CLIP_SECS);
    let reps: Vec<VoiceRepresentation> = (0..3)
        .map(|_| analyze(&s, RATE, ids).map(|mut r| r.representations.remove(0)))
        .collect::<Result<_, _>>()?;
    let bits = |r: &VoiceRepresentation| r.values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    let values_bit_identical = reps.iter().all(|r| bits(r) == bits(&reps[0]));
    let deterministic = values_bit_identical
        && reps.iter().all(|r| {
            r.meta.extraction_fingerprint == reps[0].meta.extraction_fingerprint
                && r.meta.fingerprint() == reps[0].meta.fingerprint()
                && r.summary().fingerprint == reps[0].summary().fingerprint
        });
    let max = VoiceResourceLimits::default().max_representation_dims;
    let base = reps[0].clone();
    let mut malformed = Vec::new();
    let mut case = |name: &str, f: &dyn Fn(&mut VoiceRepresentation)| {
        let mut r = base.clone();
        f(&mut r);
        malformed.push((name.to_string(), r.validate(max).is_err()));
    };
    case("one value removed (dims mismatch)", &|r| {
        r.values.pop();
    });
    case("declared dims changed", &|r| r.meta.dims += 1);
    case("NaN value", &|r| r.values[0] = f32::NAN);
    case("infinite value", &|r| r.values[0] = f32::INFINITY);
    case("not unit length", &|r| r.values[0] += 0.5);
    case("version emptied", &|r| r.meta.provenance.version.clear());
    case("schema version changed", &|r| r.meta.schema_version += 1);
    Ok(RepresentationEval {
        deterministic,
        values_bit_identical,
        dims: base.values.len(),
        version: base.meta.provenance.version.clone(),
        valid_accepted: base.validate(max).is_ok(),
        malformed,
    })
}

/// E-09, E-12: one cell of the compatibility matrix.
#[derive(Clone, Debug, PartialEq)]
pub struct CompatCell {
    /// Rate of the first representation.
    pub a_rate: u32,
    /// Rate of the second representation.
    pub b_rate: u32,
    /// The comparator's verdict: `compared`, `refused: <reasons>`, or why
    /// there was nothing to compare.
    pub verdict: String,
}

/// E-09: one extraction attempt per rate in [`RATES`].
#[derive(Clone, Debug, PartialEq)]
pub struct Extraction {
    /// Sample rate.
    pub rate: u32,
    /// Extracted, or the recorded failure code.
    pub outcome: Result<(), String>,
}

/// E-09, E-12: extraction per rate, then the cosine comparator's verdict
/// over every pair of extracted representations. Different rates are
/// refused (`sample_rate_mismatch`, 8.5 policy); equal rates are compared.
/// Scope: this matrix varies the sample rate only. The other compatibility
/// dimensions (kind, version, schema, dims, normalization, source format)
/// are covered by `tests/compatibility.rs`.
pub fn compatibility(ids: &dyn IdGenerator) -> Result<(Vec<Extraction>, Vec<CompatCell>), CeError> {
    let max = VoiceResourceLimits::default().max_representation_dims;
    let mut extractions = Vec::new();
    let mut reps: Vec<(u32, VoiceRepresentation)> = Vec::new();
    for rate in RATES {
        let s = voice(&SynthVoice::default(), rate, CLIP_SECS);
        let mut r = analyze(&s, rate, ids)?;
        if r.representations.is_empty() {
            let why = r
                .diagnostics
                .representation_failures
                .first()
                .map_or_else(|| "not extracted".to_string(), |f| f.1.clone());
            extractions.push(Extraction {
                rate,
                outcome: Err(why),
            });
        } else {
            extractions.push(Extraction {
                rate,
                outcome: Ok(()),
            });
            reps.push((rate, r.representations.remove(0)));
        }
    }
    let mut out = Vec::new();
    for (ra, a) in &reps {
        for (rb, b) in &reps {
            let verdict = match CosineComparator.compare(a, b, max)? {
                ComparisonOutcome::Compared { .. } => "compared".to_string(),
                ComparisonOutcome::Refused { compatibility } => {
                    format!("refused: {}", reasons(&compatibility).join(", "))
                }
            };
            out.push(CompatCell {
                a_rate: *ra,
                b_rate: *rb,
                verdict,
            });
        }
    }
    Ok((extractions, out))
}

fn reasons(c: &Compatibility) -> Vec<String> {
    match c {
        Compatibility::Incompatible { reasons } => {
            reasons.iter().map(|r| format!("{r:?}")).collect()
        }
        Compatibility::Compatible => vec!["refused although compatible".into()],
    }
}

/// A synthetic "generator": fixed settings; samples differ by seed (jitter)
/// and by clip segment.
#[derive(Clone, Debug, PartialEq)]
pub struct Generator {
    /// Label.
    pub label: &'static str,
    /// Settings (the seed is replaced per sample).
    pub settings: SynthVoice,
}

/// The generators of the similarity experiment.
pub fn generators() -> Vec<Generator> {
    let base = SynthVoice {
        jitter: 0.01,
        vibrato: 0.01,
        ..Default::default()
    };
    vec![
        Generator {
            label: "G1 f0 120",
            settings: SynthVoice { f0: 120.0, ..base },
        },
        Generator {
            label: "G2 f0 180",
            settings: SynthVoice { f0: 180.0, ..base },
        },
        Generator {
            label: "G3 f0 120 bright",
            settings: SynthVoice {
                f0: 120.0,
                tilt_db_per_octave: -5.0,
                ..base
            },
        },
        Generator {
            label: "G4 f0 240 F1 850 F2 2200",
            settings: SynthVoice {
                f0: 240.0,
                formant1: 850.0,
                formant2: 2_200.0,
                ..base
            },
        },
    ]
}

/// Samples per generator in [`similarity`].
pub const SAMPLES_PER_GENERATOR: u64 = 4;

/// E-11, E-13: similarity score separation on synthetic generators.
#[derive(Clone, Debug, PartialEq)]
pub struct SimilarityEval {
    /// Per generator: (label, min, mean) of within-generator scores.
    pub within: Vec<(&'static str, f64, f64)>,
    /// Per generator pair: (a, b, max, mean) of between-generator scores.
    pub between: Vec<(&'static str, &'static str, f64, f64)>,
    /// Lowest within-generator score.
    pub min_within: f64,
    /// Highest between-generator score.
    pub max_between: f64,
    /// Every score was labelled uncalibrated.
    pub all_uncalibrated: bool,
    /// Number of scores computed.
    pub scores: usize,
}

/// E-11, E-13: [`SAMPLES_PER_GENERATOR`] samples (seeds 1..=n, 3 s at
/// 16 kHz) per generator; every pair compared with the cosine comparator.
pub fn similarity(ids: &dyn IdGenerator) -> Result<SimilarityEval, CeError> {
    let max = VoiceResourceLimits::default().max_representation_dims;
    let gens = generators();
    let mut reps: Vec<Vec<VoiceRepresentation>> = Vec::new();
    for g in &gens {
        let mut v = Vec::new();
        for seed in 1..=SAMPLES_PER_GENERATOR {
            let s = voice(&SynthVoice { seed, ..g.settings }, RATE, CLIP_SECS);
            v.push(analyze(&s, RATE, ids)?.representations.remove(0));
        }
        reps.push(v);
    }
    let mut all_uncalibrated = true;
    let mut scores = 0usize;
    let mut score = |a: &VoiceRepresentation, b: &VoiceRepresentation| -> Result<f64, CeError> {
        match CosineComparator.compare(a, b, max)? {
            ComparisonOutcome::Compared { score, .. } => {
                all_uncalibrated &= !score.calibrated;
                scores += 1;
                Ok(f64::from(score.value))
            }
            ComparisonOutcome::Refused { .. } => Err(CeError::internal(
                "eval.unexpected_refusal",
                "same-rate synthetic representations were refused",
            )),
        }
    };
    let mut within = Vec::new();
    let mut between = Vec::new();
    for (i, g) in gens.iter().enumerate() {
        let mut v = Vec::new();
        for a in 0..reps[i].len() {
            for b in a + 1..reps[i].len() {
                v.push(score(&reps[i][a], &reps[i][b])?);
            }
        }
        within.push((g.label, min(&v), mean(&v)));
        for (j, h) in gens.iter().enumerate().skip(i + 1) {
            let mut w = Vec::new();
            for a in &reps[i] {
                for b in &reps[j] {
                    w.push(score(a, b)?);
                }
            }
            between.push((g.label, h.label, max_of(&w), mean(&w)));
        }
    }
    let min_within = within.iter().map(|w| w.1).fold(f64::INFINITY, f64::min);
    let max_between = between
        .iter()
        .map(|b| b.2)
        .fold(f64::NEG_INFINITY, f64::max);
    Ok(SimilarityEval {
        within,
        between,
        min_within,
        max_between,
        all_uncalibrated,
        scores,
    })
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

fn min(v: &[f64]) -> f64 {
    v.iter().copied().fold(f64::INFINITY, f64::min)
}

fn max_of(v: &[f64]) -> f64 {
    v.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

// ---------------------------------------------------------------------------
// E-14: enrollment lifecycle and policy scenarios.

mod scenario {
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use ce_core::CeError;
    use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
    use ce_core::ids::{AudioStreamId, CorrelationId, IdGenerator, SessionId};
    use ce_core::privacy::ConsentState;
    use ce_core::time::{Clock, MonotonicTime, WallTime};
    use ce_core::voice::{
        AnalysisOptions, AnalysisRequest, DenyReason, EnrollmentRequest, EnrollmentRequirements,
        GrantRequest, InputProvenance, InputSource, ProfileKind, PurposeRef, RepresentationKind,
        RequestContext, SubjectRef, VoiceEvent, VoiceGrant, VoiceScope, VoiceSettings,
    };

    use crate::lifecycle::policy::ConsentSource;
    use crate::{
        AnalysisPipeline, Budget, CosineComparator, DspAnalyzer, LifecycleDeps, LifecycleLimits,
        StatsRepresenter, VoiceLifecycle,
    };

    pub(super) const RATE: u32 = 16_000;

    #[derive(Debug)]
    pub(super) struct ManualClock(pub(super) AtomicU64);
    impl Clock for ManualClock {
        fn wall(&self) -> WallTime {
            WallTime::from_unix_nanos(self.0.load(Ordering::SeqCst))
        }
        fn monotonic(&self) -> MonotonicTime {
            MonotonicTime::from_nanos(self.0.load(Ordering::SeqCst))
        }
    }
    impl ManualClock {
        pub(super) fn advance_ms(&self, ms: u64) {
            self.0.fetch_add(ms * 1_000_000, Ordering::SeqCst);
        }
    }

    /// Session consent that the scenario can withdraw.
    #[derive(Debug)]
    pub(super) struct Consent(pub(super) AtomicBool);
    impl ConsentSource for Consent {
        fn voice_profile_consent(&self, _: SessionId) -> Result<ConsentState, CeError> {
            Ok(if self.0.load(Ordering::SeqCst) {
                ConsentState::Granted {
                    at: WallTime::from_unix_nanos(1),
                }
            } else {
                ConsentState::Revoked {
                    at: WallTime::from_unix_nanos(2),
                }
            })
        }
    }

    pub(super) struct World {
        pub(super) lc: VoiceLifecycle,
        pub(super) clock: Arc<ManualClock>,
        pub(super) consent: Arc<Consent>,
        pub(super) ids: Arc<dyn IdGenerator>,
        pub(super) session: SessionId,
    }

    pub(super) fn world(ids: Arc<dyn IdGenerator>) -> Result<World, CeError> {
        let settings = VoiceSettings::default();
        let clock = Arc::new(ManualClock(AtomicU64::new(1_700_000_000_000_000_000)));
        let consent = Arc::new(Consent(AtomicBool::new(true)));
        let pipeline = AnalysisPipeline::new(
            settings.clone(),
            Box::new(DspAnalyzer),
            vec![Box::new(StatsRepresenter)],
        )?;
        let deps = LifecycleDeps::in_memory(
            &settings,
            clock.clone(),
            ids.clone(),
            consent.clone(),
            Arc::new(CosineComparator),
        );
        let lc = VoiceLifecycle::new(settings, LifecycleLimits::default(), pipeline, deps)?;
        let session = SessionId::generate(&*ids);
        Ok(World {
            lc,
            clock,
            consent,
            ids,
            session,
        })
    }

    impl World {
        pub(super) fn grant(
            &self,
            who: &str,
            scopes: &[VoiceScope],
            ttl_ms: u64,
        ) -> Result<VoiceGrant, CeError> {
            self.lc.issue_grant(&GrantRequest {
                subject: SubjectRef::parse(who)?,
                session: self.session,
                scopes: scopes.iter().copied().collect::<BTreeSet<_>>(),
                purpose: PurposeRef::parse("eval.enrollment")?,
                granted_by: SubjectRef::parse("eval-consent")?,
                ttl_ms,
                max_uses: None,
            })
        }

        pub(super) fn ctx(&self, g: &VoiceGrant) -> RequestContext {
            RequestContext {
                subject: g.subject.clone(),
                session: g.session,
                grant: g.id,
                purpose: g.purpose.clone(),
                correlation: CorrelationId::generate(&*self.ids),
            }
        }

        pub(super) fn enrollment(&self, g: &VoiceGrant) -> EnrollmentRequest {
            EnrollmentRequest {
                subject: g.subject.clone(),
                session: g.session,
                grant: g.id,
                profile_kind: ProfileKind::Session,
                requirements: EnrollmentRequirements {
                    min_total_speech_ms: 1_000,
                    min_samples: 1,
                    representations: vec![RepresentationKind::AcousticStatistics],
                },
            }
        }

        pub(super) fn sample(&self, g: &VoiceGrant, samples: &[f32]) -> AnalysisRequest {
            let per = (RATE / 50) as usize;
            let stream = AudioStreamId::generate(&*self.ids);
            let correlation = CorrelationId::generate(&*self.ids);
            let audio = samples
                .chunks(per)
                .enumerate()
                .map(|(i, c)| AudioBlock {
                    meta: AudioFrameMeta {
                        stream_id: stream,
                        session_id: g.session,
                        correlation_id: correlation,
                        sequence: i as u64,
                        frame_index: (i * per) as u64,
                        frames: c.len() as u32,
                        sample_rate: RATE,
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
            AnalysisRequest {
                subject: g.subject.clone(),
                grant: g.id,
                provenance: InputProvenance {
                    source: InputSource::HostClip,
                    session: g.session,
                },
                audio,
                options: AnalysisOptions {
                    representations: vec![RepresentationKind::AcousticStatistics],
                    ..Default::default()
                },
            }
        }

        /// The denial reason of the last authorization audit record.
        pub(super) fn last_denial(&self) -> Option<DenyReason> {
            self.lc
                .audit_records()
                .ok()?
                .iter()
                .rev()
                .find_map(|r| match &r.event {
                    VoiceEvent::Authorization { denied, .. } => Some(*denied),
                    _ => None,
                })
                .flatten()
        }

        pub(super) fn budget() -> Budget {
            Budget::unbounded()
        }
    }
}

/// One E-14 scenario: the expected outcome is stated from the Phase 8.4
/// contract before the run; `observed` is what the lifecycle did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScenarioRow {
    /// Scenario.
    pub scenario: &'static str,
    /// Expected outcome (from the contract).
    pub expected: String,
    /// Observed outcome.
    pub observed: String,
}

fn outcome<T>(w: &scenario::World, r: Result<T, CeError>, ok: impl FnOnce(T) -> String) -> String {
    match r {
        Ok(v) => ok(v),
        Err(e) => match w.last_denial() {
            Some(d) if e.code() == ce_core::voice::common::codes::NOT_AUTHORIZED => {
                format!("denied: {d:?}")
            }
            _ => format!("error: {}", e.code()),
        },
    }
}

/// E-14: enrollment lifecycle and policy behaviour (no quality claims).
/// Each scenario runs on a fresh in-memory lifecycle with a manual clock.
pub fn enrollment_scenarios(
    ids: std::sync::Arc<dyn IdGenerator>,
) -> Result<Vec<ScenarioRow>, CeError> {
    use ce_core::voice::VoiceScope as S;
    let speech = voice(&SynthVoice::default(), scenario::RATE, 2.0);
    let silence = vec![0.0f32; speech.len()];
    let all = [S::Enroll, S::ReadProfile, S::Delete];
    let mut rows = Vec::new();
    let mut push = |scenario, expected: &str, observed: String| {
        rows.push(ScenarioRow {
            scenario,
            expected: expected.to_string(),
            observed,
        })
    };

    // 1. Full happy path.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &all, 3_600_000)?;
        let c = w.ctx(&g);
        let e = w.lc.begin_enrollment(&c, &w.enrollment(&g))?;
        let s =
            w.lc.add_sample(&c, e.id, &w.sample(&g, &speech), &scenario::World::budget())?;
        let done = w.lc.finish_enrollment(&c, e.id)?;
        let status = match done.profile {
            Some(p) => format!("{:?}", w.lc.profile(&c, p)?.status),
            None => "no profile".into(),
        };
        push(
            "grant {enroll, read_profile, delete}; one 2 s synthetic sample",
            "accepted 1; Completed; profile Active",
            format!(
                "accepted {}; {:?}; profile {status}",
                s.samples_accepted, done.state
            ),
        );
    }
    // 2. Missing scope.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &[S::ReadProfile], 3_600_000)?;
        let r = w.lc.begin_enrollment(&w.ctx(&g), &w.enrollment(&g));
        push(
            "grant without `enroll`",
            "denied: ScopeNotGranted",
            outcome(&w, r, |s| format!("began: {:?}", s.state)),
        );
    }
    // 3. Revoked grant.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &all, 3_600_000)?;
        w.lc.revoke_grant(g.id)?;
        let r = w.lc.begin_enrollment(&w.ctx(&g), &w.enrollment(&g));
        push(
            "grant revoked before enrollment",
            "denied: GrantRevoked",
            outcome(&w, r, |s| format!("began: {:?}", s.state)),
        );
    }
    // 4. Expired grant.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &all, 1_000)?;
        w.clock.advance_ms(1_000);
        let r = w.lc.begin_enrollment(&w.ctx(&g), &w.enrollment(&g));
        push(
            "grant past its TTL",
            "denied: GrantExpired",
            outcome(&w, r, |s| format!("began: {:?}", s.state)),
        );
    }
    // 5. Session consent withdrawn after the grant was issued.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &all, 3_600_000)?;
        w.consent
            .0
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let r = w.lc.begin_enrollment(&w.ctx(&g), &w.enrollment(&g));
        push(
            "session consent withdrawn after the grant",
            "denied: SessionConsentMissing",
            outcome(&w, r, |s| format!("began: {:?}", s.state)),
        );
    }
    // 6. Another subject's grant, presented by subj-a.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-b", &all, 3_600_000)?;
        let mut c = w.ctx(&g);
        c.subject = SubjectRef::parse("subj-a")?;
        let mut req = w.enrollment(&g);
        req.subject = c.subject.clone();
        let r = w.lc.begin_enrollment(&c, &req);
        push(
            "subj-a presents subj-b's grant",
            "denied: SubjectMismatch",
            outcome(&w, r, |s| format!("began: {:?}", s.state)),
        );
    }
    // 6b. Request fields that differ from the caller's context.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-b", &all, 3_600_000)?;
        let mut req = w.enrollment(&g);
        req.subject = SubjectRef::parse("subj-a")?;
        let r = w.lc.begin_enrollment(&w.ctx(&g), &req);
        push(
            "enrollment request names subj-a, caller context is subj-b",
            "error: voice.input_invalid",
            outcome(&w, r, |s| format!("began: {:?}", s.state)),
        );
    }
    // 7. Silence only: the sample is rejected and finishing fails.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &all, 3_600_000)?;
        let c = w.ctx(&g);
        let e = w.lc.begin_enrollment(&c, &w.enrollment(&g))?;
        let s = w.lc.add_sample(
            &c,
            e.id,
            &w.sample(&g, &silence),
            &scenario::World::budget(),
        )?;
        let done = w.lc.finish_enrollment(&c, e.id);
        push(
            "one sample of digital silence, then finish",
            "rejected 1, accepted 0; Failed; no profile",
            format!(
                "rejected {}, accepted {}; {}",
                s.samples_rejected,
                s.samples_accepted,
                outcome(&w, done, |d| format!(
                    "{:?}; {}",
                    d.state,
                    if d.profile.is_some() {
                        "profile"
                    } else {
                        "no profile"
                    }
                ))
            ),
        );
    }
    // 8. Cancellation.
    {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &all, 3_600_000)?;
        let c = w.ctx(&g);
        let e = w.lc.begin_enrollment(&c, &w.enrollment(&g))?;
        let s = w.lc.cancel_enrollment(&c, e.id)?;
        push(
            "cancel while awaiting input",
            "Cancelled",
            format!("{:?}", s.state),
        );
    }
    // 9 and 10. Deletion, and revocation of the anchor grant.
    for revoke in [false, true] {
        let w = scenario::world(ids.clone())?;
        let g = w.grant("subj-a", &all, 3_600_000)?;
        let c = w.ctx(&g);
        let e = w.lc.begin_enrollment(&c, &w.enrollment(&g))?;
        w.lc.add_sample(&c, e.id, &w.sample(&g, &speech), &scenario::World::budget())?;
        let done = w.lc.finish_enrollment(&c, e.id)?;
        let Some(p) = done.profile else {
            push("enrolled profile", "a profile", format!("{:?}", done.state));
            continue;
        };
        let report = if revoke {
            w.lc.revoke_grant(g.id)?.erasure
        } else {
            w.lc.delete_profile(&c, p)?
        };
        let reader = w.grant("subj-a", &[S::ReadProfile], 3_600_000)?;
        let after = w.lc.profile(&w.ctx(&reader), p);
        let observed = format!(
            "erasure {:?}, {} profile(s) erased; then {}",
            report.state,
            report.profiles_erased,
            match after {
                Ok(_) => "still readable".to_string(),
                Err(e) => e.code().to_string(),
            }
        );
        if revoke {
            push(
                "revoke the grant that anchors an enrolled profile",
                "erasure Completed, 1 profile(s) erased; then voice.profile_unavailable",
                observed,
            );
        } else {
            push(
                "delete an enrolled profile (`delete` scope)",
                "erasure Completed, 1 profile(s) erased; then voice.profile_unavailable",
                observed,
            );
        }
    }
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Report: every deterministic table, as Markdown.

macro_rules! w {
    ($out:expr, $($arg:tt)*) => {{
        use std::fmt::Write as _;
        // Writing to a String cannot fail.
        let _ = writeln!($out, $($arg)*);
    }};
}

fn opt(v: Option<f64>, digits: usize) -> String {
    v.map_or("—".into(), |x| format!("{x:.digits$}"))
}

fn analysis_table(out: &mut String, rows: &[AnalysisRow]) {
    w!(
        out,
        "| condition | rate | f0 Hz | measured Hz | error Hz | error % | voiced ratio | SNR est. dB | clipped | verdict | issues | rejected |"
    );
    w!(out, "|---|---|---|---|---|---|---|---|---|---|---|---|");
    for r in rows {
        w!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {:.4} | {:?} | {:?} | {} |",
            r.label,
            r.rate,
            if r.f0 > 0.0 {
                format!("{}", r.f0)
            } else {
                "—".into()
            },
            opt(r.measured_hz, 2),
            opt(r.error_hz, 2),
            opt(r.error_pct, 3),
            opt(r.voiced_ratio, 3),
            r.snr_db.map_or("—".into(), |x| format!("{x:.1}")),
            r.clipped_ratio,
            r.verdict,
            r.issues,
            r.rejected
        );
    }
}

/// Every deterministic evaluation table (all of §15 except cost per second
/// of audio), as Markdown. Pinned by `tests/evaluation.rs` against
/// `tests/data/evaluation.snapshot.md`, and recorded in
/// `docs/phases/phase-8-evaluation.md`.
pub fn report(
    ids: &dyn IdGenerator,
    scenario_ids: std::sync::Arc<dyn IdGenerator>,
) -> Result<String, CeError> {
    let mut out = String::new();
    w!(
        out,
        "# Phase 8.8 voice evaluation tables (synthetic signals only)\n"
    );

    w!(
        out,
        "## E-01 Pitch error over f0 and sample rate (3 s clips)\n"
    );
    analysis_table(&mut out, &pitch_grid(ids)?);

    w!(out, "\n## E-02 Jitter and level (f0 160 Hz, 16 kHz)\n");
    analysis_table(&mut out, &jitter_and_level(ids)?);

    w!(
        out,
        "\n## E-03 White noise at set SNRs (f0 160 Hz, 16 kHz; steady and paused signals)\n"
    );
    analysis_table(&mut out, &noise_sweep(ids)?);

    w!(out, "\n## E-04 Clipping (peak 0.9, f0 160 Hz, 16 kHz)\n");
    analysis_table(&mut out, &clipping(ids)?);

    w!(
        out,
        "\n## E-05 Voiced share against known tone spans (4 s, 500 ms spans)\n"
    );
    w!(
        out,
        "| condition | true tone share | active share | voiced share | abs. error | reported `pitch.voiced_ratio` |"
    );
    w!(out, "|---|---|---|---|---|---|");
    for r in voiced_share(ids)? {
        w!(
            out,
            "| {} | {:.3} | {:.3} | {:.3} | {:.3} | {} |",
            r.label,
            r.true_tone_share,
            r.active_share,
            r.voiced_share,
            r.abs_error,
            opt(r.reported_voiced_ratio, 3)
        );
    }

    w!(out, "\n## E-06 Inputs with no voice\n");
    analysis_table(&mut out, &rejection(ids)?);

    w!(
        out,
        "\n## E-07, E-08 Representation determinism and validation\n"
    );
    let r = representation(ids)?;
    w!(
        out,
        "* `ce.voice.stats` version {}, {} dims; 3 identical analyses: values bit-identical {}, all fingerprints equal {}; valid representation accepted {}.\n",
        r.version,
        r.dims,
        r.values_bit_identical,
        r.deterministic,
        r.valid_accepted
    );
    w!(
        out,
        "| malformed copy | rejected by `validate` (structural) |\n|---|---|"
    );
    for (case, rejected) in &r.malformed {
        w!(out, "| {case} | {rejected} |");
    }

    w!(
        out,
        "\n## E-09, E-12 Compatibility matrix (cosine comparator)\n"
    );
    let (extractions, cells) = compatibility(ids)?;
    w!(
        out,
        "| rate | `acoustic_statistics` extraction |\n|---|---|"
    );
    for x in &extractions {
        w!(
            out,
            "| {} | {} |",
            x.rate,
            match &x.outcome {
                Ok(()) => "extracted".to_string(),
                Err(code) => format!("not extracted: `{code}`"),
            }
        );
    }
    w!(out, "\n| a rate | b rate | verdict |\n|---|---|---|");
    for c in cells {
        w!(out, "| {} | {} | {} |", c.a_rate, c.b_rate, c.verdict);
    }

    w!(
        out,
        "\n## E-11, E-13 Similarity on synthetic generators (not identity)\n"
    );
    let s = similarity(ids)?;
    w!(
        out,
        "{} samples per generator (seeds 1..={}), 3 s at 16 kHz; {} scores, all `calibrated: false`: {}.\n",
        SAMPLES_PER_GENERATOR,
        SAMPLES_PER_GENERATOR,
        s.scores,
        s.all_uncalibrated
    );
    w!(
        out,
        "| generator | within min | within mean |\n|---|---|---|"
    );
    for (g, mn, me) in &s.within {
        w!(out, "| {g} | {mn:.4} | {me:.4} |");
    }
    w!(
        out,
        "\n| generator a | generator b | between max | between mean |\n|---|---|---|---|"
    );
    for (a, b, mx, me) in &s.between {
        w!(out, "| {a} | {b} | {mx:.4} | {me:.4} |");
    }
    w!(
        out,
        "\nLowest within-generator score {:.4}; highest between-generator score {:.4}.",
        s.min_within,
        s.max_between
    );

    w!(out, "\n## E-14 Enrollment lifecycle and policy scenarios\n");
    w!(
        out,
        "| scenario | expected | observed | match |\n|---|---|---|---|"
    );
    for r in enrollment_scenarios(scenario_ids)? {
        w!(
            out,
            "| {} | {} | {} | {} |",
            r.scenario,
            r.expected,
            r.observed,
            r.expected == r.observed
        );
    }

    Ok(out)
}
