//! A **scripted test analyzer**, never a real capability. Its
//! capabilities say `implementation: scripted`. It drives the pipeline's
//! failure, timeout, cancellation and invalid-output paths.

use std::time::Duration;

use ce_core::CeError;
use ce_core::ErrorCategory;
use ce_core::privacy::ConsentPurpose;
use ce_core::voice::characteristic::builtin;
use ce_core::voice::{
    Characteristic, CharacteristicId, CharacteristicUnit, CharacteristicValue, ImplementationKind,
    MeasurementConditions, ResourceRequirements, VOICE_SCHEMA_VERSION, VoiceCapabilities,
    VoiceCharacterization, VoiceLocality, VoiceOperation, VoiceProvenance,
};

use crate::analyzer::{AnalysisInputs, AnalyzerError, VoiceAnalyzer};
use crate::clip::Budget;

/// Adapter id.
pub const SCRIPTED_ANALYZER_ID: &str = "ce.voice.scripted";

/// What the scripted analyzer does.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptedBehavior {
    /// Return one measured `pitch.median_hz` of this value.
    Succeed(f64),
    /// Fail with an adapter error.
    Fail,
    /// Sleep (checking the budget every 5 ms), then succeed.
    Delay(Duration),
    /// Return a non-finite value (invalid output).
    NonFinite,
    /// Return an undeclared characteristic (invalid output).
    Undeclared,
    /// Claim another adapter's provenance (invalid output).
    WrongProvenance,
    /// Panic (for supervision tests in later phases).
    Panic,
}

/// The scripted analyzer.
#[derive(Clone, Debug)]
pub struct ScriptedAnalyzer {
    /// Behavior.
    pub behavior: ScriptedBehavior,
}

fn pitch_id() -> CharacteristicId {
    CharacteristicId::parse(builtin::PITCH_MEDIAN_HZ)
        .unwrap_or_else(|_| unreachable!("valid built-in id"))
}

impl ScriptedAnalyzer {
    /// With a behavior.
    pub fn new(behavior: ScriptedBehavior) -> Self {
        Self { behavior }
    }

