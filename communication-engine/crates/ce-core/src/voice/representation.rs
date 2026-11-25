//! Voice representations (Phase 8): provider-independent vectors with the
//! metadata that decides whether two of them may be compared.
//!
//! **Biometric data.** Representation values are `DataClass::Biometric`.
//! They are never logged, never put in events, never persisted, never sent
//! to a remote adapter, and are returned to a caller only with the
//! `extract_representation` scope. Events carry ids, kinds, dimensions and
//! fingerprints only.
//!
//! **Two vectors are not comparable just because both are vectors.**
//! [`compatibility`] requires all of these to match:
//! * schema version and semantic kind (and a kind that permits comparison);
//! * implementation id, implementation kind (real vs scripted) and
//!   implementation version;
//! * dimensions and normalization;
//! * the **extraction fingerprint** (Phase 8.3).
//!
//! **Extraction fingerprint.** Each implementation computes it, as a
//! non-cryptographic FNV-1a over only the parameters that change the
//! extracted values (for `ce.voice.stats`, see
//! `ce_voice::representation::StatsExtractionConfig`). It is deliberately
//! separate from `VoiceProvenance::config_fingerprint`, which covers all
//! voice settings, including queue sizes and limits that do not affect
//! values, and is therefore **not** used for compatibility. A missing or
//! malformed extraction fingerprint fails validation; it is never treated
//! as a match.

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::RepresentationId;
use crate::privacy::DataClass;

use super::common::{Confidence, VoiceProvenance, codes, fingerprint};

/// What a representation means. A statistical acoustic vector is **not** an
/// identity embedding, and comparing two of them is acoustic similarity,
/// not speaker recognition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepresentationKind {
    /// Summary statistics of acoustic features (deterministic DSP).
    AcousticStatistics,
    /// A model embedding trained to discriminate speakers. No Phase 8
    /// implementation exists; requires a validated model (approval).
    IdentityEmbedding,
    /// A style representation.
    Style,
    /// A prosody representation.
    Prosody,
    /// Provider-specific opaque data: never compared by CE.
    ProviderOpaque,
}

impl RepresentationKind {
    /// Whether CE comparators may compare two representations of this kind.
    pub fn comparable(self) -> bool {
        !matches!(self, RepresentationKind::ProviderOpaque)
    }
}

/// How values were normalized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Normalization {
    /// None.
    None,
    /// Scaled to unit L2 norm.
    L2,
    /// Per-dimension standardization with implementation-defined statistics.
    Standardized,
}

/// Metadata of a representation (no values).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepresentationMeta {
    /// Schema version.
    pub schema_version: u32,
    /// Semantic kind.
    pub kind: RepresentationKind,
    /// Dimensions.
    pub dims: u32,
    /// Normalization.
    pub normalization: Normalization,
    /// Producer (implementation id, version, real/scripted, locality).
    pub provenance: VoiceProvenance,
    /// Speech the representation was extracted from, ms.
    pub source_speech_ms: u32,
    /// Extraction quality/confidence, when the implementation reports one.
    pub quality: Option<Confidence>,
    /// Always `Biometric`.
    pub data_class: DataClass,
    /// Fingerprint of the extraction parameters that affect the values
    /// (16 lowercase hex digits; Phase 8.3). Absent in data produced before
    /// 8.3: deserializes as empty and then fails validation.
    #[serde(default)]
    pub extraction_fingerprint: String,
}

/// Whether `s` is a well-formed extraction fingerprint (16 lowercase hex).
pub fn extraction_fingerprint_ok(s: &str) -> bool {
    s.len() == 16
        && s.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// A representation with its values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceRepresentation {
    /// Id.
    pub id: RepresentationId,
    /// Metadata.
    pub meta: RepresentationMeta,
    /// Values (`meta.dims` of them). Biometric.
    pub values: Vec<f32>,
}

fn invalid(msg: &'static str) -> CeError {
    CeError::invalid_input(codes::REPRESENTATION_INVALID, msg)
}

