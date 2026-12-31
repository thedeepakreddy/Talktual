# Phase 11 report — Communication memory, REWIND and synchronization

* **Status:** implemented and verified for the approved scope. **Not
  certified.** Acceptance is the owner's decision. The Phase 15 audit
  re-examines this phase.
* **Basis:**
  * the plan: `PHASES_10_15_PLAN.md` (§4, CE-P11-R001..R013; decisions
    D-03..D-06, D-14, D-15);
  * the decision record: ADR-0037;
  * the code and tests listed below.
* **Base:** `main` at `62681c7` (Phase 10).
* **Dependencies:** no new external crates. The new workspace crate
  `ce-memory` depends on `ce-core` and `serde_json` (already in the
  workspace).

## 1. What was built

| Part | Where |
|---|---|
| Contracts: `MemoryPolicy` (no `Default`), `MemoryClass`, `MemoryLimits`, `TimelineEvent` (journal record with integrity), `TimelineQuery`/`TimelinePage`, `Coverage`, `Gap`/`GapReason`, `TranscriptSpan` with `RevisionLink` chain and `SpanSpeaker`, `MediaSegmentRef` and `MediaAvailability`, `SyncSummary`, `RewindRequest`, `ReplayCursor`, `StepRequest`, `ReplayWindow`, `MemoryItem` (captured or derived, sources, visibility, expiry), `MemoryStatus`, `MemoryErasure`, `MemoryEvent` (tag `memory_event`) and stable error codes | `crates/ce-core/src/memory.rs`; 9 commands in `command.rs`; `EventPayload::Memory` in `event.rs` |
| Memory: retention gate, class filter, append-only journal behind `JournalStore` (bounded in-memory store only), timeline index ordered by (event time, journal sequence), transcript revision store linked to Phase 10 segments, media references, REWIND cursors, capacity (`stop` / `drop_oldest`), retention expiry, quarantine, rebuild, erasure with verification | `crates/ce-memory/src/{memory,store,classify,integrity}.rs` |
| Sync map: per-stream frame → monotonic segments, ADR-0032 re-anchor rule, explicit discontinuities, least-squares drift (ppb), residuals, bounds | `crates/ce-memory/src/sync.rs` |
| Measurement | `crates/ce-memory/examples/memory_bench.rs` (synthetic) |
| Runtime integration: inline in the core actor after each bus send; housekeeping tick runs expiry; `Retention` consent changes reach memory; session close and shutdown erase | `crates/communication-engine/src/runtime/core/memory.rs`, `runtime/core.rs`, `runtime/core/audio.rs` |
| Facade | `Engine::{start_memory, stop_memory, memory_status, query_timeline, open_rewind, seek_rewind, step_rewind, close_rewind, erase_memory}`; the engine implements `DataErasure` |
| Bridge | `start` gains `memory` (the opt-in: `Session` retention, `Retention` consent, memory started before capture); 9 memory requests answered by `memory` messages; the session is kept after a graceful `end` until the next `start`, `abort` or socket close (D-15); a second `start` is refused (`bridge.already_started`); `status.memory` (`adapters/talktual-bridge`) |
| Frontend | Engine Lab switch "Keep this session's memory (Phase 11)" (off by default; when full; how long) and section "Phase 11 · Memory, REWIND & sync": state and counters, timeline with paging, REWIND (as it happened / final text, step size, open, step, back to start, close) with speaker names, media references, clock maps and gaps, erase and withdraw consent (`src/engineLab/labState.ts`, `useEngineLab.ts`, `src/pages/EnginePage.tsx`) |
| Gate | `scripts/verify.sh` step "memory, REWIND and sync (Phase 11)"; `ce-memory` added to the cross-target and wasm checks |

## 2. Requirements

