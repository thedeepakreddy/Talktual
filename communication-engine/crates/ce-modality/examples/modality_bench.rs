//! Phase 13 synthetic measurement of the modality layer's cost (not a claim
//! about real devices, cameras, OCR or other machines).
//!
//! One session with every modality enabled and the default limits (64 held
//! frames, 64 caption utterances). It measures, at steady state:
//!
//! * a frame reference on the monotonic clock, with the held frames full
//!   (every frame releases the oldest);
//! * a frame reference on a 90 kHz tick clock, through the Phase 11
//!   clock-map rules: stamped at both ends (calibrates and maps) and
//!   stamped once a second (live frames stay unaligned: no extrapolation);
//! * an OCR result about the newest held frame (normalization and linkage);
//! * a caption from a transcript revision (3 partials and a final per
//!   utterance, with the utterance bound full);
//! * a status snapshot.
//!
//! Events are drained outside the timed region. Nothing here touches a
//! device, a pixel or a model.
//!
//! Run: `cargo run --release -p ce-modality --example modality_bench`.

#![allow(clippy::print_stdout)]

use std::time::{Duration, Instant};

use ce_core::ids::AudioStreamId;
use ce_core::intel::ScoreSemantics;
use ce_core::modality::{
    CaptionPreferences, ConfidenceScale, EffectivePermission, FrameInput, FrameIntegrity, FrameKey,
    InputPayload, ModalityInput, ModalityKind, ModalityLimits, ModalityPolicy, PermissionReport,
    PermissionScope, PermissionSource, PermissionStatus, PixelFormat, PixelRect, RawOcr, RawRegion,
    SourceClock, SourceId, SourceSpec, SourceTime, VisualCapabilities,
};
use ce_core::speech::{
    HintSource, RecognitionMode, RevisionStatus, SpeechMeta, TranscriptDelta, TranscriptRevision,
    TranscriptText,
};
use ce_core::time::MonotonicTime;
use ce_modality::{AudioInput, Modalities};

const N: u64 = 20_000;
const FRAME_MS: u64 = 40;
const TICK_HZ: u32 = 90_000;
const WORDS: [&str; 8] = [
    "please", "check", "the", "train", "times", "for", "tomorrow", "morning",
];

fn ms(v: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(v * 1_000_000)
}

fn granted() -> EffectivePermission {
    EffectivePermission {
        user: PermissionStatus::Granted,
        platform: PermissionStatus::Granted,
    }
}

fn camera(clock: SourceClock) -> SourceSpec {
    SourceSpec {
        modality: ModalityKind::VisualFrame,
        clock: Some(clock),
        capabilities: Some(VisualCapabilities {
            formats: vec![PixelFormat::Rgba8],
            max_width: 1920,
            max_height: 1080,
        }),
    }
}

fn frame(source: SourceId, n: u64, interval: (SourceTime, SourceTime)) -> ModalityInput {
    ModalityInput {
        source,
        sequence: n,
        item: n,
        revision: 0,
        discontinuity: None,
        payload: InputPayload::Frame(FrameInput {
            interval,
            width: 1280,
            height: 720,
            format: PixelFormat::Rgba8,
            integrity: FrameIntegrity::NotProvided,
        }),
    }
}

fn ocr(source: SourceId, n: u64, of: FrameKey) -> ModalityInput {
    ModalityInput {
        source,
        sequence: n,
        item: of.item,
        revision: 0,
        discontinuity: None,
        payload: InputPayload::Ocr(RawOcr {
            frame: of,
            regions: vec![RawRegion {
                text: "PLATFORM 4".to_owned(),
                bounds: PixelRect {
                    x: 320,
                    y: 240,
                    width: 320,
                    height: 64,
                },
                confidence: Some(87.0),
                language: Some("en".to_owned()),
            }],
            scale: ConfidenceScale::Percent,
            semantics: ScoreSemantics::HeuristicConfidence,
            confidence: None,
            language: None,
        }),
    }
}

fn transcript(utt: u64, revision: u32, status: RevisionStatus, text: String) -> TranscriptRevision {
    let start = utt * 2_000;
    TranscriptRevision {
        meta: SpeechMeta {
            stream: AudioStreamId::from_uuid(uuid::Uuid::from_u128(2)),
            utterance: utt,
            sequence_range: (0, 1),
            frame_range: (start * 16, (start + 2_000) * 16),
            time_range: (ms(start), ms(start + 2_000)),
            input_end_frame: (start + 2_000) * 16,
            discontinuity: None,
            mode: RecognitionMode::Full,
            hints: HintSource::Activity,
        },
        revision,
        status,
        text: TranscriptText {
            committed: text,
            provisional: String::new(),
        },
        delta: TranscriptDelta::default(),
        commit_amended: false,
        words: None,
        score: None,
        language: None,
        final_reason: None,
    }
}

struct Stats(Vec<Duration>);

impl Stats {
    fn line(&mut self, name: &str) {
        self.0.sort();
        let n = self.0.len();
        let total: Duration = self.0.iter().sum();
        let at = |q: f64| self.0[((n as f64 - 1.0) * q).round() as usize];
        println!(
            "{name:<50} n={n:<6} mean {:>7.2} µs  p50 {:>7.2} µs  p99 {:>7.2} µs  max {:>8.2} µs",
            total.as_secs_f64() * 1e6 / n as f64,
            at(0.5).as_secs_f64() * 1e6,
            at(0.99).as_secs_f64() * 1e6,
            self.0[n - 1].as_secs_f64() * 1e6,
        );
    }
}

