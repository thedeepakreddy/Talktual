//! Speak stdin text with the installed voices and write a WAV file:
//! `speak MODELS_DIR LANG OUT.wav [pitch_st] [rate] [energy] [target_f0_hz]`.
#![allow(clippy::print_stdout)]
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ce_core::ids::DeliveryId;
use ce_core::speech::LanguageTag;
use ce_core::voice::{CreationMode, ExtensionValue, VoiceCreationConfig};
use ce_own_models::phonemize::EspeakProcess;
use ce_own_models::voice::{OUTPUT_RATE, TARGET_F0_KEY};
use communication_engine::delivery::{SpeechSynthesizer, SynthesisInput, SynthesisJob};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: f32| a.get(i).map_or(d, |s| s.parse().unwrap());
    let catalog = ce_own_models::Catalog::open(std::path::Path::new(&a[0])).expect("catalogue");
    let espeak = Arc::new(EspeakProcess::new("espeak-ng", 4, Duration::from_secs(5)));
    let mut synth = ce_own_models::OwnSynthesizer::piper(catalog, espeak, 4);
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    let mut voice = VoiceCreationConfig {
        preset: Some(std::env::var("PRESET").unwrap_or_else(|_| "server".into())),
        ..Default::default()
    };
    voice.prosody.pitch_shift_st = num(3, 0.0);
    voice.prosody.rate = num(4, 1.0);
    voice.prosody.energy = num(5, 1.0);
    if let Some(f) = a.get(6) {
        voice.extensions.insert(
            TARGET_F0_KEY.into(),
            ExtensionValue::Number(f.parse().unwrap()),
        );
    }
    let input = SynthesisInput {
        text,
        language: Some(LanguageTag::parse(&a[1]).unwrap()),
        voice,
        mode: CreationMode::Preset,
    };
    let job = SynthesisJob {
        delivery: DeliveryId::from_uuid(uuid::Uuid::from_u128(1)),
        input: &input,
        sample_rate: OUTPUT_RATE,
        attempt: 1,
    };
    let t0 = Instant::now();
    synth.preload(&a[1]).expect("voice");
    println!("voice load {} ms", t0.elapsed().as_millis());
    if std::env::var_os("SHOW_PITCH").is_some() {
        for v in ce_own_models::Catalog::open(std::path::Path::new(&a[0]))
            .unwrap()
            .voices
        {
            println!("{} pitch {:?} Hz", v.id, synth.voice_pitch(&v.id).unwrap());
        }
    }
    let t0 = Instant::now();
    let mut stream = synth.start(&job).expect("start");
    let first = t0.elapsed();
    let mut samples = Vec::new();
    while let Some(c) = stream.next_chunk().expect("chunk") {
        samples.extend(c.samples);
    }
    let total = t0.elapsed();
    let secs = samples.len() as f64 / f64::from(OUTPUT_RATE);
    let f0 = ce_own_models::dsp::estimate_f0(&samples, OUTPUT_RATE);
    println!(
        "first audio {} ms, all {} ms, audio {secs:.2} s, pitch {f0:?} Hz",
        first.as_millis(),
        total.as_millis()
    );
    let mut f = std::fs::File::create(&a[2]).unwrap();
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|s| ((s * 32767.0) as i16).to_le_bytes())
        .collect();
    let mut h = Vec::new();
    h.extend(b"RIFF");
    h.extend((36 + data.len() as u32).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend(1u16.to_le_bytes());
    h.extend(1u16.to_le_bytes());
    h.extend(OUTPUT_RATE.to_le_bytes());
    h.extend((OUTPUT_RATE * 2).to_le_bytes());
    h.extend(2u16.to_le_bytes());
    h.extend(16u16.to_le_bytes());
    h.extend(b"data");
    h.extend((data.len() as u32).to_le_bytes());
    f.write_all(&h).unwrap();
    f.write_all(&data).unwrap();
}
