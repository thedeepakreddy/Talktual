# Phase 9 audit — Speech Delivery & Playback Intelligence

* **Auditor:** a later session that wrote none of the Phase 9 code or
  documents. Phase 9 was written in another session and pushed to `main`
  as `95e2840` on 2026-12-17. Same model family as the implementer; not a
  human reviewer.
* **Fixes:** this session also wrote the fixes below. **They have not
  been re-checked by anyone else** (§6).
* **Date:** 2026-12-26.
* **Audited state:** `95e284048ddf565d0b0cec4f2cea8224eff31d4b` (`main`).
  Phase 9 is that one commit on top of `1ecf3bd`: 47 files, +9 880 / −18
  under `communication-engine/`.
* **Scope:** the Phase 9 code and its claims. Sources were
  `PHASE9_PLAN.md`, `PHASE9_ARCHITECTURE.md`, ADR-0034, ADR-0035,
  `delivery.md`, the handoff and the verification report.
* **Result:** four findings (F9-1 to F9-4), all fixed with tests that
  fail without the fix. Seven observations are recorded and not fixed (§4).

## 1. Method

1. Read the production code in full:
   * `ce-delivery`: `controller.rs`, `worker.rs`, `output.rs`,
     `assembler.rs`, `synth.rs`;
   * the runtime stage `runtime/core/delivery.rs`;
   * the facade additions in `lib.rs`;
   * the `VoiceUseAuthorizer` bridge in `ce-voice`;
   * `update_consent` and its consent hook;
   * the close and shutdown ordering in `runtime/core.rs`.
2. Followed the playback path that pacing and completion rely on, in
   `ce-audio`:
   * the writer's queue (`io.rs`);
   * the worker pump;
   * the ring buffer;
   * the callback's `pull()` (`rt.rs`), which counts `played_frames`.
3. For each suspected defect, wrote a test first, saw it fail on the
   audited code, fixed the code, and saw it pass. A finding is reported
   only when that test failed.
4. Re-ran every gate on the fixed tree (§5). The timing-sensitive suites
   were also run repeatedly.

## 2. Baseline

* Branch `claude/wizardly-galileo-5tgys8` was brought level with `main`.
  `159b2eb` is a merge commit whose tree is exactly `95e2840`'s.
* **`scripts/verify.sh` on that tree: partly valid as a baseline.**
  * Its first steps passed:
    * format;
    * clippy with warnings denied;
    * tests on default features: **635 passed, 0 failed, 7 ignored**, as
      in `PHASE9_VERIFICATION_REPORT.md` §2.1.
  * The run then **exited 101**, through the auditor's own mistake. The
    first finding's failing test (F9-1) was added to the tree while the
    run was still going, and the all-features step compiled it and
    failed.
  * The later steps of that run are therefore **not** baseline evidence.
  * CI for `95e2840` passed:
    * the MSRV job;
    * the phase gates.
  * The final run on the fixed tree (§5) covers every step.

## 3. Findings (all fixed)

| # | Severity | Finding | Fix | Test |
|---|---|---|---|---|
| F9-1 | **Material** (correctness) | Pacing and completion assumed a fresh writer | Anchor the output at the stream position | 1 controller test, 1 engine test |
| F9-2 | **Material** (contract) | A stalled driver left accepted deliveries without a terminal event | The core ends them on the driver's behalf | 1 engine test |
| F9-3 | **Material** (privacy, fail closed) | A profile request could play after a revocation or after its reply timed out | Revocations after the batch's requests; cancel on reply timeout | 1 thread test, 1 engine test |
| F9-4 | Low (API contract) | A full command queue dropped the host's writer | Hand the message back when it is not queued | 1 engine test |

### F9-1. A writer that had already played audio

* **What was wrong.** `played_frames` (from `PlaybackWriter::progress`)
  counts every frame the stream played since it was created. The
  controller started its own `written` count at 0. A host may write or
  play audio on the stream before it moves the writer into
  `start_speech_output`; the API allows it and nothing documented
  against it. When it does, the two counters disagree:
  * `written − played` is too small or negative. The driver pushed far
    more than `lead_ms` ahead of the device: 5 120 frames queued against
    a lead of 1 920 in the red test. Soft pause, interrupt and revocation
    rely on that bound, so their residual was unbounded too.
  * `played ≥ end_mark` came true early. A delivery was declared
    `Completed` while its audio was still queued; the claim "completed
    only after the device played it" did not hold.
  * `counters.frames_played` included the host's audio.
* **Fix.**
  * New `PlaybackWriter::written_frames()` in `ce-audio`: frames queued
    by the stream's only writer since the stream was created (the writer
    is moved, not cloned).
  * New required method `OutputPort::written_frames()` in `ce-delivery`.
  * On its first tick, the controller anchors `written` (and an `origin`)
    at that position. `frames_played` counts only frames after the
    origin.
  * `DeliveryCounters.frames_played` is documented accordingly.
