# Phase 9 closure — Speech Delivery & Playback Intelligence

* **Proposed disposition: ready to close, ACCEPTED WITH LIMITATIONS.**
  **Not final:** it becomes final only when the owner accepts it. This
  record does not certify the phase.
* **Difference from Phases 6 to 8.** Those phases closed on a re-check
  of their audit fixes by a fresh session. This one has not had that
  re-check (`PHASE9_AUDIT.md` §6). The owner may ask for one before
  accepting.
* **Basis:**
  * the Phase 9 implementation and its verification, at `95e2840` on
    `main` (`PHASE9_VERIFICATION_REPORT.md`);
  * the audit, which found four defects and fixed them with tests
    (`PHASE9_AUDIT.md`).
* **Branch:** `claude/wizardly-galileo-5tgys8`. The audit commit is on
  this branch, not on `main`. Merging it into `main` needs owner
  approval.

## 1. Gates

| Gate | Result | Evidence |
|---|---|---|
| G0 Baseline and design | `1ecf3bd` (Phase 8 closed) verified. Design written before code. | `PHASE9_CHECKPOINT.md` P9.0 and P9.1, `PHASE9_ARCHITECTURE.md`, ADR-0034, ADR-0035 |
| G1 Implementation (P9.2 to P9.7) | done for the approved scope | `PHASE9_HANDOFF.md` "What exists" |
| G2 Verification (P9.8) | `verify.sh` exit 0, 1 513 / 0 / 14 across all steps at `95e2840` | `PHASE9_VERIFICATION_REPORT.md` |
| G3 Audit (P9.9) | four findings, all **fixed** with tests that fail without the fix; seven observations recorded | `PHASE9_AUDIT.md` §3 and §4 |
| G4 Re-verification of the fixed tree | `verify.sh` **exit 0**, 1 531 / 0 / 14 across all steps; MSRV 1.85 check exit 0; repeat runs 15 out of 15 | `PHASE9_AUDIT.md` §5 |
| G5 Closure | this document; **pending owner acceptance** | — |

## 2. What the audit changed

| # | Change | Public API |
|---|---|---|
| F9-1 | Pacing, completion and `frames_played` count from the stream position at which the output starts | additive: `PlaybackWriter::written_frames()`. The public trait `OutputPort` gains a required method `written_frames()`; no implementation exists outside `ce-delivery` (version 0.1.0) |
| F9-2 | A stalled driver's accepted deliveries end `failed` before `OutputEnded` | none |
| F9-3 | Revocations apply after the batch's requests; a request whose reply timed out is cancelled | none |
| F9-4 | `start_speech_output` hands the writer back on `queue.saturated` and when the runtime has stopped | none (the field already existed) |

**Dependencies:** none added. `Cargo.toml` and `Cargo.lock` are
unchanged.

## 3. Owner constraints (all preserved)

| Constraint | Status |
|---|---|
| Profile voices fail closed; Phase 8 policy is not widened (`create` not served) | preserved. F9-3 makes revocation stricter. |
| No new models, datasets, paid or remote services, credentials or native libraries | preserved (scripted synthesizer only) |
| Request text never in events, errors, observations, status or `Debug` | preserved. The new terminal events carry only ids, durations and codes. |
| No identity, authentication, ranking or biometric claims | preserved (none made) |
| No assertion weakened and no test removed | preserved. Six tests added; none changed except the shared test authorizer (one more option). |

## 4. Accepted limitations carried forward

* **B-1, real TTS: blocked.** It needs owner approval of an engine,
  model or API, and a licence review.
* **B-2, personalized speech: blocked** by Phase 8 policy.
* **Residual audio** of up to `lead_ms` plus one block after a soft
  pause, interrupt or revocation.
* **Hung synthesizer** detached at stop, leaving one thread running.
* **Stale delivery signals** are counted, not published.
* **No hardware or real-time evidence.** Cross targets are compile-only.
* **Audit observations O-1 to O-7** (`PHASE9_AUDIT.md` §4). O-1 and O-2
  matter before B-2 and B-1 respectively.

## 5. Next

* **Owner decisions:**
  * accept or reject this closure;
  * optionally, ask for an independent re-check of F9-1 to F9-4;
  * approve merging the audit commit into `main`;
  * B-1: whether and how to add a real TTS engine.
* **Next phases:** Phase 10 onward (roadmap to be supplied by the owner),
  or the Phase 9 follow-ups in `PHASE9_HANDOFF.md`.
