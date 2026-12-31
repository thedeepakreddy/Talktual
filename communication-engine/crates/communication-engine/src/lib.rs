//! # communication-engine — runtime and public facade
//!
//! The facade is the only supported way to run the Communication Engine:
//!
//! ```no_run
//! use communication_engine::{Engine, contracts::session::SessionConfig};
//!
//! # async fn demo(factory: impl communication_engine::contracts::module::ModuleFactory)
//! # -> Result<(), communication_engine::contracts::CeError> {
//! let engine = Engine::builder().build()?;          // inside a Tokio runtime
//! let mut events = engine.subscribe()?;               // observe from now on
//! engine.register_module(factory).await?;             // no instantiation yet
//! let caps = engine.capabilities().await?;            // discovery
//! engine.start().await?;                              // init + start modules
//! let session = engine.create_session(SessionConfig::default()).await?;
//! let first = events.recv().await;                    // correlated events
//! let report = engine.shutdown().await?;              // graceful, bounded
//! # let _ = (caps, session, first, report); Ok(()) }
//! ```
//!
//! ## API status
//!
//! **Provisional** ([`FACADE_API_VERSION`] `0.1`). The facade is versioned and
//! intentionally small, but CE has not published a stable SDK; expect changes.
//!
//! ## Async runtime
//!
//! The engine runs on the caller's **Tokio** runtime (multi-thread or
//! current-thread) and never creates one itself. It spawns exactly one core
//! task plus one task per started module; all are joined or aborted at
//! shutdown. See ADR-0002.
//!
//! ## Boundaries
//!
//! The facade has no knowledge of any UI, product, database, transport, cloud
//! vendor or speech provider.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod runtime;
#[cfg(feature = "tracing")]
mod tracing_sink;

use std::sync::Arc;
use std::sync::atomic::Ordering;

pub use ce_audio as audio;
use ce_audio::{AudioBackend, CaptureReader, PlaybackWriter, StreamEndpoint};
pub use ce_audio_intel as audio_intel;
pub use ce_conversation as conversation;
pub use ce_core as contracts;
use ce_core::CeResult;
use ce_core::audio::{
    AudioDirection, AudioStreamStatus, ChannelMode, DeviceCatalog, FormatPreference,
    ResolvedFormat, StreamRequest,
};
use ce_core::capability::CapabilityInfo;
use ce_core::command::{Command, CommandEnvelope, CommandOutcome, ShutdownReport};
use ce_core::config::EngineConfig;
use ce_core::conversation::{
    ConversationConfig, ConversationCorrection, ConversationStatus, ProviderEvidence,
    SpeakerAssertion,
};
use ce_core::delivery::{
    DeliveryControl, DeliveryReceipt, SpeechDeliveryRequest, SpeechOutputConfig,
    SpeechOutputStatus, SynthesisCapabilities, VoiceUseAuthorizer,
};
use ce_core::error::{CeError, ErrorCategory};
use ce_core::event::EventEnvelope;
use ce_core::health::{MetricsSnapshot, RuntimeHealth};
use ce_core::ids::AudioStreamId;
use ce_core::ids::{CapabilityId, CommandId, CorrelationId, IdGenerator, SessionId};
use ce_core::intel::{AnalysisConfig, AnalysisStatus};
use ce_core::memory::{
    CursorId, MemoryErasure, MemoryOutcome, MemoryPolicy, MemoryStatus, ReplayCursor, ReplayWindow,
    RewindRequest, StepRequest, TimelinePage, TimelineQuery,
};
use ce_core::modality::{
    ModalityInput, ModalityOutcome, ModalityPolicy, ModalityStatus, PermissionReport,
    ScopedDeviceId, SourceId, SourceSpec, SourceState, SourceStatus,
};
use ce_core::module::{ModuleDescriptor, ModuleFactory};
use ce_core::observability::{NoopSink, ObservabilitySink};
use ce_core::orchestration::{PipelineSpec, PipelineStatus};
use ce_core::privacy::{ConsentPurpose, ConsentState};
use ce_core::privacy::{DataErasure, ErasureReport, ErasureScope};
use ce_core::resource::{AdmissionPolicy, QueueKind};
use ce_core::route::{RoutePolicy, RouteStatus};
use ce_core::semantic::{ObservationId, SemanticCapabilities, SemanticConfig, SemanticStatus};
use ce_core::session::{SessionConfig, SessionInfo};
use ce_core::speech::{AsrCapabilities, RecognitionConfig, RecognitionStatus};
use ce_core::time::MonotonicTime;
use ce_core::time::{Clock, SystemClock};
use ce_core::translation::{
    TerminologyProfile, TranslationCapabilities, TranslationConfig, TranslationStatus,
};
use ce_core::version::VersionReq;
pub use ce_delivery as delivery;
use ce_delivery::SynthesisFactory;
pub use ce_memory as memory;
pub use ce_modality as modality;
pub use ce_route as route;
pub use ce_semantic as semantic;
use ce_semantic::{RulesFactory, SemanticFactory};
pub use ce_speech as speech;
use ce_speech::{AsrFactory, LanguageIdentifier, WhichlangIdentifier};
pub use ce_translate as translation;
use ce_translate::TranslationFactory;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use runtime::actor::Ingress;
use runtime::core::{
    Core, CoreDeps, CoreMsg, DeliveryProviders, SemanticProviders, SpeechProviders,
    TranslationProviders,
};
use runtime::metrics::Metrics;
#[cfg(feature = "tracing")]
pub use tracing_sink::TracingSink;

/// Version of this facade's API. Provisional until CE declares 1.0.
pub const FACADE_API_VERSION: &str = "0.1";

/// Commonly used contract types.
pub mod prelude {
    pub use crate::{
        Engine, EngineBuilder, EventSubscription, StartSpeechOutputError, SubscriptionError,
    };
    pub use ce_audio::{AudioBackend, CaptureReader, PlaybackWriter, ReadError};
    pub use ce_core::audio::{
        AudioBlock, AudioDeviceId, AudioDirection, AudioEvent, AudioStreamState, AudioStreamStatus,
        ChannelMode, DeviceCatalog, DeviceSelector, FormatPreference, SampleFormat, StreamRequest,
    };
    pub use ce_core::capability::{CapabilityDescriptor, CapabilityInfo, CapabilityRequirement};
    pub use ce_core::command::{Command, CommandOutcome, ShutdownReport};
    pub use ce_core::config::{EngineConfig, ModuleConfig, RuntimeConfig};
    pub use ce_core::conversation::{
        Attribution, ConversationConfig, ConversationCorrection, ConversationEvent,
        ConversationStatus, SpeakerAssertion, SpeakerId, SpeakerLabel, SpeakerSegment,
        SpeakerSelector, Turn, TurnKind, TurnStatus,
    };
    pub use ce_core::delivery::{
        DeliveryControl, DeliveryEvent, DeliveryMode, DeliveryReceipt, DeliveryState,
        SpeechDeliveryRequest, SpeechOutputConfig, SpeechOutputStatus, UtteranceRef,
        VoiceUseAuthorizer,
    };
    pub use ce_core::error::{CeError, ErrorCategory, Recoverability};
    pub use ce_core::event::{EventEnvelope, EventPayload, EventTopic, ModuleEventDraft};
    pub use ce_core::health::{HealthStatus, RuntimeHealth};
    pub use ce_core::ids::AudioStreamId;
    pub use ce_core::ids::DeliveryId;
    pub use ce_core::ids::{CapabilityId, EventName, ModuleId, SessionId};
    pub use ce_core::intel::{AnalysisConfig, AnalysisEvent, AnalysisStatus};
    pub use ce_core::lifecycle::{ModuleState, RuntimeState};
    pub use ce_core::memory::{
        CursorId, ExhaustionPolicy, MemoryClass, MemoryEvent, MemoryLimits, MemoryPolicy,
        MemoryStatus, ReplayWindow, RevisionPolicy, RewindRequest, StepRequest, TimelineEvent,
        TimelinePage, TimelineQuery,
    };
    pub use ce_core::module::{Module, ModuleContext, ModuleDescriptor, ModuleFactory};
    pub use ce_core::orchestration::{
        OrchestrationEvent, PipelineSpec, PipelineState, PipelineStatus, Requirement, StageConfig,
        StageKind, StageSpec, StopMode,
    };
    pub use ce_core::privacy::DataClass;
    pub use ce_core::privacy::{ConsentPurpose, ConsentState};
    pub use ce_core::route::{RouteDomain, RouteEvent, RoutePolicy, RouteStatus};
    pub use ce_core::semantic::{
        ObservationChange, ObservationId, ObservationPayload, SemanticConfig, SemanticEvent,
        SemanticObservation, SemanticStatus,
    };
    pub use ce_core::session::{SessionConfig, SessionInfo, SessionState};
    pub use ce_core::speech::{
        LanguageObservation, RecognitionConfig, RecognitionStatus, RevisionStatus, SpeechEvent,
        TranscriptRevision,
    };
    pub use ce_core::translation::{
        TranslationConfig, TranslationEvent, TranslationResult, TranslationState, TranslationStatus,
    };
    pub use ce_core::version::{Version, VersionReq};
    pub use ce_core::{BoxFuture, CeResult};
}

