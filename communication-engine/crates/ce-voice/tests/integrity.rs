//! Phase 8.3 tests of the real `ce-voice` code:
//! * the extraction fingerprint;
//! * representation compatibility end to end;
//! * pipeline acceptance of representations;
//! * scripted representer and comparator (test doubles, labelled scripted);
//! * characterization comparison and update.
//!
//! Audio is synthetic (`ce_voice::synth`; not speech).

use ce_core::audio::AudioBlock;
use ce_core::ids::*;
use ce_core::time::MonotonicTime;
use ce_core::voice::characteristic::builtin;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use ce_voice::analyzer::{AnalysisInputs, VoiceAnalyzer};
use ce_voice::characterization::{compare, update};
use ce_voice::representation::{Representer, STATS_REPRESENTER_ID, StatsExtractionConfig};
use ce_voice::scripted::{
    ScriptedAnalyzer, ScriptedBehavior, ScriptedComparator, ScriptedComparison,
    ScriptedRepresentation, ScriptedRepresenter, scripted_extraction_fingerprint,
};
use ce_voice::synth::{SynthVoice, voice};
use ce_voice::*;
use uuid::Uuid;

/// Source format of the scripted fixtures (Phase 8.5 required field).
const MONO_16K: SourceFormat = SourceFormat {
    sample_rate_hz: 16_000,
    layout: ce_core::audio::ChannelLayout::Mono,
};

#[derive(Debug, Default)]
struct Seq(std::sync::atomic::AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> Uuid {
        Uuid::from_u128(u128::from(
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
        ))
    }
}

fn request(samples: &[f32], rate: u32, kinds: Vec<RepresentationKind>) -> AnalysisRequest {
    let audio: Vec<AudioBlock> = vec![ce_audio_intel::synth::block(
        0,
        0,
        rate,
        1,
        samples.to_vec(),
    )];
    AnalysisRequest {
        subject: SubjectRef::parse("synthetic-1").unwrap(),
        grant: VoiceGrantId::from_uuid(Uuid::from_u128(9)),
        provenance: InputProvenance {
            source: InputSource::Synthetic,
            session: SessionId::from_uuid(Uuid::from_u128(2)),
        },
        audio,
        options: AnalysisOptions {
            representations: kinds,
            ..Default::default()
        },
    }
}

fn analyze_with(
    settings: VoiceSettings,
    analyzer: Box<dyn VoiceAnalyzer>,
    reps: Vec<Box<dyn Representer>>,
    s: &[f32],
    rate: u32,
) -> AnalysisReport {
    let kinds = if reps.is_empty() {
        vec![]
    } else {
        vec![RepresentationKind::AcousticStatistics]
    };
    AnalysisPipeline::new(settings, analyzer, reps)
        .unwrap()
        .run(
            &request(s, rate, kinds),
            &Seq::default(),
            MonotonicTime::from_nanos(1),
            &Budget::unbounded(),
        )
        .unwrap()
}

fn real(s: &[f32]) -> AnalysisReport {
    analyze_with(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(StatsRepresenter)],
        s,
        16_000,
    )
}

fn synth(v: &SynthVoice) -> Vec<f32> {
    voice(v, 16_000, 3.0)
}

const MAX: u32 = 1_024;

// ---------------------------------------------------------------- extraction fingerprint

#[test]
fn the_extraction_fingerprint_is_deterministic_versioned_and_pinned() {
    let c = StatsExtractionConfig::CURRENT;
    assert!(c.canonical().starts_with("ce.voice.stats.extraction.v1|"));
    assert_eq!(c.fingerprint(), c.fingerprint());
    assert!(extraction_fingerprint_ok(&c.fingerprint()));
    // Pinned: changing any included parameter or the canonical form must be
    // deliberate (update the documentation with it).
    assert_eq!(c.fingerprint(), "7e44a3beca5067a1");
}

