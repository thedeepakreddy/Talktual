//! The floor model: turns and overlaps derived from segments (ADR-0036 §5).
//!
//! Pure functions of the current segments, so the same segments always give
//! the same turns and overlaps whatever order the evidence arrived in.
//!
//! Segments are processed in start order. The *floor* belongs to the most
//! recent turn that took it. A segment of another (or an unknown) speaker:
//!
//! * starting after the floor holder's last end takes the floor: a
//!   `Regular` turn;
//! * starting while the floor holder speaks and ending after they stopped
//!   takes the floor: an `Interruption`;
//! * starting and ending while the floor holder speaks does not take the
//!   floor: a `Backchannel` when it lasts at most the configured limit,
//!   otherwise `Parallel`.
//!
//! A segment of the floor holder's speaker joins the floor turn. Unknown
//! segments never join a turn: two unknown segments may be two people.

use std::time::Duration;

use ce_core::conversation::{SegmentId, SegmentStatus, SpeakerId, SpeakerSegment, TurnKind};
use ce_core::time::MonotonicTime;

/// A turn's relation to the floor, by turn key (first segment id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KindRef {
    Regular,
    Interruption(SegmentId),
    Backchannel(SegmentId),
    Parallel(SegmentId),
    /// Already resolved (a turn seeded from released history).
    Fixed(TurnKind),
}

/// A turn under construction.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Draft {
    /// First segment id: the turn's identity across recomputations.
    pub key: SegmentId,
    pub speaker: Option<SpeakerId>,
    pub start: MonotonicTime,
    /// Listed segment ids (bounded by the caller).
    pub segs: Vec<SegmentId>,
    /// All segments, listed or not.
    pub count: usize,
    pub max_end: MonotonicTime,
    pub any_open: bool,
    pub kind: KindRef,
    /// Took the floor (a seed always did).
    pub floor: bool,
}

/// Result of a sweep.
pub(crate) struct Sweep {
    pub drafts: Vec<Draft>,
    /// Index of the turn holding the floor at the end.
    pub floor: Option<usize>,
}

fn push_seg(d: &mut Draft, g: &SpeakerSegment, max_listed: usize) {
    if d.segs.len() < max_listed {
        d.segs.push(g.id);
    }
    d.count += 1;
    d.max_end = d.max_end.max(g.time_range.1);
    d.any_open |= g.status == SegmentStatus::Open;
}

fn new_draft(g: &SpeakerSegment, kind: KindRef, floor: bool) -> Draft {
    Draft {
        key: g.id,
        speaker: g.attribution.speaker(),
        start: g.time_range.0,
        segs: vec![g.id],
        count: 1,
        max_end: g.time_range.1,
        any_open: g.status == SegmentStatus::Open,
        kind,
        floor,
    }
}

/// Build turns from `segs` (in start order, open or closed only), starting
/// with `seed` holding the floor when given.
pub(crate) fn sweep(
    segs: &[&SpeakerSegment],
    seed: Option<&Draft>,
    backchannel_max: Duration,
    max_listed: usize,
) -> Sweep {
    let mut drafts: Vec<Draft> = Vec::new();
    let mut floor: Option<usize> = None;
    if let Some(s) = seed {
        drafts.push(s.clone());
        floor = Some(0);
    }
    for g in segs {
        debug_assert!(matches!(
            g.status,
            SegmentStatus::Open | SegmentStatus::Closed
        ));
        let speaker = g.attribution.speaker();
        let (gs, ge) = g.time_range;
        let Some(fi) = floor else {
            drafts.push(new_draft(g, KindRef::Regular, true));
            floor = Some(drafts.len() - 1);
            continue;
        };
        let f = &mut drafts[fi];
        if speaker.is_some() && speaker == f.speaker {
            push_seg(f, g, max_listed);
            continue;
        }
        let floor_end = f.max_end;
        let key = f.key;
        if gs < floor_end {
            if ge <= floor_end {
                let kind = if ge.saturating_since(gs) <= backchannel_max {
                    KindRef::Backchannel(key)
                } else {
                    KindRef::Parallel(key)
                };
                drafts.push(new_draft(g, kind, false));
            } else {
                drafts.push(new_draft(g, KindRef::Interruption(key), true));
                floor = Some(drafts.len() - 1);
            }
        } else {
            drafts.push(new_draft(g, KindRef::Regular, true));
            floor = Some(drafts.len() - 1);
        }
    }
    Sweep { drafts, floor }
}

/// An overlap under construction.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverlapDraft {
    pub a: SegmentId,
    pub b: SegmentId,
    pub start: MonotonicTime,
    pub end: Option<MonotonicTime>,
}

fn distinct_speakers(a: &SpeakerSegment, b: &SpeakerSegment) -> bool {
    match (a.attribution.speaker(), b.attribution.speaker()) {
        (Some(x), Some(y)) => x != y,
        _ => true,
    }
}

