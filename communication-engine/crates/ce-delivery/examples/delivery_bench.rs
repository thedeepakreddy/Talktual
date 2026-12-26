//! Phase 9 synthetic measurements (not a real-time or hardware claim).
//!
//! * **Controller overhead**: wall time of one `DeliveryController::tick`
//!   on a virtual clock, with 1, 8 and 64 queued deliveries.
//! * **Output threads**: the supervised driver and synthesis threads with
//!   the scripted synthesizer (test tones, not speech) and the memory
//!   output, whose "device" this program plays at real-time pace: request
//!   acceptance and control round trips, queue wait, first-chunk latency,
//!   and the residual audio after an interrupt (bounded by `lead_ms` plus
//!   one block).
//!
//! Run: `cargo run --release -p ce-delivery --example delivery_bench`.
//! Numbers depend on the machine; they are measurements of this code on
//! this machine, nothing more.

#![allow(clippy::print_stdout)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ce_core::delivery::{
    AudioChunk, DeliveryControl, DeliveryEvent, DeliveryMode, DeliveryState, OutputEndReason,
    PauseSupport, SpeechOutputConfig,
};
use ce_core::ids::{AudioStreamId, DeliveryId, SessionId};
use ce_core::orchestration::LatencyMetric;
use ce_core::time::{MonotonicTime, SystemClock};
use ce_core::voice::{CreationMode, VoiceCreationConfig};
use ce_delivery::worker::{OutputSpec, spawn_output};
use ce_delivery::{
    Action, ControllerSetup, DeliveryController, Intake, MemoryOutput, ScriptedSynthesizer,
    SynthesisInput,
};
use tokio::sync::mpsc;

const RATE: u32 = 16_000;
const BLOCK: usize = 160;

fn id(n: u128) -> DeliveryId {
    DeliveryId::from_uuid(uuid::Uuid::from_u128(n))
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

fn percentile(mut v: Vec<f64>, p: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i]
}

/// Controller tick cost with `queued` deliveries waiting.
fn controller_overhead(queued: u16) -> (f64, f64) {
    let (mut port, dev) = MemoryOutput::new(RATE, 1, BLOCK);
    let mut c = DeliveryController::new(ControllerSetup {
        stream: AudioStreamId::from_uuid(uuid::Uuid::from_u128(1)),
        config: SpeechOutputConfig {
            max_queued: queued.max(1),
            progress_interval_ms: 250,
            ..SpeechOutputConfig::default()
        },
        sample_rate: RATE,
        output_channels: 1,
        synthesis_channels: 1,
        block_frames: BLOCK,
    });
    let t = |ms: u64| MonotonicTime::from_nanos(ms * 1_000_000);
    let text = "a sentence long enough to keep the output busy for a while";
    let samples = ScriptedSynthesizer::render(text, &VoiceCreationConfig::default(), RATE);
    for n in 0..u128::from(queued) {
        c.accept(intake(n + 1, text), t(0)).expect("accepted");
    }
    let mut samples_ns = Vec::new();
    let mut now = 0;
    for _ in 0..4_000 {
        // Feed the job the controller asked for (head of the queue).
        for a in c.take_actions() {
            if let Action::StartSynthesis { delivery, job, .. } = a {
                for (i, s) in samples.chunks(1_600).enumerate() {
                    c.on_chunk(
                        delivery,
                        job,
                        AudioChunk {
                            sequence: i as u32,
                            sample_rate: RATE,
                            channels: 1,
                            samples: s.to_vec(),
                        },
                        t(now),
                    );
                }
                c.on_synthesis_end(delivery, job, Ok(()), t(now));
            }
        }
        let start = Instant::now();
        c.tick(t(now), &mut port).expect("tick");
        samples_ns.push(start.elapsed().as_nanos() as f64);
        let _ = c.take_events();
        dev.play(80);
        now += 5;
    }
    (
        percentile(samples_ns.clone(), 0.5),
        percentile(samples_ns, 0.99),
    )
}

