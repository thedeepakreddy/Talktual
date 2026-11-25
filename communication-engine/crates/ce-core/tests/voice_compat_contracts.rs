//! Phase 8.5 contract tests: the compatibility descriptor (source format,
//! typed descriptor faults), the tightened pairwise compatibility, extractor
//! recognition and the fail-closed comparison decision. Pure contracts:
//! hand-built metadata, no adapter.

use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
use ce_core::ids::*;
use ce_core::privacy::DataClass;
use ce_core::time::MonotonicTime;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use uuid::Uuid;

const FP: &str = "0123456789abcdef";
const MAX: u32 = 1_024;

fn src(rate: u32, layout: ChannelLayout) -> SourceFormat {
    SourceFormat {
        sample_rate_hz: rate,
        layout,
    }
}

fn meta() -> RepresentationMeta {
    RepresentationMeta {
        schema_version: VOICE_SCHEMA_VERSION,
        kind: RepresentationKind::AcousticStatistics,
        dims: 4,
        normalization: Normalization::L2,
        provenance: VoiceProvenance {
            adapter: "ce.voice.stats".into(),
            version: "1.0.0".into(),
            implementation: ImplementationKind::Dsp,
            locality: VoiceLocality::InProcess,
            config_fingerprint: "ffffffffffffffff".into(),
        },
        source_speech_ms: 4_000,
        quality: None,
        data_class: DataClass::Biometric,
        extraction_fingerprint: FP.into(),
        source: Some(src(16_000, ChannelLayout::Mono)),
    }
}

fn spec() -> ExtractorSpec {
    ExtractorSpec {
        adapter: "ce.voice.stats".into(),
        version: "1.0.0".into(),
        implementation: ImplementationKind::Dsp,
        kind: RepresentationKind::AcousticStatistics,
        normalization: Normalization::L2,
        extraction_fingerprint: FP.into(),
        dims: Some(4),
        min_sample_rate_hz: 16_000,
    }
}

fn reasons(a: &RepresentationMeta, b: &RepresentationMeta) -> Vec<IncompatibilityReason> {
    match compatibility(a, b) {
        Compatibility::Compatible => vec![],
        Compatibility::Incompatible { reasons } => reasons,
    }
}

#[test]
fn a_valid_descriptor_is_accepted_and_every_fault_is_typed() {
    meta().check_descriptor(MAX).unwrap();
    type M = fn(&mut RepresentationMeta);
    let cases: [(M, DescriptorFault, &str); 9] = [
        (
            |m| m.schema_version = 2,
            DescriptorFault::UnsupportedSchemaVersion,
            codes::UNSUPPORTED_VERSION,
        ),
        (
            |m| m.data_class = DataClass::Operational,
            DescriptorFault::NotBiometric,
            codes::REPRESENTATION_INVALID,
        ),
        (
            |m| m.extraction_fingerprint = "ABC".into(),
            DescriptorFault::MalformedExtractionFingerprint,
            codes::REPRESENTATION_INVALID,
        ),
        (
            |m| m.dims = 0,
            DescriptorFault::InvalidDimensions,
            codes::REPRESENTATION_INVALID,
        ),
        (
            |m| m.dims = MAX + 1,
            DescriptorFault::InvalidDimensions,
            codes::REPRESENTATION_INVALID,
        ),
        (
            |m| m.source = None,
            DescriptorFault::MissingSourceFormat,
            codes::REPRESENTATION_INVALID,
        ),
        (
            |m| m.source = Some(src(7_999, ChannelLayout::Mono)),
            DescriptorFault::InvalidSourceFormat,
            codes::REPRESENTATION_INVALID,
        ),
        (
            |m| m.source = Some(src(16_000, ChannelLayout::Discrete(2))),
            DescriptorFault::InvalidSourceFormat,
            codes::REPRESENTATION_INVALID,
        ),
        (
            |m| m.provenance.adapter = "Bad Adapter".into(),
            DescriptorFault::InvalidProvenance,
            codes::INPUT_INVALID,
        ),
    ];
    for (i, (mutate, fault, code)) in cases.into_iter().enumerate() {
        let mut m = meta();
        mutate(&mut m);
        assert_eq!(m.check_descriptor(MAX), Err(fault), "case {i}");
        let e = fault.into_error();
        assert_eq!(e.code(), code, "case {i}");
        assert_eq!(
            fault.as_str(),
            serde_json::to_value(fault).unwrap(),
            "case {i}"
        );
        // The same fault surfaces through full validation, before values.
        let r = VoiceRepresentation {
            id: RepresentationId::from_uuid(Uuid::from_u128(1)),
            meta: m,
            values: vec![f32::NAN; 4],
        };
        assert_eq!(r.validate(MAX).unwrap_err().code(), code, "case {i}");
    }
}

