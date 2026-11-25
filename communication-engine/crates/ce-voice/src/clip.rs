//! A validated mono clip and cooperative cancellation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ce_core::CeError;
use ce_core::audio::AudioBlock;
use ce_core::voice::common::codes;
use ce_core::voice::{AnalysisRequest, ClipFormat, VoiceInputLimits};

/// Clipping threshold on the original samples (|x| ≥ this).
pub const CLIP_LEVEL: f32 = 0.999;

/// A validated, mono-mixed clip. **Biometric** data: lives only for the
/// duration of one analysis.
pub struct MonoClip {
    /// Format of the original input.
    pub format: ClipFormat,
    /// Mono samples (mean of channels).
    pub samples: Vec<f32>,
    /// Original samples at or above [`CLIP_LEVEL`], all channels.
    pub clipped_samples: u64,
    /// Original samples, all channels.
    pub total_samples: u64,
}

impl std::fmt::Debug for MonoClip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never prints samples.
        f.debug_struct("MonoClip")
            .field("format", &self.format)
            .field("clipped_samples", &self.clipped_samples)
            .finish_non_exhaustive()
    }
}

impl MonoClip {
    /// Validate a request's audio (Phase 8.1 contract) and mix to mono.
    pub fn from_request(req: &AnalysisRequest, limits: &VoiceInputLimits) -> Result<Self, CeError> {
        let format = req.validate(limits)?;
        Ok(Self::mix(&req.audio, format))
    }

    /// Mix already-validated blocks.
    fn mix(blocks: &[AudioBlock], format: ClipFormat) -> Self {
        let ch = usize::from(format.channels);
        let mut samples = Vec::with_capacity(format.frames as usize);
        let mut clipped = 0u64;
        let mut total = 0u64;
        for b in blocks {
            for frame in b.samples.chunks_exact(ch) {
                let mut sum = 0.0f32;
                for &s in frame {
                    if s.abs() >= CLIP_LEVEL {
                        clipped += 1;
                    }
                    sum += s;
                }
                total += ch as u64;
                samples.push(sum / ch as f32);
            }
        }
        Self {
            format,
            samples,
            clipped_samples: clipped,
            total_samples: total,
        }
    }

    /// Build directly from mono samples (synthetic evaluation and tests);
    /// applies the same bounds as a request.
    pub fn from_mono(
        samples: Vec<f32>,
        sample_rate: u32,
        limits: &VoiceInputLimits,
    ) -> Result<Self, CeError> {
        let invalid = |m: &'static str| CeError::invalid_input(codes::INPUT_INVALID, m);
        if !(limits.min_sample_rate..=limits.max_sample_rate).contains(&sample_rate) {
            return Err(invalid("sample rate outside the accepted range"));
        }
        if samples.is_empty() || samples.iter().any(|s| !s.is_finite() || s.abs() > 1.5) {
            return Err(invalid(
                "samples must be non-empty, finite and within [-1.5, 1.5]",
            ));
        }
        let ms = samples.len() as u64 * 1_000 / u64::from(sample_rate);
        if ms > u64::from(limits.max_clip_ms) {
            return Err(invalid("clip is longer than max_clip_ms"));
        }
        let clipped = samples.iter().filter(|s| s.abs() >= CLIP_LEVEL).count() as u64;
        let n = samples.len() as u64;
        Ok(Self {
            format: ClipFormat {
                sample_rate,
                channels: 1,
                frames: n,
                duration_ms: ms as u32,
            },
            samples,
            clipped_samples: clipped,
            total_samples: n,
        })
    }
}

/// Cooperative cancellation shared between a requester and an analysis.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A fresh token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Why processing stopped early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    /// Cancelled.
    Cancelled,
    /// Deadline passed.
    Deadline,
}

/// Cancellation and deadline, checked between frames.
#[derive(Clone, Debug)]
pub struct Budget {
    /// Cancellation.
    pub cancel: CancelToken,
    /// Deadline (`None`: none).
    pub deadline: Option<Instant>,
}

impl Budget {
    /// No deadline, fresh token.
    pub fn unbounded() -> Self {
        Self {
            cancel: CancelToken::new(),
            deadline: None,
        }
    }

    /// Check; `Err` when processing must stop.
    pub fn check(&self) -> Result<(), Interrupt> {
        if self.cancel.is_cancelled() {
            return Err(Interrupt::Cancelled);
        }
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(Interrupt::Deadline);
        }
        Ok(())
    }
}
