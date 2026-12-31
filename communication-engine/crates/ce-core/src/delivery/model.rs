//! Speech delivery model (Phase 9): requests, chunks, states, controls,
//! capabilities, status and events.

use serde::{Deserialize, Serialize};

use crate::error::{CeError, ErrorCategory, ErrorReport};
use crate::ids::{AudioStreamId, DeliveryId, SessionId};
use crate::orchestration::LatencySummary;
use crate::privacy::DataClass;
use crate::semantic::Locality;
use crate::speech::LanguageTag;
use crate::voice::{CreationMode, CreationResult, ImplementationKind, RequestContext};

use super::codes;

/// Longest request text, in characters.
pub const MAX_TEXT_CHARS: usize = 4_000;
/// Longest chunk, in ms of audio.
pub const MAX_CHUNK_MS: u32 = 1_000;
/// Supported output sample rates (Hz).
pub const SAMPLE_RATE_RANGE: (u32, u32) = (8_000, 192_000);

fn key_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))
}

fn invalid(message: &'static str) -> CeError {
    CeError::invalid_input(codes::INVALID_REQUEST, message)
}

/// Identity of one utterance (turn) and its revision, chosen by the host.
/// The key is opaque and must not be personal data.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UtteranceRef {
    /// Opaque key, 1..=64 chars of `[A-Za-z0-9._:-]`.
    pub key: String,
    /// Revision; a higher one corrects (supersedes) lower ones.
    pub revision: u32,
}

/// How a request is scheduled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    /// After everything already queued (default).
    #[default]
    Enqueue,
    /// Interrupt the current delivery (disposition per the output
    /// configuration), then play first.
    Interrupt,
}

/// A request to speak `text` with a Phase 8 voice.
///
/// `text` is **content**: it reaches only the synthesizer and never
/// events, errors, observations or status.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeechDeliveryRequest {
    /// Text to speak (1..=4000 chars; no control characters except `\n`
    /// and `\t`).
    pub text: String,
    /// Language, when known.
    pub language: Option<LanguageTag>,
    /// The Phase 8 voice creation result to speak with.
    pub voice: CreationResult,
    /// Phase 8 authorization context; required when, and only when, the
    /// voice references a profile.
    pub authorization: Option<RequestContext>,
    /// Utterance identity for corrections.
    pub utterance: Option<UtteranceRef>,
    /// Delivery this one replaces (correction of an explicit target).
    pub replaces: Option<DeliveryId>,
    /// Scheduling mode.
    #[serde(default)]
    pub mode: DeliveryMode,
    /// Playback must start within this many ms of acceptance
    /// (100..=600000).
    pub deadline_ms: Option<u32>,
}

impl std::fmt::Debug for SpeechDeliveryRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The text is content: never printed.
        f.debug_struct("SpeechDeliveryRequest")
            .field("text_chars", &self.text.chars().count())
            .field("language", &self.language)
            .field("voice_mode", &self.voice.mode)
            .field("has_authorization", &self.authorization.is_some())
            .field("utterance", &self.utterance)
            .field("replaces", &self.replaces)
            .field("mode", &self.mode)
            .field("deadline_ms", &self.deadline_ms)
            .finish()
    }
}

impl SpeechDeliveryRequest {
    /// Whether the voice references a person's profile.
    pub fn references_profile(&self) -> bool {
        self.voice.mode == CreationMode::ProfileBased || self.voice.profile.is_some()
    }

    /// Bounds and consistency (no policy: that is the runtime's job).
    pub fn validate(&self) -> Result<(), CeError> {
        let chars = self.text.chars().count();
        if chars == 0
            || chars > MAX_TEXT_CHARS
            || self
                .text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
            || self.text.trim().is_empty()
        {
            return Err(
                invalid("delivery text is empty, too long or has control characters")
                    .with_context("chars", chars.to_string()),
            );
        }
        if self.utterance.as_ref().is_some_and(|u| !key_ok(&u.key)) {
            return Err(invalid("utterance key is malformed"));
        }
        if self
            .deadline_ms
            .is_some_and(|d| !(100..=600_000).contains(&d))
        {
            return Err(invalid("deadline_ms must be 100..=600000"));
        }
        self.voice.validate().map_err(|e| {
            CeError::new(e.category(), codes::INVALID_REQUEST, "the voice is invalid")
                .with_context("cause", e.code().to_owned())
        })?;
        if self.references_profile() != self.authorization.is_some() {
            return Err(invalid(
                "authorization is required when, and only when, the voice references a profile",
            ));
        }
        Ok(())
    }
}

