//! Talktual's own services as engine adapters, and text from the browser's
//! recognizer as engine recognition input.
//!
//! * [`ServicesTranslator`] (`talktual.services`) translates through the
//!   Talktual server's `POST /api/translate` (Gemini, DeepL or MyMemory,
//!   whichever the server is configured for).
//! * [`ServicesSynthesizer`] (`talktual.services`) speaks through
//!   `POST /api/tts` (ElevenLabs, raw PCM).
//! * [`HostText`] (`talktual.host-text`) is a recognizer whose words come
//!   from the browser (Web Speech, all of Talktual's languages): each piece
//!   of text the client sends is one hypothesis, and a final one is the
//!   adapter's endpoint. The engine does everything after that (utterances,
//!   revisions, translation, speakers, memory, routing).
//!
//! Provider keys stay on the Talktual server: the bridge only reaches the
//! server over plain HTTP on the same machine (`http://` URLs only), so no
//! secret and no TLS stack is needed here. Both service adapters declare
//! `Remote` locality (text leaves the device): the engine refuses them
//! unless the client allowed remote processing.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ce_core::delivery::{AudioChunk, SynthesisCapabilities};
use ce_core::semantic::Locality;
use ce_core::speech::{AsrCapabilities, LanguageHint, LanguageSupport, LanguageTag};
use ce_core::translation::{LanguagePair, TranslationCapabilities, TranslationConfig};
use ce_core::voice::{CreationMode, ImplementationKind};
use ce_core::{CeError, ErrorCategory};
use ce_speech::adapter::{AdapterHypothesis, AsrAdapter, AsrFactory, LoadOutcome};
use communication_engine::delivery::{
    SpeechSynthesizer, SynthesisFactory, SynthesisJob, SynthesisStream,
};
use communication_engine::translation::{
    AdapterOutcome, TranslationAdapter, TranslationFactory, TranslationRequest,
};

/// Adapter id of the services translator and synthesizer.
pub const SERVICES_ID: &str = "talktual.services";
/// Adapter id of the browser-text recognizer.
pub const HOST_TEXT_ID: &str = "talktual.host-text";

/// The languages the Talktual server translates and speaks
/// (`LANGUAGE_NAMES` in `signaling-server/server.js`).
pub const LANGUAGES: [&str; 31] = [
    "en", "es", "de", "fa", "hu", "fr", "it", "pt", "hi", "te", "ta", "ja", "ko", "zh", "ar", "ru",
    "nl", "pl", "tr", "uk", "he", "id", "vi", "th", "sv", "da", "no", "fi", "cs", "el", "ro",
];

/// Output rate of the services synthesizer: the server's default
/// `TTS_SAMPLE_RATE`, which is also the rate the bridge plays at. CE does
/// not resample (D-3); a server configured for another rate is refused,
/// never played at the wrong speed.
pub const SPEECH_RATE: u32 = 24_000;

/// Longest text the server accepts by default (`MAX_TEXT_CHARS`).
const MAX_TEXT_CHARS: u32 = 2_000;
/// Samples per synthesized chunk (100 ms at 24 kHz).
const CHUNK_SAMPLES: usize = 2_400;

/// Where the Talktual server is.
#[derive(Clone, Debug)]
pub struct Services {
    base: String,
    timeout: Duration,
}

fn bad_config(message: &'static str) -> CeError {
    CeError::new(ErrorCategory::InvalidConfig, "bridge.services_url", message)
}

fn tag(s: &str) -> LanguageTag {
    LanguageTag::parse(s).unwrap_or_else(|_| unreachable!("a fixed, valid tag"))
}

impl Services {
    /// `base` is the server's address, e.g. `http://127.0.0.1:8080`.
    pub fn new(base: &str) -> Result<Self, CeError> {
        let base = base.trim_end_matches('/');
        let rest = base
            .strip_prefix("http://")
            .ok_or_else(|| bad_config("the services URL must start with http:// (same machine)"))?;
        if rest.is_empty() || rest.contains('/') {
            return Err(bad_config(
                "the services URL is a scheme, host and port only",
            ));
        }
        Ok(Self {
            base: base.to_owned(),
            timeout: Duration::from_secs(15),
        })
    }

    /// The server address.
    pub fn base(&self) -> &str {
        &self.base
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout(self.timeout)
            .build()
    }

