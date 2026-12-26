//! Communication memory contracts (Phase 11, ADR-0037).
//!
//! Memory is an **opt-in**, bounded, in-process record of one session:
//!
//! * a journal of published events ([`TimelineEvent`]), the captured items;
//! * indexes over it for time and type retrieval;
//! * derived items with provenance: transcript spans linked to speakers
//!   ([`TranscriptSpan`]), media references ([`MediaSegmentRef`]) and clock
//!   maps ([`SyncMap`]);
//! * REWIND cursors ([`ReplayCursor`]) that replay or reconstruct a window
//!   of the session with explicit gaps and uncertainty.
//!
//! Memory records only when the session has `Retention` consent, its
//! retention is not `Ephemeral`, and the host starts memory with an
//! explicit [`MemoryPolicy`]. Anything missing or ambiguous refuses (fail
//! closed). No audio is ever retained: media references always say
//! `unavailable` / `not_retained` (plan D-04). Nothing is written to disk
//! (plan D-03). Memory is erased when the session closes, when `Retention`
//! consent is withdrawn, or when the host asks.
//!
//! Privacy: records keep the data class of the event they hold
//! (`Content` for transcripts, `Personal` for speakers and segments, and
//! so on). `Biometric` and `Secret` events are never recorded. Memory
//! events ([`MemoryEvent`]) are `Operational`: counts and ids, never text.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::conversation::{ClockDomain, SegmentId, SpeakerId};
use crate::error::CeError;
use crate::event::{EventPayload, EventSource, EventTopic};
use crate::ids::{AudioStreamId, EventId, SessionId};
use crate::orchestration::TimingUncertainty;
use crate::privacy::{DataClass, RetentionPolicy};
use crate::speech::RevisionStatus;
use crate::time::{MonotonicTime, WallTime};

/// Version of the memory contracts (and of journal records).
pub const MEMORY_SCHEMA_VERSION: u16 = 1;

/// Integrity algorithm of journal records. Non-cryptographic (plan D-06).
pub const INTEGRITY_ALGORITHM: &str = "fnv1a64";

/// Stable error codes.
pub mod codes {
    /// No memory exists for the session.
    pub const NOT_FOUND: &str = "memory.not_found";
    /// Memory already exists for the session (recording or stopped).
    pub const ALREADY_EXISTS: &str = "memory.already_exists";
    /// The policy is invalid.
    pub const INVALID_POLICY: &str = "memory.invalid_policy";
    /// The session has no granted `Retention` consent.
    pub const NO_CONSENT: &str = "memory.no_consent";
    /// The session's retention is `Ephemeral`: nothing may be retained.
    pub const EPHEMERAL_SESSION: &str = "memory.ephemeral_session";
    /// The policy's retention outlasts the session's.
    pub const RETENTION_EXCEEDS_SESSION: &str = "memory.retention_exceeds_session";
    /// The session is not active.
    pub const SESSION_NOT_OPEN: &str = "memory.session_not_open";
    /// Memory was revoked (consent withdrawn) and erased.
    pub const REVOKED: &str = "memory.revoked";
    /// The cursor does not exist in this session's memory.
    pub const UNKNOWN_CURSOR: &str = "memory.unknown_cursor";
    /// The cursor limit is reached.
    pub const CURSOR_CAPACITY: &str = "memory.cursor_capacity";
    /// A query or step request is invalid.
    pub const INVALID_QUERY: &str = "memory.invalid_query";
    /// The store failed; nothing was changed by the failed operation.
    pub const STORE_ERROR: &str = "memory.store_error";
    /// Erasure by subject is not supported: memory links no records to
    /// subjects.
    pub const SUBJECT_SCOPE_UNSUPPORTED: &str = "memory.subject_scope_unsupported";
}

// ---------------------------------------------------------------- policy

/// Classes of events memory can record. Each maps to event topics; see
/// ADR-0037. Anything else is never recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryClass {
    /// Phase 4 transcript revisions (`Content`).
    Transcript,
    /// Phase 10 speakers, segments, turns, overlaps and corrections
    /// (`Personal`).
    Conversation,
    /// Phase 5 semantic observations and context.
    Semantic,
    /// Phase 6 translation results and lifecycle.
    Translation,
    /// Session, stream and recognition lifecycle, and discontinuities
    /// (`Operational`).
    Lifecycle,
}

impl MemoryClass {
    /// Every class, in order.
    pub const ALL: [MemoryClass; 5] = [
        MemoryClass::Transcript,
        MemoryClass::Conversation,
        MemoryClass::Semantic,
        MemoryClass::Translation,
        MemoryClass::Lifecycle,
    ];

