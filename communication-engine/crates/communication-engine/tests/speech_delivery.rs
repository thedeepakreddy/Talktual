//! Phase 9 end to end: speech outputs on Phase 2 playback streams of the
//! fake backend (manual driver: the "device" plays only when the test
//! ticks it), with the scripted synthesizer (test tones, not speech).
//! Evidence class: integration (scripted synthesizer, fake device). No
//! real synthesizer, no hardware.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ce_testkit::RecordingSink;
use ce_testkit::fake_audio::FakeDriver;
use common::*;
use communication_engine::audio::StreamFault;
use communication_engine::contracts::audio::{AudioEvent, StreamRequest};
use communication_engine::contracts::delivery::{
    OutputEndReason, OutputRouteChange, RevocationCause, VoiceUse, codes,
};
use communication_engine::contracts::event::EventEnvelope;
use communication_engine::contracts::ids::{
    CorrelationId, DeliveryId, VoiceGrantId, VoiceProfileId,
};
use communication_engine::contracts::semantic::Locality;
use communication_engine::contracts::voice::*;
use communication_engine::delivery::{HangGate, ScriptedSynthesizer};
use communication_engine::prelude::*;

const SECRET: &str = "the door code is 7319";

fn voice(mode: CreationMode) -> CreationResult {
    CreationResult {
        mode,
        config: VoiceCreationConfig {
            preset: (mode == CreationMode::Preset).then(|| "neutral".to_owned()),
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
        profile: (mode == CreationMode::ProfileBased)
            .then(|| VoiceProfileId::from_uuid(uuid::Uuid::from_u128(42))),
    }
}

fn request(text: &str) -> SpeechDeliveryRequest {
    SpeechDeliveryRequest {
        text: text.to_owned(),
        language: None,
        voice: voice(CreationMode::Preset),
        authorization: None,
        utterance: None,
        replaces: None,
        mode: DeliveryMode::Enqueue,
        deadline_ms: None,
    }
}

fn context(session: SessionId) -> RequestContext {
    RequestContext {
        subject: SubjectRef::parse("subject-1").unwrap(),
        session,
        grant: VoiceGrantId::from_uuid(uuid::Uuid::from_u128(5)),
        purpose: PurposeRef::parse("speech.delivery").unwrap(),
        correlation: CorrelationId::from_uuid(uuid::Uuid::from_u128(6)),
    }
}

fn profile_request(text: &str, session: SessionId) -> SpeechDeliveryRequest {
    SpeechDeliveryRequest {
        voice: voice(CreationMode::ProfileBased),
        authorization: Some(context(session)),
        ..request(text)
    }
}

/// A switchable test authorizer (allow until switched off).
#[derive(Debug)]
struct Switch(AtomicBool);

impl VoiceUseAuthorizer for Switch {
    fn authorize_voice_use(&self, u: &VoiceUse<'_>) -> PolicyDecision {
        self.recheck_voice_use(u)
    }
    fn recheck_voice_use(&self, _: &VoiceUse<'_>) -> PolicyDecision {
        if self.0.load(Ordering::SeqCst) {
            PolicyDecision::Allow {
                grant: VoiceGrantId::from_uuid(uuid::Uuid::from_u128(5)),
            }
        } else {
            PolicyDecision::Deny {
                reason: DenyReason::GrantRevoked,
            }
        }
    }
}

struct Rig {
    h: AudioHarness,
    stream: AudioStreamId,
    sink: Arc<RecordingSink>,
}

fn quiet() -> SpeechOutputConfig {
    SpeechOutputConfig {
        progress_interval_ms: 0,
        ..SpeechOutputConfig::default()
    }
}

async fn rig_with(
    synth: ScriptedSynthesizer,
    auth: Option<Arc<dyn VoiceUseAuthorizer>>,
    config: SpeechOutputConfig,
) -> Rig {
    let sink = Arc::new(RecordingSink::default());
    let s2 = sink.clone();
    let h = audio_harness_custom(audio_config(), FakeDriver::Manual, move |b| {
        let b = b.synthesis_adapter(synth).observability(s2);
        match auth {
            Some(a) => b.voice_use_authorizer(a),
            None => b,
        }
    })
    .await;
    let writer = h
        .engine
        .open_playback(h.session.id, StreamRequest::playback())
        .await
        .unwrap();
    let stream = writer.info().id;
    h.engine.start_audio(stream).await.unwrap();
    let status = h
        .engine
        .start_speech_output(writer, Some(config))
        .await
        .unwrap();
    assert!(status.scripted && status.ended.is_none());
    Rig { h, stream, sink }
}

async fn rig() -> Rig {
    rig_with(ScriptedSynthesizer::new(), None, quiet()).await
}

fn delivery_event(e: &EventEnvelope) -> Option<&DeliveryEvent> {
    match &e.payload {
        EventPayload::Delivery(d) => Some(d),
        _ => None,
    }
}

fn is_ended(d: DeliveryId) -> impl Fn(&EventEnvelope) -> bool {
    move |e| matches!(delivery_event(e), Some(DeliveryEvent::Ended { delivery, .. }) if *delivery == d)
}

fn is_output_ended(e: &EventEnvelope) -> bool {
    matches!(delivery_event(e), Some(DeliveryEvent::OutputEnded { .. }))
}

impl Rig {
    /// Tick the fake device (10 ms per step at 48 kHz) until an event
    /// matching `pred` was recorded. Bounded by `WAIT`.
    async fn play_until(&mut self, play: bool, pred: impl Fn(&EventEnvelope) -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            if self.h.events.events().iter().any(|e| pred(e)) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "condition not reached; kinds: {:?}",
                self.delivery_names()
            );
            if play {
                self.h.fake.tick(480);
            }
            self.h
                .events
                .wait_for(Duration::from_millis(2), |e| pred(e))
                .await;
        }
    }

    fn delivery_names(&self) -> Vec<&'static str> {
        self.h
            .events
            .events()
            .iter()
            .filter_map(|e| delivery_event(e).map(DeliveryEvent::name))
            .collect()
    }

    fn outcome(&self, d: DeliveryId) -> Option<(DeliveryState, Option<String>)> {
        self.h
            .events
            .events()
            .iter()
            .find_map(|e| match delivery_event(e) {
                Some(DeliveryEvent::Ended {
                    delivery,
                    outcome,
                    error,
                    ..
                }) if *delivery == d => Some((*outcome, error.as_ref().map(|r| r.code.clone()))),
                _ => None,
            })
    }

    fn played(&self) -> Vec<f32> {
        self.h.fake.last_stream().unwrap().played()
    }
}

