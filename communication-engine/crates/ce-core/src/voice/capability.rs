//! Voice adapter capabilities (Phase 8): what an adapter actually does.
//!
//! An adapter must not advertise an operation it does not implement.
//! [`VoiceCapabilities::validate`] enforces internal honesty:
//! * operations need their details declared;
//! * scripted adapters are labelled;
//! * nothing claims identity verification or real creation without being
//!   a model or provider.
//!
//! The runtime refuses operations an adapter does not declare.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::privacy::ConsentPurpose;

use super::characteristic::CharacteristicId;
use super::common::{ImplementationKind, VoiceLocality, adapter_id_ok, codes};
use super::creation::{AdaptationKind, CreationMode};
use super::policy::VoiceScope;
use super::representation::RepresentationKind;

/// Operations an adapter can perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceOperation {
    /// Voice analysis.
    Analyze,
    /// Characteristics.
    Characterize,
    /// Representation extraction.
    ExtractRepresentation,
    /// Similarity comparison.
    Compare,
    /// Identity consistency.
    Consistency,
    /// Identity verification. **No Phase 8 adapter may declare it.**
    VerifyIdentity,
    /// Voice creation.
    Create,
    /// Voice adaptation.
    Adapt,
    /// Voice transformation (conversion). Not available in Phase 8.
    Transform,
}

impl VoiceOperation {
    /// The grant scope the operation needs.
    pub fn scope(self) -> VoiceScope {
        match self {
            VoiceOperation::Analyze => VoiceScope::Analyze,
            VoiceOperation::Characterize => VoiceScope::Characterize,
            VoiceOperation::ExtractRepresentation => VoiceScope::ExtractRepresentation,
            VoiceOperation::Compare => VoiceScope::Compare,
            VoiceOperation::Consistency | VoiceOperation::VerifyIdentity => {
                VoiceScope::VerifyConsistency
            }
            VoiceOperation::Create | VoiceOperation::Transform => VoiceScope::Create,
            VoiceOperation::Adapt => VoiceScope::Adapt,
        }
    }
}

/// Resource needs (declared; the runtime enforces its own limits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ResourceRequirements {
    /// Approximate peak memory per job, KiB (0: negligible).
    pub memory_kib: u64,
    /// Needs an expensive initialization (model load).
    pub requires_init: bool,
    /// Needs a GPU or accelerator.
    pub accelerator: bool,
}

/// Capabilities of one voice adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceCapabilities {
    /// Adapter id.
    pub adapter: String,
    /// Version.
    pub version: String,
    /// Real (DSP / model / provider) or scripted.
    pub implementation: ImplementationKind,
    /// Where it runs.
    pub locality: VoiceLocality,
    /// Same input → same output.
    pub deterministic: bool,
    /// Operations performed.
    pub operations: BTreeSet<VoiceOperation>,
    /// Characteristics produced (`characterize`).
    pub characteristics: Vec<CharacteristicId>,
    /// Representation kinds extracted or compared.
    pub representation_kinds: Vec<RepresentationKind>,
    /// Comparison methods (e.g. `cosine`).
    pub comparison_methods: Vec<String>,
    /// Creation modes (`create`).
    pub creation_modes: Vec<CreationMode>,
    /// Adaptation kinds (`adapt`).
    pub adaptation_kinds: Vec<AdaptationKind>,
    /// Languages relevant to the operation (empty: language-independent).
    pub languages: Vec<String>,
    /// Accepted input sample rates (empty: any within settings).
    pub input_sample_rates: Vec<u32>,
    /// Output formats (creation), e.g. `voice_config`.
    pub output_formats: Vec<String>,
    /// Streaming input supported (no Phase 8 adapter does).
    pub streaming: bool,
    /// Works fully offline.
    pub offline: bool,
    /// Resource needs.
    pub resources: ResourceRequirements,
    /// Session consents required beyond the voice grant (always includes
    /// `voice_profile`; `remote_processing` for remote adapters).
    pub consent_requirements: Vec<ConsentPurpose>,
}

