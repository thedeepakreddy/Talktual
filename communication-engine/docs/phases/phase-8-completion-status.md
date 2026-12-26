# Phase 8 completion: status, traceability and owner decisions

> **Superseded status (8.9 note).** The status below is a snapshot taken
> before 8.8. For the current state, see `phase-8-progress.md`,
> `phase-8-checkpoint.md` and `phase-8-audit.md`.

This document follows the Phase 8 completion plan. It records:
* the verified baseline;
* the remediation of the 8.7 Stage D findings F-1, F-2 and F-3;
* the 8.7 review disposition;
* the 8.8/8.9 source map and traceability matrix;
* the D5 placement note;
* the owner decisions needed before 8.8 can start.

**Status: stopped for owner decisions (§7).** O-1 (lockfile) was approved
and applied: `scripts/verify.sh` now exits 0 with every gate passing,
`cargo deny` included (§3.2).
* 8.7 is remediated but **not accepted**.
* 8.8 and 8.9 have **not started**.
* D5 is **not implemented** and has no approved slot.

## 1. Verified baseline

| Item | Value |
|---|---|
| Branch | `claude/youthful-cannon-l2se16` |
| HEAD | `9cb78e5970c83d2f262589b82979eaefc855e613` (Phase 8.7) |
| `origin/main`, `origin/claude/youthful-cannon-l2se16` | same commit |
| Working tree at start | clean, no stash |
| Phase 8 commits | `c5320eb`, `34ab35c`, `7399ab4`, `407219b`, `5b7d89c`, `b21a58c`, `6647091`, `9cb78e5`; all ancestors of HEAD |
| Toolchain | rustc and cargo 1.97.0; MSRV toolchain 1.85.0 installed |
| `cargo-deny` | 0.22.0 |

**CI at `9cb78e5`** (workflow `communication-engine.yml`):
* `msrv`: passed.
* `gates`: failed, on the main and branch runs. Only the `cargo deny`
  advisories step failed.

**Advisories found locally** (`cargo deny check`):

| Crate | Locked version | Problem |
|---|---|---|
| `serde_json` | 1.0.154 | RUSTSEC-2026-0649, -0650 and -0659: stack overflow on untrusted input, `RawValue` validation skipped, non-UTF-8 error message |
| `pin-project-lite` | 0.2.18 | yanked |
| `serde`, `serde_core`, `serde_derive` | 1.0.229 | yanked |

These were all published after `9cb78e5`. No code change caused them.

## 2. Remediation of F-1, F-2 and F-3

### F-1: unverified write-back (integrity; Medium in the owner's plan)

**Root cause.**
* `compare_with_profile` loads metadata only (`load_checked(false)`), so
  that an incompatible probe never reads stored values. It then calls
  `refresh`.
* When the anchor grant has expired or run out, `refresh` suspends the
  profile. The store writes whole records, so that suspension persisted
  the stored values **without verifying them**.
* A transient read corruption could therefore be made durable, and its
  fingerprints would then match. Stage D reproduced this (E1).
* `sweep` had the same flaw before 8.7: it called `refresh` on raw
  `get()` records.

**Fix** (`crates/ce-voice/src/lifecycle/profiles.rs`):
* `refresh` fully verifies the record (metadata and values) before any
  suspension write-back. The private `Verified` newtype can only be
  built by `verify`, which keeps this structural.
* If verification fails:
  * the profile is blocked;
  * an `integrity_mismatch` refusal is audited (the code only, no
    values);
  * nothing is written;
  * the caller gets `voice.integrity_mismatch`.
* `sweep` skips such a profile and continues. Blocked profiles are
  already skipped on later sweeps, so the refusal is not audited again.
* No other path writes a record without verifying it:
  * `change_status` uses the full load;
  * `update_profile` runs `check_record` before `replace`;
  * enrollment inserts new records;
  * erasure writes no record.

**Regression tests** (`tests/lifecycle_compare.rs`):

