# ADR-0040 — Public API, gateway and SDK

Status: Accepted (Phase 14) · Date: 2026-12-27

## Context

Up to Phase 13 the engine was reachable only in-process (the Rust
`Engine`) and, for the Talktual web app, through the bridge's Engine Lab
protocol: a development protocol shaped around one recognition test. The
specification (CE-P14-R001..R010) asks for an external surface that another
application can build on:

* a versioned contract catalog with a stable error envelope and rules for
  compatibility and deprecation;
* request validation, limits and deadlines, with idempotency keys only on
  operations where replay is safe;
* a project boundary on every request and resource, where another project's
  resource looks exactly like one that does not exist;
* a credential lifecycle (create, scope, rotate, revoke, expire) where the
  secret is shown once and stored only as a digest;
* streams with ids, cursors, ordering, resume, duplicate suppression,
  backpressure, a terminal item and cancel;
* server-authoritative usage events with dedupe keys and reconciliation;
* quota and rate enforcement from configuration only;
* a gateway on the bridge, an SDK in the repository's client language, and
  health, readiness and audit without leaking private data.

Constraints: no new external dependency (the crate uses serde, serde_json,
tokio and uuid, all already in the workspace), no cryptographic library
(owner item A-5), no quota, price or SLA value (A-6), no deployment (A-7),
and no way round consent or the privacy class of an event.

## Decision

A new crate, `ce-api`, holds the contract and the gateway. It depends on
`ce-core` and `communication-engine` and is transport-neutral: a host (the
bridge) feeds it text frames and engine events and sends back what it
returns.

### Contract (v1)

* **Frames.** A request is `{v, id, op, project?, idempotency_key?,
  deadline_ms?, body}`; unknown fields are refused. A reply is
  `{frame: "response", v, id, ok, result | error, correlation_id,
  replayed}`; a stream item is `{frame: "stream", v, stream, seq, item,
  terminal, ...}`. `v` is the major version; `1` is the only one served
  and a request for another gets `unsupported_version` with the supported
  list.
* **Catalog.** Nineteen operations (`system.info`, `system.health`,
  `auth.authenticate`, `sessions.create|get|list|close`,
  `streams.open|resume|credit|cancel`, `usage.summary|reconcile`,
  `quota.status`, `audit.list`, `credentials.create|list|rotate|revoke`),
  each with its effect, idempotency class, scope, whether it is
  project-scoped and the revision it appeared in. `system.info` returns
  the catalog. Only `system.info` and `auth.authenticate` are anonymous
  and unscoped.
* **Compatibility.** Within v1: fields and operations may be added;
  nothing is removed or changes meaning. Clients ignore unknown response
  fields; the server refuses unknown request fields, so a typo never passes
  silently. A deprecated operation is marked in the catalog (`since`,
  `replacement`) for a window the owner sets (D-17) before a v2 removes
  it.
* **Errors.** Thirteen categories (`invalid_request`,
  `unsupported_version`, `unauthenticated`, `forbidden`, `not_found`,
  `conflict`, `rate_limited`, `quota_exceeded`, `deadline_exceeded`,
  `payload_too_large`, `unavailable`, `cancelled`, `internal`), a stable
  dotted `code`, a message, `retryable` and structured `details`. Parse
  errors are re-worded so that no client value is echoed back. Engine
  errors are mapped by category, never passed through verbatim.
* **Idempotency.** Three classes: *natural* (reads, which can be repeated
  freely), *key* (`sessions.create`,
  `sessions.close`, `credentials.revoke`: a key is required and a repeat
  returns the stored result with `replayed: true`), and *unsafe*
  (`auth.authenticate`, `streams.open|resume|credit|cancel`,
  `credentials.create|rotate`: a key is refused, because they change
  delivery or connection state, or return a secret, and must never be
  replayed from a store). Keys are per project and
  operation; the same key with a different body is `conflict
  idempotency.key_reused`; a key whose first request is still running is
  `idempotency.in_progress` (retryable). The store is bounded.
* **Limits.** Frame size, list size, stream capacity, stream and session
  counts, credentials per project, idempotency entries and the usage and
  audit windows are all required configuration (`GatewayConfig` has no
  `Default`, risk K-7); `validate()` refuses zero.
* **Deadlines.** `deadline_ms` bounds engine reads (`system.health`).
  Writes are never abandoned half-way, so a deadline cannot leave a
  session half-created.

### Principals and projects

* A **principal** is a project, a set of scopes and a kind: *local* (the
  host vouches for the transport) or *credential* (a key). Every
  project-scoped request names its project, and it must be the
  principal's (`project.forbidden` otherwise). Resources (sessions,
  streams, credentials, idempotency keys, usage, audit) are indexed by
  project; a lookup outside the caller's project answers exactly as an id
  that never existed (`not_found`, "no such resource in this project").
* **Scopes**: `system:read`, `sessions:read`, `sessions:write`,
  `streams:read`, `content:read`, `usage:read`, `audit:read`,
  `credentials:manage`. A key can only be created with scopes its creator
  holds (`credential.scope_escalation`). Personal- and content-class event
  data needs `content:read` as well as the request to include it.
