//! The conversation assembler (ADR-0036).
//!
//! One [`Conversation`] per session. It is synchronous, deterministic and
//! bounded: every operation pushes the events it causes into an internal
//! buffer, which the caller drains with [`Conversation::drain_events`]. It
//! sees no text and no audio: [`UtteranceUpdate`] carries only the
//! utterance's identity, status and time span.
//!
//! Segments are recomputed per utterance from the evidence in force, in this
//! precedence (ADR-0036 §3):
//!
//! 1. a host correction of the segment (reassign or split);
//! 2. the latest speaker assertion in force at the interval's start;
//! 3. provider evidence covering the interval (conflicting labels give
//!    `Unknown { ConflictingEvidence }`);
//! 4. the stream's participant binding;
//! 5. otherwise `Unknown { NoEvidence }`.
//!
//! An utterance is cut into parts where the resolved speaker changes. Turns
//! and overlaps are then recomputed from all retained segments
//! ([`crate::floor`]) and only differences are published, each as the next
//! revision of the item; changes of who spoke publish a `Corrected` record.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use ce_core::conversation::{
    AssertionSource, Attribution, BoundaryStatus, ClockDomain, Confidence, ConversationConfig,
    ConversationCorrection, ConversationCounters, ConversationEndReason, ConversationEvent,
    ConversationResetReason, ConversationStatus, Correction, CorrectionKind, CorrectionTarget,
    EvidenceSource, LimitKind, MAX_TURN_SEGMENTS_LISTED, OverlapId, OverlapInterval, OverlapSource,
    OverlapStatus, ProviderEvidence, SegmentId, SegmentStatus, SpeakerAssertion, SpeakerChange,
    SpeakerId, SpeakerLabel, SpeakerProvenance, SpeakerRef, SpeakerSegment, SpeakerSelector,
    SpeakerStatus, Turn, TurnId, TurnKind, TurnStatus, UnknownReason, codes,
};
use ce_core::error::CeError;
use ce_core::ids::AudioStreamId;
use ce_core::speech::{RevisionStatus, TranscriptRevision};
use ce_core::time::MonotonicTime;

use crate::floor::{self, Draft, KindRef};

/// What the assembler needs from a transcript revision: identity, status and
/// span. No text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UtteranceUpdate {
    /// Stream.
    pub stream: AudioStreamId,
    /// Utterance within the stream.
    pub utterance: u64,
    /// Transcript revision.
    pub revision: u32,
    /// Transcript status.
    pub status: RevisionStatus,
    /// Frames on the stream's sample clock.
    pub frame_range: (u64, u64),
    /// Monotonic time.
    pub time_range: (MonotonicTime, MonotonicTime),
}

impl From<&TranscriptRevision> for UtteranceUpdate {
    fn from(r: &TranscriptRevision) -> Self {
        Self {
            stream: r.meta.stream,
            utterance: r.meta.utterance,
            revision: r.revision,
            status: r.status,
            frame_range: r.meta.frame_range,
            time_range: r.meta.time_range,
        }
    }
}

type UttKey = (AudioStreamId, u64);
type SegKey = (AudioStreamId, u64, u16);
/// Segment order: start, then stream, utterance and part.
type SegOrd = (MonotonicTime, AudioStreamId, u64, u16);

#[derive(Clone, Debug)]
struct Utt {
    last_revision: u32,
    status: SegmentStatus,
    frame_range: (u64, u64),
    time_range: (MonotonicTime, MonotonicTime),
    fragmented: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Speaker(SpeakerId),
    Unknown,
    Clear,
}

#[derive(Clone, Debug)]
struct Assertion {
    seq: u64,
    stream: Option<AudioStreamId>,
    target: Target,
    source: AssertionSource,
    from: MonotonicTime,
}

#[derive(Clone, Debug)]
struct Evidence {
    provider: String,
    revision: u32,
    stream: AudioStreamId,
    range: (MonotonicTime, MonotonicTime),
    /// `None`: the speaker limit was reached when the label first appeared.
    speaker: Option<SpeakerId>,
    score: Option<f32>,
    uncertainty: Option<u32>,
}

#[derive(Clone, Debug)]
struct Override {
    seq: u64,
    stream: AudioStreamId,
    utterance: u64,
    start: MonotonicTime,
    /// `None`: to the end of the utterance.
    end: Option<MonotonicTime>,
    /// `None`: asserted unknown.
    target: Option<SpeakerId>,
}

#[derive(Clone, Debug)]
struct Part {
    start: MonotonicTime,
    end: MonotonicTime,
    attribution: Attribution,
    uncertainty: Option<u32>,
    /// Length of the elementary interval the attribution was taken from.
    weight: Duration,
}

fn same_who(a: &Attribution, b: &Attribution) -> bool {
    match (a, b) {
        (Attribution::Unknown { reason: x }, Attribution::Unknown { reason: y }) => x == y,
        (Attribution::Speaker { speaker: x, .. }, Attribution::Speaker { speaker: y, .. }) => {
            x == y
        }
        _ => false,
    }
}

fn seg_ord(s: &SpeakerSegment) -> SegOrd {
    (s.time_range.0, s.stream, s.utterance, s.part)
}

/// Multi-speaker conversation state of one session.
pub struct Conversation {
    config: ConversationConfig,
    fingerprint: String,
    generation: u64,
    next_speaker: u32,
    next_segment: u64,
    next_turn: u64,
    next_overlap: u64,
    next_seq: u64,
    speakers: BTreeMap<SpeakerId, SpeakerRef>,
    provider_labels: BTreeMap<(String, String), Option<SpeakerId>>,
    bindings: BTreeMap<AudioStreamId, SpeakerId>,
    assertions: Vec<Assertion>,
    evidence: BTreeMap<(String, String), Evidence>,
    overrides: Vec<Override>,
    utts: BTreeMap<UttKey, Utt>,
    /// Highest released utterance per stream.
    released_utt: BTreeMap<AudioStreamId, u64>,
    /// Order key of the last released segment.
    released_key: Option<SegOrd>,
    /// Utterances starting before this are too late.
    horizon: Option<MonotonicTime>,
    /// The floor turn at the release cut.
    seed: Option<Draft>,
    segments: BTreeMap<SegKey, SpeakerSegment>,
    turns: BTreeMap<SegmentId, Turn>,
    overlaps: BTreeMap<(SegmentId, SegmentId), OverlapInterval>,
    history_turns: VecDeque<Turn>,
    history_overlaps: VecDeque<OverlapInterval>,
    counters: ConversationCounters,
    limits_active: Vec<LimitKind>,
    running: bool,
    stopping: bool,
    ended: Option<ConversationEndReason>,
    out: Vec<ConversationEvent>,
}