    /// Stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryClass::Transcript => "transcript",
            MemoryClass::Conversation => "conversation",
            MemoryClass::Semantic => "semantic",
            MemoryClass::Translation => "translation",
            MemoryClass::Lifecycle => "lifecycle",
        }
    }
}

/// What happens when the record limit is reached. There is no default:
/// the host chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExhaustionPolicy {
    /// Recording stops; what is recorded stays.
    Stop,
    /// The oldest records are released; the coverage start moves.
    DropOldest,
}

/// Bounds of one session's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryLimits {
    /// Journal records retained.
    pub max_records: u32,
    /// Serialized size of one record, bytes. Larger events are skipped and
    /// shown as a gap.
    pub max_record_bytes: u32,
    /// Open REWIND cursors.
    pub max_cursors: u32,
    /// Records returned by one query page or one REWIND step.
    pub max_page_records: u32,
}

impl Default for MemoryLimits {
    fn default() -> Self {
        Self {
            max_records: 4_096,
            max_record_bytes: 65_536,
            max_cursors: 4,
            max_page_records: 256,
        }
    }
}

/// Hard ceilings on [`MemoryLimits`].
pub const LIMIT_CEILINGS: MemoryLimits = MemoryLimits {
    max_records: 65_536,
    max_record_bytes: 1_048_576,
    max_cursors: 16,
    max_page_records: 4_096,
};

/// Longest purpose label, characters.
pub const MAX_PURPOSE_CHARS: usize = 64;

/// What the host allows memory to record, for what, and for how long.
///
/// There is no `Default`: every field is a host decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryPolicy {
    /// Why memory is kept (a short host label, e.g. `"rewind"`). Shown in
    /// status and on every replay window.
    pub purpose: String,
    /// Classes to record (at least one).
    pub classes: BTreeSet<MemoryClass>,
    /// How long records are kept: `session` or `bounded`. Never longer than
    /// the session's own retention. `ephemeral` is refused.
    pub retention: RetentionPolicy,
    /// What to do when `limits.max_records` is reached.
    pub on_full: ExhaustionPolicy,
    /// Bounds.
    #[serde(default)]
    pub limits: MemoryLimits,
}

impl MemoryPolicy {
    /// Check the policy on its own.
    pub fn validate(&self) -> Result<(), CeError> {
        let bad = |what: &str| {
            CeError::invalid_config(codes::INVALID_POLICY, "invalid memory policy")
                .with_context("field", what.to_owned())
        };
        let chars = self.purpose.chars().count();
        if chars == 0
            || chars > MAX_PURPOSE_CHARS
            || self.purpose.chars().any(char::is_control)
            || self.purpose.trim().is_empty()
        {
            return Err(bad("purpose"));
        }
        if self.classes.is_empty() {
            return Err(bad("classes"));
        }
        match self.retention {
            RetentionPolicy::Ephemeral => return Err(bad("retention")),
            RetentionPolicy::Bounded { max_ms: 0 } => return Err(bad("retention.max_ms")),
            _ => {}
        }
        let l = &self.limits;
        let c = &LIMIT_CEILINGS;
        for (name, v, max) in [
            ("max_records", l.max_records, c.max_records),
            ("max_record_bytes", l.max_record_bytes, c.max_record_bytes),
            ("max_cursors", l.max_cursors, c.max_cursors),
            ("max_page_records", l.max_page_records, c.max_page_records),
        ] {
            if v == 0 || v > max {
                return Err(bad(name));
            }
        }
        Ok(())
    }

    /// Check the policy against the session's own retention: memory never
    /// outlasts what the session allows.
    pub fn check_against_session(&self, session: &RetentionPolicy) -> Result<(), CeError> {
        let exceeds = || {
            CeError::invalid_config(
                codes::RETENTION_EXCEEDS_SESSION,
                "the memory retention outlasts the session's retention",
            )
        };
        match (session, &self.retention) {
            (RetentionPolicy::Ephemeral, _) => Err(CeError::invalid_config(
                codes::EPHEMERAL_SESSION,
                "the session's retention is ephemeral: nothing may be retained",
            )),
            // A session-scoped memory may last as long as the session.
            (RetentionPolicy::Session, _) => Ok(()),
            (RetentionPolicy::Bounded { max_ms: s }, RetentionPolicy::Bounded { max_ms: m })
                if m <= s =>
            {
                Ok(())
            }
            (RetentionPolicy::Bounded { .. }, _) => Err(exceeds()),
        }
    }

