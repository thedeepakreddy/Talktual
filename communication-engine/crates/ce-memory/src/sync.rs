//! Clock maps: stream sample-clock frames to the runtime monotonic clock.
//!
//! Producers derive reported times as `anchor_time + (frame −
//! anchor_frame) / rate` (ADR-0032), so within one anchoring the offset
//! `time − media(frame)` is constant. A point whose offset differs from
//! its segment's by more than one frame plus 1 µs (the ADR-0032 re-anchor
//! tolerance) opens a new segment, as does any point past an explicit
//! discontinuity. Nothing is smoothed, and nothing is extrapolated: a frame
//! outside every calibrated segment has no mapping.
//!
//! Each segment also keeps a least-squares fit of time against frames
//! (Welford running moments). Its deviation from the nominal rate is
//! reported as drift in parts per billion. The largest deviation of an
//! observed point from the segment's mapping is its residual. Both measure
//! the consistency of the map. The absolute error of the monotonic times
//! themselves is `unknown`: device and host clocks are never assumed to be
//! synchronized.

use std::collections::VecDeque;

use ce_core::audio::frame::frames_to_duration;
use ce_core::conversation::ClockDomain;
use ce_core::ids::AudioStreamId;
use ce_core::memory::{SyncCause, SyncDiscontinuity, SyncMap, SyncSegment};
use ce_core::orchestration::TimingUncertainty;
use ce_core::time::MonotonicTime;

/// Segments kept per stream (the oldest are released).
pub const MAX_SEGMENTS: usize = 64;
/// Discontinuities kept per stream (the oldest are released).
pub const MAX_DISCONTINUITIES: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Moments {
    n: f64,
    mean_x: f64,
    mean_y: f64,
    m2x: f64,
    cxy: f64,
}

impl Moments {
    fn add(&mut self, x: f64, y: f64) {
        self.n += 1.0;
        let dx = x - self.mean_x;
        self.mean_x += dx / self.n;
        let dy = y - self.mean_y;
        self.mean_y += dy / self.n;
        self.m2x += dx * (x - self.mean_x);
        self.cxy += dx * (y - self.mean_y);
    }

    fn slope(&self) -> Option<f64> {
        (self.n >= 2.0 && self.m2x > 0.0).then(|| self.cxy / self.m2x)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Segment {
    public: SyncSegment,
    moments: Moments,
}

/// The clock map of one stream, being built. `K` names what is mapped: an
/// audio stream (memory), or a Phase 13 modality source, whose "frames"
/// are ticks of its own clock.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncTrack<K = AudioStreamId> {
    key: K,
    rate: Option<u32>,
    segments: VecDeque<Segment>,
    discontinuities: VecDeque<SyncDiscontinuity>,
    uncalibrated: u64,
    released: u64,
    next_index: u32,
}

fn media_ns(frames: u64, rate: u32) -> i128 {
    i128::try_from(frames_to_duration(frames, rate).as_nanos()).unwrap_or(i128::MAX)
}

fn tolerance_ns(rate: u32) -> i128 {
    let frame = (1_000_000_000_i128 + i128::from(rate) - 1) / i128::from(rate);
    frame + 1_000
}

fn clamp_i64(v: i128) -> i64 {
    i64::try_from(v).unwrap_or(if v < 0 { i64::MIN } else { i64::MAX })
}

fn clamp_u64(v: i128) -> u64 {
    u64::try_from(v.max(0)).unwrap_or(u64::MAX)
}

impl<K> SyncTrack<K> {
    /// A track for `key`, with its nominal rate when known.
    pub fn new(key: K, rate: Option<u32>) -> Self {
        Self {
            key,
            rate: rate.filter(|r| *r > 0),
            segments: VecDeque::new(),
            discontinuities: VecDeque::new(),
            uncalibrated: 0,
            released: 0,
            next_index: 0,
        }
    }

    /// The nominal rate, when known.
    pub fn rate(&self) -> Option<u32> {
        self.rate
    }

    /// Set the nominal rate. A change of a known rate is a discontinuity
    /// (`format_change`) at `resume_frame`.
    pub fn set_rate(&mut self, rate: u32, resume_frame: u64, at: MonotonicTime) {
        if rate == 0 {
            return;
        }
        match self.rate {
            Some(r) if r == rate => {}
            Some(_) => {
                self.rate = Some(rate);
                self.discontinuity(SyncDiscontinuity {
                    resume_frame,
                    at,
                    lost_frames: None,
                    kind: "format_change".to_owned(),
                });
            }
            None => self.rate = Some(rate),
        }
    }

