//! Multi-speaker conversation contracts (Phase 10, ADR-0036).
//!
//! The conversation layer turns Phase 4 transcript revisions into speaker
//! segments, turns and overlap intervals. It never listens to audio and
//! never models a voice:
//!
//! * **Evidence** comes from three non-biometric sources only (ADR-0036
//!   §2): a host binding of an input stream to a participant label, an
//!   explicit assertion by the host or the user ("speaker B is talking
//!   now"), and labels from an external provider normalized into
//!   [`ProviderEvidence`]. Where no evidence covers an interval, the
//!   attribution is [`Attribution::Unknown`]; the engine never guesses.
//! * **Speakers** are opaque, session-scoped hypotheses ([`SpeakerRef`]).
//!   A label is a display name supplied by the host, user or provider. It
//!   is not an identity and is never verified.
//! * **Revisions** are explicit. Every segment, turn and overlap carries a
//!   revision number; a change publishes the next revision with
//!   `supersedes`, and corrections publish a [`Correction`] naming the
//!   superseded revision. History is never rewritten silently.
//! * **Time** is the runtime's monotonic clock ([`ClockDomain::Monotonic`]),
//!   the only clock shared by all streams of a session. Stream frame ranges
//!   are kept for reference.
//!
//! Privacy: segments, turns, overlaps, speakers and corrections are
//! [`DataClass::Personal`] (who spoke when, labels). They carry no text and
//! no audio. Lifecycle events are operational. Nothing here is persisted.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::CeError;
use crate::ids::AudioStreamId;
use crate::privacy::DataClass;
use crate::time::MonotonicTime;

/// Version of the conversation contracts.
pub const CONVERSATION_SCHEMA_VERSION: u16 = 1;

/// Stable error codes.
pub mod codes {
    /// No conversation runs in the session.
    pub const NOT_FOUND: &str = "conversation.not_found";
    /// A conversation already runs in the session.
    pub const ALREADY_RUNNING: &str = "conversation.already_running";
    /// The configuration is invalid.
    pub const INVALID_CONFIG: &str = "conversation.invalid_config";
    /// A label is empty, too long or contains control characters.
    pub const INVALID_LABEL: &str = "conversation.invalid_label";
    /// The speaker does not exist in this conversation.
    pub const UNKNOWN_SPEAKER: &str = "conversation.unknown_speaker";
    /// The segment does not exist (or is no longer retained).
    pub const UNKNOWN_SEGMENT: &str = "conversation.unknown_segment";
    /// The speaker was retired and takes no new attributions.
    pub const SPEAKER_RETIRED: &str = "conversation.speaker_retired";
    /// The speaker limit is reached.
    pub const SPEAKER_CAPACITY: &str = "conversation.speaker_capacity";
    /// The evidence limit is reached and nothing can be released.
    pub const EVIDENCE_CAPACITY: &str = "conversation.evidence_capacity";
    /// Provider evidence is malformed.
    pub const INVALID_EVIDENCE: &str = "conversation.invalid_evidence";
    /// A correction is inconsistent with the current state.
    pub const INVALID_CORRECTION: &str = "conversation.invalid_correction";
    /// The session is not open.
    pub const SESSION_NOT_OPEN: &str = "conversation.session_not_open";
}

macro_rules! counter_id {
    ($(#[$meta:meta])* $name:ident, $inner:ty, $prefix:literal) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub $inner);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "-{}"), self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, f)
            }
        }
    };
}

counter_id!(
    /// Opaque speaker hypothesis id, unique within a session (never reused,
    /// also not after a reset).
    SpeakerId,
    u32,
    "spk"
);
counter_id!(
    /// Segment id, unique within a session.
    SegmentId,
    u64,
    "seg"
);
counter_id!(
    /// Turn id, unique within a session.
    TurnId,
    u64,
    "turn"
);
counter_id!(
    /// Overlap id, unique within a session.
    OverlapId,
    u64,
    "ovl"
);

/// Maximum label length in characters.
pub const MAX_LABEL_CHARS: usize = 64;

/// A display name for a speaker hypothesis. Not an identity.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SpeakerLabel(String);

impl SpeakerLabel {
    /// Validate: 1..=64 characters after trimming, no control characters.
    pub fn parse(s: &str) -> Result<Self, CeError> {
        let t = s.trim();
        let n = t.chars().count();
        if n == 0 || n > MAX_LABEL_CHARS || t.chars().any(char::is_control) {
            return Err(CeError::invalid_input(
                codes::INVALID_LABEL,
                "a speaker label has 1 to 64 characters and no control characters",
            ));
        }
        Ok(Self(t.to_owned()))
    }

