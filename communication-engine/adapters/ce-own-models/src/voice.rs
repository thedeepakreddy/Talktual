//! The own voice (`talktual.own` synthesizer): installed Piper voices,
//! phonemes from espeak-ng (a separate process), shaped to the speaker.
//!
//! * **Voice choice.** The voice config's `preset` may name a voice id
//!   (lower case); otherwise, when the bridge passes the speaker's pitch
//!   (extension `x.talktual.target_f0_hz`), the installed voice of the
//!   language nearest in pitch is chosen; otherwise the first one.
//! * **Shaping.** The remaining pitch difference (at most
//!   ±[`MAX_REGISTER_SHIFT_ST`] semitones) plus the prosody's
//!   `pitch_shift_st` moves the pitch; `rate` sets the tempo; `energy` the
//!   loudness (never clipping). `pitch_range` is **not applied** (the
//!   voices have no control for it); `style` is ignored.
//! * **Speed.** Text is spoken one sentence at a time: the first sentence
//!   is ready when [`SpeechSynthesizer::start`] returns, the next ones as
//!   the audio is pulled.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use ce_core::delivery::{AudioChunk, SynthesisCapabilities};
use ce_core::semantic::Locality;
use ce_core::speech::LanguageTag;
use ce_core::voice::{CreationMode, ExtensionValue, ImplementationKind};
use ce_core::{CeError, ErrorCategory};
use communication_engine::delivery::{
    SpeechSynthesizer, SynthesisFactory, SynthesisJob, SynthesisStream,
};

use crate::catalog::{Catalog, Voice};
use crate::dsp;
use crate::phonemize::{self, Clause, Phonemizer};
use crate::piper::{PiperConfig, VoicePaths};
use crate::translate::OWN_ID;

/// Output sample rate (the engine's speech rate).
pub const OUTPUT_RATE: u32 = 24_000;
/// Samples per chunk (100 ms).
pub const CHUNK_SAMPLES: usize = 2_400;
/// Longest text, characters.
pub const MAX_TEXT_CHARS: u32 = 2_000;
/// Extension carrying the speaker's median pitch, Hz.
pub const TARGET_F0_KEY: &str = "x.talktual.target_f0_hz";
/// Largest automatic pitch move towards the speaker, semitones.
pub const MAX_REGISTER_SHIFT_ST: f32 = 4.0;
/// Model speed range (outside it the voices degrade).
pub const SPEED_RANGE: (f32, f32) = (0.5, 2.0);
/// The voices' length responds less than proportionally to their speed
/// (phoneme lengths are rounded up to whole frames; pauses stay): length
/// ∝ speed^-0.6 on average (measured 0.48–0.74 over the hu, de and en
/// voices). The speed asked of a voice is corrected by this exponent.
pub const SPEED_RESPONSE: f64 = 0.6;
/// Default bound of loaded voices.
pub const DEFAULT_MAX_VOICES: usize = 6;

/// A loaded voice model: phonemes of one sentence in, samples out.
pub trait VoiceEngine: Send {
    /// Native sample rate.
    fn sample_rate(&self) -> u32;
    /// Speech for one sentence's phonemes; `speed` above 1 is faster.
    fn speak(&mut self, phonemes: &str, speed: f32) -> Result<Vec<f32>, CeError>;
}

/// Loads voice models.
pub trait VoiceLoader: Send + Sync + std::fmt::Debug {
    /// Load `voice` (expensive).
    fn load(&self, catalog: &Catalog, voice: &Voice) -> Result<Box<dyn VoiceEngine>, CeError>;
}

/// The real loader: Piper (VITS) voices on sherpa-onnx.
#[derive(Debug, Clone, Copy)]
pub struct PiperLoader {
    /// Inference threads per voice.
    pub threads: i32,
}

impl Default for PiperLoader {
    fn default() -> Self {
        Self { threads: 2 }
    }
}

struct SherpaVoice {
    tts: sherpa_onnx::OfflineTts,
    rate: u32,
    config: PiperConfig,
    /// Speaker id inside the model.
    speaker: i32,
}