/// Random (UUID v4) identifier generator — the production default.
#[derive(Debug, Default, Clone, Copy)]
pub struct RandomIdGenerator;

impl IdGenerator for RandomIdGenerator {
    fn generate(&self) -> uuid::Uuid {
        uuid::Uuid::new_v4()
    }
}

/// Configures and builds an [`Engine`].
#[derive(Debug, Default)]
pub struct EngineBuilder {
    config: EngineConfig,
    clock: Option<Arc<dyn Clock>>,
    ids: Option<Arc<dyn IdGenerator>>,
    sink: Option<Arc<dyn ObservabilitySink>>,
    audio: Option<Arc<dyn AudioBackend>>,
    speech: SpeechProviders,
    no_identifier: bool,
    semantic: SemanticProviders,
    no_default_semantic: bool,
    translation: TranslationProviders,
    delivery: DeliveryProviders,
}

impl EngineBuilder {
    /// Builder with default configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Use `config` (validated by [`EngineBuilder::build`]).
    pub fn config(mut self, config: EngineConfig) -> Self {
        self.config = config;
        self
    }

    /// Inject a clock (default: [`SystemClock`]).
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Inject an id generator (default: [`RandomIdGenerator`]).
    pub fn id_generator(mut self, ids: Arc<dyn IdGenerator>) -> Self {
        self.ids = Some(ids);
        self
    }

    /// Inject an observability sink (default: [`NoopSink`]).
    pub fn observability(mut self, sink: Arc<dyn ObservabilitySink>) -> Self {
        self.sink = Some(sink);
        self
    }

    /// Use an audio backend (Phase 2). Without one, audio operations fail
    /// with `audio.no_backend`.
    pub fn audio_backend(mut self, backend: Arc<dyn AudioBackend>) -> Self {
        self.audio = Some(backend);
        self
    }

    /// Register a speech-recognition adapter (Phase 4). The first registered
    /// adapter is the default; `RecognitionConfig::adapter` selects another
    /// by id. Registration is cheap: no model is loaded until a recognition
    /// starts, on that recognition's worker thread.
    pub fn asr_adapter(mut self, factory: impl AsrFactory + 'static) -> Self {
        self.speech.adapters.push(Arc::new(factory));
        self
    }

    /// Replace the text language identifier (default: whichlang, see
    /// ADR-0020).
    pub fn language_identifier(mut self, identifier: Arc<dyn LanguageIdentifier>) -> Self {
        self.speech.identifier = Some(identifier);
        self.no_identifier = false;
        self
    }

    /// Run without text language identification (observations then come
    /// only from a `Fixed` hint or an adapter that reports languages).
    pub fn without_language_identifier(mut self) -> Self {
        self.speech.identifier = None;
        self.no_identifier = true;
        self
    }

    /// Register a semantic adapter (Phase 5). Registered adapters come
    /// before the built-in deterministic rule adapter (`ce.semantic.rules`,
    /// always registered last unless [`Self::without_default_semantic_adapter`]);
    /// the first is the default and `SemanticConfig::adapter` selects
    /// another by id. Remote and local-service adapters run only when the
    /// configuration's locality policy allows them.
    pub fn semantic_adapter(mut self, factory: impl SemanticFactory + 'static) -> Self {
        self.semantic.adapters.push(Arc::new(factory));
        self
    }

    /// Do not register the built-in rule adapter.
    pub fn without_default_semantic_adapter(mut self) -> Self {
        self.no_default_semantic = true;
        self
    }

    /// Register a translation adapter (Phase 6). There is no built-in
    /// default: translation needs an adapter (for example
    /// `ce_translate::MemoryFactory` over a translation memory). The first
    /// registered adapter that supports the pair and privacy policy is the
    /// default; `TranslationConfig::adapter` selects one by id and
    /// `TranslationConfig::fallback` lists explicit fallbacks.
    pub fn translation_adapter(mut self, factory: impl TranslationFactory + 'static) -> Self {
        self.translation.adapters.push(Arc::new(factory));
        self
    }

    /// Register a terminology profile (validated at `build`), selectable
    /// with `TranslationConfig::terminology`.
    pub fn terminology_profile(mut self, profile: TerminologyProfile) -> Self {
        self.translation.terminology.push(profile);
        self
    }

    /// Register a speech synthesizer (Phase 9). There is no built-in one:
    /// `ce_delivery::ScriptedSynthesizer` produces deterministic test
    /// tones, not speech, and says so (`implementation: scripted`). The
    /// first registered synthesizer is the default;
    /// `SpeechOutputConfig::synthesizer` selects one by id. Remote
    /// synthesizers need `allow_remote` and `remote_processing` consent.
    pub fn synthesis_adapter(mut self, factory: impl SynthesisFactory + 'static) -> Self {
        self.delivery.synthesizers.push(Arc::new(factory));
        self
    }

    /// Install the policy that authorizes speaking with a profile voice
    /// (Phase 8), for example `ce_voice::VoiceLifecycle`. Without one,
    /// every delivery whose voice references a profile is denied. It is
    /// called on the runtime's control task and by output drivers, so it
    /// must not block.
    pub fn voice_use_authorizer(mut self, authorizer: Arc<dyn VoiceUseAuthorizer>) -> Self {
        self.delivery.authorizer = Some(authorizer);
        self
    }

