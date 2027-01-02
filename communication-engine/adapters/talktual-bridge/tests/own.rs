//! `talktual.default` and the own adapters over a real WebSocket on
//! 127.0.0.1, with **stub** models (no model files, no espeak-ng, no
//! network): the stub translator tags the text with its direction, the
//! stub voice is a steady tone at the voice's pitch. The stub translator
//! also turns every 7 into a 1, so the engine's verifier has a number to
//! catch.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ce_core::speech::{LanguageSupport, LanguageTag};
use ce_core::{CeError, ErrorCategory};
use ce_own_models::catalog::{Catalog, Direction, Voice};
use ce_own_models::phonemize::Phonemizer;
use ce_own_models::translate::{DirectionLoader, SentenceTranslator};
use ce_own_models::voice::{SPEED_RESPONSE, VoiceEngine, VoiceLoader};
use ce_own_models::{OwnSynthesizer, OwnTranslator};
use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use talktual_bridge::own::Own;
use talktual_bridge::{Bridge, BridgeConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const CATALOG: &str = r#"{"version":1,
  "translation":[
    {"from":"en","to":"hu","path":"a","licence":"l","credit":"c"},
    {"from":"hu","to":"en","path":"b","licence":"l","credit":"c"}],
  "voices":[{"lang":"hu","id":"anna-110","path":"v","model":"m.onnx","espeak":"hu","f0_hz":110,"licence":"l","credit":"c"}]}"#;

#[derive(Debug)]
struct Tagger;
struct Tag(String);
impl SentenceTranslator for Tag {
    fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
        Ok(format!("[{} {}]", self.0, text.replace('7', "1")))
    }
}
impl DirectionLoader for Tagger {
    fn load(&self, _c: &Catalog, d: &Direction) -> Result<Box<dyn SentenceTranslator>, CeError> {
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

const RATE: u32 = 22_050;
struct Tone(f64);
impl VoiceEngine for Tone {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn speak(&mut self, phonemes: &str, speed: f32) -> Result<Vec<f32>, CeError> {
        let secs = phonemes.chars().count() as f64 * 0.02 * f64::from(speed).powf(-SPEED_RESPONSE);
        Ok((0..(secs * f64::from(RATE)) as usize)
            .map(|i| {
                let w = 2.0 * std::f64::consts::PI * self.0 * i as f64 / f64::from(RATE);
                (0.3 * w.sin() + 0.15 * (2.0 * w).sin()) as f32
            })
            .collect())
    }
}
#[derive(Debug)]
struct Tones;
impl VoiceLoader for Tones {
    fn load(&self, _c: &Catalog, v: &Voice) -> Result<Box<dyn VoiceEngine>, CeError> {
        let f0 = v
            .f0_hz
            .ok_or_else(|| CeError::new(ErrorCategory::Internal, "stub", "stub"))?;
        Ok(Box::new(Tone(f64::from(f0))))
    }
}

fn stub_own() -> Own {
    let c = Catalog::parse(CATALOG, Path::new("/m")).unwrap();
    Own {
        translator: Some(OwnTranslator::new(c.clone(), Box::new(Tagger), 4)),
        synthesizer: Some(OwnSynthesizer::new(c, Arc::new(Echo), Box::new(Tones), 2)),
    }
}

async fn serve(own: Own) -> String {
    let en = LanguageTag::parse("en").unwrap();
    let factory = ScriptedFactory::new(vec![UtteranceScript::progressive("hello", 100)])
        .with_capabilities(move |c| c.languages = LanguageSupport::Fixed(vec![en.clone()]));
    let bridge = Bridge::start_with(factory, BridgeConfig::default(), own)
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(bridge.serve(listener));
    url
}

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    seen: Vec<Value>,
    heard: Vec<i16>,
}

impl Client {
    async fn connect(url: &str) -> Self {
        let (ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        Self {
            ws,
            seen: Vec::new(),
            heard: Vec::new(),
        }
    }

    async fn send(&mut self, v: Value) {
        self.ws
            .send(Message::Text(v.to_string().into()))
            .await
            .unwrap();
    }

    async fn until(&mut self, want: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let Ok(Some(Ok(m))) = tokio::time::timeout_at(deadline, self.ws.next()).await else {
                panic!("not received; seen {:?}", self.seen);
            };
            match m {
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    self.seen.push(v.clone());
                    if want(&v) {
                        return v;
                    }
                }
                Message::Binary(b) => self.heard.extend(
                    b[8..]
                        .chunks_exact(2)
                        .map(|c| i16::from_le_bytes([c[0], c[1]])),
                ),
                _ => {}
            }
        }
    }

    async fn start_text(&mut self, lang: &str, target: &str) -> Value {
        self.send(json!({
            "type": "start", "lang": lang, "sampleRate": 16000, "input": "text",
            "translation": {
                "target": target, "adapter": "talktual.default",
                "source": {"policy": "explicit", "language": lang},
                "budget": {"deadline_ms": 10000}
            }
        }))
        .await;
        self.until(|v| v["type"] == "ready" || v["type"] == "error")
            .await
    }

