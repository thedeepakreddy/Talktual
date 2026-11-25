//! Voice characteristics (Phase 8).
//!
//! A characteristic is an **acoustic measurement or estimate** with its unit,
//! confidence, measurement conditions and provenance. The set is an
//! extensible registry of namespaced ids, not a fixed label list.
//!
//! **Boundaries.**
//! * Measured and estimated values are distinguished from unavailable and
//!   unsupported ones.
//! * Descriptive labels (subjective, e.g. "breathy") are a separate type,
//!   [`DescriptiveLabel`], and never masquerade as measurements.
//! * **Prohibited inferences**: ids in sensitive namespaces (gender, sex, age,
//!   ethnicity, race, nationality, accent origin, health, emotion, mood,
//!   personality, sexuality, religion) are rejected by validation. CE does
//!   not infer sensitive personal characteristics from voice.
//! * Identity is not a characteristic: identity-related data lives only in
//!   representations ([`super::representation`]).

use serde::{Deserialize, Serialize};

use crate::error::CeError;

use super::common::{Confidence, VoiceProvenance, codes};

/// Namespaces that may never name a characteristic or label.
pub const PROHIBITED_NAMESPACES: [&str; 16] = [
    "gender",
    "sex",
    "age",
    "ethnicity",
    "race",
    "nationality",
    "accent_origin",
    "health",
    "medical",
    "emotion",
    "mood",
    "personality",
    "sexuality",
    "religion",
    "disability",
    "identity",
];

/// Characteristic ids built into the contract (adapters may add others in
/// their own namespace, e.g. `x.vendor.feature`).
pub mod builtin {
    /// Median fundamental frequency of voiced frames, Hz.
    pub const PITCH_MEDIAN_HZ: &str = "pitch.median_hz";
    /// 10th–90th percentile range of f0, semitones.
    pub const PITCH_RANGE_ST: &str = "pitch.range_st";
    /// Frame-to-frame f0 variation (lower = steadier), semitones.
    pub const PITCH_STABILITY_ST: &str = "pitch.stability_st";
    /// Share of frames judged voiced, 0..1.
    pub const VOICED_RATIO: &str = "pitch.voiced_ratio";
    /// Mean level of speech frames, dBFS.
    pub const ENERGY_MEAN_DBFS: &str = "energy.mean_dbfs";
    /// 10th–90th percentile level range of speech frames, dB.
    pub const ENERGY_RANGE_DB: &str = "energy.range_db";
    /// Mean spectral centroid of voiced frames, Hz.
    pub const SPECTRAL_CENTROID_HZ: &str = "spectral.centroid_hz";
    /// Spectral tilt (regression slope of the log spectrum), dB/octave.
    pub const SPECTRAL_TILT_DB_OCT: &str = "spectral.tilt_db_per_octave";
    /// Frequency below which 85 % of the spectral energy lies, Hz.
    pub const SPECTRAL_ROLLOFF_HZ: &str = "spectral.rolloff_hz";
    /// Harmonic-to-noise ratio estimate, dB.
    pub const HNR_DB: &str = "quality.hnr_db";
    /// Energy-peak rate, a **proxy** for syllable rate (not words), 1/s.
    pub const RATE_PROXY_PER_S: &str = "prosody.energy_peak_rate_per_s";

    /// All built-in ids.
    pub const ALL: [&str; 11] = [
        PITCH_MEDIAN_HZ,
        PITCH_RANGE_ST,
        PITCH_STABILITY_ST,
        VOICED_RATIO,
        ENERGY_MEAN_DBFS,
        ENERGY_RANGE_DB,
        SPECTRAL_CENTROID_HZ,
        SPECTRAL_TILT_DB_OCT,
        SPECTRAL_ROLLOFF_HZ,
        HNR_DB,
        RATE_PROXY_PER_S,
    ];
}

/// A characteristic id: dot-namespaced, `[a-z0-9_]` segments, 3..=64 chars,
/// not in a prohibited namespace.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CharacteristicId(String);

fn prohibited(s: &str) -> bool {
    s.split('.').any(|seg| {
        PROHIBITED_NAMESPACES
            .iter()
            .any(|p| seg == *p || seg.starts_with(&format!("{p}_")))
    })
}

fn well_formed(s: &str) -> bool {
    let segs: Vec<&str> = s.split('.').collect();
    (3..=64).contains(&s.len())
        && segs.len() >= 2
        && segs.iter().all(|g| {
            !g.is_empty()
                && g.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && g.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

impl CharacteristicId {
    /// Parse and validate.
    pub fn parse(s: &str) -> Result<Self, CeError> {
        if !well_formed(s) {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "characteristic id must be dot-namespaced [a-z0-9_] segments, 3..=64 chars",
            ));
        }
        if prohibited(s) {
            return Err(CeError::invalid_input(
                codes::PROHIBITED_CHARACTERISTIC,
                "characteristic names a prohibited sensitive inference",
            ));
        }
        Ok(Self(s.to_string()))
    }

    /// The id.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether it is one of [`builtin::ALL`].
    pub fn is_builtin(&self) -> bool {
        builtin::ALL.contains(&self.0.as_str())
    }
}

impl TryFrom<String> for CharacteristicId {
    type Error = CeError;
    fn try_from(s: String) -> Result<Self, CeError> {
        Self::parse(&s)
    }
}

impl From<CharacteristicId> for String {
    fn from(c: CharacteristicId) -> String {
        c.0
    }
}

/// Unit of a characteristic value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacteristicUnit {
    /// Hertz.
    Hz,
    /// Semitones.
    Semitones,
    /// Decibels relative to full scale.
    Dbfs,
    /// Decibels (a ratio).
    Db,
    /// Decibels per octave.
    DbPerOctave,
    /// Events per second.
    PerSecond,
    /// A ratio in [0, 1].
    Ratio,
}