    /// The label.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SpeakerLabel {
    type Error = CeError;
    fn try_from(s: String) -> Result<Self, CeError> {
        Self::parse(&s)
    }
}

impl From<SpeakerLabel> for String {
    fn from(l: SpeakerLabel) -> String {
        l.0
    }
}

impl fmt::Debug for SpeakerLabel {
    // Labels are personal data: debug output never shows them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SpeakerLabel(<{} chars>)", self.0.chars().count())
    }
}

/// Where a piece of speaker evidence came from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum EvidenceSource {
    /// The host bound an input stream to a participant.
    StreamBinding,
    /// The host asserted who is speaking.
    HostAssertion,
    /// The user asserted who is speaking.
    UserAssertion,
    /// An external provider's label, normalized.
    Provider {
        /// Provider id as the host registered it.
        provider: String,
    },
    /// A host correction (reassign or split).
    Correction,
}

/// Lifecycle of a speaker hypothesis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum SpeakerStatus {
    /// Takes attributions.
    Active,
    /// Merged into another hypothesis; attributions now resolve to it.
    Merged {
        /// The surviving hypothesis.
        into: SpeakerId,
    },
    /// No longer takes attributions from this time on.
    Retired {
        /// When it was retired.
        at: MonotonicTime,
    },
}

/// How a speaker hypothesis came to exist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerProvenance {
    /// Evidence that created it.
    pub source: EvidenceSource,
    /// The provider's own label, preserved verbatim (provider evidence only).
    pub provider_label: Option<String>,
    /// When it was created.
    pub created_at: MonotonicTime,
}

/// A session-scoped speaker hypothesis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerRef {
    /// Opaque id.
    pub id: SpeakerId,
    /// Conversation generation it belongs to (increments on reset).
    pub generation: u64,
    /// Revision of this record (increments on every change).
    pub revision: u32,
    /// Status.
    pub status: SpeakerStatus,
    /// Display label, if any. Not an identity.
    pub label: Option<SpeakerLabel>,
    /// Provenance.
    pub provenance: SpeakerProvenance,
}

/// Why an attribution is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    /// No evidence covers the interval.
    NoEvidence,
    /// Evidence of equal precedence names different speakers.
    ConflictingEvidence,
    /// A new speaker was needed but the speaker limit is reached.
    SpeakerCapacity,
    /// The host or user asserted that the speaker is unknown.
    AssertedUnknown,
    /// The utterance changed speaker more often than the segment limit.
    Fragmented,
}

/// How strongly an attribution is supported. Never a calibrated
/// probability.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Confidence {
    /// Declared by a binding or an assertion: authoritative by policy, not
    /// measured.
    Declared,
    /// The provider's own score, passed through uncalibrated.
    Provider {
        /// Score as the provider reported it.
        score: f32,
    },
    /// A provider label without a score.
    Unscored,
}

/// Who spoke an interval.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Attribution {
    /// Not known. Never replaced by a guess.
    Unknown {
        /// Why.
        reason: UnknownReason,
    },
    /// A speaker hypothesis.
    Speaker {
        /// Speaker.
        speaker: SpeakerId,
        /// Support.
        confidence: Confidence,
        /// Evidence used.
        source: EvidenceSource,
    },
}

impl Attribution {
    /// The speaker, if known.
    pub fn speaker(&self) -> Option<SpeakerId> {
        match self {
            Attribution::Speaker { speaker, .. } => Some(*speaker),
            Attribution::Unknown { .. } => None,
        }
    }
}

/// Clock a time value belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockDomain {
    /// The runtime's monotonic clock (shared by all streams).
    Monotonic,
}

/// Lifecycle of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentStatus {
    /// The utterance is still being recognized.
    Open,
    /// The utterance ended with a final transcript.
    Closed,
    /// The utterance was abandoned (reset, stop, failure).
    Cancelled,
    /// The segment no longer exists (its utterance was re-segmented).
    Retracted,
}

