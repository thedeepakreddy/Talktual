//! `ce.voice.cosine` — cosine similarity of compatible representations.
//!
//! **Why cosine.** The only representation available
//! (`acoustic_statistics`) is L2-normalized, so cosine equals the dot
//! product. It is scale-free, bounded in [−1, 1] and symmetric. Distances
//! such as Euclidean distance carry no extra information on unit vectors.
//! Model-specific or calibrated scoring needs a validated model and
//! calibration data, which do not exist here.
//!
//! **What the score means.** On `acoustic_statistics` it is *acoustic*
//! similarity, influenced by voice, recording conditions and content. It is
//! uncalibrated and is **not** speaker identity, verification or a
//! probability. Every outcome carries the `uncalibrated`,
//! `not_identity_verification` and `condition_sensitive` limitations, plus
//! `short_input` when either side has less than 3 s of speech.
//!
//! Incompatible representations are refused with the compatibility verdict
//! and never scored.
//!
//! **Decision before values (Phase 8.5).** The comparator first runs
//! `decide_comparison` on metadata alone:
//! 1. valid descriptors;
//! 2. equal descriptors, including the sample rate and channel layout;
//! 3. an extractor it recognizes: `ce.voice.stats` 1.0.0 with the current
//!    extraction fingerprint, 32 dimensions, L2, 16 kHz or more.
//!
//! Only a compatible pair's values are validated and read.

use ce_core::CeError;
use ce_core::privacy::ConsentPurpose;
use ce_core::voice::common::codes;
use ce_core::voice::{
    ComparisonLimitation, ComparisonOutcome, Compatibility, ImplementationKind, RepresentationKind,
    RepresentationMeta, ResourceRequirements, SimilarityKind, SimilarityScore, SimilaritySemantics,
    VoiceCapabilities, VoiceLocality, VoiceOperation, VoiceProvenance, VoiceRepresentation,
    decide_comparison,
};

use crate::representation::StatsRepresenter;

/// Adapter id.
pub const COSINE_ID: &str = "ce.voice.cosine";
/// Version.
pub const COSINE_VERSION: &str = "1.0.0";
/// Below this much speech on either side, `short_input` is added.
pub const SHORT_INPUT_MS: u32 = 3_000;

/// A replaceable comparator.
///
/// The lifecycle calls `decide` and `compare` while holding its commit lock
/// (Phase 8.7). An implementation must therefore not call back into the
/// lifecycle (it would deadlock) and must not panic (the lock would be
/// poisoned, and every later lifecycle call fails closed).
pub trait Comparator: Send + Sync {
    /// Declared capabilities.
    fn capabilities(&self) -> VoiceCapabilities;
    /// The comparator's compatibility decision from **metadata alone**
    /// (Phase 8.7): exactly the decision `compare` makes before it reads any
    /// value. `compare` must refuse precisely when this returns
    /// `Incompatible`, and must fail with the same error when this fails.
    fn decide(
        &self,
        a: &RepresentationMeta,
        b: &RepresentationMeta,
        max_dims: u32,
    ) -> Result<Compatibility, CeError>;
    /// Compare (both inputs are validated first).
    fn compare(
        &self,
        a: &VoiceRepresentation,
        b: &VoiceRepresentation,
        max_dims: u32,
    ) -> Result<ComparisonOutcome, CeError>;
}

impl std::fmt::Debug for dyn Comparator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Comparator({})", self.capabilities().adapter)
    }
}

/// Cosine comparator.
#[derive(Debug, Default, Clone, Copy)]
pub struct CosineComparator;

impl CosineComparator {
    /// Static capabilities.
    pub fn describe() -> VoiceCapabilities {
        VoiceCapabilities {
            adapter: COSINE_ID.into(),
            version: COSINE_VERSION.into(),
            implementation: ImplementationKind::Dsp,
            locality: VoiceLocality::InProcess,
            deterministic: true,
            operations: [VoiceOperation::Compare].into_iter().collect(),
            characteristics: Vec::new(),
            representation_kinds: vec![RepresentationKind::AcousticStatistics],
            comparison_methods: vec!["cosine".into()],
            creation_modes: Vec::new(),
            adaptation_kinds: Vec::new(),
            languages: Vec::new(),
            input_sample_rates: Vec::new(),
            output_formats: Vec::new(),
            streaming: false,
            offline: true,
            resources: ResourceRequirements::default(),
            consent_requirements: vec![ConsentPurpose::VoiceProfile],
        }
    }
}

/// Cosine of two equal-length vectors in f64; `None` if either is zero or
/// a value is not finite.
pub fn cosine(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (f64::from(*x), f64::from(*y));
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if !denom.is_finite() || denom <= 0.0 || !dot.is_finite() {
        return None;
    }
    Some((dot / denom).clamp(-1.0, 1.0) as f32)
}

impl Comparator for CosineComparator {
    fn capabilities(&self) -> VoiceCapabilities {
        Self::describe()
    }

    fn decide(
        &self,
        a: &RepresentationMeta,
        b: &RepresentationMeta,
        max_dims: u32,
    ) -> Result<Compatibility, CeError> {
        decide_comparison(a, b, &[StatsRepresenter::spec()], max_dims)
    }

    fn compare(
        &self,
        a: &VoiceRepresentation,
        b: &VoiceRepresentation,
        max_dims: u32,
    ) -> Result<ComparisonOutcome, CeError> {
        // Metadata first (Phase 8.5): a refused pair's values are never read.
        let compat = self.decide(&a.meta, &b.meta, max_dims)?;
        if compat != Compatibility::Compatible {
            return Ok(ComparisonOutcome::Refused {
                compatibility: compat,
            });
        }
        a.validate(max_dims)?;
        b.validate(max_dims)?;
        let caps = Self::describe();
        if !caps.representation_kinds.contains(&a.meta.kind) {
            return Err(CeError::new(
                ce_core::ErrorCategory::CapabilityResolution,
                codes::UNSUPPORTED,
                "the comparator does not support this representation kind",
            ));
        }
        let kind = SimilarityKind::of(a.meta.kind).ok_or_else(|| {
            CeError::invalid_input(codes::INCOMPATIBLE, "representation kind is not comparable")
        })?;
        let value = cosine(&a.values, &b.values).ok_or_else(|| {
            CeError::invalid_input(
                codes::REPRESENTATION_INVALID,
                "zero or non-finite representation",
            )
        })?;
        let mut limitations = vec![
            ComparisonLimitation::Uncalibrated,
            ComparisonLimitation::NotIdentityVerification,
            ComparisonLimitation::ConditionSensitive,
        ];
        if a.meta.source_speech_ms < SHORT_INPUT_MS || b.meta.source_speech_ms < SHORT_INPUT_MS {
            limitations.push(ComparisonLimitation::ShortInput);
        }
        limitations.sort();
        let outcome = ComparisonOutcome::Compared {
            kind,
            score: SimilarityScore {
                value,
                semantics: SimilaritySemantics::UncalibratedMeasure,
                calibrated: false,
            },
            method: "cosine".into(),
            limitations,
            provenance: VoiceProvenance {
                adapter: COSINE_ID.into(),
                version: COSINE_VERSION.into(),
                implementation: ImplementationKind::Dsp,
                locality: VoiceLocality::InProcess,
                config_fingerprint: String::new(),
            },
        };
        outcome.validate()?;
        Ok(outcome)
    }
}
