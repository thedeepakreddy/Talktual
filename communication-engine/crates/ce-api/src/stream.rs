//! Resumable event streams (ADR-0040 §Streams).
//!
//! A stream follows one session's engine events. Every item it holds has a
//! stream-local sequence number starting at 1; that number is the cursor.
//!
//! * **Order.** Items are appended in the order the engine published them;
//!   sequence numbers never repeat and never go back.
//! * **Duplicates.** An engine event already appended (same event id) is
//!   dropped. A connection never receives a sequence twice; a client that
//!   resumes after cursor `n` receives `n + 1` onwards again, so clients
//!   drop any sequence they hold (the SDK does).
//! * **Backpressure.** Delivery is credit based: the server sends at most
//!   the credit the client granted, then holds items in a bounded buffer.
//!   When the buffer is full the oldest item is evicted. The next frame
//!   delivered says which sequences were `skipped`; nothing is invented to
//!   fill the hole.
//! * **Gaps.** When the gateway's own engine subscription lags, every open
//!   stream gets a `gap` item with the number of engine events missed.
//! * **Terminal.** `end` is the last item (cancelled, session closed,
//!   shutdown); nothing follows it. A stream stays resumable until the
//!   gateway evicts it to make room.
//! * **Privacy.** Data of `personal` and `content` events is delivered only
//!   when the stream asked for content and the principal holds
//!   `content:read`; otherwise the item carries the kind and
//!   `redacted: true`. `biometric` and `secret` data is never delivered.

use std::collections::VecDeque;

use ce_core::event::{EventEnvelope, EventPayload};
use ce_core::ids::{EventId, SessionId};
use ce_core::privacy::DataClass;
use ce_core::session::SessionState;
use serde::Serialize;
use serde_json::Value;

use crate::auth::ProjectId;
use crate::contract::API_VERSION;
use crate::error::ApiError;

/// An inclusive range of sequence numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SeqRange {
    /// First.
    pub from: u64,
    /// Last.
    pub to: u64,
}

/// Why a gap item was appended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    /// The gateway's engine subscription fell behind and lost events.
    EngineLagged,
}

/// Why a stream ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The client cancelled it.
    Cancelled,
    /// Its session closed or failed.
    SessionClosed,
    /// The engine shut down.
    Shutdown,
}

/// An engine event as streams carry it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PublicEvent {
    /// Engine event schema version.
    pub schema_version: u16,
    /// Payload type, e.g. `speech`, `session_state_changed`.
    pub topic: String,
    /// Sub-kind, e.g. `transcript`; the topic when there is none.
    pub kind: String,
    /// Data class of the event.
    pub privacy: String,
    /// Public session id.
    pub session: String,
    /// Wall-clock emission time, Unix milliseconds.
    pub emitted_at_ms: u64,
    /// Set when the data was withheld.
    pub redacted: bool,
    /// The engine's event data (its accepted contract), when not withheld.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// One stream item.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "item", rename_all = "snake_case")]
pub enum StreamItem {
    /// An engine event.
    Event {
        /// The event.
        event: PublicEvent,
    },
    /// Events were lost before they reached the stream.
    Gap {
        /// Why.
        reason: GapReason,
        /// How many engine events were lost (across all sessions; which of
        /// them belonged to this session is not known).
        missed: u64,
    },
    /// The stream ended; nothing follows.
    End {
        /// Why.
        reason: EndReason,
    },
}

/// A stream item on the wire.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StreamFrame {
    /// Major version.
    pub v: u32,
    /// Stream id.
    pub stream: String,
    /// Sequence number (the cursor).
    pub seq: u64,
    /// The item.
    #[serde(flatten)]
    pub item: StreamItem,
    /// Set on the `end` item.
    pub terminal: bool,
    /// Sequences evicted before this frame could be delivered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<SeqRange>,
}

/// What a resume found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResumeInfo {
    /// Stream id.
    pub stream: String,
    /// The cursor resumed after.
    pub after: u64,
    /// The next sequence the stream will assign.
    pub next_seq: u64,
    /// The oldest sequence still held, if any.
    pub earliest: Option<u64>,
    /// Sequences after the cursor that are gone.
    pub gap: Option<SeqRange>,
    /// Whether the stream has ended.
    pub ended: bool,
    /// Credit granted.
    pub credit: u32,
}

