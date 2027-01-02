//! Run the bridge with CE's **scripted** recognizer, for end-to-end testing
//! without the speech model: every recognition "hears" the same scripted
//! sentence, "hello world again", whatever the microphone picks up. It is
//! test output, not recognition. Everything else (the engine, the Engine
//! Lab protocol, the `/api/v1` gateway) is the real bridge.
//!
//! ```text
//! cargo run --example scripted_bridge [-- --listen 127.0.0.1:8091] [--allow-origin ORIGIN]... [--own-stub] [--print-config]
//! ```
//!
//! `--own-stub` adds **stub** own models for the browser tests: a
//! "translator" for English ↔ Spanish that tags the text
//! (`[en>es hello]`) and a "voice" for Spanish only that is a steady tone.
//! Test output, not translation or speech.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::process::ExitCode;

use ce_core::speech::{LanguageSupport, LanguageTag};
use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use talktual_bridge::own::Own;
use talktual_bridge::{API_PATH, Bridge, BridgeConfig, config_text};

mod stub {
    use std::path::Path;
    use std::sync::Arc;

    use ce_core::CeError;
    use ce_own_models::catalog::{Catalog, Direction, Voice};
    use ce_own_models::phonemize::Phonemizer;
    use ce_own_models::translate::{DirectionLoader, SentenceTranslator};
    use ce_own_models::voice::{VoiceEngine, VoiceLoader};
    use ce_own_models::{OwnSynthesizer, OwnTranslator};
    use talktual_bridge::own::Own;

    const CATALOG: &str = r#"{"version":1,
      "translation":[
        {"from":"en","to":"es","path":"stub","licence":"test","credit":"test"},
        {"from":"es","to":"en","path":"stub","licence":"test","credit":"test"}],
      "voices":[{"lang":"es","id":"stub-es","path":"stub","model":"stub.onnx","espeak":"es","f0_hz":150,"licence":"test","credit":"test"}]}"#;

    #[derive(Debug)]
    struct Tagger;
    struct Tag(String);
    impl SentenceTranslator for Tag {
        fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
            // Every 7 becomes a 1, so the engine's number check has
            // something to catch in the browser test.
            Ok(format!("[{} {}]", self.0, text.replace('7', "1")))
        }
    }
    impl DirectionLoader for Tagger {
        fn load(
            &self,
            _c: &Catalog,
            d: &Direction,
        ) -> Result<Box<dyn SentenceTranslator>, CeError> {
            Ok(Box::new(Tag(format!("{}>{}", d.from, d.to))))
        }
    }

    #[derive(Debug)]
    struct Echo;
    impl Phonemizer for Echo {
        fn phonemize(&self, _v: &str, t: &str) -> Result<String, CeError> {
            Ok(t.to_owned())
        }
    }

    /// A 150 Hz tone, 40 ms per character.
    struct Tone;
    impl VoiceEngine for Tone {
        fn sample_rate(&self) -> u32 {
            22_050
        }
        fn speak(&mut self, phonemes: &str, speed: f32) -> Result<Vec<f32>, CeError> {
            let n = (phonemes.chars().count() as f32 * 0.04 / speed * 22_050.0) as usize;
            Ok((0..n)
                .map(|i| 0.2 * (2.0 * std::f32::consts::PI * 150.0 * i as f32 / 22_050.0).sin())
                .collect())
        }
    }
    #[derive(Debug)]
    struct Tones;
    impl VoiceLoader for Tones {
        fn load(&self, _c: &Catalog, _v: &Voice) -> Result<Box<dyn VoiceEngine>, CeError> {
            Ok(Box::new(Tone))
        }
    }

    pub(crate) fn own() -> Result<Own, CeError> {
        let c = Catalog::parse(CATALOG, Path::new("/stub"))?;
        Ok(Own {
            translator: Some(OwnTranslator::new(c.clone(), Box::new(Tagger), 2)),
            synthesizer: Some(OwnSynthesizer::new(c, Arc::new(Echo), Box::new(Tones), 1)),
        })
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let mut listen = "127.0.0.1:8091".to_owned();
    let mut extra_origins = Vec::new();
    let mut print_config = false;
    let mut cfg = BridgeConfig::default();
    let mut own_stub = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--listen" => listen = args.next().unwrap_or(listen),
            "--allow-origin" => extra_origins.extend(args.next()),
            "--print-config" => print_config = true,
            "--services" => cfg.services = args.next(),
            "--own-stub" => own_stub = true,
            "--rate-limit-per-minute" => {
                cfg.requests_per_minute = args.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            "--trust-proxy" => cfg.trust_proxy = true,
            "--max-connections-per-client" => {
                cfg.max_connections_per_client =
                    args.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            other => {
                eprintln!(
                    "unknown argument: {other} (usage: scripted_bridge [--listen ADDR] [--allow-origin ORIGIN]... [--services URL] [--rate-limit-per-minute N] [--trust-proxy] [--max-connections-per-client N] [--own-stub] [--print-config])"
                );
                return ExitCode::FAILURE;
            }
        }
    }
    let Ok(en) = LanguageTag::parse("en") else {
        return ExitCode::FAILURE;
    };
    let factory =
        ScriptedFactory::new(vec![UtteranceScript::progressive("hello world again", 200)])
            .with_capabilities(move |c| c.languages = LanguageSupport::Fixed(vec![en.clone()]));
    cfg.allowed_origins.extend(extra_origins);
    if print_config {
        // The same settings as the bridge binary; the recognizer differs.
        print!("{}", config_text(&cfg));
        return ExitCode::SUCCESS;
    }
    let own = if own_stub {
        match stub::own() {
            Ok(o) => o,
            Err(e) => {
                eprintln!("stub own models: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        Own::default()
    };
    let bridge = match Bridge::start_with(factory, cfg.clone(), own).await {
        Ok(b) => b,
        Err(e) => {
            eprintln!("engine failed to start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {listen}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("SCRIPTED recognizer: every recognition returns \"hello world again\" (test output)");
    if own_stub {
        println!("STUB own models: tagging translator en<->es, tone voice for es (test output)");
    }
    println!(
        "talktual-bridge listening on ws://{listen} (Engine Lab) and ws://{listen}{API_PATH} (API); origins: {:?}",
        cfg.allowed_origins
    );
    tokio::select! {
        () = bridge.clone().serve(listener) => {}
        _ = tokio::signal::ctrl_c() => println!("shutting down"),
    }
    let _ = bridge.shutdown().await;
    ExitCode::SUCCESS
}