| ID | Status | Evidence |
|---|---|---|
| CE-P11-R001 consent and explicit policy, fail closed | verified | `memory_starts_only_with_consent_a_finite_session_and_a_valid_policy`; runtime `memory_fails_closed_without_consent_retention_or_an_open_session`; `ce-core` `memory_never_outlasts_the_session`; bridge: memory requests before `start` answer `bridge.no_memory`, an `ephemeral` policy is refused (`memory.invalid_policy`) |
| CE-P11-R002 journal records, bounded with explicit exhaustion | verified | `records_carry_provenance_and_survive_a_json_round_trip_intact`, `only_policy_classes_of_this_session_are_recorded_and_never_biometric_or_memory_events`, `a_full_journal_stops_when_the_policy_says_stop`, `a_full_journal_releases_the_oldest_when_the_policy_says_so` |
| CE-P11-R003 timeline index | verified | `retrieval_orders_by_event_time_then_journal_sequence_and_pages_are_stable`, `queries_fail_closed_on_bad_bounds`, `seeded_runs_keep_order_bounds_and_rebuild_equal_to_incremental` (property); bridge: a paged timeline equals the status count, is strictly ordered and every record's bus sequence was published to the client |
| CE-P11-R004 transcript revisions linked to speaker, source and chain | verified | `transcripts_link_to_their_latest_speaker_segments`, `rewind_shows_latest_revisions_or_what_was_known_at_the_time`; runtime `a_live_conversation_is_recorded_and_rewound_end_to_end`; bridge: the rewound span is final and carries the speaker the user named |
| CE-P11-R005 media references, no audio retained | verified, **limited** | `media_is_referenced_never_retained`; bridge: `unavailable: not_retained` at 16 000 Hz, and no memory event carries transcript text. Limitation: with no audio retained there is no payload to fingerprint, so `integrity` is `null` (A-3) |
| CE-P11-R006 sync map | verified | sync unit tests (6: exact segment, re-anchor tolerance, discontinuity split, drift and residual, unknown timing and rate, bounds); `the_sync_map_follows_transcript_timing_and_breaks_at_discontinuities`, `unknown_rates_and_timing_are_reported_not_guessed` |
| CE-P11-R007 REWIND with gaps, drift, coverage; cancel; no fabrication | verified | `rewind_shows_latest_revisions_or_what_was_known_at_the_time`, `cursors_are_bounded_validated_truncate_and_end`; bridge: open, step to the end, seek back, close, step after close (`memory.unknown_cursor`), and an as-it-happened pass whose revisions strictly increase |
| CE-P11-R008 authorization at retrieval; revocation invalidates | verified, **limited** | runtime `sessions_are_isolated_and_closing_or_shutdown_erases`, `withdrawing_retention_consent_erases_memory_at_once`; bridge consent withdrawal (`memory.revoked` afterwards). Limitation: there is no export path in Phase 11 (Phase 14 adds the API boundary) |
| CE-P11-R009 retention expiry and honest erasure | verified | `bounded_retention_expires_each_record_on_time`, `erasure_removes_every_category_and_verifies_it`, `a_failed_delete_is_never_resurrected_and_makes_erasure_partial`, `orphans_are_removed_once_the_store_recovers`; runtime `bounded_memory_expires_on_the_housekeeping_tick`, `the_engine_erases_session_memory_through_data_erasure` |
| CE-P11-R010 integrity failures visible, quarantined | verified | `a_tampered_or_missing_record_is_quarantined_never_returned`, `a_store_read_failure_is_an_error_not_an_empty_answer`. The checksum is `fnv1a64`, `cryptographic: false` (D-06, A-5) |
| CE-P11-R011 captured vs derived with provenance | verified | spans and media references assert `ItemKind::Derived`, their journal sources and `Visibility::Session` (`rewind_shows_latest_…`, `media_is_referenced_never_retained`); journal records are the captured items |
| CE-P11-R012 rebuild and interrupted write | verified | `seeded_runs_keep_order_bounds_and_rebuild_equal_to_incremental`, `a_write_failure_stops_recording_and_indexes_nothing` |
| CE-P11-R013 frontend opt-in, replay, erase | verified in the Engine Lab with the scripted recognizer, **limited** | bridge `memory_records_the_session_and_rewinds_it_after_the_end` (record → keep after end → status → timeline → REWIND both ways → erase; then consent withdrawal); its messages are the Lab fixture `bridge-memory-session.jsonl`. Lab tests: 4 reducer tests and the page test "opts in to memory, rewinds the kept session and erases it" (off by default, exact messages sent). Limitations: the consumer Rewind page is unchanged (D-14, owner); the real sherpa model path was not run |

## 3. Measurements (synthetic; this machine)

`cargo run --release -p ce-memory --example memory_bench`: one session
filled to the default limit (4 096 records; utterances of 2 s, each with 3
partial and 1 final transcript revision, a speaker segment revision for
each and a lifecycle event).

