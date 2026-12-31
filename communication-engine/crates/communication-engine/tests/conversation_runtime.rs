//! Phase 10 end to end through the public facade: fake audio → scripted ASR
//! (Phase 4) → conversation assembly → `EventPayload::Conversation`. Stream
//! bindings, explicit unknowns, assertions with corrections, causation and
//! session linkage, privacy classes, no transcript text, lifecycle errors,
//! reset, session close and shutdown. Deterministic; no network, no model.

mod common;

use ce_testkit::fake_audio::FakeDriver;
use common::*;
use communication_engine::contracts::config::EngineConfig;
use communication_engine::contracts::conversation::{
    AssertionSource, ConversationEndReason, ConversationLimits, CorrectionKind, SegmentId,
    SegmentStatus, SpeakerChange, StreamBinding, UnknownReason, codes,
};
use communication_engine::contracts::event::EventEnvelope;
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

fn two_utterances() -> ScriptedAsr {
    ScriptedAsr::new(vec![
        UtteranceScript::progressive("the total is forty dollars", 80).endpoint_at(500),
        UtteranceScript::progressive("can you split it", 80).endpoint_at(400),
    ])
}

async fn harness(config: EngineConfig) -> AudioHarness {
    audio_harness_custom(config, FakeDriver::Manual, move |b| {
        b.asr_adapter(two_utterances())
    })
    .await
}

fn label(s: &str) -> SpeakerLabel {
    SpeakerLabel::parse(s).unwrap()
}

async fn open(h: &AudioHarness) -> (CaptureReader, AudioStreamId) {
    let reader = h
        .engine
        .open_capture(h.session.id, capture())
        .await
        .unwrap();
    let id = reader.info().id;
    h.engine.start_audio(id).await.unwrap();
    (reader, id)
}

async fn feed(h: &AudioHarness, readers: &mut [&mut CaptureReader], blocks: usize) {
    for _ in 0..blocks {
        h.fake.tick(160);
        for r in readers.iter_mut() {
            let _ = recv_block(r).await;
        }
    }
}

fn envelopes(h: &AudioHarness) -> Vec<EventEnvelope> {
    h.events
        .events()
        .iter()
        .filter(|e| matches!(e.payload, EventPayload::Conversation(_)))
        .map(|e| (**e).clone())
        .collect()
}

fn conversation(h: &AudioHarness) -> Vec<ConversationEvent> {
    envelopes(h)
        .into_iter()
        .filter_map(|e| match e.payload {
            EventPayload::Conversation(c) => Some(c),
            _ => None,
        })
        .collect()
}

async fn wait_conv(
    h: &mut AudioHarness,
    pred: impl Fn(&ConversationEvent) -> bool,
) -> ConversationEvent {
    if let Some(e) = conversation(h).into_iter().find(|e| pred(e)) {
        return e;
    }
    let e = h
        .events
        .wait_for(
            WAIT,
            |e| matches!(&e.payload, EventPayload::Conversation(c) if pred(c)),
        )
        .await;
    let Some(e) = e else {
        let kinds: Vec<&str> = conversation(h).iter().map(|e| e.kind()).collect();
        panic!("expected conversation event; got {kinds:?}");
    };
    match &e.payload {
        EventPayload::Conversation(c) => c.clone(),
        _ => unreachable!(),
    }
}

fn closed_segment(e: &ConversationEvent, stream: AudioStreamId, utterance: u64) -> bool {
    matches!(e, ConversationEvent::Segment(s) if s.stream == stream && s.utterance == utterance && s.status == SegmentStatus::Closed)
}

/// The latest revision of every segment.
fn latest_segments(events: &[ConversationEvent]) -> Vec<SpeakerSegment> {
    let mut by_id: std::collections::BTreeMap<SegmentId, SpeakerSegment> = Default::default();
    for e in events {
        if let ConversationEvent::Segment(s) = e {
            let keep = by_id.get(&s.id).is_none_or(|p| p.revision < s.revision);
            if keep {
                by_id.insert(s.id, (**s).clone());
            }
        }
    }
    by_id.into_values().collect()
}

