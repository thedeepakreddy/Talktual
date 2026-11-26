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
//!
//! **Compatibility descriptor (Phase 8.5).** These metadata fields decide
//! comparability:
//! * `schema_version` and `kind`;
//! * `provenance.{adapter, version, implementation}`;
//! * `extraction_fingerprint`, `dims` and `normalization`;
//! * `source`: the [`SourceFormat`] (sample rate and channel layout).
//!
//! [`RepresentationMeta::check_descriptor`] validates them from metadata
//! alone, with a typed [`DescriptorFault`]. [`compatibility`] compares two
//! descriptors. [`decide_comparison`] is the comparators' fail-closed entry
//! point: validity, then pairwise compatibility, then recognition of the
//! extractor by the comparator ([`ExtractorSpec`]).
//!
//! **Conversions.** None exists, so none is offered:
//! * **Sample rates must be equal**: CE has no resampler, and the 8.3
//!   measurement shows the rate changes the values.
//! * **Source channel layouts must be equal.** Every input is mixed to mono
//!   by the mean before extraction; that rule is pinned in the extraction
//!   fingerprint, and it is never applied between representations.

use serde::{Deserialize, Serialize};

use crate::audio::ChannelLayout;
use crate::error::CeError;
use crate::ids::RepresentationId;
use crate::privacy::DataClass;

use super::analysis::ClipFormat;
use super::common::{Confidence, ImplementationKind, VoiceProvenance, codes, fingerprint};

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

/// Lowest source sample rate a descriptor may carry, Hz (the contract
/// bound of `VoiceSettings`).
pub const SOURCE_RATE_MIN_HZ: u32 = 8_000;
/// Highest source sample rate a descriptor may carry, Hz.
pub const SOURCE_RATE_MAX_HZ: u32 = 192_000;
/// Most source channels a descriptor may carry (the contract bound of
/// `VoiceSettings`).
pub const SOURCE_MAX_CHANNELS: u16 = 8;

/// The format of the audio a representation was extracted from (Phase 8.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SourceFormat {
    /// Sample rate of the analysed signal, Hz. It is the input rate:
    /// nothing in CE resamples.
    pub sample_rate_hz: u32,
    /// Channel layout of the input before the documented mean-to-mono mix.
    pub layout: ChannelLayout,
}

impl SourceFormat {
    /// The source format of a validated clip.
    pub fn of_clip(format: &ClipFormat) -> Self {
        Self {
            sample_rate_hz: format.sample_rate,
            layout: ChannelLayout::from_channels(format.channels),
        }
    }

    /// Within the contract bounds, with a canonical layout: `mono`,
    /// `stereo`, or `discrete(n)` with 3 ≤ n ≤ 8. `discrete(1)` and
    /// `discrete(2)` contradict the canonical names, and `discrete(0)` is
    /// meaningless.
    pub fn is_valid(&self) -> bool {
        (SOURCE_RATE_MIN_HZ..=SOURCE_RATE_MAX_HZ).contains(&self.sample_rate_hz)
            && match self.layout {
                ChannelLayout::Mono | ChannelLayout::Stereo => true,
                ChannelLayout::Discrete(n) => (3..=SOURCE_MAX_CHANNELS).contains(&n),
            }
    }
}

/// Why a representation's descriptor is unusable (Phase 8.5). Decided from
/// metadata alone, before any value is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescriptorFault {
    /// The schema version is not the supported one
    /// (`voice.unsupported_version`).
    UnsupportedSchemaVersion,
    /// The data class is not `Biometric`.
    NotBiometric,
    /// The extraction fingerprint is missing or malformed.
    MalformedExtractionFingerprint,
    /// `dims` is zero or over the limit.
    InvalidDimensions,
    /// No source format (for example, data produced before 8.5).
    MissingSourceFormat,
    /// The source format is out of bounds or non-canonical.
    InvalidSourceFormat,
    /// The provenance is malformed (`voice.input_invalid`).
    InvalidProvenance,
}

