//! Text sessions and the `talktual.services` adapters over a real WebSocket
//! on 127.0.0.1, against a **stub** Talktual server (a few lines of HTTP on
//! a loopback port): no provider, no network, no key. The stub translates by
//! tagging the text and speaks a constant PCM level, so what reaches the
//! client can be traced back exactly.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ce_core::speech::{LanguageSupport, LanguageTag};
use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use talktual_bridge::{Bridge, BridgeConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// Sample value of the stub's speech.
const LEVEL: i16 = 1_000;
/// Samples of one stub utterance (250 ms at 24 kHz).
const SPOKEN: usize = 6_000;

#[derive(Default)]
struct Stub {
    translations: AtomicUsize,
    speeches: AtomicUsize,
    /// Answer `/api/tts` with this status instead of audio.
    tts_status: Option<u16>,
    /// A translation of "HANG" waits for this.
    release: tokio::sync::Notify,
}

async fn handle(mut tcp: TcpStream, stub: Arc<Stub>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head, body) = loop {
        let n = tcp.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..i]).to_string();
            let len: usize = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())?
                })
                .unwrap_or(0);
            while buf.len() < i + 4 + len {
                let n = tcp.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            break (head, buf[i + 4..i + 4 + len].to_vec());
        }
    };
    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (status, headers, payload): (u16, String, Vec<u8>) = if head
        .starts_with("POST /api/translate")
    {
        stub.translations.fetch_add(1, Ordering::SeqCst);
        if req["text"] == "HANG" {
            stub.release.notified().await;
        }
        if req["to"] == "xx" {
            (
                400,
                String::new(),
                br#"{"error":"unsupported_language"}"#.to_vec(),
            )
        } else {
            let text = format!(
                "[{}>{}] {}",
                req["from"].as_str().unwrap_or("?"),
                req["to"].as_str().unwrap_or("?"),
                req["text"].as_str().unwrap_or("")
            );
            (
                200,
                "Content-Type: application/json\r\n".into(),
                json!({"text": text, "provider": "stub"})
                    .to_string()
                    .into_bytes(),
            )
        }
    } else if head.starts_with("POST /api/tts") {
        stub.speeches.fetch_add(1, Ordering::SeqCst);
        match stub.tts_status {
            Some(s) => (
                s,
                String::new(),
                br#"{"error":"No ElevenLabs key configured","fallback":"browser"}"#.to_vec(),
            ),
            None => (
                200,
                "Content-Type: audio/pcm\r\nX-Audio-Format: pcm\r\nX-Sample-Rate: 24000\r\n".into(),
                [LEVEL; SPOKEN]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect(),
            ),
        }
    } else {
        (404, String::new(), Vec::new())
    };
    let response = format!(
        "HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = tcp.write_all(response.as_bytes()).await;
    let _ = tcp.write_all(&payload).await;
    let _ = tcp.shutdown().await;
}

async fn stub_server(stub: Arc<Stub>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            tokio::spawn(handle(tcp, stub.clone()));
        }
    });
    url
}

