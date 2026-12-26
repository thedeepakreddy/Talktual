//! Wire protocol between Talktual (browser) and the bridge (version 1).
//!
//! One WebSocket per push / listening session:
//!
//! ```text
//! client → {"type":"start","lang":"en-US","sampleRate":48000,"segmentation":"continuous"}
//! bridge → {"type":"ready", ...}
//! client → binary frames: mono PCM, signed 16-bit little-endian, at sampleRate
//! bridge → {"type":"utterance"} {"type":"partial"} … {"type":"final"} {"type":"activity"}
//! client → {"type":"stop"}        (graceful: everything sent so far is recognized)
//! bridge → remaining finals, then {"type":"end"}
//! client → {"type":"abort"}       (discard; the bridge replies {"type":"end","aborted":true})
//! ```
//!
//! Optional diagnostics (the Engine Lab page): `{"type":"info"}` and
//! `{"type":"health"}` at any time; `"diagnostics": true` in `start` adds every
//! CE event of the session (`ce-event`) and a status snapshot every second
//! (`status`); `"analysis": true` runs Phase 3 analysis in continuous mode
//! too; `{"type":"reset"}` resets the recognizer. Clients that do not ask
//! for diagnostics see exactly the v1 messages above.
//!
//! Phase 5 (optional): `"semantics": true` in `start` runs CE semantic
//! interpretation (the deterministic rule adapter, in process) on the
//! session's transcripts; its events arrive as `ce-event`s with topic
//! `semantic` when diagnostics are on, and `status` gains `semantic`.
//! `{"type":"reset-context"}` clears the semantic context and
//! `{"type":"confirm","observation":"…"}` records a user confirmation.
//!
//! Phase 10 (optional): `"conversation": true` in `start` assembles the
//! session's transcripts into speaker segments, turns and overlaps; its
//! events arrive as `ce-event`s with topic `conversation` when diagnostics
//! are on, and `status` gains `conversation`. A single microphone gives no
//! speaker evidence, so segments are *unknown* until the user says who is
//! speaking: `"speaker":"Alice"` in `start` (from the first audio),
//! `{"type":"speaker","label":"Alice"}` (from now on),
//! `{"type":"speaker","unknown":true}` (nobody known) or
//! `{"type":"speaker"}` (clear the assertion). Labels are names the user
//! chose, never identities.
//!
//! Phase 11 (optional): `"memory": <MemoryPolicy>` in `start` is the
//! user's opt-in (`Retention` consent, recorded when `start` arrives) to
//! keep this session's events in CE memory for the policy's purpose. The
//! session's retention is then `session`, and after `end` the session stays
//! open (recording stopped) so it can be rewound: until the next `start`,
//! `abort` or the socket closing, which close the session and erase its
//! memory. Replies are `{"type":"memory","op":…,"result":…}` (CE JSON):
//! `{"type":"memory-status"}`, `{"type":"memory-stop"}`,
//! `{"type":"timeline","query":<TimelineQuery>}`,
//! `{"type":"rewind-open","request":<RewindRequest>}`,
//! `{"type":"rewind-step","cursor":1,"step":<StepRequest>}`,
//! `{"type":"rewind-seek","cursor":1,"position":<ns>}`,
//! `{"type":"rewind-close","cursor":1}` and `{"type":"memory-erase"}`.
//! `{"type":"memory-revoke"}` withdraws the consent: memory is erased at
//! once and stays unavailable for the session. Memory events arrive as
//! `ce-event`s with topic `memory`; `status` gains `memory`.
//! Phase 12 (optional): `"routes": {…}` in `start` is a CE `RoutePolicy`
//! (snake_case fields, unknown ones refused), applied to the session before
//! the recognizer starts. Its events arrive as `ce-event`s with topic
//! `route` when diagnostics are on, `status` gains `routes`, and `end`
//! follows the route's outcome. `{"type":"routes"}` replies
//! `{"type":"routes", …RouteStatus}` for a running session. The bridge adds
//! no circuit, retry or budget values of its own: what `routes` does not
//! set does not apply.
//!
//! Phase 13 (optional): `"modalities": <ModalityPolicy>` in `start`
//! (snake_case fields, unknown ones refused) starts the session's
//! modalities before the microphone stream opens. The browser microphone
//! is the audio modality: one scoped device, its permission derived from
//! the `Capture` consent the `start` records. Visual frames are references
//! the client describes (no pixels travel), OCR results are what a client
//! adapter produced, and captions come from the session's own transcripts.
//! Modality events arrive as `ce-event`s with topic `modality` when
//! diagnostics are on, `status` gains `modality`, and replies are
//! `{"type":"modality","op":…,"result":…}` (CE JSON):
//! `{"type":"modality-status"}`, `{"type":"modality-stop"}`,
//! `{"type":"modality-source","spec":<SourceSpec>}`,
//! `{"type":"modality-source-state","source":1,"state":<SourceState>}`,
//! `{"type":"modality-permission","report":<PermissionReport>}`,
//! `{"type":"modality-submit","input":<ModalityInput>}` and
//! `{"type":"modality-negotiate","device":1,"preference":<FormatPreference>,"channels":"native"}`.
//!
//! Text is the recognizer's own output (the sherpa-onnx model emits
//! upper-case words without punctuation); presentation is the client's job.

