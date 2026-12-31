//! Phase 11 memory: gate, recording, ordering, REWIND, capacity, expiry,
//! integrity, failure, erasure and rebuild.

use std::collections::{BTreeMap, BTreeSet};

use ce_core::conversation::{
    Attribution, ClockDomain, Confidence, ConversationEvent, EvidenceSource, SegmentId,
    SegmentStatus, SpeakerId, SpeakerSegment, UnknownReason,
};
use ce_core::event::{EVENT_SCHEMA_VERSION, EventEnvelope, EventPayload, EventSource};
use ce_core::ids::{AudioStreamId, EventId, SessionId};
use ce_core::memory::{
    CursorState, ExhaustionPolicy, GapReason, IntegrityFailure, ItemKind, MediaAvailability,
    MediaUnavailable, MemoryClass, MemoryEvent, MemoryLimitKind, MemoryLimits, MemoryPolicy,
    MemoryState, MemoryStopReason, RevisionPolicy, RewindRequest, StepRequest, TimelineEvent,
    TimelineQuery, Visibility, codes,
};
use ce_core::privacy::{ConsentState, DataClass, RetentionPolicy};
use ce_core::session::SessionState;
use ce_core::speech::{
    HintSource, RecognitionMode, RevisionStatus, SpeechEvent, SpeechMeta, TranscriptDelta,
    TranscriptRevision, TranscriptText,
};
use ce_core::time::{MonotonicTime, WallTime};
use ce_memory::{InMemoryJournal, JournalStore, Memory, StartContext, StoreError};

const RATE: u32 = 16_000;

fn uuid(n: u8) -> uuid::Uuid {
    uuid::Uuid::from_bytes([n; 16])
}

fn session() -> SessionId {
    SessionId::from_uuid(uuid(1))
}

fn other_session() -> SessionId {
    SessionId::from_uuid(uuid(2))
}

fn stream() -> AudioStreamId {
    AudioStreamId::from_uuid(uuid(3))
}

fn ms(v: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(v * 1_000_000)
}

fn frames(t_ms: u64) -> u64 {
    t_ms * u64::from(RATE) / 1000
}

fn rate(_: AudioStreamId) -> Option<u32> {
    Some(RATE)
}

fn no_rate(_: AudioStreamId) -> Option<u32> {
    None
}

fn policy(classes: &[MemoryClass], retention: RetentionPolicy) -> MemoryPolicy {
    MemoryPolicy {
        purpose: "rewind test".into(),
        classes: classes.iter().copied().collect(),
        retention,
        on_full: ExhaustionPolicy::Stop,
        limits: MemoryLimits::default(),
    }
}

fn granted() -> ConsentState {
    ConsentState::Granted {
        at: WallTime::from_unix_nanos(42),
    }
}

fn start_with<S: JournalStore>(p: MemoryPolicy, store: S) -> Memory<S> {
    Memory::start(
        p,
        StartContext {
            session: session(),
            generation: 1,
            retention: &RetentionPolicy::Session,
            consent: &granted(),
            now: ms(0),
        },
        store,
    )
    .unwrap()
}

fn start(p: MemoryPolicy) -> Memory {
    start_with(p, InMemoryJournal::default())
}

fn all_classes() -> MemoryPolicy {
    policy(&MemoryClass::ALL, RetentionPolicy::Session)
}

struct Env {
    next: u64,
}

impl Env {
    fn new() -> Self {
        Self { next: 1 }
    }

    fn make(
        &mut self,
        at: MonotonicTime,
        s: SessionId,
        payload: EventPayload,
        privacy: DataClass,
    ) -> EventEnvelope {
        let n = self.next;
        self.next += 1;
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&n.to_be_bytes());
        EventEnvelope {
            schema_version: EVENT_SCHEMA_VERSION,
            id: EventId::from_uuid(uuid::Uuid::from_bytes(b)),
            sequence: n,
            emitted_at: WallTime::from_unix_nanos(1_000 + n),
            monotonic: at,
            source: EventSource::Runtime,
            session_id: Some(s),
            correlation_id: None,
            causation_id: None,
            privacy,
            payload,
        }
    }
}

fn transcript(
    utt: u64,
    revision: u32,
    status: RevisionStatus,
    text: &str,
    t0: u64,
    t1: u64,
) -> EventPayload {
    EventPayload::Speech(SpeechEvent::Transcript(Box::new(TranscriptRevision {
        meta: SpeechMeta {
            stream: stream(),
            utterance: utt,
            sequence_range: (0, 1),
            frame_range: (frames(t0), frames(t1)),
            time_range: (ms(t0), ms(t1)),
            input_end_frame: frames(t1),
            discontinuity: None,
            mode: RecognitionMode::Full,
            hints: HintSource::Activity,
        },
        revision,
        status,
        text: TranscriptText {
            committed: text.into(),
            provisional: String::new(),
        },
        delta: TranscriptDelta::default(),
        commit_amended: false,
        words: None,
        score: None,
        language: None,
        final_reason: None,
    })))
}

fn segment(
    utt: u64,
    id: u64,
    revision: u32,
    speaker: Option<u32>,
    status: SegmentStatus,
    t0: u64,
    t1: u64,
) -> EventPayload {
    EventPayload::Conversation(ConversationEvent::Segment(Box::new(SpeakerSegment {
        id: SegmentId(id),
        revision,
        supersedes: revision.checked_sub(1),
        stream: stream(),
        utterance: utt,
        part: 0,
        frame_range: (frames(t0), frames(t1)),
        time_range: (ms(t0), ms(t1)),
        clock: ClockDomain::Monotonic,
        boundary_uncertainty_ms: None,
        attribution: match speaker {
            Some(s) => Attribution::Speaker {
                speaker: SpeakerId(s),
                confidence: Confidence::Declared,
                source: EvidenceSource::StreamBinding,
            },
            None => Attribution::Unknown {
                reason: UnknownReason::NoEvidence,
            },
        },
        status,
        source_revision: 0,
    })))
}

