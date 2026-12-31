# Phase 14 report: Public API, gateway and SDK

* **Status:** implemented and verified for the approved scope. **Not
  certified.** Acceptance is the owner's decision, and the Phase 15 audit
  re-examines this phase.
* **Basis:**
  * the plan, `PHASES_10_15_PLAN.md` (§4, CE-P14-R001..R010; decisions
    D-09, D-10, D-11, D-16, D-17, D-18; owner items A-5, A-6, A-7);
  * the decision record, ADR-0040;
  * the code and tests listed below.
* **Base:** `main` at `038f75d` (the Phases 1–10 connection merged into the
  Phase 13 line).
* **Dependencies:** no new external crates.
  * The new workspace crate `ce-api` depends on `ce-core`,
    `communication-engine`, `serde`, `serde_json`, `tokio` (sync, time) and
    `uuid` (v4), all already in the workspace; its dev-dependencies are
    `ce-testkit` and `tokio`.
  * The bridge gained the `ce-api` path crate. The TypeScript client has no
    dependency.
  * No cryptographic library, model, dataset, provider or native library
    was added.

## 1. What was built

* **`ce-api` (Rust):**
  * `contract`: v1 frames, the nineteen-operation catalog with effect,
    idempotency class, scope and revision, request bodies, token rules;
  * `error`: the error envelope (thirteen categories, stable codes,
    retryable, details), engine-error mapping, parse messages that echo
    nothing;
  * `auth`: projects, scopes, principals (local and credential), the
    credential store (create with scope subset, list without secrets,
    rotate, revoke, expire) behind the `SecretDigest` and `SecretSource`
    seams; no implementation ships (A-5);
  * `stream`: per-stream buffers with gap-free cursors, credit, bounded
    capacity with `skipped` ranges, duplicate-event suppression, gaps on
    engine lag, terminal `end`, resume and privacy redaction;
  * `metering`: the usage ledger with dedupe keys and reconciliation,
    quota configuration and enforcement (no values ship, A-6), the audit
    log;
  * `gateway`: `Gateway` (connect, handle, drain, ingest, pump, adopt,
    shutdown, host key provisioning) with the session index, the
    idempotency store and the request pipeline (size, JSON, version,
    frame, op, deadline, principal, project, scope, idempotency, quota,
    execute, record).
* **Bridge:** `/api/v1` on the existing port (other `/api/…` paths 404),
  the origin allowlist on both, the local principal for loopback
  connections, the engine-event pump into the gateway, Engine Lab
  recognitions adopted into project `local` read-only (D-18), and the
  example `scripted_bridge` (the real bridge with the scripted recognizer,
  for testing without the speech model).
* **TypeScript client (`src/sdk/`):** `CeApiClient` with typed errors,
  request matching, automatic idempotency keys for keyed writes, no
  automatic retries, client timeouts that say the request may have
  completed, and `CeStream` with cursor, duplicate drop, credit and resume
  (D-10).
* **Engine Lab:** the **Phase 14 · Public API & SDK** panel: a second
  connection through the SDK that shows the catalog, health, the project's
  sessions, a live stream of any of them (including the Lab's own
  recognition), keyed create with replay, usage, reconciliation and recent
  requests.

## 2. Requirements

| ID | Status | Evidence |
|---|---|---|
| CE-P14-R001 catalog, envelope, compatibility | implemented | `contract.rs` and `error.rs` unit tests; `the_contract_is_versioned_and_strict` (unsupported version with the supported list, unknown op and field, bad id, zero deadline, oversized frame, nothing echoed); compatibility and deprecation rules in ADR-0040; the deprecation window is D-17 (owner) |
| CE-P14-R002 validation, limits, deadlines, idempotency | implemented | `keyed_writes_replay_and_never_run_twice` (replay, key reused, key required, not supported, invalid key, invalid mode); `the_same_key_at_the_same_time_creates_one_session` (concurrent same-key creates: one session, the other `idempotency.in_progress`); `GatewayConfig::validate`; list limits in `health_is_project_safe_and_host_sessions_are_read_only` |
| CE-P14-R003 project boundary | implemented | `other_projects_resources_do_not_exist` (a second project's key: `project.forbidden` for `local`, and `local`'s session, stream and credential answer exactly like ids that never existed); `the_local_principal_needs_a_trusted_transport_and_a_project` |
| CE-P14-R004 credential lifecycle | implemented behind seams; no digest ships (A-5) | `keys_are_scoped_shown_once_rotated_revoked_and_expire` (scope subset, escalation refused, identical failures for wrong keys, rotation and revocation cut the connection on its next request, expiry by the clock, no secret in list or audit); `without_a_digest_keys_are_unavailable_and_local_still_works`. The digest in tests is a labelled test-only byte reversal |
| CE-P14-R005 streams | implemented | `streams_are_ordered_credited_resumable_and_end_once` (credit, redaction, resume on a new connection, `cursor_ahead`, `not_attached`, terminal end on session close, nothing after end); `full_buffers_skip_gaps_are_reported_and_cancel_is_terminal` (skipped range, gap, cancel, `content:read`, revoked keys get nothing, shutdown); `the_pump_feeds_streams_and_ends_them_when_the_engine_stops`; bridge test with a real Lab recognition (gap-free sequence, final transcript) |
| CE-P14-R006 usage and reconciliation | implemented | `metering.rs` unit tests (duplicate dedupe keys refused, zero refused); `usage.reconcile` matches in the gateway tests and the bridge test; replays and refusals are not usage |
| CE-P14-R007 quotas from configuration | implemented; no values ship (A-6) | `configured_quotas_refuse_and_replays_are_free` (test values: rate window with `retry_after_ms`, total quota, replays free, window reset by the clock); the bridge sets none |
| CE-P14-R008 gateway on the bridge | implemented | bridge `tests/api.rs`: `the_api_runs_a_session_and_follows_a_lab_recognition`, `other_api_paths_and_foreign_origins_are_refused` (404 for other `/api` paths, 403 for foreign origins, a local tool without an origin is local, binary frames refused, keys unavailable) |
| CE-P14-R009 TypeScript SDK | implemented (D-10 proposed) | `src/sdk/ceApi.test.ts`: replay of the recorded bridge exchange, typed errors, keys, timeouts, dropped connections, credit, duplicates, resume; `src/engineLab/phase14.test.tsx`: the Lab panel through the SDK |
| CE-P14-R010 health, readiness, audit, telemetry | implemented | `health_is_project_safe_and_host_sessions_are_read_only` (ready, no engine-wide counts, project counts, audit records with principal and outcome); audit holds no bodies or secrets (credential test) |

