//! Phase 13 end to end through the public facade: modalities over the fake
//! audio backend and scripted ASR. Opt-in policy, audio permission derived
//! from `Capture` consent and the platform, the capture indicator, device
//! hot-plug, captions from live recognition, visual permissions and OCR
//! linkage, session isolation, close and shutdown. Deterministic; no
//! network, no model, nothing on disk.

mod common;

use ce_testkit::fake_audio::{FakeDriver, device};
use common::*;
use communication_engine::contracts::audio::PlatformPermission;
use communication_engine::contracts::config::EngineConfig;
use communication_engine::contracts::intel::ScoreSemantics;
use communication_engine::contracts::modality::{
    CaptionPreferences, CaptionStatus, ConfidenceScale, DeviceLifecycle, FrameInput,
    FrameIntegrity, FrameKey, InputPayload, ModalityEvent, ModalityHealth, ModalityInput,
    ModalityKind, ModalityLimits, ModalityOutcome, ModalityPolicy, ModalityStatus,
    ModalityStopReason, ObservationPayload, PermissionReport, PermissionScope, PermissionSource,
    PermissionStatus, PixelFormat, PixelRect, RawOcr, RawRegion, ScopedDeviceId, SourceClock,
    SourceSpec, SourceTime, VisualCapabilities, codes,
};
use communication_engine::contracts::speech::SegmentationMode;
use communication_engine::contracts::time::MonotonicTime;
use communication_engine::prelude::*;
use communication_engine::speech::fake::{ScriptedFactory as ScriptedAsr, UtteranceScript};

type CeResult<T> = Result<T, CeError>;

fn code<T: std::fmt::Debug>(r: CeResult<T>) -> String {
    r.unwrap_err().code().to_owned()
}

fn policy(enabled: &[ModalityKind]) -> ModalityPolicy {
    ModalityPolicy {
        enabled: enabled.to_vec(),
        captions: enabled
            .contains(&ModalityKind::Captions)
            .then_some(CaptionPreferences {
                partials: false,
                speakers: false,
            }),
        limits: ModalityLimits::default(),
    }
}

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

async fn speech_harness(config: EngineConfig) -> AudioHarness {
    audio_harness_custom(config, FakeDriver::Manual, move |b| {
        b.asr_adapter(ScriptedAsr::new(vec![
            UtteranceScript::progressive("the total is forty dollars", 80).endpoint_at(500),
        ]))
    })
    .await
}

fn modality_events(h: &AudioHarness, session: SessionId) -> Vec<(DataClass, ModalityEvent)> {
    h.events
        .events()
        .iter()
        .filter(|e| e.session_id == Some(session))
        .filter_map(|e| match &e.payload {
            EventPayload::Modality(m) => Some((e.privacy, m.clone())),
            _ => None,
        })
        .collect()
}

async fn wait_modality(
    h: &mut AudioHarness,
    session: SessionId,
    pred: impl Fn(&ModalityEvent) -> bool,
) -> (DataClass, ModalityEvent) {
    if let Some(e) = modality_events(h, session)
        .into_iter()
        .find(|(_, e)| pred(e))
    {
        return e;
    }
    let found = h
        .events
        .wait_for(WAIT, |e| {
            e.session_id == Some(session)
                && matches!(&e.payload, EventPayload::Modality(m) if pred(m))
        })
        .await;
    let Some(e) = found else {
        let kinds: Vec<String> = modality_events(h, session)
            .iter()
            .map(|(_, e)| format!("{e:?}"))
            .collect();
        panic!("expected a modality event; got {kinds:#?}");
    };
    match &e.payload {
        EventPayload::Modality(m) => (e.privacy, m.clone()),
        _ => unreachable!(),
    }
}

fn health(s: &ModalityStatus, kind: ModalityKind) -> ModalityHealth {
    s.modalities
        .iter()
        .find(|v| v.kind == kind)
        .map(|v| v.health.clone())
        .expect("modality in status")
}

fn camera() -> SourceSpec {
    SourceSpec {
        modality: ModalityKind::VisualFrame,
        clock: Some(SourceClock::Monotonic),
        capabilities: Some(VisualCapabilities {
            formats: vec![PixelFormat::Rgba8],
            max_width: 1280,
            max_height: 720,
        }),
    }
}

