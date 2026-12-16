# Phase 8 completion: execution checkpoint

This is the resume point for the three-gate assignment (8.7 acceptance,
8.8, 8.9) in the owner's "Next Three Phases" blueprint.

**On resume:**
1. Read this file and `phase-8-traceability.md`.
2. Re-verify Git: `git fetch origin && git status && git log --oneline -8`.
3. Check for new owner commits and preserve them.
4. Continue from **Next action**.

## State

* **Last update:** G0 and G1 complete; G2 (8.8) in progress.
* **Baseline verified:** `c273872932de01f664e4325f0978562ab0d4fe59`.
  * `main`, `origin/main` and `origin/claude/youthful-cannon-l2se16` are
    all at this commit.
  * Clean tree, no stash.
  * CI `gates` and `msrv` passed on both refs (Actions runs 49854587748
    and 49854583917).
* **Branch for work:** `claude/youthful-cannon-l2se16`. Commits stay
  local; no push without explicit owner approval.
* **Toolchain:** rustc and cargo 1.97.0; cargo 1.85.0 (MSRV); cargo-deny
  0.22.0.

## Gates

| Gate | Status |
|---|---|
| G0 Baseline and specs | done: `phase-8-traceability.md` |
| G1 8.7 independent review and Stage E | **done: ACCEPTED WITH LIMITATIONS** (`phase-8-7-review.md`, evidence in `evidence/phase-8-7/`) |
| G2 8.8 | in progress. Requirements E-01…E-19, T-01…T-12, H-01…H-04, DOC-01, DOC-02. |
| G3 8.9 | not started. X-01…X-06. |
| G4 Phase 8 closure | not started |

## Decisions in force

* Dual scope (`compare` + `extract_representation`, same subject).
* No budgets, rate limits or rounding.
* D7: FNV is not cryptographic.
* No persistence; no profile-to-profile or cross-subject comparison.
* D5 deferred, with no slot (propose a slot, do not implement it).
* 8.9 scope: Phase 8 and its integration boundaries and dependencies.

## Work in progress (uncommitted, G2 draft)

* `crates/ce-voice/src/eval.rs` (E-19): §15 experiments and `report()`.
* `examples/evaluate_voice.rs`: prints the report and the cost table.
* `tests/evaluation.rs` (E-18): snapshot plus properties.
* The snapshot `tests/data/evaluation.snapshot.md` is not yet recorded.

These stay uncommitted until G1 has a disposition.

**Results seen so far (to document in the evaluation report):**
* the clip detector flags full-scale saturation only;
* the SNR estimate needs pauses;
* `ce.voice.stats` refuses rates below 16 kHz (by design,
  `STATS_MIN_RATE`).

**Incident.** A shared `CARGO_TARGET_DIR` between the reviewer's worktree
and this checkout let `ce-voice` artifacts collide (cargo hashes workspace
crates by relative path). The reviewer was told to `cargo clean -p
ce-voice` and re-run. This session runs no cargo until the review
returns.

## Next action

1. Wait for the G1 review. Commit it as `phase-8-7-review.md` and act on
   its disposition.
2. Then record the snapshot: run the example and copy everything before
   "## E-10".
3. Run `tests/evaluation.rs` in debug and release.
4. Continue G2: `phase-8-evaluation.md`, the §14 and §12 audits,
   `docs/architecture/voice.md`, `verify.sh` voice step, and
   `phase-8-8-report.md`.