/// A stretch of one utterance attributed to one speaker hypothesis (or to
/// unknown).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeakerSegment {
    /// Id.
    pub id: SegmentId,
    /// Revision (0 for the first).
    pub revision: u32,
    /// The revision this one replaces.
    pub supersedes: Option<u32>,
    /// Stream.
    pub stream: AudioStreamId,
    /// Utterance within the stream (Phase 4 numbering).
    pub utterance: u64,
    /// Part of the utterance (0-based; utterances split where the speaker
    /// changes).
    pub part: u16,
    /// Frames on the stream's sample clock [start, end).
    pub frame_range: (u64, u64),
    /// Monotonic time [start, end). For open segments the end is the latest
    /// observed position, not the end of speech.
    pub time_range: (MonotonicTime, MonotonicTime),
    /// Clock of `time_range`.
    pub clock: ClockDomain,
    /// Uncertainty of the boundaries, when the evidence states it.
    pub boundary_uncertainty_ms: Option<u32>,
    /// Attribution.
    pub attribution: Attribution,
    /// Status.
    pub status: SegmentStatus,
    /// Transcript revision of the utterance this segment reflects.
    pub source_revision: u32,
}

/// Lifecycle of a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    /// The speaker is talking.
    Open,
    /// The speaker stopped; nobody else has taken the floor yet, so the turn
    /// may continue.
    Paused,
    /// Another speaker took the floor, or the conversation stopped.
    Ended,
    /// All of its segments were cancelled.
    Cancelled,
    /// The turn no longer exists (its segments were re-attributed).
    Retracted,
}

/// What a turn is in relation to the floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum TurnKind {
    /// An ordinary turn.
    Regular,
    /// It started while another turn was in progress and took the floor.
    Interruption {
        /// The interrupted turn.
        of: TurnId,
    },
    /// Short speech inside another turn that did not take the floor.
    Backchannel {
        /// The turn it occurred in.
        during: TurnId,
    },
    /// Speech inside another turn, longer than a backchannel, that did not
    /// take the floor (the other speaker kept talking past its end).
    Parallel {
        /// The turn it occurred in.
        during: TurnId,
    },
}

/// Whether a turn's end boundary is final.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryStatus {
    /// Not ended, or ended without confirmation (the speaker may continue).
    Provisional,
    /// Confirmed by another speaker taking the floor or by stop.
    Confirmed,
}

/// Maximum segment ids listed in one turn; longer turns set
/// `segments_truncated`.
pub const MAX_TURN_SEGMENTS_LISTED: usize = 64;

/// A turn: a run of one speaker's segments, or one segment of an unknown
/// speaker (unknown segments are never joined, since they may be different
/// people).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// Id.
    pub id: TurnId,
    /// Revision.
    pub revision: u32,
    /// The revision this one replaces.
    pub supersedes: Option<u32>,
    /// Speaker, or `None` when unknown.
    pub speaker: Option<SpeakerId>,
    /// Start of the first segment.
    pub start: MonotonicTime,
    /// End of the last segment once all its segments are closed.
    pub end: Option<MonotonicTime>,
    /// Status of `end`.
    pub boundary: BoundaryStatus,
    /// Status.
    pub status: TurnStatus,
    /// Relation to the floor.
    pub kind: TurnKind,
    /// Segments, in time order (at most [`MAX_TURN_SEGMENTS_LISTED`]).
    pub segments: Vec<SegmentId>,
    /// More segments belong to the turn than are listed.
    pub segments_truncated: bool,
}

/// Lifecycle of an overlap interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapStatus {
    /// Both segments are still active.
    Open,
    /// The overlap ended.
    Closed,
    /// It no longer exists (a segment was cancelled or re-attributed to the
    /// same speaker as the other).
    Retracted,
}

/// What an overlap was derived from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapSource {
    /// Two segments of different (or unknown) speakers intersect in time.
    ConcurrentSegments,
}

/// Two segments of different or unknown speakers active at the same time.
/// Overlaps are pairwise: three people talking at once produce three
/// intervals. No speaker order is imposed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverlapInterval {
    /// Id.
    pub id: OverlapId,
    /// Revision.
    pub revision: u32,
    /// The revision this one replaces.
    pub supersedes: Option<u32>,
    /// Start (the later segment start).
    pub start: MonotonicTime,
    /// End once known (the earlier segment end).
    pub end: Option<MonotonicTime>,
    /// The two attributions, in segment order.
    pub participants: Vec<Attribution>,
    /// The two segments, in segment order.
    pub segments: (SegmentId, SegmentId),
    /// Derivation.
    pub source: OverlapSource,
    /// Status.
    pub status: OverlapStatus,
}