    /// Non-cryptographic fingerprint of the policy (`fnv1a64`).
    pub fn fingerprint(&self) -> String {
        crate::voice::common::fingerprint(&format!(
            "memory.v{MEMORY_SCHEMA_VERSION}|{}|{:?}|{:?}|{:?}|{:?}",
            self.purpose, self.classes, self.retention, self.on_full, self.limits
        ))
    }

    /// The retention as a duration, when bounded.
    pub fn ttl_ns(&self) -> Option<u64> {
        match self.retention {
            RetentionPolicy::Bounded { max_ms } => Some(max_ms.saturating_mul(1_000_000)),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------- journal

/// Integrity metadata of one record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordIntegrity {
    /// Algorithm ([`INTEGRITY_ALGORITHM`]).
    pub algorithm: String,
    /// Always `false`: detects accidental corruption, not tampering.
    pub cryptographic: bool,
    /// Digest of the record's canonical JSON with an empty digest field
    /// (16 hex digits). Computed and checked by `ce-memory`.
    pub digest: String,
}

/// One journal record: a published event as memory recorded it. This is a
/// **captured** item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineEvent {
    /// Record schema version ([`MEMORY_SCHEMA_VERSION`]).
    pub schema_version: u16,
    /// Journal sequence: 0-based and gap-free within one memory generation.
    pub seq: u64,
    /// The event's id.
    pub event_id: EventId,
    /// The event's position in the runtime's total order.
    pub event_sequence: u64,
    /// Session.
    pub session_id: SessionId,
    /// Event topic.
    pub topic: EventTopic,
    /// Event kind (`<payload kind>` or `<payload kind>.<sub kind>`).
    pub kind: String,
    /// Memory class.
    pub class: MemoryClass,
    /// Data class of the event.
    pub data_class: DataClass,
    /// Producer.
    pub source: EventSource,
    /// Clock of every time below.
    pub clock: ClockDomain,
    /// When the event happened: the start of the interval it describes, or
    /// the publication time.
    pub event_time: MonotonicTime,
    /// The interval the event describes, when it has one.
    pub interval: Option<(MonotonicTime, MonotonicTime)>,
    /// When memory recorded it.
    pub ingest_time: MonotonicTime,
    /// Wall time at publication (informational).
    pub wall_time: WallTime,
    /// Stream, when the event concerns one.
    pub stream: Option<AudioStreamId>,
    /// Utterance, when the event concerns one.
    pub utterance: Option<u64>,
    /// Revision of the item the event carries (transcript revision, segment
    /// revision...), when it has one.
    pub revision: Option<u32>,
    /// The event that caused this one.
    pub causation_id: Option<EventId>,
    /// Fingerprint of the policy in force.
    pub policy: String,
    /// Envelope schema version of the event.
    pub event_schema_version: u16,
    /// The event payload.
    pub payload: EventPayload,
    /// Integrity metadata.
    pub integrity: RecordIntegrity,
}

/// Why a record failed its integrity check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrityFailure {
    /// The digest does not match the record.
    DigestMismatch,
    /// The record's schema version is not one this build reads.
    UnsupportedSchema,
    /// The index names a record the store no longer holds.
    Missing,
}

// ---------------------------------------------------------------- items

/// Captured (recorded as published) or derived (computed from records).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// A journal record.
    Captured,
    /// Computed from journal records or observed metadata.
    Derived,
}

/// Who may retrieve an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// The host of the session that recorded it, through the engine, while
    /// `Retention` consent stands.
    Session,
}

/// Provenance and lifecycle of one returned item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryItem {
    /// Captured or derived.
    pub kind: ItemKind,
    /// Journal sequences it comes from (its own for a captured item).
    pub sources: Vec<u64>,
    /// Who may retrieve it.
    pub visibility: Visibility,
    /// When it expires, under a bounded retention (else at session close).
    pub expires_at: Option<MonotonicTime>,
}

/// One revision in a transcript's chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionLink {
    /// Revision number.
    pub revision: u32,
    /// Status.
    pub status: RevisionStatus,
    /// Journal sequence of the record.
    pub seq: u64,
    /// When it was recorded.
    pub ingest_time: MonotonicTime,
}

/// Speaker attribution of part of an utterance, from a recorded Phase 10
/// segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanSpeaker {
    /// Segment.
    pub segment: SegmentId,
    /// Segment revision used.
    pub revision: u32,
    /// Segment interval.
    pub time_range: (MonotonicTime, MonotonicTime),
    /// Speaker, or `None` where the attribution is unknown.
    pub speaker: Option<SpeakerId>,
    /// Journal sequence of the segment record.
    pub seq: u64,
}