| What | Result |
|---|---|
| Record one event | mean 6.4 µs, p99 18.2 µs |
| Size at the limit | 4 096 records, 455 utterances, 910 s covered; 4.54 MB of payload (about 1.1 KB per record) |
| Timeline page of 256 records (with checksum verification) | mean 1.06 ms |
| REWIND step of 1 s, final text / as it happened | mean 33 µs / 33 µs, p99 under 100 µs |
| Rebuild the indexes from the journal | 22.7 ms |
| Erase (verified, 0 remaining) | 3.4 ms |
| Record one event at the limit with `drop_oldest` | mean 6.4 µs, p99 17.3 µs |

**Estimate for Phase 12** (from the per-record size above, not measured
at that size): the record ceiling of 65 536 would hold about 73 MB of
payload per session, plus indexes. Real transcripts may be longer or
shorter than the synthetic ones.

These numbers describe this code on a synthetic session on this machine.

## 4. Verification

| Check | Result |
|---|---|
| `scripts/verify.sh` (full gate) | exit 0, "all gates passed": 1 730 passed / 0 failed / 14 ignored across 213 test binaries (Phase 10: 1 623 / 0 / 14 across 201). The first run on this tree hit the known O-7 test, below |
| MSRV `cargo +1.85.0 check --workspace --all-targets --all-features` | ok |
| `cargo deny check` (workspace) | part of `verify.sh` |
| Bridge: `cargo test` debug and `--release` | `fmt` and `clippy -D warnings` clean; 9 passed / 0 failed / 2 ignored (the real-model tests) in each profile; the memory test also passed 3 of 3 in release earlier |
| Frontend: `npm run lint`, `npm test`, `npm run build` | clean; 32 files, 557 tests passed (Phase 10: 552); build ok (it warns about chunk size) |
| Engine Lab in Chromium (the built app; a stand-in socket replaying the recorded bridge session) | the panel renders at 1280 px and 390 px with no console errors and no sideways overflow; fixed before this report: times relative to the earliest engine time, the cut-off state value, the step-size labels, and the event-topic filter, which overflowed phones since Phase 10 and now scrolls sideways |

**Known load-sensitive test (Phase 9 audit O-7), seen again.** The first
full `verify.sh` run on this tree failed in the default-features step:
`orchestration_corrections::aud01_concurrent_requests_cannot_exceed_the_cap_and_growth_stays_bounded`
at `assert!(fed < 400)`, the same assertion O-7 records. Its feeding loop
is bounded by rounds, not time. It starts no memory, so on its path
Phase 11 adds only a hash-map lookup per event and per tick. Its whole
test file then passed 5 out of 5 runs alone, and the repeat full run
passed (the table above). The test is unchanged: changing a Phase 7 test is out of
scope, and K-5 in the plan tracks the risk.

## 5. Changes outside the engine crates

* **Bridge fix: a second `start`.** Before, a `start` while a session ran
  overwrote that session's options. It is now refused with
  `bridge.already_started`.
* **Bridge `Cargo.lock`** gained the `ce-memory` path crate only.

## 6. Limitations and open items

* Memory lives in the engine process. A restart loses it (disk
  persistence is A-2).
* No audio is retained, so REWIND replays text, speakers, lifecycle and
  timing, never sound (A-3).
* The checksum detects accidental corruption, not tampering (A-5).
* Transcript records are placed at their utterance's start time, so every
  revision of an utterance sits at the same timeline time. "As it
  happened" replay orders them by when they arrived.
* The real-model end-to-end path (sherpa) was not exercised here.
* **Owner decisions:** D-14 (whether Talktual's own conversations may be
  saved, which would change the Rewind page's "Nothing is kept" promise).
  A-2, A-3 and A-5 stay blocked.

## 7. Handoff

* **Phase 12 (routing, resilience):** memory's resource use is visible in
  `MemoryStatus` (records, record bytes, cursors, counters) and the
  estimates in §3. Memory never blocks on I/O and has no worker, so it
  has no route of its own; its `stop` and `drop_oldest` behaviours are
  the host's choice, not a library default.
* **Phase 13 (multimodal):** other modalities align through `SyncMap`
  segments (frame → monotonic time with drift and residual) and enter
  memory as new classes without changing the cursor contract. Media
  references already carry modality, interval and availability.
* **Phase 14 (API):** memory commands and outcomes are serializable; the
  export boundary and project scoping belong there.