/// What a correction changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum CorrectionTarget {
    /// A segment.
    Segment(SegmentId),
    /// A turn.
    Turn(TurnId),
    /// An overlap.
    Overlap(OverlapId),
}

/// Why it changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionKind {
    /// Assigned to another speaker on request.
    Reassigned,
    /// Its speaker was merged into another.
    Merged,
    /// Moved to a speaker created by a split.
    Split,
    /// Evidence arrived after it was first published.
    LateEvidence,
    /// It was retracted.
    Retracted,
}

/// An explicit record that a published item was superseded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    /// What.
    pub target: CorrectionTarget,
    /// Why.
    pub kind: CorrectionKind,
    /// Revision that is no longer current.
    pub superseded_revision: u32,
    /// Revision that replaces it.
    pub revision: u32,
}

/// What happened to a speaker hypothesis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "change")]
pub enum SpeakerChange {
    /// Created.
    Created,
    /// Its label changed.
    Relabelled,
    /// Merged into another hypothesis.
    Merged {
        /// Survivor.
        into: SpeakerId,
    },
    /// Created by splitting segments off another hypothesis.
    Split {
        /// Source hypothesis.
        from: SpeakerId,
    },
    /// Retired.
    Retired,
}

/// A bounded resource of the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    /// Speaker hypotheses.
    Speakers,
    /// Retained utterances (new utterances are not assembled while full and
    /// nothing can be released).
    RetainedUtterances,
    /// Segments per utterance (the rest is attributed unknown).
    SegmentsPerUtterance,
    /// Retained assertions and provider evidence.
    Evidence,
}

/// Why a conversation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationEndReason {
    /// Stopped on request.
    Stopped,
    /// Its session closed.
    SessionClosed,
    /// The runtime shut down.
    Shutdown,
}

/// Counters of one conversation (operational).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationCounters {
    /// Transcript revisions applied.
    pub revisions_applied: u64,
    /// Revisions ignored as stale or duplicate.
    pub revisions_stale: u64,
    /// Revisions ignored because the retained-utterance limit was reached.
    pub revisions_over_capacity: u64,
    /// Revisions of utterances that start before already released history.
    pub revisions_too_late: u64,
    /// Segments published (first revisions).
    pub segments: u64,
    /// Segments whose attribution was unknown when first published.
    pub unknown_segments: u64,
    /// Turns published (first revisions).
    pub turns: u64,
    /// Overlaps published (first revisions).
    pub overlaps: u64,
    /// Corrections published.
    pub corrections: u64,
    /// Assertions applied.
    pub assertions: u64,
    /// Provider evidence items applied.
    pub evidence_applied: u64,
    /// Provider evidence ignored as stale or duplicate.
    pub evidence_stale: u64,
    /// Provider evidence for intervals no longer retained.
    pub evidence_too_late: u64,
    /// Limit episodes reported.
    pub limits_reached: u64,
}

/// The conversation's configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConversationConfig {
    /// Streams bound to participants (stream attribution evidence).
    pub bindings: Vec<StreamBinding>,
    /// Bounds.
    pub limits: ConversationLimits,
    /// Speech of another speaker inside an ongoing turn that lasts at most
    /// this long and ends before that turn does is classified as a
    /// backchannel. A classification heuristic (ADR-0036 §5), not a
    /// measured threshold; tune per product.
    pub backchannel_max_ms: u32,
}

impl Default for ConversationConfig {
    fn default() -> Self {
        Self {
            bindings: Vec::new(),
            limits: ConversationLimits::default(),
            backchannel_max_ms: 1_000,
        }
    }
}

/// A stream bound to a participant label.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StreamBinding {
    /// Input stream.
    pub stream: AudioStreamId,
    /// Participant label.
    pub label: SpeakerLabel,
}

/// Bounds of one conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConversationLimits {
    /// Speaker hypotheses (all statuses).
    pub max_speakers: u32,
    /// Retained utterances; the oldest finished ones are released first.
    /// Retained segments are at most this times
    /// `max_segments_per_utterance`.
    pub max_retained_utterances: u32,
    /// Segments per utterance.
    pub max_segments_per_utterance: u32,
    /// Retained assertions, provider evidence items and correction
    /// overrides.
    pub max_evidence: u32,
    /// Ended turns and closed overlaps kept in the status snapshot.
    pub recent_items: u32,
}