/// Why a value is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    /// Not enough speech (or voiced speech) to measure.
    InsufficientSpeech,
    /// The signal is too noisy.
    TooNoisy,
    /// Clipping corrupts the measurement.
    Clipped,
    /// The analyzer failed for this characteristic.
    AnalyzerFailed,
    /// The deadline expired before it was computed (partial result).
    DeadlineExceeded,
}

/// The value of one characteristic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum CharacteristicValue {
    /// Computed directly from the signal by a defined method.
    Measured {
        /// Value.
        value: f64,
        /// Unit.
        unit: CharacteristicUnit,
    },
    /// An estimate (indirect method or proxy) with a confidence.
    Estimated {
        /// Value.
        value: f64,
        /// Unit.
        unit: CharacteristicUnit,
        /// Confidence (uncalibrated).
        confidence: Confidence,
    },
    /// Supported, but not computable for this input.
    Unavailable {
        /// Why.
        reason: UnavailableReason,
    },
    /// The analyzer does not support this characteristic.
    Unsupported,
}

/// Conditions under which a characteristic was measured.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeasurementConditions {
    /// Speech analysed, ms.
    pub speech_ms: u32,
    /// Sample rate analysed, Hz.
    pub sample_rate: u32,
    /// Estimated SNR, dB (if known).
    pub snr_db: Option<f32>,
}

/// One characteristic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Characteristic {
    /// Id.
    pub id: CharacteristicId,
    /// Value.
    pub value: CharacteristicValue,
    /// Conditions.
    pub conditions: MeasurementConditions,
}

impl Characteristic {
    /// Finite value, ratio units in [0, 1], valid confidence.
    pub fn validate(&self) -> Result<(), CeError> {
        let check = |v: f64, u: CharacteristicUnit| {
            v.is_finite() && (u != CharacteristicUnit::Ratio || (0.0..=1.0).contains(&v))
        };
        let ok = match &self.value {
            CharacteristicValue::Measured { value, unit } => check(*value, *unit),
            CharacteristicValue::Estimated {
                value,
                unit,
                confidence,
            } => check(*value, *unit) && confidence.validate().is_ok(),
            CharacteristicValue::Unavailable { .. } | CharacteristicValue::Unsupported => true,
        };
        if !ok {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "characteristic value is not finite, out of range or has an invalid confidence",
            ));
        }
        Ok(())
    }
}

/// Where a descriptive (subjective) label came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelSource {
    /// Supplied by the host or user.
    HostProvided,
    /// Proposed by an adapter (an opinion, not a measurement).
    AdapterSuggested,
}

/// A subjective descriptive label. Never a measurement; never a prohibited
/// inference. CE ships no labeller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DescriptiveLabel {
    /// Label id (same rules as [`CharacteristicId`]).
    pub label: CharacteristicId,
    /// Source.
    pub source: LabelSource,
    /// Confidence, when an adapter suggested it.
    pub confidence: Option<Confidence>,
}

/// A characterization: an analyzer's characteristics for one analysis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceCharacterization {
    /// Schema version.
    pub schema_version: u32,
    /// Characteristics (each id at most once).
    pub characteristics: Vec<Characteristic>,
    /// Descriptive labels (none from built-in adapters).
    pub labels: Vec<DescriptiveLabel>,
    /// Who produced it.
    pub provenance: VoiceProvenance,
}

impl VoiceCharacterization {
    /// Most characteristics in one characterization.
    pub const MAX_CHARACTERISTICS: usize = 256;

    /// Version, bounds, uniqueness and every value.
    pub fn validate(&self) -> Result<(), CeError> {
        if self.schema_version != super::VOICE_SCHEMA_VERSION {
            return Err(CeError::invalid_input(
                codes::UNSUPPORTED_VERSION,
                "unsupported voice schema version",
            ));
        }
        if self.characteristics.len() > Self::MAX_CHARACTERISTICS
            || self.labels.len() > Self::MAX_CHARACTERISTICS
        {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "too many characteristics or labels",
            ));
        }
        for (i, c) in self.characteristics.iter().enumerate() {
            c.validate()?;
            if self.characteristics[..i].iter().any(|o| o.id == c.id) {
                return Err(CeError::invalid_input(
                    codes::INPUT_INVALID,
                    "duplicate characteristic id",
                ));
            }
        }
        for l in &self.labels {
            if let Some(c) = &l.confidence {
                c.validate()?;
            }
        }
        self.provenance.validate()
    }

    /// The characteristic with this id.
    pub fn get(&self, id: &str) -> Option<&Characteristic> {
        self.characteristics.iter().find(|c| c.id.as_str() == id)
    }
}