#[test]
fn every_included_parameter_changes_the_fingerprint() {
    let base = StatsExtractionConfig::CURRENT;
    type M = Box<dyn Fn(&mut StatsExtractionConfig)>;
    let muts: Vec<M> = vec![
        Box::new(|c| c.hop_ms = 20),
        Box::new(|c| c.frame_min_ms = 40),
        Box::new(|c| c.f0_range_hz.0 = 60.0),
        Box::new(|c| c.f0_range_hz.1 = 600.0),
        Box::new(|c| c.yin_threshold = 0.1),
        Box::new(|c| c.voiced_max_cmndf = 0.3),
        Box::new(|c| c.active_min_dbfs = -50.0),
        Box::new(|c| c.active_floor_margin_db = 12.0),
        Box::new(|c| c.active_below_max_db = 25.0),
        Box::new(|c| c.min_dynamic_range_db = 8.0),
        Box::new(|c| c.floor_percentile = 0.2),
        Box::new(|c| c.centroid_range_hz.1 = 6_000.0),
        Box::new(|c| c.tilt_range_hz.0 = 200.0),
        Box::new(|c| c.hnr_r_clamp.1 = 0.99),
        Box::new(|c| c.bands = 20),
        Box::new(|c| c.band_range_hz.1 = 7_000.0),
        Box::new(|c| c.band_scale_db = 20.0),
        Box::new(|c| c.f0_ref_hz = 110.0),
        Box::new(|c| c.f0_percentiles[0] = 0.05),
        Box::new(|c| c.energy_scale_db = 30.0),
        Box::new(|c| c.centroid_scale_hz = 5_000.0),
        Box::new(|c| c.tilt_scale = 12.0),
        Box::new(|c| c.hnr_scale_db = 25.0),
    ];
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(base.fingerprint());
    for (i, m) in muts.iter().enumerate() {
        let mut c = base;
        m(&mut c);
        assert!(
            seen.insert(c.fingerprint()),
            "mutation {i} did not produce a distinct fingerprint"
        );
    }
}

#[test]
fn unrelated_settings_never_make_representations_incompatible() {
    let s = synth(&SynthVoice::default());
    let a = real(&s).representations.remove(0);
    let mut other = VoiceSettings::default();
    other.resources.job_queue = 3;
    other.resources.max_concurrent_jobs = 7;
    other.resources.job_deadline_ms = 9_000;
    other.resources.stall_timeout_ms = 20_000;
    other.resources.result_ttl_ms = 5_000;
    other.resources.max_profiles = 5;
    other.resources.max_grants = 9;
    other.resources.max_representation_dims = 64;
    other.policy.allow_local_service = true;
    other.input.min_speech_ms = 500;
    assert_ne!(
        other.fingerprint(),
        VoiceSettings::default().fingerprint(),
        "runtime config differs"
    );
    let b = analyze_with(
        other,
        Box::new(DspAnalyzer),
        vec![Box::new(StatsRepresenter)],
        &s,
        16_000,
    )
    .representations
    .remove(0);
    assert_ne!(
        a.meta.provenance.config_fingerprint,
        b.meta.provenance.config_fingerprint
    );
    assert_eq!(a.meta.extraction_fingerprint, b.meta.extraction_fingerprint);
    assert_eq!(compatibility(&a.meta, &b.meta), Compatibility::Compatible);
    assert_eq!(a.values, b.values, "same extraction, same values");
    assert!(matches!(
        CosineComparator.compare(&a, &b, MAX).unwrap(),
        ComparisonOutcome::Compared { .. }
    ));
}

// ---------------------------------------------------------------- compatibility end to end

#[test]
fn incompatible_representations_are_refused_never_coerced() {
    let a = real(&synth(&SynthVoice::default()))
        .representations
        .remove(0);
    assert_eq!(
        a.meta.extraction_fingerprint,
        StatsExtractionConfig::CURRENT.fingerprint()
    );
    let refused = |b: &VoiceRepresentation| match CosineComparator.compare(&a, b, MAX).unwrap() {
        ComparisonOutcome::Refused {
            compatibility: Compatibility::Incompatible { reasons },
        } => reasons,
        o => panic!("expected a refusal, got {o:?}"),
    };
    let mut fp = a.clone();
    fp.meta.extraction_fingerprint = "0000000000000000".into();
    assert_eq!(
        refused(&fp),
        vec![IncompatibilityReason::ExtractionConfigMismatch]
    );
    let mut ver = a.clone();
    ver.meta.provenance.version = "1.0.1".into();
    assert_eq!(refused(&ver), vec![IncompatibilityReason::VersionMismatch]);
    let mut kind = a.clone();
    kind.meta.kind = RepresentationKind::Style;
    assert_eq!(refused(&kind), vec![IncompatibilityReason::KindMismatch]);
    let mut imp = a.clone();
    imp.meta.provenance.implementation = ImplementationKind::Scripted;
    assert_eq!(
        refused(&imp),
        vec![IncompatibilityReason::ImplementationKindMismatch]
    );
    let mut norm = a.clone();
    norm.meta.normalization = Normalization::None;
    assert_eq!(
        refused(&norm),
        vec![IncompatibilityReason::NormalizationMismatch]
    );
    let mut dims = a.clone();
    dims.values.push(0.0);
    dims.meta.dims += 1;
    let n: f64 = dims
        .values
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    dims.values
        .iter_mut()
        .for_each(|v| *v = (f64::from(*v) / n) as f32);
    assert_eq!(
        refused(&dims),
        vec![IncompatibilityReason::DimensionMismatch]
    );
    // A scripted representation with the very same values is still refused:
    // scripted and real are never interchangeable.
    let scripted = ScriptedRepresenter::representation(
        RepresentationId::from_uuid(Uuid::from_u128(5)),
        &a.values,
        3_000,
        a.meta.source.unwrap(),
    );
    let reasons = refused(&scripted);
    assert!(reasons.contains(&IncompatibilityReason::ImplementationKindMismatch));
    assert!(reasons.contains(&IncompatibilityReason::ExtractionConfigMismatch));
    // Missing fingerprint: invalid, an error rather than a score.
    let mut missing = a.clone();
    missing.meta.extraction_fingerprint.clear();
    assert_eq!(
        CosineComparator
            .compare(&a, &missing, MAX)
            .unwrap_err()
            .code(),
        codes::REPRESENTATION_INVALID
    );
}