fn timed<T>(stats: &mut Stats, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let out = f();
    stats.0.push(t.elapsed());
    out
}

fn main() {
    let policy = ModalityPolicy {
        enabled: vec![
            ModalityKind::Audio,
            ModalityKind::VisualFrame,
            ModalityKind::Ocr,
            ModalityKind::Captions,
        ],
        captions: Some(CaptionPreferences {
            partials: true,
            speakers: false,
        }),
        limits: ModalityLimits::default(),
    };
    let audio = AudioInput {
        permission: granted(),
        capture: Vec::new(),
    };
    let mut m = Modalities::start(1, policy, audio, None, ms(0)).expect("policy is valid");
    for side in [PermissionSource::User, PermissionSource::Platform] {
        m.report_permission(
            PermissionReport {
                modality: ModalityKind::VisualFrame,
                status: PermissionStatus::Granted,
                source: side,
                scope: PermissionScope::Session,
            },
            ms(0),
        )
        .expect("permission");
    }
    let mono = m
        .register_source(camera(SourceClock::Monotonic))
        .expect("camera")
        .id;
    let tick = m
        .register_source(camera(SourceClock::Ticks { hz: TICK_HZ }))
        .expect("tick camera")
        .id;
    let sparse = m
        .register_source(camera(SourceClock::Ticks { hz: TICK_HZ }))
        .expect("sparse tick camera")
        .id;
    let reader = m
        .register_source(SourceSpec {
            modality: ModalityKind::Ocr,
            clock: None,
            capabilities: None,
        })
        .expect("reader")
        .id;
    m.take_events();

    println!("Phase 13 modality layer, synthetic, release build, this machine");
    println!(
        "defaults: {} held frames per source, {} caption utterances",
        ModalityLimits::default().max_frames,
        ModalityLimits::default().max_caption_utterances
    );

    // Monotonic frames with OCR on each one; held frames fill after 64.
    let (mut frames, mut texts) = (Stats(Vec::new()), Stats(Vec::new()));
    for n in 0..N {
        let t = n * FRAME_MS;
        let at = |v| SourceTime {
            ticks: None,
            at: Some(ms(v)),
        };
        let input = frame(mono, n, (at(t), at(t + FRAME_MS)));
        timed(&mut frames, || m.submit(input, ms(t + FRAME_MS))).expect("frame");
        let input = ocr(
            reader,
            n,
            FrameKey {
                source: mono,
                item: n,
            },
        );
        timed(&mut texts, || m.submit(input, ms(t + FRAME_MS))).expect("ocr");
        m.take_events();
    }
    frames.line("frame reference (monotonic, held frames full)");
    texts.line("OCR result about the newest frame");

    // Tick-clock frames. Stamped at both ends, each frame calibrates the
    // map and is placed by it. Stamped once a second (every 25th start
    // only), a live frame lies past the last calibration point, and the map
    // is never extrapolated (Phase 11 rule), so it stays unaligned.
    let per_frame = u64::from(TICK_HZ) * FRAME_MS / 1_000;
    for (source, every, name) in [
        (
            tick,
            None,
            "frame reference (90 kHz ticks, every end stamped)",
        ),
        (
            sparse,
            Some(25),
            "frame reference (90 kHz ticks, stamped 1/s)",
        ),
    ] {
        let mut stats = Stats(Vec::new());
        for n in 0..N {
            let (t, tk) = (n * FRAME_MS, n * per_frame);
            let (start, end) = match every {
                None => (Some(ms(t)), Some(ms(t + FRAME_MS))),
                Some(k) => ((n % k == 0).then(|| ms(t)), None),
            };
            let iv = (
                SourceTime {
                    ticks: Some(tk),
                    at: start,
                },
                SourceTime {
                    ticks: Some(tk + per_frame),
                    at: end,
                },
            );
            let input = frame(source, n, iv);
            timed(&mut stats, || m.submit(input, ms(t + FRAME_MS))).expect("tick frame");
            m.take_events();
        }
        stats.line(name);
        let s = m.status();
        let src = s
            .sources
            .iter()
            .find(|x| x.id == source)
            .expect("tick source");
        println!(
            "  {} accepted, {} with an unaligned end, {} clock segment(s)",
            src.counters.accepted,
            src.counters.unaligned,
            src.alignment.as_ref().map_or(0, |a| a.segments.len())
        );
    }

    // Captions: 3 partials and a final per utterance.
    let mut captions = Stats(Vec::new());
    for utt in 0..N / 4 {
        for r in 0..4u32 {
            let words = (r as usize + 1) * 2;
            let text = (0..words)
                .map(|i| WORDS[(utt as usize + i) % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ");
            let status = if r == 3 {
                RevisionStatus::Final
            } else {
                RevisionStatus::Partial
            };
            let rev = transcript(utt, r, status, text);
            timed(&mut captions, || m.transcript(&rev));
            m.take_events();
        }
    }
    captions.line("caption from a transcript revision");

    let mut status = Stats(Vec::new());
    let mut bytes = 0;
    for _ in 0..2_000 {
        let s = timed(&mut status, || m.status());
        bytes = serde_json::to_vec(&s).expect("status serializes").len();
    }
    status.line("status snapshot (4 sources)");
    println!("status as JSON: {bytes} bytes");
}