fn threads() {
    let (port, dev) = MemoryOutput::new(RATE, 1, BLOCK);
    let (tx, mut rx) = mpsc::channel(4096);
    let config = SpeechOutputConfig {
        lead_ms: 120,
        progress_interval_ms: 0,
        ..SpeechOutputConfig::default()
    };
    let out = spawn_output(OutputSpec {
        stream: AudioStreamId::from_uuid(uuid::Uuid::from_u128(1)),
        session: SessionId::from_uuid(uuid::Uuid::from_u128(2)),
        config: config.clone(),
        synthesizer: Arc::new(ScriptedSynthesizer::new()),
        authorizer: None,
        clock: Arc::new(SystemClock::new()),
        port: Box::new(port),
        events: tx,
    })
    .expect("spawn");
    // The "device": plays 10 ms every 10 ms of wall time.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let device = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                dev.play(BLOCK as u64);
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let wait_ended = |rx: &mut mpsc::Receiver<DeliveryEvent>, d: DeliveryId| loop {
        match rx.blocking_recv().expect("events") {
            DeliveryEvent::Ended {
                delivery,
                outcome,
                residual_ms,
                ..
            } if delivery == d => return (outcome, residual_ms),
            _ => {}
        }
    };
    let mut accept_us = Vec::new();
    let mut control_us = Vec::new();
    let mut residuals = Vec::new();
    for n in 0..20u128 {
        let started = Instant::now();
        out.deliver(intake(n + 1, "hello there"), None)
            .expect("queued")
            .blocking_recv()
            .expect("reply")
            .expect("accepted");
        accept_us.push(started.elapsed().as_micros() as f64);
        if n % 4 == 3 {
            // Interrupt after some playback: measure the residual.
            loop {
                match rx.blocking_recv().expect("events") {
                    DeliveryEvent::PlaybackStarted { delivery, .. } if delivery == id(n + 1) => {
                        break;
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(60));
            let started = Instant::now();
            out.control(DeliveryControl::Interrupt)
                .expect("queued")
                .blocking_recv()
                .expect("reply")
                .expect("applied");
            control_us.push(started.elapsed().as_micros() as f64);
            let (outcome, residual) = wait_ended(&mut rx, id(n + 1));
            assert_eq!(outcome, DeliveryState::Interrupted);
            residuals.push(residual as f64);
        } else {
            let (outcome, _) = wait_ended(&mut rx, id(n + 1));
            assert_eq!(outcome, DeliveryState::Completed);
        }
    }
    let status = out
        .status()
        .expect("queued")
        .blocking_recv()
        .expect("status");
    out.stop(OutputEndReason::Stopped);
    while let Some(e) = rx.blocking_recv() {
        if matches!(e, DeliveryEvent::OutputEnded { .. }) {
            break;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = device.join();

    println!("\n## Output threads (scripted synthesizer, memory output at real-time pace)\n");
    println!("| measure | n | p50 | p99 / max |");
    println!("|---|---:|---:|---:|");
    println!(
        "| request accepted (deliver -> receipt), µs | {} | {:.0} | {:.0} |",
        accept_us.len(),
        percentile(accept_us.clone(), 0.5),
        percentile(accept_us, 0.99)
    );
    println!(
        "| control round trip (interrupt -> reply), µs | {} | {:.0} | {:.0} |",
        control_us.len(),
        percentile(control_us.clone(), 0.5),
        percentile(control_us, 1.0)
    );
    println!(
        "| residual after interrupt, ms (bound {} ms) | {} | {:.0} | {:.0} |",
        match status.capabilities.pause {
            PauseSupport::Soft { bound_ms } => bound_ms,
        },
        residuals.len(),
        percentile(residuals.clone(), 0.5),
        percentile(residuals, 1.0)
    );
    for l in &status.latency {
        let name = match l.metric {
            LatencyMetric::DeliveryQueueWait => "queue wait (accept -> first frame written), ms",
            LatencyMetric::SynthesisFirstChunk => "synthesis first chunk, ms",
            LatencyMetric::DeliveryResidual => "residual (deliveries cut while playing), ms",
            _ => continue,
        };
        println!(
            "| {name} | {} | {:.1} | {:.1} |",
            l.count, l.p50_ms, l.max_ms
        );
    }
    println!(
        "\ncounters: completed {}, interrupted {}, starved ticks {}, frames played {}",
        status.counters.completed,
        status.counters.interrupted,
        status.counters.starved_ticks,
        status.counters.frames_played
    );
}

fn main() {
    println!("# Phase 9 delivery measurements (synthetic; scripted synthesizer, no device)\n");
    println!("## Controller tick overhead (virtual clock, 16 kHz mono, 5 ms ticks)\n");
    println!("| queued deliveries | p50 ns | p99 ns |");
    println!("|---:|---:|---:|");
    for q in [1u16, 8, 64] {
        let (p50, p99) = controller_overhead(q);
        println!("| {q} | {p50:.0} | {p99:.0} |");
    }
    threads();
}