    /// Record an explicit discontinuity. Later points at or past
    /// `resume_frame` never join a segment anchored before it.
    pub fn discontinuity(&mut self, d: SyncDiscontinuity) {
        if self
            .discontinuities
            .iter()
            .any(|x| x.resume_frame == d.resume_frame)
        {
            return;
        }
        if self.discontinuities.len() == MAX_DISCONTINUITIES {
            self.discontinuities.pop_front();
        }
        let at = self
            .discontinuities
            .iter()
            .position(|x| x.resume_frame > d.resume_frame)
            .unwrap_or(self.discontinuities.len());
        self.discontinuities.insert(at, d);
    }

    fn break_between(&self, from_frame: u64, to_frame: u64) -> bool {
        self.discontinuities
            .iter()
            .any(|d| d.resume_frame > from_frame && d.resume_frame <= to_frame)
    }

    /// Observe a reported range: both ends become calibration points.
    pub fn observe(&mut self, frames: (u64, u64), times: (MonotonicTime, MonotonicTime)) {
        let unknown = times.0.as_nanos() == 0 && times.1.as_nanos() == 0;
        if self.rate.is_none() || unknown || frames.1 < frames.0 || times.1 < times.0 {
            self.uncalibrated += 1;
            return;
        }
        self.point(frames.0, times.0);
        if frames.1 != frames.0 {
            self.point(frames.1, times.1);
        }
    }

    fn point(&mut self, frame: u64, time: MonotonicTime) {
        let Some(rate) = self.rate else {
            return;
        };
        let t = i128::from(time.as_nanos());
        let offset = t - media_ns(frame, rate);
        let tol = tolerance_ns(rate);
        // The segment that covers `frame` by anchor order (else the first).
        let cand = self
            .segments
            .iter()
            .rposition(|s| s.public.anchor_frame <= frame)
            .or(if self.segments.is_empty() {
                None
            } else {
                Some(0)
            });
        if let Some(i) = cand {
            let s = &self.segments[i].public;
            let (lo, hi) = if frame >= s.anchor_frame {
                (s.anchor_frame, frame)
            } else {
                (frame, s.anchor_frame)
            };
            let fits = (offset - i128::from(s.offset_ns)).abs() <= tol;
            if fits && !self.break_between(lo, hi) {
                self.update(i, frame, time, rate);
                return;
            }
        }
        let cause = match cand {
            None => SyncCause::First,
            Some(i) => {
                let a = self.segments[i].public.anchor_frame;
                let (lo, hi) = if frame >= a { (a, frame) } else { (frame, a) };
                if self.break_between(lo, hi) {
                    SyncCause::Discontinuity
                } else {
                    SyncCause::ReAnchor
                }
            }
        };
        self.open(frame, time, offset, cause);
    }

    fn open(&mut self, frame: u64, time: MonotonicTime, offset: i128, cause: SyncCause) {
        if self.segments.len() == MAX_SEGMENTS {
            // Release the segment anchored earliest.
            self.segments.pop_front();
            self.released += 1;
        }
        let mut moments = Moments::default();
        moments.add(0.0, 0.0);
        let seg = Segment {
            public: SyncSegment {
                index: self.next_index,
                cause,
                anchor_frame: frame,
                anchor_time: time,
                frames: (frame, frame),
                times: (time, time),
                offset_ns: clamp_i64(offset),
                drift_ppb: None,
                points: 1,
                max_residual_ns: 0,
            },
            moments,
        };
        self.next_index = self.next_index.saturating_add(1);
        let at = self
            .segments
            .iter()
            .position(|s| s.public.anchor_frame > frame)
            .unwrap_or(self.segments.len());
        self.segments.insert(at, seg);
    }

    fn update(&mut self, i: usize, frame: u64, time: MonotonicTime, rate: u32) {
        let seg = &mut self.segments[i];
        let p = &mut seg.public;
        let dx = i128::from(frame) - i128::from(p.anchor_frame);
        let dy = i128::from(time.as_nanos()) - i128::from(p.anchor_time.as_nanos());
        let nominal = if dx >= 0 {
            media_ns(u64::try_from(dx).unwrap_or(u64::MAX), rate)
        } else {
            -media_ns(u64::try_from(-dx).unwrap_or(u64::MAX), rate)
        };
        p.max_residual_ns = p.max_residual_ns.max(clamp_u64((dy - nominal).abs()));
        p.frames = (p.frames.0.min(frame), p.frames.1.max(frame));
        p.times = (p.times.0.min(time), p.times.1.max(time));
        p.points = p.points.saturating_add(1);
        // Precision loss is bounded and accepted: the fit is a consistency
        // measure, not the mapping.
        #[allow(clippy::cast_precision_loss)]
        seg.moments.add(dx as f64, dy as f64);
        let nominal_slope = 1e9 / f64::from(rate);
        p.drift_ppb = seg.moments.slope().map(|b| {
            let ppb = (b / nominal_slope - 1.0) * 1e9;
            // Finite and bounded by construction (|ppb| ≪ i64::MAX).
            #[allow(clippy::cast_possible_truncation)]
            let v = ppb.round() as i64;
            v
        });
    }