fn stereo(mono: &[f32]) -> Vec<f32> {
    mono.iter().flat_map(|s| [*s, *s]).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speech_plays_in_order_end_to_end_and_no_text_leaks() {
    let mut r = rig().await;
    let a =
        r.h.engine
            .deliver_speech(r.stream, request(SECRET))
            .await
            .unwrap();
    let b =
        r.h.engine
            .deliver_speech(r.stream, request("second"))
            .await
            .unwrap();
    assert_eq!((a.position, b.position), (0, 1));
    r.play_until(true, is_ended(b.delivery)).await;
    assert_eq!(r.outcome(a.delivery).unwrap().0, DeliveryState::Completed);
    assert_eq!(r.outcome(b.delivery).unwrap().0, DeliveryState::Completed);

    // The device played exactly the two renderings, in order, upmixed to
    // the stream's two channels, between silence.
    let cfg = voice(CreationMode::Preset).config;
    let mut expected = stereo(&ScriptedSynthesizer::render(SECRET, &cfg, 48_000));
    expected.extend(stereo(&ScriptedSynthesizer::render("second", &cfg, 48_000)));
    // The fake device records 16-bit-quantized samples, and when the test
    // ticks it faster than the writer's worker refills its ring it plays
    // underrun silence in between (real device behaviour, reported as
    // underflow). So compare the audible samples, in order, within one
    // quantization step: same content, same order, nothing else.
    let step = 1.0 / 32_768.0;
    let audible =
        |v: &[f32]| -> Vec<f32> { v.iter().copied().filter(|s| s.abs() > 1.5 * step).collect() };
    let got = audible(&r.played());
    let want = audible(&expected);
    assert_eq!(got.len(), want.len(), "audible sample count");
    let worst = got
        .iter()
        .zip(&want)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(worst <= 2.0 * step, "max deviation {worst}");

    // Events are operational and in a sensible order.
    let names = r.delivery_names();
    assert_eq!(names[0], "output_started");
    for e in r.h.events.events() {
        if let Some(d) = delivery_event(e) {
            assert_eq!(e.privacy, DataClass::Operational);
            assert_eq!(e.session_id, Some(r.h.session.id));
            let json = serde_json::to_string(d).unwrap();
            assert!(!json.contains("7319") && !json.contains("door"), "{json}");
        }
    }
    for o in r.sink.records() {
        let text = format!("{o:?}");
        assert!(!text.contains("7319"), "{text}");
    }
    let status = r.h.engine.speech_output_status(r.stream).await.unwrap();
    assert_eq!(status.counters.completed, 2);
    assert!(status.latency.iter().any(|l| l.metric
        == communication_engine::contracts::orchestration::LatencyMetric::DeliveryQueueWait));
    let health = r.h.engine.health().await.unwrap();
    assert_eq!(health.speech_outputs.len(), 1);
    assert_eq!(health.metrics.deliveries_accepted, 2);
    assert_eq!(r.h.engine.synthesizers().await.unwrap().len(), 1);
    r.h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn controls_through_the_engine() {
    let mut r = rig().await;
    let long = "a fairly long sentence for the controls test to work with";
    let a =
        r.h.engine
            .deliver_speech(r.stream, request(long))
            .await
            .unwrap();
    let b =
        r.h.engine
            .deliver_speech(r.stream, request(long))
            .await
            .unwrap();
    r.play_until(true, |e| {
        matches!(
            delivery_event(e),
            Some(DeliveryEvent::PlaybackStarted { .. })
        )
    })
    .await;
    let st =
        r.h.engine
            .control_delivery(r.stream, DeliveryControl::Pause)
            .await
            .unwrap();
    assert_eq!(st.current.unwrap().state, DeliveryState::Paused);
    // Replay is honestly unsupported.
    let e =
        r.h.engine
            .control_delivery(
                r.stream,
                DeliveryControl::Replay {
                    delivery: a.delivery,
                },
            )
            .await
            .unwrap_err();
    assert_eq!(e.code(), codes::CONTROL_UNSUPPORTED);
    r.h.engine
        .control_delivery(r.stream, DeliveryControl::Resume)
        .await
        .unwrap();
    r.h.engine
        .control_delivery(r.stream, DeliveryControl::Skip)
        .await
        .unwrap();
    r.play_until(true, |e| {
        matches!(delivery_event(e), Some(DeliveryEvent::PlaybackStarted { delivery, .. }) if *delivery == b.delivery)
    })
    .await;
    r.h.engine
        .control_delivery(r.stream, DeliveryControl::CancelAll)
        .await
        .unwrap();
    r.play_until(false, is_ended(b.delivery)).await;
    assert_eq!(r.outcome(a.delivery).unwrap().0, DeliveryState::Skipped);
    assert_eq!(r.outcome(b.delivery).unwrap().0, DeliveryState::Cancelled);
    // Unknown stream.
    let other = AudioStreamId::from_uuid(uuid::Uuid::from_u128(999));
    assert_eq!(
        r.h.engine
            .deliver_speech(other, request("x"))
            .await
            .unwrap_err()
            .code(),
        codes::NOT_FOUND
    );
    r.h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_voices_fail_closed_without_consent_or_authorizer() {
    // No authorizer configured: denied even with consent.
    let mut r = rig().await;
    let session = r.h.session.id;
    let e =
        r.h.engine
            .deliver_speech(r.stream, profile_request("hi", session))
            .await
            .unwrap_err();
    assert_eq!(e.code(), codes::POLICY_DENIED);
    r.h.engine
        .update_consent(
            session,
            ConsentPurpose::VoiceProfile,
            ConsentState::Granted { at: r.h.now() },
        )
        .await
        .unwrap();
    let e =
        r.h.engine
            .deliver_speech(r.stream, profile_request("hi", session))
            .await
            .unwrap_err();
    assert_eq!(e.code(), codes::POLICY_DENIED);
    // Authorization in another session's name.
    let other = SessionId::from_uuid(uuid::Uuid::from_u128(77));
    let e =
        r.h.engine
            .deliver_speech(r.stream, profile_request("hi", other))
            .await
            .unwrap_err();
    assert_eq!(e.code(), codes::POLICY_DENIED);
    // A malformed request (profile voice without authorization) is invalid.
    let bad = SpeechDeliveryRequest {
        authorization: None,
        ..profile_request("hi", session)
    };
    assert_eq!(
        r.h.engine
            .deliver_speech(r.stream, bad)
            .await
            .unwrap_err()
            .code(),
        codes::INVALID_REQUEST
    );
    // Rejections are counted and reported (no text), nothing was synthesized.
    r.play_until(false, |e| {
        matches!(delivery_event(e), Some(DeliveryEvent::Rejected { .. }))
    })
    .await;
    let st = r.h.engine.speech_output_status(r.stream).await.unwrap();
    assert_eq!(st.counters.accepted, 0);
    assert!(st.counters.rejected >= 3);
    assert_eq!(r.h.engine.metrics().deliveries_rejected, 3);
    r.h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawn_consent_and_authorization_revoke_queued_and_current() {
    let auth = Arc::new(Switch(AtomicBool::new(true)));
    let mut r = rig_with(ScriptedSynthesizer::new(), Some(auth.clone()), quiet()).await;
    let session = r.h.session.id;
    let consent = |at| ConsentState::Granted { at };
    r.h.engine
        .update_consent(session, ConsentPurpose::VoiceProfile, consent(r.h.now()))
        .await
        .unwrap();
    let long = "a personal voice speaking for quite a while";
    let a =
        r.h.engine
            .deliver_speech(r.stream, profile_request(long, session))
            .await
            .unwrap();
    let b =
        r.h.engine
            .deliver_speech(r.stream, profile_request(long, session))
            .await
            .unwrap();
    let c =
        r.h.engine
            .deliver_speech(r.stream, request("preset voice"))
            .await
            .unwrap();
    r.play_until(true, |e| {
        matches!(delivery_event(e), Some(DeliveryEvent::PlaybackStarted { delivery, .. }) if *delivery == a.delivery)
    })
    .await;
    // Withdraw voice_profile consent: both profile deliveries end revoked
    // at once (the device is held still), the preset one still plays.
    r.h.engine
        .update_consent(
            session,
            ConsentPurpose::VoiceProfile,
            ConsentState::Revoked { at: r.h.now() },
        )
        .await
        .unwrap();
    r.play_until(false, is_ended(b.delivery)).await;
    r.play_until(true, is_ended(c.delivery)).await;
    assert_eq!(r.outcome(a.delivery).unwrap().0, DeliveryState::Revoked);
    assert_eq!(r.outcome(b.delivery).unwrap().0, DeliveryState::Revoked);
    assert_eq!(r.outcome(c.delivery).unwrap().0, DeliveryState::Completed);
    assert!(r.h.events.events().iter().any(|e| matches!(
        delivery_event(e),
        Some(DeliveryEvent::PolicyRevoked {
            cause: RevocationCause::VoiceProfileConsent,
            affected: 2,
            ..
        })
    )));
    // Consent back; the authorizer later withdraws: revoked by recheck.
    r.h.engine
        .update_consent(session, ConsentPurpose::VoiceProfile, consent(r.h.now()))
        .await
        .unwrap();
    let d =
        r.h.engine
            .deliver_speech(r.stream, profile_request(long, session))
            .await
            .unwrap();
    r.play_until(true, |e| {
        matches!(delivery_event(e), Some(DeliveryEvent::PlaybackStarted { delivery, .. }) if *delivery == d.delivery)
    })
    .await;
    auth.0.store(false, Ordering::SeqCst);
    r.play_until(false, is_ended(d.delivery)).await;
    assert_eq!(r.outcome(d.delivery).unwrap().0, DeliveryState::Revoked);
    // New profile requests are now denied up front.
    assert_eq!(
        r.h.engine
            .deliver_speech(r.stream, profile_request("x", session))
            .await
            .unwrap_err()
            .code(),
        codes::POLICY_DENIED
    );
    r.h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_synthesizers_need_permission_and_consent() {
    let remote = || {
        ScriptedSynthesizer::new().with_locality(Locality::Remote, "ce.delivery.scripted-remote")
    };
    // Not allowed by the output configuration.
    let sink = Arc::new(RecordingSink::default());
    let s2 = sink.clone();
    let mut h = audio_harness_custom(audio_config(), FakeDriver::Manual, move |b| {
        b.synthesis_adapter(remote()).observability(s2)
    })
    .await;
    let writer = h
        .engine
        .open_playback(h.session.id, StreamRequest::playback())
        .await
        .unwrap();
    let stream = writer.info().id;
    let err = h
        .engine
        .start_speech_output(writer, Some(quiet()))
        .await
        .unwrap_err();
    assert_eq!(err.error.code(), codes::POLICY_DENIED);
    // The writer comes back; without remote consent it is still denied.
    let writer = err.writer.expect("writer handed back");
    let allow = SpeechOutputConfig {
        allow_remote: true,
        ..quiet()
    };
    let err = h
        .engine
        .start_speech_output(writer, Some(allow.clone()))
        .await
        .unwrap_err();
    assert_eq!(err.error.code(), codes::POLICY_DENIED);
    h.engine
        .update_consent(
            h.session.id,
            ConsentPurpose::RemoteProcessing,
            ConsentState::Granted { at: h.now() },
        )
        .await
        .unwrap();
    h.engine.start_audio(stream).await.unwrap();
    let st = h
        .engine
        .start_speech_output(err.writer.unwrap(), Some(allow))
        .await
        .unwrap();
    assert_eq!(st.synthesizer, "ce.delivery.scripted-remote");
    let a = h
        .engine
        .deliver_speech(stream, request("going remote for a while"))
        .await
        .unwrap();
    // Withdrawing remote-processing consent revokes everything on it.
    h.engine
        .update_consent(
            h.session.id,
            ConsentPurpose::RemoteProcessing,
            ConsentState::Revoked { at: h.now() },
        )
        .await
        .unwrap();
    let ended = h
        .events
        .wait_for(WAIT, |e| is_ended(a.delivery)(e))
        .await
        .unwrap();
    assert!(matches!(
        delivery_event(&ended),
        Some(DeliveryEvent::Ended {
            outcome: DeliveryState::Revoked,
            ..
        })
    ));
    h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_format_the_synthesizer_cannot_produce_is_refused_and_the_writer_returned() {
    let h = audio_harness_custom(audio_config(), FakeDriver::Manual, |b| {
        b.synthesis_adapter(ScriptedSynthesizer::new().with_rates(vec![16_000]))
    })
    .await;
    let writer = h
        .engine
        .open_playback(h.session.id, StreamRequest::playback())
        .await
        .unwrap();
    let err = h
        .engine
        .start_speech_output(writer, None)
        .await
        .unwrap_err();
    assert_eq!(err.error.code(), codes::FORMAT_UNSUPPORTED);
    let mut writer = err.writer.expect("writer handed back");
    // The stream is still usable by the host.
    let ch = usize::from(writer.info().format.delivered.channels);
    writer.try_write(vec![0.0; 480 * ch]).unwrap();
    // Without any synthesizer, an output cannot start either.
    let h2 = audio_harness().await;
    let w2 = h2
        .engine
        .open_playback(h2.session.id, StreamRequest::playback())
        .await
        .unwrap();
    assert_eq!(
        h2.engine
            .start_speech_output(w2, None)
            .await
            .unwrap_err()
            .error
            .code(),
        codes::UNSUPPORTED_CAPABILITY
    );
    h.engine.shutdown().await.unwrap();
    h2.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_loss_fails_live_deliveries_and_reroutes_are_reported() {
    let mut r = rig().await;
    let a =
        r.h.engine
            .deliver_speech(r.stream, request("the device will change under this"))
            .await
            .unwrap();
    r.play_until(true, |e| {
        matches!(
            delivery_event(e),
            Some(DeliveryEvent::PlaybackStarted { .. })
        )
    })
    .await;
    r.h.fake.last_stream().unwrap().reroute();
    r.play_until(false, |e| {
        matches!(
            delivery_event(e),
            Some(DeliveryEvent::OutputDeviceChanged {
                change: OutputRouteChange::Rerouted,
                ..
            })
        )
    })
    .await;
    let b =
        r.h.engine
            .deliver_speech(r.stream, request("never heard"))
            .await
            .unwrap();
    r.h.fake
        .last_stream()
        .unwrap()
        .fault(StreamFault::DeviceDisconnected);
    r.play_until(false, is_output_ended).await;
    assert_eq!(
        r.outcome(a.delivery),
        Some((
            DeliveryState::Failed,
            Some(codes::DEVICE_UNAVAILABLE.to_owned())
        ))
    );
    assert_eq!(r.outcome(b.delivery).unwrap().0, DeliveryState::Failed);
    let st = r.h.engine.speech_output_status(r.stream).await.unwrap();
    assert_eq!(st.ended, Some(OutputEndReason::StreamEnded));
    assert!(
        r.h.audio_events()
            .iter()
            .any(|e| matches!(e, AudioEvent::StreamInvalidated { .. }))
    );
    assert_eq!(
        r.h.engine
            .deliver_speech(r.stream, request("x"))
            .await
            .unwrap_err()
            .code(),
        codes::NOT_FOUND
    );
    r.h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_close_and_shutdown_end_outputs_before_streams() {
    let mut r = rig().await;
    let a =
        r.h.engine
            .deliver_speech(r.stream, request("cut by the session closing"))
            .await
            .unwrap();
    r.play_until(true, |e| {
        matches!(
            delivery_event(e),
            Some(DeliveryEvent::PlaybackStarted { .. })
        )
    })
    .await;
    r.h.engine.close_session(r.h.session.id).await.unwrap();
    r.play_until(false, |e| {
        matches!(
            &e.payload,
            EventPayload::Audio(AudioEvent::StreamStateChanged {
                to: communication_engine::contracts::audio::AudioStreamState::Closed,
                ..
            })
        )
    })
    .await;
    assert_eq!(r.outcome(a.delivery).unwrap().0, DeliveryState::Cancelled);
    // The output ended before its stream closed.
    let events = r.h.events.events();
    let out_end = events.iter().position(|e| is_output_ended(e)).unwrap();
    let closed = events
        .iter()
        .position(|e| {
            matches!(
                &e.payload,
                EventPayload::Audio(AudioEvent::StreamStateChanged {
                    to: communication_engine::contracts::audio::AudioStreamState::Closed,
                    ..
                })
            )
        })
        .unwrap();
    assert!(out_end < closed);
    let reason = events.iter().find_map(|e| match delivery_event(e) {
        Some(DeliveryEvent::OutputEnded { reason, .. }) => Some(*reason),
        _ => None,
    });
    assert_eq!(reason, Some(OutputEndReason::SessionClosed));
    // Nothing can be delivered into the closed session's output any more.
    assert_eq!(
        r.h.engine
            .deliver_speech(r.stream, request("too late"))
            .await
            .unwrap_err()
            .code(),
        codes::NOT_FOUND
    );
    r.h.engine.shutdown().await.unwrap();

    // Shutdown with a hung synthesizer: bounded and reported.
    let gate = HangGate::new();
    let synth = ScriptedSynthesizer::new();
    synth.plan(vec![communication_engine::delivery::Fault::Hang(
        0,
        gate.clone(),
    )]);
    let mut r = rig_with(synth, None, quiet()).await;
    r.h.engine
        .deliver_speech(r.stream, request("hangs"))
        .await
        .unwrap();
    let report = r.h.engine.shutdown().await.unwrap();
    r.h.events.wait_for(WAIT, is_output_ended).await;
    let reason =
        r.h.events
            .events()
            .iter()
            .find_map(|e| match delivery_event(e) {
                Some(DeliveryEvent::OutputEnded { reason, .. }) => Some(*reason),
                _ => None,
            });
    assert_eq!(reason, Some(OutputEndReason::Shutdown));
    assert_eq!(report.sessions_closed, 1);
    gate.release();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_writer_that_already_played_audio_hands_over_at_its_position() {
    // Audit F9-1, end to end: the host plays a chime through the writer,
    // then moves it into a speech output while part of the chime is still
    // queued. The speech follows the chime, completes only once its own
    // last frame played, and the output counts only its own frames.
    let sink = Arc::new(RecordingSink::default());
    let s2 = sink.clone();
    let h = audio_harness_custom(audio_config(), FakeDriver::Manual, move |b| {
        b.synthesis_adapter(ScriptedSynthesizer::new())
            .observability(s2)
    })
    .await;
    let mut writer = h
        .engine
        .open_playback(h.session.id, StreamRequest::playback())
        .await
        .unwrap();
    let stream = writer.info().id;
    h.engine.start_audio(stream).await.unwrap();
    let ch = usize::from(writer.info().format.delivered.channels);
    let block = 480;
    let chime = vec![0.5f32; block * ch];
    for _ in 0..4 {
        writer.write(chime.clone()).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    h.fake.tick(block);
    tokio::time::sleep(Duration::from_millis(20)).await;
    h.engine
        .start_speech_output(writer, Some(quiet()))
        .await
        .unwrap();
    let mut r = Rig { h, stream, sink };
    let d =
        r.h.engine
            .deliver_speech(r.stream, request("hello"))
            .await
            .unwrap()
            .delivery;
    let cfg = voice(CreationMode::Preset).config;
    let speech = ScriptedSynthesizer::render("hello", &cfg, 48_000);
    let step = 1.0 / 32_768.0;
    let audible = |v: &[f32]| v.iter().filter(|s| s.abs() > 1.5 * step).count();
    let want = audible(&chime) * 4 + audible(&stereo(&speech));
    let deadline = tokio::time::Instant::now() + WAIT;
    // Tick slowly so the driver observes every step: the device plays one
    // block, then the test looks for the end.
    loop {
        assert!(tokio::time::Instant::now() < deadline, "did not end");
        r.h.fake.tick(480);
        r.h.events
            .wait_for(Duration::from_millis(15), |e| is_ended(d)(e))
            .await;
        if r.h.events.events().iter().any(|e| is_ended(d)(e)) {
            break;
        }
    }
    assert_eq!(r.outcome(d).unwrap().0, DeliveryState::Completed);
    assert_eq!(
        audible(&r.played()),
        want,
        "completion must follow the last speech frame, after the chime"
    );
    let status = r.h.engine.speech_output_status(r.stream).await.unwrap();
    assert_eq!(status.counters.frames_played, speech.len() as u64);
    assert_eq!(status.counters.frames_written, speech.len() as u64);
    r.h.engine.shutdown().await.unwrap();
}

/// Allows every use. Its recheck (the driver's), or with `on_authorize`
/// its first authorization (the core's), blocks until released.
#[derive(Debug, Default)]
struct StallOnRecheck {
    on_authorize: bool,
    gate: std::sync::Mutex<(bool, u32)>,
    cv: std::sync::Condvar,
}

impl StallOnRecheck {
    fn waiters(&self) -> u32 {
        self.gate.lock().unwrap().1
    }
    fn release(&self) {
        self.gate.lock().unwrap().0 = true;
        self.cv.notify_all();
    }
    /// Releases the gate when dropped, so a failing test unwinds instead
    /// of leaving a runtime thread blocked in the authorizer.
    fn released_on_drop(self: &Arc<Self>) -> impl Drop {
        struct Guard(Arc<StallOnRecheck>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.release();
            }
        }
        Guard(self.clone())
    }
    fn stall(&self) {
        let mut g = self.gate.lock().unwrap();
        g.1 += 1;
        while !g.0 {
            g = self.cv.wait(g).unwrap();
        }
    }
}

impl VoiceUseAuthorizer for StallOnRecheck {
    fn authorize_voice_use(&self, _: &VoiceUse<'_>) -> PolicyDecision {
        if self.on_authorize {
            self.stall();
        }
        PolicyDecision::Allow {
            grant: VoiceGrantId::from_uuid(uuid::Uuid::from_u128(5)),
        }
    }
    fn recheck_voice_use(&self, _: &VoiceUse<'_>) -> PolicyDecision {
        if !self.on_authorize {
            self.stall();
        }
        PolicyDecision::Allow {
            grant: VoiceGrantId::from_uuid(uuid::Uuid::from_u128(5)),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_driver_still_ends_every_accepted_delivery_exactly_once() {
    // Audit F9-2. The driver blocks (here: inside the authorizer's
    // recheck) past the stall limit; housekeeping abandons it. Every
    // accepted delivery still gets exactly one terminal event, before
    // `OutputEnded`, and nothing of that output follows.
    let auth = Arc::new(StallOnRecheck::default());
    let mut r = rig_with(ScriptedSynthesizer::new(), Some(auth.clone()), quiet()).await;
    let session = r.h.session.id;
    r.h.engine
        .update_consent(
            session,
            ConsentPurpose::VoiceProfile,
            ConsentState::Granted { at: r.h.now() },
        )
        .await
        .unwrap();
    let long = "a personal voice speaking for quite a while";
    let a =
        r.h.engine
            .deliver_speech(r.stream, profile_request(long, session))
            .await
            .unwrap();
    let b =
        r.h.engine
            .deliver_speech(r.stream, request("queued behind it"))
            .await
            .unwrap();
    // The first recheck (after 250 ms) blocks the driver.
    let deadline = tokio::time::Instant::now() + WAIT;
    while auth.waiters() == 0 {
        assert!(tokio::time::Instant::now() < deadline, "no recheck");
        r.h.fake.tick(480);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    r.h.events
        .wait_for(WAIT, is_output_ended)
        .await
        .expect("the core ends the stalled output");
    auth.release();
    r.h.events
        .wait_for(Duration::from_millis(200), |_| false)
        .await;
    let events: Vec<DeliveryEvent> =
        r.h.events
            .events()
            .iter()
            .filter_map(|e| delivery_event(e).cloned())
            .collect();
    let end_at = events
        .iter()
        .position(|e| matches!(e, DeliveryEvent::OutputEnded { .. }))
        .unwrap();
    assert_eq!(end_at, events.len() - 1, "nothing follows OutputEnded");
    for d in [a.delivery, b.delivery] {
        let ends: Vec<&DeliveryEvent> = events
            .iter()
            .filter(|e| matches!(e, DeliveryEvent::Ended { delivery, .. } if *delivery == d))
            .collect();
        assert_eq!(
            ends.len(),
            1,
            "exactly one Ended for {d}: {:?}",
            r.delivery_names()
        );
        match ends[0] {
            DeliveryEvent::Ended { outcome, error, .. } => {
                assert_eq!(*outcome, DeliveryState::Failed);
                assert_eq!(error.as_ref().unwrap().code, codes::INTERNAL);
            }
            _ => unreachable!(),
        }
    }
    r.h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_whose_reply_timed_out_never_plays() {
    // Audit F9-3. The driver is busy past the reply timeout (here: inside
    // the authorizer's recheck, released before the stall limit). The
    // host is told the request timed out, so it must not play later.
    let mut config = audio_config();
    config.audio.operation_timeout_ms = 300;
    let auth = Arc::new(StallOnRecheck::default());
    let a2: Arc<dyn VoiceUseAuthorizer> = auth.clone();
    let sink = Arc::new(RecordingSink::default());
    let s2 = sink.clone();
    let h = audio_harness_custom(config, FakeDriver::Manual, move |b| {
        b.synthesis_adapter(ScriptedSynthesizer::new())
            .observability(s2)
            .voice_use_authorizer(a2)
    })
    .await;
    let writer = h
        .engine
        .open_playback(h.session.id, StreamRequest::playback())
        .await
        .unwrap();
    let stream = writer.info().id;
    h.engine.start_audio(stream).await.unwrap();
    h.engine
        .start_speech_output(writer, Some(quiet()))
        .await
        .unwrap();
    let mut r = Rig { h, stream, sink };
    let session = r.h.session.id;
    r.h.engine
        .update_consent(
            session,
            ConsentPurpose::VoiceProfile,
            ConsentState::Granted { at: r.h.now() },
        )
        .await
        .unwrap();
    r.h.engine
        .deliver_speech(r.stream, profile_request("a personal voice", session))
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + WAIT;
    while auth.waiters() == 0 {
        assert!(tokio::time::Instant::now() < deadline, "no recheck");
        r.h.fake.tick(480);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let err =
        r.h.engine
            .deliver_speech(r.stream, request("too late"))
            .await
            .unwrap_err();
    assert_eq!(err.code(), "delivery.reply_timed_out");
    auth.release();
    // The late request is accepted by the driver and cancelled at once.
    r.play_until(true, |e| {
        matches!(
            delivery_event(e),
            Some(DeliveryEvent::Ended {
                outcome: DeliveryState::Cancelled,
                ..
            })
        )
    })
    .await;
    let events: Vec<DeliveryEvent> =
        r.h.events
            .events()
            .iter()
            .filter_map(|e| delivery_event(e).cloned())
            .collect();
    let late = events
        .iter()
        .filter_map(|e| match e {
            DeliveryEvent::Accepted { delivery, .. } => Some(*delivery),
            _ => None,
        })
        .nth(1)
        .expect("the late request was accepted");
    assert!(!events.iter().any(
        |e| matches!(e, DeliveryEvent::PlaybackStarted { delivery, .. } if *delivery == late)
    ));
    r.h.engine.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_command_queue_hands_the_writer_back() {
    // Audit F9-4. `queue.saturated` is retryable, so the host must get its
    // writer back to retry with. The core is held inside an authorization
    // and a second command fills the one-slot queue.
    let mut config = audio_config();
    config.runtime.command_queue_capacity = ce_testkit::fixtures::capacity(1);
    config.runtime.command_admission =
        communication_engine::contracts::resource::AdmissionPolicy::Reject;
    let auth = Arc::new(StallOnRecheck {
        on_authorize: true,
        ..StallOnRecheck::default()
    });
    let _release = auth.released_on_drop();
    let a2: Arc<dyn VoiceUseAuthorizer> = auth.clone();
    let h = audio_harness_custom(config, FakeDriver::Manual, move |b| {
        b.synthesis_adapter(ScriptedSynthesizer::new())
            .voice_use_authorizer(a2)
    })
    .await;
    let session = h.session.id;
    let mut writers = Vec::new();
    for _ in 0..2 {
        let w = h
            .engine
            .open_playback(session, StreamRequest::playback())
            .await
            .unwrap();
        h.engine.start_audio(w.info().id).await.unwrap();
        writers.push(w);
    }
    let second = writers.pop().unwrap();
    let first = writers.pop().unwrap();
    let stream = first.info().id;
    let second_id = second.info().id;
    h.engine
        .start_speech_output(first, Some(quiet()))
        .await
        .unwrap();
    h.engine
        .update_consent(
            session,
            ConsentPurpose::VoiceProfile,
            ConsentState::Granted { at: h.now() },
        )
        .await
        .unwrap();
    let engine = Arc::new(h.engine);
    let deliver = {
        let e = engine.clone();
        tokio::spawn(async move {
            e.deliver_speech(stream, profile_request("held", session))
                .await
        })
    };
    let deadline = tokio::time::Instant::now() + WAIT;
    while auth.waiters() == 0 {
        assert!(tokio::time::Instant::now() < deadline, "not held");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let accepted = engine.metrics().commands_accepted;
    let filler = {
        let e = engine.clone();
        tokio::spawn(async move { e.speech_output_status(stream).await })
    };
    while engine.metrics().commands_accepted == accepted {
        assert!(tokio::time::Instant::now() < deadline, "not filled");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let refused = engine
        .start_speech_output(second, Some(quiet()))
        .await
        .unwrap_err();
    assert_eq!(refused.error.code(), "queue.saturated");
    assert!(refused.error.is_retryable());
    let writer = refused.writer.expect("the writer is handed back");
    assert_eq!(writer.info().id, second_id);
    auth.release();
    deliver.await.unwrap().unwrap();
    filler.await.unwrap().unwrap();
    // The retry with the same writer succeeds.
    engine
        .start_speech_output(writer, Some(quiet()))
        .await
        .unwrap();
    Arc::try_unwrap(engine)
        .expect("no other handle")
        .shutdown()
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_number_of_speech_outputs_follows_the_configuration() {
    let mut config = audio_config();
    config.delivery.max_outputs = 2;
    let h = audio_harness_custom(config, FakeDriver::Manual, |b| {
        b.synthesis_adapter(ScriptedSynthesizer::new())
    })
    .await;
    let mut streams = Vec::new();
    let mut writers = Vec::new();
    for _ in 0..3 {
        let w = h
            .engine
            .open_playback(h.session.id, StreamRequest::playback())
            .await
            .unwrap();
        streams.push(w.info().id);
        h.engine.start_audio(w.info().id).await.unwrap();
        writers.push(w);
    }
    let third = writers.pop().unwrap();
    for w in writers {
        h.engine
            .start_speech_output(w, Some(quiet()))
            .await
            .unwrap();
    }
    // The third is refused with the configured maximum, and the writer is
    // handed back (the stream stays the host's).
    let err = h
        .engine
        .start_speech_output(third, Some(quiet()))
        .await
        .unwrap_err();
    assert_eq!(err.error.code(), "delivery.capacity_exhausted");
    let max = err.error.context().iter().find(|f| f.key == "max");
    assert_eq!(max.map(|f| f.value.as_str()), Some("2"));
    let third = err.writer.expect("writer handed back");
    // Stopping one frees its place.
    h.engine.stop_speech_output(streams[0]).await.unwrap();
    h.engine
        .start_speech_output(third, Some(quiet()))
        .await
        .unwrap();
    h.engine.shutdown().await.unwrap();
}
