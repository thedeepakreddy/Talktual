//! Phase 11 synthetic measurement of memory's cost (not a claim about real
//! sessions or other machines).
//!
//! A deterministic synthetic session fills memory to its default record
//! limit (4 096). It has utterances of 2 s, each with 3 partial and 1 final
//! transcript revision, a speaker segment revision per transcript revision,
//! and a lifecycle event per utterance. Then it measures:
//!
//! * the cost of recording one event;
//! * memory's approximate size (records and payload bytes);
//! * timeline pages and full REWIND passes (final text and as it happened);
//! * rebuilding the indexes, and erasure;
//! * recording at the limit under `drop_oldest` (every write releases the
//!   oldest record).
//!
//! These numbers feed the Phase 12 resource estimates. They measure this
//! code on this machine.
//!
//! Run: `cargo run --release -p ce-memory --example memory_bench`.

#![allow(clippy::print_stdout)]

use std::time::{Duration, Instant};

use ce_core::conversation::{
    Attribution, ClockDomain, Confidence, ConversationEvent, EvidenceSource, SegmentId,
    SegmentStatus, SpeakerId, SpeakerSegment,
};
use ce_core::event::{EVENT_SCHEMA_VERSION, EventEnvelope, EventPayload, EventSource};
use ce_core::ids::{AudioStreamId, EventId, SessionId};
use ce_core::memory::{
    ExhaustionPolicy, MemoryClass, MemoryLimits, MemoryPolicy, RevisionPolicy, RewindRequest,
    StepRequest, TimelineQuery,
};
use ce_core::privacy::{ConsentState, DataClass, RetentionPolicy};
use ce_core::session::SessionState;
use ce_core::speech::{
    HintSource, RecognitionMode, RevisionStatus, SpeechEvent, SpeechMeta, TranscriptDelta,
    TranscriptRevision, TranscriptText,
};
use ce_core::time::{MonotonicTime, WallTime};
use ce_memory::{InMemoryJournal, Memory, StartContext};

const RATE: u32 = 16_000;
const UTTERANCE_MS: u64 = 2_000;
const WORDS: [&str; 12] = [
    "please", "check", "the", "train", "times", "for", "tomorrow", "morning", "and", "send",
    "them", "over",
];

fn session() -> SessionId {
    SessionId::from_uuid(uuid::Uuid::from_u128(1))
}