/// Pairwise overlaps of segments of different or unknown speakers. `segs`
/// in start order, open or closed only. The end is known once the segment
/// that ends first is closed.
pub(crate) fn overlaps(segs: &[&SpeakerSegment]) -> Vec<OverlapDraft> {
    let mut out = Vec::new();
    // Sweep line: `active` holds the earlier segments that are still
    // running at the current start (a segment ending at or before it can
    // overlap neither this nor any later segment). Pairs keep the order of
    // the pairwise definition: `a` is the earlier segment.
    let mut active: Vec<&SpeakerSegment> = Vec::new();
    for g in segs {
        let start = g.time_range.0;
        active.retain(|h| h.time_range.1 > start);
        for h in &active {
            if !distinct_speakers(h, g) {
                continue;
            }
            let first = if h.time_range.1 <= g.time_range.1 {
                h
            } else {
                g
            };
            if first.time_range.1 <= start {
                continue;
            }
            let end = (first.status == SegmentStatus::Closed).then_some(first.time_range.1);
            out.push(OverlapDraft {
                a: h.id,
                b: g.id,
                start,
                end,
            });
        }
        active.push(g);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ce_core::conversation::{
        Attribution, ClockDomain, Confidence, EvidenceSource, UnknownReason,
    };
    use ce_core::ids::AudioStreamId;

    fn seg(id: u64, who: Option<u32>, s: u64, e: u64, open: bool) -> SpeakerSegment {
        SpeakerSegment {
            id: SegmentId(id),
            revision: 0,
            supersedes: None,
            stream: AudioStreamId::from_uuid(uuid::Uuid::from_u128(1)),
            utterance: id,
            part: 0,
            frame_range: (0, 0),
            time_range: (
                MonotonicTime::from_nanos(s * 1_000_000),
                MonotonicTime::from_nanos(e * 1_000_000),
            ),
            clock: ClockDomain::Monotonic,
            boundary_uncertainty_ms: None,
            attribution: match who {
                Some(w) => Attribution::Speaker {
                    speaker: SpeakerId(w),
                    confidence: Confidence::Declared,
                    source: EvidenceSource::StreamBinding,
                },
                None => Attribution::Unknown {
                    reason: UnknownReason::NoEvidence,
                },
            },
            status: if open {
                SegmentStatus::Open
            } else {
                SegmentStatus::Closed
            },
            source_revision: 0,
        }
    }

    fn run(segs: &[SpeakerSegment]) -> Sweep {
        let refs: Vec<&SpeakerSegment> = segs.iter().collect();
        sweep(&refs, None, Duration::from_millis(1000), 64)
    }

    #[test]
    fn same_speaker_segments_form_one_turn_and_handover_is_regular() {
        let s = [
            seg(1, Some(1), 0, 1000, false),
            seg(2, Some(1), 1500, 2000, false),
            seg(3, Some(2), 2500, 4000, false),
        ];
        let w = run(&s);
        assert_eq!(w.drafts.len(), 2);
        assert_eq!(w.drafts[0].segs, vec![SegmentId(1), SegmentId(2)]);
        assert_eq!(w.drafts[1].kind, KindRef::Regular);
        assert_eq!(w.floor, Some(1));
    }

    #[test]
    fn short_contained_speech_is_a_backchannel_and_long_is_parallel() {
        let s = [
            seg(1, Some(1), 0, 10_000, false),
            seg(2, Some(2), 2000, 2400, false),
            seg(3, Some(2), 4000, 7000, false),
        ];
        let w = run(&s);
        assert_eq!(w.drafts[1].kind, KindRef::Backchannel(SegmentId(1)));
        assert_eq!(w.drafts[2].kind, KindRef::Parallel(SegmentId(1)));
        assert_eq!(w.floor, Some(0), "neither took the floor");
    }

    #[test]
    fn speech_that_outlasts_the_floor_holder_is_an_interruption() {
        let s = [
            seg(1, Some(1), 0, 3000, false),
            seg(2, Some(2), 2500, 6000, false),
        ];
        let w = run(&s);
        assert_eq!(w.drafts[1].kind, KindRef::Interruption(SegmentId(1)));
        assert_eq!(w.floor, Some(1));
    }

    #[test]
    fn unknown_segments_are_never_joined() {
        let s = [
            seg(1, None, 0, 1000, false),
            seg(2, None, 1500, 2000, false),
        ];
        let w = run(&s);
        assert_eq!(w.drafts.len(), 2);
        assert!(w.drafts.iter().all(|d| d.speaker.is_none()));
    }

    #[test]
    fn overlaps_are_pairwise_and_end_when_the_first_ending_segment_closes() {
        let s = [
            seg(1, Some(1), 0, 5000, false),
            seg(2, Some(2), 1000, 3000, true),
            seg(3, Some(3), 2000, 6000, false),
            seg(4, Some(1), 5500, 7000, false),
        ];
        let refs: Vec<&SpeakerSegment> = s.iter().collect();
        let o = overlaps(&refs);
        let pairs: Vec<(u64, u64)> = o.iter().map(|d| (d.a.0, d.b.0)).collect();
        assert_eq!(pairs, vec![(1, 2), (1, 3), (2, 3), (3, 4)]);
        // 1–2: segment 2 ends first and is open: end unknown.
        assert_eq!(o[0].end, None);
        // 1–3: segment 1 ends first and is closed.
        assert_eq!(o[1].end, Some(MonotonicTime::from_nanos(5_000_000_000)));
        // Same speaker never overlaps itself.
        let same = [
            seg(1, Some(1), 0, 5000, false),
            seg(2, Some(1), 1000, 2000, false),
        ];
        let refs: Vec<&SpeakerSegment> = same.iter().collect();
        assert!(overlaps(&refs).is_empty());
    }
}
