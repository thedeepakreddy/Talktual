# Phase 9 verification report — Speech Delivery & Playback Intelligence

Status: **complete for the approved scope, with blocked items B-1 and B-2**
(see `PHASE9_HANDOFF.md`). Verified uncommitted; the owner then approved
committing and pushing to `main`.

> **Superseded in part by the audit (2026-12-26).** This report records
> the state that was pushed as `95e2840`. The audit (`PHASE9_AUDIT.md`)
> found and fixed four defects (F9-1 to F9-4). Its §5 has the
> verification of the fixed tree. The counts below are those of
> `95e2840`.

Every claim below comes from a command that was run in this session. Where
something was not run, the report says so.

## 1. Environment

* Linux container (x86_64), no audio hardware, no network beyond package
  registries.
* Rust 1.97.0 (stable) for the gates. Rust 1.85.0 for the MSRV check.
* Audio: the `fake` backend in `Manual` mode (advances only on `tick`).
  The all-features step also runs the cpal adapter on ALSA's null device.
* Synthesis: `ce_delivery::ScriptedSynthesizer` only (deterministic test
  tones and fault scripts). No real TTS engine, model or remote API was
  used or downloaded.

## 2. Commands and results

All commands were run from `communication-engine/`.

| # | Command | Result |
|---|---|---|
| 1 | `cargo test -p ce-core --test delivery_contracts` | 8 passed, 0 failed |
| 2 | `cargo test -p ce-delivery` | 5 unit (assembler) + 23 controller + 7 worker tests passed, 0 failed |
| 3 | `cargo test -p ce-delivery --test worker` repeated 15 times | 15 out of 15 runs passed |
| 4 | `cargo test -p ce-voice --test lifecycle_voice_use` | 1 passed |
| 5 | `cargo test -p communication-engine --test speech_delivery` | 8 passed. Repeated 15 times: 15 out of 15 runs passed |
| 6 | `cargo test --workspace --no-fail-fast` | 636 passed, 0 failed, 7 ignored, exit 0 |
| 7 | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| 8 | `cargo fmt --all -- --check` | clean |
| 9 | `cargo +1.85.0 check --workspace --all-targets --all-features` (MSRV) | ok, after removing three let-chains |
| 10 | `cargo check -p ce-delivery --target <t>` for aarch64-apple-ios, aarch64-linux-android, x86_64-pc-windows-msvc, aarch64-apple-darwin, wasm32-unknown-unknown | all compile |
| 11 | `cargo run --release -p ce-delivery --example delivery_bench` | see §5 |
| 12 | `(time scripts/verify.sh)` | **exit 0, "all gates passed"**, real 10m36s. Steps listed in §2.1 |
| 13 | after a test-only edit (one more assertion in `speech_delivery.rs`): `cargo fmt --all -- --check`, `cargo test -p communication-engine --test speech_delivery`, clippy as in row 7 | fmt clean; 8 passed; clippy clean |

Note on command 6: the Phase 9 baseline of 583 default-features tests came
from `verify.sh`, which runs with `--all-targets`. Command 6 ran without
`--all-targets`, so its 636 is not a like-for-like comparison. The
like-for-like comparison is the `verify.sh` row (§2.1).

### 2.1 `scripts/verify.sh` step by step

