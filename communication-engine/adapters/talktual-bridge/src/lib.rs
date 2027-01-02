//! Talktual ↔ Communication Engine bridge (ADR-0024).
//!
//! A local WebSocket server that hosts one CE [`Engine`] and lets
//! Talktual's browser client use CE recognition end to end:
//!
//! browser microphone → AudioWorklet → 16-bit PCM over WebSocket →
//! [`push_backend::PushBackend`] (a CE audio backend fed by the network) →
//! CE capture stream (consent gate, negotiation, taps) → Phase 3 analysis
//! (activity segmentation) → Phase 4 recognition (sherpa-onnx) → speech
//! events → JSON over the same WebSocket → Talktual's `AsrCallbacks`.
//!
//! Every WebSocket is one CE session with one capture stream. Nothing is
//! stored, unless the client opts in to Phase 11 memory for its session:
//! then CE keeps that session's events in process memory, for that client
//! only, until the session closes (ADR-0037). Transcript text crosses the
//! socket only to the client that sent the audio. By default the server binds to 127.0.0.1 and accepts browser
//! connections only from the configured origins.
//!
//! The same port also serves CE's versioned public API (Phase 14,
//! ADR-0040) at [`API_PATH`] through a [`ce_api::Gateway`]. A loopback
//! connection that passed the origin check acts as the local principal in
//! project `local` (D-18); any other connection must authenticate with a
//! key, and keys are unavailable until a hashing library is approved (A-5).
//! Every recognition session of the Engine Lab is adopted into `local`,
//! read-only to the API, so the Lab can follow it as a stream.

#![forbid(unsafe_code)]

mod catalog;
pub mod own;
pub mod phases6_9;
pub mod protocol;
pub mod push_backend;
pub mod services;
pub mod speaker;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ce_api::{Gateway, GatewayConfig, LocalPrincipal, Outbound, ProjectId, QuotaConfig, Scope};
use ce_core::ErrorCategory;
use ce_core::conversation::{AssertionSource, SpeakerAssertion};
use ce_core::memory::MemoryPolicy;
use ce_core::modality::ModalityPolicy;
use ce_core::privacy::RetentionPolicy;
use ce_core::route::{RouteDomain, RouteEvent, RoutePolicy};
use ce_core::semantic::SemanticEvent;
use ce_core::speech::{
    LanguageDecision, LanguageTag, RecognitionConfig, RevisionStatus, SegmentationMode, SpeechEvent,
};
use ce_core::time::{Clock, MonotonicTime, SystemClock};
use ce_core::translation::UncertaintyFlag;
use ce_speech::AsrFactory;
use communication_engine::contracts::intel::{ActivityState, AnalysisConfig, AnalysisEvent};
use communication_engine::prelude::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

use protocol::{ClientMsg, Input, PROTOCOL, Segmentation, ServerMsg, decode_pcm};
use push_backend::PushBackend;
use services::{CLOCK_MS, CLOCK_RATE, Heard, HostText, Inbox, Services};

/// The engine settings the bridge runs with.
pub fn engine_config() -> communication_engine::contracts::config::EngineConfig {
    let mut config = communication_engine::contracts::config::EngineConfig::default();
    // Text sessions (the browser recognizes) use the engine's recognition
    // stage too, with the host-text recognizer and no model; the bridge
    // limits the sessions its own recognizer runs (audio input) to
    // MAX_AUDIO_RECOGNITIONS itself.
    config.speech.max_concurrent_recognitions = 64;
    // People at once (the engine defaults are for one person's device):
    // each browser holds a text session with a translation stream per
    // language pair and a speech session with a playback stream and a
    // speech output, idle most of the time. The defaults (4 translation
    // streams, 8 playback streams and outputs, 64 sessions) refused the
    // fifth person translating (L2 load measurement). The work itself
    // stays bounded: the own translator does one sentence at a time per
    // direction, each voice one sentence at a time, every request has a
    // deadline, and the connection caps stay.
    config.runtime.max_sessions = 256;
    config.translation.max_concurrent = 64;
    config.audio.max_streams = 64;
    config.delivery.max_outputs = 64;
    // Network audio arrives in bursts (jitter, throttled tabs): give the
    // capture ring CE's maximum (5 s) instead of the 250 ms device default.
    config.audio.capture_ring_ms = 5_000;
    config
}

/// Sessions at once whose audio the engine's recognizer hears (audio
/// input): each keeps a recognizer busy, unlike text sessions.
pub const MAX_AUDIO_RECOGNITIONS: usize = 8;

/// A place among the [`MAX_AUDIO_RECOGNITIONS`], given back when dropped
/// (however the session ends).
struct AudioRecognitionSlot(Arc<std::sync::atomic::AtomicUsize>);

impl AudioRecognitionSlot {
    fn take(counter: &Arc<std::sync::atomic::AtomicUsize>) -> Option<Self> {
        use std::sync::atomic::Ordering;
        counter
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_AUDIO_RECOGNITIONS).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(counter.clone()))
    }
}

impl Drop for AudioRecognitionSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// The bridge's effective settings as canonical text (`--print-config`):
/// the engine, bridge and API settings, in a fixed order, with the
/// finals-log path reduced to whether it is set. A release candidate's
/// configuration fingerprint is the SHA-256 of this text (Phase 15,
/// `scripts/candidate-identity.sh`).
pub fn config_text(cfg: &BridgeConfig) -> String {
    let engine = serde_json::to_string(&engine_config()).unwrap_or_default();
    format!(
        "engine {engine}\nbridge origins={:?} stop_timeout_ms={} recognition={:?} log_finals={}\nservices {:?} own_models {:?} espeak {:?} rate_limit_per_minute={} trust_proxy={} max_connections_per_client={}\napi {:?}\n",
        cfg.allowed_origins,
        cfg.stop_timeout.as_millis(),
        cfg.recognition,
        if cfg.log_finals.is_some() {
            "set"
        } else {
            "off"
        },
        cfg.services,
        cfg.own_models,
        cfg.espeak,
        cfg.requests_per_minute,
        cfg.trust_proxy,
        cfg.max_connections_per_client,
        api_config(),
    )
}

