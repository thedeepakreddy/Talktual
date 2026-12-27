# Events, commands and bounded queues

## Envelope

```text
EventEnvelope {
  schema_version: u16      // EVENT_SCHEMA_VERSION = 1
  id: EventId              // unique
  sequence: u64            // total order within one runtime, starts at 1
  emitted_at: WallTime     // UTC ns, informational, may jump
  monotonic: MonotonicTime // ns since the runtime clock origin, never decreases
  source: Runtime | Module(ModuleId)
  session_id, correlation_id, causation_id: Option<…>
  privacy: DataClass       // classification of the payload
  payload: EventPayload    // {"type": "...", "data": {...}}
}
```

Payloads are a closed, typed, `#[non_exhaustive]` enum: `RuntimeStarting`,
`RuntimeStarted`, `RuntimeStopping`, `RuntimeStopped`, `ShutdownCompleted`,
`RuntimeStateChanged`, `ModuleRegistered`, `ModuleStateChanged`,
`CapabilityRegistered`, `SessionCreated`, `SessionStateChanged`,
`HealthChanged`, `RuntimeError`, `QueueSaturated`, `Audio(AudioEvent)`
(Phase 2, topic `Audio`), `Analysis(AnalysisEvent)` (Phase 3, topic
`Analysis`, see [audio-intelligence.md](audio-intelligence.md)),
`Speech(SpeechEvent)` (Phase 4, topic `Speech`, see [speech.md](speech.md);
the envelope's `privacy` is `Content` for transcripts and `Personal` for
language observations), `Semantic(SemanticEvent)` (Phase 5, topic
`Semantic`, see [semantic.md](semantic.md); `Content` for observations,
`Operational` for lifecycle, context and rejection events),
`Translation(TranslationEvent)` (Phase 6, topic `Translation`, see
[translation.md](translation.md); `Content` for results, `Operational`
for lifecycle, withdrawal, unavailable and rejection events),
`Orchestration(OrchestrationEvent)` (Phase 7, topic `Orchestration`, see
[orchestration.md](orchestration.md); always `Operational`: pipeline
lifecycle, stage start/degrade/end, stale-output rejection, causal,
timeline and deadline findings, ids and counts only),
`Delivery(DeliveryEvent)` (Phase 9, topic `Delivery`, see
[delivery.md](delivery.md); always `Operational`: output start and end,
acceptance and rejection, synthesis start, chunk rejections and gaps,
playback start, progress, pause, resume, starvation, route changes,
policy revocation, and exactly one `ended` per accepted delivery; never
text or audio), `Conversation(ConversationEvent)` (Phase 10, topic
`Conversation`, see ADR-0036; tag `conversation_event`; `Personal` for
speakers, segments, turns, overlaps and corrections, `Operational` for
started, limit reached, reset and stopped; never text; each names the
transcript event that caused it), `Memory(MemoryEvent)` (Phase 11,
topic `Memory`, see ADR-0037; tag `memory_event`; always `Operational`:
started (generation, classes, retention, policy fingerprint), limit
reached, expired (a count), quarantined (a journal sequence and the
failure), stopped (reason and counters) and erased (reason and the
erasure report); never content, and memory never records its own
events), `Route(RouteEvent)` (Phase 12, topic `Route`, see ADR-0038; tag
`route_event`; always `Operational`: decided (or refused), fallback used,
circuit changed, saturated, recovered, rejected and exactly one outcome
per execution that reached an adapter; never content; adapter ids are
replaced by `adapter-<index>` under `redact_providers`; published only
while a route policy applies, and not recorded by memory),
`Modality(ModalityEvent)` (Phase 13, topic `Modality`, see ADR-0039;
published only for a session whose host started modalities: started,
observation, gap, permission changed, device changed, source changed,
capturing (the capture indicator), health and stopped. Observations
carrying OCR text or captions are `Content`; frame references and
everything else are `Operational`. No device names, keys or pixels;
session-only and not recorded by memory) and `Module(ModuleEvent)`.

