//! Reproducible measurements of the Phase 8.2 DSP voice analysis on
//! **synthetic** signals (`ce_voice::synth`; not speech).
//!
//! ```text
//! cargo run --release -p ce-voice --example voice_bench
//! ```
//!
//! Prints:
//! * pitch error over a grid of f0 and sample rates;
//! * pipeline time per clip length and rate (median of 7 runs, one thread);
//! * peak RSS;
//! * a cosine similarity matrix between synthetic generator settings, which
//!   is acoustic similarity of synthetic signals and **not** identity
//!   evidence.

#![allow(clippy::print_stdout)]

use std::time::Instant;

use ce_core::ids::{IdGenerator, SessionId, VoiceGrantId};
use ce_core::time::MonotonicTime;
use ce_core::voice::characteristic::builtin;
use ce_core::voice::*;
use ce_voice::synth::{SynthVoice, voice};
use ce_voice::*;

#[derive(Debug, Default)]
struct Seq(std::sync::atomic::AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> uuid::Uuid {
        uuid::Uuid::from_u128(u128::from(
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
        ))
    }
}

fn request(s: &[f32], rate: u32) -> AnalysisRequest {
    let block = ce_audio_intel::synth::block(0, 0, rate, 1, s.to_vec());
    AnalysisRequest {
        subject: SubjectRef::parse("synthetic-bench").expect("valid"),
        grant: VoiceGrantId::from_uuid(uuid::Uuid::from_u128(1)),
        provenance: InputProvenance {
            source: InputSource::Synthetic,
            session: SessionId::from_uuid(uuid::Uuid::from_u128(2)),
        },
        audio: vec![block],
        options: AnalysisOptions {
            representations: vec![RepresentationKind::AcousticStatistics],
            ..Default::default()
        },
    }
}

fn pipeline() -> AnalysisPipeline {
    AnalysisPipeline::new(
        VoiceSettings::default(),
        Box::new(DspAnalyzer),
        vec![Box::new(StatsRepresenter)],
    )
    .expect("valid")
}

fn pitch(r: &AnalysisReport) -> Option<f64> {
    match &r
        .analysis
        .characterization
        .as_ref()?
        .get(builtin::PITCH_MEDIAN_HZ)?
        .value
    {
        CharacteristicValue::Measured { value, .. } => Some(*value),
        _ => None,
    }
}

