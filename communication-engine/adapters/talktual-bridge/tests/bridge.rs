//! Bridge tests over a real WebSocket on 127.0.0.1.
//!
//! * Protocol tests use CE's **scripted** adapter (no model).
//! * `#[ignore]`d tests use the **real model** (`CE_SHERPA_MODEL_DIR`) on the
//!   synthetic TTS fixtures; run with `cargo test -- --ignored`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ce_core::error::{CeError, ErrorCategory};
use ce_core::speech::{AsrCapabilities, LanguageHint, LanguageSupport, LanguageTag};
use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use ce_speech::{AdapterHypothesis, AsrAdapter, AsrFactory, LoadOutcome};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use talktual_bridge::{Bridge, BridgeConfig};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn serve(factory: impl AsrFactory + 'static) -> (String, Arc<Bridge>) {
    let bridge = Bridge::start(factory, BridgeConfig::default())
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(bridge.clone().serve(listener));
    (url, bridge)
}

async fn connect(
    url: &str,
    origin: Option<&str>,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = url.into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    tokio_tungstenite::connect_async(req)
        .await
        .map(|(ws, _)| ws)
}

async fn send_json(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

/// Send `samples` as 20 ms little-endian i16 frames (as fast as possible).
async fn send_pcm(ws: &mut Ws, samples: &[f32], rate: u32) {
    send_pcm_paced(ws, samples, rate, false).await;
}

/// Send 20 ms frames, optionally in real time like Talktual's AudioWorklet.
async fn send_pcm_paced(ws: &mut Ws, samples: &[f32], rate: u32, realtime: bool) {
    let frame = (rate / 50) as usize;
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    for chunk in samples.chunks(frame) {
        if realtime {
            tick.tick().await;
        }
        let bytes: Vec<u8> = chunk
            .iter()
            .flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        ws.send(Message::Binary(bytes.into())).await.unwrap();
    }
}

/// Read messages until `end` (or a timeout); returns them all.
async fn collect(ws: &mut Ws) -> Vec<Value> {
    let mut out = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("bridge answers in time");
        let Some(Ok(Message::Text(t))) = m else {
            break;
        };
        let v: Value = serde_json::from_str(&t).unwrap();
        let end = v["type"] == "end";
        out.push(v);
        if end {
            break;
        }
    }
    out
}