| Test | Proves |
|---|---|
| `f1_corrupted_values_are_never_written_back_by_a_comparison_suspension` | corrupted values plus a due suspension: `integrity_mismatch`, 0 store writes, blocked, comparator never consulted, integrity refusal audited without values, profile still erasable |
| `f1_metadata_corruption_with_a_due_suspension_writes_nothing` | metadata corruption: refused at the load, 0 writes, blocked |
| `f1_legitimate_suspension_still_happens_and_writes_only_verified_data` | a clean due suspension still happens: one write, `Suspended` v2, values identical to the verified ones, summary consistent |
| `f1_sweep_never_writes_an_unverified_record` | `sweep` with corrupted values: no write, blocked; the clean case suspends one |

### F-2: race tests that could pass without racing (evidence; Low in the owner's plan)

**Root cause.** Two tests used free-running threads:
* `concurrent_revocation_is_linearizable`;
* `comparisons_racing_an_update_see_one_whole_version`.

Neither forced any particular interleaving, so a lock-scope regression
could pass.

**Fix.** Both tests are replaced by deterministic schedules. Test-only
gates hold one operation at a known point while another runs:
* a gated comparator, under the commit lock;
* `replace_gate` in the test store, during an update's commit;
* `grant_put_gate` in the test grant store, during revocation;
* the analyzer gate, outside the lock.

Production code is unchanged. The test design:
* "Stays blocked" is a bounded 300 ms observation. It can wrongly pass
  but can never wrongly fail.
* 20 s timeouts are hang guards only.
* No sleeps or retry loops decide an outcome.

| Test | Schedules |
|---|---|
| `f2_revocation_racing_a_comparison_is_linearized_at_the_commit_lock` | (1) comparison inside the comparator: revocation waits, then the comparison succeeds, `ProfileCompared` precedes the erasure, and a later comparison is unavailable; (2) revocation inside its commit: the comparison waits, then is unavailable, and the comparator is never called |
| `f2_comparison_racing_an_update_sees_one_whole_version` | (1) update in analysis, outside the lock: the comparison sees the old version exactly; (2) update inside its commit: the comparison waits, then equals the comparison against the new version bit for bit |

**Mutation evidence** (script run on a copy, sources restored and
rebuilt after each mutation):

| Mutation | Caught by |
|---|---|
| F-1 verification removed from `refresh` | `f1_corrupted_…`, `f1_sweep_…` |
| commit lock released before the comparator | `f2_revocation_…` |

**Limit:** no mutation was demonstrated for the update-race schedule 2.

### F-3: premature completion status and inaccurate refresh documentation

* **Before:**
  * `phase-8-progress.md` marked 8.7 "done, verified";
  * the 8.7 report said "awaiting independent review" and described
    refresh as "unchanged from 8.4", with values verified before refresh;
  * `voice-comparison.md` §11 step 3 said the same.
* **After:**
  * the progress row and the 8.7 section state "remediated, not
    accepted";
  * the report's status, ordering, test table and mutation claim are
    corrected, with a remediation section (§11);
  * `voice-comparison.md` step 3 and the `compare_with_profile` doc
    comment describe the real refresh path, including the
    verify-before-write rule.

## 3. Verification of the remediation

Run on the working tree containing the remediation.

| Gate | Command | Result |
|---|---|---|
| Format | `cargo fmt --all -- --check` | ok |
| Clippy | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok. A first run caught `result_large_err` on `verify`, fixed by returning `CeError` only. |
| Full gate | `scripts/verify.sh` | **exit 1** at the last step only: `cargo deny` advisories failed (the §1 lockfile issues). Bans, licenses and sources ok. Every earlier step passed. Time 6 min 43 s. |
| Tests, default features | verify | **562 passed, 0 failed, 7 ignored** (558 − 2 removed + 6 new) |
| Tests, all features | verify | **569 passed, 0 failed, 7 ignored** |
| Ignored | — | the 7 pre-existing Phase 7 audit reproductions |
| Rustdoc (`-D warnings`), smoke examples, Phase 3–7 gates | verify | ok |
| Voice step (release `ce-voice` tests, benchmarks) | verify | 111 passed, 0 failed |
| Cross targets (iOS, Android, Windows MSVC, macOS, wasm32) | verify | 5 `cargo check` runs ok, **compile only** |
| MSRV | `cargo +1.85.0 test --workspace --all-targets` | exit 0: **562 passed, 0 failed, 7 ignored** |
| MSRV, all features | `cargo +1.85.0 check --workspace --all-targets --all-features` | exit 0 |
| Repeats | `lifecycle_compare`, `lifecycle_profiles`, `lifecycle_erasure`, `comparison_contract`, `compatibility` in release ×10 | 50/50 suite runs ok, 56 tests each iteration, 0 failures |
| Race tests, debug ×20 | `cargo test -p ce-voice --test lifecycle_compare f2_` | 20/20 clean |
| Dependencies | `Cargo.lock` | unchanged; no dependency added |

