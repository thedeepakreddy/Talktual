//! Voice similarity and identity consistency (Phase 8).
//!
//! **Similarity is not identity verification.** A [`ComparisonOutcome`] states how
//! similar two compatible representations are under a named method. For
//! `acoustic_statistics` representations that is *acoustic* similarity:
//! voices that sound alike, recordings made under similar conditions, or
//! the same person can all score high, and none of these is distinguished.
//! Scores are **uncalibrated** (no calibration evidence exists) and never
//! a probability that two samples come from the same person.
//!
//! Identity verification and identification are **not** offered: no
//! validated speaker model exists, and the contract has no 1:N search. The
//! capability flag `identity_verification` is always false in Phase 8.

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::{RepresentationId, VoiceGrantId, VoiceProfileId};

use super::common::{VoiceProvenance, codes};
use super::representation::{Compatibility, RepresentationKind};

/// What a comparison measures (derived from the representation kind).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimilarityKind {
    /// Similarity of acoustic statistics. Not speaker identity.
    Acoustic,
    /// Similarity of identity embeddings from a model. Still not
    /// verification unless a validated, calibrated system says so.
    EmbeddingSimilarity,
    /// Style similarity.
    Style,
    /// Prosody similarity.
    Prosody,
}

impl SimilarityKind {
    /// The similarity kind of a representation kind (`None`: not comparable).
    pub fn of(kind: RepresentationKind) -> Option<Self> {
        Some(match kind {
            RepresentationKind::AcousticStatistics => SimilarityKind::Acoustic,
            RepresentationKind::IdentityEmbedding => SimilarityKind::EmbeddingSimilarity,
            RepresentationKind::Style => SimilarityKind::Style,
            RepresentationKind::Prosody => SimilarityKind::Prosody,
            RepresentationKind::ProviderOpaque => return None,
        })
    }
}

/// One side of a comparison: an explicitly named, authorized item. There is
/// deliberately no "search all profiles" target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "target")]
pub enum ComparisonTarget {
    /// A held representation.
    Representation {
        /// Id.
        id: RepresentationId,
    },
    /// A profile's representation of the comparison's kind.
    Profile {
        /// Id.
        id: VoiceProfileId,
    },
}

/// A comparison request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComparisonRequest {
    /// First item.
    pub a: ComparisonTarget,
    /// Second item.
    pub b: ComparisonTarget,
    /// Grant with the `compare` scope covering both items' subjects.
    pub grant: VoiceGrantId,
    /// Comparator id (`None`: default).
    pub comparator: Option<String>,
}

/// What a similarity score means (Phase 8.6).
///
/// This is voice-specific on purpose. It is **not** the detector-score
/// `ScoreSemantics` enum shared with voice activity, speech, semantics and
/// translation, whose `heuristic_confidence` describes a confidence in
/// [0, 1]. A similarity score is no confidence of any kind, and the type
/// has no variant that could say otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimilaritySemantics {
    /// An uncalibrated mathematical measurement between two
    /// representations under the named method, on that method's own range
    /// (cosine: [-1, 1], higher means more similar vectors). It is not a
    /// probability, a confidence, an identity or verification decision, or
    /// evidence of biometric performance.
    UncalibratedMeasure,
}

/// A similarity score.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimilarityScore {
    /// Value in [-1, 1] for cosine-style methods, or [0, 1].
    pub value: f32,
    /// Semantics: always [`SimilaritySemantics::UncalibratedMeasure`]
    /// (Phase 8.6; before, this field reused the detector-score
    /// `ScoreSemantics` and said `heuristic_confidence`).
    pub semantics: SimilaritySemantics,
    /// Always false in Phase 8.
    pub calibrated: bool,
}

impl SimilarityScore {
    /// Finite, in [-1, 1], not claiming calibration.
    pub fn validate(&self) -> Result<(), CeError> {
        if !self.value.is_finite()
            || !(-1.0..=1.0).contains(&self.value)
            || self.calibrated
            || self.semantics != SimilaritySemantics::UncalibratedMeasure
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "similarity scores are finite, in [-1, 1] and uncalibrated",
            ));
        }
        Ok(())
    }
}

