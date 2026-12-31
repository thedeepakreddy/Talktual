# ADR-0038 — Routing and resilience: policy, governor, router, circuits, fallback

Status: Accepted (Phase 12) · Date: 2026-12-26

## Context

Until Phase 12 the engine took the first registered recognizer, and the
first registered translator with every other one as its fallback. The
specification asks for a choice by policy, capability, consent and measured
state; for protection from failing providers; and for route decisions that
can be audited without content or secrets.

Much of the machinery existed already and must not be built twice:

* worker admission and generations (Phase 7), stall and load timeouts
  (the workers), abandoned-worker accounting;
* translation deadlines, retries and in-worker fallback (Phase 6);
* consent state in the session, capability structs of each adapter.

The specification forbids invented thresholds, new providers and a second
scheduler or supervisor.

## Decision

### Off by default

Without a `RoutePolicy` nothing in this ADR acts. Adapter selection, events
and errors are those of the earlier phases, no telemetry is sampled and no
circuit counts. `resolve_adapter()` and `select_adapters()` each gained one
early branch; their bodies are unchanged.

### Parts

* **`ce-core::route`**: the contracts. All values that limit something are
  `Option` or have no `Default`; an unset one does not apply.
* **`ce-route`**: pure and synchronous logic with injected time: `policy`,
  `router`, `governor`, `circuit`, `retry`.
* **`runtime/core/route.rs`**: state in the core actor. It asks `ce-route`
  and then calls the *existing* start functions, handing them the adapters.
  Admission, generations and supervision stay where they are.

### Policy hierarchy

The host sets a default for all sessions and may set a policy per session.
They are combined so that a session can **tighten** privacy rules and
bounds but never loosen them: `permitted` lists intersect, `denied` lists
join, the stricter locality, sensitivity, redaction and budget win. Its
preference order, circuit and retry values replace the host's when it has
them.

### Criteria, in priority order

1. **Privacy**: `permitted`, `denied`, locality, sensitivity, and the
   request's own `allow_remote`.
2. **Consent**: a remote adapter needs `RemoteProcessing` consent at the
   moment of the decision.
3. **Explicit choice**: an adapter named by the configuration wins over
   every preference, but is still checked against all other rules. If it
   may not run, the start is refused; nothing is substituted silently.
4. **Capability**: languages, partial input, declared stream limits.
5. **Circuit**.
6. **Preference**, 7. **registration order**.

1, 2, 4 and 5 (and the budget) are filters: a candidate must pass all of
them, and *every* rule it breaks is reported. 3, 6 and 7 only order what is
left. Load never changes the order. The same inputs give the same decision
(property test over 4 000 seeds).

A refusal is a `CapabilityResolution` error `route.no_eligible_route` with
the domain and the reasons.

### Undeclared capabilities

* **Locality.** Recognizers declare none. Undeclared is **not** in process:
  under `NoRemote`, `InProcessOnly` or `Sensitive` such an adapter is not
  eligible (fail closed). **A host that needs these policies for speech must
  have its recognizers declare a locality.** That needs an additive field
  in `AsrCapabilities`, which is an owner decision (U-1).
* **Languages.** Undeclared support is not a mismatch; the adapter answers
  for itself, as before.

### Budget semantics

| Value | Meaning |
|---|---|
| `deadline_ms` | From the request. No attempt begins at or after it. It does not stop a running worker: that would be a second supervisor |
| `max_attempts` | Upper bound on `retry.max_attempts`. Without a retry policy there is one attempt |
| `max_concurrent` | Workers of the domain in the session, checked before the engine's own admission, which applies in any case |
| `queue` | Highest total backlog of the domain at which a new worker may start. Recognizers report no live backlog, so there the bound cannot apply and decisions are marked `telemetry_unknown` |
| `snapshot_max_age_ms` | How old telemetry may be. Unset: any age is accepted, and the age is always shown |

### Governor and safe unknown behaviour

A `ResourceSnapshot` is put together from existing telemetry on each
housekeeping tick while a policy is set, and when one is set. It holds
worker counts and limits, translation backlog, processing percentiles,
abandoned workers and refused starts. CPU, GPU, memory and thermal state
are not measured and not estimated.

Stale or missing telemetry never widens admission: the decision says
`telemetry_unknown`; a `queue` bound that cannot be checked **refuses**; no
order depends on load, so there is no preference to skip; the Phase 7
limits apply.