### 3.1 Lockfile fix (proven in a scratch copy only; needs approval)

The commands below ran in a `git archive` export of `9cb78e5`, **not in
the repository**:

```
cargo update -p serde_json -p pin-project-lite -p serde -p serde_core -p serde_derive
```

| Crate | From | To |
|---|---|---|
| `serde_json` | 1.0.154 | 1.0.157 |
| `pin-project-lite` | 0.2.18 | 0.2.19 |
| `serde`, `serde_core`, `serde_derive` | 1.0.229 | 1.0.230 |

Results in the scratch copy:
* `cargo deny check`: advisories, bans, licenses and sources all ok;
* `cargo +1.85.0 check --workspace --all-targets`: ok.

These are patch bumps of existing dependencies. No new crate is added.
* `serde_json` is a runtime dependency of `ce-semantic`, `ce-speech` and
  `ce-translate`, not of `ce-voice`.
* `pin-project-lite` comes through `tokio`.

### 3.2 Lockfile update applied (O-1 approved)

`cargo update -p serde_json -p pin-project-lite -p serde -p serde_core -p serde_derive`
in the repository, with the same versions as §3.1:

| Gate | Result |
|---|---|
| `cargo deny check` | advisories, bans, licenses and sources ok |
| `scripts/verify.sh` | **exit 0, "all gates passed"** |
| Tests, default features | 562 passed, 0 failed, 7 ignored |
| Tests, all features | 569 passed, 0 failed, 7 ignored |
| MSRV 1.85.0 (`cargo +1.85.0 test --workspace --all-targets`) | exit 0: 562 passed, 0 failed, 7 ignored |

## 4. 8.7 review disposition

* **Re-review of the remediation** (my own, so **not independent**):
  * F-1 is closed structurally;
  * every whole-record write path was checked (§2);
  * blocked profiles are skipped by `sweep`, so there is no repeated
    audit;
  * the error path writes nothing and leaks no values;
  * there is no new public API: `Verified`, `verify` and
    `block_integrity` are private.

  Two limitations remain:
  * the report from `sweep` has no counter for integrity-blocked
    profiles, so hosts see them only through `status().blocked` and the
    audit;
  * the update-race schedule 2 has no mutation demonstration.
* **Disposition: NOT ACCEPTED.** Two things block acceptance:
  1. ~~the `cargo deny` advisories gate fails~~: resolved by the approved
     lockfile update (§3.2);
  2. the plan's Appendix B/C requires a fresh-context independent review
     (Master Prompt 2), which this session cannot provide.
* **Recommendation for that reviewer:** ACCEPTED WITH LIMITATIONS, once
  the advisories gate passes. The limitations are the two above, plus the
  standing ones: extraction-equivalent comparison, the host-side 1:1
  primitive, and FNV fingerprints that detect corruption but not
  tampering (D7).

## 5. 8.8 and 8.9: source map and traceability

### 5.1 What the authoritative sources say

| Source | Content for 8.8 / 8.9 |
|---|---|
| `phase-8-plan.md` §18 | "8.8 hardening, evaluation, docs → 8.9 audit/handoff". **This is the only line that names 8.8 or 8.9.** |
| `phase-8-plan.md` §14 | testing matrix for the whole of Phase 8, not assigned to a sub-phase |
| `phase-8-plan.md` §15 | evaluation plan: results go to `phase-8-evaluation.md`, labelled synthetic, with "a pinned gate in `verify.sh`" |
| `phase-8-plan.md` §13 | resource plan, written for the job service (D5) |
| `phase-8-plan.md` §19–§21 | risk register, deferred items, decisions D1–D7 |
| `phase-8-progress.md` | "8.8–8.9: not started (awaiting authorization)" |
| 8.4–8.7 reports, "Deferred" sections | items deferred "to later phases", none assigned to 8.8 or 8.9 |
| Completion plan PDF §7, §8 | "engineering expectations **where consistent with the spec**" and "expected closeout dimensions": guidance, not a repository spec |