/// One utterance's transcript as of a revision policy. A **derived** item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSpan {
    /// Stream.
    pub stream: AudioStreamId,
    /// Utterance.
    pub utterance: u64,
    /// Revision shown.
    pub revision: u32,
    /// Its status.
    pub status: RevisionStatus,
    /// Its text.
    pub text: String,
    /// Data class of the text (`Content`).
    pub text_class: DataClass,
    /// Frames on the stream's sample clock [start, end).
    pub frame_range: (u64, u64),
    /// Monotonic time [start, end).
    pub time_range: (MonotonicTime, MonotonicTime),
    /// Revisions recorded up to the one shown, oldest first.
    pub chain: Vec<RevisionLink>,
    /// Speakers, from recorded segments (empty when conversation is not
    /// recorded or no segment covers the utterance).
    pub speakers: Vec<SpanSpeaker>,
    /// Provenance.
    pub item: MemoryItem,
}

/// Media modality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    /// Captured audio.
    Audio,
}

/// Why media is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaUnavailable {
    /// The engine never retains audio (plan D-04; approval gate A-3).
    NotRetained,
}

/// Whether the media behind a reference can be retrieved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum MediaAvailability {
    /// Unavailable.
    Unavailable {
        /// Why.
        reason: MediaUnavailable,
    },
}

/// Format of referenced media, when known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFormat {
    /// Sample rate of the stream's sample clock.
    pub sample_rate: u32,
}

/// Opaque media reference id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MediaRefId(pub u64);

impl fmt::Display for MediaRefId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "media-{}", self.0)
    }
}

/// A reference to the media of one utterance. A **derived** item. It never
/// carries media: under this build the media is always unavailable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSegmentRef {
    /// Opaque id.
    pub id: MediaRefId,
    /// Modality.
    pub modality: Modality,
    /// Stream.
    pub stream: AudioStreamId,
    /// Utterance.
    pub utterance: u64,
    /// Frames on the stream's sample clock [start, end).
    pub frame_range: (u64, u64),
    /// Monotonic time [start, end).
    pub time_range: (MonotonicTime, MonotonicTime),
    /// Format, when known.
    pub format: Option<MediaFormat>,
    /// Integrity of the media: `None`, since nothing is retained.
    pub integrity: Option<RecordIntegrity>,
    /// Availability.
    pub availability: MediaAvailability,
    /// Provenance and access.
    pub item: MemoryItem,
}

// ---------------------------------------------------------------- sync map

/// Why a sync segment began.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "cause")]
pub enum SyncCause {
    /// The first timed observation of the stream.
    First,
    /// An explicit discontinuity event preceded it.
    Discontinuity,
    /// The frame-to-time offset moved by more than one frame plus 1 µs
    /// (ADR-0032 re-anchor rule).
    ReAnchor,
}

/// One calibrated stretch of a stream: within it, monotonic time is
/// `anchor_time + (frame − anchor_frame) / sample_rate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSegment {
    /// Index within the stream (0-based, never reused).
    pub index: u32,
    /// Why it began.
    pub cause: SyncCause,
    /// Anchor frame.
    pub anchor_frame: u64,
    /// Anchor time.
    pub anchor_time: MonotonicTime,
    /// Calibration interval: frames observed [first, last].
    pub frames: (u64, u64),
    /// Calibration interval: times observed [first, last].
    pub times: (MonotonicTime, MonotonicTime),
    /// Offset `anchor_time − media(anchor_frame)`, ns.
    pub offset_ns: i64,
    /// Least-squares rate deviation from the nominal rate, parts per
    /// billion. `None` until two points with distinct frames are seen.
    pub drift_ppb: Option<i64>,
    /// Points observed.
    pub points: u64,
    /// Largest deviation of an observed point from the segment's mapping,
    /// ns: the observed consistency of the map, not an absolute bound.
    pub max_residual_ns: u64,
}

/// An explicit discontinuity on a stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncDiscontinuity {
    /// Frame where audio resumed.
    pub resume_frame: u64,
    /// When it was published.
    pub at: MonotonicTime,
    /// Frames lost, when known.
    pub lost_frames: Option<u64>,
    /// What happened (`device_overflow`, `delivery_overflow`,
    /// `stream_restart`, `analysis_drop`, `format_change`).
    pub kind: String,
}

