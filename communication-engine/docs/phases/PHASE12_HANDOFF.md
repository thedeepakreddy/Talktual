# Phase 12 handoff: adaptive execution, routing and resilience

This brief is for a **separate session** that implements Phase 12 while
the main session implements Phase 11. It is self-contained. Read all of
it before changing anything, then read the files it points to.

* **Scope:** Phase 12 only, requirements CE-P12-R001..R011
  (`PHASES_10_15_PLAN.md` §4).
* **Not in scope:**
  * Phase 11 (memory, REWIND, `SyncMap`), Phase 13 (modalities,
    devices) and Phase 14 (API, SDK). The main session does those.
  * Any change to Phase 10 conversation code.
* **Base:** `main` at the Phase 10 commit. The main session gives the
  owner the commit id. Check that `git log -1 origin/main` mentions
  Phase 10 before you start.
* **ADR number:** **0038**. ADR-0037 is reserved for Phase 11.
* **Source documents** (authority order):
  1. owner decisions and the ADRs in `docs/architecture/adr/`;
  2. accepted phase reports in `docs/phases/`;
  3. code and tests;
  4. *Communication Engine — Phases 10–15 Detailed Engineering
     Specification* (owner PDF; its Phase 12 section is restated in §3
     below);
  5. this brief;
  6. your inference, labelled as inference.

  Where this brief and the repository disagree, the repository wins. Say
  so in your report.

## 1. Rules (binding)

### 1.1 Owner authorization, verbatim

> Protect main. Do not force-push. Do not rewrite history. Do not
> perform destructive resets. Do not discard user changes. Do not make
> unrelated cleanup changes.

> Local commits are permitted only when the baseline is unambiguous, the
> changes are scoped and the required verification has completed.

> If the repository state is unexpected or the working tree is dirty,
> stop and report before modifying anything.

> Do not introduce unapproved: Paid services. External APIs. Models.
> Datasets. Cryptographic libraries. Native libraries. Cloud services.
> Credentials or secrets. If a new dependency is essential, stop and
> request authorization.

> Do not weaken assertions or delete tests to manufacture a green build.

> Do not introduce identity verification, authentication, ranking or
> biometric claims unless explicitly specified and approved. Do not
> weaken existing biometric privacy restrictions.

### 1.2 Spec rules, verbatim

> Do not install dependencies, download models, use paid/external
> providers, transfer private data, change credentials or production
> config, deploy/publish, push/merge, or destructive Git actions without
> explicit approval.

> Never claim tests, benchmarks, provider/device coverage, production
> validation or certification that were not executed and evidenced.

> Small diffs, source-consistent style, no unrelated refactors. Preserve
> compatibility unless approved ADR allows breaking change.

> Unknowns must be listed for owner decision, not guessed.

> Do not invent decisions, thresholds, quotas, APIs, SDK language,
> persistence policy or device support.

### 1.3 Repository rules

* Every commit message ends with the line `Built by Deepak and Claude`.
* No `Co-Authored-By` or `Claude-Session` trailers. No session links and
  no model names in commits, code or docs. These repository rules
  override any default attribution your tools suggest.
* No new crates from crates.io. A new **workspace** crate (path
  dependency) is fine. `Cargo.lock` may change only by adding that path
  crate.
* No phase may be self-certified. You report status and evidence. The
  owner decides.

### 1.4 Git protocol for this parallel session

1. Work on the branch your session is assigned. **Never push to
   `main`.** Never force-push. Never rebase or rewrite pushed commits.
2. Do not merge `main` into your branch unless the owner asks. The main
   session integrates your branch with a merge commit, resolves any
   conflicts, reruns `scripts/verify.sh` and fast-forwards `main`.
3. Push your branch when verification passes. Retry network errors up
   to 4 times with backoff.
4. End with the report in §9. The owner pastes it into the main session.

## 2. Repository orientation

