# ADR-0036 — Conversation assembly: speakers, segments, turns, overlaps

Status: Accepted (Phase 10) · Date: 2026-12-26

## Context

Phase 10 turns per-stream transcript revisions (Phase 4) into a
multi-speaker conversation: who spoke when, turns, interruptions and
overlapping speech. The spec asks for provider diarization to be
normalized. No diarization provider is approved. Phase 8 voice comparison
is biometric and restricted (ADR-0007), so it cannot be used to tell
voices apart. Speaker labels must never be presented as identity.

## Decision

* **Evidence sources (non-biometric only, plan D-01).** These are:
  * Stream bindings: one declared participant per input stream, in
    `ConversationConfig.bindings`.
  * Host or user assertions (`assert_speaker`), on one stream or all,
    from a time on.
  * Normalized provider evidence (`submit_speaker_evidence`): a
    provider's opaque label over a time range, with an optional score.

  No audio is analysed, no voice feature is computed and nothing links
  speakers across sessions. With no evidence a segment is
  `Unknown { NoEvidence }`. Conflicting provider evidence gives
  `ConflictingEvidence`. The engine never guesses a dominant speaker.
* **Precedence.** For each instant the attribution is resolved in this
  order:
  1. explicit correction overrides (latest wins);
  2. assertions (latest `from`, a stream-specific assertion before an
     all-streams one; `Clear` falls through, `Unknown` is
     `AssertedUnknown`);
  3. provider evidence (one speaker, or conflict);
  4. the stream binding;
  5. unknown.

  Retired speakers are skipped from their retirement on.
* **Segments.** A segment covers one utterance (or one part of it, cut at
  evidence boundaries), with the following fields:
  * stream, utterance, frame range and monotonic time range (the Phase 4
    transcript clock), boundary uncertainty and attribution;
  * a revision that names the revision it supersedes;
  * the transcript revision it came from.

  An utterance has at most `max_segments_per_utterance` parts. Beyond
  that, the rest becomes one `Unknown { Fragmented }` part, reported once.
  Segments carry **no text**: transcripts stay `Content` in Phase 4
  events, and segments are `Personal`.
* **Turns.** A deterministic floor sweep over live segments in start
  order:
  * the same known speaker joins the floor turn;
  * speech that starts and ends inside the floor is a `Backchannel`
    (at most `backchannel_max_ms`, default 1000 ms, at most 10 s) or
    `Parallel`;
  * speech that starts inside and outlives the floor is an
    `Interruption` and takes the floor.

  Unknown segments never join a turn. The current floor turn is
  `Paused` (provisional boundary) until another turn starts. Turns that
  lose all their segments are `Cancelled` (their utterances were
  cancelled) or `Retracted`.
* **Overlaps.** Every pair of concurrent live segments of different (or
  unknown) speakers is an `OverlapInterval` with both participants. An
  overlap is never folded into one speaker order. It is open until the
  first-ending segment closes.
* **Corrections and revisions.**
  * Every change publishes a new revision that names the one it
    supersedes, plus a `Corrected` event (reassign, merge, split, late
    evidence, retracted).
  * History is never rewritten silently.
  * Corrections are reassign, merge, split (a new speaker with
    `Correction` provenance), retire and relabel. Labels are unique among
    active speakers.
* **Idempotence and order.**
  * Revisions at or below the last one for an utterance are counted as
    stale and ignored. So are revisions for a closed utterance.
  * Duplicate provider evidence (same id, same or older revision) is
    counted as stale.
  * The result does not depend on the arrival order of evidence. This is
    a property test over 40 seeds.
* **Bounds and release.**
  * Defaults are 16 speakers, 256 retained utterances, 8 segments per
    utterance, 256 evidence items and 32 recent items. Configurable
    ceilings are 256, 4096, 64, 8192 and 256.
  * When full, the oldest whole prefix of closed segments is released.
    Its floor turn seeds the next sweep, so retained turns never change.
  * Input older than the release horizon is counted as "too late" and
    ignored, never applied silently.
  * Every limit reports `LimitReached` once per episode. Refused
    operations return `QueueSaturated` with a stable code.
* **Runtime.**
  * Assembly runs inline in the core actor (plan D-02). It is pure
    bookkeeping, bounded per revision, with no I/O.
  * The core hands each published transcript revision of a session with
    a running conversation to `Conversation::apply` (identity and span
    only).
  * Every resulting event names the transcript event as its
    `causation_id`, carries the session and its correlation, and is
    classed by `ConversationEvent::data_class`. Started, LimitReached,
    Reset and Stopped are `Operational`; the rest are `Personal`.
  * A recognition that stops or fails cancels the stream's open
    utterances.
  * Session close stops the conversation after translations drain
    (`SessionClosed`); shutdown does the same (`Shutdown`).
  * The last 32 final statuses are kept for queries.
* **API.**
  * Commands: `start_conversation`, `stop_conversation`,
    `reset_conversation`, `query_conversation`, `assert_speaker`,
    `submit_speaker_evidence`, `correct_conversation`.
  * Each has an `Engine` facade method.
  * Events are `EventPayload::Conversation` (topic `conversation`), with
    schema version 1.
* **Evaluation.**
  * `ce_conversation::eval::evaluate` reports missed, false-alarm,
    confusion and unknown time against a labelled reference. It uses a
    greedy one-to-one label mapping, documented as an upper bound on the
    optimal mapping. Unknown time never counts as correct.
  * Fixtures are synthetic or scripted and are labelled so. No real
    multi-speaker accuracy is claimed.

## Consequences

* Real diarization needs owner approval (plan A-1). It would enter
  through `submit_speaker_evidence` without changing the contracts. A
  biometric provider additionally needs a governance amendment.
* Hosts with one microphone per participant get correct attribution from
  bindings alone. A single shared microphone yields `Unknown` until
  someone asserts who is speaking.
* Retained memory is bounded and independent of conversation length.
