//! Phase 8.3 contract tests: extraction fingerprint in representation
//! metadata, tightened compatibility, and characterization comparison and
//! update contracts. Pure contracts: no adapter.

use ce_core::ids::RepresentationId;
use ce_core::privacy::DataClass;
use ce_core::voice::characteristic::builtin;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use uuid::Uuid;

fn prov(adapter: &str, kind: ImplementationKind) -> VoiceProvenance {
    VoiceProvenance {
        adapter: adapter.into(),
        version: "1.0.0".into(),
        implementation: kind,
        locality: VoiceLocality::InProcess,
        config_fingerprint: "ffffffffffffffff".into(),
    }
}

fn rep(fp: &str) -> VoiceRepresentation {
    let v = 0.5f32;
    VoiceRepresentation {
        id: RepresentationId::from_uuid(Uuid::from_u128(1)),
        meta: RepresentationMeta {
            schema_version: VOICE_SCHEMA_VERSION,
            kind: RepresentationKind::AcousticStatistics,
            dims: 4,
            normalization: Normalization::L2,
            provenance: prov("ce.voice.stats", ImplementationKind::Dsp),
            source_speech_ms: 4_000,
            quality: None,
            data_class: DataClass::Biometric,
            extraction_fingerprint: fp.into(),
            source: Some(SourceFormat {
                sample_rate_hz: 16_000,
                layout: ce_core::audio::ChannelLayout::Mono,
            }),
        },
        values: vec![v; 4],
    }
}

#[test]
fn extraction_fingerprints_are_required_and_well_formed() {
    rep("0123456789abcdef").validate(1_024).unwrap();
    for bad in [
        "",
        "0123",
        "0123456789ABCDEF",
        "0123456789abcdeg",
        "0123456789abcdef0",
    ] {
        assert_eq!(
            rep(bad).validate(1_024).unwrap_err().code(),
            codes::REPRESENTATION_INVALID,
            "{bad:?}"
        );
        assert!(!extraction_fingerprint_ok(bad));
    }
    // Data written before 8.3 (no field) deserializes but cannot be used.
    let mut v = serde_json::to_value(rep("0123456789abcdef")).unwrap();
    v["meta"]
        .as_object_mut()
        .unwrap()
        .remove("extraction_fingerprint");
    let old: VoiceRepresentation = serde_json::from_value(v).unwrap();
    assert_eq!(old.meta.extraction_fingerprint, "");
    assert_eq!(
        old.validate(1_024).unwrap_err().code(),
        codes::REPRESENTATION_INVALID
    );
    // The fingerprint is part of the representation's own integrity hash.
    assert_ne!(
        rep("0123456789abcdef").fingerprint(),
        rep("fedcba9876543210").fingerprint()
    );
}

#[test]
fn compatibility_checks_extraction_config_and_implementation_kind_but_not_runtime_config() {
    let a = rep("0123456789abcdef");
    assert_eq!(compatibility(&a.meta, &a.meta), Compatibility::Compatible);
    let reasons = |b: &RepresentationMeta| match compatibility(&a.meta, b) {
        Compatibility::Incompatible { reasons } => reasons,
        Compatibility::Compatible => vec![],
    };
    let b = rep("fedcba9876543210");
    assert_eq!(
        reasons(&b.meta),
        vec![IncompatibilityReason::ExtractionConfigMismatch]
    );
    let mut s = a.meta.clone();
    s.provenance.implementation = ImplementationKind::Scripted;
    assert_eq!(
        reasons(&s),
        vec![IncompatibilityReason::ImplementationKindMismatch]
    );
    // The general runtime configuration fingerprint does not matter.
    let mut r = a.meta.clone();
    r.provenance.config_fingerprint = "0000000000000000".into();
    assert_eq!(compatibility(&a.meta, &r), Compatibility::Compatible);
    // Malformed fingerprints never match, even each other.
    let e = rep("").meta;
    assert_eq!(
        compatibility(&e, &e),
        Compatibility::Incompatible {
            reasons: vec![IncompatibilityReason::ExtractionConfigMismatch]
        }
    );
}

fn ch(id: &str, value: CharacteristicValue) -> Characteristic {
    Characteristic {
        id: CharacteristicId::parse(id).unwrap(),
        value,
        conditions: MeasurementConditions {
            speech_ms: 2_000,
            sample_rate: 16_000,
            snr_db: None,
        },
    }
}

