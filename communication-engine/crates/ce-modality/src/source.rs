//! One registered source: delivery order, clock map, held frames.

use std::collections::{BTreeMap, BTreeSet};

use ce_core::error::CeError;
use ce_core::memory::SyncDiscontinuity;
use ce_core::modality::{
    AlignedTime, AlignmentBasis, ModalityKind, SourceAlignment, SourceClock, SourceCounters,
    SourceId, SourceSpec, SourceState, SourceTime, VisualCapabilities, codes,
};
use ce_core::orchestration::TimingUncertainty;
use ce_core::time::MonotonicTime;
use ce_memory::sync::SyncTrack;

/// How far behind the highest delivery sequence a late input is still
/// accepted (as reordered). Older inputs are refused as stale.
pub const SEQUENCE_WINDOW: u64 = 1_024;

/// Where an input falls in its source's delivery order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Order {
    /// The first input of the source.
    First,
    /// Next in order, possibly after missing sequences (`gap`: the first
    /// and last missing one).
    Next { gap: Option<(u64, u64)> },
    /// Late, inside the window, never received before.
    Reordered,
    /// Received before.
    Duplicate,
}

/// Delivery order of one source. Only what is inside the window is kept.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sequencer {
    highest: Option<u64>,
    /// Missing sequences inside the window.
    missing: BTreeSet<u64>,
}

impl Sequencer {
    /// Classify `seq` without changing anything.
    pub(crate) fn classify(&self, seq: u64) -> Result<Order, CeError> {
        let Some(h) = self.highest else {
            return Ok(Order::First);
        };
        if seq > h {
            let gap = (seq > h + 1).then(|| (h + 1, seq - 1));
            return Ok(Order::Next { gap });
        }
        if seq == h {
            return Ok(Order::Duplicate);
        }
        if h - seq > SEQUENCE_WINDOW {
            return Err(stale("sequence"));
        }
        if self.missing.contains(&seq) {
            Ok(Order::Reordered)
        } else {
            Ok(Order::Duplicate)
        }
    }

    /// Apply an accepted input; the number of sequences newly missing.
    pub(crate) fn commit(&mut self, seq: u64, order: Order) -> u64 {
        match order {
            Order::First => {
                self.highest = Some(seq);
                0
            }
            Order::Next { gap } => {
                self.highest = Some(seq);
                let floor = seq.saturating_sub(SEQUENCE_WINDOW);
                let mut newly = 0;
                if let Some((from, to)) = gap {
                    newly = to - from + 1;
                    for s in from.max(floor)..=to {
                        self.missing.insert(s);
                    }
                }
                // Forget what fell out of the window.
                self.missing = self.missing.split_off(&floor);
                newly
            }
            Order::Reordered => {
                self.missing.remove(&seq);
                0
            }
            Order::Duplicate => 0,
        }
    }
}

pub(crate) fn stale(field: &str) -> CeError {
    CeError::invalid_input(
        codes::STALE,
        "the input is older than what the session applied",
    )
    .with_context("field", field.to_owned())
}

pub(crate) fn invalid(field: &str) -> CeError {
    CeError::invalid_input(codes::INVALID_INPUT, "invalid modality input")
        .with_context("field", field.to_owned())
}

/// A frame held for OCR linkage (metadata only).
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeldFrame {
    pub(crate) interval: (AlignedTime, AlignedTime),
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// A clock break waiting for the next frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PendingBreak {
    pub(crate) kind: &'static str,
    pub(crate) lost: Option<u64>,
}

/// One source.
#[derive(Debug)]
pub(crate) struct Source {
    pub(crate) id: SourceId,
    pub(crate) modality: ModalityKind,
    pub(crate) clock: Option<SourceClock>,
    pub(crate) capabilities: Option<VisualCapabilities>,
    pub(crate) state: SourceState,
    pub(crate) seq: Sequencer,
    pub(crate) counters: SourceCounters,
    /// `ticks` clocks only.
    track: Option<SyncTrack<SourceId>>,
    /// Highest tick seen (restart detection).
    max_tick: Option<u64>,
    /// Segments of tracks reset after a restart.
    reset_segments: u64,
    /// Observations of reset tracks that could not be placed.
    reset_uncalibrated: u64,
    pending_break: Option<PendingBreak>,
    /// Frames held (visual sources), by item.
    pub(crate) frames: BTreeMap<u64, HeldFrame>,
    /// Frames at or below this item were released (or never held).
    pub(crate) frame_floor: Option<u64>,
    /// Last revision per OCR item (OCR sources), bounded.
    pub(crate) ocr_revisions: BTreeMap<u64, u32>,
    pub(crate) ocr_floor: Option<u64>,
}

