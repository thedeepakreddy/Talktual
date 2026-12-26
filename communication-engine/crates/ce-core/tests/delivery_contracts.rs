//! Phase 9 contract tests for `ce_core::delivery`: request validation,
//! the state machine, chunk checks, configuration bounds, serde shapes and
//! privacy (the text never reaches `Debug`, events or errors). Pure
//! contracts: no synthesizer, no runtime.

use ce_core::command::Command;
use ce_core::delivery::*;
use ce_core::ids::*;
use ce_core::privacy::DataClass;
use ce_core::voice::*;
use uuid::Uuid;

const SECRET: &str = "my bank pin is 4321";

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn preset() -> CreationResult {
    CreationResult {
        mode: CreationMode::Preset,
        config: VoiceCreationConfig {
            preset: Some("neutral".into()),
            ..VoiceCreationConfig::default()
        },
        artifact: None,
        quality: None,
        provenance: VoiceProvenance {
            adapter: "ce.voice.scripted".into(),
            version: "1.0.0".into(),
            implementation: ImplementationKind::Scripted,
            locality: VoiceLocality::InProcess,
            config_fingerprint: "0123456789abcdef".into(),
        },
        profile: None,
    }
}

fn ctx() -> RequestContext {
    RequestContext {
        subject: SubjectRef::parse("subject-1").unwrap(),
        session: SessionId::from_uuid(uid(2)),
        grant: VoiceGrantId::from_uuid(uid(3)),
        purpose: PurposeRef::parse("speech.delivery").unwrap(),
        correlation: CorrelationId::from_uuid(uid(4)),
    }
}

fn request() -> SpeechDeliveryRequest {
    SpeechDeliveryRequest {
        text: SECRET.into(),
        language: None,
        voice: preset(),
        authorization: None,
        utterance: Some(UtteranceRef {
            key: "turn-1".into(),
            revision: 0,
        }),
        replaces: None,
        mode: DeliveryMode::Enqueue,
        deadline_ms: None,
    }
}

fn code(r: Result<(), ce_core::CeError>) -> String {
    r.unwrap_err().code().to_owned()
}

#[test]
fn request_validation_bounds() {
    request().validate().unwrap();
    for text in ["", "   ", "a\u{7}b"] {
        let r = SpeechDeliveryRequest {
            text: text.into(),
            ..request()
        };
        assert_eq!(code(r.validate()), codes::INVALID_REQUEST, "{text:?}");
    }
    let long = SpeechDeliveryRequest {
        text: "a".repeat(MAX_TEXT_CHARS + 1),
        ..request()
    };
    assert_eq!(code(long.validate()), codes::INVALID_REQUEST);
    let ok_long = SpeechDeliveryRequest {
        text: "é".repeat(MAX_TEXT_CHARS),
        ..request()
    };
    ok_long.validate().unwrap();
    SpeechDeliveryRequest {
        text: "line one\n\tline two".into(),
        ..request()
    }
    .validate()
    .unwrap();
    for key in ["", "has space", &"k".repeat(65), "naïve"] {
        let r = SpeechDeliveryRequest {
            utterance: Some(UtteranceRef {
                key: key.to_owned(),
                revision: 1,
            }),
            ..request()
        };
        assert!(r.validate().is_err(), "{key:?}");
    }
    for (d, ok) in [(99, false), (100, true), (600_000, true), (600_001, false)] {
        let r = SpeechDeliveryRequest {
            deadline_ms: Some(d),
            ..request()
        };
        assert_eq!(r.validate().is_ok(), ok, "{d}");
    }
}

#[test]
fn authorization_is_required_exactly_when_a_profile_is_referenced() {
    let with_ctx = SpeechDeliveryRequest {
        authorization: Some(ctx()),
        ..request()
    };
    assert_eq!(code(with_ctx.validate()), codes::INVALID_REQUEST);

    let mut profile_voice = preset();
    profile_voice.mode = CreationMode::ProfileBased;
    profile_voice.config.preset = None;
    profile_voice.profile = Some(VoiceProfileId::from_uuid(uid(9)));
    let without = SpeechDeliveryRequest {
        voice: profile_voice.clone(),
        ..request()
    };
    assert!(without.references_profile());
    assert_eq!(code(without.validate()), codes::INVALID_REQUEST);
    SpeechDeliveryRequest {
        voice: profile_voice,
        authorization: Some(ctx()),
        ..request()
    }
    .validate()
    .unwrap();

    // An invalid voice is reported as an invalid request, cause attached.
    let mut bad = preset();
    bad.artifact = Some(ArtifactRef {
        id: VoiceArtifactId::from_uuid(uid(5)),
        adapter: "ce.voice.scripted".into(),
        transient: false,
    });
    let e = SpeechDeliveryRequest {
        voice: bad,
        ..request()
    }
    .validate()
    .unwrap_err();
    assert_eq!(e.code(), codes::INVALID_REQUEST);
}