fn frame(source: communication_engine::contracts::modality::SourceId, seq: u64) -> ModalityInput {
    let at = |ms: u64| SourceTime {
        ticks: None,
        at: Some(MonotonicTime::from_nanos(ms * 1_000_000)),
    };
    ModalityInput {
        source,
        sequence: seq,
        item: seq,
        revision: 0,
        discontinuity: None,
        payload: InputPayload::Frame(FrameInput {
            interval: (at(seq * 40), at(seq * 40 + 40)),
            width: 1280,
            height: 720,
            format: PixelFormat::Rgba8,
            integrity: FrameIntegrity::NotProvided,
        }),
    }
}

fn visual_report(status: PermissionStatus, side: PermissionSource) -> PermissionReport {
    PermissionReport {
        modality: ModalityKind::VisualFrame,
        status,
        source: side,
        scope: PermissionScope::Session,
    }
}

#[tokio::test]
async fn modalities_are_opt_in_typed_and_one_generation_at_a_time() {
    let h = audio_harness().await;
    let s = h.session.id;
    assert_eq!(code(h.engine.modality_status(s).await), codes::NOT_FOUND);
    assert_eq!(
        code(h.engine.start_modalities(s, policy(&[])).await),
        codes::INVALID_POLICY
    );
    assert_eq!(
        code(
            h.engine
                .start_modalities(s, policy(&[ModalityKind::Ocr]))
                .await
        ),
        codes::INVALID_POLICY
    );
    let unknown = SessionId::from_uuid(uuid::Uuid::from_bytes([42; 16]));
    assert_eq!(
        code(
            h.engine
                .start_modalities(unknown, policy(&[ModalityKind::Audio]))
                .await
        ),
        codes::SESSION_NOT_OPEN
    );
    let st = h
        .engine
        .start_modalities(s, policy(&[ModalityKind::Audio]))
        .await
        .unwrap();
    assert_eq!(st.generation, 1);
    assert_eq!(
        code(
            h.engine
                .start_modalities(s, policy(&[ModalityKind::Audio]))
                .await
        ),
        codes::ALREADY_STARTED
    );
    // What the policy leaves out is refused.
    assert_eq!(
        code(h.engine.register_modality_source(s, camera()).await),
        codes::NOT_ENABLED
    );
    let stopped = h.engine.stop_modalities(s).await.unwrap();
    assert_eq!(stopped.generation, 1);
    assert_eq!(code(h.engine.stop_modalities(s).await), codes::NOT_FOUND);
    // A restart is the next generation.
    let st = h
        .engine
        .start_modalities(s, policy(&[ModalityKind::Audio]))
        .await
        .unwrap();
    assert_eq!(st.generation, 2);
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn audio_needs_a_backend_captions_do_not() {
    let h = harness();
    h.engine.start().await.unwrap();
    let s = h
        .engine
        .create_session(SessionConfig::default())
        .await
        .unwrap()
        .id;
    assert_eq!(
        code(
            h.engine
                .start_modalities(s, policy(&[ModalityKind::Audio]))
                .await
        ),
        codes::UNSUPPORTED
    );
    let st = h
        .engine
        .start_modalities(s, policy(&[ModalityKind::Captions]))
        .await
        .unwrap();
    assert_eq!(health(&st, ModalityKind::Captions), ModalityHealth::Idle);
    assert!(st.devices.is_empty());
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn audio_permission_and_the_capture_indicator_follow_consent_platform_and_streams() {
    let mut h = audio_harness().await;
    let s = h.session.id;
    let st = h
        .engine
        .start_modalities(s, policy(&[ModalityKind::Audio]))
        .await
        .unwrap();
    // No consent yet: blocked, nothing captured.
    let ModalityHealth::Blocked { permission } = health(&st, ModalityKind::Audio) else {
        panic!("expected blocked audio, got {st:?}");
    };
    assert_eq!(permission.user, PermissionStatus::Unknown);
    assert_eq!(permission.platform, PermissionStatus::Granted);
    assert!(st.capturing.is_empty());
    // The audio permission is derived, never set.
    let r = PermissionReport {
        modality: ModalityKind::Audio,
        ..visual_report(PermissionStatus::Granted, PermissionSource::User)
    };
    assert_eq!(
        code(h.engine.report_modality_permission(s, r).await),
        codes::DERIVED_PERMISSION
    );

    h.grant_capture().await;
    let (class, e) = wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::PermissionChanged { state }
            if state.source == PermissionSource::User && state.status == PermissionStatus::Granted)
    })
    .await;
    assert_eq!(class, DataClass::Operational);
    assert!(matches!(e, ModalityEvent::PermissionChanged { .. }));
    assert_eq!(
        health(
            &h.engine.modality_status(s).await.unwrap(),
            ModalityKind::Audio
        ),
        ModalityHealth::Idle
    );

    // Capturing: active, and the indicator says so.
    let reader = h.engine.open_capture(s, capture()).await.unwrap();
    let stream = reader.info().id;
    h.engine.start_audio(stream).await.unwrap();
    wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::Capturing { modalities } if modalities == &[ModalityKind::Audio])
    })
    .await;
    let st = h.engine.modality_status(s).await.unwrap();
    assert_eq!(health(&st, ModalityKind::Audio), ModalityHealth::Active);
    assert_eq!(st.capturing, vec![ModalityKind::Audio]);

    // The platform revokes the microphone: the gate stops capture, the
    // modality is blocked and the indicator goes off.
    h.fake.set_permission(PlatformPermission::Denied);
    wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::PermissionChanged { state }
            if state.source == PermissionSource::Platform && state.status == PermissionStatus::Denied)
    })
    .await;
    wait_modality(
        &mut h,
        s,
        |e| matches!(e, ModalityEvent::Capturing { modalities } if modalities.is_empty()),
    )
    .await;
    let st = h.engine.modality_status(s).await.unwrap();
    assert!(matches!(
        health(&st, ModalityKind::Audio),
        ModalityHealth::Blocked { .. }
    ));
    drop(reader);
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn the_device_view_follows_hotplug_without_names() {
    let mut h = audio_harness().await;
    let s = h.session.id;
    let st = h
        .engine
        .start_modalities(s, policy(&[ModalityKind::Audio]))
        .await
        .unwrap();
    // The fake's microphone; its speaker is not a capture device.
    assert_eq!(st.devices.len(), 1);
    let mic = st.devices[0].id;
    assert_eq!(mic, ScopedDeviceId(1));
    let json = serde_json::to_string(&st).unwrap();
    assert!(!json.contains("\"mic\""), "platform names never leave");
    // Negotiation uses the Phase 2 rules for the device.
    let f = h
        .engine
        .negotiate_device_format(
            s,
            mic,
            FormatPreference {
                sample_rate: Some(16_000),
                channels: Some(1),
                sample_format: None,
                buffer_frames: None,
            },
            ChannelMode::Native,
        )
        .await
        .unwrap();
    assert_eq!(f.delivered.sample_rate, 16_000);

    h.fake.add_device(device("usb-mic", true, false));
    let (_, e) = wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::DeviceChanged { device }
            if device.id == ScopedDeviceId(2) && device.lifecycle == DeviceLifecycle::Connected)
    })
    .await;
    assert!(!format!("{e:?}").contains("usb-mic"));
    h.fake.remove_device("usb-mic");
    wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::DeviceChanged { device }
            if device.id == ScopedDeviceId(2) && device.lifecycle == DeviceLifecycle::Disconnected)
    })
    .await;
    assert_eq!(
        code(
            h.engine
                .negotiate_device_format(
                    s,
                    ScopedDeviceId(2),
                    FormatPreference::default(),
                    ChannelMode::Native
                )
                .await
        ),
        codes::SOURCE_UNAVAILABLE
    );
    assert_eq!(
        code(
            h.engine
                .negotiate_device_format(
                    s,
                    ScopedDeviceId(9),
                    FormatPreference::default(),
                    ChannelMode::Native
                )
                .await
        ),
        codes::UNKNOWN_DEVICE
    );
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn captions_follow_live_recognition_as_content() {
    let mut h = speech_harness(audio_config()).await;
    let s = h.session.id;
    h.grant_capture().await;
    h.engine
        .start_modalities(s, policy(&[ModalityKind::Audio, ModalityKind::Captions]))
        .await
        .unwrap();
    let mut reader = h.engine.open_capture(s, capture()).await.unwrap();
    let stream = reader.info().id;
    h.engine.start_audio(stream).await.unwrap();
    h.engine
        .start_recognition(stream, Some(continuous()))
        .await
        .unwrap();
    for _ in 0..80 {
        h.fake.tick(160);
        let _ = recv_block(&mut reader).await;
    }
    let (class, e) = wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::Observation(o)
            if matches!(&o.payload, ObservationPayload::Caption(c) if c.status == CaptionStatus::Final))
    })
    .await;
    assert_eq!(class, DataClass::Content);
    let ModalityEvent::Observation(o) = e else {
        unreachable!()
    };
    let ObservationPayload::Caption(c) = &o.payload else {
        unreachable!()
    };
    assert_eq!(c.text, "the total is forty dollars");
    assert_eq!(c.stream, stream);
    assert_eq!(c.speaker, None, "speakers were not asked for");
    assert!(o.interval.0.time.is_some());
    // Partials were not asked for: only the final was published.
    let captions = modality_events(&h, s)
        .into_iter()
        .filter(|(_, e)| {
            matches!(e, ModalityEvent::Observation(o) if matches!(o.payload, ObservationPayload::Caption(_)))
        })
        .count();
    assert_eq!(captions, 1);
    let st = h.engine.modality_status(s).await.unwrap();
    assert_eq!(st.captions.unwrap().published, 1);
    assert_eq!(health(&st, ModalityKind::Captions), ModalityHealth::Active);
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn visual_frames_need_both_permissions_and_ocr_reads_held_frames_only() {
    let mut h = audio_harness().await;
    let s = h.session.id;
    h.engine
        .start_modalities(s, policy(&[ModalityKind::VisualFrame, ModalityKind::Ocr]))
        .await
        .unwrap();
    let cam = h
        .engine
        .register_modality_source(s, camera())
        .await
        .unwrap();
    assert!(cam.device.is_some());
    assert_eq!(
        code(h.engine.submit_modality(s, frame(cam.id, 0)).await),
        codes::PERMISSION_NOT_GRANTED
    );
    for side in [PermissionSource::User, PermissionSource::Platform] {
        h.engine
            .report_modality_permission(s, visual_report(PermissionStatus::Granted, side))
            .await
            .unwrap();
    }
    let ModalityOutcome::Accepted(o) = h.engine.submit_modality(s, frame(cam.id, 0)).await.unwrap()
    else {
        panic!("expected the frame to be accepted");
    };
    assert!(matches!(o.payload, ObservationPayload::Frame(_)));
    assert_eq!(
        h.engine.submit_modality(s, frame(cam.id, 0)).await.unwrap(),
        ModalityOutcome::Duplicate {
            source: cam.id,
            sequence: 0,
        }
    );
    let (class, _) = wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::Observation(o) if matches!(o.payload, ObservationPayload::Frame(_)))
    })
    .await;
    assert_eq!(
        class,
        DataClass::Operational,
        "frame references are metadata"
    );

    let reader = h
        .engine
        .register_modality_source(
            s,
            SourceSpec {
                modality: ModalityKind::Ocr,
                clock: None,
                capabilities: None,
            },
        )
        .await
        .unwrap();
    let ocr = |item: u64| ModalityInput {
        source: reader.id,
        sequence: item,
        item,
        revision: 0,
        discontinuity: None,
        payload: InputPayload::Ocr(RawOcr {
            frame: FrameKey {
                source: cam.id,
                item,
            },
            regions: vec![RawRegion {
                text: "EXIT".into(),
                bounds: PixelRect {
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 360,
                },
                confidence: Some(0.75),
                language: None,
            }],
            scale: ConfidenceScale::Unit,
            semantics: ScoreSemantics::HeuristicConfidence,
            confidence: None,
            language: None,
        }),
    };
    let ModalityOutcome::Accepted(o) = h.engine.submit_modality(s, ocr(0)).await.unwrap() else {
        panic!("expected the OCR result to be accepted");
    };
    let ObservationPayload::Ocr(r) = &o.payload else {
        panic!("expected an OCR result");
    };
    assert_eq!(r.regions[0].bounds.width, 0.5);
    let (class, _) = wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::Observation(o) if matches!(o.payload, ObservationPayload::Ocr(_)))
    })
    .await;
    assert_eq!(class, DataClass::Content, "OCR text is content");
    assert_eq!(
        code(h.engine.submit_modality(s, ocr(5)).await),
        codes::UNKNOWN_FRAME
    );

    // The user revokes: frames are released at once, OCR has nothing to read.
    h.engine
        .report_modality_permission(
            s,
            visual_report(PermissionStatus::Revoked, PermissionSource::User),
        )
        .await
        .unwrap();
    let st = h.engine.modality_status(s).await.unwrap();
    let held: u32 = st.sources.iter().map(|x| x.frames_held).sum();
    assert_eq!(held, 0);
    assert!(st.capturing.is_empty());
    assert!(matches!(
        health(&st, ModalityKind::VisualFrame),
        ModalityHealth::Blocked { .. }
    ));
    assert!(h.engine.shutdown().await.unwrap().clean);
}