/// The clock map of one stream: sample-clock frames to the runtime's
/// monotonic clock. A **derived** item (from event metadata only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncMap {
    /// Stream.
    pub stream: AudioStreamId,
    /// Nominal sample rate, when known.
    pub sample_rate: Option<u32>,
    /// Target clock.
    pub clock: ClockDomain,
    /// Calibrated segments, oldest first (bounded; the oldest are released).
    pub segments: Vec<SyncSegment>,
    /// Explicit discontinuities, oldest first (bounded).
    pub discontinuities: Vec<SyncDiscontinuity>,
    /// Timed observations that could not be placed (no rate yet, no
    /// anchor, malformed range).
    pub uncalibrated: u64,
    /// Segments released by the bound.
    pub released_segments: u64,
    /// Absolute error of the monotonic times themselves. `unknown`: the
    /// engine never assumes device and host clocks are synchronized
    /// (ADR-0032).
    pub absolute: TimingUncertainty,
}

// ---------------------------------------------------------------- gaps

/// Why part of the session is missing from memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    /// Memory was not recording (before it started, after it stopped).
    NotRecorded,
    /// Recording stopped at the record limit.
    CapacityStopped,
    /// Records were released at the record limit (`drop_oldest`).
    CapacityReleased,
    /// Records expired under the retention.
    Expired,
    /// A store write failed; recording stopped.
    WriteFailed,
    /// An event exceeded the record size limit and was skipped.
    Oversized,
    /// A record failed its integrity check and is quarantined.
    Quarantined,
    /// Audio was lost upstream (a Phase 2 capture discontinuity).
    CaptureLoss,
}

/// A stretch missing from memory. `to: None` means open-ended (still
/// missing now).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    /// Start.
    pub from: MonotonicTime,
    /// End, if closed.
    pub to: Option<MonotonicTime>,
    /// Why.
    pub reason: GapReason,
    /// Stream, when the gap concerns one.
    pub stream: Option<AudioStreamId>,
    /// Journal sequence involved (quarantined record), if any.
    pub seq: Option<u64>,
}

/// The stretch of the session memory holds, by recording (ingest) time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Start: when recording began, or the ingest time of the oldest
    /// retained record once older ones were released or expired.
    pub from: MonotonicTime,
    /// Why records before `from` are missing.
    pub before: GapReason,
    /// End: when recording stopped, else the latest ingest time.
    pub to: MonotonicTime,
    /// Whether memory still records.
    pub recording: bool,
}

// ---------------------------------------------------------------- queries

/// A position on the timeline: (time, journal sequence). Pages resume
/// strictly after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TimelinePosition {
    /// Time.
    pub time: MonotonicTime,
    /// Journal sequence.
    pub seq: u64,
}

/// Time and type retrieval over the journal, ordered by (event time,
/// journal sequence).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimelineQuery {
    /// Earliest event time (inclusive).
    pub from: Option<MonotonicTime>,
    /// Latest event time (exclusive).
    pub to: Option<MonotonicTime>,
    /// Classes (empty: every recorded class).
    pub classes: BTreeSet<MemoryClass>,
    /// Kinds (empty: every kind).
    pub kinds: BTreeSet<String>,
    /// Stream filter.
    pub stream: Option<AudioStreamId>,
    /// Resume strictly after this position.
    pub after: Option<TimelinePosition>,
    /// Page size (`None`: the policy's `max_page_records`).
    pub limit: Option<u32>,
}

/// One page of a timeline query.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelinePage {
    /// Records, in timeline order.
    pub records: Vec<TimelineEvent>,
    /// Where the next page starts, when there is more.
    pub next: Option<TimelinePosition>,
    /// Gaps that intersect the queried interval.
    pub gaps: Vec<Gap>,
    /// Coverage now.
    pub coverage: Coverage,
    /// Records that failed verification while reading (now quarantined).
    pub quarantined: u32,
}

// ---------------------------------------------------------------- rewind

/// REWIND cursor id (unique within one memory).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CursorId(pub u32);

impl fmt::Display for CursorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cursor-{}", self.0)
    }
}

/// Which revisions a replay shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionPolicy {
    /// Reconstruction: windows over event time; each utterance at its
    /// latest recorded revision.
    Latest,
    /// Replay as it happened: windows over recording time; each utterance
    /// at the revision it had reached by the end of the window.
    AsRecorded,
}

/// State of a cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorState {
    /// Can step.
    Open,
    /// Past the end of a memory that no longer records.
    Ended,
    /// Closed (cancelled) by the host.
    Closed,
}