impl Default for ConversationLimits {
    fn default() -> Self {
        Self {
            max_speakers: 16,
            max_retained_utterances: 256,
            max_segments_per_utterance: 8,
            max_evidence: 256,
            recent_items: 32,
        }
    }
}

/// Hard ceilings on [`ConversationLimits`].
pub const LIMIT_CEILINGS: ConversationLimits = ConversationLimits {
    max_speakers: 256,
    max_retained_utterances: 4_096,
    max_segments_per_utterance: 64,
    max_evidence: 8_192,
    recent_items: 256,
};

impl ConversationConfig {
    /// Check bounds and bindings.
    pub fn validate(&self) -> Result<(), CeError> {
        let bad = |what: &str| {
            CeError::invalid_config(codes::INVALID_CONFIG, "invalid conversation configuration")
                .with_context("field", what.to_owned())
        };
        let l = &self.limits;
        let c = &LIMIT_CEILINGS;
        for (name, v, max) in [
            ("max_speakers", l.max_speakers, c.max_speakers),
            (
                "max_retained_utterances",
                l.max_retained_utterances,
                c.max_retained_utterances,
            ),
            (
                "max_segments_per_utterance",
                l.max_segments_per_utterance,
                c.max_segments_per_utterance,
            ),
            ("max_evidence", l.max_evidence, c.max_evidence),
            ("recent_items", l.recent_items, c.recent_items),
        ] {
            if v == 0 || v > max {
                return Err(bad(name));
            }
        }
        if self.backchannel_max_ms > 10_000 {
            return Err(bad("backchannel_max_ms"));
        }
        if self.bindings.len() > l.max_speakers as usize {
            return Err(bad("bindings"));
        }
        let mut streams: Vec<_> = self.bindings.iter().map(|b| b.stream).collect();
        streams.sort();
        streams.dedup();
        if streams.len() != self.bindings.len() {
            return Err(bad("bindings"));
        }
        Ok(())
    }

    /// Fingerprint of the configuration (labels excluded: they are personal
    /// data).
    pub fn fingerprint(&self) -> String {
        let streams: Vec<String> = self.bindings.iter().map(|b| b.stream.to_string()).collect();
        crate::voice::common::fingerprint(&format!(
            "conversation.v1|{streams:?}|{:?}|{}",
            self.limits, self.backchannel_max_ms
        ))
    }
}

/// Selects a speaker hypothesis in an assertion or correction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum SpeakerSelector {
    /// An existing hypothesis (a merged one resolves to its survivor).
    Existing(SpeakerId),
    /// The active hypothesis with this label, created if none exists.
    Label(SpeakerLabel),
    /// Explicitly unknown.
    Unknown,
    /// In an assertion only: withdraw earlier assertions from this time, so
    /// lower-precedence evidence applies again.
    Clear,
}

/// Who made an assertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssertionSource {
    /// The host application.
    Host,
    /// The person using it.
    User,
}

/// "From this moment, this speaker is talking" on one stream or on all
/// streams of the session. Holds until the next assertion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeakerAssertion {
    /// Stream, or all streams of the session.
    pub stream: Option<AudioStreamId>,
    /// Speaker.
    pub speaker: SpeakerSelector,
    /// Who asserts.
    pub source: AssertionSource,
    /// From when (runtime monotonic clock); `None` means now.
    pub from: Option<MonotonicTime>,
}

/// Maximum length of provider ids, evidence ids and provider labels.
pub const MAX_PROVIDER_FIELD_CHARS: usize = 128;

/// A provider's speaker label for an interval, normalized by its adapter.
/// The provider schema stays in the adapter; only this crosses into CE.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderEvidence {
    /// Provider id.
    pub provider: String,
    /// The provider's id for this item (deduplication key with `provider`).
    pub evidence_id: String,
    /// The provider's revision of the item; a revision not greater than the
    /// last applied one is ignored.
    pub revision: u32,
    /// Stream the interval belongs to.
    pub stream: AudioStreamId,
    /// Interval on the runtime monotonic clock [start, end).
    pub time_range: (MonotonicTime, MonotonicTime),
    /// The provider's label (session-local to the provider).
    pub label: String,
    /// The provider's score, uncalibrated.
    pub score: Option<f32>,
    /// Boundary uncertainty the provider states.
    pub boundary_uncertainty_ms: Option<u32>,
}

