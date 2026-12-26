//! Phase 10 synthetic evaluation and measurement (not a claim about real
//! conversations or real diarization).
//!
//! Scenarios are generated deterministically: speakers take turns with
//! scripted gaps, interruptions and backchannels, and every utterance has a
//! labelled reference interval. Attribution is evaluated with
//! `ce_conversation::eval::evaluate` for each evidence source the engine
//! accepts:
//!
//! * **bound**: one input stream per participant (stream bindings).
//! * **asserted**: one shared stream; the host asserts each speaker change
//!   exactly when it happens.
//! * **asserted-late**: the same, with every assertion 300 ms late.
//! * **provider**: one shared stream with scripted provider labels whose
//!   boundaries are jittered by up to ±150 ms.
//! * **none**: one shared stream and no evidence (all unknown).
//!
//! Then it measures the assembler's cost per transcript revision over a
//! long run with releases. Numbers are measurements of this code on this
//! machine.
//!
//! Run: `cargo run --release -p ce-conversation --example evaluate_conversation`.

#![allow(clippy::print_stdout)]

use std::time::Instant;

use ce_conversation::eval::{AttributionReport, ReferenceSpeech, evaluate};
use ce_conversation::{Conversation, UtteranceUpdate};
use ce_core::conversation::{
    AssertionSource, ConversationConfig, ConversationEvent, ConversationLimits, ProviderEvidence,
    SegmentId, SpeakerAssertion, SpeakerLabel, SpeakerSegment, SpeakerSelector, StreamBinding,
};
use ce_core::ids::AudioStreamId;
use ce_core::speech::RevisionStatus;
use ce_core::time::MonotonicTime;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
}

fn ms(v: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(v * 1_000_000)
}

fn stream(n: u128) -> AudioStreamId {
    AudioStreamId::from_uuid(uuid::Uuid::from_u128(n))
}

fn label(s: &str) -> SpeakerLabel {
    SpeakerLabel::parse(s).unwrap_or_else(|_| unreachable!("valid label"))
}

/// One scripted utterance: who, when.
#[derive(Clone, Copy)]
struct Utt {
    speaker: usize,
    start: u64,
    end: u64,
}

const NAMES: [&str; 3] = ["A", "B", "C"];

/// A scripted conversation of `n` utterances between three speakers.
fn script(seed: u64, n: usize) -> Vec<Utt> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut out = Vec::with_capacity(n);
    let mut t = 0u64;
    let mut speaker = 0usize;
    for _ in 0..n {
        let len = rng.range(800, 4_000);
        out.push(Utt {
            speaker,
            start: t,
            end: t + len,
        });
        // Mostly a gap; sometimes the next speaker starts early (overlap).
        let next = (speaker + 1 + (rng.next() % 2) as usize) % 3;
        if rng.next() % 5 == 0 {
            t += len.saturating_sub(rng.range(100, 600));
        } else {
            t += len + rng.range(50, 700);
        }
        speaker = next;
    }
    out
}

fn reference(utts: &[Utt]) -> Vec<ReferenceSpeech> {
    utts.iter()
        .map(|u| ReferenceSpeech {
            label: NAMES[u.speaker].to_owned(),
            range: (ms(u.start), ms(u.end)),
        })
        .collect()
}

fn update(s: AudioStreamId, i: u64, u: &Utt, status: RevisionStatus, end: u64) -> UtteranceUpdate {
    UtteranceUpdate {
        stream: s,
        utterance: i,
        revision: if status == RevisionStatus::Final {
            1
        } else {
            0
        },
        status,
        frame_range: (u.start * 16, end * 16),
        time_range: (ms(u.start), ms(end)),
    }
}

/// Latest revision of every live segment.
fn segments(events: &[ConversationEvent]) -> Vec<SpeakerSegment> {
    let mut by_id: std::collections::BTreeMap<SegmentId, SpeakerSegment> = Default::default();
    for e in events {
        if let ConversationEvent::Segment(s) = e {
            if by_id.get(&s.id).is_none_or(|p| p.revision < s.revision) {
                by_id.insert(s.id, (**s).clone());
            }
        }
    }
    by_id.into_values().collect()
}

fn roomy() -> ConversationLimits {
    ConversationLimits {
        max_retained_utterances: 4_096,
        max_evidence: 8_192,
        ..ConversationLimits::default()
    }
}

enum Evidence {
    Bound,
    Asserted { lag_ms: u64 },
    Provider { jitter_ms: u64 },
    None,
}