/// What CE returns when it accepts a request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryReceipt {
    /// Assigned id.
    pub delivery: DeliveryId,
    /// Position: 0 = will play next (or interrupting), n = n deliveries
    /// ahead of it.
    pub position: u16,
    /// Deliveries this one superseded (corrections).
    pub superseded: Vec<DeliveryId>,
}

/// One chunk of synthesized audio (adapter → engine). Owned; moved through
/// a bounded channel and dropped once written to the output.
#[derive(Clone, PartialEq)]
pub struct AudioChunk {
    /// Position in the delivery, from 0, contiguous.
    pub sequence: u32,
    /// Sample rate, Hz.
    pub sample_rate: u32,
    /// Channels (interleaved).
    pub channels: u16,
    /// Interleaved samples, finite, within [-1, 1].
    pub samples: Vec<f32>,
}

impl std::fmt::Debug for AudioChunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioChunk")
            .field("sequence", &self.sequence)
            .field("sample_rate", &self.sample_rate)
            .field("channels", &self.channels)
            .field("samples", &self.samples.len())
            .finish()
    }
}

impl AudioChunk {
    /// Whole frames.
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels.max(1))
    }

    /// Why the chunk is malformed, if it is.
    pub fn check(&self) -> Option<ChunkRejectReason> {
        let ch = usize::from(self.channels);
        if ch == 0
            || !(SAMPLE_RATE_RANGE.0..=SAMPLE_RATE_RANGE.1).contains(&self.sample_rate)
            || self.samples.is_empty()
            || self.samples.len() % ch != 0
        {
            return Some(ChunkRejectReason::Malformed);
        }
        let max_frames = u64::from(self.sample_rate) * u64::from(MAX_CHUNK_MS) / 1_000;
        if self.frames() as u64 > max_frames {
            return Some(ChunkRejectReason::Oversize);
        }
        if self.samples.iter().any(|s| !s.is_finite() || s.abs() > 1.0) {
            return Some(ChunkRejectReason::Malformed);
        }
        None
    }
}

/// Why a chunk was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChunkRejectReason {
    /// Already received, or below the next expected sequence.
    Duplicate,
    /// Wrong shape, rate, or non-finite / out-of-range samples.
    Malformed,
    /// Longer than the chunk bound.
    Oversize,
    /// Format differs from the negotiated synthesis format.
    FormatMismatch,
}

/// State of one delivery (playback-facing). Synthesis progress is tracked
/// separately ([`SynthesisPhase`]) because streaming synthesis overlaps
/// playback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    /// Accepted, waiting for the output (synthesis may run).
    Pending,
    /// Its audio is being written to the output.
    Playing,
    /// Paused by the host (cursor kept).
    Paused,
    /// Every frame was played by the device.
    Completed,
    /// Cut by an interrupt.
    Interrupted,
    /// Ended by `skip`.
    Skipped,
    /// Cancelled (host, session close, stream close, shutdown, disposition).
    Cancelled,
    /// Replaced by a correction.
    Superseded,
    /// Authorization or consent was withdrawn.
    Revoked,
    /// Its start deadline passed.
    Expired,
    /// Synthesis, chunk integrity, output or device failure.
    Failed,
}

impl DeliveryState {
    /// Stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryState::Pending => "pending",
            DeliveryState::Playing => "playing",
            DeliveryState::Paused => "paused",
            DeliveryState::Completed => "completed",
            DeliveryState::Interrupted => "interrupted",
            DeliveryState::Skipped => "skipped",
            DeliveryState::Cancelled => "cancelled",
            DeliveryState::Superseded => "superseded",
            DeliveryState::Revoked => "revoked",
            DeliveryState::Expired => "expired",
            DeliveryState::Failed => "failed",
        }
    }

    /// Terminal (absorbing).
    pub fn is_terminal(self) -> bool {
        !matches!(
            self,
            DeliveryState::Pending | DeliveryState::Playing | DeliveryState::Paused
        )
    }

    /// Whether `self → to` is a legal transition.
    pub fn can_transition(self, to: DeliveryState) -> bool {
        use DeliveryState as S;
        match self {
            S::Pending => matches!(
                to,
                S::Playing | S::Cancelled | S::Superseded | S::Revoked | S::Expired | S::Failed
            ),
            S::Playing => matches!(
                to,
                S::Paused
                    | S::Completed
                    | S::Interrupted
                    | S::Skipped
                    | S::Cancelled
                    | S::Superseded
                    | S::Revoked
                    | S::Failed
            ),
            S::Paused => matches!(
                to,
                S::Playing
                    | S::Interrupted
                    | S::Skipped
                    | S::Cancelled
                    | S::Superseded
                    | S::Revoked
                    | S::Failed
            ),
            _ => false,
        }
    }

    /// The error of an illegal transition.
    pub fn illegal(self, to: DeliveryState) -> CeError {
        CeError::lifecycle(
            codes::ILLEGAL_TRANSITION,
            "illegal delivery state transition",
        )
        .with_context("from", self.as_str())
        .with_context("to", to.as_str())
    }
}