// ---------------------------------------------------------------- pipeline acceptance

fn with_rep(b: ScriptedRepresentation) -> AnalysisReport {
    analyze_with(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(ScriptedRepresenter::new(b))],
        &synth(&SynthVoice::default()),
        16_000,
    )
}

#[test]
fn the_pipeline_accepts_only_representations_consistent_with_their_declaration() {
    let ok = with_rep(ScriptedRepresentation::Values(vec![3.0, 4.0]));
    assert_eq!(ok.representations.len(), 1);
    let r = &ok.representations[0];
    assert_eq!(
        r.meta.provenance.implementation,
        ImplementationKind::Scripted,
        "labelled scripted"
    );
    assert_eq!(
        r.meta.extraction_fingerprint,
        scripted_extraction_fingerprint()
    );
    assert_eq!(r.values, vec![0.6, 0.8]);
    let fail = with_rep(ScriptedRepresentation::Fail);
    assert_eq!(
        fail.diagnostics.representation_failures,
        vec![(
            RepresentationKind::AcousticStatistics,
            "voice.scripted_failure".to_string()
        )]
    );
    for b in [
        ScriptedRepresentation::NonFinite,
        ScriptedRepresentation::WrongDims,
        ScriptedRepresentation::WrongFingerprint,
        ScriptedRepresentation::ImpersonateReal,
    ] {
        let r = with_rep(b.clone());
        assert!(r.representations.is_empty(), "{b:?} must be rejected");
        assert_eq!(
            r.diagnostics.representation_failures,
            vec![(
                RepresentationKind::AcousticStatistics,
                codes::REPRESENTATION_INVALID.to_string()
            )],
            "{b:?}"
        );
        assert_eq!(
            r.analysis.status,
            AnalysisStatus::Complete,
            "the analysis itself is unaffected"
        );
    }
}

struct BadFingerprint;
impl Representer for BadFingerprint {
    fn capabilities(&self) -> VoiceCapabilities {
        ScriptedRepresenter::describe()
    }
    fn extraction_fingerprint(&self) -> String {
        "not-hex".into()
    }
    fn extract(
        &mut self,
        _: &AnalysisInputs<'_>,
        _: RepresentationId,
    ) -> Result<VoiceRepresentation, ce_core::CeError> {
        unreachable!("never built")
    }
}

#[test]
fn a_representer_must_declare_a_well_formed_fingerprint() {
    let e = AnalysisPipeline::new(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(BadFingerprint)],
    )
    .unwrap_err();
    assert_eq!(e.code(), codes::REPRESENTATION_INVALID);
}

struct CancelsOnExtract(CancelToken);
impl Representer for CancelsOnExtract {
    fn capabilities(&self) -> VoiceCapabilities {
        ScriptedRepresenter::describe()
    }
    fn extraction_fingerprint(&self) -> String {
        scripted_extraction_fingerprint()
    }
    fn extract(
        &mut self,
        i: &AnalysisInputs<'_>,
        id: RepresentationId,
    ) -> Result<VoiceRepresentation, ce_core::CeError> {
        self.0.cancel();
        Ok(ScriptedRepresenter::representation(
            id,
            &[1.0, 1.0],
            i.quality.speech_ms,
            SourceFormat::of_clip(&i.clip.format),
        ))
    }
}

