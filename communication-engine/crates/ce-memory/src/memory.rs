//! One session's memory: journal, indexes, derived items and cursors.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ce_core::conversation::ClockDomain;
use ce_core::conversation::{ConversationEvent, SegmentId, SegmentStatus, SpeakerId};
use ce_core::error::CeError;
use ce_core::event::{EventEnvelope, EventPayload};
use ce_core::ids::{AudioStreamId, SessionId};
use ce_core::memory::SyncDiscontinuity;
use ce_core::memory::{
    ConsentProvenance, Coverage, CursorId, CursorState, ExhaustionPolicy, Gap, GapReason,
    IntegrityFailure, ItemKind, MAX_STEP_MS, MEMORY_SCHEMA_VERSION, MediaAvailability, MediaFormat,
    MediaRefId, MediaSegmentRef, MediaUnavailable, MemoryClass, MemoryCounters, MemoryErasure,
    MemoryEvent, MemoryItem, MemoryLimitKind, MemoryPolicy, MemoryState, MemoryStatus,
    MemoryStopReason, Modality, PolicyRef, RecordIntegrity, ReplayCursor, ReplayWindow,
    RetentionDisposition, RevisionLink, RevisionPolicy, RewindRequest, SpanSpeaker, StepRequest,
    SyncSummary, TimelineEvent, TimelinePage, TimelinePosition, TimelineQuery, TranscriptSpan,
    Visibility, codes,
};
use ce_core::orchestration::TimingUncertainty;
use ce_core::privacy::{ConsentState, DataClass, RetentionPolicy};
use ce_core::speech::{RevisionStatus, SpeechEvent};
use ce_core::time::{MonotonicTime, WallTime};

use crate::classify::{
    anchor, capture_loss, classify, discontinuity, recordable_class, resolved_rate, timed_range,
};
use crate::integrity::{canonical, seal, verify};
use crate::store::{InMemoryJournal, JournalStore, StoreError};
use crate::sync::SyncTrack;

/// Gaps kept (the oldest are released and counted).
pub const MAX_GAPS: usize = 256;
/// Streams with a clock map.
pub const MAX_STREAMS: usize = 32;
/// Kinds in one query filter.
pub const MAX_QUERY_KINDS: usize = 32;
/// Characters of one kind in a query filter.
pub const MAX_KIND_CHARS: usize = 96;

type Key = (AudioStreamId, u64);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    time: MonotonicTime,
    ingest: MonotonicTime,
    class: MemoryClass,
    kind: String,
    stream: Option<AudioStreamId>,
    utterance: Option<u64>,
    bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RevEntry {
    revision: u32,
    status: RevisionStatus,
    seq: u64,
    ingest: MonotonicTime,
    frame_range: (u64, u64),
    time_range: (MonotonicTime, MonotonicTime),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SegEntry {
    segment: SegmentId,
    revision: u32,
    seq: u64,
    ingest: MonotonicTime,
    time_range: (MonotonicTime, MonotonicTime),
    speaker: Option<SpeakerId>,
    status: SegmentStatus,
}

/// Every index over the journal. Rebuilt from the store as a unit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Indexes {
    entries: BTreeMap<u64, Entry>,
    by_time: BTreeSet<(MonotonicTime, u64)>,
    by_ingest: BTreeSet<(MonotonicTime, u64)>,
    transcripts: BTreeMap<Key, Vec<RevEntry>>,
    segments: BTreeMap<Key, Vec<SegEntry>>,
    bytes: u64,
}

impl Indexes {
    fn insert(&mut self, r: &TimelineEvent, bytes: u64) {
        self.entries.insert(
            r.seq,
            Entry {
                time: r.event_time,
                ingest: r.ingest_time,
                class: r.class,
                kind: r.kind.clone(),
                stream: r.stream,
                utterance: r.utterance,
                bytes,
            },
        );
        self.by_time.insert((r.event_time, r.seq));
        self.by_ingest.insert((r.ingest_time, r.seq));
        self.bytes = self.bytes.saturating_add(bytes);
        match &r.payload {
            EventPayload::Speech(SpeechEvent::Transcript(t)) => {
                self.transcripts
                    .entry((t.meta.stream, t.meta.utterance))
                    .or_default()
                    .push(RevEntry {
                        revision: t.revision,
                        status: t.status,
                        seq: r.seq,
                        ingest: r.ingest_time,
                        frame_range: t.meta.frame_range,
                        time_range: t.meta.time_range,
                    });
            }
            EventPayload::Conversation(ConversationEvent::Segment(s)) => {
                self.segments
                    .entry((s.stream, s.utterance))
                    .or_default()
                    .push(SegEntry {
                        segment: s.id,
                        revision: s.revision,
                        seq: r.seq,
                        ingest: r.ingest_time,
                        time_range: s.time_range,
                        speaker: s.attribution.speaker(),
                        status: s.status,
                    });
            }
            _ => {}
        }
    }

    fn remove(&mut self, seq: u64) -> Option<Entry> {
        let e = self.entries.remove(&seq)?;
        self.by_time.remove(&(e.time, seq));
        self.by_ingest.remove(&(e.ingest, seq));
        self.bytes = self.bytes.saturating_sub(e.bytes);
        if let (Some(s), Some(u)) = (e.stream, e.utterance) {
            if let Some(v) = self.transcripts.get_mut(&(s, u)) {
                v.retain(|r| r.seq != seq);
                if v.is_empty() {
                    self.transcripts.remove(&(s, u));
                }
            }
            if let Some(v) = self.segments.get_mut(&(s, u)) {
                v.retain(|r| r.seq != seq);
                if v.is_empty() {
                    self.segments.remove(&(s, u));
                }
            }
        }
        Some(e)
    }