fn run(utts: &[Utt], evidence: &Evidence, seed: u64) -> AttributionReport {
    let streams = [stream(1), stream(2), stream(3)];
    let shared = !matches!(evidence, Evidence::Bound);
    let bindings = if shared {
        Vec::new()
    } else {
        (0..3)
            .map(|i| StreamBinding {
                stream: streams[i],
                label: label(NAMES[i]),
            })
            .collect()
    };
    let config = ConversationConfig {
        bindings,
        limits: roomy(),
        ..ConversationConfig::default()
    };
    let mut c = Conversation::start(config).unwrap_or_else(|e| panic!("start: {e}"));
    let mut events = c.drain_events();
    let mut rng = Rng(seed | 1);
    for (i, u) in utts.iter().enumerate() {
        let s = if shared {
            streams[0]
        } else {
            streams[u.speaker]
        };
        match evidence {
            Evidence::Asserted { lag_ms } => {
                let changed = i == 0 || utts[i - 1].speaker != u.speaker;
                if changed {
                    let _ = c.assert_speaker(
                        &SpeakerAssertion {
                            stream: Some(s),
                            speaker: SpeakerSelector::Label(label(NAMES[u.speaker])),
                            source: AssertionSource::Host,
                            from: Some(ms(u.start + lag_ms)),
                        },
                        ms(u.start + lag_ms),
                    );
                }
            }
            Evidence::Provider { jitter_ms } => {
                let j0 = rng.range(0, 2 * jitter_ms) as i64 - *jitter_ms as i64;
                let j1 = rng.range(0, 2 * jitter_ms) as i64 - *jitter_ms as i64;
                let a = (u.start as i64 + j0).max(0) as u64;
                let b = (u.end as i64 + j1).max(a as i64 + 1) as u64;
                let _ = c.submit_evidence(
                    &ProviderEvidence {
                        provider: "scripted".to_owned(),
                        evidence_id: format!("e{i}"),
                        revision: 0,
                        stream: s,
                        time_range: (ms(a), ms(b)),
                        label: format!("spk{}", u.speaker),
                        score: None,
                        boundary_uncertainty_ms: Some(*jitter_ms as u32),
                    },
                    ms(u.start),
                );
            }
            Evidence::Bound | Evidence::None => {}
        }
        let mid = u.start + (u.end - u.start) / 2;
        c.apply(update(s, i as u64, u, RevisionStatus::Partial, mid));
        c.apply(update(s, i as u64, u, RevisionStatus::Final, u.end));
        events.extend(c.drain_events());
    }
    evaluate(&reference(utts), &segments(&events))
}

fn print(name: &str, r: &AttributionReport) {
    let pm = r.error_permille.map_or_else(
        || "n/a".to_owned(),
        |v| format!("{}.{:01}%", v / 10, v % 10),
    );
    println!(
        "| {name:<13} | {:>9} | {:>9} | {:>8} | {:>8} | {:>9} | {:>8} | {pm:>7} |",
        r.reference_ms, r.correct_ms, r.missed_ms, r.false_alarm_ms, r.confusion_ms, r.unknown_ms
    );
}

fn main() {
    let seed = 2026;
    let utts = script(seed, 400);
    let total: u64 = utts.iter().map(|u| u.end - u.start).sum();
    let overlaps = utts.windows(2).filter(|w| w[1].start < w[0].end).count();
    println!("# Phase 10 conversation evaluation (synthetic, scripted)\n");
    println!(
        "Script: seed {seed}, {} utterances, 3 speakers, {} ms of speech, {overlaps} overlapping transitions.\n",
        utts.len(),
        total
    );
    println!(
        "| evidence      | reference | correct   | missed   | false al | confusion | unknown  | error   |"
    );
    println!(
        "|---------------|-----------|-----------|----------|----------|-----------|----------|---------|"
    );
    print("bound", &run(&utts, &Evidence::Bound, seed));
    print(
        "asserted",
        &run(&utts, &Evidence::Asserted { lag_ms: 0 }, seed),
    );
    print(
        "asserted-late",
        &run(&utts, &Evidence::Asserted { lag_ms: 300 }, seed),
    );
    print(
        "provider",
        &run(&utts, &Evidence::Provider { jitter_ms: 150 }, seed),
    );
    print("none", &run(&utts, &Evidence::None, seed));
    println!(
        "\n`unknown` is the part of `confusion` attributed to unknown: unknown time never counts as correct. The mapping from reference labels to speaker ids is greedy (an upper bound on the optimal error).\n"
    );

    // Cost per transcript revision with releases (default limits).
    let long = script(seed + 1, 20_000);
    let streams = [stream(1), stream(2), stream(3)];
    let config = ConversationConfig {
        bindings: (0..3)
            .map(|i| StreamBinding {
                stream: streams[i],
                label: label(NAMES[i]),
            })
            .collect(),
        ..ConversationConfig::default()
    };
    let mut c = Conversation::start(config).unwrap_or_else(|e| panic!("start: {e}"));
    let _ = c.drain_events();
    let mut emitted = 0usize;
    let t0 = Instant::now();
    for (i, u) in long.iter().enumerate() {
        let s = streams[u.speaker];
        let mid = u.start + (u.end - u.start) / 2;
        c.apply(update(s, i as u64, u, RevisionStatus::Partial, mid));
        c.apply(update(s, i as u64, u, RevisionStatus::Final, u.end));
        emitted += c.drain_events().len();
    }
    let elapsed = t0.elapsed();
    let revisions = long.len() * 2;
    let st = c.status();
    println!("## Assembler cost (default limits, bound streams)\n");
    println!(
        "{revisions} revisions in {:.1} ms: {:.2} µs per revision; {emitted} events; retained utterances {}; recent turns {}; too late {}.",
        elapsed.as_secs_f64() * 1e3,
        elapsed.as_secs_f64() * 1e6 / revisions as f64,
        c.retained_utterances(),
        st.recent_turns.len(),
        st.counters.revisions_too_late,
    );
}
