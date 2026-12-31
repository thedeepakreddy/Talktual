//! Deterministic tests of the delivery controller (virtual clock, memory
//! output, chunks fed by the test). Evidence class: unit / scripted.

use ce_core::delivery::{
    AudioChunk, ChunkRejectReason, CompletedCorrection, DeliveryControl, DeliveryEvent,
    DeliveryMode, DeliveryState, InterruptDisposition, RevocationCause, SpeechOutputConfig,
    UtteranceRef, codes,
};
use ce_core::ids::{AudioStreamId, DeliveryId};
use ce_core::time::MonotonicTime;
use ce_core::voice::{CreationMode, VoiceCreationConfig};
use ce_delivery::{
    Action, ControllerSetup, DeliveryController, Intake, MemoryOutput, MemoryOutputControl,
    RevocationScope, ScriptedSynthesizer, SynthesisInput,
};

const RATE: u32 = 16_000;
const BLOCK: usize = 160; // 10 ms
const CHUNK: usize = 1_600; // 100 ms

fn id(n: u128) -> DeliveryId {
    DeliveryId::from_uuid(uuid::Uuid::from_u128(n))
}

fn t(ms: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(ms * 1_000_000)
}

struct Rig {
    c: DeliveryController,
    port: MemoryOutput,
    dev: MemoryOutputControl,
    now: u64,
    events: Vec<DeliveryEvent>,
    jobs: Vec<(DeliveryId, u64, u8)>,
    cancelled: Vec<(DeliveryId, u64)>,
}

fn config() -> SpeechOutputConfig {
    SpeechOutputConfig {
        lead_ms: 120,
        progress_interval_ms: 0,
        ..SpeechOutputConfig::default()
    }
}

impl Rig {
    fn new(config: SpeechOutputConfig) -> Self {
        Self::with_channels(config, 1)
    }

    fn with_channels(config: SpeechOutputConfig, out_ch: u16) -> Self {
        let (port, dev) = MemoryOutput::new(RATE, out_ch, BLOCK);
        Self {
            c: DeliveryController::new(ControllerSetup {
                stream: AudioStreamId::from_uuid(uuid::Uuid::from_u128(999)),
                config,
                sample_rate: RATE,
                output_channels: out_ch,
                synthesis_channels: 1,
                block_frames: BLOCK,
            }),
            port,
            dev,
            now: 0,
            events: Vec::new(),
            jobs: Vec::new(),
            cancelled: Vec::new(),
        }
    }

    fn drain(&mut self) {
        self.events.extend(self.c.take_events());
        for a in self.c.take_actions() {
            match a {
                Action::StartSynthesis {
                    delivery,
                    job,
                    attempt,
                    ..
                } => self.jobs.push((delivery, job, attempt)),
                Action::CancelSynthesis { delivery, job } => self.cancelled.push((delivery, job)),
            }
        }
    }

    fn intake(n: u128, text: &str) -> Intake {
        Intake {
            delivery: id(n),
            input: SynthesisInput {
                text: text.to_owned(),
                language: None,
                voice: VoiceCreationConfig::default(),
                mode: CreationMode::Parametric,
            },
            utterance: None,
            replaces: None,
            mode: DeliveryMode::Enqueue,
            deadline_ms: None,
            references_profile: false,
        }
    }

    fn accept(
        &mut self,
        intake: Intake,
    ) -> Result<ce_core::delivery::DeliveryReceipt, ce_core::CeError> {
        let r = self.c.accept(intake, t(self.now));
        self.drain();
        r
    }

    fn job_of(&self, d: DeliveryId) -> u64 {
        self.jobs
            .iter()
            .rev()
            .find(|(x, _, _)| *x == d)
            .map(|j| j.1)
            .expect("job started")
    }

    fn chunks(text: &str) -> Vec<AudioChunk> {
        ScriptedSynthesizer::render(text, &VoiceCreationConfig::default(), RATE)
            .chunks(CHUNK)
            .enumerate()
            .map(|(i, s)| AudioChunk {
                sequence: i as u32,
                sample_rate: RATE,
                channels: 1,
                samples: s.to_vec(),
            })
            .collect()
    }

    /// Feed every chunk of `text` for `d`, then end synthesis.
    fn synthesize(&mut self, d: DeliveryId, text: &str) {
        let job = self.job_of(d);
        for c in Self::chunks(text) {
            self.c.on_chunk(d, job, c, t(self.now));
        }
        self.c.on_synthesis_end(d, job, Ok(()), t(self.now));
        self.drain();
    }