fn peak_rss_kib() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines()
        .find(|l| l.starts_with("VmHWM:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

fn main() {
    let ids = Seq::default();
    println!("# Phase 8.2 voice analysis measurements (synthetic signals only)\n");
    println!(
        "host: {} {}, {} logical CPUs; single-threaded; release build\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0)
    );
    println!(
        "## Pitch error (3 s clips, median f0 of voiced frames)\n\n| rate | f0 Hz | measured Hz | error % |\n|---|---|---|---|"
    );
    for rate in [8_000u32, 16_000, 48_000] {
        for f0 in [80.0f32, 110.0, 160.0, 230.0, 330.0, 480.0] {
            let s = voice(
                &SynthVoice {
                    f0,
                    ..Default::default()
                },
                rate,
                3.0,
            );
            let r = pipeline()
                .run(
                    &request(&s, rate),
                    &ids,
                    MonotonicTime::from_nanos(0),
                    &Budget::unbounded(),
                )
                .expect("run");
            match pitch(&r) {
                Some(p) => println!(
                    "| {rate} | {f0} | {p:.2} | {:.3} |",
                    (p - f64::from(f0)).abs() / f64::from(f0) * 100.0
                ),
                None => println!("| {rate} | {f0} | unavailable | — |"),
            }
        }
    }
    println!(
        "\n## Pipeline time (features + quality + 11 characteristics + representation), median of 7\n\n| rate | clip s | median ms | min ms | max ms | ms per audio s |\n|---|---|---|---|---|---|"
    );
    for rate in [16_000u32, 48_000] {
        for secs in [1.0f32, 5.0, 30.0] {
            let s = voice(&SynthVoice::default(), rate, secs);
            let req = request(&s, rate);
            let mut t: Vec<f64> = (0..7)
                .map(|_| {
                    let t0 = Instant::now();
                    let r = pipeline()
                        .run(
                            &req,
                            &ids,
                            MonotonicTime::from_nanos(0),
                            &Budget::unbounded(),
                        )
                        .expect("run");
                    std::hint::black_box(&r);
                    t0.elapsed().as_secs_f64() * 1_000.0
                })
                .collect();
            t.sort_by(f64::total_cmp);
            println!(
                "| {rate} | {secs} | {:.2} | {:.2} | {:.2} | {:.2} |",
                t[3],
                t[0],
                t[6],
                t[3] / f64::from(secs)
            );
        }
    }
    println!(
        "\npeak RSS of this process: {} KiB",
        peak_rss_kib().map_or("n/a".into(), |k| k.to_string())
    );
    println!(
        "\n## Cosine similarity of `acoustic_statistics` between synthetic settings (not identity)\n"
    );
    let settings = [
        ("A f0 140", SynthVoice::default()),
        (
            "A' f0 140 seed 7 jitter 1%",
            SynthVoice {
                seed: 7,
                jitter: 0.01,
                ..Default::default()
            },
        ),
        (
            "B f0 200",
            SynthVoice {
                f0: 200.0,
                ..Default::default()
            },
        ),
        (
            "C f0 140 bright",
            SynthVoice {
                tilt_db_per_octave: -4.0,
                ..Default::default()
            },
        ),
        (
            "D f0 260 bright F1 900",
            SynthVoice {
                f0: 260.0,
                tilt_db_per_octave: -4.0,
                formant1: 900.0,
                ..Default::default()
            },
        ),
    ];
    let reps: Vec<VoiceRepresentation> = settings
        .iter()
        .map(|(_, v)| {
            let s = voice(v, 16_000, 4.0);
            pipeline()
                .run(
                    &request(&s, 16_000),
                    &ids,
                    MonotonicTime::from_nanos(0),
                    &Budget::unbounded(),
                )
                .expect("run")
                .representations
                .remove(0)
        })
        .collect();
    print!("| |");
    for (n, _) in &settings {
        print!(" {n} |");
    }
    println!();
    println!("|{}", "---|".repeat(settings.len() + 1));
    let max = VoiceResourceLimits::default().max_representation_dims;
    println!(
        "\n(extraction fingerprint of every representation above: {})",
        reps[0].meta.extraction_fingerprint
    );
    for (i, (n, _)) in settings.iter().enumerate() {
        print!("| {n} |");
        for j in 0..settings.len() {
            match CosineComparator
                .compare(&reps[i], &reps[j], max)
                .expect("compare")
            {
                ComparisonOutcome::Compared { score, .. } => print!(" {:.4} |", score.value),
                ComparisonOutcome::Refused { .. } => print!(" refused |"),
            }
        }
        println!();
    }
    println!(
        "\n## Cross-sample-rate check (synthetic)\n\nRaw cosine of the values (the `cosine` function), shown as the evidence for the Phase 8.5 policy. The comparator itself refuses these pairs (`sample_rate_mismatch`).\n\n| setting | raw cosine 16 vs 48 kHz | raw cosine 16 vs 22.05 kHz | comparator verdict |\n|---|---|---|---|"
    );
    for (n, v) in &settings {
        let mut r = Vec::new();
        for rate in [16_000u32, 48_000, 22_050] {
            let s = voice(v, rate, 4.0);
            r.push(
                pipeline()
                    .run(
                        &request(&s, rate),
                        &ids,
                        MonotonicTime::from_nanos(0),
                        &Budget::unbounded(),
                    )
                    .expect("run")
                    .representations
                    .remove(0),
            );
        }
        let raw = |a: &VoiceRepresentation, b: &VoiceRepresentation| {
            ce_voice::cosine(&a.values, &b.values).map_or("n/a".into(), |v| format!("{v:.4}"))
        };
        let verdict = match CosineComparator
            .compare(&r[0], &r[1], max)
            .expect("compare")
        {
            ComparisonOutcome::Compared { .. } => "compared (unexpected)".to_string(),
            ComparisonOutcome::Refused { compatibility } => format!("refused: {compatibility:?}"),
        };
        println!(
            "| {n} | {} | {} | {verdict} |",
            raw(&r[0], &r[1]),
            raw(&r[0], &r[2])
        );
    }
}
