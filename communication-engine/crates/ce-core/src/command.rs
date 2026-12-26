//! Typed runtime commands.
//!
//! Commands are plain, serializable data so that a future transport (FFI,
//! IPC, SDK) can carry them unchanged. The runtime pairs each command with a
//! reply channel internally. Module registration is not a command because it
//! carries code (a factory), not data.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::audio::{AudioStreamStatus, DeviceCatalog};
use crate::capability::CapabilityInfo;
use crate::error::{CeError, ErrorReport};
use crate::event::StopReason;
use crate::health::RuntimeHealth;
use crate::ids::{AudioStreamId, CapabilityId, CommandId, CorrelationId, ModuleId, SessionId};
use crate::lifecycle::ModuleState;
use crate::privacy::{ConsentPurpose, ConsentState};
use crate::session::{SessionConfig, SessionInfo};
use crate::version::VersionReq;

/// A runtime command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "command")]
#[non_exhaustive]
pub enum Command {
    /// Resolve the module graph, then initialize and start every module.
    Start,
    /// Open a session.
    CreateSession {
        /// Configuration.
        config: SessionConfig,
    },
    /// Close a session.
    CloseSession {
        /// The session.
        session_id: SessionId,
    },
    /// List registered capabilities, optionally filtered.
    ListCapabilities {
        /// Only this capability.
        capability: Option<CapabilityId>,
        /// Only versions matching this requirement.
        version: Option<VersionReq>,
    },
    /// Report runtime and module health.
    QueryHealth,
    /// Stop everything and release resources.
    Shutdown,
    /// Record a consent decision for a session (Phase 2). Revoking capture
    /// consent stops and closes the session's capture streams.
    UpdateConsent {
        /// The session.
        session_id: SessionId,
        /// What the consent is for.
        purpose: ConsentPurpose,
        /// The new state.
        state: ConsentState,
    },
    /// Re-enumerate audio devices and report the catalog (Phase 2).
    ListAudioDevices,
    /// Start (or restart) an open audio stream (Phase 2).
    StartAudioStream {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Stop a running audio stream, keeping its device (Phase 2).
    StopAudioStream {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Close an audio stream and release its device (Phase 2).
    CloseAudioStream {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Report every audio stream that is not yet closed (Phase 2).
    ListAudioStreams,
    /// Start audio analysis on a capture stream (Phase 3). `None` uses the
    /// engine's default analysis configuration.
    StartAnalysis {
        /// The capture stream.
        stream_id: AudioStreamId,
        /// Configuration override.
        config: Option<crate::intel::AnalysisConfig>,
    },
    /// Stop audio analysis on a stream (Phase 3).
    StopAnalysis {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Report the analysis status of a stream (Phase 3).
    QueryAnalysis {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Start speech recognition on a capture stream (Phase 4). `None` uses
    /// the engine's default recognition configuration.
    StartRecognition {
        /// The capture stream.
        stream_id: AudioStreamId,
        /// Configuration override.
        config: Option<crate::speech::RecognitionConfig>,
    },
    /// Stop recognition (the open utterance is finalized) (Phase 4).
    StopRecognition {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Reset recognition: the open utterance is cancelled and the adapter
    /// reset; recognition continues (Phase 4).
    ResetRecognition {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Report the recognition status of a stream (Phase 4).
    QueryRecognition {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// List registered ASR adapters without loading any model (Phase 4).
    ListRecognizers,
    /// Start semantic interpretation of a stream's transcripts (Phase 5).
    /// `None` uses the engine's default semantic configuration.
    StartSemantics {
        /// The capture stream.
        stream_id: AudioStreamId,
        /// Configuration override.
        config: Option<crate::semantic::SemanticConfig>,
    },
    /// Stop semantic interpretation; queued revisions are discarded (Phase 5).
    StopSemantics {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Clear the stream's semantic context (Phase 5).
    ResetSemanticContext {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// The user confirmed an observation (Phase 5): it becomes a
    /// `UserConfirmedFact`.
    ConfirmObservation {
        /// The stream.
        stream_id: AudioStreamId,
        /// The observation.
        observation: crate::semantic::ObservationId,
    },
    /// Report the semantic status of a stream (Phase 5).
    QuerySemantics {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// List registered semantic adapters (Phase 5).
    ListSemanticAdapters,
    /// Start translating a capture stream's transcripts (Phase 6). `None`
    /// uses the engine's default translation configuration.
    StartTranslation {
        /// The stream.
        stream_id: AudioStreamId,
        /// Configuration override.
        config: Option<crate::translation::TranslationConfig>,
    },
    /// Stop translating (queued inputs are discarded; results of
    /// unfinished utterances are withdrawn) (Phase 6).
    StopTranslation {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Reset translation: pending work is discarded and current results of
    /// unfinished utterances are withdrawn; translation continues (Phase 6).
    ResetTranslation {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Report the translation status of a stream (Phase 6).
    QueryTranslation {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// List registered translation adapters without loading any model (Phase 6).
    ListTranslationAdapters,
    /// Validate and start a pipeline on a capture stream (Phase 7).
    StartPipeline {
        /// The stream.
        stream_id: AudioStreamId,
        /// Specification.
        spec: crate::orchestration::PipelineSpec,
    },
    /// Stop a pipeline with its stop mode (Phase 7).
    StopPipeline {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Reset a pipeline's stages in dependency order (Phase 7).
    ResetPipeline {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Stop and start a pipeline again with a new epoch; `spec` replaces the
    /// stored one when given (Phase 7).
    RestartPipeline {
        /// The stream.
        stream_id: AudioStreamId,
        /// Replacement specification.
        spec: Option<crate::orchestration::PipelineSpec>,
    },
    /// Report a pipeline's status (Phase 7).
    QueryPipeline {
        /// The stream.
        stream_id: AudioStreamId,
    },
    /// Speak text on a speech output (Phase 9). The request text is
    /// content and never appears in events.
    DeliverSpeech {
        /// The output's playback stream.
        stream_id: AudioStreamId,
        /// The request.
        request: Box<crate::delivery::SpeechDeliveryRequest>,
    },
    /// Apply a playback control to a speech output (Phase 9).
    ControlDelivery {
        /// The output's playback stream.
        stream_id: AudioStreamId,
        /// The control.
        control: crate::delivery::DeliveryControl,
    },
    /// Report a speech output's status (Phase 9).
    QuerySpeechOutput {
        /// The output's playback stream.
        stream_id: AudioStreamId,
    },
    /// Stop a speech output: its deliveries are cancelled; the stream stays
    /// open (Phase 9).
    StopSpeechOutput {
        /// The output's playback stream.
        stream_id: AudioStreamId,
    },
    /// List registered synthesizer adapters without loading any model
    /// (Phase 9).
    ListSynthesizers,
    /// Start assembling the session's conversation (Phase 10).
    StartConversation {
        /// Session.
        session_id: SessionId,
        /// Configuration (defaults when absent).
        config: Option<crate::conversation::ConversationConfig>,
    },
    /// Stop the session's conversation (Phase 10).
    StopConversation {
        /// Session.
        session_id: SessionId,
    },
    /// Clear the session's conversation state; ids keep increasing
    /// (Phase 10).
    ResetConversation {
        /// Session.
        session_id: SessionId,
    },
    /// Report the session's conversation (Phase 10).
    QueryConversation {
        /// Session.
        session_id: SessionId,
    },
    /// Assert who is speaking (Phase 10).
    AssertSpeaker {
        /// Session.
        session_id: SessionId,
        /// Assertion.
        assertion: crate::conversation::SpeakerAssertion,
    },
    /// Submit normalized provider speaker evidence (Phase 10).
    SubmitSpeakerEvidence {
        /// Session.
        session_id: SessionId,
        /// Evidence.
        evidence: Box<crate::conversation::ProviderEvidence>,
    },
    /// Correct the session's conversation (Phase 10).
    CorrectConversation {
        /// Session.
        session_id: SessionId,
        /// Correction.
        correction: crate::conversation::ConversationCorrection,
    },
    /// Start recording the session's communication memory (Phase 11). Needs
    /// granted `Retention` consent and a finite session retention.
    StartMemory {
        /// Session.
        session_id: SessionId,
        /// Policy (no default: the host states purpose, classes, retention
        /// and what happens when the journal is full).
        policy: Box<crate::memory::MemoryPolicy>,
    },
    /// Stop recording; what was recorded stays retrievable (Phase 11).
    StopMemory {
        /// Session.
        session_id: SessionId,
    },
    /// Report the session's memory (Phase 11).
    QueryMemory {
        /// Session.
        session_id: SessionId,
    },
    /// Read the session's timeline (Phase 11).
    QueryTimeline {
        /// Session.
        session_id: SessionId,
        /// Query.
        query: Box<crate::memory::TimelineQuery>,
    },
    /// Open a REWIND cursor (Phase 11).
    OpenRewind {
        /// Session.
        session_id: SessionId,
        /// Request.
        request: crate::memory::RewindRequest,
    },
    /// Move a REWIND cursor (Phase 11).
    SeekRewind {
        /// Session.
        session_id: SessionId,
        /// Cursor.
        cursor: crate::memory::CursorId,
        /// New position.
        position: crate::time::MonotonicTime,
    },
    /// Advance a REWIND cursor by one window (Phase 11).
    StepRewind {
        /// Session.
        session_id: SessionId,
        /// Cursor.
        cursor: crate::memory::CursorId,
        /// Window.
        step: crate::memory::StepRequest,
    },
    /// Close a REWIND cursor (Phase 11).
    CloseRewind {
        /// Session.
        session_id: SessionId,
        /// Cursor.
        cursor: crate::memory::CursorId,
    },
    /// Stop and erase the session's memory (Phase 11).
    EraseMemory {
        /// Session.
        session_id: SessionId,
    },
    /// Set or clear a route policy (Phase 12).
    SetRoutePolicy {
        /// Session (`None`: the host default for every session).
        session_id: Option<SessionId>,
        /// Policy (`None`: clear it).
        policy: Option<Box<crate::route::RoutePolicy>>,
    },
    /// Report a session's routing (Phase 12).
    QueryRoutes {
        /// Session.
        session_id: SessionId,
    },
    /// List the capability descriptors of every registered adapter without
    /// loading any model (Phase 12).
    ListRouteCapabilities,
    /// Start the session's modalities under an explicit policy (Phase 13).
    StartModalities {
        /// Session.
        session_id: SessionId,
        /// Policy.
        policy: Box<crate::modality::ModalityPolicy>,
    },
    /// Stop the session's modalities (Phase 13).
    StopModalities {
        /// Session.
        session_id: SessionId,
    },
    /// Report the session's modalities (Phase 13).
    QueryModalities {
        /// Session.
        session_id: SessionId,
    },
    /// Register a visual or OCR source (Phase 13).
    RegisterModalitySource {
        /// Session.
        session_id: SessionId,
        /// What it is.
        source: Box<crate::modality::SourceSpec>,
    },
    /// Report a source's lifecycle (Phase 13).
    SetModalitySourceState {
        /// Session.
        session_id: SessionId,
        /// Source.
        source: crate::modality::SourceId,
        /// State.
        state: crate::modality::SourceState,
    },
    /// Report a permission of a modality that captures, other than audio
    /// (Phase 13).
    ReportModalityPermission {
        /// Session.
        session_id: SessionId,
        /// Report.
        report: crate::modality::PermissionReport,
    },
    /// Submit one input from a registered source (Phase 13).
    SubmitModality {
        /// Session.
        session_id: SessionId,
        /// Input.
        input: Box<crate::modality::ModalityInput>,
    },
    /// Negotiate a capture format for a device in the session's view
    /// (Phase 13; the Phase 2 negotiation).
    NegotiateDeviceFormat {
        /// Session.
        session_id: SessionId,
        /// Device.
        device: crate::modality::ScopedDeviceId,
        /// Preference.
        preference: crate::audio::FormatPreference,
        /// Channel handling.
        channel_mode: crate::audio::ChannelMode,
    },
}

impl Command {
    /// Stable command name, safe to log.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Start => "start",
            Command::CreateSession { .. } => "create_session",
            Command::CloseSession { .. } => "close_session",
            Command::ListCapabilities { .. } => "list_capabilities",
            Command::QueryHealth => "query_health",
            Command::Shutdown => "shutdown",
            Command::UpdateConsent { .. } => "update_consent",
            Command::ListAudioDevices => "list_audio_devices",
            Command::StartAudioStream { .. } => "start_audio_stream",
            Command::StopAudioStream { .. } => "stop_audio_stream",
            Command::CloseAudioStream { .. } => "close_audio_stream",
            Command::ListAudioStreams => "list_audio_streams",
            Command::StartAnalysis { .. } => "start_analysis",
            Command::StopAnalysis { .. } => "stop_analysis",
            Command::QueryAnalysis { .. } => "query_analysis",
            Command::StartRecognition { .. } => "start_recognition",
            Command::StopRecognition { .. } => "stop_recognition",
            Command::ResetRecognition { .. } => "reset_recognition",
            Command::QueryRecognition { .. } => "query_recognition",
            Command::ListRecognizers => "list_recognizers",
            Command::StartSemantics { .. } => "start_semantics",
            Command::StopSemantics { .. } => "stop_semantics",
            Command::ResetSemanticContext { .. } => "reset_semantic_context",
            Command::ConfirmObservation { .. } => "confirm_observation",
            Command::QuerySemantics { .. } => "query_semantics",
            Command::ListSemanticAdapters => "list_semantic_adapters",
            Command::StartTranslation { .. } => "start_translation",
            Command::StopTranslation { .. } => "stop_translation",
            Command::ResetTranslation { .. } => "reset_translation",
            Command::QueryTranslation { .. } => "query_translation",
            Command::ListTranslationAdapters => "list_translation_adapters",
            Command::StartPipeline { .. } => "start_pipeline",
            Command::StopPipeline { .. } => "stop_pipeline",
            Command::ResetPipeline { .. } => "reset_pipeline",
            Command::RestartPipeline { .. } => "restart_pipeline",
            Command::QueryPipeline { .. } => "query_pipeline",
            Command::DeliverSpeech { .. } => "deliver_speech",
            Command::ControlDelivery { .. } => "control_delivery",
            Command::QuerySpeechOutput { .. } => "query_speech_output",
            Command::StopSpeechOutput { .. } => "stop_speech_output",
            Command::ListSynthesizers => "list_synthesizers",
            Command::StartConversation { .. } => "start_conversation",
            Command::StopConversation { .. } => "stop_conversation",
            Command::ResetConversation { .. } => "reset_conversation",
            Command::QueryConversation { .. } => "query_conversation",
            Command::AssertSpeaker { .. } => "assert_speaker",
            Command::SubmitSpeakerEvidence { .. } => "submit_speaker_evidence",
            Command::CorrectConversation { .. } => "correct_conversation",
            Command::StartMemory { .. } => "start_memory",
            Command::StopMemory { .. } => "stop_memory",
            Command::QueryMemory { .. } => "query_memory",
            Command::QueryTimeline { .. } => "query_timeline",
            Command::OpenRewind { .. } => "open_rewind",
            Command::SeekRewind { .. } => "seek_rewind",
            Command::StepRewind { .. } => "step_rewind",
            Command::CloseRewind { .. } => "close_rewind",
            Command::EraseMemory { .. } => "erase_memory",
            Command::SetRoutePolicy { .. } => "set_route_policy",
            Command::QueryRoutes { .. } => "query_routes",
            Command::ListRouteCapabilities => "list_route_capabilities",
            Command::StartModalities { .. } => "start_modalities",
            Command::StopModalities { .. } => "stop_modalities",
            Command::QueryModalities { .. } => "query_modalities",
            Command::RegisterModalitySource { .. } => "register_modality_source",
            Command::SetModalitySourceState { .. } => "set_modality_source_state",
            Command::ReportModalityPermission { .. } => "report_modality_permission",
            Command::SubmitModality { .. } => "submit_modality",
            Command::NegotiateDeviceFormat { .. } => "negotiate_device_format",
        }
    }

    /// Validate the command's arguments (state checks happen in the runtime).
    pub fn validate(&self) -> Result<(), CeError> {
        match self {
            Command::CreateSession { config } => config.validate(),
            Command::StartAnalysis {
                config: Some(config),
                ..
            } => config.validate(),
            Command::StartRecognition {
                config: Some(config),
                ..
            } => config.validate(),
            Command::StartSemantics {
                config: Some(config),
                ..
            } => config.validate(),
            Command::StartTranslation {
                config: Some(config),
                ..
            } => config.validate(),
            Command::StartPipeline { spec, .. }
            | Command::RestartPipeline {
                spec: Some(spec), ..
            } => spec.validate(),
            Command::DeliverSpeech { request, .. } => request.validate(),
            Command::StartConversation {
                config: Some(config),
                ..
            } => config.validate(),
            Command::SubmitSpeakerEvidence { evidence, .. } => evidence.validate(),
            Command::StartMemory { policy, .. } => policy.validate(),
            Command::SetRoutePolicy {
                policy: Some(policy),
                ..
            } => policy.validate(),
            Command::StartModalities { policy, .. } => policy.validate(),
            Command::RegisterModalitySource { source, .. } => match &source.capabilities {
                Some(c) => c.validate(),
                None => Ok(()),
            },
            Command::SetModalitySourceState { state, .. } => state.validate(),
            Command::ConfirmObservation { observation, .. }
                if observation.0.is_empty() || observation.0.len() > 128 =>
            {
                Err(CeError::invalid_input(
                    "command.observation_id_invalid",
                    "observation ids are 1..=128 characters",
                ))
            }
            Command::ListCapabilities {
                capability: None,
                version: Some(_),
            } => Err(CeError::invalid_input(
                "command.version_without_capability",
                "a version filter requires a capability filter",
            )),
            _ => Ok(()),
        }
    }
}

/// A command plus its identity and correlation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    /// Command id.
    pub id: CommandId,
    /// Correlation id carried into resulting events.
    pub correlation_id: CorrelationId,
    /// The command.
    pub command: Command,
}

/// Successful command results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
#[non_exhaustive]
pub enum CommandOutcome {
    /// Runtime started.
    Started {
        /// Running modules.
        modules: u32,
    },
    /// Session created.
    SessionCreated {
        /// The session.
        session: SessionInfo,
    },
    /// Session closed.
    SessionClosed {
        /// The session, in its final state.
        session: SessionInfo,
    },
    /// Capability listing.
    Capabilities {
        /// Matching capabilities.
        capabilities: Vec<CapabilityInfo>,
    },
    /// Health report.
    Health {
        /// Report.
        health: RuntimeHealth,
    },
    /// Shutdown completed.
    ShutdownCompleted {
        /// Report.
        report: ShutdownReport,
    },
    /// Consent recorded.
    ConsentUpdated {
        /// The session after the update.
        session: SessionInfo,
    },
    /// Audio device catalog.
    AudioDevices {
        /// Catalog.
        catalog: DeviceCatalog,
    },
    /// Status of one audio stream after a start/stop/close.
    AudioStream {
        /// Status.
        status: AudioStreamStatus,
    },
    /// Every audio stream that is not closed.
    AudioStreams {
        /// Statuses.
        streams: Vec<AudioStreamStatus>,
    },
    /// Analysis status (Phase 3).
    Analysis {
        /// Status.
        status: crate::intel::AnalysisStatus,
    },
    /// Recognition status (Phase 4).
    Recognition {
        /// Status.
        status: Box<crate::speech::RecognitionStatus>,
    },
    /// Registered ASR adapters (Phase 4).
    Recognizers {
        /// Capabilities of each, in registration order.
        adapters: Vec<crate::speech::AsrCapabilities>,
    },
    /// Semantic status (Phase 5).
    Semantics {
        /// Status.
        status: Box<crate::semantic::SemanticStatus>,
    },
    /// Registered semantic adapters (Phase 5).
    SemanticAdapters {
        /// Capabilities of each, in registration order.
        adapters: Vec<crate::semantic::SemanticCapabilities>,
    },
    /// Translation status (Phase 6).
    Translation {
        /// Status.
        status: Box<crate::translation::TranslationStatus>,
    },
    /// Registered translation adapters (Phase 6).
    TranslationAdapters {
        /// Capabilities of each, in registration order.
        adapters: Vec<crate::translation::TranslationCapabilities>,
    },
    /// Pipeline status (Phase 7).
    Pipeline {
        /// Status.
        status: Box<crate::orchestration::PipelineStatus>,
    },
    /// A speech delivery was accepted (Phase 9).
    DeliveryAccepted {
        /// Receipt.
        receipt: crate::delivery::DeliveryReceipt,
    },
    /// Speech output status (Phase 9).
    SpeechOutput {
        /// Status.
        status: Box<crate::delivery::SpeechOutputStatus>,
    },
    /// Registered synthesizers (Phase 9).
    Synthesizers {
        /// Capabilities.
        adapters: Vec<crate::delivery::SynthesisCapabilities>,
    },
    /// Conversation status (Phase 10).
    Conversation {
        /// Status.
        status: Box<crate::conversation::ConversationStatus>,
    },
    /// Result of a memory command (Phase 11).
    Memory {
        /// Result.
        result: Box<crate::memory::MemoryOutcome>,
    },
    /// The route policy now in force (Phase 12).
    RoutePolicy {
        /// Policy (`None`: routing is off).
        policy: Option<Box<crate::route::RoutePolicy>>,
    },
    /// A session's routing (Phase 12).
    Routes {
        /// Status.
        status: Box<crate::route::RouteStatus>,
    },
    /// Capability descriptors (Phase 12).
    RouteCapabilities {
        /// Descriptors.
        descriptors: Vec<crate::route::CapabilityDescriptor>,
    },
    /// Result of a modality command (Phase 13).
    Modality {
        /// Result.
        result: Box<crate::modality::ModalityOutcome>,
    },
}

/// How a module ended during shutdown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome", content = "error")]
pub enum ModuleShutdownOutcome {
    /// Never instantiated; nothing to release.
    NotStarted,
    /// `stop` completed and its tasks ended.
    Clean,
    /// `stop` returned an error; resources were still released.
    StopFailed(ErrorReport),
    /// `stop` or task cleanup exceeded its deadline; the module's task was
    /// aborted.
    Forced,
    /// The module had failed earlier; any remaining instance was terminated.
    AlreadyFailed,
    /// The module had already been stopped cleanly before shutdown began
    /// (e.g. during cleanup of a failed start).
    AlreadyStopped,
}

/// Per-module shutdown result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleShutdown {
    /// Module.
    pub module: ModuleId,
    /// State before shutdown began.
    pub state_before: ModuleState,
    /// Outcome.
    pub outcome: ModuleShutdownOutcome,
}

/// Summary of a completed shutdown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShutdownReport {
    /// Why the runtime stopped.
    pub reason: StopReason,
    /// Wall time the shutdown took.
    pub duration: Duration,
    /// Sessions closed during shutdown.
    pub sessions_closed: u32,
    /// Audio streams closed during shutdown (Phase 2).
    #[serde(default)]
    pub audio_streams_closed: u32,
    /// Per-module results, in stop order.
    pub modules: Vec<ModuleShutdown>,
    /// Whether no module failed: every module stopped cleanly, was already
    /// stopped cleanly, or never started.
    pub clean: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_serializable_and_validated() {
        let cmd = Command::ListCapabilities {
            capability: Some(CapabilityId::new("ce.test.cap").unwrap()),
            version: Some(VersionReq::parse("^1").unwrap()),
        };
        cmd.validate().unwrap();
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"command\":\"list_capabilities\""));
        assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
        let bad = Command::ListCapabilities {
            capability: None,
            version: Some(VersionReq::STAR),
        };
        assert_eq!(
            bad.validate().unwrap_err().code(),
            "command.version_without_capability"
        );
        assert_eq!(Command::Shutdown.name(), "shutdown");
    }
}