    async fn open_default_voice(&mut self) -> Value {
        self.send(
            json!({"type":"speech-open","audio":1,"config":{"synthesizer":"talktual.default"}}),
        )
        .await;
        self.until(|v| v["type"] == "speech-ready" || v["type"] == "error")
            .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn default_translation_is_the_own_translator_without_cloud_consent() {
    let url = serve(stub_own()).await;
    let mut c = Client::connect(&url).await;
    let ready = c.start_text("en", "hu").await;
    assert_eq!(ready["type"], "ready", "{ready}");
    c.send(json!({"type":"text","text":"Hello there. How are you?","final":true}))
        .await;
    let t = c
        .until(|v| v["type"] == "translated" || v["type"] == "untranslated")
        .await;
    assert_eq!(t["type"], "translated", "{t}");
    assert_eq!(t["adapter"], "talktual.own");
    assert_eq!(t["text"], "[en>hu Hello there.] [en>hu How are you?]");
    c.send(json!({"type":"stop"})).await;
    c.until(|v| v["type"] == "end").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_number_is_marked_for_checking() {
    let url = serve(stub_own()).await;
    let mut c = Client::connect(&url).await;
    assert_eq!(c.start_text("en", "hu").await["type"], "ready");
    c.send(json!({"type":"text","text":"The bus leaves at 7:30.","final":true}))
        .await;
    let t = c.until(|v| v["type"] == "translated").await;
    assert_eq!(t["text"], "[en>hu The bus leaves at 1:30.]");
    assert_eq!(t["check"], json!(["number_mismatch"]), "{t}");
    // A number kept (in the target's format) is not marked.
    c.send(json!({"type":"text","text":"It costs 25,50 euros.","final":true}))
        .await;
    let t = c.until(|v| v["type"] == "translated").await;
    assert!(t.get("check").is_none(), "{t}");
    // Two numbers, one of them changed: marked once.
    c.send(json!({"type":"text","text":"Platform 2 at 17:45.","final":true}))
        .await;
    let t = c.until(|v| v["type"] == "translated").await;
    assert_eq!(t["text"], "[en>hu Platform 2 at 11:45.]");
    assert_eq!(t["check"], json!(["number_mismatch"]), "{t}");
    // Thousands grouping kept as written: not marked.
    c.send(json!({"type":"text","text":"1,000,000 people came.","final":true}))
        .await;
    let t = c.until(|v| v["type"] == "translated").await;
    assert!(t.get("check").is_none(), "{t}");
    c.send(json!({"type":"stop"})).await;
    c.until(|v| v["type"] == "end").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pair_the_own_models_lack_is_untranslated_not_invented() {
    let url = serve(stub_own()).await;
    let mut c = Client::connect(&url).await;
    assert_eq!(c.start_text("de", "hu").await["type"], "ready");
    c.send(json!({"type":"text","text":"Guten Tag.","final":true}))
        .await;
    let t = c
        .until(|v| v["type"] == "translated" || v["type"] == "untranslated")
        .await;
    assert!(
        t.get("check").is_none(),
        "an untranslated phrase has nothing to check: {t}"
    );
    assert_eq!(t["type"], "untranslated", "{t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_any_translator_the_default_is_refused() {
    let url = serve(Own::default()).await;
    let mut c = Client::connect(&url).await;
    let e = c.start_text("en", "hu").await;
    assert_eq!(e["type"], "error");
    assert_eq!(e["code"], "bridge.no_translator");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_own_voice_speaks_shaped_towards_the_speaker() {
    let url = serve(stub_own()).await;
    let mut c = Client::connect(&url).await;
    let ready = c.open_default_voice().await;
    assert_eq!(ready["type"], "speech-ready", "{ready}");
    assert_eq!(ready["status"]["synthesizer"], "talktual.own");
    assert_eq!(ready["status"]["scripted"], false);
    // No remote consent asked for, none needed: the voice runs in process.
    c.send(
        json!({"type":"speech-say","text":"Szia, hogy vagy ma reggel?","lang":"hu",
                  "shape":{"targetF0Hz":200,"rate":1.0}}),
    )
    .await;
    c.until(|v| {
        v["type"] == "speech" && v["op"] == "status" && v["result"]["counters"]["completed"] == 1
    })
    .await;
    let audio: Vec<f32> = c.heard.iter().map(|&s| f32::from(s) / 32_768.0).collect();
    let f0 = ce_own_models::dsp::estimate_f0(&audio, 24_000).expect("voiced audio");
    // The only voice (110 Hz) moves towards 200 Hz by at most 4 semitones.
    let want = 110.0 * 2f32.powf(4.0 / 12.0);
    assert!((f0 / want - 1.0).abs() < 0.05, "{f0} vs {want}");
}

#[tokio::test(flavor = "multi_thread")]
async fn other_languages_and_bad_shapes_are_refused() {
    let url = serve(stub_own()).await;
    let mut c = Client::connect(&url).await;
    assert_eq!(c.open_default_voice().await["type"], "speech-ready");
    c.send(json!({"type":"speech-say","text":"こんにちは","lang":"ja"}))
        .await;
    let e = c.until(|v| v["type"] == "error").await;
    assert_eq!(e["code"], "bridge.voice_language");
    c.send(json!({"type":"speech-say","text":"Szia","lang":"hu","shape":{"rate":5}}))
        .await;
    let e = c
        .until(|v| v["type"] == "error" && v["code"] != "bridge.voice_language")
        .await;
    assert_eq!(e["code"], "bridge.bad_shape");
    c.send(json!({"type":"speech-say","text":"Szia","lang":"hu","shape":{"voice":"x"}}))
        .await;
    let e = c
        .until(|v| v["type"] == "error" && v["code"] != "bridge.bad_shape")
        .await;
    assert_eq!(e["code"], "bridge.bad_message", "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_any_voice_the_default_is_refused() {
    let url = serve(Own::default()).await;
    let mut c = Client::connect(&url).await;
    let e = c.open_default_voice().await;
    assert_eq!(e["code"], "bridge.no_voice", "{e}");
}