    fn oldest(&self) -> Option<(u64, MonotonicTime)> {
        self.entries.iter().next().map(|(s, e)| (*s, e.ingest))
    }

    fn revisions(&self) -> u64 {
        self.transcripts.values().map(|v| v.len() as u64).sum()
    }

    fn segment_links(&self) -> u64 {
        self.segments.values().map(|v| v.len() as u64).sum()
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && self.by_time.is_empty()
            && self.by_ingest.is_empty()
            && self.transcripts.is_empty()
            && self.segments.is_empty()
            && self.bytes == 0
    }
}

/// An opaque copy of the indexes, to compare an incremental build with a
/// rebuild.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexSnapshot(Indexes);

/// What a rebuild found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RebuildReport {
    /// Records indexed.
    pub indexed: u64,
    /// Records that failed verification (now quarantined).
    pub quarantined: u64,
    /// Store records skipped because they were released, expired or
    /// quarantined earlier.
    pub skipped: u64,
}

/// What starting memory needs from the session.
#[derive(Clone, Copy, Debug)]
pub struct StartContext<'a> {
    /// Session.
    pub session: SessionId,
    /// Generation (one more than the session's previous memory).
    pub generation: u64,
    /// The session's retention.
    pub retention: &'a RetentionPolicy,
    /// The session's `Retention` consent.
    pub consent: &'a ConsentState,
    /// Now.
    pub now: MonotonicTime,
}

/// One session's memory.
pub struct Memory<S: JournalStore = InMemoryJournal> {
    session: SessionId,
    generation: u64,
    policy: MemoryPolicy,
    fingerprint: String,
    consent_granted_at: Option<WallTime>,
    started_at: MonotonicTime,
    stopped_at: Option<MonotonicTime>,
    state: MemoryState,
    store: S,
    next_seq: u64,
    /// Every sequence below this was released or expired.
    floor_seq: u64,
    ix: Indexes,
    sync: BTreeMap<AudioStreamId, SyncTrack>,
    gaps: VecDeque<Gap>,
    cursors: BTreeMap<CursorId, ReplayCursor>,
    next_cursor: u32,
    quarantined: BTreeSet<u64>,
    /// Removed from the indexes; removal from the store failed (retried).
    orphans: BTreeSet<u64>,
    coverage_from: MonotonicTime,
    coverage_before: GapReason,
    last_ingest: MonotonicTime,
    counters: MemoryCounters,
    records_episode: bool,
    cursors_episode: bool,
    events: Vec<MemoryEvent>,
}

impl<S: JournalStore> std::fmt::Debug for Memory<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Memory")
            .field("session", &self.session)
            .field("generation", &self.generation)
            .field("state", &self.state)
            .field("records", &self.ix.entries.len())
            .finish_non_exhaustive()
    }
}

fn query_error(field: &str) -> CeError {
    CeError::invalid_input(codes::INVALID_QUERY, "invalid memory query")
        .with_context("field", field.to_owned())
}

fn store_error(e: &StoreError) -> CeError {
    CeError::internal(codes::STORE_ERROR, "the memory store failed")
        .with_context("operation", e.operation)
}

fn plus_ms(t: MonotonicTime, ms: u32) -> MonotonicTime {
    MonotonicTime::from_nanos(t.as_nanos().saturating_add(u64::from(ms) * 1_000_000))
}

fn media_id(key: Key) -> MediaRefId {
    let h = ce_core::voice::common::fingerprint(&format!("media|{}|{}", key.0, key.1));
    MediaRefId(u64::from_str_radix(&h, 16).unwrap_or(0))
}

impl<S: JournalStore> Memory<S> {
    /// Start memory. Fails closed: `Retention` consent must be granted, the
    /// policy valid, and its retention within the session's.
    pub fn start(policy: MemoryPolicy, ctx: StartContext<'_>, store: S) -> Result<Self, CeError> {
        let granted_at = match ctx.consent {
            ConsentState::Granted { at } => *at,
            _ => {
                return Err(CeError::invalid_config(
                    codes::NO_CONSENT,
                    "the session has no granted retention consent",
                ));
            }
        };
        policy.validate()?;
        policy.check_against_session(ctx.retention)?;
        let fingerprint = policy.fingerprint();
        let mut m = Self {
            session: ctx.session,
            generation: ctx.generation,
            fingerprint,
            consent_granted_at: Some(granted_at),
            started_at: ctx.now,
            stopped_at: None,
            state: MemoryState::Recording,
            store,
            next_seq: 0,
            floor_seq: 0,
            ix: Indexes::default(),
            sync: BTreeMap::new(),
            gaps: VecDeque::new(),
            cursors: BTreeMap::new(),
            next_cursor: 0,
            quarantined: BTreeSet::new(),
            orphans: BTreeSet::new(),
            coverage_from: ctx.now,
            coverage_before: GapReason::NotRecorded,
            last_ingest: ctx.now,
            counters: MemoryCounters::default(),
            records_episode: false,
            cursors_episode: false,
            events: Vec::new(),
            policy,
        };
        m.events.push(MemoryEvent::Started {
            generation: m.generation,
            policy_fingerprint: m.fingerprint.clone(),
            classes: m.policy.classes.clone(),
            retention: m.policy.retention,
            schema_version: MEMORY_SCHEMA_VERSION,
        });
        Ok(m)
    }

