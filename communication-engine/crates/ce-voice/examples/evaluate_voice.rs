//! Phase 8.8 synthetic evaluation report (`phase-8-plan.md` §15).
//!
//! ```text
//! cargo run --release -p ce-voice --example evaluate_voice
//! ```
//!
//! Prints the Markdown tables recorded in
//! `docs/phases/phase-8-evaluation.md`. Every table except "Cost per second
//! of audio" is deterministic and pinned by `tests/evaluation.rs`. The cost
//! table is wall-clock time on the host that runs it.
//!
//! **Synthetic signals only** (`ce_voice::synth`, `ce_audio_intel::synth`):
//! not speech, not anyone's voice, no dataset, no model. Nothing printed here
//! is evidence of accuracy on real voices, of identity, or of biometric
//! performance.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ce_core::ids::IdGenerator;
use ce_voice::eval;
use ce_voice::synth::{SynthVoice, voice};

#[derive(Debug, Default)]
struct Seq(AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> uuid::Uuid {
        uuid::Uuid::from_u128(u128::from(self.0.fetch_add(1, Ordering::Relaxed) + 1))
    }
}

fn main() {
    let ids = Seq::default();
    let run = || -> Result<(), ce_core::CeError> {
        print!(
            "{}",
            eval::report(&ids, std::sync::Arc::new(Seq::default()))?
        );
        println!(
            "\n## E-10 Pipeline cost per second of audio (analysis plus representation; wall clock, this host; not pinned)\n"
        );
        println!(
            "host: {} {}, {} logical CPUs; single thread; median of 7 runs\n",
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(0)
        );
        println!("| rate | clip s | median ms | ms per audio s |\n|---|---|---|---|");
        for rate in eval::RATES {
            for secs in [1.0f32, 5.0, 10.0] {
                let s = voice(&SynthVoice::default(), rate, secs);
                let mut t: Vec<f64> = (0..7)
                    .map(|_| {
                        let start = Instant::now();
                        eval::analyze(&s, rate, &ids).map(|_| start.elapsed().as_secs_f64() * 1e3)
                    })
                    .collect::<Result<_, _>>()?;
                t.sort_by(f64::total_cmp);
                println!(
                    "| {rate} | {secs} | {:.2} | {:.2} |",
                    t[3],
                    t[3] / f64::from(secs)
                );
            }
        }
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("evaluation failed: {e}");
        std::process::exit(1);
    }
}
