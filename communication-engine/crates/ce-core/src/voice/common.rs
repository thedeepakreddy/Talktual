//! Shared voice contract pieces: schema version, subject references,
//! confidence, locality, provenance, error codes and the non-cryptographic
//! fingerprint.

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::intel::ScoreSemantics;

/// Version of the voice contract schema. Bumped on any incompatible change;
/// data with another version is rejected (`voice.unsupported_version`), never
/// silently migrated.
pub const VOICE_SCHEMA_VERSION: u32 = 1;

/// Stable error codes of the voice subsystem.
pub mod codes {
    /// Configuration value out of range.
    pub const CONFIG_INVALID: &str = "config.voice_invalid";
    /// A request is malformed (bad audio, bounds, ids).
    pub const INPUT_INVALID: &str = "voice.input_invalid";
    /// Data of an unsupported schema version.
    pub const UNSUPPORTED_VERSION: &str = "voice.unsupported_version";
    /// The operation is not authorized (grant, consent or status).
    pub const NOT_AUTHORIZED: &str = "voice.not_authorized";
    /// The adapter does not declare this capability.
    pub const UNSUPPORTED: &str = "voice.unsupported";
    /// Two representations cannot be compared.
    pub const INCOMPATIBLE: &str = "voice.incompatible_representations";
    /// Two characterizations cannot be compared or merged (Phase 8.3).
    pub const CHARACTERIZATION_INCOMPATIBLE: &str = "voice.incompatible_characterizations";
    /// A representation is malformed.
    pub const REPRESENTATION_INVALID: &str = "voice.representation_invalid";
    /// An illegal lifecycle transition was requested.
    pub const INVALID_TRANSITION: &str = "voice.invalid_transition";
    /// A characteristic id names a prohibited (sensitive) inference.
    pub const PROHIBITED_CHARACTERISTIC: &str = "voice.prohibited_characteristic";
    /// Persistent storage is not approved in this phase.
    pub const PERSISTENCE_NOT_APPROVED: &str = "voice.persistence_not_approved";
    /// A bounded resource is exhausted.
    pub const CAPACITY_EXHAUSTED: &str = "voice.capacity_exhausted";
    /// Profile data failed its integrity check.
    pub const INTEGRITY_MISMATCH: &str = "voice.integrity_mismatch";
    /// The profile does not exist, was erased, belongs to another subject or
    /// is being erased. One code for all of these, so ids cannot be probed
    /// (Phase 8.4; the audit record keeps the precise reason).
    pub const PROFILE_UNAVAILABLE: &str = "voice.profile_unavailable";
    /// The enrollment does not exist, has ended or belongs to another
    /// subject (Phase 8.4).
    pub const ENROLLMENT_UNAVAILABLE: &str = "voice.enrollment_unavailable";
    /// The profile changed since the caller read it (Phase 8.4).
    pub const VERSION_CONFLICT: &str = "voice.version_conflict";
    /// Scripted or synthetic data cannot become real biometric data
    /// (Phase 8.4).
    pub const TEST_DATA_REFUSED: &str = "voice.test_data_refused";
    /// A store operation failed; nothing was reported as done (Phase 8.4).
    pub const STORE_FAILED: &str = "voice.store_failed";
    /// The operation was cancelled (Phase 8.4).
    pub const CANCELLED: &str = "voice.cancelled";
    /// The deadline passed (Phase 8.4).
    pub const DEADLINE_EXCEEDED: &str = "voice.deadline_exceeded";
}

/// An opaque, host-defined reference to the person whose voice is concerned.
/// Never a name, phone number, e-mail or other raw personal identifier; CE
/// cannot check that, so the host is responsible for it (documented).
/// Same notion as `ErasureScope::Subject::subject_ref`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SubjectRef(String);

impl SubjectRef {
    /// Most characters.
    pub const MAX_LEN: usize = 128;

    /// Validate: 1..=128 chars of `[A-Za-z0-9._:-]`, which excludes spaces,
    /// `@` and `+` so e-mail addresses and phone numbers do not fit.
    pub fn parse(s: &str) -> Result<Self, CeError> {
        if s.is_empty()
            || s.len() > Self::MAX_LEN
            || !s
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "subject reference must be 1..=128 chars of [A-Za-z0-9._:-]",
            ));
        }
        Ok(Self(s.to_string()))
    }

    /// The reference.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SubjectRef {
    type Error = CeError;
    fn try_from(s: String) -> Result<Self, CeError> {
        Self::parse(&s)
    }
}

impl From<SubjectRef> for String {
    fn from(s: SubjectRef) -> String {
        s.0
    }
}

/// A confidence value with declared semantics. **Never calibrated** in
/// Phase 8 (no calibration evidence exists); `calibrated: true` is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Confidence {
    /// Value in [0, 1].
    pub value: f32,
    /// What the value means.
    pub semantics: ScoreSemantics,
    /// Must be false in Phase 8.
    pub calibrated: bool,
}

impl Confidence {
    /// A heuristic (uncalibrated) confidence.
    pub fn heuristic(value: f32) -> Self {
        Self {
            value,
            semantics: ScoreSemantics::HeuristicConfidence,
            calibrated: false,
        }
    }

    /// Finite, in [0, 1], not claiming calibration.
    pub fn validate(&self) -> Result<(), CeError> {
        if !self.value.is_finite() || !(0.0..=1.0).contains(&self.value) {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "confidence must be finite and in [0, 1]",
            ));
        }
        if self.calibrated || self.semantics == ScoreSemantics::CalibratedProbability {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "calibrated confidence is not supported without calibration evidence",
            ));
        }
        Ok(())
    }
}

/// Where an adapter runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceLocality {
    /// Inside the CE process.
    InProcess,
    /// Another local process.
    LocalService,
    /// A remote service (voice data would leave the device).
    Remote,
}

/// Whether an implementation is real or a test double. Test doubles must
/// never be presented as real model or DSP capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImplementationKind {
    /// Deterministic signal processing (no model).
    Dsp,
    /// A machine-learning model.
    Model,
    /// A remote provider.
    Provider,
    /// Scripted / fake test double.
    Scripted,
}

/// Which implementation produced something, and how.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceProvenance {
    /// Adapter id.
    pub adapter: String,
    /// Adapter version.
    pub version: String,
    /// Real or scripted.
    pub implementation: ImplementationKind,
    /// Where it ran.
    pub locality: VoiceLocality,
    /// `VoiceSettings::fingerprint` (or adapter config fingerprint).
    pub config_fingerprint: String,
}

impl VoiceProvenance {
    /// Bounded, well-formed identifiers.
    pub fn validate(&self) -> Result<(), CeError> {
        if !adapter_id_ok(&self.adapter) || self.version.is_empty() || self.version.len() > 32 {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "provenance adapter id or version is malformed",
            ));
        }
        Ok(())
    }
}

/// Adapter ids: 1..=64 chars of `[a-z0-9._-]`.
pub fn adapter_id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}

/// Name of the fingerprint algorithm used by voice contracts.
pub const FINGERPRINT_ALGORITHM: &str = "fnv1a64";

/// A **non-cryptographic** FNV-1a 64-bit fingerprint (16 hex digits).
///
/// It detects accidental corruption and identifies configurations for
/// replay. It does **not** detect deliberate tampering, is not collision
/// resistant, and must never be used as a security or authentication
/// mechanism (decision D7 in `phase-8-plan.md`).
pub fn fingerprint(s: &str) -> String {
    crate::speech::config::fnv(s)
}