    fn post(&self, path: &str, body: &serde_json::Value) -> Result<ureq::Response, Failure> {
        let url = format!("{}{path}", self.base);
        match self
            .agent()
            .post(&url)
            .set("Content-Type", "application/json")
            .send_string(&body.to_string())
        {
            Ok(r) => Ok(r),
            Err(ureq::Error::Status(status, r)) => {
                // The body is a short JSON error; it never echoes the text.
                let code = r
                    .into_string()
                    .ok()
                    .and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok())
                    .and_then(|v| v["error"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                Err(Failure::Status(status, code))
            }
            Err(ureq::Error::Transport(t)) => Err(Failure::Transport(t.kind().to_string())),
        }
    }

    /// The services translator.
    pub fn translator(&self) -> ServicesTranslator {
        ServicesTranslator {
            services: self.clone(),
        }
    }

    /// The services synthesizer.
    pub fn synthesizer(&self) -> ServicesSynthesizer {
        ServicesSynthesizer {
            services: self.clone(),
        }
    }
}

enum Failure {
    Status(u16, String),
    Transport(String),
}

impl Failure {
    fn error(self, what: &'static str) -> CeError {
        match self {
            Failure::Status(429, _) => CeError::new(
                ErrorCategory::QueueSaturated,
                "services.rate_limited",
                "the Talktual server is rate limiting this client",
            ),
            Failure::Status(503, _) => CeError::new(
                ErrorCategory::CapabilityResolution,
                "services.not_configured",
                "the Talktual server has no provider configured for this",
            ),
            Failure::Status(status, code) => CeError::new(
                ErrorCategory::Provider,
                "services.http",
                "the Talktual server refused the request",
            )
            .with_context("what", what)
            .with_context("status", status.to_string())
            .with_context("error", code),
            Failure::Transport(kind) => CeError::new(
                ErrorCategory::Provider,
                "services.unreachable",
                "the Talktual server could not be reached",
            )
            .with_context("what", what)
            .with_context("kind", kind),
        }
    }
}

// ------------------------------------------------------------ translation

/// Translation through `POST /api/translate`.
#[derive(Clone, Debug)]
pub struct ServicesTranslator {
    services: Services,
}

impl TranslationFactory for ServicesTranslator {
    fn capabilities(&self) -> TranslationCapabilities {
        let mut pairs = Vec::with_capacity(LANGUAGES.len() * (LANGUAGES.len() - 1));
        for s in LANGUAGES {
            for t in LANGUAGES {
                if s != t {
                    pairs.push(LanguagePair {
                        source: tag(s),
                        target: tag(t),
                    });
                }
            }
        }
        TranslationCapabilities {
            adapter: SERVICES_ID.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            locality: Locality::Remote,
            pairs,
            detects_source: false,
            incremental_output: false,
            partial_input: true,
            context_hints: false,
            terminology: false,
            placeholders: false,
            max_input_chars: MAX_TEXT_CHARS,
            deterministic: false,
            requires_load: false,
            score_semantics: None,
            model: None,
        }
    }

    fn create(&self, _config: &TranslationConfig) -> Result<Box<dyn TranslationAdapter>, CeError> {
        Ok(Box::new(self.clone()))
    }
}

impl TranslationAdapter for ServicesTranslator {
    fn translate(&mut self, request: &TranslationRequest<'_>) -> Result<AdapterOutcome, CeError> {
        let Some(source) = request.source else {
            // The server needs the source language; nothing is guessed.
            return Ok(AdapterOutcome::NoCoverage);
        };
        let body = serde_json::json!({
            "text": request.text,
            "from": source.primary(),
            "to": request.target.primary(),
        });
        let response = match self.services.post("/api/translate", &body) {
            Ok(r) => r,
            Err(Failure::Status(400, code)) if code == "unsupported_language" => {
                return Ok(AdapterOutcome::UnsupportedPair);
            }
            Err(f) => return Err(f.error("translate")),
        };
        let parsed: serde_json::Value = response
            .into_string()
            .ok()
            .and_then(|b| serde_json::from_str(&b).ok())
            .unwrap_or_default();
        match parsed["text"].as_str() {
            Some(text) if !text.trim().is_empty() => Ok(AdapterOutcome::Translated {
                text: text.to_owned(),
                score: None,
                detected_source: None,
            }),
            _ => Err(CeError::new(
                ErrorCategory::Provider,
                "services.malformed",
                "the Talktual server answered without a translation",
            )),
        }
    }
}

// ----------------------------------------------------------------- speech

/// Speech through `POST /api/tts` (raw 16-bit PCM at [`SPEECH_RATE`]).
#[derive(Clone, Debug)]
pub struct ServicesSynthesizer {
    services: Services,
}

impl SynthesisFactory for ServicesSynthesizer {
    fn capabilities(&self) -> SynthesisCapabilities {
        SynthesisCapabilities {
            adapter: SERVICES_ID.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            implementation: ImplementationKind::Provider,
            locality: Locality::Remote,
            modes: vec![CreationMode::Preset],
            sample_rates: vec![SPEECH_RATE],
            channels: 1,
            languages: LANGUAGES.iter().map(|l| tag(l)).collect(),
            max_text_chars: MAX_TEXT_CHARS,
        }
    }