/// A REWIND cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayCursor {
    /// Id.
    pub id: CursorId,
    /// Authorized scope: this session's memory only.
    pub session_id: SessionId,
    /// Memory generation the cursor belongs to.
    pub generation: u64,
    /// Position (event time for `latest`, recording time for
    /// `as_recorded`).
    pub position: MonotonicTime,
    /// Records at `position` up to this journal sequence were returned.
    pub after_seq: Option<u64>,
    /// Classes replayed.
    pub classes: BTreeSet<MemoryClass>,
    /// Revision policy.
    pub revisions: RevisionPolicy,
    /// State.
    pub state: CursorState,
    /// Steps taken.
    pub steps: u64,
}

/// Open a cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RewindRequest {
    /// Start position (`None`: the coverage start).
    #[serde(default)]
    pub from: Option<MonotonicTime>,
    /// Classes (empty: every recorded class). Must be recorded classes.
    #[serde(default)]
    pub classes: BTreeSet<MemoryClass>,
    /// Revision policy.
    pub revisions: RevisionPolicy,
}

/// Longest REWIND step, ms.
pub const MAX_STEP_MS: u32 = 600_000;

/// Advance a cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRequest {
    /// Window length, ms (1..=[`MAX_STEP_MS`]).
    pub duration_ms: u32,
    /// Records at most (`None`: the policy's `max_page_records`). When hit,
    /// the window ends at the last record returned.
    #[serde(default)]
    pub max_records: Option<u32>,
}

/// Sync state of one stream for a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSummary {
    /// Stream.
    pub stream: AudioStreamId,
    /// Segments overlapping the window.
    pub segments: u32,
    /// Largest residual among them, ns (`None`: no calibrated segment
    /// overlaps the window).
    pub max_residual_ns: Option<u64>,
    /// Largest drift among them, ppb.
    pub max_drift_ppb: Option<i64>,
    /// Discontinuities inside the window.
    pub discontinuities: u32,
    /// Absolute error (`unknown`, ADR-0032).
    pub absolute: TimingUncertainty,
}

/// Purpose and consent provenance of what a window returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRef {
    /// The policy's purpose label.
    pub purpose: String,
    /// The policy's fingerprint.
    pub fingerprint: String,
    /// When `Retention` consent was granted (as the session recorded it).
    pub consent_granted_at: Option<WallTime>,
}

/// What one REWIND step returns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplayWindow {
    /// The cursor after the step.
    pub cursor: ReplayCursor,
    /// The window [start, end), on the cursor's time axis.
    pub window: (MonotonicTime, MonotonicTime),
    /// Records in the window, in order.
    pub records: Vec<TimelineEvent>,
    /// Transcript spans touched by the window, under the revision policy.
    pub transcripts: Vec<TranscriptSpan>,
    /// Media references of those utterances.
    pub media: Vec<MediaSegmentRef>,
    /// Clock map state of the streams involved.
    pub sync: Vec<SyncSummary>,
    /// Gaps that intersect the window.
    pub gaps: Vec<Gap>,
    /// Coverage now.
    pub coverage: Coverage,
    /// The record limit cut the window short.
    pub truncated: bool,
    /// Purpose and consent.
    pub policy: PolicyRef,
    /// Records that failed verification while reading (now quarantined).
    pub quarantined: u32,
}

// ---------------------------------------------------------------- status

/// Why memory stopped recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStopReason {
    /// The host stopped it.
    Requested,
    /// The record limit was reached under `stop`.
    CapacityFull,
    /// A store write failed.
    WriteFailed,
    /// The session closed (memory is then erased).
    SessionClosed,
    /// The runtime shut down (memory is then erased).
    Shutdown,
    /// `Retention` consent was withdrawn (memory is then erased).
    Revoked,
}

/// Lifecycle of a session's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum MemoryState {
    /// Recording.
    Recording,
    /// Not recording; what was recorded stays retrievable.
    Stopped {
        /// Why.
        reason: MemoryStopReason,
    },
    /// Consent was withdrawn: everything was erased; nothing is retrievable.
    Revoked,
}

/// Counters of one memory generation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCounters {
    /// Records written.
    pub recorded: u64,
    /// Events of a class the policy does not record.
    pub skipped_class: u64,
    /// Events never recordable (`Biometric`, `Secret`).
    pub skipped_privacy: u64,
    /// Events over the record size limit.
    pub skipped_oversize: u64,
    /// Records released at the limit (`drop_oldest`).
    pub released: u64,
    /// Records expired.
    pub expired: u64,
    /// Records quarantined by an integrity failure.
    pub quarantined: u64,
    /// Store writes that failed.
    pub write_failures: u64,
    /// Store reads that failed.
    pub read_failures: u64,
    /// Gaps dropped by the gap bound.
    pub gaps_dropped: u64,
}