/// The speaker of `voice` in its model: required for a multi-speaker
/// model (never a silent default: each speaker is a different person),
/// absent or 0 for a single-speaker one.
fn speaker_of(config: &PiperConfig, voice: &Voice) -> Result<i32, &'static str> {
    match (config.num_speakers, voice.speaker) {
        (1, None | Some(0)) => Ok(0),
        (1, Some(_)) => Err("the catalogue names a speaker, but the voice has one speaker"),
        (_, None) => Err("the voice has several speakers and the catalogue names none"),
        (n, Some(s)) if s < n => i32::try_from(s).map_err(|_| "the speaker is out of range"),
        _ => Err("the catalogue's speaker is not in the voice"),
    }
}

impl VoiceLoader for PiperLoader {
    fn load(&self, catalog: &Catalog, voice: &Voice) -> Result<Box<dyn VoiceEngine>, CeError> {
        let paths = VoicePaths::of(catalog, voice);
        let load_error = |code: &'static str, m: &'static str| {
            CeError::new(ErrorCategory::InvalidConfig, code, m)
                .with_context("voice", voice.id.clone())
        };
        let config = PiperConfig::read(&paths.config)
            .map_err(|e| e.with_context("voice", voice.id.clone()))?;
        if config.espeak_voice != voice.espeak {
            return Err(load_error(
                "own.voice_load",
                "the voice config's espeak-ng voice differs from the catalogue's",
            ));
        }
        let speaker = speaker_of(&config, voice).map_err(|m| load_error("own.voice_load", m))?;
        // The prepared files must exist and match the config (piper::prepare).
        let prepared = paths.sherpa_model.is_file()
            && std::fs::read_to_string(&paths.tokens).is_ok_and(|t| t == config.tokens_text());
        if !prepared {
            return Err(load_error(
                "own.voice_not_prepared",
                "the voice has not been prepared for sherpa-onnx, or its config changed since",
            ));
        }
        let tts_config = sherpa_onnx::OfflineTtsConfig {
            model: sherpa_onnx::OfflineTtsModelConfig {
                vits: sherpa_onnx::OfflineTtsVitsModelConfig {
                    model: Some(paths.sherpa_model.to_string_lossy().into_owned()),
                    tokens: Some(paths.tokens.to_string_lossy().into_owned()),
                    noise_scale: config.noise_scale,
                    noise_scale_w: config.noise_w,
                    length_scale: config.length_scale,
                    ..Default::default()
                },
                num_threads: self.threads.max(1),
                ..Default::default()
            },
            max_num_sentences: 1,
            ..Default::default()
        };
        let tts = sherpa_onnx::OfflineTts::create(&tts_config)
            .ok_or_else(|| load_error("own.voice_load", "the voice model cannot be loaded"))?;
        let rate = u32::try_from(tts.sample_rate())
            .ok()
            .filter(|&r| r == config.sample_rate)
            .ok_or_else(|| {
                load_error(
                    "own.voice_load",
                    "the voice model's sample rate differs from its config",
                )
            })?;
        Ok(Box::new(SherpaVoice {
            tts,
            rate,
            config,
            speaker,
        }))
    }
}

impl VoiceEngine for SherpaVoice {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn speak(&mut self, phonemes: &str, speed: f32) -> Result<Vec<f32>, CeError> {
        let codepoints = self.config.codepoints(phonemes);
        if codepoints.is_empty() {
            return Ok(Vec::new());
        }
        let config = sherpa_onnx::GenerationConfig {
            speed,
            sid: self.speaker,
            phoneme_codepoints: Some(vec![codepoints]),
            ..Default::default()
        };
        let audio = self
            .tts
            .generate_with_config("", &config, None::<fn(&[f32], f32) -> bool>)
            .ok_or_else(|| {
                CeError::new(
                    ErrorCategory::Internal,
                    "own.voice_inference",
                    "speech generation failed",
                )
            })?;
        Ok(audio.samples().to_vec())
    }
}

struct Loaded {
    engine: Mutex<Box<dyn VoiceEngine>>,
    rate: u32,
}

