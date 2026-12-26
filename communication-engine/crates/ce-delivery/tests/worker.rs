//! The supervised output threads with the scripted synthesizer and the
//! memory output (real threads; the "device" plays only when the test asks).
//! Waits are bounded and wait for conditions, never for fixed times.
//! Evidence class: integration (scripted).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ce_core::delivery::{
    DeliveryControl, DeliveryEvent, DeliveryMode, DeliveryState, OutputEndReason, RevocationCause,
    SpeechOutputConfig, VoiceUse, VoiceUseAuthorizer, codes,
};
use ce_core::ids::{AudioStreamId, CorrelationId, DeliveryId, SessionId, VoiceGrantId};
use ce_core::time::{Clock, MonotonicTime, SystemClock};
use ce_core::voice::{
    CreationMode, DenyReason, PolicyDecision, PurposeRef, RequestContext, SubjectRef,
    VoiceCreationConfig,
};
use ce_delivery::worker::{OutputHandle, OutputSpec, VoicePolicyBinding, spawn_output};
use ce_delivery::{
    Fault, HangGate, Intake, MemoryOutput, MemoryOutputControl, RevocationScope,
    ScriptedSynthesizer, SynthesisInput,
};
use tokio::sync::mpsc;

const RATE: u32 = 16_000;
const WAIT: Duration = Duration::from_secs(10);

fn id(n: u128) -> DeliveryId {
    DeliveryId::from_uuid(uuid::Uuid::from_u128(n))
}

struct Rig {
    out: OutputHandle,
    dev: MemoryOutputControl,
    rx: mpsc::Receiver<DeliveryEvent>,
    events: Vec<DeliveryEvent>,
    synth: ScriptedSynthesizer,
}

fn rig_with(
    config: SpeechOutputConfig,
    synth: ScriptedSynthesizer,
    auth: Option<Arc<dyn VoiceUseAuthorizer>>,
) -> Rig {
    rig_events(config, synth, auth, 4096)
}

/// `events`: capacity of the event channel (1 lets a test hold the driver
/// inside a send until it drains).
fn rig_events(
    config: SpeechOutputConfig,
    synth: ScriptedSynthesizer,
    auth: Option<Arc<dyn VoiceUseAuthorizer>>,
    events: usize,
) -> Rig {
    let (port, dev) = MemoryOutput::new(RATE, 1, 160);
    let (tx, rx) = mpsc::channel(events);
    let out = spawn_output(OutputSpec {
        stream: AudioStreamId::from_uuid(uuid::Uuid::from_u128(1)),
        session: SessionId::from_uuid(uuid::Uuid::from_u128(2)),
        config,
        synthesizer: Arc::new(synth.clone()),
        authorizer: auth,
        clock: Arc::new(SystemClock::new()),
        port: Box::new(port),
        events: tx,
    })
    .expect("spawn");
    Rig {
        out,
        dev,
        rx,
        events: Vec::new(),
        synth,
    }
}

fn rig() -> Rig {
    rig_with(
        SpeechOutputConfig {
            progress_interval_ms: 0,
            ..SpeechOutputConfig::default()
        },
        ScriptedSynthesizer::new(),
        None,
    )
}

fn intake(n: u128, text: &str) -> Intake {
    Intake {
        delivery: id(n),
        input: SynthesisInput {
            text: text.to_owned(),
            language: None,
            voice: VoiceCreationConfig::default(),
            mode: CreationMode::Preset,
        },
        utterance: None,
        replaces: None,
        mode: DeliveryMode::Enqueue,
        deadline_ms: None,
        references_profile: false,
    }
}

impl Rig {
    fn collect(&mut self) {
        while let Ok(e) = self.rx.try_recv() {
            self.events.push(e);
        }
    }

