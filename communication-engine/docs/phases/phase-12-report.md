# Phase 12 report — Adaptive execution, model routing and resilience

* **Status:** implemented and verified with scripted adapters. **Not
  certified.** Acceptance is the owner's decision. The Phase 15 audit
  re-examines this phase.
* **Basis:**
  * the brief: `PHASE12_HANDOFF.md`, and `PHASES_10_15_PLAN.md`
    (CE-P12-R001..R011, D-07, D-11, A-6);
  * the decision record: ADR-0038;
  * the code and tests listed below.
* **Base:** `main` at `62681c7`.
* **Dependencies:** no new external crates, models or native libraries.
  The new workspace crate `ce-route` depends on `ce-core` only.

## 1. What was built

| Part | Where |
|---|---|
| Contracts: `RouteDomain`, `CapabilityDescriptor`, `RoutePolicy`, `Budget`, `CircuitPolicy`, `RetryPolicy`, `Backoff`, `FailureClass`, `CircuitState`, `ReasonCode`, `ExecutionRequest`, `RouteDecision`, `ExecutionOutcome`, `RouteEvent` (tag `route_event`), `RouteStatus` | `crates/ce-core/src/route.rs`; commands in `command.rs`; `EventPayload::Route` in `event.rs` |
| Logic, pure and synchronous: policy resolution, router, governor, circuit, retry budget | `crates/ce-route/src/{policy,router,governor,circuit,retry}.rs` |
| Runtime: decisions at recognition and translation start, circuits fed from existing events, fallback, cancellation, outcomes | `crates/communication-engine/src/runtime/core/route.rs`; hooks in `runtime/core.rs`, `runtime/core/{speech,translation}.rs` |
| Facade | `Engine::{set_route_policy, route_status, capability_descriptors}` |
| Bridge | `start` gains `routes`; new `routes` message; `status.routes`; `end` waits for the recognition's route outcome (`adapters/talktual-bridge`) |
| Frontend | Engine Lab section "Phase 12 · Routing: decisions, circuits, fallback", off by default (`src/engineLab/labState.ts`, `useEngineLab.ts`, `src/pages/EnginePage.tsx`) |
| Gate | `scripts/verify.sh` step "routing (Phase 12)" |

The inventory of the brief (§2.1) was confirmed in the code. Reused and
not duplicated: worker admission, generations, stall and load timeouts,
abandoned-worker accounting (Phase 7), `TranslationBudget` and the
in-worker fallback (Phase 6), the adapters' capability structs, session
consents.

## 2. Requirements

"runtime" is `crates/communication-engine/tests/route_runtime.rs`; the
others are `crates/ce-route/tests/*.rs`. All adapters in them are scripted.

| ID | Status | Evidence |
|---|---|---|
| CE-P12-R001 descriptors | verified, **limited** | `ce-core` `descriptors_repeat_what_adapters_declare_and_guess_nothing`; runtime `descriptors_come_from_the_registered_adapters`. Limitation: recognizers declare no locality (U-1); semantic and synthesis adapters are listed, not routed |
| CE-P12-R002 policy | verified, **limited** | policy `a_session_cannot_loosen_the_hosts_privacy_or_bounds`, `a_session_can_tighten_and_replaces_tuning`; router `privacy_outranks_preference_and_an_explicit_choice`, `an_undeclared_locality_fails_closed_where_locality_matters`; runtime `privacy_outranks_preference_and_an_explicit_choice`, `a_remote_adapter_needs_consent_at_each_decision`, `a_recognizer_without_a_declared_locality_fails_closed`. Limitation: the **quality floor is blocked** on approved quality metrics (U-3) |
| CE-P12-R003 router | verified | router `property_decisions_are_deterministic_and_never_break_a_rule` (4 000 seeds), `registration_order_decides_when_nothing_else_does`, `preference_comes_before_registration_order`; runtime `preference_decides_and_every_candidate_says_why`, `an_allowed_explicit_choice_wins_over_preference`, `capability_mismatches_are_not_failures` |
| CE-P12-R004 budget | verified | `ce-core` `an_empty_policy_sets_no_number`; governor `nothing_is_applied_that_is_not_configured`; retry `without_a_retry_policy_there_is_no_second_attempt`; runtime `a_session_budget_limits_its_workers`, `without_a_retry_policy_a_failure_is_final` |
| CE-P12-R005 governor | verified, **limited** | governor `a_bound_that_cannot_be_checked_refuses`, `stale_or_missing_telemetry_without_a_bound_is_only_marked`; runtime `stale_telemetry_never_widens_admission`, `the_snapshot_shows_the_workers`, `the_existing_admission_still_refuses_and_says_so`. Limitation: only telemetry the engine already has; recognizers report no live backlog; CPU, memory and thermal state are not measured |
| CE-P12-R006 circuits | verified | circuit (8 tests, including `oscillation_is_paced_by_the_cooldown`, `probes_are_bounded_and_a_silent_one_returns_its_place`); runtime `timeouts_open_a_circuit_and_a_probe_closes_it_again`, `a_half_open_circuit_serves_one_probe_at_a_time_and_circuits_are_shared` |
| CE-P12-R007 retries | verified | retry (6 tests); runtime `nothing_is_replaced_after_it_published`, `a_waiting_fallback_starts_when_its_backoff_has_passed` |
| CE-P12-R008 cancellation, deadline | verified | runtime `a_failure_after_a_stop_never_falls_back` (the failure is held behind a gate until the stop was handled, no sleeps), `a_waiting_fallback_never_outlives_what_it_was_for` (8 ways to end it), `no_attempt_begins_after_the_deadline`, `a_waiting_translator_ends_with_its_source`, `a_stop_that_times_out_still_ends_the_execution` |
| CE-P12-R009 integration | verified | runtime `without_a_policy_selection_and_events_are_as_before` and the comparison with the base in §3; `a_recognizer_that_does_not_load_is_replaced_before_anything_was_published`, `a_translator_that_does_not_load_is_replaced`, `a_load_that_takes_too_long_is_replaced`, `pipelines_ask_the_router_before_and_when_they_start`. `ce-route` has no threads, timers or async code; `runtime/core/route.rs` starts workers only through the existing start functions |
| CE-P12-R010 events, redaction | verified, **limited** | `ce-core` `decisions_events_and_status_round_trip`; runtime `redaction_hides_provider_names_in_route_events_status_and_errors`, `outcomes_say_what_is_missing`, `the_decision_ring_is_bounded_and_counts_what_it_drops`. Limitation: redaction covers routing only, not the events of other phases |
| CE-P12-R011 frontend | verified with the scripted recognizer, **limited** | bridge `routes_are_decided_reported_and_enforced`; Lab tests "folds decisions, circuits and outcomes …", "shows the circuit as it changes …", "merges snapshots with events …", page test "sends a route policy when asked …". Limitation: the bridge has one recognizer, so the page cannot show a real fallback; the sherpa model path was not run |

