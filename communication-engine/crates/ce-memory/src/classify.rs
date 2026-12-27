//! Which events memory may record, and where they sit on the timeline.

use ce_core::audio::AudioEvent;
use ce_core::conversation::ConversationEvent;
use ce_core::event::EventPayload;
use ce_core::ids::AudioStreamId;
use ce_core::intel::AnalysisEvent;
use ce_core::memory::MemoryClass;
use ce_core::privacy::DataClass;
use ce_core::semantic::SemanticEvent;
use ce_core::speech::SpeechEvent;
use ce_core::time::MonotonicTime;
use ce_core::translation::TranslationEvent;

/// The memory class of an event, or `None` when memory never records it.
///
/// Memory's own events, runtime, module, health, diagnostics, analysis,
/// orchestration, routing, delivery and modality events are never recorded
/// (modality observations, OCR text and captions included: ADR-0039 keeps
/// them session-only). Speech queue pressure is diagnostic and is not
/// recorded either.
pub fn classify(payload: &EventPayload) -> Option<MemoryClass> {
    match payload {
        EventPayload::Speech(SpeechEvent::Transcript(_)) => Some(MemoryClass::Transcript),
        EventPayload::Speech(SpeechEvent::QueuePressure { .. }) => None,
        EventPayload::Speech(_) => Some(MemoryClass::Lifecycle),
        EventPayload::Conversation(_) => Some(MemoryClass::Conversation),
        EventPayload::Semantic(_) => Some(MemoryClass::Semantic),
        EventPayload::Translation(_) => Some(MemoryClass::Translation),
        EventPayload::SessionCreated | EventPayload::SessionStateChanged { .. } => {
            Some(MemoryClass::Lifecycle)
        }
        EventPayload::Audio(
            AudioEvent::StreamStateChanged { .. }
            | AudioEvent::StreamFormatResolved { .. }
            | AudioEvent::StreamRerouted { .. }
            | AudioEvent::StreamInvalidated { .. }
            | AudioEvent::Discontinuity { .. },
        ) => Some(MemoryClass::Lifecycle),
        _ => None,
    }
}

/// Whether events of this data class may ever be recorded.
pub fn recordable_class(class: DataClass) -> bool {
    !matches!(class, DataClass::Biometric | DataClass::Secret)
}

/// Where an event sits: what it concerns and the interval it describes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    /// `<payload kind>.<sub kind>` (or the payload kind alone).
    pub kind: String,
    /// Stream.
    pub stream: Option<AudioStreamId>,
    /// Utterance.
    pub utterance: Option<u64>,
    /// Revision of the carried item.
    pub revision: Option<u32>,
    /// Interval described. `None` when the event describes none, or when
    /// its producer had no timing (an all-zero range).
    pub interval: Option<(MonotonicTime, MonotonicTime)>,
}

fn timed(r: (MonotonicTime, MonotonicTime)) -> Option<(MonotonicTime, MonotonicTime)> {
    (r.1 >= r.0 && !(r.0.as_nanos() == 0 && r.1.as_nanos() == 0)).then_some(r)
}

/// The anchor of an event.
pub fn anchor(payload: &EventPayload) -> Anchor {
    let base = payload.kind();
    let mut a = Anchor {
        kind: base.to_owned(),
        ..Anchor::default()
    };
    let sub = |s: &str| format!("{base}.{s}");
    match payload {
        EventPayload::Speech(e) => {
            a.kind = sub(e.kind());
            a.stream = Some(e.stream());
            match e {
                SpeechEvent::Transcript(r) => {
                    a.utterance = Some(r.meta.utterance);
                    a.revision = Some(r.revision);
                    a.interval = timed(r.meta.time_range);
                }
                SpeechEvent::UtteranceStarted { meta } => {
                    a.utterance = Some(meta.utterance);
                    a.interval = timed(meta.time_range);
                }
                _ => {}
            }
        }
        EventPayload::Conversation(e) => {
            a.kind = sub(e.kind());
            match e {
                ConversationEvent::Segment(s) => {
                    a.stream = Some(s.stream);
                    a.utterance = Some(s.utterance);
                    a.revision = Some(s.revision);
                    a.interval = timed(s.time_range);
                }
                ConversationEvent::Turn(t) => {
                    a.revision = Some(t.revision);
                    a.interval = timed((t.start, t.end.unwrap_or(t.start)));
                }
                ConversationEvent::Overlap(o) => {
                    a.revision = Some(o.revision);
                    a.interval = timed((o.start, o.end.unwrap_or(o.start)));
                }
                _ => {}
            }
        }
        EventPayload::Semantic(e) => {
            a.kind = sub(e.kind());
            a.stream = Some(e.stream());
            match e {
                SemanticEvent::Observation { observation, .. } => {
                    a.utterance = Some(observation.source.utterance);
                    a.revision = Some(observation.version);
                }
                SemanticEvent::UtteranceFinalized { utterance, .. }
                | SemanticEvent::UtteranceCancelled { utterance, .. }
                | SemanticEvent::InputRejected { utterance, .. } => {
                    a.utterance = Some(*utterance);
                }
                _ => {}
            }
        }
        EventPayload::Translation(e) => {
            a.kind = sub(e.kind());
            a.stream = Some(e.stream());
            match e {
                TranslationEvent::Result(r) => {
                    a.utterance = Some(r.source.utterance);
                    a.revision = Some(r.sequence);
                    a.interval = timed(r.source.time_range);
                }
                TranslationEvent::Withdrawn { utterance, .. }
                | TranslationEvent::Unavailable { utterance, .. }
                | TranslationEvent::InputRejected { utterance, .. } => {
                    a.utterance = Some(*utterance);
                }
                _ => {}
            }
        }
        EventPayload::Audio(e) => {
            a.kind = sub(e.kind());
            a.stream = match e {
                AudioEvent::StreamStateChanged { stream, .. }
                | AudioEvent::StreamFormatResolved { stream, .. }
                | AudioEvent::StreamRerouted { stream, .. }
                | AudioEvent::StreamInvalidated { stream, .. }
                | AudioEvent::Discontinuity { stream, .. } => Some(*stream),
                _ => None,
            };
        }
        _ => {}
    }
    a
}