    fn tick(&mut self) {
        self.c
            .tick(t(self.now), &mut self.port)
            .expect("output open");
        self.drain();
    }

    /// Device plays `frames`, clock advances by the same, then tick.
    fn play(&mut self, frames: u64) {
        self.dev.play(frames);
        self.now += frames * 1_000 / u64::from(RATE);
        self.tick();
    }

    fn run_until_ended(&mut self, d: DeliveryId) {
        for _ in 0..10_000 {
            if !self.ended(d).is_empty() {
                return;
            }
            self.play(BLOCK as u64);
        }
        panic!("{d} did not end");
    }

    fn run_until_idle(&mut self) {
        for _ in 0..10_000 {
            if self.c.is_idle() {
                return;
            }
            self.play(BLOCK as u64);
        }
        panic!("did not become idle");
    }

    fn ended(&self, d: DeliveryId) -> Vec<&DeliveryEvent> {
        self.events
            .iter()
            .filter(|e| matches!(e, DeliveryEvent::Ended { delivery, .. } if *delivery == d))
            .collect()
    }

    fn outcome(&self, d: DeliveryId) -> DeliveryState {
        let e = self.ended(d);
        assert_eq!(e.len(), 1, "exactly one Ended for {d}: {e:?}");
        match e[0] {
            DeliveryEvent::Ended { outcome, .. } => *outcome,
            _ => unreachable!(),
        }
    }

    fn error_code(&self, d: DeliveryId) -> Option<String> {
        match self.ended(d).first() {
            Some(DeliveryEvent::Ended { error, .. }) => error.as_ref().map(|e| e.code.clone()),
            _ => None,
        }
    }
}

fn render(text: &str) -> Vec<f32> {
    ScriptedSynthesizer::render(text, &VoiceCreationConfig::default(), RATE)
}

#[test]
fn a_delivery_plays_in_order_and_completes_only_after_the_device_played_it() {
    let mut r = Rig::new(config());
    let rec = r.accept(Rig::intake(1, "hello there")).unwrap();
    assert_eq!(rec.position, 0);
    r.synthesize(id(1), "hello there");
    r.tick();
    // Written but not played: not completed.
    assert!(r.ended(id(1)).is_empty());
    assert!(r.dev.pending_frames() > 0);
    r.run_until_idle();
    assert_eq!(r.outcome(id(1)), DeliveryState::Completed);
    assert_eq!(r.dev.played(), render("hello there"));
    let started = r
        .events
        .iter()
        .position(|e| matches!(e, DeliveryEvent::PlaybackStarted { .. }))
        .unwrap();
    let ended = r
        .events
        .iter()
        .position(|e| matches!(e, DeliveryEvent::Ended { .. }))
        .unwrap();
    assert!(started < ended);
    assert_eq!(r.c.counters().completed, 1);
}

#[test]
fn pacing_keeps_at_most_the_lead_ahead_of_the_device() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "a fairly long sentence to speak"))
        .unwrap();
    r.synthesize(id(1), "a fairly long sentence to speak");
    let lead = u64::from(RATE) * 120 / 1_000;
    for _ in 0..200 {
        r.tick();
        assert!(
            r.c.outstanding_frames() <= lead,
            "{}",
            r.c.outstanding_frames()
        );
        assert!(r.dev.pending_frames() <= lead);
        r.play(BLOCK as u64);
    }
}

#[test]
fn reordered_chunks_play_in_sequence_and_duplicates_are_rejected() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "reorder me please")).unwrap();
    let job = r.job_of(id(1));
    let mut chunks = Rig::chunks("reorder me please");
    chunks.swap(1, 2);
    let dup = chunks[0].clone();
    for c in chunks {
        r.c.on_chunk(id(1), job, c, t(0));
    }
    r.c.on_chunk(id(1), job, dup, t(0));
    r.c.on_synthesis_end(id(1), job, Ok(()), t(0));
    r.drain();
    r.run_until_idle();
    assert_eq!(r.outcome(id(1)), DeliveryState::Completed);
    assert_eq!(r.dev.played(), render("reorder me please"));
    assert!(r.events.iter().any(|e| matches!(
        e,
        DeliveryEvent::ChunkRejected {
            reason: ChunkRejectReason::Duplicate,
            ..
        }
    )));
}

