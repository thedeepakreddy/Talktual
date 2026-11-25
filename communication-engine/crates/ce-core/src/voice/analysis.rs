//! Voice analysis requests and results (Phase 8).
//!
//! Input is a bounded clip of CE [`AudioBlock`]s (the Phase 2 contract,
//! reused rather than redefined) plus provenance. Results distinguish
//! complete, partial and rejected analysis, and carry the input quality
//! assessment that decided eligibility.

use serde::{Deserialize, Serialize};

use crate::audio::frame::{AudioBlock, frames_to_duration};
use crate::error::CeError;
use crate::ids::{AudioStreamId, SessionId, VoiceAnalysisId, VoiceGrantId};
use crate::time::MonotonicTime;

use super::characteristic::{CharacteristicId, VoiceCharacterization};
use super::common::{SubjectRef, codes};
use super::config::VoiceInputLimits;
use super::representation::RepresentationKind;

/// Where the audio came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "source")]
pub enum InputSource {
    /// A clip supplied by the host.
    HostClip,
    /// Copied from a CE capture stream by the host.
    CaptureStream {
        /// Stream.
        stream: AudioStreamId,
    },
    /// Synthetic test signal (evaluation only).
    Synthetic,
}

/// Provenance of analysis input.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputProvenance {
    /// Source.
    pub source: InputSource,
    /// Session the operation belongs to (its consents apply).
    pub session: SessionId,
}

/// What to compute.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct AnalysisOptions {
    /// Characteristics wanted (empty: everything the analyzer supports).
    pub characteristics: Vec<CharacteristicId>,
    /// Representation kinds to extract too (needs the
    /// `extract_representation` scope).
    pub representations: Vec<RepresentationKind>,
    /// Analyzer id (`None`: the default analyzer).
    pub analyzer: Option<String>,
}

/// A voice analysis request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalysisRequest {
    /// Subject whose voice this is.
    pub subject: SubjectRef,
    /// Grant authorizing the operation.
    pub grant: VoiceGrantId,
    /// Provenance.
    pub provenance: InputProvenance,
    /// Audio: contiguous blocks of one format. **Biometric** data: never
    /// logged, never kept after the job.
    pub audio: Vec<AudioBlock>,
    /// Options.
    pub options: AnalysisOptions,
}

/// Summary of a validated clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipFormat {
    /// Sample rate, Hz.
    pub sample_rate: u32,
    /// Channels.
    pub channels: u16,
    /// Frames.
    pub frames: u64,
    /// Duration, ms.
    pub duration_ms: u32,
}

fn invalid(msg: &'static str) -> CeError {
    CeError::invalid_input(codes::INPUT_INVALID, msg)
}

impl AnalysisRequest {
    /// Validate shape and bounds (not authorization, not quality):
    /// non-empty, one format, a layout agreeing with the channel count
    /// (Phase 8.5), sample counts matching metadata, finite samples in
    /// [-1, 1] (+ small headroom), rate and channels within
    /// limits, total duration ≤ `max_clip_ms`, bounded option lists.
    pub fn validate(&self, limits: &VoiceInputLimits) -> Result<ClipFormat, CeError> {
        let first = self
            .audio
            .first()
            .ok_or_else(|| invalid("analysis audio is empty"))?;
        let rate = first.meta.sample_rate;
        let channels = first.meta.channels;
        if !(limits.min_sample_rate..=limits.max_sample_rate).contains(&rate) {
            return Err(invalid("sample rate outside the accepted range"));
        }
        if channels == 0 || channels > limits.max_channels {
            return Err(invalid("channel count outside the accepted range"));
        }
        let mut frames: u64 = 0;
        for b in &self.audio {
            if b.meta.sample_rate != rate || b.meta.channels != channels {
                return Err(invalid("all blocks must share one format"));
            }
            // The layout must agree with the channel count (Phase 8.5):
            // contradictory channel metadata is refused, never ignored.
            if b.meta.layout != crate::audio::ChannelLayout::from_channels(channels) {
                return Err(invalid("block layout contradicts its channel count"));
            }
            if b.samples.len() as u64 != u64::from(b.meta.frames) * u64::from(channels) {
                return Err(invalid("block sample count does not match its metadata"));
            }
            if b.samples.iter().any(|s| !s.is_finite() || s.abs() > 1.5) {
                return Err(invalid("samples must be finite and within [-1.5, 1.5]"));
            }
            frames += u64::from(b.meta.frames);
        }
        let ms = frames_to_duration(frames, rate).as_millis();
        if frames == 0 || ms > u128::from(limits.max_clip_ms) {
            return Err(invalid("clip is empty or longer than max_clip_ms"));
        }
        if self.options.characteristics.len() > 64 || self.options.representations.len() > 8 {
            return Err(invalid(
                "too many requested characteristics or representations",
            ));
        }
        if let Some(a) = &self.options.analyzer {
            if !super::common::adapter_id_ok(a) {
                return Err(invalid("analyzer id is malformed"));
            }
        }
        Ok(ClipFormat {
            sample_rate: rate,
            channels,
            frames,
            duration_ms: ms as u32,
        })
    }
}

