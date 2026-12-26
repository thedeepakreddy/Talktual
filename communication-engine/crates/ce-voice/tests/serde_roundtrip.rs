//! Phase 8.8 (T-02, `phase-8-plan.md` §14 "serde round trips for every
//! type"): JSON round trips of **real values produced by the pipeline, the
//! comparator and the lifecycle**, plus the contract types that no earlier
//! suite deserialized: `ComparisonRequest`, `ConsistencyRequest`,
//! `ConsistencyReport`, `ConsistencyVerdict`, `CancelReason`,
//! `VoiceLocalityPolicy`, `ProsodySettings`, the settings and limits,
//! `AnalysisRequest`, `CreationResult`, `ArtifactRef`, `ExtensionValue`,
//! `DescriptiveLabel`, `LabelSource` and `DescriptorFault`. (The gap list
//! was completed after the 8.8 review, finding V-1.)

mod common;

use ce_core::ids::{RepresentationId, VoiceArtifactId, VoiceGrantId, VoiceProfileId};
use ce_core::voice::*;
use ce_voice::*;
use common::*;
use uuid::Uuid;

/// Serialize, deserialize into the same type, compare. (A macro, so the
/// test needs `serde_json` only.)
fn same_type<T>(_: &T, x: T) -> T {
    x
}

/// Exact round trip: the value comes back equal.
macro_rules! rt {
    ($v:expr) => {{
        let v = $v;
        let json = serde_json::to_string(v).unwrap();
        let back = same_type(
            v,
            serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}: {json}")),
        );
        assert_eq!(&back, v, "{json}");
    }};
}

/// Wire round trip for values that carry `f64` measurements: parse,
/// re-serialize and parse again; from the first parse on, the value and
/// its JSON text are a fixed point. Exact equality with the original is not
/// asserted: `serde_json` (without its `float_roundtrip` feature) may parse
/// an `f64` a few ulps away (finding F88-1). The fixed point holds for the
/// produced values tested here; it is not a general property of arbitrary
/// `f64` values (8.8 review V-2).
macro_rules! rt_wire {
    ($v:expr) => {{
        let v = $v;
        let json1 = serde_json::to_string(v).unwrap();
        let back1 = same_type(v, serde_json::from_str(&json1).unwrap());
        let json2 = serde_json::to_string(&back1).unwrap();
        let back2 = same_type(v, serde_json::from_str(&json2).unwrap());
        assert!(back2 == back1, "not a fixed point after one round trip");
        assert!(serde_json::to_string(&back2).unwrap() == json2);
    }};
}

#[test]
fn produced_analysis_representation_and_comparison_values_round_trip() {
    let ids = Seq::default();
    let a = ce_voice::eval::analyze(&voice_clip(140.0, 2.0), RATE, &ids).unwrap();
    let b = ce_voice::eval::analyze(&voice_clip(200.0, 2.0), RATE, &ids).unwrap();
    rt_wire!(&a.analysis);
    rt!(&a.analysis.quality);
    rt!(&a.analysis.format);
    let ca = a.analysis.characterization.clone().unwrap();
    let cb = b.analysis.characterization.clone().unwrap();
    rt_wire!(&ca);
    rt_wire!(&ce_voice::characterization::compare(&ca, &cb).unwrap());
    rt_wire!(&ce_voice::characterization::update(&ca, &cb).unwrap());
    let ra = a.representations[0].clone();
    let rb = b.representations[0].clone();
    rt!(&ra);
    rt!(&ra.meta);
    rt!(&ra.summary());
    rt!(&StatsRepresenter::spec());
    let max = VoiceResourceLimits::default().max_representation_dims;
    rt!(&CosineComparator.compare(&ra, &rb, max).unwrap());
    // A refused outcome: a 48 kHz representation against a 16 kHz one.
    let c = ce_voice::eval::analyze(
        &ce_voice::synth::voice(&ce_voice::synth::SynthVoice::default(), 48_000, 2.0),
        48_000,
        &ids,
    )
    .unwrap();
    let refused = CosineComparator
        .compare(&ra, &c.representations[0], max)
        .unwrap();
    assert!(matches!(refused, ComparisonOutcome::Refused { .. }));
    rt!(&refused);
    // A consistency report built from produced outcomes (no consistency
    // operation is served; the contract still has to survive the wire).
    let compared = CosineComparator.compare(&ra, &rb, max).unwrap();
    rt!(&ConsistencyReport {
        reference: VoiceProfileId::from_uuid(Uuid::from_u128(9)),
        samples: vec![(rb.id, compared), (c.representations[0].id, refused)],
        threshold: 0.5,
        verdict: ConsistencyVerdict::Undetermined,
    });
}

#[test]
fn produced_lifecycle_values_round_trip() {
    let h = harness();
    let g = h.grant(
        "subj-a",
        session(1),
        &[
            VoiceScope::Enroll,
            VoiceScope::ReadProfile,
            VoiceScope::Delete,
        ],
    );
    rt!(&g);
    rt!(&sample(&g));
    let c = ctx(&g);
    let e = h.lc.begin_enrollment(&c, &request(&g)).unwrap();
    rt!(&e);
    rt!(&h.lc.cancel_enrollment(&c, e.id).unwrap());
    let id = enroll(&h, &g);
    let p = h.lc.profile(&c, id).unwrap();
    rt_wire!(&p);
    rt!(&p.status);
    let report = h.lc.delete_profile(&c, id).unwrap();
    rt!(&report);
    let records = h.lc.audit_records().unwrap();
    assert!(!records.is_empty());
    for r in &records {
        rt!(r);
    }
}