    /// Events produced since the last call (publish them as `Operational`).
    pub fn take_events(&mut self) -> Vec<MemoryEvent> {
        std::mem::take(&mut self.events)
    }

    /// Session.
    pub fn session(&self) -> SessionId {
        self.session
    }

    /// Generation.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Lifecycle.
    pub fn state(&self) -> MemoryState {
        self.state
    }

    /// Whether memory records.
    pub fn is_recording(&self) -> bool {
        self.state == MemoryState::Recording
    }

    /// The policy.
    pub fn policy(&self) -> &MemoryPolicy {
        &self.policy
    }

    /// The store (for inspection in tests and erasure checks).
    pub fn store(&self) -> &S {
        &self.store
    }

    /// The store, mutably (fault injection in tests).
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    // ------------------------------------------------------------ recording

    fn track(
        &mut self,
        stream: AudioStreamId,
        rate_of: &dyn Fn(AudioStreamId) -> Option<u32>,
    ) -> Option<&mut SyncTrack> {
        if !self.sync.contains_key(&stream) {
            if self.sync.len() >= MAX_STREAMS {
                return None;
            }
            self.sync
                .insert(stream, SyncTrack::new(stream, rate_of(stream)));
        }
        let t = self.sync.get_mut(&stream)?;
        if t.rate().is_none() {
            if let Some(r) = rate_of(stream) {
                t.set_rate(r, 0, MonotonicTime::from_nanos(0));
            }
        }
        Some(t)
    }

    fn push_gap(&mut self, gap: Gap) {
        if self.gaps.len() == MAX_GAPS {
            self.gaps.pop_front();
            self.counters.gaps_dropped += 1;
        }
        self.gaps.push_back(gap);
    }

    /// Observe a published envelope. Memory events, other sessions' events
    /// and anything once recording stopped are ignored. Clock metadata is
    /// observed for any timed event; records are written only for the
    /// policy's classes.
    pub fn observe(
        &mut self,
        env: &EventEnvelope,
        rate_of: &dyn Fn(AudioStreamId) -> Option<u32>,
        now: MonotonicTime,
    ) {
        if env.session_id != Some(self.session) || matches!(env.payload, EventPayload::Memory(_)) {
            return;
        }
        self.expire(now);
        if !self.is_recording() {
            return;
        }
        let at = env.monotonic;
        if let Some((stream, rate)) = resolved_rate(&env.payload) {
            if let Some(t) = self.track(stream, rate_of) {
                let resume = t
                    .map()
                    .segments
                    .iter()
                    .map(|s| s.frames.1)
                    .max()
                    .unwrap_or(0);
                t.set_rate(rate, resume, at);
            }
        }
        if let Some(b) = discontinuity(&env.payload) {
            if let Some(t) = self.track(b.stream, rate_of) {
                t.discontinuity(SyncDiscontinuity {
                    resume_frame: b.resume_frame,
                    at,
                    lost_frames: b.lost_frames,
                    kind: b.kind,
                });
            }
        }
        if let Some(r) = timed_range(&env.payload) {
            if let Some(t) = self.track(r.stream, rate_of) {
                t.observe(r.frames, r.times);
            }
        }
        if let Some((stream, _)) = capture_loss(&env.payload) {
            self.push_gap(Gap {
                from: at,
                to: Some(at),
                reason: GapReason::CaptureLoss,
                stream: Some(stream),
                seq: None,
            });
        }
        let Some(class) = classify(&env.payload) else {
            return;
        };
        if !recordable_class(env.privacy) {
            self.counters.skipped_privacy += 1;
            return;
        }
        if !self.policy.classes.contains(&class) {
            self.counters.skipped_class += 1;
            return;
        }
        let a = anchor(&env.payload);
        let event_time = a
            .interval
            .map(|i| i.0)
            .or_else(|| {
                let key = (a.stream?, a.utterance?);
                self.ix
                    .transcripts
                    .get(&key)?
                    .iter()
                    .map(|r| r.time_range.0)
                    .find(|t| t.as_nanos() > 0)
            })
            .unwrap_or(at);
        let ingest = now.max(self.last_ingest);
        let mut record = TimelineEvent {
            schema_version: MEMORY_SCHEMA_VERSION,
            seq: self.next_seq,
            event_id: env.id,
            event_sequence: env.sequence,
            session_id: self.session,
            topic: env.payload.topic(),
            kind: a.kind,
            class,
            data_class: env.privacy,
            source: env.source.clone(),
            clock: ClockDomain::Monotonic,
            event_time,
            interval: a.interval,
            ingest_time: ingest,
            wall_time: env.emitted_at,
            stream: a.stream,
            utterance: a.utterance,
            revision: a.revision,
            causation_id: env.causation_id,
            policy: self.fingerprint.clone(),
            event_schema_version: env.schema_version,
            payload: env.payload.clone(),
            integrity: RecordIntegrity {
                algorithm: String::new(),
                cryptographic: false,
                digest: String::new(),
            },
        };
        seal(&mut record);
        let bytes = canonical(&record).len() as u64;
        if bytes > u64::from(self.policy.limits.max_record_bytes) {
            self.counters.skipped_oversize += 1;
            self.push_gap(Gap {
                from: ingest,
                to: Some(ingest),
                reason: GapReason::Oversized,
                stream: a.stream,
                seq: None,
            });
            return;
        }
        let max = self.policy.limits.max_records as usize;
        if self.ix.entries.len() >= max {
            if !self.records_episode {
                self.records_episode = true;
                self.events.push(MemoryEvent::LimitReached {
                    generation: self.generation,
                    kind: MemoryLimitKind::Records,
                    capacity: self.policy.limits.max_records,
                    on_full: Some(self.policy.on_full),
                });
            }
            match self.policy.on_full {
                ExhaustionPolicy::Stop => {
                    self.stop(MemoryStopReason::CapacityFull, now);
                    return;
                }
                ExhaustionPolicy::DropOldest => {
                    while self.ix.entries.len() >= max {
                        let Some((seq, _)) = self.ix.oldest() else {
                            break;
                        };
                        self.drop_record(seq);
                        self.counters.released += 1;
                    }
                    self.coverage_before = GapReason::CapacityReleased;
                    self.coverage_from = self.ix.oldest().map_or(ingest, |(_, t)| t);
                }
            }
        }
        if self.store.append(&record).is_err() {
            self.counters.write_failures += 1;
            self.stop(MemoryStopReason::WriteFailed, now);
            return;
        }
        self.next_seq += 1;
        self.ix.insert(&record, bytes);
        self.last_ingest = ingest;
        self.counters.recorded += 1;
    }