#[test]
fn source_format_bounds_and_layouts_are_exact() {
    for (rate, ok) in [
        (7_999, false),
        (8_000, true),
        (16_000, true),
        (192_000, true),
        (192_001, false),
        (0, false),
    ] {
        assert_eq!(src(rate, ChannelLayout::Mono).is_valid(), ok, "{rate}");
    }
    for (layout, ok) in [
        (ChannelLayout::Mono, true),
        (ChannelLayout::Stereo, true),
        (ChannelLayout::Discrete(0), false),
        (ChannelLayout::Discrete(1), false),
        (ChannelLayout::Discrete(2), false),
        (ChannelLayout::Discrete(3), true),
        (ChannelLayout::Discrete(8), true),
        (ChannelLayout::Discrete(9), false),
    ] {
        assert_eq!(src(16_000, layout).is_valid(), ok, "{layout:?}");
    }
    let f = ClipFormat {
        sample_rate: 22_050,
        channels: 2,
        frames: 10,
        duration_ms: 1,
    };
    assert_eq!(
        SourceFormat::of_clip(&f),
        src(22_050, ChannelLayout::Stereo)
    );
}

#[test]
fn pre_8_5_data_deserializes_without_a_source_and_is_never_usable() {
    let mut v = serde_json::to_value(meta()).unwrap();
    v.as_object_mut().unwrap().remove("source");
    let old: RepresentationMeta = serde_json::from_value(v).unwrap();
    assert_eq!(old.source, None, "never defaulted to an assumed format");
    assert_eq!(
        old.check_descriptor(MAX),
        Err(DescriptorFault::MissingSourceFormat)
    );
    assert_eq!(
        reasons(&old, &old),
        vec![IncompatibilityReason::SourceFormatMissing]
    );
    // A malformed layout fails deserialization outright.
    let mut v = serde_json::to_value(meta()).unwrap();
    v["source"]["layout"] = serde_json::json!({"layout": "surround"});
    assert!(serde_json::from_value::<RepresentationMeta>(v).is_err());
    let m = meta();
    assert_eq!(
        serde_json::from_value::<RepresentationMeta>(serde_json::to_value(&m).unwrap()).unwrap(),
        m
    );
}

#[test]
fn rate_layout_schema_and_source_faults_are_incompatible() {
    let a = meta();
    assert_eq!(compatibility(&a, &a), Compatibility::Compatible);
    let with = |s: SourceFormat| RepresentationMeta {
        source: Some(s),
        ..meta()
    };
    assert_eq!(
        reasons(&a, &with(src(48_000, ChannelLayout::Mono))),
        vec![IncompatibilityReason::SampleRateMismatch]
    );
    assert_eq!(
        reasons(&a, &with(src(16_001, ChannelLayout::Mono))),
        vec![IncompatibilityReason::SampleRateMismatch],
        "no tolerance: rates are exact"
    );
    assert_eq!(
        reasons(&a, &with(src(16_000, ChannelLayout::Stereo))),
        vec![IncompatibilityReason::ChannelLayoutMismatch]
    );
    assert_eq!(
        reasons(&a, &with(src(48_000, ChannelLayout::Discrete(4)))),
        vec![
            IncompatibilityReason::SampleRateMismatch,
            IncompatibilityReason::ChannelLayoutMismatch
        ]
    );
    let invalid = with(src(4_000, ChannelLayout::Mono));
    assert_eq!(
        reasons(&invalid, &invalid),
        vec![IncompatibilityReason::SourceFormatInvalid],
        "invalid formats never match, even each other"
    );
    let missing = RepresentationMeta {
        source: None,
        ..meta()
    };
    assert_eq!(
        reasons(&a, &missing),
        vec![IncompatibilityReason::SourceFormatMissing]
    );
    let future = RepresentationMeta {
        schema_version: 2,
        ..meta()
    };
    assert_eq!(
        reasons(&future, &future),
        vec![IncompatibilityReason::UnknownSchemaVersion],
        "an unknown schema is not compatible with itself"
    );
    assert_eq!(
        reasons(&a, &future),
        vec![
            IncompatibilityReason::SchemaMismatch,
            IncompatibilityReason::UnknownSchemaVersion
        ]
    );
}

