//! The bridge serving the Engine Lab page itself (`--site`), as it does on a
//! hosting service: page and engine at one address.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use talktual_bridge::{Bridge, BridgeConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};

/// A small built page in a directory of its own.
fn page(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("talktual-site-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html>Lab").unwrap();
    std::fs::write(dir.join("assets/index-1.js"), "let lab = 1").unwrap();
    std::fs::write(std::env::temp_dir().join("talktual-secret.txt"), "secret").unwrap();
    dir
}

async fn serve(cfg: BridgeConfig) -> String {
    let factory = ScriptedFactory::new(vec![UtteranceScript::progressive("HELLO", 100)]);
    let bridge: Arc<Bridge> = Bridge::start(factory, cfg).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap().to_string();
    tokio::spawn(bridge.serve(listener));
    at
}

fn with_site(name: &str) -> BridgeConfig {
    BridgeConfig {
        site: Some(page(name)),
        ..BridgeConfig::default()
    }
}

/// Status line and headers in lower case, and the body.
async fn http(at: &str, request_line: &str) -> (String, String) {
    let mut tcp = TcpStream::connect(at).await.unwrap();
    let request = format!("{request_line} HTTP/1.1\r\nHost: lab.example\r\n\r\n");
    // In two parts, as a slow network may deliver it.
    let (a, b) = request.as_bytes().split_at(7);
    tcp.write_all(a).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    tcp.write_all(b).await.unwrap();
    let mut got = String::new();
    tokio::time::timeout(Duration::from_secs(5), tcp.read_to_string(&mut got))
        .await
        .expect("the connection is closed after the answer")
        .unwrap();
    let (head, body) = got.split_once("\r\n\r\n").expect("an HTTP answer");
    (head.to_ascii_lowercase(), body.to_owned())
}

#[tokio::test]
async fn the_page_is_served_at_the_engines_address() {
    let at = serve(with_site("page")).await;
    let (head, body) = http(&at, "GET /index.html").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(head.contains("content-type: text/html"), "{head}");
    assert_eq!(body, "<!doctype html>Lab");
    let (head, body) = http(&at, "GET /assets/index-1.js?v=2").await;
    assert!(head.contains("content-type: text/javascript"), "{head}");
    assert_eq!(body, "let lab = 1");
    let (head, body) = http(&at, "HEAD /index.html").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(head.contains("content-length: 18"), "{head}");
    assert_eq!(body, "");
}

/// The short address is enough: on a phone nobody wants to type `/#/engine`.
#[tokio::test]
async fn the_bare_address_opens_the_engine_test() {
    let at = serve(with_site("bare")).await;
    for request in ["GET /", "HEAD /"] {
        let (head, body) = http(&at, request).await;
        assert!(head.starts_with("http/1.1 302"), "{head}");
        assert!(head.contains("location: /index.html#/engine"), "{head}");
        assert_eq!(body, "");
    }
}

/// A small server needs longer to finish what it heard.
#[test]
fn a_hosted_engine_gets_more_time_to_finish() {
    let cfg = BridgeConfig::default().hosted("dist".into());
    assert_eq!(cfg.site, Some(PathBuf::from("dist")));
    assert_eq!(cfg.stop_timeout, Duration::from_secs(60));
}

#[tokio::test]
async fn nothing_but_the_page_is_served() {
    let at = serve(with_site("only")).await;
    for path in [
        "/missing.js",
        "/../talktual-secret.txt",
        "/assets/../../talktual-secret.txt",
        "/%2e%2e/talktual-secret.txt",
        "//etc/passwd",
        "/assets",
    ] {
        let (head, body) = http(&at, &format!("GET {path}")).await;
        assert!(head.starts_with("http/1.1 404"), "{path}: {head}");
        assert!(!body.contains("secret"), "{path}");
    }
    let (head, _) = http(&at, "POST /").await;
    assert!(head.starts_with("http/1.1 405"), "{head}");
}

#[tokio::test]
async fn only_the_page_itself_may_use_a_hosted_engine() {
    let at = serve(with_site("origin")).await;
    let connect = async |origin: Option<&str>| {
        let mut request = format!("ws://{at}").into_client_request().unwrap();
        request
            .headers_mut()
            .insert("host", "lab.example".parse().unwrap());
        if let Some(o) = origin {
            request.headers_mut().insert("origin", o.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request).await
    };
    let (mut ws, _) = connect(Some("https://lab.example")).await.unwrap();
    ws.send(Message::Text(json!({"type":"info"}).to_string().into()))
        .await
        .unwrap();
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!("no answer")
    };
    let info: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(info["type"], "info");
    for refused in [
        Some("https://other.example"),
        Some("https://lab.example.evil"),
        Some("null"),
        None,
    ] {
        match connect(refused).await {
            Err(Error::Http(r)) => assert_eq!(r.status(), 403, "{refused:?}"),
            other => panic!("{refused:?}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_folder_without_a_page_is_refused() {
    let dir = page("empty");
    std::fs::remove_file(dir.join("index.html")).unwrap();
    let cfg = BridgeConfig {
        site: Some(dir),
        ..BridgeConfig::default()
    };
    let e = Bridge::start(ScriptedFactory::new(Vec::new()), cfg)
        .await
        .err()
        .unwrap();
    assert_eq!(e.code(), "bridge.site_unreadable");
}

/// Proxies in front of a hosted service close connections that say nothing.
#[tokio::test]
async fn an_idle_connection_is_kept_alive() {
    let at = serve(BridgeConfig {
        keep_alive: Duration::from_millis(50),
        ..BridgeConfig::default()
    })
    .await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{at}"))
        .await
        .unwrap();
    for _ in 0..2 {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
        assert!(matches!(m, Ok(Some(Ok(Message::Ping(_))))), "{m:?}");
    }
}