    /// Remove a released or expired record everywhere.
    fn drop_record(&mut self, seq: u64) {
        self.ix.remove(seq);
        self.floor_seq = self.floor_seq.max(seq + 1);
        match self.store.remove(seq) {
            Ok(_) => {}
            Err(_) => {
                self.orphans.insert(seq);
            }
        }
    }

    fn retry_orphans(&mut self) {
        let pending: Vec<u64> = self.orphans.iter().copied().collect();
        for seq in pending {
            if self.store.remove(seq).is_ok() {
                self.orphans.remove(&seq);
            }
        }
    }

    /// Stop recording. What is recorded stays retrievable.
    pub fn stop(&mut self, reason: MemoryStopReason, now: MonotonicTime) {
        if !self.is_recording() {
            return;
        }
        self.state = MemoryState::Stopped { reason };
        self.stopped_at = Some(now);
        let gap = match reason {
            MemoryStopReason::CapacityFull => GapReason::CapacityStopped,
            MemoryStopReason::WriteFailed => GapReason::WriteFailed,
            _ => GapReason::NotRecorded,
        };
        self.push_gap(Gap {
            from: now,
            to: None,
            reason: gap,
            stream: None,
            seq: None,
        });
        self.events.push(MemoryEvent::Stopped {
            generation: self.generation,
            reason,
            counters: self.counters,
        });
    }

    /// Release records whose retention ran out.
    pub fn expire(&mut self, now: MonotonicTime) {
        if !self.orphans.is_empty() {
            self.retry_orphans();
        }
        let Some(ttl) = self.policy.ttl_ns() else {
            return;
        };
        let mut n = 0u64;
        while let Some((seq, ingest)) = self.ix.oldest() {
            if ingest.as_nanos().saturating_add(ttl) > now.as_nanos() {
                break;
            }
            self.drop_record(seq);
            n += 1;
        }
        if n == 0 {
            return;
        }
        self.counters.expired += n;
        let cutoff = MonotonicTime::from_nanos(now.as_nanos().saturating_sub(ttl));
        self.coverage_from = self
            .ix
            .oldest()
            .map_or(cutoff, |(_, t)| t)
            .max(self.coverage_from);
        self.coverage_before = GapReason::Expired;
        let from = self.coverage_from;
        for t in self.sync.values_mut() {
            t.release_before(from);
        }
        self.gaps.retain(|g| g.to.is_none_or(|to| to >= from));
        if self.ix.entries.len() < self.policy.limits.max_records as usize {
            self.records_episode = false;
        }
        self.events.push(MemoryEvent::Expired {
            generation: self.generation,
            records: n,
        });
    }

    // ------------------------------------------------------------ reading

    fn quarantine(&mut self, seq: u64, failure: IntegrityFailure) {
        let at = self.ix.remove(seq).map_or(self.last_ingest, |e| e.ingest);
        self.quarantined.insert(seq);
        self.counters.quarantined += 1;
        self.push_gap(Gap {
            from: at,
            to: Some(at),
            reason: GapReason::Quarantined,
            stream: None,
            seq: Some(seq),
        });
        self.events.push(MemoryEvent::Quarantined {
            generation: self.generation,
            seq,
            failure,
        });
    }

    /// Read and verify one record. `Ok(None)`: it failed verification or
    /// was missing, and is now quarantined.
    fn read(&mut self, seq: u64) -> Result<Option<TimelineEvent>, CeError> {
        match self.store.get(seq) {
            Err(e) => {
                self.counters.read_failures += 1;
                Err(store_error(&e))
            }
            Ok(None) => {
                self.quarantine(seq, IntegrityFailure::Missing);
                Ok(None)
            }
            Ok(Some(r)) => match verify(&r) {
                Ok(()) if r.seq == seq && r.session_id == self.session => Ok(Some(r)),
                Ok(()) => {
                    self.quarantine(seq, IntegrityFailure::DigestMismatch);
                    Ok(None)
                }
                Err(f) => {
                    self.quarantine(seq, f);
                    Ok(None)
                }
            },
        }
    }