impl DescriptorFault {
    /// The error, with the fault name in context `fault`. Codes stay those
    /// used before 8.5 for the same defects.
    pub fn into_error(self) -> CeError {
        let (code, msg) = match self {
            DescriptorFault::UnsupportedSchemaVersion => (
                codes::UNSUPPORTED_VERSION,
                "unsupported voice schema version",
            ),
            DescriptorFault::NotBiometric => (
                codes::REPRESENTATION_INVALID,
                "representations are biometric data",
            ),
            DescriptorFault::MalformedExtractionFingerprint => (
                codes::REPRESENTATION_INVALID,
                "the extraction fingerprint is missing or malformed",
            ),
            DescriptorFault::InvalidDimensions => (
                codes::REPRESENTATION_INVALID,
                "dimensions are zero or over the limit",
            ),
            DescriptorFault::MissingSourceFormat => (
                codes::REPRESENTATION_INVALID,
                "the representation's source format is missing",
            ),
            DescriptorFault::InvalidSourceFormat => (
                codes::REPRESENTATION_INVALID,
                "the representation's source format is out of bounds or non-canonical",
            ),
            DescriptorFault::InvalidProvenance => (
                codes::INPUT_INVALID,
                "provenance adapter id or version is malformed",
            ),
        };
        CeError::invalid_input(code, msg).with_context("fault", self.as_str())
    }

    /// Stable snake-case name (as serialized).
    pub fn as_str(self) -> &'static str {
        match self {
            DescriptorFault::UnsupportedSchemaVersion => "unsupported_schema_version",
            DescriptorFault::NotBiometric => "not_biometric",
            DescriptorFault::MalformedExtractionFingerprint => "malformed_extraction_fingerprint",
            DescriptorFault::InvalidDimensions => "invalid_dimensions",
            DescriptorFault::MissingSourceFormat => "missing_source_format",
            DescriptorFault::InvalidSourceFormat => "invalid_source_format",
            DescriptorFault::InvalidProvenance => "invalid_provenance",
        }
    }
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
    /// Format of the source audio (Phase 8.5). Absent in data produced
    /// before 8.5: it deserializes as `None` and then fails validation.
    /// It is never defaulted to an assumed format.
    #[serde(default)]
    pub source: Option<SourceFormat>,
}

impl RepresentationMeta {
    /// Non-cryptographic FNV-1a fingerprint of **all** metadata fields
    /// (Phase 8.7): schema, kind, dims, normalization, provenance, source
    /// speech, quality, data class, extraction fingerprint and source
    /// format. It reads no value. It detects accidental corruption only and
    /// is not tamper protection (D7).
    pub fn fingerprint(&self) -> String {
        fingerprint(&format!("repr.meta.v1|{self:?}"))
    }