#[test]
fn the_text_never_reaches_debug_or_errors() {
    let r = request();
    let dbg = format!("{r:?}");
    assert!(!dbg.contains(SECRET) && !dbg.contains("4321"), "{dbg}");
    assert!(dbg.contains("text_chars"));
    let cmd = Command::DeliverSpeech {
        stream_id: AudioStreamId::from_uuid(uid(1)),
        request: Box::new(r),
    };
    assert!(!format!("{cmd:?}").contains("4321"));
    let bad = SpeechDeliveryRequest {
        text: format!("{SECRET}\u{1}"),
        ..request()
    };
    let e = bad.validate().unwrap_err();
    let report = e.report(&ce_core::privacy::RedactionPolicy::default());
    let rendered = format!("{e:?} {e} {}", serde_json::to_string(&report).unwrap());
    assert!(!rendered.contains("4321"), "{rendered}");
    let chunk = AudioChunk {
        sequence: 0,
        sample_rate: 16_000,
        channels: 1,
        samples: vec![0.25; 160],
    };
    assert!(!format!("{chunk:?}").contains("0.25"));
}

#[test]
fn state_machine_is_closed_and_terminals_absorb() {
    use DeliveryState as S;
    let all = [
        S::Pending,
        S::Playing,
        S::Paused,
        S::Completed,
        S::Interrupted,
        S::Skipped,
        S::Cancelled,
        S::Superseded,
        S::Revoked,
        S::Expired,
        S::Failed,
    ];
    for from in all {
        for to in all {
            if from.is_terminal() {
                assert!(!from.can_transition(to), "{from:?} → {to:?}");
            }
            if from == to {
                assert!(!from.can_transition(to), "self loop {from:?}");
            }
        }
        assert!(!from.can_transition(S::Pending), "nothing re-queues");
    }
    // Completed only from playing; expiry only before playback; a paused
    // delivery cannot complete without resuming.
    assert!(S::Playing.can_transition(S::Completed));
    assert!(!S::Pending.can_transition(S::Completed));
    assert!(!S::Paused.can_transition(S::Completed));
    assert!(S::Pending.can_transition(S::Expired));
    assert!(!S::Playing.can_transition(S::Expired));
    assert!(!S::Pending.can_transition(S::Skipped));
    let e = S::Completed.illegal(S::Playing);
    assert_eq!(e.code(), codes::ILLEGAL_TRANSITION);
    let names: std::collections::BTreeSet<_> = all.iter().map(|s| s.as_str()).collect();
    assert_eq!(names.len(), all.len());
    for s in all {
        assert_eq!(
            serde_json::to_value(s).unwrap(),
            serde_json::Value::String(s.as_str().into())
        );
    }
}

#[test]
fn chunk_checks() {
    let ok = AudioChunk {
        sequence: 0,
        sample_rate: 16_000,
        channels: 2,
        samples: vec![0.0; 320],
    };
    assert_eq!(ok.check(), None);
    assert_eq!(ok.frames(), 160);
    let cases = [
        (
            AudioChunk {
                channels: 0,
                ..ok.clone()
            },
            ChunkRejectReason::Malformed,
        ),
        (
            AudioChunk {
                sample_rate: 7_999,
                ..ok.clone()
            },
            ChunkRejectReason::Malformed,
        ),
        (
            AudioChunk {
                samples: vec![],
                ..ok.clone()
            },
            ChunkRejectReason::Malformed,
        ),
        (
            AudioChunk {
                samples: vec![0.0; 321],
                ..ok.clone()
            },
            ChunkRejectReason::Malformed,
        ),
        (
            AudioChunk {
                samples: vec![f32::NAN; 2],
                ..ok.clone()
            },
            ChunkRejectReason::Malformed,
        ),
        (
            AudioChunk {
                samples: vec![1.5; 2],
                ..ok.clone()
            },
            ChunkRejectReason::Malformed,
        ),
        (
            AudioChunk {
                samples: vec![0.0; 2 * 16_001],
                ..ok.clone()
            },
            ChunkRejectReason::Oversize,
        ),
    ];
    for (chunk, reason) in cases {
        assert_eq!(chunk.check(), Some(reason), "{chunk:?}");
    }
}