async fn ready(ws: &mut Ws) -> Value {
    let m = tokio::time::timeout(Duration::from_secs(30), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(m.to_text().unwrap()).unwrap()
}

fn scripted() -> ScriptedFactory {
    ScriptedFactory::new(vec![UtteranceScript::progressive("hello world again", 200)])
        .with_capabilities(|c| {
            c.languages = LanguageSupport::Fixed(vec![LanguageTag::parse("en").unwrap()]);
        })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_push_streams_through_ce_and_returns_partials_and_a_final() {
    let (url, _b) = serve(scripted()).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en-US","sampleRate":48000}),
    )
    .await;
    let r = ready(&mut ws).await;
    assert_eq!(r["type"], "ready");
    assert_eq!(r["adapter"], "ce.asr.scripted");
    assert_eq!(r["segmentation"], "continuous");
    // 1.2 s of audio at 48 kHz, then a graceful stop.
    send_pcm(&mut ws, &vec![0.01; 57_600], 48_000).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    let msgs = collect(&mut ws).await;
    let kinds: Vec<&str> = msgs.iter().map(|m| m["type"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"utterance"), "{kinds:?}");
    assert!(kinds.contains(&"partial"), "{kinds:?}");
    let fin = msgs.iter().find(|m| m["type"] == "final").expect("a final");
    assert_eq!(fin["text"], "hello world again");
    assert_eq!(fin["reason"], "streamend");
    assert!(fin["durationMs"].as_u64().unwrap() >= 1_000, "{fin}");
    assert_eq!(kinds.last(), Some(&"end"));
    assert_eq!(msgs.last().unwrap()["aborted"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn origins_languages_rates_and_abort_are_enforced() {
    let (url, _b) = serve(scripted()).await;
    // A foreign web page cannot connect.
    assert!(connect(&url, Some("https://evil.example")).await.is_err());
    // Unsupported language: fatal error, nothing is opened.
    let mut ws = connect(&url, Some("http://127.0.0.1:5173")).await.unwrap();
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"fr-FR","sampleRate":48000}),
    )
    .await;
    let e = ready(&mut ws).await;
    assert_eq!(
        (e["type"].as_str(), e["code"].as_str(), e["fatal"].as_bool()),
        (Some("error"), Some("language-unsupported"), Some(true))
    );
    // Bad rate.
    let mut ws = connect(&url, None).await.unwrap();
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":1000}),
    )
    .await;
    assert_eq!(ready(&mut ws).await["code"], "bridge.bad_rate");
    // Abort discards: no final, an aborted end.
    let mut ws = connect(&url, None).await.unwrap();
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000}),
    )
    .await;
    assert_eq!(ready(&mut ws).await["type"], "ready");
    send_pcm(&mut ws, &vec![0.0; 8_000], 16_000).await;
    send_json(&mut ws, serde_json::json!({"type":"abort"})).await;
    let msgs = collect(&mut ws).await;
    assert_eq!(msgs.last().unwrap()["aborted"], true);
    // Malformed messages are reported, not fatal.
    let mut ws = connect(&url, None).await.unwrap();
    send_json(&mut ws, serde_json::json!({"type":"nope"})).await;
    let e = ready(&mut ws).await;
    assert_eq!(
        (e["code"].as_str(), e["fatal"].as_bool()),
        (Some("bridge.bad_message"), Some(false))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_pushes_are_independent_sessions() {
    let (url, _b) = serve(scripted()).await;
    let mut tasks = Vec::new();
    for _ in 0..3 {
        let url = url.clone();
        tasks.push(tokio::spawn(async move {
            let mut ws = connect(&url, None).await.unwrap();
            send_json(
                &mut ws,
                serde_json::json!({"type":"start","lang":"en","sampleRate":16000}),
            )
            .await;
            assert_eq!(ready(&mut ws).await["type"], "ready");
            send_pcm(&mut ws, &vec![0.01; 16_000], 16_000).await;
            send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
            let msgs = collect(&mut ws).await;
            msgs.iter().filter(|m| m["type"] == "final").count()
        }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap(), 1);
    }
}

fn real() -> ce_asr_sherpa::SherpaFactory {
    let dir =
        ce_asr_sherpa::model_dir_from_env().expect("CE_SHERPA_MODEL_DIR must point at the model");
    ce_asr_sherpa::SherpaFactory::new(ce_asr_sherpa::SherpaConfig::zipformer_en_2023_06_26_int8(
        dir,
    ))
}

fn fixture(id: &str) -> Vec<f32> {
    let (_, s) = ce_speech::eval::load_split(ce_speech::eval::Split::Dev)
        .unwrap()
        .into_iter()
        .chain(ce_speech::eval::load_split(ce_speech::eval::Split::Test).unwrap())
        .find(|(m, _)| m.id == id)
        .unwrap();
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the sherpa-onnx model (CE_SHERPA_MODEL_DIR)"]
async fn the_real_model_recognizes_a_fixture_streamed_like_talktual_does() {
    let (url, _b) = serve(real()).await;
    for (seg, rate) in [("continuous", 16_000u32), ("activity", 48_000)] {
        let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
        send_json(
            &mut ws,
            serde_json::json!({"type":"start","lang":"en-US","sampleRate":rate,"segmentation":seg}),
        )
        .await;
        let r = ready(&mut ws).await;
        assert_eq!(r["adapter"], "ce.asr.sherpa-zipformer", "{r}");
        let mut audio = vec![0.0f32; 8_000];
        audio.extend(fixture("dev_kal16_station"));
        audio.extend(vec![0.0f32; 16_000]);
        let audio = ce_audio_intel::synth::resample_linear(&audio, 16_000, rate);
        send_pcm_paced(&mut ws, &audio, rate, true).await;
        send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
        let msgs = collect(&mut ws).await;
        let text: Vec<&str> = msgs
            .iter()
            .filter(|m| m["type"] == "final")
            .filter_map(|m| m["text"].as_str())
            .collect();
        let joined = text.join(" ");
        assert!(
            joined.contains("TRAIN STATION"),
            "{seg} @ {rate}: {joined:?}"
        );
        assert!(
            msgs.iter().any(|m| m["type"] == "partial"),
            "{seg}: partials"
        );
        if seg == "activity" {
            assert!(
                msgs.iter().any(|m| m["type"] == "activity"),
                "Phase 3 activity reported"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnostics_expose_every_phase_for_the_engine_lab() {
    let (url, _b) = serve(scripted()).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    // Phase 1: engine info without any audio.
    send_json(&mut ws, serde_json::json!({"type":"info"})).await;
    let info = ready(&mut ws).await;
    assert_eq!(info["type"], "info");
    assert_eq!(info["recognizers"][0]["adapter"], "ce.asr.scripted");
    assert_eq!(info["health"]["state"], "running");
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"diagnostics":true,"analysis":true}),
    )
    .await;
    assert_eq!(ready(&mut ws).await["type"], "ready");
    // 1.5 s of a speech-like signal in real time so status ticks arrive.
    let sig = ce_audio_intel::synth::speechlike(7, 16_000, 0.3, 24_000);
    send_pcm_paced(&mut ws, &sig, 16_000, true).await;
    send_json(&mut ws, serde_json::json!({"type":"reset"})).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    let msgs = collect(&mut ws).await;
    if let Ok(dir) = std::env::var("BRIDGE_SAMPLE_OUT") {
        let lines: Vec<String> = msgs.iter().map(|m| m.to_string()).collect();
        std::fs::write(dir, lines.join("\n")).unwrap();
    }
    let topics: std::collections::BTreeSet<String> = msgs
        .iter()
        .filter(|m| m["type"] == "ce-event")
        .map(|m| {
            format!(
                "{}:{}",
                m["topic"].as_str().unwrap(),
                m["kind"].as_str().unwrap()
            )
        })
        .collect();
    for want in [
        "session_created:session_created",
        "audio:stream_state_changed",
        "analysis:started",
        "speech:started",
        "speech:reset",
    ] {
        assert!(topics.contains(want), "missing {want} in {topics:?}");
    }
    assert!(
        !topics.iter().any(|t| t.starts_with("semantic:")),
        "semantics run only when asked for"
    );
    let status = msgs
        .iter()
        .rev()
        .find(|m| m["type"] == "status")
        .expect("a status snapshot");
    assert!(
        status["audio"]["counters"]["frames"].as_u64().unwrap() > 0,
        "{status}"
    );
    assert!(
        status["analysis"]["counters"]["hops"].as_u64().is_some(),
        "{status}"
    );
    assert!(
        status["recognition"]["counters"]["blocks"]
            .as_u64()
            .is_some(),
        "{status}"
    );
    assert!(status["metrics"]["recognitions_started"].as_u64().unwrap() >= 1);
    // Transcript content events carry their privacy class.
    assert!(msgs.iter().any(|m| m["type"] == "ce-event"
        && m["kind"] == "transcript"
        && m["privacy"] == "content"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn semantics_interpret_the_session_transcripts_when_asked() {
    let asr = ScriptedFactory::new(vec![UtteranceScript::progressive(
        "set a timer for twenty five minutes",
        150,
    )])
    .with_capabilities(|c| {
        c.languages = LanguageSupport::Fixed(vec![LanguageTag::parse("en").unwrap()]);
    });
    let (url, _b) = serve(asr).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"diagnostics":true,"semantics":true}),
    )
    .await;
    assert_eq!(ready(&mut ws).await["type"], "ready");
    let sig = ce_audio_intel::synth::speechlike(3, 16_000, 0.3, 24_000);
    send_pcm_paced(&mut ws, &sig, 16_000, true).await;
    send_json(&mut ws, serde_json::json!({"type":"reset-context"})).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    let msgs = collect(&mut ws).await;
    if let Ok(path) = std::env::var("BRIDGE_SEMANTIC_SAMPLE_OUT") {
        let lines: Vec<String> = msgs.iter().map(|m| m.to_string()).collect();
        std::fs::write(path, lines.join("\n")).unwrap();
    }
    assert!(
        msgs.iter().all(|m| m["type"] != "error"),
        "{:?}",
        msgs.iter()
            .filter(|m| m["type"] == "error")
            .collect::<Vec<_>>()
    );
    let sem: Vec<&Value> = msgs
        .iter()
        .filter(|m| m["type"] == "ce-event" && m["topic"] == "semantic")
        .collect();
    let kinds: std::collections::BTreeSet<&str> =
        sem.iter().map(|m| m["kind"].as_str().unwrap()).collect();
    for want in ["started", "observation", "utterance_finalized", "stopped"] {
        assert!(kinds.contains(want), "missing {want} in {kinds:?}");
    }
    let fin = sem
        .iter()
        .find(|m| {
            m["kind"] == "observation"
                && m["data"]["observation"]["status"] == "final"
                && m["data"]["observation"]["payload"]["category"] == "duration"
        })
        .expect("a final duration observation");
    assert_eq!(fin["privacy"], "content");
    assert_eq!(
        fin["data"]["observation"]["payload"]["normalized"]["value"],
        1500
    );
    assert_eq!(
        fin["data"]["observation"]["payload"]["mention"],
        "twenty five minutes"
    );
    // Context events are operational and carry no text.
    for m in sem.iter().filter(|m| m["kind"] == "context") {
        assert_eq!(m["privacy"], "operational");
        assert!(!m.to_string().contains("twenty"), "{m}");
    }
    let status = msgs
        .iter()
        .rev()
        .find(|m| m["type"] == "status" && !m["semantic"].is_null())
        .expect("a status with semantics");
    assert_eq!(
        status["semantic"]["capabilities"]["adapter"],
        "ce.semantic.rules"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_attributes_turns_to_the_speakers_the_user_names() {
    let (url, _b) = serve(scripted()).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    // A speaker needs a running conversation.
    send_json(
        &mut ws,
        serde_json::json!({"type":"speaker","label":"Alice"}),
    )
    .await;
    let e = ready(&mut ws).await;
    assert_eq!(e["type"], "error");
    assert_eq!(e["code"], "bridge.no_conversation");
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"speaker":"Alice"}),
    )
    .await;
    let e = ready(&mut ws).await;
    assert_eq!(e["code"], "bridge.bad_message", "{e}");
    // Alice speaks from the first audio.
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"diagnostics":true,"conversation":true,"speaker":"Alice"}),
    )
    .await;
    loop {
        // `ready` may follow diagnostics events.
        if ready(&mut ws).await["type"] == "ready" {
            break;
        }
    }
    // An empty label and a contradictory message are refused.
    send_json(&mut ws, serde_json::json!({"type":"speaker","label":""})).await;
    send_json(
        &mut ws,
        serde_json::json!({"type":"speaker","label":"Bob","unknown":true}),
    )
    .await;
    let sig = ce_audio_intel::synth::speechlike(5, 16_000, 0.3, 24_000);
    let (a, b) = sig.split_at(sig.len() / 2);
    send_pcm_paced(&mut ws, a, 16_000, true).await;
    // Then Bob takes the microphone.
    send_json(&mut ws, serde_json::json!({"type":"speaker","label":"Bob"})).await;
    send_pcm_paced(&mut ws, b, 16_000, true).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    let msgs = collect(&mut ws).await;
    if let Ok(path) = std::env::var("BRIDGE_CONVERSATION_SAMPLE_OUT") {
        let lines: Vec<String> = msgs.iter().map(|m| m.to_string()).collect();
        std::fs::write(path, lines.join("\n")).unwrap();
    }
    let errors: Vec<&str> = msgs
        .iter()
        .filter(|m| m["type"] == "error")
        .map(|m| m["code"].as_str().unwrap())
        .collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors.contains(&"bridge.bad_message"), "{errors:?}");
    let conv: Vec<&Value> = msgs
        .iter()
        .filter(|m| m["type"] == "ce-event" && m["topic"] == "conversation")
        .collect();
    let kinds: std::collections::BTreeSet<&str> =
        conv.iter().map(|m| m["kind"].as_str().unwrap()).collect();
    for want in ["started", "speaker", "segment", "turn", "stopped"] {
        assert!(kinds.contains(want), "missing {want} in {kinds:?}");
    }
    // The assembly's final events precede `end`; the last is `stopped`.
    assert_eq!(msgs.last().unwrap()["type"], "end");
    let stopped = conv.last().unwrap();
    assert_eq!(stopped["kind"], "stopped");
    assert_eq!(stopped["data"]["reason"], "stopped");
    // Every bit of audio had a speaker the user named.
    assert_eq!(
        stopped["data"]["counters"]["unknown_segments"], 0,
        "{stopped}"
    );
    let speaker = |name: &str| {
        let m = conv
            .iter()
            .find(|m| m["kind"] == "speaker" && m["data"]["speaker"]["label"] == name)
            .unwrap_or_else(|| panic!("no speaker {name}"));
        assert_eq!(m["privacy"], "personal");
        m["data"]["speaker"]["id"].clone()
    };
    let (alice, bob) = (speaker("Alice"), speaker("Bob"));
    // The latest revision of each segment, in time order.
    let mut latest = std::collections::BTreeMap::new();
    for m in conv.iter().filter(|m| m["kind"] == "segment") {
        latest.insert(m["data"]["id"].as_u64().unwrap(), &m["data"]);
    }
    let segs: Vec<&&Value> = latest
        .values()
        .filter(|s| s["status"] == "closed")
        .collect();
    assert!(segs.len() >= 2, "{segs:?}");
    assert_eq!(segs.first().unwrap()["attribution"]["speaker"], alice);
    assert_eq!(segs.last().unwrap()["attribution"]["speaker"], bob);
    for s in &segs {
        assert_eq!(s["attribution"]["source"]["kind"], "user_assertion", "{s}");
    }
    let turn_speakers: std::collections::BTreeSet<String> = conv
        .iter()
        .filter(|m| m["kind"] == "turn")
        .map(|m| m["data"]["speaker"].to_string())
        .collect();
    assert!(
        turn_speakers.contains(&alice.to_string()),
        "{turn_speakers:?}"
    );
    assert!(
        turn_speakers.contains(&bob.to_string()),
        "{turn_speakers:?}"
    );
    // Who spoke when, never what was said.
    for m in &conv {
        assert!(!m.to_string().contains("hello"), "{m}");
    }
    let status = msgs
        .iter()
        .rev()
        .find(|m| m["type"] == "status" && !m["conversation"].is_null())
        .expect("a status with the conversation");
    assert!(
        status["conversation"]["counters"]["segments"]
            .as_u64()
            .unwrap()
            >= 1,
        "{status}"
    );
}