fn dishonest(msg: &'static str) -> CeError {
    CeError::invalid_input(codes::UNSUPPORTED, msg)
}

impl VoiceCapabilities {
    /// Internal honesty of the declaration.
    pub fn validate(&self) -> Result<(), CeError> {
        if !adapter_id_ok(&self.adapter) || self.version.is_empty() || self.version.len() > 32 {
            return Err(dishonest("adapter id or version is malformed"));
        }
        if self.operations.is_empty() {
            return Err(dishonest("an adapter declares at least one operation"));
        }
        let has = |o: VoiceOperation| self.operations.contains(&o);
        if has(VoiceOperation::VerifyIdentity) {
            return Err(dishonest(
                "identity verification is not available in Phase 8",
            ));
        }
        if has(VoiceOperation::Transform) {
            return Err(dishonest(
                "voice transformation is not available in Phase 8",
            ));
        }
        if has(VoiceOperation::Characterize) != !self.characteristics.is_empty() {
            return Err(dishonest("characterize iff characteristics are declared"));
        }
        let needs_kinds = has(VoiceOperation::ExtractRepresentation)
            || has(VoiceOperation::Compare)
            || has(VoiceOperation::Consistency);
        if needs_kinds == self.representation_kinds.is_empty() {
            return Err(dishonest(
                "representation operations iff representation kinds are declared",
            ));
        }
        if has(VoiceOperation::Compare) == self.comparison_methods.is_empty() {
            return Err(dishonest("compare iff comparison methods are declared"));
        }
        if has(VoiceOperation::Create) == self.creation_modes.is_empty() {
            return Err(dishonest("create iff creation modes are declared"));
        }
        if has(VoiceOperation::Adapt) == self.adaptation_kinds.is_empty() {
            return Err(dishonest("adapt iff adaptation kinds are declared"));
        }
        if self
            .representation_kinds
            .contains(&RepresentationKind::IdentityEmbedding)
            && self.implementation == ImplementationKind::Dsp
        {
            return Err(dishonest("DSP cannot produce identity embeddings"));
        }
        if (has(VoiceOperation::Create) || has(VoiceOperation::Adapt))
            && self.implementation == ImplementationKind::Dsp
        {
            return Err(dishonest("DSP adapters do not create or adapt voices"));
        }
        if !self
            .consent_requirements
            .contains(&ConsentPurpose::VoiceProfile)
        {
            return Err(dishonest(
                "voice adapters require the voice_profile consent",
            ));
        }
        if self.locality == VoiceLocality::Remote
            && !self
                .consent_requirements
                .contains(&ConsentPurpose::RemoteProcessing)
        {
            return Err(dishonest(
                "remote adapters require the remote_processing consent",
            ));
        }
        if self.offline && self.locality == VoiceLocality::Remote {
            return Err(dishonest("a remote adapter is not offline"));
        }
        let bounded = self.characteristics.len() <= 256
            && self.representation_kinds.len() <= 8
            && self.comparison_methods.len() <= 8
            && self.languages.len() <= 64
            && self.input_sample_rates.len() <= 16
            && self.output_formats.len() <= 8
            && self
                .comparison_methods
                .iter()
                .chain(&self.output_formats)
                .all(|m| !m.is_empty() && m.len() <= 32);
        if !bounded {
            return Err(dishonest("capability lists are out of bounds"));
        }
        Ok(())
    }

    /// Whether the adapter declares `op`.
    pub fn supports(&self, op: VoiceOperation) -> bool {
        self.operations.contains(&op)
    }

    /// Refuse an undeclared operation (`voice.unsupported`).
    pub fn require(&self, op: VoiceOperation) -> Result<(), CeError> {
        if self.supports(op) {
            Ok(())
        } else {
            Err(CeError::new(
                crate::error::ErrorCategory::CapabilityResolution,
                codes::UNSUPPORTED,
                "the voice adapter does not support this operation",
            )
            .with_context("adapter", self.adapter.clone())
            .with_context("operation", format!("{op:?}")))
        }
    }
}
