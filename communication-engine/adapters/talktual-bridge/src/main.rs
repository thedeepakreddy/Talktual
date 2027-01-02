//! `talktual-bridge` — run the Talktual ↔ CE bridge with the sherpa-onnx
//! model.
//!
//! ```text
//! CE_SHERPA_MODEL_DIR=… talktual-bridge [--listen 127.0.0.1:8091] [--allow-origin http://localhost:5173]…
//!     [--services http://127.0.0.1:8080] [--rate-limit-per-minute N] [--trust-proxy] [--max-connections-per-client N]
//!     [--own-models DIR] [--own-preload hu,en] [--espeak PATH]
//! talktual-bridge [--allow-origin …]… --print-config   # the effective settings, then exit
//! talktual-bridge --own-models DIR --prepare-own-models  # once after fetching the models
//! ```
//!
//! `--own-models` (default: env `CE_OWN_MODELS_DIR`) runs Talktual's own
//! translation and voice from that directory's `own-models.json`;
//! `--own-preload` (default: env `CE_OWN_PRELOAD`) loads the voices of
//! those languages and their directions to and from English at start-up,
//! so the first request does not wait for a model.
//! `--prepare-own-models` writes the files sherpa-onnx needs beside each
//! voice of the catalogue (once, after `scripts/fetch-own-models.sh`), then
//! exits.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::process::ExitCode;

use ce_asr_sherpa::{SherpaConfig, SherpaFactory, model_dir_from_env};
use ce_own_models::{Catalog, piper};
use ce_speech::AsrFactory;
use talktual_bridge::own::Own;
use talktual_bridge::{Bridge, BridgeConfig, config_text};

#[tokio::main]
async fn main() -> ExitCode {
    let mut listen = "127.0.0.1:8091".to_owned();
    let mut cfg = BridgeConfig::default();
    let mut extra_origins = Vec::new();
    let mut print_config = false;
    let mut prepare = false;
    cfg.own_models = std::env::var_os("CE_OWN_MODELS_DIR")
        .filter(|v| !v.is_empty())
        .map(Into::into);
    let mut preload: Vec<String> = std::env::var("CE_OWN_PRELOAD")
        .unwrap_or_default()
        .split(',')
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--listen" => listen = args.next().unwrap_or(listen),
            "--allow-origin" => extra_origins.extend(args.next()),
            "--log-finals" => cfg.log_finals = args.next().map(Into::into),
            "--print-config" => print_config = true,
            "--prepare-own-models" => prepare = true,
            "--services" => cfg.services = args.next(),
            "--own-models" => cfg.own_models = args.next().map(Into::into),
            "--espeak" => cfg.espeak = args.next().map_or(cfg.espeak, Into::into),
            "--own-preload" => {
                preload = args
                    .next()
                    .unwrap_or_default()
                    .split(',')
                    .map(|l| l.trim().to_owned())
                    .filter(|l| !l.is_empty())
                    .collect();
            }
            "--rate-limit-per-minute" => match args.next().map(|v| v.parse::<u32>()) {
                Some(Ok(n)) => cfg.requests_per_minute = n,
                _ => {
                    eprintln!("--rate-limit-per-minute needs a number");
                    return ExitCode::FAILURE;
                }
            },
            "--trust-proxy" => cfg.trust_proxy = true,
            "--max-connections-per-client" => match args.next().map(|v| v.parse::<u32>()) {
                Some(Ok(n)) => cfg.max_connections_per_client = n,
                _ => {
                    eprintln!("--max-connections-per-client needs a number");
                    return ExitCode::FAILURE;
                }
            },
            "-h" | "--help" => {
                println!(
                    "usage: talktual-bridge [--listen ADDR] [--allow-origin ORIGIN]... [--services http://HOST:PORT] [--rate-limit-per-minute N] [--trust-proxy] [--max-connections-per-client N] [--log-finals FILE.jsonl] [--own-models DIR] [--own-preload LANGS] [--espeak PATH] [--print-config] [--prepare-own-models]\nenv: CE_SHERPA_MODEL_DIR, CE_OWN_MODELS_DIR, CE_OWN_PRELOAD"
                );
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown argument: {other}");
                return ExitCode::FAILURE;
            }
        }
    }
    cfg.allowed_origins.extend(extra_origins);
    if print_config {
        print!("{}", config_text(&cfg));
        return ExitCode::SUCCESS;
    }
    if prepare {
        let Some(dir) = &cfg.own_models else {
            eprintln!("--prepare-own-models needs --own-models DIR (or CE_OWN_MODELS_DIR)");
            return ExitCode::FAILURE;
        };
        return match Catalog::open(dir).and_then(|c| piper::prepare_all(&c)) {
            Ok(ids) => {
                println!("prepared for sherpa-onnx: {}", ids.join(", "));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("cannot prepare the own voices ({}): {e}", dir.display());
                ExitCode::FAILURE
            }
        };
    }
    let Some(dir) = model_dir_from_env() else {
        eprintln!("set CE_SHERPA_MODEL_DIR (see adapters/ce-asr-sherpa/scripts/fetch-model.sh)");
        return ExitCode::FAILURE;
    };
    let factory = SherpaFactory::new(SherpaConfig::zipformer_en_2023_06_26_int8(dir));
    // Keep one adapter loaded for the life of the process: every
    // recognition then reuses the model instead of loading it per push.
    let mut warm = match factory.create() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("model not usable: {e}");
            return ExitCode::FAILURE;
        }
    };
    let t0 = std::time::Instant::now();
    if let Err(e) = warm.load() {
        eprintln!("model load failed: {e}");
        return ExitCode::FAILURE;
    }
    println!("model loaded in {} ms", t0.elapsed().as_millis());
    let own = match &cfg.own_models {
        Some(dir) => match Own::load(dir, &cfg.espeak) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("own models not usable ({}): {e}", dir.display());
                return ExitCode::FAILURE;
            }
        },
        None => Own::default(),
    };
    if cfg.own_models.is_some() {
        println!("{}", own.describe());
    }
    for lang in &preload {
        let t0 = std::time::Instant::now();
        if let Some(s) = &own.synthesizer
            && let Err(e) = s.preload(lang)
        {
            eprintln!("voice for {lang} not preloaded: {e}");
        }
        if let Some(t) = &own.translator {
            for (from, to) in [(lang.as_str(), "en"), ("en", lang.as_str())] {
                // A direction that is not installed is simply not preloaded.
                if from != to {
                    let _ = t.preload(from, to);
                }
            }
        }
        println!("preloaded {lang} in {} ms", t0.elapsed().as_millis());
    }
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
    println!(
        "talktual-bridge listening on ws://{listen} (origins: {:?})",
        cfg.allowed_origins
    );
    match &cfg.services {
        Some(s) => println!("Talktual services (translation, voice) at {s}"),
        None if cfg.own_models.is_some() => println!("no --services: own models only"),
        None => println!(
            "no --services and no own models: translation and voice are the test adapters only"
        ),
    }
    if let Some(p) = &cfg.log_finals {
        println!(
            "NOTE: transcripts are being written to {} (--log-finals)",
            p.display()
        );
    }
    tokio::select! {
        () = bridge.clone().serve(listener) => {}
        _ = tokio::signal::ctrl_c() => println!("shutting down"),
    }
    drop(warm);
    let _ = bridge.shutdown().await;
    ExitCode::SUCCESS
}