fn memory_policy() -> Value {
    serde_json::json!({
        "purpose": "rewind",
        "classes": ["transcript", "conversation", "lifecycle"],
        "retention": {"kind": "session"},
        "on_full": "stop",
    })
}

/// The next reply (`memory` or `error`). Everything read, the reply too,
/// goes to `seen`, in arrival order.
async fn reply(ws: &mut Ws, seen: &mut Vec<Value>) -> Value {
    loop {
        let v = ready(ws).await;
        seen.push(v.clone());
        if v["type"] == "memory" || v["type"] == "error" {
            return v;
        }
    }
}

/// Read until a message in `seen` (or a new one) matches `want`.
async fn until(ws: &mut Ws, seen: &mut Vec<Value>, want: impl Fn(&Value) -> bool) -> Value {
    loop {
        if let Some(v) = seen.iter().find(|v| want(v)) {
            return v.clone();
        }
        let v = ready(ws).await;
        seen.push(v);
    }
}

fn memory_event(kind: &'static str) -> impl Fn(&Value) -> bool {
    move |v: &Value| v["type"] == "ce-event" && v["topic"] == "memory" && v["kind"] == kind
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_records_the_session_and_rewinds_it_after_the_end() {
    let (url, _b) = serve(scripted()).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    let mut seen = Vec::new();
    // Nothing to ask before memory was asked for.
    send_json(&mut ws, serde_json::json!({"type":"memory-status"})).await;
    let e = reply(&mut ws, &mut seen).await;
    assert_eq!(e["code"], "bridge.no_memory", "{e}");
    // A memory that would keep nothing is refused, with the session.
    let mut ephemeral = memory_policy();
    ephemeral["retention"] = serde_json::json!({"kind": "ephemeral"});
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"memory":ephemeral}),
    )
    .await;
    let e = reply(&mut ws, &mut seen).await;
    assert!(e["code"].as_str().unwrap().starts_with("memory."), "{e}");
    assert_eq!(e["fatal"], true);

    // Opt in, with a conversation: Alice speaks.
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"diagnostics":true,
            "conversation":true,"speaker":"Alice","memory":memory_policy()}),
    )
    .await;
    loop {
        let v = ready(&mut ws).await;
        let r = v["type"] == "ready";
        seen.push(v);
        if r {
            break;
        }
    }
    let sig = ce_audio_intel::synth::speechlike(5, 16_000, 0.3, 24_000);
    send_pcm_paced(&mut ws, &sig, 16_000, true).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    let msgs = collect(&mut ws).await;
    assert_eq!(msgs.last().unwrap()["type"], "end");
    seen.extend(msgs);
    let started = until(&mut ws, &mut seen, memory_event("started")).await;
    assert_eq!(started["privacy"], "operational");
    assert_eq!(started["data"]["generation"], 1);
    // Recording stops at the end; the session stays to be rewound.
    let stopped = until(&mut ws, &mut seen, memory_event("stopped")).await;
    assert_eq!(stopped["data"]["reason"], "requested", "{stopped}");

    send_json(&mut ws, serde_json::json!({"type":"memory-status"})).await;
    let st = reply(&mut ws, &mut seen).await;
    assert_eq!(st["op"], "status", "{st}");
    let st = &st["result"];
    assert_eq!(st["state"]["state"], "stopped", "{st}");
    assert_eq!(st["policy"]["purpose"], "rewind");
    assert_eq!(st["retention"]["erase_on_session_close"], true);
    assert!(!st["consent"]["granted_at"].is_null(), "{st}");
    assert!(st["records"].as_u64().unwrap() > 0, "{st}");
    assert!(st["utterances"].as_u64().unwrap() >= 1, "{st}");

    // The whole timeline, page by page, in (event time, journal) order.
    let mut records = Vec::new();
    let mut after = Value::Null;
    loop {
        send_json(
            &mut ws,
            serde_json::json!({"type":"timeline","query":{"after":after,"limit":64}}),
        )
        .await;
        let page = reply(&mut ws, &mut seen).await;
        assert_eq!(page["op"], "timeline", "{page}");
        records.extend(
            page["result"]["records"]
                .as_array()
                .unwrap()
                .iter()
                .cloned(),
        );
        after = page["result"]["next"].clone();
        if after.is_null() {
            break;
        }
    }
    assert_eq!(records.len() as u64, st["records"].as_u64().unwrap());
    let order: Vec<(u64, u64)> = records
        .iter()
        .map(|r| {
            (
                r["event_time"].as_u64().unwrap(),
                r["seq"].as_u64().unwrap(),
            )
        })
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    let kinds: std::collections::BTreeSet<&str> = records
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    for want in [
        "speech.transcript",
        "conversation.segment",
        "conversation.turn",
        "audio.stream_state_changed",
    ] {
        assert!(kinds.contains(want), "missing {want} in {kinds:?}");
    }
    // Every record is an event this client saw, sealed (not signed).
    let published: std::collections::BTreeSet<u64> = seen
        .iter()
        .filter(|m| m["type"] == "ce-event")
        .map(|m| m["sequence"].as_u64().unwrap())
        .collect();
    for r in &records {
        assert!(
            published.contains(&r["event_sequence"].as_u64().unwrap()),
            "{r}"
        );
        assert_eq!(r["integrity"]["algorithm"], "fnv1a64");
        assert_eq!(r["integrity"]["cryptographic"], false);
        assert_ne!(r["topic"], "memory", "memory never records itself");
    }

    // REWIND (reconstruction): step through the recording, 500 ms at a
    // time; each utterance at its latest revision.
    send_json(
        &mut ws,
        serde_json::json!({"type":"rewind-open","request":{"revisions":"latest"}}),
    )
    .await;
    let c = reply(&mut ws, &mut seen).await;
    assert_eq!(c["op"], "rewind-open", "{c}");
    assert_eq!(c["result"]["state"], "open");
    let cursor = c["result"]["id"].clone();
    let start = c["result"]["position"].clone();
    let mut spans = std::collections::BTreeMap::new();
    let mut ended = false;
    for _ in 0..200 {
        send_json(
            &mut ws,
            serde_json::json!({"type":"rewind-step","cursor":cursor,"step":{"duration_ms":500}}),
        )
        .await;
        let w = reply(&mut ws, &mut seen).await;
        assert_eq!(w["op"], "rewind-step", "{w}");
        let w = &w["result"];
        assert_eq!(w["policy"]["purpose"], "rewind");
        for t in w["transcripts"].as_array().unwrap() {
            spans.insert(t["utterance"].as_u64().unwrap(), t.clone());
        }
        for m in w["media"].as_array().unwrap() {
            assert_eq!(m["availability"]["state"], "unavailable", "{m}");
            assert_eq!(m["availability"]["reason"], "not_retained", "{m}");
            assert_eq!(m["format"]["sample_rate"], 16_000, "{m}");
        }
        if w["cursor"]["state"] == "ended" {
            ended = true;
            break;
        }
    }
    assert!(ended, "the cursor reaches the end of a stopped memory");
    let alice = seen
        .iter()
        .find(|m| {
            m["type"] == "ce-event"
                && m["kind"] == "speaker"
                && m["data"]["speaker"]["label"] == "Alice"
        })
        .expect("Alice")["data"]["speaker"]["id"]
        .clone();
    let first = spans.values().next().expect("a transcript span");
    assert_eq!(first["status"], "final", "{first}");
    assert!(first["text"].as_str().unwrap().contains("hello"), "{first}");
    assert_eq!(first["speakers"][0]["speaker"], alice, "{first}");
    // Seek back to the start; close; a closed cursor is gone.
    send_json(
        &mut ws,
        serde_json::json!({"type":"rewind-seek","cursor":cursor,"position":start}),
    )
    .await;
    let c = reply(&mut ws, &mut seen).await;
    assert_eq!(c["result"]["state"], "open", "{c}");
    send_json(
        &mut ws,
        serde_json::json!({"type":"rewind-close","cursor":cursor}),
    )
    .await;
    let c = reply(&mut ws, &mut seen).await;
    assert_eq!(c["result"]["state"], "closed", "{c}");
    send_json(
        &mut ws,
        serde_json::json!({"type":"rewind-step","cursor":cursor,"step":{"duration_ms":2000}}),
    )
    .await;
    let e = reply(&mut ws, &mut seen).await;
    assert_eq!(e["code"], "memory.unknown_cursor", "{e}");

    // REWIND (replay as it happened): over recording time, each utterance
    // at the revision it had reached; the text grows to its final.
    send_json(
        &mut ws,
        serde_json::json!({"type":"rewind-open","request":{"revisions":"as_recorded","classes":["transcript"]}}),
    )
    .await;
    let c = reply(&mut ws, &mut seen).await;
    assert_eq!(c["result"]["revisions"], "as_recorded", "{c}");
    let cursor = c["result"]["id"].clone();
    let mut seen_revisions = Vec::new();
    let mut ended = false;
    for _ in 0..400 {
        send_json(
            &mut ws,
            serde_json::json!({"type":"rewind-step","cursor":cursor,"step":{"duration_ms":250}}),
        )
        .await;
        let w = reply(&mut ws, &mut seen).await;
        let w = &w["result"];
        for r in w["records"].as_array().unwrap() {
            assert_eq!(r["class"], "transcript", "{r}");
        }
        if let Some(t) = w["transcripts"].as_array().unwrap().first() {
            let rev = t["revision"].as_u64().unwrap();
            if seen_revisions.last() != Some(&rev) {
                seen_revisions.push(rev);
            }
        }
        if w["cursor"]["state"] == "ended" {
            ended = true;
            break;
        }
    }
    assert!(ended);
    assert!(seen_revisions.len() >= 2, "{seen_revisions:?}");
    assert!(
        seen_revisions.windows(2).all(|w| w[0] < w[1]),
        "{seen_revisions:?}"
    );

    // Erase: verified, and nothing is left to ask about.
    send_json(&mut ws, serde_json::json!({"type":"memory-erase"})).await;
    let r = reply(&mut ws, &mut seen).await;
    assert_eq!(r["op"], "erase", "{r}");
    assert_eq!(r["result"]["verified"], true, "{r}");
    assert_eq!(r["result"]["remaining"], 0, "{r}");
    assert_eq!(
        r["result"]["records"].as_u64().unwrap(),
        st["records"].as_u64().unwrap()
    );
    let erased = until(&mut ws, &mut seen, memory_event("erased")).await;
    assert_eq!(erased["data"]["reason"], "requested");
    send_json(&mut ws, serde_json::json!({"type":"memory-status"})).await;
    let e = reply(&mut ws, &mut seen).await;
    assert_eq!(e["code"], "memory.not_found", "{e}");
    // Memory events carry counts, never what was said.
    for m in seen.iter().filter(|m| m["topic"] == "memory") {
        assert!(!m.to_string().contains("hello"), "{m}");
    }

    // A new start ends the kept session; withdrawing consent erases at once.
    let part1 = seen;
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"diagnostics":true,"memory":memory_policy()}),
    )
    .await;
    let mut seen = Vec::new();
    until(&mut ws, &mut seen, |v| v["type"] == "ready").await;
    send_pcm(&mut ws, &sig[..16_000], 16_000).await;
    send_json(&mut ws, serde_json::json!({"type":"memory-revoke"})).await;
    let r = reply(&mut ws, &mut seen).await;
    assert_eq!(r["op"], "revoke", "{r}");
    let erased = until(&mut ws, &mut seen, memory_event("erased")).await;
    assert_eq!(erased["data"]["reason"], "revoked", "{erased}");
    assert_eq!(erased["data"]["report"]["verified"], true, "{erased}");
    send_json(&mut ws, serde_json::json!({"type":"memory-status"})).await;
    let e = reply(&mut ws, &mut seen).await;
    assert_eq!(e["code"], "memory.revoked", "{e}");
    send_json(&mut ws, serde_json::json!({"type":"abort"})).await;
    let end = until(&mut ws, &mut seen, |v| v["type"] == "end").await;
    assert_eq!(end["aborted"], true);
    if let Ok(path) = std::env::var("BRIDGE_MEMORY_SAMPLE_OUT") {
        let lines: Vec<String> = part1.iter().chain(&seen).map(|m| m.to_string()).collect();
        std::fs::write(path, lines.join("\n")).unwrap();
    }
}

