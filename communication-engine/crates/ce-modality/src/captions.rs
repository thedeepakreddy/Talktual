//! Captions: a view of the session's transcript revisions.

use std::collections::{BTreeMap, VecDeque};

use ce_core::conversation::{SegmentId, SegmentStatus, SpeakerId, SpeakerSegment};
use ce_core::ids::AudioStreamId;
use ce_core::modality::{
    AlignedTime, AlignmentBasis, Caption, CaptionPreferences, CaptionStatus, CaptionsStatus,
};
use ce_core::speech::{RevisionStatus, TranscriptRevision};
use ce_core::time::MonotonicTime;

/// What one caption publish carries, before the envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Publish {
    pub(crate) caption: Caption,
    pub(crate) revision: u32,
    pub(crate) supersedes: Option<u32>,
    pub(crate) interval: (AlignedTime, AlignedTime),
}

#[derive(Debug, Default)]
struct Utterance {
    /// Next caption revision.
    next: u32,
    /// What was last published, if anything.
    shown: Option<Caption>,
    /// Interval of the latest transcript revision.
    interval: Option<(AlignedTime, AlignedTime)>,
    /// Latest revision of each speaker segment of the utterance.
    segments: BTreeMap<SegmentId, SpeakerSegment>,
    /// Latest transcript revision seen.
    transcript_revision: Option<u32>,
    /// It reached a final or abandoned state.
    closed: bool,
}

#[derive(Debug)]
pub(crate) struct Captions {
    prefs: CaptionPreferences,
    max: u32,
    utterances: BTreeMap<(AudioStreamId, u64), Utterance>,
    /// Arrival order, for release.
    order: VecDeque<(AudioStreamId, u64)>,
    /// Per stream: utterances at or below were released.
    floors: BTreeMap<AudioStreamId, u64>,
    pub(crate) published: u64,
    released: u64,
}

fn time(t: (MonotonicTime, MonotonicTime), frames: (u64, u64)) -> (AlignedTime, AlignedTime) {
    // An all-zero range means the producer had no timing.
    if t.0.as_nanos() == 0 && t.1.as_nanos() == 0 {
        let none = |f| AlignedTime {
            ticks: Some(f),
            time: None,
            uncertainty_ns: None,
            basis: AlignmentBasis::Unaligned,
        };
        return (none(frames.0), none(frames.1));
    }
    let at = |f, t| AlignedTime {
        ticks: Some(f),
        time: Some(t),
        uncertainty_ns: None,
        basis: AlignmentBasis::Stamped,
    };
    (at(frames.0, t.0), at(frames.1, t.1))
}

impl Captions {
    pub(crate) fn new(prefs: CaptionPreferences, max: u32) -> Self {
        Self {
            prefs,
            max,
            utterances: BTreeMap::new(),
            order: VecDeque::new(),
            floors: BTreeMap::new(),
            published: 0,
            released: 0,
        }
    }

    pub(crate) fn status(&self) -> CaptionsStatus {
        CaptionsStatus {
            preferences: self.prefs,
            published: self.published,
            utterances: self.utterances.len() as u32,
            released: self.released,
        }
    }

    fn released_already(&self, key: (AudioStreamId, u64)) -> bool {
        self.floors.get(&key.0).is_some_and(|f| key.1 <= *f)
    }

    fn entry(&mut self, key: (AudioStreamId, u64)) -> Option<&mut Utterance> {
        if self.released_already(key) {
            return None;
        }
        if !self.utterances.contains_key(&key) {
            while self.utterances.len() >= self.max as usize {
                let Some(old) = self.order.pop_front() else {
                    break;
                };
                if self.utterances.remove(&old).is_some() {
                    self.released += 1;
                    let f = self.floors.entry(old.0).or_insert(old.1);
                    *f = (*f).max(old.1);
                }
            }
            if self.released_already(key) {
                return None;
            }
            self.utterances.insert(key, Utterance::default());
            self.order.push_back(key);
        }
        self.utterances.get_mut(&key)
    }

    /// The speaker all live parts agree on.
    fn speaker(prefs: CaptionPreferences, u: &Utterance) -> Option<SpeakerId> {
        if !prefs.speakers {
            return None;
        }
        let mut live = u
            .segments
            .values()
            .filter(|s| matches!(s.status, SegmentStatus::Open | SegmentStatus::Closed))
            .map(|s| s.attribution.speaker());
        let first = live.next()??;
        live.all(|s| s == Some(first)).then_some(first)
    }

    fn publish(u: &mut Utterance, caption: Caption) -> Option<Publish> {
        let interval = u.interval?;
        if u.shown.as_ref() == Some(&caption) {
            return None;
        }
        let revision = u.next;
        u.next = u.next.saturating_add(1);
        let supersedes = revision.checked_sub(1).filter(|_| u.shown.is_some());
        u.shown = Some(caption.clone());
        Some(Publish {
            caption,
            revision,
            supersedes,
            interval,
        })
    }

    /// A transcript revision of the session.
    pub(crate) fn transcript(&mut self, r: &TranscriptRevision) -> Option<Publish> {
        let prefs = self.prefs;
        let key = (r.meta.stream, r.meta.utterance);
        let u = self.entry(key)?;
        if u.closed || u.transcript_revision.is_some_and(|x| r.revision <= x) {
            return None;
        }
        u.transcript_revision = Some(r.revision);
        u.interval = Some(time(r.meta.time_range, r.meta.frame_range));
        let (status, text) = match r.status {
            RevisionStatus::Partial => {
                let text = r.text.full();
                if !prefs.partials || text.trim().is_empty() {
                    return None;
                }
                (CaptionStatus::Partial, text)
            }
            RevisionStatus::Final => {
                u.closed = true;
                let text = r.text.full();
                if text.trim().is_empty() && u.shown.is_none() {
                    return None;
                }
                (CaptionStatus::Final, text)
            }
            RevisionStatus::Cancelled => {
                u.closed = true;
                // Withdraw what was shown; nothing to say if nothing was.
                u.shown.as_ref()?;
                (CaptionStatus::Abandoned, r.text.committed.clone())
            }
        };
        let caption = Caption {
            stream: key.0,
            utterance: key.1,
            transcript_revision: r.revision,
            status,
            text,
            speaker: Self::speaker(prefs, u),
        };
        let p = Self::publish(u, caption);
        if p.is_some() {
            self.published += 1;
        }
        p
    }

    /// A speaker segment of the session (only matters when captions show
    /// speakers). A change of the agreed speaker republishes the caption.
    pub(crate) fn segment(&mut self, s: &SpeakerSegment) -> Option<Publish> {
        let prefs = self.prefs;
        if !prefs.speakers {
            return None;
        }
        let key = (s.stream, s.utterance);
        let u = self.entry(key)?;
        if u.segments
            .get(&s.id)
            .is_some_and(|old| s.revision <= old.revision)
        {
            return None;
        }
        u.segments.insert(s.id, s.clone());
        let mut caption = u.shown.clone()?;
        caption.speaker = Self::speaker(prefs, u);
        let p = Self::publish(u, caption);
        if p.is_some() {
            self.published += 1;
        }
        p
    }
}