/// Stated limits of a comparison (always attached).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonLimitation {
    /// The score is not calibrated.
    Uncalibrated,
    /// The score is not an identity decision.
    NotIdentityVerification,
    /// Recording conditions (device, room, noise) influence the score.
    ConditionSensitive,
    /// One side was extracted from little speech.
    ShortInput,
}

/// The result of a comparison.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum ComparisonOutcome {
    /// Compared.
    Compared {
        /// What was measured.
        kind: SimilarityKind,
        /// Score.
        score: SimilarityScore,
        /// Method (e.g. `cosine`).
        method: String,
        /// Limitations (sorted; always includes `uncalibrated` and
        /// `not_identity_verification`).
        limitations: Vec<ComparisonLimitation>,
        /// Comparator provenance.
        provenance: VoiceProvenance,
    },
    /// Not compared; no score exists.
    Refused {
        /// Compatibility verdict that refused it.
        compatibility: Compatibility,
    },
}

impl ComparisonOutcome {
    /// Score valid and mandatory limitations present.
    pub fn validate(&self) -> Result<(), CeError> {
        match self {
            ComparisonOutcome::Compared {
                score,
                limitations,
                method,
                provenance,
                ..
            } => {
                score.validate()?;
                provenance.validate()?;
                let mandatory = limitations.contains(&ComparisonLimitation::Uncalibrated)
                    && limitations.contains(&ComparisonLimitation::NotIdentityVerification);
                if !mandatory || method.is_empty() || method.len() > 32 {
                    return Err(CeError::invalid_input(
                        codes::INPUT_INVALID,
                        "a comparison states that it is uncalibrated and not identity verification",
                    ));
                }
                Ok(())
            }
            ComparisonOutcome::Refused { compatibility } => {
                if *compatibility == Compatibility::Compatible {
                    return Err(CeError::invalid_input(
                        codes::INPUT_INVALID,
                        "a refusal needs an incompatibility",
                    ));
                }
                Ok(())
            }
        }
    }
}

/// A consistency request: are these samples consistent with a reference
/// profile, as far as the comparator can tell? Authorized use only (for
/// example, checking a creation adapter's outputs against the profile it
/// was asked to use).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsistencyRequest {
    /// Reference profile.
    pub reference: VoiceProfileId,
    /// Samples (representations already extracted), 1..=32.
    pub samples: Vec<RepresentationId>,
    /// Grant with the `verify_consistency` scope.
    pub grant: VoiceGrantId,
}

/// Consistency verdict. Never "same person".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsistencyVerdict {
    /// All compared samples score at or above the configured threshold.
    ConsistentWithReference,
    /// Some sample scores below it.
    InconsistentSamples,
    /// Nothing could be compared.
    Undetermined,
}

/// A consistency report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsistencyReport {
    /// Reference profile.
    pub reference: VoiceProfileId,
    /// Per sample: its outcome.
    pub samples: Vec<(RepresentationId, ComparisonOutcome)>,
    /// Threshold used (uncalibrated, host-chosen or documented default).
    pub threshold: f32,
    /// Verdict.
    pub verdict: ConsistencyVerdict,
}

impl ConsistencyReport {
    /// Bounded, every outcome valid, verdict consistent with the scores.
    pub fn validate(&self) -> Result<(), CeError> {
        if self.samples.is_empty() || self.samples.len() > 32 || !self.threshold.is_finite() {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "consistency report is malformed",
            ));
        }
        let mut compared = 0;
        let mut below = false;
        for (_, o) in &self.samples {
            o.validate()?;
            if let ComparisonOutcome::Compared { score, .. } = o {
                compared += 1;
                below |= score.value < self.threshold;
            }
        }
        let expected = match (compared, below) {
            (0, _) => ConsistencyVerdict::Undetermined,
            (_, true) => ConsistencyVerdict::InconsistentSamples,
            (_, false) => ConsistencyVerdict::ConsistentWithReference,
        };
        if self.verdict != expected {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "consistency verdict contradicts the scores",
            ));
        }
        Ok(())
    }
}