#[tokio::test]
async fn bound_streams_are_assembled_into_attributed_turns_end_to_end() {
    let mut h = harness(audio_config()).await;
    h.grant_capture().await;
    let (mut ra, a) = open(&h).await;
    let (mut rb, b) = open(&h).await;
    let st = h
        .engine
        .start_conversation(
            h.session.id,
            Some(ConversationConfig {
                bindings: vec![
                    StreamBinding {
                        stream: a,
                        label: label("Alice"),
                    },
                    StreamBinding {
                        stream: b,
                        label: label("Bob"),
                    },
                ],
                ..ConversationConfig::default()
            }),
        )
        .await
        .unwrap();
    assert!(st.running);
    assert_eq!(st.generation, 0);
    assert_eq!(st.speakers.len(), 2);
    let alice = st.speakers[0].id;
    let bob = st.speakers[1].id;
    assert_ne!(alice, bob);
    h.engine
        .start_recognition(a, Some(continuous()))
        .await
        .unwrap();
    h.engine
        .start_recognition(b, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut [&mut ra, &mut rb], 130).await;
    wait_conv(&mut h, |e| closed_segment(e, a, 1)).await;
    wait_conv(&mut h, |e| closed_segment(e, b, 1)).await;

    // Linkage: every conversation event belongs to the session and has its
    // own class; each segment revision is caused by the transcript event of
    // the revision it names.
    let all = h.events.events();
    for env in envelopes(&h) {
        let EventPayload::Conversation(c) = &env.payload else {
            unreachable!()
        };
        assert_eq!(env.session_id, Some(h.session.id));
        assert_eq!(env.privacy, c.data_class());
        assert_eq!(env.correlation_id, Some(h.session.correlation_id));
        if let ConversationEvent::Segment(s) = c {
            let cause = env.causation_id.expect("segments name their transcript");
            let source = all.iter().find(|e| e.id == cause).expect("cause published");
            match &source.payload {
                EventPayload::Speech(SpeechEvent::Transcript(r)) => {
                    assert_eq!(r.meta.stream, s.stream);
                    assert_eq!(r.meta.utterance, s.utterance);
                    assert_eq!(r.revision, s.source_revision);
                    assert_eq!(r.meta.frame_range, s.frame_range);
                    assert_eq!(r.meta.time_range, s.time_range);
                }
                other => panic!("segment caused by {other:?}"),
            }
            assert!(source.sequence < env.sequence, "cause precedes effect");
        }
    }
    let events = conversation(&h);
    // Attribution: by binding only, declared.
    let segments = latest_segments(&events);
    assert!(segments.len() >= 4, "{}", segments.len());
    for s in &segments {
        let expected = if s.stream == a { alice } else { bob };
        assert_eq!(s.attribution.speaker(), Some(expected), "{s:?}");
    }
    // Both streams speak at once: overlaps between the two speakers exist.
    let overlap = events.iter().find_map(|e| match e {
        ConversationEvent::Overlap(o) => Some(o.clone()),
        _ => None,
    });
    let overlap = overlap.expect("simultaneous speech overlaps");
    let who: Vec<Option<SpeakerId>> = overlap.participants.iter().map(|p| p.speaker()).collect();
    assert!(
        who.contains(&Some(alice)) && who.contains(&Some(bob)),
        "{who:?}"
    );
    // Turns name only the two speakers.
    let turns: Vec<&Turn> = events
        .iter()
        .filter_map(|e| match e {
            ConversationEvent::Turn(t) => Some(t.as_ref()),
            _ => None,
        })
        .collect();
    assert!(!turns.is_empty());
    assert!(
        turns
            .iter()
            .all(|t| t.speaker == Some(alice) || t.speaker == Some(bob))
    );
    // No transcript text reaches a conversation event.
    for e in &events {
        let j = serde_json::to_string(e).unwrap().to_lowercase();
        assert!(!j.contains("forty") && !j.contains("split"), "{j}");
    }
    let st = h.engine.conversation_status(h.session.id).await.unwrap();
    assert!(st.counters.segments >= 4, "{:?}", st.counters);
    assert!(st.counters.turns >= 2, "{:?}", st.counters);
    assert_eq!(st.counters.unknown_segments, 0);
    // Stop: final status kept and reported.
    h.engine.stop_recognition(a).await.unwrap();
    h.engine.stop_recognition(b).await.unwrap();
    let st = h.engine.stop_conversation(h.session.id).await.unwrap();
    assert!(!st.running);
    assert_eq!(st.ended, Some(ConversationEndReason::Stopped));
    assert!(st.open_segments.is_empty() && st.open_turns.is_empty());
    wait_conv(&mut h, |e| {
        matches!(
            e,
            ConversationEvent::Stopped {
                reason: ConversationEndReason::Stopped,
                ..
            }
        )
    })
    .await;
    let again = h.engine.conversation_status(h.session.id).await.unwrap();
    assert_eq!(again.ended, Some(ConversationEndReason::Stopped));
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn without_evidence_segments_are_unknown_until_an_assertion_corrects_them() {
    let mut h = harness(audio_config()).await;
    h.grant_capture().await;
    let (mut r, s) = open(&h).await;
    h.engine
        .start_conversation(h.session.id, None)
        .await
        .unwrap();
    h.engine
        .start_recognition(s, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut [&mut r], 70).await;
    let first = wait_conv(&mut h, |e| closed_segment(e, s, 0)).await;
    let ConversationEvent::Segment(first) = first else {
        unreachable!()
    };
    assert!(
        matches!(
            first.attribution,
            Attribution::Unknown {
                reason: UnknownReason::NoEvidence
            }
        ),
        "{:?}",
        first.attribution
    );
    // The host asserts who speaks on the stream from the start: the closed
    // segment is re-attributed, superseding its revision, with a correction.
    let st = h
        .engine
        .assert_speaker(
            h.session.id,
            SpeakerAssertion {
                stream: Some(s),
                speaker: SpeakerSelector::Label(label("Host")),
                source: AssertionSource::Host,
                from: Some(first.time_range.0),
            },
        )
        .await
        .unwrap();
    assert_eq!(st.speakers.len(), 1);
    let host = st.speakers[0].id;
    let fixed = wait_conv(&mut h, |e| {
        matches!(e, ConversationEvent::Segment(x) if x.id == first.id && x.revision > first.revision)
    })
    .await;
    let ConversationEvent::Segment(fixed) = fixed else {
        unreachable!()
    };
    assert_eq!(fixed.supersedes, Some(first.revision));
    assert_eq!(fixed.attribution.speaker(), Some(host));
    wait_conv(
        &mut h,
        |e| matches!(e, ConversationEvent::Corrected(c) if c.kind == CorrectionKind::LateEvidence),
    )
    .await;
    // Later speech on the stream is attributed directly.
    feed(&h, &mut [&mut r], 70).await;
    let later = wait_conv(&mut h, |e| closed_segment(e, s, 1)).await;
    let ConversationEvent::Segment(later) = later else {
        unreachable!()
    };
    assert_eq!(later.attribution.speaker(), Some(host));
    // A correction can split the speaker; the speaker event says so.
    h.engine
        .correct_conversation(
            h.session.id,
            ConversationCorrection::Split {
                speaker: host,
                segments: vec![later.id],
                label: Some(label("Guest")),
            },
        )
        .await
        .unwrap();
    wait_conv(&mut h, |e| {
        matches!(e, ConversationEvent::Speaker { change: SpeakerChange::Split { from }, .. } if *from == host)
    })
    .await;
    let moved = wait_conv(&mut h, |e| {
        matches!(e, ConversationEvent::Segment(x) if x.id == later.id && x.revision > later.revision)
    })
    .await;
    let ConversationEvent::Segment(moved) = moved else {
        unreachable!()
    };
    assert!(moved.attribution.speaker().is_some_and(|x| x != host));
    let segments = latest_segments(&conversation(&h));
    let later_now = segments.iter().find(|x| x.id == later.id).unwrap();
    assert_eq!(later_now.revision, moved.revision);
    // Shutdown ends the running conversation with an explicit reason.
    let AudioHarness {
        engine, mut events, ..
    } = h;
    assert!(engine.shutdown().await.unwrap().clean);
    assert!(events.drain_until_closed(WAIT).await);
    let stopped = events.events().iter().any(|e| {
        matches!(
            &e.payload,
            EventPayload::Conversation(ConversationEvent::Stopped {
                reason: ConversationEndReason::Shutdown,
                ..
            })
        )
    });
    assert!(stopped);
}

#[tokio::test]
async fn conversation_commands_report_lifecycle_and_validation_errors() {
    let mut h = harness(audio_config()).await;
    let sid = h.session.id;
    let e = h.engine.conversation_status(sid).await.unwrap_err();
    assert_eq!(e.code(), codes::NOT_FOUND);
    let e = h
        .engine
        .start_conversation(
            sid,
            Some(ConversationConfig {
                limits: ConversationLimits {
                    max_speakers: 0,
                    ..ConversationLimits::default()
                },
                ..ConversationConfig::default()
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(e.category(), ErrorCategory::InvalidConfig);
    h.engine.start_conversation(sid, None).await.unwrap();
    let e = h.engine.start_conversation(sid, None).await.unwrap_err();
    assert_eq!(e.code(), codes::ALREADY_RUNNING);
    let e = h
        .engine
        .correct_conversation(
            sid,
            ConversationCorrection::Reassign {
                segment: SegmentId(99),
                speaker: SpeakerSelector::Unknown,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code(), codes::UNKNOWN_SEGMENT);
    // Reset: a new generation, announced.
    let st = h.engine.reset_conversation(sid).await.unwrap();
    assert_eq!(st.generation, 1);
    wait_conv(&mut h, |e| {
        matches!(e, ConversationEvent::Reset { generation: 1, .. })
    })
    .await;
    // Session close ends it; the final status stays queryable.
    h.engine.close_session(sid).await.unwrap();
    wait_conv(&mut h, |e| {
        matches!(
            e,
            ConversationEvent::Stopped {
                reason: ConversationEndReason::SessionClosed,
                ..
            }
        )
    })
    .await;
    let st = h.engine.conversation_status(sid).await.unwrap();
    assert_eq!(st.ended, Some(ConversationEndReason::SessionClosed));
    let e = h.engine.start_conversation(sid, None).await.unwrap_err();
    assert_eq!(e.code(), codes::SESSION_NOT_OPEN);
    let e = h
        .engine
        .assert_speaker(
            sid,
            SpeakerAssertion {
                stream: None,
                speaker: SpeakerSelector::Unknown,
                source: AssertionSource::User,
                from: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code(), codes::SESSION_NOT_OPEN);
    // Operational events carry no personal data.
    for e in conversation(&h) {
        if matches!(
            e,
            ConversationEvent::Started { .. }
                | ConversationEvent::Reset { .. }
                | ConversationEvent::Stopped { .. }
        ) {
            assert_eq!(e.data_class(), DataClass::Operational);
        }
    }
    assert!(h.engine.shutdown().await.unwrap().clean);
}
