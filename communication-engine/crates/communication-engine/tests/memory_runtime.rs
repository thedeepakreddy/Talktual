//! Phase 11 end to end through the public facade: fake audio → scripted ASR
//! → conversation → session memory → timeline and REWIND. The consent and
//! retention gate, authorization on every retrieval, revocation, session
//! close, shutdown, cross-session isolation, expiry on the housekeeping
//! tick, erasure through `DataErasure`, record integrity and no content in
//! memory events. Deterministic; no network, no model, nothing on disk.

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use ce_testkit::fake_audio::FakeDriver;
use common::*;
use communication_engine::contracts::config::EngineConfig;
use communication_engine::contracts::conversation::{SegmentStatus, StreamBinding};
use communication_engine::contracts::event::EventEnvelope;
use communication_engine::contracts::memory::{
    ErasureReason, GapReason, MediaAvailability, MediaUnavailable, MemoryStopReason, codes,
};
use communication_engine::contracts::privacy::{DataErasure, ErasureScope, RetentionPolicy};
use communication_engine::contracts::speech::SegmentationMode;
use communication_engine::prelude::*;
use communication_engine::speech::fake::{ScriptedFactory as ScriptedAsr, UtteranceScript};

fn capture() -> StreamRequest {
    StreamRequest {
        format: FormatPreference {
            sample_rate: Some(16_000),
            channels: Some(1),
            sample_format: None,
            buffer_frames: None,
        },
        ..StreamRequest::capture()
    }
}

fn continuous() -> RecognitionConfig {
    let mut c = RecognitionConfig {
        segmentation: SegmentationMode::Continuous,
        partial_interval_ms: 50,
        ..RecognitionConfig::default()
    };
    c.budget.degrade = false;
    c.budget.queue_blocks = 4_000;
    c
}

async fn harness(config: EngineConfig) -> AudioHarness {
    audio_harness_custom(config, FakeDriver::Manual, move |b| {
        b.asr_adapter(ScriptedAsr::new(vec![
            UtteranceScript::progressive("the total is forty dollars", 80).endpoint_at(500),
            UtteranceScript::progressive("can you split it", 80).endpoint_at(400),
        ]))
    })
    .await
}

/// A session that may retain: capture and retention consent, session
/// retention.
async fn retaining_session(h: &AudioHarness, retention: RetentionPolicy) -> SessionInfo {
    let mut config = SessionConfig {
        retention,
        ..SessionConfig::default()
    };
    let at = h.now();
    config
        .consents
        .insert(ConsentPurpose::Capture, ConsentState::Granted { at });
    config
        .consents
        .insert(ConsentPurpose::Retention, ConsentState::Granted { at });
    h.engine.create_session(config).await.unwrap()
}

fn policy(retention: RetentionPolicy) -> MemoryPolicy {
    MemoryPolicy {
        purpose: "rewind the meeting".into(),
        classes: MemoryClass::ALL.into_iter().collect(),
        retention,
        on_full: ExhaustionPolicy::Stop,
        limits: MemoryLimits::default(),
    }
}

async fn open(h: &AudioHarness, session: SessionId) -> (CaptureReader, AudioStreamId) {
    let reader = h.engine.open_capture(session, capture()).await.unwrap();
    let id = reader.info().id;
    h.engine.start_audio(id).await.unwrap();
    (reader, id)
}

async fn feed(h: &AudioHarness, reader: &mut CaptureReader, blocks: usize) {
    for _ in 0..blocks {
        h.fake.tick(160);
        let _ = recv_block(reader).await;
    }
}

fn memory_envelopes(h: &AudioHarness, session: SessionId) -> Vec<EventEnvelope> {
    h.events
        .events()
        .iter()
        .filter(|e| matches!(e.payload, EventPayload::Memory(_)) && e.session_id == Some(session))
        .map(|e| (**e).clone())
        .collect()
}

fn memory_events(h: &AudioHarness, session: SessionId) -> Vec<MemoryEvent> {
    memory_envelopes(h, session)
        .into_iter()
        .filter_map(|e| match e.payload {
            EventPayload::Memory(m) => Some(m),
            _ => None,
        })
        .collect()
}