impl VoiceRepresentation {
    /// Version, class, bounded dims matching the values, finite values,
    /// normalization honoured, valid provenance and quality.
    pub fn validate(&self, max_dims: u32) -> Result<(), CeError> {
        let m = &self.meta;
        if m.schema_version != super::VOICE_SCHEMA_VERSION {
            return Err(CeError::invalid_input(
                codes::UNSUPPORTED_VERSION,
                "unsupported voice schema version",
            ));
        }
        if m.data_class != DataClass::Biometric {
            return Err(invalid("representations are biometric data"));
        }
        if !extraction_fingerprint_ok(&m.extraction_fingerprint) {
            return Err(invalid(
                "the extraction fingerprint is missing or malformed",
            ));
        }
        if m.dims == 0 || m.dims > max_dims || self.values.len() != m.dims as usize {
            return Err(invalid(
                "dimensions are zero, over the limit or do not match the values",
            ));
        }
        if self.values.iter().any(|v| !v.is_finite()) {
            return Err(invalid("representation values must be finite"));
        }
        if m.normalization == Normalization::L2 {
            let n: f64 = self
                .values
                .iter()
                .map(|v| f64::from(*v) * f64::from(*v))
                .sum::<f64>()
                .sqrt();
            if (n - 1.0).abs() > 1e-3 {
                return Err(invalid(
                    "an L2-normalized representation must have unit norm",
                ));
            }
        }
        if let Some(q) = &m.quality {
            q.validate()?;
        }
        m.provenance.validate()
    }

    /// Non-cryptographic fingerprint of metadata and values (for integrity
    /// against accidental corruption only; never a security mechanism).
    pub fn fingerprint(&self) -> String {
        let bits: Vec<u32> = self.values.iter().map(|v| v.to_bits()).collect();
        fingerprint(&format!("repr.v1|{:?}|{bits:?}", self.meta))
    }
}

/// Why two representations cannot be compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncompatibilityReason {
    /// Different semantic kinds.
    KindMismatch,
    /// The kind is not comparable (provider-opaque).
    KindNotComparable,
    /// Different implementations.
    ImplementationMismatch,
    /// Different implementation versions.
    VersionMismatch,
    /// Different dimensions.
    DimensionMismatch,
    /// Different normalization.
    NormalizationMismatch,
    /// Different schema versions.
    SchemaMismatch,
    /// Different extraction parameters (Phase 8.3).
    ExtractionConfigMismatch,
    /// One is real (DSP/model/provider) and the other another kind, e.g.
    /// scripted (Phase 8.3).
    ImplementationKindMismatch,
}

/// Comparison compatibility.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "compatibility")]
pub enum Compatibility {
    /// May be compared.
    Compatible,
    /// May not be compared; no score is produced.
    Incompatible {
        /// Every reason (sorted, unique).
        reasons: Vec<IncompatibilityReason>,
    },
}

/// Decide whether `a` and `b` may be compared.
pub fn compatibility(a: &RepresentationMeta, b: &RepresentationMeta) -> Compatibility {
    let mut r = Vec::new();
    if a.schema_version != b.schema_version {
        r.push(IncompatibilityReason::SchemaMismatch);
    }
    if a.kind != b.kind {
        r.push(IncompatibilityReason::KindMismatch);
    }
    if !a.kind.comparable() || !b.kind.comparable() {
        r.push(IncompatibilityReason::KindNotComparable);
    }
    if a.provenance.adapter != b.provenance.adapter {
        r.push(IncompatibilityReason::ImplementationMismatch);
    }
    if a.provenance.version != b.provenance.version {
        r.push(IncompatibilityReason::VersionMismatch);
    }
    if a.dims != b.dims {
        r.push(IncompatibilityReason::DimensionMismatch);
    }
    if a.normalization != b.normalization {
        r.push(IncompatibilityReason::NormalizationMismatch);
    }
    if a.provenance.implementation != b.provenance.implementation {
        r.push(IncompatibilityReason::ImplementationKindMismatch);
    }
    // Malformed fingerprints never match anything, including each other.
    if a.extraction_fingerprint != b.extraction_fingerprint
        || !extraction_fingerprint_ok(&a.extraction_fingerprint)
        || !extraction_fingerprint_ok(&b.extraction_fingerprint)
    {
        r.push(IncompatibilityReason::ExtractionConfigMismatch);
    }
    r.sort();
    r.dedup();
    if r.is_empty() {
        Compatibility::Compatible
    } else {
        Compatibility::Incompatible { reasons: r }
    }
}

/// What events and logs may say about a representation (no values).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepresentationSummary {
    /// Id.
    pub id: RepresentationId,
    /// Kind.
    pub kind: RepresentationKind,
    /// Dimensions.
    pub dims: u32,
    /// Producer adapter id.
    pub adapter: String,
    /// Producer version.
    pub version: String,
    /// Non-cryptographic fingerprint.
    pub fingerprint: String,
}

impl VoiceRepresentation {
    /// The value-free summary.
    pub fn summary(&self) -> RepresentationSummary {
        RepresentationSummary {
            id: self.id,
            kind: self.meta.kind,
            dims: self.meta.dims,
            adapter: self.meta.provenance.adapter.clone(),
            version: self.meta.provenance.version.clone(),
            fingerprint: self.fingerprint(),
        }
    }
}