**Conclusion.** 8.8 and 8.9 exist only as headings. Any decomposition is
a **proposal** that needs owner approval (completion plan §5).

The sources do **not** say whether 8.9 audits Phase 8 only, or also its
integration with later runtime components. I have not inferred an answer
(decision O-4).

### 5.2 Traceability matrix (proposal)

Status key:
* **exists**: implemented and tested in 8.1–8.7;
* **gap**: in the plan, not done, and doable without D5;
* **D5**: needs the job service or runtime wiring;
* **excluded**: deferred by an owner decision.

| ID | Source | Requirement (meaning) | Implementation / evidence today | Status | Open question |
|---|---|---|---|---|---|
| R8-01 | §14 Unit | DSP features on synthetic signals; config validation; state machines; policy decisions | `ce-voice` `analysis`, `lifecycle_policy` and `ce-core` voice contract tests | exists | — |
| R8-02 | §14 Contract | serde round trips for every type; capability honesty; representation validation | `ce-core/tests/voice_*_contracts.rs`, `integrity.rs`, `compatibility.rs` | exists; "every type" not audited | 8.8 audit of coverage? |
| R8-03 | §14 Integration | facade → runtime → worker → events for analyze, enroll, compare, create, revoke, delete | no `voice_*` facade; no `EventPayload` voice variant | **D5** | — |
| R8-04 | §14 Lifecycle | every enrollment, profile, grant and job transition, including invalid ones | enrollment, profile and grant: `lifecycle_*`; job: none | exists, job part **D5** | — |
| R8-05 | §14 Concurrency | N jobs against `max_concurrent_jobs`; multi-session isolation | commit-lock linearization (F-2); no job pool | partial; jobs **D5** | — |
| R8-06 | §14 Cancellation | queued, running, delayed worker, shutdown, restart | none | **D5** | — |
| R8-07 | §14 Fault injection | adapter panic, error, timeout, invalid output, queue saturation, partial init, shutdown timeout | store and analyzer faults (`common::Faults`); no queue or worker | partial; rest **D5** | — |
| R8-08 | §14 Privacy | no biometric data in logs, events, health or metrics; unauthorized access; revocation; retention; verified deletion; no sensitive inference | `lifecycle_privacy_resources`, `lifecycle_erasure`, `lifecycle_compare` audit tests | exists | consolidated privacy review document? |
| R8-09 | §14 Resource | bounded queue and concurrency, refusal and recovery, abandoned accounting | lifecycle bounds and saturation tests; no job queue | partial; queue **D5** | — |
| R8-10 | §14 Regression | `verify.sh`, MSRV, Talktual gates | verify and MSRV run each phase | exists; **advisories red** | O-1 |
| R8-11 | §14 Cross-platform | `verify.sh` cross targets, compile only | 5 targets | exists | — |
| R8-12 | §14 Repeated | lifecycle, fault and concurrency suites ×5 | ×10 release per phase | exists | — |
| R8-13 | §15 Analysis eval | pitch error, voiced ratio, degradation with noise, rejection of silence and noise | `voice_bench`, `phase-8-2-measurements.md` | partial: no `phase-8-evaluation.md`, no pinned gate | **gap** |
| R8-14 | §15 Representation eval | determinism, dimension and version validation, compatibility matrix, cost per second | tests exist; cost measured in the 8.3 bench | partial | **gap** (consolidation) |
| R8-15 | §15 Similarity eval | same-generator vs different-generator separation, **synthetic only**; incompatible rejection; calibration stated absent | 8.6 synthetic semantics; not in an evaluation document | partial | **gap** |
| R8-16 | §15 Enrollment/creation eval | lifecycle and policy behaviour (scripted creator); no quality claims | 8.4 and 8.6 tests | exists; not consolidated | **gap** |
| R8-17 | §15 | results in `phase-8-evaluation.md`, labelled synthetic, pinned gate in `verify.sh` | missing | **gap** | — |
| R8-18 | §13 | `VoiceSettings` job, queue, deadline and stall limits enforced; `capacity_exhausted` and `queue_full` refusals | settings validated in `ce-core` only; nothing enforces them | **D5** | — |
| R8-19 | §18 "docs" | Phase 8 architecture, contracts, threat model, limitations | `voice-comparison.md`, `privacy.md`, phase reports | partial: no voice lifecycle architecture or threat-model document | proposal |
| R8-20 | §19 | risk register kept current | plan §19 (8.0 snapshot) | **gap** (refresh) | — |
| R9-01 | §18 "audit/handoff" | independent audit and handoff | none | not started | O-4: scope |
| X-01 | owner decisions | budgets, rate limits, rounding; cryptographic integrity; persistence; profile-to-profile and cross-subject comparison | not implemented | **excluded** | — |