#[test]
fn a_gap_fails_the_delivery_and_no_fabricated_completion_follows() {
    let mut cfg = config();
    cfg.reorder_window = 1;
    let mut r = Rig::new(cfg);
    r.accept(Rig::intake(1, "this one has a gap in it"))
        .unwrap();
    let job = r.job_of(id(1));
    let chunks = Rig::chunks("this one has a gap in it");
    r.c.on_chunk(id(1), job, chunks[0].clone(), t(0));
    r.c.on_chunk(id(1), job, chunks[3].clone(), t(0)); // beyond window 1
    r.drain();
    assert_eq!(r.outcome(id(1)), DeliveryState::Failed);
    assert_eq!(r.error_code(id(1)).as_deref(), Some(codes::MALFORMED_CHUNK));
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, DeliveryEvent::ChunkGap { expected: 1, .. }))
    );
    assert!(r.cancelled.contains(&(id(1), job)));
    // A gap at the end (held chunk, synthesis ended) also fails.
    let mut r = Rig::new(config());
    r.accept(Rig::intake(2, "another gap here")).unwrap();
    let job = r.job_of(id(2));
    let chunks = Rig::chunks("another gap here");
    r.c.on_chunk(id(2), job, chunks[0].clone(), t(0));
    r.c.on_chunk(id(2), job, chunks[2].clone(), t(0));
    r.c.on_synthesis_end(id(2), job, Ok(()), t(0));
    r.drain();
    assert_eq!(r.outcome(id(2)), DeliveryState::Failed);
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, DeliveryEvent::ChunkGap { received: None, .. }))
    );
}

#[test]
fn malformed_and_mismatched_chunks_fail_the_delivery() {
    for bad in ["nan", "rate", "oversize"] {
        let mut r = Rig::new(config());
        r.accept(Rig::intake(1, "bad chunk")).unwrap();
        let job = r.job_of(id(1));
        let mut c = Rig::chunks("bad chunk").remove(0);
        match bad {
            "nan" => c.samples[3] = f32::NAN,
            "rate" => c.sample_rate = 24_000,
            _ => c.samples = vec![0.0; RATE as usize * 2],
        }
        r.c.on_chunk(id(1), job, c, t(0));
        r.drain();
        assert_eq!(r.outcome(id(1)), DeliveryState::Failed, "{bad}");
        assert_eq!(r.error_code(id(1)).as_deref(), Some(codes::MALFORMED_CHUNK));
        assert_eq!(r.c.counters().chunks_rejected, 1);
    }
}

#[test]
fn a_full_queue_rejects_explicitly_and_bounds_hold() {
    let mut cfg = config();
    cfg.max_queued = 2;
    let mut r = Rig::new(cfg);
    r.accept(Rig::intake(1, "one")).unwrap();
    r.accept(Rig::intake(2, "two")).unwrap();
    let e = r.accept(Rig::intake(3, "three")).unwrap_err();
    assert_eq!(e.code(), codes::QUEUE_FULL);
    assert!(
        r.events.iter().any(
            |e| matches!(e, DeliveryEvent::Rejected { code, .. } if code == codes::QUEUE_FULL)
        )
    );
    assert_eq!(r.c.counters().rejected, 1);
    assert!(r.ended(id(3)).is_empty());
    // Once the first starts playing, the queue has room again.
    r.synthesize(id(1), "one");
    r.tick();
    r.accept(Rig::intake(3, "three")).unwrap();
}

#[test]
fn cancel_during_synthesis_stops_the_job_and_late_chunks_are_stale() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "cancel me early")).unwrap();
    let job = r.job_of(id(1));
    r.c.control(&DeliveryControl::Cancel { delivery: id(1) }, t(0))
        .unwrap();
    r.drain();
    assert_eq!(r.outcome(id(1)), DeliveryState::Cancelled);
    assert!(r.cancelled.contains(&(id(1), job)));
    for c in Rig::chunks("cancel me early") {
        r.c.on_chunk(id(1), job, c, t(0));
    }
    r.c.on_synthesis_end(id(1), job, Ok(()), t(0));
    r.tick();
    assert_eq!(r.dev.writes(), 0);
    assert!(r.c.counters().chunks_stale > 0);
    assert_eq!(r.ended(id(1)).len(), 1);
    // Cancelling again is stale, an unknown id is not found.
    let e =
        r.c.control(&DeliveryControl::Cancel { delivery: id(1) }, t(0))
            .unwrap_err();
    assert_eq!(e.code(), codes::STALE);
    let e =
        r.c.control(&DeliveryControl::Cancel { delivery: id(77) }, t(0))
            .unwrap_err();
    assert_eq!(e.code(), codes::NOT_FOUND);
}