| Item | Where / value |
|---|---|
| Engine workspace | `communication-engine/` (Rust 2024, toolchain 1.97.0, **MSRV 1.85**: no let-chains; `is_some_and`/`is_none_or` are fine) |
| Lints | `unsafe_code = forbid`; `cargo clippy --workspace --all-targets --all-features -- -D warnings` (includes `field_reassign_with_default`); examples use `#![allow(clippy::print_stdout)]` |
| Full gate | `communication-engine/scripts/verify.sh` (about 10 min): fmt, clippy, tests (default and all features), docs, smoke, per-phase release gates, cross-target check, `cargo deny`. Must exit 0. **Run `cargo fmt --all` first.** |
| CI | `.github/workflows/communication-engine.yml`, jobs `gates` (verify.sh) and `msrv` (`cargo +1.85.0 check --workspace --all-targets --all-features`) |
| Contracts | `crates/ce-core/src/` (one module per domain; e.g. `conversation.rs`, `translation/`, `speech/`) |
| Runtime actor | `crates/communication-engine/src/runtime/core.rs`, with domain modules in `runtime/core/*.rs` (`speech.rs`, `translation.rs`, `semantic.rs`, `delivery.rs`, `pipeline.rs`, `conversation.rs`) |
| Commands / events | `ce-core/src/command.rs`, `ce-core/src/event.rs`; dispatch in `runtime/core.rs`; events via `emit` / `emit_caused(payload, privacy, session, causation)` |
| Facade | `crates/communication-engine/src/lib.rs` (`Engine::*` async methods) |
| Event tag rule | each domain's event enum uses `#[serde(rename_all = "snake_case", tag = "<topic>_event")]`, e.g. `conversation_event`. Use **`route_event`** |
| Bridge (outside the workspace, own `Cargo.lock`) | `adapters/talktual-bridge/` (`src/protocol.rs`, `src/lib.rs`, `tests/bridge.rs`, `README.md`). Forwards session events to the browser as `ce-event {topic, kind, data, privacy}`; `ce_event()` in `src/lib.rs` lists the tag keys used for `kind`: **add `"route_event"`** |
| Frontend | `src/engineLab/labState.ts` (pure reducer), `src/engineLab/useEngineLab.ts` (hook), `src/pages/EnginePage.tsx` (one section per phase), tests in `src/engineLab/labState.test.tsx` with recorded fixtures in `src/engineLab/__fixtures__/*.jsonl`. Scripts: `npm run lint` (tsc), `npm test` (vitest), `npm run build` |
| Phase 10 example to imitate | ADR-0036, `crates/ce-conversation/`, `runtime/core/conversation.rs`, `tests/conversation_runtime.rs`, the Phase 10 step in `verify.sh`, the `Phase10` section in `EnginePage.tsx` |

### 2.1 What already exists and must be reused (Phase 12 must not duplicate it)

| Mechanism | Where | Notes |
|---|---|---|
| Recognizer selection | `runtime/core/speech.rs` `resolve_adapter()` (about line 168) | explicit `RecognitionConfig.adapter` id, else the **first registered** recognizer |
| Translation selection and fallback chain | `runtime/core/translation.rs` `select_adapters()` (about line 159); `ce-translate/src/processor.rs` (fallback counters, `fallback_from`) | primary = explicit id, or the first adapter that supports the pair and the privacy policy (`privacy.allow_remote` excludes `Locality::Remote`); then the explicit `fallback` list. Fallback is used only for `UnsupportedPair` / `NoCoverage` |
| Per-request bounds | `ce-core/src/translation/config.rs` `TranslationBudget` | `deadline_ms`, `max_retries` (0..=2, default 0), `max_consecutive_errors`, `stall_timeout_ms`, `queue` |
| Failure reasons | `ce-core/src/translation/model.rs` `UnavailableReason` | `AdapterError`, `Timeout`, `MalformedOutput`, … These, and worker failure/stall events, are the inputs that feed circuit state |
| Worker supervision | `ce-speech/src/worker.rs` (stall and load timeouts), `ce-translate/src/worker.rs`, `ce-semantic/src/worker.rs` | **the only supervisors.** Phase 12 adds none |
| Worker admission / scheduling | `runtime/core/pipeline.rs` `admit_worker_start()` (Phase 7, ADR-0030..0033) | **the only scheduler.** Phase 12 adds none |
| Metrics | `Engine::metrics()` → `MetricsSnapshot` (`runtime/metrics.rs`); Phase 7 timeline and latency (`ce-orchestrate`) | the only resource telemetry. There is **no** CPU/GPU/memory/thermal telemetry, and adding it would need a new dependency (not approved) |
| Capability listings | `Engine::recognizers()`, `translation_adapters()`, `semantic_adapters()`, `synthesizers()` | `AsrCapabilities`, `TranslationCapabilities`, `SemanticCapabilities`, `SynthesisCapabilities` |
| Locality | `ce-core/src/semantic/model.rs` `Locality {InProcess, LocalService, Remote}` | `AsrCapabilities` has **no** locality field (see U-1) |
| Consent | `ce-core/src/privacy.rs` `ConsentPurpose::RemoteProcessing` | remote routes need this consent **and** policy permission |

