# Phase 10 report — Multi-speaker and advanced conversation

* **Status:** implemented and verified for the approved scope. **Not
  certified.** Acceptance is the owner's decision. The Phase 15 audit
  re-examines this phase.
* **Basis:**
  * the plan: `PHASES_10_15_PLAN.md` (§4, CE-P10-R001..R013);
  * the decision record: ADR-0036;
  * the code and tests listed below.
* **Base:** `main` at `3a2637a` (Phase 9 audit).
* **Dependencies:** no new external crates. The new workspace crate
  `ce-conversation` depends on `ce-core` only.

## 1. What was built

| Part | Where |
|---|---|
| Contracts: `SpeakerRef`, `SpeakerLabel`, `Attribution`, `SpeakerSegment`, `Turn`, `OverlapInterval`, `SpeakerAssertion`, `ProviderEvidence`, `ConversationCorrection`, `ConversationConfig`, `ConversationStatus`, `ConversationEvent` (tag `conversation_event`) | `crates/ce-core/src/conversation.rs`; commands in `command.rs`; `EventPayload::Conversation` in `event.rs` |
| Assembler: attribution precedence, utterance splitting at evidence boundaries, floor sweep (regular, interruption, backchannel, parallel), pairwise overlaps, corrections, bounds and release, idempotence | `crates/ce-conversation/src/{assembler,floor}.rs` |
| Evaluation (missed, false alarm, confusion, unknown; greedy mapping, an upper bound) | `crates/ce-conversation/src/eval.rs`, `examples/evaluate_conversation.rs` |
| Runtime integration: inline in the core actor; transcript revisions of a session feed its conversation; events name their transcript event as `causation_id` | `crates/communication-engine/src/runtime/core/conversation.rs`, `runtime/core.rs`, `runtime/core/speech.rs` |
| Facade | `Engine::{start,stop,reset}_conversation`, `conversation_status`, `assert_speaker`, `submit_speaker_evidence`, `correct_conversation` |
| Bridge | `start` gains `conversation` and `speaker`; new `speaker` message; `status.conversation`; `end` waits for the conversation's final events (`adapters/talktual-bridge`) |
| Frontend | Engine Lab section "Phase 10 · Conversation: speakers, turns, overlaps": who is speaking (user assertion), turns, overlaps, speaker segments, counters (`src/engineLab/labState.ts`, `useEngineLab.ts`, `src/pages/EnginePage.tsx`) |
| Gate | `scripts/verify.sh` step "conversation (Phase 10)" (release-mode tests and the synthetic evaluation) |

## 2. Requirements

Test names in `tests/assembler.rs` follow the assembler's own section
order. They are mapped here by content.

| ID | Status | Evidence |
|---|---|---|
| CE-P10-R001 speaker refs | verified | `ce-core` `labels_are_validated_and_never_shown_in_debug_output`, `events_have_stable_tags_and_classes`; assembler `r001_bound_streams_attribute_segments_and_build_turns`, `r007_corrections_reassign_merge_split_retire_and_relabel` |
| CE-P10-R002 segments | verified | `r001_…`, `r004_an_assertion_splits_an_utterance_where_the_speaker_changes`, `r005_assertions_override_bindings_and_clear_restores_them` |
| CE-P10-R003 turns | verified | `r001_…`, `r003_concurrent_speech_gives_overlaps_interruptions_and_backchannels`, `r008_cancelled_utterances_cancel_their_turns`; floor unit tests (5) |
| CE-P10-R004 overlaps | verified | `r003_…` (both), floor `overlaps_are_pairwise_and_end_when_the_first_ending_segment_closes` |
| CE-P10-R005 corrections | verified | `r007_…`, `r006_late_provider_evidence_corrects_published_segments_explicitly`; every published revision chain is checked by `assert_revision_chains` |
| CE-P10-R006 unknown stays unknown | verified | `r002_without_evidence_attribution_is_unknown_and_never_joined`, `r006_conflicting_provider_labels_are_unknown_not_guessed`; runtime `without_evidence_segments_are_unknown_until_an_assertion_corrects_them` |
| CE-P10-R007 idempotent reconciliation | verified | `r008_stale_duplicate_and_post_final_revisions_are_ignored`; `r009_the_result_does_not_depend_on_evidence_arrival_order` (property, 40 seeds) |
| CE-P10-R008 bounds | verified | `r010_*` (4 tests: release, monologue seeding, capacity reporting, speaker/evidence/fragment limits); `config_bounds_and_bindings_are_checked` |
| CE-P10-R009 reset and teardown | verified | `r011_stop_cancels_open_speech_ends_the_floor_and_is_final`, `r011_reset_clears_state_and_ids_keep_increasing`; runtime `conversation_commands_report_lifecycle_and_validation_errors` (nothing after stop or session close) |
| CE-P10-R010 integration through existing seams | verified | runtime `bound_streams_are_assembled_into_attributed_turns_end_to_end`; no new ASR, VAD, scheduler or supervisor (assembly is inline, D-02) |
| CE-P10-R011 privacy | verified, **limited** | `r012_no_text_reaches_conversation_events_and_classes_are_set`; no acoustic features, no persistence, no cross-session linking. Limitation: labels are free text typed by the host or user, so they are classed `Personal` and must never be presented as identity (bridge README and the Lab page say so) |
| CE-P10-R012 labelled fixtures and metrics | verified | `r013_evaluation_maps_speakers_and_decomposes_errors`; evaluation output headed "synthetic, scripted" (§3) |
| CE-P10-R013 frontend | verified with the scripted recognizer, **limited** | bridge `a_conversation_attributes_turns_to_the_speakers_the_user_names`; Lab tests "folds speakers, segments and turns by id …", "retracts, resets and limits …", page test "starts a conversation with a speaker …". Limitation: the real sherpa model path was not run (its tests stay `#[ignore]`; no model was downloaded) |