#[test]
fn cancel_while_queued_never_plays_and_the_current_continues() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "first one")).unwrap();
    r.accept(Rig::intake(2, "second one")).unwrap();
    r.synthesize(id(1), "first one");
    r.tick();
    r.c.control(&DeliveryControl::Cancel { delivery: id(2) }, t(r.now))
        .unwrap();
    r.drain();
    r.run_until_idle();
    assert_eq!(r.outcome(id(1)), DeliveryState::Completed);
    assert_eq!(r.outcome(id(2)), DeliveryState::Cancelled);
    assert_eq!(r.dev.played(), render("first one"));
}

#[test]
fn cancel_during_playback_leaves_a_bounded_residual_and_the_next_follows() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "a long first delivery that is cut"))
        .unwrap();
    r.accept(Rig::intake(2, "next")).unwrap();
    r.synthesize(id(1), "a long first delivery that is cut");
    r.play(0);
    r.play(800);
    let played_before = r.dev.played_frames();
    let outstanding = r.c.outstanding_frames();
    r.c.control(&DeliveryControl::Cancel { delivery: id(1) }, t(r.now))
        .unwrap();
    r.drain();
    let lead = u64::from(RATE) * 120 / 1_000;
    match r.ended(id(1))[0] {
        DeliveryEvent::Ended {
            outcome,
            residual_ms,
            ..
        } => {
            assert_eq!(*outcome, DeliveryState::Cancelled);
            assert_eq!(*residual_ms, outstanding * 1_000 / u64::from(RATE));
            assert!(outstanding <= lead);
        }
        _ => unreachable!(),
    }
    r.synthesize(id(2), "next");
    r.run_until_idle();
    assert_eq!(r.outcome(id(2)), DeliveryState::Completed);
    // Played: what was played, the residual, then the next delivery.
    let played = r.dev.played();
    let first = render("a long first delivery that is cut");
    let cut = (played_before + outstanding) as usize;
    assert_eq!(&played[..cut], &first[..cut]);
    assert_eq!(&played[cut..], &render("next")[..]);
}

#[test]
fn interrupt_dispositions_are_deterministic() {
    for disposition in [
        InterruptDisposition::KeepQueued,
        InterruptDisposition::DiscardQueued,
    ] {
        let mut cfg = config();
        cfg.interrupt_disposition = disposition;
        let mut r = Rig::new(cfg);
        r.accept(Rig::intake(1, "current one")).unwrap();
        r.accept(Rig::intake(2, "queued one")).unwrap();
        r.accept(Rig::intake(3, "queued two")).unwrap();
        r.synthesize(id(1), "current one");
        r.play(0);
        r.c.control(&DeliveryControl::Interrupt, t(r.now)).unwrap();
        r.drain();
        assert_eq!(r.outcome(id(1)), DeliveryState::Interrupted);
        match disposition {
            InterruptDisposition::KeepQueued => {
                assert!(r.ended(id(2)).is_empty());
                assert_eq!(
                    r.c.queued().iter().map(|d| d.delivery).collect::<Vec<_>>(),
                    vec![id(2), id(3)]
                );
            }
            InterruptDisposition::DiscardQueued => {
                assert_eq!(r.outcome(id(2)), DeliveryState::Cancelled);
                assert_eq!(r.outcome(id(3)), DeliveryState::Cancelled);
                // Cancelled in queue order.
                let order: Vec<DeliveryId> = r
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        DeliveryEvent::Ended { delivery, .. } => Some(*delivery),
                        _ => None,
                    })
                    .collect();
                assert_eq!(order, vec![id(1), id(2), id(3)]);
            }
        }
    }
}

#[test]
fn an_interrupting_request_cuts_the_current_and_plays_first() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "talking now")).unwrap();
    r.accept(Rig::intake(2, "later")).unwrap();
    r.synthesize(id(1), "talking now");
    r.play(0);
    let mut urgent = Rig::intake(3, "urgent");
    urgent.mode = DeliveryMode::Interrupt;
    let rec = r.accept(urgent).unwrap();
    assert_eq!(rec.position, 0);
    assert_eq!(r.outcome(id(1)), DeliveryState::Interrupted);
    assert_eq!(
        r.c.queued().iter().map(|d| d.delivery).collect::<Vec<_>>(),
        vec![id(3), id(2)]
    );
}