    /// Validate the compatibility descriptor from metadata alone, in a fixed
    /// order: schema, data class, fingerprint, dims, source format,
    /// provenance.
    pub fn check_descriptor(&self, max_dims: u32) -> Result<(), DescriptorFault> {
        if self.schema_version != super::VOICE_SCHEMA_VERSION {
            return Err(DescriptorFault::UnsupportedSchemaVersion);
        }
        if self.data_class != DataClass::Biometric {
            return Err(DescriptorFault::NotBiometric);
        }
        if !extraction_fingerprint_ok(&self.extraction_fingerprint) {
            return Err(DescriptorFault::MalformedExtractionFingerprint);
        }
        if self.dims == 0 || self.dims > max_dims {
            return Err(DescriptorFault::InvalidDimensions);
        }
        match &self.source {
            None => return Err(DescriptorFault::MissingSourceFormat),
            Some(s) if !s.is_valid() => return Err(DescriptorFault::InvalidSourceFormat),
            Some(_) => {}
        }
        if self.provenance.validate().is_err() {
            return Err(DescriptorFault::InvalidProvenance);
        }
        Ok(())
    }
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
    /// The descriptor ([`RepresentationMeta::check_descriptor`]), then dims
    /// matching the values, finite values, normalization honoured, and valid
    /// quality.
    pub fn validate(&self, max_dims: u32) -> Result<(), CeError> {
        let m = &self.meta;
        // Metadata first (Phase 8.5), then values.
        m.check_descriptor(max_dims)
            .map_err(DescriptorFault::into_error)?;
        if self.values.len() != m.dims as usize {
            return Err(invalid("dimensions do not match the values"));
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
        Ok(())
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
    /// A schema version that is not the supported one (Phase 8.5).
    UnknownSchemaVersion,
    /// A source format is missing (Phase 8.5).
    SourceFormatMissing,
    /// A source format is out of bounds or non-canonical (Phase 8.5).
    SourceFormatInvalid,
    /// Different source sample rates. No resampling exists (Phase 8.5).
    SampleRateMismatch,
    /// Different source channel layouts. Nothing converts between them
    /// (Phase 8.5).
    ChannelLayoutMismatch,
    /// The comparator does not recognize the extractor (id, version, kind,
    /// fingerprint, shape or rate) (Phase 8.5).
    UnrecognizedExtractor,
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
    if a.schema_version != super::VOICE_SCHEMA_VERSION
        || b.schema_version != super::VOICE_SCHEMA_VERSION
    {
        r.push(IncompatibilityReason::UnknownSchemaVersion);
    }
    match (&a.source, &b.source) {
        (Some(x), Some(y)) if !x.is_valid() || !y.is_valid() => {
            r.push(IncompatibilityReason::SourceFormatInvalid);
        }
        (Some(x), Some(y)) => {
            if x.sample_rate_hz != y.sample_rate_hz {
                r.push(IncompatibilityReason::SampleRateMismatch);
            }
            if x.layout != y.layout {
                r.push(IncompatibilityReason::ChannelLayoutMismatch);
            }
        }
        _ => r.push(IncompatibilityReason::SourceFormatMissing),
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

/// An extractor a comparator recognizes (Phase 8.5). A representation is
/// recognized only when every field matches its metadata. Unknown
/// extractors and versions are refused, not guessed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractorSpec {
    /// Adapter id.
    pub adapter: String,
    /// Adapter version.
    pub version: String,
    /// Real or scripted.
    pub implementation: ImplementationKind,
    /// Representation kind.
    pub kind: RepresentationKind,
    /// Normalization.
    pub normalization: Normalization,
    /// Extraction fingerprint.
    pub extraction_fingerprint: String,
    /// Exact dimensions. `None` only for test doubles, whose length the test
    /// chooses.
    pub dims: Option<u32>,
    /// Lowest source sample rate the extractor supports, Hz.
    pub min_sample_rate_hz: u32,
}

impl ExtractorSpec {
    /// Whether `m` comes from this extractor.
    pub fn recognizes(&self, m: &RepresentationMeta) -> bool {
        m.provenance.adapter == self.adapter
            && m.provenance.version == self.version
            && m.provenance.implementation == self.implementation
            && m.kind == self.kind
            && m.normalization == self.normalization
            && m.extraction_fingerprint == self.extraction_fingerprint
            && self.dims.is_none_or(|d| d == m.dims)
            && m.source
                .is_some_and(|s| s.sample_rate_hz >= self.min_sample_rate_hz)
    }
}

/// The comparators' fail-closed decision (Phase 8.5), from metadata only:
/// 1. both descriptors valid, else the typed fault as an error;
/// 2. [`compatibility`], else `Incompatible` with every reason;
/// 3. both sides recognized by one of `recognized`, else `Incompatible
///    { unrecognized_extractor }`.
///
/// Deterministic: a pure function of its inputs. Compatibility is never
/// authorization; callers authorize separately.
pub fn decide_comparison(
    a: &RepresentationMeta,
    b: &RepresentationMeta,
    recognized: &[ExtractorSpec],
    max_dims: u32,
) -> Result<Compatibility, CeError> {
    a.check_descriptor(max_dims)
        .map_err(DescriptorFault::into_error)?;
    b.check_descriptor(max_dims)
        .map_err(DescriptorFault::into_error)?;
    let c = compatibility(a, b);
    if c != Compatibility::Compatible {
        return Ok(c);
    }
    let known = |m: &RepresentationMeta| recognized.iter().any(|s| s.recognizes(m));
    if !(known(a) && known(b)) {
        return Ok(Compatibility::Incompatible {
            reasons: vec![IncompatibilityReason::UnrecognizedExtractor],
        });
    }
    Ok(Compatibility::Compatible)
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
    /// Non-cryptographic fingerprint of metadata and values.
    pub fingerprint: String,
    /// Non-cryptographic fingerprint of the metadata alone
    /// ([`RepresentationMeta::fingerprint`], Phase 8.7). It lets a stored
    /// descriptor be checked before any value is read. Like every FNV
    /// fingerprint here it detects accidental corruption; it is **not**
    /// tamper protection.
    pub meta_fingerprint: String,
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
            meta_fingerprint: self.meta.fingerprint(),
        }
    }
}