* **Credentials.** A key is `cek_<id>.<secret>`, shown once by
  `credentials.create` or `credentials.rotate`. The store keeps the
  digest of the secret, never the secret. Hashing and secret generation are
  seams (`SecretDigest`, `SecretSource`); **no implementation ships**,
  because no hashing library is approved (A-5, D-09). Without a backend,
  every key operation answers `unavailable credentials.unavailable` and
  only the local principal exists. Rotation and revocation are checked on
  every request and every stream delivery of a connection that signed in
  with the key, so they take effect at once; expiry uses the gateway's
  clock.
* **Host provisioning.** A project's first key cannot come from the API (a
  principal acts only in its own project); `Gateway::provision_credential`
  lets the host issue one on its own authority. The bridge does not call
  it.

### Streams

A stream follows one session's engine events for one project. Each item
gets a gap-free sequence number (the cursor). The client grants credit;
the gateway buffers up to a configured capacity and, when full, evicts the
oldest items: the next delivered item reports the evicted range as
`skipped`, so nothing is invented and loss is visible. Duplicate engine
events (same event id) are dropped. If the gateway's engine subscription
lags, every open stream receives a `gap` item with the number of lost
engine events. A session that closes or fails, a cancel, or engine
shutdown produce one terminal `end` item; nothing follows it. A stream
survives its connection: `streams.resume` with the last cursor re-attaches
it (on any connection of the same project) and redelivers what is still
buffered; a cursor beyond the stream is refused (`stream.cursor_ahead`).
Event data whose privacy class the caller may not see (biometric, secret
and any class added later, always; personal and content unless the stream
was opened with `include_content`, which needs `content:read`) is replaced
by `redacted: true`; topic, kind, privacy class and time remain.

### Usage, quotas and audit

* **Usage** is recorded by the server, once per unit of work, with a dedupe
  key: requests (`idem:{project}:{op}:{key}` or the correlation id),
  sessions created (`session:{id}`) and stream items delivered
  (`deliver:{stream}:{from}-{to}`). Replays and refusals are not usage.
  `usage.reconcile` compares each ledger total with an independent count
  (successful audit records, the session index, stream delivery counters)
  and reports whether they match. `usage.summary` returns
  `"pricing": null`: nothing is priced.
* **Quotas** are a list of limits `{dimension, project?, window, max}`
  with a fixed window (`rate_limited`, retryable with `retry_after_ms`) or
  a total (`quota_exceeded`). Only requests and sessions created are
  enforceable. **No limit is configured by default** and none ships (A-6,
  D-11).
* **Audit** keeps a bounded window of request records: time, correlation
  and request id, operation, project, principal (`local` or
  `credential:<id>`), outcome code and whether it was a replay. Bodies,
  keys and secrets are never recorded.
* **Health.** `system.health` reports the engine's state, overall status,
  readiness and module states, the caller's project's open-session count
  and the gateway's counters. Engine-wide session counts are not exposed
  to a project.

### Talktual bridge

The bridge serves the API on its existing port at `/api/v1`; other paths
under `/api` are refused with 404 and every other path is the Engine Lab
protocol as before. The origin allowlist applies to both. A connection from
a loopback address that passed the origin check (or sent no origin, like a
local tool) acts as the **local principal** of project `local` with every
scope (D-18); no other connection has a principal until it authenticates,
and keys are unavailable (A-5). Each recognition session the Engine Lab
opens is **adopted** into project `local` with origin `host`: the API can
read and stream it but not close it (`session.not_owned`). The bridge's
gateway settings are labelled local-development values; no quota is set.

### SDK

`src/sdk/` is a TypeScript client (D-10) with no dependency: typed
`CeApiError`s carrying category, code, retryable, details and the
correlation id; request/response matching by id; automatic idempotency
keys for keyed writes, with the key returned so a caller can retry safely;
**no automatic retries**; a client-side timeout that says the request may
still have completed; and streams that keep the cursor, drop duplicates,
grant credit as items are consumed (half the window at a time) and resume
from the cursor on a new connection. Streams are registered as their open
response is read, because their first items can follow in the next frames.

## Consequences

* An external application can create and close sessions, follow events,
  read usage and audit, with the same project, privacy and consent rules
  as the engine. The Engine Lab protocol is unchanged.
* Without A-5 there are no API keys: the API is usable only by the local
  principal on loopback. Turning keys on is a matter of supplying a
  `SecretDigest` and `SecretSource` implementation and passing them in
  `GatewayConfig.credentials`.
* Stream buffers, idempotency results, usage and audit are in memory and
  bounded; a restart forgets them (no persistence, A-2).
* Engine-wide lag cannot be attributed to a session, so every stream gets
  the gap item.

## Not decided here (owner)

* D-10: TypeScript as the SDK language (proposed; other languages not
  started).
* D-17: the deprecation window for v1 operations.
* A-5: a hashing library and secret source for API keys.
* A-6: any quota, rate, price or SLA value.
* A-7: any deployment of the gateway beyond loopback.