    /// Play the device in small steps until `pred` holds (bounded).
    fn until(&mut self, play: bool, pred: impl Fn(&[DeliveryEvent]) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            self.collect();
            if pred(&self.events) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "condition not reached: {:?}",
                self.events
            );
            if play {
                self.dev.play(160);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn deliver(&mut self, i: Intake) -> Result<(), ce_core::CeError> {
        self.deliver_with(i, None)
    }

    fn deliver_with(
        &mut self,
        i: Intake,
        p: Option<VoicePolicyBinding>,
    ) -> Result<(), ce_core::CeError> {
        let rx = self.out.deliver(i, p)?;
        rx.blocking_recv().expect("reply").map(|_| ())
    }

    fn control(&mut self, c: DeliveryControl) -> Result<(), ce_core::CeError> {
        self.out.control(c)?.blocking_recv().expect("reply")
    }

    fn outcome(&self, d: DeliveryId) -> Option<(DeliveryState, Option<String>)> {
        self.events.iter().find_map(|e| match e {
            DeliveryEvent::Ended {
                delivery,
                outcome,
                error,
                ..
            } if *delivery == d => Some((*outcome, error.as_ref().map(|e| e.code.clone()))),
            _ => None,
        })
    }
}

fn ended(d: DeliveryId) -> impl Fn(&[DeliveryEvent]) -> bool {
    move |ev: &[DeliveryEvent]| {
        ev.iter()
            .any(|e| matches!(e, DeliveryEvent::Ended { delivery, .. } if *delivery == d))
    }
}

fn output_ended(ev: &[DeliveryEvent]) -> bool {
    ev.iter()
        .any(|e| matches!(e, DeliveryEvent::OutputEnded { .. }))
}

#[test]
fn deliveries_play_end_to_end_in_order_on_the_threads() {
    let mut r = rig();
    r.deliver(intake(1, "first words")).unwrap();
    r.deliver(intake(2, "second words")).unwrap();
    r.until(true, ended(id(2)));
    assert_eq!(r.outcome(id(1)).unwrap().0, DeliveryState::Completed);
    assert_eq!(r.outcome(id(2)).unwrap().0, DeliveryState::Completed);
    let mut expected =
        ScriptedSynthesizer::render("first words", &VoiceCreationConfig::default(), RATE);
    expected.extend(ScriptedSynthesizer::render(
        "second words",
        &VoiceCreationConfig::default(),
        RATE,
    ));
    assert_eq!(r.dev.played(), expected);
    assert!(matches!(
        r.events[0],
        DeliveryEvent::OutputStarted { scripted: true, .. }
    ));
    r.out.stop(OutputEndReason::Stopped);
    r.until(false, output_ended);
    assert_eq!(r.synth.stats().starts, 2);
}

#[test]
fn a_hung_provider_times_out_then_fails_the_output_without_resurrection() {
    let gate = HangGate::new();
    let synth = ScriptedSynthesizer::new();
    synth.plan(vec![Fault::Hang(1, gate.clone())]);
    let mut r = rig_with(
        SpeechOutputConfig {
            chunk_timeout_ms: 100,
            progress_interval_ms: 0,
            ..SpeechOutputConfig::default()
        },
        synth,
        None,
    );
    r.deliver(intake(1, "this provider hangs after one chunk"))
        .unwrap();
    r.until(true, ended(id(1)));
    assert_eq!(
        r.outcome(id(1)),
        Some((
            DeliveryState::Failed,
            Some(codes::PROVIDER_TIMEOUT.to_owned())
        ))
    );
    // Still stuck after twice the timeout: the output fails (provider
    // hung) and ends; nothing is restarted.
    r.until(true, output_ended);
    let reason = r.events.iter().find_map(|e| match e {
        DeliveryEvent::OutputEnded { reason, .. } => Some(*reason),
        _ => None,
    });
    assert_eq!(reason, Some(OutputEndReason::Failed));
    let played = r.dev.played_frames();
    gate.release();
    assert!(r.out.deliver(intake(2, "x"), None).is_err());
    for _ in 0..20 {
        r.dev.play(160);
    }
    // Late chunks of the released job never play.
    assert!(r.dev.played_frames() <= played + 16_000 * 120 / 1_000);
    assert!(
        r.events
            .iter()
            .filter(|e| matches!(e, DeliveryEvent::Ended { .. }))
            .count()
            == 1
    );
}

#[test]
fn a_panicking_provider_fails_one_delivery_and_the_next_still_plays() {
    let synth = ScriptedSynthesizer::new();
    synth.plan(vec![Fault::Panic(0)]);
    let mut r = rig_with(
        SpeechOutputConfig {
            progress_interval_ms: 0,
            ..SpeechOutputConfig::default()
        },
        synth,
        None,
    );
    r.deliver(intake(1, "boom")).unwrap();
    r.deliver(intake(2, "after the panic")).unwrap();
    r.until(true, ended(id(2)));
    assert_eq!(r.outcome(id(1)).unwrap().0, DeliveryState::Failed);
    assert_eq!(r.outcome(id(2)).unwrap().0, DeliveryState::Completed);
    assert_eq!(r.synth.stats().instances, 2, "the instance was recreated");
}

#[test]
fn cancel_at_each_stage_is_terminal_on_the_threads() {
    let gate = HangGate::new();
    let synth = ScriptedSynthesizer::new();
    synth.plan(vec![Fault::Hang(0, gate.clone())]);
    let mut r = rig_with(
        SpeechOutputConfig {
            progress_interval_ms: 0,
            ..SpeechOutputConfig::default()
        },
        synth,
        None,
    );
    // Synthesis stage: the job is blocked in the adapter.
    r.deliver(intake(1, "blocked in synthesis")).unwrap();
    r.deliver(intake(2, "queued behind")).unwrap();
    let deadline = Instant::now() + WAIT;
    while gate.waiters() == 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    r.control(DeliveryControl::Cancel { delivery: id(1) })
        .unwrap();
    // Queue stage.
    r.control(DeliveryControl::Cancel { delivery: id(2) })
        .unwrap();
    gate.release();
    // Playback stage.
    r.deliver(intake(3, "playing then cancelled, long enough"))
        .unwrap();
    r.until(true, |ev| {
        ev.iter().any(
            |e| matches!(e, DeliveryEvent::PlaybackStarted { delivery, .. } if *delivery == id(3)),
        )
    });
    r.control(DeliveryControl::Cancel { delivery: id(3) })
        .unwrap();
    r.deliver(intake(4, "last")).unwrap();
    r.until(true, ended(id(4)));
    for d in [1, 2, 3] {
        assert_eq!(r.outcome(id(d)).unwrap().0, DeliveryState::Cancelled, "{d}");
    }
    assert_eq!(r.outcome(id(4)).unwrap().0, DeliveryState::Completed);
    // Neither 1 nor 2 ever played: the device heard part of 3, then 4.
    let last = ScriptedSynthesizer::render("last", &VoiceCreationConfig::default(), RATE);
    let played = r.dev.played();
    assert_eq!(&played[played.len() - last.len()..], &last[..]);
    let three = ScriptedSynthesizer::render(
        "playing then cancelled, long enough",
        &VoiceCreationConfig::default(),
        RATE,
    );
    assert_eq!(
        &played[..played.len() - last.len()],
        &three[..played.len() - last.len()]
    );
}

#[derive(Debug)]
struct Switch(std::sync::atomic::AtomicBool);

impl VoiceUseAuthorizer for Switch {
    fn authorize_voice_use(&self, _: &VoiceUse<'_>) -> PolicyDecision {
        self.recheck_voice_use(&VoiceUse {
            context: &ctx(),
            profile: None,
            mode: CreationMode::ProfileBased,
        })
    }
    fn recheck_voice_use(&self, _: &VoiceUse<'_>) -> PolicyDecision {
        if self.0.load(std::sync::atomic::Ordering::SeqCst) {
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

fn ctx() -> RequestContext {
    RequestContext {
        subject: SubjectRef::parse("subject-1").unwrap(),
        session: SessionId::from_uuid(uuid::Uuid::from_u128(2)),
        grant: VoiceGrantId::from_uuid(uuid::Uuid::from_u128(5)),
        purpose: PurposeRef::parse("speech.delivery").unwrap(),
        correlation: CorrelationId::from_uuid(uuid::Uuid::from_u128(6)),
    }
}

#[test]
fn a_failed_recheck_revokes_the_playing_and_queued_profile_deliveries() {
    let auth = Arc::new(Switch(std::sync::atomic::AtomicBool::new(true)));
    let mut r = rig_with(
        SpeechOutputConfig {
            progress_interval_ms: 0,
            ..SpeechOutputConfig::default()
        },
        ScriptedSynthesizer::new(),
        Some(auth.clone()),
    );
    let binding = VoicePolicyBinding {
        context: ctx(),
        profile: None,
        mode: CreationMode::ProfileBased,
    };
    let mut a = intake(1, "personal voice speaking for a while now");
    a.references_profile = true;
    let mut b = intake(2, "personal voice queued");
    b.references_profile = true;
    r.deliver_with(a, Some(binding.clone())).unwrap();
    r.deliver_with(b, Some(binding)).unwrap();
    r.deliver(intake(3, "preset voice")).unwrap();
    r.until(true, |ev| {
        ev.iter().any(
            |e| matches!(e, DeliveryEvent::PlaybackStarted { delivery, .. } if *delivery == id(1)),
        )
    });
    auth.0.store(false, std::sync::atomic::Ordering::SeqCst);
    // The device is held still, so delivery 1 cannot finish before the
    // periodic re-check notices the withdrawn authorization.
    r.until(false, ended(id(2)));
    r.until(true, ended(id(3)));
    assert_eq!(r.outcome(id(1)).unwrap().0, DeliveryState::Revoked);
    assert_eq!(r.outcome(id(2)).unwrap().0, DeliveryState::Revoked);
    assert_eq!(r.outcome(id(3)).unwrap().0, DeliveryState::Completed);
    assert!(r.events.iter().any(|e| matches!(
        e,
        DeliveryEvent::PolicyRevoked {
            cause: RevocationCause::Authorization,
            ..
        }
    )));
    // Revocation from the runtime (consent withdrawn) on an idle output
    // revokes nothing and emits nothing.
    r.out.revoke(
        RevocationScope::ProfileVoices,
        RevocationCause::VoiceProfileConsent,
    );
    r.out.stop(OutputEndReason::Stopped);
    r.until(false, output_ended);
    assert_eq!(
        r.events
            .iter()
            .filter(|e| matches!(e, DeliveryEvent::PolicyRevoked { .. }))
            .count(),
        2
    );
}

#[test]
fn a_dead_stream_fails_live_deliveries_and_ends_the_output() {
    let mut r = rig();
    r.deliver(intake(1, "the device disappears during this"))
        .unwrap();
    r.deliver(intake(2, "never heard")).unwrap();
    r.until(true, |ev| {
        ev.iter()
            .any(|e| matches!(e, DeliveryEvent::PlaybackStarted { .. }))
    });
    r.dev.close();
    r.until(true, output_ended);
    assert_eq!(
        r.outcome(id(1)),
        Some((
            DeliveryState::Failed,
            Some(codes::DEVICE_UNAVAILABLE.to_owned())
        ))
    );
    assert_eq!(r.outcome(id(2)).unwrap().0, DeliveryState::Failed);
    let reason = r.events.iter().find_map(|e| match e {
        DeliveryEvent::OutputEnded { reason, status, .. } => {
            Some((*reason, status.counters.failed))
        }
        _ => None,
    });
    assert_eq!(reason, Some((OutputEndReason::StreamEnded, 2)));
    // The handle refuses further work.
    assert!(r.out.deliver(intake(3, "x"), None).is_err());
}

#[test]
fn stop_cancels_everything_and_status_reports_real_capabilities() {
    let mut r = rig();
    r.deliver(intake(1, "one")).unwrap();
    let status = r.out.status().unwrap().blocking_recv().unwrap();
    assert!(!status.capabilities.replay && !status.capabilities.seek);
    assert!(status.scripted);
    assert_eq!(status.counters.accepted, 1);
    r.out.stop(OutputEndReason::SessionClosed);
    r.until(false, output_ended);
    assert_eq!(r.outcome(id(1)).unwrap().0, DeliveryState::Cancelled);
    let _ = MonotonicTime::from_nanos(0);
    let _ = SystemClock::new().monotonic();
}

#[test]
fn a_revocation_covers_a_request_waiting_in_the_same_batch() {
    // Audit F9-3. A profile request authorized before consent was
    // withdrawn can still be waiting in the inbox when the revocation
    // arrives (the driver was busy). It must not outlive the revocation.
    let auth = Arc::new(Switch(std::sync::atomic::AtomicBool::new(true)));
    let mut r = rig_events(
        SpeechOutputConfig {
            progress_interval_ms: 0,
            ..SpeechOutputConfig::default()
        },
        ScriptedSynthesizer::new(),
        Some(auth),
        1,
    );
    // `OutputStarted` fills the channel; the next event holds the driver
    // in its send until the test drains.
    r.deliver(intake(1, "busy")).unwrap();
    let binding = VoicePolicyBinding {
        context: ctx(),
        profile: None,
        mode: CreationMode::ProfileBased,
    };
    let mut b = intake(2, "a personal voice");
    b.references_profile = true;
    let reply = r.out.deliver(b, Some(binding)).unwrap();
    r.out.revoke(
        RevocationScope::ProfileVoices,
        RevocationCause::VoiceProfileConsent,
    );
    r.until(true, ended(id(2)));
    assert!(reply.blocking_recv().expect("reply").is_ok());
    assert_eq!(r.outcome(id(2)).unwrap().0, DeliveryState::Revoked);
    assert!(!r.events.iter().any(
        |e| matches!(e, DeliveryEvent::PlaybackStarted { delivery, .. } if *delivery == id(2))
    ));
    r.until(true, ended(id(1)));
    assert_eq!(r.outcome(id(1)).unwrap().0, DeliveryState::Completed);
    r.out.stop(OutputEndReason::Stopped);
    r.until(false, output_ended);
}
