# Go / no-go record (CE-P15-R009)

* **This is a recommendation, not a certification.**
  * The executor wrote it from the evidence in this folder.
  * Internal certification needs an independent reviewer and the owner
    (D-12).
  * Nothing here is regulatory or third-party certification.
  * Nothing is released or deployed without the owner's authorization
    (A-7).

## Candidate

* **Commit.** C2 = `417dcde`, which follows C1 (`5261ffb`) with the fixes
  listed in `README.md` §Candidate. That section records the full commit,
  the configuration fingerprint (`a5a17a61…4786`, unchanged since C1), the
  toolchains and the lockfile digests.
* **Freeze rule.** A change to code, lockfiles, toolchain or configuration
  after C2 makes a new candidate (ADR-0041).

## Scope

* **Engine.** The Communication Engine workspace, Phases 1–14 as
  integrated.
* **Bridge.** The Talktual bridge: the Engine Lab protocol, and API v1 at
  `/api/v1`.
* **Web.** The Talktual web app's Engine Lab (`#/engine`) and the
  TypeScript SDK (`src/sdk`).
* **Consumer app.** Its CE recognizer path, exercised at C2 with the real
  model on synthetic speech (`e2e/ce-bridge.mjs`).

## Supported and excluded targets

| Supported, with its evidence level | Excluded or unverified at this candidate |
|---|---|
| Linux x86_64 (Rust 1.97.0): runtime | macOS, Windows, iOS, Android at runtime (compile-only for four targets; wasm32 for the core crates) |
| Rust 1.85 (MSRV): compile-only | Bridge MSRV 1.89 (untested at that version) |
| Chromium 158 with the fake microphone: runtime, scripted | Firefox, Safari, mobile browsers; real microphones and loudspeakers |
| Scripted recognizer, echo translator, tone synthesizer: runtime, scripted. The real speech model on synthetic speech: runtime, scripted input (C2) | **The real speech model with a human voice (R-1)**; real translation and speech models (not approved) |
| One computer, loopback | Any exposure beyond loopback (S-2, S-3); phone use |
| — | Phase 8 voice in the web app (no engine call, D5); OCR (A-4); API keys (A-5); quota values (A-6); persistence (A-2); audio retention (A-3) |

## Evidence summary

The full results are in `../phases/phase-15-report.md` §3.

* **Requirements.** 64 in total (`traceability.md`): 46 closed, 16 closed
  within a stated limit, and 2 open behind approval gates (A-4 OCR, A-5 key
  digest).
* **Gates at the candidate.**
  * `verify.sh`, MSRV 1.85, the bridge tests;
  * frontend lint, unit tests and build;
  * the browser tests `ce-lab` (all Lab phases together) and `ce-api`;
  * at C2 also: the real model (the bridge's and the adapter's real-model
    tests, the Phase 4 evaluation, `ce-bridge`), the server tests, the
    whole `npm run test:e2e` chain, and `cargo deny` over the adapter;
  * CI on the candidate commit.
* **Performance.** Values only, with no thresholds (`performance.md`).
  Two observations are not traced: O-1, the start-up window, and O-2, a
  ~12 ms step.
* **Fault classes.** All eight named classes are covered by tests
  (`reliability.md`). There is no multi-hour soak.
* **Security and privacy.** Six findings, none blocking owner testing
  (`security-privacy.md`). The one shipped dependency advisory (`ws`) is
  fixed at C2.

## Residual risk

Open items from `risks.md`:

* **R-1** — the real model is untried with a human voice;
* **R-3** — no authentication beyond loopback;
* **R-6** — no soak;
* **R-12** — closed 2026-12-31: the bridge is in CI (`risks.md`);
* **R-9, R-14** — O-1 and O-2, not traced (low).

Accepted for owner testing only: **R-2**, the local principal.

## Recommendation (executor)

* **GO** for owner acceptance testing on one computer over loopback:
  * `testing-guide.md` Part A, now, with no model needed;
  * Part B with the real model.
* **NO-GO** for any release, publication or deployment, until all of these
  hold:
  1. the owner's human test with the real model at this candidate (R-1),
     recorded here;
  2. an independent review of this package, including a repeat of
     `security-privacy.md`;
  3. the owner's authorization (A-7);
  4. for any use beyond one computer, authentication and TLS (R-3, S-1, S-2,
     S-3);
  5. a soak run (R-6). (The bridge in CI, R-12, is done.)

## Decisions only the owner can make

* **From the Phase 1–10 connection report:**
  1. approve a translation model (OPUS-MT recommended);
  2. approve a speech engine (B-1);
  3. connect voice (D5), with its consent;
  4. voice-based speaker separation (A-1);
  5. ~~correct the three wrong English–Spanish sentence pairs and rerun the
     Phase 6 evaluation (R-7)~~ — done at C2 on the owner's go-ahead;
  6. keep the consumer Rewind page as it is (D-14).
* **From Phases 10–15:**
  * **D-10** — TypeScript as the SDK language;
  * **D-17** — the deprecation window for v1 operations;
  * **A-2** — persistence;
  * **A-3** — audio retention;
  * **A-4** — an OCR model;
  * **A-5** — a cryptographic crate for key digests and integrity;
  * **A-6** — quota, rate, price and SLA values;
  * **A-7** — release;
  * **U-1 … U-10** — the routing unknowns in `phase-12-report.md` §7;
  * **R-8** — whether a pipeline restart should reset the conversation;
  * **O-4** — done at C2: `npm audit` ran (`security-privacy.md` S-6).
    Left for the owner: whether to upgrade `jsdom` to a new major version
    for the remaining test-only finding.

## Sign-off (left blank on purpose)

| Role | Name | Decision (GO / NO-GO, with scope) | Date | Notes |
|---|---|---|---|---|
| Independent reviewer | | | | |
| Owner | | | | |
