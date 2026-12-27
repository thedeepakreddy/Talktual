# Traceability matrix — Phases 10–15 (CE-P15-R002)

This matrix closes every requirement in `PHASES_10_15_PLAN.md` §4 against
the candidate (see `README.md`). Phases 1–9 have their own closure records
(Phase 8: `phase-8-traceability.md`; Phase 9: `PHASE9_CLOSURE.md`). The
candidate reruns them through the same gates.

**Columns:**

* **Requirement** — the plan's wording, shortened. The source is
  `PHASES_10_15_PLAN.md` §4, derived from the specification's Phase 10–15
  sections.
* **Implementation** — where the code lives.
* **Evidence** — the report row that names the tests (`phase-NN-report.md`
  line), and the gates that ran them at the candidate.
* **Status** — the status at the candidate:
  * `closed` — verified;
  * `closed, limited` — verified within a stated limit;
  * `open (gate)` — blocked by an approval gate in plan §2. Not a defect.
* **Approver** — the independent reviewer fills this in. It is left blank
  here on purpose.

**Gates at the candidate** (results in `../phases/phase-15-report.md` §3):

* **G** — `scripts/verify.sh`: format, clippy, workspace tests with default
  and all features, docs, per-phase release gates, cross-target checks and
  `cargo deny`.
* **M** — MSRV 1.85 check (CI job `msrv`).
* **B** — the bridge `cargo test` (outside the workspace; not in CI).
* **F** — frontend `npm run lint`, `npx vitest run` and `npm run build`.
* **E** — browser tests `e2e/ce-lab.mjs` (all Lab phases together) and
  `e2e/ce-api.mjs`.

## Phase 10 — Multi-speaker and conversation (ADR-0036)

Implementation: `ce-core` conversation contracts; `ce-conversation`
(assembler, floor, evaluation); the runtime core integration; the bridge
`speaker` and `start.conversation` messages; the Lab Phase 10 panel.

| ID | Requirement | Evidence | Status | Approver |
|---|---|---|---|---|
| CE-P10-R001 | Opaque session-scoped `SpeakerRef` | report L34; G, M | closed | |
| CE-P10-R002 | `SpeakerSegment` attribution or *unknown* | L35; G | closed | |
| CE-P10-R003 | `TurnEvent` lifecycle, interruption, backchannel | L36; G | closed | |
| CE-P10-R004 | `OverlapInterval`, never forced into one order | L37; G | closed | |
| CE-P10-R005 | Corrections reference the superseded revision | L38; G | closed | |
| CE-P10-R006 | Unknown stays unknown | L39; G | closed | |
| CE-P10-R007 | Idempotent reconciliation of duplicate, late, out-of-order input | L40; G (property, 40 seeds) | closed | |
| CE-P10-R008 | All state bounded; overflow reported | L41; G | closed | |
| CE-P10-R009 | Reset and teardown; nothing after stop | L42; G | closed | |
| CE-P10-R010 | Integration only through existing seams | L43; G | closed | |
| CE-P10-R011 | Privacy: no acoustic features, no persistence, labels not identity | L44; G | closed, limited: labels are free text, classed `Personal`, never shown as identity | |
| CE-P10-R012 | Labelled fixtures and metrics | L45; G (synthetic evaluation, rerun in `performance.md`) | closed | |
| CE-P10-R013 | Frontend conversation panel; user assertion | L46; B, F, E (`ce-lab` step "Phase 10 conversation") | closed, limited: scripted recognizer only | |

## Phase 11 — Memory, REWIND and sync (ADR-0037)

Implementation: `ce-core` memory contracts; `ce-memory` (gate, journal,
indexes, REWIND, sync map, erasure); the runtime integration; the bridge
memory and REWIND messages; the Lab Phase 11 panel.