    /// Map a frame to monotonic time, with the segment's residual as its
    /// uncertainty. `None` outside every calibrated segment.
    pub fn time_at(&self, frame: u64) -> Option<(MonotonicTime, u64)> {
        self.locate(frame).map(|(t, r, _)| (t, r))
    }

    /// [`Self::time_at`], with the index of the segment that maps it.
    pub fn locate(&self, frame: u64) -> Option<(MonotonicTime, u64, u32)> {
        let rate = self.rate?;
        let s = self
            .segments
            .iter()
            .rev()
            .find(|s| s.public.frames.0 <= frame && frame <= s.public.frames.1)?;
        let p = &s.public;
        let dx = i128::from(frame) - i128::from(p.anchor_frame);
        let nominal = if dx >= 0 {
            media_ns(u64::try_from(dx).unwrap_or(u64::MAX), rate)
        } else {
            -media_ns(u64::try_from(-dx).unwrap_or(u64::MAX), rate)
        };
        let t = i128::from(p.anchor_time.as_nanos()) + nominal;
        Some((
            MonotonicTime::from_nanos(clamp_u64(t)),
            p.max_residual_ns,
            p.index,
        ))
    }

    /// What is mapped.
    pub fn key(&self) -> &K {
        &self.key
    }

    /// Calibrated segments, oldest anchor first.
    pub fn segments(&self) -> Vec<SyncSegment> {
        self.segments.iter().map(|s| s.public).collect()
    }

    /// Explicit discontinuities held.
    pub fn discontinuity_list(&self) -> Vec<SyncDiscontinuity> {
        self.discontinuities.iter().cloned().collect()
    }

    /// Observations that could not be placed.
    pub fn uncalibrated(&self) -> u64 {
        self.uncalibrated
    }

    /// Segments released by the bound.
    pub fn released_segments(&self) -> u64 {
        self.released
    }

    /// Release segments whose calibration ended before `t`.
    pub fn release_before(&mut self, t: MonotonicTime) -> u64 {
        let before = self.segments.len();
        self.segments.retain(|s| s.public.times.1 >= t);
        self.discontinuities.retain(|d| d.at >= t);
        let n = (before - self.segments.len()) as u64;
        self.released += n;
        n
    }

    /// Segments held.
    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    /// Segments whose calibration interval overlaps [t0, t1).
    pub fn overlapping(
        &self,
        t0: MonotonicTime,
        t1: MonotonicTime,
    ) -> impl Iterator<Item = &SyncSegment> {
        self.segments
            .iter()
            .map(|s| &s.public)
            .filter(move |s| s.times.0 < t1 && s.times.1 >= t0)
    }