## 3. Measurements (scripted, synthetic; this machine)

* **Compatibility with the base.** One scenario without a policy (scripted
  recognizer and translators, synthetic signal, manual clock; recognition,
  translation with in-worker fallback, stop) ran on an untouched copy of
  `62681c7` and on this branch. Every event was dumped as JSON, grouped by
  topic, without the fields that hold wall-clock processing times. The two
  dumps were byte-identical (same SHA-256).
* **Do the tests notice errors?** Fifteen deliberate faults were put into a
  copy of `runtime/core/route.rs`, one at a time. The runtime tests caught
  14. The one they missed (sampling telemetry without a policy) got an
  assertion.
* **Cost of a decision** (synthetic candidates, release build, one thread
  of this container; 100 000 decisions each, a separate small program that
  is not in the repository): median 1.1 µs with 1 candidate, 1.8 µs with 4,
  6.0 µs with 16. This is the router alone, without the runtime. Treat it
  as indicative.
* **Nothing was tuned.** There are no targets, and no provider was
  measured.

## 4. Verification

| Check | Result |
|---|---|
| `scripts/verify.sh` (full gate) | exit 0, "all gates passed": 1 865 passed / 0 failed / 14 ignored across 221 test binaries (Phase 10 baseline 1 623 / 0 / 14 across 201). The gate runs many suites more than once. The cross-target checks were **skipped**: no other target is installed here |
| MSRV `cargo +1.85.0 check --workspace --all-targets --all-features` | exit 0 |
| `cargo deny check` (workspace, in the gate) | advisories, bans, licenses, sources ok |
| Bridge: `cargo test` debug and `--release` | 7 passed, 2 ignored (real model), plus 1 protocol test, each; clippy `-D warnings` clean; fmt ok; `cargo deny check` ok |
| Repeats: `route_runtime` (34 tests) and the bridge tests (7) | each 5 / 5 release and 3 / 3 debug, the two suites running side by side |
| Frontend: `npm run lint`, `npm test`, `npm run build` | clean; 32 files, 556 tests passed (Phase 10: 552); build ok |
| The page in a browser | the Phase 12 section was looked at in Chromium at 1 280 px and 390 px, with the recorded bridge session. The page is wider than a 390 px screen because of the event log; it was before this phase |

Not run: the real-model bridge tests (`#[ignore]`), any other platform or
target, any real provider.

## 5. Deviations from the brief

* `Budget.snapshot_max_age_ms` was added: §4.2 asks for freshness driven by
  the budget, and §4.1 lists no field for it.
* `RouteDecision.telemetry_unknown` is a field, because telemetry can be
  unknown without any candidate being rejected for it.
* `ExecutionRequest` and two reasons for a partial result are part of the
  contracts (§3 names the first).