    fn create(&self) -> Result<Box<dyn SpeechSynthesizer>, CeError> {
        Ok(Box::new(self.clone()))
    }
}

impl SpeechSynthesizer for ServicesSynthesizer {
    fn capabilities(&self) -> SynthesisCapabilities {
        SynthesisFactory::capabilities(self)
    }

    fn start(&mut self, job: &SynthesisJob<'_>) -> Result<Box<dyn SynthesisStream + '_>, CeError> {
        if job.sample_rate != SPEECH_RATE {
            return Err(rate_mismatch(job.sample_rate));
        }
        let mut body = serde_json::json!({ "text": job.input.text });
        if let Some(lang) = &job.input.language {
            body["lang"] = lang.primary().into();
        }
        let response = self
            .services
            .post("/api/tts", &body)
            .map_err(|f| f.error("speech"))?;
        if response.header("X-Audio-Format") != Some("pcm") {
            return Err(CeError::new(
                ErrorCategory::CapabilityResolution,
                "services.not_pcm",
                "the Talktual server answered with compressed audio, which the engine does not decode",
            ));
        }
        let rate = response
            .header("X-Sample-Rate")
            .and_then(|r| r.parse::<u32>().ok())
            .unwrap_or(0);
        if rate != SPEECH_RATE {
            return Err(rate_mismatch(rate));
        }
        Ok(Box::new(PcmStream {
            body: Box::new(response.into_reader()),
            sequence: 0,
            done: false,
        }))
    }
}

fn rate_mismatch(rate: u32) -> CeError {
    CeError::new(
        ErrorCategory::CapabilityResolution,
        "services.sample_rate",
        "speech must be 24 kHz (set TTS_SAMPLE_RATE=24000 on the Talktual server)",
    )
    .with_context("sample_rate", rate.to_string())
}

/// Raw PCM from the server, read as it arrives.
struct PcmStream {
    body: Box<dyn Read + Send>,
    sequence: u32,
    done: bool,
}

impl SynthesisStream for PcmStream {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, CeError> {
        if self.done {
            return Ok(None);
        }
        let mut buf = vec![0u8; CHUNK_SAMPLES * 2];
        let mut filled = 0;
        while filled < buf.len() {
            match self.body.read(&mut buf[filled..]) {
                Ok(0) => {
                    self.done = true;
                    break;
                }
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    return Err(CeError::new(
                        ErrorCategory::Provider,
                        "services.speech_cut",
                        "the speech stream from the Talktual server broke off",
                    )
                    .with_source(e));
                }
            }
        }
        // An odd trailing byte (a cut stream) is dropped, never played.
        let samples: Vec<f32> = buf[..filled - filled % 2]
            .chunks_exact(2)
            .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0)
            .collect();
        if samples.is_empty() {
            return Ok(None);
        }
        let chunk = AudioChunk {
            sequence: self.sequence,
            sample_rate: SPEECH_RATE,
            channels: 1,
            samples,
        };
        self.sequence += 1;
        Ok(Some(chunk))
    }
}

// ------------------------------------------------------- host recognizer

/// Text the client heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    /// The whole phrase so far (a snapshot, not a delta).
    pub text: String,
    /// The phrase is complete.
    pub last: bool,
}

/// Bound of one connection's queue of heard text. The bridge refuses text
/// beyond it rather than grow.
pub const INBOX_CAPACITY: usize = 64;

/// One connection's heard text, read by its recognizer.
#[derive(Clone, Debug, Default)]
pub struct Inbox(Arc<Mutex<VecDeque<Heard>>>);

impl Inbox {
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Heard>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Queue text; false when the queue is full (nothing is queued).
    pub fn push(&self, heard: Heard) -> bool {
        let mut q = self.lock();
        if q.len() >= INBOX_CAPACITY {
            return false;
        }
        q.push_back(heard);
        true
    }

    fn pop(&self) -> Option<Heard> {
        self.lock().pop_front()
    }
}

/// Audio the bridge feeds per piece of text, ms: the adapter is called per
/// chunk of audio, so each piece of text comes with enough silence for one
/// call past the engine's partial interval (50 ms minimum).
pub const CLOCK_MS: u32 = 50;
/// Rate of a text session's (silent) audio.
pub const CLOCK_RATE: u32 = 16_000;

/// The browser-text recognizer. The bridge hands it the connection's inbox
/// right before it starts recognition ([`HostText::arm`]); `create` takes it.
#[derive(Clone, Debug, Default)]
pub struct HostText {
    pending: Arc<Mutex<Option<Inbox>>>,
}