#[test]
fn contract_only_types_round_trip() {
    let pid = VoiceProfileId::from_uuid(Uuid::from_u128(1));
    let rid = RepresentationId::from_uuid(Uuid::from_u128(2));
    let gid = VoiceGrantId::from_uuid(Uuid::from_u128(3));
    rt!(&ComparisonRequest {
        a: ComparisonTarget::Profile { id: pid },
        b: ComparisonTarget::Representation { id: rid },
        grant: gid,
        comparator: Some("ce.voice.cosine".into()),
    });
    rt!(&ConsistencyRequest {
        reference: pid,
        samples: vec![rid],
        grant: gid,
    });
    for r in [
        CancelReason::Requested,
        CancelReason::Revoked,
        CancelReason::Shutdown,
    ] {
        rt!(&r);
    }
    rt!(&VoiceLocalityPolicy {
        allow_local_service: true,
        allow_remote: false,
    });
    rt!(&ProsodySettings::default());
    rt!(&VoiceSettings::default());
    rt!(&VoiceInputLimits::default());
    rt!(&VoiceResourceLimits::default());
    for v in [
        ConsistencyVerdict::ConsistentWithReference,
        ConsistencyVerdict::InconsistentSamples,
        ConsistencyVerdict::Undetermined,
    ] {
        rt!(&v);
    }
    for f in [
        DescriptorFault::UnsupportedSchemaVersion,
        DescriptorFault::NotBiometric,
        DescriptorFault::MalformedExtractionFingerprint,
        DescriptorFault::InvalidDimensions,
        DescriptorFault::MissingSourceFormat,
        DescriptorFault::InvalidSourceFormat,
        DescriptorFault::InvalidProvenance,
    ] {
        rt!(&f);
    }
    for source in [LabelSource::HostProvided, LabelSource::AdapterSuggested] {
        rt!(&DescriptiveLabel {
            label: CharacteristicId::parse("x.host.warm_timbre").unwrap(),
            source,
            confidence: Some(Confidence::heuristic(0.5)),
        });
    }
    // Creation contracts exist without a creator (E-15); their wire form is
    // still part of the contract. `0.25` is exactly representable, so the
    // `f64` extension round-trips exactly.
    let mut config = VoiceCreationConfig {
        preset: Some("neutral".into()),
        ..VoiceCreationConfig::default()
    };
    config
        .extensions
        .insert("x.flag".into(), ExtensionValue::Bool(true));
    config
        .extensions
        .insert("x.level".into(), ExtensionValue::Number(0.25));
    config
        .extensions
        .insert("x.note".into(), ExtensionValue::Text("t".into()));
    for artifact in [
        None,
        Some(ArtifactRef {
            id: VoiceArtifactId::from_uuid(Uuid::from_u128(4)),
            adapter: "scripted".into(),
            transient: true,
        }),
    ] {
        rt!(&CreationResult {
            mode: CreationMode::Preset,
            config: config.clone(),
            artifact,
            quality: None,
            provenance: VoiceProvenance {
                adapter: "scripted".into(),
                version: "1.0.0".into(),
                implementation: ImplementationKind::Scripted,
                locality: VoiceLocality::InProcess,
                config_fingerprint: "0123456789abcdef".into(),
            },
            profile: None,
        });
    }
}

/// F88-1: `serde_json` (default features) parses `f64` with a fast
/// algorithm that can land away from the value that was written. For the
/// produced measurement values here the drift is at most one ulp; for
/// arbitrary bit patterns the reviewer measured up to two (8.8 review V-2).
/// Recorded, not fixed: enabling `float_roundtrip` is a workspace
/// dependency-feature change that needs owner approval. Profiles are never
/// serialized inside CE, so stored-value integrity is unaffected; a host
/// that stores JSON and compares bits would see the drift.
#[test]
fn json_f64_drift_is_at_most_one_ulp() {
    let ids = Seq::default();
    let a = ce_voice::eval::analyze(&voice_clip(140.0, 2.0), RATE, &ids).unwrap();
    let c = a.analysis.characterization.unwrap();
    let back: VoiceCharacterization =
        serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    for (x, y) in c.characteristics.iter().zip(&back.characteristics) {
        let (CharacteristicValue::Measured { value: vx, .. }
        | CharacteristicValue::Estimated { value: vx, .. }) = x.value
        else {
            continue;
        };
        let (CharacteristicValue::Measured { value: vy, .. }
        | CharacteristicValue::Estimated { value: vy, .. }) = y.value
        else {
            panic!("variant changed");
        };
        let ulps = (vx.to_bits() as i64 - vy.to_bits() as i64).abs();
        assert!(ulps <= 1, "{}: {vx} vs {vy}", x.id.as_str());
    }
}