## 3. Measurements (synthetic, scripted; this machine)

`cargo run --release -p ce-conversation --example evaluate_conversation`:
seed 2026, 400 utterances, 3 speakers, 955 576 ms of speech, 69
overlapping transitions.

| Evidence | Error | Notes |
|---|---|---|
| bound (one stream per participant) | 0.0 % | |
| asserted (shared stream, assertion at each change) | 2.6 % | missed time only: an assertion covers the whole shared stream from its time on, so during an overlap the earlier speaker's tail is attributed to the newer speaker |
| asserted, 300 ms late | 13.2 % | confusion from the late boundary |
| provider labels with ±150 ms jitter | 7.9 % | of which 70 939 ms unknown (jitter conflicts are left unknown, not guessed) |
| none | 100 % | everything unknown, as required |

* **Assembler cost** (default limits, bound streams, 40 000 revisions):
  144 µs per revision in this run. An earlier run on the same machine
  measured 127 µs, so treat the number as indicative.
* **Bounds held:** 256 retained utterances, 32 recent turns, 0 too-late
  inputs.

These numbers describe this code on synthetic scripts. They say nothing
about real conversations or real diarization.

## 4. Verification

| Check | Result |
|---|---|
| `scripts/verify.sh` (full gate) | exit 0, "all gates passed": 1 623 passed / 0 failed / 14 ignored across 201 test binaries (Phase 9 baseline 1 531 / 0 / 14) |
| MSRV `cargo +1.85.0 check --workspace --all-targets --all-features` | exit 0 |
| `cargo deny check` (workspace) | advisories, bans, licenses, sources ok |
| Bridge: `cargo test` debug and `--release` | 6 passed, 2 ignored (real model) each; clippy `-D warnings` clean; fmt ok; `cargo deny check` ok |
| Bridge conversation test, repeated | 5 / 5 release and 3 / 3 debug after the start-time fix below |
| Frontend: `npm run lint`, `npm test`, `npm run build` | clean; 32 files, 552 tests passed; build ok |

## 5. Changes outside the engine crates

* **Bridge `Cargo.lock`.** The lock was stale.
  * It gained the workspace path crates it already needed
    (`ce-conversation`, `ce-delivery`, `ce-orchestrate`,
    `ce-translate`).
  * It took the workspace's versions of `serde`/`serde_core`/`serde_derive`
    1.0.230, `serde_json` 1.0.157 and `pin-project-lite` 0.2.19, which
    clears RUSTSEC-2026-0649/0650/0659 and the yanked versions.
  * No new sources.
* **Bridge build behind a proxy.** `sherpa-onnx-sys` downloads its static
  library archive during the build. Where TLS to GitHub fails, download
  the archive yourself and set `SHERPA_ONNX_ARCHIVE_DIR`. This was
  already documented in the bridge README; the library is approved in
  ADR-0023.
* **Start-time speaker fix.** Audio blocks carry their recording time, so
  the first block can be stamped before the `start` command's assertion.
  The bridge therefore asserts the start-time speaker from the stream's
  start (time 0, scoped to that stream). Before the fix, a release-mode
  run left the first 2.75 ms unknown.

## 6. Limitations and open items

* No diarization provider. Real speaker hypotheses from audio need
  approval A-1 (biometric governance). Provider labels enter through
  `submit_speaker_evidence` without contract changes.
* A single shared microphone gives unknown attribution until someone
  says who is speaking. This is by design.
* On one shared stream an assertion applies to the whole stream from
  its time on. During overlapping speech, both utterances therefore get
  the newest speaker, and the earlier speaker's overlapping tail is
  missed (2.6 % in the synthetic script). One stream per participant
  does not have this limit.
* The real-model end-to-end path (sherpa) was not exercised in this
  environment.
* **Owner decisions:** none new. A-1 stays blocked.

## 7. Handoff

* **Phase 11 (memory, REWIND)** can journal conversation events: ids,
  revisions and causation links are stable, and segments carry
  frame and monotonic ranges for the `SyncMap`.
* **Phase 13** captions can be built from turns plus transcript
  revisions.
* **Phase 12** is independent of conversation code. A brief for a
  parallel session is in `PHASE12_HANDOFF.md`.
