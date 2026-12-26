//! The synthesizer adapter boundary (provider-neutral).
//!
//! An adapter turns validated text plus a Phase 8 voice configuration into
//! a stream of [`AudioChunk`]s. Calls may block (a real engine computes or
//! waits on I/O); they run on the output's synthesis thread, never on the
//! runtime core or the playback driver. An adapter never sees sessions,
//! consent, grants or the output device.

use ce_core::CeError;
use ce_core::delivery::{AudioChunk, SynthesisCapabilities};
use ce_core::ids::DeliveryId;
use ce_core::speech::LanguageTag;
use ce_core::voice::{CreationMode, VoiceCreationConfig};

/// What to synthesize. `text` is **content**: the `Debug` output omits it.
#[derive(Clone, PartialEq)]
pub struct SynthesisInput {
    /// Text.
    pub text: String,
    /// Language, when known.
    pub language: Option<LanguageTag>,
    /// Voice configuration (from the Phase 8 creation result).
    pub voice: VoiceCreationConfig,
    /// Creation mode.
    pub mode: CreationMode,
}

impl std::fmt::Debug for SynthesisInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SynthesisInput")
            .field("text_chars", &self.text.chars().count())
            .field("language", &self.language)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// One synthesis job.
#[derive(Debug)]
pub struct SynthesisJob<'a> {
    /// Delivery.
    pub delivery: DeliveryId,
    /// Input.
    pub input: &'a SynthesisInput,
    /// Sample rate to produce (the output stream's rate).
    pub sample_rate: u32,
    /// Attempt, 1-based.
    pub attempt: u8,
}

/// Chunks of one job, pulled one at a time.
pub trait SynthesisStream: Send {
    /// The next chunk; `Ok(None)` when the job is complete.
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, CeError>;
}

/// A synthesizer instance (owned by one synthesis thread).
pub trait SpeechSynthesizer: Send {
    /// Capabilities.
    fn capabilities(&self) -> SynthesisCapabilities;
    /// Begin a job.
    fn start(&mut self, job: &SynthesisJob<'_>) -> Result<Box<dyn SynthesisStream + '_>, CeError>;
}

/// Registered on the engine builder; creates synthesizers on the synthesis
/// thread (which may load models there).
pub trait SynthesisFactory: Send + Sync + std::fmt::Debug {
    /// Capabilities, without creating an instance.
    fn capabilities(&self) -> SynthesisCapabilities;
    /// Create an instance.
    fn create(&self) -> Result<Box<dyn SpeechSynthesizer>, CeError>;
}