#[test]
fn cancellation_between_representations_stops_further_extraction() {
    let budget = Budget::unbounded();
    let mut p = AnalysisPipeline::new(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(CancelsOnExtract(budget.cancel.clone()))],
    )
    .unwrap();
    let req = request(
        &synth(&SynthVoice::default()),
        16_000,
        vec![
            RepresentationKind::AcousticStatistics,
            RepresentationKind::AcousticStatistics,
        ],
    );
    let r = p
        .run(&req, &Seq::default(), MonotonicTime::from_nanos(1), &budget)
        .unwrap();
    assert_eq!(
        r.representations.len(),
        1,
        "the first completed, the second was not started"
    );
    assert_eq!(
        r.diagnostics.representation_failures,
        vec![(
            RepresentationKind::AcousticStatistics,
            "voice.interrupted".to_string()
        )]
    );
}

// ---------------------------------------------------------------- scripted comparator

#[test]
fn the_scripted_comparator_is_labelled_and_still_bound_by_the_contract() {
    for caps in [
        ScriptedRepresenter::describe(),
        ScriptedComparator::describe(),
    ] {
        caps.validate().unwrap();
        assert_eq!(caps.implementation, ImplementationKind::Scripted);
    }
    let a = ScriptedRepresenter::representation(
        RepresentationId::from_uuid(Uuid::from_u128(1)),
        &[1.0, 2.0],
        4_000,
        MONO_16K,
    );
    let b = ScriptedRepresenter::representation(
        RepresentationId::from_uuid(Uuid::from_u128(2)),
        &[2.0, 1.0],
        4_000,
        MONO_16K,
    );
    let c = ScriptedComparator {
        behavior: ScriptedComparison::Score(0.25),
    };
    match c.compare(&a, &b, MAX).unwrap() {
        ComparisonOutcome::Compared {
            score,
            method,
            provenance,
            ..
        } => {
            assert_eq!(score.value, 0.25, "the scripted value, not a computed one");
            assert_eq!(method, "scripted");
            assert_eq!(provenance.implementation, ImplementationKind::Scripted);
        }
        o => panic!("{o:?}"),
    }
    assert_eq!(
        ScriptedComparator {
            behavior: ScriptedComparison::ClaimCalibrated
        }
        .compare(&a, &b, MAX)
        .unwrap_err()
        .code(),
        codes::INPUT_INVALID
    );
    assert!(
        ScriptedComparator {
            behavior: ScriptedComparison::Fail
        }
        .compare(&a, &b, MAX)
        .is_err()
    );
    assert!(
        ScriptedComparator {
            behavior: ScriptedComparison::Score(2.0)
        }
        .compare(&a, &b, MAX)
        .is_err(),
        "out-of-range scores are invalid"
    );
    let real_rep = real(&synth(&SynthVoice::default()))
        .representations
        .remove(0);
    assert!(
        matches!(
            c.compare(&a, &real_rep, MAX).unwrap(),
            ComparisonOutcome::Refused { .. }
        ),
        "scripted vs real is refused"
    );
}

// ---------------------------------------------------------------- characterization comparison and update

fn characterization(v: &SynthVoice) -> VoiceCharacterization {
    real(&synth(v)).analysis.characterization.unwrap()
}

fn delta(c: &CharacterizationComparison, id: &str) -> f64 {
    match &c
        .entries
        .iter()
        .find(|e| e.id.as_str() == id)
        .unwrap()
        .difference
    {
        CharacteristicDifference::Values { delta, .. } => *delta,
        d => panic!("{id}: {d:?}"),
    }
}

