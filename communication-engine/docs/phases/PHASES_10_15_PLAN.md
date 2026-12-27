# Phases 10–15 — baseline, plan, requirements and ledgers

Source: *Communication Engine — Phases 10–15 Detailed Engineering
Specification* (owner-supplied PDF, 12 pages, read in full on 2026-12-26).
The spec's authority note applies: repository ADRs and accepted Phase 1–9
artifacts take precedence over it, and unknowns are listed for the owner,
not guessed. This document is the G0 (baseline and recon) and G1 (plan,
contracts, risks, test plan) record for all six phases. It is updated as
each phase closes.

## 1. G0 — baseline

| Item | Value |
|---|---|
| Repository | `thedeepakreddy/Talktual`, CE workspace in `communication-engine/` |
| Baseline commit | `3a2637a` (Phase 9 audit), fast-forwarded to `main` on 2026-12-26 after CI run 51982613116 passed both jobs (gates, msrv) |
| Toolchain | Rust 1.97.0 pinned; MSRV 1.85 checked in CI |
| Baseline gates | `scripts/verify.sh` exit 0: 1531 passed / 0 failed / 14 ignored (Phase 9 audit, `PHASE9_AUDIT.md` §5) |
| Crates | ce-core, ce-audio, ce-audio-intel, ce-speech, ce-semantic, ce-translate, ce-orchestrate, ce-voice, ce-delivery, communication-engine, ce-testkit; adapters (outside the workspace) ce-asr-sherpa, talktual-bridge |
| Frontend | Talktual (React 19, Vite 6, TypeScript). Engine Lab at `#/engine` talks to the bridge (`ws://127.0.0.1:8091`). `#/rewind` and `#/lens` are honest "not available" pages |

### 1.1 Phase 1–9 capability inventory and reuse map

No phase below duplicates a runtime, scheduler, event bus, ASR, VAD,
orchestrator, privacy gate or store. Each extends one of these seams:

| Existing capability (phase) | Where | Reused by |
|---|---|---|
| Runtime actor, commands, events with total order, sessions, correlation/causation (P1) | `communication-engine/src/runtime`, `ce-core::{command,event,session}` | every phase: new work arrives as typed commands and leaves as typed `EventPayload` variants |
| Consent per purpose (`Capture`, `RemoteProcessing`, `Retention`, `VoiceProfile`), `RetentionPolicy`, `DataClass`, redaction (P1) | `ce-core::privacy` | P10 privacy, P11 memory gate (`Retention`), P12 locality (`RemoteProcessing`), P13 permissions |
| Capture authorization gate, device enumeration, stream lifecycle (P2) | `ce-core::audio`, `ce-audio` | P13 device descriptors and permission state |
| Activity, segments, conditions (P3) | `ce-audio-intel` | P10 overlap and turn evidence (activity), unchanged |
| Transcript revisions: utterance ids, gap-free revision numbers, stale/duplicate rule, word timings, frame and monotonic ranges (P4, ADR-0021) | `ce-core::speech` | P10 segments, turns; P11 transcript revision store |
| Semantic context (P5), translation (P6) | `ce-semantic`, `ce-translate` | P11 derived items (provenance links), P12 descriptors |
| Pipeline graph, epochs, stale rejection, timeline/latency, scheduling fairness (P7, ADR-0030..0033) | `ce-orchestrate`, `runtime/core/pipeline.rs` | P10 idempotent reconciliation, P12 execution supervision (no second scheduler) |
| Bounded in-memory reference stores behind narrow traits; non-cryptographic `fnv1a64` fingerprints labelled as such (P8.4) | `ce-voice::lifecycle::store`, `ce-core::voice::common::fingerprint` | P11 storage seam and integrity records, P14 credential/usage stores |
| Delivery, pacing, revocation (P9) | `ce-delivery` | P13 accessibility output, unchanged |
| Bridge WebSocket protocol v1, origin allowlist, loopback bind, diagnostics (`ce-event`, `status`) (P4 ADR-0024, P5) | `adapters/talktual-bridge` | the frontend connection for P10–P14; P14 gateway |

