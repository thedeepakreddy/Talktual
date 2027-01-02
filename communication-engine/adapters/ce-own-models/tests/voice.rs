//! The own synthesizer with a stub voice and phonemizer (no model files,
//! no espeak-ng, no network).

use std::path::Path;
use std::sync::{Arc, Mutex};

use ce_core::ids::DeliveryId;
use ce_core::speech::LanguageTag;
use ce_core::voice::{CreationMode, ExtensionValue, VoiceCreationConfig};
use ce_core::{CeError, ErrorCategory};
use ce_own_models::catalog::{Catalog, Voice};
use ce_own_models::dsp::estimate_f0;
use ce_own_models::phonemize::Phonemizer;
use ce_own_models::voice::{
    CHUNK_SAMPLES, OUTPUT_RATE, SPEED_RESPONSE, TARGET_F0_KEY, VoiceEngine, VoiceLoader,
};
use ce_own_models::{OWN_ID, OwnSynthesizer};
use communication_engine::delivery::{
    SpeechSynthesizer, SynthesisFactory, SynthesisInput, SynthesisJob,
};

const RATE: u32 = 22_050;

/// Phonemes = the text; "FAIL" fails.
#[derive(Debug)]
struct EchoPhonemes;
impl Phonemizer for EchoPhonemes {
    fn phonemize(&self, _voice: &str, text: &str) -> Result<String, CeError> {
        if text.contains("FAIL") {
            return Err(CeError::new(
                ErrorCategory::Internal,
                "stub.phonemes",
                "stub",
            ));
        }
        Ok(text.to_owned())
    }
}

/// A steady tone at the voice's pitch, 20 ms per phoneme at speed 1,
/// length ∝ speed^-SPEED_RESPONSE (like the real voices on average).
struct Tone(f64);
impl VoiceEngine for Tone {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn speak(&mut self, phonemes: &str, speed: f32) -> Result<Vec<f32>, CeError> {
        let secs = phonemes.chars().count() as f64 * 0.02 * f64::from(speed).powf(-SPEED_RESPONSE);
        let n = (secs * f64::from(RATE)) as usize;
        Ok((0..n)
            .map(|i| {
                let t = i as f64 / f64::from(RATE);
                let w = 2.0 * std::f64::consts::PI * self.0 * t;
                (0.3 * w.sin() + 0.15 * (2.0 * w).sin() + 0.05 * (3.0 * w).sin()) as f32
            })
            .collect())
    }
}

#[derive(Debug, Default)]
struct ToneLoader {
    loads: Arc<Mutex<Vec<String>>>,
}
impl VoiceLoader for ToneLoader {
    fn load(&self, _c: &Catalog, v: &Voice) -> Result<Box<dyn VoiceEngine>, CeError> {
        self.loads.lock().unwrap().push(v.id.clone());
        // The voice's real pitch is in its id: "low-110" speaks at 110 Hz.
        let f0: f64 = v.id.rsplit('-').next().unwrap().parse().unwrap();
        Ok(Box::new(Tone(f0)))
    }
}

fn voice(lang: &str, id: &str, f0: Option<u32>) -> String {
    let f0 = f0.map_or(String::new(), |f| format!(",\"f0_hz\":{f}"));
    format!(
        r#"{{"lang":"{lang}","id":"{id}","path":"v","model":"m.onnx","espeak":"{lang}","licence":"l","credit":"c"{f0}}}"#
    )
}

fn synth(voices: &[String], max_loaded: usize) -> (OwnSynthesizer, Arc<Mutex<Vec<String>>>) {
    let text = format!(r#"{{"version":1,"voices":[{}]}}"#, voices.join(","));
    let catalog = Catalog::parse(&text, Path::new("/m")).unwrap();
    let loader = ToneLoader::default();
    let loads = loader.loads.clone();
    let s = OwnSynthesizer::new(
        catalog,
        Arc::new(EchoPhonemes),
        Box::new(loader),
        max_loaded,
    );
    (s, loads)
}

fn standard() -> (OwnSynthesizer, Arc<Mutex<Vec<String>>>) {
    synth(
        &[
            voice("hu", "low-110", Some(110)),
            voice("hu", "high-210", Some(210)),
            voice("de", "de-140", None),
            voice("en", "en-120", None),
        ],
        4,
    )
}

fn input(
    lang: Option<&str>,
    text: &str,
    tune: impl FnOnce(&mut VoiceCreationConfig),
) -> SynthesisInput {
    let mut voice = VoiceCreationConfig {
        preset: Some("server".into()),
        ..Default::default()
    };
    tune(&mut voice);
    SynthesisInput {
        text: text.into(),
        language: lang.map(|l| LanguageTag::parse(l).unwrap()),
        voice,
        mode: CreationMode::Preset,
    }
}

fn job(input: &SynthesisInput, rate: u32) -> SynthesisJob<'_> {
    SynthesisJob {
        delivery: DeliveryId::from_uuid(uuid::Uuid::from_u128(1)),
        input,
        sample_rate: rate,
        attempt: 1,
    }
}