/// Public view of a stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StreamView {
    /// Stream id.
    pub stream: String,
    /// Public session id.
    pub session: String,
    /// Whether content data is delivered.
    pub include_content: bool,
    /// Buffer capacity.
    pub capacity: u32,
    /// Credit granted.
    pub credit: u32,
    /// Next sequence.
    pub next_seq: u64,
    /// Whether it ended.
    pub ended: bool,
}

/// Classify an envelope for a stream: `(topic, kind, data)`.
fn flatten(env: &EventEnvelope) -> (String, String, Value) {
    let payload = serde_json::to_value(&env.payload).unwrap_or(Value::Null);
    let topic = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let data = payload.get("data").cloned().unwrap_or(Value::Null);
    let kind = [
        "audio_event",
        "analysis_event",
        "speech_event",
        "semantic_event",
        "translation_event",
        "delivery_event",
        "conversation_event",
        "memory_event",
        "route_event",
        "modality_event",
        "type", // orchestration events
    ]
    .iter()
    .find_map(|k| data.get(*k).and_then(Value::as_str))
    .unwrap_or(&topic)
    .to_owned();
    (topic, kind, data)
}

fn class_name(class: DataClass) -> String {
    serde_json::to_value(class)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Whether an event of `class` may carry its data on a stream.
pub fn data_allowed(class: DataClass, include_content: bool) -> bool {
    match class {
        DataClass::Public | DataClass::Operational => true,
        DataClass::Personal | DataClass::Content => include_content,
        // Biometric, secret and any class added later: never.
        _ => false,
    }
}

/// Map an engine event for a stream on `session`.
pub fn public_event(env: &EventEnvelope, session: &str, include_content: bool) -> PublicEvent {
    let (topic, kind, data) = flatten(env);
    let allowed = data_allowed(env.privacy, include_content);
    PublicEvent {
        schema_version: env.schema_version,
        topic,
        kind,
        privacy: class_name(env.privacy),
        session: session.to_owned(),
        emitted_at_ms: env.emitted_at.unix_nanos() / 1_000_000,
        redacted: !allowed,
        data: allowed.then_some(data),
    }
}

/// Whether the envelope closes its session.
pub fn closes_session(env: &EventEnvelope) -> bool {
    matches!(
        env.payload,
        EventPayload::SessionStateChanged {
            to: SessionState::Closed | SessionState::Failed,
            ..
        }
    )
}

/// One stream's state.
#[derive(Debug)]
pub struct StreamState {
    pub(crate) id: String,
    pub(crate) project: ProjectId,
    pub(crate) session: String,
    pub(crate) session_id: SessionId,
    pub(crate) include_content: bool,
    items: VecDeque<(u64, StreamItem)>,
    capacity: u32,
    next_seq: u64,
    ended: bool,
    delivered: u64,
    credit: u32,
    pub(crate) attached: Option<u64>,
    metered: u64,
    first_deliveries: u64,
    recent_ids: VecDeque<EventId>,
    duplicates: u64,
}

impl StreamState {
    /// A new, empty stream.
    pub(crate) fn new(
        id: String,
        project: ProjectId,
        session: String,
        session_id: SessionId,
        include_content: bool,
        capacity: u32,
        credit: u32,
    ) -> Self {
        Self {
            id,
            project,
            session,
            session_id,
            include_content,
            items: VecDeque::new(),
            capacity: capacity.max(1),
            next_seq: 1,
            ended: false,
            delivered: 0,
            credit: credit.min(capacity.max(1)),
            attached: None,
            metered: 0,
            first_deliveries: 0,
            recent_ids: VecDeque::new(),
            duplicates: 0,
        }
    }

    /// Whether the stream ended.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Public view.
    pub fn view(&self) -> StreamView {
        StreamView {
            stream: self.id.clone(),
            session: self.session.clone(),
            include_content: self.include_content,
            capacity: self.capacity,
            credit: self.credit,
            next_seq: self.next_seq,
            ended: self.ended,
        }
    }

    /// The oldest sequence held.
    pub fn earliest(&self) -> Option<u64> {
        self.items.front().map(|(s, _)| *s)
    }

    /// Engine events dropped as duplicates.
    pub fn duplicates(&self) -> u64 {
        self.duplicates
    }

    /// Items delivered for the first time (an independent count for usage
    /// reconciliation).
    pub fn first_deliveries(&self) -> u64 {
        self.first_deliveries
    }

    /// Append an item. Returns false once the stream ended.
    pub fn push(&mut self, item: StreamItem) -> bool {
        if self.ended {
            return false;
        }
        if matches!(item, StreamItem::End { .. }) {
            self.ended = true;
        }
        if self.items.len() >= self.capacity as usize {
            self.items.pop_front();
        }
        self.items.push_back((self.next_seq, item));
        self.next_seq += 1;
        true
    }

    /// Append an engine event unless it was seen already.
    pub fn push_event(&mut self, env: &EventEnvelope) -> bool {
        if self.recent_ids.contains(&env.id) {
            self.duplicates += 1;
            return false;
        }
        if self.recent_ids.len() >= self.capacity as usize {
            self.recent_ids.pop_front();
        }
        self.recent_ids.push_back(env.id);
        let event = public_event(env, &self.session, self.include_content);
        let pushed = self.push(StreamItem::Event { event });
        if pushed && closes_session(env) {
            self.push(StreamItem::End {
                reason: EndReason::SessionClosed,
            });
        }
        pushed
    }

    /// Frames deliverable now within the credit, oldest first. Returns the
    /// frames and the range delivered for the first time (for metering).
    pub fn deliver(&mut self) -> (Vec<StreamFrame>, Option<SeqRange>) {
        let mut out = Vec::new();
        let mut fresh: Option<SeqRange> = None;
        if self.attached.is_none() {
            return (out, fresh);
        }
        for (seq, item) in &self.items {
            if self.credit == 0 {
                break;
            }
            if *seq <= self.delivered {
                continue;
            }
            let skipped = (*seq > self.delivered + 1).then(|| SeqRange {
                from: self.delivered + 1,
                to: seq - 1,
            });
            out.push(StreamFrame {
                v: API_VERSION,
                stream: self.id.clone(),
                seq: *seq,
                terminal: matches!(item, StreamItem::End { .. }),
                item: item.clone(),
                skipped,
            });
            self.delivered = *seq;
            self.credit -= 1;
            if *seq > self.metered {
                self.first_deliveries += 1;
                self.metered = *seq;
                fresh = Some(match fresh {
                    Some(r) => SeqRange {
                        from: r.from,
                        to: *seq,
                    },
                    None => SeqRange {
                        from: *seq,
                        to: *seq,
                    },
                });
            }
        }
        (out, fresh)
    }

    /// Add credit (saturating at the capacity).
    pub fn add_credit(&mut self, credit: u32) -> u32 {
        self.credit = self.credit.saturating_add(credit).min(self.capacity);
        self.credit
    }

    /// Attach a connection, resuming after `after`.
    pub fn resume(&mut self, conn: u64, after: u64, credit: u32) -> Result<ResumeInfo, ApiError> {
        if after >= self.next_seq {
            return Err(ApiError::invalid(
                "stream.cursor_ahead",
                "the cursor is beyond the last sequence this stream assigned",
            )
            .detail("next_seq", self.next_seq));
        }
        self.attached = Some(conn);
        self.delivered = after;
        self.credit = credit.min(self.capacity);
        let earliest = self.earliest();
        let gap = match earliest {
            Some(e) if e > after + 1 => Some(SeqRange {
                from: after + 1,
                to: e - 1,
            }),
            None if self.next_seq > after + 1 => Some(SeqRange {
                from: after + 1,
                to: self.next_seq - 1,
            }),
            _ => None,
        };
        Ok(ResumeInfo {
            stream: self.id.clone(),
            after,
            next_seq: self.next_seq,
            earliest,
            gap,
            ended: self.ended,
            credit: self.credit,
        })
    }

    /// Attach for the first time (nothing delivered yet).
    pub(crate) fn attach_new(&mut self, conn: u64) {
        self.attached = Some(conn);
        self.delivered = 0;
    }

    /// Detach (the connection went away). Credit is dropped with it.
    pub fn detach(&mut self) {
        self.attached = None;
        self.credit = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(cap: u32, credit: u32) -> StreamState {
        let mut s = StreamState::new(
            "stm_1".into(),
            ProjectId::new("p").unwrap(),
            "ses_x".into(),
            SessionId::from_uuid(uuid::Uuid::nil()),
            false,
            cap,
            credit,
        );
        s.attach_new(1);
        s
    }

    fn gap() -> StreamItem {
        StreamItem::Gap {
            reason: GapReason::EngineLagged,
            missed: 1,
        }
    }

    fn seqs(frames: &[StreamFrame]) -> Vec<u64> {
        frames.iter().map(|f| f.seq).collect()
    }

    #[test]
    fn credit_bounds_delivery_and_eviction_is_reported_as_skipped() {
        let mut s = st(3, 2);
        for _ in 0..2 {
            s.push(gap());
        }
        let (f, fresh) = s.deliver();
        assert_eq!(seqs(&f), [1, 2]);
        assert_eq!(fresh, Some(SeqRange { from: 1, to: 2 }));
        // No credit: items wait; the buffer keeps the newest three.
        for _ in 0..5 {
            s.push(gap());
        }
        assert!(s.deliver().0.is_empty());
        assert_eq!(s.earliest(), Some(5));
        s.add_credit(10);
        let (f, _) = s.deliver();
        assert_eq!(seqs(&f), [5, 6, 7]);
        assert_eq!(f[0].skipped, Some(SeqRange { from: 3, to: 4 }));
        assert_eq!(f[1].skipped, None);
    }

    #[test]
    fn resume_redelivers_after_the_cursor_and_reports_lost_ranges() {
        let mut s = st(4, 4);
        for _ in 0..3 {
            s.push(gap());
        }
        assert_eq!(seqs(&s.deliver().0), [1, 2, 3]);
        s.detach();
        for _ in 0..3 {
            s.push(gap());
        }
        // Client held 2 (lost 3 in transit): 3 comes again, then 4..6.
        let info = s.resume(2, 2, 4).unwrap();
        assert_eq!(info.earliest, Some(3));
        assert_eq!(info.gap, None);
        let (f, fresh) = s.deliver();
        assert_eq!(seqs(&f), [3, 4, 5, 6]);
        // 3 was metered before; only 4..6 are first deliveries.
        assert_eq!(fresh, Some(SeqRange { from: 4, to: 6 }));
        assert_eq!(s.first_deliveries(), 6);
        // A cursor older than the buffer reports the hole.
        let info = s.resume(3, 0, 1).unwrap();
        assert_eq!(info.gap, Some(SeqRange { from: 1, to: 2 }));
        assert_eq!(s.resume(3, 99, 1).unwrap_err().code, "stream.cursor_ahead");
    }

    #[test]
    fn end_is_terminal_and_last() {
        let mut s = st(8, 8);
        s.push(gap());
        assert!(s.push(StreamItem::End {
            reason: EndReason::Cancelled
        }));
        assert!(!s.push(gap()));
        let (f, _) = s.deliver();
        assert_eq!(seqs(&f), [1, 2]);
        assert!(f[1].terminal && !f[0].terminal);
        assert!(s.ended());
    }

    #[test]
    fn detached_streams_deliver_nothing() {
        let mut s = st(8, 8);
        s.push(gap());
        s.detach();
        assert!(s.deliver().0.is_empty());
        assert_eq!(s.view().credit, 0);
    }

    #[test]
    fn privacy_classes_gate_data() {
        assert!(data_allowed(DataClass::Operational, false));
        assert!(!data_allowed(DataClass::Content, false));
        assert!(data_allowed(DataClass::Content, true));
        assert!(!data_allowed(DataClass::Biometric, true));
        assert!(!data_allowed(DataClass::Secret, true));
    }

    #[test]
    fn frames_keep_their_wire_shape() {
        let f = StreamFrame {
            v: 1,
            stream: "stm_1".into(),
            seq: 7,
            item: StreamItem::End {
                reason: EndReason::SessionClosed,
            },
            terminal: true,
            skipped: Some(SeqRange { from: 5, to: 6 }),
        };
        assert_eq!(
            serde_json::to_value(&f).unwrap(),
            serde_json::json!({
                "v": 1, "stream": "stm_1", "seq": 7, "item": "end",
                "reason": "session_closed", "terminal": true,
                "skipped": {"from": 5, "to": 6}
            })
        );
    }
}