    /// Coverage now.
    pub fn coverage(&self, now: MonotonicTime) -> Coverage {
        Coverage {
            from: self.coverage_from,
            before: self.coverage_before,
            to: self.stopped_at.unwrap_or(now.max(self.last_ingest)),
            recording: self.is_recording(),
        }
    }

    fn gaps_in(&self, t0: MonotonicTime, t1: MonotonicTime) -> Vec<Gap> {
        let mut v = Vec::new();
        if t0 < self.coverage_from && t0 < t1 {
            v.push(Gap {
                from: t0,
                to: Some(self.coverage_from.min(t1)),
                reason: self.coverage_before,
                stream: None,
                seq: None,
            });
        }
        v.extend(
            self.gaps
                .iter()
                .filter(|g| g.from < t1 && g.to.is_none_or(|to| to >= t0))
                .copied(),
        );
        v
    }

    fn check_classes(
        &self,
        classes: &BTreeSet<MemoryClass>,
    ) -> Result<BTreeSet<MemoryClass>, CeError> {
        if classes.is_empty() {
            return Ok(self.policy.classes.clone());
        }
        if !classes.is_subset(&self.policy.classes) {
            return Err(query_error("classes"));
        }
        Ok(classes.clone())
    }

    fn page_limit(&self, requested: Option<u32>) -> Result<usize, CeError> {
        let max = self.policy.limits.max_page_records;
        match requested {
            None => Ok(max as usize),
            Some(n) if n >= 1 && n <= max => Ok(n as usize),
            Some(_) => Err(query_error("limit")),
        }
    }

    /// Time and type retrieval, ordered by (event time, journal sequence).
    pub fn query(
        &mut self,
        q: &TimelineQuery,
        now: MonotonicTime,
    ) -> Result<TimelinePage, CeError> {
        let limit = self.page_limit(q.limit)?;
        let classes = self.check_classes(&q.classes)?;
        if q.kinds.len() > MAX_QUERY_KINDS
            || q.kinds
                .iter()
                .any(|k| k.is_empty() || k.chars().count() > MAX_KIND_CHARS)
        {
            return Err(query_error("kinds"));
        }
        let t0 = q.from.unwrap_or(MonotonicTime::from_nanos(0));
        let t1 = q.to.unwrap_or(MonotonicTime::from_nanos(u64::MAX));
        if t1 < t0 {
            return Err(query_error("to"));
        }
        self.expire(now);
        let start = match q.after {
            Some(p) if (p.time, p.seq) >= (t0, 0) => (p.time, p.seq.saturating_add(1)),
            _ => (t0, 0),
        };
        let mut candidates: Vec<(MonotonicTime, u64)> = Vec::new();
        for &(t, seq) in self.ix.by_time.range(start..) {
            if t >= t1 || candidates.len() > limit {
                break;
            }
            let Some(e) = self.ix.entries.get(&seq) else {
                continue;
            };
            if !classes.contains(&e.class)
                || (!q.kinds.is_empty() && !q.kinds.contains(&e.kind))
                || q.stream.is_some_and(|s| e.stream != Some(s))
            {
                continue;
            }
            candidates.push((t, seq));
        }
        let more = candidates.len() > limit;
        candidates.truncate(limit);
        let next = if more {
            candidates
                .last()
                .map(|&(time, seq)| TimelinePosition { time, seq })
        } else {
            None
        };
        let mut records = Vec::with_capacity(candidates.len());
        let mut quarantined = 0;
        for (_, seq) in candidates {
            match self.read(seq)? {
                Some(r) => records.push(r),
                None => quarantined += 1,
            }
        }
        Ok(TimelinePage {
            records,
            next,
            gaps: self.gaps_in(t0, t1),
            coverage: self.coverage(now),
            quarantined,
        })
    }

    // ------------------------------------------------------------ rewind

    /// Open a REWIND cursor.
    pub fn open_cursor(
        &mut self,
        req: &RewindRequest,
        now: MonotonicTime,
    ) -> Result<ReplayCursor, CeError> {
        let classes = self.check_classes(&req.classes)?;
        self.expire(now);
        let max = self.policy.limits.max_cursors;
        if self.cursors.len() >= max as usize {
            if !self.cursors_episode {
                self.cursors_episode = true;
                self.events.push(MemoryEvent::LimitReached {
                    generation: self.generation,
                    kind: MemoryLimitKind::Cursors,
                    capacity: max,
                    on_full: None,
                });
            }
            return Err(CeError::invalid_input(
                codes::CURSOR_CAPACITY,
                "too many open rewind cursors",
            ));
        }
        let id = CursorId(self.next_cursor);
        self.next_cursor = self.next_cursor.saturating_add(1);
        let cursor = ReplayCursor {
            id,
            session_id: self.session,
            generation: self.generation,
            position: req.from.unwrap_or(self.coverage_from),
            after_seq: None,
            classes,
            revisions: req.revisions,
            state: CursorState::Open,
            steps: 0,
        };
        self.cursors.insert(id, cursor.clone());
        Ok(cursor)
    }