async fn serve(services: Option<String>, rate: u32) -> String {
    let en = LanguageTag::parse("en").unwrap();
    let factory = ScriptedFactory::new(vec![UtteranceScript::progressive("hello", 100)])
        .with_capabilities(move |c| c.languages = LanguageSupport::Fixed(vec![en.clone()]));
    let cfg = BridgeConfig {
        services,
        requests_per_minute: rate,
        ..BridgeConfig::default()
    };
    let bridge = Bridge::start(factory, cfg).await.unwrap();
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
            let m = tokio::time::timeout_at(deadline, self.ws.next()).await;
            let Ok(Some(Ok(m))) = m else {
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
                Message::Binary(b) => {
                    self.heard.extend(
                        b[8..]
                            .chunks_exact(2)
                            .map(|c| i16::from_le_bytes([c[0], c[1]])),
                    );
                }
                _ => {}
            }
        }
    }

    async fn until_type(&mut self, ty: &str) -> Value {
        self.until(|v| v["type"] == ty).await
    }

    async fn start_text(&mut self, lang: &str, target: &str, cloud: bool) -> Value {
        self.send(json!({
            "type": "start", "lang": lang, "sampleRate": 16000, "input": "text", "cloud": cloud,
            "translation": {
                "target": target, "adapter": "talktual.services",
                "source": {"policy": "explicit", "language": lang},
                "privacy": {"allow_remote": cloud},
                "budget": {"deadline_ms": 10000}
            }
        }))
        .await;
        self.until(|v| v["type"] == "ready" || v["type"] == "error")
            .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn heard_text_is_recognized_translated_and_ordered_by_the_engine() {
    let stub = Arc::new(Stub::default());
    let url = serve(Some(stub_server(stub.clone()).await), 0).await;
    let mut c = Client::connect(&url).await;
    // Hindi in, Spanish out: a language the engine's own recognizer lacks.
    let ready = c.start_text("hi-IN", "es", true).await;
    assert_eq!(ready["type"], "ready", "{ready}");
    assert_eq!(ready["adapter"], "talktual.host-text");

    c.send(json!({"type":"text","text":"नमस्ते"})).await;
    let p = c.until_type("partial").await;
    assert_eq!(
        format!(
            "{}{}",
            p["committed"].as_str().unwrap(),
            p["provisional"].as_str().unwrap()
        ),
        "नमस्ते"
    );
    c.send(json!({"type":"text","text":"नमस्ते दोस्त","final":true}))
        .await;
    let f = c.until_type("final").await;
    assert_eq!(f["text"], "नमस्ते दोस्त");
    let t = c.until_type("translated").await;
    assert_eq!(t["utterance"], f["utterance"]);
    assert_eq!(t["text"], "[hi>es] नमस्ते दोस्त");
    assert_eq!(t["adapter"], "talktual.services");
    assert_eq!(t["target"], "es");

    // A second phrase is its own utterance, translated after the first.
    c.send(json!({"type":"text","text":"फिर मिलेंगे","final":true}))
        .await;
    let f2 = c.until_type("final").await;
    assert!(f2["utterance"].as_u64() > f["utterance"].as_u64());
    let t2 = c.until_type("translated").await;
    assert_eq!(t2["utterance"], f2["utterance"]);
    assert_eq!(t2["text"], "[hi>es] फिर मिलेंगे");
    // Finals only: partials are not sent to the provider.
    assert_eq!(stub.translations.load(Ordering::SeqCst), 2);

    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
    // Nothing else was translated (the empty tail utterance is not).
    assert_eq!(stub.translations.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_cloud_consent_the_services_translator_is_refused() {
    let stub = Arc::new(Stub::default());
    let url = serve(Some(stub_server(stub.clone()).await), 0).await;
    let mut c = Client::connect(&url).await;
    let r = c.start_text("en", "es", false).await;
    assert_eq!(r["type"], "error", "{r}");
    assert_eq!(stub.translations.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_services_the_adapter_does_not_exist() {
    let url = serve(None, 0).await;
    let mut c = Client::connect(&url).await;
    let r = c.start_text("en", "es", true).await;
    assert_eq!(r["type"], "error", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unsupported_pair_is_reported_not_invented() {
    let stub = Arc::new(Stub::default());
    let url = serve(Some(stub_server(stub.clone()).await), 0).await;
    let mut c = Client::connect(&url).await;
    // "xx" is not a server language: the engine says so per utterance,
    // without asking the server and without inventing a translation.
    assert_eq!(c.start_text("en", "xx", true).await["type"], "ready");
    c.send(json!({"type":"text","text":"hello","final":true}))
        .await;
    let f = c.until_type("final").await;
    let u = c
        .until(|v| v["type"] == "untranslated" || v["type"] == "translated")
        .await;
    assert_eq!(u["type"], "untranslated", "{u}");
    assert_eq!(u["utterance"], f["utterance"]);
    assert_eq!(stub.translations.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_is_refused_on_an_audio_session() {
    let url = serve(None, 0).await;
    let mut c = Client::connect(&url).await;
    c.send(json!({"type":"text","text":"hi","final":true}))
        .await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "bridge.not_text");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rate_limit_counts_finals_per_client() {
    let stub = Arc::new(Stub::default());
    let url = serve(Some(stub_server(stub.clone()).await), 1).await;
    let mut c = Client::connect(&url).await;
    assert_eq!(c.start_text("en", "es", true).await["type"], "ready");
    c.send(json!({"type":"text","text":"one","final":true}))
        .await;
    c.until_type("translated").await;
    c.send(json!({"type":"text","text":"two","final":true}))
        .await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "bridge.rate_limited");
    assert_eq!(stub.translations.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_services_voice_is_played_through_the_engine() {
    let stub = Arc::new(Stub::default());
    let url = serve(Some(stub_server(stub.clone()).await), 0).await;
    let mut c = Client::connect(&url).await;
    c.send(json!({"type":"speech-open","audio":1,"config":{"synthesizer":"talktual.services","allow_remote":true}})).await;
    let ready = c
        .until(|v| v["type"] == "speech-ready" || v["type"] == "error")
        .await;
    assert_eq!(ready["type"], "speech-ready", "{ready}");
    assert_eq!(ready["sampleRate"], 24000);
    assert_eq!(ready["status"]["synthesizer"], "talktual.services");
    assert_eq!(ready["status"]["scripted"], false);
    c.send(json!({"type":"speech-say","text":"hola","lang":"es"}))
        .await;
    c.until(|v| {
        v["type"] == "speech" && v["op"] == "status" && v["result"]["counters"]["completed"] == 1
    })
    .await;
    assert_eq!(stub.speeches.load(Ordering::SeqCst), 1);
    let spoken = c.heard.iter().filter(|&&s| s == LEVEL).count();
    assert_eq!(spoken, SPOKEN, "every synthesized sample is played once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_a_voice_key_fails_the_delivery_not_the_client() {
    let stub = Arc::new(Stub {
        tts_status: Some(503),
        ..Stub::default()
    });
    let url = serve(Some(stub_server(stub.clone()).await), 0).await;
    let mut c = Client::connect(&url).await;
    c.send(json!({"type":"speech-open","audio":1,"config":{"synthesizer":"talktual.services","allow_remote":true}})).await;
    assert_eq!(c.until_type("speech-ready").await["type"], "speech-ready");
    c.send(json!({"type":"speech-say","text":"hola","lang":"es"}))
        .await;
    c.until(|v| {
        v["type"] == "speech"
            && v["op"] == "status"
            && v["result"]["counters"]["failed"].as_u64().unwrap_or(0) >= 1
    })
    .await;
    assert!(c.heard.iter().all(|&s| s != LEVEL), "nothing was played");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_voice_needs_allow_remote() {
    let stub = Arc::new(Stub::default());
    let url = serve(Some(stub_server(stub.clone()).await), 0).await;
    let mut c = Client::connect(&url).await;
    c.send(json!({"type":"speech-open","audio":1,"config":{"synthesizer":"talktual.services"}}))
        .await;
    let e = c
        .until(|v| v["type"] == "speech-ready" || v["type"] == "error")
        .await;
    assert_eq!(e["type"], "error", "{e}");
}

/// A public deployment caps open connections per client address: over the
/// cap the handshake is refused (429), and a closed connection frees its slot.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connections_per_client_are_capped_and_released() {
    let en = LanguageTag::parse("en").unwrap();
    let factory = ScriptedFactory::new(vec![UtteranceScript::progressive("hello", 100)])
        .with_capabilities(move |c| c.languages = LanguageSupport::Fixed(vec![en.clone()]));
    let cfg = BridgeConfig {
        max_connections_per_client: 2,
        trust_proxy: true,
        ..BridgeConfig::default()
    };
    let bridge = Bridge::start(factory, cfg).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(bridge.serve(listener));

    let from = |ip: &str| {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut r = url.as_str().into_client_request().unwrap();
        r.headers_mut()
            .insert("x-forwarded-for", ip.parse().unwrap());
        r
    };
    let (mut a, _) = tokio_tungstenite::connect_async(from("203.0.113.7"))
        .await
        .unwrap();
    let (_b, _) = tokio_tungstenite::connect_async(from("203.0.113.7"))
        .await
        .unwrap();
    match tokio_tungstenite::connect_async(from("203.0.113.7")).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => assert_eq!(r.status(), 429),
        other => panic!("expected 429, got {other:?}"),
    }
    // Another client is not affected.
    let (_c, _) = tokio_tungstenite::connect_async(from("198.51.100.9"))
        .await
        .unwrap();

    // Closing one connection frees its slot (once the bridge has seen the close).
    a.close(None).await.unwrap();
    while a.next().await.is_some() {}
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match tokio_tungstenite::connect_async(from("203.0.113.7")).await {
            Ok(_) => break,
            Err(_) if tokio::time::Instant::now() < deadline => tokio::task::yield_now().await,
            Err(e) => panic!("slot not released: {e}"),
        }
    }
}

/// Own models first, the server's translation only for a pair they lack
/// (an explicit fallback, with the session's remote consent).
#[tokio::test(flavor = "multi_thread")]
async fn the_default_uses_own_models_first_and_services_only_as_fallback() {
    use ce_own_models::catalog::{Catalog, Direction};
    use ce_own_models::translate::{DirectionLoader, SentenceTranslator};

    #[derive(Debug)]
    struct Tagger;
    struct Tag;
    impl SentenceTranslator for Tag {
        fn translate_sentence(&mut self, text: &str) -> Result<String, ce_core::CeError> {
            Ok(format!("<own> {text}"))
        }
    }
    impl DirectionLoader for Tagger {
        fn load(
            &self,
            _c: &Catalog,
            _d: &Direction,
        ) -> Result<Box<dyn SentenceTranslator>, ce_core::CeError> {
            Ok(Box::new(Tag))
        }
    }

    let catalog = Catalog::parse(
        r#"{"version":1,"translation":[{"from":"en","to":"hu","path":"a","licence":"l","credit":"c"}]}"#,
        std::path::Path::new("/m"),
    )
    .unwrap();
    let own = talktual_bridge::own::Own {
        translator: Some(ce_own_models::OwnTranslator::new(
            catalog,
            Box::new(Tagger),
            2,
        )),
        synthesizer: None,
    };
    let stub = Arc::new(Stub::default());
    let en = LanguageTag::parse("en").unwrap();
    let factory = ScriptedFactory::new(vec![UtteranceScript::progressive("hello", 100)])
        .with_capabilities(move |c| c.languages = LanguageSupport::Fixed(vec![en.clone()]));
    let cfg = BridgeConfig {
        services: Some(stub_server(stub.clone()).await),
        ..BridgeConfig::default()
    };
    let bridge = Bridge::start_with(factory, cfg, own).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(bridge.serve(listener));

    for (from, to, text, want, adapter) in [
        (
            "en",
            "hu",
            "Good morning.",
            "<own> Good morning.",
            "talktual.own",
        ),
        ("hi", "es", "नमस्ते", "[hi>es] नमस्ते", "talktual.services"),
    ] {
        let mut c = Client::connect(&url).await;
        c.send(json!({
            "type": "start", "lang": from, "sampleRate": 16000, "input": "text", "cloud": true,
            "translation": {
                "target": to, "adapter": "talktual.default",
                "source": {"policy": "explicit", "language": from},
                "privacy": {"allow_remote": true},
                "budget": {"deadline_ms": 10000}
            }
        }))
        .await;
        let ready = c
            .until(|v| v["type"] == "ready" || v["type"] == "error")
            .await;
        assert_eq!(ready["type"], "ready", "{ready}");
        c.send(json!({"type":"text","text":text,"final":true}))
            .await;
        let t = c.until_type("translated").await;
        assert_eq!(t["text"], want);
        assert_eq!(t["adapter"], adapter);
    }
    // Only the pair the own models lack reached the server.
    assert_eq!(stub.translations.load(Ordering::SeqCst), 1);
}

/// A translator that stops making progress: the engine gives up on its
/// stream (stall limit), and the bridge says so with a fatal error and an
/// end, instead of leaving the app waiting for answers that will not come.
/// The connection can start again.
#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_translation_ends_the_session_with_a_fatal_error() {
    let stub = Arc::new(Stub::default());
    let url = serve(Some(stub_server(stub.clone()).await), 0).await;
    let mut c = Client::connect(&url).await;
    c.send(json!({
        "type": "start", "lang": "en", "sampleRate": 16000, "input": "text", "cloud": true,
        "translation": {
            "target": "es", "adapter": "talktual.services",
            "source": {"policy": "explicit", "language": "en"},
            "privacy": {"allow_remote": true},
            "budget": {"deadline_ms": 10000, "stall_timeout_ms": 200}
        }
    }))
    .await;
    assert_eq!(c.until_type("ready").await["type"], "ready");
    c.send(json!({"type":"text","text":"HANG","final":true}))
        .await;
    let e = c
        .until(|v| v["type"] == "error" || v["type"] == "translated" || v["type"] == "untranslated")
        .await;
    assert_eq!(e["type"], "error", "{e}");
    assert_eq!(e["code"], "translation.stalled");
    assert_eq!(e["fatal"], true);
    let end = c.until_type("end").await;
    assert_eq!(end["aborted"], true);
    stub.release.notify_one();
    // A new start on the same connection works.
    assert_eq!(c.start_text("en", "es", true).await["type"], "ready");
    c.send(json!({"type":"text","text":"hello again","final":true}))
        .await;
    let t = c.until_type("translated").await;
    assert_eq!(t["text"], "[en>es] hello again");
}
