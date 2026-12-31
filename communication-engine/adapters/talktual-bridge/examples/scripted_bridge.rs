//! Run the bridge with CE's **scripted** recognizer, for end-to-end testing
//! without the speech model: every recognition "hears" the same scripted
//! sentence, "hello world again", whatever the microphone picks up. It is
//! test output, not recognition. Everything else (the engine, the Engine
//! Lab protocol, the `/api/v1` gateway) is the real bridge.
//!
//! ```text
//! cargo run --example scripted_bridge [-- --listen 127.0.0.1:8091] [--allow-origin ORIGIN]... [--print-config]
//! ```

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::process::ExitCode;

use ce_core::speech::{LanguageSupport, LanguageTag};
use ce_speech::fake::{ScriptedFactory, UtteranceScript};
use talktual_bridge::{API_PATH, Bridge, BridgeConfig, config_text};

#[tokio::main]
async fn main() -> ExitCode {
    let mut listen = "127.0.0.1:8091".to_owned();
    let mut extra_origins = Vec::new();
    let mut print_config = false;
    let mut cfg = BridgeConfig::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--listen" => listen = args.next().unwrap_or(listen),
            "--allow-origin" => extra_origins.extend(args.next()),
            "--print-config" => print_config = true,
            "--services" => cfg.services = args.next(),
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
                    "unknown argument: {other} (usage: scripted_bridge [--listen ADDR] [--allow-origin ORIGIN]... [--services URL] [--rate-limit-per-minute N] [--trust-proxy] [--max-connections-per-client N] [--print-config])"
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
    let bridge = match Bridge::start(factory, cfg.clone()).await {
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