#[tokio::test]
async fn sessions_are_isolated_and_closing_or_shutdown_ends_them() {
    let mut h = audio_harness().await;
    let a = h.session.id;
    let b = h
        .engine
        .create_session(SessionConfig::default())
        .await
        .unwrap()
        .id;
    for s in [a, b] {
        h.engine
            .start_modalities(s, policy(&[ModalityKind::VisualFrame]))
            .await
            .unwrap();
    }
    let cam = h
        .engine
        .register_modality_source(a, camera())
        .await
        .unwrap();
    // A source of one session does not exist in another.
    assert_eq!(
        code(h.engine.submit_modality(b, frame(cam.id, 0)).await),
        codes::UNKNOWN_SOURCE
    );
    assert!(
        h.engine
            .modality_status(b)
            .await
            .unwrap()
            .sources
            .is_empty()
    );

    h.engine.close_session(a).await.unwrap();
    wait_modality(&mut h, a, |e| {
        matches!(
            e,
            ModalityEvent::Stopped {
                reason: ModalityStopReason::SessionClosed,
                ..
            }
        )
    })
    .await;
    assert_eq!(
        code(h.engine.modality_status(a).await),
        codes::SESSION_NOT_OPEN
    );
    assert!(h.engine.modality_status(b).await.is_ok());

    assert!(h.engine.shutdown().await.unwrap().clean);
    let mut events = h.events;
    let found = events
        .wait_for(WAIT, |e| {
            e.session_id == Some(b)
                && matches!(
                    &e.payload,
                    EventPayload::Modality(ModalityEvent::Stopped {
                        reason: ModalityStopReason::Shutdown,
                        ..
                    })
                )
        })
        .await;
    assert!(found.is_some(), "shutdown ends every session's modalities");
}