fn lifecycle() -> EventPayload {
    EventPayload::SessionStateChanged {
        from: SessionState::Created,
        to: SessionState::Active,
    }
}

/// Observe `payload` at `at` (dispatch time = ingest time).
fn feed(m: &mut Memory<impl JournalStore>, e: &mut Env, at: MonotonicTime, payload: EventPayload) {
    let env = e.make(at, session(), payload, DataClass::Content);
    m.observe(&env, &rate, at);
}

fn all(m: &mut Memory<impl JournalStore>, now: MonotonicTime) -> Vec<TimelineEvent> {
    let mut out = Vec::new();
    let mut q = TimelineQuery {
        limit: Some(3),
        ..TimelineQuery::default()
    };
    loop {
        let page = m.query(&q, now).unwrap();
        out.extend(page.records);
        match page.next {
            Some(n) => q.after = Some(n),
            None => break,
        }
    }
    out
}

/// A store with injectable faults and tampering.
#[derive(Default)]
struct Faulty {
    records: BTreeMap<u64, TimelineEvent>,
    fail_append: bool,
    fail_remove: bool,
    fail_get: bool,
}

impl Faulty {
    fn tamper(&mut self, seq: u64) {
        let r = self.records.get_mut(&seq).unwrap();
        r.kind.push('!');
    }
}

impl JournalStore for Faulty {
    fn append(&mut self, record: &TimelineEvent) -> Result<(), StoreError> {
        if self.fail_append {
            return Err(StoreError {
                operation: "append",
                detail: "injected".into(),
            });
        }
        self.records.insert(record.seq, record.clone());
        Ok(())
    }

    fn get(&self, seq: u64) -> Result<Option<TimelineEvent>, StoreError> {
        if self.fail_get {
            return Err(StoreError {
                operation: "get",
                detail: "injected".into(),
            });
        }
        Ok(self.records.get(&seq).cloned())
    }

    fn remove(&mut self, seq: u64) -> Result<bool, StoreError> {
        if self.fail_remove {
            return Err(StoreError {
                operation: "remove",
                detail: "injected".into(),
            });
        }
        Ok(self.records.remove(&seq).is_some())
    }

    fn seqs(&self) -> Result<Vec<u64>, StoreError> {
        Ok(self.records.keys().copied().collect())
    }

    fn len(&self) -> usize {
        self.records.len()
    }
}

// ---------------------------------------------------------------- gate

#[test]
fn memory_starts_only_with_consent_a_finite_session_and_a_valid_policy() {
    let ctx = |retention: &'static RetentionPolicy, consent: &'static ConsentState| StartContext {
        session: session(),
        generation: 1,
        retention,
        consent,
        now: ms(0),
    };
    static SESSION: RetentionPolicy = RetentionPolicy::Session;
    static EPHEMERAL: RetentionPolicy = RetentionPolicy::Ephemeral;
    static BOUNDED: RetentionPolicy = RetentionPolicy::Bounded { max_ms: 1000 };
    static UNKNOWN: ConsentState = ConsentState::Unknown;
    static DENIED: ConsentState = ConsentState::Denied;
    static GRANTED: ConsentState = ConsentState::Granted {
        at: WallTime::from_unix_nanos(1),
    };
    let code = |r: Result<Memory, ce_core::error::CeError>| r.unwrap_err().code().to_owned();

    for consent in [&UNKNOWN, &DENIED] {
        assert_eq!(
            code(Memory::start(
                all_classes(),
                ctx(&SESSION, consent),
                InMemoryJournal::default()
            )),
            codes::NO_CONSENT
        );
    }
    assert_eq!(
        code(Memory::start(
            all_classes(),
            ctx(&EPHEMERAL, &GRANTED),
            InMemoryJournal::default()
        )),
        codes::EPHEMERAL_SESSION
    );
    assert_eq!(
        code(Memory::start(
            all_classes(),
            ctx(&BOUNDED, &GRANTED),
            InMemoryJournal::default()
        )),
        codes::RETENTION_EXCEEDS_SESSION
    );
    let mut longer = all_classes();
    longer.retention = RetentionPolicy::Bounded { max_ms: 2000 };
    assert_eq!(
        code(Memory::start(
            longer,
            ctx(&BOUNDED, &GRANTED),
            InMemoryJournal::default()
        )),
        codes::RETENTION_EXCEEDS_SESSION
    );
    let mut empty = all_classes();
    empty.classes.clear();
    assert_eq!(
        code(Memory::start(
            empty,
            ctx(&SESSION, &GRANTED),
            InMemoryJournal::default()
        )),
        codes::INVALID_POLICY
    );
    let mut within = all_classes();
    within.retention = RetentionPolicy::Bounded { max_ms: 1000 };
    let mut m = Memory::start(within, ctx(&BOUNDED, &GRANTED), InMemoryJournal::default()).unwrap();
    assert!(matches!(
        m.take_events()[..],
        [MemoryEvent::Started { generation: 1, .. }]
    ));
    assert!(m.is_recording());
}

// ---------------------------------------------------------------- recording