* **Tests.**
  * `ce-delivery/tests/controller.rs`:
    `a_writer_with_earlier_audio_paces_and_completes_from_its_own_position`.
    Red message: "device queue 5120 exceeds the lead 1920".
  * `communication-engine/tests/speech_delivery.rs`:
    `a_writer_that_already_played_audio_hands_over_at_its_position`.
    Red: at `Ended`, 14 288 samples had been heard where 18 102 were
    due.

### F9-2. A stalled driver

* **What was wrong.** Housekeeping abandons a driver that has not
  answered for `STALL_LIMIT` (2 s) and publishes `OutputEnded` for it.
  It did not end that output's accepted deliveries. ADR-0034 and the
  event model both promise exactly one `DeliveryEnded` per accepted
  delivery. The handoff listed this path as untested.
  * Red: the delivery events were `output_started, accepted,
    synthesis_started, accepted, synthesis_started, playback_started,
    output_ended`, with no `ended`.
* **Fix.**
  * The core now tracks each output's live deliveries from the events it
    admits: added on `Accepted`, removed on `Ended`. The map is bounded
    by `max_queued` plus one.
  * When it gives an output up, it first publishes `Ended { outcome:
    failed, error: delivery.internal (cause stop_timed_out | stalled) }`
    for each one, then `OutputEnded`.
  * The abandoned driver's later events are already dropped, so a
    delivery cannot end twice.
* **Test.**
  `a_stalled_driver_still_ends_every_accepted_delivery_exactly_once`.
  * The driver is held inside the authorizer's recheck past the stall
    limit, then released.
  * Each delivery has exactly one `Ended`, of kind `failed`.
  * `OutputEnded` is the last event.

### F9-3. Profile requests after a revocation or a reply timeout

* **What was wrong.** Two paths let a profile-voice request play when it
  should not have.
  * **Order within a batch.** The driver applied a batch's revocations
    before its new requests. A profile request authorized just before
    `voice_profile` consent was withdrawn could be waiting in the same
    batch as the revocation. It was then accepted after the revocation
    and played.
    * Red: the waiting request ended `Completed`, where `Revoked` was
      expected.
  * **Reply timeout.** `deliver_speech` waits for the driver's
    acceptance for at most `operation_timeout`. When that ran out, the
    host got `delivery.reply_timed_out`, but the request stayed in the
    driver's inbox and was later accepted and played.
    * A host told "failed" heard the speech anyway.
    * A consent withdrawal in between was not applied to it either.
    * Red: the timed-out request was accepted, started playing and
      completed.
* **Fix.**
  * The driver handles a batch's requests first and its revocations
    after (`worker.rs`).
  * On a reply timeout, the core sends `Cancel` for that delivery.
    Requests and controls are handled in order, so a late acceptance is
    cancelled before anything is written.
* **Tests.**
  * `ce-delivery/tests/worker.rs`:
    `a_revocation_covers_a_request_waiting_in_the_same_batch`. A
    one-slot event channel holds the driver while the request and the
    revocation queue up.
  * `speech_delivery.rs`: `a_request_whose_reply_timed_out_never_plays`.
    The driver is held past a 300 ms operation timeout. The late request
    ends `Cancelled` and never gets `PlaybackStarted`.

### F9-4. A full command queue dropped the writer

* **What was wrong.** If the command queue was full,
  `start_speech_output` returned `queue.saturated`, an error marked
  retryable, with `writer: None`. The writer was dropped with the
  message. The host could not retry, and the stream could no longer be
  written to. The handoff says the writer is handed back on refusal.
  * Red: "the writer is handed back" panicked, with the error
    `queue.saturated`.
* **Fix.**
  * `Engine::submit_or_return` hands a message that was not queued back
    to the caller, both for a full queue and for a stopped runtime.
  * `start_speech_output` takes the writer out of it.
* **Test.** `a_full_command_queue_hands_the_writer_back`.
  * The core is held inside an authorization, and a second command fills
    the one-slot queue.
  * The refusal returns the same writer, and the retry succeeds.

## 4. Observations (not fixed; recorded for the owner)

| # | Observation | Why it is not fixed now |
|---|---|---|
| O-1 | `VoiceLifecycle`, used as the authorizer, takes `ce-voice`'s state lock on the core task (`authorize`) and on the driver (`recheck`, every 250 ms). The handoff requires authorizers to be fast and never block, and lock contention could break that. | It only denies today, because `create` is not served. Revisit with B-2. |
| O-2 | A synthesizer's `create()` or `start()` that takes more than 2 × `chunk_timeout_ms` (10 s by default) fails the output as `delivery.provider_hung`. | Only the scripted synthesizer exists. A real engine that loads a model (B-1) needs a separate load budget or a warm-up step. |
| O-3 | If the status query right after a successful start times out, `start_speech_output` returns an error, but the output keeps running and the writer is not returned. The host can recover with `speech_output_status` or `stop_speech_output`. | Needs a driver that does not answer within the operation timeout right after starting. F9-2 covers it if the driver stalls. |
| O-4 | After F9-3, a request whose reply timed out can still produce `Accepted` and then `Ended { cancelled }` events. The events are the record of what happened, not the reply. The cancel uses the driver's bounded inbox (64), so it is refused only if 64 requests are waiting. Getting there takes far longer than the 2 s stall limit, after which F9-2 ends everything. | This is the fail-closed outcome. Documented in `delivery.md`. |
| O-5 | The random-operations test feeds chunk `k` from a per-delivery counter that is not reset when a job is preempted and restarted, so a restarted job can see a gap. This weakens the test, not the product. | Changing it means re-deriving the property's expected outcomes; left as is. |
| O-6 | These gaps from the verification report §3.1 remain. Neither is a defect found by this audit. | Unchanged scope. |