/// Bridge settings.
#[derive(Clone, Debug)]
pub struct BridgeConfig {
    /// Browser origins allowed to connect (`Origin` header). Clients that
    /// send no `Origin` (non-browser tools, tests) are allowed.
    pub allowed_origins: Vec<String>,
    /// Longest a graceful stop may take before the session is closed.
    pub stop_timeout: Duration,
    /// Base recognition configuration (segmentation is set per session).
    pub recognition: RecognitionConfig,
    /// Opt-in: append every final (text + wall-clock latencies) to this
    /// JSONL file, for scoring a human test. **Off by default**: it stores
    /// transcript text on disk.
    pub log_finals: Option<std::path::PathBuf>,
    /// The Talktual server (`http://127.0.0.1:8080`): its translation and
    /// speech become the `talktual.services` adapters. Off by default.
    pub services: Option<String>,
    /// Directory of Talktual's own models (its `own-models.json`): they
    /// become the `talktual.own` translator and voice, and what
    /// `talktual.default` names (see [`own`]). Off by default.
    pub own_models: Option<std::path::PathBuf>,
    /// The espeak-ng program the own voice runs for phonemes (a separate
    /// process, never linked).
    pub espeak: std::path::PathBuf,
    /// Per client address: `text` finals and `speech-say` requests allowed
    /// per minute (0: no limit). Mirrors the server's
    /// `RATE_LIMIT_PER_MINUTE`, which the bridge's own requests (from
    /// loopback) are not counted against.
    pub requests_per_minute: u32,
    /// Take the client address from the last `X-Forwarded-For` entry (one
    /// trusted proxy in front, e.g. Render).
    pub trust_proxy: bool,
    /// Open connections allowed per client address (0: no limit). A public
    /// deployment sets it so one client cannot hold every engine session.
    /// Over the limit the handshake is refused with 429.
    pub max_connections_per_client: u32,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            allowed_origins: ["5173", "4173", "8080"]
                .iter()
                .flat_map(|p| {
                    [
                        format!("http://localhost:{p}"),
                        format!("http://127.0.0.1:{p}"),
                    ]
                })
                .collect(),
            stop_timeout: Duration::from_secs(10),
            recognition: RecognitionConfig::default(),
            log_finals: None,
            services: None,
            own_models: None,
            espeak: "espeak-ng".into(),
            requests_per_minute: 0,
            trust_proxy: false,
            max_connections_per_client: 0,
        }
    }
}

/// Path of the versioned public API (Phase 14). Other paths under `/api`
/// are refused with 404; every other path is the Engine Lab protocol.
pub const API_PATH: &str = "/api/v1";

/// The project local connections act in, and Lab sessions are adopted into.
pub const API_LOCAL_PROJECT: &str = "local";

/// The bridge's gateway settings. **Local-development values**, chosen for
/// one person testing on one machine; they are not a recommendation for any
/// deployment. No quota is configured (A-6) and no key digest is installed
/// (A-5).
pub fn api_config() -> GatewayConfig {
    GatewayConfig {
        local: Some(LocalPrincipal {
            project: ProjectId::new(API_LOCAL_PROJECT).unwrap_or_else(|_| unreachable!()),
            scopes: Scope::all(),
        }),
        credentials: None,
        max_frame_bytes: 64 * 1024,
        max_list: 100,
        stream_capacity: 256,
        max_streams: 64,
        max_sessions: 256,
        max_credentials_per_project: 16,
        idempotency_capacity: 1_024,
        usage_recent: 512,
        usage_dedupe: 8_192,
        audit_recent: 512,
        quotas: QuotaConfig::default(),
    }
}

/// A running bridge.
pub struct Bridge {
    engine: Engine,
    backend: PushBackend,
    open_lock: tokio::sync::Mutex<()>,
    cfg: BridgeConfig,
    adapter: String,
    model: Option<String>,
    language_ok: Box<dyn Fn(&str) -> bool + Send + Sync>,
    log: Option<std::sync::Mutex<std::fs::File>>,
    gateway: Arc<Gateway>,
    host_text: HostText,
    services: bool,
    routes: own::Routes,
    budget: Mutex<std::collections::HashMap<std::net::IpAddr, (std::time::Instant, u32)>>,
    open: Arc<Mutex<std::collections::HashMap<std::net::IpAddr, u32>>>,
    /// Audio-input sessions running (at most [`MAX_AUDIO_RECOGNITIONS`]).
    audio_recognitions: Arc<std::sync::atomic::AtomicUsize>,
}

/// One admitted connection of a client; released when dropped.
struct Slot {
    open: Arc<Mutex<std::collections::HashMap<std::net::IpAddr, u32>>>,
    ip: std::net::IpAddr,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = open.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                open.remove(&self.ip);
            }
        }
    }
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("adapter", &self.adapter)
            .finish_non_exhaustive()
    }
}

impl Bridge {
    /// Build and start an engine with `factory` as the recognizer and the
    /// own models of `cfg.own_models`, if set. Must be called inside a
    /// Tokio runtime.
    pub async fn start(
        factory: impl AsrFactory + 'static,
        cfg: BridgeConfig,
    ) -> Result<Arc<Self>, CeError> {
        let own = match &cfg.own_models {
            Some(dir) => own::Own::load(dir, &cfg.espeak)?,
            None => own::Own::default(),
        };
        Self::start_with(factory, cfg, own).await
    }