/// Consent provenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentProvenance {
    /// When `Retention` consent was granted, as the session recorded it.
    pub granted_at: Option<WallTime>,
}

/// Retention disposition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionDisposition {
    /// The policy's retention.
    pub policy: RetentionPolicy,
    /// Always `true` in this build: memory is erased when the session
    /// closes, whatever the retention.
    pub erase_on_session_close: bool,
    /// When the oldest record expires (bounded retention).
    pub next_expiry: Option<MonotonicTime>,
}

/// The session record: scope, lifecycle, policy, retention, bounds and
/// resource use of one session's memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryStatus {
    /// Scope.
    pub session_id: SessionId,
    /// Generation (increments each time memory starts in the session).
    pub generation: u64,
    /// Lifecycle.
    pub state: MemoryState,
    /// Policy in force.
    pub policy: MemoryPolicy,
    /// Its fingerprint.
    pub policy_fingerprint: String,
    /// Consent provenance.
    pub consent: ConsentProvenance,
    /// Retention disposition.
    pub retention: RetentionDisposition,
    /// When recording started.
    pub started_at: MonotonicTime,
    /// When recording stopped.
    pub stopped_at: Option<MonotonicTime>,
    /// Coverage (`None` once revoked).
    pub coverage: Option<Coverage>,
    /// Journal records retained.
    pub records: u32,
    /// Serialized bytes of the retained records.
    pub record_bytes: u64,
    /// Utterances with a recorded transcript.
    pub utterances: u32,
    /// Media references.
    pub media_refs: u32,
    /// Streams with a clock map.
    pub streams: u32,
    /// Open cursors.
    pub cursors: u32,
    /// Gaps retained.
    pub gaps: u32,
    /// Counters.
    pub counters: MemoryCounters,
    /// Clock maps.
    pub sync: Vec<SyncMap>,
    /// Contract version.
    pub schema_version: u16,
}

/// What an erasure removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryErasure {
    /// Journal records.
    pub records: u64,
    /// Transcript revisions indexed.
    pub transcript_revisions: u64,
    /// Segment links indexed.
    pub segment_links: u64,
    /// Media references.
    pub media_refs: u64,
    /// Sync segments.
    pub sync_segments: u64,
    /// Cursors.
    pub cursors: u64,
    /// Gaps.
    pub gaps: u64,
    /// Store records that could not be removed.
    pub remaining: u64,
    /// Every category was recounted after erasure and found empty.
    pub verified: bool,
}

impl MemoryErasure {
    /// Total items erased.
    pub fn total(&self) -> u64 {
        self.records
            .saturating_add(self.transcript_revisions)
            .saturating_add(self.segment_links)
            .saturating_add(self.media_refs)
            .saturating_add(self.sync_segments)
            .saturating_add(self.cursors)
            .saturating_add(self.gaps)
    }

    /// Whether nothing remains.
    pub fn complete(&self) -> bool {
        self.remaining == 0 && self.verified
    }
}

// ---------------------------------------------------------------- events

/// Which limit was reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLimitKind {
    /// `max_records`.
    Records,
    /// `max_cursors`.
    Cursors,
}

/// Memory events. Always [`DataClass::Operational`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "memory_event")]
pub enum MemoryEvent {
    /// Recording started.
    Started {
        /// Generation.
        generation: u64,
        /// Policy fingerprint.
        policy_fingerprint: String,
        /// Classes recorded.
        classes: BTreeSet<MemoryClass>,
        /// Retention.
        retention: RetentionPolicy,
        /// Contract version.
        schema_version: u16,
    },
    /// A limit was reached (once per episode).
    LimitReached {
        /// Generation.
        generation: u64,
        /// Which.
        kind: MemoryLimitKind,
        /// Its value.
        capacity: u32,
        /// What happens now (`records` only).
        on_full: Option<ExhaustionPolicy>,
    },
    /// Records expired under the retention.
    Expired {
        /// Generation.
        generation: u64,
        /// Records expired in this sweep.
        records: u64,
    },
    /// A record failed its integrity check and was quarantined.
    Quarantined {
        /// Generation.
        generation: u64,
        /// Journal sequence.
        seq: u64,
        /// Why.
        failure: IntegrityFailure,
    },
    /// Recording stopped.
    Stopped {
        /// Generation.
        generation: u64,
        /// Why.
        reason: MemoryStopReason,
        /// Counters.
        counters: MemoryCounters,
    },
    /// Memory was erased.
    Erased {
        /// Generation.
        generation: u64,
        /// What was removed.
        report: MemoryErasure,
        /// Why (`requested`, `session_closed`, `shutdown`, `revoked`).
        reason: ErasureReason,
    },
}