impl std::fmt::Debug for Conversation {
    // Labels are personal data: only shapes are shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conversation")
            .field("generation", &self.generation)
            .field("running", &self.running)
            .field("speakers", &self.speakers.len())
            .field("utterances", &self.utts.len())
            .field("segments", &self.segments.len())
            .field("turns", &self.turns.len())
            .field("overlaps", &self.overlaps.len())
            .field("counters", &self.counters)
            .finish()
    }
}

impl Conversation {
    /// Validate the configuration and start: `Started`, then a `Speaker`
    /// event per bound participant.
    pub fn start(config: ConversationConfig) -> Result<Self, CeError> {
        config.validate()?;
        let fingerprint = config.fingerprint();
        let mut c = Self {
            config,
            fingerprint,
            generation: 0,
            next_speaker: 1,
            next_segment: 1,
            next_turn: 1,
            next_overlap: 1,
            next_seq: 0,
            speakers: BTreeMap::new(),
            provider_labels: BTreeMap::new(),
            bindings: BTreeMap::new(),
            assertions: Vec::new(),
            evidence: BTreeMap::new(),
            overrides: Vec::new(),
            utts: BTreeMap::new(),
            released_utt: BTreeMap::new(),
            released_key: None,
            horizon: None,
            seed: None,
            segments: BTreeMap::new(),
            turns: BTreeMap::new(),
            overlaps: BTreeMap::new(),
            history_turns: VecDeque::new(),
            history_overlaps: VecDeque::new(),
            counters: ConversationCounters::default(),
            limits_active: Vec::new(),
            running: true,
            stopping: false,
            ended: None,
            out: Vec::new(),
        };
        c.out.push(ConversationEvent::Started {
            generation: 0,
            config_fingerprint: c.fingerprint.clone(),
            schema_version: ce_core::conversation::CONVERSATION_SCHEMA_VERSION,
        });
        c.bind_participants(MonotonicTime::default());
        Ok(c)
    }

    /// Events produced since the last drain, in order.
    pub fn drain_events(&mut self) -> Vec<ConversationEvent> {
        std::mem::take(&mut self.out)
    }

    /// Whether it still assembles.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Counters.
    pub fn counters(&self) -> ConversationCounters {
        self.counters
    }

    fn bind_participants(&mut self, at: MonotonicTime) {
        let bindings = self.config.bindings.clone();
        for b in bindings {
            let id = match self.active_by_label(&b.label) {
                Some(id) => id,
                None => self.create_speaker(EvidenceSource::StreamBinding, Some(b.label), None, at),
            };
            self.bindings.insert(b.stream, id);
        }
    }

    fn create_speaker(
        &mut self,
        source: EvidenceSource,
        label: Option<SpeakerLabel>,
        provider_label: Option<String>,
        at: MonotonicTime,
    ) -> SpeakerId {
        let id = SpeakerId(self.next_speaker);
        self.next_speaker += 1;
        let r = SpeakerRef {
            id,
            generation: self.generation,
            revision: 0,
            status: SpeakerStatus::Active,
            label,
            provenance: SpeakerProvenance {
                source,
                provider_label,
                created_at: at,
            },
        };
        self.speakers.insert(id, r.clone());
        self.out.push(ConversationEvent::Speaker {
            speaker: r,
            change: SpeakerChange::Created,
        });
        id
    }

    fn has_speaker_room(&mut self) -> bool {
        if self.speakers.len() < self.config.limits.max_speakers as usize {
            return true;
        }
        self.limit(LimitKind::Speakers, self.config.limits.max_speakers);
        false
    }

    fn limit(&mut self, kind: LimitKind, capacity: u32) {
        if !self.limits_active.contains(&kind) {
            self.limits_active.push(kind);
            self.counters.limits_reached += 1;
            self.out
                .push(ConversationEvent::LimitReached { kind, capacity });
        }
    }

    fn limit_cleared(&mut self, kind: LimitKind) {
        self.limits_active.retain(|k| *k != kind);
    }

    fn active_by_label(&self, label: &SpeakerLabel) -> Option<SpeakerId> {
        self.speakers
            .values()
            .find(|s| s.status == SpeakerStatus::Active && s.label.as_ref() == Some(label))
            .map(|s| s.id)
    }

    /// Follow merges to the surviving hypothesis.
    fn resolve(&self, mut id: SpeakerId) -> Option<SpeakerId> {
        for _ in 0..=self.speakers.len() {
            match self.speakers.get(&id)?.status {
                SpeakerStatus::Merged { into } => id = into,
                _ => return Some(id),
            }
        }
        None
    }

    /// The surviving hypothesis, if it takes attributions at `at`.
    fn usable(&self, id: SpeakerId, at: MonotonicTime) -> Option<SpeakerId> {
        let r = self.resolve(id)?;
        match self.speakers.get(&r)?.status {
            SpeakerStatus::Retired { at: t } if t <= at => None,
            _ => Some(r),
        }
    }

    fn not_running() -> CeError {
        CeError::lifecycle(codes::NOT_FOUND, "the conversation has stopped")
    }

    // ----- inputs ---------------------------------------------------------

    /// Apply a transcript revision (stale, duplicate and late ones are
    /// counted and ignored).
    pub fn apply(&mut self, u: UtteranceUpdate) {
        if !self.running {
            return;
        }
        let key = (u.stream, u.utterance);
        let status = match u.status {
            RevisionStatus::Partial => SegmentStatus::Open,
            RevisionStatus::Final => SegmentStatus::Closed,
            RevisionStatus::Cancelled => SegmentStatus::Cancelled,
        };
        let start = u.time_range.0;
        let end = u.time_range.1.max(start);
        if let Some(existing) = self.utts.get_mut(&key) {
            if existing.status != SegmentStatus::Open || u.revision <= existing.last_revision {
                self.counters.revisions_stale += 1;
                return;
            }
            existing.last_revision = u.revision;
            existing.status = status;
            existing.frame_range = u.frame_range;
            existing.time_range = (start, end);
        } else {
            if self
                .released_utt
                .get(&u.stream)
                .is_some_and(|&r| u.utterance <= r)
            {
                self.counters.revisions_stale += 1;
                return;
            }
            let ord = (start, u.stream, u.utterance, 0);
            if self.horizon.is_some_and(|h| start < h)
                || self.released_key.is_some_and(|k| ord <= k)
            {
                self.counters.revisions_too_late += 1;
                return;
            }
            let cap = self.config.limits.max_retained_utterances;
            if self.utts.len() >= cap as usize && !self.release_oldest() {
                self.counters.revisions_over_capacity += 1;
                self.limit(LimitKind::RetainedUtterances, cap);
                return;
            }
            self.limit_cleared(LimitKind::RetainedUtterances);
            self.utts.insert(
                key,
                Utt {
                    last_revision: u.revision,
                    status,
                    frame_range: u.frame_range,
                    time_range: (start, end),
                    fragmented: false,
                },
            );
        }
        self.counters.revisions_applied += 1;
        self.refresh(&[key], CorrectionKind::LateEvidence);
    }