    fn cursor_mut(&mut self, id: CursorId) -> Result<&mut ReplayCursor, CeError> {
        self.cursors.get_mut(&id).ok_or_else(|| {
            CeError::invalid_input(
                codes::UNKNOWN_CURSOR,
                "no such rewind cursor in this session",
            )
        })
    }

    /// Move a cursor.
    pub fn seek(&mut self, id: CursorId, position: MonotonicTime) -> Result<ReplayCursor, CeError> {
        let c = self.cursor_mut(id)?;
        c.position = position;
        c.after_seq = None;
        c.state = CursorState::Open;
        Ok(c.clone())
    }

    /// Close (cancel) a cursor.
    pub fn close_cursor(&mut self, id: CursorId) -> Result<ReplayCursor, CeError> {
        self.cursor_mut(id)?;
        let mut c = self.cursors.remove(&id).ok_or_else(|| {
            CeError::invalid_input(
                codes::UNKNOWN_CURSOR,
                "no such rewind cursor in this session",
            )
        })?;
        c.state = CursorState::Closed;
        if self.cursors.len() < self.policy.limits.max_cursors as usize {
            self.cursors_episode = false;
        }
        Ok(c)
    }

    /// Advance a cursor by one window.
    pub fn step(
        &mut self,
        id: CursorId,
        req: &StepRequest,
        now: MonotonicTime,
    ) -> Result<ReplayWindow, CeError> {
        if req.duration_ms == 0 || req.duration_ms > MAX_STEP_MS {
            return Err(query_error("duration_ms"));
        }
        let limit = self.page_limit(req.max_records)?;
        self.cursor_mut(id)?;
        self.expire(now);
        let cursor = self.cursor_mut(id)?.clone();
        let t0 = cursor.position;
        let t1 = plus_ms(t0, req.duration_ms);
        let axis = match cursor.revisions {
            RevisionPolicy::Latest => &self.ix.by_time,
            RevisionPolicy::AsRecorded => &self.ix.by_ingest,
        };
        let start = (t0, cursor.after_seq.map_or(0, |s| s.saturating_add(1)));
        let mut candidates: Vec<(MonotonicTime, u64)> = Vec::new();
        if cursor.state == CursorState::Open {
            for &(t, seq) in axis.range(start..) {
                if t >= t1 || candidates.len() > limit {
                    break;
                }
                if self
                    .ix
                    .entries
                    .get(&seq)
                    .is_some_and(|e| cursor.classes.contains(&e.class))
                {
                    candidates.push((t, seq));
                }
            }
        }
        let truncated = candidates.len() > limit;
        candidates.truncate(limit);
        let (position, after_seq, end) = if cursor.state != CursorState::Open {
            (t0, cursor.after_seq, t0)
        } else if truncated {
            let &(t, s) = candidates.last().unwrap_or(&(t0, 0));
            (
                t,
                Some(s),
                MonotonicTime::from_nanos(t.as_nanos().saturating_add(1)),
            )
        } else {
            (t1, None, t1)
        };
        let mut records = Vec::with_capacity(candidates.len());
        let mut quarantined = 0;
        for (_, seq) in candidates {
            match self.read(seq)? {
                Some(r) => records.push(r),
                None => quarantined += 1,
            }
        }
        let (transcripts, q2) = if cursor.state == CursorState::Open
            && cursor.classes.contains(&MemoryClass::Transcript)
        {
            self.spans(cursor.revisions, &cursor.classes, t0, end)?
        } else {
            (Vec::new(), 0)
        };
        quarantined += q2;
        let media: Vec<MediaSegmentRef> = transcripts.iter().map(|s| self.media_ref(s)).collect();
        let mut streams: BTreeSet<AudioStreamId> = transcripts.iter().map(|s| s.stream).collect();
        streams.extend(records.iter().filter_map(|r| r.stream));
        let sync = streams
            .iter()
            .filter_map(|s| {
                let t = self.sync.get(s)?;
                let segs: Vec<_> = t.overlapping(t0, end).collect();
                Some(SyncSummary {
                    stream: *s,
                    segments: segs.len() as u32,
                    max_residual_ns: segs.iter().map(|g| g.max_residual_ns).max(),
                    max_drift_ppb: segs
                        .iter()
                        .filter_map(|g| g.drift_ppb)
                        .max_by_key(|d| d.abs()),
                    discontinuities: t.discontinuities_in(t0, end) as u32,
                    absolute: TimingUncertainty::Unknown,
                })
            })
            .collect();
        let coverage = self.coverage(now);
        let axis = match cursor.revisions {
            RevisionPolicy::Latest => &self.ix.by_time,
            RevisionPolicy::AsRecorded => &self.ix.by_ingest,
        };
        let rest = axis
            .range((position, after_seq.map_or(0, |s| s.saturating_add(1)))..)
            .next()
            .is_some();
        let ended = !coverage.recording && !rest && position >= coverage.to;
        let gaps = if cursor.state == CursorState::Open {
            self.gaps_in(t0, end)
        } else {
            Vec::new()
        };
        let c = self.cursor_mut(id)?;
        if c.state == CursorState::Open {
            c.position = position;
            c.after_seq = after_seq;
            if ended {
                c.state = CursorState::Ended;
            }
        }
        c.steps += 1;
        let cursor = c.clone();
        Ok(ReplayWindow {
            cursor,
            window: (t0, end),
            records,
            transcripts,
            media,
            sync,
            gaps,
            coverage,
            truncated,
            policy: PolicyRef {
                purpose: self.policy.purpose.clone(),
                fingerprint: self.fingerprint.clone(),
                consent_granted_at: self.consent_granted_at,
            },
            quarantined,
        })
    }

