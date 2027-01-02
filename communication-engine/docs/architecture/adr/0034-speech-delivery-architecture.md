# ADR-0034 — Speech delivery: output driver on the existing playback stream, paced by played frames

Status: Accepted (Phase 9) · Date: 2026-12-17

## Context

Phase 9 must deliver synthesized speech through ordered, bounded,
interruptible playback, reusing the Phase 7 runtime. Three things already
exist:

* Phase 2 playback streams: `PlaybackWriter` → bounded queue → worker →
  lock-free ring → device. They handle device faults and never restart.
* Phase 7 supervision: worker threads with heartbeats, generations and
  `admit()`, an unbiased core `select!`, and reservoirs.

No synthesis provider exists. Phase 8 ships creation contracts only.

## Decision

* **New crate `ce-delivery`**, sibling to `ce-translate`:
  * a pure `ChunkAssembler` and `DeliveryController`;
  * the `SpeechSynthesizer` adapter trait and a deterministic
    `ScriptedSynthesizer`;
  * an `OutputPort` seam;
  * two supervised threads per output: the **driver** (controller,
    pacing, writes) and **synthesis** (blocking adapter calls, one job at a
    time).

  The contracts live in `ce_core::delivery`.
* **Ownership.** The host opens a playback stream with the existing API and
  **moves its `PlaybackWriter`** into `Engine::start_speech_output`.
  Device selection, format resolution and start/stop/close stay in
  Phase 2. Nobody else can write to that stream any more.
* **Pacing by device progress.**
  * The driver writes only while `written − played < lead_ms`. `played`
    comes from a new, read-only `PlaybackWriter::progress()` over the
    callback's existing atomics.
  * This bounds the audio that a pause, interrupt or revocation cannot
    recall to `lead_ms` plus one block, without touching the real-time
    callback.
  * Completion is declared only when `played ≥ end`.
* **Runtime stage.**
  * The core keeps a delivery map like the translation stage's.
  * Generations come from the engine-wide counter, and signals pass
    through `tagged_sender` and `admit()`.
  * Housekeeping detects a stalled driver and abandons it.
  * Session close stops outputs after translations and before streams.
  * Shutdown drains them.
  * Intake is a command that waits (bounded by the operation timeout) for
    the driver's synchronous acceptance.
* **Events.** `EventPayload::Delivery(DeliveryEvent)`, operational only.
  Each accepted delivery gets exactly one `DeliveryEnded`.
* **One delivery at a time per output, in order.** Interrupting requests
  and corrections are the only exceptions. Arbitration across sessions is
  not needed, because an output belongs to one session.
* **Synthesis in play order.** One synthesis job at a time, for the first
  delivery in play order that needs one. A delivery inserted ahead
  preempts the running job of a later delivery, which restarts when its
  turn comes. Without this, a correction at the head could wait forever
  behind a later, backpressured job (found by a test).
* **Not a pipeline stage.** Delivery acts on playback streams, so
  `StageKind` is unchanged; it reuses the generations, `admit()` and the
  abandoned-worker budget.

## Alternatives considered

* **Precise interrupt by flushing the device ring from the callback.** It
  needs a new real-time protocol (flush acknowledgement between worker and
  callback). Rejected for Phase 9: the risk falls on a real-time path that
  has been verified, while pacing gives a bounded, measured residual.
* **Delivery logic inside the core task.** Housekeeping ticks are too
  coarse for pacing, and blocking providers must never run on the core.
  Rejected.
* **A host-side delivery queue in the UI.** Forbidden by the blueprint
  (§3): the UI must not own queues or scheduling.

## Consequences

* A soft pause and interrupt with a residual ≤ `lead_ms`; capabilities say
  so.
* Two threads per active output; at most `delivery.max_outputs` outputs
  (default 8, up to 256; a constant of 8 until the lean launch's load
  measurement), and never more than the open playback streams.
* No resampling: the synthesizer must produce the stream rate (explicit
  failure otherwise).
* Additive public API in `ce-audio` (`progress()`) and `ce-core`
  (contracts, commands, events, latency metrics).

## Amendments (Phase 9 audit, 2026-12-26; see `PHASE9_AUDIT.md`)

* **Pacing positions are stream positions (F9-1).** `played` counts the
  frames the stream has played since it was created. The driver therefore
  anchors `written` at `PlaybackWriter::written_frames()` on its first
  tick. Otherwise audio the host wrote before the handover would break
  both the lead bound and "completed only when `played ≥ end`".
* **A stalled driver still ends its deliveries (F9-2).** When housekeeping
  abandons a driver, the core ends that driver's accepted deliveries as
  `failed` before `OutputEnded`. The core tracks them from the events it
  admitted.
* **Intake timeout (F9-3).** When the wait for acceptance times out, the
  core cancels the request, so a request the host was told failed never
  plays.