#[test]
fn a_correction_supersedes_and_plays_at_most_once() {
    let mut r = Rig::new(config());
    let mut v1 = Rig::intake(1, "version one");
    v1.utterance = Some(UtteranceRef {
        key: "u1".into(),
        revision: 1,
    });
    r.accept(v1).unwrap();
    r.accept(Rig::intake(9, "unrelated")).unwrap();
    r.synthesize(id(1), "version one");
    r.play(0);
    let mut v2 = Rig::intake(2, "version two");
    v2.utterance = Some(UtteranceRef {
        key: "u1".into(),
        revision: 2,
    });
    let rec = r.accept(v2).unwrap();
    assert_eq!(rec.superseded, vec![id(1)]);
    assert_eq!(rec.position, 0);
    assert_eq!(r.outcome(id(1)), DeliveryState::Superseded);
    // The same revision again (a duplicate correction) and an older one
    // are stale: the correction plays at most once.
    for rev in [2, 1] {
        let mut dup = Rig::intake(10 + u128::from(rev), "version two");
        dup.utterance = Some(UtteranceRef {
            key: "u1".into(),
            revision: rev,
        });
        assert_eq!(r.accept(dup).unwrap_err().code(), codes::STALE);
    }
    // Unrelated output is not flushed.
    assert!(r.ended(id(9)).is_empty());
    // The correction synthesizes first: the job of the delivery behind it
    // was preempted.
    assert_eq!(r.c.active_job().map(|j| j.0), Some(id(2)));
    assert_eq!(r.c.counters().synthesis_preemptions, 1);
    r.synthesize(id(2), "version two");
    r.run_until_ended(id(2));
    assert_eq!(r.outcome(id(2)), DeliveryState::Completed);
    // The preempted delivery restarts from scratch and plays once, whole.
    assert_eq!(r.c.active_job().map(|j| j.0), Some(id(9)));
    r.synthesize(id(9), "unrelated");
    r.run_until_idle();
    assert_eq!(r.outcome(id(9)), DeliveryState::Completed);
    let played = r.dev.played();
    let tail = render("unrelated");
    assert_eq!(&played[played.len() - tail.len()..], &tail[..]);
}

#[test]
fn correcting_a_completed_delivery_follows_the_configured_policy() {
    for policy in [CompletedCorrection::Play, CompletedCorrection::Drop] {
        let mut cfg = config();
        cfg.completed_correction = policy;
        let mut r = Rig::new(cfg);
        let mut v1 = Rig::intake(1, "done");
        v1.utterance = Some(UtteranceRef {
            key: "k".into(),
            revision: 1,
        });
        r.accept(v1).unwrap();
        r.synthesize(id(1), "done");
        r.run_until_idle();
        assert_eq!(r.outcome(id(1)), DeliveryState::Completed);
        let mut v2 = Rig::intake(2, "fixed");
        v2.utterance = Some(UtteranceRef {
            key: "k".into(),
            revision: 2,
        });
        let mut v3 = Rig::intake(3, "fixed explicitly");
        v3.replaces = Some(id(1));
        match policy {
            CompletedCorrection::Play => {
                assert!(r.accept(v2).unwrap().superseded.is_empty());
                assert!(r.accept(v3).is_ok());
            }
            CompletedCorrection::Drop => {
                assert_eq!(r.accept(v2).unwrap_err().code(), codes::STALE);
                assert_eq!(r.accept(v3).unwrap_err().code(), codes::STALE);
            }
        }
    }
    let mut r = Rig::new(config());
    let mut unknown = Rig::intake(5, "x");
    unknown.replaces = Some(id(404));
    assert_eq!(r.accept(unknown).unwrap_err().code(), codes::NOT_FOUND);
}

#[test]
fn pause_keeps_the_cursor_and_resume_continues_exactly() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "pause in the middle of this"))
        .unwrap();
    // Pausing a delivery that has not started is illegal.
    let e = r.c.control(&DeliveryControl::Pause, t(0)).unwrap_err();
    assert_eq!(e.code(), codes::ILLEGAL_TRANSITION);
    r.synthesize(id(1), "pause in the middle of this");
    r.play(0);
    r.play(1_000);
    r.c.control(&DeliveryControl::Pause, t(r.now)).unwrap();
    let writes = r.dev.writes();
    // Only the residual plays out; nothing new is written while paused.
    for _ in 0..50 {
        r.play(BLOCK as u64);
    }
    assert_eq!(r.dev.writes(), writes);
    assert_eq!(r.dev.pending_frames(), 0);
    r.c.control(&DeliveryControl::Resume, t(r.now)).unwrap();
    let e = r.c.control(&DeliveryControl::Resume, t(r.now)).unwrap_err();
    assert_eq!(e.code(), codes::ILLEGAL_TRANSITION);
    r.run_until_idle();
    assert_eq!(r.outcome(id(1)), DeliveryState::Completed);
    assert_eq!(r.dev.played(), render("pause in the middle of this"));
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, DeliveryEvent::PlaybackPaused { .. }))
    );
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, DeliveryEvent::PlaybackResumed { .. }))
    );
}