    /// Validate the configuration and spawn the runtime core.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn build(self) -> CeResult<Engine> {
        self.config.validate()?;
        for p in &self.translation.terminology {
            p.validate()?;
        }
        let handle = tokio::runtime::Handle::try_current().map_err(|_| {
            CeError::new(
                ErrorCategory::Lifecycle,
                "runtime.no_async_runtime",
                "the engine must be built inside a Tokio runtime",
            )
        })?;
        let config = Arc::new(self.config);
        let rt = &config.runtime;
        let (cmd_tx, cmd_rx) = mpsc::channel(rt.command_queue_capacity.get());
        let (ingress_tx, ingress_rx) = mpsc::channel(rt.event_ingress_capacity.get());
        let (bus, _) = broadcast::channel(rt.event_broadcast_capacity.get());
        let metrics = Arc::new(Metrics::default());
        let root = CancellationToken::new();
        let ids = self.ids.unwrap_or_else(|| Arc::new(RandomIdGenerator));
        let engine_bus = bus.downgrade();
        let admission = rt.command_admission;
        let mut speech = self.speech;
        if speech.identifier.is_none() && !self.no_identifier {
            speech.identifier = Some(Arc::new(WhichlangIdentifier));
        }
        let mut semantic = self.semantic;
        if !self.no_default_semantic {
            semantic.adapters.push(Arc::new(RulesFactory));
        }
        let core = Core::new(CoreDeps {
            config: config.clone(),
            clock: self.clock.unwrap_or_else(|| Arc::new(SystemClock::new())),
            ids: ids.clone(),
            sink: self.sink.unwrap_or_else(|| Arc::new(NoopSink)),
            metrics: metrics.clone(),
            root: root.clone(),
            bus,
            cmd_rx,
            ingress_tx: ingress_tx.clone(),
            ingress_rx,
            audio_backend: self.audio,
            speech,
            semantic,
            translation: self.translation,
            delivery: self.delivery,
        });
        let core = handle.spawn(core.run());
        Ok(Engine {
            cmd_tx,
            bus: engine_bus,
            ingress_tx,
            metrics,
            ids,
            admission,
            root,
            core: Some(core),
        })
    }
}

/// A running Communication Engine instance.
///
/// Dropping an `Engine` without calling [`Engine::shutdown`] triggers the same
/// bounded shutdown in the background (reason `HandleDropped`).
#[derive(Debug)]
pub struct Engine {
    cmd_tx: mpsc::Sender<CoreMsg>,
    bus: broadcast::WeakSender<Arc<EventEnvelope>>,
    ingress_tx: mpsc::Sender<Ingress>,
    metrics: Arc<Metrics>,
    ids: Arc<dyn IdGenerator>,
    admission: AdmissionPolicy,
    root: CancellationToken,
    core: Option<JoinHandle<()>>,
}

fn stopped() -> CeError {
    CeError::new(
        ErrorCategory::Shutdown,
        "runtime.stopped",
        "the runtime has shut down",
    )
}

impl Engine {
    /// A builder.
    pub fn builder() -> EngineBuilder {
        EngineBuilder::new()
    }

    /// Subscribe to every event dispatched from now on.
    ///
    /// Each subscription retains up to `event_broadcast_capacity` undelivered
    /// events; beyond that the oldest are overwritten and the next
    /// [`EventSubscription::recv`] reports how many were missed.
    pub fn subscribe(&self) -> CeResult<EventSubscription> {
        let sender = self.bus.upgrade().ok_or_else(stopped)?;
        Ok(EventSubscription {
            rx: sender.subscribe(),
            metrics: self.metrics.clone(),
            ingress: self.ingress_tx.clone(),
        })
    }

    async fn submit(&self, msg: CoreMsg) -> CeResult<()> {
        self.submit_or_return(msg).await.map_err(|(e, _)| e)
    }