| ID | Requirement | Evidence | Status | Approver |
|---|---|---|---|---|
| CE-P11-R001 | No journaling without consent and explicit policy | L34; G | closed | |
| CE-P11-R002 | Append-only, bounded journal records | L35; G | closed | |
| CE-P11-R003 | Timeline index, deterministic order, cursors | L36; G (property) | closed | |
| CE-P11-R004 | Transcript revisions linked to speaker and source | L37; G | closed | |
| CE-P11-R005 | Media references; no audio retained | L38; G, B | closed, limited: no payload to fingerprint (A-3) | |
| CE-P11-R006 | `SyncMap` | L39; G | closed | |
| CE-P11-R007 | REWIND with gaps, drift, coverage; never fabricates | L40; G, B, E (`ce-lab` REWIND replay) | closed | |
| CE-P11-R008 | Authorization at retrieval; revocation invalidates | L41; G, B | closed, limited: no memory export path (the P14 API carries no memory operations) | |
| CE-P11-R009 | Retention expiry and honest erasure | L42; G, E (`ce-lab` "verified empty") | closed | |
| CE-P11-R010 | Integrity failures visible and quarantined | L43; G | closed (checksum not cryptographic, D-06; cryptographic integrity blocked by A-5) | |
| CE-P11-R011 | Captured vs derived with provenance | L44; G | closed | |
| CE-P11-R012 | Rebuild and interrupted write | L45; G | closed | |
| CE-P11-R013 | Frontend opt-in, replay, erase | L46; B, F, E | closed, limited: Engine Lab only; consumer Rewind page unchanged (D-14, owner); scripted recognizer | |

## Phase 12 — Routing and resilience (ADR-0038)

Implementation: `ce-core` routing contracts; `ce-route` (policy, router,
governor, circuit, retry); the runtime adapter selection; the bridge
`routes` message; the Lab Phase 12 panel.

| ID | Requirement | Evidence | Status | Approver |
|---|---|---|---|---|
| CE-P12-R001 | Capability descriptors from registries | L40; G | closed, limited: recognizers declare no locality (U-1) | |
| CE-P12-R002 | Policy resolution; privacy outranks convenience | L41; G | closed, limited: quality floor blocked on approved metrics (U-3) | |
| CE-P12-R003 | Deterministic router with reasons and fallback chain | L42; G (property, 4 000 seeds) | closed | |
| CE-P12-R004 | Budget: unset values are not applied | L43; G | closed | |
| CE-P12-R005 | Resource governor; stale data is conservative | L44; G | closed, limited: no CPU, memory or thermal telemetry | |
| CE-P12-R006 | Circuit breaker | L45; G | closed | |
| CE-P12-R007 | Bounded retries of idempotent work | L46; G | closed | |
| CE-P12-R008 | Cancellation and deadlines terminal | L47; G | closed | |
| CE-P12-R009 | Integrated at recognition and translation start | L48; G | closed | |
| CE-P12-R010 | Route events without content; redaction | L49; G | closed, limited: redaction covers routing events only | |
| CE-P12-R011 | Frontend routing panel | L50; B, F, E (`ce-lab` "Decision … ce.asr.scripted") | closed, limited: one recognizer, so no live fallback is shown | |

## Phase 13 — Modalities, devices, permissions, captions (ADR-0039)

Implementation: `ce-core` modality contracts; `ce-modality`; the runtime
integration; the bridge `modalities` messages; the Lab Phase 13 panel.

| ID | Requirement | Evidence | Status | Approver |
|---|---|---|---|---|
| CE-P13-R001 | Canonical envelope; only approved modalities | L50; G | closed | |
| CE-P13-R002 | `VisualFrameRef`, `OcrResult` contracts; seam only | L51; G, B | open (A-4) for any OCR implementation; contracts closed | |
| CE-P13-R003 | Devices, scoped ids, negotiation, hot-plug | L52; G, B | closed, limited: fake and push backends only; no physical device | |
| CE-P13-R004 | Permission lifecycle; revocation stops capture | L53; G | closed | |
| CE-P13-R005 | Alignment through `SyncMap`; no synthesized gaps | L54; G | closed, limited: the map is never extrapolated | |
| CE-P13-R006 | Captions; preferences; no consent bypass | L55; G, E (`ce-lab` captions) | closed | |
| CE-P13-R007 | A failed modality degrades alone | L56; G | closed | |
| CE-P13-R008 | Frontend captions, devices, permissions; honest Lens | L57; B, F, E | closed, limited: scripted recognizer; no camera | |