impl Source {
    pub(crate) fn new(id: SourceId, spec: SourceSpec) -> Self {
        let track = match spec.clock {
            Some(SourceClock::Ticks { hz }) => Some(SyncTrack::new(id, Some(hz))),
            _ => None,
        };
        Self {
            id,
            modality: spec.modality,
            clock: spec.clock,
            capabilities: spec.capabilities,
            state: SourceState::Connected,
            seq: Sequencer::default(),
            counters: SourceCounters::default(),
            track,
            max_tick: None,
            reset_segments: 0,
            reset_uncalibrated: 0,
            pending_break: None,
            frames: BTreeMap::new(),
            frame_floor: None,
            ocr_revisions: BTreeMap::new(),
            ocr_floor: None,
        }
    }

    pub(crate) fn connected(&self) -> bool {
        self.state == SourceState::Connected
    }

    /// Record a lifecycle change; `true` when it changed. Coming back
    /// after a disconnection or failure is a clock break.
    pub(crate) fn set_state(&mut self, state: SourceState) -> bool {
        if self.state == state {
            return false;
        }
        if state == SourceState::Connected {
            self.pending_break = Some(PendingBreak {
                kind: "reconnect",
                lost: None,
            });
        }
        self.state = state;
        true
    }

    /// Check a frame interval against the clock: what each end needs.
    pub(crate) fn check_interval(&self, iv: &(SourceTime, SourceTime)) -> Result<(), CeError> {
        match self.clock {
            Some(SourceClock::Monotonic) => {
                if iv.0.ticks.is_some() || iv.1.ticks.is_some() {
                    return Err(invalid("interval.ticks"));
                }
                let (Some(a), Some(b)) = (iv.0.at, iv.1.at) else {
                    return Err(invalid("interval.at"));
                };
                if b < a {
                    return Err(invalid("interval"));
                }
            }
            Some(SourceClock::Ticks { .. }) => {
                let (Some(a), Some(b)) = (iv.0.ticks, iv.1.ticks) else {
                    return Err(invalid("interval.ticks"));
                };
                if b < a {
                    return Err(invalid("interval"));
                }
                if let (Some(x), Some(y)) = (iv.0.at, iv.1.at) {
                    if y < x {
                        return Err(invalid("interval.at"));
                    }
                }
            }
            None => return Err(invalid("clock")),
        }
        Ok(())
    }

    /// Place a checked frame interval on the session clock, calibrating
    /// the map with the host's observations. `break_now` is a host-reported
    /// discontinuity before this frame.
    pub(crate) fn align(
        &mut self,
        iv: &(SourceTime, SourceTime),
        break_now: Option<PendingBreak>,
        now: MonotonicTime,
    ) -> (AlignedTime, AlignedTime) {
        match self.clock {
            Some(SourceClock::Ticks { hz }) => {
                let (t0, t1) = (iv.0.ticks.unwrap_or(0), iv.1.ticks.unwrap_or(0));
                let brk = break_now.or(self.pending_break.take());
                if let Some(b) = brk {
                    let restarted = self.max_tick.is_some_and(|m| t0 <= m);
                    if restarted {
                        // The source clock started again: the old map says
                        // nothing about the new ticks.
                        if let Some(old) = self.track.take() {
                            self.reset_segments += old.segment_count() as u64;
                            self.reset_segments += old.released_segments();
                            self.reset_uncalibrated += old.uncalibrated();
                        }
                        self.track = Some(SyncTrack::new(self.id, Some(hz)));
                        self.max_tick = None;
                    }
                    if let Some(track) = self.track.as_mut() {
                        track.discontinuity(SyncDiscontinuity {
                            resume_frame: t0,
                            at: now,
                            lost_frames: b.lost,
                            kind: b.kind.to_owned(),
                        });
                    }
                }
                self.max_tick = Some(self.max_tick.map_or(t1, |m| m.max(t1)));
                let track = self
                    .track
                    .get_or_insert_with(|| SyncTrack::new(self.id, Some(hz)));
                match (iv.0.at, iv.1.at) {
                    (Some(a), Some(b)) => track.observe((t0, t1), (a, b)),
                    (Some(a), None) => track.observe((t0, t0), (a, a)),
                    (None, Some(b)) => track.observe((t1, t1), (b, b)),
                    (None, None) => {}
                }
                (mapped(track, t0), mapped(track, t1))
            }
            _ => {
                self.pending_break = None;
                (stamped(iv.0.at), stamped(iv.1.at))
            }
        }
    }