/// Synthesis progress of one delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SynthesisPhase {
    /// Not started yet (waiting for the synthesizer).
    NotStarted,
    /// Chunks are arriving.
    Running,
    /// Every chunk arrived, in order.
    Finished,
    /// Failed, cancelled or abandoned.
    Stopped,
}

/// A playback control (host → engine).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "control")]
pub enum DeliveryControl {
    /// Stop feeding the output; keep the cursor.
    Pause,
    /// Continue from the cursor.
    Resume,
    /// End the current delivery (`skipped`), play the next.
    Skip,
    /// End the current delivery (`interrupted`); queued deliveries per the
    /// interrupt disposition.
    Interrupt,
    /// Cancel one delivery, whatever its state.
    Cancel {
        /// Delivery.
        delivery: DeliveryId,
    },
    /// Cancel the current and every queued delivery.
    CancelAll,
    /// Replay a delivery. **Unsupported**: CE keeps no played audio.
    Replay {
        /// Delivery.
        delivery: DeliveryId,
    },
}

impl DeliveryControl {
    /// Stable name.
    pub fn name(&self) -> &'static str {
        match self {
            DeliveryControl::Pause => "pause",
            DeliveryControl::Resume => "resume",
            DeliveryControl::Skip => "skip",
            DeliveryControl::Interrupt => "interrupt",
            DeliveryControl::Cancel { .. } => "cancel",
            DeliveryControl::CancelAll => "cancel_all",
            DeliveryControl::Replay { .. } => "replay",
        }
    }
}

/// Pause support of an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum PauseSupport {
    /// Feeding stops at once; audio already handed to the device (at most
    /// `bound_ms`) still plays.
    Soft {
        /// Upper bound of the residual, ms.
        bound_ms: u32,
    },
}

/// What happens when the backend changes the route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteChangePolicy {
    /// Report it and keep writing to the stream; CE never restarts or
    /// replays.
    ReportAndContinue,
}

/// Controls and features an output actually supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechOutputCapabilities {
    /// Pause.
    pub pause: PauseSupport,
    /// Resume after pause.
    pub resume: bool,
    /// Skip.
    pub skip: bool,
    /// Interrupt.
    pub interrupt: bool,
    /// Cancel.
    pub cancel: bool,
    /// Replay (always false: audio is not retained).
    pub replay: bool,
    /// Seek.
    pub seek: bool,
    /// Volume.
    pub volume: bool,
    /// Ducking.
    pub ducking: bool,
    /// Mixing several deliveries.
    pub mixing: bool,
    /// Route change policy.
    pub route_change: RouteChangePolicy,
    /// Mono synthesis is duplicated to every output channel.
    pub upmix_mono: bool,
}

/// What a synthesizer adapter can do (no model is loaded to answer).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SynthesisCapabilities {
    /// Adapter id.
    pub adapter: String,
    /// Adapter version.
    pub version: String,
    /// Real or scripted (a scripted synthesizer produces test tones, not
    /// speech).
    pub implementation: ImplementationKind,
    /// Where it runs.
    pub locality: Locality,
    /// Creation modes it can speak with.
    pub modes: Vec<CreationMode>,
    /// Sample rates it can produce.
    pub sample_rates: Vec<u32>,
    /// Channels it produces.
    pub channels: u16,
    /// Languages (empty: any).
    pub languages: Vec<LanguageTag>,
    /// Longest text it accepts.
    pub max_text_chars: u32,
}

impl SynthesisCapabilities {
    /// Whether this is a test double.
    pub fn scripted(&self) -> bool {
        self.implementation == ImplementationKind::Scripted
    }
}

/// The resolved output format of a speech output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputFormat {
    /// Stream sample rate (also the synthesis rate: CE does not resample).
    pub sample_rate: u32,
    /// Stream channels.
    pub channels: u16,
    /// Synthesis channels.
    pub synthesis_channels: u16,
    /// Frames per output write (the stream block).
    pub block_frames: u32,
}

/// Why an output ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputEndReason {
    /// The host stopped it.
    Stopped,
    /// Its stream was closed or failed (device lost, invalidated, revoked).
    StreamEnded,
    /// The session closed.
    SessionClosed,
    /// The runtime shut down.
    Shutdown,
    /// The driver failed (panic, hung synthesizer, stall).
    Failed,
}