/// A timed observation for the clock map: frames [start, end) and the
/// monotonic times the producer reported for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimedRange {
    /// Stream.
    pub stream: AudioStreamId,
    /// Frames.
    pub frames: (u64, u64),
    /// Reported times.
    pub times: (MonotonicTime, MonotonicTime),
}

/// The frame/time range an event reports, for the clock map. Speech and
/// analysis results carry both; nothing else is used.
pub fn timed_range(payload: &EventPayload) -> Option<TimedRange> {
    let meta = |stream, frames, times| {
        Some(TimedRange {
            stream,
            frames,
            times,
        })
    };
    match payload {
        EventPayload::Speech(SpeechEvent::Transcript(r)) => {
            meta(r.meta.stream, r.meta.frame_range, r.meta.time_range)
        }
        EventPayload::Speech(SpeechEvent::UtteranceStarted { meta: m }) => {
            meta(m.stream, m.frame_range, m.time_range)
        }
        EventPayload::Analysis(e) => {
            let m = match e {
                AnalysisEvent::ActivityChanged { meta, .. }
                | AnalysisEvent::SegmentStarted { meta, .. }
                | AnalysisEvent::SegmentEnded { meta, .. }
                | AnalysisEvent::EndpointCandidate { meta, .. }
                | AnalysisEvent::SilenceWindow { meta, .. }
                | AnalysisEvent::QualityChanged { meta, .. }
                | AnalysisEvent::ConditionChanged { meta, .. } => meta,
                _ => return None,
            };
            meta(m.stream, m.frame_range, m.time_range)
        }
        _ => None,
    }
}

/// An explicit discontinuity with the frame where audio resumed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Break {
    /// Stream.
    pub stream: AudioStreamId,
    /// Frame where audio resumed.
    pub resume_frame: u64,
    /// Frames lost, when known.
    pub lost_frames: Option<u64>,
    /// Kind label.
    pub kind: String,
}

fn context_label(c: &ce_core::intel::model::DiscontinuityContext) -> (String, Option<u64>) {
    use ce_core::audio::frame::DiscontinuityKind;
    use ce_core::intel::model::DiscontinuityContext;
    match c {
        DiscontinuityContext::Capture { kind, lost_frames } => (
            match kind {
                DiscontinuityKind::DeviceOverflow => "device_overflow",
                DiscontinuityKind::DeliveryOverflow => "delivery_overflow",
                DiscontinuityKind::StreamRestart => "stream_restart",
            }
            .to_owned(),
            *lost_frames,
        ),
        DiscontinuityContext::AnalysisDrop { .. } => ("analysis_drop".to_owned(), None),
        DiscontinuityContext::FormatChange => ("format_change".to_owned(), None),
    }
}

/// The explicit discontinuity an event reports, if any.
pub fn discontinuity(payload: &EventPayload) -> Option<Break> {
    match payload {
        EventPayload::Speech(SpeechEvent::Discontinuity {
            stream,
            context,
            resume_frame,
        }) => {
            let (kind, lost_frames) = context_label(context);
            Some(Break {
                stream: *stream,
                resume_frame: *resume_frame,
                lost_frames,
                kind,
            })
        }
        EventPayload::Analysis(AnalysisEvent::Discontinuity { meta, context }) => {
            let (kind, lost_frames) = context_label(context);
            Some(Break {
                stream: meta.stream,
                resume_frame: meta.frame_range.0,
                lost_frames,
                kind,
            })
        }
        _ => None,
    }
}

/// Upstream audio loss (a Phase 2 capture discontinuity), for gaps.
pub fn capture_loss(payload: &EventPayload) -> Option<(AudioStreamId, Option<u64>)> {
    match payload {
        EventPayload::Audio(AudioEvent::Discontinuity {
            stream,
            lost_frames,
            ..
        }) => Some((*stream, *lost_frames)),
        _ => None,
    }
}

/// The sample rate a format event resolves, for the clock map.
pub fn resolved_rate(payload: &EventPayload) -> Option<(AudioStreamId, u32)> {
    match payload {
        EventPayload::Audio(AudioEvent::StreamFormatResolved { stream, format, .. }) => {
            Some((*stream, format.delivered.sample_rate))
        }
        _ => None,
    }
}