/// Voices shared by all outputs.
struct Pool {
    catalog: Catalog,
    phonemizer: Arc<dyn Phonemizer>,
    loader: Box<dyn VoiceLoader>,
    max_loaded: usize,
    /// (voice id, model), most recently used last.
    cache: Mutex<VecDeque<(String, Arc<Loaded>)>>,
    loading: Mutex<()>,
    /// Pitch measured at load for voices the catalogue gives none
    /// (bounded by the catalogue's size).
    measured: Mutex<HashMap<String, Option<f32>>>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool")
            .field("voices", &self.catalog.voices.len())
            .field("max_loaded", &self.max_loaded)
            .finish_non_exhaustive()
    }
}

/// Numbers are read in every espeak-ng language: a neutral probe for a
/// voice's pitch.
const PITCH_PROBE: &str = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10.";

impl Pool {
    fn cached(&self, id: &str) -> Option<Arc<Loaded>> {
        let mut c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let i = c.iter().position(|(v, _)| v == id)?;
        let e = c.remove(i)?;
        let m = e.1.clone();
        c.push_back(e);
        Some(m)
    }

    fn get(&self, voice: &Voice) -> Result<Arc<Loaded>, CeError> {
        if let Some(m) = self.cached(&voice.id) {
            return Ok(m);
        }
        let _one = self.loading.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(m) = self.cached(&voice.id) {
            return Ok(m);
        }
        let engine = self.loader.load(&self.catalog, voice)?;
        let rate = engine.sample_rate();
        let loaded = Arc::new(Loaded {
            engine: Mutex::new(engine),
            rate,
        });
        if voice.f0_hz.is_none() {
            let f0 = self.measure(voice, &loaded);
            self.measured
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(voice.id.clone(), f0);
        }
        let mut c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        while c.len() >= self.max_loaded {
            c.pop_front();
        }
        c.push_back((voice.id.clone(), loaded.clone()));
        Ok(loaded)
    }

    fn measure(&self, voice: &Voice, loaded: &Loaded) -> Option<f32> {
        let phonemes =
            phonemize::phoneme_sentences(self.phonemizer.as_ref(), &voice.espeak, PITCH_PROBE)
                .ok()?
                .join(" ");
        let samples = loaded
            .engine
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .speak(&phonemes, 1.0)
            .ok()?;
        dsp::estimate_f0(&samples, loaded.rate)
    }

    fn f0_of(&self, voice: &Voice) -> Result<Option<f32>, CeError> {
        if let Some(f) = voice.f0_hz {
            return Ok(Some(f));
        }
        let known = self
            .measured
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&voice.id)
            .copied();
        match known {
            Some(f) => Ok(f),
            None => {
                self.get(voice)?;
                Ok(self
                    .measured
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&voice.id)
                    .copied()
                    .flatten())
            }
        }
    }

    fn choose(
        &self,
        lang: &str,
        preset: Option<&str>,
        target_f0: Option<f32>,
    ) -> Result<&Voice, CeError> {
        let candidates: Vec<&Voice> = self
            .catalog
            .voices
            .iter()
            .filter(|v| v.lang == lang)
            .collect();
        let Some(first) = candidates.first() else {
            return Err(CeError::new(
                ErrorCategory::CapabilityResolution,
                "own.no_voice",
                "no own voice speaks this language",
            ));
        };
        if let Some(p) = preset
            && let Some(v) = candidates.iter().find(|v| v.id.to_ascii_lowercase() == p)
        {
            return Ok(v);
        }
        let Some(target) = target_f0 else {
            return Ok(first);
        };
        if candidates.len() == 1 {
            return Ok(first);
        }
        let mut best: (&Voice, f32) = (first, f32::INFINITY);
        for v in &candidates {
            if let Some(f) = self.f0_of(v)? {
                let d = dsp::semitones(f, target).abs();
                if d < best.1 {
                    best = (v, d);
                }
            }
        }
        Ok(best.0)
    }
}

/// The own synthesizer.
#[derive(Clone, Debug)]
pub struct OwnSynthesizer {
    pool: Arc<Pool>,
}