/// The scripted recognizer; its first model load fails.
struct FailsOnce(ScriptedFactory, Arc<AtomicBool>);

struct FailsOnceAdapter(Box<dyn AsrAdapter>, Arc<AtomicBool>);

impl AsrFactory for FailsOnce {
    fn capabilities(&self) -> AsrCapabilities {
        self.0.capabilities()
    }
    fn create(&self) -> Result<Box<dyn AsrAdapter>, CeError> {
        Ok(Box::new(FailsOnceAdapter(self.0.create()?, self.1.clone())))
    }
}

impl AsrAdapter for FailsOnceAdapter {
    fn load(&mut self) -> Result<LoadOutcome, CeError> {
        if !self.1.swap(true, Ordering::SeqCst) {
            return Err(CeError::new(
                ErrorCategory::Provider,
                "speech.scripted_load",
                "scripted load failure",
            ));
        }
        self.0.load()
    }
    fn begin(&mut self, utterance: u64, language: &LanguageHint) -> Result<(), CeError> {
        self.0.begin(utterance, language)
    }
    fn accept(&mut self, samples: &[f32]) -> Result<Option<AdapterHypothesis>, CeError> {
        self.0.accept(samples)
    }
    fn finalize(&mut self) -> Result<AdapterHypothesis, CeError> {
        self.0.finalize()
    }
    fn reset(&mut self) {
        self.0.reset();
    }
}