    fn expires(&self, ingest: MonotonicTime) -> Option<MonotonicTime> {
        self.policy
            .ttl_ns()
            .map(|ttl| MonotonicTime::from_nanos(ingest.as_nanos().saturating_add(ttl)))
    }

    /// Transcript spans for a window under a revision policy.
    fn spans(
        &mut self,
        policy: RevisionPolicy,
        classes: &BTreeSet<MemoryClass>,
        t0: MonotonicTime,
        end: MonotonicTime,
    ) -> Result<(Vec<TranscriptSpan>, u32), CeError> {
        // Choose (utterance, revisions visible) without reading.
        let mut chosen: Vec<(Key, Vec<RevEntry>)> = Vec::new();
        for (key, revs) in &self.ix.transcripts {
            let visible: Vec<RevEntry> = match policy {
                RevisionPolicy::Latest => revs.clone(),
                RevisionPolicy::AsRecorded => {
                    revs.iter().filter(|r| r.ingest < end).copied().collect()
                }
            };
            let Some(last) = visible.last() else {
                continue;
            };
            let touched = match policy {
                RevisionPolicy::Latest => {
                    let (a, b) = last.time_range;
                    a < end && (b > t0 || (a == b && a >= t0))
                }
                RevisionPolicy::AsRecorded => visible.iter().any(|r| r.ingest >= t0),
            };
            if touched {
                chosen.push((*key, visible));
            }
        }
        let with_speakers = classes.contains(&MemoryClass::Conversation);
        let mut spans = Vec::with_capacity(chosen.len());
        let mut quarantined = 0;
        for (key, mut visible) in chosen {
            // The latest visible revision that reads back intact.
            let mut found = None;
            while let Some(last) = visible.last().copied() {
                match self.read(last.seq)? {
                    Some(r) => {
                        found = Some((last, r));
                        break;
                    }
                    None => {
                        quarantined += 1;
                        visible.pop();
                    }
                }
            }
            let Some((rev, record)) = found else {
                continue;
            };
            let EventPayload::Speech(SpeechEvent::Transcript(t)) = &record.payload else {
                continue;
            };
            let speakers = if with_speakers {
                self.speakers(key, policy, end)
            } else {
                Vec::new()
            };
            let mut sources: Vec<u64> = visible.iter().map(|r| r.seq).collect();
            sources.extend(speakers.iter().map(|s| s.seq));
            let oldest = visible
                .iter()
                .map(|r| r.ingest)
                .chain(
                    speakers
                        .iter()
                        .filter_map(|s| self.ix.entries.get(&s.seq).map(|e| e.ingest)),
                )
                .min()
                .unwrap_or(rev.ingest);
            spans.push(TranscriptSpan {
                stream: key.0,
                utterance: key.1,
                revision: rev.revision,
                status: rev.status,
                text: t.text.full(),
                text_class: DataClass::Content,
                frame_range: t.meta.frame_range,
                time_range: t.meta.time_range,
                chain: visible
                    .iter()
                    .map(|r| RevisionLink {
                        revision: r.revision,
                        status: r.status,
                        seq: r.seq,
                        ingest_time: r.ingest,
                    })
                    .collect(),
                speakers,
                item: MemoryItem {
                    kind: ItemKind::Derived,
                    sources,
                    visibility: Visibility::Session,
                    expires_at: self.expires(oldest),
                },
            });
        }
        spans.sort_by_key(|s| (s.time_range.0, s.stream, s.utterance));
        Ok((spans, quarantined))
    }

    fn speakers(&self, key: Key, policy: RevisionPolicy, end: MonotonicTime) -> Vec<SpanSpeaker> {
        let Some(segs) = self.ix.segments.get(&key) else {
            return Vec::new();
        };
        let mut latest: BTreeMap<SegmentId, SegEntry> = BTreeMap::new();
        for s in segs {
            if policy == RevisionPolicy::AsRecorded && s.ingest >= end {
                continue;
            }
            latest.insert(s.segment, *s);
        }
        let mut v: Vec<SpanSpeaker> = latest
            .into_values()
            .filter(|s| s.status != SegmentStatus::Retracted)
            .map(|s| SpanSpeaker {
                segment: s.segment,
                revision: s.revision,
                time_range: s.time_range,
                speaker: s.speaker,
                seq: s.seq,
            })
            .collect();
        v.sort_by_key(|s| (s.time_range.0, s.segment));
        v
    }

    fn media_ref(&self, span: &TranscriptSpan) -> MediaSegmentRef {
        let key = (span.stream, span.utterance);
        let ingest = span
            .chain
            .last()
            .map_or(self.last_ingest, |r| r.ingest_time);
        MediaSegmentRef {
            id: media_id(key),
            modality: Modality::Audio,
            stream: span.stream,
            utterance: span.utterance,
            frame_range: span.frame_range,
            time_range: span.time_range,
            format: self
                .sync
                .get(&span.stream)
                .and_then(SyncTrack::rate)
                .map(|sample_rate| MediaFormat { sample_rate }),
            integrity: None,
            availability: MediaAvailability::Unavailable {
                reason: MediaUnavailable::NotRetained,
            },
            item: MemoryItem {
                kind: ItemKind::Derived,
                sources: span.chain.iter().map(|r| r.seq).collect(),
                visibility: Visibility::Session,
                expires_at: self.expires(ingest),
            },
        }
    }