#[test]
fn only_policy_classes_of_this_session_are_recorded_and_never_biometric_or_memory_events() {
    let mut m = start(policy(&[MemoryClass::Transcript], RetentionPolicy::Session));
    let mut e = Env::new();
    feed(
        &mut m,
        &mut e,
        ms(10),
        transcript(0, 0, RevisionStatus::Final, "hello", 0, 500),
    );
    feed(
        &mut m,
        &mut e,
        ms(20),
        segment(0, 0, 0, Some(1), SegmentStatus::Closed, 0, 500),
    );
    feed(&mut m, &mut e, ms(30), lifecycle());
    let bio = e.make(
        ms(40),
        session(),
        transcript(1, 0, RevisionStatus::Final, "x", 600, 700),
        DataClass::Biometric,
    );
    m.observe(&bio, &rate, ms(40));
    let secret = e.make(
        ms(41),
        session(),
        transcript(1, 0, RevisionStatus::Final, "x", 600, 700),
        DataClass::Secret,
    );
    m.observe(&secret, &rate, ms(41));
    let other = e.make(
        ms(50),
        other_session(),
        transcript(2, 0, RevisionStatus::Final, "theirs", 800, 900),
        DataClass::Content,
    );
    m.observe(&other, &rate, ms(50));
    let own = e.make(
        ms(60),
        session(),
        EventPayload::Memory(MemoryEvent::Expired {
            generation: 1,
            records: 0,
        }),
        DataClass::Operational,
    );
    m.observe(&own, &rate, ms(60));

    let records = all(&mut m, ms(100));
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, "speech.transcript");
    assert_eq!(records[0].class, MemoryClass::Transcript);
    assert_eq!(records[0].data_class, DataClass::Content);
    let s = m.status(ms(100));
    assert_eq!(s.counters.recorded, 1);
    assert_eq!(s.counters.skipped_class, 2);
    assert_eq!(s.counters.skipped_privacy, 2);
    let json = serde_json::to_string(&all(&mut m, ms(100))).unwrap();
    assert!(!json.contains("theirs"));
}

#[test]
fn records_carry_provenance_and_survive_a_json_round_trip_intact() {
    let mut m = start(all_classes());
    let mut e = Env::new();
    feed(
        &mut m,
        &mut e,
        ms(700),
        transcript(4, 2, RevisionStatus::Final, "provenance", 100, 600),
    );
    let r = all(&mut m, ms(800)).remove(0);
    assert_eq!(r.seq, 0);
    assert_eq!(r.event_sequence, 1);
    assert_eq!(r.session_id, session());
    assert_eq!(r.stream, Some(stream()));
    assert_eq!(r.utterance, Some(4));
    assert_eq!(r.revision, Some(2));
    assert_eq!(r.event_time, ms(100));
    assert_eq!(r.interval, Some((ms(100), ms(600))));
    assert_eq!(r.ingest_time, ms(700));
    assert_eq!(r.clock, ClockDomain::Monotonic);
    assert_eq!(r.policy, m.policy().fingerprint());
    assert_eq!(r.integrity.algorithm, "fnv1a64");
    assert!(!r.integrity.cryptographic);
    let back: TimelineEvent = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back, r);
    assert_eq!(ce_memory::integrity::verify(&back), Ok(()));
    let mut forged = back.clone();
    forged.revision = Some(3);
    assert_eq!(
        ce_memory::integrity::verify(&forged),
        Err(IntegrityFailure::DigestMismatch)
    );
    forged = back;
    forged.schema_version = 2;
    assert_eq!(
        ce_memory::integrity::verify(&forged),
        Err(IntegrityFailure::UnsupportedSchema)
    );
}

// ---------------------------------------------------------------- ordering

#[test]
fn retrieval_orders_by_event_time_then_journal_sequence_and_pages_are_stable() {
    let mut m = start(all_classes());
    let mut e = Env::new();
    // Recorded out of event-time order, with ties.
    feed(
        &mut m,
        &mut e,
        ms(500),
        transcript(1, 0, RevisionStatus::Final, "b", 300, 400),
    );
    feed(
        &mut m,
        &mut e,
        ms(510),
        transcript(0, 0, RevisionStatus::Final, "a", 100, 200),
    );
    feed(
        &mut m,
        &mut e,
        ms(520),
        segment(1, 7, 0, Some(1), SegmentStatus::Closed, 300, 400),
    );
    feed(
        &mut m,
        &mut e,
        ms(530),
        segment(0, 6, 0, Some(1), SegmentStatus::Closed, 100, 200),
    );
    feed(&mut m, &mut e, ms(540), lifecycle());

    let records = all(&mut m, ms(600));
    let order: Vec<(u64, u64)> = records
        .iter()
        .map(|r| (r.event_time.as_nanos() / 1_000_000, r.seq))
        .collect();
    assert_eq!(
        order,
        vec![(100, 1), (100, 3), (300, 0), (300, 2), (540, 4)]
    );

    let page = m
        .query(
            &TimelineQuery {
                limit: Some(10),
                ..TimelineQuery::default()
            },
            ms(600),
        )
        .unwrap();
    assert_eq!(page.records, records);
    assert!(page.next.is_none());

    let only = m
        .query(
            &TimelineQuery {
                from: Some(ms(150)),
                to: Some(ms(540)),
                kinds: BTreeSet::from(["conversation.segment".to_owned()]),
                ..TimelineQuery::default()
            },
            ms(600),
        )
        .unwrap();
    assert_eq!(
        only.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![2]
    );
    let typed = m
        .query(
            &TimelineQuery {
                classes: BTreeSet::from([MemoryClass::Lifecycle]),
                ..TimelineQuery::default()
            },
            ms(600),
        )
        .unwrap();
    assert_eq!(typed.records.len(), 1);
    assert_eq!(typed.records[0].kind, "session_state_changed");
}

#[test]
fn queries_fail_closed_on_bad_bounds() {
    let mut m = start(policy(&[MemoryClass::Transcript], RetentionPolicy::Session));
    let bad = [
        TimelineQuery {
            limit: Some(0),
            ..TimelineQuery::default()
        },
        TimelineQuery {
            limit: Some(257),
            ..TimelineQuery::default()
        },
        TimelineQuery {
            classes: BTreeSet::from([MemoryClass::Semantic]),
            ..TimelineQuery::default()
        },
        TimelineQuery {
            from: Some(ms(5)),
            to: Some(ms(4)),
            ..TimelineQuery::default()
        },
        TimelineQuery {
            kinds: BTreeSet::from([String::new()]),
            ..TimelineQuery::default()
        },
    ];
    for q in bad {
        assert_eq!(
            m.query(&q, ms(1)).unwrap_err().code(),
            codes::INVALID_QUERY,
            "{q:?}"
        );
    }
}