#[test]
fn comparison_reports_per_characteristic_differences_without_any_score() {
    let a = characterization(&SynthVoice::default());
    let same = compare(&a, &a).unwrap();
    assert_eq!(
        same.compatibility,
        CharacterizationCompatibility::Compatible
    );
    assert_eq!(same.entries.len(), builtin::ALL.len());
    for e in &same.entries {
        if let CharacteristicDifference::Values { delta, .. } = e.difference {
            assert_eq!(delta, 0.0, "{}", e.id.as_str());
        }
    }
    let loud = characterization(&SynthVoice {
        amplitude: 0.5,
        ..Default::default()
    });
    let quiet = characterization(&SynthVoice {
        amplitude: 0.05,
        ..Default::default()
    });
    let d = compare(&loud, &quiet).unwrap();
    assert!(
        (delta(&d, builtin::ENERGY_MEAN_DBFS) + 20.0).abs() < 0.5,
        "quiet is ~20 dB lower"
    );
    assert!(delta(&d, builtin::PITCH_MEDIAN_HZ).abs() < 0.5);
    let vib = characterization(&SynthVoice {
        vibrato: 0.05,
        ..Default::default()
    });
    assert!(delta(&compare(&a, &vib).unwrap(), builtin::PITCH_RANGE_ST) > 1.0);
    assert_eq!(compare(&loud, &quiet).unwrap(), d, "deterministic");
    assert_eq!(d.limitations, CHARACTERIZATION_LIMITATIONS.to_vec());
    let json = serde_json::to_string(&d).unwrap();
    assert!(
        !json.contains("score") && !json.contains("\"similar"),
        "no aggregate score"
    );
}

#[test]
fn comparison_refuses_different_analyzers_and_handles_missing_values() {
    let real_set = characterization(&SynthVoice::default());
    let scripted_set = analyze_with(
        VoiceSettings::default(),
        Box::new(ScriptedAnalyzer::new(ScriptedBehavior::Succeed(140.0))),
        vec![],
        &synth(&SynthVoice::default()),
        16_000,
    )
    .analysis
    .characterization
    .unwrap();
    let c = compare(&real_set, &scripted_set).unwrap();
    assert!(c.entries.is_empty());
    assert_eq!(
        c.compatibility,
        CharacterizationCompatibility::Incompatible {
            reasons: vec![
                CharacterizationIncompatibility::AnalyzerMismatch,
                CharacterizationIncompatibility::ImplementationKindMismatch
            ]
        }
    );
    let mut newer_version = real_set.clone();
    newer_version.provenance.version = "1.1.0".into();
    assert!(
        compare(&real_set, &newer_version)
            .unwrap()
            .entries
            .is_empty()
    );

    // Missing and unavailable values on one side.
    let mut a = real_set.clone();
    let mut b = real_set.clone();
    b.characteristics
        .retain(|c| c.id.as_str() != builtin::HNR_DB);
    let idx = a
        .characteristics
        .iter()
        .position(|c| c.id.as_str() == builtin::PITCH_MEDIAN_HZ)
        .unwrap();
    a.characteristics[idx].value = CharacteristicValue::Unavailable {
        reason: UnavailableReason::InsufficientSpeech,
    };
    let c = compare(&a, &b).unwrap();
    let find = |id: &str| {
        c.entries
            .iter()
            .find(|e| e.id.as_str() == id)
            .unwrap()
            .difference
            .clone()
    };
    assert_eq!(find(builtin::HNR_DB), CharacteristicDifference::OnlyInA);
    assert_eq!(
        find(builtin::PITCH_MEDIAN_HZ),
        CharacteristicDifference::NotComparable {
            a_numeric: false,
            b_numeric: true
        }
    );
    let c = compare(&b, &a).unwrap();
    assert_eq!(
        c.entries
            .iter()
            .find(|e| e.id.as_str() == builtin::HNR_DB)
            .unwrap()
            .difference,
        CharacteristicDifference::OnlyInB
    );
    // Unit mismatch (constructed).
    let mut u = real_set.clone();
    let i = u
        .characteristics
        .iter()
        .position(|c| c.id.as_str() == builtin::PITCH_MEDIAN_HZ)
        .unwrap();
    u.characteristics[i].value = CharacteristicValue::Measured {
        value: 1.0,
        unit: CharacteristicUnit::Semitones,
    };
    let c = compare(&real_set, &u).unwrap();
    assert_eq!(
        c.entries
            .iter()
            .find(|e| e.id.as_str() == builtin::PITCH_MEDIAN_HZ)
            .unwrap()
            .difference,
        CharacteristicDifference::UnitMismatch
    );
    // Invalid input is an error.
    let mut bad = real_set;
    bad.characteristics.push(bad.characteristics[0].clone());
    assert!(compare(&bad, &u).is_err());
}