/// Why input quality is limited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityIssue {
    /// Less speech than `min_speech_ms`.
    InsufficientSpeech,
    /// Essentially silent.
    Silence,
    /// Low SNR.
    Noisy,
    /// Clipping.
    Clipping,
    /// Sample rate below what the analyzer needs.
    LowSampleRate,
}

/// Verdict on input quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityVerdict {
    /// Fit for analysis.
    Usable,
    /// Analysable with reduced confidence.
    Marginal,
    /// Not analysable.
    Unusable,
}

/// Input quality assessment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputQuality {
    /// Verdict.
    pub verdict: QualityVerdict,
    /// Issues found (sorted, unique).
    pub issues: Vec<QualityIssue>,
    /// Detected speech, ms.
    pub speech_ms: u32,
    /// Total audio, ms.
    pub total_ms: u32,
    /// Estimated SNR, dB.
    pub snr_db: Option<f32>,
    /// Share of clipped samples, 0..1.
    pub clipped_ratio: f32,
}

impl InputQuality {
    /// Consistent verdict and finite, bounded fields.
    pub fn validate(&self) -> Result<(), CeError> {
        let finite = self.snr_db.is_none_or(f32::is_finite)
            && self.clipped_ratio.is_finite()
            && (0.0..=1.0).contains(&self.clipped_ratio)
            && self.speech_ms <= self.total_ms;
        let sorted = self.issues.windows(2).all(|w| w[0] < w[1]);
        let consistent = match self.verdict {
            QualityVerdict::Usable => self.issues.is_empty(),
            QualityVerdict::Marginal | QualityVerdict::Unusable => !self.issues.is_empty(),
        };
        if !(finite && sorted && consistent) {
            return Err(invalid("input quality assessment is inconsistent"));
        }
        Ok(())
    }
}

/// Why an analysis was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionReason {
    /// Input quality unusable.
    UnusableInput,
    /// No analyzer supports the request.
    Unsupported,
    /// Policy denied it.
    NotAuthorized,
    /// The analyzer failed.
    AnalyzerFailed,
    /// The deadline expired with nothing computed.
    DeadlineExceeded,
    /// Cancelled.
    Cancelled,
    /// The analyzer returned output violating the contract.
    InvalidAnalyzerOutput,
}

/// Overall status of an analysis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum AnalysisStatus {
    /// Everything requested was computed (some values may be
    /// `Unavailable` for input reasons).
    Complete,
    /// Some requested items are missing.
    Partial {
        /// Missing characteristic ids.
        missing: Vec<CharacteristicId>,
    },
    /// Nothing usable was produced.
    Rejected {
        /// Why.
        reason: RejectionReason,
    },
}

/// The result of one analysis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceAnalysis {
    /// Id.
    pub id: VoiceAnalysisId,
    /// Schema version.
    pub schema_version: u32,
    /// Subject.
    pub subject: SubjectRef,
    /// Input format.
    pub format: ClipFormat,
    /// Input quality.
    pub quality: InputQuality,
    /// Status.
    pub status: AnalysisStatus,
    /// Characterization (absent when rejected).
    pub characterization: Option<VoiceCharacterization>,
    /// When it completed.
    pub completed_at: MonotonicTime,
}

impl VoiceAnalysis {
    /// Version, consistency between status and content, nested validation.
    pub fn validate(&self) -> Result<(), CeError> {
        if self.schema_version != super::VOICE_SCHEMA_VERSION {
            return Err(CeError::invalid_input(
                codes::UNSUPPORTED_VERSION,
                "unsupported voice schema version",
            ));
        }
        self.quality.validate()?;
        match (&self.status, &self.characterization) {
            (AnalysisStatus::Rejected { .. }, Some(_)) => {
                return Err(invalid("a rejected analysis carries no characterization"));
            }
            (AnalysisStatus::Complete | AnalysisStatus::Partial { .. }, None) => {
                return Err(invalid(
                    "a complete or partial analysis carries a characterization",
                ));
            }
            (AnalysisStatus::Partial { missing }, _) if missing.is_empty() => {
                return Err(invalid("a partial analysis names what is missing"));
            }
            _ => {}
        }
        if let Some(c) = &self.characterization {
            c.validate()?;
        }
        Ok(())
    }
}