* A fallback adapter of a translation chain that cannot be created or
  loaded no longer makes the start fail **when a policy is set**; it is
  left out and counted.
* An adapter whose circuit is half-open can be selected but never stands
  in a chain.
* The bridge supplies no circuit or retry numbers. The page sends what the
  user types; only the bridge test has values, labelled as local
  development values.
* `ARCHITECTURE.md` and `docs/architecture/events.md` do not mention Phase
  12 yet. They are outside the files the brief allows; the integrating
  session should add them.

## 6. Limitations

* A stage owned by a **pipeline** gets no fallback from routing; the
  pipeline's own policy decides (Phase 7). A pipeline refused in its
  pre-flight check returns the error, without a route event.
* Audio and transcripts that arrive between a failure and its replacement
  are lost.
* An open circuit, a new policy or withdrawn consent affects new decisions
  only. Running workers continue.
* `deadline_ms` forbids later attempts; it does not stop a running worker.
* A translation chain loads all its adapters up front, as before.
* A recognizer's `Reset` after an adapter error is not counted as a
  failure, because the worker recovered.
* `Speech started`, translation provenance and `capability_descriptors()`
  name adapters even when a policy redacts them.
* No real provider, model or device was used.

## 7. Open owner decisions

| # | Question | What the code does now |
|---|---|---|
| U-1 | Recognizers declare no locality | `None`; not eligible under `NoRemote`, `InProcessOnly` or `Sensitive`. To use these policies for speech, `AsrCapabilities` needs an additive field |
| U-2 | Circuit, retry and backoff values | none in the engine or the bridge |
| U-3 | Quality floor | not representable |
| U-4 | Cost ceiling (A-6) | none |
| U-5 | Circuits per session or engine-wide | engine-wide per adapter and domain |
| U-6 | An undeclared locality under `Any` with ordinary or personal data | eligible, as without a policy |
| U-7 | `Personal` sensitivity | accepted and shown, has no rule of its own; only `Sensitive` forbids remote processing |
| U-8 | Consent withdrawn, or a stricter policy set, while a remote worker runs | the worker continues, as before Phase 12. The next decision refuses |
| U-9 | Should redaction also cover the events of other phases? | no |
| U-10 | Decisions kept per session | 32, a documented constant; dropped ones are counted |

## 8. Handoff to Phase 13

* **Policy.** `Engine::set_route_policy(session, policy)`. `None` as the
  session is the default for all. A session can only tighten the default.
  Without any policy the engine behaves as before.
* **New domains.** Add a `RouteDomain`, a pure
  `CapabilityDescriptor::from_*`, and ask `ce_route::router::route` before
  the start. `Semantic` and `Synthesis` already have descriptors.
* **Locality and consent.** A new adapter should declare its locality;
  undeclared ones are refused wherever locality matters. Remote adapters
  need `RemoteProcessing` consent at each decision.
* **Budget.** Unset values do not apply. The host gives all numbers.
* **Fallback.** Only before the first published result, and never after a
  stop. A modality that fails alone (CE-P13-R007) can use the same
  `ExecutionOutcome` classes.
* **Decisions.** `RouteEvent` (topic `route`) is operational and has no
  content; `RouteStatus` holds the last decisions with reasons per
  candidate. Both can be shown to a user as they are.

## 9. Integration on the main line

The main session merged this branch (`b3788ed`) into the Phase 11 line
(`50de256`). It resolved the conflicts by keeping both sides: workspace
members, engine facade and core, `verify.sh`, the bridge protocol, handlers
and tests, and the Engine Lab state, hook, page and tests. In the bridge's
`open()` the order is: `Capture` consent, then memory (when asked for), then
the route policy, then the stream, then recognition. It also added the
Phase 12 sections to `ARCHITECTURE.md` and `docs/architecture/events.md`,
which this branch left to the integrator. Re-verified on the merged tree:

| Check | Result |
|---|---|
| `scripts/verify.sh` (full gate) | exit 0, "all gates passed": 1 972 passed / 0 failed / 14 ignored across 233 test binaries. Every gate in the run passed: the Phase 11 and Phase 12 release gates, the **cross-target checks** (aarch64-apple-darwin, aarch64-apple-ios, aarch64-linux-android, wasm32-unknown-unknown and x86_64-pc-windows-msvc, compile only) and `cargo deny` |
| MSRV (`cargo +1.85.0 check --workspace --all-targets --all-features`) | ok |
| Bridge (`cargo fmt --check`, `cargo clippy --all-targets -D warnings`, `cargo test` and `cargo test --release`) | clean; 9 passed / 0 failed / 2 ignored (the ignored tests need the real model) |
| Frontend (`npm run lint`, `npx vitest run`, `npm run build`) | lint ok; 561 tests passed in 32 files; build ok (the existing chunk-size warning) |

Phase 12 is not certified, and owner acceptance is pending. The owner
unknowns U-1..U-10 (§7) remain open.