### Circuits

* One circuit per adapter and domain, **engine-wide** (U-5): a failure is a
  property of the adapter, not of the session that met it.
* Counted: `Timeout`, `AdapterError`, `MalformedOutput`, `Stalled`,
  `LoadTimeout`, `Unavailable` (could not be created or loaded). An
  unsupported pair, no coverage, too long input and the like are capability
  misses and never count.
* `failure_threshold` consecutive failures open it; after `cooldown_ms`,
  measured with the injected clock, up to `half_open_probes` starts may
  probe it. One success closes it, one failure opens it again. A probe that
  ends without a verdict gives its place back.
* An open circuit only affects **new** decisions. It never stops or moves a
  running worker.
* The input is the workers' existing events. No adapter was changed.
* All numbers come from the host; the engine has none.

### Fallback

* **Within a translation worker** the chain works as in Phase 6, now in the
  router's order. An adapter of the chain that cannot be created or loaded
  is left out and counted; before Phase 12 it made the start fail.
* **Between workers**: a worker that failed *before it published anything
  about an input* may be replaced by the next route, within `max_attempts`,
  `max_elapsed_ms`, the backoff and the deadline. After output a second
  start could repeat or contradict what was published, so none follows.
* While another recognizer is going to take over, the translation and
  semantic workers behind it are not told that the transcripts ended. They
  are told if none starts after all.
* **Cancellation is terminal.** Stopping the recognition or translation,
  stopping or closing its stream, closing the session, clearing the policy,
  a new start on the stream or a shutdown marks the execution *before*
  anything else happens. A failure that arrives later finds nothing to
  continue. When a wait is over, policy, session, stream and limits are
  checked again.
* A start command cannot wait for a backoff. If the selected adapter cannot
  even be created and the next attempt is not due at once, the command
  returns the provider's error.
* Workers owned by a **pipeline** get no fallback here: what follows a
  failed stage is the pipeline's own policy (Phase 7). Pipeline starts and
  pre-flight checks do ask the router.
* No jitter: the schedule is deterministic. Jitter would need a policy.
* Nothing here retries a translation request; `TranslationBudget` does.

### What is published

`EventPayload::Route` (topic `route`, tag `route_event`, all
`Operational`): `decided`, `fallback_used`, `circuit_changed`, `saturated`,
`recovered`, `rejected`, `outcome`. No event, status or error carries
content.

* Every start that reached an adapter has exactly one `outcome`: success,
  partial (with what is missing), failure, cancelled or deadline exceeded.
* Failures stay visible: `FallbackUsed` names the class, and the worker's
  own `Failed` and `Stopped` events are published as before.
* `redact_providers` replaces adapter ids in route events, status, returned
  policies and refusals by `adapter-<index>`. The other phases' events
  (`speech started`, results' provenance) and `capability_descriptors()`
  still name adapters.
* `route_status` keeps the last 32 decisions of a session (a documented
  constant) and counts what it drops. A session's routing state ends with
  the session.

## Reused, not duplicated

| Need | Mechanism |
|---|---|
| Scheduling | `admit_worker_start()` and the per-domain limits (Phase 7) |
| Supervision | the workers' stall and load timeouts, abandonment |
| Stale results | worker generations |
| Request deadline, retry | `TranslationBudget` (Phase 6) |
| Capabilities | the adapters' own capability structs, read by pure functions |

## Alternatives

* *A router task of its own*: a second scheduler and a race with
  cancellation. The core task already orders both.
* *Circuits per session*: every session would have to meet the same broken
  provider again.
* *Ordering by load or latency*: not deterministic, and without approved
  quality and latency criteria (U-3) not justified.
* *Library defaults for circuits and retries*: invented thresholds.
* *Failing a whole translation start on a broken chain member, as before*:
  a fallback would then make the start less reliable than having none.

## Consequences

* The host must supply all numbers. Until it does, a policy only selects
  and explains.
* A chain loads all its models up front, as before Phase 12.
* Audio that arrives between a recognizer's failure and its replacement is
  not recognized.
* Withdrawn consent or a stricter policy affects new decisions. A running
  remote worker continues, as before (owner decision, see the phase
  report).
* A quality floor (U-3) and a cost ceiling (U-4, A-6) are not
  representable; adding them is additive.
