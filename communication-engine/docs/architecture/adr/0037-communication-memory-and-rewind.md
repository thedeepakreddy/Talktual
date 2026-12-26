# ADR-0037 — Communication memory, REWIND and synchronization

Status: Accepted (Phase 11) · Date: 2026-12-26

## Context

Phase 11 asks for a session memory:

* an event journal;
* a timeline index;
* a transcript revision store linked to speakers;
* media references;
* a clock synchronization map;
* REWIND replay with gaps, drift and uncertainty;
* retention, revocation, erasure and integrity.

The repository has no approved storage or index adapter. Only the Phase
8.4 bounded in-memory reference stores exist. It has no cryptographic
hash. Its privacy promise is that no audio is ever recorded. What
`ce-core::privacy` provides:

* `ConsentPurpose::Retention`;
* `SessionConfig.retention` (`Ephemeral` by default, `Session`,
  `Bounded`);
* the `DataErasure` trait. It is marked "groundwork only": any component
  that retains `Personal` or `Content` data must implement it before it
  is accepted.

## Decision

* **Gate (plan D-05).** Memory records only when all of these hold.
  Missing or ambiguous input refuses with a stable code. Nothing is
  recorded "by default".
  1. The session is active and has `Retention` consent granted
     (`memory.no_consent`).
  2. The session's retention is not `Ephemeral`
     (`memory.ephemeral_session`).
  3. The host starts memory with an explicit `MemoryPolicy`: its
     purpose, the classes to record, and a retention that does not
     outlast the session's (`memory.retention_exceeds_session`).

  The policy has no `Default`.
* **What is recorded.** Only the classes the policy names. A class maps
  to event topics:
  * `transcript`: Phase 4 transcript revisions (`Content`);
  * `conversation`: Phase 10 speakers, segments, turns, overlaps and
    corrections (`Personal`);
  * `semantic` (`Content` or `Operational`);
  * `translation` (`Content` or `Operational`);
  * `lifecycle`: session, stream, recognition start and stop,
    discontinuities (`Operational`).

  `Biometric` and `Secret` events are never recorded, whatever the
  policy. Memory's own events are never recorded.
* **Storage (plan D-03).**
  * A narrow `JournalStore` trait holds append-only records. The only
    implementation is a bounded in-memory reference store. Nothing is
    written to disk, so memory ends with the process.
  * Disk persistence is approval gate A-2.
  * "Crash recovery" therefore means rebuilding the indexes from the
    journal store. It is tested: a rebuild equals the incremental
    indexes.
* **Journal record.** Each record has:
  * a gap-free journal sequence (0-based), the event id and bus
    sequence, session, topic and kind;
  * memory class and data class, source;
  * event time (the start of the interval it describes, or the envelope
    time), the interval if any, and ingest time, on the runtime
    monotonic clock (`ClockDomain::Monotonic`); wall time;
  * causation, a policy fingerprint, the event schema version;
  * the payload as canonical JSON;
  * an integrity record: `fnv1a64` over the canonical record,
    **`cryptographic: false`** (plan D-06; detects accidental corruption,
    not tampering).
* **Ordering.** The timeline order is (event time, journal sequence).
  * The journal sequence is the deterministic tie-break, because it
    follows the total order of the event bus.
  * Cursors are (event time, sequence) pairs. A page never repeats or
    skips a record.
* **Capacity.** Records are bounded (default 4 096, ceiling 65 536).
  Cursors are bounded (default 4, ceiling 16). The policy chooses the
  exhaustion behaviour, which has no default:
  * `stop`: recording stops;
  * `drop_oldest`: the oldest records are released and the coverage
    start moves.

  Either way, `LimitReached` is published once per episode, and replay
  shows the missing time as a gap with its reason.
* **Transcripts.** Per utterance, the store keeps the chain of revisions
  (revision number, status, journal sequence), each with the text it
  carried.
  * A span links its utterance to the speaker of the latest conversation
    segment covering it, when conversation is recorded.
  * Spans are **derived** items with provenance (the journal sequences
    they come from). Journal records are **captured** items.
* **Media (plan D-04).** No audio is retained. Each recorded utterance
  has a media reference with an opaque id, interval, frame range and
  format when known. Its availability is `unavailable: not_retained`.
  Replay never fabricates media.