    /// Like [`start`](Self::start), with the own adapters given (tests
    /// give stubs).
    pub async fn start_with(
        factory: impl AsrFactory + 'static,
        cfg: BridgeConfig,
        own: own::Own,
    ) -> Result<Arc<Self>, CeError> {
        let caps = factory.capabilities();
        let languages = match &caps.languages {
            ce_core::speech::LanguageSupport::Fixed(v) => {
                Some(v.iter().map(|t| t.primary().to_owned()).collect::<Vec<_>>())
            }
            ce_core::speech::LanguageSupport::Unknown => None,
        };
        let backend = PushBackend::new();
        let host_text = HostText::default();
        let services = cfg.services.as_deref().map(Services::new).transpose()?;
        let builder = Engine::builder()
            .config(engine_config())
            .audio_backend(Arc::new(backend.clone()))
            .asr_adapter(factory)
            .asr_adapter(host_text.clone());
        let mut builder = phases6_9::register(builder)?;
        let routes = own::Routes::new(&own, services.is_some());
        // After the test adapters: nothing uses these unless it names them
        // (or `talktual.default`).
        if let Some(t) = own.translator {
            builder = builder.translation_adapter(t);
        }
        if let Some(s) = own.synthesizer {
            builder = builder.synthesis_adapter(s);
        }
        if let Some(s) = &services {
            // After the test adapters: nothing uses these unless it names them.
            builder = builder
                .translation_adapter(s.translator())
                .synthesis_adapter(s.synthesizer());
        }
        let engine = builder.build()?;
        engine.start().await?;
        let gateway = Arc::new(
            Gateway::new(api_config(), Arc::new(SystemClock::new())).map_err(|_| {
                CeError::new(
                    ErrorCategory::InvalidConfig,
                    "bridge.api_config",
                    "the API gateway settings are invalid",
                )
            })?,
        );
        let events = engine.subscribe()?;
        {
            let gateway = gateway.clone();
            tokio::spawn(async move { gateway.pump(events).await });
        }
        let log = match &cfg.log_finals {
            Some(p) => Some(std::sync::Mutex::new(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p)
                    .map_err(|e| {
                        CeError::new(
                            ErrorCategory::InvalidInput,
                            "bridge.log_unwritable",
                            "cannot open the transcript log",
                        )
                        .with_source(e)
                    })?,
            )),
            None => None,
        };
        Ok(Arc::new(Self {
            log,
            gateway,
            host_text,
            services: services.is_some(),
            routes,
            budget: Mutex::new(std::collections::HashMap::new()),
            open: Arc::new(Mutex::new(std::collections::HashMap::new())),
            audio_recognitions: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            engine,
            backend,
            open_lock: tokio::sync::Mutex::new(()),
            cfg,
            adapter: caps.adapter.clone(),
            model: caps.model.as_ref().map(|m| m.id.clone()),
            language_ok: Box::new(move |tag: &str| {
                let primary = tag.split('-').next().unwrap_or(tag).to_ascii_lowercase();
                languages.as_ref().is_none_or(|v| v.contains(&primary))
            }),
        }))
    }

    /// Accept connections until the listener fails.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) {
        while let Ok((tcp, peer)) = listener.accept().await {
            let me = self.clone();
            tokio::spawn(async move { me.connection(tcp, peer).await });
        }
    }

    /// Shut the engine down.
    pub async fn shutdown(self: Arc<Self>) -> Result<(), CeError> {
        match Arc::try_unwrap(self) {
            Ok(b) => b.engine.shutdown().await.map(|_| ()),
            Err(_) => Ok(()), // connections still hold it; dropping triggers shutdown
        }
    }

    async fn connection(self: Arc<Self>, tcp: TcpStream, peer: SocketAddr) {
        let allowed = self.cfg.allowed_origins.clone();
        let api = Arc::new(Mutex::new(false));
        let api_cb = api.clone();
        let forwarded = Arc::new(Mutex::new(None::<std::net::IpAddr>));
        let forwarded_cb = forwarded.clone();
        let cap = self.cfg.max_connections_per_client;
        let trust_proxy = self.cfg.trust_proxy;
        let open = self.open.clone();
        let admitted = Arc::new(Mutex::new(None::<std::net::IpAddr>));
        let admitted_cb = admitted.clone();
        // The callback's signature (and its large error type) is fixed by
        // tungstenite's handshake API.
        #[allow(clippy::result_large_err)]
        let check = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            if let Some(o) = req.headers().get("origin").and_then(|o| o.to_str().ok())
                && !allowed.iter().any(|a| a == o)
            {
                let mut r = ErrorResponse::new(Some("origin not allowed".into()));
                *r.status_mut() = StatusCode::FORBIDDEN;
                return Err(r);
            }
            // The proxy in front (if trusted) appends the client address.
            let xff: Option<std::net::IpAddr> = req
                .headers()
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .and_then(|v| v.trim().parse().ok());
            *forwarded_cb.lock().unwrap_or_else(|p| p.into_inner()) = xff;
            if cap > 0 {
                let ip = match xff {
                    Some(ip) if trust_proxy => ip,
                    _ => peer.ip(),
                };
                let mut open = open.lock().unwrap_or_else(|p| p.into_inner());
                let n = open.entry(ip).or_insert(0);
                if *n >= cap {
                    if *n == 0 {
                        open.remove(&ip);
                    }
                    let mut r = ErrorResponse::new(Some("too many connections".into()));
                    *r.status_mut() = StatusCode::TOO_MANY_REQUESTS;
                    return Err(r);
                }
                *n += 1;
                *admitted_cb.lock().unwrap_or_else(|p| p.into_inner()) = Some(ip);
            }
            let path = req.uri().path();
            if path == API_PATH {
                *api_cb.lock().unwrap_or_else(|p| p.into_inner()) = true;
            } else if path == "/api" || path.starts_with("/api/") {
                let mut r = ErrorResponse::new(Some("no such API version".into()));
                *r.status_mut() = StatusCode::NOT_FOUND;
                return Err(r);
            }
            Ok(resp)
        };
        let accepted = tokio_tungstenite::accept_hdr_async(tcp, check).await;
        // Held for the connection's life (also released if the handshake failed).
        let _slot = admitted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .map(|ip| Slot {
                open: self.open.clone(),
                ip,
            });
        let Ok(ws) = accepted else {
            return;
        };
        if *api.lock().unwrap_or_else(|p| p.into_inner()) {
            // The origin check passed (allowed or absent); only loopback
            // peers may act as the local principal.
            return self.api_connection(ws, peer.ip().is_loopback()).await;
        }
        let (mut tx, mut rx) = ws.split();
        let mut session = Session::default();
        let client = match *forwarded.lock().unwrap_or_else(|p| p.into_inner()) {
            Some(ip) if self.cfg.trust_proxy => ip,
            _ => peer.ip(),
        };
        let mut speech = phases6_9::SpeechPort::default();
        let mut events = match self.engine.subscribe() {
            Ok(s) => s,
            Err(_) => return,
        };
        let mut deadline: Option<tokio::time::Instant> = None;
        let mut status_tick = tokio::time::interval(Duration::from_secs(1));
        status_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let out: Vec<ServerMsg> = tokio::select! {
                msg = rx.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        match serde_json::from_str::<ClientMsg>(&t) {
                            // Checked before the flags of the running session change.
                            Ok(ClientMsg::Start { .. }) if session.stream.is_some() => vec![error(
                                "bridge.already_started",
                                "this connection is already recognizing",
                                false,
                            )],
                            Ok(ClientMsg::Start { lang, sample_rate, segmentation, diagnostics, analysis, semantics, conversation, speaker, translation, pipeline, memory, routes, modalities, input, cloud }) => {
                                // `talktual.default` becomes this bridge's translator.
                                let translation = translation.map(|t| self.routes.translation(t)).transpose();
                                match (speaker.as_deref().map(SpeakerLabel::parse).transpose(), translation) {
                                    (Err(e), _) | (_, Err(e)) => vec![error(e.code(), &e.to_string(), true)],
                                    (Ok(_), _) if speaker.is_some() && !conversation => vec![error(
                                        "bridge.bad_message",
                                        "a speaker needs the conversation",
                                        true,
                                    )],
                                    (Ok(label), Ok(translation)) => {
                                        session.diagnostics = diagnostics;
                                        session.analysis = analysis;
                                        session.semantics = semantics;
                                        session.conversation = conversation;
                                        session.initial_speaker = label;
                                        session.stages.translation = translation;
                                        session.stages.pipeline = pipeline;
                                        session.memory = memory.is_some();
                                        session.memory_policy = memory;
                                        session.routes = routes;
                                        session.modality = modalities.is_some();
                                        session.modality_policy = modalities;
                                        session.input = input;
                                        session.cloud = cloud;
                                        self.begin(&mut session, &lang, sample_rate, segmentation).await
                                    }
                                }
                            }
                            Ok(ClientMsg::Text { text, last }) => self.heard(&session, client, text, last),
                            Ok(ClientMsg::Info) => vec![ServerMsg::Info {
                                protocol: PROTOCOL,
                                recognizers: to_json(&self.engine.recognizers().await.unwrap_or_default()),
                                health: self.health_json().await,
                            }],
                            Ok(ClientMsg::Health) => vec![ServerMsg::Health { health: self.health_json().await }],
                            Ok(ClientMsg::Reset) => match session.stream {
                                Some(id) => match self.engine.reset_recognition(id).await {
                                    Ok(_) => Vec::new(),
                                    Err(e) => vec![error(e.code(), &e.to_string(), false)],
                                },
                                None => vec![error("bridge.not_started", "nothing to reset", false)],
                            },
                            Ok(ClientMsg::ResetContext) => match session.stream {
                                Some(id) if session.semantics => match self.engine.reset_semantic_context(id).await {
                                    Ok(_) => Vec::new(),
                                    Err(e) => vec![error(e.code(), &e.to_string(), false)],
                                },
                                _ => vec![error("bridge.no_semantics", "semantics are not running", false)],
                            },
                            Ok(ClientMsg::Confirm { observation }) => match session.stream {
                                Some(id) if session.semantics && !observation.is_empty() && observation.len() <= 128 => {
                                    match self.engine.confirm_observation(id, ce_core::semantic::ObservationId(observation)).await {
                                        Ok(_) => Vec::new(),
                                        Err(e) => vec![error(e.code(), &e.to_string(), false)],
                                    }
                                }
                                _ => vec![error("bridge.no_semantics", "semantics are not running", false)],
                            },
                            Ok(ClientMsg::Speaker { label, unknown }) => self.speaker(&session, label, unknown).await,
                            Ok(m @ (ClientMsg::ConversationCorrect { .. } | ClientMsg::ConversationReset)) => {
                                self.conversation(&session, m).await
                            }
                            Ok(ClientMsg::Catalog) => self.catalog().await,
                            Ok(m @ (ClientMsg::TranslationReset
                            | ClientMsg::TranslationStop
                            | ClientMsg::PipelineReset
                            | ClientMsg::PipelineRestart
                            | ClientMsg::PipelineStop)) => {
                                if m == ClientMsg::PipelineStop && session.pipeline().is_some() {
                                    deadline = Some(tokio::time::Instant::now() + self.cfg.stop_timeout);
                                }
                                self.phases6_9(&mut session, m).await
                            }
                            Ok(m @ (ClientMsg::SpeechOpen { .. }
                            | ClientMsg::SpeechSay(_)
                            | ClientMsg::SpeechControl { .. }
                            | ClientMsg::SpeechStatus
                            | ClientMsg::SpeechClose)) => {
                                if matches!(m, ClientMsg::SpeechSay(_)) && !self.allow(client) {
                                    vec![error("bridge.rate_limited", "too many requests; try again in a minute", false)]
                                } else {
                                    self.speech(&mut speech, m).await
                                }
                            }
                            Ok(m @ (ClientMsg::MemoryStatus
                            | ClientMsg::MemoryStop
                            | ClientMsg::Timeline { .. }
                            | ClientMsg::RewindOpen { .. }
                            | ClientMsg::RewindStep { .. }
                            | ClientMsg::RewindSeek { .. }
                            | ClientMsg::RewindClose { .. }
                            | ClientMsg::MemoryErase
                            | ClientMsg::MemoryRevoke)) => self.memory(&session, m).await,
                            Ok(ClientMsg::Routes) => match session.session {
                                Some(id) => match self.engine.route_status(id).await {
                                    Ok(status) => vec![ServerMsg::Routes(Box::new(status))],
                                    Err(e) => vec![error(e.code(), &e.to_string(), false)],
                                },
                                None => vec![error("bridge.not_started", "no session is running", false)],
                            },
                            Ok(m @ (ClientMsg::ModalityStatus
                            | ClientMsg::ModalityStop
                            | ClientMsg::ModalitySource { .. }
                            | ClientMsg::ModalitySourceState { .. }
                            | ClientMsg::ModalityPermission { .. }
                            | ClientMsg::ModalitySubmit { .. }
                            | ClientMsg::ModalityNegotiate { .. })) => self.modality(&session, m).await,
                            Ok(ClientMsg::Stop) => {
                                if let Some(id) = session.stream {
                                    session.stop_at = Some(std::time::Instant::now());
                                    self.drain(&session).await;
                                    let _ = self.engine.close_audio(id).await;
                                    deadline = Some(tokio::time::Instant::now() + self.cfg.stop_timeout);
                                    Vec::new()
                                } else {
                                    vec![ServerMsg::End { aborted: false }]
                                }
                            }
                            Ok(ClientMsg::Abort) => {
                                self.end(&mut session).await;
                                vec![ServerMsg::End { aborted: true }]
                            }
                            Err(_) => vec![error("bridge.bad_message", "unrecognized message", false)],
                        }
                    }
                    Some(Ok(Message::Binary(b))) => {
                        if let Some(slot) = &session.slot {
                            if !slot.push_i16(&decode_pcm(&b)) && !session.warned_closed {
                                session.warned_closed = true;
                                vec![ServerMsg::Warning { kind: "audio_after_stop".into() }]
                            } else {
                                Vec::new()
                            }
                        } else {
                            Vec::new()
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                        self.end(&mut session).await;
                        self.end_speech(&mut speech).await;
                        return;
                    }
                    Some(Ok(_)) => Vec::new(),
                },
                // While the session is open: with memory it outlives
                // recognition, and its memory events still arrive.
                ev = events.recv(), if session.session.is_some() || speech.is_open() => match ev {
                    Ok(env) => {
                        let mut out = self.speech_event(&mut speech, &env).await;
                        if session.diagnostics && env.session_id.is_some() && env.session_id == session.session {
                            out.push(ce_event(&env));
                        }
                        out.extend(self.translate(&mut session, &env));
                        // Recognition has ended: everything it published is
                        // assembled, so stop the conversation; its final
                        // events precede `end`.
                        if session.recognized() && session.conversation && !session.conversation_stopping {
                            session.conversation_stopping = true;
                            let stopped = match session.session {
                                Some(sid) => self.engine.stop_conversation(sid).await.is_ok(),
                                None => false,
                            };
                            if !stopped {
                                session.conversation_ended = true;
                                out.extend(session.finish());
                            }
                        }
                        out
                    }
                    Err(SubscriptionError::Lagged { .. }) => vec![ServerMsg::Warning { kind: "events_lagged".into() }],
                    Err(SubscriptionError::Closed) => vec![error("bridge.engine_stopped", "the engine stopped", true)],
                },
                _ = status_tick.tick(), if (session.diagnostics && session.stream.is_some()) || speech.is_open() => {
                    let mut out = Vec::new();
                    if session.diagnostics {
                        out = self.status(&session).await;
                    }
                    if speech.is_open() {
                        out.extend(self.speech(&mut speech, ClientMsg::SpeechStatus).await);
                    }
                    out
                }
                // Phase 9: only a client that opened a speech output gets audio.
                frame = speech.frame() => {
                    if tx.send(Message::Binary(frame.into())).await.is_err() {
                        self.end(&mut session).await;
                        self.end_speech(&mut speech).await;
                        return;
                    }
                    Vec::new()
                }
                () = async {
                    match deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending().await,
                    }
                } => {
                    deadline = None;
                    self.end(&mut session).await;
                    vec![error("bridge.stop_timeout", "recognition did not finish in time", false), ServerMsg::End { aborted: false }]
                }
            };
            for m in out {
                let ended = matches!(m, ServerMsg::End { .. });
                let text = serde_json::to_string(&m).unwrap_or_default();
                if tx.send(Message::Text(text.into())).await.is_err() {
                    self.end(&mut session).await;
                    self.end_speech(&mut speech).await;
                    return;
                }
                if ended {
                    deadline = None;
                    if matches!(m, ServerMsg::End { aborted: false }) {
                        self.settle(&mut session).await;
                    } else {
                        self.end(&mut session).await;
                    }
                }
            }
        }
    }

    async fn begin(
        &self,
        s: &mut Session,
        lang: &str,
        sample_rate: u32,
        segmentation: Segmentation,
    ) -> Vec<ServerMsg> {
        if s.stream.is_some() {
            return vec![error(
                "bridge.already_started",
                "this connection is already recognizing",
                false,
            )];
        }
        let text = s.input == Input::Text;
        if text && s.stages.pipeline.is_some() {
            return vec![error(
                "bridge.bad_message",
                "a text session does not run as a pipeline",
                true,
            )];
        }
        if text && LanguageTag::parse(lang).is_err() {
            return vec![error("language-unsupported", "not a language tag", true)];
        }
        // The browser recognizes text sessions; the engine's recognizer
        // only audio ones.
        if !text && !(self.language_ok)(lang) {
            return vec![error(
                "language-unsupported",
                "the speech model does not support this language",
                true,
            )];
        }
        if !(8_000..=96_000).contains(&sample_rate) {
            return vec![error(
                "bridge.bad_rate",
                "sample rate must be 8000..=96000",
                true,
            )];
        }
        // A session kept for its memory ends here (its memory is erased).
        self.end(s).await;
        if !text {
            let Some(slot) = AudioRecognitionSlot::take(&self.audio_recognitions) else {
                return vec![error(
                    "bridge.recognizer_busy",
                    "the server's speech recognizer is busy with other people; try again shortly",
                    true,
                )];
            };
            s.audio_slot = Some(slot);
        }
        // A text session's audio is only a clock, at a fixed rate.
        let (sample_rate, segmentation) = if text {
            (CLOCK_RATE, Segmentation::Continuous)
        } else {
            (sample_rate, segmentation)
        };
        s.rate = sample_rate;
        s.lang = lang.to_owned();
        match self.open(s, sample_rate, segmentation).await {
            Ok(()) if text => vec![ServerMsg::Ready {
                protocol: PROTOCOL,
                adapter: services::HOST_TEXT_ID.into(),
                model: None,
                segmentation,
            }],
            Ok(()) => vec![ServerMsg::Ready {
                protocol: PROTOCOL,
                adapter: self.adapter.clone(),
                model: self.model.clone(),
                segmentation,
            }],
            Err(e) => {
                self.end(s).await;
                vec![error(e.code(), &e.to_string(), true)]
            }
        }
    }

    /// One connection to the versioned API (Phase 14).
    async fn api_connection(
        &self,
        ws: tokio_tungstenite::WebSocketStream<TcpStream>,
        trusted: bool,
    ) {
        let (mut tx, mut rx) = ws.split();
        let mut conn = self.gateway.connect(trusted);
        let wake = conn.notifier();
        loop {
            let mut out: Vec<Outbound> = Vec::new();
            tokio::select! {
                msg = rx.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        out.push(self.gateway.handle(&self.engine, &mut conn, &t).await);
                    }
                    Some(Ok(Message::Binary(_))) => {
                        // Frames are JSON text; a binary frame is not a request.
                        out.push(self.gateway.handle(&self.engine, &mut conn, "<binary frame>").await);
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                },
                () = wake.notified() => {}
            }
            out.extend(self.gateway.drain(&mut conn));
            let mut failed = false;
            for o in out {
                let Ok(text) = serde_json::to_string(&o) else {
                    continue;
                };
                if tx.send(Message::Text(text.into())).await.is_err() {
                    failed = true;
                    break;
                }
            }
            if failed {
                break;
            }
        }
        self.gateway.disconnect(&conn);
    }

    async fn open(&self, s: &mut Session, rate: u32, seg: Segmentation) -> Result<(), CeError> {
        let mut config = SessionConfig::default();
        if s.memory {
            // Phase 11: data may live as long as the session, no longer.
            config.retention = RetentionPolicy::Session;
        }
        let info = self.engine.create_session(config).await?;
        s.session = Some(info.id);
        // Phase 14: the API can follow (not close) this session.
        if let Ok(project) = ProjectId::new(API_LOCAL_PROJECT) {
            self.gateway.adopt(&project, info.id, info.created_at);
        }
        // The browser user consented to this route in Talktual before the
        // microphone was opened; CE's own gate is satisfied for this session.
        self.engine
            .update_consent(
                info.id,
                ConsentPurpose::Capture,
                ConsentState::Granted {
                    at: SystemClock::new().wall(),
                },
            )
            .await?;
        if s.cloud {
            // The user allowed Talktual's cloud services in Talktual before
            // this session started (remote processing consent).
            self.engine
                .update_consent(
                    info.id,
                    ConsentPurpose::RemoteProcessing,
                    ConsentState::Granted {
                        at: SystemClock::new().wall(),
                    },
                )
                .await?;
        }
        if let Some(policy) = s.memory_policy.take() {
            // Phase 11: the user opted in to memory with this `start`; it
            // records from before the stream opens, so the whole session
            // is covered.
            self.engine
                .update_consent(
                    info.id,
                    ConsentPurpose::Retention,
                    ConsentState::Granted {
                        at: SystemClock::new().wall(),
                    },
                )
                .await?;
            self.engine.start_memory(info.id, *policy).await?;
        }
        if let Some(policy) = &s.routes {
            // Phase 12: in force before the recognizer is chosen.
            self.engine
                .set_route_policy(Some(info.id), Some(policy.as_ref().clone()))
                .await?;
        }
        if let Some(policy) = s.modality_policy.take() {
            // Phase 13: before the stream opens, so the capture indicator
            // and the audio health follow it from its first state.
            self.engine.start_modalities(info.id, *policy).await?;
        }
        let request = StreamRequest {
            format: FormatPreference {
                sample_rate: Some(rate),
                channels: Some(1),
                sample_format: Some(SampleFormat::I16),
                buffer_frames: None,
            },
            ..StreamRequest::capture()
        };
        let (mut reader, slot) = {
            let _g = self.open_lock.lock().await;
            let reader = self.engine.open_capture(info.id, request).await?;
            (reader, self.backend.take_last_slot())
        };
        let id = reader.info().id;
        s.stream = Some(id);
        s.slot = slot;
        // Nobody in the bridge needs the host copy of the audio: drain it.
        tokio::spawn(async move { while reader.recv().await.is_ok() {} });
        if s.conversation {
            // Phase 10: one microphone, no binding; the user says who
            // speaks. Ends with the session.
            self.engine.start_conversation(info.id, None).await?;
            if let Some(label) = s.initial_speaker.take() {
                // From the stream's first audio: blocks are stamped with
                // when they were recorded, which can precede this call, and
                // the assertion covers this stream only.
                self.engine
                    .assert_speaker(
                        info.id,
                        SpeakerAssertion {
                            stream: Some(id),
                            speaker: SpeakerSelector::Label(label),
                            source: AssertionSource::User,
                            from: Some(MonotonicTime::from_nanos(0)),
                        },
                    )
                    .await?;
            }
        }
        self.engine.start_audio(id).await?;
        let mut rcfg = self.cfg.recognition.clone();
        // Absorb network bursts (10 s of 10 ms blocks) rather than drop.
        rcfg.budget.queue_blocks = rcfg.budget.queue_blocks.max(1_000);
        if s.stages.pipeline.is_some() {
            // Phase 7: the same stages, started as one.
            return self.open_pipeline(s, id, seg, rcfg).await;
        }
        if s.input == Input::Text {
            rcfg = HostText::recognition(&rcfg, &s.lang)?;
            s.inbox = Some(Inbox::default());
        }
        match seg {
            Segmentation::Continuous if s.analysis => {
                rcfg.segmentation = SegmentationMode::Continuous;
                let mut acfg = AnalysisConfig::default();
                acfg.budget.degrade = false;
                self.engine.start_analysis(id, Some(acfg)).await?;
            }
            Segmentation::Continuous => rcfg.segmentation = SegmentationMode::Continuous,
            Segmentation::Activity => {
                rcfg.segmentation = SegmentationMode::ActivityHints;
                let mut acfg = AnalysisConfig::default();
                acfg.budget.degrade = false;
                self.engine.start_analysis(id, Some(acfg)).await?;
            }
        }
        if s.semantics {
            // Phase 5: the in-process rule adapter; context is per session
            // and cleared when the session closes.
            self.engine.start_semantics(id, None).await?;
        }
        if let Some(cfg) = &s.stages.translation {
            // Phase 6: a test adapter, in process.
            self.engine
                .start_translation(id, Some(cfg.as_ref().clone()))
                .await?;
        }
        match &s.inbox {
            Some(inbox) => {
                // The recognizer created by this start reads this inbox.
                let _g = self.open_lock.lock().await;
                self.host_text.arm(inbox.clone());
                let started = self.engine.start_recognition(id, Some(rcfg)).await;
                self.host_text.disarm();
                started?;
            }
            None => {
                self.engine.start_recognition(id, Some(rcfg)).await?;
            }
        }
        Ok(())
    }

    /// Count one paid request of `client`; false over the budget.
    fn allow(&self, client: std::net::IpAddr) -> bool {
        let limit = self.cfg.requests_per_minute;
        if limit == 0 {
            return true;
        }
        let now = std::time::Instant::now();
        let mut b = self.budget.lock().unwrap_or_else(|p| p.into_inner());
        if b.len() > 10_000 {
            b.retain(|_, (t, _)| now.duration_since(*t) < Duration::from_secs(60));
        }
        let e = b.entry(client).or_insert((now, 0));
        if now.duration_since(e.0) >= Duration::from_secs(60) {
            *e = (now, 0);
        }
        e.1 += 1;
        e.1 <= limit
    }

    /// Text the browser heard (`input: "text"` sessions).
    fn heard(
        &self,
        s: &Session,
        client: std::net::IpAddr,
        text: String,
        last: bool,
    ) -> Vec<ServerMsg> {
        let (Some(inbox), Some(slot)) = (&s.inbox, &s.slot) else {
            return vec![error(
                "bridge.not_text",
                "this connection has no text session",
                false,
            )];
        };
        if text.chars().count() > 2_000 {
            return vec![error(
                "bridge.text_too_long",
                "at most 2000 characters",
                false,
            )];
        }
        // A final is translated: it counts against the client's budget.
        if last && self.services && s.cloud && !self.allow(client) {
            return vec![error(
                "bridge.rate_limited",
                "too many requests; try again in a minute",
                false,
            )];
        }
        if !inbox.push(Heard { text, last }) {
            return vec![ServerMsg::Warning {
                kind: "text_backlog".into(),
            }];
        }
        // Silence clocks the recognizer: one call per piece of text.
        let clock = vec![0i16; (CLOCK_RATE * CLOCK_MS / 1_000) as usize];
        if slot.push_i16(&clock) {
            Vec::new()
        } else {
            vec![ServerMsg::Warning {
                kind: "audio_after_stop".into(),
            }]
        }
    }

    /// Map an engine event to client messages.
    fn translate(&self, s: &mut Session, env: &EventEnvelope) -> Vec<ServerMsg> {
        let Some(stream) = s.stream else {
            return Vec::new();
        };
        match &env.payload {
            EventPayload::Analysis(AnalysisEvent::ActivityChanged { meta, state, .. })
                if meta.stream == stream =>
            {
                vec![ServerMsg::Activity {
                    active: *state == ActivityState::Active,
                }]
            }
            EventPayload::Speech(e) if e.stream() == stream => match e {
                SpeechEvent::UtteranceStarted { meta } => {
                    s.utterance_at = Some(std::time::Instant::now());
                    s.first_partial_ms = None;
                    vec![ServerMsg::Utterance {
                        utterance: meta.utterance,
                    }]
                }
                SpeechEvent::Transcript(r) => {
                    let utterance = r.meta.utterance;
                    let reason = r
                        .final_reason
                        .map(|x| format!("{x:?}").to_lowercase())
                        .unwrap_or_default();
                    if r.status == RevisionStatus::Partial && s.first_partial_ms.is_none() {
                        s.first_partial_ms = s.utterance_at.map(|t| t.elapsed().as_millis() as u64);
                    }
                    if r.status == RevisionStatus::Final {
                        self.log_final(s, r);
                    }
                    match r.status {
                        RevisionStatus::Partial => vec![ServerMsg::Partial {
                            utterance,
                            revision: r.revision,
                            committed: r.text.committed.clone(),
                            provisional: r.text.provisional.clone(),
                        }],
                        RevisionStatus::Final => {
                            let (f0, f1) = r.meta.frame_range;
                            let rate = u64::from(s.rate.max(1));
                            vec![ServerMsg::Final {
                                utterance,
                                text: r.text.committed.clone(),
                                reason,
                                language: r.language.as_ref().and_then(|l| match &l.decision {
                                    LanguageDecision::Identified { language } => {
                                        Some(language.to_string())
                                    }
                                    LanguageDecision::Abstained { .. } => None,
                                }),
                                duration_ms: (f1 - f0) * 1_000 / rate,
                            }]
                        }
                        RevisionStatus::Cancelled => {
                            vec![ServerMsg::Cancelled { utterance, reason }]
                        }
                    }
                }
                SpeechEvent::Failed { error: err, .. } => {
                    vec![error(&err.code, &err.message, true)]
                }
                SpeechEvent::QueuePressure { .. } => vec![ServerMsg::Warning {
                    kind: "recognizer_behind".into(),
                }],
                // With semantics, the session ends when interpretation of
                // the last transcripts has finished (it drains after the
                // recognition stops); with a conversation, when assembly of
                // the last transcripts has been published (see `connection`).
                SpeechEvent::Stopped { .. } => {
                    s.speech_ended = true;
                    s.finish()
                }
                _ => Vec::new(),
            },
            EventPayload::Semantic(SemanticEvent::Stopped { stream: st, .. }) if *st == stream => {
                s.semantic_ended = true;
                s.finish()
            }
            EventPayload::Conversation(ConversationEvent::Stopped { .. })
                if env.session_id.is_some() && env.session_id == s.session =>
            {
                s.conversation_ended = true;
                s.finish()
            }
            EventPayload::Route(RouteEvent::Outcome(o))
                if o.stream == stream && o.domain == RouteDomain::Recognition =>
            {
                s.route_ended = true;
                s.finish()
            }
            EventPayload::Translation(TranslationEvent::Result(r))
                if s.input == Input::Text
                    && r.source.stream == stream
                    && r.state == TranslationState::Final =>
            {
                // The verifier's findings a reader can act on (plan 03 §5.1:
                // the caption is marked "check this").
                let check = r
                    .flags
                    .iter()
                    .filter(|f| {
                        matches!(
                            f,
                            UncertaintyFlag::NumberMismatch | UncertaintyFlag::ProtectedSpanLost
                        )
                    })
                    .filter_map(|f| {
                        serde_json::to_value(f)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                    })
                    .collect();
                vec![ServerMsg::Translated {
                    utterance: r.source.utterance,
                    text: r.text.clone(),
                    target: r.target.to_string(),
                    adapter: r.provenance.adapter.clone(),
                    check,
                }]
            }
            EventPayload::Translation(TranslationEvent::Unavailable {
                stream: st,
                utterance,
                revision_status: RevisionStatus::Final,
                reason,
                ..
            }) if s.input == Input::Text && *st == stream => vec![ServerMsg::Untranslated {
                utterance: *utterance,
                reason: serde_json::to_value(reason)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| format!("{reason:?}").to_lowercase()),
            }],
            // Translation stopped for good (its worker stalled or kept
            // failing): say so and end the session, so the app reconnects
            // instead of waiting for answers that will not come.
            EventPayload::Translation(TranslationEvent::Failed {
                stream: st,
                error: report,
            }) if s.input == Input::Text && *st == stream => vec![
                error(
                    &report.code,
                    "translation stopped; start again to go on",
                    true,
                ),
                ServerMsg::End { aborted: true },
            ],
            other if s.stages.note(stream, other) => s.finish(),
            _ => Vec::new(),
        }
    }

    async fn health_json(&self) -> serde_json::Value {
        match self.engine.health().await {
            Ok(h) => to_json(&h),
            Err(e) => serde_json::json!({ "error": e.code() }),
        }
    }

    /// One status snapshot of this session's stream, analysis and recognition.
    async fn status(&self, s: &Session) -> Vec<ServerMsg> {
        let Some(id) = s.stream else {
            return Vec::new();
        };
        let audio = self
            .engine
            .audio_streams()
            .await
            .ok()
            .and_then(|v| v.into_iter().find(|st| st.info.id == id));
        vec![ServerMsg::Status {
            audio: to_json(&audio),
            analysis: to_json(&self.engine.analysis_status(id).await.ok()),
            recognition: to_json(&self.engine.recognition_status(id).await.ok()),
            semantic: if s.semantics {
                to_json(&self.engine.semantic_status(id).await.ok())
            } else {
                serde_json::Value::Null
            },
            conversation: match (s.conversation, s.session) {
                (true, Some(sid)) => to_json(&self.engine.conversation_status(sid).await.ok()),
                _ => serde_json::Value::Null,
            },
            translation: match &s.stages.translation {
                Some(_) => to_json(&self.engine.translation_status(id).await.ok()),
                None => serde_json::Value::Null,
            },
            pipeline: match &s.stages.pipeline {
                Some(_) => to_json(&self.engine.pipeline_status(id).await.ok()),
                None => serde_json::Value::Null,
            },
            memory: match (s.memory, s.session) {
                (true, Some(sid)) => to_json(&self.engine.memory_status(sid).await.ok()),
                _ => serde_json::Value::Null,
            },
            routes: match (&s.routes, s.session) {
                (Some(_), Some(sid)) => to_json(&self.engine.route_status(sid).await.ok()),
                _ => serde_json::Value::Null,
            },
            modality: match (s.modality, s.session) {
                (true, Some(sid)) => to_json(&self.engine.modality_status(sid).await.ok()),
                _ => serde_json::Value::Null,
            },
            metrics: to_json(&self.engine.metrics()),
        }]
    }

    /// Phase 10: the user says who speaks on this microphone from now on.
    async fn speaker(&self, s: &Session, label: Option<String>, unknown: bool) -> Vec<ServerMsg> {
        let (Some(sid), Some(stream), true) = (s.session, s.stream, s.conversation) else {
            return vec![error(
                "bridge.no_conversation",
                "the conversation is not running",
                false,
            )];
        };
        let speaker = match (label, unknown) {
            (Some(_), true) => {
                return vec![error(
                    "bridge.bad_message",
                    "give a label or unknown, not both",
                    false,
                )];
            }
            (Some(l), false) => match SpeakerLabel::parse(&l) {
                Ok(l) => SpeakerSelector::Label(l),
                Err(e) => return vec![error(e.code(), &e.to_string(), false)],
            },
            (None, true) => SpeakerSelector::Unknown,
            (None, false) => SpeakerSelector::Clear,
        };
        let assertion = SpeakerAssertion {
            stream: Some(stream),
            speaker,
            source: AssertionSource::User,
            from: None,
        };
        match self.engine.assert_speaker(sid, assertion).await {
            Ok(_) => Vec::new(),
            Err(e) => vec![error(e.code(), &e.to_string(), false)],
        }
    }

    /// Phase 11: a memory message, answered with CE JSON.
    async fn memory(&self, s: &Session, msg: ClientMsg) -> Vec<ServerMsg> {
        let (Some(sid), true) = (s.session, s.memory) else {
            return vec![error(
                "bridge.no_memory",
                "memory was not asked for in this session",
                false,
            )];
        };
        let e = &self.engine;
        let (op, result) = match msg {
            ClientMsg::MemoryStatus => ("status", e.memory_status(sid).await.map(|v| to_json(&v))),
            ClientMsg::MemoryStop => ("stop", e.stop_memory(sid).await.map(|v| to_json(&v))),
            ClientMsg::Timeline { query } => (
                "timeline",
                e.query_timeline(sid, query).await.map(|v| to_json(&v)),
            ),
            ClientMsg::RewindOpen { request } => (
                "rewind-open",
                e.open_rewind(sid, request).await.map(|v| to_json(&v)),
            ),
            ClientMsg::RewindStep { cursor, step } => (
                "rewind-step",
                e.step_rewind(sid, cursor, step).await.map(|v| to_json(&v)),
            ),
            ClientMsg::RewindSeek { cursor, position } => (
                "rewind-seek",
                e.seek_rewind(sid, cursor, position)
                    .await
                    .map(|v| to_json(&v)),
            ),
            ClientMsg::RewindClose { cursor } => (
                "rewind-close",
                e.close_rewind(sid, cursor).await.map(|v| to_json(&v)),
            ),
            ClientMsg::MemoryErase => ("erase", e.erase_memory(sid).await.map(|v| to_json(&v))),
            ClientMsg::MemoryRevoke => (
                "revoke",
                e.update_consent(
                    sid,
                    ConsentPurpose::Retention,
                    ConsentState::Revoked {
                        at: SystemClock::new().wall(),
                    },
                )
                .await
                .map(|_| serde_json::Value::Null),
            ),
            _ => return Vec::new(),
        };
        match result {
            Ok(result) => vec![ServerMsg::Memory {
                op: op.into(),
                result,
            }],
            Err(err) => vec![error(err.code(), &err.to_string(), false)],
        }
    }

    /// Phase 13: a modality message, answered with CE JSON. The bridge adds
    /// nothing: validation, permissions and bounds are the engine's.
    async fn modality(&self, s: &Session, msg: ClientMsg) -> Vec<ServerMsg> {
        let (Some(sid), true) = (s.session, s.modality) else {
            return vec![error(
                "bridge.no_modalities",
                "modalities were not asked for in this session",
                false,
            )];
        };
        let e = &self.engine;
        let (op, result) = match msg {
            ClientMsg::ModalityStatus => {
                ("status", e.modality_status(sid).await.map(|v| to_json(&v)))
            }
            ClientMsg::ModalityStop => ("stop", e.stop_modalities(sid).await.map(|v| to_json(&v))),
            ClientMsg::ModalitySource { spec } => (
                "source",
                e.register_modality_source(sid, *spec)
                    .await
                    .map(|v| to_json(&v)),
            ),
            ClientMsg::ModalitySourceState { source, state } => (
                "source-state",
                e.set_modality_source_state(sid, source, state)
                    .await
                    .map(|v| to_json(&v)),
            ),
            ClientMsg::ModalityPermission { report } => (
                "permission",
                e.report_modality_permission(sid, report)
                    .await
                    .map(|v| to_json(&v)),
            ),
            ClientMsg::ModalitySubmit { input } => (
                "submit",
                e.submit_modality(sid, *input).await.map(|v| to_json(&v)),
            ),
            ClientMsg::ModalityNegotiate {
                device,
                preference,
                channels,
            } => (
                "negotiate",
                e.negotiate_device_format(sid, device, preference, channels)
                    .await
                    .map(|v| to_json(&v)),
            ),
            _ => return Vec::new(),
        };
        match result {
            Ok(result) => vec![ServerMsg::Modality {
                op: op.into(),
                result,
            }],
            Err(err) => vec![error(err.code(), &err.to_string(), false)],
        }
    }

    /// Append a final to the opt-in transcript log.
    fn log_final(&self, s: &Session, r: &ce_core::speech::TranscriptRevision) {
        let Some(log) = &self.log else {
            return;
        };
        let (f0, f1) = r.meta.frame_range;
        let line = serde_json::json!({
            "unixMs": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            "utterance": r.meta.utterance,
            "text": r.text.committed,
            "reason": r.final_reason.map(|x| format!("{x:?}").to_lowercase()),
            "audioMs": (f1 - f0) * 1_000 / u64::from(s.rate.max(1)),
            "firstPartialAfterUtteranceStartMs": s.first_partial_ms,
            "finalAfterReleaseMs": s.stop_at.map(|t| t.elapsed().as_millis() as u64),
            "adapter": self.adapter,
        });
        use std::io::Write;
        if let Ok(mut f) = log.lock() {
            let _ = writeln!(f, "{line}");
        }
    }

    /// Wait (bounded, 2 s) until CE's capture worker has taken every frame
    /// pushed so far out of the ring, so a graceful stop loses nothing.
    async fn drain(&self, s: &Session) {
        let (Some(id), Some(slot)) = (s.stream, s.slot.as_ref()) else {
            return;
        };
        let pushed = slot.pushed_frames();
        let until = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < until {
            let consumed = self
                .engine
                .audio_streams()
                .await
                .ok()
                .and_then(|v| v.into_iter().find(|st| st.info.id == id))
                .map(|st| st.counters.frames + st.counters.ring_overflow_frames);
            match consumed {
                Some(c) if c + 512 >= pushed => return, // < one block may stay partial
                Some(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                None => return,
            }
        }
    }

    /// After a graceful `end`: with memory, recording stops and the session
    /// stays open so it can be rewound (until the next `start`, `abort` or
    /// the socket closing); otherwise the session closes.
    async fn settle(&self, s: &mut Session) {
        let Some(sid) = s.session.filter(|_| s.memory) else {
            self.end(s).await;
            return;
        };
        // Already stopped, erased or revoked: nothing to stop.
        let _ = self.engine.stop_memory(sid).await;
        s.slot = None;
        // Recognition has ended: its place is free while the memory stays.
        s.audio_slot = None;
        s.inbox = None;
        s.stream = None;
        s.speech_ended = false;
        s.semantic_ended = false;
        s.conversation_stopping = false;
        s.conversation_ended = false;
        s.stages.settle();
    }

    async fn end(&self, s: &mut Session) {
        s.slot = None;
        s.audio_slot = None;
        s.inbox = None;
        s.stream = None;
        s.speech_ended = false;
        s.semantic_ended = false;
        s.conversation_stopping = false;
        s.conversation_ended = false;
        s.stages.settle();
        s.route_ended = false;
        if let Some(id) = s.session.take() {
            let _ = self.engine.close_session(id).await;
        }
    }
}