## 3. Phase 12 in the specification (restated)

* **Mission.**
  * Choose among already-integrated, approved implementations, based on
    policy, capability, availability, measured resource state,
    latency/quality constraints and consent.
  * Protect the runtime from overload, with predictable degradation,
    bounded retries, fallback and recovery.
  * Expose auditable route decisions without secrets or payload.
* **Seams:**
  * policy resolver;
  * capability registry adapter;
  * resource governor (only from existing telemetry; sampling and
    freshness defined);
  * router (deterministic; explanation and decision metadata);
  * resilience controller (timeout, retry budget, circuit breaker,
    backoff, failover, recovery; reuse existing mechanisms);
  * execution supervisor seam (the existing lifecycle; cancellation,
    deadlines, idempotency, stale-result guards);
  * privacy-safe telemetry.
* **Contracts:** `ExecutionRequest`, `CapabilityDescriptor`,
  `RouteDecision`, `Budget` ("unset values are not guessed"),
  `CircuitState` (closed / open / half-open, failure class, cooldown,
  probe policy, transitions), `ExecutionOutcome` (success / partial /
  failure / cancel, provenance, timings, route history, no content).
* **Invariants:**
  * only approved, policy-eligible routes; privacy and locality outrank
    convenience;
  * never retry non-idempotent operations;
  * retries are bounded by count and time, and backoff/jitter need a
    documented policy;
  * cancellation and deadlines are terminal: no fallback resurrects
    cancelled work;
  * stale or unavailable telemetry has deterministic safe behaviour;
  * partial results are distinguished from complete ones, and provider
    errors are not disguised;
  * nothing is downloaded or exposed.
* **Milestones:** 12.0 inventory (done in §2.1; confirm it) → 12.1 ADR →
  12.2 contracts → 12.3 governor → 12.4 router → 12.5 resilience →
  12.6 runtime integration (prove there is no second scheduler or
  supervisor) → 12.7 simulations (saturation, unavailable providers,
  stale telemetry, deadline exhaustion, recovery) → 12.8 tuning only
  from measured evidence, plus the handoff to Phase 13.
* **Non-goals:** no new provider or model integrations; no invented
  cost, latency or SLA thresholds; no Phase 13 work.

### 3.1 Decisions already made (from `PHASES_10_15_PLAN.md` §3)

* **D-07:**
  * Ties break by explicit preference order, then registration order.
  * Circuit, retry and backoff parameters have **no library defaults**:
    the host supplies them.
  * Values the bridge uses are labelled *local-development values* in
    code and docs.
* **D-11:** enforcement can exist without values; nothing is limited
  until configured.
* **A-6** (approval gate): any quota, pricing or SLA value is blocked
  pending the owner.

## 4. Design to implement

This is a proposal that fits the repository. Refine it in ADR-0038 if
the code shows a better fit, and record every deviation.

