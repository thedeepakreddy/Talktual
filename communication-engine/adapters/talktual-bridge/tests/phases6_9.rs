//! Phases 6, 7 and 9 over a real WebSocket on 127.0.0.1.
//!
//! Everything here uses CE's **scripted** adapters: the scripted recognizer,
//! the phrasebook and echo translators (not machine translation) and the
//! scripted synthesizer (test tones, not speech). No model, no network.

use std::sync::Arc;
use std::time::Duration;

use ce_core::speech::{LanguageSupport, LanguageTag};
use ce_speech::AsrFactory;
use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use communication_engine::delivery::ScriptedSynthesizer;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use talktual_bridge::{Bridge, BridgeConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

async fn serve(factory: impl AsrFactory + 'static) -> (String, Arc<Bridge>) {
    let bridge = Bridge::start(factory, BridgeConfig::default())
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(bridge.clone().serve(listener));
    (url, bridge)
}

/// The scripted recognizer, one utterance per phrase.
fn says(phrases: &[(&str, u32)]) -> ScriptedFactory {
    let script = phrases
        .iter()
        .map(|(text, end_ms)| UtteranceScript::progressive(text, 100).endpoint_at(*end_ms))
        .collect();
    ScriptedFactory::new(script).with_capabilities(|c| {
        c.languages = LanguageSupport::Fixed(vec![LanguageTag::parse("en").unwrap()]);
    })
}

/// A client that keeps every message it was sent, in order, and the audio.
struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    seen: Vec<Value>,
    /// Audio frames: position of the first sample, samples.
    heard: Vec<(u64, Vec<i16>)>,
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

    /// `ms` of quiet 16 kHz audio in 20 ms frames, in real time if asked.
    async fn audio(&mut self, ms: u32, realtime: bool) {
        let frame: Vec<u8> = [327i16; 320].iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        for _ in 0..ms / 20 {
            if realtime {
                tick.tick().await;
            }
            self.ws
                .send(Message::Binary(frame.clone().into()))
                .await
                .unwrap();
        }
    }

    /// Read until a message matches; it and everything before it are kept.
    async fn until(&mut self, what: &str, want: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let m = tokio::time::timeout_at(deadline, self.ws.next()).await;
            let Ok(Some(Ok(m))) = m else {
                let kinds: Vec<String> = self
                    .seen
                    .iter()
                    .map(|m| match m["type"].as_str() {
                        Some("ce-event") => format!("{}:{}", m["topic"], m["kind"]),
                        Some("error") => m.to_string(),
                        _ => m["type"].to_string(),
                    })
                    .collect();
                panic!("no {what}: {m:?} after {kinds:?}");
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
                    let (at, pcm) = b.split_at(8);
                    self.heard.push((
                        u64::from_le_bytes(at.try_into().unwrap()),
                        talktual_bridge::protocol::decode_pcm(pcm),
                    ));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    async fn until_type(&mut self, ty: &str) -> Value {
        self.until(ty, |m| m["type"] == ty).await
    }

    /// CE events of a topic, in order.
    fn events(&self, topic: &str) -> Vec<&Value> {
        self.seen
            .iter()
            .filter(|m| m["type"] == "ce-event" && m["topic"] == topic)
            .collect()
    }

    fn kinds(&self, topic: &str) -> Vec<&str> {
        self.events(topic)
            .iter()
            .map(|m| m["kind"].as_str().unwrap())
            .collect()
    }

    /// Everything heard so far, silence between frames included.
    fn sound(&self) -> Vec<i16> {
        let mut out = Vec::new();
        let start = self.heard.first().map_or(0, |(at, _)| *at);
        for (at, pcm) in &self.heard {
            let at = usize::try_from(at - start).unwrap();
            assert!(at >= out.len(), "frames never overlap or go back");
            out.resize(at, 0);
            out.extend_from_slice(pcm);
        }
        out
    }

    async fn delivery(&mut self, kind: &str) -> Value {
        self.until(kind, |m| m["topic"] == "delivery" && m["kind"] == kind)
            .await
    }

    /// A `speech` reply; the status pushed every second may come first.
    async fn speech(&mut self, op: &str) -> Value {
        self.until(op, |m| m["type"] == "speech" && m["op"] == op)
            .await
    }

    /// Open a speech output.
    async fn speaker(&mut self) -> Value {
        self.send(json!({"type":"speech-open","audio":1})).await;
        self.until_type("speech-ready").await
    }

    fn last_status(&self) -> &Value {
        self.seen
            .iter()
            .rev()
            .find(|m| m["type"] == "status")
            .expect("a status snapshot")
    }

    /// Append what was received to a fixture file named by `var`.
    fn record(&self, var: &str) {
        if let Ok(path) = std::env::var(var) {
            let lines: Vec<String> = self.seen.iter().map(ToString::to_string).collect();
            std::fs::write(path, lines.join("\n")).unwrap();
        }
    }
}

fn start(extra: Value) -> Value {
    let mut m = json!({"type":"start","lang":"en","sampleRate":16000,"diagnostics":true});
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m
}

fn english_to(target: &str, adapter: &str) -> Value {
    json!({"adapter":adapter,"target":target,"source":{"policy":"explicit","language":"en"}})
}

// --- Phase 6 ----------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_phrasebook_translates_its_sentences_and_nothing_else() {
    let (url, _b) = serve(says(&[
        ("GOOD EVENING", 500),
        ("WHERE IS THE BATHROOM PLEASE", 900),
        ("IS THE POOL OPEN TODAY", 900),
        ("IS BREAKFAST INCLUDED IN THE PRICE", 900),
        ("UH", 5_000),
    ]))
    .await;
    let mut c = Client::connect(&url).await;
    c.send(start(
        json!({"translation": english_to("es", "ce.translate.memory")}),
    ))
    .await;
    c.until_type("ready").await;
    c.audio(3_500, true).await;
    c.send(json!({"type":"stop"})).await;
    let end = c.until_type("end").await;
    assert_eq!(end["aborted"], false);

    let results: Vec<&Value> = c
        .events("translation")
        .into_iter()
        .filter(|m| m["kind"] == "result")
        .collect();
    let texts: Vec<&str> = results
        .iter()
        .map(|m| m["data"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "Buenas noches",
            "¿Dónde está el baño, por favor?",
            "¿Está abierta la piscina hoy?"
        ]
    );
    for r in &results {
        assert_eq!(r["privacy"], "content", "{r}");
        assert_eq!(r["data"]["state"], "final", "{r}");
        assert_eq!(
            r["data"]["provenance"]["adapter"], "ce.translate.memory",
            "{r}"
        );
    }
    // A sentence the phrasebook does not hold (it is in the held-out test
    // split), and the "UH" the stop cuts off, get "no translation", never
    // a guess.
    let missing: Vec<&Value> = c
        .events("translation")
        .into_iter()
        .filter(|m| m["kind"] == "unavailable")
        .collect();
    let utterances: Vec<&Value> = missing.iter().map(|m| &m["data"]["utterance"]).collect();
    assert_eq!(utterances, [3, 4], "{missing:?}");
    for m in &missing {
        assert_eq!(m["data"]["reason"], "no_coverage", "{m}");
    }
    // Translation ends before the session does; its status was reported.
    assert_eq!(c.kinds("translation").last(), Some(&"stopped"));
    let st = &c.last_status()["translation"];
    assert_eq!(st["target"], "es", "{st}");
    assert_eq!(st["capabilities"]["adapter"], "ce.translate.memory", "{st}");
    c.record("BRIDGE_TRANSLATION_SAMPLE_OUT");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_echo_translator_follows_partials_and_can_be_reset_and_stopped() {
    let (url, _b) = serve(says(&[
        ("ONE TWO THREE FOUR", 900),
        ("FIVE SIX", 1_200),
        ("SEVEN EIGHT", 600),
    ]))
    .await;
    let mut c = Client::connect(&url).await;
    // Nothing to reset before a start.
    c.send(json!({"type":"translation-reset"})).await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "bridge.no_translation");
    assert_eq!(e["fatal"], false);

    let mut t = english_to("fr", "talktual.scripted-echo");
    t["partials"] = json!("full");
    c.send(start(json!({"translation": t}))).await;
    c.until_type("ready").await;
    c.audio(1_100, true).await;
    let r = c
        .until("the final echo", |m| {
            m["topic"] == "translation" && m["data"]["state"] == "final"
        })
        .await;
    assert_eq!(r["data"]["text"], "[fr] ONE TWO THREE FOUR", "{r}");
    let states: Vec<&str> = c
        .events("translation")
        .iter()
        .filter_map(|m| m["data"]["state"].as_str())
        .collect();
    assert!(states.contains(&"provisional"), "{states:?}");
    c.send(json!({"type":"translation-reset"})).await;
    c.audio(200, true).await;
    c.send(json!({"type":"translation-stop"})).await;
    c.until("translation stopped", |m| {
        m["topic"] == "translation" && m["kind"] == "stopped"
    })
    .await;
    // Recognition goes on without it, and the session still ends.
    c.audio(1_200, true).await;
    let finals = c.seen.iter().filter(|m| m["type"] == "final").count();
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
    let all = c.seen.iter().filter(|m| m["type"] == "final").count();
    assert!(all > finals.min(1), "recognition continued: {all}");
    assert_eq!(
        c.kinds("translation").last(),
        Some(&"stopped"),
        "nothing is translated after the stop"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_translation_is_checked_against_the_glossary() {
    let (url, _b) = serve(says(&[("WHERE IS THE CHECK-IN DESK", 700), ("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    let mut t = english_to("es", "talktual.scripted-echo");
    t["terminology"] = json!("hospitality-en-es");
    c.send(start(json!({"translation": t}))).await;
    c.until_type("ready").await;
    c.audio(900, true).await;
    let r = c
        .until("the final echo", |m| {
            m["topic"] == "translation" && m["data"]["state"] == "final"
        })
        .await;
    // The engine finds the term and tells the adapter; the echo leaves it in
    // English, and the engine says so instead of passing it off as applied.
    let provenance = &r["data"]["provenance"];
    assert_eq!(provenance["terminology"]["id"], "hospitality-en-es", "{r}");
    assert_eq!(r["data"]["flags"], json!(["term_missing"]), "{r}");
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn translation_is_opt_in_and_a_bad_request_is_refused() {
    let (url, _b) = serve(says(&[("GOOD EVENING", 500)])).await;
    let mut c = Client::connect(&url).await;
    c.send(start(json!({}))).await;
    c.until_type("ready").await;
    c.audio(1_200, true).await;
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
    assert!(c.events("translation").is_empty());
    assert_eq!(c.last_status()["translation"], Value::Null);

    // An adapter that does not exist, and a field that does not.
    let mut c = Client::connect(&url).await;
    c.send(start(json!({"translation": english_to("es", "no.such")})))
        .await;
    let e = c.until_type("error").await;
    assert_eq!(
        (&e["code"], &e["fatal"]),
        (&json!("translation.no_adapter"), &json!(true)),
        "{e}"
    );
    c.send(start(json!({"translation": {"tarjet":"es"}}))).await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "bridge.bad_message", "{e}");
}

// --- Phase 7 ----------------------------------------------------------------

fn stage<'a>(status: &'a Value, kind: &str) -> &'a Value {
    status["pipeline"]["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} stage in {status}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pipeline_runs_every_stage_and_survives_reset_and_restart() {
    let (url, _b) = serve(says(&[("ONE TWO THREE", 600), ("GOOD EVENING", 600)])).await;
    let mut c = Client::connect(&url).await;
    c.send(json!({"type":"pipeline-restart"})).await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "bridge.no_pipeline");
    c.send(start(json!({
        "analysis": true,
        "semantics": true,
        "translation": english_to("es", "talktual.scripted-echo"),
        "pipeline": {"deadlines": {"translation_final_ms": 5_000}},
    })))
    .await;
    c.until_type("ready").await;
    c.audio(1_300, true).await;
    c.until("a translation from the pipeline", |m| {
        m["topic"] == "translation" && m["kind"] == "result"
    })
    .await;
    let st = c
        .until("a pipeline status", |m| {
            m["type"] == "status" && m["pipeline"]["counters"]["translation_runs"] == 1
        })
        .await;
    assert_eq!(st["pipeline"]["state"], "running", "{st}");
    for (kind, requirement) in [
        ("analysis", "optional"),
        ("recognition", "required"),
        ("semantics", "optional"),
        ("translation", "optional"),
    ] {
        assert_eq!(stage(&st, kind)["requirement"], requirement, "{st}");
        assert_eq!(stage(&st, kind)["state"], "running", "{st}");
    }
    // The other status fields keep working inside a pipeline.
    assert_eq!(st["translation"]["target"], "es", "{st}");
    let kinds = c.kinds("orchestration");
    assert_eq!(kinds.iter().filter(|k| **k == "stage_started").count(), 4);
    assert!(kinds.contains(&"pipeline_started"), "{kinds:?}");

    c.send(json!({"type":"pipeline-reset"})).await;
    c.until("the reset", |m| m["kind"] == "pipeline_reset")
        .await;
    c.send(json!({"type":"pipeline-restart"})).await;
    let stopped = c
        .until("the restart's stop", |m| m["kind"] == "pipeline_stopped")
        .await;
    assert_eq!(stopped["data"]["reason"], "restart", "{stopped}");
    let again = c
        .until("the second start", |m| m["kind"] == "pipeline_started")
        .await;
    assert!(again["data"]["epoch"].as_u64() > stopped["data"]["epoch"].as_u64());
    // The restart did not end the session: it still recognizes.
    c.audio(900, true).await;
    c.until("a final after the restart", |m| m["type"] == "final")
        .await;
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
    assert_eq!(c.seen.iter().filter(|m| m["type"] == "end").count(), 1);
    let last = c
        .events("orchestration")
        .into_iter()
        .rfind(|m| m["kind"] == "pipeline_stopped")
        .unwrap();
    assert_eq!(last["data"]["reason"], "source_ended", "{last}");
    c.record("BRIDGE_PIPELINE_SAMPLE_OUT");
}

/// The new run counts utterances from 0 again. The conversation, which knows
/// them by number, would take them for the old ones, so it starts afresh.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_conversation_follows_a_restarted_pipeline() {
    let (url, _b) = serve(says(&[("ONE", 400), ("TWO", 400)])).await;
    let mut c = Client::connect(&url).await;
    c.send(start(json!({"conversation": true, "pipeline": {}})))
        .await;
    c.until_type("ready").await;
    c.audio(1_300, true).await;
    c.until("a segment", |m| m["kind"] == "segment").await;
    c.send(json!({"type":"pipeline-restart"})).await;
    c.until("the conversation's reset", |m| {
        m["topic"] == "conversation" && m["kind"] == "reset"
    })
    .await;
    c.audio(300, true).await;
    let first = c
        .until("a segment of the new run", |m| m["kind"] == "segment")
        .await;
    assert_eq!(first["data"]["utterance"], 0, "{first}");
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_optional_stage_that_cannot_run_degrades_the_pipeline_only() {
    let (url, _b) = serve(says(&[("GOOD EVENING", 500), ("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    let mut t = english_to("es", "ce.translate.memory");
    t["partials"] = json!("full"); // the phrasebook cannot
    c.send(start(json!({"translation": t, "pipeline": {}})))
        .await;
    c.until_type("ready").await;
    c.audio(1_200, true).await;
    let st = c
        .until("a degraded pipeline", |m| {
            m["type"] == "status" && m["pipeline"]["state"] == "degraded"
        })
        .await;
    assert_eq!(
        stage(&st, "translation")["reason"],
        "translation.partials_unsupported",
        "{st}"
    );
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
    assert!(
        c.seen
            .iter()
            .any(|m| m["type"] == "final" && m["text"] == "GOOD EVENING")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipeline_stop_ends_the_test_in_the_chosen_mode_with_everything_on() {
    let (url, _b) = serve(says(&[("GOOD EVENING", 500), ("ONE TWO", 5_000)])).await;
    // Draining, recognition stops first and the rest finish what it said;
    // cancelling, it stops last, and its last words are not translated.
    for (mode, first, translated) in [
        ("drain", "recognition", true),
        ("cancel", "translation", false),
    ] {
        let mut c = Client::connect(&url).await;
        c.send(start(json!({
            "segmentation": "continuous",
            "semantics": true,
            "conversation": true,
            "translation": english_to("es", "ce.translate.memory"),
            "memory": {"purpose":"rewind","classes":["transcript"],"retention":{"kind":"session"},"on_full":"stop"},
            "routes": {},
            "pipeline": {"stop": mode},
        })))
        .await;
        c.until_type("ready").await;
        c.audio(1_000, true).await;
        c.send(json!({"type":"pipeline-stop"})).await;
        let end = c.until_type("end").await;
        assert_eq!(end["aborted"], false);
        let stopped = c
            .events("orchestration")
            .into_iter()
            .find(|m| m["kind"] == "pipeline_stopped")
            .unwrap();
        assert_eq!(stopped["data"]["reason"], "stopped", "{stopped}");
        assert_eq!(stopped["data"]["outcomes"][0][0], first, "{stopped}");
        assert!(
            c.seen
                .iter()
                .any(|m| m["type"] == "final" && m["text"] == "ONE TWO"),
            "{mode}"
        );
        // The phrasebook has no "one two", and says so when asked.
        assert_eq!(
            c.events("translation")
                .iter()
                .any(|m| m["kind"] == "unavailable" && m["data"]["utterance"] == 1),
            translated,
            "{mode}"
        );
        assert_eq!(c.kinds("conversation").last(), Some(&"stopped"));
        // The microphone stream closed with it; what was kept can be read.
        assert!(
            c.events("audio")
                .iter()
                .any(|m| { m["kind"] == "stream_state_changed" && m["data"]["to"] == "closed" })
        );
        c.send(json!({"type":"memory-status"})).await;
        let m = c.until_type("memory").await;
        assert!(
            m["result"]["counters"]["recorded"].as_u64().unwrap_or(0) > 0,
            "{m}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipeline_deadlines_reach_the_engine() {
    let (url, _b) = serve(says(&[("GOOD EVENING", 500)])).await;
    let mut c = Client::connect(&url).await;
    c.send(start(
        json!({"pipeline": {"deadlines": {"transcript_final_ms": 0}}}),
    ))
    .await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "config.orchestration_invalid", "{e}");
    assert_eq!(e["fatal"], true);
}

// --- Phase 9 ----------------------------------------------------------------

/// What the scripted synthesizer makes of a text, as 16-bit audio.
fn tones(text: &str) -> Vec<i16> {
    let voice = ce_core::voice::VoiceCreationConfig {
        preset: Some("neutral".into()),
        ..Default::default()
    };
    ScriptedSynthesizer::render(text, &voice, 24_000)
        .iter()
        .map(|v| (v.clamp(-1.0, 1.0) * 32_767.0) as i16)
        .collect()
}

/// `heard` contains `want` in one piece (rounding differs by one step).
fn contains(heard: &[i16], want: &[i16]) -> bool {
    heard.len() >= want.len()
        && heard.windows(want.len()).any(|w| {
            w.iter()
                .zip(want)
                .all(|(a, b)| (i32::from(*a) - i32::from(*b)).abs() <= 1)
        })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speech_reaches_the_client_as_versioned_audio() {
    let (url, _b) = serve(says(&[("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    // Nothing is open; a version this bridge does not speak.
    c.send(json!({"type":"speech-say","text":"HELLO"})).await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "bridge.no_speech_output");
    c.send(json!({"type":"speech-open","audio":2})).await;
    let e = c.until_type("error").await;
    assert_eq!(
        (&e["code"], &e["fatal"]),
        (&json!("bridge.audio_version"), &json!(false))
    );

    let r = c.speaker().await;
    assert_eq!(r["audioVersion"], 1);
    assert_eq!(r["sampleRate"], 24_000);
    assert_eq!(r["channels"], 1);
    assert_eq!(r["status"]["scripted"], true, "labelled as test tones: {r}");
    assert_eq!(r["status"]["synthesizer"], "ce.delivery.scripted", "{r}");
    // One output per connection.
    c.send(json!({"type":"speech-open","audio":1})).await;
    assert_eq!(
        c.until_type("error").await["code"],
        "bridge.speech_already_open"
    );

    c.send(json!({"type":"speech-say","text":"HELLO"})).await;
    let said = c.speech("say").await;
    let id = said["result"]["delivery"].clone();
    let ended = c.delivery("ended").await;
    assert_eq!(ended["data"]["delivery"], id, "{ended}");
    assert_eq!(ended["data"]["outcome"], "completed", "{ended}");
    assert_eq!(
        ended["data"]["played_ms"], 150,
        "5 letters of 30 ms: {ended}"
    );
    let sound = c.sound();
    assert!(
        contains(&sound, &tones("HELLO")),
        "the tones arrive unchanged"
    );
    // Only sound is sent, in 20 ms frames; silence is the gap between them.
    assert!(c.heard.len() <= 9, "{} frames", c.heard.len());
    assert!(c.heard.iter().all(|(_, pcm)| pcm.len() == 480));

    // Status arrives by itself, and on request; the text never comes back.
    let st = c.speech("status").await;
    assert_eq!(st["result"]["counters"]["completed"], 1, "{st}");
    assert!(
        c.events("delivery")
            .iter()
            .all(|m| m["privacy"] == "operational")
    );
    assert!(!c.seen.iter().any(|m| m.to_string().contains("HELLO")));

    // Closing ends it; it can be opened again.
    c.send(json!({"type":"speech-close"})).await;
    let closed = c.speech("close").await;
    assert_eq!(closed["result"]["ended"], "stopped", "{closed}");
    c.delivery("output_ended").await;
    c.send(json!({"type":"speech-status"})).await;
    assert_eq!(
        c.until_type("error").await["code"],
        "bridge.no_speech_output"
    );
    c.speaker().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speech_is_paused_corrected_interrupted_and_cancelled() {
    let (url, _b) = serve(says(&[("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    c.speaker().await;
    let long = "A".repeat(100); // 3 s of tones
    let ctl = |control: &str| json!({"type":"speech-control","control":{"control":control}});

    c.send(json!({"type":"speech-say","text":long,"utterance":{"key":"line","revision":1}}))
        .await;
    c.delivery("playback_started").await;
    c.send(ctl("pause")).await;
    c.delivery("playback_paused").await;
    // What was already on its way (`lead_ms` and a block) still arrives.
    tokio::time::sleep(Duration::from_millis(400)).await;
    c.send(json!({"type":"speech-status"})).await;
    let st = c.speech("status").await;
    assert_eq!(st["result"]["current"]["state"], "paused", "{st}");
    let before = c.heard.len();
    tokio::time::sleep(Duration::from_millis(400)).await;
    c.send(json!({"type":"health"})).await;
    c.until_type("health").await;
    assert_eq!(c.heard.len(), before, "nothing is played while paused");
    c.send(ctl("resume")).await;
    c.delivery("playback_resumed").await;

    // A correction replaces what is being said.
    c.send(json!({"type":"speech-say","text":long,"utterance":{"key":"line","revision":2}}))
        .await;
    let ended = c.delivery("ended").await;
    assert_eq!(ended["data"]["outcome"], "superseded", "{ended}");
    c.delivery("playback_started").await;
    // An urgent one cuts in.
    c.send(json!({"type":"speech-say","text":"NOW","interrupt":true}))
        .await;
    let ended = c.delivery("ended").await;
    assert_eq!(ended["data"]["outcome"], "interrupted", "{ended}");
    let ended = c.delivery("ended").await;
    assert_eq!(ended["data"]["outcome"], "completed", "{ended}");

    for text in [&long, &long] {
        c.send(json!({"type":"speech-say","text":text})).await;
    }
    c.delivery("playback_started").await;
    c.send(ctl("skip")).await;
    assert_eq!(c.delivery("ended").await["data"]["outcome"], "skipped");
    c.delivery("playback_started").await;
    c.send(ctl("cancel_all")).await;
    assert_eq!(c.delivery("ended").await["data"]["outcome"], "cancelled");

    // What the engine cannot do, it says.
    let id = ended["data"]["delivery"].clone();
    c.send(json!({"type":"speech-control","control":{"control":"replay","delivery":id}}))
        .await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "delivery.control_unsupported", "{e}");
    c.send(json!({"type":"speech-say","text":"  "})).await;
    assert_eq!(
        c.until_type("error").await["code"],
        "delivery.invalid_request"
    );
    c.record("BRIDGE_SPEECH_SAMPLE_OUT");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_cannot_choose_a_voice() {
    let (url, _b) = serve(says(&[("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    c.speaker().await;
    for field in ["voice", "profile", "authorization"] {
        let mut m = json!({"type":"speech-say","text":"HELLO"});
        m[field] = json!({});
        c.send(m).await;
        assert_eq!(
            c.until_type("error").await["code"],
            "bridge.bad_message",
            "{field}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speech_and_recognition_are_independent() {
    let (url, _b) = serve(says(&[("ONE TWO", 600), ("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    c.speaker().await;
    c.send(start(json!({}))).await;
    c.until_type("ready").await;
    c.send(json!({"type":"speech-say","text":"A".repeat(40)}))
        .await; // 1.2 s
    c.audio(800, true).await;
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
    assert!(c.seen.iter().any(|m| m["type"] == "final"));
    // The speech output's session and stream are not the microphone's: only
    // one session and one stream are reported, plus the delivery events.
    let kinds = |k: &str| c.seen.iter().filter(|m| m["kind"] == k).count();
    assert_eq!(kinds("session_created"), 1);
    assert_eq!(kinds("stream_format_resolved"), 1);
    // The end of recognition did not end the speech.
    assert_eq!(c.delivery("ended").await["data"]["outcome"], "completed");
    assert!(contains(&c.sound(), &tones(&"A".repeat(40))));
    // A new recognition does not either, and closing the speech output
    // leaves the recognition alone.
    c.send(start(json!({}))).await;
    c.until_type("ready").await;
    c.send(json!({"type":"speech-status"})).await;
    c.until("still open", |m| m["type"] == "speech").await;
    c.send(json!({"type":"speech-close"})).await;
    c.delivery("output_ended").await;
    c.audio(200, true).await;
    c.send(json!({"type":"stop"})).await;
    assert_eq!(c.until_type("end").await["aborted"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_socket_ends_the_speech_output() {
    let (url, b) = serve(says(&[("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    c.speaker().await;
    c.send(json!({"type":"speech-say","text":"A".repeat(200)}))
        .await;
    c.delivery("playback_started").await;
    let open = |h: &Value| h["health"]["open_sessions"].as_u64().unwrap();
    c.send(json!({"type":"health"})).await;
    assert_eq!(open(&c.until_type("health").await), 1);
    c.ws.close(None).await.unwrap();
    drop(c);
    let mut c = Client::connect(&url).await;
    for _ in 0..50 {
        c.send(json!({"type":"health"})).await;
        if open(&c.until_type("health").await) == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(b);
    panic!("the speech session outlived its socket");
}

// --- Gaps found in Phases 1–5 and 10 ----------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_catalog_lists_devices_adapters_and_the_phrasebook() {
    let (url, _b) = serve(says(&[("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    c.send(json!({"type":"catalog"})).await;
    let r = c.until_type("catalog").await;
    let ids = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap();
        list.iter()
            .map(|a| a["adapter"].as_str().unwrap().to_owned())
            .collect()
    };
    let names: Vec<&str> = r["devices"]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Talktual browser microphone (network)",
            "Talktual browser speaker (network)"
        ]
    );
    assert_eq!(ids(&r["semantics"]), ["ce.semantic.rules"]);
    assert_eq!(
        ids(&r["translators"]),
        ["ce.translate.memory", "talktual.scripted-echo"]
    );
    assert_eq!(ids(&r["synthesizers"]), ["ce.delivery.scripted"]);
    assert_eq!(r["synthesizers"][0]["implementation"], "scripted");
    // The sentences the phrasebook can answer, per direction.
    let has = |target: &str, text: &str| {
        r["phrases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["source"] == "en" && p["target"] == target && p["text"] == text)
    };
    assert!(has("es", "Good evening"));
    assert!(has("fr", "Where is the bathroom, please?"));
    assert!(has("es", "Where is the bathroom, please?"));
    assert!(!has("es", "Is breakfast included in the price?"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_can_be_corrected_and_reset() {
    let (url, _b) = serve(says(&[("ONE TWO THREE", 700), ("UH", 5_000)])).await;
    let mut c = Client::connect(&url).await;
    for m in [
        json!({"type":"conversation-reset"}),
        json!({"type":"conversation-correct","correction":{"kind":"retire","speaker":1}}),
    ] {
        c.send(m).await;
        assert_eq!(
            c.until_type("error").await["code"],
            "bridge.no_conversation"
        );
    }
    c.send(start(json!({"conversation":true,"speaker":"Alice"})))
        .await;
    c.until_type("ready").await;
    c.audio(900, true).await;
    let segment = c
        .until("a closed segment", |m| {
            m["topic"] == "conversation"
                && m["kind"] == "segment"
                && m["data"]["status"] == "closed"
        })
        .await["data"]
        .clone();
    c.send(json!({"type":"conversation-correct","correction":
        {"kind":"reassign","segment":segment["id"],"speaker":{"kind":"label","value":"Bob"}}}))
        .await;
    let bob = c
        .until("Bob", |m| {
            m["kind"] == "speaker" && m["data"]["speaker"]["label"] == "Bob"
        })
        .await["data"]["speaker"]["id"]
        .clone();
    let moved = c
        .until("the reassigned segment", |m| {
            m["kind"] == "segment" && m["data"]["id"] == segment["id"]
        })
        .await;
    assert_eq!(moved["data"]["attribution"]["speaker"], bob, "{moved}");
    c.send(json!({"type":"conversation-correct","correction":
        {"kind":"relabel","speaker":999,"label":"Carol"}}))
        .await;
    let e = c.until_type("error").await;
    assert_eq!(e["code"], "conversation.unknown_speaker", "{e}");
    c.send(json!({"type":"conversation-reset"})).await;
    let r = c
        .until("the reset", |m| {
            m["topic"] == "conversation" && m["kind"] == "reset"
        })
        .await;
    let first = c.events("conversation")[0]["data"]["generation"].as_u64();
    assert_eq!(
        r["data"]["generation"].as_u64(),
        first.map(|g| g + 1),
        "{r}"
    );
    c.send(json!({"type":"stop"})).await;
    c.until_type("end").await;
}

/// Phase 5, which had no test of this request over the socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_observation_becomes_a_user_confirmed_fact() {
    let (url, _b) = serve(says(&[("SET A TIMER FOR TEN MINUTES", 900), ("UH", 9_000)])).await;
    let mut c = Client::connect(&url).await;
    c.send(start(json!({"semantics": true}))).await;
    c.until_type("ready").await;
    c.audio(1_200, true).await;
    let entity = c
        .until("a final entity", |m| {
            m["topic"] == "semantic"
                && m["kind"] == "observation"
                && m["data"]["observation"]["payload"]["type"] == "entity"
                && m["data"]["change"] == "finalized"
        })
        .await;
    let id = &entity["data"]["observation"]["id"];
    c.send(json!({"type":"confirm","observation":id})).await;
    let confirmed = c
        .until("the confirmation", |m| m["data"]["change"] == "confirmed")
        .await;
    let o = &confirmed["data"]["observation"];
    assert_eq!(o["id"], *id, "{o}");
    assert_eq!(o["epistemic"], "user_confirmed_fact", "{o}");
}