fn set(adapter: &str, version: &str, kind: ImplementationKind) -> VoiceCharacterization {
    let mut p = prov(adapter, kind);
    p.version = version.into();
    VoiceCharacterization {
        schema_version: VOICE_SCHEMA_VERSION,
        characteristics: vec![ch(
            builtin::PITCH_MEDIAN_HZ,
            CharacteristicValue::Measured {
                value: 120.0,
                unit: CharacteristicUnit::Hz,
            },
        )],
        labels: vec![],
        provenance: p,
    }
}

#[test]
fn characterization_compatibility_requires_same_analyzer_version_and_kind() {
    let a = set("ce.voice.dsp", "1.0.0", ImplementationKind::Dsp);
    assert_eq!(
        characterization_compatibility(&a, &a),
        CharacterizationCompatibility::Compatible
    );
    let r = |b: &VoiceCharacterization| characterization_compatibility(&a, b);
    assert_eq!(
        r(&set("ce.voice.dsp", "1.1.0", ImplementationKind::Dsp)),
        CharacterizationCompatibility::Incompatible {
            reasons: vec![CharacterizationIncompatibility::AnalyzerVersionMismatch]
        }
    );
    assert_eq!(
        r(&set(
            "ce.voice.scripted",
            "1.0.0",
            ImplementationKind::Scripted
        )),
        CharacterizationCompatibility::Incompatible {
            reasons: vec![
                CharacterizationIncompatibility::AnalyzerMismatch,
                CharacterizationIncompatibility::ImplementationKindMismatch
            ]
        }
    );
    let mut v = a.clone();
    v.schema_version = 2;
    assert!(
        matches!(r(&v), CharacterizationCompatibility::Incompatible { reasons } if reasons == vec![CharacterizationIncompatibility::SchemaMismatch])
    );
}

fn entry(id: &str, d: CharacteristicDifference) -> CharacteristicComparison {
    CharacteristicComparison {
        id: CharacteristicId::parse(id).unwrap(),
        difference: d,
    }
}

#[test]
fn characterization_comparisons_are_descriptive_bounded_and_scoreless() {
    let ok = CharacterizationComparison {
        compatibility: CharacterizationCompatibility::Compatible,
        entries: vec![
            entry(
                builtin::ENERGY_MEAN_DBFS,
                CharacteristicDifference::Values {
                    a: -20.0,
                    b: -14.0,
                    unit: CharacteristicUnit::Dbfs,
                    delta: 6.0,
                },
            ),
            entry(
                builtin::PITCH_MEDIAN_HZ,
                CharacteristicDifference::NotComparable {
                    a_numeric: true,
                    b_numeric: false,
                },
            ),
        ],
        limitations: CHARACTERIZATION_LIMITATIONS.to_vec(),
    };
    ok.validate().unwrap();
    let json = serde_json::to_string(&ok).unwrap();
    for word in ["score", "similar", "match", "verified", "confidence"] {
        assert!(!json.contains(word), "{word} in {json}");
    }
    assert!(json.contains("not_identity") && json.contains("descriptive_only"));
    let back: CharacterizationComparison = serde_json::from_str(&json).unwrap();
    assert_eq!(back, ok);

    let mut no_lim = ok.clone();
    no_lim.limitations.pop();
    assert!(no_lim.validate().is_err(), "limitations are mandatory");
    let mut incompat = ok.clone();
    incompat.compatibility = CharacterizationCompatibility::Incompatible {
        reasons: vec![CharacterizationIncompatibility::AnalyzerMismatch],
    };
    assert!(
        incompat.validate().is_err(),
        "incompatible comparisons have no entries"
    );
    incompat.entries.clear();
    incompat.validate().unwrap();
    let mut unsorted = ok.clone();
    unsorted.entries.reverse();
    assert!(unsorted.validate().is_err());
    let mut wrong = ok.clone();
    wrong.entries[0].difference = CharacteristicDifference::Values {
        a: -20.0,
        b: -14.0,
        unit: CharacteristicUnit::Dbfs,
        delta: 5.0,
    };
    assert!(wrong.validate().is_err(), "delta must equal b - a");
    let mut nan = ok;
    nan.entries[0].difference = CharacteristicDifference::Values {
        a: f64::NAN,
        b: 1.0,
        unit: CharacteristicUnit::Dbfs,
        delta: f64::NAN,
    };
    assert!(nan.validate().is_err());
    assert_eq!(
        codes::CHARACTERIZATION_INCOMPATIBLE,
        "voice.incompatible_characterizations"
    );
}