### 1.2 Discrepancies between the spec and the repository

| # | Spec assumes | Repository has | Consequence |
|---|---|---|---|
| X-1 | "Normalize existing provider/native diarization events" (P10) | No diarization adapter. Phase 8 voice comparison is biometric and restricted (ADR-0007, privacy.md) | P10 takes speaker evidence from non-biometric sources only (D-01). A provider seam is defined and tested with a scripted adapter; no real diarizer |
| X-2 | "Reuse approved storage/index adapters" (P11) | None. Only P8.4 bounded in-memory reference stores | P11 follows the P8.4 precedent: narrow store traits plus a bounded in-memory reference store. No disk persistence (D-03) |
| X-3 | "Wrap existing approved image/frame/OCR capability" (P13) | None. Lens page states that camera reading is not available | OCR adapter seam and contracts only; real OCR blocked (D-08) |
| X-4 | Hashed credential representation (P14) | No cryptographic hash in the dependency set; adding one needs approval | Credential lifecycle behind a digest seam; the shipped gateway is local-only (loopback and origin allowlist) without API keys until approved (D-09) |
| X-5 | Capability registry (P12) | Per-domain registries (recognizers, semantic adapters, translation adapters, synthesizers) | P12 adapts them into one descriptor view; no new registry |
| X-6 | SDK language "from repository/owner approval" (P14) | TypeScript frontend; no SDK | TypeScript client proposed (D-10) |
| X-7 | Quotas and rate limits "from owner-approved sources" | None defined | Enforcement exists but has no values; nothing is limited until the owner configures it (D-11) |
| X-8 | Independent reviewer and owner go/no-go (P15) | Executor is the implementing agent | P15 produces the evidence package and a recommendation only (D-12) |

## 2. Approval gates (stop-and-ask items)

None of these is crossed by this work. Each is listed with the scope that
remains blocked until the owner approves it.

| Gate | What is blocked | Owner action |
|---|---|---|
| A-1 Biometric diarization | Speaker hypotheses from voice embeddings or voice similarity | Approve a purpose, consent flow, retention and provider (and an ADR amendment to the voice governance rules) |
| A-2 Disk persistence | Memory surviving process restart | Approve a persistence policy (location, encryption at rest, retention, erasure guarantees) and a storage dependency if any |
| A-3 Audio retention | REWIND audio replay | Approve retaining audio segments (purpose, retention bound, consent wording) |
| A-4 OCR / vision | Real LENS text reading | Approve a model or provider (licence, size, on-device vs remote) |
| A-5 Cryptographic library | Hashed API keys, signed usage records, cryptographic integrity | Approve a crate (for example a SHA-2 implementation) |
| A-6 Quotas, pricing, SLAs | Any limit value | Supply approved values |
| A-7 Release | Deploy, publish, external certification | Explicit approval; P15 ends at a recommendation |

## 3. Decision ledger

Status values: **applied** (a conservative default this work uses, safe to
change), **blocked** (needs an approval gate), **owner** (open question).