#[test]
fn recognition_requires_every_field_of_a_known_extractor() {
    let s = spec();
    assert!(s.recognizes(&meta()));
    type M = fn(&mut RepresentationMeta);
    let misses: [M; 9] = [
        |m| m.provenance.adapter = "x.other".into(),
        |m| m.provenance.version = "9.9.9".into(),
        |m| m.provenance.implementation = ImplementationKind::Scripted,
        |m| m.kind = RepresentationKind::Style,
        |m| m.normalization = Normalization::None,
        |m| m.extraction_fingerprint = "fedcba9876543210".into(),
        |m| m.dims = 5,
        |m| m.source = Some(src(8_000, ChannelLayout::Mono)),
        |m| m.source = None,
    ];
    for (i, f) in misses.into_iter().enumerate() {
        let mut m = meta();
        f(&mut m);
        assert!(!s.recognizes(&m), "case {i}");
    }
    let any_dims = ExtractorSpec {
        dims: None,
        ..spec()
    };
    let mut m = meta();
    m.dims = 9;
    assert!(any_dims.recognizes(&m));
}

#[test]
fn the_decision_is_staged_fail_closed_and_deterministic() {
    let a = meta();
    let known = [spec()];
    assert_eq!(
        decide_comparison(&a, &a, &known, MAX).unwrap(),
        Compatibility::Compatible
    );
    // 1. Invalid or missing descriptors are typed errors, never a verdict.
    let missing = RepresentationMeta {
        source: None,
        ..meta()
    };
    let e = decide_comparison(&a, &missing, &known, MAX).unwrap_err();
    assert_eq!(e.code(), codes::REPRESENTATION_INVALID);
    assert!(format!("{e:?}").contains("missing_source_format"), "{e:?}");
    let e = decide_comparison(
        &RepresentationMeta {
            schema_version: 7,
            ..meta()
        },
        &a,
        &known,
        MAX,
    )
    .unwrap_err();
    assert_eq!(e.code(), codes::UNSUPPORTED_VERSION);
    // 2. Pairwise incompatibility reports every reason.
    let other = RepresentationMeta {
        source: Some(src(48_000, ChannelLayout::Stereo)),
        ..meta()
    };
    assert_eq!(
        decide_comparison(&a, &other, &known, MAX).unwrap(),
        Compatibility::Incompatible {
            reasons: vec![
                IncompatibilityReason::SampleRateMismatch,
                IncompatibilityReason::ChannelLayoutMismatch
            ]
        }
    );
    // 3. Identical but unknown extractors are refused, not guessed.
    let unknown = RepresentationMeta {
        provenance: VoiceProvenance {
            version: "9.9.9".into(),
            ..meta().provenance
        },
        ..meta()
    };
    let refused = Compatibility::Incompatible {
        reasons: vec![IncompatibilityReason::UnrecognizedExtractor],
    };
    assert_eq!(
        decide_comparison(&unknown, &unknown, &known, MAX).unwrap(),
        refused
    );
    assert_eq!(decide_comparison(&a, &a, &[], MAX).unwrap(), refused);
    // A rate the extractor does not support, on both sides.
    let low = RepresentationMeta {
        source: Some(src(8_000, ChannelLayout::Mono)),
        ..meta()
    };
    assert_eq!(decide_comparison(&low, &low, &known, MAX).unwrap(), refused);
    // Deterministic and symmetric.
    for (x, y) in [(&a, &other), (&a, &unknown), (&a, &a)] {
        let first = decide_comparison(x, y, &known, MAX).unwrap();
        for _ in 0..3 {
            assert_eq!(decide_comparison(x, y, &known, MAX).unwrap(), first);
            assert_eq!(decide_comparison(y, x, &known, MAX).unwrap(), first);
        }
    }
}