fn stream() -> AudioStreamId {
    AudioStreamId::from_uuid(uuid::Uuid::from_u128(2))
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

/// The synthetic event source: envelopes in bus order.
struct Source {
    next: u64,
}

impl Source {
    fn envelope(
        &mut self,
        at: MonotonicTime,
        payload: EventPayload,
        privacy: DataClass,
    ) -> EventEnvelope {
        let n = self.next;
        self.next += 1;
        EventEnvelope {
            schema_version: EVENT_SCHEMA_VERSION,
            id: EventId::from_uuid(uuid::Uuid::from_u128(u128::from(n) << 64)),
            sequence: n,
            emitted_at: WallTime::from_unix_nanos(1_000 + n),
            monotonic: at,
            source: EventSource::Runtime,
            session_id: Some(session()),
            correlation_id: None,
            causation_id: None,
            privacy,
            payload,
        }
    }

    /// The events of utterance `u`, each with its dispatch time.
    fn utterance(&mut self, u: u64) -> Vec<(MonotonicTime, EventEnvelope)> {
        let t0 = u * UTTERANCE_MS;
        let t1 = t0 + UTTERANCE_MS - 200;
        let mut out = vec![(
            ms(t0),
            self.envelope(
                ms(t0),
                EventPayload::SessionStateChanged {
                    from: SessionState::Created,
                    to: SessionState::Active,
                },
                DataClass::Operational,
            ),
        )];
        for rev in 0..4u32 {
            let final_ = rev == 3;
            let words = 3 * (rev as usize + 1);
            let text = (0..words)
                .map(|i| WORDS[(i + u as usize) % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ");
            let at = ms(t0 + 400 * u64::from(rev + 1));
            let transcript =
                EventPayload::Speech(SpeechEvent::Transcript(Box::new(TranscriptRevision {
                    meta: SpeechMeta {
                        stream: stream(),
                        utterance: u,
                        sequence_range: (0, 1),
                        frame_range: (frames(t0), frames(t1)),
                        time_range: (ms(t0), ms(t1)),
                        input_end_frame: frames(t1),
                        discontinuity: None,
                        mode: RecognitionMode::Full,
                        hints: HintSource::Activity,
                    },
                    revision: rev,
                    status: if final_ {
                        RevisionStatus::Final
                    } else {
                        RevisionStatus::Partial
                    },
                    text: TranscriptText {
                        committed: text,
                        provisional: String::new(),
                    },
                    delta: TranscriptDelta::default(),
                    commit_amended: false,
                    words: None,
                    score: None,
                    language: None,
                    final_reason: None,
                })));
            out.push((at, self.envelope(at, transcript, DataClass::Content)));
            let segment =
                EventPayload::Conversation(ConversationEvent::Segment(Box::new(SpeakerSegment {
                    id: SegmentId(u),
                    revision: rev,
                    supersedes: rev.checked_sub(1),
                    stream: stream(),
                    utterance: u,
                    part: 0,
                    frame_range: (frames(t0), frames(t1)),
                    time_range: (ms(t0), ms(t1)),
                    clock: ClockDomain::Monotonic,
                    boundary_uncertainty_ms: None,
                    attribution: Attribution::Speaker {
                        speaker: SpeakerId((u % 2) as u32 + 1),
                        confidence: Confidence::Declared,
                        source: EvidenceSource::StreamBinding,
                    },
                    status: if final_ {
                        SegmentStatus::Closed
                    } else {
                        SegmentStatus::Open
                    },
                    source_revision: rev,
                })));
            out.push((at, self.envelope(at, segment, DataClass::Personal)));
        }
        out
    }
}

fn start(on_full: ExhaustionPolicy) -> Memory {
    Memory::start(
        MemoryPolicy {
            purpose: "measurement".into(),
            classes: MemoryClass::ALL.iter().copied().collect(),
            retention: RetentionPolicy::Session,
            on_full,
            limits: MemoryLimits::default(),
        },
        StartContext {
            session: session(),
            generation: 1,
            retention: &RetentionPolicy::Session,
            consent: &ConsentState::Granted {
                at: WallTime::from_unix_nanos(42),
            },
            now: ms(0),
        },
        InMemoryJournal::default(),
    )
    .expect("policy is valid")
}

struct Stats(Vec<Duration>);

impl Stats {
    fn line(&mut self, name: &str) {
        self.0.sort();
        let n = self.0.len();
        let total: Duration = self.0.iter().sum();
        let at = |q: f64| self.0[((n as f64 - 1.0) * q).round() as usize];
        println!(
            "{name:<40} n={n:<6} mean {:>9.1} µs  p50 {:>9.1} µs  p99 {:>9.1} µs  max {:>9.1} µs",
            total.as_secs_f64() * 1e6 / n as f64,
            at(0.5).as_secs_f64() * 1e6,
            at(0.99).as_secs_f64() * 1e6,
            self.0[n - 1].as_secs_f64() * 1e6,
        );
    }
}

fn main() {
    let limits = MemoryLimits::default();
    println!("Phase 11 memory — synthetic measurement (this machine, this build)\n");

    // Record to the limit under `stop`.
    let mut m = start(ExhaustionPolicy::Stop);
    let mut src = Source { next: 1 };
    let mut record = Stats(Vec::new());
    let mut u = 0;
    let mut last = ms(0);
    while m.is_recording() {
        for (at, env) in src.utterance(u) {
            let t = Instant::now();
            m.observe(&env, &rate, at);
            record.0.push(t.elapsed());
            last = at;
        }
        u += 1;
    }
    let now = last;
    let status = m.status(now);
    record.line("record one event (to the limit)");
    println!(
        "records {} / {} · utterances {} · payload bytes {} ({} B per record) · covered {:.0} s",
        status.records,
        limits.max_records,
        status.utterances,
        status.record_bytes,
        status.record_bytes / u64::from(status.records.max(1)),
        status
            .coverage
            .map_or(0.0, |c| (c.to.as_nanos() - c.from.as_nanos()) as f64 / 1e9),
    );

    // Timeline pages.
    let mut pages = Stats(Vec::new());
    let mut q = TimelineQuery {
        limit: Some(limits.max_page_records),
        ..TimelineQuery::default()
    };
    let mut listed = 0;
    loop {
        let t = Instant::now();
        let page = m.query(&q, now).expect("query");
        pages.0.push(t.elapsed());
        listed += page.records.len();
        match page.next {
            Some(n) => q.after = Some(n),
            None => break,
        }
    }
    assert_eq!(listed, status.records as usize);
    pages.line(&format!("timeline page of {}", limits.max_page_records));

    // Full REWIND passes in 1 s windows.
    for (name, revisions) in [
        ("final text", RevisionPolicy::Latest),
        ("as it happened", RevisionPolicy::AsRecorded),
    ] {
        let cursor = m
            .open_cursor(
                &RewindRequest {
                    from: None,
                    classes: Default::default(),
                    revisions,
                },
                now,
            )
            .expect("open");
        let mut steps = Stats(Vec::new());
        let step = StepRequest {
            duration_ms: 1_000,
            max_records: None,
        };
        loop {
            let t = Instant::now();
            let w = m.step(cursor.id, &step, now).expect("step");
            steps.0.push(t.elapsed());
            if w.cursor.state != ce_core::memory::CursorState::Open {
                break;
            }
        }
        steps.line(&format!("rewind step of 1 s ({name})"));
        m.close_cursor(cursor.id).expect("close");
    }

    let t = Instant::now();
    let rebuilt = m.rebuild().expect("rebuild");
    println!(
        "{:<40} {:>9.1} ms ({} records)",
        "rebuild indexes from the journal",
        t.elapsed().as_secs_f64() * 1e3,
        rebuilt.indexed
    );
    let t = Instant::now();
    let erased = m.erase();
    println!(
        "{:<40} {:>9.1} ms ({} records, verified {}, remaining {})",
        "erase",
        t.elapsed().as_secs_f64() * 1e3,
        erased.records,
        erased.verified,
        erased.remaining
    );

    // Steady state at the limit under `drop_oldest`.
    let mut m = start(ExhaustionPolicy::DropOldest);
    let mut src = Source { next: 1 };
    let mut full = Stats(Vec::new());
    for u in 0..u * 2 {
        for (at, env) in src.utterance(u) {
            let was_full = m.status(at).records >= limits.max_records;
            let t = Instant::now();
            m.observe(&env, &rate, at);
            if was_full {
                full.0.push(t.elapsed());
            }
        }
    }
    full.line("record one event at the limit (drop_oldest)");
    let s = m.status(ms(u * 2 * UTTERANCE_MS));
    println!("records {} · released {}", s.records, s.counters.released);
}