    /// Recognition of `stream` ended: utterances still open are cancelled.
    pub fn stream_ended(&mut self, stream: AudioStreamId) {
        if !self.running {
            return;
        }
        let dirty: Vec<UttKey> = self
            .utts
            .iter_mut()
            .filter(|(k, u)| k.0 == stream && u.status == SegmentStatus::Open)
            .map(|(k, u)| {
                u.status = SegmentStatus::Cancelled;
                *k
            })
            .collect();
        if !dirty.is_empty() {
            self.refresh(&dirty, CorrectionKind::LateEvidence);
        }
    }

    fn select(
        &mut self,
        sel: &SpeakerSelector,
        source: EvidenceSource,
        at: MonotonicTime,
    ) -> Result<Target, CeError> {
        match sel {
            SpeakerSelector::Unknown => Ok(Target::Unknown),
            SpeakerSelector::Clear => Ok(Target::Clear),
            SpeakerSelector::Existing(id) => {
                let r = self.resolve(*id).ok_or_else(|| {
                    CeError::invalid_input(codes::UNKNOWN_SPEAKER, "no such speaker")
                })?;
                if self.usable(r, at).is_none() {
                    return Err(CeError::invalid_input(
                        codes::SPEAKER_RETIRED,
                        "the speaker was retired",
                    ));
                }
                Ok(Target::Speaker(r))
            }
            SpeakerSelector::Label(l) => {
                if let Some(id) = self.active_by_label(l) {
                    return Ok(Target::Speaker(id));
                }
                if !self.has_speaker_room() {
                    return Err(CeError::new(
                        ce_core::error::ErrorCategory::QueueSaturated,
                        codes::SPEAKER_CAPACITY,
                        "the speaker limit is reached",
                    ));
                }
                Ok(Target::Speaker(self.create_speaker(
                    source,
                    Some(l.clone()),
                    None,
                    at,
                )))
            }
        }
    }

    fn stored_evidence(&self) -> usize {
        self.assertions.len() + self.evidence.len() + self.overrides.len()
    }

    /// Make room for `n` evidence items, releasing what can no longer
    /// affect retained or future utterances.
    fn ensure_evidence_room(&mut self, n: usize) -> Result<(), CeError> {
        let cap = self.config.limits.max_evidence as usize;
        if self.stored_evidence() + n <= cap {
            return Ok(());
        }
        self.prune_evidence();
        if self.stored_evidence() + n <= cap {
            self.limit_cleared(LimitKind::Evidence);
            return Ok(());
        }
        self.limit(LimitKind::Evidence, self.config.limits.max_evidence);
        Err(CeError::new(
            ce_core::error::ErrorCategory::QueueSaturated,
            codes::EVIDENCE_CAPACITY,
            "the conversation's evidence limit is reached",
        ))
    }

    /// Drop evidence that ends before every retained utterance starts and
    /// advance the horizon to there, so that no later utterance can need it.
    fn prune_evidence(&mut self) {
        let Some(h) = self
            .utts
            .values()
            .map(|u| u.time_range.0)
            .min()
            .or(self.horizon)
        else {
            return;
        };
        let h = self.horizon.map_or(h, |x| x.max(h));
        self.horizon = Some(h);
        self.evidence.retain(|_, e| e.range.1 > h);
        let utts = &self.utts;
        self.overrides
            .retain(|o| utts.contains_key(&(o.stream, o.utterance)));
        // Per scope keep the latest assertion in force at the horizon.
        let mut keep: BTreeMap<Option<AudioStreamId>, (MonotonicTime, u64)> = BTreeMap::new();
        for a in self.assertions.iter().filter(|a| a.from <= h) {
            let e = keep.entry(a.stream).or_insert((a.from, a.seq));
            if (a.from, a.seq) > *e {
                *e = (a.from, a.seq);
            }
        }
        self.assertions
            .retain(|a| a.from > h || keep.get(&a.stream).map(|k| k.1) == Some(a.seq));
    }

    /// Record who is speaking from `assertion.from` (or `now`).
    pub fn assert_speaker(
        &mut self,
        assertion: &SpeakerAssertion,
        now: MonotonicTime,
    ) -> Result<(), CeError> {
        if !self.running {
            return Err(Self::not_running());
        }
        let from = assertion.from.unwrap_or(now);
        self.ensure_evidence_room(1)?;
        let source = match assertion.source {
            AssertionSource::Host => EvidenceSource::HostAssertion,
            AssertionSource::User => EvidenceSource::UserAssertion,
        };
        let target = self.select(&assertion.speaker, source, from)?;
        self.next_seq += 1;
        self.assertions.push(Assertion {
            seq: self.next_seq,
            stream: assertion.stream,
            target,
            source: assertion.source,
            from,
        });
        self.counters.assertions += 1;
        let all: Vec<UttKey> = self.utts.keys().copied().collect();
        self.refresh(&all, CorrectionKind::LateEvidence);
        Ok(())
    }

    /// Apply normalized provider evidence.
    pub fn submit_evidence(
        &mut self,
        e: &ProviderEvidence,
        now: MonotonicTime,
    ) -> Result<(), CeError> {
        if !self.running {
            return Err(Self::not_running());
        }
        e.validate()?;
        let key = (e.provider.clone(), e.evidence_id.clone());
        let previous = self
            .evidence
            .get(&key)
            .map(|p| (p.revision, p.stream, p.range));
        if previous.is_some_and(|(r, ..)| e.revision <= r) {
            self.counters.evidence_stale += 1;
            return Ok(());
        }
        if self.horizon.is_some_and(|h| e.time_range.1 <= h) {
            self.counters.evidence_too_late += 1;
            return Ok(());
        }
        if previous.is_none() {
            self.ensure_evidence_room(1)?;
        }
        let label_key = (e.provider.clone(), e.label.clone());
        let speaker = match self.provider_labels.get(&label_key) {
            Some(s) => *s,
            None => {
                let s = if self.has_speaker_room() {
                    Some(self.create_speaker(
                        EvidenceSource::Provider {
                            provider: e.provider.clone(),
                        },
                        None,
                        Some(e.label.clone()),
                        now,
                    ))
                } else {
                    None
                };
                self.provider_labels.insert(label_key, s);
                s
            }
        };
        self.evidence.insert(
            key,
            Evidence {
                provider: e.provider.clone(),
                revision: e.revision,
                stream: e.stream,
                range: e.time_range,
                speaker,
                score: e.score,
                uncertainty: e.boundary_uncertainty_ms,
            },
        );
        self.counters.evidence_applied += 1;
        let streams = [Some(e.stream), previous.map(|p| p.1)];
        let dirty: Vec<UttKey> = self
            .utts
            .keys()
            .filter(|k| streams.contains(&Some(k.0)))
            .copied()
            .collect();
        self.refresh(&dirty, CorrectionKind::LateEvidence);
        Ok(())
    }