### 4.1 Contracts: `crates/ce-core/src/route.rs` (new; add `pub mod route;` to `ce-core/src/lib.rs`)

* `RouteDomain`: `Recognition`, `Translation` (the two domains
  integrated in R009). `Semantic` and `Synthesis` are descriptor-only
  (listed, not routed), unless integrating them is small and tested.
* `CapabilityDescriptor` (R001):
  * fields: `domain`, `adapter` (id), `version`,
    `locality: Option<Locality>` (`None` = not declared), `languages`
    (as declared, normalized to `LanguageTag`s or "any"), `streaming`,
    `deterministic`, `limits` (max input chars, max concurrent streams,
    max utterance ms, as declared), `registration_index`;
  * built by **pure functions** from the existing capability structs.
    No new registry (spec X-5).
* `RoutePolicy` (R002):
  * fields:
    * `permitted: Option<Vec<String>>` (`None` = any registered);
    * `denied: Vec<String>`;
    * `prefer: Vec<String>` (tie-break order);
    * `locality: LocalityPolicy {Any, NoRemote, InProcessOnly}`;
    * `sensitivity: DataSensitivity {Ordinary, Personal, Sensitive}`
      (`Sensitive` forbids `Remote` whatever else is set);
    * `redact_providers: bool`;
    * `circuit: Option<CircuitPolicy>`;
    * `retry: Option<RetryPolicy>`;
    * `budget: Budget`;
  * `deny_unknown_fields`, validated, with a typed error code
    `route.invalid_policy`;
  * a remote candidate also needs `RemoteProcessing` consent at decision
    time.
* `Budget` (R004): `deadline_ms`, `max_attempts`, `max_concurrent`,
  `queue` are all `Option<…>`, and `None` = not applied. **No `Default`
  that fills numbers.**
* `CircuitPolicy`: `failure_threshold` (consecutive counted failures),
  `cooldown_ms`, `half_open_probes`. `RetryPolicy`: `max_attempts`,
  `max_elapsed_ms`, `backoff: Backoff {initial_ms, max_ms, multiplier}`,
  with **no jitter** (deterministic; jitter would need an owner policy).
  Neither type implements `Default`.
* `FailureClass`: `Timeout`, `AdapterError`, `MalformedOutput`,
  `Stalled`, `LoadTimeout`, `Unavailable`. Only these count toward a
  circuit. `UnsupportedPair`, `NoCoverage`, `InputTooLong` and similar
  are **capability misses, not failures**.
* `CircuitState`: `Closed {failures}`, `Open {since, until, class}`,
  `HalfOpen {probes_left}`. `CircuitTransition {adapter, from, to,
  class, at}`.
* `ReasonCode`, the closed set used in decisions:
  * rejections: `not_permitted`, `denied`, `locality`, `no_consent`,
    `sensitivity`, `capability_mismatch`, `circuit_open`,
    `budget_exhausted`, `telemetry_unknown`;
  * selection basis: `preferred`, `registration_order`, `explicit`.
* `RouteDecision` (R003):
  * fields: `id`, `revision`, `session`, `stream`, `domain`,
    `selected: Option<adapter>`, `candidates: Vec<CandidateVerdict
    {adapter, eligible, reasons}>`, `fallback_chain`,
    `snapshot_age_ms: Option<u64>`, `decided_at` (`MonotonicTime`),
    `policy_fingerprint` (non-cryptographic `fnv1a64`, labelled; see
    `ce-core::voice::common::fingerprint`);
  * when `redact_providers` is set, adapter ids appear as
    `adapter-<index>`.
* `ExecutionOutcome`: `Success`, `Partial {reason}`, `Failure {class}`,
  `Cancelled`, `DeadlineExceeded`, with `attempts`, `route_history`
  (adapter ids or redacted ids) and timings. **No content.**