#[derive(Default)]
struct Session {
    session: Option<SessionId>,
    stream: Option<AudioStreamId>,
    slot: Option<push_backend::PushSlot>,
    /// Its place among the audio-input sessions (audio input only).
    audio_slot: Option<AudioRecognitionSlot>,
    rate: u32,
    warned_closed: bool,
    diagnostics: bool,
    analysis: bool,
    semantics: bool,
    conversation: bool,
    initial_speaker: Option<SpeakerLabel>,
    /// Phases 6 and 7.
    stages: phases6_9::Stages,
    /// Phase 11 memory was asked for in `start`.
    memory: bool,
    /// Its policy, until memory starts.
    memory_policy: Option<Box<MemoryPolicy>>,
    speech_ended: bool,
    semantic_ended: bool,
    conversation_stopping: bool,
    conversation_ended: bool,
    routes: Option<Box<RoutePolicy>>,
    route_ended: bool,
    /// Phase 13 modalities were asked for in `start`.
    modality: bool,
    /// Their policy, until they start.
    modality_policy: Option<Box<ModalityPolicy>>,
    utterance_at: Option<std::time::Instant>,
    first_partial_ms: Option<u64>,
    stop_at: Option<std::time::Instant>,
    /// What the session recognizes.
    input: Input,
    /// Remote processing consent (Talktual's cloud services).
    cloud: bool,
    /// The session's language tag.
    lang: String,
    /// Heard text (text sessions).
    inbox: Option<Inbox>,
}