impl HostText {
    /// The next recognizer created reads `inbox`.
    pub fn arm(&self, inbox: Inbox) {
        *self.pending.lock().unwrap_or_else(|p| p.into_inner()) = Some(inbox);
    }

    /// Clear an unused inbox (recognition did not start).
    pub fn disarm(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
    }

    /// The recognition settings of a text session in `lang`.
    pub fn recognition(
        base: &ce_core::speech::RecognitionConfig,
        lang: &str,
    ) -> Result<ce_core::speech::RecognitionConfig, CeError> {
        let mut cfg = base.clone();
        cfg.adapter = Some(HOST_TEXT_ID.into());
        cfg.segmentation = ce_core::speech::SegmentationMode::Continuous;
        cfg.chunk_ms = 10;
        cfg.partial_interval_ms = 50;
        cfg.language = LanguageHint::Fixed(LanguageTag::parse(lang)?);
        // The browser's recognizer already ends phrases; the engine must
        // not cut one short on audio time. The audio is only a clock
        // (CLOCK_MS per piece of text), so the engine's longest utterance
        // is 2 400 pieces of one phrase.
        cfg.finalization.max_utterance_ms = 120_000;
        cfg.finalization.trailing_ms = 0;
        Ok(cfg)
    }
}

impl AsrFactory for HostText {
    fn capabilities(&self) -> AsrCapabilities {
        AsrCapabilities {
            adapter: HOST_TEXT_ID.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            model: None,
            streaming: true,
            partial_results: true,
            revises_partials: true,
            word_timestamps: false,
            punctuation: true,
            casing: true,
            languages: LanguageSupport::Unknown,
            reports_language: false,
            endpointing: true,
            sample_rate: CLOCK_RATE,
            max_utterance_ms: None,
            score_semantics: None,
            deterministic: true,
            max_concurrent_streams: None,
            requires_load: false,
        }
    }

    fn create(&self) -> Result<Box<dyn AsrAdapter>, CeError> {
        let inbox = self
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        Ok(Box::new(HostTextAdapter {
            inbox,
            text: String::new(),
        }))
    }
}

#[derive(Debug)]
struct HostTextAdapter {
    inbox: Option<Inbox>,
    text: String,
}

impl AsrAdapter for HostTextAdapter {
    fn load(&mut self) -> Result<LoadOutcome, CeError> {
        if self.inbox.is_none() {
            return Err(CeError::new(
                ErrorCategory::InvalidConfig,
                "bridge.host_text_unbound",
                "the text recognizer only works for a connection that sends text",
            ));
        }
        Ok(LoadOutcome { reused: false })
    }

    fn begin(&mut self, _utterance: u64, _language: &LanguageHint) -> Result<(), CeError> {
        self.text.clear();
        Ok(())
    }

    fn accept(&mut self, _samples: &[f32]) -> Result<Option<AdapterHypothesis>, CeError> {
        let Some(heard) = self.inbox.as_ref().and_then(Inbox::pop) else {
            return Ok(None);
        };
        self.text = heard.text;
        Ok(Some(AdapterHypothesis {
            text: self.text.clone(),
            words: None,
            score: None,
            endpoint: heard.last,
            language: None,
        }))
    }

    fn finalize(&mut self) -> Result<AdapterHypothesis, CeError> {
        Ok(AdapterHypothesis {
            text: std::mem::take(&mut self.text),
            words: None,
            score: None,
            endpoint: true,
            language: None,
        })
    }

    fn reset(&mut self) {
        self.text.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_url_is_local_http_only() {
        assert!(Services::new("http://127.0.0.1:8080").is_ok());
        assert!(Services::new("http://127.0.0.1:8080/").is_ok());
        assert!(Services::new("https://example.com").is_err());
        assert!(Services::new("http://host/api").is_err());
        assert!(Services::new("http://").is_err());
    }

    #[test]
    fn inbox_is_bounded() {
        let inbox = Inbox::default();
        for i in 0..INBOX_CAPACITY {
            assert!(inbox.push(Heard {
                text: i.to_string(),
                last: false
            }));
        }
        assert!(!inbox.push(Heard {
            text: "x".into(),
            last: true
        }));
    }

    #[test]
    fn host_text_needs_an_inbox() {
        let f = HostText::default();
        assert!(f.create().unwrap().load().is_err());
        f.arm(Inbox::default());
        assert!(f.create().unwrap().load().is_ok());
        // Taken by the first create.
        assert!(f.create().unwrap().load().is_err());
    }

    #[test]
    fn translator_covers_every_pair_of_the_server() {
        let s = Services::new("http://127.0.0.1:1").unwrap();
        let caps = TranslationFactory::capabilities(&s.translator());
        assert_eq!(caps.pairs.len(), 31 * 30);
        assert_eq!(caps.locality, Locality::Remote);
    }
}