/// A route change reported by the audio layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputRouteChange {
    /// The backend moved a default-device stream to a new device.
    Rerouted,
    /// The default device changed; the stream stays on its device.
    DefaultDiverged,
}

/// What was withdrawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevocationCause {
    /// The session's `voice_profile` consent.
    VoiceProfileConsent,
    /// The session's `remote_processing` consent.
    RemoteProcessingConsent,
    /// The voice-use authorizer denied a recheck (grant revoked, expired,
    /// profile not active…).
    Authorization,
}

/// Short view of one delivery (no content).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliverySummary {
    /// Id.
    pub delivery: DeliveryId,
    /// State.
    pub state: DeliveryState,
    /// Synthesis progress.
    pub synthesis: SynthesisPhase,
    /// Utterance, if any.
    pub utterance: Option<UtteranceRef>,
    /// Voice mode.
    pub voice_mode: CreationMode,
    /// Frames played by the device.
    pub played_frames: u64,
    /// Frames assembled so far (known total once synthesis finished).
    pub synthesized_frames: u64,
}

/// Counters of one output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryCounters {
    /// Accepted requests.
    pub accepted: u64,
    /// Rejected requests (any reason).
    pub rejected: u64,
    /// Ended, by outcome.
    pub completed: u64,
    /// Interrupted.
    pub interrupted: u64,
    /// Skipped.
    pub skipped: u64,
    /// Cancelled.
    pub cancelled: u64,
    /// Superseded.
    pub superseded: u64,
    /// Revoked.
    pub revoked: u64,
    /// Expired.
    pub expired: u64,
    /// Failed.
    pub failed: u64,
    /// Chunks accepted.
    pub chunks: u64,
    /// Chunks rejected (duplicate, malformed, oversize, format).
    pub chunks_rejected: u64,
    /// Chunks of cancelled or superseded synthesis jobs (dropped).
    pub chunks_stale: u64,
    /// Frames written to the output.
    pub frames_written: u64,
    /// Frames of this output's audio played by the device (audio the host
    /// queued on the stream before the output started is not counted).
    pub frames_played: u64,
    /// Ticks on which an active delivery had data ready but the output had
    /// run dry (starvation).
    pub starved_ticks: u64,
    /// Synthesis retries.
    pub synthesis_retries: u64,
    /// Synthesis jobs preempted (restarted later) because a delivery was
    /// inserted ahead of them.
    pub synthesis_preemptions: u64,
    /// Highest number of queued deliveries.
    pub max_queued: u16,
}

/// Status of a speech output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeechOutputStatus {
    /// Stream.
    pub stream: AudioStreamId,
    /// Session.
    pub session: SessionId,
    /// Synthesizer.
    pub synthesizer: String,
    /// Whether the synthesizer is scripted.
    pub scripted: bool,
    /// Resolved format.
    pub format: OutputFormat,
    /// Capabilities.
    pub capabilities: SpeechOutputCapabilities,
    /// `None` while running.
    pub ended: Option<OutputEndReason>,
    /// The current delivery.
    pub current: Option<DeliverySummary>,
    /// Queued deliveries, in play order.
    pub queued: Vec<DeliverySummary>,
    /// Counters.
    pub counters: DeliveryCounters,
    /// Latency summaries (bounded reservoirs).
    pub latency: Vec<LatencySummary>,
}