impl ProviderEvidence {
    /// Check fields.
    pub fn validate(&self) -> Result<(), CeError> {
        let bad = |what: &str| {
            CeError::invalid_input(codes::INVALID_EVIDENCE, "invalid provider evidence")
                .with_context("field", what.to_owned())
        };
        for (name, v) in [
            ("provider", &self.provider),
            ("evidence_id", &self.evidence_id),
            ("label", &self.label),
        ] {
            if v.is_empty()
                || v.chars().count() > MAX_PROVIDER_FIELD_CHARS
                || v.chars().any(char::is_control)
            {
                return Err(bad(name));
            }
        }
        if self.time_range.1 <= self.time_range.0 {
            return Err(bad("time_range"));
        }
        if self.score.is_some_and(|s| !s.is_finite()) {
            return Err(bad("score"));
        }
        Ok(())
    }
}

/// A correction requested by the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ConversationCorrection {
    /// Attribute one segment to another speaker (or unknown).
    Reassign {
        /// Segment.
        segment: SegmentId,
        /// New speaker.
        speaker: SpeakerSelector,
    },
    /// Merge `from` into `into`.
    Merge {
        /// Absorbed hypothesis.
        from: SpeakerId,
        /// Survivor.
        into: SpeakerId,
    },
    /// Move segments of `speaker` to a new hypothesis.
    Split {
        /// Source hypothesis.
        speaker: SpeakerId,
        /// Segments to move (currently attributed to `speaker`).
        segments: Vec<SegmentId>,
        /// Label of the new hypothesis.
        label: Option<SpeakerLabel>,
    },
    /// Stop attributing anything to `speaker` from now on.
    Retire {
        /// Hypothesis.
        speaker: SpeakerId,
    },
    /// Change a label.
    Relabel {
        /// Hypothesis.
        speaker: SpeakerId,
        /// New label.
        label: SpeakerLabel,
    },
}

/// Snapshot of a conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConversationStatus {
    /// Generation (increments on reset).
    pub generation: u64,
    /// Running (false once stopped).
    pub running: bool,
    /// Configuration fingerprint.
    pub config_fingerprint: String,
    /// All speaker hypotheses.
    pub speakers: Vec<SpeakerRef>,
    /// Segments not yet closed.
    pub open_segments: Vec<SpeakerSegment>,
    /// Turns that are open or paused.
    pub open_turns: Vec<Turn>,
    /// Most recent ended or cancelled turns (bounded).
    pub recent_turns: Vec<Turn>,
    /// Open overlaps.
    pub open_overlaps: Vec<OverlapInterval>,
    /// Most recent closed overlaps (bounded).
    pub recent_overlaps: Vec<OverlapInterval>,
    /// Counters.
    pub counters: ConversationCounters,
    /// Why it ended, once ended.
    pub ended: Option<ConversationEndReason>,
}

/// Why a conversation was reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationResetReason {
    /// Requested by the host.
    Requested,
}

/// A conversation event (`EventPayload::Conversation`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "conversation_event")]
#[non_exhaustive]
pub enum ConversationEvent {
    /// Assembly started.
    Started {
        /// Generation.
        generation: u64,
        /// Configuration fingerprint.
        config_fingerprint: String,
        /// Contract version.
        schema_version: u16,
    },
    /// A speaker hypothesis was created or changed.
    Speaker {
        /// Its current record.
        speaker: SpeakerRef,
        /// What happened.
        change: SpeakerChange,
    },
    /// A segment was published or revised.
    Segment(Box<SpeakerSegment>),
    /// A turn was published or revised.
    Turn(Box<Turn>),
    /// An overlap was published or revised.
    Overlap(Box<OverlapInterval>),
    /// A published item was superseded for a stated reason.
    Corrected(Correction),
    /// A bound was reached (reported once per episode).
    LimitReached {
        /// Which.
        kind: LimitKind,
        /// Its capacity.
        capacity: u32,
    },
    /// State was cleared; ids continue to increase.
    Reset {
        /// New generation.
        generation: u64,
        /// Why.
        reason: ConversationResetReason,
    },
    /// Assembly ended; nothing follows.
    Stopped {
        /// Why.
        reason: ConversationEndReason,
        /// Final counters.
        counters: ConversationCounters,
    },
}