impl Session {
    /// The stream of the running pipeline (Phase 7).
    fn pipeline(&self) -> Option<AudioStreamId> {
        self.stream.filter(|_| self.stages.pipeline.is_some())
    }

    /// Recognition has ended; with a route policy, once its outcome says
    /// that no other recognizer follows. A pipeline ends with all its
    /// stages, and only then: a restart ends each stage without ending it.
    fn recognized(&self) -> bool {
        if self.stages.pipeline.is_some() {
            return self.stages.pipeline_ended;
        }
        self.speech_ended && (self.routes.is_none() || self.route_ended)
    }

    /// `end` once recognition, interpretation (if any) and conversation
    /// assembly (if any) have all finished.
    fn finish(&self) -> Vec<ServerMsg> {
        let done = self.recognized()
            && (!self.semantics || self.semantic_ended || self.stages.pipeline_ended)
            && self.stages.finished()
            && (!self.conversation || self.conversation_ended);
        if done {
            vec![ServerMsg::End { aborted: false }]
        } else {
            Vec::new()
        }
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> serde_json::Value {
    serde_json::to_value(v).unwrap_or(serde_json::Value::Null)
}

/// Flatten an envelope for the browser: topic, inner kind, privacy, data.
fn ce_event(env: &EventEnvelope) -> ServerMsg {
    let payload = to_json(&env.payload);
    let topic = payload["type"].as_str().unwrap_or("unknown").to_owned();
    let data = payload
        .get("data")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let kind = [
        "audio_event",
        "analysis_event",
        "speech_event",
        "semantic_event",
        "translation_event",
        "delivery_event",
        "conversation_event",
        "memory_event",
        "route_event",
        "modality_event",
        "type", // orchestration events
    ]
    .iter()
    .find_map(|k| data.get(*k).and_then(|v| v.as_str()))
    .unwrap_or(&topic)
    .to_owned();
    ServerMsg::CeEvent {
        sequence: env.sequence,
        topic,
        kind,
        privacy: to_json(&env.privacy)
            .as_str()
            .unwrap_or("unknown")
            .to_owned(),
        data,
    }
}

fn error(code: &str, message: &str, fatal: bool) -> ServerMsg {
    ServerMsg::Error {
        code: code.into(),
        message: message.into(),
        fatal,
    }
}