    /// Static capabilities: one characteristic, labelled scripted.
    pub fn describe() -> VoiceCapabilities {
        VoiceCapabilities {
            adapter: SCRIPTED_ANALYZER_ID.into(),
            version: "1.0.0".into(),
            implementation: ImplementationKind::Scripted,
            locality: VoiceLocality::InProcess,
            deterministic: true,
            operations: [VoiceOperation::Analyze, VoiceOperation::Characterize]
                .into_iter()
                .collect(),
            characteristics: vec![pitch_id()],
            representation_kinds: Vec::new(),
            comparison_methods: Vec::new(),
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

impl VoiceAnalyzer for ScriptedAnalyzer {
    fn capabilities(&self) -> VoiceCapabilities {
        Self::describe()
    }

    fn analyze(
        &mut self,
        inputs: &AnalysisInputs<'_>,
        budget: &Budget,
    ) -> Result<VoiceCharacterization, AnalyzerError> {
        let conditions = MeasurementConditions {
            speech_ms: inputs.quality.speech_ms,
            sample_rate: inputs.features.sample_rate,
            snr_db: None,
        };
        let one = |id: CharacteristicId, value: f64| Characteristic {
            id,
            value: CharacteristicValue::Measured {
                value,
                unit: CharacteristicUnit::Hz,
            },
            conditions,
        };
        let mut provenance = VoiceProvenance {
            adapter: SCRIPTED_ANALYZER_ID.into(),
            version: "1.0.0".into(),
            implementation: ImplementationKind::Scripted,
            locality: VoiceLocality::InProcess,
            config_fingerprint: inputs.config_fingerprint.to_string(),
        };
        let characteristics = match &self.behavior {
            ScriptedBehavior::Succeed(v) => vec![one(pitch_id(), *v)],
            ScriptedBehavior::Fail => {
                return Err(AnalyzerError::Failed(CeError::new(
                    ErrorCategory::Provider,
                    "voice.scripted_failure",
                    "scripted failure",
                )));
            }
            ScriptedBehavior::Delay(d) => {
                let until = std::time::Instant::now() + *d;
                while std::time::Instant::now() < until {
                    budget.check().map_err(AnalyzerError::Interrupted)?;
                    std::thread::sleep(Duration::from_millis(5));
                }
                vec![one(pitch_id(), 100.0)]
            }
            ScriptedBehavior::NonFinite => vec![one(pitch_id(), f64::NAN)],
            ScriptedBehavior::Undeclared => {
                vec![one(
                    CharacteristicId::parse("x.scripted.extra")
                        .unwrap_or_else(|_| unreachable!("valid id")),
                    1.0,
                )]
            }
            ScriptedBehavior::WrongProvenance => {
                provenance.adapter = "ce.voice.dsp".into();
                vec![one(pitch_id(), 100.0)]
            }
            ScriptedBehavior::Panic => panic!("scripted analyzer panic"),
        };
        Ok(VoiceCharacterization {
            schema_version: VOICE_SCHEMA_VERSION,
            characteristics,
            labels: Vec::new(),
            provenance,
        })
    }
}

// ---------------------------------------------------------------- scripted representer and comparator (Phase 8.3)

use ce_core::ids::RepresentationId;
use ce_core::privacy::DataClass;
use ce_core::voice::{
    ComparisonLimitation, ComparisonOutcome, Compatibility, ExtractorSpec, Normalization,
    RepresentationKind, RepresentationMeta, SimilarityKind, SimilarityScore, SimilaritySemantics,
    SourceFormat, VoiceRepresentation, decide_comparison,
};

use crate::representation::Representer;
use crate::similarity::Comparator;

/// Scripted representer id.
pub const SCRIPTED_REPRESENTER_ID: &str = "ce.voice.scripted-representer";
/// Scripted comparator id.
pub const SCRIPTED_COMPARATOR_ID: &str = "ce.voice.scripted-comparator";

/// The scripted representer's extraction fingerprint (its own, distinct
/// from any real representer's).
pub fn scripted_extraction_fingerprint() -> String {
    ce_core::voice::common::fingerprint("ce.voice.scripted-representer.extraction.v1")
}

/// What the scripted representer does. **Scripted: not a real
/// representation.** Its values are whatever the test supplies.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptedRepresentation {
    /// Return these values, L2-normalized, as `acoustic_statistics`.
    Values(Vec<f32>),
    /// Fail with an adapter error.
    Fail,
    /// Return a non-finite value.
    NonFinite,
    /// Declare more dimensions than values.
    WrongDims,
    /// Carry a different extraction fingerprint than declared.
    WrongFingerprint,
    /// Claim to be the real `ce.voice.stats` DSP representer.
    ImpersonateReal,
    /// Omit the source format (Phase 8.5).
    MissingSource,
    /// Declare a source format that differs from the clip's (Phase 8.5).
    WrongSource,
}

/// A scripted representer.
#[derive(Clone, Debug)]
pub struct ScriptedRepresenter {
    /// Behavior.
    pub behavior: ScriptedRepresentation,
}

fn scripted_provenance(adapter: &str) -> VoiceProvenance {
    VoiceProvenance {
        adapter: adapter.into(),
        version: "1.0.0".into(),
        implementation: ImplementationKind::Scripted,
        locality: VoiceLocality::InProcess,
        config_fingerprint: String::new(),
    }
}

fn scripted_caps(adapter: &str, op: VoiceOperation) -> VoiceCapabilities {
    VoiceCapabilities {
        adapter: adapter.into(),
        version: "1.0.0".into(),
        implementation: ImplementationKind::Scripted,
        locality: VoiceLocality::InProcess,
        deterministic: true,
        operations: [op].into_iter().collect(),
        characteristics: Vec::new(),
        representation_kinds: vec![RepresentationKind::AcousticStatistics],
        comparison_methods: if op == VoiceOperation::Compare {
            vec!["scripted".into()]
        } else {
            Vec::new()
        },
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

impl ScriptedRepresenter {
    /// With a behavior.
    pub fn new(behavior: ScriptedRepresentation) -> Self {
        Self { behavior }
    }

    /// Capabilities (labelled scripted).
    pub fn describe() -> VoiceCapabilities {
        scripted_caps(
            SCRIPTED_REPRESENTER_ID,
            VoiceOperation::ExtractRepresentation,
        )
    }

    /// The extractor descriptor the scripted comparator recognizes (Phase
    /// 8.5). Its dimensions are whatever the test supplies, hence `dims:
    /// None`. That is acceptable for a test double only.
    pub fn spec() -> ExtractorSpec {
        ExtractorSpec {
            adapter: SCRIPTED_REPRESENTER_ID.into(),
            version: "1.0.0".into(),
            implementation: ImplementationKind::Scripted,
            kind: RepresentationKind::AcousticStatistics,
            normalization: Normalization::L2,
            extraction_fingerprint: scripted_extraction_fingerprint(),
            dims: None,
            min_sample_rate_hz: ce_core::voice::SOURCE_RATE_MIN_HZ,
        }
    }

    /// A scripted representation of `values` from audio of format `source`
    /// (for isolated contract tests).
    pub fn representation(
        id: RepresentationId,
        values: &[f32],
        source_speech_ms: u32,
        source: SourceFormat,
    ) -> VoiceRepresentation {
        let norm = values
            .iter()
            .map(|v| f64::from(*v).powi(2))
            .sum::<f64>()
            .sqrt();
        let values: Vec<f32> = if norm > 0.0 && norm.is_finite() {
            values
                .iter()
                .map(|v| (f64::from(*v) / norm) as f32)
                .collect()
        } else {
            values.to_vec()
        };
        VoiceRepresentation {
            id,
            meta: RepresentationMeta {
                schema_version: VOICE_SCHEMA_VERSION,
                kind: RepresentationKind::AcousticStatistics,
                dims: values.len() as u32,
                normalization: Normalization::L2,
                provenance: scripted_provenance(SCRIPTED_REPRESENTER_ID),
                source_speech_ms,
                quality: None,
                data_class: DataClass::Biometric,
                extraction_fingerprint: scripted_extraction_fingerprint(),
                source: Some(source),
            },
            values,
        }
    }
}

impl Representer for ScriptedRepresenter {
    fn capabilities(&self) -> VoiceCapabilities {
        Self::describe()
    }

    fn extraction_fingerprint(&self) -> String {
        scripted_extraction_fingerprint()
    }

    fn extract(
        &mut self,
        inputs: &AnalysisInputs<'_>,
        id: RepresentationId,
    ) -> Result<VoiceRepresentation, CeError> {
        let ms = inputs.quality.speech_ms;
        let source = SourceFormat::of_clip(&inputs.clip.format);
        let base = || Self::representation(id, &[1.0, 2.0, 3.0, 4.0], ms, source);
        Ok(match &self.behavior {
            ScriptedRepresentation::Values(v) => Self::representation(id, v, ms, source),
            ScriptedRepresentation::Fail => {
                return Err(CeError::new(
                    ErrorCategory::Provider,
                    "voice.scripted_failure",
                    "scripted failure",
                ));
            }
            ScriptedRepresentation::NonFinite => {
                let mut r = base();
                r.values[0] = f32::NAN;
                r
            }
            ScriptedRepresentation::WrongDims => {
                let mut r = base();
                r.meta.dims += 1;
                r
            }
            ScriptedRepresentation::WrongFingerprint => {
                let mut r = base();
                r.meta.extraction_fingerprint = "0000000000000000".into();
                r
            }
            ScriptedRepresentation::MissingSource => {
                let mut r = base();
                r.meta.source = None;
                r
            }
            ScriptedRepresentation::WrongSource => {
                let mut r = base();
                r.meta.source = Some(SourceFormat {
                    sample_rate_hz: if source.sample_rate_hz == 48_000 {
                        16_000
                    } else {
                        48_000
                    },
                    layout: source.layout,
                });
                r
            }
            ScriptedRepresentation::ImpersonateReal => {
                let mut r = base();
                r.meta.provenance.adapter = crate::representation::STATS_REPRESENTER_ID.into();
                r.meta.provenance.implementation = ImplementationKind::Dsp;
                r
            }
        })
    }
}

/// What the scripted comparator does. **Scripted: the score is supplied by
/// the test, not computed.**
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScriptedComparison {
    /// Return this score (after the usual validation and compatibility).
    Score(f32),
    /// Fail.
    Fail,
    /// Return a score that claims calibration (invalid).
    ClaimCalibrated,
}

/// A scripted comparator.
#[derive(Clone, Copy, Debug)]
pub struct ScriptedComparator {
    /// Behavior.
    pub behavior: ScriptedComparison,
}

impl ScriptedComparator {
    /// Capabilities (labelled scripted).
    pub fn describe() -> VoiceCapabilities {
        scripted_caps(SCRIPTED_COMPARATOR_ID, VoiceOperation::Compare)
    }
}

impl Comparator for ScriptedComparator {
    fn capabilities(&self) -> VoiceCapabilities {
        Self::describe()
    }

    fn decide(
        &self,
        a: &RepresentationMeta,
        b: &RepresentationMeta,
        max_dims: u32,
    ) -> Result<Compatibility, CeError> {
        decide_comparison(a, b, &[ScriptedRepresenter::spec()], max_dims)
    }

    fn compare(
        &self,
        a: &VoiceRepresentation,
        b: &VoiceRepresentation,
        max_dims: u32,
    ) -> Result<ComparisonOutcome, CeError> {
        // Metadata first (Phase 8.5): a refused pair's values are never read.
        let c = self.decide(&a.meta, &b.meta, max_dims)?;
        if c != Compatibility::Compatible {
            return Ok(ComparisonOutcome::Refused { compatibility: c });
        }
        a.validate(max_dims)?;
        b.validate(max_dims)?;
        let (value, calibrated) = match self.behavior {
            ScriptedComparison::Score(v) => (v, false),
            ScriptedComparison::Fail => {
                return Err(CeError::new(
                    ErrorCategory::Provider,
                    "voice.scripted_failure",
                    "scripted failure",
                ));
            }
            ScriptedComparison::ClaimCalibrated => (0.5, true),
        };
        let outcome = ComparisonOutcome::Compared {
            kind: SimilarityKind::Acoustic,
            score: SimilarityScore {
                value,
                semantics: SimilaritySemantics::UncalibratedMeasure,
                calibrated,
            },
            method: "scripted".into(),
            limitations: vec![
                ComparisonLimitation::Uncalibrated,
                ComparisonLimitation::NotIdentityVerification,
            ],
            provenance: scripted_provenance(SCRIPTED_COMPARATOR_ID),
        };
        // The contract check applies to scripted output too.
        outcome.validate()?;
        Ok(outcome)
    }
}
