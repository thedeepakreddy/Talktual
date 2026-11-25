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