## 3. Measurements

None. Phase 14 adds no performance claim; request and stream overhead are
for the Phase 15 performance method (CE-P15-R004).

## 4. Verification

| Check | Result |
|---|---|
| `scripts/verify.sh` (full gate) | exit 0, "all gates passed": 2 195 passed / 0 failed / 14 ignored across 259 result lines (corrected in Phase 15 from a miscounted 253) (Phase 13: 2 090; the difference is the 35 `ce-api` tests, which run in three gates); fmt, clippy `-D warnings`, docs, every per-phase release gate including the new Phase 14 gate, the cross-target compile checks (`ce-api` on iOS, Android, Windows and macOS targets) and `cargo deny` all passed. The first run stopped when the disk filled up (a linker bus error, not a code failure); the build cache was cleared and the run repeated from the start |
| MSRV `cargo +1.85.0 check --workspace --all-targets --all-features` | exit 0 |
| `cargo deny check` (workspace) | part of `verify.sh` |
| `ce-api` alone | 23 unit + 12 integration tests; three repeat runs of the integration tests, all passed |
| Bridge: `fmt`, `clippy -D warnings`, `cargo test` | clean; 32 passed / 0 failed / 2 ignored (the real-model tests), including the 2 new API tests |
| Frontend: `npm run lint`, `npx vitest run`, `npm run build` | clean; 35 files, 597 tests passed (before: 588); build ok (the existing chunk-size warning) |
| Browser end to end, `node e2e/ce-api.mjs` (Chromium 158, fake microphone, production build, real bridge and engine with the **scripted** recognizer) | 4/4 passed: the Lab connects and recognizes; the API panel connects as the local principal (19 operations, keys unavailable, no quotas); the Lab's recognition appears as a read-only session whose stream carries the final transcript, has a gap-free sequence and ends "session closed"; keyed create replays without running twice; usage reconciles with one metered session; no sideways overflow at 390 px; no page errors |

**Found and fixed during the work.**
* The SDK registered a stream only after its open call resolved, so items
  that followed the open response in the same burst of frames were
  dropped. The recorded-exchange replay caught it. Streams are now
  registered as the response is read, and the Lab panel tracks its stream
  with a token for the same reason.
* The Lab panel read the version revision from a field that does not
  exist (`api_revision`); `system.info` names it `revision`. Fixed and
  covered by the panel test.
* Two statements in the first draft of ADR-0040 did not match the code
  (`streams.credit` is in the unsafe class, not keyed; personal-class data
  is gated like content). The ADR was corrected to match the code.

## 5. Changes outside the engine crates

* **Workspace:** `ce-api` in `members` and `[workspace.dependencies]`;
  `scripts/verify.sh` gained the Phase 14 gate and checks `ce-api` on the
  cross targets (not wasm32: it depends on the engine, which is not
  checked there).
* **Bridge:** the gateway and `/api/v1`; `tests/api.rs` (with
  `BRIDGE_API_SAMPLE_OUT` set, it writes the SDK fixture); the
  `scripted_bridge` example (`--listen`, `--allow-origin`); README sections; `Cargo.lock` gained the
  `ce-api` path crate only.
* **Frontend:** `src/sdk/` (client, index, README, tests, recorded
  fixture), `src/engineLab/useCeApi.ts`,
  `src/pages/engineLab/Phase14Api.tsx` and its test; the Engine Lab page
  mounts the panel; `e2e/ce-api.mjs` (the browser test above; its
  screenshots go to the ignored `e2e/.ce-api/`). Talktual's consumer pages are unchanged.

## 6. Limitations and open items

* **No API keys on the bridge.** Without an approved hashing library and
  secret source (A-5) only the local principal on loopback can use the
  API. The credential lifecycle is tested with a test-only digest.
* **No quotas, rates, prices or SLAs** (A-6). Enforcement is tested with
  test values only.
* **In memory only.** Stream buffers, idempotency results, usage and audit
  are bounded and lost on restart (no persistence, A-2).
* **Engine lag** cannot be attributed to a session: every open stream
  receives the gap item.
* **One SDK language** (TypeScript, D-10 proposed). No other language was
  started.
* **Not deployed or exposed beyond loopback** (A-7). The bridge's gateway
  settings are local-development values.
* **The real-model end-to-end path (sherpa) was not exercised here.** The
  model is not on this machine, and downloading it needs approval.
* **Owner decisions:** D-10, D-17, A-5, A-6, A-7.

## 7. Handoff

* **Phase 15 (evidence):**
  * every operation, error code and limit is in `system.info` and the
    catalog, for the compatibility matrix;
  * the fault cases already covered (timeout, cancel, saturation via
    capacity, disconnect and resume, malformed frames, revocation,
    shutdown) are listed in §2 for the fault matrix;
  * the security review should cover the local-principal rule (D-18) and
    the redaction table in ADR-0040.
