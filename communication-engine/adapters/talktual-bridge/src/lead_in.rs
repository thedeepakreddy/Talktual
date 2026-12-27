//! A quiet moment before every utterance.
//!
//! The streaming model loses the first words of audio that starts with
//! speech, and people speak the moment they press the button. So the
//! recognizer gets some silence first (the adapter does the same at the
//! end, `tail_padding_ms`). The engine does not see it: its clock, durations
//! and analysis stay those of the real audio. For recognizers without word
//! timestamps; theirs would have to be moved back by the silence.

use ce_core::CeError;
use ce_core::speech::{AsrCapabilities, LanguageHint};
use ce_speech::{AdapterHypothesis, AsrAdapter, AsrFactory, LoadOutcome};

/// Silence for the sherpa-onnx Zipformer, in ms. Measured on 18 synthetic
/// phrases in 4 voices: 100 to 500 ms help about equally (word errors 0.32
/// without, 0.22 with).
pub const ZIPFORMER_LEAD_IN_MS: u32 = 300;

/// A recognizer whose utterances start with silence.
#[derive(Debug)]
pub struct LeadIn<F> {
    inner: F,
    ms: u32,
}

impl<F: AsrFactory> LeadIn<F> {
    /// `inner`, with `ms` of silence before each utterance.
    pub fn new(inner: F, ms: u32) -> Self {
        Self { inner, ms }
    }
}

impl<F: AsrFactory> AsrFactory for LeadIn<F> {
    fn capabilities(&self) -> AsrCapabilities {
        self.inner.capabilities()
    }

    fn create(&self) -> Result<Box<dyn AsrAdapter>, CeError> {
        let rate = u64::from(self.inner.capabilities().sample_rate);
        Ok(Box::new(Adapter {
            inner: self.inner.create()?,
            silence: (rate * u64::from(self.ms) / 1_000) as usize,
            started: false,
        }))
    }
}

struct Adapter {
    inner: Box<dyn AsrAdapter>,
    /// Samples of silence.
    silence: usize,
    /// The current utterance has had its silence.
    started: bool,
}

impl AsrAdapter for Adapter {
    fn load(&mut self) -> Result<LoadOutcome, CeError> {
        self.inner.load()
    }

    fn begin(&mut self, utterance: u64, language: &LanguageHint) -> Result<(), CeError> {
        self.started = false;
        self.inner.begin(utterance, language)
    }

    fn accept(&mut self, samples: &[f32]) -> Result<Option<AdapterHypothesis>, CeError> {
        if self.started {
            return self.inner.accept(samples);
        }
        self.started = true;
        // In one piece, so that no hypothesis is lost.
        let mut first = vec![0.0; self.silence];
        first.extend_from_slice(samples);
        self.inner.accept(&first)
    }

    fn finalize(&mut self) -> Result<AdapterHypothesis, CeError> {
        self.inner.finalize()
    }

    fn reset(&mut self) {
        self.inner.reset();
    }

    fn position_hint(&mut self, absolute_start_sample: u64) {
        self.inner.position_hint(absolute_start_sample);
    }
}