    /// Map a stream frame to monotonic time, with its uncertainty (ns).
    pub fn time_at(&self, stream: AudioStreamId, frame: u64) -> Option<(MonotonicTime, u64)> {
        self.sync.get(&stream)?.time_at(frame)
    }

    // ------------------------------------------------------------ status

    /// The session record.
    pub fn status(&mut self, now: MonotonicTime) -> MemoryStatus {
        self.expire(now);
        MemoryStatus {
            session_id: self.session,
            generation: self.generation,
            state: self.state,
            policy: self.policy.clone(),
            policy_fingerprint: self.fingerprint.clone(),
            consent: ConsentProvenance {
                granted_at: self.consent_granted_at,
            },
            retention: RetentionDisposition {
                policy: self.policy.retention,
                erase_on_session_close: true,
                next_expiry: self.ix.oldest().and_then(|(_, t)| self.expires(t)),
            },
            started_at: self.started_at,
            stopped_at: self.stopped_at,
            coverage: Some(self.coverage(now)),
            records: self.ix.entries.len() as u32,
            record_bytes: self.ix.bytes,
            utterances: self.ix.transcripts.len() as u32,
            media_refs: self.ix.transcripts.len() as u32,
            streams: self.sync.len() as u32,
            cursors: self.cursors.len() as u32,
            gaps: self.gaps.len() as u32,
            counters: self.counters,
            sync: self.sync.values().map(SyncTrack::map).collect(),
            schema_version: MEMORY_SCHEMA_VERSION,
        }
    }

    // ------------------------------------------------------------ erasure

    /// Erase everything: journal, indexes, derived items, clock maps,
    /// cursors and gaps. Every category is recounted afterwards; a store
    /// that could not remove everything makes the report partial.
    pub fn erase(&mut self) -> MemoryErasure {
        let held = self.store.len() as u64;
        let mut report = MemoryErasure {
            transcript_revisions: self.ix.revisions(),
            segment_links: self.ix.segment_links(),
            media_refs: self.ix.transcripts.len() as u64,
            sync_segments: self.sync.values().map(|t| t.segment_count() as u64).sum(),
            cursors: self.cursors.len() as u64,
            gaps: self.gaps.len() as u64,
            ..MemoryErasure::default()
        };
        if let Ok(seqs) = self.store.seqs() {
            for seq in seqs {
                let _ = self.store.remove(seq);
            }
        }
        self.ix = Indexes::default();
        self.sync.clear();
        self.cursors.clear();
        self.gaps.clear();
        self.quarantined.clear();
        self.orphans.clear();
        let remaining = self.store.len() as u64;
        report.records = held.saturating_sub(remaining);
        report.remaining = remaining;
        report.verified = remaining == 0
            && self.ix.is_empty()
            && self.sync.is_empty()
            && self.cursors.is_empty()
            && self.gaps.is_empty();
        report
    }

    // ------------------------------------------------------------ recovery

    /// A copy of the indexes, to compare with a rebuild.
    pub fn snapshot(&self) -> IndexSnapshot {
        IndexSnapshot(self.ix.clone())
    }

    /// Rebuild every index from the store (crash recovery of the
    /// indexes). Records are verified; failures are quarantined. Released,
    /// expired and quarantined records are not brought back. On a store
    /// error the old indexes are kept unchanged.
    pub fn rebuild(&mut self) -> Result<RebuildReport, CeError> {
        let seqs = self.store.seqs().map_err(|e| store_error(&e))?;
        let mut ix = Indexes::default();
        let mut report = RebuildReport::default();
        let mut failed: Vec<(u64, IntegrityFailure)> = Vec::new();
        let mut stale: Vec<u64> = Vec::new();
        for seq in seqs {
            if seq < self.floor_seq
                || self.orphans.contains(&seq)
                || self.quarantined.contains(&seq)
            {
                report.skipped += 1;
                if seq < self.floor_seq || self.orphans.contains(&seq) {
                    stale.push(seq);
                }
                continue;
            }
            let record = self.store.get(seq).map_err(|e| store_error(&e))?;
            match record {
                None => failed.push((seq, IntegrityFailure::Missing)),
                Some(r) => match verify(&r) {
                    Ok(()) if r.seq == seq && r.session_id == self.session => {
                        let bytes = canonical(&r).len() as u64;
                        ix.insert(&r, bytes);
                        report.indexed += 1;
                    }
                    Ok(()) => failed.push((seq, IntegrityFailure::DigestMismatch)),
                    Err(f) => failed.push((seq, f)),
                },
            }
        }
        self.ix = ix;
        for seq in stale {
            if self.store.remove(seq).is_ok() {
                self.orphans.remove(&seq);
            } else {
                self.orphans.insert(seq);
            }
        }
        for (seq, f) in failed {
            report.quarantined += 1;
            self.quarantine(seq, f);
        }
        Ok(report)
    }
}
