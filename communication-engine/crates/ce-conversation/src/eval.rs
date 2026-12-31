//! Time-weighted attribution metrics against a reference annotation
//! (ADR-0036 §7).
//!
//! The metric follows the usual diarization error decomposition (missed
//! speech, false alarm, speaker confusion) over a single monotonic timeline.
//! Reference labels are mapped one-to-one to hypothesis speakers
//! **greedily**, by descending co-occurrence time (ties by label, then
//! speaker id). Greedy is not the optimal assignment; with few speakers it
//! usually matches, but the result is an upper bound on the optimal error.
//! An unknown attribution never counts as correct.
//!
//! These are measurements of this assembler on the supplied data only. They
//! are not accuracy claims about any provider or population.

use std::collections::{BTreeMap, BTreeSet};

use ce_core::conversation::{SegmentStatus, SpeakerId, SpeakerSegment};
use ce_core::time::MonotonicTime;

/// One reference stretch of speech.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceSpeech {
    /// Reference speaker label.
    pub label: String,
    /// [start, end).
    pub range: (MonotonicTime, MonotonicTime),
}

/// The result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttributionReport {
    /// Reference speaker time (overlapped speech counts once per speaker).
    pub reference_ms: u64,
    /// Correctly attributed reference time.
    pub correct_ms: u64,
    /// Reference time with fewer hypothesis segments than reference
    /// speakers.
    pub missed_ms: u64,
    /// Hypothesis time beyond the reference speakers present.
    pub false_alarm_ms: u64,
    /// Reference time attributed to the wrong speaker or to unknown.
    pub confusion_ms: u64,
    /// The part of `confusion_ms` attributed to unknown.
    pub unknown_ms: u64,
    /// (missed + false alarm + confusion) / reference, per mille; `None`
    /// without reference time.
    pub error_permille: Option<u32>,
    /// The mapping used: reference label to hypothesis speaker.
    pub mapping: Vec<(String, SpeakerId)>,
}

/// Score `hypothesis` (open and closed segments; others are ignored)
/// against `reference`.
pub fn evaluate(reference: &[ReferenceSpeech], hypothesis: &[SpeakerSegment]) -> AttributionReport {
    let hyp: Vec<&SpeakerSegment> = hypothesis
        .iter()
        .filter(|s| matches!(s.status, SegmentStatus::Open | SegmentStatus::Closed))
        .filter(|s| s.time_range.1 > s.time_range.0)
        .collect();
    let refs: Vec<&ReferenceSpeech> = reference.iter().filter(|r| r.range.1 > r.range.0).collect();
    let mut bounds: BTreeSet<u64> = BTreeSet::new();
    for s in &hyp {
        bounds.insert(s.time_range.0.as_nanos());
        bounds.insert(s.time_range.1.as_nanos());
    }
    for r in &refs {
        bounds.insert(r.range.0.as_nanos());
        bounds.insert(r.range.1.as_nanos());
    }
    let bounds: Vec<u64> = bounds.into_iter().collect();
    let intervals: Vec<(u64, u64)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();

    let active = |a: u64, b: u64| {
        let r: BTreeSet<&str> = refs
            .iter()
            .filter(|x| x.range.0.as_nanos() <= a && b <= x.range.1.as_nanos())
            .map(|x| x.label.as_str())
            .collect();
        let mut known: BTreeSet<SpeakerId> = BTreeSet::new();
        let mut unknown = 0u64;
        for s in hyp
            .iter()
            .filter(|s| s.time_range.0.as_nanos() <= a && b <= s.time_range.1.as_nanos())
        {
            match s.attribution.speaker() {
                Some(id) => {
                    known.insert(id);
                }
                None => unknown += 1,
            }
        }
        (r, known, unknown)
    };

    // Co-occurrence for the mapping.
    let mut co: BTreeMap<(String, SpeakerId), u64> = BTreeMap::new();
    for &(a, b) in &intervals {
        let (r, known, _) = active(a, b);
        for l in &r {
            for s in &known {
                *co.entry(((*l).to_owned(), *s)).or_default() += b - a;
            }
        }
    }
    let mut pairs: Vec<((String, SpeakerId), u64)> = co.into_iter().collect();
    pairs.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
    let mut mapping: BTreeMap<String, SpeakerId> = BTreeMap::new();
    let mut taken: BTreeSet<SpeakerId> = BTreeSet::new();
    for ((label, s), _) in pairs {
        if !mapping.contains_key(&label) && !taken.contains(&s) {
            taken.insert(s);
            mapping.insert(label, s);
        }
    }

    let mut ns = AttributionReport::default();
    for &(a, b) in &intervals {
        let len = b - a;
        let (r, known, unknown) = active(a, b);
        let n_ref = r.len() as u64;
        let n_hyp = known.len() as u64 + unknown;
        let correct = r
            .iter()
            .filter(|l| mapping.get(**l).is_some_and(|s| known.contains(s)))
            .count() as u64;
        ns.reference_ms += n_ref * len;
        ns.correct_ms += correct * len;
        ns.missed_ms += n_ref.saturating_sub(n_hyp) * len;
        ns.false_alarm_ms += n_hyp.saturating_sub(n_ref) * len;
        let matched = n_ref.min(n_hyp);
        ns.confusion_ms += matched.saturating_sub(correct) * len;
        ns.unknown_ms += n_ref.min(unknown).min(matched.saturating_sub(correct)) * len;
    }
    let ms = |v: u64| v / 1_000_000;
    let error_permille = (ns.reference_ms > 0).then(|| {
        let err = u128::from(ns.missed_ms + ns.false_alarm_ms + ns.confusion_ms);
        u32::try_from(err * 1000 / u128::from(ns.reference_ms)).unwrap_or(u32::MAX)
    });
    AttributionReport {
        reference_ms: ms(ns.reference_ms),
        correct_ms: ms(ns.correct_ms),
        missed_ms: ms(ns.missed_ms),
        false_alarm_ms: ms(ns.false_alarm_ms),
        confusion_ms: ms(ns.confusion_ms),
        unknown_ms: ms(ns.unknown_ms),
        error_permille,
        mapping: mapping.into_iter().collect(),
    }
}