impl OwnSynthesizer {
    /// Voices of `catalog`, loaded by `loader`, phonemes from `phonemizer`,
    /// at most `max_loaded` voices at a time.
    pub fn new(
        catalog: Catalog,
        phonemizer: Arc<dyn Phonemizer>,
        loader: Box<dyn VoiceLoader>,
        max_loaded: usize,
    ) -> Self {
        Self {
            pool: Arc::new(Pool {
                catalog,
                phonemizer,
                loader,
                max_loaded: max_loaded.max(1),
                cache: Mutex::new(VecDeque::new()),
                loading: Mutex::new(()),
                measured: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The real synthesizer: Piper voices, espeak-ng phonemes.
    pub fn piper(catalog: Catalog, phonemizer: Arc<dyn Phonemizer>, max_loaded: usize) -> Self {
        Self::new(
            catalog,
            phonemizer,
            Box::new(PiperLoader::default()),
            max_loaded,
        )
    }

    /// Load the first voice of `lang` now (e.g. at start-up).
    pub fn preload(&self, lang: &str) -> Result<(), CeError> {
        let v = self.pool.choose(lang, None, None)?;
        self.pool.get(v).map(|_| ())
    }

    /// A voice's pitch, Hz: from the catalogue, else measured (loads it).
    pub fn voice_pitch(&self, id: &str) -> Result<Option<f32>, CeError> {
        let voice = self
            .pool
            .catalog
            .voices
            .iter()
            .find(|v| v.id == id)
            .ok_or_else(|| {
                CeError::new(ErrorCategory::InvalidInput, "own.no_voice", "no such voice")
            })?;
        self.pool.f0_of(voice)
    }

    /// Languages with at least one voice.
    pub fn languages(&self) -> Vec<LanguageTag> {
        let mut langs: Vec<&str> = self
            .pool
            .catalog
            .voices
            .iter()
            .map(|v| v.lang.as_str())
            .collect();
        langs.sort_unstable();
        langs.dedup();
        langs
            .into_iter()
            .filter_map(|l| LanguageTag::parse(l).ok())
            .collect()
    }
}

impl SynthesisFactory for OwnSynthesizer {
    fn capabilities(&self) -> SynthesisCapabilities {
        SynthesisCapabilities {
            adapter: OWN_ID.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            implementation: ImplementationKind::Model,
            locality: Locality::InProcess,
            modes: vec![CreationMode::Preset],
            sample_rates: vec![OUTPUT_RATE],
            channels: 1,
            languages: self.languages(),
            max_text_chars: MAX_TEXT_CHARS,
        }
    }

    fn create(&self) -> Result<Box<dyn SpeechSynthesizer>, CeError> {
        Ok(Box::new(self.clone()))
    }
}

/// The speed to ask of a voice so that, after playback `ratio` times
/// faster (the pitch shift), the tempo is `rate`.
pub fn model_speed(rate: f32, ratio: f64) -> f32 {
    ((f64::from(rate) / ratio).powf(1.0 / SPEED_RESPONSE) as f32)
        .clamp(SPEED_RANGE.0, SPEED_RANGE.1)
}

fn target_f0(job: &SynthesisJob<'_>) -> Option<f32> {
    match job.input.voice.extensions.get(TARGET_F0_KEY) {
        Some(ExtensionValue::Number(n)) if (50.0..=500.0).contains(n) => Some(*n as f32),
        _ => None,
    }
}

impl SpeechSynthesizer for OwnSynthesizer {
    fn capabilities(&self) -> SynthesisCapabilities {
        SynthesisFactory::capabilities(self)
    }

    fn start(&mut self, job: &SynthesisJob<'_>) -> Result<Box<dyn SynthesisStream + '_>, CeError> {
        if job.sample_rate != OUTPUT_RATE {
            return Err(CeError::new(
                ErrorCategory::CapabilityResolution,
                "own.sample_rate",
                "the own voice produces 24 kHz only",
            ));
        }
        let input = job.input;
        let lang = input
            .language
            .as_ref()
            .or(input.voice.language.as_ref())
            .ok_or_else(|| {
                CeError::new(
                    ErrorCategory::CapabilityResolution,
                    "own.no_language",
                    "the own voice needs the text's language",
                )
            })?;
        let target = target_f0(job);
        let voice = self
            .pool
            .choose(lang.primary(), input.voice.preset.as_deref(), target)?;
        let sentences = phonemize::clauses(&input.text);
        if phonemize::clause_count(&sentences) > phonemize::MAX_CLAUSES {
            return Err(CeError::new(
                ErrorCategory::InvalidInput,
                "own.too_many_clauses",
                "too many clauses to speak at once",
            ));
        }
        let loaded = self.pool.get(voice)?;
        let prosody = &input.voice.prosody;
        let register = match (target, self.pool.f0_of(voice)?) {
            (Some(t), Some(f)) => {
                dsp::semitones(f, t).clamp(-MAX_REGISTER_SHIFT_ST, MAX_REGISTER_SHIFT_ST)
            }
            _ => 0.0,
        };
        let shift = (prosody.pitch_shift_st + register).clamp(-12.0, 12.0);
        let ratio = dsp::ratio_of(shift);
        let speed = model_speed(prosody.rate, ratio);
        let mut stream = OwnStream {
            pool: self.pool.clone(),
            loaded,
            espeak: voice.espeak.clone(),
            sentences: sentences.into(),
            ratio,
            speed,
            energy: prosody.energy,
            buffer: Vec::new(),
            pos: 0,
            sequence: 0,
        };
        // The first sentence now, so a failure is reported at start.
        stream.fill()?;
        Ok(Box::new(stream))
    }
}

struct OwnStream {
    pool: Arc<Pool>,
    loaded: Arc<Loaded>,
    espeak: String,
    sentences: VecDeque<Vec<Clause>>,
    ratio: f64,
    speed: f32,
    energy: f32,
    buffer: Vec<f32>,
    pos: usize,
    sequence: u32,
}

impl OwnStream {
    /// Speak sentences until there is audio or none are left.
    fn fill(&mut self) -> Result<(), CeError> {
        while self.pos >= self.buffer.len() {
            let Some(sentence) = self.sentences.pop_front() else {
                return Ok(());
            };
            let phonemes = phonemize::phoneme_sentence(
                self.pool.phonemizer.as_ref(),
                &self.espeak,
                &sentence,
            )?;
            if phonemes.is_empty() {
                continue;
            }
            let raw = self
                .loaded
                .engine
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .speak(&phonemes, self.speed)?;
            let mut out = dsp::resample(
                &raw,
                f64::from(self.loaded.rate) * self.ratio,
                f64::from(OUTPUT_RATE),
            );
            dsp::apply_gain(&mut out, self.energy);
            self.buffer = out;
            self.pos = 0;
        }
        Ok(())
    }
}

impl SynthesisStream for OwnStream {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, CeError> {
        self.fill()?;
        if self.pos >= self.buffer.len() {
            return Ok(None);
        }
        let end = (self.pos + CHUNK_SAMPLES).min(self.buffer.len());
        let samples = self.buffer[self.pos..end].to_vec();
        self.pos = end;
        let chunk = AudioChunk {
            sequence: self.sequence,
            sample_rate: OUTPUT_RATE,
            channels: 1,
            samples,
        };
        self.sequence += 1;
        Ok(Some(chunk))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(speakers: u32) -> PiperConfig {
        PiperConfig::parse(&format!(
            r#"{{"audio":{{"sample_rate":22050}},"espeak":{{"voice":"hu"}},"num_speakers":{speakers},
            "phoneme_id_map":{{" ":[3],"_":[0],"^":[1],"$":[2],"a":[14]}}}}"#
        ))
        .unwrap()
    }

    fn voice(speaker: Option<u32>) -> Voice {
        Voice {
            lang: "hu".into(),
            id: "v".into(),
            path: "p".into(),
            model: "m.onnx".into(),
            espeak: "hu".into(),
            f0_hz: None,
            speaker,
            licence: "l".into(),
            credit: "c".into(),
        }
    }

    #[test]
    fn a_multi_speaker_voice_needs_its_speaker_named() {
        assert_eq!(speaker_of(&config(1), &voice(None)), Ok(0));
        assert_eq!(speaker_of(&config(1), &voice(Some(0))), Ok(0));
        assert!(speaker_of(&config(1), &voice(Some(1))).is_err());
        // Never a silent default: each speaker is a different person.
        assert!(speaker_of(&config(40), &voice(None)).is_err());
        assert_eq!(speaker_of(&config(40), &voice(Some(0))), Ok(0));
        assert_eq!(speaker_of(&config(40), &voice(Some(39))), Ok(39));
        assert!(speaker_of(&config(40), &voice(Some(40))).is_err());
        assert!(speaker_of(&config(40), &voice(Some(u32::MAX))).is_err());
    }
}
