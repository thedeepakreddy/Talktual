//! Phase 8.1 contract tests for `ce_core::voice`: schema round trips,
//! validation bounds, prohibited inferences, representation compatibility,
//! lifecycle state machines, grants, capability honesty and the privacy
//! class of events. Pure contracts: no adapter, no runtime.

use std::collections::BTreeSet;

use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
use ce_core::ids::*;
use ce_core::intel::ScoreSemantics;
use ce_core::privacy::{ConsentPurpose, DataClass};
use ce_core::time::{MonotonicTime, WallTime};
use ce_core::voice::characteristic::builtin;
use ce_core::voice::common::codes;
use ce_core::voice::*;
use uuid::Uuid;

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn subject(s: &str) -> SubjectRef {
    SubjectRef::parse(s).unwrap()
}

fn provenance(adapter: &str, kind: ImplementationKind) -> VoiceProvenance {
    VoiceProvenance {
        adapter: adapter.into(),
        version: "1.0.0".into(),
        implementation: kind,
        locality: VoiceLocality::InProcess,
        config_fingerprint: "0123456789abcdef".into(),
    }
}

fn block(rate: u32, channels: u16, frames: u32, value: f32) -> AudioBlock {
    AudioBlock {
        meta: AudioFrameMeta {
            stream_id: AudioStreamId::from_uuid(uid(1)),
            session_id: SessionId::from_uuid(uid(2)),
            correlation_id: CorrelationId::from_uuid(uid(3)),
            sequence: 0,
            frame_index: 0,
            frames,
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
        samples: vec![value; frames as usize * channels as usize],
    }
}

fn request(audio: Vec<AudioBlock>) -> AnalysisRequest {
    AnalysisRequest {
        subject: subject("subj-1"),
        grant: VoiceGrantId::from_uuid(uid(9)),
        provenance: InputProvenance {
            source: InputSource::HostClip,
            session: SessionId::from_uuid(uid(2)),
        },
        audio,
        options: AnalysisOptions::default(),
    }
}

fn round_trip<T>(v: &T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let back: T = serde_json::from_str(&serde_json::to_string(v).unwrap()).unwrap();
    assert_eq!(&back, v);
    back
}

// ---------------------------------------------------------------- ids, subjects

#[test]
fn voice_ids_have_distinct_prefixes_and_subjects_reject_personal_identifiers() {
    let p = VoiceProfileId::from_uuid(uid(1)).to_string();
    let g = VoiceGrantId::from_uuid(uid(1)).to_string();
    assert!(p.starts_with("vpr_") && g.starts_with("vgr_"));
    for id in [
        RepresentationId::from_uuid(uid(1)).to_string(),
        VoiceAnalysisId::from_uuid(uid(1)).to_string(),
        EnrollmentId::from_uuid(uid(1)).to_string(),
        VoiceJobId::from_uuid(uid(1)).to_string(),
        VoiceArtifactId::from_uuid(uid(1)).to_string(),
    ] {
        assert_eq!(id.len(), 4 + 32);
    }
    round_trip(&subject("user:42.voice-a"));
    for bad in [
        "",
        "alice@example.com",
        "+15551234567",
        "Jane Doe",
        &"x".repeat(129),
    ] {
        let e = SubjectRef::parse(bad).unwrap_err();
        assert_eq!(e.code(), codes::INPUT_INVALID, "{bad:?}");
    }
    assert!(
        serde_json::from_str::<SubjectRef>(r#""a b""#).is_err(),
        "validated on deserialize"
    );
}

#[test]
fn confidence_is_never_calibrated() {
    Confidence::heuristic(0.5).validate().unwrap();
    assert!(Confidence::heuristic(1.5).validate().is_err());
    assert!(Confidence::heuristic(f32::NAN).validate().is_err());
    let mut c = Confidence::heuristic(0.5);
    c.calibrated = true;
    assert!(c.validate().is_err());
    c.calibrated = false;
    c.semantics = ScoreSemantics::CalibratedProbability;
    assert!(c.validate().is_err());
}

#[test]
fn fingerprint_is_the_declared_non_cryptographic_algorithm() {
    assert_eq!(FINGERPRINT_ALGORITHM, "fnv1a64");
    let a = ce_core::voice::common::fingerprint("abc");
    assert_eq!(a.len(), 16);
    assert_eq!(a, ce_core::voice::common::fingerprint("abc"));
    assert_ne!(a, ce_core::voice::common::fingerprint("abd"));
}

// ---------------------------------------------------------------- characteristics

#[test]
fn characteristic_ids_are_namespaced_and_sensitive_inferences_are_prohibited() {
    for id in builtin::ALL {
        let c = CharacteristicId::parse(id).unwrap();
        assert!(c.is_builtin());
    }
    let custom = CharacteristicId::parse("x.vendor.breathiness_index").unwrap();
    assert!(!custom.is_builtin());
    for bad in [
        "pitch",
        "Pitch.median",
        "a.",
        ".a",
        "pitch.median-hz",
        &format!("a.{}", "b".repeat(64)),
    ] {
        assert_eq!(
            CharacteristicId::parse(bad).unwrap_err().code(),
            codes::INPUT_INVALID,
            "{bad:?}"
        );
    }
    for sensitive in [
        "gender.estimate",
        "speaker.age",
        "age_group.adult",
        "x.vendor.emotion",
        "health.hoarseness_disease",
        "personality.extraversion",
        "ethnicity.guess",
        "identity.match",
    ] {
        assert_eq!(
            CharacteristicId::parse(sensitive).unwrap_err().code(),
            codes::PROHIBITED_CHARACTERISTIC,
            "{sensitive}"
        );
    }
    assert!(
        serde_json::from_str::<CharacteristicId>(r#""gender.male""#).is_err(),
        "checked on deserialize"
    );
    assert_eq!(PROHIBITED_NAMESPACES.len(), 16);
}

fn characteristic(id: &str, value: CharacteristicValue) -> Characteristic {
    Characteristic {
        id: CharacteristicId::parse(id).unwrap(),
        value,
        conditions: MeasurementConditions {
            speech_ms: 2_000,
            sample_rate: 16_000,
            snr_db: Some(25.0),
        },
    }
}

#[test]
fn characteristic_values_distinguish_measured_estimated_unavailable_unsupported() {
    let set = VoiceCharacterization {
        schema_version: VOICE_SCHEMA_VERSION,
        characteristics: vec![
            characteristic(
                builtin::PITCH_MEDIAN_HZ,
                CharacteristicValue::Measured {
                    value: 140.0,
                    unit: CharacteristicUnit::Hz,
                },
            ),
            characteristic(
                builtin::RATE_PROXY_PER_S,
                CharacteristicValue::Estimated {
                    value: 4.1,
                    unit: CharacteristicUnit::PerSecond,
                    confidence: Confidence::heuristic(0.4),
                },
            ),
            characteristic(
                builtin::HNR_DB,
                CharacteristicValue::Unavailable {
                    reason: UnavailableReason::TooNoisy,
                },
            ),
            characteristic(
                builtin::SPECTRAL_ROLLOFF_HZ,
                CharacteristicValue::Unsupported,
            ),
        ],
        labels: vec![],
        provenance: provenance("ce.voice.dsp", ImplementationKind::Dsp),
    };
    set.validate().unwrap();
    let v = serde_json::to_value(&set).unwrap();
    assert_eq!(v["characteristics"][0]["value"]["kind"], "measured");
    assert_eq!(v["characteristics"][1]["value"]["kind"], "estimated");
    assert_eq!(v["characteristics"][2]["value"]["reason"], "too_noisy");
    assert_eq!(v["characteristics"][3]["value"]["kind"], "unsupported");
    round_trip(&set);
    assert!(set.get(builtin::PITCH_MEDIAN_HZ).is_some());

    let mut dup = set.clone();
    dup.characteristics.push(dup.characteristics[0].clone());
    assert!(dup.validate().is_err(), "duplicate ids");
    let mut nan = set.clone();
    nan.characteristics[0].value = CharacteristicValue::Measured {
        value: f64::NAN,
        unit: CharacteristicUnit::Hz,
    };
    assert!(nan.validate().is_err());
    let mut ratio = set.clone();
    ratio.characteristics[0] = characteristic(
        builtin::VOICED_RATIO,
        CharacteristicValue::Measured {
            value: 1.2,
            unit: CharacteristicUnit::Ratio,
        },
    );
    assert!(ratio.validate().is_err(), "ratios in [0, 1]");
    let mut ver = set.clone();
    ver.schema_version = 2;
    assert_eq!(
        ver.validate().unwrap_err().code(),
        codes::UNSUPPORTED_VERSION
    );
    let mut lab = set;
    lab.labels.push(DescriptiveLabel {
        label: CharacteristicId::parse("x.host.warm_timbre").unwrap(),
        source: LabelSource::HostProvided,
        confidence: None,
    });
    lab.validate().unwrap();
}

// ---------------------------------------------------------------- analysis input/output

#[test]
fn analysis_requests_validate_format_bounds_and_samples() {
    let limits = VoiceInputLimits::default();
    let f = request(vec![
        block(16_000, 1, 16_000, 0.1),
        block(16_000, 1, 8_000, -0.1),
    ])
    .validate(&limits)
    .unwrap();
    assert_eq!(
        f,
        ClipFormat {
            sample_rate: 16_000,
            channels: 1,
            frames: 24_000,
            duration_ms: 1_500
        }
    );
    let bad: Vec<Vec<AudioBlock>> = vec![
        vec![],
        vec![block(4_000, 1, 400, 0.0)],
        vec![block(16_000, 3, 160, 0.0)],
        vec![block(16_000, 1, 160, 0.0), block(48_000, 1, 480, 0.0)],
        vec![block(16_000, 1, 160, f32::NAN)],
        vec![block(16_000, 1, 160, 2.0)],
        vec![block(16_000, 1, 0, 0.0)],
        vec![block(16_000, 1, 16_000 * 31, 0.0)],
    ];
    for (i, audio) in bad.into_iter().enumerate() {
        assert_eq!(
            request(audio).validate(&limits).unwrap_err().code(),
            codes::INPUT_INVALID,
            "case {i}"
        );
    }
    let mut mismatched = block(16_000, 1, 160, 0.0);
    mismatched.samples.pop();
    assert!(
        request(vec![mismatched]).validate(&limits).is_err(),
        "sample count must match metadata"
    );
    let mut r = request(vec![block(16_000, 1, 160, 0.0)]);
    r.options.analyzer = Some("Bad Id".into());
    assert!(r.validate(&limits).is_err());
}

fn quality(verdict: QualityVerdict, issues: Vec<QualityIssue>) -> InputQuality {
    InputQuality {
        verdict,
        issues,
        speech_ms: 1_500,
        total_ms: 2_000,
        snr_db: Some(20.0),
        clipped_ratio: 0.0,
    }
}

#[test]
fn analysis_results_keep_status_and_content_consistent() {
    let ok = VoiceAnalysis {
        id: VoiceAnalysisId::from_uuid(uid(5)),
        schema_version: VOICE_SCHEMA_VERSION,
        subject: subject("subj-1"),
        format: ClipFormat {
            sample_rate: 16_000,
            channels: 1,
            frames: 32_000,
            duration_ms: 2_000,
        },
        quality: quality(QualityVerdict::Usable, vec![]),
        status: AnalysisStatus::Complete,
        characterization: Some(VoiceCharacterization {
            schema_version: VOICE_SCHEMA_VERSION,
            characteristics: vec![characteristic(
                builtin::PITCH_MEDIAN_HZ,
                CharacteristicValue::Measured {
                    value: 120.0,
                    unit: CharacteristicUnit::Hz,
                },
            )],
            labels: vec![],
            provenance: provenance("ce.voice.dsp", ImplementationKind::Dsp),
        }),
        completed_at: MonotonicTime::from_nanos(1),
    };
    ok.validate().unwrap();
    round_trip(&ok);

    let mut rejected = ok.clone();
    rejected.status = AnalysisStatus::Rejected {
        reason: RejectionReason::UnusableInput,
    };
    assert!(
        rejected.validate().is_err(),
        "rejection carries no characterization"
    );
    rejected.characterization = None;
    rejected.quality = quality(QualityVerdict::Unusable, vec![QualityIssue::Silence]);
    rejected.validate().unwrap();

    let mut partial = ok.clone();
    partial.status = AnalysisStatus::Partial { missing: vec![] };
    assert!(partial.validate().is_err(), "partial names what is missing");
    partial.status = AnalysisStatus::Partial {
        missing: vec![CharacteristicId::parse(builtin::HNR_DB).unwrap()],
    };
    partial.validate().unwrap();

    for bad in [
        quality(QualityVerdict::Usable, vec![QualityIssue::Noisy]),
        quality(QualityVerdict::Marginal, vec![]),
        quality(
            QualityVerdict::Unusable,
            vec![QualityIssue::Silence, QualityIssue::Silence],
        ),
        InputQuality {
            speech_ms: 3_000,
            ..quality(QualityVerdict::Usable, vec![])
        },
        InputQuality {
            clipped_ratio: 2.0,
            ..quality(QualityVerdict::Usable, vec![])
        },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
}

// ---------------------------------------------------------------- representations

fn representation(
    adapter: &str,
    kind: RepresentationKind,
    values: Vec<f32>,
    norm: Normalization,
) -> VoiceRepresentation {
    VoiceRepresentation {
        id: RepresentationId::from_uuid(uid(7)),
        meta: RepresentationMeta {
            schema_version: VOICE_SCHEMA_VERSION,
            kind,
            dims: values.len() as u32,
            normalization: norm,
            provenance: provenance(adapter, ImplementationKind::Dsp),
            source_speech_ms: 2_000,
            quality: None,
            data_class: DataClass::Biometric,
            extraction_fingerprint: "0123456789abcdef".into(),
            source: Some(SourceFormat {
                sample_rate_hz: 16_000,
                layout: ce_core::audio::ChannelLayout::Mono,
            }),
        },
        values,
    }
}

fn unit(n: usize) -> Vec<f32> {
    let v = 1.0 / (n as f32).sqrt();
    vec![v; n]
}

#[test]
fn representations_are_validated_biometric_and_summarized_without_values() {
    let r = representation(
        "ce.voice.stats",
        RepresentationKind::AcousticStatistics,
        unit(16),
        Normalization::L2,
    );
    r.validate(1_024).unwrap();
    round_trip(&r);
    let s = r.summary();
    assert_eq!(
        (s.dims, s.kind),
        (16, RepresentationKind::AcousticStatistics)
    );
    let json = serde_json::to_string(&s).unwrap();
    assert!(
        !json.contains("values") && !json.contains("0.25"),
        "summary carries no values: {json}"
    );
    assert_eq!(r.fingerprint(), r.clone().fingerprint());
    let mut changed = r.clone();
    changed.values[0] = 0.0;
    assert_ne!(changed.fingerprint(), r.fingerprint());

    let mut cases: Vec<VoiceRepresentation> = Vec::new();
    let mut c = r.clone();
    c.meta.data_class = DataClass::Operational;
    cases.push(c);
    let mut c = r.clone();
    c.meta.dims = 15;
    cases.push(c);
    let mut c = r.clone();
    c.values[0] = f32::INFINITY;
    cases.push(c);
    let mut c = r.clone();
    c.values[0] = 0.9;
    cases.push(c); // no longer unit norm
    let c = representation(
        "ce.voice.stats",
        RepresentationKind::AcousticStatistics,
        vec![],
        Normalization::None,
    );
    cases.push(c);
    let mut c = r.clone();
    c.meta.quality = Some(Confidence {
        value: 0.5,
        semantics: ScoreSemantics::CalibratedProbability,
        calibrated: true,
    });
    cases.push(c);
    for (i, c) in cases.iter().enumerate() {
        // The calibrated-quality case is rejected by the confidence check.
        let want = if i == 5 {
            codes::INPUT_INVALID
        } else {
            codes::REPRESENTATION_INVALID
        };
        assert_eq!(c.validate(1_024).unwrap_err().code(), want, "case {i}");
    }
    assert!(
        r.validate(8).is_err(),
        "over the configured dimension limit"
    );
    let mut v = r;
    v.meta.schema_version = 9;
    assert_eq!(
        v.validate(1_024).unwrap_err().code(),
        codes::UNSUPPORTED_VERSION
    );
}

#[test]
fn compatibility_requires_kind_implementation_version_dims_and_normalization() {
    let a = representation(
        "ce.voice.stats",
        RepresentationKind::AcousticStatistics,
        unit(16),
        Normalization::L2,
    );
    assert_eq!(compatibility(&a.meta, &a.meta), Compatibility::Compatible);
    let reasons = |b: &RepresentationMeta| match compatibility(&a.meta, b) {
        Compatibility::Incompatible { reasons } => reasons,
        Compatibility::Compatible => vec![],
    };
    let mut b = a.meta.clone();
    b.kind = RepresentationKind::IdentityEmbedding;
    assert_eq!(reasons(&b), vec![IncompatibilityReason::KindMismatch]);
    let mut b = a.meta.clone();
    b.provenance.adapter = "x.other".into();
    assert_eq!(
        reasons(&b),
        vec![IncompatibilityReason::ImplementationMismatch]
    );
    let mut b = a.meta.clone();
    b.provenance.version = "2.0.0".into();
    assert_eq!(reasons(&b), vec![IncompatibilityReason::VersionMismatch]);
    let mut b = a.meta.clone();
    b.dims = 32;
    assert_eq!(reasons(&b), vec![IncompatibilityReason::DimensionMismatch]);
    let mut b = a.meta.clone();
    b.normalization = Normalization::None;
    assert_eq!(
        reasons(&b),
        vec![IncompatibilityReason::NormalizationMismatch]
    );
    let opaque = representation(
        "x.vendor",
        RepresentationKind::ProviderOpaque,
        unit(16),
        Normalization::L2,
    );
    assert!(reasons(&opaque.meta).contains(&IncompatibilityReason::KindNotComparable));
    assert_eq!(
        compatibility(&opaque.meta, &opaque.meta),
        Compatibility::Incompatible {
            reasons: vec![IncompatibilityReason::KindNotComparable]
        },
        "provider-opaque data is never compared, even with itself"
    );
    let mut all = a.meta.clone();
    all.dims = 3;
    all.normalization = Normalization::Standardized;
    all.provenance.version = "0.1.0".into();
    assert_eq!(reasons(&all).len(), 3, "every reason is reported, sorted");
}

// ---------------------------------------------------------------- similarity

fn compared(value: f32) -> ComparisonOutcome {
    ComparisonOutcome::Compared {
        kind: SimilarityKind::Acoustic,
        score: SimilarityScore {
            value,
            semantics: SimilaritySemantics::UncalibratedMeasure,
            calibrated: false,
        },
        method: "cosine".into(),
        limitations: vec![
            ComparisonLimitation::Uncalibrated,
            ComparisonLimitation::NotIdentityVerification,
            ComparisonLimitation::ConditionSensitive,
        ],
        provenance: provenance("ce.voice.cosine", ImplementationKind::Dsp),
    }
}

#[test]
fn similarity_is_uncalibrated_and_never_identity_verification() {
    assert_eq!(
        SimilarityKind::of(RepresentationKind::AcousticStatistics),
        Some(SimilarityKind::Acoustic)
    );
    assert_eq!(SimilarityKind::of(RepresentationKind::ProviderOpaque), None);
    let c = compared(0.8);
    c.validate().unwrap();
    let v = serde_json::to_value(&c).unwrap();
    assert_eq!(v["kind"], "acoustic");
    assert_eq!(v["score"]["calibrated"], false);
    round_trip(&c);
    let ComparisonOutcome::Compared {
        kind,
        score,
        method,
        provenance,
        ..
    } = c.clone()
    else {
        unreachable!()
    };
    let missing = ComparisonOutcome::Compared {
        kind,
        score,
        method,
        limitations: vec![ComparisonLimitation::Uncalibrated],
        provenance,
    };
    assert!(
        missing.validate().is_err(),
        "must state not_identity_verification"
    );
    for bad in [1.5, f32::NAN] {
        assert!(compared(bad).validate().is_err());
    }
    let ComparisonOutcome::Compared {
        kind,
        method,
        limitations,
        provenance,
        ..
    } = compared(0.1)
    else {
        unreachable!()
    };
    let calibrated = ComparisonOutcome::Compared {
        kind,
        score: SimilarityScore {
            value: 0.1,
            semantics: SimilaritySemantics::UncalibratedMeasure,
            calibrated: true,
        },
        method,
        limitations,
        provenance,
    };
    assert!(calibrated.validate().is_err());
    let refused = ComparisonOutcome::Refused {
        compatibility: Compatibility::Incompatible {
            reasons: vec![IncompatibilityReason::DimensionMismatch],
        },
    };
    refused.validate().unwrap();
    assert!(
        ComparisonOutcome::Refused {
            compatibility: Compatibility::Compatible
        }
        .validate()
        .is_err()
    );
    // Targets are named items only; there is no "all profiles" target.
    let t = ComparisonTarget::Profile {
        id: VoiceProfileId::from_uuid(uid(3)),
    };
    assert_eq!(serde_json::to_value(t).unwrap()["target"], "profile");
}

#[test]
fn consistency_verdicts_follow_the_scores() {
    let r = |id: u128| RepresentationId::from_uuid(uid(id));
    let mut rep = ConsistencyReport {
        reference: VoiceProfileId::from_uuid(uid(1)),
        samples: vec![(r(1), compared(0.9)), (r(2), compared(0.95))],
        threshold: 0.8,
        verdict: ConsistencyVerdict::ConsistentWithReference,
    };
    rep.validate().unwrap();
    rep.samples.push((r(3), compared(0.2)));
    assert!(rep.validate().is_err());
    rep.verdict = ConsistencyVerdict::InconsistentSamples;
    rep.validate().unwrap();
    rep.samples = vec![(
        r(4),
        ComparisonOutcome::Refused {
            compatibility: Compatibility::Incompatible {
                reasons: vec![IncompatibilityReason::KindMismatch],
            },
        },
    )];
    rep.verdict = ConsistencyVerdict::Undetermined;
    rep.validate().unwrap();
    rep.samples.clear();
    assert!(rep.validate().is_err());
}

// ---------------------------------------------------------------- grants and policy

fn grant(scopes: &[VoiceScope]) -> VoiceGrant {
    VoiceGrant {
        id: VoiceGrantId::from_uuid(uid(9)),
        schema_version: GRANT_SCHEMA_VERSION,
        subject: subject("subj-1"),
        session: SessionId::from_uuid(uid(2)),
        scopes: scopes.iter().copied().collect(),
        purpose: PurposeRef::parse("test.purpose").unwrap(),
        granted_by: subject("consent-record-77"),
        granted_at: WallTime::from_unix_nanos(1_000),
        expires_at: WallTime::from_unix_nanos(10_000),
        max_uses: Some(2),
        uses: 0,
        revoked_at: None,
    }
}

#[test]
fn grants_are_scoped_bounded_and_revocation_wins() {
    let req = GrantRequest {
        subject: subject("subj-1"),
        session: SessionId::from_uuid(uid(2)),
        scopes: [VoiceScope::Analyze].into_iter().collect(),
        purpose: PurposeRef::parse("test.purpose").unwrap(),
        granted_by: subject("consent-record-77"),
        ttl_ms: 60_000,
        max_uses: None,
    };
    req.validate().unwrap();
    round_trip(&req);
    for bad in [
        GrantRequest {
            scopes: BTreeSet::new(),
            ..req.clone()
        },
        GrantRequest {
            ttl_ms: 10,
            ..req.clone()
        },
        GrantRequest {
            ttl_ms: 31 * 24 * 3_600_000,
            ..req.clone()
        },
        GrantRequest {
            max_uses: Some(0),
            ..req.clone()
        },
    ] {
        assert_eq!(bad.validate().unwrap_err().code(), codes::INPUT_INVALID);
    }
    let mut g = grant(&[VoiceScope::Analyze, VoiceScope::Enroll]);
    round_trip(&g);
    assert_eq!(
        g.status_at(WallTime::from_unix_nanos(5_000)),
        GrantStatus::Active
    );
    assert_eq!(
        g.status_at(WallTime::from_unix_nanos(10_000)),
        GrantStatus::Expired
    );
    g.uses = 2;
    assert_eq!(
        g.status_at(WallTime::from_unix_nanos(5_000)),
        GrantStatus::Exhausted
    );
    g.revoked_at = Some(WallTime::from_unix_nanos(4_000));
    assert_eq!(
        g.status_at(WallTime::from_unix_nanos(20_000)),
        GrantStatus::Revoked
    );
    // Scopes are independent: analysis does not imply creation.
    assert!(g.scopes.contains(&VoiceScope::Analyze) && !g.scopes.contains(&VoiceScope::Create));
    assert_eq!(VoiceScope::ALL.len(), 12);

    let allow = PolicyDecision::Allow { grant: g.id };
    assert!(allow.allowed());
    assert_eq!(allow.clone().into_result().unwrap(), g.id);
    let deny = PolicyDecision::Deny {
        reason: DenyReason::ScopeNotGranted,
    };
    round_trip(&deny);
    let e = deny.into_result().unwrap_err();
    assert_eq!(e.code(), codes::NOT_AUTHORIZED);
    assert_eq!(e.category(), ce_core::ErrorCategory::Unauthorized);
}

// ---------------------------------------------------------------- profiles

fn profile() -> VoiceProfile {
    let rep = representation(
        "ce.voice.stats",
        RepresentationKind::AcousticStatistics,
        unit(16),
        Normalization::L2,
    );
    let mut p = VoiceProfile {
        id: VoiceProfileId::from_uuid(uid(4)),
        schema_version: VOICE_SCHEMA_VERSION,
        version: 1,
        subject: subject("subj-1"),
        kind: ProfileKind::Session,
        status: ProfileStatus::Active,
        created_at: WallTime::from_unix_nanos(1),
        expires_at: None,
        representations: vec![rep.summary()],
        characterization: None,
        provenance: ProfileProvenance {
            enrollment: EnrollmentId::from_uuid(uid(5)),
            grant: VoiceGrantId::from_uuid(uid(9)),
            samples: 2,
            speech_ms: 4_000,
        },
        integrity: ProfileIntegrity {
            algorithm: String::new(),
            cryptographic: false,
            fingerprint: String::new(),
        },
    };
    p.seal();
    p
}

#[test]
fn profile_lifecycle_integrity_and_persistence_refusal() {
    let p = profile();
    p.validate(4).unwrap();
    round_trip(&p);
    assert_eq!(p.integrity.algorithm, "fnv1a64");
    assert!(!p.integrity.cryptographic);

    // Accidental corruption is detected (not deliberate tampering: the
    // fingerprint is not cryptographic).
    let mut corrupt = p.clone();
    corrupt.provenance.samples = 3;
    assert_eq!(
        corrupt.validate(4).unwrap_err().code(),
        codes::INTEGRITY_MISMATCH
    );
    let mut claims_crypto = p.clone();
    claims_crypto.integrity.cryptographic = true;
    assert_eq!(
        claims_crypto.validate(4).unwrap_err().code(),
        codes::INTEGRITY_MISMATCH
    );

    // Persistence is refused.
    assert_eq!(
        ProfileKind::Persistent.retention().unwrap_err().code(),
        codes::PERSISTENCE_NOT_APPROVED
    );
    let mut persistent = p.clone();
    persistent.kind = ProfileKind::Persistent;
    persistent.seal();
    assert_eq!(
        persistent.validate(4).unwrap_err().code(),
        codes::PERSISTENCE_NOT_APPROVED
    );
    assert_eq!(
        ProfileKind::Temporary { ttl_ms: 5 }.retention().unwrap(),
        ce_core::privacy::RetentionPolicy::Bounded { max_ms: 5 }
    );

    // Transitions.
    use ProfileStatus::*;
    for (from, to, ok) in [
        (Active, Suspended, true),
        (Suspended, Active, true),
        (Active, Revoked, true),
        (Suspended, Deleted, true),
        (Active, Expired, true),
        (Revoked, Active, false),
        (Deleted, Suspended, false),
        (Expired, Revoked, false),
        (Active, Active, false),
    ] {
        assert_eq!(from.can_transition(to), ok, "{from:?} -> {to:?}");
        assert_eq!(from.transition(to).is_ok(), ok);
    }
    assert_eq!(
        Revoked.transition(Active).unwrap_err().code(),
        codes::INVALID_TRANSITION
    );

    // Erasure removes voice data, ends terminal and stays valid.
    let mut e = p.clone();
    e.erase(Revoked).unwrap();
    assert!(e.representations.is_empty() && e.characterization.is_none());
    assert_eq!((e.status, e.version), (Revoked, 2));
    e.validate(4).unwrap();
    assert!(e.erase(Deleted).is_err(), "terminal profiles cannot change");
    let mut e2 = p.clone();
    assert!(
        e2.erase(Suspended).is_err(),
        "erasure ends in a terminal status"
    );
    // A terminal profile that still holds data is invalid.
    let mut bad = p.clone();
    bad.status = Deleted;
    bad.seal();
    assert!(bad.validate(4).is_err());
    assert!(p.validate(0).is_err(), "representation bound");
}

// ---------------------------------------------------------------- enrollment

#[test]
fn enrollment_state_machine_and_request_bounds() {
    use EnrollmentState::*;
    let path = [
        Created,
        AwaitingInput,
        Validating,
        AwaitingInput,
        Validating,
        Processing,
        Completed,
    ];
    for w in path.windows(2) {
        assert!(w[0].can_transition(w[1]), "{:?} -> {:?}", w[0], w[1]);
    }
    for (from, to) in [
        (Created, Processing),
        (AwaitingInput, Completed),
        (Processing, AwaitingInput),
        (Validating, Expired),
        (Completed, Cancelled),
        (Failed, AwaitingInput),
        (Revoked, Created),
        (Created, Created),
    ] {
        assert!(!from.can_transition(to), "{from:?} -> {to:?}");
        assert_eq!(
            from.transition(to).unwrap_err().code(),
            codes::INVALID_TRANSITION
        );
    }
    for s in [Created, AwaitingInput, Validating, Processing] {
        assert!(
            s.can_transition(Cancelled) && s.can_transition(Revoked) && s.can_transition(Failed)
        );
    }
    assert!(AwaitingInput.can_transition(Expired));

    let req = EnrollmentRequest {
        subject: subject("subj-1"),
        session: SessionId::from_uuid(uid(2)),
        grant: VoiceGrantId::from_uuid(uid(9)),
        profile_kind: ProfileKind::Session,
        requirements: EnrollmentRequirements::default(),
    };
    req.validate(8).unwrap();
    round_trip(&req);
    assert_eq!(
        EnrollmentRequest {
            profile_kind: ProfileKind::Persistent,
            ..req.clone()
        }
        .validate(8)
        .unwrap_err()
        .code(),
        codes::PERSISTENCE_NOT_APPROVED
    );
    for bad in [
        EnrollmentRequest {
            profile_kind: ProfileKind::Temporary { ttl_ms: 1 },
            ..req.clone()
        },
        EnrollmentRequest {
            requirements: EnrollmentRequirements {
                min_samples: 0,
                ..Default::default()
            },
            ..req.clone()
        },
        EnrollmentRequest {
            requirements: EnrollmentRequirements {
                min_samples: 9,
                ..Default::default()
            },
            ..req.clone()
        },
        EnrollmentRequest {
            requirements: EnrollmentRequirements {
                representations: vec![],
                ..Default::default()
            },
            ..req.clone()
        },
    ] {
        assert!(bad.validate(8).is_err());
    }
    let mut st = EnrollmentStatus {
        id: EnrollmentId::from_uuid(uid(5)),
        subject: subject("subj-1"),
        state: Completed,
        samples_accepted: 2,
        samples_rejected: 1,
        speech_ms: 4_000,
        failure: None,
        profile: Some(VoiceProfileId::from_uuid(uid(4))),
    };
    st.validate().unwrap();
    st.profile = None;
    assert!(st.validate().is_err());
    st.state = Failed;
    assert!(st.validate().is_err());
    st.failure = Some(EnrollmentFailure::InsufficientSpeech);
    st.validate().unwrap();
}

// ---------------------------------------------------------------- creation

#[test]
fn creation_contracts_are_typed_bounded_and_transient() {
    let cfg = VoiceCreationConfig::default();
    cfg.validate(CreationMode::Parametric).unwrap();
    assert!(
        cfg.validate(CreationMode::Preset).is_err(),
        "preset mode needs a preset"
    );
    let preset = VoiceCreationConfig {
        preset: Some("ce.preset.neutral".into()),
        ..Default::default()
    };
    preset.validate(CreationMode::Preset).unwrap();
    assert!(preset.validate(CreationMode::Parametric).is_err());
    type M = Box<dyn Fn(&mut VoiceCreationConfig)>;
    let bad: Vec<M> = vec![
        Box::new(|c| c.prosody.rate = 3.0),
        Box::new(|c| c.prosody.pitch_shift_st = 13.0),
        Box::new(|c| c.prosody.energy = f32::NAN),
        Box::new(|c| c.style = Some("Bad Style".into())),
        Box::new(|c| {
            c.extensions
                .insert("vendor.key".into(), ExtensionValue::Bool(true));
        }),
        Box::new(|c| {
            c.extensions
                .insert("x.vendor.n".into(), ExtensionValue::Number(f64::INFINITY));
        }),
        Box::new(|c| {
            c.extensions
                .insert("x.vendor.t".into(), ExtensionValue::Text("y".repeat(65)));
        }),
        Box::new(|c| {
            for i in 0..17 {
                c.extensions
                    .insert(format!("x.vendor.k{i}"), ExtensionValue::Bool(true));
            }
        }),
    ];
    for (i, m) in bad.iter().enumerate() {
        let mut c = VoiceCreationConfig::default();
        m(&mut c);
        assert_eq!(
            c.validate(CreationMode::Parametric).unwrap_err().code(),
            codes::INPUT_INVALID,
            "case {i}"
        );
    }
    let mut ok_ext = VoiceCreationConfig::default();
    ok_ext
        .extensions
        .insert("x.vendor.speaker_boost".into(), ExtensionValue::Bool(true));
    ok_ext.validate(CreationMode::Parametric).unwrap();
    assert!(
        serde_json::from_str::<VoiceCreationConfig>(r#"{"raw_blob":"..."}"#).is_err(),
        "no arbitrary blobs"
    );

    let req = CreationRequest {
        mode: CreationMode::ProfileBased,
        profile: Some(VoiceProfileId::from_uuid(uid(4))),
        grant: VoiceGrantId::from_uuid(uid(9)),
        config: VoiceCreationConfig::default(),
        creator: None,
    };
    req.validate().unwrap();
    round_trip(&req);
    assert!(
        CreationRequest {
            profile: None,
            ..req.clone()
        }
        .validate()
        .is_err(),
        "profile-based needs a profile"
    );
    assert!(
        CreationRequest {
            mode: CreationMode::Parametric,
            ..req.clone()
        }
        .validate()
        .is_err(),
        "only profile-based takes a profile"
    );

    let result = CreationResult {
        mode: CreationMode::ProfileBased,
        config: VoiceCreationConfig::default(),
        artifact: Some(ArtifactRef {
            id: VoiceArtifactId::from_uuid(uid(6)),
            adapter: "ce.voice.scripted".into(),
            transient: true,
        }),
        quality: None,
        provenance: provenance("ce.voice.scripted", ImplementationKind::Scripted),
        profile: Some(VoiceProfileId::from_uuid(uid(4))),
    };
    result.validate().unwrap();
    assert_eq!(
        serde_json::to_value(&result).unwrap()["provenance"]["implementation"],
        "scripted"
    );
    let mut kept = result;
    kept.artifact.as_mut().unwrap().transient = false;
    assert_eq!(
        kept.validate().unwrap_err().code(),
        codes::PERSISTENCE_NOT_APPROVED
    );
    round_trip(&AdaptationRequest {
        kind: AdaptationKind::ProfileConditioned,
        profile: VoiceProfileId::from_uuid(uid(4)),
        grant: VoiceGrantId::from_uuid(uid(9)),
        config: VoiceCreationConfig::default(),
    });
}

// ---------------------------------------------------------------- capabilities

fn dsp_caps() -> VoiceCapabilities {
    VoiceCapabilities {
        adapter: "ce.voice.dsp".into(),
        version: "1.0.0".into(),
        implementation: ImplementationKind::Dsp,
        locality: VoiceLocality::InProcess,
        deterministic: true,
        operations: [VoiceOperation::Analyze, VoiceOperation::Characterize]
            .into_iter()
            .collect(),
        characteristics: vec![CharacteristicId::parse(builtin::PITCH_MEDIAN_HZ).unwrap()],
        representation_kinds: vec![],
        comparison_methods: vec![],
        creation_modes: vec![],
        adaptation_kinds: vec![],
        languages: vec![],
        input_sample_rates: vec![],
        output_formats: vec![],
        streaming: false,
        offline: true,
        resources: ResourceRequirements::default(),
        consent_requirements: vec![ConsentPurpose::VoiceProfile],
    }
}

#[test]
fn capabilities_must_be_honest() {
    let c = dsp_caps();
    c.validate().unwrap();
    round_trip(&c);
    assert!(c.supports(VoiceOperation::Analyze));
    assert_eq!(
        c.require(VoiceOperation::Create).unwrap_err().code(),
        codes::UNSUPPORTED
    );
    assert_eq!(VoiceOperation::Create.scope(), VoiceScope::Create);

    type M = Box<dyn Fn(&mut VoiceCapabilities)>;
    let dishonest: Vec<M> = vec![
        Box::new(|c| c.operations.clear()),
        Box::new(|c| {
            c.operations.insert(VoiceOperation::VerifyIdentity);
        }),
        Box::new(|c| {
            c.operations.insert(VoiceOperation::Transform);
        }),
        Box::new(|c| c.characteristics.clear()),
        Box::new(|c| {
            c.operations.insert(VoiceOperation::Compare);
        }),
        Box::new(|c| {
            c.operations.insert(VoiceOperation::ExtractRepresentation);
            c.representation_kinds = vec![RepresentationKind::IdentityEmbedding];
        }),
        Box::new(|c| {
            c.operations.insert(VoiceOperation::Create);
            c.creation_modes = vec![CreationMode::Preset];
        }),
        Box::new(|c| c.consent_requirements.clear()),
        Box::new(|c| c.locality = VoiceLocality::Remote),
        Box::new(|c| c.adapter = "Bad Adapter".into()),
    ];
    for (i, m) in dishonest.iter().enumerate() {
        let mut c = dsp_caps();
        m(&mut c);
        assert_eq!(
            c.validate().unwrap_err().code(),
            codes::UNSUPPORTED,
            "case {i}"
        );
    }
    // A scripted creator is valid and labelled as scripted.
    let mut s = dsp_caps();
    s.adapter = "ce.voice.scripted".into();
    s.implementation = ImplementationKind::Scripted;
    s.operations = [VoiceOperation::Create].into_iter().collect();
    s.characteristics.clear();
    s.creation_modes = vec![CreationMode::Parametric, CreationMode::ProfileBased];
    s.output_formats = vec!["voice_config".into()];
    s.validate().unwrap();
    // A remote adapter must declare remote_processing consent and not be offline.
    let mut r = dsp_caps();
    r.implementation = ImplementationKind::Provider;
    r.locality = VoiceLocality::Remote;
    r.offline = false;
    r.consent_requirements
        .push(ConsentPurpose::RemoteProcessing);
    r.validate().unwrap();
    r.offline = true;
    assert!(r.validate().is_err());
}

// ---------------------------------------------------------------- jobs, events, status

#[test]
fn job_state_machine() {
    use JobState::*;
    for (from, to, ok) in [
        (Queued, Running, true),
        (Queued, Cancelled, true),
        (Queued, Succeeded, false),
        (Running, Succeeded, true),
        (Running, TimedOut, true),
        (Running, Abandoned, true),
        (Running, Queued, false),
        (Succeeded, Failed, false),
        (Cancelled, Running, false),
    ] {
        assert_eq!(from.can_transition(to), ok, "{from:?} -> {to:?}");
    }
    assert!(Abandoned.is_terminal() && !Running.is_terminal());
    assert_eq!(
        Succeeded.transition(Running).unwrap_err().code(),
        codes::INVALID_TRANSITION
    );
}

#[test]
fn every_voice_event_is_operational_and_carries_no_voice_data() {
    let events = vec![
        VoiceEvent::Decision {
            operation: VoiceOperation::Compare,
            scope: VoiceScope::Compare,
            grant: None,
            denied: Some(DenyReason::UnknownGrant),
        },
        VoiceEvent::GrantIssued {
            grant: VoiceGrantId::from_uuid(uid(9)),
            scopes: vec![VoiceScope::Analyze],
        },
        VoiceEvent::GrantRevoked {
            grant: VoiceGrantId::from_uuid(uid(9)),
            jobs_cancelled: 1,
            profiles_revoked: 1,
        },
        VoiceEvent::Job {
            job: VoiceJobId::from_uuid(uid(8)),
            operation: VoiceOperation::Analyze,
            state: JobState::Failed,
            error: Some("voice.input_invalid".into()),
        },
        VoiceEvent::AnalysisCompleted {
            analysis: VoiceAnalysisId::from_uuid(uid(5)),
            characteristics: 9,
            partial: false,
        },
        VoiceEvent::RepresentationExtracted {
            id: RepresentationId::from_uuid(uid(7)),
            kind: RepresentationKind::AcousticStatistics,
            dims: 64,
        },
        VoiceEvent::Enrollment {
            enrollment: EnrollmentId::from_uuid(uid(5)),
            state: EnrollmentState::Failed,
            failure: Some(EnrollmentFailure::InsufficientSpeech),
        },
        VoiceEvent::Profile {
            profile: VoiceProfileId::from_uuid(uid(4)),
            status: ProfileStatus::Revoked,
            version: 2,
        },
        VoiceEvent::Erased {
            items: 3,
            verified: true,
        },
        VoiceEvent::CapacityRefused {
            limit: "job_queue".into(),
        },
    ];
    let mut kinds = BTreeSet::new();
    for e in &events {
        assert_eq!(e.data_class(), DataClass::Operational);
        let back = round_trip(e);
        kinds.insert(back.kind());
        let json = serde_json::to_string(e).unwrap();
        for forbidden in ["samples", "values", "characteristics\":[", "subject"] {
            assert!(!json.contains(forbidden), "{forbidden} in {json}");
        }
    }
    assert_eq!(kinds.len(), events.len(), "every kind name is distinct");

    let st = VoiceStatus {
        adapters: vec!["ce.voice.dsp".into()],
        config_fingerprint: VoiceSettings::default().fingerprint(),
        queued: 0,
        running: 0,
        grants: 1,
        profiles: 0,
        enrollments: 0,
        results: 0,
        counters: VoiceCounters::default(),
    };
    round_trip(&st);
}