## 6. D5 placement note

**The record.**
* `phase-8-plan.md` §21 D5: "Voice ops as a bounded runtime job service
  (no new Phase 7 `StageKind`); live-stream characterization deferred",
  approved "yes".
* §4 gives the design: `VoiceJobPool`, bounded queue, supervised
  workers, deadlines, cancellation, re-check of policy in the worker.
* §18 placed it in 8.7.

**Its current status.** The owner re-scoped 8.7 to lifecycle comparison
and deferred D5 "to a later phase" without naming one (8.7 report §1,
progress note).

**Search.** I searched every Markdown file in the repository for a
roadmap beyond Phase 8, for "job service" and for "D5":
* there is no roadmap document;
* Phase 9 is mentioned only as "speech delivery and playback";
* other phases' "D5" entries are unrelated audit defects.

**So D5 has no approved slot.**

**Why it cannot be absorbed silently.** D5 needs decisions that the plan
lists as stop conditions:
* runtime ownership (`VoiceState` in the runtime core);
* the threading model (supervised workers, abandoned-worker accounting);
* public contracts (a `voice_*` facade, an `EventPayload` voice variant);
* job semantics (deadlines, cancellation, policy re-check).

**Options:**

| Option | Scope | Effect on 8.8 / 8.9 | Risk |
|---|---|---|---|
| **A. Separate sub-phase "8.7b"** (or "8.10") before 8.9 | §4 job pool, facade, events, §13 enforcement; R8-03…R8-07, R8-09 and R8-18 tests | 8.9 audits a complete Phase 8 as originally planned | largest; Phase 7 runtime touch points; needs its own design and approval stage, like 8.7 |
| **B. Defer to a named later phase** (for example "Phase 8R: voice runtime integration", before Phase 9) | as A, later | 8.8 hardens and evaluates the library and lifecycle only; the D5-dependent §14 rows are recorded as deferred; 8.9 states that runtime integration is not audited | Phase 8 closes without the runtime path; hosts integrate the library directly |
| **C. Fold into 8.8** | as A | 8.8 becomes a runtime phase plus hardening | contradicts the instruction not to absorb D5 silently; largest scope and review burden; **not recommended** |

**Recommendation: B.** It matches the owner's existing "later phase"
decision and keeps 8.8 and 8.9 to their headings. It still needs the
owner to name the phase.

## 7. Owner decisions required (stop point)

| ID | Decision | Evidence | My recommendation |
|---|---|---|---|
| O-1 | Approve the `Cargo.lock` patch bumps in §3.1 (5 crates, no new crate) | §1, §3.1 | **approved and applied** (§3.2) |
| O-2 | D5 placement (A, B or C, and the phase name if B) | §6 | B |
| O-3 | 8.8 scope: approve, amend or reject the proposal in §5.2 | §5 | 8.8 = R8-13…R8-17 (evaluation document plus pinned gate), R8-02 and R8-08 coverage audits, R8-19 and R8-20 docs, the F-1 sweep observability gap; D5 rows deferred under O-2 |
| O-4 | 8.9 scope: Phase 8 only, or also its integration with later runtime components? | §5.1 | Phase 8 only (with B) |
| O-5 | The fresh-context independent re-review of 8.7 (Master Prompt 2) | §4 | run it after O-1 |
| O-6 | Commit and push | — | **done by owner instruction**: remediation and lockfile pushed to `main` and `claude/youthful-cannon-l2se16` |