async fn wait_memory(
    h: &mut AudioHarness,
    session: SessionId,
    pred: impl Fn(&MemoryEvent) -> bool,
) -> MemoryEvent {
    if let Some(e) = memory_events(h, session).into_iter().find(|e| pred(e)) {
        return e;
    }
    let e = h
        .events
        .wait_for(WAIT, |e| {
            e.session_id == Some(session)
                && matches!(&e.payload, EventPayload::Memory(m) if pred(m))
        })
        .await;
    let Some(e) = e else {
        let kinds: Vec<&str> = memory_events(h, session).iter().map(|e| e.kind()).collect();
        panic!("expected memory event; got {kinds:?}");
    };
    match &e.payload {
        EventPayload::Memory(m) => m.clone(),
        _ => unreachable!(),
    }
}

async fn wait_closed_segment(h: &mut AudioHarness, stream: AudioStreamId, utterance: u64) {
    let found = h
        .events
        .wait_for(WAIT, |e| {
            matches!(&e.payload, EventPayload::Conversation(ConversationEvent::Segment(s))
                if s.stream == stream && s.utterance == utterance && s.status == SegmentStatus::Closed)
        })
        .await;
    assert!(found.is_some(), "closed segment {utterance}");
}

fn latest() -> RewindRequest {
    RewindRequest {
        from: None,
        classes: BTreeSet::new(),
        revisions: RevisionPolicy::Latest,
    }
}

fn code<T: std::fmt::Debug>(r: CeResult<T>) -> String {
    r.unwrap_err().code().to_owned()
}

type CeResult<T> = Result<T, CeError>;

