//! CE's versioned API on the bridge's port (Phase 14, ADR-0040), over a real
//! WebSocket on 127.0.0.1 with CE's **scripted** adapter (no model).
//!
//! Set `BRIDGE_API_SAMPLE_OUT` to a path to record the exchange as JSONL
//! (`{"c": request}` / `{"s": frame}` lines) for the TypeScript SDK's
//! replay test.

use std::sync::Arc;
use std::time::Duration;

use ce_core::speech::{LanguageSupport, LanguageTag};
use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use talktual_bridge::{API_PATH, Bridge, BridgeConfig, config_text};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn scripted() -> ScriptedFactory {
    ScriptedFactory::new(vec![UtteranceScript::progressive("hello world again", 200)])
        .with_capabilities(|c| {
            c.languages = LanguageSupport::Fixed(vec![LanguageTag::parse("en").unwrap()]);
        })
}

async fn serve() -> (String, Arc<Bridge>) {
    let bridge = Bridge::start(scripted(), BridgeConfig::default())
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

/// An API client that records what it sends and receives.
struct Client {
    ws: Ws,
    n: u64,
    log: Vec<Value>,
    /// Stream frames that arrived while waiting for a response.
    pending: Vec<Value>,
}

impl Client {
    async fn open(url: &str) -> Self {
        let ws = connect(&format!("{url}{API_PATH}"), Some("http://localhost:5173"))
            .await
            .unwrap();
        Self {
            ws,
            n: 0,
            log: Vec::new(),
            pending: Vec::new(),
        }
    }

    async fn next(&mut self) -> Value {
        let m = tokio::time::timeout(Duration::from_secs(30), self.ws.next())
            .await
            .expect("the gateway answers in time")
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
        self.log.push(json!({ "s": v }));
        v
    }

    async fn call(
        &mut self,
        op: &str,
        project: Option<&str>,
        key: Option<&str>,
        body: Value,
    ) -> Value {
        self.n += 1;
        let id = format!("r{}", self.n);
        let mut req = json!({ "v": 1, "id": id, "op": op, "body": body });
        if let Some(p) = project {
            req["project"] = json!(p);
        }
        if let Some(k) = key {
            req["idempotency_key"] = json!(k);
        }
        self.log.push(json!({ "c": req }));
        self.ws
            .send(Message::Text(req.to_string().into()))
            .await
            .unwrap();
        loop {
            let v = self.next().await;
            if v["frame"] == "response" && v["id"] == id.as_str() {
                return v;
            }
            self.pending.push(v);
        }
    }

    /// Stream frames until one is terminal.
    async fn until_end(&mut self) -> Vec<Value> {
        let mut out = std::mem::take(&mut self.pending);
        while !out.iter().any(|f| f["terminal"] == true) {
            let v = self.next().await;
            assert_eq!(v["frame"], "stream", "{v}");
            out.push(v);
        }
        out
    }
}

fn result(v: &Value) -> &Value {
    assert_eq!(v["ok"], true, "{v}");
    &v["result"]
}

/// Send `samples` as 20 ms little-endian i16 frames.
async fn send_pcm(ws: &mut Ws, samples: &[f32], rate: u32) {
    for chunk in samples.chunks((rate / 50) as usize) {
        let bytes: Vec<u8> = chunk
            .iter()
            .flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        ws.send(Message::Binary(bytes.into())).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_api_runs_a_session_and_follows_a_lab_recognition() {
    let (url, _b) = serve().await;
    let mut api = Client::open(&url).await;

    // CE-P14-R001: the catalog, and what this bridge offers.
    let info = api.call("system.info", None, None, json!({})).await;
    let info = result(&info);
    assert_eq!(info["api_version"], 1);
    assert_eq!(info["auth"], json!({"local": true, "api_keys": false}));
    assert_eq!(info["quotas_configured"], false);
    let health = api
        .call("system.health", Some("local"), None, json!({}))
        .await;
    assert_eq!(result(&health)["ready"], true);

    // CE-P14-R002, R005: an API session and its stream, end to end.
    let created = api
        .call(
            "sessions.create",
            Some("local"),
            Some("sdk-demo-1"),
            json!({}),
        )
        .await;
    let session = result(&created)["session"].as_str().unwrap().to_owned();
    let replay = api
        .call(
            "sessions.create",
            Some("local"),
            Some("sdk-demo-1"),
            json!({}),
        )
        .await;
    assert_eq!(replay["replayed"], true);
    assert_eq!(result(&replay)["session"], session.as_str());
    let opened = api
        .call(
            "streams.open",
            Some("local"),
            None,
            json!({"session": session, "include_content": true, "credit": 32}),
        )
        .await;
    let stream = result(&opened)["stream"].as_str().unwrap().to_owned();
    let closed = api
        .call(
            "sessions.close",
            Some("local"),
            Some("sdk-demo-close"),
            json!({"session": session}),
        )
        .await;
    assert_eq!(result(&closed)["state"], "closed");
    let frames = api.until_end().await;
    let last = frames.last().unwrap();
    assert_eq!(
        (last["item"].as_str(), last["reason"].as_str()),
        (Some("end"), Some("session_closed"))
    );
    assert_eq!(last["stream"], stream.as_str());
    assert!(
        frames.iter().any(|f| f["event"]["data"]["to"] == "closing"),
        "{frames:?}"
    );

    // CE-P14-R003 / D-18: a Lab recognition is visible to the API, read-only.
    let mut lab = connect(&url, Some("http://localhost:5173")).await.unwrap();
    lab.send(Message::Text(
        json!({"type":"start","lang":"en","sampleRate":16000})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ready = tokio::time::timeout(Duration::from_secs(30), lab.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(ready.to_text().unwrap().contains("\"ready\""));
    let list = api
        .call("sessions.list", Some("local"), None, json!({}))
        .await;
    let host = result(&list)["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["origin"] == "host" && s["state"] == "active")
        .cloned()
        .expect("the Lab session is adopted");
    assert_eq!(host["closable"], false);
    let lab_session = host["session"].as_str().unwrap().to_owned();
    let refused = api
        .call(
            "sessions.close",
            Some("local"),
            Some("not-mine"),
            json!({"session": lab_session}),
        )
        .await;
    assert_eq!(refused["error"]["code"], "session.not_owned");
    let opened = api
        .call(
            "streams.open",
            Some("local"),
            None,
            json!({"session": lab_session, "include_content": true, "credit": 256}),
        )
        .await;
    result(&opened);
    send_pcm(&mut lab, &vec![0.01; 19_200], 16_000).await;
    lab.send(Message::Text(json!({"type":"stop"}).to_string().into()))
        .await
        .unwrap();
    let frames = api.until_end().await;
    let topics: Vec<&str> = frames
        .iter()
        .filter_map(|f| f["event"]["topic"].as_str())
        .collect();
    assert!(topics.contains(&"speech"), "{topics:?}");
    let fin = frames
        .iter()
        .find(|f| f["event"]["kind"] == "transcript" && f["event"]["data"]["status"] == "final")
        .expect("the final transcript reaches the API stream");
    assert_eq!(fin["event"]["privacy"], "content");
    assert_eq!(fin["event"]["redacted"], false);
    assert_eq!(
        fin["event"]["data"]["text"]["committed"], "hello world again",
        "{fin}"
    );
    assert_eq!(frames.last().unwrap()["reason"], "session_closed");
    // Sequence numbers are gap-free and increasing.
    let seqs: Vec<u64> = frames.iter().map(|f| f["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");

    let rec = api
        .call("usage.reconcile", Some("local"), None, json!({}))
        .await;
    assert_eq!(result(&rec)["matches"], true, "{rec}");

    if let Ok(path) = std::env::var("BRIDGE_API_SAMPLE_OUT") {
        let lines: Vec<String> = api.log.iter().map(Value::to_string).collect();
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_api_paths_and_foreign_origins_are_refused() {
    let (url, _b) = serve().await;
    for path in ["/api", "/api/v2", "/api/v1/extra"] {
        let e = connect(&format!("{url}{path}"), None).await.unwrap_err();
        assert!(e.to_string().contains("404"), "{path}: {e}");
    }
    let e = connect(&format!("{url}{API_PATH}"), Some("https://evil.example"))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("403"), "{e}");

    // No Origin header (a local tool): still the local principal on loopback.
    let mut ws = connect(&format!("{url}{API_PATH}"), None).await.unwrap();
    let req = json!({"v":1,"id":"a","op":"sessions.list","project":"local"});
    ws.send(Message::Text(req.to_string().into()))
        .await
        .unwrap();
    let m = ws.next().await.unwrap().unwrap();
    let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    // Binary frames are not requests.
    ws.send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    let m = ws.next().await.unwrap().unwrap();
    let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
    assert_eq!(v["error"]["code"], "request.malformed");
    // Keys are not offered by this bridge (A-5).
    let req = json!({"v":1,"id":"b","op":"credentials.create","project":"local","body":{"scopes":["system:read"]}});
    ws.send(Message::Text(req.to_string().into()))
        .await
        .unwrap();
    let m = ws.next().await.unwrap().unwrap();
    let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
    assert_eq!(v["error"]["code"], "credentials.unavailable");
}

#[test]
fn the_config_text_is_stable_and_names_no_path() {
    let mut cfg = BridgeConfig::default();
    let a = config_text(&cfg);
    assert_eq!(a, config_text(&cfg), "same settings, same text");
    assert!(a.starts_with("engine {\"config_version\":"));
    assert!(a.contains("\nbridge origins=[\"http://localhost:5173\""));
    assert!(a.contains("log_finals=off"));
    assert!(a.contains("\napi GatewayConfig { local: Some("));
    assert!(a.contains("credentials: None"), "no API keys without A-5");
    cfg.log_finals = Some("/private/finals.jsonl".into());
    cfg.allowed_origins.push("http://example.test:5173".into());
    let b = config_text(&cfg);
    assert!(
        b.contains("log_finals=set") && !b.contains("/private"),
        "the path is never part of it"
    );
    assert_ne!(a, b, "a changed setting changes the text");
}