use ce_core::audio::{ChannelMode, FormatPreference};
use ce_core::memory::{CursorId, MemoryPolicy, RewindRequest, StepRequest, TimelineQuery};
use ce_core::modality::{
    ModalityInput, ModalityPolicy, PermissionReport, ScopedDeviceId, SourceId, SourceSpec,
    SourceState,
};
use ce_core::route::{RoutePolicy, RouteStatus};
use ce_core::time::MonotonicTime;
use serde::{Deserialize, Serialize};

/// Protocol version.
pub const PROTOCOL: u32 = 1;

/// How utterances are delimited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Segmentation {
    /// Feed everything; utterances end on the model's endpoint or the end
    /// of input (push-to-talk).
    #[default]
    Continuous,
    /// Phase 3 activity hints delimit utterances (hands-free listening).
    Activity,
}

/// Client → bridge text messages.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ClientMsg {
    /// Begin a session.
    Start {
        /// BCP-47 tag requested by the user.
        lang: String,
        /// Rate of the PCM frames that follow.
        #[serde(rename = "sampleRate")]
        sample_rate: u32,
        /// Delimitation.
        #[serde(default)]
        segmentation: Segmentation,
        /// Stream every CE event of the session and periodic status.
        #[serde(default)]
        diagnostics: bool,
        /// Run Phase 3 analysis even with continuous delimitation.
        #[serde(default)]
        analysis: bool,
        /// Run Phase 5 semantic interpretation of the transcripts.
        #[serde(default)]
        semantics: bool,
        /// Run Phase 10 conversation assembly on the session.
        #[serde(default)]
        conversation: bool,
        /// Who speaks on this microphone from the first audio (Phase 10;
        /// needs `conversation`).
        #[serde(default)]
        speaker: Option<String>,
        /// Keep this session's events in memory under this policy (Phase
        /// 11). Its presence is the user's `Retention` consent.
        #[serde(default)]
        memory: Option<Box<MemoryPolicy>>,
        /// Route policy of the session (Phase 12).
        #[serde(default)]
        routes: Option<Box<RoutePolicy>>,
        /// Modalities of the session (Phase 13).
        #[serde(default)]
        modalities: Option<Box<ModalityPolicy>>,
    },
    /// Graceful end.
    Stop,
    /// Discard and end.
    Abort,
    /// Recognizers, capabilities and runtime health (no audio needed).
    Info,
    /// Runtime health now.
    Health,
    /// Cancel the open utterance and reset the recognizer.
    Reset,
    /// Clear the semantic context (Phase 5).
    ResetContext,
    /// The user confirmed a semantic observation (Phase 5).
    Confirm {
        /// Observation id.
        observation: String,
    },
    /// Who speaks on this microphone from now on (Phase 10): a label the
    /// user chose, `unknown`, or neither (clear).
    Speaker {
        /// Speaker label (1..=64 characters).
        #[serde(default)]
        label: Option<String>,
        /// Nobody known speaks.
        #[serde(default)]
        unknown: bool,
    },
    /// Memory status (Phase 11).
    MemoryStatus,
    /// Stop recording; what is recorded stays retrievable (Phase 11).
    MemoryStop,
    /// One page of the timeline (Phase 11).
    Timeline {
        /// Query (defaults: everything, first page).
        #[serde(default)]
        query: TimelineQuery,
    },
    /// Open a REWIND cursor (Phase 11).
    RewindOpen {
        /// Start, classes and revision policy.
        request: RewindRequest,
    },
    /// Advance a cursor by one window (Phase 11).
    RewindStep {
        /// Cursor.
        cursor: CursorId,
        /// Window length and record bound.
        step: StepRequest,
    },
    /// Move a cursor (Phase 11).
    RewindSeek {
        /// Cursor.
        cursor: CursorId,
        /// New position, ns, on the cursor's time axis.
        position: MonotonicTime,
    },
    /// Close a cursor (Phase 11).
    RewindClose {
        /// Cursor.
        cursor: CursorId,
    },
    /// Erase this session's memory now (Phase 11).
    MemoryErase,
    /// Withdraw `Retention` consent: memory is erased at once (Phase 11).
    MemoryRevoke,
    /// The session's routing now (Phase 12).
    Routes,
    /// Modality status (Phase 13).
    ModalityStatus,
    /// Stop the session's modalities (Phase 13).
    ModalityStop,
    /// Register a visual or OCR source (Phase 13).
    ModalitySource {
        /// Kind, clock and declared capabilities.
        spec: Box<SourceSpec>,
    },
    /// A source connected, disconnected or failed (Phase 13).
    ModalitySourceState {
        /// Source.
        source: SourceId,
        /// New state.
        state: SourceState,
    },
    /// A visual permission changed on one side (Phase 13; audio is derived).
    ModalityPermission {
        /// Kind, status, side and scope.
        report: PermissionReport,
    },
    /// A frame reference or an OCR result (Phase 13).
    ModalitySubmit {
        /// The input.
        input: Box<ModalityInput>,
    },
    /// Phase 2 format negotiation for a scoped device (Phase 13).
    ModalityNegotiate {
        /// Scoped device.
        device: ScopedDeviceId,
        /// Requested format.
        #[serde(default)]
        preference: FormatPreference,
        /// Channel handling.
        #[serde(default)]
        channels: ChannelMode,
    },
}