impl ConversationEvent {
    /// Stable kind name.
    pub fn kind(&self) -> &'static str {
        match self {
            ConversationEvent::Started { .. } => "started",
            ConversationEvent::Speaker { .. } => "speaker",
            ConversationEvent::Segment(_) => "segment",
            ConversationEvent::Turn(_) => "turn",
            ConversationEvent::Overlap(_) => "overlap",
            ConversationEvent::Corrected(_) => "corrected",
            ConversationEvent::LimitReached { .. } => "limit_reached",
            ConversationEvent::Reset { .. } => "reset",
            ConversationEvent::Stopped { .. } => "stopped",
        }
    }

    /// Privacy class: who-spoke-when and labels are personal data;
    /// lifecycle is operational.
    pub fn data_class(&self) -> DataClass {
        match self {
            ConversationEvent::Started { .. }
            | ConversationEvent::LimitReached { .. }
            | ConversationEvent::Reset { .. }
            | ConversationEvent::Stopped { .. } => DataClass::Operational,
            _ => DataClass::Personal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_validated_and_never_shown_in_debug_output() {
        assert!(SpeakerLabel::parse("").is_err());
        assert!(SpeakerLabel::parse("   ").is_err());
        assert!(SpeakerLabel::parse("a\u{7}b").is_err());
        assert!(SpeakerLabel::parse(&"x".repeat(65)).is_err());
        let l = SpeakerLabel::parse("  Alice ").unwrap();
        assert_eq!(l.as_str(), "Alice");
        assert!(!format!("{l:?}").contains("Alice"));
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(json, "\"Alice\"");
        assert!(serde_json::from_str::<SpeakerLabel>("\"\"").is_err());
    }

    #[test]
    fn config_bounds_and_bindings_are_checked() {
        ConversationConfig::default().validate().unwrap();
        let mut c = ConversationConfig::default();
        c.limits.max_speakers = 0;
        assert!(c.validate().is_err());
        let mut c = ConversationConfig::default();
        c.limits.max_retained_utterances = LIMIT_CEILINGS.max_retained_utterances + 1;
        assert!(c.validate().is_err());
        let s = AudioStreamId::from_uuid(uuid::Uuid::from_u128(7));
        let c = ConversationConfig {
            bindings: vec![
                StreamBinding {
                    stream: s,
                    label: SpeakerLabel::parse("A").unwrap(),
                },
                StreamBinding {
                    stream: s,
                    label: SpeakerLabel::parse("B").unwrap(),
                },
            ],
            ..ConversationConfig::default()
        };
        assert!(c.validate().is_err());
        let json = serde_json::json!({"backchannel_max_ms": 500});
        let c: ConversationConfig = serde_json::from_value(json).unwrap();
        assert_eq!(c.backchannel_max_ms, 500);
        assert_eq!(c.limits, ConversationLimits::default());
    }

    #[test]
    fn evidence_is_validated() {
        let s = AudioStreamId::from_uuid(uuid::Uuid::from_u128(7));
        let ok = ProviderEvidence {
            provider: "example.diarizer".into(),
            evidence_id: "e1".into(),
            revision: 0,
            stream: s,
            time_range: (MonotonicTime::from_nanos(1), MonotonicTime::from_nanos(2)),
            label: "SPEAKER_00".into(),
            score: Some(0.7),
            boundary_uncertainty_ms: Some(40),
        };
        ok.validate().unwrap();
        let mut e = ok.clone();
        e.time_range.1 = e.time_range.0;
        assert!(e.validate().is_err());
        let mut e = ok.clone();
        e.score = Some(f32::NAN);
        assert!(e.validate().is_err());
        let mut e = ok;
        e.label = String::new();
        assert!(e.validate().is_err());
    }

    #[test]
    fn events_have_stable_tags_and_classes() {
        let e = ConversationEvent::LimitReached {
            kind: LimitKind::Speakers,
            capacity: 16,
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["conversation_event"], "limit_reached");
        assert_eq!(e.data_class(), DataClass::Operational);
        let c = ConversationEvent::Corrected(Correction {
            target: CorrectionTarget::Segment(SegmentId(3)),
            kind: CorrectionKind::Merged,
            superseded_revision: 0,
            revision: 1,
        });
        assert_eq!(c.data_class(), DataClass::Personal);
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["target"]["kind"], "segment");
        assert_eq!(v["target"]["id"], 3);
        assert_eq!(SpeakerId(4).to_string(), "spk-4");
    }
}
