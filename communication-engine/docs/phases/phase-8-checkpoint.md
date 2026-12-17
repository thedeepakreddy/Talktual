# Phase 8 completion: execution checkpoint

This is the resume point for the three-gate assignment (8.7 acceptance,
8.8, 8.9) in the owner's "Next Three Phases" blueprint.

**On resume:**
1. Read this file and `phase-8-traceability.md`.
2. Re-verify Git: `git fetch origin && git status && git log --oneline -8`.
3. Check for new owner commits and preserve them.
4. Continue from **Next action**.

## State

* **Last update:** **stopped for an owner decision (A-1).**
  * G0, G1 and G2 are done.
  * G3: the handoff is written; the independent audit is recorded
    (`phase-8-audit.md`) and is NOT ACCEPTED on A-1.
  * G4 is blocked.
  * All work is committed locally on the branch; nothing is pushed.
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
| G3 8.9 | handoff done; **audit NOT ACCEPTED** (`fec9429`) on A-1 (Medium: consent withdrawal does not erase, contrary to plan §11). A-2 to A-9 recorded or corrected. |
| G4 Phase 8 closure | **blocked** on the A-1 owner decision |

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

## Owner decision pending: A-1

* **Evidence:**
  * plan §11: "Revocation of a grant or of session consent: … profiles
    under it move to Revoked and their biometric data is erased";
  * the code (`lifecycle/mod.rs` `authorize`) denies on withdrawn
    consent, and `sweep` ignores consent;
  * audit probe P1: a profile was still held after withdrawal and a
    sweep.
* **Option A:** accept as a limitation. Hosts call `end_session` or
  `erase_subject_data` on withdrawal; the D5 candidate's acceptance
  covers it. Documentation is already written that way. No code change.
* **Option B:** approve implementing erase-on-observed-withdrawal (in
  `sweep`, and/or at authorization when consent reads `Revoked`), with
  tests. This is a consent and data-flow behaviour change.

## Next action

1. On **Option A**:
   * record the decision in `voice.md` VR-08, the handoff, the ledger and
     the traceability;
   * run a focused independent re-check of the changes since `f8a1a48`
     (no production code change);
   * then G4: `phase-8-closure.md`.
2. On **Option B**:
   * implement and test it;
   * run `verify.sh` and MSRV;
   * run the independent re-check;
   * then G4.
3. Pushing needs separate owner approval.