/// Phase 12: two sessions on one connection. In the first the recognizer
/// does not load and its circuit opens; in the second it recovers. All
/// circuit values are local-development values of this test.
/// The next `modality` reply or error; everything read goes to `seen`.
async fn modality_reply(ws: &mut Ws, seen: &mut Vec<Value>) -> Value {
    loop {
        let v = ready(ws).await;
        seen.push(v.clone());
        if v["type"] == "modality" || v["type"] == "error" {
            return v;
        }
    }
}

fn modality_frame(source: Value, seq: u64) -> Value {
    use ce_core::modality::{
        FrameInput, FrameIntegrity, InputPayload, ModalityInput, PixelFormat, SourceId, SourceTime,
    };
    use ce_core::time::MonotonicTime;
    let at = |ms: u64| SourceTime {
        ticks: None,
        at: Some(MonotonicTime::from_nanos(ms * 1_000_000)),
    };
    let input = ModalityInput {
        source: SourceId(source.as_u64().unwrap() as u32),
        sequence: seq,
        item: seq,
        revision: 0,
        discontinuity: None,
        payload: InputPayload::Frame(FrameInput {
            interval: (at(seq * 40), at(seq * 40 + 40)),
            width: 640,
            height: 480,
            format: PixelFormat::Rgba8,
            integrity: FrameIntegrity::NotProvided,
        }),
    };
    serde_json::json!({"type":"modality-submit","input":input})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn modalities_report_devices_permissions_captions_and_frames() {
    use ce_core::intel::ScoreSemantics;
    use ce_core::modality::{
        ConfidenceScale, FrameKey, InputPayload, ModalityInput, PixelRect, RawOcr, RawRegion,
        SourceId,
    };
    let (url, _b) = serve(scripted()).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    let mut seen = Vec::new();
    send_json(&mut ws, serde_json::json!({"type":"modality-status"})).await;
    assert_eq!(
        modality_reply(&mut ws, &mut seen).await["code"],
        "bridge.no_modalities"
    );
    // A policy that enables nothing refuses the session.
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"modalities":{"enabled":[]}}),
    )
    .await;
    let e = modality_reply(&mut ws, &mut seen).await;
    assert_eq!(e["code"], "modality.invalid_policy", "{e}");
    assert_eq!(e["fatal"], true);

    send_json(
        &mut ws,
        serde_json::json!({
            "type":"start","lang":"en","sampleRate":16000,"diagnostics":true,
            "modalities":{
                "enabled":["audio","visual_frame","ocr","captions"],
                "captions":{"partials":false,"speakers":false}
            }
        }),
    )
    .await;
    assert_eq!(ready(&mut ws).await["type"], "ready");

    // The browser microphone: one scoped device, permission from the
    // consent `start` recorded, capturing once the stream runs.
    send_json(&mut ws, serde_json::json!({"type":"modality-status"})).await;
    let st = modality_reply(&mut ws, &mut seen).await;
    assert_eq!(st["op"], "status", "{st}");
    let st = &st["result"];
    assert_eq!(st["generation"], 1);
    assert_eq!(st["devices"].as_array().unwrap().len(), 1);
    assert_eq!(st["devices"][0]["id"], 1);
    assert!(!st.to_string().contains("Talktual browser microphone"));
    let audio = st["modalities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "audio")
        .unwrap();
    assert_ne!(audio["health"]["health"], "blocked", "{audio}");
    // Audio permission is derived; the client cannot set it.
    send_json(
        &mut ws,
        serde_json::json!({"type":"modality-permission","report":{"modality":"audio","status":"granted","source":"user","scope":{"scope":"session"}}}),
    )
    .await;
    assert_eq!(
        modality_reply(&mut ws, &mut seen).await["code"],
        "modality.derived_permission"
    );

    // A camera the client describes; frames wait for both permissions.
    send_json(
        &mut ws,
        serde_json::json!({"type":"modality-source","spec":{
            "modality":"visual_frame","clock":{"clock":"monotonic"},
            "capabilities":{"formats":["rgba8"],"max_width":640,"max_height":480}
        }}),
    )
    .await;
    let cam = modality_reply(&mut ws, &mut seen).await;
    assert_eq!(cam["op"], "source", "{cam}");
    let cam_id = cam["result"]["id"].clone();
    send_json(&mut ws, modality_frame(cam_id.clone(), 0)).await;
    assert_eq!(
        modality_reply(&mut ws, &mut seen).await["code"],
        "modality.permission_not_granted"
    );
    for side in ["user", "platform"] {
        send_json(
            &mut ws,
            serde_json::json!({"type":"modality-permission","report":{"modality":"visual_frame","status":"granted","source":side,"scope":{"scope":"session"}}}),
        )
        .await;
        assert_eq!(modality_reply(&mut ws, &mut seen).await["op"], "permission");
    }
    send_json(&mut ws, modality_frame(cam_id.clone(), 0)).await;
    let r = modality_reply(&mut ws, &mut seen).await;
    assert_eq!(r["result"]["outcome"], "accepted", "{r}");
    send_json(&mut ws, modality_frame(cam_id.clone(), 0)).await;
    assert_eq!(
        modality_reply(&mut ws, &mut seen).await["result"]["outcome"],
        "duplicate"
    );

    // OCR output a client adapter produced, about the frame just sent.
    send_json(
        &mut ws,
        serde_json::json!({"type":"modality-source","spec":{"modality":"ocr"}}),
    )
    .await;
    let reader = modality_reply(&mut ws, &mut seen).await["result"]["id"].clone();
    let ocr = ModalityInput {
        source: SourceId(reader.as_u64().unwrap() as u32),
        sequence: 0,
        item: 0,
        revision: 0,
        discontinuity: None,
        payload: InputPayload::Ocr(RawOcr {
            frame: FrameKey {
                source: SourceId(cam_id.as_u64().unwrap() as u32),
                item: 0,
            },
            regions: vec![RawRegion {
                text: "EXIT".into(),
                bounds: PixelRect {
                    x: 320,
                    y: 0,
                    width: 320,
                    height: 240,
                },
                confidence: Some(0.5),
                language: None,
            }],
            scale: ConfidenceScale::Unit,
            semantics: ScoreSemantics::HeuristicConfidence,
            confidence: None,
            language: None,
        }),
    };
    send_json(
        &mut ws,
        serde_json::json!({"type":"modality-submit","input":ocr}),
    )
    .await;
    let r = modality_reply(&mut ws, &mut seen).await;
    assert_eq!(r["result"]["outcome"], "accepted", "{r}");
    assert_eq!(r["result"]["payload"]["kind"], "ocr");
    assert_eq!(r["result"]["payload"]["regions"][0]["bounds"]["x"], 0.5);
    // The Engine Lab's simulated reader, exactly as the page sends it: it
    // claims no confidence, and none is made up.
    send_json(
        &mut ws,
        serde_json::json!({"type":"modality-submit","input":{
            "source":reader,"sequence":1,"item":1,"revision":0,"discontinuity":null,
            "payload":{"kind":"ocr","frame":{"source":cam_id,"item":0},
                "regions":[{"text":"EXIT","bounds":{"x":320,"y":0,"width":320,"height":240},"confidence":null,"language":null}],
                "scale":"unit","semantics":"heuristic_confidence","confidence":null,"language":null}
        }}),
    )
    .await;
    let r = modality_reply(&mut ws, &mut seen).await;
    assert_eq!(r["result"]["outcome"], "accepted", "{r}");
    assert!(
        r["result"]["payload"]["regions"][0]["confidence"].is_null(),
        "{r}"
    );
    assert!(r["result"]["payload"]["confidence"].is_null(), "{r}");
    send_json(
        &mut ws,
        serde_json::json!({"type":"modality-negotiate","device":1,"preference":{"sample_rate":16000,"channels":1}}),
    )
    .await;
    let f = modality_reply(&mut ws, &mut seen).await;
    assert_eq!(f["op"], "negotiate", "{f}");

    // Speech: captions from the session's own transcript.
    let sig = ce_audio_intel::synth::speechlike(5, 16_000, 0.3, 24_000);
    send_pcm_paced(&mut ws, &sig, 16_000, true).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    seen.extend(collect(&mut ws).await);
    assert_eq!(seen.last().unwrap()["type"], "end");
    if let Ok(path) = std::env::var("BRIDGE_MODALITY_SAMPLE_OUT") {
        let lines: Vec<String> = seen.iter().map(|m| m.to_string()).collect();
        std::fs::write(path, lines.join("\n")).unwrap();
    }

    let modality: Vec<&Value> = seen
        .iter()
        .filter(|m| m["type"] == "ce-event" && m["topic"] == "modality")
        .collect();
    let observation = |kind: &str| {
        modality
            .iter()
            .filter(|m| m["kind"] == "observation" && m["data"]["payload"]["kind"] == kind)
            .copied()
            .collect::<Vec<_>>()
    };
    let captions = observation("caption");
    assert_eq!(captions.len(), 1, "finals only: {captions:?}");
    assert_eq!(captions[0]["privacy"], "content");
    assert_eq!(captions[0]["data"]["payload"]["status"], "final");
    assert_eq!(captions[0]["data"]["payload"]["text"], "hello world again");
    let ocr = observation("ocr");
    assert_eq!(ocr.len(), 2, "{ocr:?}");
    assert!(ocr.iter().all(|m| m["privacy"] == "content"));
    let frames = observation("frame");
    assert_eq!(frames.len(), 1, "the duplicate is not published again");
    assert_eq!(frames[0]["privacy"], "operational");
    assert!(
        modality.iter().any(|m| m["kind"] == "capturing"
            && m["data"]["modalities"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k == "audio")),
        "the capture indicator shows the microphone"
    );
    let status = seen.iter().rev().find(|m| m["type"] == "status").unwrap();
    assert_eq!(status["modality"]["generation"], 1, "{status}");
    for m in &seen {
        assert!(
            !m.to_string().contains("Talktual browser microphone"),
            "{m}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routes_are_decided_reported_and_enforced() {
    let factory = FailsOnce(scripted(), Arc::new(AtomicBool::new(false)));
    let (url, _b) = serve(factory).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    send_json(&mut ws, serde_json::json!({"type":"routes"})).await;
    assert_eq!(ready(&mut ws).await["code"], "bridge.not_started");
    // A policy that permits nothing refuses the session.
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"routes":{"permitted":[]}}),
    )
    .await;
    let e = ready(&mut ws).await;
    assert_eq!(e["code"], "route.no_eligible_route", "{e}");
    assert_eq!(e["fatal"], true);
    // A policy the engine does not know is not guessed at.
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en","sampleRate":16000,"routes":{"cheapest":true}}),
    )
    .await;
    assert_eq!(ready(&mut ws).await["code"], "bridge.bad_message");

    let start = serde_json::json!({
        "type":"start","lang":"en","sampleRate":16000,"diagnostics":true,
        "routes":{
            "prefer":["ce.asr.scripted"],
            "circuit":{"failure_threshold":1,"cooldown_ms":10,"half_open_probes":1}
        }
    });
    send_json(&mut ws, start.clone()).await;
    let failed = collect(&mut ws).await;
    // Longer than the cooldown: the next start may probe the recognizer.
    tokio::time::sleep(Duration::from_millis(20)).await;
    send_json(&mut ws, start).await;
    let sig = ce_audio_intel::synth::speechlike(5, 16_000, 0.3, 24_000);
    send_pcm_paced(&mut ws, &sig, 16_000, true).await;
    send_json(&mut ws, serde_json::json!({"type":"routes"})).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    let recovered = collect(&mut ws).await;
    if let Ok(path) = std::env::var("BRIDGE_ROUTE_SAMPLE_OUT") {
        let lines: Vec<String> = failed
            .iter()
            .chain(&recovered)
            .map(|m| m.to_string())
            .collect();
        std::fs::write(path, lines.join("\n")).unwrap();
    }

    let route_kinds = |msgs: &[Value]| -> Vec<String> {
        msgs.iter()
            .filter(|m| m["type"] == "ce-event" && m["topic"] == "route")
            .inspect(|m| assert_eq!(m["privacy"], "operational"))
            .map(|m| m["kind"].as_str().unwrap().to_owned())
            .collect()
    };
    // The outcome precedes `end`.
    assert_eq!(
        route_kinds(&failed),
        ["decided", "circuit_changed", "outcome"]
    );
    assert_eq!(failed.last().unwrap()["type"], "end");
    assert_eq!(
        route_kinds(&recovered),
        [
            "decided",
            "circuit_changed",
            "circuit_changed",
            "recovered",
            "outcome"
        ]
    );
    assert_eq!(recovered.last().unwrap()["type"], "end");
    let outcome = |msgs: &[Value]| {
        msgs.iter()
            .find(|m| m["kind"] == "outcome")
            .map(|m| m["data"]["outcome"]["result"].clone())
            .unwrap()
    };
    assert_eq!(outcome(&failed), "failure");
    assert_eq!(outcome(&recovered), "success");

    let reply = recovered.iter().find(|m| m["type"] == "routes").unwrap();
    assert_eq!(reply["policy"]["prefer"][0], "ce.asr.scripted");
    assert_eq!(reply["recent_decisions"][0]["selected"], "ce.asr.scripted");
    assert_eq!(reply["counters"]["recovered"], 1);
    let status = recovered
        .iter()
        .rev()
        .find(|m| m["type"] == "status")
        .unwrap();
    assert_eq!(
        status["routes"]["circuits"][0]["adapter"],
        "ce.asr.scripted"
    );
    // What was said is never part of routing.
    for m in failed.iter().chain(&recovered) {
        if m["topic"] == "route" || m["type"] == "routes" {
            assert!(!m.to_string().contains("hello"), "{m}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the sherpa-onnx model (CE_SHERPA_MODEL_DIR)"]
async fn the_real_model_and_semantics_find_the_time_in_a_fixture() {
    let (url, _b) = serve(real()).await;
    let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
    send_json(
        &mut ws,
        serde_json::json!({"type":"start","lang":"en-US","sampleRate":16000,"segmentation":"activity","diagnostics":true,"semantics":true}),
    )
    .await;
    assert_eq!(ready(&mut ws).await["type"], "ready");
    let mut audio = vec![0.0f32; 8_000];
    audio.extend(fixture("dev_rms_meeting"));
    audio.extend(vec![0.0f32; 16_000]);
    send_pcm_paced(&mut ws, &audio, 16_000, true).await;
    send_json(&mut ws, serde_json::json!({"type":"stop"})).await;
    let msgs = collect(&mut ws).await;
    let finals: Vec<&str> = msgs
        .iter()
        .filter(|m| m["type"] == "final")
        .filter_map(|m| m["text"].as_str())
        .collect();
    let obs: Vec<&Value> = msgs
        .iter()
        .filter(|m| m["topic"] == "semantic" && m["kind"] == "observation")
        .map(|m| &m["data"]["observation"])
        .filter(|o| o["status"] == "final")
        .collect();
    // Evidence for the report (real model output; synthetic speech).
    println!("finals: {finals:?}");
    for o in &obs {
        println!(
            "final observation: {} {} {} {}",
            o["payload"]["type"],
            o["payload"]["category"],
            o["payload"]["mention"],
            o["payload"]["normalized"]
        );
    }
    let time = obs
        .iter()
        .find(|o| o["payload"]["category"] == "time_of_day")
        .unwrap_or_else(|| panic!("a final time observation in {finals:?}"));
    assert_eq!(time["payload"]["normalized"]["value"]["hour"], 9);
    assert_eq!(time["payload"]["normalized"]["value"]["minute"], 30);
    assert!(
        time["payload"]["normalized"]["value"]["pm"].is_null(),
        "am/pm was not said"
    );
    assert!(msgs.iter().any(|m| m["type"] == "end"));
}

/// Many people at once: text sessions (the browser recognizes) are not
/// limited by the recognizer, audio sessions are (MAX_AUDIO_RECOGNITIONS),
/// and a place comes back when its session ends. The engine's own defaults
/// (4 translation streams, 8 recognitions and streams) refused the fifth
/// person before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_sessions_are_limited_text_sessions_are_not() {
    use talktual_bridge::MAX_AUDIO_RECOGNITIONS;
    let (url, _b) = serve(scripted()).await;
    let audio = serde_json::json!({"type":"start","lang":"en","sampleRate":16000});
    let mut running = Vec::new();
    for i in 0..MAX_AUDIO_RECOGNITIONS {
        let mut ws = connect(&url, Some("http://localhost:5173")).await.unwrap();
        // The second keeps its memory after a stop (checked at the end).
        let mut start = audio.clone();
        if i == 1 {
            start["memory"] = memory_policy();
        }
        send_json(&mut ws, start).await;
        assert_eq!(ready(&mut ws).await["type"], "ready");
        running.push(ws);
    }
    // One more audio session is refused, clearly and for good.
    let mut extra = connect(&url, None).await.unwrap();
    send_json(&mut extra, audio.clone()).await;
    let refused = ready(&mut extra).await;
    assert_eq!(refused["type"], "error");
    assert_eq!(refused["code"], "bridge.recognizer_busy");
    assert_eq!(refused["fatal"], true);
    // Text sessions still start, well past the engine's old limits.
    let mut texts = Vec::new();
    for _ in 0..24 {
        let mut ws = connect(&url, None).await.unwrap();
        send_json(
            &mut ws,
            serde_json::json!({"type":"start","lang":"hu","sampleRate":16000,"input":"text"}),
        )
        .await;
        assert_eq!(ready(&mut ws).await["type"], "ready");
        texts.push(ws);
    }
    // Ending one audio session gives its place back (the bridge frees it
    // before it answers "end").
    let mut first = running.remove(0);
    send_json(&mut first, serde_json::json!({"type":"abort"})).await;
    let end = collect(&mut first).await;
    assert_eq!(end.last().unwrap()["type"], "end");
    send_json(&mut extra, audio.clone()).await;
    assert_eq!(ready(&mut extra).await["type"], "ready");
    // A refused start on a connection does not take a place either: the
    // limit is still exactly full, not over.
    let mut over = connect(&url, None).await.unwrap();
    send_json(&mut over, audio.clone()).await;
    assert_eq!(ready(&mut over).await["code"], "bridge.recognizer_busy");
    // A normal stop of the session kept for its memory frees its place too,
    // while its memory stays.
    let mut kept = running.remove(0);
    send_json(&mut kept, serde_json::json!({"type":"stop"})).await;
    let end = collect(&mut kept).await;
    assert_eq!(end.last().unwrap()["aborted"], false, "{end:?}");
    send_json(&mut kept, serde_json::json!({"type":"memory-status"})).await;
    let status = ready(&mut kept).await;
    assert_ne!(status["code"], "bridge.no_memory", "{status}");
    send_json(&mut over, audio).await;
    assert_eq!(ready(&mut over).await["type"], "ready");
}