    fn invalid_correction(msg: &'static str) -> CeError {
        CeError::invalid_input(codes::INVALID_CORRECTION, msg)
    }

    fn segment_by_id(&self, id: SegmentId) -> Option<&SpeakerSegment> {
        self.segments.values().find(|s| s.id == id)
    }

    fn active_speaker(&self, id: SpeakerId) -> Result<&SpeakerRef, CeError> {
        let s = self
            .speakers
            .get(&id)
            .ok_or_else(|| CeError::invalid_input(codes::UNKNOWN_SPEAKER, "no such speaker"))?;
        match s.status {
            SpeakerStatus::Active => Ok(s),
            SpeakerStatus::Merged { .. } => Err(Self::invalid_correction(
                "the speaker was merged into another",
            )),
            SpeakerStatus::Retired { .. } => Err(CeError::invalid_input(
                codes::SPEAKER_RETIRED,
                "the speaker was retired",
            )),
        }
    }

    fn change_speaker(
        &mut self,
        id: SpeakerId,
        change: SpeakerChange,
        f: impl FnOnce(&mut SpeakerRef),
    ) {
        if let Some(s) = self.speakers.get_mut(&id) {
            f(s);
            s.revision += 1;
            let speaker = s.clone();
            self.out
                .push(ConversationEvent::Speaker { speaker, change });
        }
    }

    fn label_taken(&self, label: &SpeakerLabel, except: Option<SpeakerId>) -> bool {
        self.active_by_label(label)
            .is_some_and(|id| Some(id) != except)
    }

    /// Apply a host correction.
    pub fn correct(
        &mut self,
        c: &ConversationCorrection,
        now: MonotonicTime,
    ) -> Result<(), CeError> {
        if !self.running {
            return Err(Self::not_running());
        }
        match c {
            ConversationCorrection::Reassign { segment, speaker } => {
                let seg = self.segment_by_id(*segment).cloned().ok_or_else(|| {
                    CeError::invalid_input(codes::UNKNOWN_SEGMENT, "no such retained segment")
                })?;
                if !matches!(seg.status, SegmentStatus::Open | SegmentStatus::Closed) {
                    return Err(Self::invalid_correction("the segment was cancelled"));
                }
                if matches!(speaker, SpeakerSelector::Clear) {
                    return Err(Self::invalid_correction(
                        "clear is only valid in assertions",
                    ));
                }
                self.ensure_evidence_room(1)?;
                let target =
                    match self.select(speaker, EvidenceSource::Correction, seg.time_range.0)? {
                        Target::Speaker(id) => Some(id),
                        _ => None,
                    };
                self.push_override(&seg, target);
                self.refresh(&[(seg.stream, seg.utterance)], CorrectionKind::Reassigned);
            }
            ConversationCorrection::Merge { from, into } => {
                self.active_speaker(*from)?;
                self.active_speaker(*into)?;
                if from == into {
                    return Err(Self::invalid_correction(
                        "a speaker cannot merge into itself",
                    ));
                }
                let into = *into;
                self.change_speaker(*from, SpeakerChange::Merged { into }, |s| {
                    s.status = SpeakerStatus::Merged { into };
                });
                let all: Vec<UttKey> = self.utts.keys().copied().collect();
                self.refresh(&all, CorrectionKind::Merged);
            }
            ConversationCorrection::Split {
                speaker,
                segments,
                label,
            } => {
                self.active_speaker(*speaker)?;
                if segments.is_empty() || segments.len() > MAX_TURN_SEGMENTS_LISTED {
                    return Err(Self::invalid_correction("a split moves 1 to 64 segments"));
                }
                let mut moved = Vec::new();
                for id in segments {
                    let seg = self.segment_by_id(*id).cloned().ok_or_else(|| {
                        CeError::invalid_input(codes::UNKNOWN_SEGMENT, "no such retained segment")
                    })?;
                    if seg.attribution.speaker() != Some(*speaker)
                        || !matches!(seg.status, SegmentStatus::Open | SegmentStatus::Closed)
                    {
                        return Err(Self::invalid_correction(
                            "every split segment must be attributed to the speaker",
                        ));
                    }
                    moved.push(seg);
                }
                if label.as_ref().is_some_and(|l| self.label_taken(l, None)) {
                    return Err(Self::invalid_correction("the label is in use"));
                }
                self.ensure_evidence_room(moved.len())?;
                if !self.has_speaker_room() {
                    return Err(CeError::new(
                        ce_core::error::ErrorCategory::QueueSaturated,
                        codes::SPEAKER_CAPACITY,
                        "the speaker limit is reached",
                    ));
                }
                let id = SpeakerId(self.next_speaker);
                self.next_speaker += 1;
                let r = SpeakerRef {
                    id,
                    generation: self.generation,
                    revision: 0,
                    status: SpeakerStatus::Active,
                    label: label.clone(),
                    provenance: SpeakerProvenance {
                        source: EvidenceSource::Correction,
                        provider_label: None,
                        created_at: now,
                    },
                };
                self.speakers.insert(id, r.clone());
                self.out.push(ConversationEvent::Speaker {
                    speaker: r,
                    change: SpeakerChange::Split { from: *speaker },
                });
                let mut dirty = BTreeSet::new();
                for seg in &moved {
                    self.push_override(seg, Some(id));
                    dirty.insert((seg.stream, seg.utterance));
                }
                let dirty: Vec<UttKey> = dirty.into_iter().collect();
                self.refresh(&dirty, CorrectionKind::Split);
            }
            ConversationCorrection::Retire { speaker } => {
                self.active_speaker(*speaker)?;
                self.change_speaker(*speaker, SpeakerChange::Retired, |s| {
                    s.status = SpeakerStatus::Retired { at: now };
                });
                let all: Vec<UttKey> = self.utts.keys().copied().collect();
                self.refresh(&all, CorrectionKind::LateEvidence);
            }
            ConversationCorrection::Relabel { speaker, label } => {
                self.active_speaker(*speaker)?;
                if self.label_taken(label, Some(*speaker)) {
                    return Err(Self::invalid_correction("the label is in use"));
                }
                let label = label.clone();
                self.change_speaker(*speaker, SpeakerChange::Relabelled, |s| {
                    s.label = Some(label);
                });
            }
        }
        Ok(())
    }

    fn push_override(&mut self, seg: &SpeakerSegment, target: Option<SpeakerId>) {
        self.next_seq += 1;
        self.overrides.push(Override {
            seq: self.next_seq,
            stream: seg.stream,
            utterance: seg.utterance,
            start: seg.time_range.0,
            end: (seg.status != SegmentStatus::Open).then_some(seg.time_range.1),
            target,
        });
    }