| ID | Decision | Status | Rationale |
|---|---|---|---|
| D-01 | Speaker evidence comes from (a) stream attribution declared by the host (one participant per input stream), (b) explicit assertions from the host or user, (c) normalized labels from a provider seam. No acoustic speaker modelling | applied; biometric sources blocked (A-1) | Non-biometric, session-local, auditable; satisfies "label is not identity" |
| D-02 | Conversation assembly runs inline in the runtime core (deterministic, O(1) per revision, no adapter calls), not on a worker thread | applied | No blocking work; avoids a new supervisor |
| D-03 | Memory uses a bounded in-memory reference store behind a store trait; nothing written to disk | applied; disk blocked (A-2) | P8.4 precedent |
| D-04 | No audio is retained. REWIND replays the timeline and transcript; media references report `unavailable` with a reason | applied; audio blocked (A-3) | Talktual privacy promise: "no audio is ever recorded" |
| D-05 | Memory requires `Retention` consent granted **and** an explicit `MemoryPolicy` from the host; missing or ambiguous means nothing is journaled | applied | Spec P11 invariant; fail closed |
| D-06 | Record integrity uses the existing non-cryptographic `fnv1a64` fingerprint, labelled `cryptographic: false` | applied; cryptographic integrity blocked (A-5) | Detects accidental corruption, not tampering |
| D-07 | Routing ties break by explicit preference order, then registration order. Circuit, retry and backoff parameters have no library defaults: the host supplies them. The bridge's values are labelled local-development values | applied | "No invented thresholds" |
| D-08 | No OCR implementation | blocked (A-4) | X-3 |
| D-09 | Credential lifecycle is implemented behind a `SecretDigest` seam; the gateway runs local-only without API keys | applied; hashing blocked (A-5) | X-4 |
| D-10 | SDK language: TypeScript, in the repository | owner (proposed) | The repository's client language |
| D-11 | Quota and rate-limit enforcement exists; no values are configured | applied; values blocked (A-6) | X-7 |
| D-12 | Phase 15 ends with an evidence package and a go/no-go recommendation; certification needs an independent reviewer and the owner | applied | Spec P15; no self-certification |
| D-13 | Each phase is pushed to `main` by fast-forward only after `scripts/verify.sh` passes; no force-push | applied | Owner instruction of 2026-12-26 ("push to main") |
| D-14 | The consumer Rewind page keeps its "Nothing is kept" promise: Talktual's own AIR and call conversations do not use engine memory. Engine memory is reachable only in the Engine Lab, after the user opts in for that test | owner (open question) | Saving consumer conversations changes a published privacy promise; the spec does not decide it |
| D-15 | With memory on, the bridge keeps the session open after a graceful `end` (recording stopped) so it can be rewound; the next `start`, `abort` or socket close erases it | applied | Rewinding needs the session after Stop; erasure stays tied to the session (ADR-0037 §Talktual bridge) |
| D-16 | The v1 catalog is nineteen operations over sessions, streams, usage, quota status, audit and credentials; recognition audio is not an API operation (it stays on the Engine Lab protocol) | applied | Smallest catalog covering CE-P14-R001..R010; adding operations is compatible within v1 (ADR-0040) |
| D-17 | How long a deprecated v1 operation stays served before a v2 may remove it | owner (open question) | The spec asks for deprecation rules but gives no window; the catalog can mark `deprecated` with `since` and `replacement` |
| D-18 | The bridge serves the API at `/api/v1` on its existing port. A loopback connection that passed the origin check is the local principal of project `local` with every scope; Engine Lab recognitions are adopted into `local` read-only (`origin: host`, not closable through the API) | applied | CE-P14-R008 ("the bridge's `api` channel; loopback and origin allowlist"); a separate path keeps the Lab protocol unchanged; keys stay off (A-5) |

## 4. Requirements (traceability IDs)

Status per requirement is tracked in each phase's report and closed in the
Phase 15 traceability matrix.

### Phase 10 — Multi-speaker and advanced conversation (ADR-0036)

| ID | Requirement |
|---|---|
| CE-P10-R001 | Opaque session-scoped `SpeakerRef` with generation, revision, confidence, status and provenance |
| CE-P10-R002 | `SpeakerSegment` attributes an utterance interval (stream, utterance, frame and monotonic range, clock domain, uncertainty, revision) to a speaker hypothesis or to *unknown* |
| CE-P10-R003 | `TurnEvent` lifecycle: started, updated, ended, with nullable speaker, boundary confidence and status, interruption and backchannel classification, revision |
| CE-P10-R004 | `OverlapInterval`: multiple concurrent intervals and participants, confidence, source, revision; never forced into one speaker order |
| CE-P10-R005 | Corrections (reassign, merge, split, retire) reference the superseded revision; history is never rewritten silently |
| CE-P10-R006 | Unknown attribution stays unknown; no dominant-speaker guess |
| CE-P10-R007 | Duplicate, late and out-of-order inputs reconcile idempotently (Phase 4 revision rule, Phase 7 stale rejection) |
| CE-P10-R008 | All state bounded (speakers, open segments, retained turns and overlaps); overflow reported, never silent |
| CE-P10-R009 | Reset and teardown clear ephemeral state; nothing is emitted after stop or session close |
| CE-P10-R010 | Integration only through existing commands, events, sessions and correlation; no new ASR, VAD or orchestrator |
| CE-P10-R011 | Privacy: no acoustic features, no persistence, no cross-session linking; labels never presented as identity; data classes declared |
| CE-P10-R012 | Fixtures labelled synthetic or scripted; metrics reported with their provenance |
| CE-P10-R013 | Frontend: conversation panel in the Engine Lab; user assertion of the active speaker |