#[test]
fn update_merges_per_characteristic_without_inventing_or_averaging() {
    let older = characterization(&SynthVoice::default());
    let mut newer = characterization(&SynthVoice {
        f0: 200.0,
        ..Default::default()
    });
    // Newer: HNR unavailable (older value must be kept), energy range removed
    // (older retained), a new vendor characteristic added.
    let hnr = newer
        .characteristics
        .iter()
        .position(|c| c.id.as_str() == builtin::HNR_DB)
        .unwrap();
    newer.characteristics[hnr].value = CharacteristicValue::Unavailable {
        reason: UnavailableReason::Clipped,
    };
    newer
        .characteristics
        .retain(|c| c.id.as_str() != builtin::ENERGY_RANGE_DB);
    let extra = Characteristic {
        id: CharacteristicId::parse("x.test.extra_measure").unwrap(),
        value: CharacteristicValue::Measured {
            value: 1.0,
            unit: CharacteristicUnit::Ratio,
        },
        conditions: newer.characteristics[0].conditions,
    };
    newer.characteristics.push(extra);
    let u = update(&older, &newer).unwrap();
    u.characterization.validate().unwrap();
    let outcome = |id: &str| u.outcomes.iter().find(|(i, _)| i.as_str() == id).unwrap().1;
    assert_eq!(outcome(builtin::PITCH_MEDIAN_HZ), UpdateOutcome::Replaced);
    assert_eq!(outcome(builtin::HNR_DB), UpdateOutcome::KeptOlder);
    assert_eq!(outcome(builtin::ENERGY_RANGE_DB), UpdateOutcome::Retained);
    assert_eq!(outcome("x.test.extra_measure"), UpdateOutcome::Added);
    let get = |c: &VoiceCharacterization, id: &str| c.get(id).unwrap().value.clone();
    assert_eq!(
        get(&u.characterization, builtin::PITCH_MEDIAN_HZ),
        get(&newer, builtin::PITCH_MEDIAN_HZ),
        "replaced, not averaged"
    );
    assert_eq!(
        get(&u.characterization, builtin::HNR_DB),
        get(&older, builtin::HNR_DB)
    );
    assert_eq!(
        u.characterization.get(builtin::HNR_DB).unwrap().conditions,
        older.get(builtin::HNR_DB).unwrap().conditions,
        "conditions travel with the value"
    );
    let ids: Vec<&str> = u
        .characterization
        .characteristics
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "sorted by id");
    assert_eq!(u.outcomes.len(), ids.len());
    assert_eq!(u.characterization.provenance, newer.provenance);
    // Neither side numeric: the newer status is taken.
    let mut o2 = older.clone();
    let mut n2 = older.clone();
    for c in [&mut o2, &mut n2] {
        let i = c
            .characteristics
            .iter()
            .position(|x| x.id.as_str() == builtin::VOICED_RATIO)
            .unwrap();
        c.characteristics[i].value = CharacteristicValue::Unsupported;
    }
    let u2 = update(&o2, &n2).unwrap();
    assert_eq!(
        u2.outcomes
            .iter()
            .find(|(i, _)| i.as_str() == builtin::VOICED_RATIO)
            .unwrap()
            .1,
        UpdateOutcome::NoValue
    );
    // Deterministic.
    assert_eq!(update(&older, &newer).unwrap(), u);
    // Incompatible inputs fail.
    let mut other = newer.clone();
    other.provenance.version = "2.0.0".into();
    assert_eq!(
        update(&older, &other).unwrap_err().code(),
        codes::CHARACTERIZATION_INCOMPATIBLE
    );
    let mut kind = newer;
    kind.provenance.implementation = ImplementationKind::Scripted;
    assert_eq!(
        update(&older, &kind).unwrap_err().code(),
        codes::CHARACTERIZATION_INCOMPATIBLE
    );
}

#[test]
fn representations_and_characteristics_stay_distinct_concepts() {
    let r = real(&synth(&SynthVoice::default()));
    let rep = &r.representations[0];
    assert_eq!(rep.meta.kind, RepresentationKind::AcousticStatistics);
    assert_ne!(rep.meta.kind, RepresentationKind::IdentityEmbedding);
    assert_eq!(rep.meta.provenance.adapter, STATS_REPRESENTER_ID);
    assert_eq!(rep.meta.data_class, ce_core::privacy::DataClass::Biometric);
    // The analysis result never contains representation values, and the
    // representation summary never contains values either.
    let analysis = serde_json::to_string(&r.analysis).unwrap();
    assert!(!analysis.contains("extraction_fingerprint") && !analysis.contains("values"));
    let summary = serde_json::to_string(&rep.summary()).unwrap();
    assert!(!summary.contains("values"));
}