    pub(crate) fn alignment(&self) -> Option<SourceAlignment> {
        let clock = self.clock?;
        let (segments, discontinuities, uncalibrated, released) = match &self.track {
            Some(t) => (
                t.segments(),
                t.discontinuity_list(),
                t.uncalibrated(),
                t.released_segments(),
            ),
            None => (Vec::new(), Vec::new(), 0, 0),
        };
        Some(SourceAlignment {
            clock,
            segments,
            discontinuities,
            uncalibrated: uncalibrated + self.reset_uncalibrated,
            released_segments: released + self.reset_segments,
            absolute: TimingUncertainty::Unknown,
        })
    }

    /// Hold a frame, releasing the oldest beyond `max`. Returns whether it
    /// is held.
    pub(crate) fn hold(&mut self, item: u64, frame: HeldFrame, max: u32) -> bool {
        self.frames.insert(item, frame);
        while self.frames.len() > max as usize {
            if let Some((oldest, _)) = self.frames.pop_first() {
                self.frame_floor = Some(self.frame_floor.map_or(oldest, |f| f.max(oldest)));
            }
        }
        self.frames.contains_key(&item)
    }

    /// Release every held frame (permission lost).
    pub(crate) fn release_frames(&mut self) -> u32 {
        let n = self.frames.len() as u32;
        if let Some((&last, _)) = self.frames.last_key_value() {
            self.frame_floor = Some(self.frame_floor.map_or(last, |f| f.max(last)));
        }
        self.frames.clear();
        n
    }

    /// A frame item that can no longer be held.
    pub(crate) fn frame_is_old(&self, item: u64) -> bool {
        self.frames.contains_key(&item) || self.frame_floor.is_some_and(|f| item <= f)
    }
}

fn stamped(at: Option<MonotonicTime>) -> AlignedTime {
    AlignedTime {
        ticks: None,
        time: at,
        uncertainty_ns: None,
        basis: if at.is_some() {
            AlignmentBasis::Stamped
        } else {
            AlignmentBasis::Unaligned
        },
    }
}

fn mapped(track: &SyncTrack<SourceId>, tick: u64) -> AlignedTime {
    match track.locate(tick) {
        Some((time, residual, segment)) => {
            // One point measures no consistency yet.
            let measured = track
                .segments()
                .iter()
                .find(|s| s.index == segment)
                .is_some_and(|s| s.points > 1);
            AlignedTime {
                ticks: Some(tick),
                time: Some(time),
                uncertainty_ns: measured.then_some(residual),
                basis: AlignmentBasis::Mapped { segment },
            }
        }
        None => AlignedTime {
            ticks: Some(tick),
            time: None,
            uncertainty_ns: None,
            basis: AlignmentBasis::Unaligned,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(seqs: &[u64]) -> (Vec<Result<Order, String>>, Sequencer) {
        let mut s = Sequencer::default();
        let mut out = Vec::new();
        for &q in seqs {
            match s.classify(q) {
                Ok(o) => {
                    s.commit(q, o);
                    out.push(Ok(o));
                }
                Err(e) => out.push(Err(e.code().to_owned())),
            }
        }
        (out, s)
    }

    #[test]
    fn gaps_duplicates_and_late_inputs_are_told_apart() {
        let (out, _) = run(&[5, 6, 9, 7, 7, 8, 9, 10]);
        assert_eq!(
            out,
            vec![
                Ok(Order::First),
                Ok(Order::Next { gap: None }),
                Ok(Order::Next { gap: Some((7, 8)) }),
                Ok(Order::Reordered),
                Ok(Order::Duplicate),
                Ok(Order::Reordered),
                Ok(Order::Duplicate),
                Ok(Order::Next { gap: None }),
            ]
        );
    }

    #[test]
    fn the_window_bounds_what_is_remembered() {
        let mut s = Sequencer::default();
        s.commit(0, Order::First);
        let o = s.classify(1_000_000).unwrap();
        assert_eq!(
            o,
            Order::Next {
                gap: Some((1, 999_999))
            }
        );
        assert_eq!(s.commit(1_000_000, o), 999_999);
        assert_eq!(s.missing.len() as u64, SEQUENCE_WINDOW);
        assert_eq!(s.classify(1_000_000 - 10).unwrap(), Order::Reordered);
        assert_eq!(
            s.classify(1_000_000 - SEQUENCE_WINDOW - 1)
                .unwrap_err()
                .code(),
            codes::STALE
        );
    }
}
