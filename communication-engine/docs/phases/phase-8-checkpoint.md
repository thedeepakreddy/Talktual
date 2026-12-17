# Phase 8 completion: execution checkpoint

This is the resume point for the three-gate assignment (8.7 acceptance,
8.8, 8.9) in the owner's "Next Three Phases" blueprint.

**On resume:**
1. Read this file and `phase-8-traceability.md`.
2. Re-verify Git: `git fetch origin && git status && git log --oneline -8`.
3. Check for new owner commits and preserve them.
4. Continue from **Next action**.

## State

* **Last update:** owner chose **B** for A-1, and it is implemented
  and verified:
  * `verify.sh` exit 0: 581/588 passed, 7 ignored; voice 130;
  * MSRV: 581 passed;
  * mutations W1–W4 killed.
  * Next: an independent re-check, then G4. Nothing is pushed.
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
| G2 8.8 | **done: ACCEPTED WITH LIMITATIONS** (`phase-8-8-review.md`, at `7f8f627`); follow-up for V-1–V-10 committed and re-verified (report §9) |
| G3 8.9 | handoff done; audit NOT ACCEPTED on A-1 (`fec9429`). **A-1 fixed (owner decision B)**; independent re-check pending |
| G4 Phase 8 closure | after the re-check |

## Decisions in force

* Dual scope (`compare` + `extract_representation`, same subject).
* No budgets, rate limits or rounding.
* D7: FNV is not cryptographic.
* No persistence; no profile-to-profile or cross-subject comparison.
* D5 deferred, with no slot (propose a slot, do not implement it).
* 8.9 scope: Phase 8 and its integration boundaries and dependencies.

## Work in progress (G2)

All G2 files are written; see `phase-8-8-report.md` §2 for the list.

**Checks so far:**
* `cargo fmt --check`: 0;
* workspace `clippy -D warnings` (all targets, all features): 0;
* `tests/evaluation.rs`: 10 of 10 in debug and release;
* `tests/serde_roundtrip.rs`: 4 of 4.

**Incident 2.** The first G2 `verify.sh` run failed in the
`ce-audio-intel` lib tests: a stale test binary from the removed reviewer
worktree had its fixture path baked in.
* All workspace crates were cleaned, debug and release
  (`cargo clean -p <each member>`), then `verify.sh` was re-run.
* **Rule for the next reviews:** give each reviewer its own
  `CARGO_TARGET_DIR` (inside its worktree) to avoid sharing.

## Owner decision on A-1: **B** (implement erase on withdrawal)

See `phase-8-progress.md` §8.9 and `voice.md` VR-08.

## Next action

1. Run a fresh-context re-check of `3a99614..HEAD` (the A-1 fix plus
   the audit's documentation corrections), in its own worktree and
   target directory. Record it in `phase-8-9-recheck.md`.
2. If accepted: G4, `phase-8-closure.md`, the final ledger and the
   final report. Pushing needs owner approval.