* `RouteEvent`, with `#[serde(rename_all = "snake_case", tag =
  "route_event")]`: `Decided(RouteDecision)`,
  `FallbackUsed {from, to, reason}`, `CircuitChanged(CircuitTransition)`,
  `Saturated {domain, limit}`, `Recovered {adapter}`,
  `Rejected {domain, reasons}`, `Outcome(ExecutionOutcome)`. Privacy
  class: operational (find the existing class used for non-content
  events and reuse it).
* Serialization round-trip tests, as in `conversation.rs`.

### 4.2 Logic: `crates/ce-route/` (new workspace crate; pure and synchronous, injected time, no tokio)

* `policy.rs`: resolves an effective policy (host default, then
  per-session override) and validates it.
* `router.rs`:
  * constraint filter, then deterministic order (`prefer`, then
    `registration_index`), then `RouteDecision` with per-candidate
    reasons;
  * the same inputs always give the same decision (property test with a
    deterministic generator; no new dependency).
* `governor.rs` (R005):
  * builds a `ResourceSnapshot` from **existing** metrics: worker
    counts, queue depth, admission refusals, observed stage latency if
    exposed;
  * each snapshot carries `sampled_at`; freshness is
    `policy.budget`-driven or `None`;
  * **Safe unknown behaviour:**
    * stale or missing telemetry never *widens* admission;
    * resource-based preference is skipped;
    * the decision carries `telemetry_unknown`;
    * the existing Phase 7 admission limits still apply.

  Document this in the ADR.
* `circuit.rs` (R006): a pure state machine. Transitions are recorded,
  cooldown is measured with the injected clock, and the half-open probe
  count is bounded. Recovery and oscillation tests (repeated
  open → half-open → open).
* `retry.rs` (R007): a budget by count **and** elapsed time; exponential
  backoff capped at `max_ms`; `is_retryable(op)` true only for
  operations declared idempotent.
  * Starting a worker before any input has been fed is idempotent; it
    is retryable on another route.
  * A translation request keyed by utterance revision is already
    retried by `TranslationBudget.max_retries`; reuse it and do not add
    a second retry loop.
  * Anything that has emitted output is not retried.

### 4.3 Runtime integration (R008, R009, R010)

* New `runtime/core/route.rs` with `RouteState` in the core actor:
  policy, per-adapter circuits, a bounded recent-decisions ring (the
  bound is a documented constant or a config value, and overflow is
  counted), and counters.
* **No policy set ⇒ today's behaviour, byte for byte.** Add a test that
  shows identical adapter selection and events with routing off. This
  is the compatibility guarantee (risk K-2).
* With a policy:
  * `resolve_adapter()` (speech) and `select_adapters()` (translation)
    ask the router;
  * the selected adapter and the `fallback_chain` replace "first
    registered" and the explicit list;
  * an explicit adapter id in the config still wins, but is still
    checked against policy (privacy outranks convenience);
  * a refusal is a typed `CapabilityResolution` error with code
    `route.no_eligible_route` and the reasons in context.
* Circuit input:
  * the core observes the existing translation `Unavailable` events
    (reasons mapped to `FailureClass`) and worker failed/stalled
    events;
  * no adapter code changes; on a transition, emit `CircuitChanged`;
  * an open circuit removes that adapter from new decisions until its
    cooldown passes, then allows half-open probes.
* Fallback at start time (R008):
  * if the selected worker fails to start, or fails before emitting
    anything, the next eligible route may start, within the retry
    budget;
  * **never** after the stream or session was stopped, cancelled or
    closed, and never past the deadline;
  * test the race with channels or barriers, not sleeps.
* Commands and facade:
  * `Engine::set_route_policy(session: Option<SessionId>,
    policy: Option<RoutePolicy>)` (`None` clears it);
  * `Engine::route_status(session) -> RouteStatus {policy, descriptors,
    circuits, recent_decisions, governor, counters}`;
  * `Engine::capability_descriptors()`.
  * Commands are added to `command.rs` and dispatched in `core.rs`, as
    the conversation commands are.