#[tokio::test]
async fn a_stop_ends_the_indicator_and_leaves_the_audio_stream_to_the_host() {
    let mut h = audio_harness().await;
    let s = h.session.id;
    h.grant_capture().await;
    h.engine
        .start_modalities(s, policy(&[ModalityKind::Audio]))
        .await
        .unwrap();
    let reader = h.engine.open_capture(s, capture()).await.unwrap();
    let stream = reader.info().id;
    h.engine.start_audio(stream).await.unwrap();
    wait_modality(&mut h, s, |e| {
        matches!(e, ModalityEvent::Capturing { modalities } if modalities == &[ModalityKind::Audio])
    })
    .await;

    h.engine.stop_modalities(s).await.unwrap();
    wait_modality(&mut h, s, |e| {
        matches!(
            e,
            ModalityEvent::Stopped {
                reason: ModalityStopReason::Requested,
                ..
            }
        )
    })
    .await;
    let after_stop = modality_events(&h, s).len();
    // The stream is the session's: stopping modalities does not stop it.
    let st = h.engine.stop_audio(stream).await.unwrap();
    assert_eq!(st.state, AudioStreamState::Stopped);
    let stopped = h
        .events
        .wait_for(WAIT, |e| {
            matches!(
                &e.payload,
                EventPayload::Audio(AudioEvent::StreamStateChanged {
                    to: AudioStreamState::Stopped,
                    ..
                })
            )
        })
        .await;
    assert!(stopped.is_some());
    // No modality event follows the stop: the host ends its indicator there.
    assert_eq!(modality_events(&h, s).len(), after_stop);
    drop(reader);
    assert!(h.engine.shutdown().await.unwrap().clean);
}