**Phase 7 ordering notes**:
* Stage events of a stream's current worker are published in that
  worker's order. Outputs of earlier worker generations are never
  published.
* Orchestration findings follow the stage event they concern.
* Data channels are polled fairly, so the relative order of events from
  *different* channels is not fixed. Use the envelope `sequence` and the
  causal identifiers (utterance, revision, source), never arrival order
  across channels.

**Module events** (provisional) carry a namespaced `EventName`, a module-owned
attribute schema version and structured attributes. Modules submit a
`ModuleEventDraft`; the runtime assigns sequence, timestamps and source, so a
module cannot forge runtime events. Typed per-module payload schemas are a
later-phase decision.

## Versioning

Adding a payload variant or an optional field is compatible and keeps
`schema_version`. Anything else increments it. `EventEnvelope::check_schema`
rejects other versions; unknown payload types fail to deserialize. Both map to
the `Serialization` error category. Every event observed in the integration
tests is round-tripped through JSON.

## Ordering guarantees

* The core assigns `sequence` from one counter in dispatch order.
* Every observer — each external subscription and each module mailbox —
  receives events in strictly increasing `sequence` order. No duplicates.
* Observers may **miss** events under saturation, but never silently (below).
* Events caused by one command are dispatched while that command is processed,
  so they are contiguous in the order relative to that command's other events.
* Module events are ordered by the time the core dequeues them from ingress.
* Timestamps never define order; `sequence` does.

## Correlation

* Each command carries a `CorrelationId` (fresh, or caller-supplied via
  `Engine::execute_correlated`). Runtime events dispatched while handling it
  carry it.
* A session's `correlation_id` is the correlation id of the command that
  created it; session-scoped runtime events carry the session id and that
  correlation id.
* `ModuleEventDraft::caused_by(&event)` propagates session and correlation and
  sets `causation_id`, building a causal chain.

## Commands

`Command` is a serializable enum: `Start`, `CreateSession`, `CloseSession`,
`ListCapabilities`, `QueryHealth`, `Shutdown`. `Command::validate` checks
arguments; the runtime checks state. Commands are processed one at a time by
the core, so a long `Start` (bounded by module operation timeouts) delays
later commands — which is what the command admission policy is for. Module
registration is a separate facade call because it carries code (a factory).

## Bounded queues and overflow policies

| Queue | Capacity (default) | When full | Visibility |
| --- | --- | --- | --- |
| Commands (host → core) | `command_queue_capacity` (64) | `command_admission`: `Reject` immediately, or `WaitUpTo{timeout_ms}` (default 500 ms) then reject | `QueueSaturated` error (retryable); `commands_rejected` metric; coalesced `QueueSaturated{Command}` event |
| Event ingress (modules → core) | `event_ingress_capacity` (256) | `emit` returns `QueueSaturated` immediately (never blocks a module) | metric `events_rejected_ingress`; coalesced `QueueSaturated{EventIngress}` event |
| Subscriber (core → host) | `event_broadcast_capacity` (1024) per subscriber | oldest events overwritten for that subscriber only | next `recv` returns `Lagged{missed}`; metric; `QueueSaturated{Subscriber}` event |
| Module mailbox (core → module) | `module_mailbox_capacity` (128) | `module_mailbox_overflow`: `DropNewest` or `FailModule` | metric `events_dropped_mailbox`; `QueueSaturated{ModuleMailbox}` once per saturation episode, or module `Failed` |
| Module task spawns | `module_task_queue_capacity` (16), at most `max_tasks_per_module` (32) live tasks | `spawn` returns `QueueSaturated` | error to the module |
| Module control | 4 (internal) | lifecycle ops are serialized, so it cannot fill | — |

The dispatcher **never blocks** on a subscriber or module: one slow consumer
cannot stall the others. Every capacity is a `QueueCapacity` (1..=65 536), so
"unbounded" cannot be configured. Saturation events are coalesced so that
reporting saturation cannot itself flood the system: a mailbox reports once
per episode (reset when a delivery succeeds); ingress and command saturation
are reported by the core when it next runs.

Tests: `tests/backpressure.rs` covers each row above.