/// Bridge → client messages.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ServerMsg {
    /// Recognition is running; send audio.
    Ready {
        /// Protocol version.
        protocol: u32,
        /// Adapter id.
        adapter: String,
        /// Model id, if any.
        model: Option<String>,
        /// Delimitation in force.
        segmentation: Segmentation,
    },
    /// An utterance opened.
    Utterance {
        /// Utterance number.
        utterance: u64,
    },
    /// A partial revision (full snapshot).
    Partial {
        /// Utterance.
        utterance: u64,
        /// Revision number.
        revision: u32,
        /// Stable text.
        committed: String,
        /// Volatile tail.
        provisional: String,
    },
    /// The final text of an utterance.
    Final {
        /// Utterance.
        utterance: u64,
        /// Text.
        text: String,
        /// Why it ended.
        reason: String,
        /// Utterance language decision (a tag) or null when CE abstained.
        language: Option<String>,
        /// Audio covered, ms.
        #[serde(rename = "durationMs")]
        duration_ms: u64,
    },
    /// An utterance was abandoned.
    Cancelled {
        /// Utterance.
        utterance: u64,
        /// Why.
        reason: String,
    },
    /// Phase 3 activity changed (activity segmentation only).
    Activity {
        /// Probable speech now.
        active: bool,
    },
    /// Non-fatal condition (dropped audio, lagging events).
    Warning {
        /// Kind.
        kind: String,
    },
    /// An error.
    Error {
        /// Stable code.
        code: String,
        /// Operational message.
        message: String,
        /// The session cannot continue.
        fatal: bool,
    },
    /// The session ended; nothing follows.
    End {
        /// Ended by `abort` (results discarded).
        aborted: bool,
    },
    /// Engine information (reply to `info`).
    Info {
        /// Protocol version.
        protocol: u32,
        /// Registered recognizers (`AsrCapabilities`, CE JSON).
        recognizers: serde_json::Value,
        /// Runtime health (`RuntimeHealth`, CE JSON).
        health: serde_json::Value,
    },
    /// Runtime health (reply to `health`).
    Health {
        /// `RuntimeHealth`, CE JSON.
        health: serde_json::Value,
    },
    /// One CE event of this session (diagnostics).
    #[serde(rename = "ce-event")]
    CeEvent {
        /// Runtime sequence number.
        sequence: u64,
        /// Payload type (`audio`, `analysis`, `speech`, `session_created`, …).
        topic: String,
        /// Inner event kind (`transcript`, `activity_changed`, …) or the topic.
        kind: String,
        /// Privacy class of the payload.
        privacy: String,
        /// The event, CE JSON.
        data: serde_json::Value,
    },
    /// Reply to a memory message (Phase 11).
    Memory {
        /// The message answered: `status`, `stop`, `timeline`,
        /// `rewind-open`, `rewind-step`, `rewind-seek`, `rewind-close`,
        /// `erase` or `revoke`.
        op: String,
        /// `MemoryStatus`, `TimelinePage`, `ReplayCursor`, `ReplayWindow`
        /// or `MemoryErasure` (CE JSON); `null` for `revoke`.
        result: serde_json::Value,
    },
    /// Periodic snapshot (diagnostics).
    Status {
        /// `AudioStreamStatus`.
        audio: serde_json::Value,
        /// `AnalysisStatus`, if analysis runs.
        analysis: serde_json::Value,
        /// `RecognitionStatus`.
        recognition: serde_json::Value,
        /// `SemanticStatus`, if semantics run (Phase 5).
        semantic: serde_json::Value,
        /// `ConversationStatus`, if a conversation runs (Phase 10).
        conversation: serde_json::Value,
        /// `MemoryStatus`, if memory was asked for (Phase 11).
        memory: serde_json::Value,
        /// `RouteStatus`, if `start` gave a route policy (Phase 12).
        routes: serde_json::Value,
        /// `ModalityStatus`, if `start` gave modalities (Phase 13).
        modality: serde_json::Value,
        /// Engine-wide `MetricsSnapshot`.
        metrics: serde_json::Value,
    },
    /// The session's routing (reply to `routes`, Phase 12).
    Routes(Box<RouteStatus>),
    /// Reply to a modality message (Phase 13).
    Modality {
        /// The message answered: `status`, `stop`, `source`,
        /// `source-state`, `permission`, `submit` or `negotiate`.
        op: String,
        /// `ModalityStatus`, `SourceStatus`, `ModalityOutcome` or
        /// `ResolvedFormat` (CE JSON).
        result: serde_json::Value,
    },
}