### Phase 11 — Communication memory, REWIND and synchronization (ADR-0037)

| ID | Requirement |
|---|---|
| CE-P11-R001 | No journaling without `Retention` consent and an explicit `MemoryPolicy`; ambiguity fails closed |
| CE-P11-R002 | Append-only journal records: session, sequence, event and ingest time, source, clock domain, payload class, policy reference, schema version; bounded with explicit exhaustion |
| CE-P11-R003 | Timeline index: retrieval by time and type, deterministic order and tie-break, rebuild equals incremental, cursors |
| CE-P11-R004 | Transcript revision store links spans to utterance, speaker, source event and revision chain |
| CE-P11-R005 | Media references are opaque, access-controlled and carry integrity metadata; payloads never reach logs; no audio retained (D-04) |
| CE-P11-R006 | `SyncMap`: clock transform, offset and drift, calibration interval, discontinuities, uncertainty |
| CE-P11-R007 | REWIND cursor: open, seek, step, replay with explicit gaps, drift, coverage and uncertainty; cancel; never fabricates content |
| CE-P11-R008 | Authorization at retrieval and export; revocation invalidates access and caches |
| CE-P11-R009 | Retention expiry and erasure across journal, indexes, caches and derivatives; erasure reports are honest (complete or partial) |
| CE-P11-R010 | Integrity failures are visible; affected records are quarantined and denied |
| CE-P11-R011 | `MemoryItem` distinguishes captured from derived and keeps provenance links |
| CE-P11-R012 | Rebuild from journal and interrupted-write behaviour defined and tested |
| CE-P11-R013 | Frontend: Rewind page and Engine Lab show the retained session timeline only after the user opts in; erase and replay |

### Phase 12 — Adaptive execution, routing and resilience (ADR-0038)

| ID | Requirement |
|---|---|
| CE-P12-R001 | `CapabilityDescriptor`s built from the existing per-domain registries |
| CE-P12-R002 | Policy resolution: permitted implementations, locality, data sensitivity, `RemoteProcessing` consent, quality floor; privacy outranks convenience |
| CE-P12-R003 | Deterministic router: constraint filter, ordered selection, `RouteDecision` with reason codes, fallback chain, snapshot age and timestamp |
| CE-P12-R004 | `Budget`: deadline, retries, concurrency, queue caps; unset values are not applied and not guessed |
| CE-P12-R005 | Resource governor: snapshots from existing metrics with sample time and freshness; stale or missing data has deterministic conservative behaviour |
| CE-P12-R006 | Circuit breaker: closed, open, half-open; failure class, cooldown, probe policy, recorded transitions |
| CE-P12-R007 | Retries bounded by count and time; only idempotent operations retried; backoff policy explicit |
| CE-P12-R008 | Cancellation and deadlines are terminal; no fallback resurrects cancelled work |
| CE-P12-R009 | Integrated into adapter selection at recognition and translation start; no new scheduler or supervisor |
| CE-P12-R010 | Operational route, fallback and circuit events without content; provider identifiers redacted when policy requires |
| CE-P12-R011 | Frontend: routing panel in the Engine Lab |

### Phase 13 — Multimodal communication and devices (ADR-0039)