#[test]
fn output_config_bounds() {
    SpeechOutputConfig::default().validate().unwrap();
    let base = SpeechOutputConfig::default;
    let bad = [
        SpeechOutputConfig {
            lead_ms: 19,
            ..base()
        },
        SpeechOutputConfig {
            lead_ms: 1_001,
            ..base()
        },
        SpeechOutputConfig {
            max_queued: 0,
            ..base()
        },
        SpeechOutputConfig {
            max_queued: 65,
            ..base()
        },
        SpeechOutputConfig {
            max_buffered_ms: 99,
            ..base()
        },
        SpeechOutputConfig {
            reorder_window: 33,
            ..base()
        },
        SpeechOutputConfig {
            chunk_timeout_ms: 49,
            ..base()
        },
        SpeechOutputConfig {
            max_synthesis_attempts: 0,
            ..base()
        },
        SpeechOutputConfig {
            max_synthesis_attempts: 4,
            ..base()
        },
        SpeechOutputConfig {
            progress_interval_ms: 49,
            ..base()
        },
        SpeechOutputConfig {
            synthesizer: Some("Not An Id".into()),
            ..base()
        },
    ];
    for c in bad {
        assert!(c.validate().is_err(), "{c:?}");
    }
    SpeechOutputConfig {
        progress_interval_ms: 0,
        reorder_window: 0,
        ..base()
    }
    .validate()
    .unwrap();
    // Safe defaults: remote synthesis is off; replay is not claimed.
    assert!(!base().allow_remote);
}

#[test]
fn controls_and_events_serialize_with_stable_tags_and_are_operational() {
    let d = DeliveryId::from_uuid(uid(7));
    assert_eq!(
        serde_json::to_value(DeliveryControl::Cancel { delivery: d }).unwrap()["control"],
        "cancel"
    );
    assert_eq!(DeliveryControl::Replay { delivery: d }.name(), "replay");
    let ev = DeliveryEvent::Ended {
        stream: AudioStreamId::from_uuid(uid(1)),
        delivery: d,
        outcome: DeliveryState::Interrupted,
        played_ms: 420,
        residual_ms: 80,
        error: None,
    };
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!(v["delivery_event"], "ended");
    assert_eq!(v["outcome"], "interrupted");
    assert_eq!(ev.name(), "ended");
    assert_eq!(ev.data_class(), DataClass::Operational);
    let back: DeliveryEvent = serde_json::from_value(v).unwrap();
    assert_eq!(back, ev);

    let req = request();
    let json = serde_json::to_string(&req).unwrap();
    let round: SpeechDeliveryRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(round, req);
    // `mode` defaults when absent.
    let mut v = serde_json::to_value(&req).unwrap();
    v.as_object_mut().unwrap().remove("mode");
    let r: SpeechDeliveryRequest = serde_json::from_value(v).unwrap();
    assert_eq!(r.mode, DeliveryMode::Enqueue);
}

#[test]
fn delivery_codes_are_namespaced_and_unique() {
    let all = [
        codes::INVALID_REQUEST,
        codes::POLICY_DENIED,
        codes::PROFILE_UNAVAILABLE,
        codes::UNSUPPORTED_CAPABILITY,
        codes::FORMAT_UNSUPPORTED,
        codes::CONTROL_UNSUPPORTED,
        codes::PROVIDER_FAILED,
        codes::PROVIDER_TIMEOUT,
        codes::PROVIDER_HUNG,
        codes::MALFORMED_CHUNK,
        codes::DEADLINE_EXCEEDED,
        codes::QUEUE_FULL,
        codes::DEVICE_UNAVAILABLE,
        codes::PLAYBACK_FAILED,
        codes::CANCELLED,
        codes::STALE,
        codes::NOT_FOUND,
        codes::ILLEGAL_TRANSITION,
        codes::OUTPUT_ENDED,
        codes::INTERNAL,
    ];
    let set: std::collections::BTreeSet<_> = all.iter().collect();
    assert_eq!(set.len(), all.len());
    assert!(all.iter().all(|c| c.starts_with("delivery.")));
}