#[tokio::test]
async fn a_live_conversation_is_recorded_and_rewound_end_to_end() {
    let mut h = harness(audio_config()).await;
    let session = retaining_session(&h, RetentionPolicy::Session).await;
    let s = session.id;
    let st = h
        .engine
        .start_memory(s, policy(RetentionPolicy::Session))
        .await
        .unwrap();
    assert_eq!(st.generation, 1);
    assert_eq!(
        st.state,
        communication_engine::contracts::memory::MemoryState::Recording
    );
    assert_eq!(st.consent.granted_at, Some(h.now()));
    assert!(st.retention.erase_on_session_close);

    let (mut reader, stream) = open(&h, s).await;
    h.engine
        .start_conversation(
            s,
            Some(ConversationConfig {
                bindings: vec![StreamBinding {
                    stream,
                    label: SpeakerLabel::parse("Alice").unwrap(),
                }],
                ..ConversationConfig::default()
            }),
        )
        .await
        .unwrap();
    h.engine
        .start_recognition(stream, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut reader, 130).await;
    wait_closed_segment(&mut h, stream, 1).await;

    // The timeline: ordered, sealed, provenance back to published events.
    let mut records = Vec::new();
    let mut q = TimelineQuery {
        limit: Some(16),
        ..TimelineQuery::default()
    };
    loop {
        let page = h.engine.query_timeline(s, q.clone()).await.unwrap();
        records.extend(page.records);
        match page.next {
            Some(n) => q.after = Some(n),
            None => break,
        }
    }
    assert!(records.len() > 10, "{}", records.len());
    assert!(
        records
            .windows(2)
            .all(|w| (w[0].event_time, w[0].seq) < (w[1].event_time, w[1].seq))
    );
    // Collect everything published so far.
    h.events
        .wait_for(Duration::from_millis(200), |_| false)
        .await;
    let published = h.events.events().to_vec();
    for r in &records {
        assert_eq!(communication_engine::memory::integrity::verify(r), Ok(()));
        assert_eq!(r.session_id, s);
        let source = published
            .iter()
            .find(|e| e.id == r.event_id)
            .expect("records name a published event");
        assert_eq!(source.sequence, r.event_sequence);
        assert_eq!(source.payload, r.payload);
        assert!(!matches!(source.payload, EventPayload::Memory(_)));
    }
    let kinds: BTreeSet<&str> = records.iter().map(|r| r.kind.as_str()).collect();
    for k in [
        "speech.transcript",
        "conversation.segment",
        "conversation.turn",
        "audio.stream_state_changed",
    ] {
        assert!(kinds.contains(k), "{k} in {kinds:?}");
    }

    // REWIND at the latest revisions: both utterances, final text, the
    // bound speaker, audio referenced but not retained.
    let cursor = h.engine.open_rewind(s, latest()).await.unwrap();
    let w = h
        .engine
        .step_rewind(
            s,
            cursor.id,
            StepRequest {
                duration_ms: 600_000,
                max_records: Some(256),
            },
        )
        .await
        .unwrap();
    // The scripted recognizer loops: a third utterance may have begun.
    let texts: Vec<&str> = w.transcripts.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(
        texts[..2],
        ["the total is forty dollars", "can you split it"],
        "{texts:?}"
    );
    let utterances = w.transcripts.len();
    let alice = h.engine.conversation_status(s).await.unwrap().speakers[0].id;
    for t in &w.transcripts[..2] {
        assert_eq!(t.status, RevisionStatus::Final);
        assert!(t.chain.len() > 1, "partials precede the final");
        assert!(!t.speakers.is_empty());
        assert!(t.speakers.iter().all(|sp| sp.speaker == Some(alice)));
    }
    assert_eq!(w.media.len(), utterances);
    for m in &w.media {
        assert_eq!(
            m.availability,
            MediaAvailability::Unavailable {
                reason: MediaUnavailable::NotRetained
            }
        );
        assert_eq!(m.format.map(|f| f.sample_rate), Some(16_000));
    }
    assert_eq!(w.sync.len(), 1);
    assert!(w.sync[0].segments >= 1);
    assert_eq!(w.policy.purpose, "rewind the meeting");

    // As recorded: the first window shows what was known then.
    let early = h
        .engine
        .open_rewind(
            s,
            RewindRequest {
                revisions: RevisionPolicy::AsRecorded,
                ..latest()
            },
        )
        .await
        .unwrap();
    let w = h
        .engine
        .step_rewind(
            s,
            early.id,
            StepRequest {
                duration_ms: 600_000,
                max_records: Some(3),
            },
        )
        .await
        .unwrap();
    assert!(w.truncated);
    assert_eq!(w.records.len(), 3);

    // Status and clock map.
    let st = h.engine.memory_status(s).await.unwrap();
    assert!(st.utterances as usize >= utterances);
    assert_eq!(st.cursors, 2);
    assert_eq!(st.sync.len(), 1);
    assert_eq!(st.sync[0].sample_rate, Some(16_000));
    assert!(!st.sync[0].segments.is_empty());
    assert_eq!(st.counters.write_failures, 0);

    // Memory events: operational, of the session, never content.
    let envs = memory_envelopes(&h, s);
    assert!(!envs.is_empty());
    for e in &envs {
        assert_eq!(e.privacy, DataClass::Operational);
        let j = serde_json::to_string(e).unwrap().to_lowercase();
        assert!(!j.contains("forty") && !j.contains("split"), "{j}");
    }

    // Erase: verified; the memory is gone.
    let report = h.engine.erase_memory(s).await.unwrap();
    assert!(report.verified && report.records as usize >= records.len());
    assert_eq!(report.remaining, 0);
    assert_eq!(code(h.engine.memory_status(s).await), codes::NOT_FOUND);
    wait_memory(&mut h, s, |e| {
        matches!(e, MemoryEvent::Erased { reason: ErasureReason::Requested, report, .. } if report.verified)
    })
    .await;
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn memory_fails_closed_without_consent_retention_or_an_open_session() {
    let h = harness(audio_config()).await;
    let ephemeral = h.session.id;
    let p = policy(RetentionPolicy::Session);
    assert_eq!(
        code(h.engine.start_memory(ephemeral, p.clone()).await),
        codes::NO_CONSENT
    );
    h.engine
        .update_consent(
            ephemeral,
            ConsentPurpose::Retention,
            ConsentState::Granted { at: h.now() },
        )
        .await
        .unwrap();
    assert_eq!(
        code(h.engine.start_memory(ephemeral, p.clone()).await),
        codes::EPHEMERAL_SESSION
    );
    let bounded = retaining_session(&h, RetentionPolicy::Bounded { max_ms: 1_000 }).await;
    assert_eq!(
        code(h.engine.start_memory(bounded.id, p.clone()).await),
        codes::RETENTION_EXCEEDS_SESSION
    );
    let mut empty = p.clone();
    empty.classes.clear();
    assert_eq!(
        code(h.engine.start_memory(bounded.id, empty).await),
        codes::INVALID_POLICY
    );
    let ok = h
        .engine
        .start_memory(bounded.id, policy(RetentionPolicy::Bounded { max_ms: 500 }))
        .await;
    assert!(ok.is_ok());
    assert_eq!(
        code(
            h.engine
                .start_memory(bounded.id, policy(RetentionPolicy::Bounded { max_ms: 500 }))
                .await
        ),
        codes::ALREADY_EXISTS
    );
    let retaining = retaining_session(&h, RetentionPolicy::Session).await;
    assert_eq!(
        code(h.engine.memory_status(retaining.id).await),
        codes::NOT_FOUND
    );
    assert_eq!(
        code(
            h.engine
                .query_timeline(retaining.id, TimelineQuery::default())
                .await
        ),
        codes::NOT_FOUND
    );
    let gone = SessionId::from_uuid(uuid::Uuid::from_bytes([9; 16]));
    assert_eq!(
        code(h.engine.memory_status(gone).await),
        codes::SESSION_NOT_OPEN
    );
    assert_eq!(
        code(h.engine.erase_memory(gone).await),
        codes::SESSION_NOT_OPEN
    );
    // Bad queries and steps are refused, not answered partially.
    let bad = TimelineQuery {
        limit: Some(0),
        ..TimelineQuery::default()
    };
    assert_eq!(
        code(h.engine.query_timeline(bounded.id, bad).await),
        codes::INVALID_QUERY
    );
    assert_eq!(
        code(
            h.engine
                .step_rewind(
                    bounded.id,
                    CursorId(7),
                    StepRequest {
                        duration_ms: 10,
                        max_records: None
                    }
                )
                .await
        ),
        codes::UNKNOWN_CURSOR
    );
}

#[tokio::test]
async fn withdrawing_retention_consent_erases_memory_at_once() {
    let mut h = harness(audio_config()).await;
    let s = retaining_session(&h, RetentionPolicy::Session).await.id;
    h.engine
        .start_memory(s, policy(RetentionPolicy::Session))
        .await
        .unwrap();
    let (_reader, _stream) = open(&h, s).await;
    let page = h
        .engine
        .query_timeline(s, TimelineQuery::default())
        .await
        .unwrap();
    assert!(!page.records.is_empty(), "lifecycle records");
    h.engine
        .update_consent(
            s,
            ConsentPurpose::Retention,
            ConsentState::Revoked { at: h.now() },
        )
        .await
        .unwrap();
    wait_memory(&mut h, s, |e| {
        matches!(
            e,
            MemoryEvent::Stopped {
                reason: MemoryStopReason::Revoked,
                ..
            }
        )
    })
    .await;
    let erased = wait_memory(&mut h, s, |e| matches!(e, MemoryEvent::Erased { .. })).await;
    let MemoryEvent::Erased { report, reason, .. } = erased else {
        unreachable!()
    };
    assert_eq!(reason, ErasureReason::Revoked);
    assert!(report.verified && report.records >= 1 && report.remaining == 0);
    assert_eq!(code(h.engine.memory_status(s).await), codes::REVOKED);
    assert_eq!(
        code(h.engine.query_timeline(s, TimelineQuery::default()).await),
        codes::REVOKED
    );
    assert_eq!(
        code(h.engine.open_rewind(s, latest()).await),
        codes::REVOKED
    );
    // Consent granted again: a new memory, a new generation, nothing old.
    h.engine
        .update_consent(
            s,
            ConsentPurpose::Retention,
            ConsentState::Granted { at: h.now() },
        )
        .await
        .unwrap();
    assert_eq!(code(h.engine.memory_status(s).await), codes::NOT_FOUND);
    let st = h
        .engine
        .start_memory(s, policy(RetentionPolicy::Session))
        .await
        .unwrap();
    assert_eq!(st.generation, 2);
    assert_eq!(st.records, 0);
}

#[tokio::test]
async fn sessions_are_isolated_and_closing_or_shutdown_erases() {
    let mut h = harness(audio_config()).await;
    let a = retaining_session(&h, RetentionPolicy::Session).await.id;
    let b = retaining_session(&h, RetentionPolicy::Session).await.id;
    for s in [a, b] {
        h.engine
            .start_memory(s, policy(RetentionPolicy::Session))
            .await
            .unwrap();
    }
    let (_reader, stream) = open(&h, a).await;
    let pa = h
        .engine
        .query_timeline(a, TimelineQuery::default())
        .await
        .unwrap();
    assert!(pa.records.iter().any(|r| r.stream == Some(stream)));
    let pb = h
        .engine
        .query_timeline(b, TimelineQuery::default())
        .await
        .unwrap();
    assert!(
        pb.records
            .iter()
            .all(|r| r.session_id == b && r.stream.is_none())
    );
    // A cursor of one session does not exist in another.
    let ca = h.engine.open_rewind(a, latest()).await.unwrap();
    assert_eq!(
        code(
            h.engine
                .step_rewind(
                    b,
                    ca.id,
                    StepRequest {
                        duration_ms: 1_000,
                        max_records: None
                    }
                )
                .await
        ),
        codes::UNKNOWN_CURSOR
    );
    h.engine.close_session(a).await.unwrap();
    let erased = wait_memory(&mut h, a, |e| matches!(e, MemoryEvent::Erased { .. })).await;
    assert!(matches!(
        erased,
        MemoryEvent::Erased {
            reason: ErasureReason::SessionClosed,
            report,
            ..
        } if report.verified && report.records >= 1
    ));
    assert_eq!(
        code(h.engine.memory_status(a).await),
        codes::SESSION_NOT_OPEN
    );
    assert!(h.engine.memory_status(b).await.is_ok());
    assert!(h.engine.shutdown().await.unwrap().clean);
    let mut events = h.events;
    let found = events
        .wait_for(WAIT, |e| {
            e.session_id == Some(b)
                && matches!(
                    &e.payload,
                    EventPayload::Memory(MemoryEvent::Erased {
                        reason: ErasureReason::Shutdown,
                        ..
                    })
                )
        })
        .await;
    assert!(found.is_some(), "shutdown erases");
}

#[tokio::test]
async fn bounded_memory_expires_on_the_housekeeping_tick() {
    let mut h = harness(audio_config()).await;
    let s = retaining_session(&h, RetentionPolicy::Bounded { max_ms: 60_000 })
        .await
        .id;
    h.engine
        .start_memory(s, policy(RetentionPolicy::Bounded { max_ms: 1_000 }))
        .await
        .unwrap();
    let (_reader, _stream) = open(&h, s).await;
    let before = h.engine.memory_status(s).await.unwrap();
    assert!(before.records >= 1);
    assert!(before.retention.next_expiry.is_some());
    h.clock.advance(Duration::from_millis(1_500));
    let expired = wait_memory(&mut h, s, |e| matches!(e, MemoryEvent::Expired { .. })).await;
    let MemoryEvent::Expired { records, .. } = expired else {
        unreachable!()
    };
    assert_eq!(u64::from(before.records), records);
    let page = h
        .engine
        .query_timeline(s, TimelineQuery::default())
        .await
        .unwrap();
    assert!(page.records.is_empty());
    assert_eq!(page.coverage.before, GapReason::Expired);
}

#[tokio::test]
async fn the_engine_erases_session_memory_through_data_erasure() {
    let h = harness(audio_config()).await;
    let s = retaining_session(&h, RetentionPolicy::Session).await.id;
    h.engine
        .start_memory(s, policy(RetentionPolicy::Session))
        .await
        .unwrap();
    let (_reader, _stream) = open(&h, s).await;
    let scope = ErasureScope::Session { session_id: s };
    let r = DataErasure::erase(&h.engine, &scope).await.unwrap();
    assert!(r.verified && r.items_erased >= 1);
    let r = DataErasure::erase(&h.engine, &scope).await.unwrap();
    assert!(r.verified);
    assert_eq!(r.items_erased, 0);
    let subject = ErasureScope::Subject {
        subject_ref: "subject-1".into(),
    };
    assert_eq!(
        DataErasure::erase(&h.engine, &subject)
            .await
            .unwrap_err()
            .code(),
        codes::SUBJECT_SCOPE_UNSUPPORTED
    );
}