| ID | Requirement |
|---|---|
| CE-P13-R001 | Canonical `ModalityEvent` envelope; only enabled, approved modalities accepted, others rejected with a typed error |
| CE-P13-R002 | `VisualFrameRef` and `OcrResult` contracts; OCR output is a hypothesis with confidence and source frame; adapter seam only (D-08) |
| CE-P13-R003 | `DeviceDescriptor`s from the existing audio device enumeration; scoped ids; capability and format negotiation; connect and disconnect lifecycle |
| CE-P13-R004 | `PermissionState` lifecycle (granted, denied, revoked, unknown) with source, time and scope; revocation stops capture immediately through the existing gate |
| CE-P13-R005 | Modality events aligned through the P11 `SyncMap`; gaps never synthesized |
| CE-P13-R006 | Accessibility output (captions) from conversation and transcript events; user preferences; no bypass of consent |
| CE-P13-R007 | A failed modality degrades alone; audio and text continue; degraded state explicit |
| CE-P13-R008 | Frontend: captions, device and permission state in the Engine Lab; Lens stays honest |

### Phase 14 — SDK, API and external service platform (ADR-0040)

| ID | Requirement |
|---|---|
| CE-P14-R001 | Versioned public contract catalog (v1), stable error envelope, compatibility and deprecation rules |
| CE-P14-R002 | DTO validation, request limits, deadlines; idempotency keys only on safe operations |
| CE-P14-R003 | Project boundary on every request and resource; cross-project access denied without revealing existence |
| CE-P14-R004 | Credential lifecycle (create, scope, rotate, revoke, expire); secret returned once; stored only as a digest (seam, D-09) |
| CE-P14-R005 | Streaming: stream id, cursor, ordering, resume, duplicate suppression, backpressure, terminal and cancel |
| CE-P14-R006 | Server-authoritative usage events with dedupe keys and reconciliation |
| CE-P14-R007 | Quota and rate enforcement from configuration only (D-11) |
| CE-P14-R008 | Gateway: the bridge's `api` channel; loopback and origin allowlist |
| CE-P14-R009 | TypeScript SDK with typed errors and no hidden retries of unsafe calls |
| CE-P14-R010 | Health, readiness, audit and privacy-safe telemetry |

### Phase 15 — Evaluation, hardening and certification evidence (ADR-0041)

| ID | Requirement |
|---|---|
| CE-P15-R001 | Candidate identity: commit, toolchain, lockfile digest, build flags, configuration fingerprint |
| CE-P15-R002 | Traceability matrix closing every P10–P14 requirement with status and evidence |
| CE-P15-R003 | Full regression and cross-phase end-to-end flows |
| CE-P15-R004 | Performance measured with a reproducible method; no invented targets |
| CE-P15-R005 | Fault matrix: timeout, cancel, saturation, disconnect, malformed data, permission revoke, storage failure, restart |
| CE-P15-R006 | Security and privacy review; dependency audit (`cargo deny`) |
| CE-P15-R007 | Compatibility matrix separating compile-only from runtime evidence |
| CE-P15-R008 | Operational docs: configuration, health, runbooks, rollback, release notes |
| CE-P15-R009 | Certification decision record left for the independent reviewer and owner |

## 5. Phase ledger