impl MemoryEvent {
    /// Stable kind, safe to log.
    pub fn kind(&self) -> &'static str {
        match self {
            MemoryEvent::Started { .. } => "started",
            MemoryEvent::LimitReached { .. } => "limit_reached",
            MemoryEvent::Expired { .. } => "expired",
            MemoryEvent::Quarantined { .. } => "quarantined",
            MemoryEvent::Stopped { .. } => "stopped",
            MemoryEvent::Erased { .. } => "erased",
        }
    }
}

/// Why memory was erased.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErasureReason {
    /// The host asked.
    Requested,
    /// The session closed.
    SessionClosed,
    /// The runtime shut down.
    Shutdown,
    /// `Retention` consent was withdrawn.
    Revoked,
}

/// Result of a memory command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "memory_outcome")]
pub enum MemoryOutcome {
    /// Status (start, stop, status).
    Status(Box<MemoryStatus>),
    /// A timeline page.
    Page(Box<TimelinePage>),
    /// A cursor (open, seek, close).
    Cursor(Box<ReplayCursor>),
    /// A REWIND step.
    Window(Box<ReplayWindow>),
    /// An erasure.
    Erased(MemoryErasure),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> MemoryPolicy {
        MemoryPolicy {
            purpose: "rewind".into(),
            classes: [MemoryClass::Transcript].into_iter().collect(),
            retention: RetentionPolicy::Session,
            on_full: ExhaustionPolicy::Stop,
            limits: MemoryLimits::default(),
        }
    }

    #[test]
    fn policy_validation_fails_closed() {
        assert!(policy().validate().is_ok());
        let mut p = policy();
        p.purpose = " ".into();
        assert_eq!(p.validate().unwrap_err().code(), codes::INVALID_POLICY);
        let mut p = policy();
        p.classes.clear();
        assert!(p.validate().is_err());
        let mut p = policy();
        p.retention = RetentionPolicy::Ephemeral;
        assert!(p.validate().is_err());
        let mut p = policy();
        p.retention = RetentionPolicy::Bounded { max_ms: 0 };
        assert!(p.validate().is_err());
        let mut p = policy();
        p.limits.max_records = LIMIT_CEILINGS.max_records + 1;
        assert!(p.validate().is_err());
        let mut p = policy();
        p.limits.max_cursors = 0;
        assert!(p.validate().is_err());
        let mut p = policy();
        p.purpose = "a\u{7}b".into();
        assert!(p.validate().is_err());
    }

    #[test]
    fn memory_never_outlasts_the_session() {
        let p = policy();
        assert_eq!(
            p.check_against_session(&RetentionPolicy::Ephemeral)
                .unwrap_err()
                .code(),
            codes::EPHEMERAL_SESSION
        );
        assert!(p.check_against_session(&RetentionPolicy::Session).is_ok());
        assert_eq!(
            p.check_against_session(&RetentionPolicy::Bounded { max_ms: 1_000 })
                .unwrap_err()
                .code(),
            codes::RETENTION_EXCEEDS_SESSION
        );
        let mut b = policy();
        b.retention = RetentionPolicy::Bounded { max_ms: 500 };
        assert!(
            b.check_against_session(&RetentionPolicy::Bounded { max_ms: 500 })
                .is_ok()
        );
        assert!(
            b.check_against_session(&RetentionPolicy::Bounded { max_ms: 499 })
                .is_err()
        );
        assert!(b.check_against_session(&RetentionPolicy::Session).is_ok());
    }

    #[test]
    fn exhaustion_policy_has_no_default_and_policy_requires_it() {
        let json =
            r#"{"purpose":"rewind","classes":["transcript"],"retention":{"kind":"session"}}"#;
        assert!(serde_json::from_str::<MemoryPolicy>(json).is_err());
        let json = r#"{"purpose":"rewind","classes":["transcript"],"retention":{"kind":"session"},"on_full":"stop"}"#;
        let p: MemoryPolicy = serde_json::from_str(json).unwrap();
        assert_eq!(p.limits, MemoryLimits::default());
        assert_eq!(p.fingerprint(), policy().fingerprint());
    }

    #[test]
    fn memory_events_use_their_tag() {
        let e = MemoryEvent::Expired {
            generation: 1,
            records: 2,
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["memory_event"], "expired");
        assert_eq!(e.kind(), "expired");
    }
}
