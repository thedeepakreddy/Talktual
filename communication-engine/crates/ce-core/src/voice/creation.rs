//! Voice creation and adaptation contracts (Phase 8).
//!
//! **Contracts only.** No real voice generation exists in CE: the only
//! creator in Phase 8 is a scripted test adapter. A creation produces a
//! **voice configuration** and, optionally, a reference to an artifact held
//! by the adapter. It never plays audio: speech delivery and playback are
//! Phase 9.
//!
//! Every creation needs the `create` scope on an **active** profile of the
//! same subject (mode `profile_based`), plus the session consent.
//! Unrestricted cloning of arbitrary uploaded audio is not a mode: audio is
//! never a creation input.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::{VoiceArtifactId, VoiceGrantId, VoiceProfileId};
use crate::speech::LanguageTag;

use super::common::{Confidence, VoiceProvenance, codes};

/// Creation modes (capability categories, not permissions).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreationMode {
    /// Select an adapter-provided preset voice.
    Preset,
    /// Configure voice parameters without a profile.
    Parametric,
    /// Derive a voice configuration from an authorized profile.
    ProfileBased,
}

/// Prosody settings (bounded).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProsodySettings {
    /// Speaking-rate factor, 0.5..=2.0. Default 1.0.
    pub rate: f32,
    /// Pitch shift, semitones, -12..=12. Default 0.
    pub pitch_shift_st: f32,
    /// Pitch-range factor, 0.25..=2.0. Default 1.0.
    pub pitch_range: f32,
    /// Energy factor, 0.25..=2.0. Default 1.0.
    pub energy: f32,
}

impl Default for ProsodySettings {
    fn default() -> Self {
        Self {
            rate: 1.0,
            pitch_shift_st: 0.0,
            pitch_range: 1.0,
            energy: 1.0,
        }
    }
}

/// A bounded scalar for provider extensions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum ExtensionValue {
    /// Boolean.
    Bool(bool),
    /// Number.
    Number(f64),
    /// Short text (≤ 64 chars).
    Text(String),
}

/// Typed, bounded voice creation configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceCreationConfig {
    /// Preset id (mode `preset`).
    pub preset: Option<String>,
    /// Speaking style id (adapter-declared).
    pub style: Option<String>,
    /// Prosody.
    pub prosody: ProsodySettings,
    /// Target language.
    pub language: Option<LanguageTag>,
    /// Provider extensions: ≤ 16 keys of the form `x.<adapter>.<name>`.
    pub extensions: BTreeMap<String, ExtensionValue>,
}

fn ext_key_ok(k: &str) -> bool {
    let parts: Vec<&str> = k.split('.').collect();
    k.len() <= 64
        && parts.len() >= 3
        && parts[0] == "x"
        && parts[1..].iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c))
        })
}

fn short_id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}

impl VoiceCreationConfig {
    /// Bounds and mode consistency.
    pub fn validate(&self, mode: CreationMode) -> Result<(), CeError> {
        let p = &self.prosody;
        let finite = [p.rate, p.pitch_shift_st, p.pitch_range, p.energy]
            .iter()
            .all(|v| v.is_finite());
        let ranges = (0.5..=2.0).contains(&p.rate)
            && (-12.0..=12.0).contains(&p.pitch_shift_st)
            && (0.25..=2.0).contains(&p.pitch_range)
            && (0.25..=2.0).contains(&p.energy);
        let ids = self.preset.as_deref().is_none_or(short_id_ok)
            && self.style.as_deref().is_none_or(short_id_ok);
        let ext = self.extensions.len() <= 16
            && self.extensions.iter().all(|(k, v)| {
                ext_key_ok(k)
                    && match v {
                        ExtensionValue::Number(n) => n.is_finite(),
                        ExtensionValue::Text(t) => {
                            t.chars().count() <= 64 && !t.chars().any(char::is_control)
                        }
                        ExtensionValue::Bool(_) => true,
                    }
            });
        let mode_ok = match mode {
            CreationMode::Preset => self.preset.is_some(),
            CreationMode::Parametric | CreationMode::ProfileBased => self.preset.is_none(),
        };
        if !(finite && ranges && ids && ext && mode_ok) {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "voice creation configuration is invalid",
            ));
        }
        Ok(())
    }
}

/// A creation request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreationRequest {
    /// Mode.
    pub mode: CreationMode,
    /// Profile (required for and only for `profile_based`).
    pub profile: Option<VoiceProfileId>,
    /// Grant with the `create` scope.
    pub grant: VoiceGrantId,
    /// Configuration.
    pub config: VoiceCreationConfig,
    /// Creator id (`None`: default).
    pub creator: Option<String>,
}

impl CreationRequest {
    /// Profile presence matches the mode; config valid.
    pub fn validate(&self) -> Result<(), CeError> {
        let profile_ok = (self.mode == CreationMode::ProfileBased) == self.profile.is_some();
        if !profile_ok
            || self
                .creator
                .as_deref()
                .is_some_and(|c| !super::common::adapter_id_ok(c))
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "creation request is inconsistent with its mode",
            ));
        }
        self.config.validate(self.mode)
    }
}

/// A reference to an artifact held by the creator (e.g. a voice model
/// handle). Never audio for playback in Phase 8.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    /// Id.
    pub id: VoiceArtifactId,
    /// Adapter holding it.
    pub adapter: String,
    /// Expires with the session or TTL; never persisted.
    pub transient: bool,
}

/// A creation result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreationResult {
    /// Mode.
    pub mode: CreationMode,
    /// Resolved configuration.
    pub config: VoiceCreationConfig,
    /// Artifact, if the creator produced one.
    pub artifact: Option<ArtifactRef>,
    /// Quality estimate, when the creator reports one (uncalibrated).
    pub quality: Option<Confidence>,
    /// Provenance (says whether the creator is scripted).
    pub provenance: VoiceProvenance,
    /// Source profile.
    pub profile: Option<VoiceProfileId>,
}

impl CreationResult {
    /// Config, quality, provenance valid; transient artifacts only.
    pub fn validate(&self) -> Result<(), CeError> {
        self.config.validate(self.mode)?;
        if let Some(q) = &self.quality {
            q.validate()?;
        }
        if self.artifact.as_ref().is_some_and(|a| !a.transient) {
            return Err(CeError::new(
                crate::error::ErrorCategory::Unauthorized,
                codes::PERSISTENCE_NOT_APPROVED,
                "creation artifacts must be transient",
            ));
        }
        self.provenance.validate()
    }
}

/// Adaptation kinds (contracts only; no implementation in Phase 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdaptationKind {
    /// Condition a configuration on a profile's characteristics.
    ProfileConditioned,
    /// Adapt style.
    Style,
    /// Adapt characteristics (pitch, rate…).
    Characteristic,
}

/// An adaptation request (contract only). Training and fine-tuning are not
/// adaptation kinds and are not authorized.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdaptationRequest {
    /// Kind.
    pub kind: AdaptationKind,
    /// Profile.
    pub profile: VoiceProfileId,
    /// Grant with the `adapt` scope.
    pub grant: VoiceGrantId,
    /// Target configuration.
    pub config: VoiceCreationConfig,
}