/// All samples of a job, checking every chunk.
fn speak(s: &mut OwnSynthesizer, input: &SynthesisInput) -> Result<Vec<f32>, CeError> {
    let mut stream = s.start(&job(input, OUTPUT_RATE))?;
    let mut out = Vec::new();
    let mut seq = 0;
    while let Some(c) = stream.next_chunk()? {
        assert_eq!(c.sequence, seq);
        assert_eq!((c.sample_rate, c.channels), (OUTPUT_RATE, 1));
        assert!(!c.samples.is_empty() && c.samples.len() <= CHUNK_SAMPLES);
        assert!(c.samples.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        out.extend(c.samples);
        seq += 1;
    }
    Ok(out)
}

fn pitch(samples: &[f32]) -> f32 {
    estimate_f0(samples, OUTPUT_RATE).unwrap()
}

fn near(got: f32, want: f32, tolerance: f32) -> bool {
    (got / want - 1.0).abs() < tolerance
}

const TEXT: &str = "A sentence that is long enough to measure. And another one, with a clause!";

#[test]
fn capabilities_without_loading() {
    let (s, loads) = standard();
    let caps = SynthesisFactory::capabilities(&s);
    assert_eq!(caps.adapter, OWN_ID);
    assert_eq!(caps.sample_rates, [OUTPUT_RATE]);
    assert_eq!(caps.modes, [CreationMode::Preset]);
    let langs: Vec<&str> = caps.languages.iter().map(|l| l.primary()).collect();
    assert_eq!(langs, ["de", "en", "hu"]);
    assert!(loads.lock().unwrap().is_empty());
}

#[test]
fn speaks_at_the_voice_pitch() {
    let (mut s, _) = standard();
    let out = speak(&mut s, &input(Some("hu"), TEXT, |_| {})).unwrap();
    assert!(near(pitch(&out), 110.0, 0.03), "{}", pitch(&out));
    // 20 ms per phoneme character; the two sentences are spoken apart
    // (the space between them is not spoken).
    let want = (TEXT.chars().count() - 1) as f32 * 0.02;
    let got = out.len() as f32 / OUTPUT_RATE as f32;
    assert!(near(got, want, 0.05), "{got} vs {want}");
}

#[test]
fn pitch_shift_keeps_the_tempo() {
    let (mut s, _) = standard();
    let plain = speak(&mut s, &input(Some("hu"), TEXT, |_| {})).unwrap();
    for st in [4.0f32, -4.0] {
        let shifted = speak(
            &mut s,
            &input(Some("hu"), TEXT, |v| v.prosody.pitch_shift_st = st),
        )
        .unwrap();
        let want = 110.0 * 2f32.powf(st / 12.0);
        assert!(
            near(pitch(&shifted), want, 0.03),
            "{st}: {}",
            pitch(&shifted)
        );
        assert!(
            near(shifted.len() as f32, plain.len() as f32, 0.02),
            "{st}: length"
        );
    }
}

#[test]
fn rate_and_energy() {
    let (mut s, _) = standard();
    let plain = speak(&mut s, &input(Some("hu"), TEXT, |_| {})).unwrap();
    let fast = speak(&mut s, &input(Some("hu"), TEXT, |v| v.prosody.rate = 1.5)).unwrap();
    assert!(near(fast.len() as f32 * 1.5, plain.len() as f32, 0.03));
    let quiet = speak(&mut s, &input(Some("hu"), TEXT, |v| v.prosody.energy = 0.5)).unwrap();
    let peak = |a: &[f32]| a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(near(peak(&quiet), peak(&plain) * 0.5, 0.02));
    let loud = speak(&mut s, &input(Some("hu"), TEXT, |v| v.prosody.energy = 2.0)).unwrap();
    assert!(peak(&loud) <= ce_own_models::dsp::PEAK + 1e-6);
}

fn target(hz: f64) -> impl FnOnce(&mut VoiceCreationConfig) {
    move |v| {
        v.extensions
            .insert(TARGET_F0_KEY.into(), ExtensionValue::Number(hz));
    }
}

#[test]
fn chooses_the_voice_nearest_the_speaker() {
    let (mut s, loads) = standard();
    // Nearest is high-210, moved down to 200.
    let out = speak(&mut s, &input(Some("hu"), TEXT, target(200.0))).unwrap();
    assert!(near(pitch(&out), 200.0, 0.03), "{}", pitch(&out));
    // Nearest is low-110; the move towards 150 stops at +4 semitones.
    let out = speak(&mut s, &input(Some("hu"), TEXT, target(150.0))).unwrap();
    assert!(
        near(pitch(&out), 110.0 * 2f32.powf(4.0 / 12.0), 0.03),
        "{}",
        pitch(&out)
    );
    // Catalogue pitches: choosing loaded only the voices used.
    assert_eq!(*loads.lock().unwrap(), ["high-210", "low-110"]);
    // A preset naming a voice wins over the register.
    let out = speak(
        &mut s,
        &input(Some("hu"), TEXT, |v| {
            v.preset = Some("high-210".into());
        }),
    )
    .unwrap();
    assert!(near(pitch(&out), 210.0, 0.03));
}

#[test]
fn measures_a_voice_without_catalogue_pitch() {
    let (mut s, _) = synth(&[voice("de", "a-100", None), voice("de", "b-190", None)], 4);
    assert!(near(s.voice_pitch("b-190").unwrap().unwrap(), 190.0, 0.03));
    let out = speak(&mut s, &input(Some("de"), TEXT, target(180.0))).unwrap();
    assert!(near(pitch(&out), 180.0, 0.03), "{}", pitch(&out));
}

#[test]
fn refusals_and_failures() {
    let (mut s, _) = standard();
    let ok = input(Some("hu"), TEXT, |_| {});
    let code = |r: Result<
        Box<dyn communication_engine::delivery::SynthesisStream + '_>,
        CeError,
    >| { r.err().map(|e| e.code().to_owned()) };
    assert_eq!(
        code(s.start(&job(&ok, 16_000))).as_deref(),
        Some("own.sample_rate")
    );
    let fr = input(Some("fr"), TEXT, |_| {});
    assert_eq!(
        code(s.start(&job(&fr, OUTPUT_RATE))).as_deref(),
        Some("own.no_voice")
    );
    let none = input(None, TEXT, |_| {});
    assert_eq!(
        code(s.start(&job(&none, OUTPUT_RATE))).as_deref(),
        Some("own.no_language")
    );
    // The voice config's language counts when the input has none.
    let from_voice = input(None, TEXT, |v| {
        v.language = Some(LanguageTag::parse("de").unwrap())
    });
    assert!(speak(&mut s, &from_voice).is_ok());
    // A failure in the first sentence is reported at start...
    let first = input(Some("hu"), "FAIL now. Fine.", |_| {});
    assert_eq!(
        code(s.start(&job(&first, OUTPUT_RATE))).as_deref(),
        Some("stub.phonemes")
    );
    // ...a later one when its audio is pulled, never skipped.
    let later = input(Some("hu"), "Fine. FAIL later.", |_| {});
    assert_eq!(speak(&mut s, &later).unwrap_err().code(), "stub.phonemes");
    // Nothing speakable: no audio, no error.
    assert!(
        speak(&mut s, &input(Some("hu"), " ?! ", |_| {}))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn loaded_voices_are_bounded() {
    let (mut s, loads) = synth(
        &[
            voice("de", "de-140", Some(140)),
            voice("en", "en-120", Some(120)),
        ],
        1,
    );
    for lang in ["de", "en", "de"] {
        speak(&mut s, &input(Some(lang), "Hi.", |_| {})).unwrap();
    }
    assert_eq!(*loads.lock().unwrap(), ["de-140", "en-120", "de-140"]);
}