    /// `submit`, handing the message back when it was not queued (it may
    /// own something the caller must get back, such as a writer).
    async fn submit_or_return(&self, msg: CoreMsg) -> Result<(), (CeError, Box<CoreMsg>)> {
        let rejected = |metrics: &Metrics| {
            Metrics::inc(&metrics.commands_rejected, 1);
            metrics.command_saturated.store(true, Ordering::Release);
            CeError::new(
                ErrorCategory::QueueSaturated,
                "queue.saturated",
                "command queue is full",
            )
            .with_context("queue", QueueKind::Command.to_string())
            .with_context("capacity", self.cmd_tx.max_capacity().to_string())
        };
        match self.admission.wait() {
            None => match self.cmd_tx.try_send(msg) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(msg)) => {
                    return Err((rejected(&self.metrics), Box::new(msg)));
                }
                Err(mpsc::error::TrySendError::Closed(msg)) => {
                    return Err((stopped(), Box::new(msg)));
                }
            },
            Some(wait) => match tokio::time::timeout(wait, self.cmd_tx.reserve()).await {
                Ok(Ok(permit)) => permit.send(msg),
                Ok(Err(_)) => return Err((stopped(), Box::new(msg))),
                Err(_) => return Err((rejected(&self.metrics), Box::new(msg))),
            },
        }
        Metrics::inc(&self.metrics.commands_accepted, 1);
        Ok(())
    }

    /// Execute a command with a fresh correlation id.
    pub async fn execute(&self, command: Command) -> CeResult<CommandOutcome> {
        let correlation = CorrelationId::generate(self.ids.as_ref());
        self.execute_correlated(command, correlation).await
    }

    /// Execute a command under a caller-supplied correlation id, which is
    /// carried into every event the command causes.
    pub async fn execute_correlated(
        &self,
        command: Command,
        correlation_id: CorrelationId,
    ) -> CeResult<CommandOutcome> {
        command.validate()?;
        let (reply, rx) = oneshot::channel();
        let envelope = CommandEnvelope {
            id: CommandId::generate(self.ids.as_ref()),
            correlation_id,
            command,
        };
        self.submit(CoreMsg::Command { envelope, reply }).await?;
        rx.await.map_err(|_| stopped())?
    }

    /// Register a module. Only its descriptor is read; it is instantiated
    /// when the runtime starts. Allowed only before [`Engine::start`].
    pub async fn register_module(&self, factory: impl ModuleFactory) -> CeResult<ModuleDescriptor> {
        let (reply, rx) = oneshot::channel();
        self.submit(CoreMsg::Register {
            factory: Arc::new(factory),
            reply,
        })
        .await?;
        rx.await.map_err(|_| stopped())?
    }

    /// Resolve dependencies, then initialize and start every module.
    /// Returns the number of running modules.
    pub async fn start(&self) -> CeResult<u32> {
        match self.execute(Command::Start).await? {
            CommandOutcome::Started { modules } => Ok(modules),
            other => Err(unexpected(&other)),
        }
    }

    /// Every registered capability.
    pub async fn capabilities(&self) -> CeResult<Vec<CapabilityInfo>> {
        self.list_capabilities(None, None).await
    }

    /// Providers of `capability` whose version matches `version`.
    pub async fn find_capability(
        &self,
        capability: &CapabilityId,
        version: &VersionReq,
    ) -> CeResult<Vec<CapabilityInfo>> {
        self.list_capabilities(Some(capability.clone()), Some(version.clone()))
            .await
    }

    async fn list_capabilities(
        &self,
        capability: Option<CapabilityId>,
        version: Option<VersionReq>,
    ) -> CeResult<Vec<CapabilityInfo>> {
        match self
            .execute(Command::ListCapabilities {
                capability,
                version,
            })
            .await?
        {
            CommandOutcome::Capabilities { capabilities } => Ok(capabilities),
            other => Err(unexpected(&other)),
        }
    }

    /// Open a session. Its correlation id is the command's correlation id.
    pub async fn create_session(&self, config: SessionConfig) -> CeResult<SessionInfo> {
        match self.execute(Command::CreateSession { config }).await? {
            CommandOutcome::SessionCreated { session } => Ok(session),
            other => Err(unexpected(&other)),
        }
    }

    /// Close a session.
    pub async fn close_session(&self, session_id: SessionId) -> CeResult<SessionInfo> {
        match self.execute(Command::CloseSession { session_id }).await? {
            CommandOutcome::SessionClosed { session } => Ok(session),
            other => Err(unexpected(&other)),
        }
    }

    /// Probe every module and report runtime health.
    pub async fn health(&self) -> CeResult<RuntimeHealth> {
        match self.execute(Command::QueryHealth).await? {
            CommandOutcome::Health { health } => Ok(health),
            other => Err(unexpected(&other)),
        }
    }

    // ------------------------------------------------------------ audio

    /// Re-enumerate audio devices and return the catalog. Device changes
    /// since the last enumeration are published as audio events.
    pub async fn audio_devices(&self) -> CeResult<DeviceCatalog> {
        match self.execute(Command::ListAudioDevices).await? {
            CommandOutcome::AudioDevices { catalog } => Ok(catalog),
            other => Err(unexpected(&other)),
        }
    }

    /// Record a consent decision for a session. Revoking capture consent
    /// stops capture immediately and releases the session's capture devices.
    pub async fn update_consent(
        &self,
        session_id: SessionId,
        purpose: ConsentPurpose,
        state: ConsentState,
    ) -> CeResult<SessionInfo> {
        match self
            .execute(Command::UpdateConsent {
                session_id,
                purpose,
                state,
            })
            .await?
        {
            CommandOutcome::ConsentUpdated { session } => Ok(session),
            other => Err(unexpected(&other)),
        }
    }

    async fn open_audio(
        &self,
        session_id: SessionId,
        request: StreamRequest,
    ) -> CeResult<StreamEndpoint> {
        let (reply, rx) = oneshot::channel();
        self.submit(CoreMsg::OpenAudio {
            session_id,
            request,
            reply,
        })
        .await?;
        rx.await.map_err(|_| stopped())?.map(|o| o.endpoint)
    }

    /// Open (not start) a capture stream in a session. Requires capture
    /// consent on the session and platform permission. The returned reader
    /// carries the stream's resolved format in `info()`.
    pub async fn open_capture(
        &self,
        session_id: SessionId,
        request: StreamRequest,
    ) -> CeResult<CaptureReader> {
        if request.direction != AudioDirection::Capture {
            return Err(CeError::invalid_input(
                "audio.direction_mismatch",
                "open_capture needs a capture request",
            ));
        }
        match self.open_audio(session_id, request).await? {
            StreamEndpoint::Capture(reader) => Ok(reader),
            StreamEndpoint::Playback(_) => Err(CeError::internal(
                "audio.endpoint_mismatch",
                "runtime returned a playback endpoint",
            )),
        }
    }

    /// Open (not start) a playback stream in a session.
    pub async fn open_playback(
        &self,
        session_id: SessionId,
        request: StreamRequest,
    ) -> CeResult<PlaybackWriter> {
        if request.direction != AudioDirection::Playback {
            return Err(CeError::invalid_input(
                "audio.direction_mismatch",
                "open_playback needs a playback request",
            ));
        }
        match self.open_audio(session_id, request).await? {
            StreamEndpoint::Playback(writer) => Ok(writer),
            StreamEndpoint::Capture(_) => Err(CeError::internal(
                "audio.endpoint_mismatch",
                "runtime returned a capture endpoint",
            )),
        }
    }

    async fn audio_command(&self, command: Command) -> CeResult<AudioStreamStatus> {
        match self.execute(command).await? {
            CommandOutcome::AudioStream { status } => Ok(status),
            other => Err(unexpected(&other)),
        }
    }

    /// Start (or restart) an open or stopped stream.
    pub async fn start_audio(&self, stream_id: AudioStreamId) -> CeResult<AudioStreamStatus> {
        self.audio_command(Command::StartAudioStream { stream_id })
            .await
    }

    /// Stop a running stream, keeping its device.
    pub async fn stop_audio(&self, stream_id: AudioStreamId) -> CeResult<AudioStreamStatus> {
        self.audio_command(Command::StopAudioStream { stream_id })
            .await
    }

    /// Close a stream and release its device; returns the final status.
    pub async fn close_audio(&self, stream_id: AudioStreamId) -> CeResult<AudioStreamStatus> {
        self.audio_command(Command::CloseAudioStream { stream_id })
            .await
    }

    /// Every audio stream that is not closed.
    pub async fn audio_streams(&self) -> CeResult<Vec<AudioStreamStatus>> {
        match self.execute(Command::ListAudioStreams).await? {
            CommandOutcome::AudioStreams { streams } => Ok(streams),
            other => Err(unexpected(&other)),
        }
    }

    async fn analysis_command(&self, command: Command) -> CeResult<AnalysisStatus> {
        match self.execute(command).await? {
            CommandOutcome::Analysis { status } => Ok(status),
            other => Err(unexpected(&other)),
        }
    }

    /// Start audio analysis (Phase 3) on a capture stream with the engine's
    /// configured detector. `config` overrides `EngineConfig::analysis`.
    /// Results arrive as `EventPayload::Analysis` events on the stream's
    /// session. Analysis never delays capture: when it falls behind, its
    /// own copy of the audio is dropped and reported as a discontinuity.
    pub async fn start_analysis(
        &self,
        stream_id: AudioStreamId,
        config: Option<AnalysisConfig>,
    ) -> CeResult<AnalysisStatus> {
        self.analysis_command(Command::StartAnalysis { stream_id, config })
            .await
    }

    /// Start analysis with a caller-supplied voice-activity detector (a
    /// replaceable adapter implementing [`audio_intel::VoiceActivityDetector`]).
    pub async fn start_analysis_with(
        &self,
        stream_id: AudioStreamId,
        config: Option<AnalysisConfig>,
        detector: Box<dyn audio_intel::VoiceActivityDetector>,
    ) -> CeResult<AnalysisStatus> {
        let (reply, rx) = oneshot::channel();
        self.submit(CoreMsg::StartAnalysisWith {
            stream_id,
            config,
            detector,
            reply,
        })
        .await?;
        match rx.await.map_err(|_| stopped())?? {
            CommandOutcome::Analysis { status } => Ok(status),
            other => Err(unexpected(&other)),
        }
    }

    /// Stop analysis on a stream; returns its final status.
    pub async fn stop_analysis(&self, stream_id: AudioStreamId) -> CeResult<AnalysisStatus> {
        self.analysis_command(Command::StopAnalysis { stream_id })
            .await
    }

    /// Current (or final) analysis status of a stream.
    pub async fn analysis_status(&self, stream_id: AudioStreamId) -> CeResult<AnalysisStatus> {
        self.analysis_command(Command::QueryAnalysis { stream_id })
            .await
    }

    async fn recognition_command(&self, command: Command) -> CeResult<RecognitionStatus> {
        match self.execute(command).await? {
            CommandOutcome::Recognition { status } => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// Start speech recognition (Phase 4) on a capture stream with a
    /// registered adapter. `config` overrides `EngineConfig::speech`.
    /// Results arrive as `EventPayload::Speech` events on the stream's
    /// session: revisioned transcripts (`Content`) and language
    /// observations (`Personal`). With `ActivityHints` (the default) a
    /// Phase 3 analysis must be running on the stream. Recognition never
    /// delays capture: its own copy of the audio is dropped when it falls
    /// behind, and reported as a discontinuity.
    pub async fn start_recognition(
        &self,
        stream_id: AudioStreamId,
        config: Option<RecognitionConfig>,
    ) -> CeResult<RecognitionStatus> {
        self.recognition_command(Command::StartRecognition { stream_id, config })
            .await
    }

    /// Stop recognition; the open utterance is finalized. Returns the final
    /// status.
    pub async fn stop_recognition(&self, stream_id: AudioStreamId) -> CeResult<RecognitionStatus> {
        self.recognition_command(Command::StopRecognition { stream_id })
            .await
    }

    /// Cancel the open utterance and reset the recognizer; recognition
    /// continues with the next audio.
    pub async fn reset_recognition(&self, stream_id: AudioStreamId) -> CeResult<RecognitionStatus> {
        self.recognition_command(Command::ResetRecognition { stream_id })
            .await
    }

    /// Current (or final) recognition status.
    pub async fn recognition_status(
        &self,
        stream_id: AudioStreamId,
    ) -> CeResult<RecognitionStatus> {
        self.recognition_command(Command::QueryRecognition { stream_id })
            .await
    }

    /// Capabilities of the registered adapters (no model is loaded).
    pub async fn recognizers(&self) -> CeResult<Vec<AsrCapabilities>> {
        match self.execute(Command::ListRecognizers).await? {
            CommandOutcome::Recognizers { adapters } => Ok(adapters),
            other => Err(unexpected(&other)),
        }
    }

    async fn semantic_command(&self, command: Command) -> CeResult<SemanticStatus> {
        match self.execute(command).await? {
            CommandOutcome::Semantics { status } => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// Start semantic interpretation (Phase 5) of a capture stream's
    /// transcripts. `config` overrides `EngineConfig::semantic`. Results
    /// arrive as `EventPayload::Semantic` events on the stream's session:
    /// observations (`Content`) that reference transcript revisions and
    /// spans, and context/lifecycle events (`Operational`). Works with a
    /// recognition started before or after; ends (draining) when the
    /// stream's recognition stops.
    pub async fn start_semantics(
        &self,
        stream_id: AudioStreamId,
        config: Option<SemanticConfig>,
    ) -> CeResult<SemanticStatus> {
        self.semantic_command(Command::StartSemantics { stream_id, config })
            .await
    }

    /// Stop semantic interpretation (queued revisions are discarded).
    pub async fn stop_semantics(&self, stream_id: AudioStreamId) -> CeResult<SemanticStatus> {
        self.semantic_command(Command::StopSemantics { stream_id })
            .await
    }

    /// Clear the stream's semantic context.
    pub async fn reset_semantic_context(
        &self,
        stream_id: AudioStreamId,
    ) -> CeResult<SemanticStatus> {
        self.semantic_command(Command::ResetSemanticContext { stream_id })
            .await
    }

    /// Record that the user confirmed an observation (it is re-emitted as a
    /// `UserConfirmedFact`, change `Confirmed`).
    pub async fn confirm_observation(
        &self,
        stream_id: AudioStreamId,
        observation: ObservationId,
    ) -> CeResult<SemanticStatus> {
        self.semantic_command(Command::ConfirmObservation {
            stream_id,
            observation,
        })
        .await
    }

    /// Current (or final) semantic status.
    pub async fn semantic_status(&self, stream_id: AudioStreamId) -> CeResult<SemanticStatus> {
        self.semantic_command(Command::QuerySemantics { stream_id })
            .await
    }

    /// Capabilities of the registered semantic adapters.
    pub async fn semantic_adapters(&self) -> CeResult<Vec<SemanticCapabilities>> {
        match self.execute(Command::ListSemanticAdapters).await? {
            CommandOutcome::SemanticAdapters { adapters } => Ok(adapters),
            other => Err(unexpected(&other)),
        }
    }

    async fn translation_command(&self, command: Command) -> CeResult<TranslationStatus> {
        match self.execute(command).await? {
            CommandOutcome::Translation { status } => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// Start translating (Phase 6) a capture stream's transcripts.
    /// `config` overrides `EngineConfig::translation` and must name a
    /// target language. Results arrive as `EventPayload::Translation` on the
    /// stream's session; they are derived from, and never modify, the
    /// transcript. A translation is not an instruction to act on.
    pub async fn start_translation(
        &self,
        stream_id: AudioStreamId,
        config: Option<TranslationConfig>,
    ) -> CeResult<TranslationStatus> {
        self.translation_command(Command::StartTranslation { stream_id, config })
            .await
    }

    /// Stop translating: queued inputs are discarded and results of
    /// unfinished utterances withdrawn.
    pub async fn stop_translation(&self, stream_id: AudioStreamId) -> CeResult<TranslationStatus> {
        self.translation_command(Command::StopTranslation { stream_id })
            .await
    }

    /// Reset translation: pending work is discarded and open results
    /// withdrawn; translation continues.
    pub async fn reset_translation(&self, stream_id: AudioStreamId) -> CeResult<TranslationStatus> {
        self.translation_command(Command::ResetTranslation { stream_id })
            .await
    }

    /// Current (or final) translation status.
    pub async fn translation_status(
        &self,
        stream_id: AudioStreamId,
    ) -> CeResult<TranslationStatus> {
        self.translation_command(Command::QueryTranslation { stream_id })
            .await
    }

    /// Capabilities of the registered translation adapters (no model is
    /// loaded).
    pub async fn translation_adapters(&self) -> CeResult<Vec<TranslationCapabilities>> {
        match self.execute(Command::ListTranslationAdapters).await? {
            CommandOutcome::TranslationAdapters { adapters } => Ok(adapters),
            other => Err(unexpected(&other)),
        }
    }

    async fn pipeline_command(&self, command: Command) -> CeResult<PipelineStatus> {
        match self.execute(command).await? {
            CommandOutcome::Pipeline { status } => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// Validate and start a pipeline (Phase 7) on a capture stream: its
    /// stages start in dependency order; a required stage that cannot start
    /// rolls the others back and fails the call; an optional one leaves the
    /// pipeline `degraded` (reported). Orchestration events arrive as
    /// `EventPayload::Orchestration` (operational; no content).
    pub async fn start_pipeline(
        &self,
        stream_id: AudioStreamId,
        spec: PipelineSpec,
    ) -> CeResult<PipelineStatus> {
        self.pipeline_command(Command::StartPipeline { stream_id, spec })
            .await
    }

    /// Stop a pipeline with its stop mode (`drain` or `cancel`); per-stage
    /// outcomes are reported.
    pub async fn stop_pipeline(&self, stream_id: AudioStreamId) -> CeResult<PipelineStatus> {
        self.pipeline_command(Command::StopPipeline { stream_id })
            .await
    }

    /// Reset a pipeline's running stages in dependency order (identifiers
    /// continue).
    pub async fn reset_pipeline(&self, stream_id: AudioStreamId) -> CeResult<PipelineStatus> {
        self.pipeline_command(Command::ResetPipeline { stream_id })
            .await
    }

    /// Stop (if running) and start again with a new epoch and new worker
    /// generations; outputs of the previous workers are rejected. `spec`
    /// replaces the stored specification when given.
    pub async fn restart_pipeline(
        &self,
        stream_id: AudioStreamId,
        spec: Option<PipelineSpec>,
    ) -> CeResult<PipelineStatus> {
        self.pipeline_command(Command::RestartPipeline { stream_id, spec })
            .await
    }

    /// Current (or final) pipeline status.
    pub async fn pipeline_status(&self, stream_id: AudioStreamId) -> CeResult<PipelineStatus> {
        self.pipeline_command(Command::QueryPipeline { stream_id })
            .await
    }

    async fn conversation_command(&self, command: Command) -> CeResult<ConversationStatus> {
        match self.execute(command).await? {
            CommandOutcome::Conversation { status } => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// Start assembling the session's transcripts into a multi-speaker
    /// conversation (Phase 10, ADR-0036): speaker segments, turns and
    /// overlaps arrive as `EventPayload::Conversation`, each carrying the
    /// transcript event that caused it. Attribution comes only from stream
    /// bindings in `config`, host or user assertions and provider evidence;
    /// without evidence a segment is explicitly unknown. No audio is
    /// analysed and no voice is identified.
    pub async fn start_conversation(
        &self,
        session_id: SessionId,
        config: Option<ConversationConfig>,
    ) -> CeResult<ConversationStatus> {
        self.conversation_command(Command::StartConversation { session_id, config })
            .await
    }

    /// Stop the conversation: open utterances are cancelled and open turns
    /// end; the final status is kept for queries.
    pub async fn stop_conversation(&self, session_id: SessionId) -> CeResult<ConversationStatus> {
        self.conversation_command(Command::StopConversation { session_id })
            .await
    }

    /// Discard the conversation's state and start a new generation (ids
    /// keep increasing; the stream bindings stay).
    pub async fn reset_conversation(&self, session_id: SessionId) -> CeResult<ConversationStatus> {
        self.conversation_command(Command::ResetConversation { session_id })
            .await
    }

    /// Current (or final) conversation status.
    pub async fn conversation_status(&self, session_id: SessionId) -> CeResult<ConversationStatus> {
        self.conversation_command(Command::QueryConversation { session_id })
            .await
    }

    /// Declare who speaks (on one stream or all) from a time on; affected
    /// segments are re-attributed with an explicit correction.
    pub async fn assert_speaker(
        &self,
        session_id: SessionId,
        assertion: SpeakerAssertion,
    ) -> CeResult<ConversationStatus> {
        self.conversation_command(Command::AssertSpeaker {
            session_id,
            assertion,
        })
        .await
    }

    /// Submit speaker evidence from an external provider (late evidence
    /// re-attributes, with a correction). The engine stores the provider's
    /// label and score as given; it does not verify them.
    pub async fn submit_speaker_evidence(
        &self,
        session_id: SessionId,
        evidence: ProviderEvidence,
    ) -> CeResult<ConversationStatus> {
        self.conversation_command(Command::SubmitSpeakerEvidence {
            session_id,
            evidence: Box::new(evidence),
        })
        .await
    }

    /// Correct the conversation (reassign, merge, split, retire, relabel).
    pub async fn correct_conversation(
        &self,
        session_id: SessionId,
        correction: ConversationCorrection,
    ) -> CeResult<ConversationStatus> {
        self.conversation_command(Command::CorrectConversation {
            session_id,
            correction,
        })
        .await
    }

    async fn memory_command(&self, command: Command) -> CeResult<MemoryOutcome> {
        match self.execute(command).await? {
            CommandOutcome::Memory { result } => Ok(*result),
            other => Err(unexpected(&other)),
        }
    }

    /// Start recording the session's communication memory (Phase 11,
    /// ADR-0037). Needs granted `Retention` consent, a session retention
    /// other than `Ephemeral`, and a policy whose retention does not outlast
    /// the session's. Records are kept in process memory only; they are
    /// erased when consent is withdrawn, the session closes or the engine
    /// shuts down. Memory events arrive as `EventPayload::Memory`.
    pub async fn start_memory(
        &self,
        session_id: SessionId,
        policy: MemoryPolicy,
    ) -> CeResult<MemoryStatus> {
        match self
            .memory_command(Command::StartMemory {
                session_id,
                policy: Box::new(policy),
            })
            .await?
        {
            MemoryOutcome::Status(s) => Ok(*s),
            other => Err(unexpected_memory(&other)),
        }
    }

    /// Stop recording; what was recorded stays retrievable until erased.
    pub async fn stop_memory(&self, session_id: SessionId) -> CeResult<MemoryStatus> {
        match self
            .memory_command(Command::StopMemory { session_id })
            .await?
        {
            MemoryOutcome::Status(s) => Ok(*s),
            other => Err(unexpected_memory(&other)),
        }
    }

    /// The session's memory record.
    pub async fn memory_status(&self, session_id: SessionId) -> CeResult<MemoryStatus> {
        match self
            .memory_command(Command::QueryMemory { session_id })
            .await?
        {
            MemoryOutcome::Status(s) => Ok(*s),
            other => Err(unexpected_memory(&other)),
        }
    }

    /// Read the session's timeline by time and type.
    pub async fn query_timeline(
        &self,
        session_id: SessionId,
        query: TimelineQuery,
    ) -> CeResult<TimelinePage> {
        match self
            .memory_command(Command::QueryTimeline {
                session_id,
                query: Box::new(query),
            })
            .await?
        {
            MemoryOutcome::Page(p) => Ok(*p),
            other => Err(unexpected_memory(&other)),
        }
    }

    async fn cursor_command(&self, command: Command) -> CeResult<ReplayCursor> {
        match self.memory_command(command).await? {
            MemoryOutcome::Cursor(c) => Ok(*c),
            other => Err(unexpected_memory(&other)),
        }
    }

    /// Open a REWIND cursor.
    pub async fn open_rewind(
        &self,
        session_id: SessionId,
        request: RewindRequest,
    ) -> CeResult<ReplayCursor> {
        self.cursor_command(Command::OpenRewind {
            session_id,
            request,
        })
        .await
    }

    /// Move a REWIND cursor.
    pub async fn seek_rewind(
        &self,
        session_id: SessionId,
        cursor: CursorId,
        position: MonotonicTime,
    ) -> CeResult<ReplayCursor> {
        self.cursor_command(Command::SeekRewind {
            session_id,
            cursor,
            position,
        })
        .await
    }

    /// Advance a REWIND cursor by one window.
    pub async fn step_rewind(
        &self,
        session_id: SessionId,
        cursor: CursorId,
        step: StepRequest,
    ) -> CeResult<ReplayWindow> {
        match self
            .memory_command(Command::StepRewind {
                session_id,
                cursor,
                step,
            })
            .await?
        {
            MemoryOutcome::Window(w) => Ok(*w),
            other => Err(unexpected_memory(&other)),
        }
    }

    /// Close a REWIND cursor.
    pub async fn close_rewind(
        &self,
        session_id: SessionId,
        cursor: CursorId,
    ) -> CeResult<ReplayCursor> {
        self.cursor_command(Command::CloseRewind { session_id, cursor })
            .await
    }

    /// Stop and erase the session's memory; the report is verified.
    pub async fn erase_memory(&self, session_id: SessionId) -> CeResult<MemoryErasure> {
        match self
            .memory_command(Command::EraseMemory { session_id })
            .await?
        {
            MemoryOutcome::Erased(r) => Ok(r),
            other => Err(unexpected_memory(&other)),
        }
    }

    /// Set (or, with `None`, clear) the route policy of one session, or
    /// the default for every session (`session_id: None`), and return the
    /// policy now in force (Phase 12, ADR-0038). A session's policy can
    /// tighten the default's privacy rules and bounds, never loosen them.
    ///
    /// Without a policy the engine selects adapters as before Phase 12.
    /// With one, every later start of a recognition or translation is
    /// decided by the router (`EventPayload::Route`); workers that already
    /// run are not changed. Circuit, retry and budget values have no
    /// default: what the policy leaves out is not applied.
    pub async fn set_route_policy(
        &self,
        session_id: Option<SessionId>,
        policy: Option<RoutePolicy>,
    ) -> CeResult<Option<RoutePolicy>> {
        let command = Command::SetRoutePolicy {
            session_id,
            policy: policy.map(Box::new),
        };
        match self.execute(command).await? {
            CommandOutcome::RoutePolicy { policy } => Ok(policy.map(|p| *p)),
            other => Err(unexpected(&other)),
        }
    }

    /// A session's routing: policy in force, adapters, circuits, recent
    /// decisions, resource snapshot and counters.
    pub async fn route_status(&self, session_id: SessionId) -> CeResult<RouteStatus> {
        match self.execute(Command::QueryRoutes { session_id }).await? {
            CommandOutcome::Routes { status } => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// Every registered recognizer, translation adapter, semantic adapter
    /// and synthesizer as the router describes it, from the adapters' own
    /// declarations; no model is loaded.
    pub async fn capability_descriptors(
        &self,
    ) -> CeResult<Vec<ce_core::route::CapabilityDescriptor>> {
        match self.execute(Command::ListRouteCapabilities).await? {
            CommandOutcome::RouteCapabilities { descriptors } => Ok(descriptors),
            other => Err(unexpected(&other)),
        }
    }

    async fn modality_command(&self, command: Command) -> CeResult<ModalityOutcome> {
        match self.execute(command).await? {
            CommandOutcome::Modality { result } => Ok(*result),
            other => Err(unexpected(&other)),
        }
    }

    async fn modality_status_command(&self, command: Command) -> CeResult<ModalityStatus> {
        match self.modality_command(command).await? {
            ModalityOutcome::Status(status) => Ok(*status),
            other => Err(unexpected_modality(&other)),
        }
    }

    async fn modality_source_command(&self, command: Command) -> CeResult<SourceStatus> {
        match self.modality_command(command).await? {
            ModalityOutcome::Source(status) => Ok(*status),
            other => Err(unexpected_modality(&other)),
        }
    }

    /// Start the session's modalities under an explicit policy (Phase 13,
    /// ADR-0039). Only the modalities the policy enables run. Audio needs an
    /// audio backend; its permission is derived from `Capture` consent and
    /// the platform permission, so it always agrees with the capture gate.
    /// Visual permissions are reported by the host
    /// ([`Engine::report_modality_permission`]) and start unknown, so no
    /// frame is accepted before both sides are granted. Modality events
    /// arrive as `EventPayload::Modality`; nothing is persisted.
    pub async fn start_modalities(
        &self,
        session_id: SessionId,
        policy: ModalityPolicy,
    ) -> CeResult<ModalityStatus> {
        self.modality_status_command(Command::StartModalities {
            session_id,
            policy: Box::new(policy),
        })
        .await
    }

    /// Stop the session's modalities and release every frame they held.
    pub async fn stop_modalities(&self, session_id: SessionId) -> CeResult<ModalityStatus> {
        self.modality_status_command(Command::StopModalities { session_id })
            .await
    }

    /// The session's modalities: health, permissions, devices, sources,
    /// captions and limits.
    pub async fn modality_status(&self, session_id: SessionId) -> CeResult<ModalityStatus> {
        self.modality_status_command(Command::QueryModalities { session_id })
            .await
    }

    /// Register a visual or OCR source the host captures from. The engine
    /// never opens a camera or a screen itself.
    pub async fn register_modality_source(
        &self,
        session_id: SessionId,
        source: SourceSpec,
    ) -> CeResult<SourceStatus> {
        self.modality_source_command(Command::RegisterModalitySource {
            session_id,
            source: Box::new(source),
        })
        .await
    }

    /// Report a source's lifecycle (connected, disconnected or failed).
    /// A source that is not connected accepts no input and its held frames
    /// are released.
    pub async fn set_modality_source_state(
        &self,
        session_id: SessionId,
        source: SourceId,
        state: SourceState,
    ) -> CeResult<SourceStatus> {
        self.modality_source_command(Command::SetModalitySourceState {
            session_id,
            source,
            state,
        })
        .await
    }

    /// Report the user or platform side of a non-audio modality's
    /// permission, for the session or one source. Audio permission is
    /// derived and cannot be reported (`modality.derived_permission`).
    pub async fn report_modality_permission(
        &self,
        session_id: SessionId,
        report: PermissionReport,
    ) -> CeResult<ModalityStatus> {
        self.modality_status_command(Command::ReportModalityPermission { session_id, report })
            .await
    }

    /// Submit one frame or OCR result from a registered source:
    /// `Accepted` with the normalized observation, or `Duplicate` when the
    /// same source sequence was already applied.
    pub async fn submit_modality(
        &self,
        session_id: SessionId,
        input: ModalityInput,
    ) -> CeResult<ModalityOutcome> {
        self.modality_command(Command::SubmitModality {
            session_id,
            input: Box::new(input),
        })
        .await
    }

    /// Negotiate a capture format for a device in the session's modality
    /// view, with the Phase 2 negotiation; nothing is opened.
    pub async fn negotiate_device_format(
        &self,
        session_id: SessionId,
        device: ScopedDeviceId,
        preference: FormatPreference,
        channel_mode: ChannelMode,
    ) -> CeResult<ResolvedFormat> {
        match self
            .modality_command(Command::NegotiateDeviceFormat {
                session_id,
                device,
                preference,
                channel_mode,
            })
            .await?
        {
            ModalityOutcome::Format(format) => Ok(*format),
            other => Err(unexpected_modality(&other)),
        }
    }

    /// **Test only** (feature `test-hooks`): from now on, keep a clone of
    /// every translation worker's own signal sender so tests can inject
    /// through a replaced worker's real forwarder (Phase 7 audit AUD-03).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub async fn test_retain_translation_senders(&self) -> CeResult<()> {
        self.submit(CoreMsg::Test(
            runtime::core::TestHook::RetainTranslationSenders,
        ))
        .await
    }

    /// **Test only** (feature `test-hooks`): send `event` as the translation
    /// worker of `generation` on `stream` (through its retained sender, its
    /// forwarder and the core's admission). Returns once it is queued.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub async fn test_inject_translation(
        &self,
        stream: AudioStreamId,
        generation: u64,
        event: ce_core::translation::TranslationEvent,
    ) -> CeResult<()> {
        let (reply, rx) = oneshot::channel();
        self.submit(CoreMsg::Test(runtime::core::TestHook::InjectTranslation {
            stream,
            generation,
            event: Box::new(event),
            reply,
        }))
        .await?;
        rx.await.map_err(|_| stopped())?
    }

    async fn speech_output_command(&self, command: Command) -> CeResult<SpeechOutputStatus> {
        match self.execute(command).await? {
            CommandOutcome::SpeechOutput { status } => Ok(*status),
            other => Err(unexpected(&other)),
        }
    }

    /// Start a speech output (Phase 9) on an open playback stream: the
    /// writer moves into the output, which feeds it synthesized speech in
    /// order, paced by what the device has played. Events arrive as
    /// `EventPayload::Delivery` (operational: never text or audio) on the
    /// stream's session. On failure the writer is handed back when it was
    /// not consumed.
    pub async fn start_speech_output(
        &self,
        writer: PlaybackWriter,
        config: Option<SpeechOutputConfig>,
    ) -> Result<SpeechOutputStatus, StartSpeechOutputError> {
        let (reply, rx) = oneshot::channel();
        let msg = CoreMsg::StartSpeechOutput {
            writer: Box::new(writer),
            config,
            reply,
        };
        if let Err((error, msg)) = self.submit_or_return(msg).await {
            // Not queued: the writer is still in the message; hand it back
            // (audit F9-4: `queue.saturated` is retryable).
            let writer = match *msg {
                CoreMsg::StartSpeechOutput { writer, .. } => Some(*writer),
                _ => None,
            };
            return Err(StartSpeechOutputError { error, writer });
        }
        match rx.await {
            Ok(Ok(CommandOutcome::SpeechOutput { status })) => Ok(*status),
            Ok(Ok(other)) => Err(StartSpeechOutputError {
                error: unexpected(&other),
                writer: None,
            }),
            Ok(Err(rejected)) => Err(StartSpeechOutputError {
                error: rejected.error,
                writer: rejected.writer,
            }),
            Err(_) => Err(StartSpeechOutputError {
                error: stopped(),
                writer: None,
            }),
        }
    }

    /// Ask a speech output to speak `request`. Policy is decided first
    /// (session, consent, remote rules, profile authorization); the
    /// receipt says where the delivery was queued and which deliveries it
    /// corrected.
    pub async fn deliver_speech(
        &self,
        stream_id: AudioStreamId,
        request: SpeechDeliveryRequest,
    ) -> CeResult<DeliveryReceipt> {
        match self
            .execute(Command::DeliverSpeech {
                stream_id,
                request: Box::new(request),
            })
            .await?
        {
            CommandOutcome::DeliveryAccepted { receipt } => Ok(receipt),
            other => Err(unexpected(&other)),
        }
    }

    /// Apply a playback control; returns the status after it. Unsupported
    /// controls fail with `delivery.control_unsupported`.
    pub async fn control_delivery(
        &self,
        stream_id: AudioStreamId,
        control: DeliveryControl,
    ) -> CeResult<SpeechOutputStatus> {
        self.speech_output_command(Command::ControlDelivery { stream_id, control })
            .await
    }

    /// Current (or final) status of a speech output.
    pub async fn speech_output_status(
        &self,
        stream_id: AudioStreamId,
    ) -> CeResult<SpeechOutputStatus> {
        self.speech_output_command(Command::QuerySpeechOutput { stream_id })
            .await
    }

    /// Stop a speech output: live deliveries are cancelled; returns the
    /// final status. The playback stream stays open.
    pub async fn stop_speech_output(
        &self,
        stream_id: AudioStreamId,
    ) -> CeResult<SpeechOutputStatus> {
        self.speech_output_command(Command::StopSpeechOutput { stream_id })
            .await
    }

    /// Capabilities of the registered synthesizers (no model is loaded).
    pub async fn synthesizers(&self) -> CeResult<Vec<SynthesisCapabilities>> {
        match self.execute(Command::ListSynthesizers).await? {
            CommandOutcome::Synthesizers { adapters } => Ok(adapters),
            other => Err(unexpected(&other)),
        }
    }

    /// Current counters (no round trip to the core).
    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Shut down: close sessions, stop modules in reverse dependency order
    /// within the configured timeouts, and wait for the core to exit.
    pub async fn shutdown(mut self) -> CeResult<ShutdownReport> {
        let outcome = self.execute(Command::Shutdown).await;
        if let Some(core) = self.core.take() {
            // The core exits right after replying; a join error here means it
            // panicked, which is a runtime bug worth surfacing.
            core.await.map_err(|e| {
                CeError::internal("runtime.core_panicked", "runtime core task failed")
                    .with_source(e)
            })?;
        }
        match outcome? {
            CommandOutcome::ShutdownCompleted { report } => Ok(report),
            other => Err(unexpected(&other)),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.core.is_some() {
            self.root.cancel();
        }
    }
}

fn unexpected_modality(outcome: &ModalityOutcome) -> CeError {
    CeError::internal(
        "runtime.unexpected_outcome",
        "runtime returned an unexpected modality outcome",
    )
    .with_context("outcome", format!("{outcome:?}"))
}

fn unexpected_memory(outcome: &MemoryOutcome) -> CeError {
    CeError::internal(
        "runtime.unexpected_outcome",
        "runtime returned an unexpected memory outcome",
    )
    .with_context("outcome", format!("{outcome:?}"))
}

/// Erasure of retained data (Phase 11). The engine retains data only in
/// session memory, so a session scope erases that session's memory and a
/// session without memory (never started, already erased, or closed, which
/// erases it) reports nothing erased, verified. Subject scopes are refused:
/// memory is not indexed by data subject.
impl DataErasure for Engine {
    fn erase<'a>(
        &'a self,
        scope: &'a ErasureScope,
    ) -> ce_core::BoxFuture<'a, Result<ErasureReport, CeError>> {
        Box::pin(async move {
            match scope {
                ErasureScope::Subject { .. } => Err(CeError::invalid_input(
                    ce_core::memory::codes::SUBJECT_SCOPE_UNSUPPORTED,
                    "memory is not indexed by data subject",
                )),
                ErasureScope::Session { session_id } => {
                    match self.erase_memory(*session_id).await {
                        Ok(r) => Ok(ErasureReport {
                            items_erased: r.total(),
                            verified: r.verified,
                        }),
                        Err(e)
                            if e.code() == ce_core::memory::codes::NOT_FOUND
                                || e.code() == ce_core::memory::codes::SESSION_NOT_OPEN =>
                        {
                            Ok(ErasureReport {
                                items_erased: 0,
                                verified: true,
                            })
                        }
                        Err(e) => Err(e),
                    }
                }
            }
        })
    }
}

fn unexpected(outcome: &CommandOutcome) -> CeError {
    CeError::internal(
        "runtime.unexpected_outcome",
        "runtime returned an unexpected outcome",
    )
    .with_context("outcome", format!("{outcome:?}"))
}

/// Why [`Engine::start_speech_output`] failed. The playback writer is
/// handed back when the output did not consume it.
#[derive(Debug)]
pub struct StartSpeechOutputError {
    /// The error.
    pub error: CeError,
    /// The writer, when it was not consumed.
    pub writer: Option<PlaybackWriter>,
}

impl std::fmt::Display for StartSpeechOutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for StartSpeechOutputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl From<StartSpeechOutputError> for CeError {
    fn from(e: StartSpeechOutputError) -> Self {
        e.error
    }
}

/// Why [`EventSubscription::recv`] returned no event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionError {
    /// The subscriber fell behind and `missed` events were overwritten. The
    /// subscription remains usable; the next call returns the oldest retained
    /// event.
    Lagged {
        /// Number of events missed.
        missed: u64,
    },
    /// The runtime has shut down and every retained event has been received.
    Closed,
}

/// A stream of event envelopes in sequence order.
#[derive(Debug)]
pub struct EventSubscription {
    rx: broadcast::Receiver<Arc<EventEnvelope>>,
    metrics: Arc<Metrics>,
    ingress: mpsc::Sender<Ingress>,
}

impl EventSubscription {
    fn lagged(&self, missed: u64) -> SubscriptionError {
        Metrics::inc(&self.metrics.events_missed_by_subscribers, missed);
        // Best effort: make the loss visible as an event too. If the ingress
        // queue is full the counter above still records it.
        let _ = self.ingress.try_send(Ingress::SubscriberLagged { missed });
        SubscriptionError::Lagged { missed }
    }

    /// Next event.
    pub async fn recv(&mut self) -> Result<Arc<EventEnvelope>, SubscriptionError> {
        match self.rx.recv().await {
            Ok(event) => Ok(event),
            Err(broadcast::error::RecvError::Lagged(n)) => Err(self.lagged(n)),
            Err(broadcast::error::RecvError::Closed) => Err(SubscriptionError::Closed),
        }
    }

    /// Next event if one is ready.
    pub fn try_recv(&mut self) -> Result<Option<Arc<EventEnvelope>>, SubscriptionError> {
        match self.rx.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(broadcast::error::TryRecvError::Empty) => Ok(None),
            Err(broadcast::error::TryRecvError::Lagged(n)) => Err(self.lagged(n)),
            Err(broadcast::error::TryRecvError::Closed) => Err(SubscriptionError::Closed),
        }
    }
}