    /// Clear all state; ids keep increasing. `Reset`, then a `Speaker`
    /// event per bound participant.
    pub fn reset(&mut self, now: MonotonicTime) {
        if !self.running {
            return;
        }
        self.generation += 1;
        self.speakers.clear();
        self.provider_labels.clear();
        self.bindings.clear();
        self.assertions.clear();
        self.evidence.clear();
        self.overrides.clear();
        self.utts.clear();
        self.released_utt.clear();
        self.released_key = None;
        self.horizon = None;
        self.seed = None;
        self.segments.clear();
        self.turns.clear();
        self.overlaps.clear();
        self.history_turns.clear();
        self.history_overlaps.clear();
        self.limits_active.clear();
        self.out.push(ConversationEvent::Reset {
            generation: self.generation,
            reason: ConversationResetReason::Requested,
        });
        self.bind_participants(now);
    }

    /// End assembly: open utterances are cancelled, the floor turn ends, and
    /// `Stopped` is the last event.
    pub fn stop(&mut self, reason: ConversationEndReason) {
        if !self.running {
            return;
        }
        let dirty: Vec<UttKey> = self
            .utts
            .iter_mut()
            .filter(|(_, u)| u.status == SegmentStatus::Open)
            .map(|(k, u)| {
                u.status = SegmentStatus::Cancelled;
                *k
            })
            .collect();
        self.stopping = true;
        self.refresh(&dirty, CorrectionKind::LateEvidence);
        self.running = false;
        self.ended = Some(reason);
        self.out.push(ConversationEvent::Stopped {
            reason,
            counters: self.counters,
        });
    }

    // ----- attribution ----------------------------------------------------

    fn attribute(
        &self,
        stream: AudioStreamId,
        utt: u64,
        a: MonotonicTime,
        b: MonotonicTime,
    ) -> (Attribution, Option<u32>) {
        // 1. Corrections.
        if let Some(o) = self
            .overrides
            .iter()
            .filter(|o| {
                o.stream == stream
                    && o.utterance == utt
                    && o.start <= a
                    && o.end.is_none_or(|e| a < e)
            })
            .max_by_key(|o| o.seq)
        {
            match o.target {
                None => {
                    return (
                        Attribution::Unknown {
                            reason: UnknownReason::AssertedUnknown,
                        },
                        None,
                    );
                }
                Some(id) => {
                    if let Some(r) = self.usable(id, a) {
                        return (
                            Attribution::Speaker {
                                speaker: r,
                                confidence: Confidence::Declared,
                                source: EvidenceSource::Correction,
                            },
                            None,
                        );
                    }
                }
            }
        }
        // 2. Assertions.
        if let Some(x) = self
            .assertions
            .iter()
            .filter(|x| x.from <= a && x.stream.is_none_or(|s| s == stream))
            .max_by_key(|x| (x.from, x.stream.is_some(), x.seq))
        {
            match x.target {
                Target::Clear => {}
                Target::Unknown => {
                    return (
                        Attribution::Unknown {
                            reason: UnknownReason::AssertedUnknown,
                        },
                        None,
                    );
                }
                Target::Speaker(id) => {
                    if let Some(r) = self.usable(id, a) {
                        let source = match x.source {
                            AssertionSource::Host => EvidenceSource::HostAssertion,
                            AssertionSource::User => EvidenceSource::UserAssertion,
                        };
                        return (
                            Attribution::Speaker {
                                speaker: r,
                                confidence: Confidence::Declared,
                                source,
                            },
                            None,
                        );
                    }
                }
            }
        }
        // 3. Provider evidence.
        let mut found: Option<(SpeakerId, Option<f32>, &str, Option<u32>)> = None;
        let mut conflict = false;
        let mut capacity = false;
        for e in self.evidence.values() {
            let covers = if a < b {
                e.range.0 <= a && b <= e.range.1
            } else {
                e.range.0 <= a && a < e.range.1
            };
            if e.stream != stream || !covers {
                continue;
            }
            let Some(id) = e.speaker else {
                capacity = true;
                continue;
            };
            let Some(r) = self.usable(id, a) else {
                continue;
            };
            match &mut found {
                None => found = Some((r, e.score, e.provider.as_str(), e.uncertainty)),
                Some((s, score, provider, unc)) => {
                    if *s != r {
                        conflict = true;
                    } else {
                        *score = match (*score, e.score) {
                            (Some(x), Some(y)) => Some(x.max(y)),
                            (x, y) => x.or(y),
                        };
                        if e.provider.as_str() < *provider {
                            *provider = e.provider.as_str();
                        }
                        *unc = (*unc).max(e.uncertainty);
                    }
                }
            }
        }
        if conflict {
            return (
                Attribution::Unknown {
                    reason: UnknownReason::ConflictingEvidence,
                },
                None,
            );
        }
        if let Some((r, score, provider, unc)) = found {
            return (
                Attribution::Speaker {
                    speaker: r,
                    confidence: score
                        .map_or(Confidence::Unscored, |score| Confidence::Provider { score }),
                    source: EvidenceSource::Provider {
                        provider: provider.to_owned(),
                    },
                },
                unc,
            );
        }
        if capacity {
            return (
                Attribution::Unknown {
                    reason: UnknownReason::SpeakerCapacity,
                },
                None,
            );
        }
        // 4. Stream binding.
        if let Some(r) = self
            .bindings
            .get(&stream)
            .and_then(|id| self.usable(*id, a))
        {
            return (
                Attribution::Speaker {
                    speaker: r,
                    confidence: Confidence::Declared,
                    source: EvidenceSource::StreamBinding,
                },
                None,
            );
        }
        (
            Attribution::Unknown {
                reason: UnknownReason::NoEvidence,
            },
            None,
        )
    }