The gaps in O-6:
* stale signals at engine level;
* deadlines, interrupts and corrections through the engine.

**O-7. A Phase 7 test that depends on machine load.**
`orchestration_corrections::aud01_concurrent_requests_cannot_exceed_the_cap_and_growth_stays_bounded`
failed once, in the all-features step of the first full run on the fixed
tree, at `assert!(fed < 400)`.
* **Cause.** Its feeding loop is bounded by rounds, not time. While that
  run was going, the auditor also ran a recursive search over the whole
  repository, which loaded the machine.
* **Evidence that it is unrelated.**
  * The test reaches none of the changed code. It uses capture streams
    and translation, and touches no speech output and no playback
    writer. On its path the command-submit change alters only the error
    branch.
  * The code diff was byte-identical before and after (same SHA-256).
  * Alone with all features, it passed 20 out of 20 runs.
  * Its whole test file passed 20 out of 20 runs.
  * The repeat full run (§5) passed.
* **Not changed.** Changing a Phase 7 test was out of scope.

## 5. Verification of the fixed tree

All commands were run from `communication-engine/` on the fixed working
tree. The code diff's SHA-256 (`git diff -- . ':(exclude)docs'`) was the
same before and after the final run: `79c6a0a5…614634e`.

| Check | Command | Result | Kind |
|---|---|---|---|
| All gates (final run) | `(time scripts/verify.sh)` | **exit 0, "all gates passed"**, real 10m12s | executed |
| Format, lint | inside `verify.sh`, plus `cargo clippy --workspace --all-targets [--all-features] -- -D warnings` on both feature sets | clean | executed |
| Tests, default features | inside `verify.sh` | **641 / 0 / 7** (baseline 635 / 0 / 7; +6 audit tests) | executed |
| Tests, all features and doctests | inside `verify.sh` | **648 / 0 / 7** (baseline 642 / 0 / 7) | executed |
| Phase 3 to 7 release gates | inside `verify.sh` | 11, 2, 1, 2, 35 passed (unchanged) | executed |
| Voice (Phase 8) release gate | inside `verify.sh` | 133 passed (unchanged) | executed |
| Speech delivery (Phase 9) release gate | inside `verify.sh` | **58 / 0 / 0** (baseline 52; +6); bench ran | executed |
| Every test result line, all steps | inside `verify.sh` | **1 531 / 0 / 14** (baseline 1 513 / 0 / 14; +6 tests counted in 3 steps) | executed |
| rustdoc, smoke examples | inside `verify.sh` | passed | executed |
| Cross targets | inside `verify.sh` | pass | **compile-only** |
| Supply chain | `cargo deny check` (inside `verify.sh`) | passed | executed |
| MSRV 1.85 (as CI) | `cargo +1.85.0 check --workspace --all-targets --all-features` | **exit 0** | executed |
| Repeat runs | `cargo test -p communication-engine --test speech_delivery` ×15; `cargo test -p ce-delivery --test worker` ×15 | **15 out of 15** each | executed |
| Dependencies | `git diff -- Cargo.toml Cargo.lock 'crates/*/Cargo.toml' 'adapters/*/Cargo.toml'` | empty | inspected |

* **First run on the fixed tree: exit 101.** One Phase 7 test failed at a
  load-sensitive bound; it was not reproduced. See O-7. The repeat run
  above is the result recorded.
* **Ignored (7 per test step):** the existing Phase 7 audit
  reproductions `r1` to `r7`.
* **Not run:**
  * CI on the audit commit. The workflow runs on a push to any branch,
    so it runs when this branch is pushed. Its result was not known when
    this record was written, and acceptance does not rest on it.
  * The Talktual app and adapter gates (untouched).
  * Any non-x86_64 runtime, audio hardware or real synthesizer.
* The raw logs are in this session's scratchpad and are not durable.

## 6. What this audit does not establish

* **The fixes are not independently re-checked.** Phases 6 to 8 closed on
  a re-check by a fresh session. The same practice here would be a fresh
  session re-checking F9-1 to F9-4 against this record.
* **No real synthesizer and no audio hardware** (B-1 is blocked). Pacing
  and completion are verified against the fake backend's `pull()`, and
  against the memory output that copies its counters.
* **No security certification, no latency claim** and no certification
  of the phase. This is an engineering audit.