#[test]
fn skip_ends_the_current_only_and_replay_is_unsupported() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "skip me")).unwrap();
    r.accept(Rig::intake(2, "keep me")).unwrap();
    r.synthesize(id(1), "skip me");
    r.play(0);
    r.c.control(&DeliveryControl::Skip, t(r.now)).unwrap();
    r.drain();
    assert_eq!(r.outcome(id(1)), DeliveryState::Skipped);
    assert!(r.ended(id(2)).is_empty());
    let e =
        r.c.control(&DeliveryControl::Replay { delivery: id(1) }, t(r.now))
            .unwrap_err();
    assert_eq!(e.code(), codes::CONTROL_UNSUPPORTED);
}

#[test]
fn a_pending_delivery_expires_at_its_deadline_but_a_playing_one_does_not() {
    let mut r = Rig::new(config());
    let mut a = Rig::intake(1, "starts in time");
    a.deadline_ms = Some(100);
    let mut b = Rig::intake(2, "never starts in time");
    b.deadline_ms = Some(200);
    r.accept(a).unwrap();
    r.accept(b).unwrap();
    r.synthesize(id(1), "starts in time");
    r.tick();
    r.now = 250;
    r.tick();
    assert_eq!(r.outcome(id(2)), DeliveryState::Expired);
    assert_eq!(
        r.error_code(id(2)).as_deref(),
        Some(codes::DEADLINE_EXCEEDED)
    );
    assert!(r.ended(id(1)).is_empty());
    r.run_until_idle();
    assert_eq!(r.outcome(id(1)), DeliveryState::Completed);
}

#[test]
fn provider_failures_retry_only_before_the_first_chunk_then_fail() {
    let mut cfg = config();
    cfg.max_synthesis_attempts = 2;
    let mut r = Rig::new(cfg);
    r.accept(Rig::intake(1, "retry me")).unwrap();
    let job1 = r.job_of(id(1));
    let boom = || ce_core::CeError::new(ce_core::ErrorCategory::Provider, "x.failed", "failed");
    r.c.on_synthesis_end(id(1), job1, Err(boom()), t(0));
    r.drain();
    let job2 = r.job_of(id(1));
    assert!(job2 > job1);
    assert_eq!(r.jobs.last().unwrap().2, 2);
    assert_eq!(r.c.counters().synthesis_retries, 1);
    // A late chunk of the first job is stale.
    r.c.on_chunk(id(1), job1, Rig::chunks("retry me").remove(0), t(0));
    assert_eq!(r.c.counters().chunks_stale, 1);
    // After a chunk was accepted, a failure is terminal.
    r.c.on_chunk(id(1), job2, Rig::chunks("retry me").remove(0), t(0));
    r.c.on_synthesis_end(id(1), job2, Err(boom()), t(0));
    r.drain();
    assert_eq!(r.outcome(id(1)), DeliveryState::Failed);
    assert_eq!(r.error_code(id(1)).as_deref(), Some(codes::PROVIDER_FAILED));
}

#[test]
fn a_silent_provider_times_out_and_backpressure_is_not_a_timeout() {
    let mut cfg = config();
    cfg.chunk_timeout_ms = 500;
    cfg.max_buffered_ms = 200;
    let mut r = Rig::new(cfg);
    r.accept(Rig::intake(1, "timeout")).unwrap();
    let job = r.job_of(id(1));
    r.now = 600;
    r.tick();
    assert_eq!(r.outcome(id(1)), DeliveryState::Failed);
    assert_eq!(
        r.error_code(id(1)).as_deref(),
        Some(codes::PROVIDER_TIMEOUT)
    );
    assert!(r.cancelled.contains(&(id(1), job)));

    // Backpressure: the buffer is full, the provider waits on us.
    let mut r = Rig::new({
        let mut c = config();
        c.chunk_timeout_ms = 500;
        c.max_buffered_ms = 200;
        c
    });
    r.accept(Rig::intake(2, "a long text that fills the small buffer"))
        .unwrap();
    let job = r.job_of(id(2));
    let chunks = Rig::chunks("a long text that fills the small buffer");
    for c in chunks.into_iter().take(3) {
        if r.c.accepts_chunk() {
            r.c.on_chunk(id(2), job, c, t(0));
        }
    }
    assert!(!r.c.accepts_chunk());
    r.now = 2_000;
    r.c.tick(t(r.now), &mut r.port).unwrap();
    r.drain();
    // Not timed out: still live.
    assert!(r.ended(id(2)).is_empty());
}