    /// Discontinuities published in [t0, t1).
    pub fn discontinuities_in(&self, t0: MonotonicTime, t1: MonotonicTime) -> usize {
        self.discontinuities
            .iter()
            .filter(|d| d.at >= t0 && d.at < t1)
            .count()
    }
}

impl SyncTrack<AudioStreamId> {
    /// The public map.
    pub fn map(&self) -> SyncMap {
        SyncMap {
            stream: self.key,
            sample_rate: self.rate,
            clock: ClockDomain::Monotonic,
            segments: self.segments.iter().map(|s| s.public).collect(),
            discontinuities: self.discontinuities.iter().cloned().collect(),
            uncalibrated: self.uncalibrated,
            released_segments: self.released,
            absolute: TimingUncertainty::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    fn stream() -> AudioStreamId {
        AudioStreamId::from_uuid(uuid::Uuid::from_bytes([7; 16]))
    }

    fn mt(ns: u64) -> MonotonicTime {
        MonotonicTime::from_nanos(ns)
    }

    /// Times as producers report them: anchor + frames / rate.
    fn at(anchor: u64, frame: u64) -> MonotonicTime {
        mt(anchor + u64::try_from(frames_to_duration(frame, RATE).as_nanos()).unwrap())
    }

    #[test]
    fn consistent_points_form_one_exact_segment() {
        let mut t = SyncTrack::new(stream(), Some(RATE));
        for k in 0..50u64 {
            let (f0, f1) = (k * 8_000, k * 8_000 + 4_000);
            t.observe((f0, f1), (at(5_000_000_000, f0), at(5_000_000_000, f1)));
        }
        let m = t.map();
        assert_eq!(m.segments.len(), 1);
        let s = m.segments[0];
        assert_eq!(s.cause, SyncCause::First);
        assert_eq!(s.max_residual_ns, 0);
        assert_eq!(s.drift_ppb, Some(0));
        assert_eq!(s.offset_ns, 5_000_000_000);
        assert_eq!(t.time_at(16_000), Some((mt(6_000_000_000), 0)));
        assert_eq!(t.time_at(10_000_000), None, "no extrapolation");
        assert_eq!(m.absolute, TimingUncertainty::Unknown);
    }

    #[test]
    fn an_offset_jump_beyond_tolerance_is_a_reanchor_and_within_is_not() {
        let mut t = SyncTrack::new(stream(), Some(RATE));
        t.observe((0, 16_000), (at(1_000, 0), at(1_000, 16_000)));
        // One frame (62 500 ns) + 1 µs is the tolerance: 60 µs stays.
        t.observe((16_000, 32_000), (at(61_000, 16_000), at(61_000, 32_000)));
        assert_eq!(t.segment_count(), 1);
        assert!(t.map().segments[0].max_residual_ns >= 60_000);
        // 1 ms jumps.
        t.observe(
            (32_000, 48_000),
            (at(1_001_000, 32_000), at(1_001_000, 48_000)),
        );
        let m = t.map();
        assert_eq!(m.segments.len(), 2);
        assert_eq!(m.segments[1].cause, SyncCause::ReAnchor);
    }

    #[test]
    fn a_discontinuity_splits_even_when_the_offset_matches() {
        let mut t = SyncTrack::new(stream(), Some(RATE));
        t.observe((0, 16_000), (at(0, 0), at(0, 16_000)));
        t.discontinuity(SyncDiscontinuity {
            resume_frame: 20_000,
            at: mt(2_000_000_000),
            lost_frames: Some(100),
            kind: "device_overflow".into(),
        });
        t.observe((20_000, 30_000), (at(0, 20_000), at(0, 30_000)));
        let m = t.map();
        assert_eq!(m.segments.len(), 2);
        assert_eq!(m.segments[1].cause, SyncCause::Discontinuity);
        // A late point before the break still joins the first segment.
        t.observe((17_000, 18_000), (at(0, 17_000), at(0, 18_000)));
        assert_eq!(t.segment_count(), 2);
        assert_eq!(t.map().segments[0].frames.1, 18_000);
    }

    #[test]
    fn a_rate_deviation_shows_as_drift_and_residual() {
        // Times run 100 ppm fast against the nominal rate, from one anchor.
        let mut t = SyncTrack::new(stream(), Some(RATE));
        for k in 0..20u64 {
            let f = k * 160; // 10 ms apart: drift stays under the tolerance
            let ns = f * 62_500;
            let fast = ns + ns / 10_000;
            t.observe((f, f), (mt(fast + 1), mt(fast + 1)));
        }
        let s = t.map().segments[0];
        assert_eq!(t.segment_count(), 1);
        let drift = s.drift_ppb.unwrap();
        assert!((99_000..=101_000).contains(&drift), "drift {drift}");
        assert!(s.max_residual_ns > 0);
    }

    #[test]
    fn unknown_timing_and_missing_rate_are_counted_not_placed() {
        let mut t = SyncTrack::new(stream(), None);
        t.observe((0, 100), (mt(1), mt(2)));
        t.set_rate(RATE, 0, mt(0));
        t.observe((0, 100), (mt(0), mt(0)));
        t.observe((10, 5), (mt(1), mt(2)));
        let m = t.map();
        assert_eq!(m.uncalibrated, 3);
        assert!(m.segments.is_empty());
        t.set_rate(48_000, 500, mt(9));
        assert_eq!(t.map().discontinuities.len(), 1);
    }

    #[test]
    fn segments_and_discontinuities_are_bounded() {
        let mut t = SyncTrack::new(stream(), Some(RATE));
        for k in 0..(MAX_SEGMENTS as u64 + 10) {
            let f = k * 16_000;
            // Each second re-anchors by 10 ms.
            t.observe(
                (f, f + 100),
                (at(k * 10_000_000, f), at(k * 10_000_000, f + 100)),
            );
        }
        let m = t.map();
        assert_eq!(m.segments.len(), MAX_SEGMENTS);
        assert_eq!(m.released_segments, 10);
        for k in 0..(MAX_DISCONTINUITIES as u64 + 5) {
            t.discontinuity(SyncDiscontinuity {
                resume_frame: k,
                at: mt(k),
                lost_frames: None,
                kind: "stream_restart".into(),
            });
        }
        assert_eq!(t.map().discontinuities.len(), MAX_DISCONTINUITIES);
    }
}