    fn parts(&mut self, key: UttKey) -> Vec<Part> {
        let Some(u) = self.utts.get(&key).cloned() else {
            return Vec::new();
        };
        let (stream, utt) = key;
        let (t0, t1) = u.time_range;
        let mut cuts: BTreeSet<MonotonicTime> = BTreeSet::new();
        let mut cut = |t: MonotonicTime| {
            if t0 < t && t < t1 {
                cuts.insert(t);
            }
        };
        for o in self
            .overrides
            .iter()
            .filter(|o| o.stream == stream && o.utterance == utt)
        {
            cut(o.start);
            if let Some(e) = o.end {
                cut(e);
            }
        }
        for a in self
            .assertions
            .iter()
            .filter(|a| a.stream.is_none_or(|s| s == stream))
        {
            cut(a.from);
        }
        for e in self.evidence.values().filter(|e| e.stream == stream) {
            cut(e.range.0);
            cut(e.range.1);
        }
        for s in self.speakers.values() {
            if let SpeakerStatus::Retired { at } = s.status {
                cut(at);
            }
        }
        let mut bounds = vec![t0];
        bounds.extend(cuts);
        bounds.push(t1);
        let mut parts: Vec<Part> = Vec::new();
        for w in bounds.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a == b && bounds.len() > 2 {
                continue;
            }
            let (attribution, uncertainty) = self.attribute(stream, utt, a, b);
            let weight = b.saturating_since(a);
            match parts.last_mut() {
                Some(p) if same_who(&p.attribution, &attribution) => {
                    p.end = b;
                    p.uncertainty = p.uncertainty.max(uncertainty);
                    if weight > p.weight {
                        p.attribution = attribution;
                        p.weight = weight;
                    }
                }
                _ => parts.push(Part {
                    start: a,
                    end: b,
                    attribution,
                    uncertainty,
                    weight,
                }),
            }
        }
        let max = self.config.limits.max_segments_per_utterance as usize;
        if parts.len() > max {
            let keep = max - 1;
            let start = parts[keep].start;
            parts.truncate(keep);
            parts.push(Part {
                start,
                end: t1,
                attribution: Attribution::Unknown {
                    reason: UnknownReason::Fragmented,
                },
                uncertainty: None,
                weight: Duration::ZERO,
            });
            let first = self.utts.get_mut(&key).is_some_and(|x| {
                let first = !x.fragmented;
                x.fragmented = true;
                first
            });
            if first {
                self.counters.limits_reached += 1;
                self.out.push(ConversationEvent::LimitReached {
                    kind: LimitKind::SegmentsPerUtterance,
                    capacity: max as u32,
                });
            }
        }
        parts
    }

    // ----- publication ----------------------------------------------------

    fn correction(&mut self, target: CorrectionTarget, kind: CorrectionKind, prev: u32, next: u32) {
        self.counters.corrections += 1;
        self.out.push(ConversationEvent::Corrected(Correction {
            target,
            kind,
            superseded_revision: prev,
            revision: next,
        }));
    }

    fn frames(u: &Utt, t: MonotonicTime) -> u64 {
        let (f0, f1) = u.frame_range;
        let (t0, t1) = u.time_range;
        if t <= t0 || t1 <= t0 || f1 <= f0 {
            return f0;
        }
        if t >= t1 {
            return f1;
        }
        let span = u128::from(t1.as_nanos() - t0.as_nanos());
        let off = u128::from(t.as_nanos() - t0.as_nanos());
        let frames = u128::from(f1 - f0) * off / span;
        f0 + u64::try_from(frames).unwrap_or(f1 - f0)
    }

    fn publish_utterance(&mut self, key: UttKey, cause: CorrectionKind) {
        let Some(u) = self.utts.get(&key).cloned() else {
            return;
        };
        let parts = self.parts(key);
        for (i, p) in parts.iter().enumerate() {
            let part = u16::try_from(i).unwrap_or(u16::MAX);
            let skey = (key.0, key.1, part);
            let draft = SpeakerSegment {
                id: SegmentId(0),
                revision: 0,
                supersedes: None,
                stream: key.0,
                utterance: key.1,
                part,
                frame_range: (Self::frames(&u, p.start), Self::frames(&u, p.end)),
                time_range: (p.start, p.end),
                clock: ClockDomain::Monotonic,
                boundary_uncertainty_ms: p.uncertainty,
                attribution: p.attribution.clone(),
                status: u.status,
                source_revision: u.last_revision,
            };
            match self.segments.get(&skey) {
                None => {
                    let mut seg = draft;
                    seg.id = SegmentId(self.next_segment);
                    self.next_segment += 1;
                    self.counters.segments += 1;
                    if seg.attribution.speaker().is_none() {
                        self.counters.unknown_segments += 1;
                    }
                    self.segments.insert(skey, seg.clone());
                    self.out.push(ConversationEvent::Segment(Box::new(seg)));
                }
                Some(prev) => {
                    let mut next = draft;
                    next.id = prev.id;
                    next.revision = prev.revision;
                    next.supersedes = prev.supersedes;
                    if next == *prev {
                        continue;
                    }
                    let who_changed = !same_who(&prev.attribution, &next.attribution);
                    let pr = prev.revision;
                    next.revision = pr + 1;
                    next.supersedes = Some(pr);
                    let id = next.id;
                    self.segments.insert(skey, next.clone());
                    self.out.push(ConversationEvent::Segment(Box::new(next)));
                    if who_changed {
                        self.correction(CorrectionTarget::Segment(id), cause, pr, pr + 1);
                    }
                }
            }
        }
        // Parts that no longer exist are retracted.
        let stale: Vec<SegKey> = self
            .segments
            .range(
                (key.0, key.1, u16::try_from(parts.len()).unwrap_or(u16::MAX))
                    ..=(key.0, key.1, u16::MAX),
            )
            .map(|(k, _)| *k)
            .collect();
        for skey in stale {
            if let Some(mut s) = self.segments.remove(&skey) {
                let pr = s.revision;
                s.revision = pr + 1;
                s.supersedes = Some(pr);
                s.status = SegmentStatus::Retracted;
                let id = s.id;
                self.out.push(ConversationEvent::Segment(Box::new(s)));
                self.correction(
                    CorrectionTarget::Segment(id),
                    CorrectionKind::Retracted,
                    pr,
                    pr + 1,
                );
            }
        }
    }

    fn live_segments(&self) -> Vec<&SpeakerSegment> {
        let mut v: Vec<&SpeakerSegment> = self
            .segments
            .values()
            .filter(|s| matches!(s.status, SegmentStatus::Open | SegmentStatus::Closed))
            .collect();
        v.sort_by_key(|s| seg_ord(s));
        v
    }

    fn backchannel_max(&self) -> Duration {
        Duration::from_millis(u64::from(self.config.backchannel_max_ms))
    }

    fn turn_id_for(&mut self, key: SegmentId, ids: &mut BTreeMap<SegmentId, TurnId>) -> TurnId {
        if let Some(id) = ids.get(&key) {
            return *id;
        }
        let id = self.turns.get(&key).map_or_else(
            || {
                let id = TurnId(self.next_turn);
                self.next_turn += 1;
                id
            },
            |t| t.id,
        );
        ids.insert(key, id);
        id
    }

    fn build_turn(
        &self,
        d: &Draft,
        current_floor: bool,
        ids: &BTreeMap<SegmentId, TurnId>,
    ) -> Turn {
        let kind = match d.kind {
            KindRef::Regular => TurnKind::Regular,
            KindRef::Interruption(k) => TurnKind::Interruption { of: ids[&k] },
            KindRef::Backchannel(k) => TurnKind::Backchannel { during: ids[&k] },
            KindRef::Parallel(k) => TurnKind::Parallel { during: ids[&k] },
            KindRef::Fixed(k) => k,
        };
        let (status, end, boundary) = if d.floor && current_floor && !self.stopping {
            if d.any_open {
                (TurnStatus::Open, None, BoundaryStatus::Provisional)
            } else {
                (
                    TurnStatus::Paused,
                    Some(d.max_end),
                    BoundaryStatus::Provisional,
                )
            }
        } else if d.any_open && !self.stopping {
            let status = if d.floor {
                TurnStatus::Ended
            } else {
                TurnStatus::Open
            };
            (status, None, BoundaryStatus::Provisional)
        } else {
            (
                TurnStatus::Ended,
                Some(d.max_end),
                BoundaryStatus::Confirmed,
            )
        };
        Turn {
            id: ids[&d.key],
            revision: 0,
            supersedes: None,
            speaker: d.speaker,
            start: d.start,
            end,
            boundary,
            status,
            kind,
            segments: d.segs.clone(),
            segments_truncated: d.count > d.segs.len(),
        }
    }

    fn publish_turns(&mut self, cause: CorrectionKind) {
        let sweep = {
            let segs = self.live_segments();
            floor::sweep(
                &segs,
                self.seed.as_ref(),
                self.backchannel_max(),
                MAX_TURN_SEGMENTS_LISTED,
            )
        };
        let mut ids = BTreeMap::new();
        for d in &sweep.drafts {
            self.turn_id_for(d.key, &mut ids);
        }
        let mut seen = BTreeSet::new();
        for (i, d) in sweep.drafts.iter().enumerate() {
            seen.insert(d.key);
            let built = self.build_turn(d, sweep.floor == Some(i), &ids);
            match self.turns.get(&d.key) {
                None => {
                    self.counters.turns += 1;
                    self.turns.insert(d.key, built.clone());
                    self.out.push(ConversationEvent::Turn(Box::new(built)));
                }
                Some(prev) => {
                    let mut next = built;
                    next.revision = prev.revision;
                    next.supersedes = prev.supersedes;
                    if next == *prev {
                        continue;
                    }
                    let who_changed = prev.speaker != next.speaker;
                    let pr = prev.revision;
                    next.revision = pr + 1;
                    next.supersedes = Some(pr);
                    let id = next.id;
                    self.turns.insert(d.key, next.clone());
                    self.out.push(ConversationEvent::Turn(Box::new(next)));
                    if who_changed {
                        self.correction(CorrectionTarget::Turn(id), cause, pr, pr + 1);
                    }
                }
            }
        }
        let gone: Vec<SegmentId> = self
            .turns
            .keys()
            .filter(|k| !seen.contains(k))
            .copied()
            .collect();
        for key in gone {
            let Some(mut t) = self.turns.remove(&key) else {
                continue;
            };
            let cancelled = t.segments.iter().all(|id| {
                self.segment_by_id(*id)
                    .is_some_and(|s| s.status == SegmentStatus::Cancelled)
            });
            let pr = t.revision;
            t.revision = pr + 1;
            t.supersedes = Some(pr);
            t.status = if cancelled {
                TurnStatus::Cancelled
            } else {
                TurnStatus::Retracted
            };
            let id = t.id;
            if cancelled {
                Self::remember(
                    &mut self.history_turns,
                    t.clone(),
                    self.config.limits.recent_items,
                );
            }
            self.out.push(ConversationEvent::Turn(Box::new(t)));
            if !cancelled {
                self.correction(
                    CorrectionTarget::Turn(id),
                    CorrectionKind::Retracted,
                    pr,
                    pr + 1,
                );
            }
        }
    }

    fn publish_overlaps(&mut self) {
        let drafts = {
            let segs = self.live_segments();
            floor::overlaps(&segs)
        };
        let attribution: BTreeMap<SegmentId, Attribution> = {
            let wanted: BTreeSet<SegmentId> = drafts.iter().flat_map(|d| [d.a, d.b]).collect();
            self.segments
                .values()
                .filter(|s| wanted.contains(&s.id))
                .map(|s| (s.id, s.attribution.clone()))
                .collect()
        };
        let mut seen = BTreeSet::new();
        for d in drafts {
            let key = (d.a, d.b);
            seen.insert(key);
            let built = OverlapInterval {
                id: OverlapId(0),
                revision: 0,
                supersedes: None,
                start: d.start,
                end: d.end,
                participants: vec![attribution[&d.a].clone(), attribution[&d.b].clone()],
                segments: key,
                source: OverlapSource::ConcurrentSegments,
                status: if d.end.is_some() {
                    OverlapStatus::Closed
                } else {
                    OverlapStatus::Open
                },
            };
            match self.overlaps.get(&key) {
                None => {
                    let mut o = built;
                    o.id = OverlapId(self.next_overlap);
                    self.next_overlap += 1;
                    self.counters.overlaps += 1;
                    self.overlaps.insert(key, o.clone());
                    self.out.push(ConversationEvent::Overlap(Box::new(o)));
                }
                Some(prev) => {
                    let mut next = built;
                    next.id = prev.id;
                    next.revision = prev.revision;
                    next.supersedes = prev.supersedes;
                    if next == *prev {
                        continue;
                    }
                    next.revision = prev.revision + 1;
                    next.supersedes = Some(prev.revision);
                    self.overlaps.insert(key, next.clone());
                    self.out.push(ConversationEvent::Overlap(Box::new(next)));
                }
            }
        }
        let gone: Vec<(SegmentId, SegmentId)> = self
            .overlaps
            .keys()
            .filter(|k| !seen.contains(k))
            .copied()
            .collect();
        for key in gone {
            if let Some(mut o) = self.overlaps.remove(&key) {
                let pr = o.revision;
                o.revision = pr + 1;
                o.supersedes = Some(pr);
                o.status = OverlapStatus::Retracted;
                let id = o.id;
                self.out.push(ConversationEvent::Overlap(Box::new(o)));
                self.correction(
                    CorrectionTarget::Overlap(id),
                    CorrectionKind::Retracted,
                    pr,
                    pr + 1,
                );
            }
        }
    }

    fn refresh(&mut self, dirty: &[UttKey], cause: CorrectionKind) {
        for key in dirty {
            self.publish_utterance(*key, cause);
        }
        self.publish_turns(cause);
        self.publish_overlaps();
    }

    fn remember<T>(q: &mut VecDeque<T>, item: T, cap: u32) {
        q.push_back(item);
        while q.len() > cap as usize {
            q.pop_front();
        }
    }

    // ----- release --------------------------------------------------------

    /// Release the shortest prefix of history (in segment order) that holds
    /// whole, finished utterances and only closed overlaps. Released items
    /// are final; the floor turn at the cut seeds later recomputation so the
    /// retained turns do not change. Returns whether anything was released.
    fn release_oldest(&mut self) -> bool {
        let order: Vec<(SegOrd, SegKey, SegmentId, SegmentStatus)> = {
            let mut v: Vec<_> = self
                .segments
                .iter()
                .map(|(k, s)| (seg_ord(s), *k, s.id, s.status))
                .collect();
            v.sort_by_key(|x| x.0);
            v
        };
        let open_overlap: BTreeSet<SegmentId> = self
            .overlaps
            .values()
            .filter(|o| o.status == OverlapStatus::Open)
            .flat_map(|o| [o.segments.0, o.segments.1])
            .collect();
        let mut parts_left: BTreeMap<UttKey, usize> = BTreeMap::new();
        for (_, k, ..) in &order {
            *parts_left.entry((k.0, k.1)).or_default() += 1;
        }
        let mut incomplete: BTreeSet<UttKey> = BTreeSet::new();
        let mut cut = None;
        for (i, (_, k, id, status)) in order.iter().enumerate() {
            if !matches!(status, SegmentStatus::Closed | SegmentStatus::Cancelled)
                || open_overlap.contains(id)
            {
                break;
            }
            let uk = (k.0, k.1);
            let left = parts_left.entry(uk).or_insert(1);
            *left = left.saturating_sub(1);
            if *left == 0 {
                incomplete.remove(&uk);
            } else {
                incomplete.insert(uk);
            }
            if incomplete.is_empty() {
                cut = Some(i + 1);
                break;
            }
        }
        let Some(c) = cut else {
            return false;
        };
        let prefix: Vec<SegKey> = order[..c].iter().map(|x| x.1).collect();
        let prefix_ids: BTreeSet<SegmentId> = order[..c].iter().map(|x| x.2).collect();
        // The floor turn at the cut becomes the seed.
        let sweep = {
            let live: Vec<&SpeakerSegment> = prefix
                .iter()
                .filter_map(|k| self.segments.get(k))
                .filter(|s| s.status == SegmentStatus::Closed)
                .collect();
            floor::sweep(
                &live,
                self.seed.as_ref(),
                self.backchannel_max(),
                MAX_TURN_SEGMENTS_LISTED,
            )
        };
        let new_seed = sweep.floor.map(|i| {
            let mut d = sweep.drafts[i].clone();
            // References to released turns are resolved now; they cannot be
            // looked up later.
            d.kind = KindRef::Fixed(self.turns.get(&d.key).map_or(TurnKind::Regular, |t| t.kind));
            d
        });
        for d in &sweep.drafts {
            if new_seed.as_ref().is_some_and(|s| s.key == d.key) {
                continue;
            }
            if let Some(t) = self.turns.remove(&d.key) {
                Self::remember(&mut self.history_turns, t, self.config.limits.recent_items);
            }
        }
        self.seed = new_seed;
        let released: Vec<(SegmentId, SegmentId)> = self
            .overlaps
            .keys()
            .filter(|(a, b)| prefix_ids.contains(a) || prefix_ids.contains(b))
            .copied()
            .collect();
        for k in released {
            if let Some(o) = self.overlaps.remove(&k) {
                Self::remember(
                    &mut self.history_overlaps,
                    o,
                    self.config.limits.recent_items,
                );
            }
        }
        for k in &prefix {
            self.segments.remove(k);
            if self.utts.remove(&(k.0, k.1)).is_some() {
                let r = self.released_utt.entry(k.0).or_insert(k.1);
                *r = (*r).max(k.1);
            }
        }
        self.released_key = Some(order[c - 1].0);
        let h = order[c - 1].0.0;
        self.horizon = Some(self.horizon.map_or(h, |x| x.max(h)));
        let utts = &self.utts;
        self.overrides
            .retain(|o| utts.contains_key(&(o.stream, o.utterance)));
        true
    }

    // ----- status ---------------------------------------------------------

    /// Snapshot.
    pub fn status(&self) -> ConversationStatus {
        let cap = self.config.limits.recent_items as usize;
        let mut open_turns: Vec<Turn> = self
            .turns
            .values()
            .filter(|t| matches!(t.status, TurnStatus::Open | TurnStatus::Paused))
            .cloned()
            .collect();
        open_turns.sort_by_key(|t| (t.start, t.id));
        let mut recent_turns: Vec<Turn> = self
            .history_turns
            .iter()
            .cloned()
            .chain(
                self.turns
                    .values()
                    .filter(|t| matches!(t.status, TurnStatus::Ended | TurnStatus::Cancelled))
                    .cloned(),
            )
            .collect();
        recent_turns.sort_by_key(|t| (t.start, t.id));
        let skip = recent_turns.len().saturating_sub(cap);
        recent_turns.drain(..skip);
        let mut open_overlaps: Vec<OverlapInterval> = self
            .overlaps
            .values()
            .filter(|o| o.status == OverlapStatus::Open)
            .cloned()
            .collect();
        open_overlaps.sort_by_key(|o| (o.start, o.id));
        let mut recent_overlaps: Vec<OverlapInterval> = self
            .history_overlaps
            .iter()
            .cloned()
            .chain(
                self.overlaps
                    .values()
                    .filter(|o| o.status == OverlapStatus::Closed)
                    .cloned(),
            )
            .collect();
        recent_overlaps.sort_by_key(|o| (o.start, o.id));
        let skip = recent_overlaps.len().saturating_sub(cap);
        recent_overlaps.drain(..skip);
        let mut open_segments: Vec<SpeakerSegment> = self
            .segments
            .values()
            .filter(|s| s.status == SegmentStatus::Open)
            .cloned()
            .collect();
        open_segments.sort_by_key(seg_ord);
        ConversationStatus {
            generation: self.generation,
            running: self.running,
            config_fingerprint: self.fingerprint.clone(),
            speakers: self.speakers.values().cloned().collect(),
            open_segments,
            open_turns,
            recent_turns,
            open_overlaps,
            recent_overlaps,
            counters: self.counters,
            ended: self.ended,
        }
    }

    /// Retained segments (any status but retracted), in time order. For
    /// evaluation and tests.
    pub fn segments(&self) -> Vec<SpeakerSegment> {
        let mut v: Vec<SpeakerSegment> = self.segments.values().cloned().collect();
        v.sort_by_key(seg_ord);
        v
    }

    /// Retained turns, in time order. For evaluation and tests.
    pub fn turns(&self) -> Vec<Turn> {
        let mut v: Vec<Turn> = self.turns.values().cloned().collect();
        v.sort_by_key(|t| (t.start, t.id));
        v
    }

    /// Retained overlaps, in time order. For evaluation and tests.
    pub fn overlaps(&self) -> Vec<OverlapInterval> {
        let mut v: Vec<OverlapInterval> = self.overlaps.values().cloned().collect();
        v.sort_by_key(|o| (o.start, o.id));
        v
    }

    /// Number of retained utterances.
    pub fn retained_utterances(&self) -> usize {
        self.utts.len()
    }
}