#[test]
fn revocation_ends_queued_and_current_profile_deliveries_only() {
    let mut r = Rig::new(config());
    let mut p1 = Rig::intake(1, "profile voice playing");
    p1.references_profile = true;
    let mut p2 = Rig::intake(2, "profile voice queued");
    p2.references_profile = true;
    r.accept(p1).unwrap();
    r.accept(Rig::intake(3, "preset voice")).unwrap();
    r.accept(p2).unwrap();
    r.synthesize(id(1), "profile voice playing");
    r.play(0);
    let writes = r.dev.writes();
    let n = r.c.revoke(
        RevocationScope::ProfileVoices,
        RevocationCause::VoiceProfileConsent,
        t(r.now),
    );
    r.drain();
    assert_eq!(n, 2);
    assert_eq!(r.outcome(id(1)), DeliveryState::Revoked);
    assert_eq!(r.outcome(id(2)), DeliveryState::Revoked);
    assert_eq!(r.error_code(id(1)).as_deref(), Some(codes::POLICY_DENIED));
    assert!(r.ended(id(3)).is_empty());
    assert!(r.events.iter().any(|e| matches!(
        e,
        DeliveryEvent::PolicyRevoked {
            affected: 2,
            cause: RevocationCause::VoiceProfileConsent,
            ..
        }
    )));
    // Nothing of the revoked deliveries is written after the revocation.
    r.synthesize(id(3), "preset voice");
    r.run_until_idle();
    let first = render("profile voice playing");
    let played = r.dev.played();
    let cut = played.len() - render("preset voice").len();
    assert!(cut <= first.len());
    assert_eq!(&played[cut..], &render("preset voice")[..]);
    assert!(r.dev.writes() > writes);
}

#[test]
fn ending_the_output_ends_everything_once_and_refuses_more() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "one")).unwrap();
    r.accept(Rig::intake(2, "two")).unwrap();
    r.c.end_output(DeliveryState::Cancelled, None, t(0));
    r.drain();
    assert_eq!(r.outcome(id(1)), DeliveryState::Cancelled);
    assert_eq!(r.outcome(id(2)), DeliveryState::Cancelled);
    assert_eq!(
        r.accept(Rig::intake(3, "three")).unwrap_err().code(),
        codes::OUTPUT_ENDED
    );
    assert_eq!(
        r.c.control(&DeliveryControl::Pause, t(0))
            .unwrap_err()
            .code(),
        codes::OUTPUT_ENDED
    );
}

#[test]
fn a_dead_output_stream_is_reported_and_mono_is_upmixed() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "x")).unwrap();
    r.synthesize(id(1), "x");
    r.dev.close();
    assert!(r.c.tick(t(0), &mut r.port).is_err());
    // Stereo output: every mono sample is duplicated.
    let mut s = Rig::with_channels(config(), 2);
    s.accept(Rig::intake(1, "st")).unwrap();
    s.synthesize(id(1), "st");
    s.run_until_idle();
    let mono = render("st");
    let played = s.dev.played();
    assert_eq!(played.len(), mono.len() * 2);
    assert!(
        mono.iter()
            .enumerate()
            .all(|(i, v)| played[2 * i] == *v && played[2 * i + 1] == *v)
    );
}

#[test]
fn starvation_is_reported_once_per_episode() {
    let mut r = Rig::new(config());
    r.accept(Rig::intake(1, "slow provider")).unwrap();
    let job = r.job_of(id(1));
    let chunks = Rig::chunks("slow provider");
    r.c.on_chunk(id(1), job, chunks[0].clone(), t(0));
    r.drain();
    r.tick();
    for _ in 0..30 {
        r.play(BLOCK as u64);
    }
    let starved = r
        .events
        .iter()
        .filter(|e| matches!(e, DeliveryEvent::OutputStarved { .. }))
        .count();
    assert_eq!(starved, 1);
    assert!(r.c.counters().starved_ticks > 1);
}