/// Delivery events (`EventPayload::Delivery`). All are **operational**:
/// ids, counts, durations and codes only — never text, audio or profile
/// data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "delivery_event")]
#[non_exhaustive]
pub enum DeliveryEvent {
    /// A speech output started on a playback stream.
    OutputStarted {
        /// Stream.
        stream: AudioStreamId,
        /// Synthesizer.
        synthesizer: String,
        /// Whether the synthesizer is scripted (test tones, not speech).
        scripted: bool,
        /// Resolved format (also `OutputFormatResolved`).
        format: OutputFormat,
        /// Capabilities.
        capabilities: SpeechOutputCapabilities,
    },
    /// A request was accepted.
    Accepted {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
        /// Position at acceptance.
        position: u16,
        /// Utterance.
        utterance: Option<UtteranceRef>,
        /// Voice mode.
        voice_mode: CreationMode,
    },
    /// A request was rejected (the caller also got the error).
    Rejected {
        /// Stream.
        stream: AudioStreamId,
        /// Error code.
        code: String,
        /// Category.
        category: ErrorCategory,
    },
    /// Synthesis of a delivery began.
    SynthesisStarted {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
        /// Attempt (1-based).
        attempt: u8,
    },
    /// A chunk was rejected (at most 16 events per delivery).
    ChunkRejected {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
        /// Sequence.
        sequence: u32,
        /// Why.
        reason: ChunkRejectReason,
    },
    /// A chunk is missing (the delivery fails).
    ChunkGap {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
        /// The sequence expected next.
        expected: u32,
        /// The sequence received (`None`: synthesis ended).
        received: Option<u32>,
    },
    /// The first frame of a delivery was handed to the output.
    PlaybackStarted {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
        /// Acceptance → start, ms.
        queue_wait_ms: u32,
    },
    /// Periodic progress (device-played frames).
    PlaybackProgress {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
        /// Played, ms.
        played_ms: u64,
        /// Total, ms, once synthesis finished.
        total_ms: Option<u64>,
    },
    /// Paused.
    PlaybackPaused {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
    },
    /// Resumed.
    PlaybackResumed {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
    },
    /// The output ran dry while a delivery had audio ready (coalesced:
    /// once per starvation episode).
    OutputStarved {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
    },
    /// Terminal event of an accepted delivery (exactly one).
    Ended {
        /// Stream.
        stream: AudioStreamId,
        /// Delivery.
        delivery: DeliveryId,
        /// Terminal state.
        outcome: DeliveryState,
        /// Frames the device played, ms.
        played_ms: u64,
        /// Audio already handed to the device when the delivery was cut,
        /// which still plays out, ms (0 when it completed or never played).
        residual_ms: u64,
        /// Redacted error, for `failed`, `expired`, `revoked`.
        error: Option<ErrorReport>,
    },
    /// The audio layer reported a route change.
    OutputDeviceChanged {
        /// Stream.
        stream: AudioStreamId,
        /// What changed.
        change: OutputRouteChange,
    },
    /// Authorization or consent was withdrawn.
    PolicyRevoked {
        /// Stream.
        stream: AudioStreamId,
        /// Cause.
        cause: RevocationCause,
        /// Deliveries ended as `revoked`.
        affected: u32,
    },
    /// The output ended; no event of it follows.
    OutputEnded {
        /// Stream.
        stream: AudioStreamId,
        /// Why.
        reason: OutputEndReason,
        /// Final status.
        status: Box<SpeechOutputStatus>,
    },
}

impl DeliveryEvent {
    /// Every delivery event is operational.
    pub fn data_class(&self) -> DataClass {
        DataClass::Operational
    }

    /// The stream.
    pub fn stream(&self) -> AudioStreamId {
        match self {
            DeliveryEvent::OutputStarted { stream, .. }
            | DeliveryEvent::Accepted { stream, .. }
            | DeliveryEvent::Rejected { stream, .. }
            | DeliveryEvent::SynthesisStarted { stream, .. }
            | DeliveryEvent::ChunkRejected { stream, .. }
            | DeliveryEvent::ChunkGap { stream, .. }
            | DeliveryEvent::PlaybackStarted { stream, .. }
            | DeliveryEvent::PlaybackProgress { stream, .. }
            | DeliveryEvent::PlaybackPaused { stream, .. }
            | DeliveryEvent::PlaybackResumed { stream, .. }
            | DeliveryEvent::OutputStarved { stream, .. }
            | DeliveryEvent::Ended { stream, .. }
            | DeliveryEvent::OutputDeviceChanged { stream, .. }
            | DeliveryEvent::PolicyRevoked { stream, .. }
            | DeliveryEvent::OutputEnded { stream, .. } => *stream,
        }
    }

    /// Stable name.
    pub fn name(&self) -> &'static str {
        match self {
            DeliveryEvent::OutputStarted { .. } => "output_started",
            DeliveryEvent::Accepted { .. } => "accepted",
            DeliveryEvent::Rejected { .. } => "rejected",
            DeliveryEvent::SynthesisStarted { .. } => "synthesis_started",
            DeliveryEvent::ChunkRejected { .. } => "chunk_rejected",
            DeliveryEvent::ChunkGap { .. } => "chunk_gap",
            DeliveryEvent::PlaybackStarted { .. } => "playback_started",
            DeliveryEvent::PlaybackProgress { .. } => "playback_progress",
            DeliveryEvent::PlaybackPaused { .. } => "playback_paused",
            DeliveryEvent::PlaybackResumed { .. } => "playback_resumed",
            DeliveryEvent::OutputStarved { .. } => "output_starved",
            DeliveryEvent::Ended { .. } => "ended",
            DeliveryEvent::OutputDeviceChanged { .. } => "output_device_changed",
            DeliveryEvent::PolicyRevoked { .. } => "policy_revoked",
            DeliveryEvent::OutputEnded { .. } => "output_ended",
        }
    }
}