## Phase 14 — Public API, gateway, SDK (ADR-0040)

Implementation: `ce-api` (contract, errors, auth, streams, metering,
gateway); the bridge `/api/v1`; `src/sdk/`; the Lab Phase 14 panel.

| ID | Requirement | Evidence | Status | Approver |
|---|---|---|---|---|
| CE-P14-R001 | Versioned catalog, error envelope, compatibility | L67; G, B | closed; deprecation window open (D-17, owner) | |
| CE-P14-R002 | Validation, limits, deadlines, safe idempotency | L68; G, E (`ce-api` keyed replay) | closed | |
| CE-P14-R003 | Project boundary | L69; G | closed | |
| CE-P14-R004 | Credential lifecycle; digest only | L70; G (test-only digest) | open (A-5): the lifecycle is verified behind the seam, but no digest ships, so API keys stay off | |
| CE-P14-R005 | Streams: cursor, resume, dedupe, backpressure, terminal | L71; G, B, E (gap-free stream ending `session closed`) | closed | |
| CE-P14-R006 | Usage events and reconciliation | L72; G, E (usage reconciles) | closed | |
| CE-P14-R007 | Quotas from configuration only | L73; G (test values) | closed for enforcement; values open (A-6) | |
| CE-P14-R008 | Gateway on the bridge; loopback and origins | L74; B, E | closed | |
| CE-P14-R009 | TypeScript SDK, typed errors, no hidden unsafe retries | L75; F, E | closed; language choice proposed (D-10, owner) | |
| CE-P14-R010 | Health, readiness, audit, privacy-safe telemetry | L76; G, B | closed | |

## Phase 15 — Evaluation, hardening and evidence (ADR-0041)

| ID | Requirement | Evidence | Status | Approver |
|---|---|---|---|---|
| CE-P15-R001 | Candidate identity | `scripts/candidate-identity.sh`; `README.md` §Candidate; B (`the_config_text_is_stable_and_names_no_path`) | closed | |
| CE-P15-R002 | This matrix | this file | closed | |
| CE-P15-R003 | Full regression and cross-phase end-to-end | G, M, B, F, E; `e2e/ce-lab.mjs` 11 steps | closed, limited: scripted recognizer; Phase 8 has no engine call (D5); the consumer call flow needs the signaling server, whose packages are not installed here | |
| CE-P15-R004 | Reproducible performance, no invented targets | `performance.md`; `e2e/ce-perf.mjs` and the phase benchmarks | closed (values only; no thresholds are approved, A-6) | |
| CE-P15-R005 | Fault matrix | `reliability.md` | closed, limited: soak is the measured runs only | |
| CE-P15-R006 | Security and privacy review; `cargo deny` | `security-privacy.md`; G (`cargo deny`) | closed, limited: `npm audit` not run (it sends the lockfile to an external service; owner item O-4) | |
| CE-P15-R007 | Compatibility matrix | `compatibility.md` | closed | |
| CE-P15-R008 | Operational docs | `operations.md`, `release-notes.md` | closed | |
| CE-P15-R009 | Decision record left for reviewer and owner | `decision.md` | closed (recommendation only) | |

## Summary

| Phase | Requirements | closed | closed, limited | open (gate) |
|---|---|---|---|---|
| 10 | 13 | 11 | 2 | 0 |
| 11 | 13 | 10 | 3 | 0 |
| 12 | 11 | 6 | 5 | 0 |
| 13 | 8 | 4 | 3 | 1 (A-4) |
| 14 | 10 | 9 | 0 | 1 (A-5) |
| 15 | 9 | 6 | 3 | 0 |
| **Total** | **64** | **46** | **16** | **2** |

* In Phase 14, R001, R007 and R009 are `closed` with an owner item attached
  (D-17, A-6 and D-10).
* No requirement is unaccounted for. No requirement is marked closed
  without a named test or document.