// ---------------------------------------------------------------- rewind

#[test]
fn rewind_shows_latest_revisions_or_what_was_known_at_the_time() {
    let mut m = start(all_classes());
    let mut e = Env::new();
    feed(
        &mut m,
        &mut e,
        ms(1000),
        transcript(0, 0, RevisionStatus::Partial, "hello wor", 500, 1000),
    );
    feed(
        &mut m,
        &mut e,
        ms(2000),
        transcript(0, 1, RevisionStatus::Final, "hello world", 500, 1500),
    );

    let latest = m
        .open_cursor(
            &RewindRequest {
                from: Some(ms(0)),
                classes: BTreeSet::new(),
                revisions: RevisionPolicy::Latest,
            },
            ms(2100),
        )
        .unwrap();
    let w = m
        .step(
            latest.id,
            &StepRequest {
                duration_ms: 3000,
                max_records: None,
            },
            ms(2100),
        )
        .unwrap();
    assert_eq!(w.transcripts.len(), 1);
    let span = &w.transcripts[0];
    assert_eq!(
        (span.revision, span.status, span.text.as_str()),
        (1, RevisionStatus::Final, "hello world")
    );
    assert_eq!(
        span.chain.iter().map(|l| l.revision).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert_eq!(span.text_class, DataClass::Content);
    // A span is derived from the records it names, never captured.
    assert_eq!(span.item.kind, ItemKind::Derived);
    assert_eq!(span.item.sources, vec![0, 1]);
    assert_eq!(span.item.visibility, Visibility::Session);
    assert_eq!(w.records.len(), 2);
    assert_eq!(
        w.policy.consent_granted_at,
        Some(WallTime::from_unix_nanos(42))
    );

    let recorded = m
        .open_cursor(
            &RewindRequest {
                from: Some(ms(0)),
                classes: BTreeSet::new(),
                revisions: RevisionPolicy::AsRecorded,
            },
            ms(2100),
        )
        .unwrap();
    let w1 = m
        .step(
            recorded.id,
            &StepRequest {
                duration_ms: 1500,
                max_records: None,
            },
            ms(2100),
        )
        .unwrap();
    assert_eq!(w1.window, (ms(0), ms(1500)));
    assert_eq!(w1.transcripts.len(), 1);
    assert_eq!(
        (w1.transcripts[0].revision, w1.transcripts[0].text.as_str()),
        (0, "hello wor")
    );
    assert_eq!(
        w1.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![0]
    );
    let w2 = m
        .step(
            recorded.id,
            &StepRequest {
                duration_ms: 1500,
                max_records: None,
            },
            ms(2100),
        )
        .unwrap();
    assert_eq!(w2.window, (ms(1500), ms(3000)));
    assert_eq!(
        (w2.transcripts[0].revision, w2.transcripts[0].text.as_str()),
        (1, "hello world")
    );
    assert_eq!(w2.cursor.steps, 2);
    assert_eq!(w2.cursor.state, CursorState::Open, "still recording");
}

#[test]
fn transcripts_link_to_their_latest_speaker_segments() {
    let mut m = start(all_classes());
    let mut e = Env::new();
    feed(
        &mut m,
        &mut e,
        ms(600),
        transcript(0, 0, RevisionStatus::Final, "who said this", 0, 500),
    );
    feed(
        &mut m,
        &mut e,
        ms(610),
        segment(0, 1, 0, Some(1), SegmentStatus::Closed, 0, 500),
    );
    feed(
        &mut m,
        &mut e,
        ms(620),
        segment(0, 1, 1, Some(2), SegmentStatus::Closed, 0, 500),
    );
    feed(
        &mut m,
        &mut e,
        ms(630),
        segment(0, 2, 0, None, SegmentStatus::Closed, 300, 500),
    );
    feed(
        &mut m,
        &mut e,
        ms(640),
        segment(0, 3, 0, Some(1), SegmentStatus::Retracted, 400, 500),
    );

    let c = m
        .open_cursor(
            &RewindRequest {
                from: Some(ms(0)),
                classes: BTreeSet::new(),
                revisions: RevisionPolicy::Latest,
            },
            ms(700),
        )
        .unwrap();
    let w = m
        .step(
            c.id,
            &StepRequest {
                duration_ms: 1000,
                max_records: None,
            },
            ms(700),
        )
        .unwrap();
    let speakers: Vec<_> = w.transcripts[0]
        .speakers
        .iter()
        .map(|s| (s.segment, s.revision, s.speaker))
        .collect();
    assert_eq!(
        speakers,
        vec![
            (SegmentId(1), 1, Some(SpeakerId(2))),
            (SegmentId(2), 0, None)
        ],
        "latest revision per segment, unknown kept unknown, retracted dropped"
    );

    // Without the conversation class, no speakers are linked.
    let c2 = m
        .open_cursor(
            &RewindRequest {
                from: Some(ms(0)),
                classes: BTreeSet::from([MemoryClass::Transcript]),
                revisions: RevisionPolicy::Latest,
            },
            ms(700),
        )
        .unwrap();
    let w2 = m
        .step(
            c2.id,
            &StepRequest {
                duration_ms: 1000,
                max_records: None,
            },
            ms(700),
        )
        .unwrap();
    assert!(w2.transcripts[0].speakers.is_empty());
    assert!(
        w2.records
            .iter()
            .all(|r| r.class == MemoryClass::Transcript)
    );
}

#[test]
fn media_is_referenced_never_retained() {
    let mut m = start(all_classes());
    let mut e = Env::new();
    feed(
        &mut m,
        &mut e,
        ms(600),
        transcript(5, 0, RevisionStatus::Final, "audio here", 0, 500),
    );
    let c = m
        .open_cursor(
            &RewindRequest {
                from: Some(ms(0)),
                classes: BTreeSet::new(),
                revisions: RevisionPolicy::Latest,
            },
            ms(700),
        )
        .unwrap();
    let w = m
        .step(
            c.id,
            &StepRequest {
                duration_ms: 1000,
                max_records: None,
            },
            ms(700),
        )
        .unwrap();
    assert_eq!(w.media.len(), 1);
    let media = &w.media[0];
    assert_eq!(
        media.availability,
        MediaAvailability::Unavailable {
            reason: MediaUnavailable::NotRetained
        }
    );
    assert_eq!(media.frame_range, (0, frames(500)));
    assert_eq!(media.format.map(|f| f.sample_rate), Some(RATE));
    assert!(media.integrity.is_none());
    assert_eq!(media.item.kind, ItemKind::Derived);
    assert!(!media.item.sources.is_empty());
    let w_again = m
        .step(
            c.id,
            &StepRequest {
                duration_ms: 1,
                max_records: None,
            },
            ms(700),
        )
        .unwrap();
    assert!(w_again.media.is_empty());
    let c2 = m
        .open_cursor(
            &RewindRequest {
                from: Some(ms(0)),
                classes: BTreeSet::new(),
                revisions: RevisionPolicy::Latest,
            },
            ms(700),
        )
        .unwrap();
    let w2 = m
        .step(
            c2.id,
            &StepRequest {
                duration_ms: 1000,
                max_records: None,
            },
            ms(700),
        )
        .unwrap();
    assert_eq!(w2.media[0].id, media.id, "media ids are deterministic");
}

#[test]
fn cursors_are_bounded_validated_truncate_and_end() {
    let mut p = all_classes();
    p.limits.max_cursors = 2;
    let mut m = start(p);
    let mut e = Env::new();
    for i in 0..5 {
        feed(&mut m, &mut e, ms(100 + i), lifecycle());
    }
    let open = |m: &mut Memory| {
        m.open_cursor(
            &RewindRequest {
                from: Some(ms(0)),
                classes: BTreeSet::new(),
                revisions: RevisionPolicy::Latest,
            },
            ms(200),
        )
    };
    let a = open(&mut m).unwrap();
    let _b = open(&mut m).unwrap();
    assert_eq!(open(&mut m).unwrap_err().code(), codes::CURSOR_CAPACITY);
    assert_eq!(open(&mut m).unwrap_err().code(), codes::CURSOR_CAPACITY);
    let limits: Vec<_> = m
        .take_events()
        .into_iter()
        .filter(|ev| {
            matches!(
                ev,
                MemoryEvent::LimitReached {
                    kind: MemoryLimitKind::Cursors,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(limits.len(), 1, "once per episode");

    for bad in [
        StepRequest {
            duration_ms: 0,
            max_records: None,
        },
        StepRequest {
            duration_ms: 600_001,
            max_records: None,
        },
        StepRequest {
            duration_ms: 10,
            max_records: Some(0),
        },
    ] {
        assert_eq!(
            m.step(a.id, &bad, ms(200)).unwrap_err().code(),
            codes::INVALID_QUERY
        );
    }

    // Truncation: two records per window, the cursor resumes exactly.
    let mut seen = Vec::new();
    for _ in 0..3 {
        let w = m
            .step(
                a.id,
                &StepRequest {
                    duration_ms: 1000,
                    max_records: Some(2),
                },
                ms(200),
            )
            .unwrap();
        seen.extend(w.records.iter().map(|r| r.seq));
        if !w.truncated {
            break;
        }
    }
    assert_eq!(seen, vec![0, 1, 2, 3, 4]);

    let closed = m.close_cursor(a.id).unwrap();
    assert_eq!(closed.state, CursorState::Closed);
    assert_eq!(
        m.step(
            a.id,
            &StepRequest {
                duration_ms: 10,
                max_records: None
            },
            ms(200)
        )
        .unwrap_err()
        .code(),
        codes::UNKNOWN_CURSOR
    );
    assert_eq!(
        m.close_cursor(a.id).unwrap_err().code(),
        codes::UNKNOWN_CURSOR
    );
    open(&mut m).unwrap();

    // After memory stops, a cursor past the end is ended.
    m.stop(MemoryStopReason::Requested, ms(300));
    let c = m.open_cursor(
        &RewindRequest {
            from: Some(ms(250)),
            classes: BTreeSet::new(),
            revisions: RevisionPolicy::Latest,
        },
        ms(300),
    );
    assert_eq!(c.unwrap_err().code(), codes::CURSOR_CAPACITY);
    let b = _b;
    let s = m.seek(b.id, ms(400)).unwrap();
    assert_eq!(s.position, ms(400));
    let w = m
        .step(
            b.id,
            &StepRequest {
                duration_ms: 10,
                max_records: None,
            },
            ms(500),
        )
        .unwrap();
    assert_eq!(w.cursor.state, CursorState::Ended);
    assert!(w.records.is_empty());
}

// ---------------------------------------------------------------- capacity

#[test]
fn a_full_journal_stops_when_the_policy_says_stop() {
    let mut p = all_classes();
    p.limits.max_records = 3;
    let mut m = start(p);
    let mut e = Env::new();
    for i in 0..5 {
        feed(&mut m, &mut e, ms(100 * (i + 1)), lifecycle());
    }
    assert_eq!(
        m.state(),
        MemoryState::Stopped {
            reason: MemoryStopReason::CapacityFull
        }
    );
    let events = m.take_events();
    assert_eq!(
        events
            .iter()
            .filter(|ev| matches!(
                ev,
                MemoryEvent::LimitReached {
                    kind: MemoryLimitKind::Records,
                    on_full: Some(ExhaustionPolicy::Stop),
                    ..
                }
            ))
            .count(),
        1
    );
    assert!(events.iter().any(|ev| matches!(
        ev,
        MemoryEvent::Stopped {
            reason: MemoryStopReason::CapacityFull,
            ..
        }
    )));
    let page = m.query(&TimelineQuery::default(), ms(600)).unwrap();
    assert_eq!(page.records.len(), 3, "what was recorded stays");
    assert!(
        page.gaps
            .iter()
            .any(|g| g.reason == GapReason::CapacityStopped && g.to.is_none())
    );
    assert!(!page.coverage.recording);
    assert_eq!(page.coverage.to, ms(400));
}

#[test]
fn a_full_journal_releases_the_oldest_when_the_policy_says_so() {
    let mut p = all_classes();
    p.limits.max_records = 3;
    p.on_full = ExhaustionPolicy::DropOldest;
    let mut m = start(p);
    let mut e = Env::new();
    for i in 0..6 {
        feed(&mut m, &mut e, ms(100 * (i + 1)), lifecycle());
    }
    assert!(m.is_recording());
    let page = m.query(&TimelineQuery::default(), ms(700)).unwrap();
    assert_eq!(
        page.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![3, 4, 5]
    );
    assert_eq!(page.coverage.before, GapReason::CapacityReleased);
    assert_eq!(page.coverage.from, ms(400));
    assert!(
        page.gaps
            .iter()
            .any(|g| g.reason == GapReason::CapacityReleased)
    );
    assert_eq!(m.status(ms(700)).counters.released, 3);
    assert_eq!(m.store().len(), 3, "released records leave the store");
    let limits = m
        .take_events()
        .into_iter()
        .filter(|ev| matches!(ev, MemoryEvent::LimitReached { .. }))
        .count();
    assert_eq!(limits, 1);
}

// ---------------------------------------------------------------- expiry

#[test]
fn bounded_retention_expires_each_record_on_time() {
    let mut p = all_classes();
    p.retention = RetentionPolicy::Bounded { max_ms: 1000 };
    let mut m = Memory::start(
        p,
        StartContext {
            session: session(),
            generation: 3,
            retention: &RetentionPolicy::Bounded { max_ms: 5000 },
            consent: &granted(),
            now: ms(0),
        },
        InMemoryJournal::default(),
    )
    .unwrap();
    let mut e = Env::new();
    feed(&mut m, &mut e, ms(100), lifecycle());
    feed(&mut m, &mut e, ms(600), lifecycle());
    assert_eq!(m.status(ms(1099)).records, 2);
    assert_eq!(m.status(ms(1099)).retention.next_expiry, Some(ms(1100)));
    m.take_events();
    m.expire(ms(1100));
    assert_eq!(
        m.take_events(),
        vec![MemoryEvent::Expired {
            generation: 3,
            records: 1
        }]
    );
    let page = m.query(&TimelineQuery::default(), ms(1100)).unwrap();
    assert_eq!(
        page.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![1]
    );
    assert_eq!(page.coverage.before, GapReason::Expired);
    assert_eq!(page.coverage.from, ms(600));
    // A query also expires.
    let page = m.query(&TimelineQuery::default(), ms(1600)).unwrap();
    assert!(page.records.is_empty());
    assert_eq!(m.store().len(), 0);
    assert_eq!(m.status(ms(1600)).counters.expired, 2);
    // The window before coverage is reported as expired.
    let page = m
        .query(
            &TimelineQuery {
                from: Some(ms(0)),
                to: Some(ms(2000)),
                ..TimelineQuery::default()
            },
            ms(1600),
        )
        .unwrap();
    assert_eq!(page.gaps[0].reason, GapReason::Expired);
}

// ---------------------------------------------------------------- integrity

#[test]
fn a_tampered_or_missing_record_is_quarantined_never_returned() {
    let mut m = start_with(all_classes(), Faulty::default());
    let mut e = Env::new();
    for i in 0..4 {
        feed(&mut m, &mut e, ms(100 * (i + 1)), lifecycle());
    }
    m.take_events();
    m.store_mut().tamper(1);
    m.store_mut().records.remove(&2);
    let page = m.query(&TimelineQuery::default(), ms(500)).unwrap();
    assert_eq!(
        page.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![0, 3]
    );
    assert_eq!(page.quarantined, 2);
    let events = m.take_events();
    assert!(events.contains(&MemoryEvent::Quarantined {
        generation: 1,
        seq: 1,
        failure: IntegrityFailure::DigestMismatch
    }));
    assert!(events.contains(&MemoryEvent::Quarantined {
        generation: 1,
        seq: 2,
        failure: IntegrityFailure::Missing
    }));
    let again = m.query(&TimelineQuery::default(), ms(500)).unwrap();
    assert_eq!(again.quarantined, 0, "quarantined records left the indexes");
    assert_eq!(
        again
            .gaps
            .iter()
            .filter(|g| g.reason == GapReason::Quarantined)
            .count(),
        2
    );
    assert_eq!(m.status(ms(500)).counters.quarantined, 2);
    // A rebuild does not resurrect the quarantined record.
    m.rebuild().unwrap();
    assert_eq!(
        all(&mut m, ms(500))
            .iter()
            .map(|r| r.seq)
            .collect::<Vec<_>>(),
        vec![0, 3]
    );
}

#[test]
fn a_store_read_failure_is_an_error_not_an_empty_answer() {
    let mut m = start_with(all_classes(), Faulty::default());
    let mut e = Env::new();
    feed(&mut m, &mut e, ms(100), lifecycle());
    m.store_mut().fail_get = true;
    assert_eq!(
        m.query(&TimelineQuery::default(), ms(200))
            .unwrap_err()
            .code(),
        codes::STORE_ERROR
    );
    assert_eq!(m.status(ms(200)).counters.read_failures, 1);
    m.store_mut().fail_get = false;
    assert_eq!(
        m.query(&TimelineQuery::default(), ms(200))
            .unwrap()
            .records
            .len(),
        1
    );
}

#[test]
fn a_write_failure_stops_recording_and_indexes_nothing() {
    let mut m = start_with(all_classes(), Faulty::default());
    let mut e = Env::new();
    feed(&mut m, &mut e, ms(100), lifecycle());
    m.store_mut().fail_append = true;
    feed(&mut m, &mut e, ms(200), lifecycle());
    m.store_mut().fail_append = false;
    feed(&mut m, &mut e, ms(300), lifecycle());
    assert_eq!(
        m.state(),
        MemoryState::Stopped {
            reason: MemoryStopReason::WriteFailed
        }
    );
    let page = m.query(&TimelineQuery::default(), ms(400)).unwrap();
    assert_eq!(page.records.len(), 1);
    assert!(
        page.gaps
            .iter()
            .any(|g| g.reason == GapReason::WriteFailed && g.from == ms(200) && g.to.is_none())
    );
    let s = m.status(ms(400));
    assert_eq!((s.counters.recorded, s.counters.write_failures), (1, 1));
    assert_eq!(s.stopped_at, Some(ms(200)));
}

// ---------------------------------------------------------------- erasure

#[test]
fn erasure_removes_every_category_and_verifies_it() {
    let mut m = start(all_classes());
    let mut e = Env::new();
    feed(
        &mut m,
        &mut e,
        ms(600),
        transcript(0, 0, RevisionStatus::Partial, "one", 0, 500),
    );
    feed(
        &mut m,
        &mut e,
        ms(700),
        transcript(0, 1, RevisionStatus::Final, "one two", 0, 600),
    );
    feed(
        &mut m,
        &mut e,
        ms(710),
        segment(0, 0, 0, Some(1), SegmentStatus::Closed, 0, 600),
    );
    m.open_cursor(
        &RewindRequest {
            from: None,
            classes: BTreeSet::new(),
            revisions: RevisionPolicy::Latest,
        },
        ms(800),
    )
    .unwrap();
    let r = m.erase();
    assert_eq!(
        (
            r.records,
            r.transcript_revisions,
            r.segment_links,
            r.media_refs,
            r.cursors,
            r.remaining
        ),
        (3, 2, 1, 1, 1, 0)
    );
    assert!(r.sync_segments >= 1);
    assert!(r.verified && r.complete());
    assert_eq!(m.store().len(), 0);
    let s = m.status(ms(900));
    assert_eq!(
        (
            s.records,
            s.utterances,
            s.cursors,
            s.streams,
            s.gaps,
            s.record_bytes
        ),
        (0, 0, 0, 0, 0, 0)
    );
    assert!(
        m.query(&TimelineQuery::default(), ms(900))
            .unwrap()
            .records
            .is_empty()
    );
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("one two"));
}

#[test]
fn a_failed_delete_is_never_resurrected_and_makes_erasure_partial() {
    let mut p = all_classes();
    p.limits.max_records = 2;
    p.on_full = ExhaustionPolicy::DropOldest;
    let mut m = start_with(p, Faulty::default());
    let mut e = Env::new();
    m.store_mut().fail_remove = true;
    for i in 0..4 {
        feed(&mut m, &mut e, ms(100 * (i + 1)), lifecycle());
    }
    assert_eq!(
        m.store().len(),
        4,
        "the store still holds the released records"
    );
    assert_eq!(m.rebuild().unwrap().indexed, 2);
    assert_eq!(
        all(&mut m, ms(500))
            .iter()
            .map(|r| r.seq)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    let r = m.erase();
    assert!(!r.verified && !r.complete());
    assert_eq!(r.remaining, 4);
    m.store_mut().fail_remove = false;
    let r = m.erase();
    assert!(r.verified);
    assert_eq!(m.store().len(), 0);
}

#[test]
fn orphans_are_removed_once_the_store_recovers() {
    let mut p = all_classes();
    p.limits.max_records = 1;
    p.on_full = ExhaustionPolicy::DropOldest;
    let mut m = start_with(p, Faulty::default());
    let mut e = Env::new();
    m.store_mut().fail_remove = true;
    feed(&mut m, &mut e, ms(100), lifecycle());
    feed(&mut m, &mut e, ms(200), lifecycle());
    assert_eq!(m.store().len(), 2);
    m.store_mut().fail_remove = false;
    m.expire(ms(300));
    assert_eq!(m.store().len(), 1);
}

// ---------------------------------------------------------------- rebuild

/// A small deterministic generator (no new dependency).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn random_payload(g: &mut Lcg, revs: &mut BTreeMap<u64, u32>) -> EventPayload {
    let utt = g.below(6);
    let t0 = utt * 1000;
    match g.below(4) {
        0 | 1 => {
            let r = revs.entry(utt).or_insert(0);
            let rev = *r;
            *r += 1;
            let status = if g.below(3) == 0 {
                RevisionStatus::Final
            } else {
                RevisionStatus::Partial
            };
            transcript(
                utt,
                rev,
                status,
                &format!("utt {utt} rev {rev}"),
                t0,
                t0 + 200 + g.below(600),
            )
        }
        2 => segment(
            utt,
            utt,
            g.below(3) as u32,
            Some(g.below(3) as u32),
            SegmentStatus::Closed,
            t0,
            t0 + 500,
        ),
        _ => lifecycle(),
    }
}

#[test]
fn seeded_runs_keep_order_bounds_and_rebuild_equal_to_incremental() {
    for seed in 1..=25u64 {
        let mut g = Lcg(seed);
        let mut p = all_classes();
        p.limits.max_records = 20 + g.below(20) as u32;
        p.on_full = if seed % 2 == 0 {
            ExhaustionPolicy::DropOldest
        } else {
            ExhaustionPolicy::Stop
        };
        if seed % 3 == 0 {
            p.retention = RetentionPolicy::Bounded { max_ms: 4000 };
        }
        let mut m = start(p.clone());
        let mut e = Env::new();
        let mut revs = BTreeMap::new();
        let mut now = 0u64;
        for _ in 0..60 {
            now += 1 + g.below(200);
            let payload = random_payload(&mut g, &mut revs);
            feed(&mut m, &mut e, ms(now), payload);
        }
        let records = all(&mut m, ms(now));
        assert!(
            records.len() <= p.limits.max_records as usize,
            "seed {seed}"
        );
        assert!(
            records
                .windows(2)
                .all(|w| (w[0].event_time, w[0].seq) < (w[1].event_time, w[1].seq)),
            "seed {seed}"
        );
        assert!(
            records
                .iter()
                .all(|r| ce_memory::integrity::verify(r).is_ok())
        );
        let full = m.query(&TimelineQuery::default(), ms(now)).unwrap();
        if full.next.is_none() {
            assert_eq!(
                full.records, records,
                "seed {seed}: pages concatenate to the whole"
            );
        }
        let before = m.snapshot();
        let report = m.rebuild().unwrap();
        assert_eq!(report.quarantined, 0, "seed {seed}");
        assert_eq!(
            m.snapshot(),
            before,
            "seed {seed}: rebuild equals incremental"
        );
        assert_eq!(all(&mut m, ms(now)), records, "seed {seed}");

        // A latest-revision rewind over everything shows each live utterance once, at its newest revision.
        let c = m
            .open_cursor(
                &RewindRequest {
                    from: Some(ms(0)),
                    classes: BTreeSet::new(),
                    revisions: RevisionPolicy::Latest,
                },
                ms(now),
            )
            .unwrap();
        let w = m
            .step(
                c.id,
                &StepRequest {
                    duration_ms: 600_000,
                    max_records: Some(256),
                },
                ms(now),
            )
            .unwrap();
        let mut utts: Vec<u64> = w.transcripts.iter().map(|s| s.utterance).collect();
        let n = utts.len();
        utts.dedup();
        assert_eq!(utts.len(), n, "seed {seed}");
        for s in &w.transcripts {
            assert_eq!(s.revision, s.chain.last().unwrap().revision);
            assert!(s.chain.windows(2).all(|c| c[0].seq < c[1].seq));
        }
        let erased = m.erase();
        assert!(erased.verified, "seed {seed}");
    }
}

// ---------------------------------------------------------------- clocks

#[test]
fn the_sync_map_follows_transcript_timing_and_breaks_at_discontinuities() {
    let mut m = start(policy(&[MemoryClass::Transcript], RetentionPolicy::Session));
    let mut e = Env::new();
    feed(
        &mut m,
        &mut e,
        ms(600),
        transcript(0, 0, RevisionStatus::Final, "a", 0, 500),
    );
    feed(
        &mut m,
        &mut e,
        ms(1100),
        transcript(1, 0, RevisionStatus::Final, "b", 600, 1000),
    );
    assert_eq!(m.time_at(stream(), frames(250)), Some((ms(250), 0)));
    let discontinuity = EventPayload::Speech(SpeechEvent::Discontinuity {
        stream: stream(),
        context: ce_core::intel::model::DiscontinuityContext::Capture {
            kind: ce_core::audio::DiscontinuityKind::DeviceOverflow,
            lost_frames: Some(1600),
        },
        resume_frame: frames(1000) + 1600,
    });
    feed(&mut m, &mut e, ms(1200), discontinuity);
    // After the loss the stream is re-anchored 100 ms later.
    feed(
        &mut m,
        &mut e,
        ms(1700),
        transcript(2, 0, RevisionStatus::Final, "c", 1200, 1600),
    );
    let s = m.status(ms(1800));
    assert_eq!(s.sync.len(), 1);
    let map = &s.sync[0];
    assert_eq!(map.segments.len(), 2);
    assert_eq!(map.discontinuities.len(), 1);
    assert_eq!(map.discontinuities[0].kind, "device_overflow");
    assert_eq!(
        map.absolute,
        ce_core::orchestration::TimingUncertainty::Unknown
    );
    assert!(map.segments.iter().all(|seg| seg.max_residual_ns == 0));
    // Lifecycle class is off, but the clock still learned from the event.
    assert_eq!(s.counters.skipped_class, 1);
}

#[test]
fn unknown_rates_and_timing_are_reported_not_guessed() {
    let mut m = start(policy(&[MemoryClass::Transcript], RetentionPolicy::Session));
    let mut e = Env::new();
    let env = e.make(
        ms(600),
        session(),
        transcript(0, 0, RevisionStatus::Final, "a", 0, 500),
        DataClass::Content,
    );
    m.observe(&env, &no_rate, ms(600));
    let env = e.make(
        ms(700),
        session(),
        transcript(1, 0, RevisionStatus::Final, "b", 0, 0),
        DataClass::Content,
    );
    m.observe(&env, &rate, ms(700));
    let s = m.status(ms(800));
    assert_eq!(s.sync[0].uncalibrated, 2);
    assert!(m.time_at(stream(), 100).is_none());
    // A record with unknown timing is placed at its dispatch time.
    let r = all(&mut m, ms(800));
    assert_eq!(r[1].event_time, ms(700));
    assert_eq!(r[1].interval, None);
}

#[test]
fn modality_events_are_never_recorded() {
    use ce_core::modality::{ModalityEvent, ModalityKind, ModalityStopReason};
    for e in [
        ModalityEvent::Capturing {
            modalities: vec![ModalityKind::Audio],
        },
        ModalityEvent::Stopped {
            generation: 1,
            reason: ModalityStopReason::Requested,
        },
    ] {
        assert_eq!(
            ce_memory::classify::classify(&EventPayload::Modality(e)),
            None
        );
    }
}