#[test]
fn every_new_reason_and_fault_round_trips_with_a_stable_name() {
    for (r, name) in [
        (
            IncompatibilityReason::UnknownSchemaVersion,
            "unknown_schema_version",
        ),
        (
            IncompatibilityReason::SourceFormatMissing,
            "source_format_missing",
        ),
        (
            IncompatibilityReason::SourceFormatInvalid,
            "source_format_invalid",
        ),
        (
            IncompatibilityReason::SampleRateMismatch,
            "sample_rate_mismatch",
        ),
        (
            IncompatibilityReason::ChannelLayoutMismatch,
            "channel_layout_mismatch",
        ),
        (
            IncompatibilityReason::UnrecognizedExtractor,
            "unrecognized_extractor",
        ),
    ] {
        assert_eq!(serde_json::to_value(r).unwrap(), name);
        let back: IncompatibilityReason = serde_json::from_value(name.into()).unwrap();
        assert_eq!(back, r);
    }
    // A refusal names fields, never values.
    let refusal = ComparisonOutcome::Refused {
        compatibility: Compatibility::Incompatible {
            reasons: vec![IncompatibilityReason::SampleRateMismatch],
        },
    };
    refusal.validate().unwrap();
    let json = serde_json::to_string(&refusal).unwrap();
    assert!(!json.contains("16000") && !json.contains("48000"), "{json}");
}

fn block(channels: u16, layout: ChannelLayout) -> AudioBlock {
    AudioBlock {
        meta: AudioFrameMeta {
            stream_id: AudioStreamId::from_uuid(Uuid::from_u128(1)),
            session_id: SessionId::from_uuid(Uuid::from_u128(2)),
            correlation_id: CorrelationId::from_uuid(Uuid::from_u128(3)),
            sequence: 0,
            frame_index: 0,
            frames: 160,
            sample_rate: 16_000,
            channels,
            layout,
            sample_format: SampleFormat::F32,
            timestamp: MonotonicTime::from_nanos(0),
            host_time: MonotonicTime::from_nanos(0),
            device_time: None,
            discontinuity: None,
        },
        samples: vec![0.0; 160 * channels as usize],
    }
}

#[test]
fn input_blocks_whose_layout_contradicts_their_channels_are_refused() {
    let req = |b: AudioBlock| AnalysisRequest {
        subject: SubjectRef::parse("subj-1").unwrap(),
        grant: VoiceGrantId::from_uuid(Uuid::from_u128(9)),
        provenance: InputProvenance {
            source: InputSource::HostClip,
            session: SessionId::from_uuid(Uuid::from_u128(2)),
        },
        audio: vec![b],
        options: AnalysisOptions::default(),
    };
    let limits = VoiceInputLimits::default();
    req(block(1, ChannelLayout::Mono))
        .validate(&limits)
        .unwrap();
    req(block(2, ChannelLayout::Stereo))
        .validate(&limits)
        .unwrap();
    for (ch, layout) in [
        (2, ChannelLayout::Mono),
        (1, ChannelLayout::Stereo),
        (2, ChannelLayout::Discrete(2)),
        (1, ChannelLayout::Discrete(1)),
    ] {
        assert_eq!(
            req(block(ch, layout)).validate(&limits).unwrap_err().code(),
            codes::INPUT_INVALID,
            "{ch} {layout:?}"
        );
    }
}
