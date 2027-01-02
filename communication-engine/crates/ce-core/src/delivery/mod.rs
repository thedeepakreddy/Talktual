//! Speech delivery and playback contracts (Phase 9).
//!
//! A **speech output** binds a synthesizer to one playback stream (the host
//! moves the stream's `PlaybackWriter` into the engine). **Deliveries** —
//! requests to speak text with a Phase 8 voice — play on it one at a time,
//! in order, paced by the device's played-frame count. Controls pause,
//! resume, skip, interrupt and cancel them; corrections supersede them.
//!
//! * [`config`] — bounded output configuration;
//! * [`model`] — requests, chunks, states and legal transitions, controls,
//!   capabilities, status and events;
//! * [`VoiceUseAuthorizer`] — the Phase 8 policy gate for voices that
//!   reference a profile.
//!
//! Every event is operational. Request text is content and reaches only the
//! synthesizer. The synthesizer adapters, the assembler, the controller and
//! the workers live in `ce-delivery`. See ADR-0034 and ADR-0035.

pub mod config;
pub mod model;

pub use config::{CompletedCorrection, DeliverySettings, InterruptDisposition, SpeechOutputConfig};
pub use model::{
    AudioChunk, ChunkRejectReason, DeliveryControl, DeliveryCounters, DeliveryEvent, DeliveryMode,
    DeliveryReceipt, DeliveryState, DeliverySummary, MAX_CHUNK_MS, MAX_TEXT_CHARS, OutputEndReason,
    OutputFormat, OutputRouteChange, PauseSupport, RevocationCause, RouteChangePolicy,
    SAMPLE_RATE_RANGE, SpeechDeliveryRequest, SpeechOutputCapabilities, SpeechOutputStatus,
    SynthesisCapabilities, SynthesisPhase, UtteranceRef,
};

use crate::ids::VoiceProfileId;
use crate::voice::{CreationMode, PolicyDecision, RequestContext};

/// Stable error codes of the delivery layer.
pub mod codes {
    /// The request or configuration is malformed.
    pub const INVALID_REQUEST: &str = "delivery.invalid_request";
    /// Phase 8 policy or consent denied the voice use.
    pub const POLICY_DENIED: &str = "delivery.policy_denied";
    /// The voice references a profile that cannot be used.
    pub const PROFILE_UNAVAILABLE: &str = "delivery.profile_unavailable";
    /// No synthesizer or output supports what was asked.
    pub const UNSUPPORTED_CAPABILITY: &str = "delivery.unsupported_capability";
    /// The synthesizer cannot produce the output format.
    pub const FORMAT_UNSUPPORTED: &str = "delivery.format_unsupported";
    /// The control is not supported by this output.
    pub const CONTROL_UNSUPPORTED: &str = "delivery.control_unsupported";
    /// The synthesizer failed.
    pub const PROVIDER_FAILED: &str = "delivery.provider_failed";
    /// The synthesizer did not produce the next chunk in time.
    pub const PROVIDER_TIMEOUT: &str = "delivery.provider_timeout";
    /// The synthesizer is hung; the output is failed.
    pub const PROVIDER_HUNG: &str = "delivery.provider_hung";
    /// A chunk was malformed or a chunk is missing.
    pub const MALFORMED_CHUNK: &str = "delivery.malformed_chunk";
    /// Playback did not start before the deadline.
    pub const DEADLINE_EXCEEDED: &str = "delivery.deadline_exceeded";
    /// The delivery queue is full.
    pub const QUEUE_FULL: &str = "delivery.queue_full";
    /// The output device or stream is gone.
    pub const DEVICE_UNAVAILABLE: &str = "delivery.device_unavailable";
    /// Writing to the output failed.
    pub const PLAYBACK_FAILED: &str = "delivery.playback_failed";
    /// The delivery was cancelled.
    pub const CANCELLED: &str = "delivery.cancelled";
    /// A correction or target is stale (older revision, ended target).
    pub const STALE: &str = "delivery.stale";
    /// No such delivery or output.
    pub const NOT_FOUND: &str = "delivery.not_found";
    /// The control is not legal in the current state.
    pub const ILLEGAL_TRANSITION: &str = "delivery.illegal_transition";
    /// The output was ended.
    pub const OUTPUT_ENDED: &str = "delivery.output_ended";
    /// A broken invariant.
    pub const INTERNAL: &str = "delivery.internal";
}

/// One use of a voice that references a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceUse<'a> {
    /// The Phase 8 context presented with the request.
    pub context: &'a RequestContext,
    /// The profile the voice was derived from.
    pub profile: Option<VoiceProfileId>,
    /// Creation mode.
    pub mode: CreationMode,
}

/// The Phase 8 policy gate for voices that reference a profile.
///
/// `authorize_voice_use` is called once at intake and counts a use;
/// `recheck_voice_use` is called before writes of an admitted delivery and
/// counts none. Any error or uncertainty must deny (fail closed). It is
/// called on the delivery driver thread and must not block for long.
pub trait VoiceUseAuthorizer: Send + Sync + std::fmt::Debug {
    /// Admission decision.
    fn authorize_voice_use(&self, voice_use: &VoiceUse<'_>) -> PolicyDecision;
    /// Continuation decision.
    fn recheck_voice_use(&self, voice_use: &VoiceUse<'_>) -> PolicyDecision;
}

/// Whether `s` is a well-formed adapter id.
pub(crate) fn id_ok(s: &str) -> bool {
    crate::voice::common::adapter_id_ok(s)
}