| Step | Tests passed / failed / ignored |
|---|---|
| rustc/cargo, format, clippy (`-D warnings`) | passed |
| tests, all targets, default features | 635 / 0 / 7 (baseline 583 / 0 / 7; the difference is exactly the 52 new Phase 9 tests) |
| tests, all features (doctests, cpal on ALSA's null device) | 642 / 0 / 7 (baseline 590 / 0 / 7) |
| documentation (warnings denied) | passed |
| smoke examples | passed |
| audio intelligence, speech, semantics, translation, orchestration gates | 11, 2, 1, 2, 35 passed |
| voice (Phase 8) gates | 133 passed |
| **speech delivery (Phase 9)**, release: contracts, controller, threads, voice-use bridge, engine integration, bench | 52 / 0 / 0; bench ran (exit 0) |
| cross-target check (now including `ce-delivery`) | passed |
| `cargo deny` (licences, bans, sources, advisories) | passed |
| **Every test result line, all steps** | **1513 / 0 / 14** (baseline 1356 / 0 / 14) |

The gate run's raw output is in the session scratchpad (`p9-verify.txt`),
which is not part of the repository.

## 3. Test matrix (blueprint §12 → actual tests)

Evidence classes:
* **U**: unit test of a pure component (virtual clock, no threads).
* **S**: synthetic, meaning real threads with a scripted synthesizer and a
  memory output.
* **I**: integration, meaning the full engine (`Engine` facade, Phase 7
  core, fake audio backend, scripted synthesizer).

| Scenario (§12) | Invariant | Tests | Class |
|---|---|---|---|
| Chunk reorder, duplicate, gap | Never reorder; surface integrity issues; no fabricated completion | `reordered_chunks_play_in_sequence_and_duplicates_are_rejected`, `a_gap_fails_the_delivery_and_no_fabricated_completion_follows`, `malformed_and_mismatched_chunks_fail_the_delivery`, assembler unit tests, `chunk_checks` | U |
| Queue saturation | Bounds hold; explicit overflow | `a_full_queue_rejects_explicitly_and_bounds_hold`, `request_validation_bounds`, `output_config_bounds` | U |
| Cancel at synthesis, queue, playback | Terminal; late callbacks cannot revive | `cancel_during_synthesis_stops_the_job_and_late_chunks_are_stale`, `cancel_while_queued_never_plays_and_the_current_continues`, `cancel_during_playback_leaves_a_bounded_residual_and_the_next_follows` (U); `cancel_at_each_stage_is_terminal_on_the_threads` (S); `controls_through_the_engine` covers Skip and CancelAll (I) | U, S, I |
| Interrupt | Deterministic stop and queue disposition | `interrupt_dispositions_are_deterministic`, `an_interrupting_request_cuts_the_current_and_plays_first` (U); interrupts on the threads in `delivery_bench` (S, measured, not asserted) | U, S. Not tested through the engine |
| Correction replaces delivery | Superseded output is invalid; the correction plays at most once | `a_correction_supersedes_and_plays_at_most_once`, `correcting_a_completed_delivery_follows_the_configured_policy` | U |
| Unsupported controls | Real capabilities; no fake state | `skip_ends_the_current_only_and_replay_is_unsupported`, `stop_cancels_everything_and_status_reports_real_capabilities` (S), `controls_through_the_engine` (I) | U, S, I |
| Pause and resume | The cursor is kept | `pause_keeps_the_cursor_and_resume_continues_exactly` | U, I |
| Device loss, route change | Typed event; no silent restart | `a_dead_output_stream_is_reported_and_mono_is_upmixed` (U), `a_dead_stream_fails_live_deliveries_and_ends_the_output` (S), `device_loss_fails_live_deliveries_and_reroutes_are_reported` (I) | U, S, I |
| Format mismatch | Typed failure; conversion is explicit | `a_format_the_synthesizer_cannot_produce_is_refused_and_the_writer_returned` (I); upmixing mono to stereo (U) | U, I |
| Provider failure, timeout | Bounded retry or terminal failure; no success-shaped fallback | `provider_failures_retry_only_before_the_first_chunk_then_fail`, `a_silent_provider_times_out_and_backpressure_is_not_a_timeout` (U); `a_hung_provider_times_out_then_fails_the_output_without_resurrection`, `a_panicking_provider_fails_one_delivery_and_the_next_still_plays` (S); hung synthesizer at shutdown (I) | U, S, I |
| Consent and profile revocation | Revoked work is not newly played; queued and current treatment defined | `revocation_ends_queued_and_current_profile_deliveries_only` (U), `a_failed_recheck_revokes_the_playing_and_queued_profile_deliveries` (S), `withdrawn_consent_and_authorization_revoke_queued_and_current`, `profile_voices_fail_closed_without_consent_or_authorizer`, `remote_synthesizers_need_permission_and_consent` (I), `lifecycle_voice_use` against the real `VoiceLifecycle` (U) | U, S, I |
| Deadline, stale session | Expired and stale requests rejected; Phase 7 guards reused | `a_pending_delivery_expires_at_its_deadline_but_a_playing_one_does_not` (U), `cancel_during_synthesis_stops_the_job_and_late_chunks_are_stale` (U), delivery after session close rejected (`not_found`) in `session_close_and_shutdown_end_outputs_before_streams` (I) | U, I |
| Shutdown | Bounded cancel and drain | `ending_the_output_ends_everything_once_and_refuses_more` (U), `stop_cancels_everything_and_status_reports_real_capabilities` (S), `session_close_and_shutdown_end_outputs_before_streams`, including a hung synthesizer (I) | U, S, I |
| End to end | In-order playback, completion only after the device played it, no text leak | `a_delivery_plays_in_order_and_completes_only_after_the_device_played_it` (U), `deliveries_play_end_to_end_in_order_on_the_threads` (S), `speech_plays_in_order_end_to_end_and_no_text_leaks` (I; compares the played samples with the synthesized ones) | U, S, I |
| Exactly one terminal event | Under random operations | `exactly_one_terminal_event_per_accepted_delivery_under_random_operations` (seeded randomized sequence) | U |
| Pacing, starvation | Lead bound; underrun reported once per episode | `pacing_keeps_at_most_the_lead_ahead_of_the_device`, `starvation_is_reported_once_per_episode` | U |
| Privacy | Text never in `Debug`, errors, events or logs | `the_text_never_reaches_debug_or_errors` (U), `speech_plays_in_order_end_to_end_and_no_text_leaks` (I; checks serialized events) | U, I |

### 3.1 Gaps (stated, not hidden)

* **Stale delivery signals at engine level.** There is no dedicated
  engine test that injects a signal from an old generation. Admission uses
  the same `admit()` that Phase 7 tests; the stale path at controller
  level is tested (U).
* **Stalled driver.** The core-side `give_up_output` path (the driver
  stops answering for longer than `STALL_LIMIT`) has no test. It is
  reachable only if a driver thread hangs, and the driver never calls the
  provider. *Closed by the audit:* tested since F9-2 (`PHASE9_AUDIT.md`).
* **Deadlines, interrupts and corrections** are tested at controller
  level (U), not through the engine. The engine passes these controls and
  request fields straight to the same controller.
* **Real Phase 8 lifecycle.** `VoiceLifecycle` as an authorizer is tested
  in `ce-voice` (it denies as `restricted`, audits, and counts no grant
  use). Engine tests use test authorizers, because the real lifecycle
  denies every profile voice while `create` is not served.
* **Hardware.** Not run. No audio device is available here (§6).
* **Real provider.** Not run. Blocked (B-1).

## 4. Phase 7 and Phase 8 reuse

* One output is one supervised worker admitted through
  `admit_worker_start_named("delivery")`. A stopped or abandoned driver is
  counted in `abandoned_live`.
* Signals are generation-tagged (`tagged_sender`) and admitted with
  `admit()`. A stale signal is counted in `stale_outputs_rejected`.
* There is no new runtime, executor or unbounded channel. The signal
  channel holds 1024; the per-output command queue, delivery queue, chunk
  window and thread count are all bounded and validated
  (`output_config_bounds`).
* Profile voices require VoiceProfile consent and a matching
  authorization context, then `VoiceUseAuthorizer::authorize_voice_use`.
  With no authorizer the request is denied (`delivery.policy_denied`).
  Remote synthesizers require `allow_remote` and RemoteProcessing consent.
* Withdrawing consent and failing a recheck both revoke the queued and the
  playing profile deliveries; preset-voice deliveries are unaffected.

## 5. Measurements (synthetic)

Method: `cargo run --release -p ce-delivery --example delivery_bench`. It
uses the scripted synthesizer and a memory output paced at real time, with
no device. These numbers describe engine overhead, not speech latency.
They are not real-time or hardware claims.

Environment: the container in §1, release build, single run. Timings on a
shared container vary between runs. An earlier run gave the same shape
(for example, a tick p50 of 46/114/221 ns).

**Controller tick overhead** (virtual clock, 16 kHz mono, 5 ms ticks):

| Queued deliveries | p50 ns | p99 ns |
|---:|---:|---:|
| 1 | 58 | 202 |
| 8 | 184 | 458 |
| 64 | 241 | 585 |

**Output threads** (scripted synthesizer, memory output paced at real time):

| Measure | n | p50 | p99 / max |
|---|---:|---:|---:|
| request accepted (deliver → receipt), µs | 20 | 114 | 594 |
| control round trip (interrupt → reply), µs | 5 | 170 | 273 |
| residual after interrupt, ms (bound: `lead_ms` 120 + one 10 ms block = 130 ms) | 5 | 120 | 120 |
| queue wait (accept → first frame written), ms | 20 | 0.0 | 10.0 |
| synthesis first chunk, ms | 20 | 0.0 | 2.0 |

Counters: 15 completed, 5 interrupted, 0 starved ticks, 91,200 frames
played.

What these numbers do and do not show:
* The residual is the audio already handed to the output when an
  interrupt landed. It stays inside the documented bound.
* The first-chunk time measures the scripted synthesizer, not a TTS
  engine. Real first-chunk latency is unknown until B-1.
* Underruns and overruns on a real device were not measured (no
  hardware). Starvation is counted (`starved ticks`) and is tested.

## 6. Hardware, real-provider and manual testing

| Item | Status |
|---|---|
| Playback on a real output device | **Not run.** No audio hardware is available. |
| A real TTS engine or remote API | **Blocked (B-1).** Needs owner approval. |
| Personalized (profile) speech end to end | **Blocked (B-2)** by Phase 8 policy. Tested only with test authorizers. |
| Listening test | **Not run.** |
| Runtime on iOS, Android, Windows, macOS or wasm | **Not run.** Compile checks only (§2, row 10). |

## 7. Limitations

See `PHASE9_HANDOFF.md`, "Known limitations". In short:
* soft pause and interrupt leave a bounded residual of up to `lead_ms`
  plus one block;
* a hung synthesizer is detached after 200 ms at stop and is not counted in
  the gauge;
* the stalled-driver path is untested;
* stale delivery signals produce no orchestration event;
* the authorizer must not block.

## 8. Git facts

* Branch `claude/youthful-cannon-l2se16`, HEAD `1ecf3bd` ("Phase 8
  closure: closed, accepted with limitations"), equal to `origin/main`.
* At verification time no Phase 9 commit existed. The owner then approved
  one commit containing all of the below, pushed to `main`.
* 21 tracked files modified (562 insertions, 18 deletions). New untracked
  files: about 9,250 lines in total, covering the `ce-delivery` crate,
  `ce-core/src/delivery/`, the runtime `delivery.rs`, four test files and
  the Phase 9 docs and ADRs.
* `Cargo.lock` gains only the internal `ce-delivery` package. **No new
  external dependency.**