| Phase | Status | Evidence |
|---|---|---|
| 9 | verified, closure proposed (owner acceptance pending) | `PHASE9_AUDIT.md`, `PHASE9_CLOSURE.md` |
| 10 | implemented, verified (not certified; owner acceptance pending) | `phase-10-report.md`, ADR-0036; `verify.sh` exit 0 (1 623 / 0 / 14), MSRV 1.85 ok |
| 11 | implemented, verified (not certified; owner acceptance pending) | `phase-11-report.md`, ADR-0037; `verify.sh` exit 0 (1 730 / 0 / 14), MSRV 1.85 ok; the Rewind page part of R013 is deferred to D-14 |
| 12 | implemented by the parallel session from `PHASE12_HANDOFF.md`, integrated and re-verified on the merged tree (not certified; owner acceptance pending; owner unknowns U-1..U-10) | `phase-12-report.md`, ADR-0038; merged-tree `verify.sh` exit 0 (1 972 / 0 / 14), cross-target checks run, MSRV 1.85 ok |
| 13 | implemented, verified (not certified; owner acceptance pending) | `phase-13-report.md`, ADR-0039; `verify.sh` exit 0 (2 090 / 0 / 14), cross-target checks run, MSRV 1.85 ok; OCR stays a seam (D-08, A-4); device evidence is the fake and push backends only |
| 14 | implemented, verified (not certified; owner acceptance pending) | `phase-14-report.md`, ADR-0040; `verify.sh` exit 0 (2 195 / 0 / 14), cross-target checks run, MSRV 1.85 ok; browser test `e2e/ce-api.mjs` 4/4 on the scripted recognizer; API keys wait for A-5, quotas for A-6 |
| 15 | evidence assembled for candidate C1 `5261ffb`, recommendation recorded (not certified; independent review and owner decision pending) | `phase-15-report.md`, ADR-0041, `docs/release/`; `verify.sh` exit 0 (2 195 / 0 / 14), MSRV 1.85 ok, bridge 33 / 0 / 2 and `cargo deny` ok; browser tests `e2e/ce-lab.mjs` 11/11 and `e2e/ce-api.mjs` 4/4 on the scripted recognizer; the real model not exercised at the candidate (R-1) |

## 6. Risk register

| ID | Risk | Severity | Mitigation | Owner |
|---|---|---|---|---|
| K-1 | Scope of six phases encourages shortcuts or overclaiming | high | Requirement IDs, per-phase verify, reports that list limitations; blocked items stay blocked | executor |
| K-2 | Core integration regresses Phases 1–9 | high | Full `verify.sh` per phase; new work behind new commands; no change to existing event shapes | executor |
| K-3 | Transcript retention (P11) leaks private text | high | Consent plus policy gate, in-memory only, TTL, erasure, redacted logs, privacy tests | executor |
| K-4 | Speaker labels read as identity | medium | Opaque ids, labels documented as session-local hypotheses, no acoustic features | executor |
| K-5 | Timing-sensitive tests flake under load (Phase 7 O-7 precedent) | medium | Barriers and channels, no sleeps for ordering; repeat runs recorded | executor |
| K-6 | The bridge cannot be built without the approved sherpa model and native libraries | medium | Bridge tests use the scripted recognizer; the real model path stays documented | executor |
| K-7 | Unapproved values (quotas, thresholds) creep in as defaults | medium | No library defaults for policy values; review step per phase | executor |

## 7. Test plan (shared)

Per spec "Shared verification strategy": unit tests for state machines and
invariants; property-style boundary tests (malformed, extreme, overflow,
clock edges) with deterministic generators (no new dependency); concurrency
tests with channels and barriers, never sleeps for ordering; integration
tests through `Engine` with scripted adapters, labelled scripted; fault
injection (timeout, cancel, saturation, malformed input, revocation, store
failure); cross-phase regression through the existing gates. Each phase adds
a release-mode gate to `scripts/verify.sh`.

## 8. Frontend connection plan

The bridge already forwards every CE event of a session to the Engine Lab
as `ce-event` messages, so new typed events reach the browser without new
transport. Per phase:

* P10: `start` gains `conversation`; a `speaker` message asserts who is
  talking; the Lab shows speakers, segments, turns and overlaps.
* P11: `start` gains `memory` (sent only after the user ticks the retention
  choice, which records `Retention` consent); `memory-status`,
  `memory-stop`, `timeline`, `rewind-open/step/seek/close`, `memory-erase`
  and `memory-revoke` messages; the Engine Lab shows the retained session.
  The consumer Rewind page is unchanged (D-14).
* P12: `routes` message; routing panel.
* P13: `modalities` message; captions, devices and permissions.
* P14: the API at `/api/v1` on the bridge's port (D-18), carrying versioned
  requests and resumable session streams; the TypeScript SDK in `src/sdk/`
  uses it, and the Engine Lab's Phase 14 panel uses the SDK.