* Tests in `crates/communication-engine/tests/route_runtime.rs`:
  * scripted adapters (the existing scripted recognizer and translation
    adapters in `ce-testkit` or the crates' `scripted` modules), all
    labelled scripted;
  * the cases: privacy outranks preference, consent gating, circuit
    opening on scripted timeouts, half-open recovery, a fallback that
    never follows cancellation, deadline exhaustion, saturation through
    the existing admission, stale telemetry, redaction, and the
    no-policy compatibility test.

### 4.4 Bridge and frontend (R011)

* **Bridge** (`adapters/talktual-bridge`):
  * `start` gains an optional `routes` object (a `RoutePolicy`, applied
    to the session before the recognizer starts);
  * a new client message `{"type":"routes"}` replies with
    `{"type":"routes", ...RouteStatus}`;
  * `status` gains `routes`;
  * add `"route_event"` to the `ce_event()` kind list;
  * any circuit or retry numbers the bridge itself supplies are
    labelled *local-development values*;
  * test in `tests/bridge.rs`, document in `README.md`.
* **Build note:** the bridge depends on `sherpa-onnx-sys` 2.0.3, whose
  build script downloads `sherpa-onnx-v2.0.3-linux-x64-static-lib.tar.bz2`
  from GitHub and can fail TLS behind a proxy.
  * If it does, download that archive with your environment's CA bundle
    into a scratch directory, check sha256
    `f927e695d29b8c7ea3fda97eed215204b210fd57f9faf990a93377bac098ad57`,
    and `export SHERPA_ONNX_ARCHIVE_DIR=<that dir>` (documented in the
    bridge README; approved native library, ADR-0023).
  * Do **not** download speech models. The real-model tests stay
    `#[ignore]`.
* **Frontend:**
  * `labState.ts` gains a `routes` slice: decisions newest first,
    circuits by adapter, counters, folded from `topic === 'route'`
    events and the `routes` reply;
  * `useEngineLab.ts` gains `requestRoutes()` and a `routes` start
    option;
  * `EnginePage.tsx` gains a `Phase12` section titled
    `Phase 12 · Routing: decisions, circuits, fallback`, with an
    explanation paragraph, the latest decision with per-candidate
    reasons, a circuit table and counters. The page must say that
    circuit numbers come from the host, not the engine;
  * a recorded fixture `src/engineLab/__fixtures__/bridge-route-session.jsonl`
    from the bridge test (set an env var to write it, as the
    conversation test does with `BRIDGE_CONVERSATION_SAMPLE_OUT`);
  * tests in `labState.test.tsx`. Heading regexes are anchored, e.g.
    `/^Phase 12 ·/`; keep them anchored.

### 4.5 Gate and docs

* `scripts/verify.sh`:
  * add a step after the Phase 10 step: `cargo test --release -p
    ce-route` and `cargo test --release -p communication-engine --test
    route_runtime`;
  * add `-p ce-route` to the cross-target `cargo check` list.
* `docs/architecture/adr/0038-routing-and-resilience.md`: context;
  decision; the policy hierarchy; criteria priority (privacy, then
  consent, then explicit choice, then capability, then circuit, then
  preference, then registration order); budget semantics; safe unknown
  behaviour; what is reused; alternatives; consequences.
* `docs/phases/phase-12-report.md`:
  * a requirement table (R001..R011: implemented / verified / limited /
    blocked, with evidence);
  * what was measured and how;
  * limitations;
  * open owner decisions;
  * the Phase 13 handoff (route policy, budget, fallback, locality and
    decision contracts).
* Do **not** edit the ledger in `PHASES_10_15_PLAN.md`. The main session
  updates it when it integrates your branch.

## 5. Unknowns: list them, do not decide them

| # | Question | Default this work uses (safe; change on owner decision) |
|---|---|---|
| U-1 | Recognizers declare no locality | Descriptor `locality: None`. Under `NoRemote` or `InProcessOnly`, an undeclared locality is **not eligible** (fail closed), and the reason is recorded. The ADR must flag that a host must declare locality (the change would be additive) |
| U-2 | Circuit, retry and backoff values | none in the library; host-supplied; the bridge uses labelled local-development values |
| U-3 | Quality floor | not representable without approved quality metrics; the field is absent; list it as an owner decision |
| U-4 | Cost ceiling | none (A-6) |
| U-5 | Per-session versus engine-wide circuits | engine-wide per adapter (failures are a property of the adapter); state this in the ADR |

## 6. Avoiding merge conflicts with Phase 11

The main session edits the same shared files at the same time. To keep
the merge mechanical:

* Put new code in **new files**: `ce-core/src/route.rs`, `crates/ce-route/`,
  `runtime/core/route.rs`, `tests/route_runtime.rs`, ADR-0038, the report
  and the fixture.
* In shared files, make only **additive** edits, in one contiguous hunk
  per file where possible, placed **directly after the Phase 10 /
  conversation entries**:
  * `ce-core/src/{lib,command,event}.rs`;
  * `runtime/core.rs`, `runtime/core/{speech,translation}.rs`;
  * the facade `src/lib.rs`;
  * workspace `Cargo.toml`, `crates/communication-engine/Cargo.toml`,
    `Cargo.lock`;
  * `scripts/verify.sh`;
  * the bridge `src/{lib,protocol}.rs`, `tests/bridge.rs` and
    `README.md`;
  * `labState.ts`, `useEngineLab.ts`, `EnginePage.tsx`,
    `labState.test.tsx`.
* Do not reorder, rename, reformat (beyond `cargo fmt`) or "tidy"
  existing code. Do not touch conversation code.
* In `resolve_adapter()` / `select_adapters()`, add one early branch
  ("if a route policy is set, ask the router") and leave the existing
  body untouched for the no-policy path.

## 7. Verification you must run and record

Run all of these on your final commit and paste the summary lines:

```bash
cd communication-engine && cargo fmt --all && scripts/verify.sh
```

```bash
cd communication-engine && cargo +1.85.0 check --workspace --all-targets --all-features
```

(If the 1.85.0 toolchain is not installed, install it with rustup, or
say it was not run.)

```bash
cd communication-engine/adapters/talktual-bridge && cargo test && cargo test --release && cargo clippy --all-targets -- -D warnings && cargo fmt -- --check && cargo deny check
```

```bash
npm ci && npm run lint && npm test && npm run build
```

* Record the pass / fail / ignored counts of `verify.sh`. The baseline
  at Phase 10 is in `docs/phases/phase-10-report.md`.
* Repeat timing-sensitive tests (route runtime and the bridge test) at
  least 5 times in release and 3 in debug, and record the result.
* Label every metric: scripted or synthetic, environment, method. Do
  not invent targets.

## 8. Definition of done

* R001..R011 each have a status and evidence. **Blocked** items name
  their gate.
* `verify.sh` exits 0, the MSRV check passes, the bridge and frontend
  checks pass, and the repeat runs are recorded.
* No dependency from crates.io was added. `git diff origin/main --stat`
  touches only the files in §4 and §6.
* The branch is pushed. Nothing was pushed to `main`.

## 9. Final report (the owner pastes this into the main session)

```
PHASE 12 REPORT
Branch: <name>    Base: <main commit>    Head: <commit>
Commits: <oneline list>
Files: <git diff --stat origin/main...HEAD>
Shared-file hunks: <file: one-line description, for every file in §6>
Requirements: R001..R011 -> status, evidence (test names / commands)
Verification: verify.sh exit + counts; MSRV; bridge (debug/release counts, repeats);
              frontend lint/test/build counts
Measurements: <what, method, environment, labelled synthetic/scripted>
Deviations from PHASE12_HANDOFF.md: <list with reasons>
Unknowns / owner decisions: <U-1..U-5 outcome, any new>
Limitations: <list>
Phase 13 handoff: <contracts and how to use them>
```