* **SyncMap.**
  * Per stream, (frame, monotonic time) points come from transcript
    revisions (frame range and time range).
  * Producers stamp times as anchor time plus frames over the rate
    (ADR-0032), so within one anchoring the offset is constant. A point
    whose offset differs from its segment's by more than one frame plus
    1 µs (ADR-0032's re-anchor tolerance) starts a new segment, as does
    each explicit discontinuity (Phase 2 capture gaps carried by speech
    discontinuity events, and format changes). No other threshold is
    used.
  * Each segment keeps a least-squares fit (running moments). Its
    deviation from the nominal rate is reported as drift in parts per
    billion; the largest deviation of a point from the mapping is the
    segment's residual (its uncertainty). The absolute error of the
    monotonic clock is `unknown`: device and host clocks are never
    assumed to be synchronized.
  * Segments and discontinuities are bounded (64 each); points per
    segment are kept as summary statistics.
  * Mapping a frame outside any calibrated segment returns nothing.
* **REWIND.** A cursor has a position, classes, a revision policy and
  a state (`open`, `ended` past the end of a memory that no longer
  records, `closed` by the host). Revocation and erasure remove cursors,
  so a later step answers `memory.unknown_cursor` or `memory.revoked`.
  The revision policy is one of:
  * `latest`: each utterance's latest revision;
  * `as_recorded`: only what had arrived by the position, as the session
    looked live.

  Operations are open, seek, step (a window bounded by a duration and a
  record count) and close. A step returns:
  * the window's records;
  * the transcript spans as of the policy;
  * media references;
  * per-stream sync uncertainty;
  * coverage;
  * explicit gaps: not recorded, capacity stopped, capacity released,
    expired, write failed, oversized, quarantined, capture loss;
  * for each media reference, its availability (`unavailable:
    not_retained` while no audio is kept).
* **Authorization.**
  * Every retrieval checks that memory exists for the session, that the
    session's `Retention` consent is still granted (while the session is
    open), and that the cursor belongs to the session and to the current
    memory generation.
  * Sessions are isolated: one session's records are unreachable from
    another.
  * The project boundary is Phase 14's.
* **Revocation.** Withdrawn `Retention` consent stops recording,
  invalidates cursors and **erases** the session's memory. There is no
  cache beyond the indexes. A `stopped` event and an `erased` event
  (both with reason `revoked`, the latter carrying the erasure report)
  follow, and the status reads `revoked`.
* **Retention.**
  * `Session`: erased when the session closes, after its final events
    are recorded.
  * `Bounded { max_ms }`: each record expires `max_ms` after its ingest
    time, and coverage moves accordingly. An `expired` event counts the
    records that expired, and replay shows the time as an `expired` gap.
  * Expiry runs on every journal write, every memory command and the
    runtime housekeeping tick. An expired record is never returned.
* **Erasure.** Erasure removes the journal, indexes, transcript store,
  sync maps, media references and cursors.
  * The report counts each category, verifies by recounting, and says
    `partial` with what remains when a store removal fails (tested with
    a faulty store).
  * Erasure works for a whole session (`ErasureScope::Session`). Subject
    erasure is refused (`memory.subject_scope_unsupported`) because
    memory does not link records to subjects.
* **Integrity.**
  * Every read verifies the record's fingerprint. A mismatch quarantines
    the record: it is removed from the indexes and never returned. It is
    published once as `Quarantined`, and replay shows a gap.
  * A failed append (interrupted write) leaves nothing indexed, stops
    recording with `WriteFailed`, and the indexes stay consistent with
    the store.
* **Runtime.**
  * Memory runs inline in the core actor. It observes each published
    envelope after the bus send (bounded work per event, no I/O, no
    worker; plan D-02 precedent).
  * Commands: `start_memory`, `stop_memory`, `query_memory`,
    `query_timeline`, `open_rewind`, `seek_rewind`, `step_rewind`,
    `close_rewind`, `erase_memory`, each with an `Engine` facade method
    of the same name (`memory_status` for `query_memory`).
  * Events: `EventPayload::Memory` (topic `memory`, tag
    `memory_event`), always `Operational`.
  * The facade implements `DataErasure`.

## Talktual bridge

The bridge (`adapters/talktual-bridge`) exposes memory to the Engine Lab
only when the client asks for it:

* `"memory": <MemoryPolicy>` in `start` is the user's opt-in. The bridge
  then opens the session with `Session` retention, grants `Retention`
  consent and starts memory before capture, so the first audio is
  covered. Without it, the session stays `Ephemeral` and every memory
  request answers `bridge.no_memory`.
* After a graceful `end` the bridge stops recording but keeps the
  session open, so the user can rewind it. The next `start`, an
  `abort`, or closing the socket closes the session, which erases the
  memory.
* `memory-revoke` withdraws the `Retention` consent (erasure at once).
  The other requests map one to one to the commands above.
* A second `start` while a session runs is refused (`bridge.already_started`)
  instead of overwriting the running session's options.

## Consequences

* REWIND works within one engine process for as long as the policy
  allows. Disk persistence (A-2) and audio replay (A-3) are separate
  approvals. With A-3, real audio would enter as an available media
  reference without changing the cursor contract.
* Phase 13 aligns other modalities through `SyncMap`. Phase 12 can read
  memory's resource use from its status (records, approximate bytes).
* The Talktual consumer Rewind page keeps its "Nothing is kept"
  promise, because the app's own conversations do not use engine
  memory. Changing that promise is an owner decision. The Engine Lab
  shows memory only after the user opts in.