/// A deterministic pseudo-random sequence of intakes, controls, chunks,
/// revocations and device progress: every accepted delivery ends exactly
/// once, nothing ends that was not accepted, and the outstanding audio
/// never exceeds the lead.
#[test]
fn exactly_one_terminal_event_per_accepted_delivery_under_random_operations() {
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut cfg = config();
    cfg.max_queued = 4;
    let mut r = Rig::new(cfg);
    let lead = u64::from(RATE) * 120 / 1_000;
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    let mut sent: std::collections::BTreeMap<DeliveryId, usize> = Default::default();
    for step in 0..3_000u128 {
        match next(10) {
            0 | 1 => {
                let mut i = Rig::intake(1_000 + step, "abc def");
                i.references_profile = next(2) == 0;
                if next(4) == 0 {
                    i.mode = DeliveryMode::Interrupt;
                }
                if next(3) == 0 {
                    i.utterance = Some(UtteranceRef {
                        key: format!("k{}", next(3)),
                        revision: next(5) as u32,
                    });
                }
                match r.accept(i) {
                    Ok(_) => accepted.push(id(1_000 + step)),
                    Err(_) => rejected.push(id(1_000 + step)),
                }
            }
            2 => {
                let control = match next(6) {
                    0 => DeliveryControl::Pause,
                    1 => DeliveryControl::Resume,
                    2 => DeliveryControl::Skip,
                    3 => DeliveryControl::Interrupt,
                    4 if !accepted.is_empty() => DeliveryControl::Cancel {
                        delivery: accepted[next(accepted.len() as u64) as usize],
                    },
                    _ => DeliveryControl::CancelAll,
                };
                let _ = r.c.control(&control, t(r.now));
                r.drain();
            }
            3 | 4 => {
                // Feed the next chunk of the active job.
                if let Some((d, job)) = r.c.active_job() {
                    let chunks = Rig::chunks("abc def");
                    let k = sent.entry(d).or_default();
                    if *k < chunks.len() {
                        if r.c.accepts_chunk() {
                            r.c.on_chunk(d, job, chunks[*k].clone(), t(r.now));
                            *k += 1;
                        }
                    } else {
                        r.c.on_synthesis_end(d, job, Ok(()), t(r.now));
                    }
                    r.drain();
                }
            }
            5 => {
                if next(8) == 0 {
                    r.c.revoke(
                        RevocationScope::ProfileVoices,
                        RevocationCause::Authorization,
                        t(r.now),
                    );
                    r.drain();
                }
            }
            _ => r.play(next(400)),
        }
        assert!(r.c.outstanding_frames() <= lead);
    }
    r.c.end_output(DeliveryState::Cancelled, None, t(r.now));
    r.drain();
    for d in &accepted {
        assert_eq!(r.ended(*d).len(), 1, "{d}");
    }
    for d in &rejected {
        assert!(r.ended(*d).is_empty(), "{d}");
    }
    let ended = r
        .events
        .iter()
        .filter(|e| matches!(e, DeliveryEvent::Ended { .. }))
        .count();
    assert_eq!(ended, accepted.len());
}

#[test]
fn a_writer_with_earlier_audio_paces_and_completes_from_its_own_position() {
    // Audit F9-1. A host may play other audio through the writer before it
    // moves it into a speech output: 3 200 frames written, 1 600 already
    // played and 1 600 still queued. Speech must queue behind that audio,
    // stay within the lead, and complete only once its own frames played.
    let mut r = Rig::new(config());
    use ce_delivery::OutputPort;
    r.port.write(vec![0.25; 3_200]).expect("host write");
    r.dev.play(1_600);
    let lead = u64::from(RATE) * 120 / 1_000;
    r.accept(Rig::intake(1, "after the chime")).unwrap();
    r.synthesize(id(1), "after the chime");
    let speech = render("after the chime");
    for _ in 0..10_000 {
        r.tick();
        assert!(
            r.dev.pending_frames() <= lead,
            "device queue {} exceeds the lead {lead}",
            r.dev.pending_frames()
        );
        if !r.ended(id(1)).is_empty() {
            break;
        }
        r.play(BLOCK as u64);
    }
    assert_eq!(r.outcome(id(1)), DeliveryState::Completed);
    assert_eq!(r.dev.pending_frames(), 0, "completed before it was played");
    let played = r.dev.played();
    assert_eq!(&played[3_200..], &speech[..]);
    match r.ended(id(1))[0] {
        DeliveryEvent::Ended { played_ms, .. } => {
            assert_eq!(*played_ms, speech.len() as u64 * 1_000 / u64::from(RATE));
        }
        _ => unreachable!(),
    }
}