/// Decode little-endian i16 PCM (an odd trailing byte is ignored).
pub fn decode_pcm(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_in_the_documented_shape() {
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"start","lang":"en-US","sampleRate":48000,"segmentation":"activity"}"#,
        )
        .unwrap();
        assert_eq!(
            m,
            ClientMsg::Start {
                lang: "en-US".into(),
                sample_rate: 48_000,
                segmentation: Segmentation::Activity,
                diagnostics: false,
                analysis: false,
                semantics: false,
                conversation: false,
                speaker: None,
                memory: None,
                routes: None,
                modalities: None,
            }
        );
        let m: ClientMsg =
            serde_json::from_str(r#"{"type":"start","lang":"en","sampleRate":16000}"#).unwrap();
        assert!(matches!(
            m,
            ClientMsg::Start {
                segmentation: Segmentation::Continuous,
                ..
            }
        ));
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"stop"}"#).unwrap(),
            ClientMsg::Stop
        );
        assert!(serde_json::from_str::<ClientMsg>(r#"{"type":"bogus"}"#).is_err());
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"start","lang":"en","sampleRate":16000,"diagnostics":true,"analysis":true}"#,
        )
        .unwrap();
        assert!(matches!(
            m,
            ClientMsg::Start {
                diagnostics: true,
                analysis: true,
                ..
            }
        ));
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"info"}"#).unwrap(),
            ClientMsg::Info
        );
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"start","lang":"en","sampleRate":16000,"semantics":true}"#,
        )
        .unwrap();
        assert!(matches!(
            m,
            ClientMsg::Start {
                semantics: true,
                ..
            }
        ));
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"reset-context"}"#).unwrap(),
            ClientMsg::ResetContext
        );
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"confirm","observation":"u1.entity.0"}"#)
                .unwrap(),
            ClientMsg::Confirm {
                observation: "u1.entity.0".into()
            }
        );
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"start","lang":"en","sampleRate":16000,"conversation":true,"speaker":"Ann"}"#,
        )
        .unwrap();
        assert!(matches!(
            m,
            ClientMsg::Start {
                conversation: true,
                speaker: Some(ref l),
                ..
            } if l == "Ann"
        ));
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"speaker","label":"Alice"}"#).unwrap(),
            ClientMsg::Speaker {
                label: Some("Alice".into()),
                unknown: false
            }
        );
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"speaker"}"#).unwrap(),
            ClientMsg::Speaker {
                label: None,
                unknown: false
            }
        );
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"start","lang":"en","sampleRate":16000,"memory":{"purpose":"rewind","classes":["transcript","lifecycle"],"retention":{"kind":"session"},"on_full":"stop"}}"#,
        )
        .unwrap();
        let ClientMsg::Start {
            memory: Some(policy),
            ..
        } = m
        else {
            panic!("{m:?}")
        };
        assert_eq!(policy.purpose, "rewind");
        assert_eq!(policy.limits, ce_core::memory::MemoryLimits::default());
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"memory-erase"}"#).unwrap(),
            ClientMsg::MemoryErase
        );
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"timeline"}"#).unwrap(),
            ClientMsg::Timeline {
                query: TimelineQuery::default()
            }
        );
        assert_eq!(
            serde_json::from_str::<ClientMsg>(
                r#"{"type":"rewind-step","cursor":2,"step":{"duration_ms":5000}}"#
            )
            .unwrap(),
            ClientMsg::RewindStep {
                cursor: CursorId(2),
                step: StepRequest {
                    duration_ms: 5_000,
                    max_records: None
                }
            }
        );
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"rewind-seek","cursor":1,"position":7}"#)
                .unwrap(),
            ClientMsg::RewindSeek {
                cursor: CursorId(1),
                position: MonotonicTime::from_nanos(7)
            }
        );
        assert!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"rewind-open","request":{}}"#).is_err(),
            "the revision policy is the host's choice"
        );
        let r = serde_json::to_value(ServerMsg::Memory {
            op: "erase".into(),
            result: serde_json::json!({"records": 3}),
        })
        .unwrap();
        assert_eq!(r["type"], "memory");
        assert_eq!(r["op"], "erase");
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"start","lang":"en","sampleRate":16000,"routes":{"prefer":["ce.asr.scripted"]}}"#,
        )
        .unwrap();
        assert!(matches!(
            m,
            ClientMsg::Start { routes: Some(ref p), .. }
                if p.prefer == ["ce.asr.scripted"] && p.circuit.is_none() && p.retry.is_none()
        ));
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"routes"}"#).unwrap(),
            ClientMsg::Routes
        );
        // Phase 13.
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"start","lang":"en","sampleRate":16000,"modalities":{"enabled":["audio","captions"],"captions":{"partials":false,"speakers":true}}}"#,
        )
        .unwrap();
        assert!(matches!(
            m,
            ClientMsg::Start { modalities: Some(ref p), .. }
                if p.enabled.len() == 2 && p.captions.is_some_and(|c| c.speakers && !c.partials)
        ));
        assert!(
            serde_json::from_str::<ClientMsg>(
                r#"{"type":"start","lang":"en","sampleRate":16000,"modalities":{"enabled":["audio"],"limit":{}}}"#
            )
            .is_err(),
            "unknown policy fields are refused"
        );
        for t in ["modality-status", "modality-stop"] {
            assert!(serde_json::from_str::<ClientMsg>(&format!(r#"{{"type":"{t}"}}"#)).is_ok());
        }
        assert_eq!(
            serde_json::from_str::<ClientMsg>(
                r#"{"type":"modality-source-state","source":2,"state":{"state":"failed","code":"camera_busy"}}"#
            )
            .unwrap(),
            ClientMsg::ModalitySourceState {
                source: SourceId(2),
                state: SourceState::Failed {
                    code: "camera_busy".into()
                }
            }
        );
        assert!(matches!(
            serde_json::from_str::<ClientMsg>(
                r#"{"type":"modality-permission","report":{"modality":"visual_frame","status":"granted","source":"user","scope":{"scope":"session"}}}"#
            )
            .unwrap(),
            ClientMsg::ModalityPermission { .. }
        ));
        assert_eq!(
            serde_json::from_str::<ClientMsg>(r#"{"type":"modality-negotiate","device":1}"#)
                .unwrap(),
            ClientMsg::ModalityNegotiate {
                device: ScopedDeviceId(1),
                preference: FormatPreference::default(),
                channels: ChannelMode::Native
            }
        );
        let r = serde_json::to_value(ServerMsg::Modality {
            op: "status".into(),
            result: serde_json::json!({"generation": 1}),
        })
        .unwrap();
        assert_eq!(r["type"], "modality");
        assert_eq!(r["op"], "status");
        let e = serde_json::to_value(ServerMsg::CeEvent {
            sequence: 3,
            topic: "speech".into(),
            kind: "transcript".into(),
            privacy: "content".into(),
            data: serde_json::json!({}),
        })
        .unwrap();
        assert_eq!(e["type"], "ce-event");
        let s = serde_json::to_value(ServerMsg::Final {
            utterance: 1,
            text: "HELLO".into(),
            reason: "stream_end".into(),
            language: None,
            duration_ms: 900,
        })
        .unwrap();
        assert_eq!(s["type"], "final");
        assert_eq!(s["durationMs"], 900);
        assert_eq!(decode_pcm(&[1, 0, 0xff, 0x7f, 9]), vec![1, i16::MAX]);
    }
}
